//! 회원가입·이메일 인증 서비스 테스트 (DB 필요: schema_tests.rs 와 같은 환경변수).

use crate::app::schema_tests::{with_schema, MIGRATOR};
use crate::app::services::email_verification as ev;
use sqlx::MySqlPool;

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

async fn new_user(pool: &MySqlPool, email: &str) -> i64 {
    let h = ev::hash_password("password123").unwrap();
    ev::register_user(pool, email, &h, "tester").await.unwrap()
}

async fn status(pool: &MySqlPool, id: i64) -> String {
    sqlx::query_scalar("SELECT status FROM users WHERE id = ?")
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

        let stored: String = sqlx::query_scalar("SELECT token_hash FROM email_tokens")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_ne!(stored, raw);
        assert_eq!(stored, ev::hash_token(&raw));

        assert!(ev::verify_email(&pool, &raw).await.unwrap());
        assert_eq!(status(&pool, id).await, "active");
        let verified: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT email_verified_at FROM users WHERE id = ?")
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
        sqlx::query(
            "UPDATE email_tokens SET expires_at = DATE_SUB(UTC_TIMESTAMP(), INTERVAL 1 SECOND)",
        )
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
