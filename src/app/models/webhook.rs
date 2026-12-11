use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 웹훅 대상(이슈 #142). `events` 는 쉼표로 구분한 이벤트 이름.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Webhook {
    pub id: i64,
    pub url: String,
    pub events: String,
    /// 서명 키. 화면·로그에 내보내지 않는다(`EmailToken.token_hash` 선례)
    #[serde(skip_serializing)]
    pub secret: Option<String>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Webhook {
    const TABLE: &'static str = "webhooks";
}
