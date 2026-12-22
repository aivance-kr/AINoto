//! 실시간 채팅 조회 (이슈 #39, 상위 #38). 입장 권한은 `policy::can_enter_chat` 하나로만 판정한다.

use crate::app::models::chat::ChatRoom;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::chat_hub::Close;
use crate::app::services::i18n;
use crate::app::services::policy::{self, Viewer};
use crate::app::services::{session_auth, site, spam};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use chrono::{DateTime, Utc};
use serde::Serialize;

/// 한 번에 보여 주는 메시지 수(첫 화면·이전 기록 공통)
pub const PAGE_SIZE: usize = 50;
/// 방 주소로 쓸 수 없는 슬러그. `/chat/ws` 는 웹소켓 경로로 쓴다(이슈 #40)
const RESERVED_SLUGS: [&str; 2] = ["ws", "token"];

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
    /// 보낸 쪽이 자기 메시지를 알아보는 값
    pub client_msg_id: String,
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
    room_id: i64,
    client_msg_id: String,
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
            client_msg_id: self.client_msg_id.trim_end().to_string(),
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

/// 메시지 조회문. `tail` 은 코드에 박힌 문자열만 받는다(값은 바인딩).
fn select_messages(tail: &'static str) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(format!(
        "SELECT m.id, m.room_id, m.client_msg_id, m.user_id, m.content, m.deleted_at, \
         m.created_at, u.nickname, u.status \
         FROM chat_messages m LEFT JOIN users u ON u.id = m.user_id {tail}"
    ))
}

/// 방의 최근 메시지. `before_id` 를 주면 그보다 오래된 메시지만.
pub async fn messages(
    pool: &DbPool,
    room_id: i64,
    before_id: Option<i64>,
    lang: &str,
) -> Result<MessagePage, sqlx::Error> {
    // 한 건 더 읽어 이전 기록이 남았는지 판단한다
    let mut rows: Vec<Row> = dialect::query_as(select_messages(
        "WHERE m.room_id = ? AND m.id < ? ORDER BY m.id DESC LIMIT ?",
    ))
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

// ── 보내기 규칙 ──

/// 메시지 최대 글자 수(`chat_messages.content` 컬럼 길이)
pub const MAX_CHARS: usize = 500;
/// 다시 붙었을 때 이어서 보내 주는 최대 메시지 수. 넘으면 최근 [`PAGE_SIZE`]건으로 새로 시작한다.
pub const CATCH_UP_MAX: usize = 200;
/// 끊긴 사이 삭제된 메시지를 알려 주는 최대 수. 넘으면 새로 시작한다.
const DELETED_MAX: usize = 1_000;

/// 보낸 사람에게만 알리는 거절
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reject {
    /// 프로토콜 오류 코드
    pub code: &'static str,
    /// 안내 문구 번역 키
    pub key: &'static str,
}

impl Reject {
    const fn new(code: &'static str, key: &'static str) -> Self {
        Self { code, key }
    }
    pub const EMPTY: Self = Self::new("empty", "chat.ws.empty");
    pub const TOO_LONG: Self = Self::new("too_long", "chat.ws.too_long");
    pub const TOO_MANY_LINKS: Self = Self::new("too_many_links", "chat.ws.too_many_links");
    pub const BLOCKED_WORD: Self = Self::new("blocked_word", "chat.ws.blocked_word");
    pub const RATE_LIMITED: Self = Self::new("rate_limited", "chat.ws.rate_limited");
    pub const DUPLICATE: Self = Self::new("duplicate", "chat.ws.duplicate");
    pub const FORBIDDEN: Self = Self::new("forbidden", "chat.ws.not_yours");
    pub const SERVER: Self = Self::new("server_error", "chat.ws.not_saved");
}

/// 눈에 보이지 않는 글자(공백·제어·폭 없는 문자)
fn is_blank(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{200B}'
                ..='\u{200F}' | '\u{2060}' | '\u{FEFF}' | '\u{3164}' | '\u{115F}' | '\u{1160}'
        )
}

/// 본문을 다듬고 규칙을 확인한다. 통과하면 저장할 본문.
pub fn check_content(raw: &str, blocked: &[String]) -> Result<String, Reject> {
    let text = raw.replace("\r\n", "\n").replace('\0', "");
    let text = text.trim();
    if text.chars().all(is_blank) {
        return Err(Reject::EMPTY);
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Reject::TOO_LONG);
    }
    if spam::count_links(text) > spam::MAX_LINKS {
        return Err(Reject::TOO_MANY_LINKS);
    }
    if spam::is_suspicious(text, blocked) {
        return Err(Reject::BLOCKED_WORD);
    }
    Ok(text.to_string())
}

/// 클라이언트가 만든 메시지 식별자(하이픈 있는 UUID)를 소문자로 맞춘다.
pub fn parse_client_id(raw: &str) -> Option<String> {
    (raw.len() == 36)
        .then(|| uuid::Uuid::try_parse(raw).ok())
        .flatten()
        .map(|u| u.to_string())
}

// ── 입장 판정 ──

/// 지금 이 방에 있어도 되는 회원
pub struct Entrant {
    pub viewer: Viewer,
    pub nickname: String,
    pub room: ChatRoom,
}

/// 회원이 지금 채팅 금지 상태인가
pub async fn is_banned(pool: &DbPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let count: i64 = dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM chat_bans WHERE user_id = ? \
         AND (expires_at IS NULL OR expires_at > {})",
        dialect::UTC_NOW
    )))
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(count > 0)
}

/// 켜짐·비밀번호 지문·계정 상태·방 권한·금지를 지금 값으로 다시 본다. 안 되면 연결을 끊을 이유를 준다.
pub async fn entrant(
    pool: &DbPool,
    user_id: i64,
    room_id: i64,
    stamp: &str,
) -> Result<Result<Entrant, Close>, sqlx::Error> {
    if !site::chat_enabled() {
        return Ok(Err(Close::CLOSED));
    }
    let user: Option<(String, String, String, String)> =
        dialect::query_as("SELECT nickname, role, status, password_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;
    let Some((nickname, role, status, hash)) = user else {
        return Ok(Err(Close::AUTH));
    };
    // 비밀번호를 바꾸면 화면 세션처럼 열려 있던 연결도 무효다
    if !session_auth::stamp_matches(&hash, stamp) {
        return Ok(Err(Close::AUTH));
    }
    let viewer = policy::viewer_from_row(user_id, &role, &status);
    if viewer == Viewer::Guest {
        return Ok(Err(Close::AUTH));
    }
    let room: Option<ChatRoom> = dialect::query_as("SELECT * FROM chat_rooms WHERE id = ?")
        .bind(room_id)
        .fetch_optional(pool)
        .await?;
    let Some(room) = room.filter(|r| r.is_active) else {
        return Ok(Err(Close::CLOSED));
    };
    if !policy::can_enter_chat(&room, viewer) {
        return Ok(Err(Close::FORBIDDEN));
    }
    if is_banned(pool, user_id).await? {
        return Ok(Err(Close::BANNED));
    }
    Ok(Ok(Entrant {
        viewer,
        nickname,
        room,
    }))
}

// ── 이어받기·저장·삭제 ──

/// 연결 직후 보내는 내용
pub struct CatchUp {
    pub messages: Vec<MessageView>,
    pub deleted_ids: Vec<i64>,
    /// 참이면 클라이언트가 가진 목록을 버리고 `messages` 로 새로 그린다
    pub reset: bool,
}

/// `last` 뒤에 쌓인 메시지와, 화면에 있던 `first`~`last` 중 삭제된 것.
pub async fn catch_up(
    pool: &DbPool,
    room_id: i64,
    first: Option<i64>,
    last: Option<i64>,
    lang: &str,
) -> Result<CatchUp, sqlx::Error> {
    let last = last.unwrap_or(0).max(0);
    let rows: Vec<Row> = dialect::query_as(select_messages(
        "WHERE m.room_id = ? AND m.id > ? ORDER BY m.id LIMIT ?",
    ))
    .bind(room_id)
    .bind(last)
    .bind(CATCH_UP_MAX as i64 + 1)
    .fetch_all(pool)
    .await?;
    let deleted_ids: Vec<i64> = match first {
        Some(first) if rows.len() <= CATCH_UP_MAX => {
            dialect::query_scalar(
                "SELECT id FROM chat_messages WHERE room_id = ? AND id >= ? AND id <= ? \
                 AND deleted_at IS NOT NULL ORDER BY id LIMIT ?",
            )
            .bind(room_id)
            .bind(first)
            .bind(last)
            .bind(DELETED_MAX as i64 + 1)
            .fetch_all(pool)
            .await?
        }
        _ => Vec::new(),
    };
    if rows.len() > CATCH_UP_MAX || deleted_ids.len() > DELETED_MAX {
        return Ok(CatchUp {
            messages: messages(pool, room_id, None, lang).await?.messages,
            deleted_ids: Vec::new(),
            reset: true,
        });
    }
    Ok(CatchUp {
        messages: rows.into_iter().map(|r| r.into_view(lang)).collect(),
        deleted_ids,
        reset: false,
    })
}

/// 이미 저장한 메시지인지 본다. (방 id, 메시지)
pub async fn find_sent(
    pool: &DbPool,
    user_id: i64,
    client_msg_id: &str,
    lang: &str,
) -> Result<Option<(i64, MessageView)>, sqlx::Error> {
    let row: Option<Row> = dialect::query_as(select_messages(
        "WHERE m.user_id = ? AND m.client_msg_id = ?",
    ))
    .bind(user_id)
    .bind(client_msg_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.room_id, r.into_view(lang))))
}

/// 저장한다. 같은 식별자가 이미 있으면 `false`(동시에 두 번 온 경우).
pub async fn save(
    pool: &DbPool,
    room_id: i64,
    user_id: i64,
    client_msg_id: &str,
    content: &str,
) -> Result<bool, sqlx::Error> {
    let done = dialect::query(
        "INSERT INTO chat_messages (room_id, user_id, content, client_msg_id) VALUES (?, ?, ?, ?)",
    )
    .bind(room_id)
    .bind(user_id)
    .bind(content)
    .bind(client_msg_id)
    .execute(pool)
    .await;
    match done {
        Ok(_) => Ok(true),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(false),
        Err(e) => Err(e),
    }
}

/// 방 안의 메시지를 보낸 사람 id
pub async fn author_of(
    pool: &DbPool,
    room_id: i64,
    message_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    dialect::query_scalar("SELECT user_id FROM chat_messages WHERE id = ? AND room_id = ?")
        .bind(message_id)
        .bind(room_id)
        .fetch_optional(pool)
        .await
}

/// 본문을 비우고 삭제 표시한다. 행은 남겨 다시 붙은 화면에 삭제를 알린다.
/// 이번에 지웠으면 true, 이미 지워져 있었으면 false.
pub async fn delete(pool: &DbPool, message_id: i64) -> Result<bool, sqlx::Error> {
    let done = dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE chat_messages SET content = '', deleted_at = {} \
         WHERE id = ? AND deleted_at IS NULL",
        dialect::UTC_NOW
    )))
    .bind(message_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_length_boundaries() {
        let ok = |s: &str| check_content(s, &[]);
        assert_eq!(ok("가"), Ok("가".into()));
        assert_eq!(ok(&"가".repeat(500)).unwrap().chars().count(), 500);
        assert_eq!(ok(&"😀".repeat(501)), Err(Reject::TOO_LONG));
        assert_eq!(ok(&format!("  {}\n", "a".repeat(500))).unwrap().len(), 500);
        for blank in ["", "  \r\n\t", "\0", "\u{200B}\u{FEFF}", "\u{3164}"] {
            assert_eq!(ok(blank), Err(Reject::EMPTY), "{blank:?}");
        }
        assert_eq!(ok("a\r\nb\0"), Ok("a\nb".into()));
        assert_eq!(ok("<b>x</b>"), Ok("<b>x</b>".into()), "본문은 평문 그대로");
    }

    #[test]
    fn links_and_blocked_words() {
        let words = ["금칙어".to_string(), "SpAm".to_string()];
        let two = "https://a.kr http://b.kr";
        assert!(check_content(two, &words).is_ok());
        let three = format!("{two} https://c.kr");
        assert_eq!(check_content(&three, &words), Err(Reject::TOO_MANY_LINKS));
        for bad in ["이건 금칙어다", "SPAM!"] {
            assert_eq!(check_content(bad, &words), Err(Reject::BLOCKED_WORD));
        }
    }

    #[test]
    fn client_id_must_be_a_hyphenated_uuid() {
        let id = "0B9C7A4E-1111-4222-8333-444455556666";
        assert_eq!(parse_client_id(id), Some(id.to_lowercase()));
        for bad in ["", "x", "0b9c7a4e111142228333444455556666"] {
            assert_eq!(parse_client_id(bad), None);
        }
    }
}
