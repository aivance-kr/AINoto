//! 글 수정 이력·복구 (이슈 #133). 목록·비교·복구 모두 작성자·운영자(`can_edit`)만 쓴다.
//! 복구는 `update_post` 를 거치므로 복구 직전 상태도 새 이력으로 남는다.

use super::board::{load_board, not_found_counted, NOT_FOUND_POST};
use super::board_write::{load_post, submit_index_now};
use crate::app::models::{board::Board, post::Post, post_revision::PostRevision};
use crate::app::services::{
    board_search::{self, seoul_datetime},
    html_sanitizer,
    policy::{self, Viewer},
    post_revision::{self, MAX_REVISIONS},
    post_write::{self, PostInput},
    seo,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use serde::Serialize;

#[derive(sqlx::FromRow)]
struct RevisionRow {
    id: i64,
    title: String,
    created_at: chrono::DateTime<chrono::Utc>,
    nickname: Option<String>,
}

#[derive(Serialize)]
struct RevisionItem {
    id: i64,
    title: String,
    created_at: String,
    nickname: String,
}

/// 글·게시판을 읽고 `can_edit` 를 확인한다. 권한이 없으면 `denied`(비회원은 로그인으로).
async fn guard(ctx: &Ctx) -> Result<(Board, Post, Viewer), AppError> {
    let board = load_board(ctx).await?;
    let post = load_post(ctx, &board).await?;
    let viewer = policy::viewer(ctx).await;
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/b/{}/{}/revisions", board.slug, post.id),
        ));
    }
    Ok((board, post, viewer))
}

/// 이 글의 이력 한 건. 다른 글의 이력이면 404.
async fn load_revision(ctx: &Ctx, post: &Post) -> Result<PostRevision, AppError> {
    let rid = ctx
        .param("rid")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0);
    let rev = match rid {
        Some(rid) => PostRevision::find(&ctx.db, rid)
            .await?
            .filter(|r| r.post_id == post.id),
        None => None,
    };
    match rev {
        Some(r) => Ok(r),
        None => Err(not_found_counted(ctx, NOT_FOUND_POST).await),
    }
}

pub async fn index(ctx: Ctx) -> AppResult {
    let (board, post, _) = guard(&ctx).await?;
    let rows: Vec<RevisionRow> = crate::framework::dialect::query_as(
        "SELECT r.id, r.title, r.created_at, u.nickname \
         FROM post_revisions r LEFT JOIN users u ON u.id = r.user_id \
         WHERE r.post_id = ? ORDER BY r.id DESC LIMIT ?",
    )
    .bind(post.id)
    .bind(MAX_REVISIONS)
    .fetch_all(&ctx.db)
    .await?;
    let revisions: Vec<RevisionItem> = rows
        .into_iter()
        .map(|r| RevisionItem {
            id: r.id,
            title: r.title,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
            nickname: r.nickname.unwrap_or_else(|| "알 수 없음".into()),
        })
        .collect();
    ctx.view(
        "board/revisions.html",
        minijinja::context! {
            user => true,
            base => format!("/b/{}", board.slug),
            id => post.id,
            title => post.title,
            max_revisions => MAX_REVISIONS,
            revisions,
            board,
        },
    )
}

pub async fn show(ctx: Ctx) -> AppResult {
    let (board, post, _) = guard(&ctx).await?;
    let rev = load_revision(&ctx, &post).await?;
    let cur_tags: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id = ? ORDER BY t.name",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;
    let diff = post_revision::diff_lines(
        &post_revision::content_lines(&rev.content),
        &post_revision::content_lines(&post.content),
    );
    let changed = post_revision::has_changes(&diff);
    ctx.view(
        "board/revision.html",
        minijinja::context! {
            user => true,
            base => format!("/b/{}", board.slug),
            id => post.id,
            rid => rev.id,
            created_at => seoul_datetime(rev.created_at, "%Y-%m-%d %H:%M"),
            rev_title => &rev.title,
            rev_tags => &rev.tags,
            cur_title => &post.title,
            cur_tags => cur_tags.join(", "),
            diff,
            changed,
            board,
        },
    )
}

pub async fn restore(ctx: Ctx) -> AppResult {
    let (board, post, viewer) = guard(&ctx).await?;
    let rev = load_revision(&ctx, &post).await?;
    let (Viewer::Member(editor_id) | Viewer::Admin(editor_id)) = viewer else {
        return Err(policy::denied(viewer, "/"));
    };
    let is_admin = matches!(viewer, Viewer::Admin(_));
    // 공지는 운영자만 바꿀 수 있고, 게시판 공지 한도를 넘기면 현재 값을 유지한다
    let is_notice = if is_admin
        && (!rev.is_notice
            || !post_write::notice_limit_reached(&ctx.db, board.id, Some(post.id)).await?)
    {
        Some(rev.is_notice)
    } else {
        None
    };
    let input = PostInput {
        title: rev.title.clone(),
        content: html_sanitizer::sanitize(&rev.content),
        tags: post_write::parse_tags(&rev.tags).unwrap_or_default(),
        is_notice,
        is_secret: Some(rev.is_secret),
        meta_description: Some(rev.meta_description.clone().unwrap_or_default()),
        // 복구는 예약 상태를 건드리지 않는다
        published_at: None,
        // 시리즈 소속은 복구 대상이 아니다
        series_ids: None,
    };
    post_write::update_post(&ctx.db, post.id, post.user_id, editor_id, &input).await?;
    seo::forget_caches(&ctx).await;
    board_search::forget_board_caches(&ctx, board.id).await;
    submit_index_now(&ctx, &board, post.id).await;
    ctx.session
        .set_flashdata("success", "이전 버전으로 복구했습니다.")
        .await?;
    ctx.redirect(&format!("/b/{}/{}", board.slug, post.id))
}
