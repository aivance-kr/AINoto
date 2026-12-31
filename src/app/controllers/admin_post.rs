//! 운영자 전체 게시물 통합 조회·강제 삭제 (이슈 #126). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 삭제는 휴지통 이동이다(복원·영구 삭제는 `/admin/trash`). 삭제 뒤에는 보던 필터·검색·페이지로 돌아간다.

use crate::app::controllers::board::{page_links_with, PageLink};
use crate::app::models::post::Post;
use crate::app::services::board_url::ListQuery;
use crate::app::services::post_admin::{self, normalize_field};
use crate::app::services::{board_search, hooks, post_write, seo, webhook};
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;
use serde::Serialize;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "글을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/posts";

#[derive(Serialize, sqlx::FromRow)]
struct BoardOption {
    id: i64,
    slug: String,
    name: String,
}

/// `?board=N` 필터. 양의 정수가 아니면 없는 것으로 본다.
fn board_filter(ctx: &Ctx) -> Option<i64> {
    ctx.get("board")
        .and_then(|b| b.parse::<i64>().ok())
        .filter(|b| *b > 0)
}

/// 게시판 필터를 포함한 목록 쿼리 문자열(`?board=..&q=..&field=..&page=..`)
fn list_query(board: Option<i64>, q: &ListQuery) -> String {
    let base = q.to_query();
    let rest = base.strip_prefix('?').unwrap_or("");
    let mut parts = Vec::new();
    if let Some(b) = board {
        parts.push(format!("board={b}"));
    }
    if !rest.is_empty() {
        parts.push(rest.to_string());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

pub async fn index(ctx: Ctx) -> AppResult {
    let q = ListQuery::from_ctx_with(&ctx, normalize_field);
    let board = board_filter(&ctx);
    let (posts, total) = post_admin::list(&ctx.db, &q, board, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let url = |n: u32| format!("{BASE}{}", list_query(board, &q.with_page(n)));
    let pages: Vec<PageLink> = page_links_with(q.page, total_pages, url);
    let boards: Vec<BoardOption> =
        crate::framework::dialect::query_as("SELECT id, slug, name FROM boards ORDER BY id")
            .fetch_all(&ctx.db)
            .await?;
    ctx.view(
        "admin/posts/index.html",
        minijinja::context! {
            posts,
            boards,
            total,
            total_pages,
            pages,
            prev_url => (q.page > 1).then(|| url(q.page - 1)),
            next_url => (q.page < total_pages).then(|| url(q.page + 1)),
            list_query => list_query(board, &q),
            base => BASE,
            board => board.unwrap_or(0),
            q => q.q.clone(),
            field => q.field,
            has_search => q.has_search() || board.is_some(),
        },
    )
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?;
    let post = Post::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?;
    let q = ListQuery::from_ctx_with(&ctx, normalize_field);
    let back = format!("{BASE}{}", list_query(board_filter(&ctx), &q));
    let board = crate::app::models::board::Board::find(&ctx.db, post.board_id).await?;
    let was_public = board
        .as_ref()
        .is_some_and(|b| crate::app::jobs::index_now::is_public(b, &post));
    if post_write::trash_post(&ctx.db, post.id).await? {
        // 삭제 알림(이슈 #149): 삭제 전 공개 글만, id·제목·게시판만 담는다(본문 제외)
        if let (true, Some(b)) = (was_public, board.as_ref()) {
            hooks::emit(
                &ctx.state,
                webhook::POST_DELETED,
                &post.title,
                serde_json::json!({ "id": post.id, "title": post.title, "board": b.slug }),
            )
            .await;
        }
        seo::forget_caches(&ctx).await;
        board_search::forget_board_caches(&ctx, post.board_id).await;
        ctx.session
            .set_flashdata("success", "휴지통으로 이동했습니다.")
            .await?;
    } else {
        ctx.session
            .set_flashdata("error", "이미 휴지통에 있는 글입니다.")
            .await?;
    }
    ctx.redirect(&back)
}
