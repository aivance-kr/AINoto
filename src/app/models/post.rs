use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Post {
    pub id: i64,
    pub board_id: i64,
    pub user_id: i64,
    pub title: String,
    /// sanitize 된 HTML
    pub content: String,
    pub summary: String,
    pub thumbnail_file_id: Option<i64>,
    pub view_count: i32,
    pub comment_count: i32,
    /// 공지글(목록 1페이지 상단 고정)
    pub is_notice: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Post {
    const TABLE: &'static str = "posts";
}
