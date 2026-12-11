//! 공감(좋아요) 토글 (이슈 #136). 상세를 열람할 수 있는 글에만, 회원만 누를 수 있다.

use super::board::{load_board, not_found_counted, NOT_FOUND_POST};
use crate::app::models::post::Post;
use crate::app::services::{
    board_search,
    board_url::ListQuery,
    like as svc,
    policy::{self, Viewer},
    scheduled_publish,
};
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;

pub async fn toggle(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = match ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0)
    {
        Some(id) => Post::find(&ctx.db, id)
            .await?
            .filter(|p| p.board_id == board.id && p.deleted_at.is_none()),
        None => None,
    };
    let viewer = policy::viewer(&ctx).await;
    // 예약 발행 전 글은 작성자·운영자 외에는 존재 자체를 숨긴다(이슈 #134)
    let post = match post {
        Some(p) if scheduled_publish::post_is_published(&p) || policy::can_edit(&p, viewer) => p,
        _ => return Err(not_found_counted(&ctx, NOT_FOUND_POST).await),
    };
    let lq = ListQuery::from_ctx(&ctx);
    let back = format!("/b/{}/{}{}", board.slug, post.id, lq.to_query());
    if !policy::can_read(&board, viewer) || !policy::can_read_post(&post, viewer) {
        return Err(policy::denied(viewer, &back));
    }
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return Err(policy::denied(viewer, &back));
    };
    let liked = svc::toggle_like(&ctx.db, post.id, uid).await?;
    board_search::forget_board_caches(&ctx, board.id).await;
    let msg = if liked {
        "공감했습니다."
    } else {
        "공감을 취소했습니다."
    };
    ctx.session.set_flashdata("success", msg).await?;
    ctx.redirect(&back)
}
