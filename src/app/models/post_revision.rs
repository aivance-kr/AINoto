use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// 글 수정 직전 상태의 스냅샷(이슈 #133)
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PostRevision {
    pub id: i64,
    pub post_id: i64,
    /// 수정한 사람(이 스냅샷을 만든 수정·복구의 주체)
    pub user_id: i64,
    pub title: String,
    pub content: String,
    pub summary: String,
    pub meta_description: Option<String>,
    /// 태그명을 `, ` 로 합친 값(폼 입력 형식과 같다)
    pub tags: String,
    pub is_notice: bool,
    pub is_secret: bool,
    pub created_at: DateTime<Utc>,
}

impl Model for PostRevision {
    const TABLE: &'static str = "post_revisions";
}
