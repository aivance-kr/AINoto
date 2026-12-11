use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Board {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    /// `list` | `blog` | `gallery` | `faq`
    pub skin: String,
    pub per_page: i16,
    /// 권한 값: `all` | `member` | `admin`
    pub perm_list: String,
    pub perm_read: String,
    pub perm_write: String,
    pub perm_comment: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Board {
    const TABLE: &'static str = "boards";
}
