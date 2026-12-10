use crate::framework::db::Model;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct BlockedWord {
    pub id: i64,
    pub word: String,
}

impl Model for BlockedWord {
    const TABLE: &'static str = "blocked_words";
}
