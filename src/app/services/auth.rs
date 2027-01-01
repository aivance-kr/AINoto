//! 로그인 보조 로직 (PRD M-03, TRD §5.2). 순수 함수 위주라 DB 없이 테스트한다.

use argon2::{
    password_hash::{PasswordHash, PasswordVerifier},
    Argon2,
};
use std::sync::OnceLock;
use tokio::sync::Semaphore;

use crate::framework::core::AppError;

/// 동시에 계산하는 비밀번호 해시 수. Argon2 는 한 번에 약 19MB 를 쓰고 blocking 스레드는 512개까지
/// 늘어나므로, 로그인이 몰려도 메모리가 급증하지 않게 묶는다. 넘친 요청은 차례를 기다린다.
static HASH_SLOTS: Semaphore = Semaphore::const_new(4);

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
/// CPU 작업이므로 요청 처리 중에는 [`verify_password_limited`] 를 쓴다.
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

/// `f` 를 `slots` 자리 하나를 잡고 blocking 스레드에서 실행한다.
async fn run_limited<T, F>(slots: &'static Semaphore, f: F) -> Result<T, AppError>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let permit = slots
        .acquire()
        .await
        .map_err(|e| AppError::msg(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        // 요청이 끊겨도 작업은 계속 돌므로 자리는 작업이 끝날 때 돌려준다
        let _permit = permit;
        f()
    })
    .await
    .map_err(|e| AppError::msg(e.to_string()))
}

/// [`verify_password`] 를 동시 실행 수 제한 아래 blocking 스레드에서 실행한다.
pub async fn verify_password_limited(
    password: String,
    stored: Option<String>,
) -> Result<bool, AppError> {
    run_limited(&HASH_SLOTS, move || {
        verify_password(&password, stored.as_deref())
    })
    .await
}

/// 비밀번호 해시를 동시 실행 수 제한 아래 blocking 스레드에서 만든다.
pub async fn hash_password_limited(password: String) -> Result<String, AppError> {
    run_limited(&HASH_SLOTS, move || {
        crate::app::services::email_verification::hash_password(&password)
    })
    .await?
    .map_err(AppError::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn run_limited_caps_concurrency() {
        static SLOTS: Semaphore = Semaphore::const_new(2);
        static RUNNING: AtomicUsize = AtomicUsize::new(0);
        static PEAK: AtomicUsize = AtomicUsize::new(0);
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                tokio::spawn(run_limited(&SLOTS, || {
                    let now = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
                    PEAK.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    RUNNING.fetch_sub(1, Ordering::SeqCst);
                }))
            })
            .collect();
        for t in tasks {
            assert!(t.await.unwrap().is_ok());
        }
        assert!(PEAK.load(Ordering::SeqCst) <= 2);
        assert_eq!(SLOTS.available_permits(), 2);
    }

    /// 요청이 끊겨도 blocking 작업은 계속 돌므로, 끝날 때까지 자리를 놓지 않아야 한다.
    #[tokio::test]
    async fn cancelled_caller_keeps_slot_until_work_ends() {
        static SLOTS: Semaphore = Semaphore::const_new(1);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let caller = tokio::spawn(run_limited(&SLOTS, move || {
            let _ = started_tx.send(());
            let _ = finish_rx.recv();
        }));
        started_rx.await.unwrap();
        caller.abort();
        assert!(caller.await.is_err());
        assert_eq!(SLOTS.available_permits(), 0);
        finish_tx.send(()).unwrap();
        let freed = tokio::time::timeout(Duration::from_secs(5), SLOTS.acquire()).await;
        assert!(freed.is_ok());
    }

    #[tokio::test]
    async fn limited_hash_and_verify_round_trip() {
        let h = hash_password_limited("secret-pass1".into()).await.unwrap();
        let verify = |p: &str, h: Option<String>| verify_password_limited(p.into(), h);
        assert!(verify("secret-pass1", Some(h.clone())).await.unwrap());
        assert!(!verify("wrong", Some(h)).await.unwrap());
        assert!(!verify("secret-pass1", None).await.unwrap());
    }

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
