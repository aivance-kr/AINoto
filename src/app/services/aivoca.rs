//! AIVoca 채팅 위젯 연동 (이슈 #51): 설정 읽기·검증, 회원 토큰 서명, 스크립트 태그.
//! 비밀키는 `.env` 의 `AIVOCA_SITE_SECRET` 에만 있다. DB·화면·로그에 남기지 않는다.

use crate::app::services::site;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha2::Sha256;

pub const ENV_SECRET: &str = "AIVOCA_SITE_SECRET";
/// 버전을 고정한 위젯 주소와 그 내용의 SHA-384. 채팅 서버가 이 버전의 내용을 바꾸지 않는다.
/// 새 버전으로 올릴 때는 AIVoca `docs/integration.md` 의 표를 보고 두 값을 함께 바꾼다.
pub const WIDGET_PATH: &str = "/widget/1.0.0.js";
pub const WIDGET_INTEGRITY: &str =
    "sha384-La9zFDN75XfAga9WQBrGz9nCqRlgxoaIG7Ia2SFHUWyhHHbahxhPr/8wjmY422rf";
pub const MAX_SITE_KEY: usize = 40;
/// 토큰 수명(초). 채팅 서버는 6분보다 먼 만료를 거부한다.
pub const TOKEN_TTL_SECS: i64 = 300;

pub struct Config {
    pub server_url: String,
    pub site_key: String,
    pub secret: String,
}

/// 비밀키. 비어 있으면 없는 것으로 본다.
pub fn secret() -> Option<String> {
    std::env::var(ENV_SECRET)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 위젯이 켜져 있고 설정이 모두 있을 때만 `Some`. 설정 누락은 오류가 아니라 꺼짐이다.
pub fn config() -> Option<Config> {
    if site::option(site::KEY_AIVOCA_ENABLED).as_deref() != Some("1") {
        return None;
    }
    Some(Config {
        server_url: site::option(site::KEY_AIVOCA_SERVER_URL)?,
        site_key: site::option(site::KEY_AIVOCA_SITE_KEY)?,
        secret: secret()?,
    })
}

/// 채팅 서버 주소: `https://host[:port]`. `http` 는 `localhost` 만 된다. 끝의 `/` 하나는 뗀다.
pub fn validate_server_url(raw: &str) -> Result<Option<String>, &'static str> {
    const MSG: &str = "채팅 서버 주소는 경로 없이 https://호스트 형식으로 입력하세요.";
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let v = v.strip_suffix('/').unwrap_or(v).to_ascii_lowercase();
    let (secure, rest) = match (v.strip_prefix("https://"), v.strip_prefix("http://")) {
        (Some(r), _) => (true, r),
        (_, Some(r)) => (false, r),
        _ => return Err(MSG),
    };
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let label_ok = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let port_ok = port.is_none_or(|p| {
        p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n > 0)
    });
    let ok = host.len() <= 253
        && host.split('.').all(label_ok)
        && port_ok
        && (secure || host == "localhost");
    if ok {
        Ok(Some(v))
    } else {
        Err(MSG)
    }
}

/// 사이트 키: 영문·숫자 40자 이하
pub fn validate_site_key(raw: &str) -> Result<Option<String>, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    if v.len() <= MAX_SITE_KEY && v.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(Some(v.to_string()))
    } else {
        Err("채팅 사이트 키는 40자 이하의 영문·숫자만 쓸 수 있습니다.")
    }
}

/// 켜는 데 필요한데 빠진 항목의 이름
pub fn missing(server_url: Option<&str>, site_key: Option<&str>) -> Vec<&'static str> {
    [
        (server_url.is_none(), "채팅 서버 주소"),
        (site_key.is_none(), "사이트 키"),
        (secret().is_none(), "비밀키(.env 의 AIVOCA_SITE_SECRET)"),
    ]
    .into_iter()
    .filter_map(|(gone, name)| gone.then_some(name))
    .collect()
}

#[derive(Serialize)]
pub struct Claims<'a> {
    pub site_key: &'a str,
    pub sub: String,
    pub nickname: &'a str,
    pub role: &'a str,
    pub exp: i64,
    pub jti: String,
}

/// HS256 JWT. 서명 키는 비밀키 문자열 그대로다.
pub fn sign(claims: &Claims<'_>, secret: &str) -> Result<String, serde_json::Error> {
    let head = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims)?);
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC 은 어떤 길이의 키든 받는다");
    mac.update(format!("{head}.{body}").as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{head}.{body}.{sig}"))
}

fn escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 렌더링된 페이지에 이미 들어 있는 CSRF 토큰. 필터의 `after` 는 세션을 볼 수 없어 여기서 얻는다.
/// 본문 글이 흉내 낸 값을 넘기지 않게 UUID 모양만 받는다.
fn page_csrf(html: &str) -> Option<&str> {
    [r#""X-CSRF-TOKEN": ""#, r#"name="_csrf_token" value=""#]
        .iter()
        .find_map(|marker| {
            let rest = &html[html.find(marker)? + marker.len()..];
            let token = &rest[..rest.find('"')?];
            uuid::Uuid::parse_str(token).is_ok().then_some(token)
        })
}

/// 마지막 `</body>` 앞에 위젯 스크립트를 넣는다. `</body>` 가 없으면(부분 응답) `None`.
/// 페이지에 CSRF 토큰이 없는 테마에서는 토큰 주소를 빼서 비회원으로 읽게 한다.
pub fn inject(html: &str, cfg: &Config) -> Option<String> {
    let at = html.to_ascii_lowercase().rfind("</body>")?;
    let member = page_csrf(html).map_or_else(String::new, |token| {
        format!(
            r#" data-token-url="/chat/token" data-csrf-header="X-CSRF-TOKEN" data-csrf-token="{}""#,
            escape(token)
        )
    });
    let tag = format!(
        r#"<script src="{}{WIDGET_PATH}" integrity="{WIDGET_INTEGRITY}" crossorigin="anonymous" async data-site-key="{}" data-login-url="/login"{member}></script>"#,
        escape(&cfg.server_url),
        escape(&cfg.site_key),
    );
    Some([&html[..at], &tag, "\n", &html[at..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            server_url: "https://chat.test".into(),
            site_key: "abc".into(),
            secret: "s".into(),
        }
    }

    /// AIVoca `docs/integration.md` 의 예시와 같은 값. 저쪽 저장소의 테스트가 같은 토큰을 실제로 검증한다.
    #[test]
    fn signature_matches_the_aivoca_guide_example() {
        let claims = Claims {
            site_key: "examplesite0000000000000",
            sub: "42".into(),
            nickname: "홍길동",
            role: "member",
            exp: 1_800_000_300,
            jti: "00112233445566778899aabbccddeeff".into(),
        };
        assert_eq!(
            sign(&claims, "example-secret-do-not-use-in-production").unwrap(),
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzaXRlX2tleSI6ImV4YW1wbGVzaXRlMDAwMDAwMDAwMDAwMCIsInN1YiI6IjQyIiwibmlja25hbWUiOiLtmY3quLjrj5kiLCJyb2xlIjoibWVtYmVyIiwiZXhwIjoxODAwMDAwMzAwLCJqdGkiOiIwMDExMjIzMzQ0NTU2Njc3ODg5OWFhYmJjY2RkZWVmZiJ9.ztnbHCtSWCZGf9sLNFrrk5cxYG4SpCA5AEZ4cBdLcbM"
        );
    }

    #[test]
    fn server_url_accepts_origin_only() {
        for (raw, want) in [
            ("https://voca.test", "https://voca.test"),
            (" https://Voca.test/ ", "https://voca.test"),
            ("https://voca.test:8443", "https://voca.test:8443"),
            ("http://localhost:13042", "http://localhost:13042"),
        ] {
            assert_eq!(
                validate_server_url(raw),
                Ok(Some(want.to_string())),
                "{raw}"
            );
        }
        assert_eq!(validate_server_url("  "), Ok(None));
        for bad in [
            "http://voca.test",
            "http://localhost.evil.test",
            "https://voca.test/path",
            "https://voca.test//",
            "https://voca.test?x=1",
            "https://voca.test#a",
            "https://user@voca.test",
            "https://voca.test:0",
            "https://voca.test:",
            "https://voca.test:99999",
            "https://",
            "https://-a.test",
            "https://a..test",
            "https://a\".test",
            "javascript:alert(1)",
            "voca.test",
        ] {
            assert!(validate_server_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn site_key_is_alphanumeric() {
        assert_eq!(validate_site_key(" aZ9 "), Ok(Some("aZ9".into())));
        assert_eq!(validate_site_key(""), Ok(None));
        assert!(validate_site_key(&"a".repeat(41)).is_err());
        assert!(validate_site_key("a-b").is_err());
        assert!(validate_site_key("가").is_err());
    }

    #[test]
    fn inject_uses_only_the_last_body_end() {
        let html = "<title></body></title><body>글</BODY></html>";
        let out = inject(html, &cfg()).unwrap();
        assert_eq!(out.matches(WIDGET_PATH).count(), 1);
        assert!(
            out.starts_with("<title></body></title><body>글<script "),
            "{out}"
        );
        assert!(out.ends_with("</script>\n</BODY></html>"), "{out}");
        assert!(inject("<div>부분</div>", &cfg()).is_none());
    }

    #[test]
    fn inject_takes_csrf_from_page_and_ignores_forged_text() {
        let id = "6f1c1b1e-6f0a-4a57-9a53-0a4c3e0f2b11";
        for page in [
            format!(r#"<body hx-headers='{{"X-CSRF-TOKEN": "{id}"}}'></body>"#),
            format!(r#"<body><input name="_csrf_token" value="{id}"></body>"#),
        ] {
            let out = inject(&page, &cfg()).unwrap();
            assert!(out.contains(&format!(r#"data-csrf-token="{id}""#)), "{out}");
            assert!(out.contains(r#"data-token-url="/chat/token""#), "{out}");
        }
        let out = inject(r#"<body>"X-CSRF-TOKEN": "x"</body>"#, &cfg()).unwrap();
        assert!(!out.contains("data-token-url"), "{out}");
    }

    #[test]
    fn attributes_are_escaped() {
        let bad = Config {
            site_key: r#""><script>&"#.into(),
            ..cfg()
        };
        let out = inject("<body></body>", &bad).unwrap();
        assert!(
            out.contains(r#"data-site-key="&quot;&gt;&lt;script&gt;&amp;""#),
            "{out}"
        );
    }
}
