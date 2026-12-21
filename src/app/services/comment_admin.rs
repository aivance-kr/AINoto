//! 운영자 댓글 승인 목록 (이슈 #122). HTTP 에 의존하지 않는다.
//! 휴지통에 있는 댓글·글은 빼고 보여 준다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::{escape_like, ListQuery};
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 검색 대상: `all`(내용+닉네임) | `content` | `nickname`
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("content") => "content",
        Some("nickname") => "nickname",
        _ => "all",
    }
}

/// 목록 상태: `pending`(기본) | `approved`
pub fn normalize_status(status: Option<&str>) -> &'static str {
    match status {
        Some("approved") => "approved",
        _ => "pending",
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    post_id: i64,
    board_name: String,
    slug: String,
    title: String,
    nickname: String,
    content: String,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CommentItem {
    pub id: i64,
    pub board_name: String,
    pub post_url: String,
    pub title: String,
    pub nickname: String,
    pub content: String,
    pub created_at: String,
}

/// (WHERE 절에 덧붙일 조각, 바인딩할 LIKE 패턴 개수)
fn filter(q: &ListQuery) -> (&'static str, usize) {
    if !q.has_search() {
        return ("", 0);
    }
    match q.field {
        "content" => (" AND lower(c.content) LIKE lower(?) ESCAPE '!'", 1),
        "nickname" => (" AND lower(u.nickname) LIKE lower(?) ESCAPE '!'", 1),
        _ => (
            " AND (lower(c.content) LIKE lower(?) ESCAPE '!' OR lower(u.nickname) LIKE lower(?) ESCAPE '!')",
            2,
        ),
    }
}

const FROM: &str = "FROM comments c JOIN posts p ON p.id = c.post_id \
     JOIN boards b ON b.id = p.board_id LEFT JOIN users u ON u.id = c.user_id \
     WHERE c.status = ? AND c.deleted_at IS NULL AND p.deleted_at IS NULL";

/// 한 페이지 분량과 전체 건수. 최신 순.
pub async fn list(
    pool: &DbPool,
    status: &str,
    q: &ListQuery,
    per_page: u32,
) -> Result<(Vec<CommentItem>, i64), sqlx::Error> {
    let (cond, n) = filter(q);
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) {FROM}{cond}");
    let mut cq =
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str()))
            .bind(status);
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let sql = format!(
        "SELECT c.id, c.post_id, b.name AS board_name, b.slug, p.title, \
         COALESCE(u.nickname, '') AS nickname, c.content, c.created_at \
         {FROM}{cond} ORDER BY c.id DESC LIMIT ? OFFSET ?"
    );
    let mut rq =
        crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str())).bind(status);
    for _ in 0..n {
        rq = rq.bind(&pattern);
    }
    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let rows = rq
        .bind(i64::from(per_page))
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
    let items = rows
        .into_iter()
        .map(|r| CommentItem {
            id: r.id,
            board_name: r.board_name,
            post_url: format!("/b/{}/{}", r.slug, r.post_id),
            title: r.title,
            nickname: r.nickname,
            content: r.content,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}
