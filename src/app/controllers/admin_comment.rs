//! 운영자 댓글 승인 (이슈 #122). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 승인·거부 뒤에는 보던 검색어·페이지로 돌아간다.

use crate::app::controllers::board::page_links_with;
use crate::app::models::comment::Comment;
use crate::app::services::board_url::ListQuery;
use crate::app::services::comment as comment_svc;
use crate::app::services::comment_admin::{self, normalize_field, normalize_status};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/comments";

fn lq(ctx: &Ctx) -> ListQuery {
    ListQuery::from_ctx_with(ctx, normalize_field)
}

/// `ListQuery` 에 `status` 를 덧붙인다. 기본값 `pending` 은 생략한다.
fn list_query(status: &str, q: &ListQuery) -> String {
    let query = q.to_query();
    match (status, query.is_empty()) {
        ("approved", true) => "?status=approved".to_string(),
        ("approved", false) => format!("{query}&status=approved"),
        _ => query,
    }
}

/// 승인 대기 중인(휴지통에 없는) 댓글
async fn load_pending(ctx: &Ctx) -> Result<Comment, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(Comment::find(&ctx.db, id)
        .await?
        .filter(|c| c.status == "pending" && c.deleted_at.is_none())
        .ok_or(NOT_FOUND)?)
}

async fn back(ctx: &Ctx, done: bool, msg: &str) -> AppResult {
    if done {
        ctx.session.set_flashdata("success", msg).await?;
    } else {
        ctx.session
            .set_flashdata("error", "이미 처리된 댓글입니다.")
            .await?;
    }
    ctx.redirect(&format!("{BASE}{}", list_query("pending", &lq(ctx))))
}

pub async fn index(ctx: Ctx) -> AppResult {
    let status = normalize_status(ctx.get("status").map(String::as_str));
    let q = lq(&ctx);
    let (comments, total) = comment_admin::list(&ctx.db, status, &q, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let url = |n: u32| format!("{BASE}{}", list_query(status, &q.with_page(n)));
    // 마지막 페이지의 항목을 모두 처리하면 빈 페이지에 갇히지 않게 마지막 페이지로 보낸다
    if q.page > total_pages.max(1) {
        return ctx.redirect(&url(total_pages.max(1)));
    }
    ctx.view(
        "admin/comments/index.html",
        minijinja::context! {
            comments,
            total,
            total_pages,
            status,
            pages => page_links_with(q.page, total_pages, url),
            prev_url => (q.page > 1).then(|| url(q.page - 1)),
            next_url => (q.page < total_pages).then(|| url(q.page + 1)),
            list_query => list_query(status, &q),
            base => BASE,
            q => q.q.clone(),
            field => q.field,
            has_search => q.has_search(),
        },
    )
}

pub async fn approve(ctx: Ctx) -> AppResult {
    let c = load_pending(&ctx).await?;
    let done = comment_svc::approve_comment(&ctx.db, c.post_id, c.id).await?;
    back(&ctx, done, "댓글을 승인했습니다.").await
}

/// 거부 = 행 삭제. 승인 대기 댓글만 대상이다(승인된 댓글은 휴지통 흐름을 쓴다).
pub async fn reject(ctx: Ctx) -> AppResult {
    let c = load_pending(&ctx).await?;
    let done = comment_svc::delete_comment(&ctx.db, c.post_id, c.id).await?;
    back(&ctx, done, "댓글을 거부해 삭제했습니다.").await
}
