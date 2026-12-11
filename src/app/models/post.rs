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
    /// 글별 검색·공유용 설명. `None`/빈 값이면 `summary` 로 대체한다
    pub meta_description: Option<String>,
    pub thumbnail_file_id: Option<i64>,
    pub view_count: i32,
    pub comment_count: i32,
    pub like_count: i32,
    /// 공지글(목록 1페이지 상단 고정)
    pub is_notice: bool,
    /// 비밀글(작성자·운영자만 열람)
    pub is_secret: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// 예약 발행 시각. `None` 이면 즉시 발행, 미래면 그 시각까지 작성자·운영자만 본다
    pub published_at: Option<DateTime<Utc>>,
    /// 휴지통에 들어간 시각. `None` 이면 활성 글
    pub deleted_at: Option<DateTime<Utc>>,
}

impl Model for Post {
    const TABLE: &'static str = "posts";
}
