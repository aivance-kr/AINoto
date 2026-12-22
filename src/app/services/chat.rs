//! 실시간 채팅 조회 (이슈 #39, 상위 #38). 입장 권한은 `policy::can_enter_chat` 하나로만 판정한다.

use crate::app::models::chat::ChatRoom;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::i18n;
use crate::app::services::policy::{self, Viewer};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// 한 번에 보여 주는 메시지 수(첫 화면·이전 기록 공통)
pub const PAGE_SIZE: usize = 50;
/// 방 주소로 쓸 수 없는 슬러그. `/chat/ws` 는 웹소켓 경로로 쓴다(이슈 #40)
const RESERVED_SLUGS: [&str; 1] = ["ws"];

pub fn is_reserved_slug(slug: &str) -> bool {
    RESERVED_SLUGS.iter().any(|r| slug.eq_ignore_ascii_case(r))
}

/// 화면·API 에 내보내는 메시지 한 건. 본문은 평문이다(HTML 로 해석하지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageView {
    pub id: i64,
    pub user_id: i64,
    pub nickname: String,
    pub content: String,
    /// 서울 시각 `YYYY-MM-DD HH:MM`
    pub created_at: String,
    pub deleted: bool,
}

#[derive(Debug, Serialize)]
pub struct MessagePage {
    /// 오래된 것부터
    pub messages: Vec<MessageView>,
    pub has_more: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    user_id: i64,
    content: String,
    deleted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    /// 회원 행이 없으면 둘 다 `None`
    nickname: Option<String>,
    status: Option<String>,
}

impl Row {
    fn into_view(self, lang: &str) -> MessageView {
        let withdrawn = self.status.as_deref().is_none_or(|s| s == "withdrawn");
        let nickname = self
            .nickname
            .filter(|_| !withdrawn)
            .unwrap_or_else(|| i18n::translate(lang, "chat.withdrawn_member", &[]));
        let deleted = self.deleted_at.is_some();
        MessageView {
            id: self.id,
            user_id: self.user_id,
            nickname,
            content: if deleted { String::new() } else { self.content },
            created_at: seoul_datetime(self.created_at, "%Y-%m-%d %H:%M"),
            deleted,
        }
    }
}

/// 열람자가 들어갈 수 있는 방 목록. 권한 없는 방은 존재도 알리지 않는다.
pub async fn rooms_for(pool: &DbPool, viewer: Viewer) -> Result<Vec<ChatRoom>, sqlx::Error> {
    let mut rooms = all_rooms(pool).await?;
    rooms.retain(|r| policy::can_enter_chat(r, viewer));
    Ok(rooms)
}

/// 비활성 방까지 포함한 전체 목록(운영자 화면용).
pub async fn all_rooms(pool: &DbPool) -> Result<Vec<ChatRoom>, sqlx::Error> {
    dialect::query_as("SELECT * FROM chat_rooms ORDER BY sort_order, id")
        .fetch_all(pool)
        .await
}

/// 슬러그로 활성 방을 찾는다. 비활성 방은 없는 방과 같다.
pub async fn find_active_room(pool: &DbPool, slug: &str) -> Result<Option<ChatRoom>, sqlx::Error> {
    dialect::query_as("SELECT * FROM chat_rooms WHERE slug = ? AND is_active = ?")
        .bind(slug)
        .bind(true)
        .fetch_optional(pool)
        .await
}

/// 방의 최근 메시지. `before_id` 를 주면 그보다 오래된 메시지만.
pub async fn messages(
    pool: &DbPool,
    room_id: i64,
    before_id: Option<i64>,
    lang: &str,
) -> Result<MessagePage, sqlx::Error> {
    // 한 건 더 읽어 이전 기록이 남았는지 판단한다
    let mut rows: Vec<Row> = dialect::query_as(
        "SELECT m.id, m.user_id, m.content, m.deleted_at, m.created_at, u.nickname, u.status \
         FROM chat_messages m LEFT JOIN users u ON u.id = m.user_id \
         WHERE m.room_id = ? AND m.id < ? ORDER BY m.id DESC LIMIT ?",
    )
    .bind(room_id)
    .bind(before_id.unwrap_or(i64::MAX))
    .bind(PAGE_SIZE as i64 + 1)
    .fetch_all(pool)
    .await?;
    let has_more = rows.len() > PAGE_SIZE;
    rows.truncate(PAGE_SIZE);
    Ok(MessagePage {
        messages: rows.into_iter().rev().map(|r| r.into_view(lang)).collect(),
        has_more,
    })
}
