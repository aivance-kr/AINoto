//! 배너·팝업 (이슈 #154). 활성이고 게시 기간 안인 것만 전역 뷰 값 `promo` 로 등록한다.
//! 기간 경계는 `SiteSyncFilter` 의 주기(5초)만큼 늦게 반영될 수 있다.
//! "오늘 하루 보지 않기"는 브라우저가 처리한다(`public/js/popup.js`).

pub use crate::app::models::banner::Banner;
use crate::app::services::db_compat::db_time;
use crate::app::services::{html_sanitizer, site};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use crate::framework::view_globals;
use chrono::{DateTime, Datelike, Duration, NaiveDateTime, Utc};
use serde::Serialize;
use serde_json::json;

pub const KIND_BANNER: &str = "banner";
pub const KIND_POPUP: &str = "popup";
pub const POPUP_POSITION: &str = "popup";
/// 배너 위치 허용 목록(값, 운영 화면 이름). 템플릿은 이 값만 그린다.
pub const POSITIONS: [(&str, &str); 4] = [
    ("site_top", "모든 화면 상단"),
    ("home_top", "홈 상단"),
    ("home_bottom", "홈 하단"),
    ("board_top", "게시판 목록 상단"),
];
/// 한 화면에 실어 보내는 팝업 수. 실제로 여는 것은 한 번에 하나다.
pub const MAX_POPUPS: usize = 5;
pub const MAX_TITLE: usize = 200;
pub const MAX_CONTENT: usize = 20_000;

#[derive(Debug, Clone)]
pub struct BannerInput {
    pub kind: String,
    pub title: String,
    pub content: String,
    pub image_path: Option<String>,
    pub link_url: Option<String>,
    pub position: String,
    pub enabled: bool,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub sort_order: i32,
}

#[derive(Serialize)]
struct Item {
    id: i64,
    title: String,
    content: String,
    image_url: Option<String>,
    link_url: Option<String>,
    external: bool,
}

/// 게시 기간 안인가. 시작은 포함, 종료는 제외. 비어 있으면 제한 없음.
pub fn is_active(
    starts: Option<DateTime<Utc>>,
    ends: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    starts.is_none_or(|s| s <= now) && ends.is_none_or(|e| now < e)
}

/// `datetime-local` 입력(서울 시각) → UTC. 빈 값은 `None`.
pub fn parse_period(raw: &str) -> Result<Option<DateTime<Utc>>, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let naive = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .map_err(|_| "게시 기간 형식이 올바르지 않습니다.")?;
    // MySQL TIMESTAMP 범위(1970~2038) 안으로 제한
    if !(1971..=2037).contains(&naive.year()) {
        return Err("게시 기간은 1971~2037년 사이여야 합니다.");
    }
    Ok(Some((naive - Duration::hours(9)).and_utc()))
}

pub async fn list(pool: &DbPool) -> Result<Vec<Banner>, sqlx::Error> {
    dialect::query_as::<Banner>("SELECT * FROM banners ORDER BY kind, position, sort_order, id")
        .fetch_all(pool)
        .await
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Banner>, sqlx::Error> {
    dialect::query_as::<Banner>("SELECT * FROM banners WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn insert(pool: &DbPool, i: &BannerInput) -> Result<i64, sqlx::Error> {
    dialect::insert_id(
        "INSERT INTO banners (kind, title, content, image_path, link_url, position, enabled, \
         starts_at, ends_at, sort_order) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&i.kind)
    .bind(&i.title)
    .bind(&i.content)
    .bind(&i.image_path)
    .bind(&i.link_url)
    .bind(&i.position)
    .bind(i.enabled)
    .bind(i.starts_at.map(db_time))
    .bind(i.ends_at.map(db_time))
    .bind(i.sort_order)
    .fetch(pool)
    .await
    .map(|id| id as i64)
}

pub async fn update(pool: &DbPool, id: i64, i: &BannerInput) -> Result<(), sqlx::Error> {
    dialect::query(
        "UPDATE banners SET kind = ?, title = ?, content = ?, image_path = ?, link_url = ?, \
         position = ?, enabled = ?, starts_at = ?, ends_at = ?, sort_order = ?, \
         updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(&i.kind)
    .bind(&i.title)
    .bind(&i.content)
    .bind(&i.image_path)
    .bind(&i.link_url)
    .bind(&i.position)
    .bind(i.enabled)
    .bind(i.starts_at.map(db_time))
    .bind(i.ends_at.map(db_time))
    .bind(i.sort_order)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn set_enabled(pool: &DbPool, id: i64, enabled: bool) -> Result<(), sqlx::Error> {
    dialect::query("UPDATE banners SET enabled = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?")
        .bind(enabled)
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<(), sqlx::Error> {
    dialect::query("DELETE FROM banners WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

/// 저장된 값을 화면용으로 바꾼다. DB 가 오염돼도 본문·링크는 한 번 더 거른다.
fn item(b: &Banner) -> Item {
    let link_url = b
        .link_url
        .as_deref()
        .and_then(|u| site::validate_link(u).ok());
    Item {
        id: b.id,
        title: b.title.clone(),
        content: html_sanitizer::sanitize(&b.content),
        image_url: b.image_path.clone().filter(|p| !p.is_empty()),
        external: link_url.as_deref().is_some_and(site::is_external),
        link_url,
    }
}

/// 지금 보여 줄 배너·팝업을 읽어 전역 뷰 값 `promo` 로 등록한다. 실패하면 직전 값을 둔다.
pub async fn refresh(pool: &DbPool) -> Result<(), sqlx::Error> {
    let rows: Vec<Banner> = dialect::query_as::<Banner>(
        "SELECT * FROM banners WHERE enabled = ? ORDER BY sort_order, id",
    )
    .bind(true)
    .fetch_all(pool)
    .await?;
    let now = Utc::now();
    let active: Vec<&Banner> = rows
        .iter()
        .filter(|b| is_active(b.starts_at, b.ends_at, now))
        .collect();
    let mut promo = serde_json::Map::new();
    for (position, _) in POSITIONS {
        let items: Vec<Item> = active
            .iter()
            .filter(|b| b.kind == KIND_BANNER && b.position == position)
            .map(|b| item(b))
            .collect();
        promo.insert(position.to_string(), json!(items));
    }
    let popups: Vec<Item> = active
        .iter()
        .filter(|b| b.kind == KIND_POPUP)
        .take(MAX_POPUPS)
        .map(|b| item(b))
        .collect();
    promo.insert("popups".to_string(), json!(popups));
    view_globals::set("promo", minijinja::Value::from_serialize(&promo));
    Ok(())
}

/// 테스트 정리용
#[cfg(test)]
pub fn reset_for_tests() {
    view_globals::remove("promo");
}
