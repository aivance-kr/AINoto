use crate::framework::db::Model;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PostView {
    pub post_id: i64,
    pub ip_hash: String,
    pub view_date: NaiveDate,
}

impl Model for PostView {
    const TABLE: &'static str = "post_views";
}
