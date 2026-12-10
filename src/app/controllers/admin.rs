//! 운영자 대시보드 (이슈 #79, 통계 #127). 읽기 전용이며 집계는 `admin_stats` 서비스가 맡는다.

use crate::app::services::admin_stats;
use crate::framework::core::{AppResult, Ctx};

pub async fn index(ctx: Ctx) -> AppResult {
    let s = admin_stats::stats(&ctx.db).await?;
    ctx.view("admin/index.html", minijinja::context! { stats => s })
}
