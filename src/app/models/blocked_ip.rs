use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BlockedIp {
    pub id: i64,
    pub ip: String,
    pub reason: String,
    pub blocked_until: Option<DateTime<Utc>>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl Model for BlockedIp {
    const TABLE: &'static str = "blocked_ips";
}
