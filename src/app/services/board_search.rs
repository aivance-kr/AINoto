//! 게시판 목록 조회(검색·페이징). 쿼리 빌더가 OR·조인을 지원하지 않아 SQL 을 직접 쓴다.
//! 모든 값은 바인딩하고, LIKE 패턴은 `escape_like` 후 `ESCAPE '!'` 로 비교한다.

use crate::app::services::board_url::{escape_like, ListQuery};
use crate::app::services::db_compat::db_time;
use crate::app::services::policy::{self, Viewer};
use crate::app::services::scheduled_publish::{self, published_cond};
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// 목록 항목 공통 SELECT … JOIN (뒤에 WHERE 를 붙인다)
const SELECT_ITEM: &str = "SELECT p.id, p.title, p.summary, CASE WHEN f.path LIKE 'storage/%' THEN CONCAT('/img/', f.id) ELSE f.path END AS thumbnail, p.view_count, p.comment_count, p.like_count, \
     p.created_at, COALESCE(u.nickname, '') AS nickname, p.is_secret, p.user_id \
     FROM posts p LEFT JOIN users u ON u.id = p.user_id \
     LEFT JOIN files f ON f.id = p.thumbnail_file_id";

/// FAQ 스킨 전용 SELECT: `SELECT_ITEM` 과 컬럼 목록이 같고 `p.content` 만 끝에 더한다.
/// 컬럼을 바꾸면 `SELECT_ITEM`·`Row` 와 함께 고친다. 목록·공지 외 경로(인기글·관련 글·아카이브)는 쓰지 않는다.
const SELECT_ITEM_WITH_CONTENT: &str = "SELECT p.id, p.title, p.summary, CASE WHEN f.path LIKE 'storage/%' THEN CONCAT('/img/', f.id) ELSE f.path END AS thumbnail, p.view_count, p.comment_count, p.like_count, \
     p.created_at, COALESCE(u.nickname, '') AS nickname, p.is_secret, p.user_id, p.content \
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

/// `Row` + 본문 (FAQ 스킨 전용)
#[derive(Debug, FromRow)]
struct RowWithContent {
    #[sqlx(flatten)]
    row: Row,
    content: String,
}

/// 템플릿에 넘기는 목록 항목 (날짜는 Asia/Seoul 문자열)
#[derive(Debug, Serialize, Deserialize)]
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
    /// 정화된 본문 HTML. FAQ 스킨 경로에서만 채워지고, 그 외 경로·`locked` 항목은 빈 문자열이다.
    /// 구버전 캐시(인기글) JSON 에 없는 필드라 `default` 로 흡수한다.
    #[serde(default)]
    pub content_html: String,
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

/// 대소문자 무시 LIKE. MySQL/MariaDB 기본 콜레이션(`*_ci`)은 이미 무시하므로 `LIKE`, PostgreSQL 은 `ILIKE`.
/// SQLite 의 `LIKE` 는 ASCII 영문자만 대소문자를 무시한다(한글 검색에는 차이가 없다).
/// `lower()` 로 감싸면 행마다 변환 비용이 들어 검색이 느려진다(이슈 #278).
#[cfg(not(feature = "postgres"))]
macro_rules! like_ci {
    () => {
        "LIKE"
    };
}
#[cfg(feature = "postgres")]
macro_rules! like_ci {
    () => {
        "ILIKE"
    };
}

const TAG_EXISTS: &str = concat!(
    "EXISTS (SELECT 1 FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
     WHERE pt.post_id = p.id AND t.name ",
    like_ci!(),
    " ? ESCAPE '!')"
);
const TITLE_LIKE: &str = concat!("p.title ", like_ci!(), " ? ESCAPE '!'");
const CONTENT_LIKE: &str = concat!("p.content ", like_ci!(), " ? ESCAPE '!'");

/// 바인딩 값. 조건 조각마다 값을 순서대로 모아 두고 마지막에 한 번에 바인딩한다.
enum Arg {
    Text(String),
    Id(i64),
}

macro_rules! bind_args {
    ($q:expr, $args:expr) => {{
        let mut q = $q;
        for a in $args {
            q = match a {
                Arg::Text(s) => q.bind(s.as_str()),
                Arg::Id(i) => q.bind(*i),
            };
        }
        q
    }};
}

/// 제목·본문 검색에 쓸 수 있는 인덱스(이슈 #279).
#[derive(Clone, Copy, Debug, PartialEq)]
enum TextIndex {
    /// 인덱스 없음(MariaDB 등): LIKE 만 쓴다.
    None,
    /// MySQL FULLTEXT ngram `ft_posts_search (title, content)`. 값은 `ngram_token_size`.
    #[cfg_attr(not(feature = "mysql"), allow(dead_code))]
    Fulltext(usize),
    /// PostgreSQL pg_trgm GIN. ILIKE 가 그대로 인덱스를 쓴다.
    #[cfg_attr(not(feature = "postgres"), allow(dead_code))]
    Trigram,
}

/// PostgreSQL 은 마이그레이션이 항상 trigram 인덱스를 만든다.
#[cfg(feature = "postgres")]
async fn text_index(_pool: &DbPool) -> TextIndex {
    TextIndex::Trigram
}

/// SQLite 는 검색 인덱스 없이 LIKE 로 순차 검색한다.
#[cfg(feature = "sqlite")]
async fn text_index(_pool: &DbPool) -> TextIndex {
    TextIndex::None
}

/// MySQL/MariaDB 는 같은 마이그레이션을 쓰지만 MariaDB 에는 ngram 파서가 없어 인덱스가 없을 수 있다.
/// 인덱스 유무와 `ngram_token_size` 를 처음 한 번 확인해 둔다(조회 실패는 LIKE 로 폴백).
#[cfg(feature = "mysql")]
async fn text_index(pool: &DbPool) -> TextIndex {
    static CACHE: tokio::sync::OnceCell<TextIndex> = tokio::sync::OnceCell::const_new();
    *CACHE
        .get_or_init(|| async {
            let found: Result<i64, sqlx::Error> = crate::framework::dialect::query_scalar(
                "SELECT COUNT(*) FROM information_schema.statistics \
                 WHERE table_schema = DATABASE() AND table_name = 'posts' \
                 AND index_name = 'ft_posts_search'",
            )
            .fetch_one(pool)
            .await;
            match found {
                Ok(0) => TextIndex::None,
                Ok(_) => {
                    match crate::framework::dialect::query_scalar::<i64>(
                        "SELECT CAST(@@ngram_token_size AS SIGNED)",
                    )
                    .fetch_one(pool)
                    .await
                    {
                        Ok(n) => TextIndex::Fulltext(n.max(1) as usize),
                        Err(e) => {
                            tracing::warn!(error = %e, "ngram_token_size 조회 실패, 검색은 LIKE 로 동작");
                            TextIndex::None
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "검색 인덱스 확인 실패, 검색은 LIKE 로 동작");
                    TextIndex::None
                }
            }
        })
        .await
}

#[cfg(test)]
pub async fn text_index_for_test(pool: &DbPool) -> &'static str {
    match text_index(pool).await {
        TextIndex::None => "none",
        TextIndex::Fulltext(_) => "fulltext",
        TextIndex::Trigram => "trigram",
    }
}

/// 검색어 → FULLTEXT BOOLEAN MODE 질의(`+"단어" +"단어"`). 인덱스로 후보만 좁히고 LIKE 로 다시 확인하므로
/// 인덱스가 놓치는 단어만 빼면 된다: 글자·숫자로만 된 `min` 글자 이상 단어만 쓴다
/// (기호는 ngram 이 단어를 끊고, 짧은 단어는 토큰이 없다). 쓸 단어가 없으면 `None`(LIKE 만).
fn fulltext_terms(q: &str, min: usize) -> Option<String> {
    let terms: Vec<String> = q
        .split_whitespace()
        .filter(|w| w.chars().count() >= min && w.chars().all(char::is_alphanumeric))
        .map(|w| format!("+\"{w}\""))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// pg_trgm 은 패턴에 3글자 이상 단어가 있어야 인덱스를 쓴다. 없으면 기존 OR 조건이 낫다
/// (자주 나오는 짧은 검색어는 최신순으로 훑다 한 페이지를 채우면 멈춘다).
fn trigram_usable(q: &str) -> bool {
    q.split_whitespace()
        .any(|w| w.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
}

/// 검색 조건. `union` 이면 `cond` 는 제목·본문 조건이고 태그 조건과 UNION 으로 합친다.
struct SearchCond {
    cond: String,
    args: Vec<Arg>,
    union: bool,
}

/// 검색어 조건(WHERE 절 조각과 바인딩 값). 인덱스를 쓸 수 있으면 그 조건을 앞세운다.
fn filter(q: &ListQuery, idx: TextIndex, pattern: &str) -> SearchCond {
    let like = |n: usize| (0..n).map(|_| Arg::Text(pattern.to_string())).collect();
    if !q.has_search() {
        return SearchCond {
            cond: String::new(),
            args: Vec::new(),
            union: false,
        };
    }
    // FULLTEXT 는 (title, content) 인덱스 하나라 필드 검색도 이 인덱스로 좁힌 뒤 해당 컬럼 LIKE 로 거른다.
    let ft = match idx {
        TextIndex::Fulltext(min) => fulltext_terms(&q.q, min),
        _ => None,
    };
    let indexed = ft.is_some() || (idx == TextIndex::Trigram && trigram_usable(&q.q));
    let (text, n) = match q.field {
        "title" => (TITLE_LIKE.to_string(), 1),
        "content" => (CONTENT_LIKE.to_string(), 1),
        "tag" => {
            return SearchCond {
                cond: format!(" AND {TAG_EXISTS}"),
                args: like(1),
                union: false,
            }
        }
        _ if indexed => (format!("({TITLE_LIKE} OR {CONTENT_LIKE})"), 2),
        _ => {
            return SearchCond {
                cond: format!(" AND ({TITLE_LIKE} OR {CONTENT_LIKE} OR {TAG_EXISTS})"),
                args: like(3),
                union: false,
            }
        }
    };
    let union = q.field == "all";
    match ft {
        Some(terms) => {
            let mut args = vec![Arg::Text(terms)];
            args.extend(like(n));
            SearchCond {
                cond: format!(
                    " AND MATCH (p.title, p.content) AGAINST (? IN BOOLEAN MODE) AND {text}"
                ),
                args,
                union,
            }
        }
        None => SearchCond {
            cond: format!(" AND {text}"),
            args: like(n),
            union,
        },
    }
}

/// 한 페이지 분량과 전체 건수. `page` 는 호출 전에 전체 페이지 수로 보정하지 않으므로 빈 목록이 될 수 있다.
pub async fn search(
    pool: &DbPool,
    board_id: i64,
    q: &ListQuery,
    per_page: u32,
    viewer: Viewer,
    include_content: bool,
) -> Result<(Vec<PostItem>, i64), sqlx::Error> {
    let pattern = format!("%{}%", escape_like(&q.q));
    let idx = if q.has_search() {
        text_index(pool).await
    } else {
        TextIndex::None
    };
    let search = filter(q, idx, &pattern);

    // 열람 조건(검색 조건 뒤에 붙는다). UNION 이면 양쪽에 똑같이 붙인다.
    // 검색 결과·건수에서는 비밀글을 아예 뺀다(매칭 여부만으로 내용이 드러난다).
    // 일반 목록에는 행을 남기고 `PostItem` 에서 가린다.
    let (secret, owner) = if q.has_search() {
        secret_filter(viewer)
    } else {
        ("", None)
    };
    let mut vis = secret.to_string();
    // 예약 발행 전 글은 작성자·운영자 외에는 목록에서 존재 자체를 숨긴다(이슈 #134)
    vis.push_str(&scheduled_publish::viewer_filter("p", viewer));
    vis.push_str(" AND p.deleted_at IS NULL");
    if !q.has_search() {
        // 공지는 1페이지 상단 고정 영역(`notices`)에서 따로 보여 주므로 일반 목록에서 뺀다.
        vis.push_str(" AND p.is_notice = FALSE");
    }
    let mut args = vec![Arg::Id(board_id)];
    args.extend(search.args);
    args.extend(owner.map(Arg::Id));

    // 전체 필드 검색에 인덱스를 쓸 때는 제목·본문 조건과 태그 조건을 UNION 으로 나눈다(이슈 #279).
    // OR 로 묶으면 인덱스를 못 타고 게시판 글을 전부 훑는다.
    let (src, order, count_sql) = if search.union {
        args.push(Arg::Id(board_id));
        args.push(Arg::Text(pattern.clone()));
        args.extend(owner.map(Arg::Id));
        let u = format!(
            "SELECT p.id FROM posts p WHERE p.board_id = ?{}{vis} \
             UNION SELECT p.id FROM posts p WHERE p.board_id = ? AND {TAG_EXISTS}{vis}",
            search.cond
        );
        (
            format!("SELECT u.id FROM ({u}) u"),
            "u.id",
            format!("SELECT COUNT(*) FROM ({u}) u"),
        )
    } else {
        let w = format!("FROM posts p WHERE p.board_id = ?{}{vis}", search.cond);
        (
            format!("SELECT p.id {w}"),
            "p.id",
            format!("SELECT COUNT(*) {w}"),
        )
    };

    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let select = if include_content {
        SELECT_ITEM_WITH_CONTENT
    } else {
        SELECT_ITEM
    };
    // 지연 조인(이슈 #274): 한 페이지 id 만 인덱스로 먼저 고른 뒤 그 행에만 작성자·썸네일을 붙인다.
    // 한 번에 조인하면 옵티마이저가 해시 조인 + 전체 정렬을 골라 1페이지도 글 수에 비례해 느려지고,
    // 깊은 페이지는 건너뛰는 행까지 본문을 읽는다.
    let sql = format!(
        "{select} JOIN ({src} ORDER BY {order} DESC LIMIT ? OFFSET ?) pg ON pg.id = p.id \
         ORDER BY p.id DESC"
    );
    let items: Vec<PostItem> = if include_content {
        let lq = bind_args!(
            crate::framework::dialect::query_as::<RowWithContent>(sqlx::AssertSqlSafe(
                sql.as_str()
            )),
            &args
        );
        let rows = lq
            .bind(i64::from(per_page))
            .bind(offset as i64)
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(|r| PostItem::new(r.row, Some(r.content), viewer))
            .collect()
    } else {
        let lq = bind_args!(
            crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str())),
            &args
        );
        let rows = lq
            .bind(i64::from(per_page))
            .bind(offset as i64)
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(|r| PostItem::new(r, None, viewer))
            .collect()
    };

    // COUNT 생략(이슈 #278): 목록이 한 페이지보다 적게 왔으면 여기가 마지막 페이지라 건수가 정해진다.
    // 단 빈 목록이 2페이지 이후면 끝을 넘어선 것이라 실제 건수를 모르므로 COUNT 로 되돌린다.
    let len = items.len() as u64;
    if len < u64::from(per_page) && (len > 0 || offset == 0) {
        return Ok((items, (offset + len) as i64));
    }
    let cq = bind_args!(
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str())),
        &args
    );
    let total = cq.fetch_one(pool).await?;
    Ok((items, total))
}

/// 게시판의 공지글(최신순, 최대 `MAX_NOTICES` 개). 목록 1페이지(검색 아님)에서만 쓴다.
/// 열람 권한 없는 비밀 공지는 포함하지 않는다.
pub async fn notices(
    pool: &DbPool,
    board_id: i64,
    viewer: Viewer,
    include_content: bool,
) -> Result<Vec<PostItem>, sqlx::Error> {
    let (secret, owner) = secret_filter(viewer);
    let select = if include_content {
        SELECT_ITEM_WITH_CONTENT
    } else {
        SELECT_ITEM
    };
    let sql = format!(
        "{select} WHERE p.board_id = ? AND p.is_notice = TRUE AND p.deleted_at IS NULL{secret}{} \
         ORDER BY p.id DESC LIMIT ?",
        scheduled_publish::viewer_filter("p", viewer)
    );
    if include_content {
        let mut q = crate::framework::dialect::query_as::<RowWithContent>(sqlx::AssertSqlSafe(
            sql.as_str(),
        ))
        .bind(board_id);
        if let Some(id) = owner {
            q = q.bind(id);
        }
        let rows = q
            .bind(super::post_write::MAX_NOTICES)
            .fetch_all(pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PostItem::new(r.row, Some(r.content), viewer))
            .collect())
    } else {
        let mut q = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(board_id);
        if let Some(id) = owner {
            q = q.bind(id);
        }
        let rows = q
            .bind(super::post_write::MAX_NOTICES)
            .fetch_all(pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|r| PostItem::new(r, None, viewer))
            .collect())
    }
}

impl PostItem {
    /// `content` 는 FAQ 경로에서만 넘긴다. 비밀글 `locked` 이면 비우고, 아니면 상세 화면과 같이 렌더 시점에 정화한다.
    fn new(r: Row, content: Option<String>, viewer: Viewer) -> Self {
        let locked = !policy::can_read_secret(r.is_secret, r.user_id, viewer);
        let (title, summary, thumbnail) = if locked {
            (SECRET_TITLE.to_string(), String::new(), None)
        } else {
            (r.title, r.summary, r.thumbnail)
        };
        let content_html = match content {
            Some(c) if !locked => super::html_sanitizer::sanitize(&c),
            _ => String::new(),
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
            content_html,
        }
    }
}

// ── 인기글 · 관련 글 · 월별 아카이브 · 태그 (이슈 #137) ─────────────────────────────

/// 인기글 개수
pub const POPULAR_LIMIT: i64 = 10;
/// 관련 글 개수
pub const RELATED_LIMIT: i64 = 5;
/// 인기글·월 목록 캐시 TTL(초)
const CACHE_TTL: u64 = 900;
/// 월 목록을 거슬러 올라가는 최대 개월 수
const MAX_ARCHIVE_MONTHS: usize = 60;
/// 공감 1개 = 조회 10회
const LIKE_WEIGHT: i32 = 10;

/// 열람자와 무관하게 공개된 글만(비밀글·휴지통·예약 전 글 제외). 캐시해도 열람자별로 달라지지 않는다.
fn public_cond() -> String {
    format!(
        " AND p.is_secret = FALSE AND p.deleted_at IS NULL AND {}",
        published_cond("p")
    )
}

fn popular_key(board_id: i64) -> String {
    format!("popular:{board_id}")
}

fn months_key(board_id: i64) -> String {
    format!("archive_months:{board_id}")
}

/// 글 작성·수정·삭제·공감 뒤 이 게시판의 인기글·월 목록 캐시와 홈(글 수·최신글) 캐시를 비운다.
/// 실패해도 TTL 만료에 맡긴다.
pub async fn forget_board_caches(ctx: &crate::framework::core::Ctx, board_id: i64) {
    crate::app::services::home_feed::invalidate(&ctx.cache).await;
    for key in [popular_key(board_id), months_key(board_id)] {
        if let Err(e) = ctx.cache.forget(&key).await {
            tracing::warn!(key, error = %e, "게시판 캐시 무효화 실패");
        }
    }
}

/// 게시판 인기글 상위 `POPULAR_LIMIT` 개. 정렬은 `view_count + like_count * 10`(15분 캐시).
pub async fn popular_cached(
    ctx: &crate::framework::core::Ctx,
    board_id: i64,
) -> Result<Vec<PostItem>, crate::framework::core::AppError> {
    ctx.cache
        .remember(&popular_key(board_id), CACHE_TTL, || async {
            Ok::<_, crate::framework::core::AppError>(popular(&ctx.db, board_id).await?)
        })
        .await
}

async fn popular(pool: &DbPool, board_id: i64) -> Result<Vec<PostItem>, sqlx::Error> {
    let sql = format!(
        "{SELECT_ITEM} WHERE p.board_id = ?{} \
         ORDER BY (p.view_count + p.like_count * {LIKE_WEIGHT}) DESC, p.id DESC LIMIT ?",
        public_cond()
    );
    let rows = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(board_id)
        .bind(POPULAR_LIMIT)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| PostItem::new(r, None, Viewer::Guest))
        .collect())
}

/// 현재 글과 태그를 공유하는 같은 게시판의 공개 글. 공유 태그가 많은 순, 같으면 최신순.
pub async fn related(
    pool: &DbPool,
    board_id: i64,
    post_id: i64,
) -> Result<Vec<PostItem>, sqlx::Error> {
    let sql = format!(
        "SELECT pt.post_id FROM post_tags pt JOIN posts p ON p.id = pt.post_id \
         WHERE p.board_id = ? AND p.id <> ? \
         AND pt.tag_id IN (SELECT tag_id FROM post_tags WHERE post_id = ?){} \
         GROUP BY pt.post_id ORDER BY COUNT(*) DESC, pt.post_id DESC LIMIT ?",
        public_cond()
    );
    let ids: Vec<i64> = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(board_id)
        .bind(post_id)
        .bind(post_id)
        .bind(RELATED_LIMIT)
        .fetch_all(pool)
        .await?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // ids 는 DB 가 돌려준 정수라 SQL 에 직접 써도 안전하다
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let rows = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(format!(
        "{SELECT_ITEM} WHERE p.id IN ({list})"
    )))
    .fetch_all(pool)
    .await?;
    let mut items: Vec<(usize, PostItem)> = rows
        .into_iter()
        .filter_map(|r| {
            let pos = ids.iter().position(|i| *i == r.id)?;
            Some((pos, PostItem::new(r, None, Viewer::Guest)))
        })
        .collect();
    items.sort_by_key(|(pos, _)| *pos);
    Ok(items.into_iter().map(|(_, i)| i).collect())
}

/// 아카이브 월(서울 기준). `YYYY-MM` 만 받는다(4자리 연도, 월 01–12).
pub fn parse_ym(s: &str) -> Option<(i32, u32)> {
    let b = s.as_bytes();
    if b.len() != 7
        || b[4] != b'-'
        || !b[..4].iter().all(u8::is_ascii_digit)
        || !b[5..].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = s[..4].parse().ok()?;
    let month: u32 = s[5..].parse().ok()?;
    ((1970..=2999).contains(&year) && (1..=12).contains(&month)).then_some((year, month))
}

/// 서울 기준 그 달의 [시작, 다음 달 시작) 을 UTC 로. SQL 날짜 함수는 DB 마다 달라 범위로 바인딩한다.
fn month_range(year: i32, month: u32) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    use chrono::NaiveDate;
    let start = NaiveDate::from_ymd_opt(year, month, 1)?.and_hms_opt(0, 0, 0)?;
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = NaiveDate::from_ymd_opt(ny, nm, 1)?.and_hms_opt(0, 0, 0)?;
    let off = Duration::hours(9);
    Some(((start - off).and_utc(), (end - off).and_utc()))
}

/// 한 달 분량(최신순)과 전체 건수. 비밀글은 행을 남기고 가린다(일반 목록과 같다).
pub async fn archive(
    pool: &DbPool,
    board_id: i64,
    ym: (i32, u32),
    page: u32,
    per_page: u32,
    viewer: Viewer,
) -> Result<(Vec<PostItem>, i64), sqlx::Error> {
    let Some((from, to)) = month_range(ym.0, ym.1) else {
        return Ok((Vec::new(), 0));
    };
    let cond = format!(
        " AND p.created_at >= ? AND p.created_at < ? AND p.deleted_at IS NULL{}",
        scheduled_publish::viewer_filter("p", viewer)
    );
    let total: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM posts p WHERE p.board_id = ?{cond}"
    )))
    .bind(board_id)
    .bind(db_time(from))
    .bind(db_time(to))
    .fetch_one(pool)
    .await?;
    let offset = u64::from(page.max(1) - 1) * u64::from(per_page);
    let rows = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(format!(
        "{SELECT_ITEM} WHERE p.board_id = ?{cond} ORDER BY p.id DESC LIMIT ? OFFSET ?"
    )))
    .bind(board_id)
    .bind(db_time(from))
    .bind(db_time(to))
    .bind(i64::from(per_page))
    .bind(offset as i64)
    .fetch_all(pool)
    .await?;
    Ok((
        rows.into_iter()
            .map(|r| PostItem::new(r, None, viewer))
            .collect(),
        total,
    ))
}

/// 월 목록 한 줄
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveMonth {
    /// `YYYY-MM`
    pub ym: String,
    pub count: i64,
}

/// 공개 글이 있는 달(최신순, 최대 `MAX_ARCHIVE_MONTHS` 개월 전까지). 15분 캐시.
pub async fn months_cached(
    ctx: &crate::framework::core::Ctx,
    board_id: i64,
) -> Result<Vec<ArchiveMonth>, crate::framework::core::AppError> {
    ctx.cache
        .remember(&months_key(board_id), CACHE_TTL, || async {
            Ok::<_, crate::framework::core::AppError>(months(&ctx.db, board_id).await?)
        })
        .await
}

async fn months(pool: &DbPool, board_id: i64) -> Result<Vec<ArchiveMonth>, sqlx::Error> {
    use chrono::Datelike;
    let oldest: Option<DateTime<Utc>> =
        crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT MIN(p.created_at) FROM posts p WHERE p.board_id = ?{}",
            public_cond()
        )))
        .bind(board_id)
        .fetch_one(pool)
        .await?;
    let Some(oldest) = oldest else {
        return Ok(Vec::new());
    };
    let oldest = oldest + Duration::hours(9);
    let now = Utc::now() + Duration::hours(9);
    let (mut y, mut m) = (now.year(), now.month());
    let mut out = Vec::new();
    for _ in 0..MAX_ARCHIVE_MONTHS {
        if (y, m) < (oldest.year(), oldest.month()) {
            break;
        }
        if let Some((from, to)) = month_range(y, m) {
            let count: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM posts p WHERE p.board_id = ? \
                 AND p.created_at >= ? AND p.created_at < ?{}",
                public_cond()
            )))
            .bind(board_id)
            .bind(db_time(from))
            .bind(db_time(to))
            .fetch_one(pool)
            .await?;
            if count > 0 {
                out.push(ArchiveMonth {
                    ym: format!("{y:04}-{m:02}"),
                    count,
                });
            }
        }
        if m == 1 {
            (y, m) = (y - 1, 12);
        } else {
            m -= 1;
        }
    }
    Ok(out)
}

/// 태그와 그 태그가 달린 공개 글 수
#[derive(Debug, Serialize, FromRow)]
pub struct TagCount {
    pub name: String,
    pub count: i64,
}

/// 게시판의 태그별 공개 글 수(많은 순, 같으면 이름순)
pub async fn tag_counts(pool: &DbPool, board_id: i64) -> Result<Vec<TagCount>, sqlx::Error> {
    let sql = format!(
        "SELECT t.name AS name, COUNT(*) AS count FROM tags t \
         JOIN post_tags pt ON pt.tag_id = t.id JOIN posts p ON p.id = pt.post_id \
         WHERE p.board_id = ?{} GROUP BY t.id, t.name ORDER BY count DESC, t.name",
        public_cond()
    );
    crate::framework::dialect::query_as::<TagCount>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(board_id)
        .fetch_all(pool)
        .await
}

#[cfg(test)]
pub async fn months_for_test(pool: &DbPool, board_id: i64) -> Vec<ArchiveMonth> {
    months(pool, board_id).await.unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fulltext_terms_keep_only_words_the_index_can_find() {
        assert_eq!(fulltext_terms("알파", 2).as_deref(), Some("+\"알파\""));
        assert_eq!(
            fulltext_terms("big  data", 2).as_deref(),
            Some("+\"big\" +\"data\"")
        );
        // 짧은 단어·기호가 든 단어는 빼고, 남는 게 없으면 None(LIKE 만)
        assert_eq!(
            fulltext_terms("a platform", 2).as_deref(),
            Some("+\"platform\"")
        );
        assert_eq!(fulltext_terms("C++ 언어", 2).as_deref(), Some("+\"언어\""));
        assert_eq!(fulltext_terms("공", 2), None);
        assert_eq!(fulltext_terms("say\"hi\" -x +y", 2), None);
        assert_eq!(fulltext_terms("알파", 3), None);
    }

    #[test]
    fn trigram_needs_a_three_letter_word() {
        assert!(trigram_usable("줄리엣"));
        assert!(trigram_usable("a data"));
        assert!(!trigram_usable("알파"));
        assert!(!trigram_usable("a b"));
    }
}
