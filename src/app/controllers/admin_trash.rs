//! 운영자 휴지통 (이슈 #121). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 복원·영구 삭제 뒤에는 보던 탭(`type`)과 페이지로 돌아간다.

use crate::app::controllers::board::page_links_with;
use crate::app::models::comment::Comment;
use crate::app::services::{comment as comment_svc, post_write, seo, trash_admin};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "대상을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/trash";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Post,
    Comment,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Post => "post",
            Kind::Comment => "comment",
        }
    }
}

/// `?type=comment&page=N`. 기본값(글·1페이지)은 생략한다.
fn list_query(kind: Kind, page: u32) -> String {
    let mut parts = Vec::new();
    if kind == Kind::Comment {
        parts.push("type=comment".to_string());
    }
    if page > 1 {
        parts.push(format!("page={page}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

fn page(ctx: &Ctx) -> u32 {
    ctx.get("page")
        .and_then(|p| p.parse::<u32>().ok())
        .map_or(1, |p| p.clamp(1, 1_000_000))
}

fn id(ctx: &Ctx) -> Result<i64, AppError> {
    Ok(ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
        .ok_or(NOT_FOUND)?)
}

/// 처리 결과를 알리고 목록으로 돌아간다. `done` 이 아니면 이미 처리된 대상이다.
async fn back(ctx: &Ctx, kind: Kind, done: bool, msg: &str) -> AppResult {
    if done {
        ctx.session.set_flashdata("success", msg).await?;
    } else {
        ctx.session
            .set_flashdata("error", "휴지통에 없는 대상입니다.")
            .await?;
    }
    ctx.redirect(&format!("{BASE}{}", list_query(kind, page(ctx))))
}

pub async fn index(ctx: Ctx) -> AppResult {
    let kind = match ctx.get("type").map(String::as_str) {
        Some("comment") => Kind::Comment,
        _ => Kind::Post,
    };
    let page = page(&ctx);
    let (items, total) = match kind {
        Kind::Post => trash_admin::list_posts(&ctx.db, page, PER_PAGE).await?,
        Kind::Comment => trash_admin::list_comments(&ctx.db, page, PER_PAGE).await?,
    };
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    // 마지막 페이지의 항목을 모두 처리하면 빈 페이지에 갇히지 않게 마지막 페이지로 보낸다
    if page > total_pages.max(1) {
        return ctx.redirect(&format!("{BASE}{}", list_query(kind, total_pages.max(1))));
    }
    let url = |n: u32| format!("{BASE}{}", list_query(kind, n));
    ctx.view(
        "admin/trash/index.html",
        minijinja::context! {
            items,
            total,
            total_pages,
            kind => kind.as_str(),
            keep_days => trash_admin::KEEP_DAYS,
            pages => page_links_with(page, total_pages, url),
            prev_url => (page > 1).then(|| url(page - 1)),
            next_url => (page < total_pages).then(|| url(page + 1)),
            list_query => list_query(kind, page),
        },
    )
}

pub async fn restore_post(ctx: Ctx) -> AppResult {
    let post_id = id(&ctx)?;
    let done = post_write::restore_post(&ctx.db, post_id).await?;
    seo::forget_caches(&ctx).await;
    if let Some(p) = crate::app::models::post::Post::find(&ctx.db, post_id).await? {
        crate::app::services::board_search::forget_board_caches(&ctx, p.board_id).await;
    }
    back(&ctx, Kind::Post, done, "글을 복원했습니다.").await
}

pub async fn delete_post(ctx: Ctx) -> AppResult {
    let done = trash_admin::purge_post(&ctx.db, id(&ctx)?).await?;
    back(&ctx, Kind::Post, done, "글을 영구 삭제했습니다.").await
}

pub async fn restore_comment(ctx: Ctx) -> AppResult {
    let done = match Comment::find(&ctx.db, id(&ctx)?).await? {
        Some(c) => comment_svc::restore_comment(&ctx.db, c.post_id, c.id).await?,
        None => false,
    };
    back(&ctx, Kind::Comment, done, "댓글을 복원했습니다.").await
}

pub async fn delete_comment(ctx: Ctx) -> AppResult {
    let done = comment_svc::purge_comment(&ctx.db, id(&ctx)?).await?;
    back(&ctx, Kind::Comment, done, "댓글을 영구 삭제했습니다.").await
}
