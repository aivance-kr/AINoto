//! 공개 동적 페이지 (이슈 #153): `GET /page/:slug`. 비활성·없는 페이지는 404 다.

use crate::app::services::policy::{self, Viewer};
use crate::app::services::{
    html_sanitizer, ip_block, page, post_write::make_summary, redirect, seo,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

pub async fn show(ctx: Ctx) -> AppResult {
    let slug = ctx.param("slug").cloned().unwrap_or_default();
    if let Some(p) = page::find_enabled_by_slug(&ctx.db, &slug).await? {
        let viewer = policy::viewer(&ctx).await;
        // 저장분이 오염돼도 화면에서 한 번 더 걸러 이중 방어한다
        let content = html_sanitizer::sanitize_page(&p.content);
        return ctx.view(
            "page/show.html",
            minijinja::context! {
                user => viewer != Viewer::Guest,
                seo => seo::for_page(&p, &make_summary(&content)),
                title => p.title,
                content,
            },
        );
    }
    // 슬러그를 바꾼 페이지의 옛 주소는 리다이렉트로 보낸다(이슈 #139)
    if let Some(r) = redirect::response_for_404(&ctx.db, &ctx.method, &ctx.path).await {
        return Err(AppError::Response(r));
    }
    ip_block::record_not_found(&ctx.cache, &ctx.db, &ctx.ip, &ctx.path).await;
    Err(AppError::Status(
        StatusCode::NOT_FOUND,
        "페이지를 찾을 수 없습니다.".into(),
    ))
}
