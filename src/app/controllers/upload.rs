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

/// `POST /upload/image` — 로그인한 회원만. 성공 시 `{"location": "<웹 경로>"}`.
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
    let path = file.store(up::IMAGE_SUB_DIR).await?;
    let res = sqlx::query(
        "INSERT INTO files (user_id, kind, original_name, path, mime, size) \
         VALUES (?, 'image', ?, ?, ?, ?)",
    )
    .bind(uid)
    .bind(up::sanitize_filename(&file.filename))
    .bind(&path)
    .bind(&file.content_type)
    .bind(file.size() as i64)
    .execute(&ctx.db)
    .await;
    if let Err(e) = res {
        up::remove_disk(&path).await;
        return Err(e.into());
    }
    ctx.json(serde_json::json!({ "location": path }))
}

fn not_found() -> AppError {
    AppError::Status(StatusCode::NOT_FOUND, "파일을 찾을 수 없습니다.".into())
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
    let viewer = policy::viewer(&ctx).await;
    let current = format!("/files/{id}");
    match file.post_id {
        Some(pid) => {
            let post = Post::find(&ctx.db, pid).await?.ok_or_else(not_found)?;
            let board = Board::find(&ctx.db, post.board_id)
                .await?
                .ok_or_else(not_found)?;
            if !policy::can_read(&board, viewer) {
                return Err(policy::denied(viewer, &current));
            }
        }
        None => match viewer {
            Viewer::Admin(_) => {}
            Viewer::Member(uid) if uid == file.user_id => {}
            _ => return Err(policy::denied(viewer, &current)),
        },
    }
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
