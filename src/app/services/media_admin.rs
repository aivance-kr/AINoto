//! 운영자 미디어 라이브러리: 업로드 파일 목록·사용처·삭제 (이슈 #143). HTTP 에 의존하지 않는다.
//! 디스크 경로는 화면에 내보내지 않는다. 미리보기·다운로드는 `/img/:id`·`/files/:id` 가 권한을 판정한다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::{escape_like, ListQuery};
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 종류 필터: `all` | `image` | `attachment` (`ListQuery.field` 로 유지된다)
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("image") => "image",
        Some("attachment") => "attachment",
        _ => "all",
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    kind: String,
    original_name: String,
    size: i64,
    created_at: DateTime<Utc>,
    uploader: Option<String>,
    post_id: Option<i64>,
    post_title: Option<String>,
    board_slug: Option<String>,
}

/// 템플릿에 넘기는 목록 항목 (날짜는 Asia/Seoul 문자열)
#[derive(Debug, Serialize)]
pub struct MediaItem {
    pub id: i64,
    pub kind: String,
    pub original_name: String,
    pub size: i64,
    pub size_label: String,
    pub uploader: String,
    pub created_at: String,
    /// 연결된 글 `(id, 제목, 게시판 슬러그)`. 미연결이면 None
    pub post: Option<PostRef>,
}

#[derive(Debug, Serialize)]
pub struct PostRef {
    pub id: i64,
    pub title: String,
    pub board_slug: String,
}

impl From<Row> for MediaItem {
    fn from(r: Row) -> Self {
        let post = match (r.post_id, r.post_title, r.board_slug) {
            (Some(id), Some(title), Some(board_slug)) => Some(PostRef {
                id,
                title,
                board_slug,
            }),
            _ => None,
        };
        Self {
            id: r.id,
            kind: r.kind,
            original_name: r.original_name,
            size: r.size,
            size_label: size_label(r.size),
            uploader: r.uploader.unwrap_or_else(|| "(알 수 없음)".into()),
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
            post,
        }
    }
}

/// 바이트 수를 사람이 읽는 단위로
pub fn size_label(n: i64) -> String {
    let n = n.max(0) as f64;
    if n < 1024.0 {
        format!("{n:.0} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    }
}

const FROM: &str = " FROM files f LEFT JOIN users u ON u.id = f.user_id \
     LEFT JOIN posts p ON p.id = f.post_id LEFT JOIN boards b ON b.id = p.board_id";

/// (WHERE 절 조각, 바인딩할 LIKE 패턴 개수). 종류 값은 화이트리스트라 직접 넣는다.
fn filter(q: &ListQuery) -> (String, usize) {
    let mut conds: Vec<&str> = Vec::new();
    match q.field {
        "image" => conds.push("f.kind = 'image'"),
        "attachment" => conds.push("f.kind = 'attachment'"),
        _ => {}
    }
    let mut n = 0;
    if q.has_search() {
        conds.push(
            "(lower(f.original_name) LIKE lower(?) ESCAPE '!' \
             OR lower(u.nickname) LIKE lower(?) ESCAPE '!')",
        );
        n = 2;
    }
    if conds.is_empty() {
        (String::new(), 0)
    } else {
        (format!(" WHERE {}", conds.join(" AND ")), n)
    }
}

/// 한 페이지 분량과 전체 건수. 최신 업로드 순.
pub async fn list(
    pool: &DbPool,
    q: &ListQuery,
    per_page: u32,
) -> Result<(Vec<MediaItem>, i64), sqlx::Error> {
    let (cond, n) = filter(q);
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*){FROM}{cond}");
    let mut cq =
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str()));
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let sql = format!(
        "SELECT f.id, f.kind, f.original_name, f.size, f.created_at, u.nickname AS uploader, \
         f.post_id, p.title AS post_title, b.slug AS board_slug{FROM}{cond} \
         ORDER BY f.id DESC LIMIT ? OFFSET ?"
    );
    let mut rq = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()));
    for _ in 0..n {
        rq = rq.bind(&pattern);
    }
    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let rows = rq
        .bind(i64::from(per_page))
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
    Ok((rows.into_iter().map(MediaItem::from).collect(), total))
}

/// 파일 하나(삭제 확인 화면용). 없으면 None.
pub async fn find(pool: &DbPool, id: i64) -> Result<Option<MediaItem>, sqlx::Error> {
    let sql = format!(
        "SELECT f.id, f.kind, f.original_name, f.size, f.created_at, u.nickname AS uploader, \
         f.post_id, p.title AS post_title, b.slug AS board_slug{FROM} WHERE f.id = ?"
    );
    let row = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(MediaItem::from))
}

/// 파일을 지운다. 트랜잭션에서 썸네일로 쓰던 글의 `thumbnail_file_id` 를 NULL 로 돌리고 행을 지운 뒤,
/// 커밋 후 디스크 파일을 지운다(실패해도 행 삭제는 유지 — 남은 파일은 정리 크론 몫). 없으면 `false`.
pub async fn delete_file(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let path: Option<String> =
        crate::framework::dialect::query_scalar("SELECT path FROM files WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(path) = path else {
        return Ok(false);
    };
    crate::framework::dialect::query(
        "UPDATE posts SET thumbnail_file_id = NULL WHERE thumbnail_file_id = ?",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    crate::framework::dialect::query("DELETE FROM files WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::app::services::upload::remove_disk(&path).await;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_whitelist() {
        assert_eq!(normalize_field(Some("image")), "image");
        assert_eq!(normalize_field(Some("attachment")), "attachment");
        assert_eq!(normalize_field(Some("x'; --")), "all");
        assert_eq!(normalize_field(None), "all");
    }

    #[test]
    fn size_labels() {
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(1536), "1.5 KB");
        assert_eq!(size_label(3 * 1024 * 1024), "3.0 MB");
    }
}
