//! 소셜 로그인 시작·콜백 (#145, spec §5.7·§5.8·§5.10).
//! 로그에는 제공자 이름과 실패 분류만 남긴다(`code`·`state`·토큰 금지).

use super::auth::{login_view, within_limit};
use crate::app::services::auth::safe_next;
use crate::app::services::email_verification::normalize_email;
use crate::app::services::policy::{viewer, Viewer};
use crate::app::services::session_auth::{self, Slot};
use crate::app::services::social_auth::{link_account, resolve_login, LinkResult, LoginOutcome};
use crate::app::services::social_config::{config, Provider, ProviderConfig};
use crate::app::services::social_flow::{
    self, fetch_profile, validate_flow, FetchError, Flow, FlowMode, FLOW_SESSION_KEY,
};
use crate::app::services::social_profile::ProfileError;
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

/// 시작·콜백 각각 IP 당 상한(로그인 `login-ip` 와 별도 키)
const SOCIAL_IP_MAX: i64 = 30;
const SOCIAL_IP_WINDOW_SECS: u64 = 900;

/// 공통 실패 문구. 원인·계정 존재 여부를 드러내지 않는다(spec §5.10).
const FAIL_MSG: &str = "소셜 로그인에 실패했습니다. 다시 시도해 주세요.";
/// spec §5.3
const NO_EMAIL_MSG: &str = "이메일 제공에 동의해야 소셜 로그인을 쓸 수 있습니다.";
/// spec §5.1
const UNVERIFIED_MSG: &str =
    "제공자에서 이메일 인증이 확인되지 않아 소셜 가입을 할 수 없습니다. 일반 회원가입을 이용해 주세요.";
const LIMIT_MSG: &str = "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.";
/// 연동 관리 화면(연동 모드의 결과를 보여 준다)
const LINK_PAGE: &str = "/me/social";

/// 테스트 전용 시계 보정(초). 흐름 만료 검증용.
#[cfg(test)]
pub(crate) static CLOCK_OFFSET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn now() -> i64 {
    let t = chrono::Utc::now().timestamp();
    #[cfg(test)]
    let t = t + CLOCK_OFFSET.load(std::sync::atomic::Ordering::SeqCst);
    t
}

/// 미지원·미설정 제공자는 404 (버튼이 없으므로 존재를 알릴 필요도 없다)
fn provider(ctx: &Ctx) -> Result<(Provider, ProviderConfig), AppError> {
    ctx.param("provider")
        .and_then(|s| Provider::parse(s))
        .and_then(|p| config(p).map(|cfg| (p, cfg)))
        .ok_or_else(|| AppError::Status(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.".into()))
}

/// 실패 분류만 로그에 남기고 안내 문구를 플래시한 뒤 `to` 로 보낸다.
async fn fail(ctx: &Ctx, p: Provider, reason: &'static str, msg: &str, to: &str) -> AppResult {
    tracing::warn!(provider = p.slug(), reason, "social login failed");
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect(to)
}

/// GET /auth/:provider — 흐름(state·PKCE·next·모드)을 세션에 저장하고 제공자 인가 화면으로 보낸다.
pub async fn start(ctx: Ctx) -> AppResult {
    let (p, cfg) = provider(&ctx)?;
    let mode = match ctx.get("mode").map(|s| s.as_str()) {
        Some("link") => FlowMode::Link,
        _ => FlowMode::Login,
    };
    let next = ctx
        .get("next")
        .and_then(|s| safe_next(s))
        .unwrap_or_else(|| "/".to_string());

    if !within_limit(
        &ctx,
        &format!("social-ip:{}", ctx.ip),
        SOCIAL_IP_MAX,
        SOCIAL_IP_WINDOW_SECS,
    )
    .await
    {
        tracing::warn!(provider = p.slug(), "social start rate limited");
        return login_view(&ctx, &next, "", Some(LIMIT_MSG), false);
    }

    let (next, link_user_id) = match (mode, viewer(&ctx).await) {
        (FlowMode::Login, Viewer::Guest) => (next, None),
        // 이미 로그인한 상태의 일반 시작은 제공자로 보내지 않는다
        (FlowMode::Login, _) => return ctx.redirect(&next),
        // 연동은 로그인한 일반 회원만. 결과는 연동 관리 화면에서 보여 준다
        // 흐름을 시작한 회원에게 묶는다(콜백 시점 회원과 비교)
        (FlowMode::Link, Viewer::Member(id)) => (LINK_PAGE.to_string(), Some(id)),
        (FlowMode::Link, Viewer::Guest) => return ctx.redirect("/login?next=%2Fme%2Fsocial"),
        // 운영자 계정은 소셜 연동 불가(spec §5.2)
        (FlowMode::Link, Viewer::Admin(_)) => {
            return fail(&ctx, p, "link_admin", FAIL_MSG, "/").await;
        }
    };

    let (url, flow) = social_flow::start(p, &cfg, next, mode, link_user_id, now());
    // 한 번에 하나: 새 시작은 이전 흐름을 덮어쓴다
    ctx.session.set(FLOW_SESSION_KEY, &flow).await?;
    ctx.redirect(&url)
}

/// GET /auth/:provider/callback — 흐름을 꺼내며 삭제(1회용)하고 검증 → 프로필 조회 → 로그인·연동.
pub async fn callback(ctx: Ctx) -> AppResult {
    let (p, cfg) = provider(&ctx)?;
    // 어떤 결과든 흐름은 한 번만 쓴다: 검증 전에 먼저 지운다.
    // 읽기·삭제는 원자적이지 않아 같은 세션의 병렬 콜백 두 건이 같은 흐름을 볼 수는 있다.
    // 제공자의 인가 코드가 1회용이라 토큰 교환은 한 건만 성공하므로 위험은 낮다.
    let flow: Option<Flow> = ctx.session.get(FLOW_SESSION_KEY).await;
    ctx.session.remove(FLOW_SESSION_KEY).await?;

    if !within_limit(
        &ctx,
        &format!("social-cb-ip:{}", ctx.ip),
        SOCIAL_IP_MAX,
        SOCIAL_IP_WINDOW_SECS,
    )
    .await
    {
        return fail(&ctx, p, "rate_limited", LIMIT_MSG, "/login").await;
    }
    // 제공자 동의 화면 취소·오류
    if ctx.get("error").is_some() {
        return fail(&ctx, p, "provider_error", FAIL_MSG, "/login").await;
    }
    let code = ctx.get("code").map_or("", |s| s.as_str());
    let state = ctx.get("state").map_or("", |s| s.as_str());
    if code.is_empty() || state.is_empty() {
        return fail(&ctx, p, "missing_param", FAIL_MSG, "/login").await;
    }
    // 모드와 연동 회원 ID 는 함께 다닌다(로그인 흐름을 연동으로, 그 반대로 쓰지 못하게)
    let Some(flow) = flow.filter(|f| {
        validate_flow(f, p, state, now())
            && match f.mode {
                FlowMode::Login => f.link_user_id.is_none(),
                FlowMode::Link => f.link_user_id.is_some(),
            }
    }) else {
        return fail(&ctx, p, "invalid_flow", FAIL_MSG, "/login").await;
    };
    // 연동 모드의 실패는 연동 관리 화면으로 돌려보낸다
    let fail_to = match flow.mode {
        FlowMode::Login => "/login",
        FlowMode::Link => LINK_PAGE,
    };

    let profile = match fetch_profile(p, &cfg, code, &flow).await {
        Ok(v) => v,
        Err(FetchError::Profile(ProfileError::NoEmail)) => {
            return fail(&ctx, p, "no_email", NO_EMAIL_MSG, fail_to).await;
        }
        Err(FetchError::Profile(ProfileError::EmailUnverified)) => {
            return fail(&ctx, p, "email_unverified", UNVERIFIED_MSG, fail_to).await;
        }
        Err(FetchError::Profile(ProfileError::Malformed)) => {
            return fail(&ctx, p, "profile_malformed", FAIL_MSG, fail_to).await;
        }
        Err(FetchError::Network) => {
            return fail(&ctx, p, "provider_unavailable", FAIL_MSG, fail_to).await;
        }
    };

    match flow.mode {
        FlowMode::Login => match resolve_login(&ctx.db, p, &profile).await? {
            LoginOutcome::LoggedIn { user_id, created } => {
                // 가입 알림(이슈 #127): 본문은 가입 화면(`auth::register`)과 같다. 회원은 이미 저장됐으므로
                // 뒤의 세션 처리가 실패해도 빠지지 않게 먼저 보낸다. 메일 인증 절차가 없어 `user.verified` 는 보내지 않는다
                if created {
                    crate::app::services::hooks::emit(
                        &ctx.state,
                        crate::app::services::webhook::USER_REGISTERED,
                        &profile.nickname,
                        serde_json::json!({
                            "id": user_id,
                            "email": normalize_email(&profile.email),
                            "nickname": profile.nickname,
                        }),
                    )
                    .await;
                }
                // 세션 고정 방지: 먼저 ID 를 새로 발급한 뒤 user_id 를 저장한다(`auth::login` 과 같은 순서)
                ctx.session.regenerate().await?;
                let hash: String = crate::framework::dialect::query_scalar(
                    "SELECT password_hash FROM users WHERE id = ?",
                )
                .bind(user_id)
                .fetch_one(&ctx.db)
                .await?;
                // 운영자 2단계 인증 분기(`auth::login`)가 없는 것은 의도다: 운영자 계정은
                // `resolve_login` 이 `Rejected` 로 거부하므로 여기에 오는 것은 활성 일반 회원뿐이다(spec §5.2)
                session_auth::store(&ctx.session, Slot::User, user_id, &hash).await?;
                tracing::info!(provider = p.slug(), "social login succeeded");
                ctx.redirect(&flow.next)
            }
            LoginOutcome::Rejected => fail(&ctx, p, "login_rejected", FAIL_MSG, "/login").await,
        },
        FlowMode::Link => {
            // 시작한 회원과 지금 회원이 같아야 한다(시작 이후 로그아웃·계정 전환 시 거부)
            let user_id = match viewer(&ctx).await {
                Viewer::Member(id) if Some(id) == flow.link_user_id => id,
                Viewer::Member(_) => {
                    return fail(&ctx, p, "link_user_mismatch", FAIL_MSG, LINK_PAGE).await;
                }
                _ => return fail(&ctx, p, "link_not_member", FAIL_MSG, "/login").await,
            };
            let msg = match link_account(&ctx.db, user_id, p, &profile).await? {
                LinkResult::Linked => {
                    let msg = format!("{} 계정을 연동했습니다.", p.label());
                    ctx.session.set_flashdata("success", msg).await?;
                    return ctx.redirect(LINK_PAGE);
                }
                LinkResult::AlreadyLinkedToOther => {
                    format!("이미 다른 회원에게 연동된 {} 계정입니다.", p.label())
                }
                LinkResult::AlreadyHaveProvider => format!(
                    "이미 다른 {} 계정을 연동했습니다. 해제한 뒤 다시 시도해 주세요.",
                    p.label()
                ),
                LinkResult::Rejected => FAIL_MSG.to_string(),
            };
            fail(&ctx, p, "link_rejected", &msg, LINK_PAGE).await
        }
    }
}
