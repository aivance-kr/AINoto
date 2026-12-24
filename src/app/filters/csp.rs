//! HTML 응답에 Content-Security-Policy 를 붙이는 전역 필터.
//! 채팅 위젯 주소는 운영자 화면에서 바뀌므로 고정값(`SECURITY_CSP`)이 아니라 응답마다 만든다.

use crate::app::services::aivoca::WIDGET_PATH;
use crate::framework::core::Filter;
use async_trait::async_trait;
use axum::{
    http::{header, HeaderValue},
    response::Response,
};

/// 위젯을 실제로 넣은 응답에 AivocaWidgetFilter 가 남기는 채팅 서버 주소(`https://host[:port]`).
/// 위젯이 없는 화면(로그인·운영자 등)은 외부 스크립트를 전혀 허용하지 않는다.
#[derive(Clone)]
pub struct WidgetOrigin(pub String);

/// 인라인 스크립트·이벤트 속성(`onclick` 등)은 허용하지 않는다.
/// 스타일은 TinyMCE 와 운영자 페이지의 `<style>`·`style` 때문에, 이미지는 글 본문의 외부 이미지 때문에 넓게 둔다.
fn policy(widget: Option<&str>) -> String {
    let (script, connect, frame) = match widget {
        Some(o) => (
            format!("'self' {o}{WIDGET_PATH}"),
            format!("'self' {o}"),
            o.to_string(),
        ),
        None => ("'self'".into(), "'self'".into(), "'none'".into()),
    };
    format!(
        "default-src 'self'; script-src {script}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob: https:; font-src 'self' data:; connect-src {connect}; \
         frame-src {frame}; object-src 'none'; base-uri 'self'; form-action 'self'"
    )
}

/// `AivocaWidgetFilter` 보다 바깥(먼저 등록)에 걸어야 위젯 주소를 볼 수 있다.
/// `SECURITY_CSP` 를 지정하면 프레임워크가 그 값을 붙이므로 물러난다.
pub struct CspFilter {
    enabled: bool,
}

impl Default for CspFilter {
    fn default() -> Self {
        Self {
            enabled: std::env::var("SECURITY_CSP").map_or(true, |v| v.trim().is_empty()),
        }
    }
}

#[async_trait]
impl Filter for CspFilter {
    async fn after(&self, res: &mut Response) {
        let widget = res.extensions_mut().remove::<WidgetOrigin>();
        let is_html = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/html"));
        if !self.enabled || !is_html || res.headers().contains_key(header::CONTENT_SECURITY_POLICY)
        {
            return;
        }
        match HeaderValue::from_str(&policy(widget.as_ref().map(|w| w.0.as_str()))) {
            Ok(v) => {
                res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
            }
            Err(e) => tracing::error!(error = %e, "CSP 헤더를 만들지 못함"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// 여는 태그가 CSP 에 막히는가: `src` 없는 스크립트, 외부 스크립트, `on…=` 속성, `javascript:` 주소
    fn blocked(tag: &str) -> bool {
        let t = tag.to_ascii_lowercase();
        let script = t.starts_with("<script")
            && !t.contains(r#"src="/public/"#)
            && !t.contains("application/ld+json");
        let handler = t.split_ascii_whitespace().skip(1).any(|w| {
            w.strip_prefix("on")
                .and_then(|r| r.split_once('='))
                .is_some_and(|(name, _)| {
                    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic())
                })
        });
        script || handler || t.contains("javascript:")
    }

    fn walk(dir: &Path, seen: &mut usize, bad: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, seen, bad);
            } else if path.extension().is_some_and(|x| x == "html") {
                *seen += 1;
                let html = std::fs::read_to_string(&path).unwrap();
                for (at, _) in html.match_indices('<') {
                    let tag = html[at..].split('>').next().unwrap_or_default();
                    if blocked(tag) {
                        bad.push(format!("{}: {tag}", path.display()));
                    }
                }
            }
        }
    }

    /// CSP 가 막는 인라인 스크립트·이벤트 속성이 템플릿에 다시 들어오지 않게 한다.
    #[test]
    fn templates_have_no_inline_script() {
        assert!(blocked("<script"));
        assert!(blocked(r#"<form onsubmit="return x()""#));
        assert!(!blocked(r#"<script src="/public/js/a.js""#));
        let (mut seen, mut bad) = (0, Vec::new());
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("views"),
            &mut seen,
            &mut bad,
        );
        assert!(seen > 0);
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
