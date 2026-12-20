//! 운영자 2단계 인증 등록·관리 + 로그인 2단계 검증 (이슈 #124).
//! 등록·관리는 `/admin` 그룹의 AdminFilter 뒤, 로그인 2단계(`/admin/login/totp`)는 필터가 통과시킨다.

use super::auth::PENDING_NEXT_KEY;
use crate::app::services::admin_totp as svc;
use crate::app::services::policy::Viewer;
use crate::app::services::session_auth::{self, Slot};
use crate::framework::{
    core::{AppError, AppResult, Ctx},
    rate_limit::LoginThrottle,
};

const WRONG_MSG: &str = "인증 코드가 일치하지 않거나 이미 사용한 코드입니다.";

enum Factor {
    Ok,
    Wrong,
    Locked(u64),
}

/// 2단계 코드 확인. 시도 횟수는 TOTP·복구 코드 구분 없이 `admin-totp:{email}` 로 합산한다.
/// 5회(기본) 실패 시 윈도우 동안 잠기고, 잠금 중에는 정답도 거부한다.
async fn check_factor(
    ctx: &Ctx,
    user_id: i64,
    email: &str,
    input: &str,
    allow_recovery: bool,
) -> Result<Factor, AppError> {
    let scoped = format!("admin-totp:{email}");
    let throttle = LoginThrottle::from_config(&ctx.cache);
    if let Err(wait) = throttle.attempt(&scoped, &ctx.ip).await {
        return Ok(Factor::Locked(wait));
    }
    let input = input.trim();
    let ok = if svc::is_totp_format(input) {
        match svc::find(&ctx.db, user_id).await {
            Ok(Some(row)) => svc::consume_code(&ctx.db, user_id, &row.secret, input).await?,
            Ok(None) => false,
            Err(e) => {
                // 키 분실·변조: 복구 코드로만 로그인할 수 있다
                tracing::error!(error = %e, user_id, "TOTP 시크릿 복호화 실패");
                false
            }
        }
    } else if allow_recovery {
        svc::consume_recovery(&ctx.db, user_id, input).await?
    } else {
        false
    };
    if ok {
        throttle.clear(&scoped, &ctx.ip).await;
        Ok(Factor::Ok)
    } else {
        Ok(Factor::Wrong)
    }
}

fn locked_msg(wait: u64) -> String {
    format!("인증 시도가 너무 많습니다. {wait}초 후 다시 시도해 주세요.")
}

/// 2단계 인증을 기다리는 로그인 경로별 설정
#[derive(Clone, Copy)]
struct Step {
    pending: Slot,
    granted: Slot,
    view: &'static str,
    login_path: &'static str,
}

const ADMIN_STEP: Step = Step {
    pending: Slot::PendingAdmin,
    granted: Slot::Admin,
    view: "admin/totp.html",
    login_path: "/admin/login",
};

/// 사용자 로그인. 통과해도 `/admin` 권한(`Slot::Admin`)은 주지 않는다
const USER_STEP: Step = Step {
    pending: Slot::PendingUser,
    granted: Slot::User,
    view: "auth/totp.html",
    login_path: "/login",
};

/// 대기 중인 운영자의 (id, email, password_hash)
async fn pending_admin(ctx: &Ctx, step: Step) -> Option<(i64, String, String)> {
    let Viewer::Admin(id) = session_auth::check_or_guest(&ctx.db, &ctx.session, step.pending).await
    else {
        return None;
    };
    crate::framework::dialect::query_as::<(i64, String, String)>(
        "SELECT id, email, password_hash FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&ctx.db)
    .await
    .ok()
    .flatten()
}

fn step_view(ctx: &Ctx, step: Step, error: Option<&str>) -> AppResult {
    ctx.view(step.view, minijinja::context! { login_error => error })
}

async fn show_step(ctx: &Ctx, step: Step) -> AppResult {
    if pending_admin(ctx, step).await.is_none() {
        return ctx.redirect(step.login_path);
    }
    step_view(ctx, step, None)
}

/// 대기 세션 확인 → 코드 검증 → 세션 재발급 → 로그인 저장 후 `next` 로 이동.
async fn verify_step(ctx: &Ctx, step: Step, next: &str) -> AppResult {
    let Some((id, email, hash)) = pending_admin(ctx, step).await else {
        return ctx.redirect(step.login_path);
    };
    let code = ctx.post("code").cloned().unwrap_or_default();
    if code.is_empty() || code.len() > 64 {
        return step_view(ctx, step, Some(WRONG_MSG));
    }
    match check_factor(ctx, id, &email, &code, true).await? {
        Factor::Locked(wait) => step_view(ctx, step, Some(&locked_msg(wait))),
        Factor::Wrong => step_view(ctx, step, Some(WRONG_MSG)),
        Factor::Ok => {
            ctx.session.regenerate().await?;
            session_auth::clear(&ctx.session, step.pending).await?;
            session_auth::store(&ctx.session, step.granted, id, &hash).await?;
            ctx.redirect(next)
        }
    }
}

pub async fn login_form(ctx: Ctx) -> AppResult {
    show_step(&ctx, ADMIN_STEP).await
}

pub async fn login_verify(ctx: Ctx) -> AppResult {
    verify_step(&ctx, ADMIN_STEP, "/admin").await
}

/// GET /login/totp
pub async fn user_login_form(ctx: Ctx) -> AppResult {
    show_step(&ctx, USER_STEP).await
}

/// POST /login/totp. `next` 는 로그인 1단계에서 검증해 세션에 저장한 값이다.
pub async fn user_login_verify(ctx: Ctx) -> AppResult {
    let next = ctx
        .session
        .get::<String>(PENDING_NEXT_KEY)
        .await
        .unwrap_or_else(|| "/".to_string());
    verify_step(&ctx, USER_STEP, &next).await
}

// ---- 등록·관리 (로그인된 운영자 본인) ----

async fn me(ctx: &Ctx) -> Result<(i64, String), AppError> {
    let id = ctx.session.get::<i64>("admin_id").await.ok_or((
        axum::http::StatusCode::FORBIDDEN,
        "운영자 로그인이 필요합니다.",
    ))?;
    let email: String =
        crate::framework::dialect::query_scalar("SELECT email FROM users WHERE id = ?")
            .bind(id)
            .fetch_one(&ctx.db)
            .await?;
    Ok((id, email))
}

async fn flash_back(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect("/admin/totp/setup")
}

fn codes_view(ctx: &Ctx, codes: &[String]) -> AppResult {
    let shown: Vec<String> = codes.iter().map(|c| svc::display_code(c)).collect();
    ctx.view(
        "admin/totp/codes.html",
        minijinja::context! { codes => shown },
    )
}

pub async fn setup_form(ctx: Ctx) -> AppResult {
    let (id, email) = me(&ctx).await?;
    let row = match svc::find(&ctx.db, id).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "TOTP 조회 실패");
            return Err(AppError::msg(
                "2단계 인증 정보를 읽지 못했습니다. TOTP_ENCRYPTION_KEY 를 확인하세요.",
            ));
        }
    };
    if let Some(r) = row.as_ref().filter(|r| r.enabled) {
        let _ = r;
        let remaining = svc::remaining_recovery(&ctx.db, id).await?;
        return ctx.view(
            "admin/totp/setup.html",
            minijinja::context! { enabled => true, remaining },
        );
    }
    let secret = match row {
        Some(r) => r.secret,
        None => {
            let s = svc::generate_secret();
            svc::create_pending(&ctx.db, id, &s)
                .await
                .map_err(AppError::msg)?;
            s
        }
    };
    let uri = svc::otpauth_uri(&email, &secret);
    let qr = svc::qr_data_uri(&uri);
    ctx.view(
        "admin/totp/setup.html",
        minijinja::context! { enabled => false, secret, uri, qr },
    )
}

pub async fn setup_confirm(ctx: Ctx) -> AppResult {
    let (id, _) = me(&ctx).await?;
    let code = ctx
        .post("code")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let row = svc::find(&ctx.db, id).await.map_err(AppError::msg)?;
    let Some(row) = row.filter(|r| !r.enabled) else {
        return ctx.redirect("/admin/totp/setup");
    };
    if !svc::consume_code(&ctx.db, id, &row.secret, &code).await? {
        return flash_back(&ctx, WRONG_MSG).await;
    }
    let codes = svc::enable(&ctx.db, id).await?;
    codes_view(&ctx, &codes)
}

pub async fn regenerate_codes(ctx: Ctx) -> AppResult {
    let (id, email) = me(&ctx).await?;
    if !svc::is_enabled(&ctx.db, id).await? {
        return ctx.redirect("/admin/totp/setup");
    }
    let code = ctx.post("code").cloned().unwrap_or_default();
    match check_factor(&ctx, id, &email, &code, false).await? {
        Factor::Locked(w) => flash_back(&ctx, &locked_msg(w)).await,
        Factor::Wrong => flash_back(&ctx, WRONG_MSG).await,
        Factor::Ok => {
            let codes = svc::regenerate_recovery(&ctx.db, id).await?;
            codes_view(&ctx, &codes)
        }
    }
}

pub async fn disable(ctx: Ctx) -> AppResult {
    let (id, email) = me(&ctx).await?;
    if !svc::is_enabled(&ctx.db, id).await? {
        return ctx.redirect("/admin/totp/setup");
    }
    let code = ctx.post("code").cloned().unwrap_or_default();
    match check_factor(&ctx, id, &email, &code, true).await? {
        Factor::Locked(w) => flash_back(&ctx, &locked_msg(w)).await,
        Factor::Wrong => flash_back(&ctx, WRONG_MSG).await,
        Factor::Ok => {
            svc::disable(&ctx.db, id).await?;
            ctx.session
                .set_flashdata("success", "2단계 인증을 해제했습니다.")
                .await?;
            ctx.redirect("/admin/totp/setup")
        }
    }
}
