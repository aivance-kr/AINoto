//! 게시판 목록 조회(검색·페이징). 쿼리 빌더가 OR·조인을 지원하지 않아 SQL 을 직접 쓴다.
//! 모든 값은 바인딩하고, LIKE 패턴은 `escape_like` 후 `ESCAPE '\\'` 로 비교한다.

use crate::app::services::board_url::{escape_like, ListQuery};
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 목록 항목 공통 SELECT … JOIN (뒤에 WHERE 를 붙인다)
const SELECT_ITEM: &str = "SELECT p.id, p.title, p.summary, IF(f.path LIKE 'storage/%', CONCAT('/img/', f.id), f.path) AS thumbnail, p.view_count, p.comment_count, \
     p.created_at, COALESCE(u.nickname, '') AS nickname \
     FROM posts p LEFT JOIN users u ON u.id = p.user_id \
     LEFT JOIN files f ON f.id = p.thumbnail_file_id";

#[derive(Debug, FromRow)]
struct Row {
    id: i64,
    title: String,
    summary: String,
    thumbnail: Option<String>,
    view_count: i32,
    comment_count: i32,
    created_at: DateTime<Utc>,
    nickname: String,
}

/// 템플릿에 넘기는 목록 항목 (날짜는 Asia/Seoul 문자열)
#[derive(Debug, Serialize)]
pub struct PostItem {
    pub id: i64,
    pub title: String,
    pub summary: String,
    /// 썸네일 웹 경로 (없으면 None)
    pub thumbnail: Option<String>,
    pub view_count: i32,
    pub comment_count: i32,
    pub created_at: String,
    pub nickname: String,
}

pub fn seoul_datetime(t: DateTime<Utc>, fmt: &str) -> String {
    (t + Duration::hours(9)).format(fmt).to_string()
}

const TAG_EXISTS: &str = "EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
     WHERE pt.post_id = p.id AND t.name LIKE ? ESCAPE '\\\\')";

/// (WHERE 절 조각, 바인딩할 LIKE 패턴 개수)
fn filter(q: &ListQuery) -> (String, usize) {
    if !q.has_search() {
        return (String::new(), 0);
    }
    match q.field {
        "title" => (" AND p.title LIKE ? ESCAPE '\\\\'".into(), 1),
        "content" => (" AND p.content LIKE ? ESCAPE '\\\\'".into(), 1),
        "tag" => (format!(" AND {TAG_EXISTS}"), 1),
        _ => (
            format!(
                " AND (p.title LIKE ? ESCAPE '\\\\' OR p.content LIKE ? ESCAPE '\\\\' OR {TAG_EXISTS})"
            ),
            3,
        ),
    }
}

/// 한 페이지 분량과 전체 건수. `page` 는 호출 전에 전체 페이지 수로 보정하지 않으므로 빈 목록이 될 수 있다.
pub async fn search(
    pool: &DbPool,
    board_id: i64,
    q: &ListQuery,
    per_page: u32,
) -> Result<(Vec<PostItem>, i64), sqlx::Error> {
    let (mut cond, n) = filter(q);
    if !q.has_search() {
        // 공지는 1페이지 상단 고정 영역(`notices`)에서 따로 보여 주므로 일반 목록에서 뺀다.
        cond.push_str(" AND p.is_notice = 0");
    }
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) FROM posts p WHERE p.board_id = ?{cond}");
    let mut cq = sqlx::query_scalar::<_, i64>(&count_sql).bind(board_id);
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let sql =
        format!("{SELECT_ITEM} WHERE p.board_id = ?{cond} ORDER BY p.id DESC LIMIT ? OFFSET ?");
    let mut lq = sqlx::query_as::<_, Row>(&sql).bind(board_id);
    for _ in 0..n {
        lq = lq.bind(&pattern);
    }
    let rows = lq.bind(per_page).bind(offset).fetch_all(pool).await?;
    Ok((rows.into_iter().map(PostItem::from).collect(), total))
}

/// 게시판의 공지글(최신순, 최대 `MAX_NOTICES` 개). 목록 1페이지(검색 아님)에서만 쓴다.
pub async fn notices(pool: &DbPool, board_id: i64) -> Result<Vec<PostItem>, sqlx::Error> {
    let sql = format!(
        "{SELECT_ITEM} WHERE p.board_id = ? AND p.is_notice = 1 ORDER BY p.id DESC LIMIT ?"
    );
    let rows = sqlx::query_as::<_, Row>(&sql)
        .bind(board_id)
        .bind(super::post_write::MAX_NOTICES)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(PostItem::from).collect())
}

impl From<Row> for PostItem {
    fn from(r: Row) -> Self {
        PostItem {
            id: r.id,
            title: r.title,
            summary: r.summary,
            thumbnail: r.thumbnail,
            view_count: r.view_count,
            comment_count: r.comment_count,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d"),
            nickname: r.nickname,
        }
    }
}
