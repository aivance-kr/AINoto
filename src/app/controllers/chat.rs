//! 실시간 채팅 사용자 화면 (이슈 #39)과 웹소켓 연결(이슈 #40). 로그인 회원만 쓸 수 있고,
//! 꺼져 있으면 모든 경로가 404 다. 웹소켓은 세션을 읽지 않고 입장권(첫 프레임)으로만 인증한다.

use crate::app::controllers::board::not_found_counted;
use crate::app::models::chat::ChatRoom;
use crate::app::services::chat::Reject;
use crate::app::services::chat_hub::{ChatHub, Close, Joined, Person, Ticket};
use crate::app::services::policy::{self, Viewer};
use crate::app::services::session_auth::{self, Slot};
use crate::app::services::{admin_log, chat, i18n, page_visit, site, spam, view_count};
use crate::framework::core::{AppError, AppResult, AppState, Ctx, WsLimits};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::{http::header, http::StatusCode, response::IntoResponse};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::{interval_at, sleep_until, timeout, Instant};

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");

/// 채팅이 꺼져 있으면 404. 운영자가 끈 것이지 탐색 공격이 아니므로 IP 차단 횟수에는 넣지 않는다.
async fn ensure_enabled(ctx: &Ctx) -> Result<(), AppError> {
    if site::chat_enabled() {
        return Ok(());
    }
    page_visit::forget(&ctx.db, &ctx.ip, &ctx.path).await;
    Err(NOT_FOUND.into())
}

/// 로그인한 열람자. 비회원은 방이 있는지 알리지 않고 로그인으로 보낸다.
async fn signed_in(ctx: &Ctx) -> Result<Viewer, AppError> {
    match policy::viewer(ctx).await {
        Viewer::Guest => Err(policy::denied(Viewer::Guest, &ctx.path)),
        v => Ok(v),
    }
}

async fn find_room(ctx: &Ctx) -> Result<Option<ChatRoom>, sqlx::Error> {
    let slug = ctx.param("slug").map_or("", |s| s.as_str());
    chat::find_active_room(&ctx.db, slug).await
}

/// `GET /chat` — 들어갈 수 있는 방 목록
pub async fn index(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = signed_in(&ctx).await?;
    let rooms = chat::rooms_for(&ctx.db, viewer).await?;
    i18n::render(
        &ctx,
        "chat/index.html",
        minijinja::context! {
            user => true,
            rooms => rooms,
            online => hub.online_by_room(),
            is_admin => matches!(viewer, Viewer::Admin(_)),
        },
    )
}

/// `GET /chat/ws/online` — 들어갈 수 있는 방의 접속 인원 JSON. 방에서 나오며 연 목록은 이전 연결이
/// 닫히기 전에 그려져 나간 사람까지 세므로, 화면이 뜬 뒤 다시 묻는다. `ws` 는 방 슬러그로 쓸 수 없다.
pub async fn online(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    if viewer == Viewer::Guest {
        return json_error(&ctx, StatusCode::UNAUTHORIZED, "chat.error_login");
    }
    let rooms = chat::rooms_for(&ctx.db, viewer).await?;
    let body = axum::Json(json!({ "rooms": hub.online_in(&rooms) }));
    Ok(([(header::CACHE_CONTROL, "no-store")], body).into_response())
}

/// `GET /chat/:slug` — 최근 메시지를 서버에서 그린 방 화면
pub async fn show(ctx: Ctx) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = signed_in(&ctx).await?;
    let Some(room) = find_room(&ctx).await? else {
        return Err(not_found_counted(&ctx, NOT_FOUND).await);
    };
    if !policy::can_enter_chat(&room, viewer) {
        return Err(policy::denied(viewer, &ctx.path));
    }
    let page = chat::messages(&ctx.db, room.id, None, i18n::lang_of_path(&ctx.path)).await?;
    i18n::render(
        &ctx,
        "chat/room.html",
        minijinja::context! {
            user => true,
            room => room,
            messages => page.messages,
            has_more => page.has_more,
            max_chars => chat::MAX_CHARS,
        },
    )
}

fn json_error(ctx: &Ctx, status: StatusCode, key: &str) -> AppResult {
    let msg = i18n::translate(i18n::lang_of_path(&ctx.path), key, &[]);
    Ok((status, axum::Json(serde_json::json!({ "error": msg }))).into_response())
}

/// `GET /chat/:slug/messages?before_id=` — 이전 메시지 JSON. 화면과 같은 권한으로 막는다.
pub async fn history(ctx: Ctx) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    if viewer == Viewer::Guest {
        return json_error(&ctx, StatusCode::UNAUTHORIZED, "chat.error_login");
    }
    let Some(room) = find_room(&ctx).await? else {
        return json_error(&ctx, StatusCode::NOT_FOUND, "chat.error_not_found");
    };
    if !policy::can_enter_chat(&room, viewer) {
        return json_error(&ctx, StatusCode::FORBIDDEN, "chat.error_forbidden");
    }
    let before = ctx
        .get("before_id")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| *n > 0);
    if before.is_none() {
        return json_error(&ctx, StatusCode::BAD_REQUEST, "chat.error_before_id");
    }
    let page = chat::messages(&ctx.db, room.id, before, i18n::lang_of_path(&ctx.path)).await?;
    ctx.json(page)
}

/// 입장권 발급 거절. `code` 는 웹소켓 오류 코드와 같은 값을 쓴다.
fn ticket_error(ctx: &Ctx, status: StatusCode, code: &str, key: &str) -> AppResult {
    let msg = i18n::translate(i18n::lang_of_path(&ctx.path), key, &[]);
    Ok((status, axum::Json(json!({ "error": msg, "code": code }))).into_response())
}

/// `POST /chat/:slug/ticket` — 웹소켓에 한 번 쓸 입장권. 화면과 같은 권한에 채팅 금지까지 본다.
pub async fn ticket(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let (Viewer::Member(user_id) | Viewer::Admin(user_id)) = viewer else {
        let status = StatusCode::UNAUTHORIZED;
        return ticket_error(&ctx, status, "auth_failed", "chat.error_login");
    };
    let Some(room) = find_room(&ctx).await? else {
        let status = StatusCode::NOT_FOUND;
        return ticket_error(&ctx, status, "room_closed", "chat.error_not_found");
    };
    if !policy::can_enter_chat(&room, viewer) {
        let status = StatusCode::FORBIDDEN;
        return ticket_error(&ctx, status, "forbidden", "chat.error_forbidden");
    }
    if chat::is_banned(&ctx.db, user_id).await? {
        return ticket_error(&ctx, StatusCode::FORBIDDEN, "banned", "chat.ws.banned");
    }
    let Some(stamp) = session_auth::saved_stamp(&ctx.session, Slot::User).await else {
        let status = StatusCode::UNAUTHORIZED;
        return ticket_error(&ctx, status, "auth_failed", "chat.error_login");
    };
    let token = hub.issue_ticket(Ticket {
        user_id,
        stamp,
        room_id: room.id,
        rank: viewer.rank(),
        ip_hash: view_count::ip_hash(&ctx.ip, &view_count::salt()),
    });
    let body = axum::Json(json!({ "ticket": token }));
    Ok(([(header::CACHE_CONTROL, "no-store")], body).into_response())
}

// ── 웹소켓 ──

/// 받는 텍스트 프레임 최대 바이트
const MAX_FRAME: usize = 8 * 1024;
/// 프로토콜 수신 한도. 넘으면 본문을 읽지 않고 안내 없이 끊는다.
/// `MAX_FRAME` 초과 안내(`too_long`)가 계속 나가도록 그보다 크게 잡는다.
pub const WS_LIMITS: WsLimits = WsLimits::new(64 * 1024);
/// 끊기 전 안내를 보내는 데 쓰는 최대 시간
const GOODBYE: Duration = Duration::from_secs(2);
/// 웹소켓 경로에는 언어 접두사가 없어 기본 언어로 안내한다
const WS_PATH: &str = "/chat/ws";

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Frame {
    Auth {
        ticket: String,
        #[serde(default)]
        first_seen_id: Option<i64>,
        #[serde(default)]
        last_seen_id: Option<i64>,
    },
    Send {
        client_msg_id: String,
        content: String,
    },
    Delete {
        message_id: i64,
    },
}

fn say(key: &str) -> String {
    i18n::translate(i18n::lang_of_path(WS_PATH), key, &[])
}

fn error_frame(code: &str, key: &str, client_msg_id: Option<&str>) -> String {
    json!({ "type": "error", "code": code, "message": say(key), "client_msg_id": client_msg_id })
        .to_string()
}

type Sink = SplitSink<WebSocket, Message>;

/// 이유를 알리고 끊는다. 상대가 받지 않으면 오래 기다리지 않는다.
async fn goodbye(sink: &mut Sink, close: Close) {
    let _ = timeout(GOODBYE, async {
        let text = error_frame(close.error, close.key, None);
        sink.send(Message::Text(text)).await?;
        let frame = CloseFrame {
            code: close.code,
            reason: close.error.into(),
        };
        sink.send(Message::Close(Some(frame))).await
    })
    .await;
}

fn parse(text: &str) -> Result<Frame, Close> {
    if text.len() > MAX_FRAME {
        return Err(Close::TOO_BIG);
    }
    serde_json::from_str(text).map_err(|_| Close::BAD_FRAME)
}

fn db_failed(e: sqlx::Error) -> Close {
    tracing::error!(error = %e, "채팅 DB 오류");
    Close::SERVER
}

/// `/chat/ws` 연결 하나를 끝까지 맡는다.
pub async fn socket(ws: WebSocket, state: AppState, hub: Arc<ChatHub>) {
    let (mut sink, mut stream) = ws.split();
    // 꺼져 있으면 아무것도 읽지 않고 끊는다
    if !site::chat_enabled() {
        return goodbye(&mut sink, Close::CLOSED).await;
    }
    let first = timeout(hub.limits.auth, async {
        loop {
            match stream.next().await {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Text(text))) => return Some(text),
                _ => return None,
            }
        }
    });
    let entered = match first.await {
        Ok(Some(text)) => enter(&state.db, &hub, &text).await,
        _ => Err(Close::AUTH),
    };
    let (joined, outbox, me) = match entered {
        Ok(v) => v,
        Err(close) => {
            goodbye(&mut sink, close).await;
            drain(stream).await;
            return;
        }
    };
    let writer = tokio::spawn(write_loop(
        sink,
        outbox,
        joined.kill.clone(),
        Arc::clone(&hub),
    ));
    read_loop(&mut stream, &state.db, &hub, &joined, &me).await;
    let kicked = joined.is_closed();
    drop(joined);
    let _ = writer.await;
    if kicked {
        drain(stream).await;
    }
}

/// 안내가 도착하기 전에 소켓이 닫혀 버리지 않게 상대의 닫기를 잠깐 기다린다.
async fn drain(mut stream: impl StreamExt<Item = Result<Message, axum::Error>> + Unpin) {
    let _ = timeout(Duration::from_secs(1), async {
        while let Some(Ok(_)) = stream.next().await {}
    })
    .await;
}

/// 연결한 회원과 방
struct Me {
    user_id: i64,
    room_id: i64,
    stamp: String,
    ip_hash: String,
}

type Entered = (Joined, mpsc::Receiver<Arc<str>>, Me);

/// 첫 프레임으로 인증하고 방에 넣는다. `ready` 는 항상 대기열의 첫 번째다.
async fn enter(pool: &DbPool, hub: &Arc<ChatHub>, text: &str) -> Result<Entered, Close> {
    let Ok(Frame::Auth {
        ticket,
        first_seen_id,
        last_seen_id,
    }) = parse(text)
    else {
        return Err(Close::AUTH);
    };
    let ticket = hub.take_ticket(&ticket).ok_or(Close::AUTH)?;
    let who = chat::entrant(pool, ticket.user_id, ticket.room_id, &ticket.stamp)
        .await
        .map_err(db_failed)??;
    if who.viewer.rank() != ticket.rank {
        return Err(Close::AUTH);
    }
    let person = Person {
        user_id: ticket.user_id,
        nickname: who.nickname.clone(),
    };
    // 이어받기를 읽고 방에 들어가는 사이에 메시지가 끼지 않게 순서 잠금을 쥔다
    let order = hub.order(ticket.room_id);
    let turn = order.lock().await;
    let lang = i18n::lang_of_path(WS_PATH);
    let past = chat::catch_up(pool, ticket.room_id, first_seen_id, last_seen_id, lang)
        .await
        .map_err(db_failed)?;
    let role = match who.viewer {
        Viewer::Admin(_) => "admin",
        _ => "member",
    };
    let ready = |present: &[Person]| {
        json!({
        "type": "ready",
        "me": { "user_id": ticket.user_id, "nickname": who.nickname, "role": role },
        "room": { "slug": who.room.slug, "name": who.room.name },
        "presence": present,
        "messages": past.messages,
        "deleted_ids": past.deleted_ids,
        "reset": past.reset,
        })
        .to_string()
    };
    let (joined, outbox) = hub.join(ticket.room_id, person, ready).ok_or(Close::FULL)?;
    drop(turn);
    // 들어오는 사이에 차단·방 비활성·채팅 끄기가 있었다면 그때의 강제 종료에서 빠졌을 수 있다
    chat::entrant(pool, ticket.user_id, ticket.room_id, &ticket.stamp)
        .await
        .map_err(db_failed)??;
    let me = Me {
        user_id: ticket.user_id,
        room_id: ticket.room_id,
        stamp: ticket.stamp,
        ip_hash: ticket.ip_hash,
    };
    Ok((joined, outbox, me))
}

async fn write_loop(
    mut sink: Sink,
    mut outbox: mpsc::Receiver<Arc<str>>,
    mut kill: watch::Receiver<Option<Close>>,
    hub: Arc<ChatHub>,
) {
    let limits = &hub.limits;
    let close = {
        let pump = async {
            let mut ping = interval_at(Instant::now() + limits.ping, limits.ping);
            loop {
                let next = tokio::select! {
                    text = outbox.recv() => match text {
                        Some(text) => Message::Text(text.to_string()),
                        None => return,
                    },
                    _ = ping.tick() => Message::Ping(Vec::new()),
                };
                if sink.send(next).await.is_err() {
                    return;
                }
            }
        };
        let killed = async { kill.wait_for(Option::is_some).await.ok().and_then(|c| *c) };
        tokio::select! {
            biased;
            close = killed => close,
            () = pump => None,
        }
    };
    if let Some(close) = close {
        goodbye(&mut sink, close).await;
    }
}

/// 받은 프레임을 하나씩 처리한다. 서버가 끊기로 하면(`kill`) 바로 돌아온다.
async fn read_loop(
    stream: &mut (impl StreamExt<Item = Result<Message, axum::Error>> + Unpin),
    pool: &DbPool,
    hub: &Arc<ChatHub>,
    joined: &Joined,
    me: &Me,
) {
    let limits = &hub.limits;
    let mut kill = joined.kill.clone();
    let expires = Instant::now() + limits.lifetime;
    let mut alive_until = Instant::now() + limits.pong;
    // 권한이 바뀐 회원이 듣기만 하며 남지 않게 ping 간격마다 다시 확인한다
    let mut recheck = interval_at(Instant::now() + limits.ping, limits.ping);
    loop {
        let frame = tokio::select! {
            biased;
            _ = async { kill.wait_for(Option::is_some).await.is_ok() } => return,
            () = sleep_until(expires) => return joined.close(Close::RECONNECT),
            () = sleep_until(alive_until) => return joined.close(Close::RECONNECT),
            _ = recheck.tick() => {
                if let Ok(Err(close)) = chat::entrant(pool, me.user_id, me.room_id, &me.stamp).await {
                    return expel(hub, me, close);
                }
                continue;
            }
            frame = stream.next() => frame,
        };
        alive_until = Instant::now() + limits.pong;
        let text = match frame {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Binary(_))) => return joined.close(Close::BAD_FRAME),
            Some(Ok(Message::Close(_)) | Err(_)) | None => return,
        };
        let done = match parse(&text) {
            Ok(Frame::Send {
                client_msg_id,
                content,
            }) => {
                let result = send(pool, hub, joined, me, &client_msg_id, &content).await;
                result.map_err(|no| no.or_tell(joined, Some(&client_msg_id)))
            }
            Ok(Frame::Delete { message_id }) => {
                let result = delete(pool, hub, joined, me, message_id).await;
                result.map_err(|no| no.or_tell(joined, None))
            }
            Ok(Frame::Auth { .. }) => Err(Some(Close::BAD_FRAME)),
            Err(close) => Err(Some(close)),
        };
        match done {
            Err(Some(close @ (Close::BAD_FRAME | Close::TOO_BIG))) => return joined.close(close),
            Err(Some(close)) => return expel(hub, me, close),
            _ => {}
        }
    }
}

/// 자격을 잃은 이유에 맞춰 같은 처지의 연결을 함께 끊는다.
fn expel(hub: &Arc<ChatHub>, me: &Me, close: Close) {
    match close {
        Close::CLOSED if !site::chat_enabled() => hub.kick_all(close),
        Close::CLOSED => hub.kick_room(me.room_id, close),
        Close::FORBIDDEN => hub.kick_user(me.user_id, Some(me.room_id), close),
        _ => hub.kick_user(me.user_id, None, close),
    }
}

/// 요청을 처리하지 못한 이유
enum No {
    /// 보낸 사람에게만 알리고 연결은 유지
    Reject(Reject),
    /// 연결을 끊는다
    Close(Close),
}

impl No {
    fn or_tell(self, joined: &Joined, client_msg_id: Option<&str>) -> Option<Close> {
        match self {
            Self::Close(close) => Some(close),
            Self::Reject(r) => {
                joined.send(error_frame(r.code, r.key, client_msg_id));
                None
            }
        }
    }
}

impl From<Reject> for No {
    fn from(r: Reject) -> Self {
        Self::Reject(r)
    }
}

impl From<Close> for No {
    fn from(c: Close) -> Self {
        Self::Close(c)
    }
}

impl From<sqlx::Error> for No {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "채팅 DB 오류");
        Self::Reject(Reject::SERVER)
    }
}

/// 메시지 한 건을 저장하고 방에 알린다. 이미 저장한 식별자면 규칙을 다시 보지 않고 `ack` 만 준다.
async fn send(
    pool: &DbPool,
    hub: &Arc<ChatHub>,
    joined: &Joined,
    me: &Me,
    raw_id: &str,
    raw: &str,
) -> Result<(), No> {
    let lang = i18n::lang_of_path(WS_PATH);
    let id = chat::parse_client_id(raw_id).ok_or(Close::BAD_FRAME)?;
    chat::entrant(pool, me.user_id, me.room_id, &me.stamp).await??;
    let ack = |message| json!({ "type": "ack", "client_msg_id": raw_id, "message": message });
    if let Some((room_id, message)) = chat::find_sent(pool, me.user_id, &id, lang).await? {
        if room_id != me.room_id {
            return Err(Reject::DUPLICATE.into());
        }
        joined.send(ack(message).to_string());
        return Ok(());
    }
    if !hub.allow_send(me.user_id) {
        return Err(Reject::RATE_LIMITED.into());
    }
    let content = chat::check_content(raw, &spam::blocked_words(pool).await?)?;

    let order = hub.order(me.room_id);
    let _turn = order.lock().await;
    // 차례를 기다리는 사이에 끊기로 정해졌으면 저장하지 않는다(읽기 반복이 곧 끝난다)
    if joined.is_closed() {
        return Ok(());
    }
    if !site::chat_enabled() {
        return Err(Close::CLOSED.into());
    }
    if hub.is_repeat(me.user_id, me.room_id, &content) {
        return Err(Reject::DUPLICATE.into());
    }
    let saved = chat::save(pool, me.room_id, me.user_id, &id, &content).await?;
    let (room_id, message) = chat::find_sent(pool, me.user_id, &id, lang)
        .await?
        .ok_or(Reject::SERVER)?;
    if room_id != me.room_id {
        return Err(Reject::DUPLICATE.into());
    }
    if saved {
        hub.remember(me.user_id, me.room_id, &content);
        let frame = json!({ "type": "message", "message": message });
        hub.broadcast(me.room_id, frame.to_string());
    }
    joined.send(ack(message).to_string());
    Ok(())
}

/// 자기 메시지(운영자는 모든 메시지)를 지우고 방에 알린다.
async fn delete(
    pool: &DbPool,
    hub: &Arc<ChatHub>,
    joined: &Joined,
    me: &Me,
    message_id: i64,
) -> Result<(), No> {
    let who = chat::entrant(pool, me.user_id, me.room_id, &me.stamp).await??;
    let author = chat::author_of(pool, me.room_id, message_id)
        .await?
        .ok_or(Reject::FORBIDDEN)?;
    if !policy::can_delete_chat_message(author, who.viewer) {
        return Err(Reject::FORBIDDEN.into());
    }
    let order = hub.order(me.room_id);
    let turn = order.lock().await;
    if joined.is_closed() {
        return Ok(());
    }
    // 이미 지운 메시지면 방에 다시 알리지 않는다(반복 삭제로 방 전체에 프레임을 뿌리지 못하게)
    if !chat::delete(pool, message_id).await? {
        return Ok(());
    }
    let frame = json!({ "type": "deleted", "message_id": message_id });
    hub.broadcast(me.room_id, frame.to_string());
    drop(turn); // 기록을 쓰는 동안 방의 다른 메시지를 막지 않는다
    if author != me.user_id {
        log_moderation(pool, me, &who.room.slug, message_id).await;
    }
    Ok(())
}

/// 운영자가 남의 메시지를 지운 사실을 활동 로그에 남긴다. 본문은 삭제와 함께 비워져 다른 흔적이 없다.
/// 기록 실패가 삭제를 막지는 않는다(`AdminLogFilter` 와 같다).
async fn log_moderation(pool: &DbPool, me: &Me, slug: &str, message_id: i64) {
    let path = format!("/chat/{slug}/messages/{message_id}");
    let saved = async {
        let email: String = dialect::query_scalar("SELECT email FROM users WHERE id = ?")
            .bind(me.user_id)
            .fetch_one(pool)
            .await?;
        admin_log::record(pool, me.user_id, &email, "DELETE", &path, &me.ip_hash).await
    };
    if let Err(e) = saved.await {
        tracing::error!(error = %e, admin_id = me.user_id, "채팅 메시지 삭제 기록 실패");
    }
}
