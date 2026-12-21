//! 회원가입·이메일 인증 서비스 테스트 (DB 필요: schema_tests.rs 와 같은 환경변수).

use crate::app::schema_tests::{with_schema, MIGRATOR};
use crate::app::services::email_verification as ev;
use crate::framework::db::DbPool;

#[test]
fn token_is_random_urlsafe_and_hash_is_sha256_hex() {
    let a = ev::generate_token();
    let b = ev::generate_token();
    assert_ne!(a, b);
    assert_eq!(a.len(), 43);
    assert!(a
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    let h = ev::hash_token("abc");
    assert_eq!(
        h,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_ne!(ev::hash_token(&a), a);
}

#[test]
fn normalize_email_trims_and_lowercases() {
    assert_eq!(ev::normalize_email("  Foo@Bar.COM "), "foo@bar.com");
}

#[test]
fn verify_mail_contains_link_without_double_slash() {
    let (_, body) = ev::verify_mail("http://x.test/", "닉", "TOKEN");
    assert!(body.contains("http://x.test/verify-email?token=TOKEN"));
}

async fn new_user(pool: &DbPool, email: &str) -> i64 {
    let h = ev::hash_password("password123").unwrap();
    ev::register_user(pool, email, &h, "tester").await.unwrap()
}

async fn status(pool: &DbPool, id: i64) -> String {
    crate::framework::dialect::query_scalar("SELECT status FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn register_creates_pending_and_rejects_duplicate_email() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        assert_eq!(status(&pool, id).await, "pending");
        let h = ev::hash_password("password123").unwrap();
        let dup = ev::register_user(&pool, "a@test.com", &h, "x").await;
        assert_eq!(dup, Err(ev::RegisterError::EmailTaken));
    })
    .await;
}

#[tokio::test]
async fn signup_then_verify_activates_user_and_stores_only_hash() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        let raw = ev::issue_verify_token(&pool, id).await.unwrap();

        let stored: String =
            crate::framework::dialect::query_scalar("SELECT token_hash FROM email_tokens")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(stored, raw);
        assert_eq!(stored, ev::hash_token(&raw));

        assert!(ev::verify_email(&pool, &raw).await.unwrap());
        assert_eq!(status(&pool, id).await, "active");
        let verified: Option<chrono::DateTime<chrono::Utc>> =
            crate::framework::dialect::query_scalar(
                "SELECT email_verified_at FROM users WHERE id = ?",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(verified.is_some());
    })
    .await;
}

#[tokio::test]
async fn reused_token_is_rejected() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        let raw = ev::issue_verify_token(&pool, id).await.unwrap();
        assert!(ev::verify_email(&pool, &raw).await.unwrap());
        assert!(!ev::verify_email(&pool, &raw).await.unwrap());
    })
    .await;
}

#[tokio::test]
async fn expired_token_is_rejected_and_user_stays_pending() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        let raw = ev::issue_verify_token(&pool, id).await.unwrap();
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE email_tokens SET expires_at = {UTC_NOW} - {iv0}",
            iv0 = interval("1", "SECOND")
        )))
        .execute(&pool)
        .await
        .unwrap();
        assert!(!ev::verify_email(&pool, &raw).await.unwrap());
        assert_eq!(status(&pool, id).await, "pending");
    })
    .await;
}

#[tokio::test]
async fn tampered_or_malformed_token_is_rejected() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        let raw = ev::issue_verify_token(&pool, id).await.unwrap();
        let mut tampered = raw.clone();
        let last = if tampered.ends_with('A') { 'B' } else { 'A' };
        tampered.pop();
        tampered.push(last);
        assert!(!ev::verify_email(&pool, &tampered).await.unwrap());
        assert!(!ev::verify_email(&pool, "").await.unwrap());
        assert!(!ev::verify_email(&pool, "' OR 1=1 --").await.unwrap());
        assert_eq!(status(&pool, id).await, "pending");
        // 원본은 여전히 유효
        assert!(ev::verify_email(&pool, &raw).await.unwrap());
    })
    .await;
}

#[tokio::test]
async fn resend_invalidates_old_token_and_hides_unknown_or_active_accounts() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        let old = ev::issue_verify_token(&pool, id).await.unwrap();
        let new = ev::resend_token(&pool, "a@test.com")
            .await
            .unwrap()
            .unwrap();
        assert_ne!(old, new);
        assert!(!ev::verify_email(&pool, &old).await.unwrap());
        assert!(ev::verify_email(&pool, &new).await.unwrap());

        // 이미 active, 존재하지 않는 계정은 None (컨트롤러가 같은 응답을 낸다)
        assert!(ev::resend_token(&pool, "a@test.com")
            .await
            .unwrap()
            .is_none());
        assert!(ev::resend_token(&pool, "nobody@test.com")
            .await
            .unwrap()
            .is_none());
    })
    .await;
}

// ---- 비밀번호 찾기 · 재설정 (이슈 #72) ----

use crate::app::services::password_reset as pr;
use crate::framework::dialect::{interval, UTC_NOW};

async fn activate(pool: &DbPool, id: i64) {
    crate::framework::dialect::query("UPDATE users SET status = 'active' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn password_hash_of(pool: &DbPool, id: i64) -> String {
    crate::framework::dialect::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[test]
fn reset_mail_has_link_and_one_hour_notice() {
    let (_, body) = pr::reset_mail("http://x.test/", "닉", "TOKEN");
    assert!(body.contains("http://x.test/password/reset?token=TOKEN"));
    assert!(body.contains("1시간"));
    assert_eq!(pr::RESET_TTL_HOURS, 1);
}

#[tokio::test]
async fn request_reset_only_issues_for_active_and_hides_others() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let pending = new_user(&pool, "p@test.com").await;
        let active = new_user(&pool, "a@test.com").await;
        activate(&pool, active).await;
        let withdrawn = new_user(&pool, "w@test.com").await;
        crate::framework::dialect::query("UPDATE users SET status = 'withdrawn' WHERE id = ?")
            .bind(withdrawn)
            .execute(&pool)
            .await
            .unwrap();

        // 없는 이메일·미인증·탈퇴는 None (컨트롤러가 존재 여부와 무관하게 같은 응답)
        for e in ["nobody@test.com", "p@test.com", "w@test.com"] {
            assert!(pr::find_active(&pool, e).await.unwrap().is_none());
        }
        let _ = pending;
        let req = pr::find_active(&pool, "a@test.com").await.unwrap().unwrap();
        assert_eq!(req.nickname, "tester");
        // 메일 수신 주소는 입력값이 아니라 DB 저장값 (콜레이션 유사 주소 탈취 방지)
        assert_eq!(req.email, "a@test.com");
        let fold = pr::find_active(&pool, "A@test.com").await.unwrap().unwrap();
        assert_eq!(fold.email, "a@test.com");
        let raw = pr::issue_reset_token(&pool, req.id).await.unwrap();
        // 해시만 저장
        let stored: String = crate::framework::dialect::query_scalar(
            "SELECT token_hash FROM email_tokens WHERE kind = 'reset'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, ev::hash_token(&raw));
    })
    .await;
}

#[tokio::test]
async fn reset_changes_password_and_token_is_single_use() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        activate(&pool, id).await;
        let raw = pr::issue_reset_token(&pool, id).await.unwrap();
        assert!(pr::token_usable(&pool, &raw).await.unwrap());

        let new_hash = ev::hash_password("newpassword99").unwrap();
        assert!(pr::reset_password(&pool, &raw, &new_hash).await.unwrap());
        assert_eq!(password_hash_of(&pool, id).await, new_hash);

        // 재사용 거부, 비밀번호 불변
        let other = ev::hash_password("attacker-pass").unwrap();
        assert!(!pr::token_usable(&pool, &raw).await.unwrap());
        assert!(!pr::reset_password(&pool, &raw, &other).await.unwrap());
        assert_eq!(password_hash_of(&pool, id).await, new_hash);
    })
    .await;
}

#[tokio::test]
async fn expired_or_malformed_reset_token_is_rejected() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        activate(&pool, id).await;
        let before = password_hash_of(&pool, id).await;
        let raw = pr::issue_reset_token(&pool, id).await.unwrap();
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE email_tokens SET expires_at = {UTC_NOW} - {iv0}",
            iv0 = interval("1", "SECOND")
        )))
        .execute(&pool)
        .await
        .unwrap();
        let h = ev::hash_password("newpassword99").unwrap();
        assert!(!pr::token_usable(&pool, &raw).await.unwrap());
        assert!(!pr::reset_password(&pool, &raw, &h).await.unwrap());
        assert!(!pr::reset_password(&pool, "", &h).await.unwrap());
        assert!(!pr::reset_password(&pool, "' OR 1=1 --", &h).await.unwrap());
        assert_eq!(password_hash_of(&pool, id).await, before);
    })
    .await;
}

#[tokio::test]
async fn reset_invalidates_all_reset_tokens_and_ignores_verify_tokens() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        activate(&pool, id).await;
        // 재발급은 이전 토큰을 무효화한다
        let old = pr::issue_reset_token(&pool, id).await.unwrap();
        let cur = pr::issue_reset_token(&pool, id).await.unwrap();
        assert!(!pr::token_usable(&pool, &old).await.unwrap());
        // 동시에 살아 있는 다른 reset 토큰(직접 삽입)도 사용 후 전부 무효
        let extra = ev::generate_token();
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) \
             VALUES (?, 'reset', ?, {UTC_NOW} + {iv0})",
            iv0 = interval("1", "HOUR")
        )))
        .bind(id)
        .bind(ev::hash_token(&extra))
        .execute(&pool)
        .await
        .unwrap();
        let verify = ev::issue_verify_token(&pool, id).await.unwrap();

        let h = ev::hash_password("newpassword99").unwrap();
        // verify 토큰으로는 재설정 불가
        assert!(!pr::reset_password(&pool, &verify, &h).await.unwrap());
        assert!(pr::reset_password(&pool, &cur, &h).await.unwrap());
        assert!(!pr::token_usable(&pool, &extra).await.unwrap());
        assert!(!pr::reset_password(&pool, &extra, &h).await.unwrap());
        // verify 토큰은 영향 없음
        let unused: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM email_tokens WHERE kind = 'verify' AND used_at IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(unused, 1);
    })
    .await;
}

#[tokio::test]
async fn reset_for_non_active_user_fails_and_rolls_back() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = new_user(&pool, "a@test.com").await;
        activate(&pool, id).await;
        let raw = pr::issue_reset_token(&pool, id).await.unwrap();
        crate::framework::dialect::query("UPDATE users SET status = 'withdrawn' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let h = ev::hash_password("newpassword99").unwrap();
        assert!(!pr::reset_password(&pool, &raw, &h).await.unwrap());
        // 롤백으로 토큰은 소비되지 않은 상태
        assert!(pr::token_usable(&pool, &raw).await.unwrap());
    })
    .await;
}
