//! 운영자 2단계 인증 통합 테스트 (이슈 #124). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::admin_totp as svc;
use crate::framework::db::DbPool;
use totp_lite::{totp_custom, Sha1, DEFAULT_STEP};

const PW: &str = "password123";
const WRONG: &str = "인증 코드가 일치하지 않거나 이미 사용한 코드입니다.";

async fn add_admin(pool: &DbPool, email: &str) -> i64 {
    let id = add_user(pool, email, "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn password_login(c: &mut Client, email: &str) -> crate::app::login_tests::Res {
    c.post("/admin/login", &[("email", email), ("password", PW)])
        .await
}

fn now_code(secret: &str) -> String {
    let s = base32::decode(base32::Alphabet::Rfc4648 { padding: false }, secret).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    totp_custom::<Sha1>(DEFAULT_STEP, 6, &s, now)
}

fn wrong_code(secret: &str) -> String {
    let good = now_code(secret);
    // 현재·±1 스텝과 겹치지 않는 값을 고른다
    (0..1000u32)
        .map(|n| format!("{n:06}"))
        .find(|c| svc::verify_code(secret, c).is_none() && *c != good)
        .unwrap()
}

fn codes_in(body: &str) -> Vec<String> {
    body.split("<code>")
        .skip(1)
        .filter_map(|s| s.split("</code>").next())
        .map(|c| c.replace('-', ""))
        .collect()
}

/// 로그인 → 등록 → 활성화. (시크릿, 복구 코드)를 돌려주고 `c` 는 로그인된 상태로 둔다.
async fn enable_totp(c: &mut Client, pool: &DbPool, email: &str) -> (String, Vec<String>) {
    let id = add_admin(pool, email).await;
    assert_eq!(password_login(c, email).await.location(), Some("/admin"));
    let setup = c.get("/admin/totp/setup").await;
    assert_eq!(setup.status, 200);
    let secret = svc::find(pool, id).await.unwrap().unwrap().secret;
    assert!(setup.body.contains(&secret));
    // 활성화 전에는 로그인에 요구되지 않는다
    assert!(!svc::is_enabled(pool, id).await.unwrap());
    let done = c
        .post("/admin/totp/setup", &[("code", &now_code(&secret))])
        .await;
    assert_eq!(done.status, 200);
    let codes = codes_in(&done.body);
    assert_eq!(codes.len(), 8);
    // 등록에 쓴 코드는 다시 쓸 수 없다. 30초를 기다리는 대신 사용 기록을 지워 테스트를 잇는다
    crate::framework::dialect::query(
        "UPDATE admin_totp SET last_used_step = NULL WHERE user_id = ?",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    (secret, codes)
}

#[tokio::test]
async fn admin_without_totp_logs_in_with_password_only() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "plain@test.dev").await;
        let r = password_login(&mut c, "plain@test.dev").await;
        assert_eq!(r.location(), Some("/admin"));
        assert_eq!(c.get("/admin").await.status, 200);
    })
    .await;
}

#[tokio::test]
async fn setup_stores_encrypted_secret_and_hashed_codes() {
    with_app(|mut c, pool| async move {
        let (secret, codes) = enable_totp(&mut c, &pool, "a@test.dev").await;
        let (ct,): (String,) =
            crate::framework::dialect::query_as("SELECT secret_encrypted FROM admin_totp")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!ct.contains(&secret));
        let hashes: Vec<(String,)> =
            crate::framework::dialect::query_as("SELECT code_hash FROM admin_recovery_codes")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(hashes.len(), 8);
        for c in &codes {
            assert!(hashes.iter().any(|h| h.0 == svc::hash_recovery_code(c)));
            assert!(!hashes.iter().any(|h| &h.0 == c));
        }
    })
    .await;
}

#[tokio::test]
async fn wrong_code_at_setup_does_not_enable() {
    with_app(|mut c, pool| async move {
        let id = add_admin(&pool, "w@test.dev").await;
        password_login(&mut c, "w@test.dev").await;
        c.get("/admin/totp/setup").await;
        let secret = svc::find(&pool, id).await.unwrap().unwrap().secret;
        let r = c
            .post("/admin/totp/setup", &[("code", &wrong_code(&secret))])
            .await;
        assert_eq!(r.location(), Some("/admin/totp/setup"));
        assert!(!svc::is_enabled(&pool, id).await.unwrap());
    })
    .await;
}

#[tokio::test]
async fn enabled_admin_needs_second_step() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "b@test.dev").await;
        let mut c2 = c.fresh();
        let r = password_login(&mut c2, "b@test.dev").await;
        assert_eq!(r.location(), Some("/admin/login/totp"));
        // 대기 세션만으로는 /admin 에 못 들어간다
        assert_eq!(c2.get("/admin").await.location(), Some("/admin/login"));
        assert_eq!(c2.get("/admin/login/totp").await.status, 200);
        let bad = c2
            .post("/admin/login/totp", &[("code", &wrong_code(&secret))])
            .await;
        assert!(bad.body.contains(WRONG));
        assert_eq!(c2.get("/admin").await.location(), Some("/admin/login"));
        let ok = c2
            .post("/admin/login/totp", &[("code", &now_code(&secret))])
            .await;
        assert_eq!(ok.location(), Some("/admin"));
        assert_eq!(c2.get("/admin").await.status, 200);
    })
    .await;
}

#[tokio::test]
async fn totp_step_without_pending_session_redirects() {
    with_app(|mut c, _| async move {
        assert_eq!(
            c.get("/admin/login/totp").await.location(),
            Some("/admin/login")
        );
        let r = c.post("/admin/login/totp", &[("code", "123456")]).await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn five_wrong_codes_lock_even_the_right_code() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "l@test.dev").await;
        let mut c2 = c.fresh();
        password_login(&mut c2, "l@test.dev").await;
        let bad = wrong_code(&secret);
        for _ in 0..5 {
            let r = c2.post("/admin/login/totp", &[("code", &bad)]).await;
            assert!(r.body.contains(WRONG));
        }
        let r = c2
            .post("/admin/login/totp", &[("code", &now_code(&secret))])
            .await;
        assert!(r.body.contains("너무 많습니다"), "{}", r.body);
        assert!(r.location().is_none());
        assert_eq!(c2.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn recovery_code_works_once() {
    with_app(|mut c, pool| async move {
        let (_, codes) = enable_totp(&mut c, &pool, "r@test.dev").await;
        let mut c2 = c.fresh();
        password_login(&mut c2, "r@test.dev").await;
        let ok = c2.post("/admin/login/totp", &[("code", &codes[0])]).await;
        assert_eq!(ok.location(), Some("/admin"));
        let id: i64 = crate::framework::dialect::query_scalar(
            "SELECT id FROM users WHERE email = 'r@test.dev'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(svc::remaining_recovery(&pool, id).await.unwrap(), 7);

        let mut c3 = c.fresh();
        password_login(&mut c3, "r@test.dev").await;
        let again = c3.post("/admin/login/totp", &[("code", &codes[0])]).await;
        assert!(again.body.contains(WRONG));
        assert_eq!(c3.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn regenerate_codes_replaces_old_ones() {
    with_app(|mut c, pool| async move {
        let (secret, old) = enable_totp(&mut c, &pool, "g@test.dev").await;
        let bad = c
            .post(
                "/admin/totp/recovery-codes",
                &[("code", &wrong_code(&secret))],
            )
            .await;
        assert_eq!(bad.location(), Some("/admin/totp/setup"));
        let r = c
            .post(
                "/admin/totp/recovery-codes",
                &[("code", &now_code(&secret))],
            )
            .await;
        let fresh = codes_in(&r.body);
        assert_eq!(fresh.len(), 8);
        assert!(fresh.iter().all(|n| !old.contains(n)));
        let n: i64 =
            crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM admin_recovery_codes")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 8);
    })
    .await;
}

#[tokio::test]
async fn disable_restores_password_only_login() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "d@test.dev").await;
        let bad = c
            .post("/admin/totp/disable", &[("code", &wrong_code(&secret))])
            .await;
        assert_eq!(bad.location(), Some("/admin/totp/setup"));
        c.post("/admin/totp/disable", &[("code", &now_code(&secret))])
            .await;
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM admin_totp")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let mut c2 = c.fresh();
        assert_eq!(
            password_login(&mut c2, "d@test.dev").await.location(),
            Some("/admin")
        );
    })
    .await;
}

#[tokio::test]
async fn management_routes_require_admin_login() {
    with_app(|mut c, _| async move {
        assert_eq!(
            c.get("/admin/totp/setup").await.location(),
            Some("/admin/login")
        );
        let r = c.post("/admin/totp/disable", &[("code", "123456")]).await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

// ---- 사용자 로그인(`/login`) 쪽 2단계 인증 ----

async fn user_login(c: &mut Client, email: &str) -> crate::app::login_tests::Res {
    c.post(
        "/login",
        &[("email", email), ("password", PW), ("next", "/me")],
    )
    .await
}

#[tokio::test]
async fn user_login_of_totp_admin_requires_second_factor() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "u2f@test.dev").await;
        let mut f = c.fresh();
        assert_eq!(
            user_login(&mut f, "u2f@test.dev").await.location(),
            Some("/login/totp")
        );
        // 비밀번호만으로는 로그인 상태가 아니다
        assert_eq!(f.get("/me").await.location(), Some("/login?next=%2Fme"));
        assert_eq!(f.get("/login/totp").await.status, 200);

        let bad = f
            .post("/login/totp", &[("code", &wrong_code(&secret))])
            .await;
        assert!(bad.body.contains(WRONG));
        assert_eq!(f.get("/me").await.location(), Some("/login?next=%2Fme"));

        let ok = f.post("/login/totp", &[("code", &now_code(&secret))]).await;
        assert_eq!(ok.location(), Some("/me"));
        assert_eq!(f.get("/me").await.status, 200);
        // 사용자 로그인은 /admin 권한을 주지 않는다
        assert_eq!(f.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn pending_user_login_and_pending_admin_login_do_not_mix() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "mix@test.dev").await;
        let mut u = c.fresh();
        user_login(&mut u, "mix@test.dev").await;
        let r = u
            .post("/admin/login/totp", &[("code", &now_code(&secret))])
            .await;
        assert_eq!(r.location(), Some("/admin/login"));

        let mut a = c.fresh();
        password_login(&mut a, "mix@test.dev").await;
        let r = a.post("/login/totp", &[("code", &now_code(&secret))]).await;
        assert_eq!(r.location(), Some("/login"));
    })
    .await;
}

#[tokio::test]
async fn login_totp_without_pending_redirects_to_login() {
    with_app(|mut c, _pool| async move {
        assert_eq!(c.get("/login/totp").await.location(), Some("/login"));
    })
    .await;
}

#[tokio::test]
async fn password_change_revokes_admin_and_pending_sessions() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "rev@test.dev").await;
        let mut pending = c.fresh();
        password_login(&mut pending, "rev@test.dev").await;
        assert_eq!(c.get("/admin").await.status, 200);

        crate::framework::dialect::query("UPDATE users SET password_hash = ? WHERE email = ?")
            .bind(
                crate::app::services::email_verification::hash_password("new-password-1").unwrap(),
            )
            .bind("rev@test.dev")
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
        // 이전 비밀번호로 1단계를 통과한 대기 세션도 무효다
        let r = pending
            .post("/admin/login/totp", &[("code", &now_code(&secret))])
            .await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn password_change_keeps_own_admin_session() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "own@test.dev").await;
        password_login(&mut c, "own@test.dev").await;
        user_login(&mut c, "own@test.dev").await;
        let mut other = c.fresh();
        password_login(&mut other, "own@test.dev").await;
        let r = c
            .post(
                "/me/password",
                &[
                    ("current_password", PW),
                    ("password", "new-password-1"),
                    ("password_confirm", "new-password-1"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/me"));
        assert_eq!(c.get("/me").await.status, 200);
        assert_eq!(c.get("/admin").await.status, 200);
        assert_eq!(other.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn totp_code_cannot_be_reused() {
    with_app(|mut c, pool| async move {
        let (secret, _) = enable_totp(&mut c, &pool, "replay@test.dev").await;
        let code = now_code(&secret);
        let mut first = c.fresh();
        password_login(&mut first, "replay@test.dev").await;
        let r = first.post("/admin/login/totp", &[("code", &code)]).await;
        assert_eq!(r.location(), Some("/admin"));

        // 같은 코드는 /admin 과 사용자 로그인 어느 쪽에서도 다시 쓸 수 없다
        let mut admin = c.fresh();
        password_login(&mut admin, "replay@test.dev").await;
        let r = admin.post("/admin/login/totp", &[("code", &code)]).await;
        assert!(r.body.contains(WRONG), "{}", r.body);
        let mut user = c.fresh();
        user_login(&mut user, "replay@test.dev").await;
        let r = user.post("/login/totp", &[("code", &code)]).await;
        assert!(r.body.contains(WRONG), "{}", r.body);
    })
    .await;
}

#[tokio::test]
async fn setup_code_cannot_be_reused_for_login() {
    with_app(|mut c, pool| async move {
        let id = add_admin(&pool, "setup-replay@test.dev").await;
        password_login(&mut c, "setup-replay@test.dev").await;
        c.get("/admin/totp/setup").await;
        let secret = svc::find(&pool, id).await.unwrap().unwrap().secret;
        let code = now_code(&secret);
        assert_eq!(
            c.post("/admin/totp/setup", &[("code", &code)]).await.status,
            200
        );
        let mut other = c.fresh();
        password_login(&mut other, "setup-replay@test.dev").await;
        let r = other.post("/admin/login/totp", &[("code", &code)]).await;
        assert!(r.body.contains(WRONG), "{}", r.body);
    })
    .await;
}
