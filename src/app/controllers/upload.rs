//! 본문 이미지 업로드와 첨부파일 다운로드 (이슈 #77, TRD §6.4).

use crate::app::models::{board::Board, file::File, post::Post};
use crate::app::services::{
    policy::{self, Viewer},
    upload as up,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::{
    http::{header, StatusCode},
    response::IntoResponse,
};

/// TinyMCE 가 읽는 JSON 오류 응답
fn json_error(status: StatusCode, msg: &str) -> AppResult {
    Ok((status, axum::Json(serde_json::json!({ "error": msg }))).into_response())
}

/// `POST /upload/image` — 로그인한 회원만. 성공 시 `{"location": "/img/<id>"}`.
/// 글에 연결되기 전까지 `files.post_id` 는 NULL 이며 24시간 뒤 purge 대상이다.
pub async fn image(ctx: Ctx) -> AppResult {
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = policy::viewer(&ctx).await else {
        return json_error(StatusCode::UNAUTHORIZED, "로그인이 필요합니다.");
    };
    let Some(file) = ctx.file("file") else {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, "파일이 없습니다.");
    };
    if let Err(msg) = up::validate_image(file) {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, &msg);
    }
    match up::save_image(&ctx.db, uid, file).await {
        Ok(id) => ctx.json(serde_json::json!({ "location": up::image_url(id) })),
        Err(e) => {
            tracing::error!(error = %e, "본문 이미지 저장 실패");
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "이미지를 저장하지 못했습니다.",
            )
        }
    }
}

fn not_found() -> AppError {
    AppError::Status(StatusCode::NOT_FOUND, "파일을 찾을 수 없습니다.".into())
}

/// 파일이 속한 글의 게시판 `can_read` 를 요구한다. 글에 연결되지 않은 파일은 올린 사람(과 운영자)만.
/// 거부 시 비로그인은 로그인으로, 회원은 403 (`current` 는 로그인 후 복귀 경로).
async fn authorize(ctx: &Ctx, file: &File, current: &str) -> Result<(), AppError> {
    let viewer = policy::viewer(ctx).await;
    match file.post_id {
        Some(pid) => {
            let post = Post::find(&ctx.db, pid).await?.ok_or_else(not_found)?;
            let board = Board::find(&ctx.db, post.board_id)
                .await?
                .ok_or_else(not_found)?;
            if !policy::can_read(&board, viewer) {
                return Err(policy::denied(viewer, current));
            }
        }
        None => match viewer {
            Viewer::Admin(_) => {}
            Viewer::Member(uid) if uid == file.user_id => {}
            _ => return Err(policy::denied(viewer, current)),
        },
    }
    Ok(())
}

/// `GET /img/:id` — 본문 이미지. `can_read` 통과 시 inline 으로 내려준다(이슈 #101).
/// 공개(`all`) 게시판 이미지만 공유 캐시를 허용하고, 나머지는 `private, no-store`.
pub async fn image_show(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
        .ok_or_else(not_found)?;
    let file = File::find(&ctx.db, id)
        .await?
        .filter(|f| f.kind == "image")
        .ok_or_else(not_found)?;
    authorize(&ctx, &file, &format!("/img/{id}")).await?;
    let disk = up::disk_path(&file.path).ok_or_else(not_found)?;
    let ext = disk.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mime = up::image_mime(ext).ok_or_else(not_found)?;
    let bytes = tokio::fs::read(&disk).await.map_err(|_| not_found())?;
    let public = match file.post_id {
        Some(pid) => match Post::find(&ctx.db, pid).await? {
            Some(p) => Board::find(&ctx.db, p.board_id)
                .await?
                .is_some_and(|b| b.perm_read == "all"),
            None => false,
        },
        None => false,
    };
    let cache = if public {
        "public, max-age=3600"
    } else {
        "private, no-store"
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// `GET /files/:id` — 글이 속한 게시판의 `can_read` 를 통과해야 내려준다. 항상 `attachment`.
/// 글에 연결되지 않은 파일은 올린 사람(과 운영자)만 받을 수 있다.
pub async fn download(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .filter(|id| *id > 0)
        .ok_or_else(not_found)?;
    let file = File::find(&ctx.db, id).await?.ok_or_else(not_found)?;
    authorize(&ctx, &file, &format!("/files/{id}")).await?;
    let disk = up::disk_path(&file.path).ok_or_else(not_found)?;
    let bytes = tokio::fs::read(&disk).await.map_err(|_| not_found())?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (
                header::CONTENT_DISPOSITION,
                up::content_disposition(&file.original_name),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        bytes,
    )
        .into_response())
}
