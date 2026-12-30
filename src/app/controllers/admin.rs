//! 운영자 대시보드 (이슈 #79, 통계 #127, 운영 점검 #90). 읽기 전용이며 집계는 `admin_stats`, 점검은 `ops_health` 서비스가 맡는다.

use crate::app::services::{admin_stats, ops_health};
use crate::framework::core::{AppResult, Ctx};

pub async fn index(ctx: Ctx) -> AppResult {
    let s = admin_stats::stats(&ctx.db).await?;
    let health = ops_health::checks(&ctx.db).await;
    ctx.view(
        "admin/index.html",
        minijinja::context! { stats => s, health => health },
    )
}
