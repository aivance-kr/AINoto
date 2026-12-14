//! 운영자 GNB 메뉴 관리 (이슈 #153). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::services::{menu, site};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

const BASE: &str = "/admin/menus";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "메뉴를 찾을 수 없습니다.");

async fn flash(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

async fn load(ctx: &Ctx) -> Result<crate::app::models::menu::Menu, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(menu::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

/// 폼 검증. 통과하면 (라벨, 주소, 순서, 활성).
fn parse(ctx: &Ctx) -> Result<(String, String, i32, bool), String> {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str());
    let label = menu::validate_label(get("label"))?;
    let url = site::validate_link(get("url")).map_err(|m| format!("주소: {m}"))?;
    let order = get("sort_order").trim().parse::<i32>().unwrap_or(0);
    Ok((label, url, order, !get("enabled").is_empty()))
}

pub async fn index(ctx: Ctx) -> AppResult {
    let items = menu::list(&ctx.db).await?;
    ctx.view(
        "admin/menus/index.html",
        minijinja::context! { items, base => BASE, max => menu::MAX_MENUS },
    )
}

pub async fn store(ctx: Ctx) -> AppResult {
    let (label, url, order, enabled) = match parse(&ctx) {
        Ok(v) => v,
        Err(m) => return flash(&ctx, "error", &m).await,
    };
    match menu::insert(&ctx.db, &label, &url, order, enabled).await {
        Ok(()) => {}
        Err(menu::MenuError::TooMany) => {
            return flash(&ctx, "error", "메뉴는 최대 20개까지 만들 수 있습니다.").await
        }
        Err(menu::MenuError::Db(e)) => return Err(e.into()),
    }
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "메뉴를 추가했습니다.").await
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let m = load(&ctx).await?;
    ctx.view(
        "admin/menus/edit.html",
        minijinja::context! { m, base => BASE },
    )
}

pub async fn update(ctx: Ctx) -> AppResult {
    let m = load(&ctx).await?;
    let (label, url, order, enabled) = match parse(&ctx) {
        Ok(v) => v,
        Err(msg) => return flash(&ctx, "error", &msg).await,
    };
    menu::update(&ctx.db, m.id, &label, &url, order, enabled).await?;
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "메뉴를 수정했습니다.").await
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let m = load(&ctx).await?;
    menu::delete(&ctx.db, m.id).await?;
    site::refresh(&ctx.db).await?;
    flash(&ctx, "success", "메뉴를 삭제했습니다.").await
}
