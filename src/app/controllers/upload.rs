//! 본문 이미지 업로드와 첨부파일 다운로드 (이슈 #77, TRD §6.4).

use super::board::valid_slug;
use crate::app::models::{board::Board, file::File, post::Post};
use crate::app::services::{
    ip_block,
    policy::{self, Viewer},
    scheduled_publish, upload as up,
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

/// `POST /upload/image` — 로그인한 회원이 **글을 쓸 수 있는 게시판**(폼 필드 `board` = 슬러그)에서만.
/// 사용자별 분당 횟수·미연결 이미지 개수/용량 한도를 `store()` 전에 확인한다(#102).
/// 성공 시 `{"location": "/img/<id>"}`. 글에 연결되기 전까지 `files.post_id` 는 NULL 이며 24시간 뒤 purge 대상이다.
pub async fn image(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return json_error(StatusCode::UNAUTHORIZED, "로그인이 필요합니다.");
    };
    let slug = ctx.post("board").map(String::as_str).unwrap_or("");
    if !valid_slug(slug) {
        return json_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "게시판을 지정해야 합니다.",
        );
    }
    let Some(board) = Board::query()
        .where_eq_ci("slug", slug)
        .first(&ctx.db)
        .await?
    else {
        return json_error(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };
    if !policy::can_write(&board, viewer) {
        return json_error(
            StatusCode::FORBIDDEN,
            "이 게시판에 글을 쓸 권한이 없습니다.",
        );
    }
    store_image(&ctx, uid, true).await
}

/// `POST /admin/pages/image` — 운영자 페이지 편집기 전용(이슈 #263). 권한은 `/admin` 그룹의 `AdminFilter` 가 판정한다.
/// 미연결 한도는 적용하지 않는다(운영자 전용, 안 쓴 파일은 24시간 뒤 정리). 저장한 이미지는 페이지를 저장해
/// 본문이 참조하면 공개되고 정리에서 빠지며, 그 전에는 운영자만 본다.
pub async fn page_image(ctx: Ctx) -> AppResult {
    let Some(uid) = ctx.session.get::<i64>("admin_id").await else {
        return json_error(StatusCode::UNAUTHORIZED, "운영자 로그인이 필요합니다.");
    };
    store_image(&ctx, uid, false).await
}

/// 속도 제한 → 검증 → (`quota` 면) 미연결 한도 → 저장.
async fn store_image(ctx: &Ctx, uid: i64, quota: bool) -> AppResult {
    // 속도 제한: 사용자별 고정 윈도우. 캐시 오류는 fail-closed.
    match ctx.cache.incr(&format!("upload:img:{uid}"), 1, 60).await {
        Ok(n) if n <= up::upload_rate_per_min() => {}
        Ok(_) => {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "업로드가 너무 잦습니다. 잠시 후 다시 시도하세요.",
            )
        }
        Err(e) => {
            tracing::error!(error = %e, "upload rate limit cache error");
            return json_error(StatusCode::SERVICE_UNAVAILABLE, "잠시 후 다시 시도하세요.");
        }
    }
    let Some(file) = ctx.file("file") else {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, "파일이 없습니다.");
    };
    if let Err(msg) = up::validate_image(file) {
        return json_error(StatusCode::UNPROCESSABLE_ENTITY, &msg);
    }
    // 쿼터: 글·페이지에 연결되지 않은 이미지 개수·총용량
    if quota {
        let (count, total) = up::orphan_usage(&ctx.db, uid).await?;
        if count >= up::orphan_max_count()
            || total + file.size() as i64 > up::orphan_max_total_bytes()
        {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "글에 쓰지 않은 이미지가 너무 많습니다. 글을 등록하거나 잠시 뒤 다시 시도하세요.",
            );
        }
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

/// 파일을 찾지 못한 404. IP 별로 세어 반복되면 자동 차단한다(이슈 #125).
async fn not_found_counted(ctx: &Ctx) -> AppError {
    ip_block::record_not_found(&ctx.cache, &ctx.db, &ctx.ip, &ctx.path).await;
    not_found()
}

async fn is_admin_session(ctx: &Ctx) -> bool {
    match ctx.session.get::<i64>("admin_id").await {
        Some(id) => matches!(policy::viewer_of(ctx, id).await, Viewer::Admin(_)),
        None => false,
    }
}

/// 파일이 속한 글의 게시판 `can_read` 와 글의 `can_read_post`(비밀글)를 요구한다. 글에 연결되지 않은 파일은 올린 사람(과 운영자)만,
/// 단 공개 운영자 페이지가 참조하는 이미지는 누구나. 거부 시 비로그인은 로그인으로, 회원은 403 (`current` 는 로그인 후 복귀 경로).
async fn authorize(ctx: &Ctx, file: &File, current: &str) -> Result<(), AppError> {
    let viewer = policy::viewer(ctx).await;
    match file.post_id {
        Some(pid) => {
            // 휴지통 글의 이미지·첨부는 누구에게도 내려주지 않는다
            let post = Post::find(&ctx.db, pid)
                .await?
                .filter(|p| p.deleted_at.is_none())
                .ok_or_else(not_found)?;
            // 예약 발행 전 글의 이미지·첨부는 작성자·운영자 외에는 존재 자체를 숨긴다(이슈 #134)
            if !scheduled_publish::post_is_published(&post) && !policy::can_edit(&post, viewer) {
                return Err(not_found());
            }
            let board = Board::find(&ctx.db, post.board_id)
                .await?
                .ok_or_else(not_found)?;
            if !policy::can_read(&board, viewer) || !policy::can_read_post(&post, viewer) {
                return Err(policy::denied(viewer, current));
            }
        }
        None => match viewer {
            Viewer::Admin(_) => {}
            Viewer::Member(uid) if uid == file.user_id => {}
            // 페이지 편집기 미리보기: `/admin/login` 만 거친 운영자(`admin_id`)
            _ if file.kind == "image" && is_admin_session(ctx).await => {}
            _ if file.kind == "image"
                && up::page_referenced(&ctx.db, file.id, &file.path, true).await? => {}
            _ => return Err(policy::denied(viewer, current)),
        },
    }
    Ok(())
}

/// `GET /img/:id` — 본문 이미지. `can_read` 통과 시 inline 으로 내려준다(이슈 #101).
/// 공개(`all`) 게시판의 비밀글이 아닌 이미지만 공유 캐시를 허용하고, 나머지는 `private, no-store`.
pub async fn image_show(ctx: Ctx) -> AppResult {
    let Some(id) = ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0)
    else {
        return Err(not_found_counted(&ctx).await);
    };
    let Some(file) = File::find(&ctx.db, id).await?.filter(|f| f.kind == "image") else {
        return Err(not_found_counted(&ctx).await);
    };
    authorize(&ctx, &file, &format!("/img/{id}")).await?;
    let disk = up::disk_path(&file.path).ok_or_else(not_found)?;
    let ext = disk.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mime = up::image_mime(ext).ok_or_else(not_found)?;
    let bytes = tokio::fs::read(&disk).await.map_err(|_| not_found())?;
    let public = match file.post_id {
        Some(pid) => match Post::find(&ctx.db, pid).await? {
            Some(p) => Board::find(&ctx.db, p.board_id).await?.is_some_and(|b| {
                b.perm_read == "all" && !p.is_secret && scheduled_publish::post_is_published(&p)
            }),
            None => false,
        },
        None => up::page_referenced(&ctx.db, file.id, &file.path, true).await?,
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
    let Some(id) = ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0)
    else {
        return Err(not_found_counted(&ctx).await);
    };
    let Some(file) = File::find(&ctx.db, id).await? else {
        return Err(not_found_counted(&ctx).await);
    };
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
