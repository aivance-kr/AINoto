//! 회원정보 수정 · 탈퇴 (PRD M-05·M-06). 라우트는 `AuthFilter` 그룹 안에서만 노출한다.

use crate::app::services::account;
use crate::app::services::auth::verify_password;
use crate::app::services::email_verification as ev;
use crate::app::services::policy::{viewer, Viewer};
use crate::framework::core::{AppError, AppResult, Ctx};

/// 현재 비밀번호 시도 제한(계정당)
const PW_MAX: i64 = 5;
const PW_WINDOW_SECS: u64 = 900;

/// 로그인 회원 id. 필터가 이미 막지만 DB 재확인 결과가 Guest 면 로그인으로 보낸다.
async fn current_id(ctx: &Ctx) -> Option<i64> {
    match viewer(ctx).await {
        Viewer::Member(id) | Viewer::Admin(id) => Some(id),
        Viewer::Guest => None,
    }
}

async fn load(ctx: &Ctx, id: i64) -> Result<(String, String, String, String), AppError> {
    // (email, nickname, role, password_hash)
    Ok(crate::framework::dialect::query_as(
        "SELECT email, nickname, role, password_hash FROM users WHERE id = ? AND status = 'active'",
    )
    .bind(id)
    .fetch_optional(&ctx.db)
    .await?
    .ok_or((axum::http::StatusCode::UNAUTHORIZED, "로그인이 필요합니다."))?)
}

/// 현재 비밀번호 검증. 시도 횟수를 제한하고(fail-closed) 실패 시 flash 후 `Ok(false)`.
async fn check_current_password(
    ctx: &Ctx,
    id: i64,
    field: &str,
    hash: String,
) -> Result<bool, AppError> {
    let allowed = match ctx
        .cache
        .incr(&format!("me-pw:{id}"), 1, PW_WINDOW_SECS)
        .await
    {
        Ok(n) => n <= PW_MAX,
        Err(e) => {
            tracing::error!(error = %e, "비밀번호 확인 제한 카운터 오류 → 차단");
            false
        }
    };
    if !allowed {
        ctx.session
            .set_flashdata("error", "시도가 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return Ok(false);
    }
    let pw = ctx.post(field).cloned().unwrap_or_default();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, Some(&hash)))
        .await
        .map_err(|e| AppError::msg(e.to_string()))?;
    if ok {
        // 성공하면 카운터 초기화
        let _ = ctx.cache.forget(&format!("me-pw:{id}")).await;
    } else {
        ctx.session
            .set_flashdata("error", "현재 비밀번호가 일치하지 않습니다.")
            .await?;
    }
    Ok(ok)
}

pub async fn index(ctx: Ctx) -> AppResult {
    let Some(id) = current_id(&ctx).await else {
        return ctx.redirect("/login");
    };
    let (email, nickname, ..) = load(&ctx, id).await?;
    ctx.view(
        "me/index.html",
        minijinja::context! { user => true, email, nickname },
    )
}

pub async fn update_nickname(ctx: Ctx) -> AppResult {
    let Some(id) = current_id(&ctx).await else {
        return ctx.redirect("/login");
    };
    ctx.validate_or_back(&[("nickname=닉네임", "required|min_length[2]|max_length[20]")])
        .await?;
    let nickname = ctx.post("nickname").map_or("", |s| s.trim()).to_string();
    // 공백 제거 후 길이를 다시 본다(공백만 입력 방지)
    if nickname.chars().count() < 2 {
        ctx.session
            .set_flashdata("error", "닉네임은 2자 이상이어야 합니다.")
            .await?;
        return ctx.redirect("/me");
    }
    account::update_nickname(&ctx.db, id, &nickname).await?;
    ctx.session
        .set_flashdata("success", "닉네임을 변경했습니다.")
        .await?;
    ctx.redirect("/me")
}

pub async fn change_password(ctx: Ctx) -> AppResult {
    let Some(id) = current_id(&ctx).await else {
        return ctx.redirect("/login");
    };
    ctx.validate_or_back(&[
        ("current_password=현재 비밀번호", "required|max_length[72]"),
        (
            "password=새 비밀번호",
            "required|min_length[8]|max_length[72]",
        ),
        (
            "password_confirm=새 비밀번호 확인",
            "required|matches[password]",
        ),
    ])
    .await?;
    let (_, _, _, hash) = load(&ctx, id).await?;
    if !check_current_password(&ctx, id, "current_password", hash).await? {
        return ctx.redirect("/me");
    }
    let new_pw = ctx.post("password").cloned().unwrap_or_default();
    let new_hash = tokio::task::spawn_blocking(move || ev::hash_password(&new_pw))
        .await
        .map_err(|e| AppError::msg(e.to_string()))?
        .map_err(AppError::msg)?;
    account::set_password_hash(&ctx.db, id, &new_hash).await?;
    // 비밀번호 변경 후 세션 ID 를 새로 발급한다
    ctx.session.regenerate().await?;
    ctx.session
        .set_flashdata("success", "비밀번호를 변경했습니다.")
        .await?;
    ctx.redirect("/me")
}

pub async fn withdraw_form(ctx: Ctx) -> AppResult {
    if current_id(&ctx).await.is_none() {
        return ctx.redirect("/login");
    }
    ctx.view("me/withdraw.html", minijinja::context! { user => true })
}

pub async fn withdraw(ctx: Ctx) -> AppResult {
    let Some(id) = current_id(&ctx).await else {
        return ctx.redirect("/login");
    };
    ctx.validate_or_back(&[("password=비밀번호", "required|max_length[72]")])
        .await?;
    let (_, _, role, hash) = load(&ctx, id).await?;
    // 운영자 계정은 마지막 관리자 소실을 막기 위해 직접 탈퇴할 수 없다
    if role == "admin" {
        ctx.session
            .set_flashdata("error", "운영자 계정은 직접 탈퇴할 수 없습니다.")
            .await?;
        return ctx.redirect("/me/withdraw");
    }
    if !check_current_password(&ctx, id, "password", hash).await? {
        return ctx.redirect("/me/withdraw");
    }
    if account::withdraw_user(&ctx.db, id).await? {
        // 탈퇴 알림(이슈 #149): 익명화 후라 id 만 담는다
        crate::app::services::hooks::emit(
            &ctx,
            crate::app::services::webhook::USER_WITHDRAWN,
            "",
            serde_json::json!({ "id": id }),
        )
        .await;
    }
    ctx.session.destroy().await;
    ctx.redirect("/")
}
