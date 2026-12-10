use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AdminLog {
    pub id: i64,
    pub admin_id: i64,
    pub admin_email: String,
    pub method: String,
    pub path: String,
    pub created_at: DateTime<Utc>,
}

impl Model for AdminLog {
    const TABLE: &'static str = "admin_logs";
}
