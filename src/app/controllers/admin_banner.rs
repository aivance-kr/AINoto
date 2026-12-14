//! 운영자 배너·팝업 관리 (이슈 #154). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::services::banner::{self, Banner, BannerInput};
use crate::app::services::{html_sanitizer, scheduled_publish, site, upload};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;
use serde::Serialize;

const BASE: &str = "/admin/banners";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "배너를 찾을 수 없습니다.");

/// 폼에 채우는 값(입력 문자열 그대로)
#[derive(Serialize, Default)]
struct Form {
    kind: String,
    title: String,
    content: String,
    image_path: Option<String>,
    link_url: String,
    position: String,
    enabled: bool,
    starts_at: String,
    ends_at: String,
    sort_order: String,
}

fn from_row(b: &Banner) -> Form {
    Form {
        kind: b.kind.clone(),
        title: b.title.clone(),
        content: b.content.clone(),
        image_path: b.image_path.clone(),
        link_url: b.link_url.clone().unwrap_or_default(),
        position: b.position.clone(),
        enabled: b.enabled,
        starts_at: scheduled_publish::format_for_input(b.starts_at),
        ends_at: scheduled_publish::format_for_input(b.ends_at),
        sort_order: b.sort_order.to_string(),
    }
}

fn posted(ctx: &Ctx, image_path: Option<String>) -> Form {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str()).to_string();
    Form {
        kind: get("kind"),
        title: get("title"),
        content: get("content"),
        image_path,
        link_url: get("link_url"),
        position: get("position"),
        enabled: !get("enabled").is_empty(),
        starts_at: get("starts_at"),
        ends_at: get("ends_at"),
        sort_order: get("sort_order"),
    }
}

fn render(ctx: &Ctx, id: Option<i64>, f: Form, error: Option<&str>) -> AppResult {
    ctx.view(
        "admin/banners/edit.html",
        minijinja::context! { id, f, error, base => BASE, positions => banner::POSITIONS },
    )
}

async fn flash(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

async fn load(ctx: &Ctx) -> Result<Banner, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(banner::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

/// 글자 입력 검증. 이미지는 `save` 가 따로 다룬다.
fn parse(ctx: &Ctx) -> Result<BannerInput, String> {
    let f = posted(ctx, None);
    let position = match f.kind.as_str() {
        banner::KIND_POPUP => banner::POPUP_POSITION.to_string(),
        banner::KIND_BANNER if banner::POSITIONS.iter().any(|(p, _)| *p == f.position) => {
            f.position
        }
        banner::KIND_BANNER => return Err("배너 위치를 선택하세요.".into()),
        _ => return Err("종류를 선택하세요.".into()),
    };
    let title = f.title.trim().to_string();
    if title.is_empty()
        || title.chars().count() > banner::MAX_TITLE
        || title.chars().any(char::is_control)
    {
        return Err("제목은 1~200자여야 합니다.".into());
    }
    if f.content.chars().count() > banner::MAX_CONTENT {
        return Err("본문은 20,000자 이하여야 합니다.".into());
    }
    let link_url = match f.link_url.trim() {
        "" => None,
        v => Some(site::validate_link(v).map_err(|m| format!("링크: {m}"))?),
    };
    let starts_at = banner::parse_period(&f.starts_at)?;
    let ends_at = banner::parse_period(&f.ends_at)?;
    if let (Some(s), Some(e)) = (starts_at, ends_at) {
        if e <= s {
            return Err("종료 시각은 시작 시각보다 뒤여야 합니다.".into());
        }
    }
    Ok(BannerInput {
        kind: f.kind,
        title,
        content: html_sanitizer::sanitize(f.content.trim()),
        image_path: None,
        link_url,
        position,
        enabled: f.enabled,
        starts_at,
        ends_at,
        sort_order: f.sort_order.trim().parse().unwrap_or(0),
    })
}

/// 생성·수정 공통. 검증을 모두 통과한 뒤에만 파일을 저장한다.
async fn save(ctx: Ctx, old: Option<Banner>) -> AppResult {
    let id = old.as_ref().map(|b| b.id);
    let old_image = old.and_then(|b| b.image_path);
    let retry = |ctx: &Ctx, msg: &str| -> AppResult {
        let mut res = render(ctx, id, posted(ctx, old_image.clone()), Some(msg))?;
        *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        Ok(res)
    };
    let mut input = match parse(&ctx) {
        Ok(v) => v,
        Err(m) => return retry(&ctx, &m),
    };
    let new_image = ctx.file("image").filter(|f| !f.filename.is_empty());
    if let Some(f) = new_image {
        if let Err(m) = upload::validate_image(f) {
            return retry(&ctx, &m);
        }
    }
    let remove = ctx.post("remove_image").is_some_and(|v| !v.is_empty());
    let kept = old_image.clone().filter(|_| !remove);
    if input.content.is_empty() && new_image.is_none() && kept.is_none() {
        return retry(&ctx, "본문이나 이미지 중 하나는 있어야 합니다.");
    }
    input.image_path = match new_image {
        Some(f) => Some(f.store("uploads/banners").await?),
        None => kept,
    };
    match id {
        Some(id) => banner::update(&ctx.db, id, &input).await?,
        None => {
            banner::insert(&ctx.db, &input).await?;
        }
    }
    if let Some(old) = old_image.filter(|o| input.image_path.as_ref() != Some(o)) {
        upload::remove_disk(&old).await;
    }
    banner::refresh(&ctx.db).await?;
    flash(&ctx, "success", "저장했습니다.").await
}

pub async fn index(ctx: Ctx) -> AppResult {
    let now = chrono::Utc::now();
    let items: Vec<minijinja::Value> = banner::list(&ctx.db)
        .await?
        .iter()
        .map(|b| {
            minijinja::context! {
                id => b.id,
                title => b.title,
                kind => if b.kind == banner::KIND_POPUP { "팝업" } else { "배너" },
                position => banner::POSITIONS.iter().find(|(p, _)| *p == b.position).map(|(_, n)| *n),
                period => format!(
                    "{} ~ {}",
                    scheduled_publish::format_for_input(b.starts_at).replace('T', " "),
                    scheduled_publish::format_for_input(b.ends_at).replace('T', " "),
                ),
                sort_order => b.sort_order,
                enabled => b.enabled,
                showing => b.enabled && banner::is_active(b.starts_at, b.ends_at, now),
            }
        })
        .collect();
    ctx.view(
        "admin/banners/index.html",
        minijinja::context! { items, base => BASE },
    )
}

pub async fn create_form(ctx: Ctx) -> AppResult {
    let f = Form {
        kind: banner::KIND_BANNER.into(),
        enabled: true,
        sort_order: "0".into(),
        ..Default::default()
    };
    render(&ctx, None, f, None)
}

pub async fn store(ctx: Ctx) -> AppResult {
    save(ctx, None).await
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    render(&ctx, Some(b.id), from_row(&b), None)
}

pub async fn update(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    save(ctx, Some(b)).await
}

pub async fn toggle(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    banner::set_enabled(&ctx.db, b.id, !b.enabled).await?;
    banner::refresh(&ctx.db).await?;
    let msg = if b.enabled {
        "껐습니다."
    } else {
        "켰습니다."
    };
    flash(&ctx, "success", msg).await
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    banner::delete(&ctx.db, b.id).await?;
    if let Some(image) = b.image_path {
        upload::remove_disk(&image).await;
    }
    banner::refresh(&ctx.db).await?;
    flash(&ctx, "success", "삭제했습니다.").await
}
