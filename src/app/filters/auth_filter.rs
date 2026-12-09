use crate::app::services::auth::{login_url, safe_next};
use crate::app::services::policy::{viewer_from_row, Viewer};
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::{Method, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use sqlx::MySqlPool;
use std::sync::Arc;

/// 로그인 필수 필터. 미로그인 시 `/login?next=<현재 경로+쿼리>` 로 보낸다.
/// GET 이 아닌 요청은 되돌아올 수 없으므로 `next` 없이 `/login` 으로 보낸다.
/// 세션의 `user_id` 만 믿지 않고 매 요청 DB 에서 `status = 'active'` 를 확인한다.
/// 탈퇴·정지·삭제된 계정의 세션은 파기한다. DB 오류는 통과시키지 않는다(fail-closed).
// 보호 라우트(게시판·마이페이지 등 후속 이슈)에서 바인딩한다
#[allow(dead_code)]
pub struct AuthFilter {
    db: MySqlPool,
}

#[allow(dead_code)]
impl AuthFilter {
    /// `AuthFilter::with_db(app.db_handle())` 로 바인딩한다.
    pub fn with_db(db: MySqlPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl Filter for AuthFilter {
    async fn before(&self, req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if let Some(uid) = session.get::<i64>("user_id").await {
            match sqlx::query_as::<_, (String, String)>(
                "SELECT role, status FROM users WHERE id = ?",
            )
            .bind(uid)
            .fetch_optional(&self.db)
            .await
            {
                Ok(Some((role, status)))
                    if viewer_from_row(uid, &role, &status) != Viewer::Guest =>
                {
                    return Ok(());
                }
                Ok(_) => session.destroy().await,
                Err(e) => {
                    tracing::error!(error = %e, "AuthFilter 계정 조회 실패 → 차단");
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        "잠시 후 다시 시도해 주세요.",
                    )
                        .into_response());
                }
            }
        }
        let _ = session
            .set_flashdata("error", "로그인이 필요한 서비스입니다.")
            .await;
        let target = if req.method() == Method::GET {
            // group() 으로 중첩된 라우터는 요청 URI 의 접두 경로를 떼므로 원본 URI 를 쓴다
            let uri = req
                .extensions()
                .get::<OriginalUri>()
                .map_or_else(|| req.uri().clone(), |o| o.0.clone());
            uri.path_and_query()
                .and_then(|pq| safe_next(pq.as_str()))
                .map_or_else(|| "/login".to_string(), |n| login_url(&n))
        } else {
            "/login".to_string()
        };
        Err(Redirect::to(&target).into_response())
    }
}
