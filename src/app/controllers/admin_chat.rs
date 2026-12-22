//! 운영자 채팅방 관리와 채팅 켜기/끄기 (이슈 #39). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 방은 지우지 않고 비활성으로 둔다(대화 기록 보존).

use crate::app::controllers::board::valid_slug;
use crate::app::models::chat::ChatRoom;
use crate::app::services::chat_hub::{ChatHub, Close};
use crate::app::services::{chat, chat_admin, policy, site};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use crate::framework::db_value::DbValue;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

const BASE: &str = "/admin/chat";
const VIEW: &str = "admin/chat_rooms.html";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "채팅방을 찾을 수 없습니다.");
const SLUG_TAKEN: &str = "이미 사용 중인 슬러그입니다.";

/// 폼 값. `old()` 기본값은 문자열만 받으므로 모두 문자열로 둔다.
#[derive(Serialize)]
struct FormVals {
    slug: String,
    name: String,
    description: String,
    perm: String,
    sort_order: String,
    is_active: &'static str,
}

impl Default for FormVals {
    fn default() -> Self {
        Self {
            slug: String::new(),
            name: String::new(),
            description: String::new(),
            perm: "member".into(),
            sort_order: "0".into(),
            is_active: "1",
        }
    }
}

impl From<&ChatRoom> for FormVals {
    fn from(r: &ChatRoom) -> Self {
        Self {
            slug: r.slug.clone(),
            name: r.name.clone(),
            description: r.description.clone().unwrap_or_default(),
            perm: r.perm.clone(),
            sort_order: r.sort_order.to_string(),
            is_active: if r.is_active { "1" } else { "0" },
        }
    }
}

async fn load(ctx: &Ctx) -> Result<ChatRoom, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(ChatRoom::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

pub async fn index(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    let rooms = chat::all_rooms(&ctx.db).await?;
    let retention = chat_admin::retention_days(&ctx.db).await?;
    ctx.view(
        VIEW,
        minijinja::context! {
            rooms => rooms,
            enabled => site::chat_enabled(),
            online => hub.online_total(),
            online_by_room => hub.online_by_room(),
            // 잘못 저장된 값이면 비워 보여 다시 정하게 한다
            retention => retention.map_or_else(String::new, |d| d.to_string()),
            max_retention => chat_admin::MAX_RETENTION_DAYS,
            v => FormVals::default(),
            action => BASE,
            is_edit => false,
        },
    )
}

/// `GET /admin/chat/online` — 접속 인원 JSON. 화면이 뜬 뒤 숫자를 다시 맞춘다.
pub async fn online(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    let rooms = chat::all_rooms(&ctx.db).await?;
    let body = json!({ "total": hub.online_total(), "rooms": hub.online_in(&rooms) });
    Ok(([(header::CACHE_CONTROL, "no-store")], axum::Json(body)).into_response())
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let room = load(&ctx).await?;
    ctx.view(
        VIEW,
        minijinja::context! {
            v => FormVals::from(&room),
            action => format!("{BASE}/{}", room.id),
            is_edit => true,
        },
    )
}

/// 오류 안내 후 이전 화면으로 돌려보낸다.
async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

/// 폼 검증. 통과하면 저장할 (슬러그, 컬럼 값) 을 돌려준다.
async fn validate(
    ctx: &Ctx,
    slug_rule: &str,
) -> Result<Result<(String, Vec<(&'static str, DbValue)>), &'static str>, AppError> {
    ctx.validate_or_back(&[
        ("slug=슬러그", slug_rule),
        ("name=이름", "required|max_length[80]"),
        ("description=설명", "max_length[255]"),
        ("perm=입장 권한", "required|in_list[member,admin]"),
        ("sort_order=정렬 순서", "required"),
        ("is_active=사용 여부", "required|in_list[1,0]"),
    ])
    .await?;
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim()).to_string();
    let (slug, name, perm) = (get("slug"), get("name"), get("perm"));
    if !valid_slug(&slug) {
        return Ok(Err("슬러그는 영소문자·숫자·하이픈 2~40자여야 합니다."));
    }
    if chat::is_reserved_slug(&slug) {
        return Ok(Err("시스템이 쓰는 슬러그입니다. 다른 값을 입력해 주세요."));
    }
    if name.is_empty() {
        return Ok(Err("이름을 입력해 주세요."));
    }
    if !policy::is_valid_write_perm(&perm) {
        return Ok(Err("입장 권한은 회원 또는 운영자여야 합니다."));
    }
    let Ok(sort_order) = get("sort_order").parse::<i32>() else {
        return Ok(Err("정렬 순서는 정수여야 합니다."));
    };
    let vals = vec![
        ("slug", slug.clone().into()),
        ("name", name.into()),
        ("description", get("description").into()),
        ("perm", perm.into()),
        ("sort_order", sort_order.into()),
        ("is_active", (get("is_active") == "1").into()),
    ];
    Ok(Ok((slug, vals)))
}

/// 쓰기 실패가 사전 검증 뒤 동시 저장 경쟁(슬러그 UNIQUE 위반)인지 확인한다.
async fn slug_taken(ctx: &Ctx, slug: &str, except_id: i64) -> bool {
    crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM chat_rooms WHERE {} AND id <> ?",
        crate::framework::dialect::eq_ci("slug")
    )))
    .bind(slug)
    .bind(except_id)
    .fetch_one(&ctx.db)
    .await
    .map(|n| n > 0)
    .unwrap_or(false)
}

pub async fn store(ctx: Ctx) -> AppResult {
    let (slug, vals) = match validate(&ctx, "required|unique[chat_rooms.slug]").await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, msg).await,
    };
    if let Err(e) = ChatRoom::insert(&ctx.db, &vals).await {
        if slug_taken(&ctx, &slug, 0).await {
            return reject(&ctx, SLUG_TAKEN).await;
        }
        return Err(e);
    }
    ctx.session
        .set_flashdata("success", "채팅방을 만들었습니다.")
        .await?;
    ctx.redirect(BASE)
}

pub async fn update(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    let room = load(&ctx).await?;
    let rule = format!("required|unique[chat_rooms.slug,{}]", room.id);
    let (slug, vals) = match validate(&ctx, &rule).await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, msg).await,
    };
    if let Err(e) = ChatRoom::update(&ctx.db, room.id, &vals).await {
        if slug_taken(&ctx, &slug, room.id).await {
            return reject(&ctx, SLUG_TAKEN).await;
        }
        return Err(e);
    }
    if ctx.post("is_active").map(|s| s.as_str()) != Some("1") {
        hub.kick_room(room.id, Close::CLOSED);
    } else if ctx.post("perm").map(|s| s.trim()) != Some(room.perm.as_str()) {
        // 다시 붙을 때 새 권한으로 판정받는다
        hub.kick_room(room.id, Close::RECONNECT);
    }
    ctx.session
        .set_flashdata("success", "채팅방을 저장했습니다.")
        .await?;
    ctx.redirect(BASE)
}

/// `POST /admin/chat/toggle` — `enabled=1|0`. 뒤집기가 아니라 원하는 상태를 받아 두 번 눌러도 결과가 같다.
pub async fn toggle(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    let (value, msg) = match ctx.post("enabled").map(|s| s.as_str()) {
        Some("1") => (Some("1"), "채팅을 켰습니다."),
        Some("0") => (None, "채팅을 껐습니다. 방과 대화 기록은 그대로 남습니다."),
        _ => return reject(&ctx, "잘못된 요청입니다.").await,
    };
    site::set_setting(&ctx.db, site::KEY_CHAT_ENABLED, value).await?;
    site::refresh(&ctx.db).await?;
    if value.is_none() {
        // 설정을 먼저 끈 뒤 끊어야 그 사이 새로 들어오는 연결이 남지 않는다
        hub.kick_all(Close::CLOSED);
    }
    ctx.session.set_flashdata("success", msg).await?;
    ctx.redirect(BASE)
}

/// `POST /admin/chat/retention` — 메시지 보존 일수(0 은 무기한). 새벽 정리 작업이 이 값을 쓴다.
pub async fn retention(ctx: Ctx) -> AppResult {
    let raw = ctx.post("days").map_or("", |s| s.as_str());
    let Some(days) = chat_admin::parse_retention(raw) else {
        return reject(&ctx, "보존 기간은 0~3650일이어야 합니다.").await;
    };
    let value = days.to_string();
    site::set_setting(&ctx.db, site::KEY_CHAT_RETENTION, Some(&value)).await?;
    ctx.session
        .set_flashdata("success", "메시지 보존 기간을 저장했습니다.")
        .await?;
    ctx.redirect(BASE)
}
