//! 게시글 본문 HTML 정화 (allowlist, `ammonia` 기본 정책).
//! 저장 시점(글쓰기 이슈)과 렌더 시점 둘 다 이 함수를 쓴다: 저장분이 오염돼도 화면에서 한 번 더 걸러 이중 방어한다.
//! `<script>`·이벤트 핸들러(`onerror` 등)·`javascript:`/`data:` URL 은 제거되고, 링크에는 `rel="noopener noreferrer"` 가 붙는다.

/// 허용 목록에 없는 태그·속성·URL 스킴을 제거한 HTML 을 돌려준다.
pub fn sanitize(html: &str) -> String {
    ammonia::clean(html)
}

/// 운영자 페이지(`pages.content`) 전용 정책: 기본 정책에 `<style>`·`style`·`class`·`id` 를 더 허용한다.
/// 완화 근거: 페이지 작성·수정은 `/admin` 그룹(AdminFilter)의 운영자만 가능하다. 게시글·댓글에는 쓰지 않는다.
pub fn sanitize_page(html: &str) -> String {
    ammonia::Builder::default()
        .rm_clean_content_tags(["style"])
        .add_tags(["style"])
        .add_generic_attributes(["style", "class", "id"])
        .clean(html)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::{sanitize, sanitize_page};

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

    const DESIGNED: &str = r#"<style>.hero > p{color:#123}</style><div id="hero" class="hero" style="padding:8px"><p>본문</p></div>"#;

    #[test]
    fn page_policy_keeps_design_attributes_and_style_element() {
        let out = sanitize_page(DESIGNED);
        for want in [
            "<style>.hero > p{color:#123}</style>",
            r#"id="hero""#,
            r#"class="hero""#,
            r#"style="padding:8px""#,
        ] {
            assert!(out.contains(want), "{want}: {out}");
        }
        assert_eq!(sanitize_page(&out), out, "재정화해도 그대로여야 한다");
    }

    #[test]
    fn page_policy_still_blocks_scripts() {
        let out = sanitize_page(
            r#"<script>a()</script><p onclick="x()">t</p><a href="javascript:a()">l</a><iframe src="/x"></iframe><form><input></form><style></style><script>b()</script>"#,
        );
        for bad in [
            "<script",
            "onclick",
            "javascript:",
            "<iframe",
            "<form",
            "<input",
        ] {
            assert!(!out.contains(bad), "{bad}: {out}");
        }
    }

    #[test]
    fn member_policy_strips_design_attributes() {
        let out = sanitize(DESIGNED);
        for bad in ["<style", "style=", "class=", "id="] {
            assert!(!out.contains(bad), "{bad}: {out}");
        }
        assert!(out.contains("<p>본문</p>"), "{out}");
    }
}
