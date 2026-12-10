//! 운영자 플러그인 관리 (이슈 #115): 목록(검색·페이징)·사용/중지·적용 위치·업로드·상세.
//! 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::controllers::board::{page_links, valid_slug, PageLink};
use crate::app::models::plugin::Plugin;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::ListQuery;
use crate::app::services::plugin::{self as svc, normalize_field, Upload, SLOTS};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;
use serde::Serialize;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "플러그인을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/plugins";

fn lq(ctx: &Ctx) -> ListQuery {
    ListQuery::from_ctx_with(ctx, normalize_field)
}

async fn load(ctx: &Ctx) -> Result<Plugin, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(Plugin::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

async fn flash_redirect(ctx: &Ctx, kind: &str, msg: &str, to: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(to)
}

#[derive(Serialize)]
struct SlotOpt {
    value: &'static str,
    label: &'static str,
}

fn slot_opts() -> Vec<SlotOpt> {
    SLOTS
        .iter()
        .map(|s| SlotOpt {
            value: s,
            label: svc::slot_label(s),
        })
        .collect()
}

#[derive(Serialize)]
struct Detail {
    id: i64,
    slug: String,
    name: String,
    description: String,
    version: String,
    kind: String,
    builtin_key: String,
    wasm_hash: String,
    wasm_size: i32,
    slot: String,
    slot_label: &'static str,
    enabled: bool,
    created_at: String,
    updated_at: String,
}

impl From<&Plugin> for Detail {
    fn from(p: &Plugin) -> Self {
        Self {
            id: p.id,
            slug: p.slug.clone(),
            name: p.name.clone(),
            description: p.description.clone().unwrap_or_default(),
            version: p.version.clone(),
            kind: p.kind.clone(),
            builtin_key: p.builtin_key.clone().unwrap_or_default(),
            wasm_hash: p.wasm_hash.clone().unwrap_or_default(),
            wasm_size: p.wasm_size,
            slot: p.slot.clone(),
            slot_label: svc::slot_label(&p.slot),
            enabled: p.enabled,
            created_at: seoul_datetime(p.created_at, "%Y-%m-%d %H:%M"),
            updated_at: seoul_datetime(p.updated_at, "%Y-%m-%d %H:%M"),
        }
    }
}

pub async fn index(ctx: Ctx) -> AppResult {
    let q = lq(&ctx);
    let (plugins, total) = svc::list(&ctx.db, &q, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/plugins/index.html",
        minijinja::context! {
            plugins,
            total,
            total_pages,
            pages,
            prev_url,
            next_url,
            list_query => q.to_query(),
            base => BASE,
            q => q.q.clone(),
            field => q.field,
            has_search => q.has_search(),
            slots => slot_opts(),
        },
    )
}

pub async fn show(ctx: Ctx) -> AppResult {
    let p = load(&ctx).await?;
    ctx.view(
        "admin/plugins/show.html",
        minijinja::context! {
            p => Detail::from(&p),
            list_query => lq(&ctx).to_query(),
            slots => slot_opts(),
        },
    )
}

pub async fn upload_form(ctx: Ctx) -> AppResult {
    ctx.view(
        "admin/plugins/upload.html",
        minijinja::context! { slots => slot_opts() },
    )
}

/// 이전 화면(목록·상세)으로 돌려보낸다. 검색어·페이지는 폼이 넘긴 `list_query` 로 유지한다.
fn back_to(ctx: &Ctx, id: Option<i64>) -> String {
    let lq = lq(ctx).to_query();
    match id {
        Some(id) => format!("{BASE}/{id}{lq}"),
        None => format!("{BASE}{lq}"),
    }
}

async fn change_enabled(ctx: Ctx, enabled: bool) -> AppResult {
    let p = load(&ctx).await?;
    svc::set_enabled(&ctx.db, p.id, enabled).await?;
    let msg = if enabled {
        "플러그인을 사용합니다."
    } else {
        "플러그인 사용을 중지했습니다."
    };
    let to = if ctx.post("to").map(String::as_str) == Some("list") {
        back_to(&ctx, None)
    } else {
        back_to(&ctx, Some(p.id))
    };
    flash_redirect(&ctx, "success", msg, &to).await
}

pub async fn enable(ctx: Ctx) -> AppResult {
    change_enabled(ctx, true).await
}

pub async fn disable(ctx: Ctx) -> AppResult {
    change_enabled(ctx, false).await
}

pub async fn update_slot(ctx: Ctx) -> AppResult {
    let p = load(&ctx).await?;
    let to = back_to(&ctx, Some(p.id));
    let slot = ctx.post("slot").map_or("", |s| s.trim()).to_string();
    if !svc::is_valid_slot(&slot) {
        return flash_redirect(&ctx, "error", "적용 위치가 올바르지 않습니다.", &to).await;
    }
    svc::set_slot(&ctx.db, p.id, &slot).await?;
    flash_redirect(&ctx, "success", "적용 위치를 변경했습니다.", &to).await
}

/// .wasm 업로드. 파일은 비공개 저장소에 쓰고 기본은 사용 안 함으로 등록한다.
pub async fn upload(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("slug=슬러그", "required"),
        ("name=이름", "required|max_length[80]"),
        ("description=설명", "max_length[255]"),
        ("version=버전", "required|max_length[20]"),
        (
            "slot=적용 위치",
            "required|in_list[home_top,home_main,home_bottom]",
        ),
    ])
    .await?;
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim()).to_string();
    let (slug, name, description, version, slot) = (
        get("slug"),
        get("name"),
        get("description"),
        get("version"),
        get("slot"),
    );
    if !valid_slug(&slug) {
        return reject(&ctx, "슬러그는 영소문자·숫자·하이픈 2~40자여야 합니다.").await;
    }
    let Some(file) = ctx.file("file").filter(|f| !f.filename.is_empty()) else {
        return reject(&ctx, "플러그인 파일(.wasm)을 선택하세요.").await;
    };
    if file.extension() != "wasm" {
        return reject(&ctx, "확장자가 .wasm 인 파일만 올릴 수 있습니다.").await;
    }
    if let Err(msg) = svc::validate_wasm(&file.bytes) {
        return reject(&ctx, &msg).await;
    }
    let hash = svc::hash_hex(&file.bytes);
    let rel = format!("{}/{}.wasm", svc::PLUGIN_DIR, uuid::Uuid::new_v4());
    tokio::fs::create_dir_all(svc::PLUGIN_DIR).await?;
    tokio::fs::write(&rel, &file.bytes).await?;
    let size = i32::try_from(file.size()).unwrap_or(i32::MAX);
    match svc::create_wasm(
        &ctx.db,
        &slug,
        &name,
        &description,
        &version,
        &slot,
        &rel,
        &hash,
        size,
    )
    .await
    {
        Ok(Upload::Created(id)) => {
            flash_redirect(
                &ctx,
                "success",
                "플러그인을 등록했습니다. 사용하려면 사용 설정을 켜세요.",
                &format!("{BASE}/{id}"),
            )
            .await
        }
        Ok(Upload::SlugTaken) => {
            let _ = tokio::fs::remove_file(&rel).await;
            reject(&ctx, "이미 사용 중인 슬러그입니다.").await
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&rel).await;
            Err(e.into())
        }
    }
}
