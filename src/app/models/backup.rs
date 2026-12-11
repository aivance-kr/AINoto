use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 백업 목록(이슈 #150). `status`: pending → running → ready | failed.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Backup {
    pub id: i64,
    pub filename: String,
    pub status: String,
    pub size_bytes: i64,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl Model for Backup {
    const TABLE: &'static str = "backups";
}
