use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// 미리보기 공유 링크 (이슈 #135). 토큰 자체가 열람 권한이며 만료 전까지 재사용할 수 있다.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PreviewToken {
    pub id: i64,
    pub post_id: i64,
    /// 토큰 원문이 아닌 SHA-256 해시(hex)
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

impl Model for PreviewToken {
    const TABLE: &'static str = "preview_tokens";
}
