//! 운영자 리다이렉트 관리 (이슈 #139). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::services::redirect;
use crate::framework::core::{AppResult, Ctx};
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "리다이렉트를 찾을 수 없습니다.");
const BASE: &str = "/admin/redirects";

pub async fn index(ctx: Ctx) -> AppResult {
    let items = redirect::list(&ctx.db).await?;
    ctx.view(
        "admin/redirects/index.html",
        minijinja::context! { items, base => BASE },
    )
}

async fn load(ctx: &Ctx) -> Result<redirect::Redirect, crate::framework::core::AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(redirect::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let r = load(&ctx).await?;
    ctx.view(
        "admin/redirects/edit.html",
        minijinja::context! { r, base => BASE },
    )
}

async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

/// 폼 검증. 통과하면 (from, to, status).
async fn validate(
    ctx: &Ctx,
    except_id: i64,
) -> Result<Result<(String, String, i16), String>, crate::framework::core::AppError> {
    let from = match redirect::validate_path(ctx.post("from_path").map_or("", |s| s)) {
        Ok(p) => p,
        Err(m) => return Ok(Err(format!("옛 주소: {m}"))),
    };
    let to = match redirect::validate_path(ctx.post("to_path").map_or("", |s| s)) {
        Ok(p) => p,
        Err(m) => return Ok(Err(format!("새 주소: {m}"))),
    };
    let status: i16 = ctx
        .post("status_code")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    if !redirect::valid_status(status) {
        return Ok(Err("상태 코드는 301 또는 302 여야 합니다.".into()));
    }
    if from == to {
        return Ok(Err("옛 주소와 새 주소가 같을 수 없습니다.".into()));
    }
    if redirect::from_taken(&ctx.db, &from, except_id).await? {
        return Ok(Err("이미 등록된 옛 주소입니다.".into()));
    }
    if redirect::creates_cycle(&ctx.db, &from, &to, except_id).await? {
        return Ok(Err("순환 리다이렉트가 만들어집니다.".into()));
    }
    Ok(Ok((from, to, status)))
}

pub async fn store(ctx: Ctx) -> AppResult {
    let (from, to, status) = match validate(&ctx, 0).await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, &msg).await,
    };
    if let Err(e) = redirect::insert(&ctx.db, &from, &to, status).await {
        // 사전 검증 뒤 동시 등록 경쟁(UNIQUE 위반)
        if redirect::from_taken(&ctx.db, &from, 0)
            .await
            .unwrap_or(false)
        {
            return reject(&ctx, "이미 등록된 옛 주소입니다.").await;
        }
        return Err(e.into());
    }
    ctx.session
        .set_flashdata("success", "리다이렉트를 등록했습니다.")
        .await?;
    ctx.redirect(BASE)
}

pub async fn update(ctx: Ctx) -> AppResult {
    let r = load(&ctx).await?;
    let (from, to, status) = match validate(&ctx, r.id).await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, &msg).await,
    };
    if let Err(e) = redirect::update(&ctx.db, r.id, &from, &to, status).await {
        if redirect::from_taken(&ctx.db, &from, r.id)
            .await
            .unwrap_or(false)
        {
            return reject(&ctx, "이미 등록된 옛 주소입니다.").await;
        }
        return Err(e.into());
    }
    ctx.session
        .set_flashdata("success", "리다이렉트를 수정했습니다.")
        .await?;
    ctx.redirect(BASE)
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let r = load(&ctx).await?;
    redirect::delete(&ctx.db, r.id).await?;
    ctx.session
        .set_flashdata("success", "리다이렉트를 삭제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
