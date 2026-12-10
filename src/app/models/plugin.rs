use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Plugin {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub version: String,
    /// `builtin` | `wasm`
    pub kind: String,
    pub builtin_key: Option<String>,
    pub wasm_path: Option<String>,
    pub wasm_hash: Option<String>,
    pub wasm_size: i32,
    /// `home_top` | `home_main` | `home_bottom`
    pub slot: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for Plugin {
    const TABLE: &'static str = "plugins";
}
