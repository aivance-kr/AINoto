//! 댓글 스팸 방지 통합 테스트 (이슈 #122). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, solve_captcha, with_app, Client};
use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;

const PW: &str = "password123";
const SPAM: &str = "텔레그램으로 연락 주세요";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

/// 슬러그 `free` 게시판과 `owner` 의 글 하나
async fn add_post(pool: &DbPool, owner: i64) -> i64 {
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page) VALUES ('free', '자유', 10)",
    )
    .fetch(pool)
    .await
    .unwrap();
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, '제목', '<p>본문</p>', '본문')",
    )
    .bind(board as i64)
    .bind(owner)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn make_new(pool: &DbPool, id: i64) {
    crate::framework::dialect::query(&format!(
        "UPDATE users SET created_at = {UTC_NOW} WHERE id = ?"
    ))
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sql)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn comments(pool: &DbPool) -> i64 {
    count(pool, "SELECT COUNT(*) FROM comments").await
}

async fn comment_count(pool: &DbPool) -> i64 {
    count(
        pool,
        &format!(
            "SELECT CAST(SUM(comment_count) AS {}) FROM posts",
            crate::framework::dialect::SIGNED
        ),
    )
    .await
}

async fn status_of(pool: &DbPool, content: &str) -> (i64, String) {
    crate::framework::dialect::query_as("SELECT id, status FROM comments WHERE content = ?")
        .bind(content)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn honeypot_blocks_register_comment_and_write() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, uid).await;

        let answer = solve_captcha(&c.get("/register").await.body);
        c.post(
            "/register",
            &[
                ("email", "bot@test.dev"),
                ("password", PW),
                ("password_confirm", PW),
                ("nickname", "봇계정"),
                ("captcha_answer", &answer),
                ("website", "http://spam.test"),
            ],
        )
        .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 1);

        login(&mut c, "w@test.dev").await;
        let r = c
            .post(
                &format!("/b/free/{pid}/comments"),
                &[("content", "안녕"), ("website", "x")],
            )
            .await;
        // 성공한 것처럼 원래 페이지로
        assert_eq!(r.location(), Some(&format!("/b/free/{pid}#comments")[..]));
        assert_eq!(comments(&pool).await, 0);

        let r = c
            .post(
                "/b/free/write",
                &[("title", "스팸"), ("content", "<p>x</p>"), ("website", "x")],
            )
            .await;
        assert_eq!(r.location(), Some("/b/free"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 1);

        // 폼에 허니팟이 있다
        let r = c.get(&format!("/b/free/{pid}")).await;
        assert!(r.body.contains("name=\"website\""));
    })
    .await;
}

#[tokio::test]
async fn register_requires_captcha_and_keeps_input() {
    with_app(|mut c, pool| async move {
        c.get("/register").await;
        c.post(
            "/register",
            &[
                ("email", "a@test.dev"),
                ("password", PW),
                ("password_confirm", PW),
                ("nickname", "닉네임"),
                ("captcha_answer", "0"),
            ],
        )
        .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM users").await, 0);
        let r = c.get("/register").await;
        assert!(r.body.contains("자동가입 방지 답이 올바르지 않습니다."));
        assert!(r.body.contains("value=\"a@test.dev\""));
    })
    .await;
}

#[tokio::test]
async fn new_member_comment_captcha_is_single_use() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "n@test.dev", "active").await;
        make_new(&pool, uid).await;
        let pid = add_post(&pool, uid).await;
        login(&mut c, "n@test.dev").await;
        let path = format!("/b/free/{pid}/comments");

        c.get(&format!("/b/free/{pid}")).await;
        c.post(&path, &[("content", "오답"), ("captcha_answer", "0")])
            .await;
        c.post(&path, &[("content", "답 없음")]).await;
        assert_eq!(comments(&pool).await, 0);

        let answer = solve_captcha(&c.get(&format!("/b/free/{pid}")).await.body);
        let form = [("content", "정답"), ("captcha_answer", answer.as_str())];
        c.post(&path, &form).await;
        assert_eq!(comments(&pool).await, 1);
        // 같은 정답을 다시 내면 거부
        c.post(&path, &form).await;
        assert_eq!(comments(&pool).await, 1);
    })
    .await;
}

#[tokio::test]
async fn new_member_write_and_edit_need_captcha() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "n@test.dev", "active").await;
        make_new(&pool, uid).await;
        let pid = add_post(&pool, uid).await;
        login(&mut c, "n@test.dev").await;
        let posts = "SELECT COUNT(*) FROM posts";

        // 오답: 저장하지 않고 입력값을 유지한 폼을 다시 보여 준다
        c.get("/b/free/write").await;
        let r = c
            .post(
                "/b/free/write",
                &[
                    ("title", "새 글"),
                    ("content", "<p>x</p>"),
                    ("captcha_answer", "0"),
                ],
            )
            .await;
        assert!(r.body.contains("자동가입 방지 답이 올바르지 않습니다."));
        assert!(r.body.contains("value=\"새 글\""));
        assert_eq!(count(&pool, posts).await, 1);

        let answer = solve_captcha(&r.body);
        c.post(
            "/b/free/write",
            &[
                ("title", "새 글"),
                ("content", "<p>x</p>"),
                ("captcha_answer", &answer),
            ],
        )
        .await;
        assert_eq!(count(&pool, posts).await, 2);

        let edit = format!("/b/free/{pid}/edit");
        c.post(&edit, &[("title", "수정"), ("content", "<p>y</p>")])
            .await;
        let edited = "SELECT COUNT(*) FROM posts WHERE title = '수정'";
        assert_eq!(count(&pool, edited).await, 0);
        let answer = solve_captcha(&c.get(&edit).await.body);
        c.post(
            &edit,
            &[
                ("title", "수정"),
                ("content", "<p>y</p>"),
                ("captcha_answer", &answer),
            ],
        )
        .await;
        assert_eq!(count(&pool, edited).await, 1);
    })
    .await;
}

#[tokio::test]
async fn old_member_has_no_captcha() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, uid).await;
        login(&mut c, "w@test.dev").await;
        let r = c.get(&format!("/b/free/{pid}")).await;
        assert!(!r.body.contains("captcha_answer"));
        assert!(!c.get("/b/free/write").await.body.contains("captcha_answer"));
        c.post(&format!("/b/free/{pid}/comments"), &[("content", "안녕")])
            .await;
        assert_eq!(status_of(&pool, "안녕").await.1, "approved");
        assert_eq!(comment_count(&pool).await, 1);
    })
    .await;
}

#[tokio::test]
async fn suspicious_comment_waits_for_admin() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "w@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        let pid = add_post(&pool, uid).await;
        login(&mut c, "w@test.dev").await;
        let path = format!("/b/free/{pid}/comments");
        let links = "http://a.test http://b.test http://c.test";
        c.post(&path, &[("content", SPAM)]).await;
        c.post(&path, &[("content", links)]).await;

        let (spam_id, status) = status_of(&pool, SPAM).await;
        assert_eq!(status, "pending");
        let (link_id, status) = status_of(&pool, links).await;
        assert_eq!(status, "pending");
        assert_eq!(comment_count(&pool).await, 0);
        let r = c.get(&format!("/b/free/{pid}")).await;
        assert!(!r.body.contains(SPAM));
        assert!(r.body.contains("댓글 0"));

        // 일반 회원의 승인 시도는 운영자 로그인으로
        let approve = format!("/admin/comments/{spam_id}/approve");
        let r = c.post(&approve, &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(status_of(&pool, SPAM).await.1, "pending");

        let mut a = c.fresh();
        let r = a
            .post(
                "/admin/login",
                &[("email", "admin@test.dev"), ("password", PW)],
            )
            .await;
        assert_eq!(r.location(), Some("/admin"));
        let r = a.get("/admin/comments").await;
        assert!(r.body.contains(SPAM) && r.body.contains(links));

        a.post(&approve, &[]).await;
        assert_eq!(comment_count(&pool).await, 1);
        assert!(c.get(&format!("/b/free/{pid}")).await.body.contains(SPAM));
        assert!(a
            .get("/admin/comments?status=approved")
            .await
            .body
            .contains(SPAM));
        // 두 번 승인해도 한 번만 센다
        assert_eq!(a.post(&approve, &[]).await.status, 404);
        assert_eq!(comment_count(&pool).await, 1);

        a.post(&format!("/admin/comments/{link_id}/reject"), &[])
            .await;
        assert_eq!(comments(&pool).await, 1);
        assert_eq!(comment_count(&pool).await, 1);
        // 승인된 댓글은 거부 경로로 지울 수 없다
        let r = a
            .post(&format!("/admin/comments/{spam_id}/reject"), &[])
            .await;
        assert_eq!(r.status, 404);
        assert_eq!(comments(&pool).await, 1);
    })
    .await;
}

#[tokio::test]
async fn pending_comment_in_trash_never_touches_count() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, uid).await;
        login(&mut c, "w@test.dev").await;
        c.post(&format!("/b/free/{pid}/comments"), &[("content", "정상")])
            .await;
        c.post(&format!("/b/free/{pid}/comments"), &[("content", SPAM)])
            .await;
        let (id, _) = status_of(&pool, SPAM).await;
        assert_eq!(comment_count(&pool).await, 1);

        c.post(&format!("/b/free/{pid}/comments/{id}/delete"), &[])
            .await;
        assert_eq!(comment_count(&pool).await, 1);
        crate::app::services::comment::restore_comment(&pool, pid, id)
            .await
            .unwrap();
        assert_eq!(comment_count(&pool).await, 1);
        crate::app::services::comment::delete_comment(&pool, pid, id)
            .await
            .unwrap();
        assert_eq!(comment_count(&pool).await, 1);
    })
    .await;
}

#[tokio::test]
async fn comment_rate_limit_per_ip() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, uid).await;
        login(&mut c, "w@test.dev").await;
        let path = format!("/b/free/{pid}/comments");
        for i in 0..21 {
            c.post(&path, &[("content", &format!("댓글 {i}"))]).await;
        }
        assert_eq!(comments(&pool).await, 20);
    })
    .await;
}
