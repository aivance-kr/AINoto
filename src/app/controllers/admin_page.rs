//! 운영자 동적 페이지 관리 (이슈 #153). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::models::page::Page;
use crate::app::services::{page, seo};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

const BASE: &str = "/admin/pages";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");

async fn flash(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

async fn load(ctx: &Ctx) -> Result<Page, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(page::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

const TAKEN: &str = "이미 사용 중인 슬러그입니다.";

/// 저장에 실패해도 작성한 본문을 잃지 않도록, 입력값을 그대로 담아 폼을 다시 그린다.
fn retry(ctx: &Ctx, id: Option<i64>, error: &str) -> AppResult {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str());
    let mut res = ctx.view(
        "admin/pages/edit.html",
        minijinja::context! {
            id,
            error,
            base => BASE,
            p => minijinja::context! {
                slug => get("slug"),
                title => get("title"),
                content => get("content"),
                enabled => !get("enabled").is_empty(),
            },
        },
    )?;
    *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Ok(res)
}

/// 폼 검증. 통과하면 (슬러그, 제목, 정화된 본문, 공개 여부).
async fn parse(
    ctx: &Ctx,
    except_id: i64,
) -> Result<Result<(String, String, String, bool), String>, AppError> {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str());
    let slug = match page::validate_slug(get("slug")) {
        Ok(v) => v,
        Err(m) => return Ok(Err(m.to_string())),
    };
    let title = match page::validate_title(get("title")) {
        Ok(v) => v,
        Err(m) => return Ok(Err(m.to_string())),
    };
    let content = match page::clean_content(get("content")) {
        Ok(v) => v,
        Err(m) => return Ok(Err(m.to_string())),
    };
    if page::slug_taken(&ctx.db, &slug, except_id).await? {
        return Ok(Err(TAKEN.to_string()));
    }
    Ok(Ok((slug, title, content, !get("enabled").is_empty())))
}

pub async fn index(ctx: Ctx) -> AppResult {
    let items = page::list(&ctx.db).await?;
    ctx.view(
        "admin/pages/index.html",
        minijinja::context! { items, base => BASE },
    )
}

pub async fn create_form(ctx: Ctx) -> AppResult {
    ctx.view(
        "admin/pages/edit.html",
        minijinja::context! { base => BASE },
    )
}

pub async fn store(ctx: Ctx) -> AppResult {
    let (slug, title, content, enabled) = match parse(&ctx, 0).await? {
        Ok(v) => v,
        Err(m) => return retry(&ctx, None, &m),
    };
    if let Err(e) = page::insert(&ctx.db, &slug, &title, &content, enabled).await {
        // 사전 검증 뒤 동시 등록 경쟁(UNIQUE 위반)
        if page::slug_taken(&ctx.db, &slug, 0).await.unwrap_or(false) {
            return retry(&ctx, None, TAKEN);
        }
        return Err(e.into());
    }
    seo::forget_caches(&ctx).await;
    flash(&ctx, "success", "페이지를 만들었습니다.").await
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let p = load(&ctx).await?;
    ctx.view(
        "admin/pages/edit.html",
        minijinja::context! { id => p.id, p, base => BASE },
    )
}

pub async fn update(ctx: Ctx) -> AppResult {
    let p = load(&ctx).await?;
    let (slug, title, content, enabled) = match parse(&ctx, p.id).await? {
        Ok(v) => v,
        Err(m) => return retry(&ctx, Some(p.id), &m),
    };
    if let Err(e) = page::update(&ctx.db, p.id, &slug, &title, &content, enabled).await {
        if page::slug_taken(&ctx.db, &slug, p.id)
            .await
            .unwrap_or(false)
        {
            return retry(&ctx, Some(p.id), TAKEN);
        }
        return Err(e.into());
    }
    seo::forget_caches(&ctx).await;
    flash(&ctx, "success", "페이지를 저장했습니다.").await
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let p = load(&ctx).await?;
    page::delete(&ctx.db, p.id).await?;
    seo::forget_caches(&ctx).await;
    flash(&ctx, "success", "페이지를 삭제했습니다.").await
}
