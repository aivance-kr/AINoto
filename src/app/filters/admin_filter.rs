use crate::app::services::policy::{viewer_from_row, Viewer};
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::{header::HeaderValue, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use std::sync::Arc;

/// 운영자 로그인 경로. 필터가 걸린 `/admin` 그룹 안에 있지만 비로그인도 들어올 수 있다.
const LOGIN_PATH: &str = "/admin/login";
/// 로그인 2단계(TOTP) 입력 경로. 대기 세션만으로 들어오므로 마찬가지로 통과시킨다(#124)
const TOTP_PATH: &str = "/admin/login/totp";
const NOINDEX: &str = "noindex, nofollow";

/// `/admin/*` 보호 필터. 사용자 세션(`user_id`)과 분리된 `admin_id` 만 보며,
/// 매 요청 DB 에서 `role = 'admin' AND status = 'active'` 를 다시 확인한다.
/// 강등·탈퇴된 계정의 운영자 세션은 `admin_id` 만 지운다(사용자 로그인은 유지).
/// DB 오류는 통과시키지 않는다(fail-closed). 모든 응답에 `X-Robots-Tag: noindex` 를 붙인다.
pub struct AdminFilter {
    db: DbPool,
}

impl AdminFilter {
    /// `AdminFilter::with_db(app.db_handle())` 로 바인딩한다.
    pub fn with_db(db: DbPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

fn noindex(mut res: Response) -> Response {
    res.headers_mut()
        .insert("x-robots-tag", HeaderValue::from_static(NOINDEX));
    res
}

#[async_trait]
impl Filter for AdminFilter {
    async fn before(&self, req: &mut Request, session: &AppSession) -> Result<(), Response> {
        // group() 으로 중첩된 라우터는 요청 URI 의 접두 경로를 떼므로 원본 URI 를 쓴다
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map_or_else(|| req.uri().path(), |o| o.0.path());
        if path == LOGIN_PATH || path == TOTP_PATH {
            return Ok(());
        }

        if let Some(id) = session.get::<i64>("admin_id").await {
            match crate::framework::dialect::query_as::<(String, String)>(
                "SELECT role, status FROM users WHERE id = ?",
            )
            .bind(id)
            .fetch_optional(&self.db)
            .await
            {
                Ok(Some((role, status)))
                    if matches!(viewer_from_row(id, &role, &status), Viewer::Admin(_)) =>
                {
                    return Ok(());
                }
                Ok(_) => {
                    let _ = session.remove("admin_id").await;
                }
                Err(e) => {
                    tracing::error!(error = %e, "AdminFilter 계정 조회 실패 → 차단");
                    return Err(noindex(
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            "잠시 후 다시 시도해 주세요.",
                        )
                            .into_response(),
                    ));
                }
            }
        }
        let _ = session
            .set_flashdata("error", "운영자 로그인이 필요합니다.")
            .await;
        Err(noindex(Redirect::to(LOGIN_PATH).into_response()))
    }

    async fn after(&self, res: &mut Response) {
        res.headers_mut()
            .insert("x-robots-tag", HeaderValue::from_static(NOINDEX));
    }
}
