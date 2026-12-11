//! 댓글 작성·삭제 (이슈 #78, TRD §6.6). 작성 `can_comment`, 삭제 작성자·운영자(`can_delete_comment`).

use super::auth::within_limit;
use super::board::{load_board, not_found_counted, NOT_FOUND_POST};
use crate::app::models::{board::Board, comment::Comment, post::Post};
use crate::app::services::{
    board_url::ListQuery,
    comment as svc, hooks,
    policy::{self, Viewer},
    scheduled_publish, spam, webhook,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;

const NOT_FOUND_COMMENT: (StatusCode, &str) = (StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");

fn parse_id(ctx: &Ctx, key: &str) -> Option<i64> {
    ctx.param(key)
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
}

async fn load_post(ctx: &Ctx, board: &Board) -> Result<Post, AppError> {
    let post = match parse_id(ctx, "id") {
        Some(id) => Post::find(&ctx.db, id)
            .await?
            .filter(|p| p.board_id == board.id && p.deleted_at.is_none()),
        None => None,
    };
    // 예약 발행 전 글은 작성자·운영자 외에는 존재 자체를 숨긴다(이슈 #134)
    let viewer = policy::viewer(ctx).await;
    match post {
        Some(p) if scheduled_publish::post_is_published(&p) || policy::can_edit(&p, viewer) => {
            Ok(p)
        }
        _ => Err(not_found_counted(ctx, NOT_FOUND_POST).await),
    }
}

pub async fn store(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let back = format!("/b/{}/{}{}#comments", board.slug, post.id, lq.to_query());
    // 읽을 수 없는 글에는 댓글도 달 수 없다
    if !policy::can_read(&board, viewer)
        || !policy::can_read_post(&post, viewer)
        || !policy::can_comment(&board, viewer)
    {
        return Err(policy::denied(viewer, &back));
    }
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return Err(policy::denied(viewer, &back));
    };
    // 허니팟: 봇에게 알려 주지 않도록 성공한 것처럼 돌려보낸다
    if spam::honeypot_tripped(&ctx) {
        ctx.session
            .set_flashdata("success", "댓글을 등록했습니다.")
            .await?;
        return ctx.redirect(&back);
    }
    if !within_limit(
        &ctx,
        &format!("comment:{}", ctx.ip),
        svc::COMMENT_IP_MAX,
        svc::COMMENT_IP_WINDOW_SECS,
    )
    .await
    {
        ctx.session
            .set_flashdata("error", "댓글을 너무 자주 작성했습니다.")
            .await?;
        return ctx.redirect_back();
    }
    if spam::needs_captcha(&ctx, viewer).await? && !spam::verify_captcha(&ctx).await? {
        ctx.session
            .set_flashdata("error", "자동가입 방지 답이 올바르지 않습니다.")
            .await?;
        return ctx.redirect_back();
    }
    match svc::validate(ctx.post("content").map(String::as_str).unwrap_or("")) {
        Ok(content) => {
            let blocked = spam::blocked_words(&ctx.db).await?;
            let (status, msg) = if spam::is_suspicious(&content, &blocked) {
                ("pending", "댓글은 운영자 승인 후 표시됩니다.")
            } else {
                ("approved", "댓글을 등록했습니다.")
            };
            let comment_id = svc::add_comment(&ctx.db, post.id, uid, &content, status).await?;
            // 승인된 댓글이 공개 글에 달린 경우만 알린다(이슈 #142). 본문은 담지 않는다
            if status == "approved"
                && board.perm_read == "all"
                && !post.is_secret
                && scheduled_publish::post_is_published(&post)
            {
                let url = format!(
                    "{}/b/{}/{}#comment-{comment_id}",
                    crate::app::services::seo::site_base_url(),
                    board.slug,
                    post.id
                );
                hooks::emit(
                    &ctx,
                    webhook::COMMENT_CREATED,
                    &post.title,
                    serde_json::json!({ "id": comment_id, "post_id": post.id, "post_title": post.title, "url": url }),
                )
                .await;
            }
            ctx.session.set_flashdata("success", msg).await?;
        }
        Err(msg) => ctx.session.set_flashdata("error", msg).await?,
    }
    ctx.redirect(&back)
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let back = format!("/b/{}/{}{}#comments", board.slug, post.id, lq.to_query());
    if !policy::can_read_post(&post, viewer) {
        return Err(policy::denied(viewer, &back));
    }
    let cid = parse_id(&ctx, "cid").ok_or(NOT_FOUND_COMMENT)?;
    let comment = Comment::find(&ctx.db, cid)
        .await?
        .filter(|c| c.post_id == post.id)
        .ok_or(NOT_FOUND_COMMENT)?;
    if !policy::can_delete_comment(comment.user_id, viewer) {
        return Err(policy::denied(viewer, &back));
    }
    if svc::trash_comment(&ctx.db, post.id, comment.id).await? {
        // 삭제 알림(이슈 #149): 공개 글의 승인 댓글만, id 만 담는다
        if comment.status == "approved"
            && board.perm_read == "all"
            && !post.is_secret
            && scheduled_publish::post_is_published(&post)
        {
            hooks::emit(
                &ctx,
                webhook::COMMENT_DELETED,
                &post.title,
                serde_json::json!({ "id": comment.id, "post_id": post.id }),
            )
            .await;
        }
        ctx.session
            .set_flashdata("success", "댓글을 휴지통으로 이동했습니다.")
            .await?;
    }
    ctx.redirect(&back)
}
