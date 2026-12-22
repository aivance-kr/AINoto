//! 운영자 채팅 차단 (이슈 #41). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 채팅이 꺼져 있어도 쓸 수 있다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::services::board_url::ListQuery;
use crate::app::services::chat_hub::{ChatHub, Close};
use crate::app::services::{banner, chat_admin};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use std::sync::Arc;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "차단 항목을 찾을 수 없습니다.");
const NO_ADMIN: (StatusCode, &str) = (StatusCode::UNAUTHORIZED, "다시 로그인해 주세요.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/chat/bans";
const MAX_REASON_CHARS: usize = 255;

pub async fn index(ctx: Ctx) -> AppResult {
    let q = ListQuery::from_ctx(&ctx);
    let (items, total) = chat_admin::bans(&ctx.db, q.page, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/chat_bans.html",
        minijinja::context! {
            items, total, total_pages, pages, prev_url, next_url,
            base => BASE,
            max_reason => MAX_REASON_CHARS,
        },
    )
}

struct Input {
    user_id: i64,
    reason: String,
    expires_at: Option<DateTime<Utc>>,
}

async fn read_form(ctx: &Ctx) -> Result<Result<Input, &'static str>, AppError> {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim());
    let reason = get("reason").to_string();
    if reason.chars().count() > MAX_REASON_CHARS {
        return Ok(Err("사유는 255자까지 쓸 수 있습니다."));
    }
    let Ok(expires_at) = banner::parse_period(get("expires_at")) else {
        return Ok(Err("차단 기한이 올바르지 않습니다(2037년까지)."));
    };
    if expires_at.is_some_and(|t| t <= Utc::now()) {
        return Ok(Err("차단 기한은 지금보다 뒤여야 합니다."));
    }
    let Some((user_id, role)) = chat_admin::find_member(&ctx.db, get("member")).await? else {
        return Ok(Err(
            "회원을 찾을 수 없습니다. 이메일이나 회원 번호를 확인해 주세요.",
        ));
    };
    // 운영자는 스스로 해제할 수 있어 차단이 뜻이 없다
    if role == "admin" {
        return Ok(Err(
            "운영자는 차단할 수 없습니다. 먼저 회원으로 바꿔 주세요.",
        ));
    }
    Ok(Ok(Input {
        user_id,
        reason,
        expires_at,
    }))
}

/// 차단하고 그 회원의 열린 연결을 모두 끊는다.
pub async fn store(ctx: Ctx, hub: Arc<ChatHub>) -> AppResult {
    let input = match read_form(&ctx).await? {
        Ok(v) => v,
        Err(msg) => {
            ctx.session.set_flashdata("error", msg).await?;
            return ctx.redirect(BASE);
        }
    };
    let admin_id: i64 = ctx.session.get("admin_id").await.ok_or(NO_ADMIN)?;
    chat_admin::ban(
        &ctx.db,
        input.user_id,
        &input.reason,
        input.expires_at,
        admin_id,
    )
    .await?;
    // 저장한 뒤 끊어야 그 사이 다시 붙은 연결이 남지 않는다
    hub.kick_user(input.user_id, None, Close::BANNED);
    ctx.session
        .set_flashdata("success", "회원의 채팅을 차단했습니다.")
        .await?;
    ctx.redirect(BASE)
}

/// 해제(행 삭제). 만료된 기록을 지울 때도 쓴다.
pub async fn delete(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    if !chat_admin::unban(&ctx.db, id).await? {
        return Err(NOT_FOUND.into());
    }
    ctx.session
        .set_flashdata("success", "차단을 해제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
