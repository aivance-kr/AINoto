//! AIVoca 위젯 스크립트 삽입 필터 (이슈 #51). 업로드 테마가 `layouts/base.html` 을 통째로 바꾸므로
//! 템플릿이 아니라 완성된 HTML 응답에 넣는다. 전역 필터 중 마지막에 건다.

use crate::app::filters::csp::WidgetOrigin;
use crate::app::services::aivoca;
use crate::framework::core::{AppResult, Ctx, Filter};
use async_trait::async_trait;
use axum::{
    body::{to_bytes, Body, HttpBody},
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use std::{future::Future, pin::Pin};

/// `after` 는 요청 경로를 모른다. 위젯을 넣지 않을 응답에 붙이고 이 필터가 떼는 내부 표시.
/// 운영자 화면은 AdminFilter, 비밀번호·토큰을 다루는 화면은 아래 두 가지가 붙인다.
const NO_WIDGET: HeaderName = HeaderName::from_static("x-ainoto-no-widget");

pub fn mark_no_widget(res: &mut Response) {
    res.headers_mut()
        .insert(NO_WIDGET, HeaderValue::from_static("1"));
}

/// 그룹 전체에서 위젯을 뺀다
#[derive(Default)]
pub struct NoWidgetFilter;

#[async_trait]
impl Filter for NoWidgetFilter {
    async fn after(&self, res: &mut Response) {
        mark_no_widget(res);
    }
}

type Page = Pin<Box<dyn Future<Output = AppResult> + Send>>;

/// 핸들러 응답(오류 포함)에 `mark` 를 적용한다
fn marked<F, Fut>(
    handler: F,
    mark: fn(&mut Response),
) -> impl Fn(Ctx) -> Page + Clone + Send + Sync + 'static
where
    F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = AppResult> + Send + 'static,
{
    move |ctx| {
        let page = handler(ctx);
        Box::pin(async move {
            let mut res = page.await.unwrap_or_else(IntoResponse::into_response);
            mark(&mut res);
            Ok(res)
        })
    }
}

/// 핸들러 하나에서 위젯을 뺀다. 외부 스크립트가 입력 중인 비밀번호나 화면의 토큰을 읽지 못하게 한다.
pub fn no_widget<F, Fut>(handler: F) -> impl Fn(Ctx) -> Page + Clone + Send + Sync + 'static
where
    F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = AppResult> + Send + 'static,
{
    marked(handler, mark_no_widget)
}

/// 주소에 토큰이 있는 화면. 위젯을 빼고, 다음 화면의 위젯이 `document.referrer` 로 주소를 읽지 못하게 한다.
pub fn token_page<F, Fut>(handler: F) -> impl Fn(Ctx) -> Page + Clone + Send + Sync + 'static
where
    F: Fn(Ctx) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = AppResult> + Send + 'static,
{
    marked(handler, |res| {
        mark_no_widget(res);
        res.headers_mut().insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin"),
        );
    })
}

#[derive(Default)]
pub struct AivocaWidgetFilter;

fn is_plain_html(res: &Response) -> bool {
    let h = res.headers();
    res.status() == StatusCode::OK
        && !h.contains_key(header::CONTENT_ENCODING)
        && h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"))
        // 길이를 모르는 본문은 스트리밍이므로 모아 읽지 않는다
        && res.body().size_hint().exact().is_some_and(|n| n > 0)
}

#[async_trait]
impl Filter for AivocaWidgetFilter {
    async fn after(&self, res: &mut Response) {
        let excluded = res.headers_mut().remove(NO_WIDGET).is_some();
        if excluded || !is_plain_html(res) {
            return;
        }
        let Some(cfg) = aivoca::config() else {
            return;
        };
        let body = std::mem::replace(res.body_mut(), Body::empty());
        let bytes = match to_bytes(body, usize::MAX).await {
            Ok(b) => b,
            Err(e) => {
                tracing::error!(error = %e, "위젯 삽입 중 응답 본문을 읽지 못함");
                *res.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
                res.headers_mut().remove(header::CONTENT_LENGTH);
                return;
            }
        };
        let Some(html) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| aivoca::inject(s, &cfg))
        else {
            *res.body_mut() = Body::from(bytes);
            return;
        };
        res.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(html.len()));
        *res.body_mut() = Body::from(html);
        res.extensions_mut().insert(WidgetOrigin(cfg.server_url));
    }
}
