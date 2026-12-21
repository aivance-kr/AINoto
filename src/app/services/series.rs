//! 시리즈(연재) 도메인 로직 (이슈 #138). 글–시리즈는 다대다, 순서는 시리즈별 `position`.
//! 시리즈 자체는 공개 목록이고, 소속 글은 열람자가 볼 수 있는 글만 낸다(비공개 게시판·비밀글·예약 글·휴지통 제외).

use crate::app::models::series::Series;
use crate::app::services::policy::Viewer;
use crate::app::services::scheduled_publish::published_cond;
use crate::framework::db::{Db, DbPool};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::Transaction;

pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_DESCRIPTION_CHARS: usize = 255;

/// 시리즈 폼 입력 → (제목, 설명). 실패하면 사용자에게 보일 메시지.
pub fn parse_input(title: &str, description: &str) -> Result<(String, Option<String>), String> {
    let title = title.trim();
    let n = title.chars().count();
    if n == 0 || n > MAX_TITLE_CHARS {
        return Err(format!("제목은 1~{MAX_TITLE_CHARS}자로 입력해 주세요."));
    }
    let desc = description.trim();
    if desc.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(format!(
            "설명은 {MAX_DESCRIPTION_CHARS}자 이내로 입력해 주세요."
        ));
    }
    Ok((
        title.to_string(),
        (!desc.is_empty()).then(|| desc.to_string()),
    ))
}

/// 시리즈 수정·삭제: 소유자 또는 운영자.
pub fn can_manage(series_user_id: i64, viewer: Viewer) -> bool {
    match viewer {
        Viewer::Guest => false,
        Viewer::Admin(_) => true,
        Viewer::Member(id) => series_user_id == id,
    }
}

/// 열람자가 볼 수 있는 글만 남기는 WHERE 조각(앞에 ` AND ` 포함). 별칭: 글 `p`, 게시판 `b`.
/// 규칙은 `policy::can_read`(게시판 `perm_read`)·`can_read_secret` 과 같고, 예약 글·휴지통 글은 모두에게 뺀다.
/// `Viewer` 의 id 는 정수라 SQL 에 직접 써도 주입 위험이 없다.
pub fn visible_cond(viewer: Viewer) -> String {
    let who = match viewer {
        Viewer::Guest => " AND p.is_secret = FALSE AND b.perm_read = 'all'".to_string(),
        Viewer::Member(id) => format!(
            " AND (p.is_secret = FALSE OR p.user_id = {id}) AND b.perm_read IN ('all', 'member')"
        ),
        Viewer::Admin(_) => " AND b.perm_read IN ('all', 'member', 'admin')".to_string(),
    };
    format!(" AND p.deleted_at IS NULL AND {}{who}", published_cond("p"))
}

/// 목록 한 줄
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SeriesItem {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub description: Option<String>,
    pub nickname: String,
    pub post_count: i64,
}

/// 전체 시리즈(최신순)와 열람자 기준 글 수.
pub async fn list(pool: &DbPool, viewer: Viewer) -> Result<Vec<SeriesItem>, sqlx::Error> {
    let sql = format!(
        "SELECT s.id, s.user_id, s.title, s.description, COALESCE(u.nickname, '') AS nickname, \
         (SELECT COUNT(*) FROM series_posts sp JOIN posts p ON p.id = sp.post_id \
          JOIN boards b ON b.id = p.board_id WHERE sp.series_id = s.id{}) AS post_count \
         FROM series s LEFT JOIN users u ON u.id = s.user_id ORDER BY s.id DESC",
        visible_cond(viewer)
    );
    crate::framework::dialect::query_as::<SeriesItem>(sqlx::AssertSqlSafe(sql.as_str()))
        .fetch_all(pool)
        .await
}

/// 시리즈 상세의 글 한 줄
#[derive(Debug, Serialize)]
pub struct SeriesPostItem {
    pub id: i64,
    pub title: String,
    pub board_slug: String,
    pub created_at: String,
}

#[derive(sqlx::FromRow)]
struct PostRow {
    id: i64,
    title: String,
    slug: String,
    created_at: DateTime<Utc>,
}

/// 시리즈 소속 글(`position` 순). 열람 권한이 없는 글은 뺀다.
pub async fn posts(
    pool: &DbPool,
    series_id: i64,
    viewer: Viewer,
) -> Result<Vec<SeriesPostItem>, sqlx::Error> {
    let sql = format!(
        "SELECT p.id, p.title, b.slug, p.created_at FROM series_posts sp \
         JOIN posts p ON p.id = sp.post_id JOIN boards b ON b.id = p.board_id \
         WHERE sp.series_id = ?{} ORDER BY sp.position, p.id",
        visible_cond(viewer)
    );
    let rows = crate::framework::dialect::query_as::<PostRow>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(series_id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| SeriesPostItem {
            id: r.id,
            title: r.title,
            board_slug: r.slug,
            created_at: crate::app::services::board_search::seoul_datetime(
                r.created_at,
                "%Y-%m-%d",
            ),
        })
        .collect())
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Series>, sqlx::Error> {
    crate::framework::dialect::query_as::<Series>(
        "SELECT id, user_id, title, description, created_at, updated_at FROM series WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create(
    pool: &DbPool,
    user_id: i64,
    title: &str,
    description: Option<&str>,
) -> Result<i64, sqlx::Error> {
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO series (user_id, title, description) VALUES (?, ?, ?)",
    )
    .bind(user_id)
    .bind(title)
    .bind(description)
    .fetch(pool)
    .await?;
    Ok(id as i64)
}

pub async fn update(
    pool: &DbPool,
    id: i64,
    title: &str,
    description: Option<&str>,
) -> Result<(), sqlx::Error> {
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE series SET title = ?, description = ?, updated_at = {} WHERE id = ?",
        crate::framework::dialect::UTC_NOW
    )))
    .bind(title)
    .bind(description)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 삭제. `series_posts` 는 FK 캐스케이드로 함께 지워진다.
pub async fn delete(pool: &DbPool, id: i64) -> Result<(), sqlx::Error> {
    crate::framework::dialect::query("DELETE FROM series WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// 글쓰기 폼에서 고를 수 있는 (id, 제목) 목록. 회원은 본인 시리즈, 운영자는 전체. 비회원은 비어 있다.
pub async fn selectable(pool: &DbPool, viewer: Viewer) -> Result<Vec<(i64, String)>, sqlx::Error> {
    match viewer {
        Viewer::Guest => Ok(Vec::new()),
        Viewer::Admin(_) => {
            crate::framework::dialect::query_as("SELECT id, title FROM series ORDER BY id DESC")
                .fetch_all(pool)
                .await
        }
        Viewer::Member(id) => {
            crate::framework::dialect::query_as(
                "SELECT id, title FROM series WHERE user_id = ? ORDER BY id DESC",
            )
            .bind(id)
            .fetch_all(pool)
            .await
        }
    }
}

/// 글이 속한 시리즈 id 전체(폼의 체크 상태용)
pub async fn ids_of_post(pool: &DbPool, post_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    crate::framework::dialect::query_scalar("SELECT series_id FROM series_posts WHERE post_id = ?")
        .bind(post_id)
        .fetch_all(pool)
        .await
}

/// 폼에서 체크된 시리즈 id(`series_<id>` 키). 폼 값은 키가 하나뿐이라 체크박스마다 이름을 달리한다.
pub fn parse_series_ids<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<i64> {
    let mut ids: Vec<i64> = keys
        .filter_map(|k| k.strip_prefix("series_")?.parse::<i64>().ok())
        .filter(|id| *id > 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// 글의 시리즈 소속을 `chosen` 으로 맞춘다(글 저장 트랜잭션 안).
/// `editor_id` 가 관리할 수 있는 시리즈(본인 소유, 운영자는 전체)만 바꾸고, 그 밖의 소속과 다른 시리즈의 `position` 은
/// 건드리지 않는다. 이미 속한 시리즈는 순서를 유지하고, 새로 넣는 시리즈는 맨 뒤에 붙인다.
pub async fn replace_for_post(
    tx: &mut Transaction<'_, Db>,
    post_id: i64,
    editor_id: i64,
    chosen: &[i64],
) -> Result<(), sqlx::Error> {
    let manageable: Vec<i64> = crate::framework::dialect::query_scalar(
        "SELECT id FROM series WHERE user_id = ? \
         OR EXISTS (SELECT 1 FROM users WHERE id = ? AND role = 'admin' AND status = 'active')",
    )
    .bind(editor_id)
    .bind(editor_id)
    .fetch_all(&mut **tx)
    .await?;
    let current: Vec<i64> = crate::framework::dialect::query_scalar(
        "SELECT series_id FROM series_posts WHERE post_id = ?",
    )
    .bind(post_id)
    .fetch_all(&mut **tx)
    .await?;
    for sid in manageable {
        let want = chosen.contains(&sid);
        let has = current.contains(&sid);
        if has && !want {
            crate::framework::dialect::query(
                "DELETE FROM series_posts WHERE series_id = ? AND post_id = ?",
            )
            .bind(sid)
            .bind(post_id)
            .execute(&mut **tx)
            .await?;
        } else if want && !has {
            crate::framework::dialect::query(
                "INSERT INTO series_posts (series_id, post_id, position) \
                 SELECT ?, ?, COALESCE(MAX(position), 0) + 1 FROM series_posts WHERE series_id = ?",
            )
            .bind(sid)
            .bind(post_id)
            .bind(sid)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// 이전·다음 내비 한 칸
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct NavLink {
    pub id: i64,
    pub title: String,
    pub slug: String,
}

/// 글 상세의 시리즈 내비
#[derive(Debug, Serialize)]
pub struct SeriesNav {
    pub series_id: i64,
    pub title: String,
    pub prev: Option<NavLink>,
    pub next: Option<NavLink>,
}

/// 현재 글이 속한 첫 시리즈(가장 먼저 만든 시리즈) 기준 이전·다음 글. 열람 가능한 글만 링크로 낸다.
pub async fn nav_for_post(
    pool: &DbPool,
    post_id: i64,
    viewer: Viewer,
) -> Result<Option<SeriesNav>, sqlx::Error> {
    let first: Option<(i64, String, i32)> = crate::framework::dialect::query_as(
        "SELECT s.id, s.title, sp.position FROM series_posts sp JOIN series s ON s.id = sp.series_id \
         WHERE sp.post_id = ? ORDER BY s.id LIMIT 1",
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    let Some((series_id, title, pos)) = first else {
        return Ok(None);
    };
    let cond = visible_cond(viewer);
    // 같은 position 이면 글 id 로 가른다(목록 정렬 `position, id` 와 같다)
    let prev = crate::framework::dialect::query_as::<NavLink>(sqlx::AssertSqlSafe(format!(
        "SELECT p.id, p.title, b.slug FROM series_posts sp JOIN posts p ON p.id = sp.post_id \
         JOIN boards b ON b.id = p.board_id WHERE sp.series_id = ? \
         AND (sp.position < ? OR (sp.position = ? AND p.id < ?)){cond} \
         ORDER BY sp.position DESC, p.id DESC LIMIT 1"
    )))
    .bind(series_id)
    .bind(pos)
    .bind(pos)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    let next = crate::framework::dialect::query_as::<NavLink>(sqlx::AssertSqlSafe(format!(
        "SELECT p.id, p.title, b.slug FROM series_posts sp JOIN posts p ON p.id = sp.post_id \
         JOIN boards b ON b.id = p.board_id WHERE sp.series_id = ? \
         AND (sp.position > ? OR (sp.position = ? AND p.id > ?)){cond} \
         ORDER BY sp.position, p.id LIMIT 1"
    )))
    .bind(series_id)
    .bind(pos)
    .bind(pos)
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    Ok(Some(SeriesNav {
        series_id,
        title,
        prev,
        next,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_validation() {
        assert_eq!(
            parse_input("  제목 ", "").unwrap(),
            ("제목".to_string(), None)
        );
        assert_eq!(
            parse_input("t", " 설명 ").unwrap().1.as_deref(),
            Some("설명")
        );
        assert!(parse_input("  ", "").is_err());
        assert!(parse_input(&"가".repeat(200), "").is_ok());
        assert!(parse_input(&"가".repeat(201), "").is_err());
        assert!(parse_input("t", &"가".repeat(255)).is_ok());
        assert!(parse_input("t", &"가".repeat(256)).is_err());
    }

    #[test]
    fn manage_is_owner_or_admin() {
        assert!(!can_manage(1, Viewer::Guest));
        assert!(can_manage(1, Viewer::Member(1)));
        assert!(!can_manage(1, Viewer::Member(2)));
        assert!(can_manage(1, Viewer::Admin(9)));
    }

    #[test]
    fn series_ids_from_form_keys() {
        let keys: Vec<String> = [
            "title",
            "series_3",
            "series_field",
            "series_x",
            "series_0",
            "series_3",
            "series_1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(parse_series_ids(keys.iter()), vec![1, 3]);
    }

    #[test]
    fn visibility_by_viewer() {
        let g = visible_cond(Viewer::Guest);
        assert!(g.contains("is_secret = FALSE") && g.contains("perm_read = 'all'"));
        let m = visible_cond(Viewer::Member(7));
        assert!(m.contains("p.user_id = 7") && m.contains("'all', 'member'"));
        let a = visible_cond(Viewer::Admin(1));
        assert!(!a.contains("is_secret") && a.contains("'admin'"));
        for c in [g, m, a] {
            assert!(c.contains("deleted_at IS NULL") && c.contains("published_at"));
        }
    }
}
