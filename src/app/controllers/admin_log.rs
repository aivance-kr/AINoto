//! 운영자 활동 로그 (이슈 #123). 읽기 전용이라 수정·삭제 경로가 없다.
//! 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::services::admin_log;
use crate::app::services::board_url::ListQuery;
use crate::framework::core::{AppResult, Ctx};

const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/logs";

pub async fn index(ctx: Ctx) -> AppResult {
    let q = ListQuery::from_ctx(&ctx);
    let (logs, total) = admin_log::list(&ctx.db, q.page, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/logs/index.html",
        minijinja::context! { logs, total, total_pages, pages, prev_url, next_url },
    )
}
