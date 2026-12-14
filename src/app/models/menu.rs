use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// GNB 메뉴 한 줄(이슈 #153). 1단, 순서는 `sort_order` 다음 `id`.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Menu {
    pub id: i64,
    pub label: String,
    pub url: String,
    pub sort_order: i32,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Menu {
    const TABLE: &'static str = "menus";
}
