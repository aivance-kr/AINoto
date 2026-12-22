use crate::framework::db::Model;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// 채팅방(이슈 #39). `perm` 은 `member`|`admin`, 순서는 `sort_order` 다음 `id`.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ChatRoom {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub perm: String,
    pub sort_order: i32,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Model for ChatRoom {
    const TABLE: &'static str = "chat_rooms";
}

/// 채팅 메시지. 삭제하면 `content` 를 비우고 `deleted_at` 을 채운다(행은 남는다).
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ChatMessage {
    pub id: i64,
    pub room_id: i64,
    pub user_id: i64,
    pub content: String,
    /// 같은 메시지의 중복 저장을 막는 클라이언트 생성 UUID
    pub client_msg_id: String,
    pub deleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Model for ChatMessage {
    const TABLE: &'static str = "chat_messages";
}

/// 채팅 금지. `expires_at` 이 없으면 무기한이다.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ChatBan {
    pub id: i64,
    pub user_id: i64,
    pub reason: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_by: i64,
    pub created_at: DateTime<Utc>,
}

impl Model for ChatBan {
    const TABLE: &'static str = "chat_bans";
}
