//! 게시글 본문 HTML 정화 (allowlist, `ammonia` 기본 정책).
//! 저장 시점(글쓰기 이슈)과 렌더 시점 둘 다 이 함수를 쓴다: 저장분이 오염돼도 화면에서 한 번 더 걸러 이중 방어한다.
//! `<script>`·이벤트 핸들러(`onerror` 등)·`javascript:`/`data:` URL 은 제거되고, 링크에는 `rel="noopener noreferrer"` 가 붙는다.

/// 허용 목록에 없는 태그·속성·URL 스킴을 제거한 HTML 을 돌려준다.
pub fn sanitize(html: &str) -> String {
    ammonia::clean(html)
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn strips_script_and_content() {
        let out = sanitize("<p>안녕</p><script>alert(1)</script>");
        assert_eq!(out, "<p>안녕</p>");
    }

    #[test]
    fn strips_event_handlers() {
        let out = sanitize(r#"<img src="/a.png" onerror="alert(1)"><b onclick="x()">굵게</b>"#);
        assert!(
            !out.contains("onerror") && !out.contains("onclick"),
            "{out}"
        );
        assert!(
            out.contains("<b>굵게</b>") && out.contains("/a.png"),
            "{out}"
        );
    }

    #[test]
    fn strips_dangerous_url_schemes() {
        let out = sanitize(
            r#"<a href="javascript:alert(1)">x</a><a href="data:text/html;base64,AAAA">y</a><img src="javascript:alert(1)">"#,
        );
        assert!(
            !out.contains("javascript:") && !out.contains("data:"),
            "{out}"
        );
    }

    #[test]
    fn strips_iframe_style_and_form() {
        let out = sanitize(
            r#"<iframe src="https://evil.test"></iframe><style>*{display:none}</style><form action="/x"><input name="a"></form>"#,
        );
        for bad in ["iframe", "<style", "<form", "<input"] {
            assert!(!out.contains(bad), "{bad}: {out}");
        }
    }

    #[test]
    fn keeps_safe_formatting_and_hardens_links() {
        let out =
            sanitize(r#"<h2>제목</h2><ul><li><a href="https://ok.test/x">링크</a></li></ul>"#);
        assert!(
            out.contains("<h2>제목</h2>") && out.contains("<li>"),
            "{out}"
        );
        assert!(out.contains(r#"href="https://ok.test/x""#), "{out}");
        assert!(
            out.contains("noopener") && out.contains("noreferrer"),
            "{out}"
        );
    }

    #[test]
    fn broken_markup_is_closed_not_passed_through() {
        let out = sanitize(r#"<p>a<img src=x onerror=alert(1)"#);
        assert!(!out.contains("onerror"), "{out}");
    }
}
