//! AIVoca 위젯이 부르는 회원 토큰 발급 (이슈 #51). CSRF 는 전역 `CsrfFilter` 가 검증한다.

use crate::app::services::aivoca::{self, Claims};
use crate::app::services::policy::{self, Viewer};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use serde_json::json;

fn reply(status: StatusCode, body: serde_json::Value) -> AppResult {
    let headers = [(header::CACHE_CONTROL, "no-store")];
    Ok((status, headers, axum::Json(body)).into_response())
}

/// 위젯은 401 만 비회원으로 보므로 로그인 화면으로 리다이렉트하지 않는다.
pub async fn token(ctx: Ctx) -> AppResult {
    let Some(cfg) = aivoca::config() else {
        return reply(StatusCode::NOT_FOUND, json!({ "error": "not_found" }));
    };
    let (id, role) = match policy::viewer(&ctx).await {
        Viewer::Member(id) => (id, "member"),
        Viewer::Admin(id) => (id, "admin"),
        Viewer::Guest => return reply(StatusCode::UNAUTHORIZED, json!({ "error": "guest" })),
    };
    let nickname: String =
        crate::framework::dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
            .bind(id)
            .fetch_one(&ctx.db)
            .await?;
    let claims = Claims {
        site_key: &cfg.site_key,
        sub: id.to_string(),
        nickname: &nickname,
        role,
        exp: chrono::Utc::now().timestamp() + aivoca::TOKEN_TTL_SECS,
        jti: uuid::Uuid::new_v4().simple().to_string(),
    };
    let token = aivoca::sign(&claims, &cfg.secret).map_err(|e| AppError::msg(e.to_string()))?;
    reply(StatusCode::OK, json!({ "token": token }))
}
