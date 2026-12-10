//! 운영자 테마 관리 (이슈 #116): 목록·업로드·활성화·삭제.
//! 인증은 `/admin` 그룹의 AdminFilter 가 맡는다. 관리자 화면 자체는 테마를 적용하지 않는다.

use crate::app::controllers::board::valid_slug;
use crate::app::models::theme::ThemeId;
use crate::app::services::plugin::hash_hex;
use crate::app::services::theme::{self as svc, DeleteOutcome, Install, InstallError};
use crate::framework::core::{AppResult, Ctx};
use axum::http::StatusCode;
use serde::Serialize;

const BASE: &str = "/admin/themes";
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "테마를 찾을 수 없습니다.");

async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

async fn flash_redirect(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

fn id_param(ctx: &Ctx) -> Result<ThemeId, (StatusCode, &'static str)> {
    ctx.param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)
}

#[derive(Serialize)]
struct Row {
    id: ThemeId,
    slug: String,
    name: String,
    version: String,
    builtin: bool,
    active: bool,
}

pub async fn index(ctx: Ctx) -> AppResult {
    let themes: Vec<Row> = svc::list(&ctx.db)
        .await?
        .into_iter()
        .map(|t| Row {
            id: t.id,
            slug: t.slug,
            name: t.name,
            version: t.version,
            builtin: t.builtin,
            active: t.active,
        })
        .collect();
    ctx.view("admin/themes/index.html", minijinja::context! { themes })
}

pub async fn upload_form(ctx: Ctx) -> AppResult {
    ctx.view("admin/themes/upload.html", minijinja::context! {})
}

/// ZIP 업로드. 검증을 통과하면 비활성 상태로 등록한다.
pub async fn upload(ctx: Ctx) -> AppResult {
    ctx.validate_or_back(&[
        ("slug=슬러그", "required"),
        ("name=이름", "required|max_length[80]"),
        ("version=버전", "required|max_length[20]"),
    ])
    .await?;
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim()).to_string();
    let (slug, name, version) = (get("slug"), get("name"), get("version"));
    if !valid_slug(&slug) {
        return reject(&ctx, "슬러그는 영소문자·숫자·하이픈 2~40자여야 합니다.").await;
    }
    if slug == "default" {
        return reject(&ctx, "default 는 예약된 슬러그입니다.").await;
    }
    let Some(file) = ctx.file("file").filter(|f| !f.filename.is_empty()) else {
        return reject(&ctx, "테마 파일(.zip)을 선택하세요.").await;
    };
    if file.extension() != "zip" {
        return reject(&ctx, "확장자가 .zip 인 파일만 올릴 수 있습니다.").await;
    }
    let files = match svc::validate_zip(&file.bytes) {
        Ok(f) => f,
        Err(msg) => return reject(&ctx, &msg).await,
    };
    let hash = hash_hex(&file.bytes);
    let size = i32::try_from(file.size()).unwrap_or(i32::MAX);
    match svc::install(&ctx.db, &slug, &name, &version, &hash, size, &files).await {
        Ok(Install::Created(_)) => {
            flash_redirect(
                &ctx,
                "success",
                "테마를 등록했습니다. 사용하려면 활성화하세요.",
            )
            .await
        }
        Ok(Install::SlugTaken) => reject(&ctx, "이미 사용 중인 슬러그입니다.").await,
        Err(InstallError::InvalidSlug) => {
            reject(&ctx, "슬러그는 영소문자·숫자·하이픈 2~40자여야 합니다.").await
        }
        Err(e) => {
            tracing::error!(error = %e, "테마 설치 실패");
            reject(&ctx, "테마를 저장하지 못했습니다. 잠시 후 다시 시도하세요.").await
        }
    }
}

pub async fn activate(ctx: Ctx) -> AppResult {
    let id = id_param(&ctx)?;
    if svc::activate(&ctx.db, id).await? {
        flash_redirect(&ctx, "success", "테마를 활성화했습니다.").await
    } else {
        Err(NOT_FOUND.into())
    }
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let id = id_param(&ctx)?;
    match svc::delete(&ctx.db, id).await? {
        DeleteOutcome::Deleted => flash_redirect(&ctx, "success", "테마를 삭제했습니다.").await,
        DeleteOutcome::Active => {
            flash_redirect(
                &ctx,
                "error",
                "활성 테마는 삭제할 수 없습니다. 다른 테마를 먼저 활성화하세요.",
            )
            .await
        }
        DeleteOutcome::Builtin => {
            flash_redirect(&ctx, "error", "내장 테마는 삭제할 수 없습니다.").await
        }
        DeleteOutcome::NotFound => Err(NOT_FOUND.into()),
    }
}
