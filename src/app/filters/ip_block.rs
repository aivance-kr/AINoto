use crate::app::services::ip_block::{self, Reason};
use crate::framework::cache::Cache;
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use crate::framework::rate_limit::client_ip;
use async_trait::async_trait;
use axum::{
    extract::{OriginalUri, Request},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use std::sync::Arc;

/// `client_ip` 가 IP 를 알 수 없을 때 돌려주는 값. 모든 요청이 한 버킷이라 차단 대상에서 뺀다.
pub const UNKNOWN_IP: &str = "unknown";
/// 인프라 프로브(프레임워크 제공). 차단된 IP 에서도 통과시킨다.
const PROBE_PATHS: &[&str] = &["/healthz", "/readyz"];

/// 차단된 IP 와 스캐너 경로(`wp-login.php`, `.env` 등) 요청을 가장 먼저 막는 전역 필터(이슈 #125).
/// 속도 제한 필터보다 앞에 두어 차단된 IP 가 속도 제한 카운터를 쓰지 않게 한다.
/// DB 장애로 차단 여부를 알 수 없으면 사이트 전체를 막지 않도록 통과시킨다(오류 로그).
pub struct IpBlockFilter {
    db: DbPool,
    cache: Cache,
    trust_proxy: bool,
}

impl IpBlockFilter {
    /// `IpBlockFilter::with_db_cache(app.db_handle(), app.cache_handle(), config.trust_proxy)` 로 바인딩한다.
    pub fn with_db_cache(db: DbPool, cache: Cache, trust_proxy: bool) -> BoxedFilter {
        Arc::new(Self {
            db,
            cache,
            trust_proxy,
        })
    }
}

/// 기한이 있는 차단이면 언제 풀리는지 `Retry-After`(초)로 알린다.
fn denied(retry_after: Option<i64>) -> Response {
    let mut res = (StatusCode::FORBIDDEN, "접근이 차단된 IP입니다.").into_response();
    if let Some(secs) = retry_after {
        res.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(secs));
    }
    res
}

#[async_trait]
impl Filter for IpBlockFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        // group() 으로 중첩된 라우터는 요청 URI 의 접두 경로를 떼므로 원본 URI 를 쓴다(쿼리스트링 제외)
        let path = req
            .extensions()
            .get::<OriginalUri>()
            .map_or_else(|| req.uri().path(), |o| o.0.path())
            .to_string();
        if PROBE_PATHS.contains(&path.as_str()) {
            return Ok(());
        }
        let ip = client_ip(req.headers(), req.extensions(), self.trust_proxy);

        match ip_block::find_active(&self.cache, &self.db, &ip).await {
            Ok(Some(b)) => return Err(denied(b.retry_after)),
            Ok(None) => {}
            Err(e) => tracing::error!(error = %e, "차단 IP 조회 실패 → 통과"),
        }

        if ip != UNKNOWN_IP && ip_block::is_scanner_path(&path) {
            if let Err(e) = ip_block::block_ip(
                &self.cache,
                &self.db,
                &ip,
                Reason::Scanner,
                Some(ip_block::AUTO_BLOCK_HOURS),
                None,
                &path,
            )
            .await
            {
                tracing::error!(error = %e, "스캐너 자동 차단 실패");
            }
            return Err(denied(Some(ip_block::AUTO_BLOCK_HOURS * 3600)));
        }
        Ok(())
    }
}
