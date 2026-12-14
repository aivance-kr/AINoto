//! 운영자 방문 통계 (이슈 #140). 읽기 전용이며 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::services::page_visit;
use crate::app::services::view_count::seoul_today;
use crate::framework::core::{AppResult, Ctx};

pub async fn index(ctx: Ctx) -> AppResult {
    let days = page_visit::normalize_days(ctx.get("days").map(String::as_str));
    let today = seoul_today(chrono::Utc::now());
    let daily = page_visit::daily(&ctx.db, today, days).await?;
    let paths = page_visit::top_paths(&ctx.db, today, days).await?;
    let referrers = page_visit::top_referrers(&ctx.db, today, days).await?;
    let exits = page_visit::top_exits(&ctx.db, today, days).await?;
    ctx.view(
        "admin/stats.html",
        minijinja::context! {
            days,
            allowed_days => page_visit::ALLOWED_DAYS,
            daily,
            paths,
            referrers,
            exits,
        },
    )
}
