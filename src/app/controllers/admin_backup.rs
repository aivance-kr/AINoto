//! 운영자 백업 관리 (이슈 #150). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 생성은 잡으로 돌리고, 다운로드는 DB 에 적힌 파일명으로만 경로를 만든다. 복원 버튼은 두지 않는다(CLI 전용).

use crate::app::jobs::backup::BackupCreateJob;
use crate::app::models::backup::Backup;
use crate::app::services::{backup as svc, upload};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::{http::header, http::StatusCode, response::IntoResponse};

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "백업을 찾을 수 없습니다.");
const BASE: &str = "/admin/backups";

async fn load(ctx: &Ctx) -> Result<Backup, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(Backup::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

pub async fn index(ctx: Ctx) -> AppResult {
    let items = svc::list(&ctx.db).await.map_err(AppError::msg)?;
    ctx.view(
        "admin/backups/index.html",
        minijinja::context! { items, keep => svc::keep(), auto => svc::auto_enabled(), base => BASE },
    )
}

pub async fn create(ctx: Ctx) -> AppResult {
    match svc::request(&ctx.db).await {
        Ok(id) => {
            ctx.dispatch(BackupCreateJob { backup_id: id }).await;
            ctx.session
                .set_flashdata(
                    "success",
                    "백업 생성을 요청했습니다. 잠시 뒤 목록을 새로고침하세요.",
                )
                .await?;
        }
        Err(m) => ctx.session.set_flashdata("error", &m).await?,
    }
    ctx.redirect(BASE)
}

pub async fn download(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    if b.status != "ready" {
        return Err(NOT_FOUND.into());
    }
    let path = svc::path_of(&b).ok_or(NOT_FOUND)?;
    let bytes = tokio::fs::read(&path).await.map_err(|_| NOT_FOUND)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (
                header::CONTENT_DISPOSITION,
                upload::content_disposition(&b.filename),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        bytes,
    )
        .into_response())
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    // 만드는 중인 백업은 지우지 않는다(잡이 파일을 쓰는 도중)
    if matches!(b.status.as_str(), "pending" | "running") {
        ctx.session
            .set_flashdata("error", "생성 중인 백업은 지울 수 없습니다.")
            .await?;
        return ctx.redirect(BASE);
    }
    svc::delete(&ctx.db, &b).await.map_err(AppError::msg)?;
    ctx.session
        .set_flashdata("success", "백업을 삭제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
