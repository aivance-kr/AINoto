use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 배너·팝업 한 건(이슈 #154). `kind` 는 `banner`·`popup`, `position` 은 서비스의 허용 목록 값.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Banner {
    pub id: i64,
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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Banner {
    const TABLE: &'static str = "banners";
}
