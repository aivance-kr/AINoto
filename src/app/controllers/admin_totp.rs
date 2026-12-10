//! 운영자 2단계 인증 등록·관리 + 로그인 2단계 검증 (이슈 #124).
//! 등록·관리는 `/admin` 그룹의 AdminFilter 뒤, 로그인 2단계(`/admin/login/totp`)는 필터가 통과시킨다.

use crate::app::services::admin_totp as svc;
use crate::framework::{
    core::{AppError, AppResult, Ctx},
    rate_limit::LoginThrottle,
};

const WRONG_MSG: &str = "인증 코드가 일치하지 않습니다.";
/// 로그인 1단계 통과 후 2단계 대기 중인 운영자. `/admin` 권한(`admin_id`)이 아니다
pub(super) const PENDING_KEY: &str = "totp_pending_admin_id";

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
            Ok(Some(row)) => svc::verify_code(&row.secret, input),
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

async fn pending_admin(ctx: &Ctx) -> Option<(i64, String)> {
    let id = ctx.session.get::<i64>(PENDING_KEY).await?;
    crate::framework::dialect::query_as::<(i64, String)>(
        "SELECT id, email FROM users WHERE id = ? AND role = 'admin' AND status = 'active'",
    )
    .bind(id)
    .fetch_optional(&ctx.db)
    .await
    .ok()
    .flatten()
}

fn step_view(ctx: &Ctx, error: Option<&str>) -> AppResult {
    ctx.view(
        "admin/totp.html",
        minijinja::context! { login_error => error },
    )
}

pub async fn login_form(ctx: Ctx) -> AppResult {
    if pending_admin(&ctx).await.is_none() {
        return ctx.redirect("/admin/login");
    }
    step_view(&ctx, None)
}

/// 대기 세션 확인 → 코드 검증 → 세션 재발급 → `admin_id` 저장(대기 키는 재발급으로 사라진다).
pub async fn login_verify(ctx: Ctx) -> AppResult {
    let Some((id, email)) = pending_admin(&ctx).await else {
        return ctx.redirect("/admin/login");
    };
    let code = ctx.post("code").cloned().unwrap_or_default();
    if code.is_empty() || code.len() > 64 {
        return step_view(&ctx, Some(WRONG_MSG));
    }
    match check_factor(&ctx, id, &email, &code, true).await? {
        Factor::Locked(wait) => step_view(&ctx, Some(&locked_msg(wait))),
        Factor::Wrong => step_view(&ctx, Some(WRONG_MSG)),
        Factor::Ok => {
            ctx.session.regenerate().await?;
            ctx.session.remove(PENDING_KEY).await?;
            ctx.session.set("admin_id", id).await?;
            ctx.redirect("/admin")
        }
    }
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
    if !svc::verify_code(&row.secret, &code) {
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
