//! 회원가입 + 이메일 인증 (PRD M-01·M-02, TRD §5.1).

use crate::app::jobs::send_mail::SendMailJob;
use crate::app::services::admin_totp as totp;
use crate::app::services::auth::{percent_encode, referer_path, safe_next, verify_password};
use crate::app::services::email_verification as ev;
use crate::app::services::mailer;
use crate::app::services::policy::{viewer, Viewer};
use crate::app::services::social_config::enabled_providers;

use crate::app::services::password_reset as pr;
use crate::app::services::session_auth::{self, Slot};
use crate::app::services::spam;
use crate::framework::{
    core::{AppError, AppResult, Ctx},
    rate_limit::LoginThrottle,
};

/// 2단계 인증을 마친 뒤 이동할 경로
pub(super) const PENDING_NEXT_KEY: &str = "totp_pending_next";
/// 재발송 제한: IP+이메일당 윈도우 내 최대 횟수
const RESEND_MAX: i64 = 3;
const RESEND_WINDOW_SECS: u64 = 3600;
/// 로그인 IP 단위 상한: 계정을 바꿔 가며 대입하는 공격(스프레이) 방지. 계정+IP 제한과 별개로 적용한다
const LOGIN_IP_MAX: i64 = 30;
const LOGIN_IP_WINDOW_SECS: u64 = 900;
/// 가입 제한: IP당
const REGISTER_MAX: i64 = 10;
const REGISTER_WINDOW_SECS: u64 = 3600;

/// 카운터를 올리고 한도 이내인지 돌려준다. 캐시 오류는 차단(fail-closed).
pub(super) async fn within_limit(ctx: &Ctx, key: &str, max: i64, window: u64) -> bool {
    match ctx.cache.incr(key, 1, window).await {
        Ok(n) => n <= max,
        Err(e) => {
            tracing::error!(error = %e, "제한 카운터 오류 → 차단");
            false
        }
    }
}

fn base_url() -> String {
    crate::app::services::seo::site_base_url()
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

/// 설정된 소셜 로그인 제공자 목록(`[{slug,label,href}]`). 화면 버튼용.
/// `next` 는 호출부에서 이미 검증된 값이며 여기서 퍼센트 인코딩해 `href` 에 붙인다.
fn social_providers(next: &str) -> Vec<minijinja::Value> {
    let q = percent_encode(next);
    enabled_providers()
        .into_iter()
        .map(|p| {
            let href = format!("/auth/{}?next={q}", p.slug());
            minijinja::context! { slug => p.slug(), label => p.label(), href }
        })
        .collect()
}

pub async fn register_form(ctx: Ctx) -> AppResult {
    let captcha_question = spam::issue_captcha(&ctx).await?;
    let next = ctx
        .get("next")
        .and_then(|n| safe_next(n))
        .unwrap_or_else(|| "/".to_string());
    ctx.view(
        "auth/register.html",
        minijinja::context! { captcha_question, next, social_providers => social_providers(&next) },
    )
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
    if spam::honeypot_tripped(&ctx) {
        ctx.session
            .set_flashdata("error", "가입 요청을 처리할 수 없습니다.")
            .await?;
        return ctx.redirect_back();
    }
    if !spam::verify_captcha(&ctx).await? {
        // `validate_or_back` 과 같은 키로 넘겨 폼 에러·입력값(비밀번호 제외)을 되살린다
        let errors = std::collections::HashMap::from([(
            "captcha_answer",
            "자동가입 방지 답이 올바르지 않습니다.",
        )]);
        let old: std::collections::HashMap<_, _> = ["email", "nickname"]
            .into_iter()
            .filter_map(|k| ctx.post(k).map(|v| (k, v.clone())))
            .collect();
        ctx.session.set_flashdata("_errors", &errors).await?;
        ctx.session.set_flashdata("_old_input", &old).await?;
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
            // 메일이 없으면 대기 상태로 두고 운영자가 회원 관리에서 승인한다
            if !mailer::is_offline() {
                let raw = ev::issue_verify_token(&ctx.db, user_id).await?;
                send_verify_mail(&ctx, &email, &nickname, &raw).await;
            }
            // 가입 알림(이슈 #142): 이메일·닉네임만 담는다(비밀번호·토큰 제외)
            crate::app::services::hooks::emit(
                &ctx.state,
                crate::app::services::webhook::USER_REGISTERED,
                &nickname,
                serde_json::json!({ "id": user_id, "email": email, "nickname": nickname }),
            )
            .await;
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
    if mailer::is_offline() {
        ctx.session
            .set_flashdata(
                "success",
                "가입 신청을 받았습니다. 운영자가 승인하면 로그인할 수 있습니다.",
            )
            .await?;
        return ctx.redirect("/login");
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
    if let Some(user_id) = ev::verify_email_user(&ctx.db, token).await? {
        // 인증 완료 알림(이슈 #149): id 만 담는다
        crate::app::services::hooks::emit(
            &ctx.state,
            crate::app::services::webhook::USER_VERIFIED,
            "",
            serde_json::json!({ "id": user_id }),
        )
        .await;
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

/// 메일 없는 설치에서 인증 메일을 요청하면 운영자 승인을 안내한다.
async fn resend_unavailable(ctx: &Ctx) -> AppResult {
    ctx.session
        .set_flashdata(
            "error",
            "이 사이트는 인증 메일 대신 운영자가 가입을 승인합니다.",
        )
        .await?;
    ctx.redirect("/login")
}

pub async fn resend_form(ctx: Ctx) -> AppResult {
    if mailer::is_offline() {
        return resend_unavailable(&ctx).await;
    }
    ctx.view("auth/resend.html", minijinja::context! {})
}

/// 인증 메일 재발송. 계정 존재·상태와 무관하게 항상 같은 응답을 낸다.
pub async fn resend(ctx: Ctx) -> AppResult {
    if mailer::is_offline() {
        return resend_unavailable(&ctx).await;
    }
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
        let nickname: String =
            crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT nickname FROM users WHERE {}",
                crate::framework::dialect::eq_ci("email")
            )))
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

// ───────────────────────── 로그인 / 로그아웃 (이슈 #71) ─────────────────────────

/// 로그인 실패 공통 문구. 계정 존재·상태를 드러내지 않는다.
const LOGIN_FAIL_MSG: &str = "이메일 또는 비밀번호가 일치하지 않습니다.";

/// 돌아갈 경로 결정: `next` 파라미터 → 같은 호스트 Referer → `/`
fn resolve_next(ctx: &Ctx, requested: Option<&str>) -> String {
    if let Some(n) = requested.and_then(safe_next) {
        return n;
    }
    let host = ctx.header("host").unwrap_or("");
    ctx.referer
        .as_deref()
        .and_then(|r| referer_path(r, host))
        .unwrap_or_else(|| "/".to_string())
}

pub(super) fn login_view(
    ctx: &Ctx,
    next: &str,
    email: &str,
    error: Option<&str>,
    pending: bool,
) -> AppResult {
    ctx.view(
        "auth/login.html",
        minijinja::context! {
            next, email, login_error => error, pending,
            social_providers => social_providers(next),
        },
    )
}

pub async fn login_form(ctx: Ctx) -> AppResult {
    let next = resolve_next(&ctx, ctx.get("next").map(|s| s.as_str()));
    if viewer(&ctx).await != Viewer::Guest {
        return ctx.redirect(&next);
    }
    login_view(&ctx, &next, "", None, false)
}

/// 순서: 시도 횟수 확인 → 비밀번호 검증(없는 계정은 더미 해시) → 상태 확인 →
/// 세션 재발급 → `user_id` 저장 → 시도 카운터 초기화 → 이동.
pub async fn login(ctx: Ctx) -> AppResult {
    // 폼의 next 는 변조될 수 있으므로 다시 검증한다(Referer 폴백은 쓰지 않는다)
    let next = ctx
        .post("next")
        .map(|s| s.as_str())
        .and_then(safe_next)
        .unwrap_or_else(|| "/".to_string());
    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));
    let password = ctx.post("password").cloned().unwrap_or_default();

    if email.is_empty() || password.is_empty() || email.len() > 190 || password.len() > 72 {
        return login_view(&ctx, &next, &email, Some(LOGIN_FAIL_MSG), false);
    }

    if !within_limit(
        &ctx,
        &format!("login-ip:{}", ctx.ip),
        LOGIN_IP_MAX,
        LOGIN_IP_WINDOW_SECS,
    )
    .await
    {
        let msg = "로그인 시도가 너무 많습니다. 잠시 후 다시 시도해 주세요.";
        return login_view(&ctx, &next, &email, Some(msg), false);
    }

    let throttle = LoginThrottle::from_config(&ctx.cache);
    if let Err(wait) = throttle.attempt(&email, &ctx.ip).await {
        let msg = format!("로그인 시도가 너무 많습니다. {wait}초 후 다시 시도해 주세요.");
        return login_view(&ctx, &next, &email, Some(&msg), false);
    }

    let row: Option<(i64, String, String, String)> =
        crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, password_hash, status, role FROM users WHERE {}",
            crate::framework::dialect::eq_ci("email")
        )))
        .bind(&email)
        .fetch_optional(&ctx.db)
        .await?;
    let stored = row.as_ref().map(|(_, h, _, _)| h.clone());
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, stored.as_deref()))
        .await
        .map_err(|e| AppError::msg(e.to_string()))?;

    let (user_id, hash, role) = match &row {
        Some((id, hash, status, role)) if ok && status == "active" => (*id, hash, role),
        // 비밀번호가 맞는 미인증 계정에만 재발송 안내를 보인다(계정 존재 노출 방지)
        Some((_, _, status, _)) if ok && status == "pending" => {
            let msg = if mailer::is_offline() {
                "운영자 승인을 기다리는 계정입니다."
            } else {
                "이메일 인증이 완료되지 않았습니다."
            };
            return login_view(&ctx, &next, &email, Some(msg), true);
        }
        _ => return login_view(&ctx, &next, &email, Some(LOGIN_FAIL_MSG), false),
    };

    // 세션 고정 방지: 먼저 ID 를 새로 발급한 뒤 user_id 를 저장한다
    ctx.session.regenerate().await?;
    throttle.clear(&email, &ctx.ip).await;
    // 사용자 로그인도 운영자 권한(모든 글 수정·비밀글 열람)을 주므로 2단계 인증을 똑같이 요구한다
    if role == "admin" && totp::is_enabled(&ctx.db, user_id).await? {
        session_auth::store(&ctx.session, Slot::PendingUser, user_id, hash).await?;
        ctx.session.set(PENDING_NEXT_KEY, &next).await?;
        return ctx.redirect("/login/totp");
    }
    session_auth::store(&ctx.session, Slot::User, user_id, hash).await?;
    ctx.redirect(&next)
}

/// POST /logout (CSRF 는 전역 필터가 검사)
pub async fn logout(ctx: Ctx) -> AppResult {
    // 운영자 세션(`admin_id`)이 함께 있으면 사용자 로그인(`user_id`)만 지운다
    if ctx.session.get::<i64>("admin_id").await.is_some() {
        session_auth::clear(&ctx.session, Slot::User).await?;
        // 사용자 로그인 시점에 유출됐을 수 있는 세션 ID 로 운영자 세션을 못 쓰게 ID 를 새로 발급한다
        ctx.session.regenerate().await?;
    } else {
        ctx.session.destroy().await;
    }
    ctx.redirect("/")
}

// ---- 비밀번호 찾기 · 재설정 (PRD M-04, TRD §5.3) ----

pub async fn forgot_form(ctx: Ctx) -> AppResult {
    ctx.view("auth/forgot.html", minijinja::context! {})
}

/// 비밀번호 찾기 요청. 계정 존재·상태와 무관하게 항상 같은 응답을 낸다.
pub async fn forgot(ctx: Ctx) -> AppResult {
    // 메일이 없으면 안내 화면으로 돌려보낸다(토큰을 만들지 않는다)
    if mailer::is_offline() {
        return ctx.redirect("/password/forgot");
    }
    ctx.validate_or_back(&[("email=이메일", "required|valid_email|max_length[190]")])
        .await?;
    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));

    // 계정 상태와 무관한 키만 쓰므로 제한 응답도 계정 존재를 드러내지 않는다
    let allowed = within_limit(
        &ctx,
        &format!("forgot:{}:{}", ctx.ip, email),
        RESEND_MAX,
        RESEND_WINDOW_SECS,
    )
    .await
        && within_limit(
            &ctx,
            &format!("forgot-ip:{}", ctx.ip),
            20,
            RESEND_WINDOW_SECS,
        )
        .await;
    if !allowed {
        ctx.session
            .set_flashdata("error", "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return ctx.redirect_back();
    }

    if let Some(target) = pr::find_active(&ctx.db, &email).await? {
        // 콜레이션 변형 주소로 입력별 제한을 우회하지 못하도록 계정 단위로도 센다.
        // 초과해도 응답은 동일하게 두고(계정 존재 비노출) 토큰 발급·발송만 건너뛴다.
        if within_limit(
            &ctx,
            &format!("forgot-user:{}", target.id),
            RESEND_MAX,
            RESEND_WINDOW_SECS,
        )
        .await
        {
            let raw = pr::issue_reset_token(&ctx.db, target.id).await?;
            let (subject, body) = pr::reset_mail(&base_url(), &target.nickname, &raw);
            ctx.dispatch(SendMailJob {
                to: target.email,
                subject,
                body,
            })
            .await;
        }
    }
    ctx.session
        .set_flashdata(
            "success",
            "입력하신 주소로 가입된 계정이 있다면 비밀번호 재설정 메일을 보냈습니다.",
        )
        .await?;
    ctx.redirect("/password/forgot")
}

/// 메일 링크 진입. 토큰은 소비하지 않고(스캐너 대비) 폼에만 싣는다.
pub async fn reset_form(ctx: Ctx) -> AppResult {
    let token = ctx.get("token").map_or("", |s| s.as_str()).to_string();
    if !pr::token_usable(&ctx.db, &token).await? {
        return invalid_reset_link(&ctx).await;
    }
    ctx.view("auth/reset.html", minijinja::context! { token => token })
}

async fn invalid_reset_link(ctx: &Ctx) -> AppResult {
    ctx.session
        .set_flashdata(
            "error",
            "재설정 링크가 만료되었거나 올바르지 않습니다. 다시 요청해 주세요.",
        )
        .await?;
    ctx.redirect("/password/forgot")
}

pub async fn reset(ctx: Ctx) -> AppResult {
    let token = ctx.post("token").map_or("", |s| s.as_str()).to_string();
    // 토큰이 이미 무효면 검증 실패로 되돌리지 말고 곧장 재요청으로 보낸다
    if !pr::token_usable(&ctx.db, &token).await? {
        return invalid_reset_link(&ctx).await;
    }
    ctx.validate_or_back(&[
        ("password=비밀번호", "required|min_length[8]|max_length[72]"),
        (
            "password_confirm=비밀번호 확인",
            "required|matches[password]",
        ),
    ])
    .await?;
    let password = ctx.post("password").map_or("", |s| s.as_str()).to_string();
    let hash = tokio::task::spawn_blocking(move || ev::hash_password(&password))
        .await
        .map_err(|e| crate::framework::core::AppError::msg(e.to_string()))?
        .map_err(crate::framework::core::AppError::msg)?;

    if pr::reset_password(&ctx.db, &token, &hash).await? {
        ctx.session
            .set_flashdata(
                "success",
                "비밀번호를 변경했습니다. 새 비밀번호로 로그인해 주세요.",
            )
            .await?;
        ctx.redirect("/login")
    } else {
        invalid_reset_link(&ctx).await
    }
}
