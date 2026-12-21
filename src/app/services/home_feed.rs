//! 홈 화면용 데이터(#258): 게시판 카드(글 개수)와 최신글 행(게시판명·작성자·날짜).
//! 공개 범위 판정은 글 목록과 같다: 게시판은 `policy::can_read`, 비밀글은 `secret_filter`,
//! 예약 발행은 `scheduled_publish::viewer_filter`.

use crate::app::models::board::Board;
use crate::app::services::board_search::{secret_filter, seoul_datetime};
use crate::app::services::policy::{self, Viewer};
use crate::framework::cache::Cache;
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 게시판별 글 수 캐시 TTL(초). 대용량에서 COUNT 가 요청마다 돌지 않게 한다(#283).
const COUNT_TTL: u64 = 60;

/// 홈에 보일 최신글 개수
pub const FEED_LIMIT: i64 = 8;

#[derive(Debug, Serialize)]
pub struct BoardCard {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// 열람자가 볼 수 있는 글 수. 읽기 권한이 없는 게시판은 `None`(개수 숨김)
    pub post_count: Option<i64>,
}

#[derive(Debug, Serialize, serde::Deserialize, FromRow)]
pub struct FeedPost {
    pub id: i64,
    pub title: String,
    pub board_slug: String,
    pub board_name: String,
    pub nickname: String,
    #[serde(skip)]
    pub created_at: DateTime<Utc>,
    #[sqlx(skip)]
    pub date: String,
}

/// `boards`(목록 열람 가능한 게시판)에 대한 카드와, 읽을 수 있는 게시판의 최신글.
pub async fn load(
    pool: &DbPool,
    cache: &Cache,
    viewer: Viewer,
    boards: &[Board],
) -> Result<(Vec<BoardCard>, Vec<FeedPost>), sqlx::Error> {
    let readable: Vec<i64> = boards
        .iter()
        .filter(|b| policy::can_read(b, viewer))
        .map(|b| b.id)
        .collect();
    if readable.is_empty() {
        return Ok((cards(boards, &[]), Vec::new()));
    }
    let marks = vec!["?"; readable.len()].join(",");
    let (secret, owner) = secret_filter(viewer);
    let vis = crate::app::services::scheduled_publish::viewer_filter("p", viewer);

    let counts = counts_cached(pool, cache, viewer, &readable, &marks, secret, owner, &vis).await?;

    let feed = feed_cached(pool, cache, viewer, &readable, &marks, secret, owner, &vis).await?;
    Ok((cards_with(boards, &readable, &counts), feed))
}

const GEN_KEY: &str = "home_gen";

/// 홈 캐시 세대. 글 작성·수정·삭제 때 올려 이전 세대 키를 한꺼번에 무효화한다. 읽기 실패는 0.
async fn generation(cache: &Cache) -> i64 {
    cache.get::<i64>(GEN_KEY).await.ok().flatten().unwrap_or(0)
}

/// 홈 캐시 무효화(#283). 실패해도 TTL 만료에 맡긴다.
pub async fn invalidate(cache: &Cache) {
    if let Err(e) = cache.incr(GEN_KEY, 1, 0).await {
        tracing::warn!(error = %e, "홈 캐시 무효화 실패");
    }
}

/// 캐시 키: 세대 + 열람자(비밀글·예약발행 조건이 열람자별) + 읽을 수 있는 게시판 집합.
fn cache_key(prefix: &str, gen: i64, viewer: Viewer, readable: &[i64]) -> String {
    let who = match viewer {
        Viewer::Guest => "g".to_string(),
        Viewer::Member(id) => format!("m{id}"),
        Viewer::Admin(_) => "a".to_string(),
    };
    let ids: Vec<String> = readable.iter().map(i64::to_string).collect();
    format!("{prefix}:{gen}:{who}:{}", ids.join(","))
}

/// 게시판별 글 수. 짧은 TTL 캐시이며 캐시 오류는 무시하고 DB 로 대체한다.
#[allow(clippy::too_many_arguments)]
async fn counts_cached(
    pool: &DbPool,
    cache: &Cache,
    viewer: Viewer,
    readable: &[i64],
    marks: &str,
    secret: &str,
    owner: Option<i64>,
    vis: &str,
) -> Result<Vec<(i64, i64)>, sqlx::Error> {
    let key = cache_key("home_counts", generation(cache).await, viewer, readable);
    if let Ok(Some(hit)) = cache.get::<Vec<(i64, i64)>>(&key).await {
        return Ok(hit);
    }
    let count_sql = format!(
        "SELECT p.board_id, COUNT(*) FROM posts p \
         WHERE p.board_id IN ({marks}) AND p.deleted_at IS NULL{secret}{vis} GROUP BY p.board_id"
    );
    let mut cq =
        crate::framework::dialect::query_as::<(i64, i64)>(sqlx::AssertSqlSafe(count_sql.as_str()));
    for id in readable {
        cq = cq.bind(id);
    }
    if let Some(id) = owner {
        cq = cq.bind(id);
    }
    let counts = cq.fetch_all(pool).await?;
    if let Err(e) = cache.set(&key, &counts, COUNT_TTL).await {
        tracing::warn!(key, error = %e, "홈 글 수 캐시 저장 실패");
    }
    Ok(counts)
}

/// 최신글 행. 글 수와 같은 키 규칙·TTL 로 캐시한다.
#[allow(clippy::too_many_arguments)]
async fn feed_cached(
    pool: &DbPool,
    cache: &Cache,
    viewer: Viewer,
    readable: &[i64],
    marks: &str,
    secret: &str,
    owner: Option<i64>,
    vis: &str,
) -> Result<Vec<FeedPost>, sqlx::Error> {
    let key = cache_key("home_feed", generation(cache).await, viewer, readable);
    if let Ok(Some(hit)) = cache.get::<Vec<FeedPost>>(&key).await {
        return Ok(hit);
    }
    let feed_sql = format!(
        "SELECT p.id, p.title, b.slug AS board_slug, b.name AS board_name, \
         COALESCE(u.nickname, '') AS nickname, p.created_at \
         FROM posts p JOIN boards b ON b.id = p.board_id LEFT JOIN users u ON u.id = p.user_id \
         WHERE p.board_id IN ({marks}) AND p.deleted_at IS NULL{secret}{vis} \
         ORDER BY p.id DESC LIMIT ?"
    );
    let mut fq =
        crate::framework::dialect::query_as::<FeedPost>(sqlx::AssertSqlSafe(feed_sql.as_str()));
    for id in readable {
        fq = fq.bind(id);
    }
    if let Some(id) = owner {
        fq = fq.bind(id);
    }
    let mut feed = fq.bind(FEED_LIMIT).fetch_all(pool).await?;
    for r in &mut feed {
        r.date = seoul_datetime(r.created_at, "%Y-%m-%d");
    }
    if let Err(e) = cache.set(&key, &feed, COUNT_TTL).await {
        tracing::warn!(key, error = %e, "홈 최신글 캐시 저장 실패");
    }
    Ok(feed)
}

fn cards(boards: &[Board], counts: &[(i64, i64)]) -> Vec<BoardCard> {
    cards_with(boards, &[], counts)
}

fn cards_with(boards: &[Board], readable: &[i64], counts: &[(i64, i64)]) -> Vec<BoardCard> {
    boards
        .iter()
        .map(|b| BoardCard {
            slug: b.slug.clone(),
            name: b.name.clone(),
            description: b.description.clone().filter(|d| !d.is_empty()),
            post_count: readable.contains(&b.id).then(|| {
                counts
                    .iter()
                    .find(|(id, _)| *id == b.id)
                    .map_or(0, |(_, n)| *n)
            }),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_key_differs_by_viewer_and_boards() {
        let a = cache_key("c", 0, Viewer::Guest, &[1, 2]);
        assert_ne!(a, cache_key("c", 0, Viewer::Member(5), &[1, 2]));
        assert_ne!(
            cache_key("c", 0, Viewer::Member(5), &[1]),
            cache_key("c", 0, Viewer::Member(6), &[1])
        );
        assert_ne!(a, cache_key("c", 0, Viewer::Guest, &[1]));
        assert_eq!(
            cache_key("c", 0, Viewer::Admin(1), &[1]),
            cache_key("c", 0, Viewer::Admin(2), &[1])
        );
    }

    #[tokio::test]
    async fn invalidate_bumps_generation_so_old_keys_are_not_reused() {
        let cache = Cache::memory();
        let before = cache_key("c", generation(&cache).await, Viewer::Guest, &[1]);
        invalidate(&cache).await;
        let after = cache_key("c", generation(&cache).await, Viewer::Guest, &[1]);
        assert_ne!(before, after);
    }
}
