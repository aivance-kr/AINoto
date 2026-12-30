//! 뉴스레터 구독 폼·확인·해지 (이슈 #146). 모두 공개 라우트다.
//! 구독 응답은 주소의 가입 여부와 무관하게 같은 문구로 돌려준다(주소 존재 비노출).

use crate::app::jobs::send_mail::SendMailJob;
use crate::app::services::policy::{self, Viewer};
use crate::app::services::{email_verification as ev, mailer, newsletter, seo};
use crate::framework::core::{AppResult, Ctx};

const MAX_PER_ADDRESS: i64 = 3;
const MAX_PER_IP: i64 = 10;
const WINDOW_SECS: u64 = 3600;

pub async fn form(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    ctx.view(
        "newsletter/index.html",
        minijinja::context! { user => viewer != Viewer::Guest },
    )
}

/// 캐시 오류는 차단(fail-closed)한다.
async fn within(ctx: &Ctx, key: &str, max: i64) -> bool {
    ctx.cache
        .incr(key, 1, WINDOW_SECS)
        .await
        .map(|n| n <= max)
        .unwrap_or(false)
}

pub async fn subscribe(ctx: Ctx) -> AppResult {
    // 확인 메일을 보낼 수 없으면 구독을 받지 않는다(화면이 이유를 안내한다)
    if mailer::is_offline() {
        return ctx.redirect("/newsletter");
    }
    let email = ev::normalize_email(ctx.post("email").map_or("", |s| s.as_str()));
    if !newsletter::is_valid_email(&email) {
        ctx.session
            .set_flashdata("error", "이메일 주소를 확인해 주세요.")
            .await?;
        return ctx.redirect("/newsletter");
    }
    let allowed = within(&ctx, &format!("nl-ip:{}", ctx.ip), MAX_PER_IP).await
        && within(&ctx, &format!("nl-addr:{email}"), MAX_PER_ADDRESS).await;
    if !allowed {
        ctx.session
            .set_flashdata("error", "요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.")
            .await?;
        return ctx.redirect("/newsletter");
    }
    if let Some(token) = newsletter::subscribe(&ctx.db, &email).await? {
        let (subject, body) =
            newsletter::confirm_mail(&seo::site_base_url(), &seo::site_name(), &token);
        ctx.dispatch(SendMailJob {
            to: email,
            subject,
            body,
        })
        .await;
    }
    ctx.session
        .set_flashdata(
            "success",
            "확인 메일을 보냈습니다. 메일의 링크를 열면 구독이 완료됩니다.",
        )
        .await?;
    ctx.redirect("/newsletter")
}

pub async fn confirm(ctx: Ctx) -> AppResult {
    let ok = newsletter::confirm(&ctx.db, ctx.get("token").map_or("", |s| s.as_str())).await?;
    let viewer = policy::viewer(&ctx).await;
    ctx.view(
        "newsletter/result.html",
        minijinja::context! { user => viewer != Viewer::Guest, kind => "confirm", ok },
    )
}

/// 메일의 해지 링크. 열면 바로 해지한다(원클릭).
pub async fn unsubscribe(ctx: Ctx) -> AppResult {
    let ok = newsletter::unsubscribe(&ctx.db, ctx.get("token").map_or("", |s| s.as_str())).await?;
    let viewer = policy::viewer(&ctx).await;
    ctx.view(
        "newsletter/result.html",
        minijinja::context! { user => viewer != Viewer::Guest, kind => "unsubscribe", ok },
    )
}
