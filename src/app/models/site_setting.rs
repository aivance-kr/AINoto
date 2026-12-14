use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 사이트 설정 한 줄(이슈 #153). 값이 없는 키는 행을 두지 않는다.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct SiteSetting {
    pub setting_key: String,
    pub value: String,
    pub updated_at: DateTime<Utc>,
}

impl Model for SiteSetting {
    const TABLE: &'static str = "site_settings";
}
