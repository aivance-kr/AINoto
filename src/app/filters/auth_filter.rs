use crate::app::services::auth::{login_url, safe_next};
use crate::framework::core::{AppSession, Filter};
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::Method,
    response::{IntoResponse, Redirect, Response},
};

/// 로그인 필수 필터. 미로그인 시 `/login?next=<현재 경로+쿼리>` 로 보낸다.
/// GET 이 아닌 요청은 되돌아올 수 없으므로 `next` 없이 `/login` 으로 보낸다.
// 보호 라우트(게시판·마이페이지 등 후속 이슈)에서 바인딩한다
#[allow(dead_code)]
#[derive(Default)]
pub struct AuthFilter;

#[async_trait]
impl Filter for AuthFilter {
    async fn before(&self, req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if session.get::<i64>("user_id").await.is_some() {
            return Ok(());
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
