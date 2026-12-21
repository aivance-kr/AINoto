//! 운영자 전체 게시물 통합 조회 (이슈 #126). HTTP 에 의존하지 않는다.
//! 휴지통 글은 `/admin/trash` 에서 관리하므로 목록에서 제외한다. 운영자는 비밀글도 모두 열람한다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::{escape_like, ListQuery};
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 검색 대상: `all`(제목+내용+작성자) | `title` | `content` | `author`(닉네임)
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("title") => "title",
        Some("content") => "content",
        Some("author") => "author",
        _ => "all",
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    board_id: i64,
    board_slug: String,
    board_name: String,
    title: String,
    nickname: String,
    view_count: i32,
    comment_count: i32,
    is_notice: bool,
    is_secret: bool,
    created_at: DateTime<Utc>,
}

/// 템플릿에 넘기는 목록 항목 (날짜는 Asia/Seoul 문자열)
#[derive(Debug, Serialize)]
pub struct PostAdminItem {
    pub id: i64,
    pub board_id: i64,
    pub board_slug: String,
    pub board_name: String,
    pub title: String,
    pub nickname: String,
    pub view_count: i32,
    pub comment_count: i32,
    pub is_notice: bool,
    pub is_secret: bool,
    pub created_at: String,
}

/// 검색 조건 조각(앞에 ` AND ` 가 붙는다)과 바인딩할 LIKE 패턴 개수
fn search_cond(q: &ListQuery) -> (&'static str, usize) {
    if !q.has_search() {
        return ("", 0);
    }
    match q.field {
        "title" => (" AND lower(p.title) LIKE lower(?) ESCAPE '!'", 1),
        "content" => (" AND lower(p.content) LIKE lower(?) ESCAPE '!'", 1),
        "author" => (" AND lower(u.nickname) LIKE lower(?) ESCAPE '!'", 1),
        _ => (
            " AND (lower(p.title) LIKE lower(?) ESCAPE '!' \
             OR lower(p.content) LIKE lower(?) ESCAPE '!' \
             OR lower(u.nickname) LIKE lower(?) ESCAPE '!')",
            3,
        ),
    }
}

const FROM: &str = "FROM posts p JOIN boards b ON b.id = p.board_id \
                    LEFT JOIN users u ON u.id = p.user_id \
                    WHERE p.deleted_at IS NULL";

/// 한 페이지 분량과 전체 건수. 최신 글 순. `board_id` 가 있으면 그 게시판만.
pub async fn list(
    pool: &DbPool,
    q: &ListQuery,
    board_id: Option<i64>,
    per_page: u32,
) -> Result<(Vec<PostAdminItem>, i64), sqlx::Error> {
    let (cond, n) = search_cond(q);
    let board_cond = if board_id.is_some() {
        " AND p.board_id = ?"
    } else {
        ""
    };
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) {FROM}{board_cond}{cond}");
    let mut cq =
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str()));
    if let Some(b) = board_id {
        cq = cq.bind(b);
    }
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let sql = format!(
        "SELECT p.id, p.board_id, b.slug AS board_slug, b.name AS board_name, p.title, \
         COALESCE(u.nickname, '') AS nickname, p.view_count, p.comment_count, \
         p.is_notice, p.is_secret, p.created_at \
         {FROM}{board_cond}{cond} ORDER BY p.id DESC LIMIT ? OFFSET ?"
    );
    let mut rq = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()));
    if let Some(b) = board_id {
        rq = rq.bind(b);
    }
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
        .map(|r| PostAdminItem {
            id: r.id,
            board_id: r.board_id,
            board_slug: r.board_slug,
            board_name: r.board_name,
            title: r.title,
            nickname: r.nickname,
            view_count: r.view_count,
            comment_count: r.comment_count,
            is_notice: r.is_notice,
            is_secret: r.is_secret,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}
