//! 글쓰기 화면 AI 제안 (이슈 #151). `POST /ai/suggest` — 로그인 + 게시판 쓰기 권한 + CSRF 헤더.
//! 제안은 JSON 으로만 돌려주고 저장하지 않는다. 글 저장 경로와 완전히 분리되어 있다.

use super::board::valid_slug;
use crate::app::models::board::Board;
use crate::app::services::{
    ai_assist as ai,
    policy::{self, Viewer},
    post_write::MAX_CONTENT_BYTES,
};
use crate::framework::core::{AppResult, Ctx};
use axum::{http::StatusCode, response::IntoResponse};

fn json_error(status: StatusCode, msg: &str) -> AppResult {
    Ok((status, axum::Json(serde_json::json!({ "error": msg }))).into_response())
}

pub async fn suggest(ctx: Ctx) -> AppResult {
    // 키 미설정이면 기능이 없는 것처럼 거부한다
    if !ai::is_configured() {
        return json_error(StatusCode::NOT_FOUND, "사용할 수 없는 기능입니다.");
    }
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
    use crate::framework::db::Model;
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
    let title = ctx.post("title").map(String::as_str).unwrap_or("");
    let mut content = ctx
        .post("content")
        .map(String::as_str)
        .unwrap_or("")
        .to_string();
    if content.len() > MAX_CONTENT_BYTES {
        let mut cut = MAX_CONTENT_BYTES;
        while !content.is_char_boundary(cut) {
            cut -= 1;
        }
        content.truncate(cut);
    }
    if title.trim().is_empty() && ai::prepare_text(&content).trim().is_empty() {
        return json_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "제목이나 내용을 먼저 입력하세요.",
        );
    }
    // 사용자별 호출 제한(분·일). 캐시 오류는 차단
    for (key, max, win) in [
        (format!("ai:suggest:m:{uid}"), ai::RATE_PER_MIN, 60),
        (format!("ai:suggest:d:{uid}"), ai::RATE_PER_DAY, 86_400),
    ] {
        if !super::auth::within_limit(&ctx, &key, max, win).await {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "제안 요청이 너무 잦습니다. 잠시 후 다시 시도하세요.",
            );
        }
    }
    match ai::suggest(title, &content).await {
        Ok(s) => Ok(axum::Json(s).into_response()),
        Err(_) => json_error(
            StatusCode::BAD_GATEWAY,
            "제안을 가져오지 못했습니다. 잠시 후 다시 시도하세요.",
        ),
    }
}
