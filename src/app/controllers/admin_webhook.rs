//! 운영자 웹훅 관리 (이슈 #142). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 시크릿은 저장만 하고 화면에 다시 보여주지 않는다(수정 시 비우면 유지, 체크하면 삭제).

use crate::app::models::webhook::Webhook;
use crate::app::services::webhook::{self as svc, EVENTS};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use crate::framework::db_value::DbValue;
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "웹훅을 찾을 수 없습니다.");
const BASE: &str = "/admin/webhooks";
const MAX_SECRET: usize = 64;

#[derive(serde::Serialize)]
struct EventOpt {
    name: &'static str,
    label: &'static str,
}

fn event_opts() -> Vec<EventOpt> {
    EVENTS
        .iter()
        .map(|(name, label)| EventOpt { name, label })
        .collect()
}

/// 이벤트 체크박스 필드 이름 (`post.created` → `ev_post_created`). 같은 이름을 여러 번 보내는
/// 폼은 `ctx.post` 가 하나만 돌려주므로 이벤트마다 이름을 나눈다.
fn field(name: &str) -> String {
    format!("ev_{}", name.replace('.', "_"))
}

async fn load(ctx: &Ctx) -> Result<Webhook, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(Webhook::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

pub async fn index(ctx: Ctx) -> AppResult {
    let items = Webhook::query().order_by("id", "ASC").get(&ctx.db).await?;
    ctx.view(
        "admin/webhooks/index.html",
        minijinja::context! { items, events => event_opts(), base => BASE },
    )
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let w = load(&ctx).await?;
    let subscribed: Vec<bool> = EVENTS
        .iter()
        .map(|(name, _)| svc::subscribes(&w.events, name))
        .collect();
    let events: Vec<_> = event_opts()
        .into_iter()
        .zip(subscribed)
        .map(|(e, on)| minijinja::context! { name => e.name, label => e.label, field => field(e.name), on })
        .collect();
    ctx.view(
        "admin/webhooks/edit.html",
        minijinja::context! { w, has_secret => w.secret.is_some(), events, base => BASE },
    )
}

/// 폼 검증. 통과하면 (url, events).
fn validate(ctx: &Ctx) -> Result<(String, String), String> {
    let url = ctx.post("url").map_or("", |s| s.trim()).to_string();
    let allow_http = crate::framework::config::AppConfig::get().is_dev();
    svc::validate_url(&url, allow_http).map_err(|m| format!("주소: {m}"))?;
    let picked = EVENTS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| ctx.post(&field(name)).is_some());
    let events = svc::join_events(picked).ok_or("구독할 이벤트를 하나 이상 고르세요.")?;
    Ok((url, events))
}

fn secret_input(ctx: &Ctx) -> Result<Option<String>, String> {
    let s = ctx.post("secret").map_or("", |s| s.trim()).to_string();
    if s.chars().count() > MAX_SECRET {
        return Err(format!("시크릿은 {MAX_SECRET}자 이하여야 합니다."));
    }
    Ok((!s.is_empty()).then_some(s))
}

pub async fn store(ctx: Ctx) -> AppResult {
    let (url, events) = match validate(&ctx) {
        Ok(v) => v,
        Err(m) => return reject(&ctx, &m).await,
    };
    let secret = match secret_input(&ctx) {
        Ok(s) => s,
        Err(m) => return reject(&ctx, &m).await,
    };
    Webhook::insert(
        &ctx.db,
        &[
            ("url", DbValue::from(url)),
            ("events", DbValue::from(events)),
            ("secret", secret.map_or(DbValue::Null, DbValue::from)),
            ("is_active", DbValue::from(true)),
        ],
    )
    .await?;
    ctx.session
        .set_flashdata("success", "웹훅을 등록했습니다.")
        .await?;
    ctx.redirect(BASE)
}

pub async fn update(ctx: Ctx) -> AppResult {
    let w = load(&ctx).await?;
    let (url, events) = match validate(&ctx) {
        Ok(v) => v,
        Err(m) => return reject(&ctx, &m).await,
    };
    let secret = match secret_input(&ctx) {
        Ok(s) => s,
        Err(m) => return reject(&ctx, &m).await,
    };
    let mut vals = vec![
        ("url", DbValue::from(url)),
        ("events", DbValue::from(events)),
    ];
    if ctx.post("clear_secret").is_some() {
        vals.push(("secret", DbValue::Null));
    } else if let Some(s) = secret {
        vals.push(("secret", DbValue::from(s)));
    }
    Webhook::update(&ctx.db, w.id, &vals).await?;
    ctx.session
        .set_flashdata("success", "웹훅을 수정했습니다.")
        .await?;
    ctx.redirect(BASE)
}

pub async fn toggle(ctx: Ctx) -> AppResult {
    let w = load(&ctx).await?;
    Webhook::update(&ctx.db, w.id, &[("is_active", DbValue::from(!w.is_active))]).await?;
    ctx.session
        .set_flashdata(
            "success",
            if w.is_active {
                "웹훅을 비활성화했습니다."
            } else {
                "웹훅을 활성화했습니다."
            },
        )
        .await?;
    ctx.redirect(BASE)
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let w = load(&ctx).await?;
    Webhook::delete(&ctx.db, w.id).await?;
    ctx.session
        .set_flashdata("success", "웹훅을 삭제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
