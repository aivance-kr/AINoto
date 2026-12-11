//! 운영자 미디어 라이브러리 (이슈 #143). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 미리보기·다운로드는 기존 `/img/:id`·`/files/:id`(권한 검사 포함)를 그대로 쓴다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::services::board_url::ListQuery;
use crate::app::services::media_admin::{self, normalize_field};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "파일을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/media";

fn lq(ctx: &Ctx) -> ListQuery {
    ListQuery::from_ctx_with(ctx, normalize_field)
}

fn file_id(ctx: &Ctx) -> Result<i64, AppError> {
    Ok(ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?)
}

pub async fn index(ctx: Ctx) -> AppResult {
    let q = lq(&ctx);
    let (files, total) = media_admin::list(&ctx.db, &q, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/media/index.html",
        minijinja::context! {
            files,
            total,
            total_pages,
            pages,
            prev_url,
            next_url,
            list_query => q.to_query(),
            base => BASE,
            q => q.q.clone(),
            field => q.field,
            has_search => q.has_search() || q.field != "all",
        },
    )
}

pub async fn delete_form(ctx: Ctx) -> AppResult {
    let id = file_id(&ctx)?;
    let f = media_admin::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?;
    ctx.view(
        "admin/media/delete.html",
        minijinja::context! { f, list_query => lq(&ctx).to_query() },
    )
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let id = file_id(&ctx)?;
    let list_query = lq(&ctx).to_query();
    let (kind, msg) = if media_admin::delete_file(&ctx.db, id).await? {
        ("success", "파일을 삭제했습니다.")
    } else {
        ("error", "이미 삭제되었거나 없는 파일입니다.")
    };
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(&format!("{BASE}{list_query}"))
}
