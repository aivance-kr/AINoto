//! 운영자 댓글 금칙어 관리 (이슈 #122 후속). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::models::blocked_word::BlockedWord;
use crate::app::services::spam;
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "금칙어를 찾을 수 없습니다.");
const BASE: &str = "/admin/words";

pub async fn index(ctx: Ctx) -> AppResult {
    let words = BlockedWord::query()
        .order_by("id", "DESC")
        .get(&ctx.db)
        .await?;
    ctx.view(
        "admin/words/index.html",
        minijinja::context! {
            words,
            base => BASE,
            max_len => spam::MAX_WORD_LEN,
        },
    )
}

pub async fn store(ctx: Ctx) -> AppResult {
    let input = ctx.post("word").map(String::as_str).unwrap_or("");
    let error = match spam::validate_word(input) {
        Ok(word) => (!spam::add_blocked_word(&ctx.db, &word).await?)
            .then(|| "이미 등록된 금칙어입니다.".to_string()),
        Err(msg) => Some(msg),
    };
    match error {
        Some(msg) => ctx.session.set_flashdata("error", &msg).await?,
        None => {
            ctx.session
                .set_flashdata("success", "금칙어를 추가했습니다.")
                .await?
        }
    }
    ctx.redirect(BASE)
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let id: i64 = ctx
        .param("id")
        .and_then(|v| v.parse().ok())
        .ok_or(NOT_FOUND)?;
    if !BlockedWord::delete(&ctx.db, id).await? {
        return Err(NOT_FOUND.into());
    }
    ctx.session
        .set_flashdata("success", "금칙어를 삭제했습니다.")
        .await?;
    ctx.redirect(BASE)
}
