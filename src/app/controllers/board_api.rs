//! ci4-board 핵심 읽기 API 이식 (이슈 #62).
//!
//! 기존 `tb_*` 스키마를 그대로 읽는다(CI4 `BbsModel`/`ArticleModel`/`CommentModel` 대응).
//! 조회 전용이며 비회원(그룹 0) 기준 권한만 판정한다. 인증/쓰기는 후속 이슈.
//! 응답은 CI4 와 같은 `{success, data, message|meta}` 형태로 맞춘다(벤치 비교용).

use crate::app::services::board_search::SECRET_TITLE;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::DbPool;
use axum::{http::StatusCode, response::IntoResponse};
use serde::Serialize;
use serde_json::json;
use sqlx::FromRow;
use std::collections::BTreeMap;

/// PHP `serialize()` 로 저장된 그룹 목록(`a:1:{i:0;s:1:"1";}`)에서 값(그룹 idx)만 꺼낸다.
/// 형식이 깨졌으면 빈 목록(= 아무에게도 허용하지 않음).
pub fn parse_group_setting(raw: &str) -> Vec<i64> {
    parse_php_array(raw).unwrap_or_default()
}

/// 키·값 쌍이 N개인 `a:N:{...}` 만 받는다. 정수/문자열 토큰 외에는 실패.
fn parse_php_array(raw: &str) -> Option<Vec<i64>> {
    let rest = raw.strip_prefix("a:")?;
    let (count, rest) = rest.split_once(':')?;
    let count: usize = count.parse().ok()?;
    let mut body = rest.strip_prefix('{')?.strip_suffix('}')?;
    let mut tokens = Vec::with_capacity(count * 2);
    while !body.is_empty() {
        if let Some(r) = body.strip_prefix("i:") {
            let (num, r) = r.split_once(';')?;
            tokens.push(num.parse::<i64>().ok()?.to_string());
            body = r;
        } else {
            let r = body.strip_prefix("s:")?;
            let (len, r) = r.split_once(':')?;
            let len: usize = len.parse().ok()?;
            let r = r.strip_prefix('"')?;
            let value = r.get(..len)?;
            let r = r.get(len..)?.strip_prefix("\";")?;
            tokens.push(value.to_string());
            body = r;
        }
    }
    if tokens.len() != count * 2 {
        return None;
    }
    // 홀수 번째 토큰이 값이다.
    tokens
        .iter()
        .skip(1)
        .step_by(2)
        .map(|v| v.parse::<i64>().ok())
        .collect()
}

/// 비회원(그룹 0)이 허용된 게시판인가. CI4 `user_can_in_groups` 의 비로그인 경로와 같다.
pub fn guest_allowed(groups: &[i64]) -> bool {
    groups.contains(&0)
}

/// CI4 `html_entity_decode` 대응(게시판 이름에 쓰이는 기본 엔티티만).
fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

const PERM_PARAMS: [&str; 4] = [
    "bbs_allow_group_view_list",
    "bbs_allow_group_view_article",
    "bbs_allow_group_write_article",
    "bbs_allow_group_write_comment",
];

#[derive(FromRow)]
struct BoardRow {
    idx: u32,
    bbs_id: String,
    bbs_name: Option<String>,
}

#[derive(Serialize)]
struct Board {
    idx: u32,
    bbs_id: String,
    bbs_name: Option<String>,
    permissions: BTreeMap<String, Vec<i64>>,
}

#[derive(FromRow, Serialize)]
struct BoardListItem {
    idx: u32,
    bbs_id: String,
    bbs_name: Option<String>,
    list_count: Option<String>,
    view_list_raw: Option<String>,
}

#[derive(FromRow, Serialize)]
struct ArticleListItem {
    idx: u32,
    title: String,
    comment_count: u32,
    vote_count: u32,
    is_notice: u8,
    is_secret: u8,
    timestamp_insert: u32,
    nickname: Option<String>,
    hit_count: i64,
}

#[derive(FromRow, Serialize)]
struct ArticleDetail {
    idx: u32,
    bbs_idx: u32,
    category_idx: Option<u32>,
    user_idx: u32,
    exec_user_idx: u32,
    title: String,
    comment_count: u32,
    vote_count: u32,
    scrap_count: u32,
    timestamp_insert: u32,
    timestamp_update: Option<u32>,
    html_used: u8,
    is_notice: u8,
    is_secret: u8,
    is_deleted: u8,
    contents: Option<String>,
    hit_count: i64,
    nickname: Option<String>,
}

#[derive(FromRow, Serialize)]
struct Tag {
    idx: u32,
    bbs_idx: u32,
    article_idx: u32,
    tag: String,
    sequence: u32,
}

#[derive(FromRow, Serialize)]
struct UrlRow {
    idx: u32,
    bbs_idx: u32,
    article_idx: u32,
    url: String,
    sequence: u32,
}

#[derive(FromRow, Serialize)]
struct FileRow {
    idx: u32,
    bbs_idx: u32,
    article_idx: u32,
    user_idx: u32,
    is_wysiwyg: u8,
    original_filename: String,
    conversion_filename: String,
    mime: String,
    capacity: u32,
    sequence: u32,
}

#[derive(FromRow, Serialize)]
struct CommentRow {
    idx: u32,
    user_idx: u32,
    comment: String,
    vote_count: u32,
    timestamp_insert: u32,
    timestamp_update: Option<u32>,
    is_deleted: i8,
    nickname: Option<String>,
}

fn ok<S: Serialize>(ctx: &Ctx, data: S) -> AppResult {
    ctx.json(json!({ "success": true, "data": data, "message": null }))
}

fn fail(_ctx: &Ctx, status: StatusCode, message: &str) -> AppResult {
    let body = json!({ "success": false, "data": null, "message": message });
    Ok((status, axum::Json(body)).into_response())
}

/// 슬러그로 게시판 + 권한 맵 조회 (CI4 `BbsModel::getByBbsId`).
async fn find_board(db: &DbPool, slug: &str) -> Result<Option<Board>, sqlx::Error> {
    let row: Option<BoardRow> = crate::framework::dialect::query_as(
        "SELECT b.idx, b.bbs_id, sn.value AS bbs_name FROM tb_bbs b \
         LEFT JOIN tb_bbs_setting sn ON sn.bbs_idx = b.idx AND sn.parameter = 'bbs_name' \
         INNER JOIN tb_bbs_setting su ON su.bbs_idx = b.idx AND su.parameter = 'bbs_used' \
         WHERE b.bbs_id = ? AND su.value = '1'",
    )
    .bind(slug)
    .fetch_optional(db)
    .await?;
    let Some(row) = row else { return Ok(None) };

    let settings: Vec<(String, String)> = crate::framework::dialect::query_as(
        "SELECT parameter, value FROM tb_bbs_setting \
         WHERE bbs_idx = ? AND parameter IN (?, ?, ?, ?)",
    )
    .bind(row.idx)
    .bind(PERM_PARAMS[0])
    .bind(PERM_PARAMS[1])
    .bind(PERM_PARAMS[2])
    .bind(PERM_PARAMS[3])
    .fetch_all(db)
    .await?;
    let permissions = settings
        .into_iter()
        .map(|(param, value)| {
            (
                param.replace("bbs_allow_group_", ""),
                parse_group_setting(&value),
            )
        })
        .collect();

    Ok(Some(Board {
        idx: row.idx,
        bbs_id: row.bbs_id,
        bbs_name: row.bbs_name.map(|n| decode_entities(&n)),
        permissions,
    }))
}

fn can(board: &Board, key: &str) -> bool {
    board.permissions.get(key).is_some_and(|g| guest_allowed(g))
}

fn board_not_found(ctx: &Ctx, slug: &str) -> AppResult {
    fail(
        ctx,
        StatusCode::NOT_FOUND,
        &format!("게시판 '{slug}'을 찾을 수 없습니다."),
    )
}

fn forbidden(ctx: &Ctx) -> AppResult {
    fail(ctx, StatusCode::FORBIDDEN, "접근 권한이 없습니다.")
}

/// GET /api/v1/boards — 사용 중이며 비회원이 목록을 볼 수 있는 게시판
pub async fn boards(ctx: Ctx) -> AppResult {
    let rows: Vec<BoardListItem> = crate::framework::dialect::query_as(
        "SELECT b.idx, b.bbs_id, sn.value AS bbs_name, sl.value AS list_count, \
                sp.value AS view_list_raw \
         FROM tb_bbs b \
         LEFT JOIN tb_bbs_setting sn ON sn.bbs_idx = b.idx AND sn.parameter = 'bbs_name' \
         LEFT JOIN tb_bbs_setting sl ON sl.bbs_idx = b.idx AND sl.parameter = 'bbs_count_list_article' \
         INNER JOIN tb_bbs_setting su ON su.bbs_idx = b.idx AND su.parameter = 'bbs_used' \
         LEFT JOIN tb_bbs_setting sp ON sp.bbs_idx = b.idx AND sp.parameter = 'bbs_allow_group_view_list' \
         WHERE su.value = '1' ORDER BY b.idx ASC",
    )
    .fetch_all(&ctx.db)
    .await?;
    let list: Vec<BoardListItem> = rows
        .into_iter()
        .filter(|b| {
            guest_allowed(&parse_group_setting(
                b.view_list_raw.as_deref().unwrap_or(""),
            ))
        })
        .map(|mut b| {
            b.bbs_name = b.bbs_name.map(|n| decode_entities(&n));
            b
        })
        .collect();
    ok(&ctx, list)
}

/// GET /api/v1/boards/:slug
pub async fn board_show(ctx: Ctx) -> AppResult {
    let slug = ctx.param("slug").cloned().unwrap_or_default();
    let Some(board) = find_board(&ctx.db, &slug).await? else {
        return board_not_found(&ctx, &slug);
    };
    if !can(&board, "view_list") {
        return forbidden(&ctx);
    }
    ok(&ctx, board)
}

/// GET /api/v1/boards/:slug/articles?page=&per_page=&keyword=
pub async fn articles(ctx: Ctx) -> AppResult {
    let slug = ctx.param("slug").cloned().unwrap_or_default();
    let Some(board) = find_board(&ctx.db, &slug).await? else {
        return board_not_found(&ctx, &slug);
    };
    if !can(&board, "view_list") {
        return forbidden(&ctx);
    }

    let per_page: i64 = ctx
        .get("per_page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(15)
        .clamp(1, 50);
    let page: i64 = ctx
        .get("page")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    let offset = (page - 1) * per_page;
    let like = ctx
        .get("keyword")
        .filter(|k| !k.is_empty())
        .map(|k| format!("%{k}%"));
    // 검색 결과 유무로 비밀글 제목을 알아낼 수 없게 검색에서는 비밀글을 뺀다
    let filter = if like.is_some() {
        " AND a.is_secret = 0 AND a.title LIKE ?"
    } else {
        ""
    };

    let count_sql = format!(
        "SELECT COUNT(*) FROM tb_bbs_article a WHERE a.bbs_idx = ? AND a.is_deleted = 0{filter}"
    );
    let mut count_q = crate::framework::dialect::query_scalar::<i64>(&count_sql).bind(board.idx);
    if let Some(l) = &like {
        count_q = count_q.bind(l);
    }
    let total = count_q.fetch_one(&ctx.db).await?;

    let list_sql = format!(
        "SELECT a.idx, a.title, a.comment_count, a.vote_count, a.is_notice, a.is_secret, \
                a.timestamp_insert, u.nickname, CAST(COALESCE(h.hit, 0) AS SIGNED) AS hit_count \
         FROM tb_bbs_article a \
         LEFT JOIN tb_users u ON u.idx = a.user_idx \
         LEFT JOIN tb_bbs_hit h ON h.article_idx = a.idx AND h.bbs_idx = a.bbs_idx \
         WHERE a.bbs_idx = ? AND a.is_deleted = 0{filter} \
         ORDER BY a.is_notice DESC, a.idx DESC LIMIT ? OFFSET ?"
    );
    let mut list_q =
        crate::framework::dialect::query_as::<ArticleListItem>(&list_sql).bind(board.idx);
    if let Some(l) = &like {
        list_q = list_q.bind(l);
    }
    let mut rows = list_q
        .bind(per_page)
        .bind(offset)
        .fetch_all(&ctx.db)
        .await?;
    // 비회원 전용 API 라 비밀글 제목은 항상 가린다
    for row in rows.iter_mut().filter(|r| r.is_secret != 0) {
        row.title = SECRET_TITLE.to_string();
    }

    ctx.json(json!({
        "success": true,
        "data": rows,
        "meta": {
            "page": page,
            "per_page": per_page,
            "total": total,
            "last_page": (total + per_page - 1) / per_page,
        },
    }))
}

/// GET /api/v1/boards/:slug/articles/:id — 조회수 증가 포함(CI4 와 동일)
pub async fn article_show(ctx: Ctx) -> AppResult {
    let slug = ctx.param("slug").cloned().unwrap_or_default();
    let article_idx: u32 = ctx.param("id").and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(board) = find_board(&ctx.db, &slug).await? else {
        return board_not_found(&ctx, &slug);
    };
    if !can(&board, "view_article") {
        return forbidden(&ctx);
    }

    let article: Option<ArticleDetail> = crate::framework::dialect::query_as(
        "SELECT a.idx, a.bbs_idx, a.category_idx, a.user_idx, a.exec_user_idx, a.title, \
                a.comment_count, a.vote_count, a.scrap_count, a.timestamp_insert, a.timestamp_update, \
                a.html_used, a.is_notice, a.is_secret, a.is_deleted, c.contents, \
                CAST(COALESCE(h.hit, 0) AS SIGNED) AS hit_count, u.nickname \
         FROM tb_bbs_article a \
         LEFT JOIN tb_bbs_contents c ON c.article_idx = a.idx \
         LEFT JOIN tb_bbs_hit h ON h.article_idx = a.idx AND h.bbs_idx = a.bbs_idx \
         LEFT JOIN tb_users u ON u.idx = a.user_idx \
         WHERE a.idx = ? AND a.is_deleted = 0",
    )
    .bind(article_idx)
    .fetch_optional(&ctx.db)
    .await?;
    let Some(mut article) = article.filter(|a| a.bbs_idx == board.idx) else {
        return fail(&ctx, StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다.");
    };
    // 비밀글은 작성자 인증이 필요하다(이 이슈 범위 밖) → 비회원 조회 차단
    if article.is_secret != 0 {
        return forbidden(&ctx);
    }

    let updated = crate::framework::dialect::query(
        "UPDATE tb_bbs_hit SET hit = hit + 1 WHERE bbs_idx = ? AND article_idx = ?",
    )
    .bind(board.idx)
    .bind(article_idx)
    .execute(&ctx.db)
    .await?;
    if updated.rows_affected() == 0 {
        crate::framework::dialect::query(
            "INSERT INTO tb_bbs_hit (bbs_idx, article_idx, hit) VALUES (?, ?, 1)",
        )
        .bind(board.idx)
        .bind(article_idx)
        .execute(&ctx.db)
        .await?;
    }
    article.hit_count += 1;

    let tags: Vec<Tag> = crate::framework::dialect::query_as(
        "SELECT idx, bbs_idx, article_idx, tag, sequence FROM tb_bbs_tag \
         WHERE article_idx = ? ORDER BY sequence ASC, idx ASC",
    )
    .bind(article_idx)
    .fetch_all(&ctx.db)
    .await?;
    let urls: Vec<UrlRow> = crate::framework::dialect::query_as(
        "SELECT idx, bbs_idx, article_idx, url, sequence FROM tb_bbs_url \
         WHERE article_idx = ? ORDER BY sequence ASC, idx ASC",
    )
    .bind(article_idx)
    .fetch_all(&ctx.db)
    .await?;
    let files: Vec<FileRow> = crate::framework::dialect::query_as(
        "SELECT idx, bbs_idx, article_idx, user_idx, is_wysiwyg, original_filename, \
                conversion_filename, mime, capacity, sequence \
         FROM tb_bbs_file WHERE article_idx = ? AND is_wysiwyg = 0 ORDER BY sequence ASC, idx ASC",
    )
    .bind(article_idx)
    .fetch_all(&ctx.db)
    .await?;
    let comments = load_comments(&ctx.db, article_idx).await?;

    let mut data = serde_json::to_value(&article)?;
    data["tags"] = json!(tags);
    data["urls"] = json!(urls);
    data["files"] = json!(files);
    data["comments"] = json!(comments);
    ok(&ctx, data)
}

async fn load_comments(db: &DbPool, article_idx: u32) -> Result<Vec<CommentRow>, sqlx::Error> {
    crate::framework::dialect::query_as(
        "SELECT c.idx, c.user_idx, c.comment, c.vote_count, c.timestamp_insert, c.timestamp_update, \
                c.is_deleted, u.nickname \
         FROM tb_bbs_comment c LEFT JOIN tb_users u ON u.idx = c.user_idx \
         WHERE c.article_idx = ? AND c.is_deleted = 0 ORDER BY c.idx ASC",
    )
    .bind(article_idx)
    .fetch_all(db)
    .await
}

/// GET /api/v1/boards/:slug/articles/:id/comments
pub async fn comments(ctx: Ctx) -> AppResult {
    let slug = ctx.param("slug").cloned().unwrap_or_default();
    let article_idx: u32 = ctx.param("id").and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(board) = find_board(&ctx.db, &slug).await? else {
        return board_not_found(&ctx, &slug);
    };
    if !can(&board, "view_article") {
        return forbidden(&ctx);
    }
    // 글이 이 게시판 소속이고 삭제·비밀글이 아닐 때만 댓글을 연다.
    let state: Option<(u8,)> = crate::framework::dialect::query_as(
        "SELECT is_secret FROM tb_bbs_article WHERE idx = ? AND bbs_idx = ? AND is_deleted = 0",
    )
    .bind(article_idx)
    .bind(board.idx)
    .fetch_optional(&ctx.db)
    .await?;
    match state {
        None => fail(&ctx, StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다."),
        Some((secret,)) if secret != 0 => forbidden(&ctx),
        Some(_) => ok(&ctx, load_comments(&ctx.db, article_idx).await?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_string_values() {
        assert_eq!(parse_group_setting(r#"a:1:{i:0;s:1:"1";}"#), vec![1]);
        assert_eq!(
            parse_group_setting(r#"a:3:{i:0;s:1:"0";i:1;s:1:"1";i:2;s:2:"10";}"#),
            vec![0, 1, 10]
        );
    }

    #[test]
    fn parse_int_values() {
        assert_eq!(parse_group_setting("a:2:{i:0;i:0;i:1;i:3;}"), vec![0, 3]);
    }

    #[test]
    fn parse_invalid_or_empty_is_empty() {
        assert!(parse_group_setting("").is_empty());
        assert!(parse_group_setting("garbage").is_empty());
        assert!(parse_group_setting("a:1:{i:0;").is_empty());
    }

    #[test]
    fn guest_needs_group_zero() {
        assert!(guest_allowed(&[0, 1]));
        assert!(!guest_allowed(&[1, 2]));
        assert!(!guest_allowed(&[]));
    }
}
