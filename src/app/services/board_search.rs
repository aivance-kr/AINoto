//! 게시판 목록 조회(검색·페이징). 쿼리 빌더가 OR·조인을 지원하지 않아 SQL 을 직접 쓴다.
//! 모든 값은 바인딩하고, LIKE 패턴은 `escape_like` 후 `ESCAPE '!'` 로 비교한다.

use crate::app::services::board_url::{escape_like, ListQuery};
use crate::app::services::policy::{self, Viewer};
use crate::app::services::scheduled_publish;
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 목록 항목 공통 SELECT … JOIN (뒤에 WHERE 를 붙인다)
const SELECT_ITEM: &str = "SELECT p.id, p.title, p.summary, CASE WHEN f.path LIKE 'storage/%' THEN CONCAT('/img/', f.id) ELSE f.path END AS thumbnail, p.view_count, p.comment_count, p.like_count, \
     p.created_at, COALESCE(u.nickname, '') AS nickname, p.is_secret, p.user_id \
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
    like_count: i32,
    created_at: DateTime<Utc>,
    nickname: String,
    is_secret: bool,
    user_id: i64,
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
    pub like_count: i32,
    pub created_at: String,
    pub nickname: String,
    pub is_secret: bool,
    pub user_id: i64,
    /// 열람 권한 없는 비밀글. 제목·요약·썸네일은 가려져 있고 상세 링크를 걸지 않는다.
    pub locked: bool,
}

/// `locked` 항목에 제목 대신 보여 주는 문구
const SECRET_TITLE: &str = "비밀글";

/// 열람자가 볼 수 없는 비밀글을 빼는 (WHERE 절 조각, 바인딩할 작성자 id).
/// 규칙은 `policy::can_read_secret` 과 같아야 한다.
pub(crate) fn secret_filter(viewer: Viewer) -> (&'static str, Option<i64>) {
    match viewer {
        Viewer::Admin(_) => ("", None),
        Viewer::Member(id) => (" AND (p.is_secret = FALSE OR p.user_id = ?)", Some(id)),
        Viewer::Guest => (" AND p.is_secret = FALSE", None),
    }
}

pub fn seoul_datetime(t: DateTime<Utc>, fmt: &str) -> String {
    (t + Duration::hours(9)).format(fmt).to_string()
}

const TAG_EXISTS: &str = "EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
     WHERE pt.post_id = p.id AND lower(t.name) LIKE lower(?) ESCAPE '!')";

/// (WHERE 절 조각, 바인딩할 LIKE 패턴 개수)
fn filter(q: &ListQuery) -> (String, usize) {
    if !q.has_search() {
        return (String::new(), 0);
    }
    match q.field {
        "title" => (" AND lower(p.title) LIKE lower(?) ESCAPE '!'".into(), 1),
        "content" => (" AND lower(p.content) LIKE lower(?) ESCAPE '!'".into(), 1),
        "tag" => (format!(" AND {TAG_EXISTS}"), 1),
        _ => (
            format!(
                " AND (lower(p.title) LIKE lower(?) ESCAPE '!' OR lower(p.content) LIKE lower(?) ESCAPE '!' OR {TAG_EXISTS})"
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
    viewer: Viewer,
) -> Result<(Vec<PostItem>, i64), sqlx::Error> {
    let (mut cond, n) = filter(q);
    // 검색 결과·건수에서는 비밀글을 아예 뺀다(매칭 여부만으로 내용이 드러난다).
    // 일반 목록에는 행을 남기고 `PostItem` 에서 가린다.
    let (secret, owner) = if q.has_search() {
        secret_filter(viewer)
    } else {
        ("", None)
    };
    cond.push_str(secret);
    // 예약 발행 전 글은 작성자·운영자 외에는 목록에서 존재 자체를 숨긴다(이슈 #134)
    cond.push_str(&scheduled_publish::viewer_filter("p", viewer));
    cond.push_str(" AND p.deleted_at IS NULL");
    if !q.has_search() {
        // 공지는 1페이지 상단 고정 영역(`notices`)에서 따로 보여 주므로 일반 목록에서 뺀다.
        cond.push_str(" AND p.is_notice = FALSE");
    }
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) FROM posts p WHERE p.board_id = ?{cond}");
    let mut cq = crate::framework::dialect::query_scalar::<i64>(&count_sql).bind(board_id);
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    if let Some(id) = owner {
        cq = cq.bind(id);
    }
    let total = cq.fetch_one(pool).await?;

    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let sql =
        format!("{SELECT_ITEM} WHERE p.board_id = ?{cond} ORDER BY p.id DESC LIMIT ? OFFSET ?");
    let mut lq = crate::framework::dialect::query_as::<Row>(&sql).bind(board_id);
    for _ in 0..n {
        lq = lq.bind(&pattern);
    }
    if let Some(id) = owner {
        lq = lq.bind(id);
    }
    let rows = lq
        .bind(i64::from(per_page))
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
    let items = rows.into_iter().map(|r| PostItem::new(r, viewer)).collect();
    Ok((items, total))
}

/// 게시판의 공지글(최신순, 최대 `MAX_NOTICES` 개). 목록 1페이지(검색 아님)에서만 쓴다.
/// 열람 권한 없는 비밀 공지는 포함하지 않는다.
pub async fn notices(
    pool: &DbPool,
    board_id: i64,
    viewer: Viewer,
) -> Result<Vec<PostItem>, sqlx::Error> {
    let (secret, owner) = secret_filter(viewer);
    let sql = format!(
        "{SELECT_ITEM} WHERE p.board_id = ? AND p.is_notice = TRUE AND p.deleted_at IS NULL{secret}{} \
         ORDER BY p.id DESC LIMIT ?",
        scheduled_publish::viewer_filter("p", viewer)
    );
    let mut q = crate::framework::dialect::query_as::<Row>(&sql).bind(board_id);
    if let Some(id) = owner {
        q = q.bind(id);
    }
    let rows = q
        .bind(super::post_write::MAX_NOTICES)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|r| PostItem::new(r, viewer)).collect())
}

impl PostItem {
    fn new(r: Row, viewer: Viewer) -> Self {
        let locked = !policy::can_read_secret(r.is_secret, r.user_id, viewer);
        let (title, summary, thumbnail) = if locked {
            (SECRET_TITLE.to_string(), String::new(), None)
        } else {
            (r.title, r.summary, r.thumbnail)
        };
        PostItem {
            id: r.id,
            title,
            summary,
            thumbnail,
            view_count: r.view_count,
            comment_count: r.comment_count,
            like_count: r.like_count,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d"),
            nickname: r.nickname,
            is_secret: r.is_secret,
            user_id: r.user_id,
            locked,
        }
    }
}
