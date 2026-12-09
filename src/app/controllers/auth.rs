//! 회원가입 + 이메일 인증 (PRD M-01·M-02, TRD §5.1).

use crate::app::jobs::send_mail::SendMailJob;
use crate::app::services::email_verification as ev;
use crate::framework::{
    config::env,
    core::{AppResult, Ctx},
};

/// 재발송 제한: IP+이메일당 윈도우 내 최대 횟수
const RESEND_MAX: i64 = 3;
const RESEND_WINDOW_SECS: u64 = 3600;
/// 가입 제한: IP당
const REGISTER_MAX: i64 = 10;
const REGISTER_WINDOW_SECS: u64 = 3600;

/// 카운터를 올리고 한도 이내인지 돌려준다. 캐시 오류는 차단(fail-closed).
async fn within_limit(ctx: &Ctx, key: &str, max: i64, window: u64) -> bool {
    match ctx.cache.incr(key, 1, window).await {
        Ok(n) => n <= max,
        Err(e) => {
            tracing::error!(error = %e, "제한 카운터 오류 → 차단");
            false
        }
    }
}

fn base_url() -> String {
    env("APP_BASE_URL", "http://127.0.0.1:3000")
}

async fn send_verify_mail(ctx: &Ctx, to: &str, nickname: &str, raw: &str) {
    let (subject, body) = ev::verify_mail(&base_url(), nickname, raw);
    ctx.dispatch(SendMailJob {
        to: to.to_string(),
        subject,
        body,
    })
    .await;
}

pub async fn register_form(ctx: Ctx) -> AppResult {
    ctx.view("auth/register.html", minijinja::context! {})
}

pub async fn register(ctx: Ctx) -> AppResult {
    if !within_limit(
        &ctx,
        &format!("register:{}", ctx.ip),
        REGISTER_MAX,
        REGISTER_WINDOW_SECS,
    )
    .await
    {
        ctx.session
            .set_flashdata("error", "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return ctx.redirect_back();
    }

    ctx.validate_or_back(&[
        (
            "email=이메일",
            "required|valid_email|max_length[190]|unique[users.email]",
        ),
        ("password=비밀번호", "required|min_length[8]|max_length[72]"),
        (
            "password_confirm=비밀번호 확인",
            "required|matches[password]",
        ),
        ("nickname=닉네임", "required|min_length[2]|max_length[20]"),
    ])
    .await?;

    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));
    let nickname = ctx.post("nickname").map_or("", |s| s.trim()).to_string();
    let password = ctx.post("password").cloned().unwrap_or_default();
    // Argon2 는 CPU 를 오래 쓰므로 async 런타임 스레드를 막지 않게 분리한다
    let hash = tokio::task::spawn_blocking(move || ev::hash_password(&password))
        .await
        .map_err(|e| crate::framework::core::AppError::msg(e.to_string()))?
        .map_err(crate::framework::core::AppError::msg)?;

    match ev::register_user(&ctx.db, &email, &hash, &nickname).await {
        Ok(user_id) => {
            let raw = ev::issue_verify_token(&ctx.db, user_id).await?;
            send_verify_mail(&ctx, &email, &nickname, &raw).await;
        }
        // 사전 검증 통과 후 동시 가입 경쟁: 중복 안내와 같은 형태로 돌려보낸다
        Err(ev::RegisterError::EmailTaken) => {
            ctx.session
                .set_flashdata("error", "이미 사용 중인 이메일입니다.")
                .await?;
            return ctx.redirect_back();
        }
        Err(ev::RegisterError::Internal) => {
            return Err(crate::framework::core::AppError::msg("회원가입 처리 실패"));
        }
    }
    ctx.session
        .set_flashdata(
            "success",
            "가입 메일을 보냈습니다. 메일의 링크로 인증을 완료하면 로그인할 수 있습니다.",
        )
        .await?;
    ctx.redirect("/verify-email/resend")
}

/// 메일 링크 진입. 토큰은 로그·플래시에 남기지 않는다.
pub async fn verify_email(ctx: Ctx) -> AppResult {
    let token = ctx.get("token").map_or("", |s| s.as_str());
    if ev::verify_email(&ctx.db, token).await? {
        ctx.session
            .set_flashdata("success", "이메일 인증이 완료되었습니다. 로그인해 주세요.")
            .await?;
        ctx.redirect("/login")
    } else {
        ctx.session
            .set_flashdata(
                "error",
                "인증 링크가 만료되었거나 올바르지 않습니다. 인증 메일을 다시 받아 주세요.",
            )
            .await?;
        ctx.redirect("/verify-email/resend")
    }
}

pub async fn resend_form(ctx: Ctx) -> AppResult {
    ctx.view("auth/resend.html", minijinja::context! {})
}

/// 인증 메일 재발송. 계정 존재·상태와 무관하게 항상 같은 응답을 낸다.
pub async fn resend(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[("email=이메일", "required|valid_email|max_length[190]")])
        .await?;
    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));

    let key = format!("resend:{}:{}", ctx.ip, email);
    if !within_limit(&ctx, &key, RESEND_MAX, RESEND_WINDOW_SECS).await {
        ctx.session
            .set_flashdata("error", "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return ctx.redirect_back();
    }
    // IP 단위 상한(여러 이메일로 돌려 쓰는 남용 방지)
    if !within_limit(
        &ctx,
        &format!("resend-ip:{}", ctx.ip),
        20,
        RESEND_WINDOW_SECS,
    )
    .await
    {
        ctx.session
            .set_flashdata("error", "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return ctx.redirect_back();
    }

    if let Some(raw) = ev::resend_token(&ctx.db, &email).await? {
        let nickname: String = sqlx::query_scalar("SELECT nickname FROM users WHERE email = ?")
            .bind(&email)
            .fetch_one(&ctx.db)
            .await?;
        send_verify_mail(&ctx, &email, &nickname, &raw).await;
    }
    ctx.session
        .set_flashdata(
            "success",
            "입력하신 주소로 가입된 미인증 계정이 있다면 인증 메일을 보냈습니다.",
        )
        .await?;
    ctx.redirect("/verify-email/resend")
}
