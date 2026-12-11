//! 방문 통계 수집 필터 (이슈 #140). 전역 필터로 속도 제한 뒤에 건다.
//! 수집 실패(DB 오류)는 요청을 막지 않고 경고 로그만 남긴다. 원문 IP 는 저장·로그하지 않는다.

use crate::app::services::{page_visit, seo, view_count};
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use crate::framework::rate_limit::client_ip;
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::{header, Method},
    response::Response,
};
use std::sync::Arc;

pub struct VisitStatsFilter {
    db: DbPool,
    trust_proxy: bool,
}

impl VisitStatsFilter {
    /// `VisitStatsFilter::with_db(app.db_handle(), config.trust_proxy)` 로 바인딩한다.
    pub fn with_db(db: DbPool, trust_proxy: bool) -> BoxedFilter {
        Arc::new(Self { db, trust_proxy })
    }
}

/// `APP_BASE_URL` 의 호스트(자기 사이트 판정용).
fn own_host() -> Option<String> {
    let base = seo::site_base_url();
    let rest = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .unwrap_or(&base);
    let host = page_visit::host_of(rest);
    (!host.is_empty()).then_some(host)
}

#[async_trait]
impl Filter for VisitStatsFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        // 화면을 보는 GET 만 방문으로 센다(폼 제출·HEAD·프리플라이트 제외)
        if req.method() != Method::GET {
            return Ok(());
        }
        // group() 으로 중첩된 라우터는 요청 URI 의 접두 경로를 떼므로 원본 URI 를 쓴다(쿼리스트링 제외)
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map_or_else(|| req.uri().path(), |o| o.0.path())
            .to_string();
        if !page_visit::is_tracked(&path) {
            return Ok(());
        }
        let ip = client_ip(req.headers(), req.extensions(), self.trust_proxy);
        let referrer = page_visit::referrer_of(
            req.headers()
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok()),
            own_host().as_deref(),
        );
        if let Err(e) = page_visit::record(
            &self.db,
            &path,
            referrer.as_deref(),
            &ip,
            &view_count::salt(),
            chrono::Utc::now(),
        )
        .await
        {
            tracing::warn!(error = %e, "방문 통계 기록 실패");
        }
        Ok(())
    }
}
