//! 게시글 글쓰기·수정·삭제 (이슈 #76, TRD §6.4·§6.5).
//! 권한 판정은 `policy` 로만 한다: 글쓰기 `can_write`, 수정·삭제 `can_edit`(작성자·운영자).

use super::board::{load_board, NOT_FOUND_POST};
use crate::app::models::{board::Board, post::Post};
use crate::app::services::{
    board_url::ListQuery,
    policy::{self, Viewer},
    post_write::{self, PostInput},
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;

/// 폼에 다시 채울 값
struct FormValues {
    title: String,
    content: String,
    tags: String,
}

async fn load_post(ctx: &Ctx, board: &Board) -> Result<Post, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
        .ok_or(NOT_FOUND_POST)?;
    Ok(Post::find(&ctx.db, id)
        .await?
        .filter(|p| p.board_id == board.id)
        .ok_or(NOT_FOUND_POST)?)
}

fn render_form(
    ctx: &Ctx,
    board: &Board,
    lq: &ListQuery,
    action: &str,
    post_id: Option<i64>,
    v: FormValues,
    error: Option<String>,
) -> AppResult {
    ctx.view(
        "board/write.html",
        minijinja::context! {
            user => true,
            board,
            action,
            is_edit => post_id.is_some(),
            title => v.title,
            content => v.content,
            tags => v.tags,
            form_error => error,
            cancel_url => format!("/b/{}{}", board.slug, lq.to_query()),
        },
    )
}

/// 폼 입력 → 저장할 값. 실패하면 사용자에게 보일 메시지.
fn build_input(ctx: &Ctx) -> Result<PostInput, (String, FormValues)> {
    let get = |k: &str| ctx.post(k).map(String::as_str).unwrap_or("");
    let values = || FormValues {
        title: get("title").to_string(),
        content: get("content").to_string(),
        tags: get("tags").to_string(),
    };
    let tags = post_write::parse_tags(get("tags")).map_err(|e| (e, values()))?;
    PostInput::build(get("title"), get("content"), tags).map_err(|e| (e, values()))
}

pub async fn write_form(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    if !policy::can_write(&board, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/b/{}/write{}", board.slug, lq.to_query()),
        ));
    }
    let action = format!("/b/{}/write{}", board.slug, lq.to_query());
    let empty = FormValues {
        title: String::new(),
        content: String::new(),
        tags: String::new(),
    };
    render_form(&ctx, &board, &lq, &action, None, empty, None)
}

pub async fn store(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/write{}", board.slug, lq.to_query());
    if !policy::can_write(&board, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return Err(policy::denied(viewer, &action));
    };
    let input = match build_input(&ctx) {
        Ok(i) => i,
        Err((msg, v)) => return render_form(&ctx, &board, &lq, &action, None, v, Some(msg)),
    };
    post_write::create_post(&ctx.db, board.id, uid, &input).await?;
    ctx.session
        .set_flashdata("success", "글을 등록했습니다.")
        .await?;
    // 작성 직후: 1페이지(검색어 유지)
    ctx.redirect(&format!("/b/{}{}", board.slug, lq.with_page(1).to_query()))
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/{}/edit{}", board.slug, post.id, lq.to_query());
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id = ? ORDER BY t.name",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;
    let v = FormValues {
        title: post.title.clone(),
        content: post.content.clone(),
        tags: tags.join(", "),
    };
    render_form(&ctx, &board, &lq, &action, Some(post.id), v, None)
}

pub async fn update(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/{}/edit{}", board.slug, post.id, lq.to_query());
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    let input = match build_input(&ctx) {
        Ok(i) => i,
        Err((msg, v)) => {
            return render_form(&ctx, &board, &lq, &action, Some(post.id), v, Some(msg))
        }
    };
    // 이미지 연결은 글 작성자 기준(운영자가 고쳐도 작성자 파일만 연결)
    post_write::update_post(&ctx.db, post.id, post.user_id, &input).await?;
    ctx.session
        .set_flashdata("success", "글을 수정했습니다.")
        .await?;
    // 수정 후: 원래 페이지(검색어·페이지 유지)
    ctx.redirect(&format!("/b/{}{}", board.slug, lq.to_query()))
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/b/{}/{}{}", board.slug, post.id, lq.to_query()),
        ));
    }
    post_write::delete_post(&ctx.db, post.id).await?;
    ctx.session
        .set_flashdata("success", "글을 삭제했습니다.")
        .await?;
    ctx.redirect(&format!("/b/{}{}", board.slug, lq.to_query()))
}
