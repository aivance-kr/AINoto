//! 로그인 보조 로직 (PRD M-03, TRD §5.2). 순수 함수 위주라 DB 없이 테스트한다.

use argon2::{
    password_hash::{PasswordHash, PasswordVerifier},
    Argon2,
};
use std::sync::OnceLock;

/// `next` 허용 최대 길이(경로+쿼리)
const NEXT_MAX_LEN: usize = 512;

/// 로그인 뒤 돌아갈 곳이 될 수 없는 인증 화면(경로의 첫 마디).
/// 로그인·로그아웃은 루프가 되고, 가입·메일 인증·비밀번호 찾기는 로그인한 사람에게 쓸모가 없다.
/// 가입 직후 `/login` 으로 넘어오면 Referer 가 가입 화면이라 여기서 걸러야 한다(이슈 #121).
const AUTH_SEGMENTS: [&str; 6] = [
    "login",
    "logout",
    "register",
    "verify-email",
    "password",
    "auth",
];

/// 로그인 후 돌아갈 경로 검증(오픈 리다이렉트 방지). 통과하면 그대로, 아니면 `None`.
/// 허용: `/` 로 시작하는 내부 경로. 거부: `//`·`\`·스킴·제어문자·길이 초과.
pub fn safe_next(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > NEXT_MAX_LEN || !raw.starts_with('/') {
        return None;
    }
    if raw.starts_with("//") || raw.contains('\\') || raw.chars().any(|c| c.is_control()) {
        return None;
    }
    // `/` 뒤에 스킴(`/http://..`)은 내부 경로라 허용하되, 인코딩된 우회(`%2f`, `%5c`)는 첫 글자 기준으로 막는다
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("/%2f") || lower.starts_with("/%5c") {
        return None;
    }
    let path = raw.split(['?', '#']).next().unwrap_or("");
    let first = path.split('/').nth(1).unwrap_or("");
    if AUTH_SEGMENTS.contains(&first) {
        return None;
    }
    Some(raw.to_string())
}

/// `Referer` 전체 URL 에서 같은 호스트의 내부 경로만 꺼낸다. `host` 는 요청의 `Host` 헤더.
pub fn referer_path(referer: &str, host: &str) -> Option<String> {
    let rest = referer
        .strip_prefix("http://")
        .or_else(|| referer.strip_prefix("https://"))?;
    let (ref_host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || !ref_host.eq_ignore_ascii_case(host) {
        return None;
    }
    safe_next(path)
}

/// `/login?next=<인코딩된 경로>` URL 을 만든다. (AuthFilter 에서 사용)
#[allow(dead_code)]
pub fn login_url(next: &str) -> String {
    format!("/login?next={}", percent_encode(next))
}

#[allow(dead_code)]
pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 존재하지 않는 계정에도 같은 시간을 쓰기 위한 더미 해시(프로세스당 한 번 생성).
fn dummy_hash() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| {
        crate::app::services::email_verification::hash_password("dummy-password-for-timing")
            .unwrap_or_default()
    })
}

/// 비밀번호 검증. `stored` 가 없거나(계정 없음) 해시가 깨졌으면 더미 해시로 검증을 한 번 수행하고 `false`.
/// CPU 작업이므로 `spawn_blocking` 안에서 호출한다.
pub fn verify_password(password: &str, stored: Option<&str>) -> bool {
    let argon = Argon2::default();
    if let Some(hash) = stored.and_then(|s| PasswordHash::new(s).ok()) {
        return argon.verify_password(password.as_bytes(), &hash).is_ok();
    }
    if let Ok(hash) = PasswordHash::new(dummy_hash()) {
        let _ = argon.verify_password(password.as_bytes(), &hash);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_next_accepts_internal_paths_with_query() {
        assert_eq!(
            safe_next("/boards/free?page=2&q=a"),
            Some("/boards/free?page=2&q=a".into())
        );
        assert_eq!(safe_next("/"), Some("/".into()));
    }

    #[test]
    fn safe_next_rejects_external_and_tricky() {
        for bad in [
            "",
            "boards",
            "//evil.com",
            "/\\evil.com",
            "\\\\evil.com",
            "http://evil.com",
            "https://evil.com/x",
            "javascript:alert(1)",
            "/%2fevil.com",
            "/%5Cevil.com",
            "/a\r\nSet-Cookie: x=1",
            "/login",
            "/login?next=/x",
            "/logout",
            "/login/totp",
            "/register",
            "/register/",
            "/register?next=/x",
            "/verify-email?token=abc",
            "/verify-email/resend",
            "/password/forgot",
            "/password/reset?token=abc",
            "/auth/google?next=/x",
        ] {
            assert_eq!(safe_next(bad), None, "{bad}");
        }
        // 이름이 비슷할 뿐인 일반 경로는 막지 않는다
        for ok in [
            "/registered",
            "/login-help",
            "/boards/register",
            "/me/password",
        ] {
            assert_eq!(safe_next(ok), Some(ok.into()), "{ok}");
        }
        let long = format!("/{}", "a".repeat(NEXT_MAX_LEN));
        assert_eq!(safe_next(&long), None);
    }

    #[test]
    fn referer_path_requires_same_host() {
        assert_eq!(
            referer_path("http://a.test/boards/1?x=1", "a.test"),
            Some("/boards/1?x=1".into())
        );
        assert_eq!(referer_path("http://evil.test/boards", "a.test"), None);
        assert_eq!(referer_path("http://a.test@evil.test/x", "a.test"), None);
        assert_eq!(referer_path("http://a.test", "a.test"), Some("/".into()));
        assert_eq!(referer_path("ftp://a.test/x", "a.test"), None);
        assert_eq!(referer_path("http://a.test/x", ""), None);
    }

    #[test]
    fn login_url_encodes_next() {
        assert_eq!(
            login_url("/boards/free?page=2&q=가"),
            "/login?next=%2Fboards%2Ffree%3Fpage%3D2%26q%3D%EA%B0%80"
        );
    }

    #[test]
    fn verify_password_matches_and_handles_missing() {
        let h = crate::app::services::email_verification::hash_password("secret-pass1").unwrap();
        assert!(verify_password("secret-pass1", Some(&h)));
        assert!(!verify_password("wrong", Some(&h)));
        assert!(!verify_password("secret-pass1", None));
        assert!(!verify_password("secret-pass1", Some("")));
    }
}
