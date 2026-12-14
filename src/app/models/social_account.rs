use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 소셜 로그인 연동 한 건(이슈 #145). `provider` 는 `google`·`naver`·`kakao`. 토큰은 저장하지 않는다.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct SocialAccount {
    pub id: i64,
    pub user_id: i64,
    pub provider: String,
    pub provider_user_id: String,
    pub provider_email: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for SocialAccount {
    const TABLE: &'static str = "social_accounts";
}
