//! 회원정보 수정·탈퇴 통합 테스트 (이슈 #73). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, solve_captcha, with_app, Client};
use crate::app::schema_tests::{with_schema, MIGRATOR};
use crate::app::services::account;
use crate::framework::db::DbPool;
use crate::framework::dialect::utc_after;

const PW: &str = "password123";
const FAIL: &str = "이메일 또는 비밀번호가 일치하지 않습니다.";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn row(pool: &DbPool, id: i64) -> (String, String, String, String, bool) {
    crate::framework::dialect::query_as(
        "SELECT email, nickname, status, password_hash, withdrawn_at IS NOT NULL FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn me_requires_login() {
    with_app(|mut c, _pool| async move {
        for p in ["/me", "/me/withdraw"] {
            let r = c.get(p).await;
            assert!(r.location().unwrap().starts_with("/login"), "{p}");
        }
        let r = c.post("/me/withdraw", &[("password", PW)]).await;
        assert_eq!(r.location(), Some("/login"));
    })
    .await;
}

#[tokio::test]
async fn profile_page_shows_email_readonly() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c.get("/me").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("a@test.dev"));
        assert!(r.body.contains(r#"value="tester""#));
        assert!(!r.body.contains(r#"name="email""#));
    })
    .await;
}

#[tokio::test]
async fn update_nickname_and_ignore_email_field() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c
            .post(
                "/me/nickname",
                &[("nickname", " 새닉네임 "), ("email", "hack@test.dev")],
            )
            .await;
        assert_eq!(r.location(), Some("/me"));
        let (email, nick, ..) = row(&pool, id).await;
        assert_eq!((email.as_str(), nick.as_str()), ("a@test.dev", "새닉네임"));
        // 너무 짧은 닉네임은 거부
        c.post("/me/nickname", &[("nickname", "a")]).await;
        assert_eq!(row(&pool, id).await.1, "새닉네임");
    })
    .await;
}

#[tokio::test]
async fn change_password_requires_current_password() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let bad = c
            .post(
                "/me/password",
                &[
                    ("current_password", "wrong-pass-1"),
                    ("password", "newpassword1"),
                    ("password_confirm", "newpassword1"),
                ],
            )
            .await;
        assert_eq!(bad.location(), Some("/me"));
        c.post("/logout", &[]).await;
        // 틀린 현재 비밀번호 → 변경 안 됨
        login(&mut c, "a@test.dev").await;
        let ok = c
            .post(
                "/me/password",
                &[
                    ("current_password", PW),
                    ("password", "newpassword1"),
                    ("password_confirm", "newpassword1"),
                ],
            )
            .await;
        assert_eq!(ok.location(), Some("/me"));
        c.post("/logout", &[]).await;
        let r = c
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "newpassword1")],
            )
            .await;
        assert_eq!(r.location(), Some("/"));
        c.post("/logout", &[]).await;
        let r = c
            .post("/login", &[("email", "a@test.dev"), ("password", PW)])
            .await;
        assert!(r.location().is_none() && r.body.contains(FAIL));
    })
    .await;
}

#[tokio::test]
async fn withdraw_wrong_password_keeps_account() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c
            .post("/me/withdraw", &[("password", "wrong-pass-1")])
            .await;
        assert_eq!(r.location(), Some("/me/withdraw"));
        assert_eq!(c.cookie("ainoto_draft_done"), None);
        assert_eq!(row(&pool, id).await.2, "active");
        assert_eq!(c.get("/me").await.status, 200);
    })
    .await;
}

#[tokio::test]
async fn withdraw_anonymizes_destroys_session_and_blocks_login() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "a@test.dev", "active").await;
        crate::framework::dialect::query("INSERT INTO boards (slug, name) VALUES ('free', '자유')")
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query("INSERT INTO posts (board_id, user_id, title, content) VALUES (1, ?, 't', 'c')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query("INSERT INTO comments (post_id, user_id, content) VALUES (1, ?, 'c')")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        login(&mut c, "a@test.dev").await;
        let r = c.post("/me/withdraw", &[("password", PW)]).await;
        assert_eq!(c.cookie("ainoto_draft_done"), Some("all"));
        assert_eq!(r.location(), Some("/"));
        let (email, nick, status, hash, has_at) = row(&pool, id).await;
        assert_eq!(email, format!("withdrawn-{id}@invalid"));
        assert_eq!(nick, "탈퇴한 회원");
        assert_eq!(status, "withdrawn");
        assert_eq!(hash, "");
        assert!(has_at);
        // 세션 파기 → 보호 페이지 접근 불가
        assert!(c.get("/me").await.location().unwrap().starts_with("/login"));
        // 원 자격증명으로 로그인 불가
        let r = c
            .post("/login", &[("email", "a@test.dev"), ("password", PW)])
            .await;
        assert!(r.location().is_none() && r.body.contains(FAIL));
        // 글·댓글 보존
        let n: (i64, i64) = crate::framework::dialect::query_as(
            "SELECT (SELECT COUNT(*) FROM posts WHERE user_id = ?), (SELECT COUNT(*) FROM comments WHERE user_id = ?)",
        )
        .bind(id)
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, (1, 1));
    })
    .await;
}

#[tokio::test]
async fn same_email_can_register_again_after_withdraw() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        c.post("/me/withdraw", &[("password", PW)]).await;
        let answer = solve_captcha(&c.get("/register").await.body);
        let r = c
            .post(
                "/register",
                &[
                    ("email", "a@test.dev"),
                    ("password", "password123"),
                    ("password_confirm", "password123"),
                    ("nickname", "재가입"),
                    ("captcha_answer", &answer),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/verify-email/resend"));
        let n: (i64,) = crate::framework::dialect::query_as(
            "SELECT COUNT(*) FROM users WHERE email = 'a@test.dev'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n.0, 1);
    })
    .await;
}

#[tokio::test]
async fn admin_cannot_self_withdraw() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "a@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        login(&mut c, "a@test.dev").await;
        let r = c.post("/me/withdraw", &[("password", PW)]).await;
        assert_eq!(r.location(), Some("/me/withdraw"));
        assert_eq!(row(&pool, id).await.2, "active");
    })
    .await;
}

/// 운영자 강제 탈퇴(A-06)가 재사용하는 서비스 함수: HTTP 없이 직접 호출
#[tokio::test]
async fn withdraw_user_service_is_reusable_and_idempotent() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let id = add_user(&pool, "a@test.dev", "active").await;
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!("INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) VALUES (?, 'reset', ?, {iv0})", iv0=utc_after("1", "HOUR"))))
            .bind(id)
            .bind("a".repeat(64))
            .execute(&pool)
            .await
            .unwrap();
        assert!(account::withdraw_user(&pool, id).await.unwrap());
        assert_eq!(row(&pool, id).await.2, "withdrawn");
        let t: (i64,) = crate::framework::dialect::query_as("SELECT COUNT(*) FROM email_tokens WHERE user_id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(t.0, 0, "미사용 토큰은 폐기");
        assert!(!account::withdraw_user(&pool, id).await.unwrap());
        assert!(!account::withdraw_user(&pool, 999_999).await.unwrap());
    })
    .await;
}
