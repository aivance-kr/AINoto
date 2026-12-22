//! 실시간 채팅 사용자 화면 (이슈 #39). 로그인 회원만 볼 수 있고, 꺼져 있으면 모든 경로가 404 다.

use crate::app::controllers::board::not_found_counted;
use crate::app::models::chat::ChatRoom;
use crate::app::services::policy::{self, Viewer};
use crate::app::services::{chat, i18n, page_visit, site};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::{http::StatusCode, response::IntoResponse};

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
pub async fn index(ctx: Ctx) -> AppResult {
    ensure_enabled(&ctx).await?;
    let viewer = signed_in(&ctx).await?;
    let rooms = chat::rooms_for(&ctx.db, viewer).await?;
    i18n::render(
        &ctx,
        "chat/index.html",
        minijinja::context! {
            user => true,
            rooms => rooms,
            is_admin => matches!(viewer, Viewer::Admin(_)),
        },
    )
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
