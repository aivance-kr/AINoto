use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Comment {
    pub id: i64,
    pub post_id: i64,
    pub user_id: i64,
    pub content: String,
    /// `approved` | `pending`(운영자 승인 대기)
    pub status: String,
    pub created_at: DateTime<Utc>,
    /// 휴지통에 들어간 시각. `None` 이면 활성 댓글
    pub deleted_at: Option<DateTime<Utc>>,
}

impl Model for Comment {
    const TABLE: &'static str = "comments";
}
