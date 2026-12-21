//! 운영자 로그인/로그아웃 (이슈 #79, PRD A-01 · TRD §5.4).
//! 사용자 로그인(`user_id`)과 세션 키(`admin_id`)·시도 제한 스코프를 분리한다.

use super::auth::within_limit;
use crate::app::services::admin_totp as totp;
use crate::app::services::auth::verify_password;
use crate::app::services::email_verification as ev;
use crate::app::services::policy::Viewer;
use crate::app::services::session_auth::{self, Slot};
use crate::framework::{
    core::{AppError, AppResult, Ctx},
    rate_limit::LoginThrottle,
};

/// 실패 공통 문구. 계정 존재·역할·상태를 드러내지 않는다.
const FAIL_MSG: &str = "이메일 또는 비밀번호가 일치하지 않습니다.";
const IP_MAX: i64 = 10;
const IP_WINDOW_SECS: u64 = 900;
/// 사용자 로그인 제한과 키가 겹치지 않게 계정 문자열에 붙이는 스코프 접두
const THROTTLE_SCOPE: &str = "admin:";

fn login_view(ctx: &Ctx, email: &str, error: Option<&str>) -> AppResult {
    ctx.view(
        "admin/login.html",
        minijinja::context! { email, login_error => error },
    )
}

async fn is_admin_session(ctx: &Ctx) -> bool {
    matches!(
        session_auth::check_or_guest(&ctx.db, &ctx.session, Slot::Admin).await,
        Viewer::Admin(_)
    )
}

pub async fn login_form(ctx: Ctx) -> AppResult {
    if is_admin_session(&ctx).await {
        return ctx.redirect("/admin");
    }
    login_view(&ctx, "", None)
}

/// 순서: 입력 확인 → IP·계정 시도 제한 → 비밀번호 검증(없는 계정은 더미 해시) →
/// `role='admin' AND status='active'` 확인 → 세션 재발급 → (2단계 인증이 켜져 있으면 대기 키 저장 후
/// `/admin/login/totp`, 아니면) `admin_id` 저장 → 카운터 초기화.
pub async fn login(ctx: Ctx) -> AppResult {
    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));
    let password = ctx.post("password").cloned().unwrap_or_default();
    if email.is_empty() || password.is_empty() || email.len() > 190 || password.len() > 72 {
        return login_view(&ctx, &email, Some(FAIL_MSG));
    }

    if !within_limit(
        &ctx,
        &format!("admin-login-ip:{}", ctx.ip),
        IP_MAX,
        IP_WINDOW_SECS,
    )
    .await
    {
        return login_view(
            &ctx,
            &email,
            Some("로그인 시도가 너무 많습니다. 잠시 후 다시 시도해 주세요."),
        );
    }

    let scoped = format!("{THROTTLE_SCOPE}{email}");
    let throttle = LoginThrottle::from_config(&ctx.cache);
    if let Err(wait) = throttle.attempt(&scoped, &ctx.ip).await {
        let msg = format!("로그인 시도가 너무 많습니다. {wait}초 후 다시 시도해 주세요.");
        return login_view(&ctx, &email, Some(&msg));
    }

    let row: Option<(i64, String, String, String)> =
        crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, password_hash, role, status FROM users WHERE {}",
            crate::framework::dialect::eq_ci("email")
        )))
        .bind(&email)
        .fetch_optional(&ctx.db)
        .await?;
    let stored = row.as_ref().map(|(_, h, _, _)| h.clone());
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, stored.as_deref()))
        .await
        .map_err(|e| AppError::msg(e.to_string()))?;

    let (admin_id, hash) = match &row {
        Some((id, hash, role, status)) if ok && role == "admin" && status == "active" => {
            (*id, hash)
        }
        _ => return login_view(&ctx, &email, Some(FAIL_MSG)),
    };

    throttle.clear(&scoped, &ctx.ip).await;
    // 세션 고정 방지. 사용자 로그인(`user_id`)은 건드리지 않는다
    ctx.session.regenerate().await?;
    // 2단계 인증이 켜진 운영자는 `admin_id`(=/admin 권한) 대신 대기 키만 저장한다(#124)
    if totp::is_enabled(&ctx.db, admin_id).await? {
        session_auth::store(&ctx.session, Slot::PendingAdmin, admin_id, hash).await?;
        return ctx.redirect("/admin/login/totp");
    }
    session_auth::store(&ctx.session, Slot::Admin, admin_id, hash).await?;
    ctx.redirect("/admin")
}

/// POST /admin/logout. 세션 전체가 아니라 `admin_id` 만 지워 사용자 로그인은 유지한다.
pub async fn logout(ctx: Ctx) -> AppResult {
    session_auth::clear(&ctx.session, Slot::Admin).await?;
    session_auth::clear(&ctx.session, Slot::PendingAdmin).await?;
    ctx.redirect("/admin/login")
}
