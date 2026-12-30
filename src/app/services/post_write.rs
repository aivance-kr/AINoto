//! 글쓰기·수정·삭제 도메인 로직 (이슈 #76, TRD §6.4·§6.5).
//! 입력 가공(태그 파싱·요약·이미지 참조 추출)은 순수 함수로, DB 반영은 트랜잭션 함수로 둔다.

use crate::app::services::db_compat::db_time;
use crate::app::services::html_sanitizer;
use crate::framework::db::{Db, DbPool};
use crate::framework::dialect::UTC_NOW;
use chrono::{DateTime, Utc};
use sqlx::Transaction;

pub const MAX_TAGS: usize = 10;
pub const MAX_TAG_CHARS: usize = 20;
pub const MAX_TITLE_CHARS: usize = 200;
/// 본문 최대 크기(바이트). 정화 전 입력 기준.
pub const MAX_CONTENT_BYTES: usize = 1024 * 1024;
pub const MAX_META_DESCRIPTION_CHARS: usize = 300;
const SUMMARY_CHARS: usize = 200;
/// 본문 이미지 src 접두어: 현재(`/img/<id>`)와 #101 이전 레거시(`/public/uploads/..`)
const IMG_URL_PREFIX: &str = "/img/";
const UPLOAD_PREFIX: &str = "/public/uploads/";

/// 쉼표 구분 태그 문자열 → 태그 목록. 앞뒤 공백 제거·빈 항목 무시·중복 제거(입력 순서 유지).
/// 대소문자·한글은 그대로 둔다. 개수·길이·`<>` 위반이면 사용자에게 보여 줄 메시지를 돌려준다.
pub fn parse_tags(raw: &str) -> Result<Vec<String>, String> {
    let mut tags: Vec<String> = Vec::new();
    for t in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        if t.chars().count() > MAX_TAG_CHARS {
            return Err(format!("태그는 1~{MAX_TAG_CHARS}자로 입력해 주세요."));
        }
        if t.contains(['<', '>']) {
            return Err("태그에 < > 문자는 사용할 수 없습니다.".to_string());
        }
        if !tags.iter().any(|x| x == t) {
            tags.push(t.to_string());
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(format!("태그는 최대 {MAX_TAGS}개까지 입력할 수 있습니다."));
    }
    Ok(tags)
}

/// 글별 검색 설명 입력 정리. 앞뒤 공백 제거, 줄바꿈·연속 공백은 한 칸으로. 비면 `""`(= 지움).
/// 글자 수가 한도를 넘거나 `<>` 가 있으면 사용자에게 보여 줄 메시지를 돌려준다.
pub fn parse_meta_description(raw: &str) -> Result<String, String> {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MAX_META_DESCRIPTION_CHARS {
        return Err(format!(
            "검색 설명은 {MAX_META_DESCRIPTION_CHARS}자 이내로 입력해 주세요."
        ));
    }
    if text.contains(['<', '>']) {
        return Err("검색 설명에 < > 문자는 사용할 수 없습니다.".to_string());
    }
    Ok(text)
}

/// 메타 설명 우선순위: 글별 설명 → 본문 요약 → 사이트 기본값. 앞이 비어 있으면(공백뿐 포함) 다음으로 넘어간다.
pub fn effective_description(
    meta_description: Option<&str>,
    summary: &str,
    site_default: &str,
) -> String {
    [meta_description.unwrap_or(""), summary, site_default]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

/// 정화된 HTML → 목록용 요약(태그 제거·엔티티 복원·공백 정리). 화면에서는 이스케이프되어 출력된다.
pub fn make_summary(clean_html: &str) -> String {
    // `<style>` 안의 CSS 는 글자가 아니다(운영자 페이지만 style 태그가 남는다)
    let mut parts = clean_html.split("<style");
    let mut visible = parts.next().unwrap_or("").to_string();
    for part in parts {
        visible.push_str(part.split_once("</style>").map_or("", |(_, rest)| rest));
    }
    let mut text = String::with_capacity(visible.len());
    let mut in_tag = false;
    for c in visible.chars() {
        match c {
            '<' => {
                in_tag = true;
                text.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(SUMMARY_CHARS)
        .collect()
}

/// `/img/<id>` 형태의 src 에서 `files.id` 를 뽑는다.
fn img_id(src: &str) -> Option<i64> {
    src.strip_prefix(IMG_URL_PREFIX)?
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
}

/// 정화된 HTML 의 `<img src="/img/<id>">`(및 레거시 `/public/uploads/..`) 경로를 등장 순서대로(중복 제거) 뽑는다.
pub fn image_refs(clean_html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = clean_html;
    while let Some(i) = rest.find("<img") {
        rest = &rest[i + 4..];
        let tag_end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..tag_end];
        if let Some(s) = tag.find("src=\"") {
            let val = &tag[s + 5..];
            if let Some(e) = val.find('"') {
                let src = &val[..e];
                if (src.starts_with(UPLOAD_PREFIX) || img_id(src).is_some())
                    && !out.iter().any(|x| x == src)
                {
                    out.push(src.to_string());
                }
            }
        }
    }
    out
}

/// 저장할 입력(검증 통과분). `content` 는 이미 정화된 HTML.
pub struct PostInput {
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    /// 공지 지정. `None` 이면 수정 시 기존 값을 유지하고 새 글은 일반 글이다(운영자만 `Some` 을 넣는다).
    pub is_notice: Option<bool>,
    /// 비밀글 지정. `None` 이면 수정 시 기존 값을 유지하고 새 글은 공개 글이다.
    pub is_secret: Option<bool>,
    /// 글별 검색 설명. `None` 이면 수정 시 기존 값을 유지하고, `Some("")` 이면 지운다(NULL).
    pub meta_description: Option<String>,
    /// 예약 발행 시각(이슈 #134). 바깥 `None` 이면 수정 시 기존 값을 유지하고, `Some(None)` 이면 예약을 해제한다.
    pub published_at: Option<Option<DateTime<Utc>>>,
    /// 소속 시리즈 id(이슈 #138). `None` 이면 시리즈 소속을 건드리지 않는다. 편집자가 관리할 수 없는 시리즈는 무시된다.
    pub series_ids: Option<Vec<i64>>,
}

impl PostInput {
    /// 제목 정리 + 본문 정화. 본문이 정화 후 비면(텍스트도 이미지도 없음) `Err`.
    pub fn build(title: &str, raw_content: &str, tags: Vec<String>) -> Result<Self, String> {
        let title = title.trim().to_string();
        let n = title.chars().count();
        if n == 0 || n > MAX_TITLE_CHARS {
            return Err(format!("제목은 1~{MAX_TITLE_CHARS}자로 입력해 주세요."));
        }
        if raw_content.len() > MAX_CONTENT_BYTES {
            return Err("본문이 너무 큽니다(최대 1MB).".to_string());
        }
        let content = html_sanitizer::sanitize(raw_content);
        if make_summary(&content).is_empty() && image_refs(&content).is_empty() {
            return Err("내용을 입력해 주세요.".to_string());
        }
        Ok(Self {
            title,
            content,
            tags,
            is_notice: None,
            is_secret: None,
            meta_description: None,
            published_at: None,
            series_ids: None,
        })
    }
}

/// 본문이 참조한 내 업로드 이미지를 이 글에 연결하고, 첫 이미지의 id 를 돌려준다(썸네일).
/// 남의 파일·이미 다른 글에 연결된 파일은 건드리지 않는다.
async fn link_images(
    tx: &mut Transaction<'_, Db>,
    post_id: i64,
    user_id: i64,
    content: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let mut thumb = None;
    for src in image_refs(content) {
        let by_id = img_id(&src);
        let id: Option<i64> = crate::framework::dialect::query_scalar(
            "SELECT id FROM files WHERE ((? IS NOT NULL AND id = ?) OR (? IS NULL AND path = ?)) \
             AND kind = 'image' AND user_id = ? AND (post_id IS NULL OR post_id = ?)",
        )
        .bind(by_id)
        .bind(by_id)
        .bind(by_id)
        .bind(&src)
        .bind(user_id)
        .bind(post_id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(id) = id {
            crate::framework::dialect::query("UPDATE files SET post_id = ? WHERE id = ?")
                .bind(post_id)
                .bind(id)
                .execute(&mut **tx)
                .await?;
            thumb.get_or_insert(id);
        }
    }
    Ok(thumb)
}

/// `tags` upsert 후 `post_tags` 를 통째로 교체한다.
async fn replace_tags(
    tx: &mut Transaction<'_, Db>,
    post_id: i64,
    tags: &[String],
) -> Result<(), sqlx::Error> {
    crate::framework::dialect::query("DELETE FROM post_tags WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut **tx)
        .await?;
    for name in tags {
        crate::framework::dialect::query(sqlx::AssertSqlSafe(
            crate::framework::dialect::insert_ignore("tags", "name", "?"),
        ))
        .bind(name)
        .execute(&mut **tx)
        .await?;
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO post_tags (post_id, tag_id) SELECT ?, id FROM tags WHERE {}",
            crate::framework::dialect::eq_ci("name")
        )))
        .bind(post_id)
        .bind(name)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// 게시판당 공지글 최대 개수
pub const MAX_NOTICES: i64 = 5;

/// 공지를 하나 더 지정할 수 없으면 true. 수정 중인 글(`exclude_post_id`)은 센 개수에서 뺀다.
pub async fn notice_limit_reached(
    pool: &DbPool,
    board_id: i64,
    exclude_post_id: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let n: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM posts WHERE board_id = ? AND is_notice = TRUE AND id <> ? \
         AND deleted_at IS NULL",
    )
    .bind(board_id)
    .bind(exclude_post_id.unwrap_or(0))
    .fetch_one(pool)
    .await?;
    Ok(n >= MAX_NOTICES)
}

/// 새 글 저장(글 + 태그 + 이미지 연결을 한 트랜잭션으로). 새 글 id 를 돌려준다.
pub async fn create_post(
    pool: &DbPool,
    board_id: i64,
    user_id: i64,
    input: &PostInput,
) -> Result<i64, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, meta_description, \
         is_notice, is_secret, published_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(board_id)
    .bind(user_id)
    .bind(&input.title)
    .bind(&input.content)
    .bind(make_summary(&input.content))
    .bind(input.meta_description.as_deref().filter(|s| !s.is_empty()))
    .bind(input.is_notice.unwrap_or(false))
    .bind(input.is_secret.unwrap_or(false))
    .bind(input.published_at.flatten().map(db_time))
    .fetch(&mut *tx)
    .await? as i64;
    let thumb = link_images(&mut tx, id, user_id, &input.content).await?;
    crate::framework::dialect::query("UPDATE posts SET thumbnail_file_id = ? WHERE id = ?")
        .bind(thumb)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    replace_tags(&mut tx, id, &input.tags).await?;
    if let Some(ids) = &input.series_ids {
        crate::app::services::series::replace_for_post(&mut tx, id, user_id, ids).await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// 글 수정. 이미지 연결은 작성자(`owner_id`) 파일만 대상으로 한다.
/// 수정 직전 상태는 `editor_id`(수정한 사람) 이름으로 이력에 남는다(이슈 #133, 내용이 같으면 생략).
pub async fn update_post(
    pool: &DbPool,
    post_id: i64,
    owner_id: i64,
    editor_id: i64,
    input: &PostInput,
) -> Result<(), sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    crate::app::services::post_revision::snapshot_before_update(
        &mut tx,
        post_id,
        editor_id,
        &input.title,
        &input.content,
        &input.tags,
    )
    .await?;
    let thumb = link_images(&mut tx, post_id, owner_id, &input.content).await?;
    crate::framework::dialect::query(
        "UPDATE posts SET title = ?, content = ?, summary = ?, thumbnail_file_id = ?, \
         meta_description = CASE WHEN ? THEN ? ELSE meta_description END, \
         is_notice = COALESCE(?, is_notice), is_secret = COALESCE(?, is_secret), \
         published_at = CASE WHEN ? THEN ? ELSE published_at END WHERE id = ?",
    )
    .bind(&input.title)
    .bind(&input.content)
    .bind(make_summary(&input.content))
    .bind(thumb)
    .bind(input.meta_description.is_some())
    .bind(input.meta_description.as_deref().filter(|s| !s.is_empty()))
    .bind(input.is_notice)
    .bind(input.is_secret)
    .bind(input.published_at.is_some())
    .bind(input.published_at.flatten().map(db_time))
    .bind(post_id)
    .execute(&mut *tx)
    .await?;
    replace_tags(&mut tx, post_id, &input.tags).await?;
    if let Some(ids) = &input.series_ids {
        crate::app::services::series::replace_for_post(&mut tx, post_id, editor_id, ids).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// 글을 휴지통으로 보낸다. 댓글·태그·파일은 그대로 둔다. 상태가 바뀌었으면 true.
pub async fn trash_post(pool: &DbPool, post_id: i64) -> Result<bool, sqlx::Error> {
    let n = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE posts SET deleted_at = {UTC_NOW} WHERE id = ? AND deleted_at IS NULL"
    )))
    .bind(post_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// 휴지통의 글을 되살린다. 상태가 바뀌었으면 true.
pub async fn restore_post(pool: &DbPool, post_id: i64) -> Result<bool, sqlx::Error> {
    let n = crate::framework::dialect::query(
        "UPDATE posts SET deleted_at = NULL WHERE id = ? AND deleted_at IS NOT NULL",
    )
    .bind(post_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// 글 영구 삭제. `post_tags`·`comments` 는 FK 캐스케이드, `files` 는 FK 가 없어 행을 직접 지운다.
/// 트랜잭션을 커밋한 뒤에 디스크 파일을 지운다(실패해도 글 삭제는 유지, 남은 파일은 수동 정리 대상).
pub async fn delete_post(pool: &DbPool, post_id: i64) -> Result<(), sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let paths: Vec<String> =
        crate::framework::dialect::query_scalar("SELECT path FROM files WHERE post_id = ?")
            .bind(post_id)
            .fetch_all(&mut *tx)
            .await?;
    crate::framework::dialect::query("DELETE FROM files WHERE post_id = ?")
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    crate::framework::dialect::query("DELETE FROM posts WHERE id = ?")
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    for p in paths {
        crate::app::services::upload::remove_disk(&p).await;
    }
    crate::app::services::og::remove_for(post_id).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_trim_dedupe_and_keep_case() {
        let t = parse_tags(" Rust ,러스트, Rust,, ,rust ").unwrap();
        assert_eq!(t, vec!["Rust", "러스트", "rust"]);
        assert!(parse_tags("").unwrap().is_empty());
    }

    #[test]
    fn meta_description_normalizes_and_validates() {
        assert_eq!(parse_meta_description("  가  나\n다 ").unwrap(), "가 나 다");
        assert_eq!(parse_meta_description("   ").unwrap(), "");
        assert!(parse_meta_description(&"가".repeat(300)).is_ok());
        assert!(parse_meta_description(&"가".repeat(301)).is_err());
        assert!(parse_meta_description("a<b").is_err());
    }

    #[test]
    fn effective_description_falls_back_in_order() {
        assert_eq!(
            effective_description(Some("글별"), "요약", "사이트"),
            "글별"
        );
        assert_eq!(effective_description(Some("  "), "요약", "사이트"), "요약");
        assert_eq!(effective_description(None, "요약", "사이트"), "요약");
        assert_eq!(effective_description(None, "", "사이트"), "사이트");
    }

    #[test]
    fn tags_limits() {
        let ten = (1..=10)
            .map(|i| format!("t{i}"))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(parse_tags(&ten).unwrap().len(), 10);
        assert!(parse_tags(&format!("{ten},t11")).is_err());
        assert!(parse_tags(&"가".repeat(20)).is_ok());
        assert!(parse_tags(&"가".repeat(21)).is_err());
        assert!(parse_tags("a<b").is_err());
        assert!(parse_tags("a>").is_err());
    }

    #[test]
    fn image_refs_accept_img_id_urls() {
        let h = r#"<img src="/img/7"><img src="/img/abc"><img src="/img/0"><img src="/img/7"><img src="/img/9">"#;
        assert_eq!(image_refs(h), vec!["/img/7", "/img/9"]);
        assert_eq!(img_id("/img/12"), Some(12));
        assert_eq!(img_id("/img/-1"), None);
    }

    #[test]
    fn summary_strips_tags_and_decodes() {
        let s = make_summary("<p>안녕  <b>세상</b></p><p>a &amp; b &lt;c&gt;</p>");
        assert_eq!(s, "안녕 세상 a & b <c>");
        let long = format!("<p>{}</p>", "가".repeat(500));
        assert_eq!(make_summary(&long).chars().count(), 200);
    }

    #[test]
    fn image_refs_only_internal_uploads_in_order() {
        let h = r#"<p><img src="/public/uploads/board/img/a.png"><img src="https://x.test/b.png"><img alt="z" src="/public/uploads/board/img/c.jpg"><img src="/public/uploads/board/img/a.png"></p>"#;
        assert_eq!(
            image_refs(h),
            vec![
                "/public/uploads/board/img/a.png",
                "/public/uploads/board/img/c.jpg"
            ]
        );
    }

    #[test]
    fn build_sanitizes_and_validates() {
        let ok = PostInput::build(
            " 제목 ",
            r#"<p onclick="x()">본문</p><script>alert(1)</script><a href="javascript:alert(1)">l</a>"#,
            vec![],
        )
        .unwrap();
        assert_eq!(ok.title, "제목");
        for bad in ["<script", "onclick", "javascript:", "alert"] {
            assert!(!ok.content.contains(bad), "{bad}: {}", ok.content);
        }
        assert!(PostInput::build("  ", "<p>a</p>", vec![]).is_err());
        assert!(PostInput::build(&"가".repeat(201), "<p>a</p>", vec![]).is_err());
        assert!(PostInput::build("t", "<p> </p><script>x</script>", vec![]).is_err());
        assert!(PostInput::build("t", &"a".repeat(MAX_CONTENT_BYTES + 1), vec![]).is_err());
        // 이미지만 있어도 허용
        assert!(PostInput::build(
            "t",
            r#"<img src="/public/uploads/board/img/a.png">"#,
            vec![]
        )
        .is_ok());
    }
}
