//! 관리자 활동 로그 필터 (이슈 #123). `/admin` 그룹에서 `AdminFilter` 뒤에 건다.
//! `Filter::after` 는 요청 정보를 받지 못하므로 응답 상태 코드는 남기지 않는다.

use crate::app::services::{admin_log, view_count};
use crate::framework::config::AppConfig;
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use crate::framework::rate_limit::client_ip;
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::Method,
    response::Response,
};
use std::sync::Arc;

/// 로그인 시도는 기록할 운영자 세션이 없고 `LoginThrottle` 이 맡는다.
const LOGIN_PATH: &str = "/admin/login";

pub struct AdminLogFilter {
    db: DbPool,
}

impl AdminLogFilter {
    /// `AdminLogFilter::with_db(app.db_handle())` 로 바인딩한다.
    pub fn with_db(db: DbPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl Filter for AdminLogFilter {
    /// 기록 실패는 요청을 막지 않는다(fail-open). 그동안의 감사 누락은 에러 로그로만 남는다.
    async fn before(&self, req: &mut Request, session: &AppSession) -> Result<(), Response> {
        if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
            return Ok(());
        }
        // group() 으로 중첩된 라우터는 접두 경로를 떼므로 원본 URI 를 쓴다(쿼리스트링 제외)
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map_or_else(|| req.uri().path(), |o| o.0.path());
        if path == LOGIN_PATH {
            return Ok(());
        }
        let Some(admin_id) = session.get::<i64>("admin_id").await else {
            return Ok(());
        };

        let ip = client_ip(
            req.headers(),
            req.extensions(),
            AppConfig::get().trust_proxy,
        );
        let ip_hash = view_count::ip_hash(&ip, &view_count::salt());
        let saved = match crate::framework::dialect::query_scalar::<String>(
            "SELECT email FROM users WHERE id = ?",
        )
        .bind(admin_id)
        .fetch_one(&self.db)
        .await
        {
            Ok(email) => {
                let method = req.method().as_str();
                admin_log::record(&self.db, admin_id, &email, method, path, &ip_hash).await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = saved {
            tracing::error!(error = %e, admin_id, "관리자 활동 로그 기록 실패");
        }
        Ok(())
    }
}
