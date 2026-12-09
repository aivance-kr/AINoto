use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct EmailToken {
    pub id: i64,
    pub user_id: i64,
    /// `verify` | `reset`
    pub kind: String,
    /// 토큰 원문이 아닌 SHA-256 해시(hex)
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Model for EmailToken {
    const TABLE: &'static str = "email_tokens";
}
