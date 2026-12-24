//! 임시 리다이렉트를 브라우저가 저장하지 못하게 하는 전역 필터.
//! 앞단 Apache 의 `ExpiresDefault` 는 Content-Type 이 없는 응답에 30일 캐시를 붙인다.
//! 비로그인 때 받은 `/admin/members → /admin/login` 이 저장되면 로그인한 뒤에도 재사용되고,
//! 로그인 화면은 로그인한 운영자를 대시보드로 보내므로 메뉴가 전부 대시보드로 가는 것처럼 보인다.

use crate::framework::core::Filter;
use async_trait::async_trait;
use axum::{
    http::{header, HeaderValue, StatusCode},
    response::Response,
};

/// 다른 필터가 `before` 에서 돌려준 리다이렉트까지 처리하려면 가장 먼저 등록해야 한다.
/// 영구 이동(301·308)과 `Cache-Control` 을 직접 정한 응답은 건드리지 않는다.
#[derive(Default)]
pub struct RedirectCacheFilter;

#[async_trait]
impl Filter for RedirectCacheFilter {
    async fn after(&self, res: &mut Response) {
        let temporary = matches!(
            res.status(),
            StatusCode::FOUND | StatusCode::SEE_OTHER | StatusCode::TEMPORARY_REDIRECT
        );
        if temporary && !res.headers().contains_key(header::CACHE_CONTROL) {
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::{IntoResponse, Redirect};

    async fn cache_control(res: impl IntoResponse) -> Option<String> {
        let mut res = res.into_response();
        RedirectCacheFilter.after(&mut res).await;
        res.headers()
            .get(header::CACHE_CONTROL)
            .map(|v| v.to_str().unwrap().to_string())
    }

    #[tokio::test]
    async fn temporary_redirects_are_not_stored() {
        for res in [
            Redirect::to("/admin/login").into_response(),
            Redirect::temporary("/x").into_response(),
            (StatusCode::FOUND, [(header::LOCATION, "/x")]).into_response(),
        ] {
            assert_eq!(cache_control(res).await.as_deref(), Some("no-store"));
        }
    }

    #[tokio::test]
    async fn other_responses_are_untouched() {
        assert_eq!(cache_control(Redirect::permanent("/x")).await, None);
        assert_eq!(cache_control("ok").await, None);
        let explicit = ([(header::CACHE_CONTROL, "max-age=60")], Redirect::to("/x"));
        assert_eq!(cache_control(explicit).await.as_deref(), Some("max-age=60"));
    }
}
