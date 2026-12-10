//! 댓글 통합 테스트 (이슈 #78, PRD B-09 / TRD §6.6). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn add_board(pool: &DbPool, slug: &str, perm_comment: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_comment) VALUES (?, ?, 10, ?)",
    )
    .bind(slug)
    .bind(format!("게시판-{slug}"))
    .bind(perm_comment)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn make_admin(pool: &DbPool, id: i64) {
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn add_post(pool: &DbPool, board_id: i64, user_id: i64) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, '제목', '<p>본문</p>', '본문')",
    )
    .bind(board_id)
    .bind(user_id)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_comment(pool: &DbPool, post_id: i64, user_id: i64, content: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO comments (post_id, user_id, content) VALUES (?, ?, ?)",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(content)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn comment_count(pool: &DbPool, post_id: i64) -> i32 {
    crate::framework::dialect::query_scalar("SELECT comment_count FROM posts WHERE id = ?")
        .bind(post_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn rows(pool: &DbPool, post_id: i64) -> i64 {
    crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM comments WHERE post_id = ? AND deleted_at IS NULL",
    )
    .bind(post_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn permission_matrix_for_writing() {
    with_app(|mut c, pool| async move {
        let member_board = add_board(&pool, "mem", "member").await;
        let admin_board = add_board(&pool, "adm", "admin").await;
        let author = add_user(&pool, "w@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;
        let pm = add_post(&pool, member_board, author).await;
        let pa = add_post(&pool, admin_board, author).await;

        // 비회원 → 로그인으로, 저장 안 됨
        let mut g = c.fresh();
        let r = g
            .post(&format!("/b/mem/{pm}/comments"), &[("content", "안녕")])
            .await;
        assert!(r.location().unwrap().starts_with("/login"));
        assert_eq!(rows(&pool, pm).await, 0);

        // 회원 → member 게시판 허용, admin 게시판 403
        login(&mut c, "w@test.dev").await;
        let r = c
            .post(&format!("/b/mem/{pm}/comments"), &[("content", "안녕")])
            .await;
        assert_eq!(r.location(), Some(&format!("/b/mem/{pm}#comments")[..]));
        assert_eq!(rows(&pool, pm).await, 1);
        let r = c
            .post(&format!("/b/adm/{pa}/comments"), &[("content", "안녕")])
            .await;
        assert_eq!(r.status, 403);
        assert_eq!(rows(&pool, pa).await, 0);

        // 운영자 → 둘 다 허용
        let mut a = c.fresh();
        login(&mut a, "admin@test.dev").await;
        a.post(&format!("/b/adm/{pa}/comments"), &[("content", "공지")])
            .await;
        a.post(&format!("/b/mem/{pm}/comments"), &[("content", "공지")])
            .await;
        assert_eq!(rows(&pool, pa).await, 1);
        assert_eq!(rows(&pool, pm).await, 2);
    })
    .await;
}

#[tokio::test]
async fn content_validation_and_plain_text_escape() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free", "member").await;
        let u = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, bid, u).await;
        login(&mut c, "w@test.dev").await;
        let path = format!("/b/free/{pid}/comments");

        // 빈 값·공백만·2001자는 저장 안 됨
        for bad in ["", "   \n ", &"가".repeat(2001)] {
            let r = c.post(&path, &[("content", bad)]).await;
            assert_eq!(r.location(), Some(&format!("/b/free/{pid}#comments")[..]));
        }
        assert_eq!(rows(&pool, pid).await, 0);
        assert_eq!(comment_count(&pool, pid).await, 0);

        // 경계: 2000자(한글) 저장, HTML 은 평문으로 이스케이프
        c.post(&path, &[("content", &"가".repeat(2000))]).await;
        c.post(&path, &[("content", "<script>alert(1)</script>")])
            .await;
        assert_eq!(rows(&pool, pid).await, 2);
        let r = c.get(&format!("/b/free/{pid}")).await;
        assert!(!r.body.contains("<script>alert(1)</script>"));
        assert!(r.body.contains("&lt;script&gt;"));
    })
    .await;
}

#[tokio::test]
async fn comment_count_stays_consistent() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free", "member").await;
        let u = add_user(&pool, "w@test.dev", "active").await;
        let pid = add_post(&pool, bid, u).await;
        login(&mut c, "w@test.dev").await;
        let path = format!("/b/free/{pid}/comments");

        c.post(&path, &[("content", "하나")]).await;
        c.post(&path, &[("content", "둘")]).await;
        assert_eq!(comment_count(&pool, pid).await, 2);
        assert_eq!(rows(&pool, pid).await, 2);

        let cid: i64 = crate::framework::dialect::query_scalar(
            "SELECT MIN(id) FROM comments WHERE post_id = ?",
        )
        .bind(pid)
        .fetch_one(&pool)
        .await
        .unwrap();
        let del = format!("{path}/{cid}/delete");
        let r = c.post(&del, &[]).await;
        assert_eq!(r.location(), Some(&format!("/b/free/{pid}#comments")[..]));
        assert_eq!(comment_count(&pool, pid).await, 1);
        assert_eq!(rows(&pool, pid).await, 1);

        // 같은 댓글을 다시 삭제해도 중복 감소 없음
        c.post(&del, &[]).await;
        assert_eq!(comment_count(&pool, pid).await, 1);
    })
    .await;
}

#[tokio::test]
async fn delete_only_author_or_admin() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free", "member").await;
        let author = add_user(&pool, "a@test.dev", "active").await;
        add_user(&pool, "b@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;
        let pid = add_post(&pool, bid, author).await;
        let c1 = add_comment(&pool, pid, author, "내 댓글").await;
        let c2 = add_comment(&pool, pid, author, "내 댓글2").await;
        crate::framework::dialect::query("UPDATE posts SET comment_count = 2 WHERE id = ?")
            .bind(pid)
            .execute(&pool)
            .await
            .unwrap();

        // 타인 → 403, 변경 없음
        login(&mut c, "b@test.dev").await;
        let r = c
            .post(&format!("/b/free/{pid}/comments/{c1}/delete"), &[])
            .await;
        assert_eq!(r.status, 403);
        assert_eq!(rows(&pool, pid).await, 2);
        assert_eq!(comment_count(&pool, pid).await, 2);

        // 비회원 → 로그인으로
        let mut g = c.fresh();
        let r = g
            .post(&format!("/b/free/{pid}/comments/{c1}/delete"), &[])
            .await;
        assert!(r.location().unwrap().starts_with("/login"));
        assert_eq!(rows(&pool, pid).await, 2);

        // 작성자 본인 → 삭제
        let mut me = c.fresh();
        login(&mut me, "a@test.dev").await;
        me.post(&format!("/b/free/{pid}/comments/{c1}/delete"), &[])
            .await;
        assert_eq!(rows(&pool, pid).await, 1);

        // 운영자 → 타인 댓글도 삭제
        let mut a = c.fresh();
        login(&mut a, "admin@test.dev").await;
        a.post(&format!("/b/free/{pid}/comments/{c2}/delete"), &[])
            .await;
        assert_eq!(rows(&pool, pid).await, 0);
        assert_eq!(comment_count(&pool, pid).await, 0);
    })
    .await;
}

#[tokio::test]
async fn other_post_or_board_is_404_and_csrf_required() {
    with_app(|mut c, pool| async move {
        let b1 = add_board(&pool, "one", "member").await;
        let b2 = add_board(&pool, "two", "member").await;
        let u = add_user(&pool, "w@test.dev", "active").await;
        let p1 = add_post(&pool, b1, u).await;
        let p2 = add_post(&pool, b2, u).await;
        add_comment(&pool, p1, u, "x").await;
        login(&mut c, "w@test.dev").await;

        // 다른 글 URL 로 댓글 삭제 시도 → 404, 보존
        let r = c
            .post(&format!("/b/one/{p2}/comments"), &[("content", "x")])
            .await;
        assert_eq!(r.status, 404);
        let c2 = add_comment(&pool, p2, u, "y").await;
        let r = c
            .post(&format!("/b/one/{p1}/comments/{c2}/delete"), &[])
            .await;
        assert_eq!(r.status, 404);
        assert_eq!(rows(&pool, p2).await, 1);

        // 상세 화면에 댓글 폼(CSRF) 포함
        let r = c.get(&format!("/b/one/{p1}")).await;
        assert!(r.body.contains("name=\"_csrf_token\""));
        assert!(r.body.contains("x"));
    })
    .await;
}
