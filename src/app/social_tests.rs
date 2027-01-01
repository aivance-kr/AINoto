//! 소셜 로그인 테스트 (이슈 #145). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::controllers::social_auth::CLOCK_OFFSET;
use crate::app::login_tests::{add_user, with_app, with_app_exclusive, Client};
use crate::app::services::account;
use crate::app::services::email_verification as ev;
use crate::app::services::social_auth::{
    link_account, linked_providers, resolve_login, unlink_account, LinkResult, LoginOutcome,
    UnlinkResult,
};
use crate::app::services::social_config::Provider;
use crate::app::services::social_flow::{set_fake_profile, FetchError};
use crate::app::services::social_profile::{ProfileError, SocialProfile};
use crate::app::webhook_tests::{add_hook, jobs};
use crate::framework::db::DbPool;
use axum::http::StatusCode;
use std::sync::atomic::Ordering;

/// 탈퇴하면 소셜 연동 행이 함께 지워진다
#[tokio::test]
async fn withdraw_removes_social_accounts() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@x.com", "active").await;
        crate::framework::dialect::query(
            "INSERT INTO social_accounts (user_id, provider, provider_user_id) VALUES (?, 'google', 'g-1')",
        )
        .bind(uid)
        .execute(&pool)
        .await
        .unwrap();

        assert!(account::withdraw_user(&pool, uid).await.unwrap());

        let n: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
        )
        .bind(uid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}

fn profile(id: &str, email: &str) -> SocialProfile {
    SocialProfile {
        provider_user_id: id.to_string(),
        email: email.to_string(),
        nickname: "소셜회원".to_string(),
    }
}

async fn user_row(pool: &DbPool, id: i64) -> (String, String, bool) {
    let (status, hash, verified): (String, String, Option<chrono::DateTime<chrono::Utc>>) =
        crate::framework::dialect::query_as(
            "SELECT status, password_hash, email_verified_at FROM users WHERE id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    (status, hash, verified.is_some())
}

async fn count(pool: &DbPool, sql: &str, id: i64) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn link_row(pool: &DbPool, uid: i64, provider: &str, pid: &str) {
    crate::framework::dialect::query(
        "INSERT INTO social_accounts (user_id, provider, provider_user_id) VALUES (?, ?, ?)",
    )
    .bind(uid)
    .bind(provider)
    .bind(pid)
    .execute(pool)
    .await
    .unwrap();
}

fn logged_in(o: LoginOutcome) -> i64 {
    match o {
        LoginOutcome::LoggedIn { user_id, .. } => user_id,
        LoginOutcome::Rejected => panic!("로그인 거부됨"),
    }
}

/// 신규 가입은 active + 이메일 인증 + 빈 비밀번호 + 연동 행
#[tokio::test]
async fn new_user_is_active_and_verified() {
    with_app(|_c, pool| async move {
        let o = resolve_login(&pool, Provider::Google, &profile("g-1", "new@x.com"))
            .await
            .unwrap();
        let uid = logged_in(o);
        assert_eq!(
            user_row(&pool, uid).await,
            ("active".into(), String::new(), true)
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 연동 기준은 제공자 사용자 ID — 프로필 이메일이 바뀌어도 같은 사용자로 로그인
#[tokio::test]
async fn existing_link_logs_in_even_if_email_changed() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@x.com", "active").await;
        link_row(&pool, uid, "kakao", "k-1").await;
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-1", "changed@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
    })
    .await;
}

/// 같은 이메일(대소문자 무관)의 active 회원은 자동 연동 후 로그인, 비밀번호는 유지
#[tokio::test]
async fn same_email_active_member_gets_linked() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "Mixed@X.com", "active").await;
        let o = resolve_login(&pool, Provider::Naver, &profile("n-1", "mixed@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["naver"]);
        assert!(!user_row(&pool, uid).await.1.is_empty(), "비밀번호 유지");
    })
    .await;
}

/// 이메일 소유가 확인되지 않은 활성 계정(운영자 승인만 받음)에는 자동 연동하지 않는다.
/// 남의 이메일로 먼저 가입해 둔 계정에 실제 주인이 연결되는 것을 막는다.
#[tokio::test]
async fn same_email_unverified_active_member_is_not_linked() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "victim@x.com", "active").await;
        crate::framework::dialect::query("UPDATE users SET email_verified_at = NULL WHERE id = ?")
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-v", "victim@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
    })
    .await;
}

/// pending 선점 계정은 연동과 함께 활성화되고 비밀번호·인증 토큰이 무효화된다
#[tokio::test]
async fn pending_account_is_activated_and_password_cleared() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "p@x.com", "pending").await;
        ev::issue_verify_token(&pool, uid).await.unwrap();
        let other = add_user(&pool, "other@x.com", "pending").await;
        ev::issue_verify_token(&pool, other).await.unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-2", "p@x.com"))
            .await
            .unwrap();
        assert_eq!(logged_in(o), uid);
        assert_eq!(
            user_row(&pool, uid).await,
            ("active".into(), String::new(), true)
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM email_tokens WHERE user_id = ?",
                uid
            )
            .await,
            0
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
        // 선점자가 정한 닉네임은 제공자 닉네임으로 바뀐다
        let nick: String =
            crate::framework::dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
                .bind(uid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(nick, "소셜회원");
        // 다른 사용자의 토큰은 남는다
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM email_tokens WHERE user_id = ?",
                other
            )
            .await,
            1
        );
    })
    .await;
}

/// 운영자 계정은 같은 이메일이어도 연동·로그인하지 않는다
#[tokio::test]
async fn admin_account_rejected_and_not_linked() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "admin@x.com", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-3", "admin@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
        // 운영자 계정의 추가 연동도 거부
        let r = link_account(&pool, uid, Provider::Google, &profile("g-3", "admin@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::Rejected);
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
    })
    .await;
}

/// 탈퇴 계정은 이메일이 익명화되어 같은 이메일로 새 계정이 생긴다
#[tokio::test]
async fn withdrawn_user_email_does_not_collide() {
    with_app(|_c, pool| async move {
        let old = add_user(&pool, "w@x.com", "active").await;
        assert!(account::withdraw_user(&pool, old).await.unwrap());
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-9", "w@x.com"))
            .await
            .unwrap();
        let uid = logged_in(o);
        assert_ne!(uid, old);
        assert_eq!(user_row(&pool, uid).await.0, "active");
    })
    .await;
}

/// 같은 신규 프로필의 동시 요청 2건 → 사용자 1명, 둘 다 같은 사용자로 로그인
#[tokio::test]
async fn concurrent_new_signup_creates_one_user() {
    with_app(|_c, pool| async move {
        let p = profile("g-race", "race@x.com");
        let (a, b) = tokio::join!(
            resolve_login(&pool, Provider::Google, &p),
            resolve_login(&pool, Provider::Google, &p)
        );
        let (a, b) = (logged_in(a.unwrap()), logged_in(b.unwrap()));
        assert_eq!(a, b);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id >= ?", 0).await,
            1
        );
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                a
            )
            .await,
            1
        );
    })
    .await;
}

/// 다른 회원이 이미 연동한 제공자 계정은 추가 연동 불가, 같은 제공자 두 번째 연동도 불가
#[tokio::test]
async fn link_conflict_when_other_user_has_it() {
    with_app(|_c, pool| async move {
        let other = add_user(&pool, "o@x.com", "active").await;
        let me = add_user(&pool, "me@x.com", "active").await;
        link_row(&pool, other, "google", "g-o").await;

        let r = link_account(&pool, me, Provider::Google, &profile("g-o", "any@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::AlreadyLinkedToOther);

        // 프로필 이메일이 달라도 연동된다
        let r = link_account(&pool, me, Provider::Google, &profile("g-me", "diff@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::Linked);

        let r = link_account(&pool, me, Provider::Google, &profile("g-me2", "me@x.com"))
            .await
            .unwrap();
        assert_eq!(r, LinkResult::AlreadyHaveProvider);
        assert_eq!(linked_providers(&pool, me).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 비밀번호 없는 계정의 마지막 연동은 해제할 수 없다
#[tokio::test]
async fn unlink_last_method_blocked() {
    with_app(|_c, pool| async move {
        let uid = logged_in(
            resolve_login(&pool, Provider::Google, &profile("g-l", "l@x.com"))
                .await
                .unwrap(),
        );
        assert_eq!(
            unlink_account(&pool, uid, Provider::Google).await.unwrap(),
            UnlinkResult::LastLoginMethod
        );
        assert_eq!(
            unlink_account(&pool, uid, Provider::Naver).await.unwrap(),
            UnlinkResult::NotLinked
        );
        // 연동이 둘이면 하나는 해제 가능
        link_row(&pool, uid, "naver", "n-l").await;
        assert_eq!(
            unlink_account(&pool, uid, Provider::Google).await.unwrap(),
            UnlinkResult::Unlinked
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["naver"]);
    })
    .await;
}

/// 비밀번호가 있으면 마지막 연동도 해제할 수 있다
#[tokio::test]
async fn unlink_allowed_when_password_set() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "pw@x.com", "active").await;
        link_row(&pool, uid, "kakao", "k-pw").await;
        assert_eq!(
            unlink_account(&pool, uid, Provider::Kakao).await.unwrap(),
            UnlinkResult::Unlinked
        );
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
    })
    .await;
}

/// 악센트·유사 문자 이메일은 DB 콜레이션상 같아도 기존 회원에 연동하지 않는다(계정 탈취 방지)
#[tokio::test]
async fn accented_email_variant_is_not_linked() {
    with_app(|_c, pool| async move {
        let victim = add_user(&pool, "victim@example.com", "active").await;
        for (i, email) in ["víctim@example.com", "vıctim@example.com"]
            .iter()
            .enumerate()
        {
            let o = resolve_login(
                &pool,
                Provider::Google,
                &profile(&format!("g-acc-{i}"), email),
            )
            .await
            .unwrap();
            if let LoginOutcome::LoggedIn { user_id, .. } = o {
                // 콜레이션이 구분하는 DB(PostgreSQL 등)에서는 별개의 신규 회원이 된다
                assert_ne!(user_id, victim, "피해자 계정으로 로그인되면 안 된다");
            }
        }
        assert!(linked_providers(&pool, victim).await.unwrap().is_empty());
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                victim
            )
            .await,
            0
        );
    })
    .await;
}

/// 연동돼 있어도 운영자이거나 active 가 아니면 로그인하지 않는다
#[tokio::test]
async fn existing_link_to_admin_or_inactive_rejected() {
    with_app(|_c, pool| async move {
        let admin = add_user(&pool, "ad@x.com", "active").await;
        link_row(&pool, admin, "google", "g-ad").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        let o = resolve_login(&pool, Provider::Google, &profile("g-ad", "ad@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));

        let pending = add_user(&pool, "pe@x.com", "pending").await;
        link_row(&pool, pending, "kakao", "k-pe").await;
        let o = resolve_login(&pool, Provider::Kakao, &profile("k-pe", "pe@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
    })
    .await;
}

/// 같은 이메일 회원이 같은 제공자의 다른 계정을 이미 연동했으면 덮어쓰지 않고 거부한다
#[tokio::test]
async fn same_email_member_with_other_account_of_provider_rejected() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "dup@x.com", "active").await;
        link_row(&pool, uid, "naver", "n-old").await;
        let o = resolve_login(&pool, Provider::Naver, &profile("n-new", "dup@x.com"))
            .await
            .unwrap();
        assert!(matches!(o, LoginOutcome::Rejected));
        let n: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM social_accounts WHERE provider_user_id = 'n-new'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE id <> ?", uid).await,
            0
        );
    })
    .await;
}

// ───────────────────────── 컨트롤러 · 라우트 (Task 6) ─────────────────────────

const SOCIAL_FAIL: &str = "소셜 로그인에 실패했습니다. 다시 시도해 주세요.";
const NO_EMAIL_MSG: &str = "이메일 제공에 동의해야 소셜 로그인을 쓸 수 있습니다.";
const UNVERIFIED_MSG: &str = "제공자에서 이메일 인증이 확인되지 않아 소셜 가입을 할 수 없습니다";

/// 테스트가 바꾸는 제공자 환경변수(Kakao 는 `social_config` 단위 테스트가 잠금 없이 쓰므로 건드리지 않는다).
const SOCIAL_ENV_KEYS: [&str; 4] = [
    "SOCIAL_GOOGLE_CLIENT_ID",
    "SOCIAL_GOOGLE_CLIENT_SECRET",
    "SOCIAL_NAVER_CLIENT_ID",
    "SOCIAL_NAVER_CLIENT_SECRET",
];

/// Google 만 설정하고 가짜 프로필을 비운다. drop 시 환경변수(이전 값)·가짜 프로필·시계를 되돌린다.
/// 프로세스 전역 상태를 바꾸므로 `with_app_exclusive` 안에서만 쓴다.
struct SocialEnv {
    saved: Vec<(&'static str, Option<String>)>,
}

impl SocialEnv {
    fn google() -> SocialEnv {
        let saved = SOCIAL_ENV_KEYS
            .iter()
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        std::env::set_var("SOCIAL_GOOGLE_CLIENT_ID", "gid");
        std::env::set_var("SOCIAL_GOOGLE_CLIENT_SECRET", "gsecret");
        std::env::remove_var("SOCIAL_NAVER_CLIENT_ID");
        std::env::remove_var("SOCIAL_NAVER_CLIENT_SECRET");
        set_fake_profile(None);
        CLOCK_OFFSET.store(0, Ordering::SeqCst);
        SocialEnv { saved }
    }

    fn profile(&self, id: &str, email: &str) {
        set_fake_profile(Some(Ok(profile(id, email))));
    }

    fn fail(&self, e: FetchError) {
        set_fake_profile(Some(Err(e)));
    }
}

impl Drop for SocialEnv {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        set_fake_profile(None);
        CLOCK_OFFSET.store(0, Ordering::SeqCst);
    }
}

/// 시작 요청을 보내 제공자로 가는 `Location` 의 `state` 를 돌려준다.
async fn begin(c: &mut Client, query: &str) -> String {
    let r = c.get(&format!("/auth/google{query}")).await;
    let loc = r.location().expect("제공자로 리다이렉트").to_string();
    assert!(loc.starts_with("https://accounts.google.com/"), "{loc}");
    loc.split(['?', '&'])
        .find_map(|kv| kv.strip_prefix("state="))
        .expect("state 없음")
        .to_string()
}

async fn finish(c: &mut Client, state: &str) -> crate::app::login_tests::Res {
    c.get(&format!(
        "/auth/google/callback?code=test-code-123&state={state}"
    ))
    .await
}

async fn is_logged_in(c: &mut Client) -> bool {
    c.get("/my/page").await.location() == Some("/")
}

async fn user_id_by_email(pool: &DbPool, email: &str) -> Option<i64> {
    crate::framework::dialect::query_scalar("SELECT id FROM users WHERE email = ?")
        .bind(email)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// 미설정·미지원 제공자는 시작·콜백 모두 404
#[tokio::test]
async fn unconfigured_provider_start_and_callback_are_404() {
    with_app_exclusive(|mut c, _pool| async move {
        let _env = SocialEnv::google();
        assert_eq!(c.get("/auth/naver").await.status, StatusCode::NOT_FOUND);
        assert_eq!(
            c.get("/auth/naver/callback?code=a&state=b").await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(c.get("/auth/github").await.status, StatusCode::NOT_FOUND);
        assert_eq!(
            c.get("/auth/github/callback").await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}

/// 시작은 PKCE·state 를 붙여 제공자로 보내고 흐름을 세션에 남긴다
#[tokio::test]
async fn start_redirects_to_provider_and_stores_flow() {
    with_app_exclusive(|mut c, _pool| async move {
        let _env = SocialEnv::google();
        let r = c.get("/auth/google?next=/board").await;
        assert!(r.status.is_redirection(), "{}", r.status);
        let loc = r.location().unwrap();
        assert!(loc.contains("state="));
        assert!(loc.contains("code_challenge_method=S256"));
        assert!(!loc.contains("gsecret"));
        assert!(c.sid().is_some(), "흐름이 세션에 저장되어야 함");
    })
    .await;
}

/// 위조된 state 와 시작 없는 콜백은 거부하고 로그인·가입하지 않는다
#[tokio::test]
async fn callback_with_forged_state_is_rejected_without_session() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        // 시작 없이 콜백
        let r = finish(&mut c, "forged").await;
        assert_eq!(r.location(), Some("/login"));
        // 시작 후 다른 state
        begin(&mut c, "").await;
        let r = finish(&mut c, "forged").await;
        assert_eq!(r.location(), Some("/login"));
        assert!(c.get("/login").await.body.contains(SOCIAL_FAIL));
        assert!(!is_logged_in(&mut c).await);
        assert_eq!(user_id_by_email(&pool, "new@x.com").await, None);
    })
    .await;
}

/// state 는 1회용: 한 번 쓰이거나 틀린 값으로 소비되면 다시 쓸 수 없다
#[tokio::test]
async fn callback_state_is_single_use() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        // 틀린 state 로 소비된 흐름은 올바른 state 로도 못 쓴다
        let state = begin(&mut c, "").await;
        finish(&mut c, "wrong").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
        assert!(!is_logged_in(&mut c).await);
        // 성공한 콜백을 같은 세션에서 다시 보내도 거부(흐름이 이미 소비됨)
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
        assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
    })
    .await;
}

/// 만료(10분) 후 콜백은 거부
#[tokio::test]
async fn callback_after_expiry_is_rejected() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        let state = begin(&mut c, "").await;
        CLOCK_OFFSET.store(601, Ordering::SeqCst);
        assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
        assert!(!is_logged_in(&mut c).await);
    })
    .await;
}

/// 신규 가입: 세션 ID 를 새로 발급하고 로그인시키며 연동 행을 만든다
#[tokio::test]
async fn callback_success_creates_session_and_regenerates() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        let state = begin(&mut c, "?next=/my/page").await;
        let before = c.sid().unwrap();
        let r = finish(&mut c, &state).await;
        assert_eq!(r.location(), Some("/my/page"));
        assert_ne!(c.sid().unwrap(), before, "세션 고정 방지");
        assert!(is_logged_in(&mut c).await);
        let uid = user_id_by_email(&pool, "new@x.com").await.unwrap();
        assert_eq!(user_row(&pool, uid).await.0, "active");
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                uid
            )
            .await,
            1
        );
    })
    .await;
}

/// 소셜 로그인으로 새 회원이 생길 때만 `user.registered` 를 한 번 보낸다(이슈 #127)
#[tokio::test]
async fn callback_new_member_queues_user_registered_once() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        add_hook(&pool, "user.registered,user.verified", true).await;
        env.profile("g-1", "New@X.com");
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
        let uid = user_id_by_email(&pool, "new@x.com").await.unwrap();

        // 다시 로그인하면 보내지 않는다
        let mut again = c.fresh();
        let state = begin(&mut again, "").await;
        assert_eq!(finish(&mut again, &state).await.location(), Some("/"));
        assert!(is_logged_in(&mut again).await);

        // 메일 인증을 거치지 않으므로 `user.verified` 도 보내지 않는다
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1, "가입 알림 정확히 1건");
        assert_eq!(j[0]["event"], "user.registered");
        assert_eq!(
            j[0]["payload"]["data"],
            serde_json::json!({ "id": uid, "email": "new@x.com", "nickname": "소셜회원" })
        );
    })
    .await;
}

/// 기존 회원(active·pending)에 연동하며 로그인할 때는 가입 이벤트를 보내지 않는다(이슈 #127)
#[tokio::test]
async fn callback_linking_existing_member_queues_no_user_event() {
    with_app_exclusive(|c, pool| async move {
        let env = SocialEnv::google();
        add_user(&pool, "a@x.com", "active").await;
        add_user(&pool, "p@x.com", "pending").await;
        add_hook(&pool, "user.registered,user.verified", true).await;
        for (id, email) in [("g-a", "a@x.com"), ("g-p", "p@x.com")] {
            env.profile(id, email);
            let mut c = c.fresh();
            let state = begin(&mut c, "").await;
            assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
            assert!(is_logged_in(&mut c).await, "{email}");
        }
        assert!(jobs(&pool).await.is_empty());
    })
    .await;
}

/// 같은 이메일의 active 회원은 연동 후 그 계정으로 로그인
#[tokio::test]
async fn callback_links_existing_member_by_email() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let uid = add_user(&pool, "a@x.com", "active").await;
        env.profile("g-9", "a@x.com");
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
        assert!(is_logged_in(&mut c).await);
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                uid
            )
            .await,
            1
        );
    })
    .await;
}

/// pending 계정은 연동과 함께 active 로 바뀌고 로그인
#[tokio::test]
async fn callback_activates_pending_account() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let uid = add_user(&pool, "p@x.com", "pending").await;
        env.profile("g-2", "p@x.com");
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
        assert!(is_logged_in(&mut c).await);
        let (status, hash, _) = user_row(&pool, uid).await;
        assert_eq!(status, "active");
        assert_eq!(hash, "");
    })
    .await;
}

/// 운영자 이메일은 공통 실패 문구로 거부
#[tokio::test]
async fn callback_for_admin_email_is_rejected() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let uid = add_user(&pool, "admin@x.com", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
        env.profile("g-3", "admin@x.com");
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
        assert!(c.get("/login").await.body.contains(SOCIAL_FAIL));
        assert!(!is_logged_in(&mut c).await);
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                uid
            )
            .await,
            0
        );
    })
    .await;
}

/// 검증 안 된 이메일·이메일 미제공은 각자의 안내 문구
#[tokio::test]
async fn callback_unverified_email_shows_specific_message() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.fail(FetchError::Profile(ProfileError::EmailUnverified));
        let state = begin(&mut c, "").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
        let body = c.get("/login").await.body;
        assert!(body.contains(UNVERIFIED_MSG), "{body}");
        assert!(!body.contains(SOCIAL_FAIL));

        env.fail(FetchError::Profile(ProfileError::NoEmail));
        let state = begin(&mut c, "").await;
        finish(&mut c, &state).await;
        assert!(c.get("/login").await.body.contains(NO_EMAIL_MSG));

        env.fail(FetchError::Network);
        let state = begin(&mut c, "").await;
        finish(&mut c, &state).await;
        assert!(c.get("/login").await.body.contains(SOCIAL_FAIL));
    })
    .await;
}

/// 제공자 동의 취소(`error`) 는 공통 문구, 흐름도 소비된다
#[tokio::test]
async fn callback_provider_error_param_shows_generic_message() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        let state = begin(&mut c, "").await;
        let r = c
            .get(&format!(
                "/auth/google/callback?error=access_denied&state={state}"
            ))
            .await;
        assert_eq!(r.location(), Some("/login"));
        assert!(c.get("/login").await.body.contains(SOCIAL_FAIL));
        // code 가 없어도 실패
        let state = begin(&mut c, "").await;
        let r = c.get(&format!("/auth/google/callback?state={state}")).await;
        assert_eq!(r.location(), Some("/login"));
        assert!(!is_logged_in(&mut c).await);
    })
    .await;
}

/// `next` 는 내부 경로만 허용(외부 주소는 `/`)
#[tokio::test]
async fn callback_next_is_validated() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        let state = begin(&mut c, "?next=//evil.com").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/"));
    })
    .await;
}

/// 실패 안내·화면에 code·state 값이 남지 않는다
#[tokio::test]
async fn no_token_or_code_in_flash_or_logs() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        env.fail(FetchError::Network);
        let state = begin(&mut c, "").await;
        let r = c
            .get(&format!(
                "/auth/google/callback?code=SECRETCODE987&state={state}"
            ))
            .await;
        assert!(!r.body.contains("SECRETCODE987"));
        let body = c.get("/login").await.body;
        assert!(body.contains(SOCIAL_FAIL));
        assert!(!body.contains("SECRETCODE987"));
        assert!(!body.contains(&state));
    })
    .await;
}

/// 시작·콜백은 IP 당 한도를 넘으면 막는다
#[tokio::test]
async fn start_is_rate_limited_per_ip() {
    with_app_exclusive(|mut c, _pool| async move {
        let _env = SocialEnv::google();
        for _ in 0..30 {
            assert!(c.get("/auth/google").await.status.is_redirection());
        }
        let r = c.get("/auth/google").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("요청이 너무 많습니다"));
    })
    .await;
}

/// 이미 로그인한 회원의 일반 시작은 제공자로 보내지 않고 `next` 로 이동
#[tokio::test]
async fn start_when_logged_in_goes_to_next() {
    with_app_exclusive(|mut c, pool| async move {
        let _env = SocialEnv::google();
        add_user(&pool, "a@x.com", "active").await;
        c.post(
            "/login",
            &[("email", "a@x.com"), ("password", "password123")],
        )
        .await;
        assert_eq!(
            c.get("/auth/google?next=/board").await.location(),
            Some("/board")
        );
    })
    .await;
}

/// 연동 모드: 비로그인은 로그인으로, 로그인 회원은 다른 이메일의 제공자 계정도 연동
#[tokio::test]
async fn link_mode_requires_login_and_links_account() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let r = c.get("/auth/google?mode=link").await;
        assert!(r.location().unwrap().starts_with("/login"), "{:?}", r.location());

        let uid = add_user(&pool, "a@x.com", "active").await;
        c.post("/login", &[("email", "a@x.com"), ("password", "password123")])
            .await;
        env.profile("g-7", "other@gmail.com");
        let state = begin(&mut c, "?mode=link").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/me/social"));
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
        assert_eq!(user_id_by_email(&pool, "other@gmail.com").await, None);

        // 같은 제공자 계정을 다른 회원이 연동하려 하면 거부
        let mut d = c.fresh();
        add_user(&pool, "b@x.com", "active").await;
        d.post("/login", &[("email", "b@x.com"), ("password", "password123")])
            .await;
        let state = begin(&mut d, "?mode=link").await;
        assert_eq!(finish(&mut d, &state).await.location(), Some("/me/social"));
        assert!(d
            .get("/")
            .await
            .body
            .contains("이미 다른 회원에게 연동된 Google 계정입니다."));
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM social_accounts WHERE provider_user_id = 'g-7' AND user_id = ?", uid).await,
            1
        );
    })
    .await;
}

/// 운영자는 연동 모드를 시작할 수 없다: `/` 로 공통 실패, 흐름도 저장하지 않는다
#[tokio::test]
async fn link_mode_rejects_admin() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let uid = add_user(&pool, "admin@x.com", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(uid)
            .execute(&pool)
            .await
            .unwrap();
        c.post(
            "/login",
            &[("email", "admin@x.com"), ("password", "password123")],
        )
        .await;
        let r = c.get("/auth/google?mode=link").await;
        assert_eq!(r.location(), Some("/"));
        assert!(c.get("/").await.body.contains(SOCIAL_FAIL));

        // 저장된 흐름이 없으므로 어떤 state 로도 콜백이 통과하지 않는다
        env.profile("g-5", "admin-other@gmail.com");
        assert_eq!(finish(&mut c, "any").await.location(), Some("/login"));
        assert!(c.get("/").await.body.contains(SOCIAL_FAIL));
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                uid
            )
            .await,
            0
        );
    })
    .await;
}

/// 연동 흐름은 시작한 회원에게 묶인다: 같은 브라우저에서 다른 회원으로 바뀌면 거부
#[tokio::test]
async fn link_flow_is_bound_to_initiating_member() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let a = add_user(&pool, "a@x.com", "active").await;
        let b = add_user(&pool, "b@x.com", "active").await;
        c.post(
            "/login",
            &[("email", "a@x.com"), ("password", "password123")],
        )
        .await;
        let state = begin(&mut c, "?mode=link").await;
        // 흐름이 남은 세션에서 B 로 로그인
        c.post(
            "/login",
            &[("email", "b@x.com"), ("password", "password123")],
        )
        .await;
        env.profile("g-8", "attacker@gmail.com");
        assert_eq!(finish(&mut c, &state).await.location(), Some("/me/social"));
        assert!(c.get("/").await.body.contains(SOCIAL_FAIL));
        for uid in [a, b] {
            assert_eq!(
                count(
                    &pool,
                    "SELECT COUNT(*) FROM social_accounts WHERE user_id = ?",
                    uid
                )
                .await,
                0
            );
        }
    })
    .await;
}

/// 제공자가 하나도 설정되지 않으면 로그인 화면에 소셜 링크가 없다
#[tokio::test]
async fn buttons_hidden_when_no_provider_configured() {
    with_app_exclusive(|mut c, _pool| async move {
        let env = SocialEnv::google();
        std::env::remove_var("SOCIAL_GOOGLE_CLIENT_ID");
        std::env::remove_var("SOCIAL_GOOGLE_CLIENT_SECRET");
        let body = c.get("/login").await.body;
        assert!(!body.contains("/auth/"), "{body}");
        drop(env);
    })
    .await;
}

/// 설정된 제공자 버튼만 보이고 next 가 보존된다
#[tokio::test]
async fn only_configured_provider_button_shown() {
    with_app_exclusive(|mut c, _pool| async move {
        let _env = SocialEnv::google();
        let body = c.get("/login?next=/board%3Fa%3D1").await.body;
        assert!(
            body.contains("/auth/google?next=%2Fboard%3Fa%3D1"),
            "{body}"
        );
        assert!(!body.contains("/auth/naver"), "{body}");
        assert!(!body.contains("/auth/kakao"), "{body}");
    })
    .await;
}

#[tokio::test]
async fn register_page_also_shows_buttons() {
    with_app_exclusive(|mut c, _pool| async move {
        let _env = SocialEnv::google();
        let body = c.get("/register").await.body;
        assert!(body.contains("/auth/google?next="), "{body}");
        assert!(!body.contains("/auth/naver"), "{body}");
    })
    .await;
}

// ───────────────────────── 연동 관리 /me/social (Task 8) ─────────────────────────

const PW_FIRST_HINT: &str = "비밀번호를 먼저 설정하세요";

async fn login_as(c: &mut Client, email: &str) {
    c.post("/login", &[("email", email), ("password", "password123")])
        .await;
}

async fn make_admin(pool: &DbPool, uid: i64) {
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(uid)
        .execute(pool)
        .await
        .unwrap();
}

/// 목록: 연동된 제공자(미설정이어도)는 해제 버튼, 설정됐지만 미연동인 제공자는 연동 링크
#[tokio::test]
async fn social_page_lists_linked_and_connectable() {
    with_app_exclusive(|mut c, pool| async move {
        let _env = SocialEnv::google();
        assert!(c
            .get("/me/social")
            .await
            .location()
            .unwrap()
            .starts_with("/login"));

        let uid = add_user(&pool, "a@x.com", "active").await;
        link_row(&pool, uid, "naver", "n-1").await;
        login_as(&mut c, "a@x.com").await;
        let r = c.get("/me/social").await;
        assert_eq!(r.status, StatusCode::OK);
        let body = r.body;
        // Naver 는 설정이 빠졌어도 연동돼 있으므로 해제할 수 있다
        assert!(
            body.contains("action=\"/me/social/naver/unlink\""),
            "{body}"
        );
        assert!(body.contains("name=\"_csrf_token\""), "{body}");
        assert!(body.contains("/auth/google?mode=link"), "{body}");
        assert!(!body.contains("/auth/naver?mode=link"), "{body}");
        assert!(!body.contains("/me/social/google/unlink"), "{body}");
        // 내 정보 화면에서 연동 관리로 갈 수 있다
        assert!(c.get("/me").await.body.contains("href=\"/me/social\""));
    })
    .await;
}

/// 해제는 로그인·CSRF 가 필요하고, 실패하면 행이 남는다
#[tokio::test]
async fn unlink_requires_login_and_csrf() {
    with_app_exclusive(|mut c, pool| async move {
        let _env = SocialEnv::google();
        let uid = add_user(&pool, "a@x.com", "active").await;
        link_row(&pool, uid, "google", "g-1").await;

        let r = c.post("/me/social/google/unlink", &[]).await;
        assert!(
            r.location().unwrap().starts_with("/login"),
            "{:?}",
            r.location()
        );

        login_as(&mut c, "a@x.com").await;
        let r = c.post_no_csrf("/me/social/google/unlink").await;
        assert!(
            r.status.is_client_error(),
            "CSRF 없는 해제는 거부: {}",
            r.status
        );
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);

        // 미지원 제공자는 404
        assert_eq!(
            c.post("/me/social/github/unlink", &[]).await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}

/// 소셜 전용 계정의 마지막 연동은 해제하지 않고 비밀번호 설정을 안내한다
#[tokio::test]
async fn unlink_last_method_shows_password_hint() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        env.profile("g-1", "new@x.com");
        let state = begin(&mut c, "").await;
        finish(&mut c, &state).await;
        let uid = user_id_by_email(&pool, "new@x.com").await.unwrap();
        assert!(user_row(&pool, uid).await.1.is_empty(), "소셜 전용 계정");

        let r = c.post("/me/social/google/unlink", &[]).await;
        assert_eq!(r.location(), Some("/me/social"));
        let body = c.get("/me/social").await.body;
        assert!(body.contains(PW_FIRST_HINT), "{body}");
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 해제 성공은 안내 문구를 보이고 행을 지운다. 연동되지 않은 제공자는 아무것도 바꾸지 않는다
#[tokio::test]
async fn unlink_success_flashes() {
    with_app_exclusive(|mut c, pool| async move {
        let _env = SocialEnv::google();
        let uid = add_user(&pool, "a@x.com", "active").await;
        link_row(&pool, uid, "google", "g-1").await;
        let other = add_user(&pool, "b@x.com", "active").await;
        link_row(&pool, other, "naver", "n-9").await;
        login_as(&mut c, "a@x.com").await;

        let r = c.post("/me/social/google/unlink", &[]).await;
        assert_eq!(r.location(), Some("/me/social"));
        assert!(c
            .get("/me/social")
            .await
            .body
            .contains("Google 연동을 해제했습니다."));
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());

        // 다른 회원의 연동은 건드리지 못한다
        let r = c.post("/me/social/naver/unlink", &[]).await;
        assert_eq!(r.location(), Some("/me/social"));
        assert!(c
            .get("/me/social")
            .await
            .body
            .contains("연동되지 않은 계정입니다."));
        assert_eq!(linked_providers(&pool, other).await.unwrap(), vec!["naver"]);
    })
    .await;
}

/// 운영자는 연동 관리 화면에서 연동 링크를 보지 못하고 해제도 할 수 없다
#[tokio::test]
async fn social_page_admin_cannot_link_or_unlink() {
    with_app_exclusive(|mut c, pool| async move {
        let _env = SocialEnv::google();
        let uid = add_user(&pool, "admin@x.com", "active").await;
        make_admin(&pool, uid).await;
        // 정책상 생기지 않지만, 있더라도 운영자 화면에서 바꾸지 않는다
        link_row(&pool, uid, "google", "g-1").await;
        login_as(&mut c, "admin@x.com").await;

        let body = c.get("/me/social").await.body;
        assert!(
            body.contains("운영자 계정은 소셜 연동을 쓸 수 없습니다."),
            "{body}"
        );
        assert!(!body.contains("mode=link"), "{body}");
        assert!(!body.contains("/unlink"), "{body}");

        let r = c.post("/me/social/google/unlink", &[]).await;
        assert_eq!(r.location(), Some("/me/social"));
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 연동 모드 콜백: 로그인 회원에게 제공자 계정을 붙인다(제공자 이메일이 달라도)
#[tokio::test]
async fn link_mode_attaches_provider_to_logged_in_user() {
    with_app_exclusive(|mut c, pool| async move {
        let env = SocialEnv::google();
        let uid = add_user(&pool, "a@x.com", "active").await;
        login_as(&mut c, "a@x.com").await;
        env.profile("g-42", "different@gmail.com");
        let state = begin(&mut c, "?mode=link").await;
        assert_eq!(finish(&mut c, &state).await.location(), Some("/me/social"));

        let (owner, pid): (i64, String) = crate::framework::dialect::query_as(
            "SELECT user_id, provider_user_id FROM social_accounts WHERE provider = 'google'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((owner, pid.as_str()), (uid, "g-42"));
        assert_eq!(user_id_by_email(&pool, "different@gmail.com").await, None);
        // 같은 세션 그대로 로그인 상태이고, 목록에 해제 버튼이 보인다
        let body = c.get("/me/social").await.body;
        assert!(body.contains("Google 계정을 연동했습니다."), "{body}");
        assert!(body.contains("/me/social/google/unlink"), "{body}");
    })
    .await;
}

/// 테스트 전용: 세션에 저장된 흐름의 모드·연동 회원 ID 짝을 깨뜨린다
async fn tamper_flow(ctx: crate::framework::core::Ctx) -> crate::framework::core::AppResult {
    use crate::app::services::social_flow::{Flow, FlowMode, FLOW_SESSION_KEY};
    let mut flow: Flow = ctx.session.get(FLOW_SESSION_KEY).await.expect("흐름 없음");
    match flow.mode {
        // 연동 흐름에서 회원 ID 를 지운다
        FlowMode::Link => flow.link_user_id = None,
        // 로그인 흐름에 회원 ID 를 붙인다
        FlowMode::Login => flow.link_user_id = Some(1),
    }
    ctx.session.set(FLOW_SESSION_KEY, &flow).await?;
    ctx.redirect("/")
}

fn with_tamper_route(app: crate::framework::core::App) -> crate::framework::core::App {
    app.get("/__test/tamper-flow", tamper_flow)
}

/// 모드와 연동 회원 ID 가 짝이 맞지 않는 흐름은 공통 실패로 거부하고 아무것도 연동·가입하지 않는다
#[tokio::test]
async fn flow_with_mismatched_mode_and_link_user_is_rejected() {
    crate::app::login_tests::with_app_exclusive_extra(
        with_tamper_route,
        |mut c, pool| async move {
            let env = SocialEnv::google();
            let uid = add_user(&pool, "a@x.com", "active").await;
            login_as(&mut c, "a@x.com").await;
            env.profile("g-50", "x@gmail.com");
            let state = begin(&mut c, "?mode=link").await;
            c.get("/__test/tamper-flow").await;
            assert_eq!(finish(&mut c, &state).await.location(), Some("/login"));
            assert!(c.get("/").await.body.contains(SOCIAL_FAIL));
            assert!(linked_providers(&pool, uid).await.unwrap().is_empty());

            // 로그인 흐름에 회원 ID 가 붙은 경우도 거부(가입하지 않음)
            let mut d = c.fresh();
            let state = begin(&mut d, "").await;
            d.get("/__test/tamper-flow").await;
            assert_eq!(finish(&mut d, &state).await.location(), Some("/login"));
            assert_eq!(user_id_by_email(&pool, "x@gmail.com").await, None);
        },
    )
    .await;
}

/// 소셜 전용 계정(빈 비밀번호)도 비밀번호 찾기로 비밀번호를 설정하면 비밀번호 로그인이 된다 (spec §5.5)
#[tokio::test]
async fn social_only_account_can_reset_password_then_login_with_password() {
    use crate::app::services::auth::verify_password;
    use crate::app::services::password_reset as pr;
    with_app(|_c, pool| async move {
        let uid = logged_in(
            resolve_login(&pool, Provider::Google, &profile("g-pw", "pw@x.com"))
                .await
                .unwrap(),
        );
        // 빈 해시로는 어떤 비밀번호도 통과하지 못한다
        assert!(!verify_password("newpassword99", Some("")));

        let target = pr::find_active(&pool, "pw@x.com").await.unwrap().unwrap();
        assert_eq!(target.id, uid);
        let raw = pr::issue_reset_token(&pool, uid).await.unwrap();
        let hash = ev::hash_password("newpassword99").unwrap();
        assert!(pr::reset_password(&pool, &raw, &hash).await.unwrap());

        let (_, stored, _) = user_row(&pool, uid).await;
        assert!(verify_password("newpassword99", Some(&stored)));
        // 연동은 그대로 남는다
        assert_eq!(linked_providers(&pool, uid).await.unwrap(), vec!["google"]);
    })
    .await;
}

/// 소셜로 만든 계정은 정책상 일반 회원(Member)이다
#[tokio::test]
async fn social_user_is_treated_as_normal_member() {
    use crate::app::services::policy::{viewer_from_row, Viewer};
    with_app(|_c, pool| async move {
        let uid = logged_in(
            resolve_login(&pool, Provider::Kakao, &profile("k-1", "m@x.com"))
                .await
                .unwrap(),
        );
        let (role, status): (String, String) =
            crate::framework::dialect::query_as("SELECT role, status FROM users WHERE id = ?")
                .bind(uid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(matches!(viewer_from_row(uid, &role, &status), Viewer::Member(id) if id == uid));
    })
    .await;
}

/// 소셜 계정도 탈퇴할 수 있고, 탈퇴하면 연동이 사라져 같은 제공자 계정으로 새 가입이 된다
#[tokio::test]
async fn social_user_can_withdraw() {
    with_app(|_c, pool| async move {
        let p = profile("n-1", "w@naver.com");
        let uid = logged_in(resolve_login(&pool, Provider::Naver, &p).await.unwrap());
        assert!(account::withdraw_user(&pool, uid).await.unwrap());
        assert!(linked_providers(&pool, uid).await.unwrap().is_empty());
        let again = logged_in(resolve_login(&pool, Provider::Naver, &p).await.unwrap());
        assert_ne!(again, uid);
    })
    .await;
}
