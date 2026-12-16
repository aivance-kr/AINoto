//! 어떤 라우트에도 맞지 않는 요청의 404 (이슈 #125).
//! axum 의 기본 404 는 전역 필터를 거치지 않아 스캐너 경로(`/wp-login.php` 등)를 IP 차단 필터가 볼 수 없다.
//! 마지막 순위의 catch-all 라우트로 받아 필터를 거치게 하고, 응답은 기본 404(빈 본문)와 같게 유지한다.
//! 이 404 도 "1시간 내 서로 다른 경로 10개" 카운터에 센다(임의 경로 스캔 방어, 이슈 #243).

use crate::app::controllers::seo;
use crate::app::services::{ip_block, page_visit, redirect};
use crate::framework::core::{AppResult, Ctx};
use axum::{http::StatusCode, response::IntoResponse};

pub async fn index(ctx: Ctx) -> AppResult {
    // IndexNow 키 파일 `/{키}.txt` (이슈 #132). 키를 화면에서 바꾸므로 부팅 때 라우트를 고정하지 않는다
    if let Some(r) = seo::indexnow_key_file(&ctx.path) {
        return Ok(r);
    }
    // 등록된 리다이렉트가 있으면 404 대신 이동시킨다(이슈 #139)
    if let Some(r) = redirect::response_for_404(&ctx.db, &ctx.method, &ctx.path).await {
        return Ok(r);
    }
    ip_block::record_not_found(&ctx.cache, &ctx.db, &ctx.ip, &ctx.path).await;
    // 404 는 방문 통계에서 뺀다(이슈 #244)
    page_visit::forget(&ctx.db, &ctx.ip, &ctx.path).await;
    Ok(StatusCode::NOT_FOUND.into_response())
}
