use crate::framework::db::Model;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// 시리즈–글 연결. 순서는 시리즈별 `position`(작을수록 앞).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct SeriesPost {
    pub series_id: i64,
    pub post_id: i64,
    pub position: i32,
}

impl Model for SeriesPost {
    const TABLE: &'static str = "series_posts";
}
