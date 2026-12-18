//! 홈 페이지(GET /): 현재 방문자가 목록을 볼 수 있는 게시판 안내.

use crate::app::models::board::Board;
use crate::app::services::home_feed;
use crate::app::services::plugin;
use crate::app::services::policy::{self, Viewer};
use crate::app::services::seo;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;

pub async fn index(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    let boards: Vec<Board> = Board::query()
        .order_by("id", "ASC")
        .get(&ctx.db)
        .await?
        .into_iter()
        .filter(|b| policy::can_list(b, viewer))
        .collect();
    let (cards, feed) = home_feed::load(&ctx.db, &ctx.cache, viewer, &boards).await?;
    let slots = plugin::render_slots(&ctx.db, viewer).await?;
    ctx.view(
        "home/index.html",
        minijinja::context! {
            user => viewer != Viewer::Guest,
            seo => seo::for_home(),
            boards,
            cards,
            feed,
            slots,
        },
    )
}
