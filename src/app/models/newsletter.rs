use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 뉴스레터 구독자(이슈 #146). `status`: pending | confirmed | unsubscribed
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Subscriber {
    pub id: i64,
    pub email: String,
    pub status: String,
    #[serde(skip_serializing)]
    pub confirm_token: Option<String>,
    #[serde(skip_serializing)]
    pub unsub_token: String,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub unsubscribed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
