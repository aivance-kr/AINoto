//! 미리보기 공유 링크 통합 테스트 (이슈 #135). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::email_verification::{generate_token, hash_token};
use crate::framework::db::DbPool;
use axum::http::StatusCode;

const PW: &str = "password123";

async fn as_user(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

/// (게시판 id, 작성자 id). `author@`·`other@`·`admin@` 계정을 만든다.
async fn setup(pool: &DbPool) -> (i64, i64) {
    let bid = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) \
         VALUES ('free', '자유', 20, 'admin', 'member')",
    )
    .fetch(pool)
    .await
    .unwrap() as i64;
    let author = add_user(pool, "author@test.dev", "active").await;
    add_user(pool, "other@test.dev", "active").await;
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    (bid, author)
}

/// 비밀글 + 예약(내일) 글 한 개. `published_at` 이 미래라 비공개 게시판·비밀·예약이 모두 걸린다.
async fn add_post(pool: &DbPool, bid: i64, uid: i64) -> i64 {
    let at = chrono::Utc::now() + chrono::Duration::days(1);
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_secret, published_at) \
         VALUES (?, ?, '숨김제목', '<p>숨김본문</p>', '요약', TRUE, ?)",
    )
    .bind(bid)
    .bind(uid)
    .bind(crate::app::services::db_compat::db_time(at))
    .fetch(pool)
    .await
    .unwrap() as i64
}

/// 토큰을 직접 심는다. `ttl_secs` 가 음수면 이미 만료된 토큰.
async fn plant(pool: &DbPool, post_id: i64, ttl_secs: i64) -> String {
    let raw = generate_token();
    let at = chrono::Utc::now() + chrono::Duration::seconds(ttl_secs);
    crate::framework::dialect::query(
        "INSERT INTO preview_tokens (post_id, token_hash, expires_at) VALUES (?, ?, ?)",
    )
    .bind(post_id)
    .bind(hash_token(&raw))
    .bind(crate::app::services::db_compat::db_time(at))
    .execute(pool)
    .await
    .unwrap();
    raw
}

async fn views(pool: &DbPool, id: i64) -> i32 {
    crate::framework::dialect::query_scalar("SELECT view_count FROM posts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn token_count(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM preview_tokens")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn guest_reads_via_token_without_views_or_comment_form() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_post(&pool, bid, author).await;
        let raw = plant(&pool, id, 3600).await;
        // 토큰 없이는 비회원에게 존재 자체가 막혀 있다
        let direct = c.fresh().get(&format!("/b/free/{id}")).await;
        assert!(!direct.body.contains("숨김본문"), "직접 주소 노출");

        let mut g = c.fresh();
        for _ in 0..2 {
            let r = g.get(&format!("/p/{raw}")).await;
            assert_eq!(r.status, StatusCode::OK);
            assert!(r.body.contains("숨김제목") && r.body.contains("숨김본문"));
            assert!(r.body.contains("미리보기로 보고 있습니다"));
            assert!(r
                .body
                .contains("name=\"robots\" content=\"noindex, nofollow\""));
            assert_eq!(r.x_robots.as_deref(), Some("noindex, nofollow"));
            assert_eq!(r.cache_control.as_deref(), Some("private, no-store"));
            assert!(!r.body.contains("/comments"), "댓글 폼 노출");
            assert!(!r.body.contains("/edit"), "수정 링크 노출");
        }
        assert_eq!(views(&pool, id).await, 0, "조회수 증가");
    })
    .await;
}

#[tokio::test]
async fn missing_expired_revoked_and_malformed_tokens_are_404() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_post(&pool, bid, author).await;
        let expired = plant(&pool, id, -60).await;
        let revoked = plant(&pool, id, 3600).await;
        crate::framework::dialect::query("DELETE FROM preview_tokens WHERE token_hash = ?")
            .bind(hash_token(&revoked))
            .execute(&pool)
            .await
            .unwrap();
        for t in [expired, revoked, generate_token(), "short".into()] {
            let r = c.fresh().get(&format!("/p/{t}")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{t}");
            assert!(!r.body.contains("숨김본문"));
        }
    })
    .await;
}

#[tokio::test]
async fn deleted_post_token_is_404_and_post_delete_cascades() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_post(&pool, bid, author).await;
        let raw = plant(&pool, id, 3600).await;
        crate::framework::dialect::query("UPDATE posts SET deleted_at = ? WHERE id = ?")
            .bind(crate::app::services::db_compat::db_time(chrono::Utc::now()))
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let r = c.fresh().get(&format!("/p/{raw}")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        crate::framework::dialect::query("DELETE FROM posts WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(token_count(&pool).await, 0, "FK cascade");
    })
    .await;
}

#[tokio::test]
async fn only_author_and_admin_can_issue_and_revoke() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_post(&pool, bid, author).await;
        let issue = format!("/b/free/{id}/preview");

        // 비회원은 로그인으로, 타 회원은 403
        let r = c.fresh().post(&issue, &[("days", "7")]).await;
        assert!(r.location().is_some_and(|l| l.starts_with("/login")));
        let mut other = as_user(&c, "other@test.dev").await;
        let r = other.post(&issue, &[("days", "7")]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(token_count(&pool).await, 0);

        // 작성자: 발급 화면에 원문이 한 번 나오고 DB 에는 해시만 있다
        let mut a = as_user(&c, "author@test.dev").await;
        let r = a.post(&issue, &[("days", "30")]).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.cache_control.as_deref(), Some("private, no-store"));
        let start = r.body.find("/p/").expect("링크 없음") + 3;
        let raw: String = r.body[start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        assert_eq!(raw.len(), 43);
        let stored: Vec<String> =
            crate::framework::dialect::query_scalar("SELECT token_hash FROM preview_tokens")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(stored, vec![hash_token(&raw)]);
        assert!(!stored.contains(&raw));
        assert_eq!(
            c.fresh().get(&format!("/p/{raw}")).await.status,
            StatusCode::OK
        );

        // 수정 화면에는 목록만 있고 원문은 없다
        let edit = a.get(&format!("/b/free/{id}/edit")).await;
        assert!(edit.body.contains("미리보기 링크") && edit.body.contains("/revoke"));
        assert!(!edit.body.contains(&raw));

        // 타 회원은 폐기 불가, 운영자는 폐기 가능
        let tid: i64 = crate::framework::dialect::query_scalar("SELECT id FROM preview_tokens")
            .fetch_one(&pool)
            .await
            .unwrap();
        let revoke = format!("/b/free/{id}/preview/{tid}/revoke");
        let r = other.post(&revoke, &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(token_count(&pool).await, 1);
        let mut admin = as_user(&c, "admin@test.dev").await;
        let r = admin.post(&revoke, &[]).await;
        assert_eq!(r.location(), Some(format!("/b/free/{id}/edit").as_str()));
        assert_eq!(token_count(&pool).await, 0);
        assert_eq!(
            c.fresh().get(&format!("/p/{raw}")).await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}

#[tokio::test]
async fn unknown_days_fall_back_to_default_and_cap_is_enforced() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_post(&pool, bid, author).await;
        let mut a = as_user(&c, "author@test.dev").await;
        let issue = format!("/b/free/{id}/preview");
        let r = a.post(&issue, &[("days", "9999")]).await;
        assert_eq!(r.status, StatusCode::OK);
        let days: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM preview_tokens WHERE expires_at < ?",
        )
        .bind(crate::app::services::db_compat::db_time(
            chrono::Utc::now() + chrono::Duration::days(8),
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(days, 1, "기본 7일로 발급");
        for _ in 1..crate::app::services::preview::MAX_ACTIVE_PER_POST {
            plant(&pool, id, 3600).await;
        }
        let r = a.post(&issue, &[("days", "7")]).await;
        assert_eq!(r.location(), Some(format!("/b/free/{id}/edit").as_str()));
        assert_eq!(
            token_count(&pool).await,
            crate::app::services::preview::MAX_ACTIVE_PER_POST
        );
    })
    .await;
}
