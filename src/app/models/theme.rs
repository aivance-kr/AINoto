use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Theme {
    pub id: u64,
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
