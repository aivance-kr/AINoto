//! 실행 환경(`APP_ENV`)별 규칙 (이슈 #101).
//!
//! `desktop` 은 "운영 수준의 보안 기본값 + 메일만 선택" 이다. 개인 PC·사내망(HTTP)에서만 쓰며
//! 인터넷 공개는 지원하지 않는다. `production` 의 메일 필수 규칙은 그대로다.

pub const DESKTOP: &str = "desktop";

pub fn is_desktop(app_env: &str) -> bool {
    app_env.eq_ignore_ascii_case(DESKTOP)
}

/// 비밀값(조회수 salt, TOTP 암호화 키)이 없으면 부팅을 거부할 환경인지.
pub fn requires_secrets(app_env: &str) -> bool {
    app_env.eq_ignore_ascii_case("production") || is_desktop(app_env)
}

/// 데스크톱은 프록시 없는 HTTP 로 고정한다. 어긋난 값이면 로그인이 안 되거나(Secure 쿠키)
/// 접속자 IP 를 속일 수 있으므로(프록시 신뢰) 부팅을 거부한다.
pub fn check_desktop(
    app_env: &str,
    session_secure: bool,
    trust_proxy: bool,
    force_https: bool,
) -> Result<(), String> {
    if !is_desktop(app_env) {
        return Ok(());
    }
    let wrong: Vec<&str> = [
        ("SESSION_SECURE", session_secure),
        ("TRUST_PROXY", trust_proxy),
        ("FORCE_HTTPS", force_https),
    ]
    .into_iter()
    .filter_map(|(key, on)| on.then_some(key))
    .collect();
    if wrong.is_empty() {
        return Ok(());
    }
    Err(format!(
        "APP_ENV=desktop 에서는 {} 를 false 로 설정해야 합니다. 인터넷에 공개하려면 APP_ENV=production 으로 새로 설치하세요",
        wrong.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_requires_secrets_like_production() {
        for env in ["production", "Production", "desktop", "DESKTOP"] {
            assert!(requires_secrets(env), "{env}");
        }
        for env in ["development", "dev", "local", "test", "staging", ""] {
            assert!(!requires_secrets(env), "{env}");
        }
    }

    #[test]
    fn desktop_is_fixed_to_plain_http_without_proxy() {
        assert!(check_desktop("desktop", false, false, false).is_ok());
        for (flags, key) in [
            ((true, false, false), "SESSION_SECURE"),
            ((false, true, false), "TRUST_PROXY"),
            ((false, false, true), "FORCE_HTTPS"),
        ] {
            let e = check_desktop("desktop", flags.0, flags.1, flags.2).unwrap_err();
            assert!(e.contains(key), "{e}");
        }
        // 다른 환경은 건드리지 않는다
        for env in ["production", "development", "staging"] {
            assert!(check_desktop(env, true, true, true).is_ok(), "{env}");
        }
    }
}
