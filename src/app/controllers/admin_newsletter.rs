//! 운영자 뉴스레터 구독자 화면·CSV (이슈 #146). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::services::{newsletter, upload};
use crate::framework::core::{AppResult, Ctx};
use axum::http::header;
use axum::response::IntoResponse;

const BASE: &str = "/admin/newsletter";
const PER_PAGE: i64 = 50;
/// CSV 내보내기 상한(메모리 보호)
const EXPORT_MAX: i64 = 100_000;

pub async fn index(ctx: Ctx) -> AppResult {
    let status = ctx
        .get("status")
        .map(|s| s.as_str())
        .filter(|s| newsletter::STATUSES.contains(s));
    let page: i64 = ctx
        .get("page")
        .and_then(|p| p.parse().ok())
        .filter(|p| *p >= 1)
        .unwrap_or(1);
    let items = newsletter::list(&ctx.db, status, PER_PAGE + 1, (page - 1) * PER_PAGE).await?;
    let has_next = items.len() as i64 > PER_PAGE;
    let items: Vec<_> = items.into_iter().take(PER_PAGE as usize).collect();
    let mut counts = Vec::new();
    for s in newsletter::STATUSES {
        counts.push((s, newsletter::count_by_status(&ctx.db, s).await?));
    }
    ctx.view(
        "admin/newsletter/index.html",
        minijinja::context! {
            items, counts, status, page, has_next, base => BASE,
            prev => page - 1, next => page + 1,
        },
    )
}

pub async fn export(ctx: Ctx) -> AppResult {
    let rows = newsletter::list(&ctx.db, None, EXPORT_MAX, 0).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                upload::content_disposition("newsletter-subscribers.csv"),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        newsletter::to_csv(&rows),
    )
        .into_response())
}

pub async fn delete(ctx: Ctx) -> AppResult {
    if let Some(id) = ctx.param("id").and_then(|v| v.parse::<i64>().ok()) {
        newsletter::delete(&ctx.db, id).await?;
        ctx.session
            .set_flashdata("success", "구독자를 삭제했습니다.")
            .await?;
    }
    ctx.redirect(BASE)
}
