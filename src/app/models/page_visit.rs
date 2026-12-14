use crate::framework::db::Model;
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct PageVisit {
    pub id: i64,
    pub path: String,
    pub referrer: Option<String>,
    pub ip_hash: String,
    pub visit_date: NaiveDate,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

impl Model for PageVisit {
    const TABLE: &'static str = "page_visits";
}
