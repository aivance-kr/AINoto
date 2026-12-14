use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 동적 페이지(이슈 #153). `content` 는 저장 시 정화된 HTML.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Page {
    pub id: i64,
    pub slug: String,
    pub title: String,
    pub content: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Page {
    const TABLE: &'static str = "pages";
}
