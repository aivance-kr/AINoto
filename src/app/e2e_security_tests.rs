//! 시나리오·보안 통합 테스트 (이슈 #99). DB 필요: schema_tests.rs 와 같은 환경변수.
//! 기존 *_tests 가 다루지 않은 구간(HTTP 가입 전 과정, 인젝션 페이로드, CSRF 변형,
//! 저장형 XSS, 권한 상승, 경로 변조)만 모았다.

use crate::app::login_tests::{add_user, solve_captcha, with_app, with_app_exclusive, Client};
use crate::app::services::email_verification as ev;
use crate::framework::db::DbPool;
use crate::framework::dialect::utc_ago;

const PW: &str = "password123";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn add_board(pool: &DbPool, slug: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write) VALUES (?, ?, 10, 'member')",
    )
    .bind(slug)
    .bind(format!("게시판-{slug}"))
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_post(pool: &DbPool, board_id: i64, user_id: i64, title: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, ?, '<p>본문</p>', '본문')",
    )
    .bind(board_id)
    .bind(user_id)
    .bind(title)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn signup_verify_login_write_edit_delete_scenario() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free").await;
        // 1) HTTP 로 가입 → pending
        let answer = solve_captcha(&c.get("/register").await.body);
        let r = c
            .post(
                "/register",
                &[
                    ("email", "New@Test.dev"),
                    ("password", PW),
                    ("password_confirm", PW),
                    ("nickname", "새회원"),
                    ("captcha_answer", &answer),
                ],
            )
            .await;
        assert!(r.status.is_redirection(), "가입 응답 {}", r.status);
        let (uid, status): (i64, String) = crate::framework::dialect::query_as(
            "SELECT id, status FROM users WHERE email = 'new@test.dev'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "pending");
        // 이 시나리오는 글쓰기가 대상이라 신규회원 캡차는 건너뛴다(comment_spam_tests 가 다룬다)
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE users SET created_at = {iv0} WHERE id = ?",
            iv0 = utc_ago("8", "DAY")
        )))
        .bind(uid)
        .execute(&pool)
        .await
        .unwrap();
        // 2) 인증 전에는 로그인 불가
        let r = c
            .post("/login", &[("email", "new@test.dev"), ("password", PW)])
            .await;
        assert_ne!(r.location(), Some("/"));
        // 3) 인증 링크(메일 대신 서비스로 토큰 발급) → active
        let raw = ev::issue_verify_token(&pool, uid).await.unwrap();
        let r = c.get(&format!("/verify-email?token={raw}")).await;
        assert_eq!(r.location(), Some("/login"));
        // 4) 로그인 → 글쓰기 → 수정 → 삭제
        login(&mut c, "new@test.dev").await;
        let r = c
            .post(
                "/b/free/write",
                &[("title", "첫 글"), ("content", "<p>안녕</p>")],
            )
            .await;
        assert!(r.status.is_redirection());
        let pid = count(&pool, "SELECT MAX(id) FROM posts").await;
        let r = c
            .post(
                &format!("/b/free/{pid}/edit"),
                &[("title", "수정됨"), ("content", "<p>수정</p>")],
            )
            .await;
        assert!(r.status.is_redirection());
        let t: String =
            crate::framework::dialect::query_scalar("SELECT title FROM posts WHERE id = ?")
                .bind(pid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(t, "수정됨");
        c.post(&format!("/b/free/{pid}/delete"), &[]).await;
        // 삭제는 휴지통 이동(이슈 #121)
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM posts WHERE deleted_at IS NULL").await,
            0
        );
    })
    .await;
}

#[tokio::test]
async fn register_ignores_role_and_status_injection() {
    with_app(|mut c, pool| async move {
        let answer = solve_captcha(&c.get("/register").await.body);
        c.post(
            "/register",
            &[
                ("email", "evil@test.dev"),
                ("password", PW),
                ("password_confirm", PW),
                ("nickname", "악당"),
                ("captcha_answer", &answer),
                ("role", "admin"),
                ("status", "active"),
            ],
        )
        .await;
        let (role, status): (String, String) = crate::framework::dialect::query_as(
            "SELECT role, status FROM users WHERE email = 'evil@test.dev'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((role.as_str(), status.as_str()), ("member", "pending"));

        // 로그인 후 닉네임 변경에 role 을 끼워 넣어도 무시
        let uid = add_user(&pool, "m@test.dev", "active").await;
        login(&mut c, "m@test.dev").await;
        c.post(
            "/me/nickname",
            &[("nickname", "바뀐이름"), ("role", "admin")],
        )
        .await;
        let role: String =
            crate::framework::dialect::query_scalar("SELECT role FROM users WHERE id = ?")
                .bind(uid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(role, "member");
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn injection_payloads_do_not_break_or_leak() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let pid = add_post(&pool, bid, uid, "정상 글").await;
        let payloads = [
            "' OR '1'='1",
            "'; DROP TABLE users; --",
            "\" OR 1=1 --",
            "1 UNION SELECT password_hash FROM users",
        ];
        for p in payloads {
            // 로그인: 어떤 경우에도 세션이 만들어지면 안 된다
            let r = c.post("/login", &[("email", p), ("password", p)]).await;
            assert_ne!(r.location(), Some("/"), "payload={p}");
            assert!(!r.status.is_server_error(), "payload={p}");
            // 검색·정렬·페이지 쿼리
            let enc: String = p.bytes().map(|b| format!("%{b:02X}")).collect();
            for url in [
                format!("/b/free?q={enc}&field=title"),
                format!("/b/free?q={enc}&field={enc}"),
                format!("/b/free?page={enc}"),
                format!("/b/free?sort={enc}"),
                format!("/b/free?tag={enc}"),
            ] {
                let r = c.get(&url).await;
                assert!(!r.status.is_server_error(), "{url}");
                assert!(!r.body.contains("정상 글") || p.is_empty() || r.status == 200);
            }
            // 경로 변수
            for url in [
                format!("/b/{enc}"),
                format!("/b/free/{enc}"),
                format!("/files/{enc}"),
            ] {
                let r = c.get(&url).await;
                assert!(!r.status.is_server_error(), "{url} -> {}", r.status);
            }
        }
        // 'OR 1=1' 검색이 전체 글을 끌어오지 않는다
        let r = c
            .get("/b/free?q=%27%20OR%20%271%27%3D%271&field=title")
            .await;
        assert!(!r.body.contains("정상 글"));
        // 테이블·데이터 무사
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);
        assert_eq!(
            count(
                &pool,
                &format!("SELECT COUNT(*) FROM posts WHERE id = {pid}")
            )
            .await,
            1
        );
    })
    .await;
}

#[tokio::test]
async fn state_changing_posts_require_csrf_token() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "a@test.dev", "active").await;
        let pid = add_post(&pool, bid, me, "내 글").await;
        login(&mut c, "a@test.dev").await;
        for path in [
            format!("/b/free/{pid}/edit"),
            format!("/b/free/{pid}/delete"),
            format!("/b/free/{pid}/comments"),
            "/me/nickname".to_string(),
            "/me/password".to_string(),
            "/me/withdraw".to_string(),
            "/logout".to_string(),
        ] {
            let r = c.post_no_csrf(&path).await;
            assert_eq!(r.status, 403, "{path}");
        }
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 1);
        let st: String =
            crate::framework::dialect::query_scalar("SELECT status FROM users WHERE id = ?")
                .bind(me)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(st, "active");
    })
    .await;
}

#[tokio::test]
async fn csrf_token_from_another_session_is_rejected() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "a@test.dev", "active").await;
        let pid = add_post(&pool, bid, me, "내 글").await;
        login(&mut c, "a@test.dev").await;
        // 공격자 세션의 유효한 토큰을 피해자 세션에 사용
        let mut attacker = c.fresh();
        let stolen = attacker.csrf().await;
        let r = c
            .post_with_token(&format!("/b/free/{pid}/delete"), &[], &stolen)
            .await;
        assert_eq!(r.status, 403);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 1);
    })
    .await;
}

#[tokio::test]
async fn member_cannot_post_to_admin_routes_directly() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "a@test.dev", "active").await;
        let other = add_user(&pool, "b@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let before: String =
            crate::framework::dialect::query_scalar("SELECT name FROM boards WHERE id = ?")
                .bind(bid)
                .fetch_one(&pool)
                .await
                .unwrap();
        for (path, fields) in [
            (
                format!("/admin/boards/{bid}"),
                vec![("name", "해킹됨"), ("slug", "free")],
            ),
            (format!("/admin/boards/{bid}/delete"), vec![]),
            (
                "/admin/boards".to_string(),
                vec![("name", "신규"), ("slug", "newb")],
            ),
            (
                format!("/admin/members/{other}"),
                vec![("role", "admin"), ("status", "active")],
            ),
            (
                format!("/admin/members/{me}"),
                vec![("role", "admin"), ("status", "active")],
            ),
            (format!("/admin/members/{other}/withdraw"), vec![]),
        ] {
            let r = c.post(&path, &fields).await;
            assert!(
                r.location().is_some_and(|l| l.starts_with("/admin/login")),
                "{path} -> {} {:?}",
                r.status,
                r.location()
            );
        }
        let after: String =
            crate::framework::dialect::query_scalar("SELECT name FROM boards WHERE id = ?")
                .bind(bid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(before, after);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 1);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE role='admin'").await,
            0
        );
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM users WHERE status='withdrawn'").await,
            0
        );
    })
    .await;
}

#[tokio::test]
async fn stored_xss_in_nickname_title_and_search_echo_is_escaped() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "a@test.dev", "active").await;
        let evil = "<img src=x onerror=alert(1)>";
        crate::framework::dialect::query("UPDATE users SET nickname = ? WHERE id = ?")
            .bind(evil)
            .bind(me)
            .execute(&pool)
            .await
            .unwrap();
        let pid = add_post(&pool, bid, me, "<script>alert(1)</script>").await;
        crate::framework::dialect::query(
            "INSERT INTO comments (post_id, user_id, content) VALUES (?, ?, ?)",
        )
        .bind(pid)
        .bind(me)
        .bind("<script>alert(2)</script>")
        .execute(&pool)
        .await
        .unwrap();
        for url in [
            "/b/free".to_string(),
            format!("/b/free/{pid}"),
            "/b/free?q=%3Cscript%3Ealert(3)%3C%2Fscript%3E&field=title".to_string(),
        ] {
            let body = c.get(&url).await.body;
            assert!(!body.contains("<script>alert"), "{url}");
            assert!(!body.contains("<img src=x onerror"), "{url}");
        }
    })
    .await;
}

#[tokio::test]
async fn comment_delete_through_other_post_url_is_404() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "a@test.dev", "active").await;
        let p1 = add_post(&pool, bid, me, "글1").await;
        let p2 = add_post(&pool, bid, me, "글2").await;
        let cid = crate::framework::dialect::insert_id(
            "INSERT INTO comments (post_id, user_id, content) VALUES (?, ?, 'x')",
        )
        .bind(p1)
        .bind(me)
        .fetch(&pool)
        .await
        .unwrap();
        login(&mut c, "a@test.dev").await;
        let r = c
            .post(&format!("/b/free/{p2}/comments/{cid}/delete"), &[])
            .await;
        assert_eq!(r.status, 404);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 1);
    })
    .await;
}

#[tokio::test]
async fn withdrawn_users_posts_do_not_expose_identity() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free").await;
        let me = add_user(&pool, "gone@test.dev", "active").await;
        let pid = add_post(&pool, bid, me, "남는 글").await;
        login(&mut c, "gone@test.dev").await;
        c.post("/me/withdraw", &[("password", PW)]).await;
        let body = c.fresh().get(&format!("/b/free/{pid}")).await.body;
        assert!(!body.contains("gone@test.dev"));
        assert!(!body.contains("tester"), "닉네임 익명화 안 됨");
    })
    .await;
}

/// 메일 없는 데스크톱 프로필(이슈 #101): 가입 → 운영자 승인 → 로그인. 메일 토큰은 만들지 않는다.
#[tokio::test]
async fn offline_signup_waits_for_admin_approval() {
    with_app_exclusive(|mut c, pool| async move {
        let _offline = crate::app::services::mailer::OfflineGuard::new();
        let form = c.get("/register").await.body;
        assert!(form.contains("운영자가 승인") && !form.contains("/verify-email/resend"));
        let answer = solve_captcha(&form);
        let r = c
            .post(
                "/register",
                &[
                    ("email", "new@test.dev"),
                    ("password", PW),
                    ("password_confirm", PW),
                    ("nickname", "새회원"),
                    ("captcha_answer", &answer),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/login"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM email_tokens").await, 0);

        let creds = [("email", "new@test.dev"), ("password", PW)];
        let r = c.post("/login", &creds).await;
        assert!(r.body.contains("운영자 승인을 기다리는"));
        assert!(!r.body.contains("/verify-email/resend"));

        // 운영자 승인 = 기존 회원 수정 화면의 상태 변경
        let admin = add_user(&pool, "root@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        c.post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
        let id = count(&pool, "SELECT id FROM users WHERE email = 'new@test.dev'").await;
        assert!(c
            .get(&format!("/admin/members/{id}/edit"))
            .await
            .body
            .contains("승인 대기"));
        c.post(
            &format!("/admin/members/{id}"),
            &[
                ("nickname", "새회원"),
                ("role", "member"),
                ("status", "active"),
            ],
        )
        .await;
        assert_eq!(c.post("/login", &creds).await.location(), Some("/"));
    })
    .await;
}

/// 메일이 필요한 화면은 보낸 척하지 않고 운영자 문의를 안내한다.
#[tokio::test]
async fn offline_mail_pages_do_not_pretend_to_send() {
    with_app_exclusive(|mut c, pool| async move {
        let _offline = crate::app::services::mailer::OfflineGuard::new();
        add_user(&pool, "m@test.dev", "active").await;
        add_user(&pool, "p@test.dev", "pending").await;
        assert!(c.get("/password/forgot").await.body.contains("운영자에게"));
        assert_eq!(
            c.get("/verify-email/resend").await.location(),
            Some("/login")
        );
        c.post("/password/forgot", &[("email", "m@test.dev")]).await;
        c.post("/verify-email/resend", &[("email", "p@test.dev")])
            .await;
        c.post("/newsletter/subscribe", &[("email", "x@test.dev")])
            .await;
        assert!(c
            .get("/newsletter")
            .await
            .body
            .contains("메일을 보낼 수 없어"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM email_tokens").await, 0);
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM newsletter_subscribers").await,
            0
        );
    })
    .await;
}
