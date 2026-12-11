//! 미리보기 공유 링크 (이슈 #135). 토큰 주소(`GET /p/:token`)로 비공개·비밀·예약 글을 읽기 전용으로 보여 준다.
//! 발급·폐기는 글 작성자·운영자만 한다(`policy::can_edit`).

use super::board::{load_board, not_found_counted, render_detail, NOT_FOUND_POST};
use super::board_write::load_post;
use crate::app::models::post::Post;
use crate::app::services::{
    board_search::seoul_datetime,
    policy::{self, Viewer},
    preview, scheduled_publish, seo,
};
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::{header, HeaderValue};
use chrono::Utc;

/// `GET /p/:token` — 토큰이 곧 열람 권한이다. 게시판 권한·비밀글·예약 여부를 보지 않고 조회수도 올리지 않는다.
/// 없는·만료·폐기 토큰은 구분 없이 404.
pub async fn show(ctx: Ctx) -> AppResult {
    let raw = ctx.param("token").map(String::as_str).unwrap_or("");
    let Some(post_id) = preview::resolve(&ctx.db, raw).await? else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    let Some(post) = Post::find(&ctx.db, post_id)
        .await?
        .filter(|p| p.deleted_at.is_none())
    else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    let Some(board) = crate::app::models::board::Board::find(&ctx.db, post.board_id).await? else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    let scheduled_label = post
        .published_at
        .filter(|t| !scheduled_publish::is_published(Some(*t), Utc::now()))
        .map(|t| seoul_datetime(t, "%Y-%m-%d %H:%M"));
    let mut resp = render_detail(
        &ctx,
        &board,
        &post,
        Viewer::Guest,
        post.view_count,
        scheduled_label,
        true,
    )
    .await?;
    let h = resp.headers_mut();
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(resp)
}

/// `POST /b/:slug/:id/preview` — 링크 발급. 원문은 이 응답 화면에서 한 번만 보여 준다
/// (세션·플래시에 두지 않으려고 리다이렉트하지 않는다).
pub async fn issue(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let edit_url = format!("/b/{}/{}/edit", board.slug, post.id);
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &edit_url));
    }
    let days = preview::parse_ttl(ctx.post("days").map(String::as_str));
    let Some(raw) = preview::issue(&ctx.db, post.id, days).await? else {
        ctx.session
            .set_flashdata(
                "error",
                &format!(
                    "미리보기 링크는 글당 최대 {}개까지 만들 수 있습니다. 쓰지 않는 링크를 폐기해 주세요.",
                    preview::MAX_ACTIVE_PER_POST
                ),
            )
            .await?;
        return ctx.redirect(&edit_url);
    };
    let url = format!("{}/p/{raw}", seo::site_base_url());
    let mut resp = ctx.view(
        "board/preview_link.html",
        minijinja::context! {
            user => true,
            board,
            url,
            days,
            edit_url,
            post_title => &post.title,
        },
    )?;
    let h = resp.headers_mut();
    h.insert(
        "x-robots-tag",
        HeaderValue::from_static("noindex, nofollow"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(resp)
}

/// `POST /b/:slug/:id/preview/:tid/revoke` — 링크 폐기(행 삭제)
pub async fn revoke(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let edit_url = format!("/b/{}/{}/edit", board.slug, post.id);
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &edit_url));
    }
    let Some(tid) = ctx
        .param("tid")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0)
    else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    preview::revoke(&ctx.db, post.id, tid).await?;
    ctx.session
        .set_flashdata("success", "미리보기 링크를 폐기했습니다.")
        .await?;
    ctx.redirect(&edit_url)
}
