use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// `themes.id` 의 Rust 타입. MySQL 은 `BIGINT UNSIGNED`, PostgreSQL 은 부호 있는 `BIGINT` 다.
#[cfg(feature = "mysql")]
pub type ThemeId = u64;
#[cfg(not(feature = "mysql"))]
pub type ThemeId = i64;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Theme {
    pub id: ThemeId,
    pub slug: String,
    pub name: String,
    pub version: String,
    pub builtin: bool,
    pub active: bool,
    pub hash: String,
    pub size: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Theme {
    const TABLE: &'static str = "themes";
}
