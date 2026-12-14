//! 운영자 IP 차단 목록 (이슈 #125). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::models::blocked_ip::BlockedIp;
use crate::app::services::board_url::ListQuery;
use crate::app::services::ip_block::{self, Reason};
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;
use std::net::IpAddr;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "차단 항목을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/blocked-ips";
const MAX_NOTE_CHARS: usize = 255;

pub async fn index(ctx: Ctx) -> AppResult {
    let q = ListQuery::from_ctx(&ctx);
    let (items, total) = ip_block::list(&ctx.db, q.page, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/blocked_ips/index.html",
        minijinja::context! {
            items, total, total_pages, pages, prev_url, next_url,
            base => BASE,
            max_note => MAX_NOTE_CHARS,
        },
    )
}

/// 수동 추가: 무기한 차단. IP 형식을 검증하고 정규화한 문자열로 저장한다.
pub async fn store(ctx: Ctx) -> AppResult {
    let raw = ctx.post("ip").map(|s| s.trim()).unwrap_or("");
    let note = ctx.post("note").map(|s| s.trim()).unwrap_or("");
    if note.chars().count() > MAX_NOTE_CHARS {
        ctx.session
            .set_flashdata("error", "메모가 너무 깁니다.")
            .await?;
        return ctx.redirect(BASE);
    }
    let Ok(ip) = raw.parse::<IpAddr>() else {
        ctx.session
            .set_flashdata("error", "올바른 IP 주소가 아닙니다.")
            .await?;
        return ctx.redirect(BASE);
    };
    let admin_id: Option<i64> = ctx.session.get("admin_id").await;
    ip_block::block_ip(
        &ctx.cache,
        &ctx.db,
        &ip_block::normalize_ip(&ip.to_string()),
        Reason::Manual,
        None,
        admin_id,
        note,
    )
    .await?;
    ctx.session
        .set_flashdata("success", "IP를 차단했습니다.")
        .await?;
    ctx.redirect(BASE)
}

/// 해제(행 삭제). 만료된 행 정리에도 쓴다.
pub async fn delete(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    if !BlockedIp::delete(&ctx.db, id).await? {
        return Err(NOT_FOUND.into());
    }
    if let Err(e) = ctx.cache.forget(ip_block::CACHE_KEY).await {
        tracing::warn!(error = %e, "차단 IP 목록 캐시 삭제 실패");
    }
    ctx.session
        .set_flashdata("success", "차단을 해제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
