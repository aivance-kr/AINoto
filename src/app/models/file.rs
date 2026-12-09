use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct File {
    pub id: i64,
    pub post_id: Option<i64>,
    pub user_id: i64,
    /// `image` | `attachment`
    pub kind: String,
    pub original_name: String,
    pub path: String,
    pub mime: Option<String>,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

impl Model for File {
    const TABLE: &'static str = "files";
}
