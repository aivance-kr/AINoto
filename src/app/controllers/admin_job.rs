//! 운영자 실패한 작업 화면 (이슈 #136). 인증은 `/admin` 그룹의 AdminFilter, 활동 기록은 AdminLogFilter 가 맡는다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::services::board_url::ListQuery;
use crate::app::services::failed_job::{self, Retry};
use crate::framework::core::{AppResult, Ctx};
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "실패한 작업을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/jobs";

fn job_id(ctx: &Ctx) -> Result<i64, (StatusCode, &'static str)> {
    ctx.param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)
}

pub async fn index(ctx: Ctx) -> AppResult {
    let q = ListQuery::from_ctx(&ctx);
    let (items, total) = failed_job::list(&ctx.db, q.page, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/jobs/index.html",
        minijinja::context! {
            items, total, total_pages, pages, prev_url, next_url,
            base => BASE,
        },
    )
}

pub async fn retry(ctx: Ctx) -> AppResult {
    let (kind, message) = match failed_job::retry(&ctx.db, job_id(&ctx)?).await? {
        Retry::Queued => (
            "success",
            "작업을 큐에 다시 넣었습니다. 또 실패하면 이 목록에 다시 나타납니다.",
        ),
        Retry::DeadLink => (
            "error",
            "메일에 담긴 링크가 만료되었거나 더 이상 쓸 수 없어 다시 보내지 않았습니다. 필요하면 받는 사람이 다시 신청해야 합니다.",
        ),
        Retry::NotFound => return Err(NOT_FOUND.into()),
    };
    ctx.session.set_flashdata(kind, message).await?;
    ctx.redirect(BASE)
}

pub async fn delete(ctx: Ctx) -> AppResult {
    if !failed_job::delete(&ctx.db, job_id(&ctx)?).await? {
        return Err(NOT_FOUND.into());
    }
    ctx.session
        .set_flashdata("success", "실패한 작업을 삭제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
