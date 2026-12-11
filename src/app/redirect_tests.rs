//! 리다이렉트 관리 통합 테스트 (이슈 #139). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;
use axum::http::StatusCode;

const PW: &str = "password123";
const BASE: &str = "/admin/redirects";

async fn setup(pool: &DbPool) -> i64 {
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    crate::framework::dialect::query(
        "INSERT INTO boards (slug, name, per_page) VALUES ('free', '게시판', 10)",
    )
    .execute(pool)
    .await
    .unwrap();
    crate::framework::dialect::query_scalar("SELECT id FROM boards WHERE slug = 'free'")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn admin(base: &Client) -> Client {
    let mut c = base.fresh();
    let r = c
        .post(
            "/admin/login",
            &[("email", "admin@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    c
}

async fn count(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM redirects")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn add(pool: &DbPool, from: &str, to: &str, code: i16) {
    crate::app::services::redirect::insert(pool, from, to, code)
        .await
        .unwrap();
}

#[tokio::test]
async fn slug_change_redirects_old_board_and_post_urls() {
    with_app(|c, pool| async move {
        let board_id = setup(&pool).await;
        let mut a = admin(&c).await;
        let id = board_id.to_string();
        let r = a
            .post(
                &format!("/admin/boards/{id}"),
                &[
                    ("slug", "news"),
                    ("name", "게시판"),
                    ("description", ""),
                    ("skin", "list"),
                    ("per_page", "10"),
                    ("perm_list", "all"),
                    ("perm_read", "all"),
                    ("perm_write", "member"),
                    ("perm_comment", "member"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/admin/boards"));
        let mut v = c.fresh();
        let r = v.get("/b/free").await;
        assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.location(), Some("/b/news"));
        let r = v.get("/b/free/12").await;
        assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.location(), Some("/b/news/12"));
        assert_eq!(v.get("/b/news").await.status, StatusCode::OK);
        // 등록 안 된 슬러그는 그대로 404
        assert_eq!(v.get("/b/nothing").await.status, StatusCode::NOT_FOUND);
    })
    .await;
}

#[tokio::test]
async fn manual_redirect_works_and_validates() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut a = admin(&c).await;
        let r = a
            .post(
                BASE,
                &[
                    ("from_path", "/old-page"),
                    ("to_path", "/new-page"),
                    ("status_code", "302"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some(BASE));
        assert_eq!(count(&pool).await, 1);
        let mut v = c.fresh();
        let r = v.get("/old-page").await;
        assert_eq!(r.status, StatusCode::FOUND);
        assert_eq!(r.location(), Some("/new-page"));

        // 잘못된 입력은 저장되지 않는다
        for (f, t, s) in [
            ("/same", "/same", "301"),
            ("/x", "https://evil.example/", "301"),
            ("/x", "//evil.example/", "301"),
            ("/x", "/y", "307"),
            ("old", "/y", "301"),
            ("/old-page", "/other", "301"),
        ] {
            a.post(
                BASE,
                &[("from_path", f), ("to_path", t), ("status_code", s)],
            )
            .await;
            assert_eq!(count(&pool).await, 1, "{f} {t} {s}");
        }
        // 순환(A→B 가 있을 때 B→A)
        a.post(
            BASE,
            &[
                ("from_path", "/new-page"),
                ("to_path", "/old-page"),
                ("status_code", "301"),
            ],
        )
        .await;
        assert_eq!(count(&pool).await, 1);

        // 삭제하면 다시 404
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM redirects")
            .fetch_one(&pool)
            .await
            .unwrap();
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(count(&pool).await, 0);
        assert_eq!(v.get("/old-page").await.status, StatusCode::NOT_FOUND);
    })
    .await;
}

#[tokio::test]
async fn cycles_and_long_chains_stay_404() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        // DB 에 직접 심은 순환·긴 체인도 무한 이동이 되지 않는다
        add(&pool, "/a", "/b", 301).await;
        add(&pool, "/b", "/a", 301).await;
        add(&pool, "/c", "/d", 301).await;
        add(&pool, "/d", "/e", 301).await;
        add(&pool, "/e", "/f", 301).await;
        add(&pool, "/g", "/h", 301).await;
        add(&pool, "/h", "/i", 301).await;
        let mut v = c.fresh();
        assert_eq!(v.get("/a").await.status, StatusCode::NOT_FOUND);
        assert_eq!(v.get("/b").await.status, StatusCode::NOT_FOUND);
        assert_eq!(v.get("/c").await.status, StatusCode::NOT_FOUND);
        // 체인 1회는 따라간다
        let r = v.get("/g").await;
        assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.location(), Some("/i"));
    })
    .await;
}

#[tokio::test]
async fn db_error_keeps_404_and_admin_requires_login() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh();
        assert_ne!(v.get(BASE).await.status, StatusCode::OK);
        crate::framework::dialect::query("DROP TABLE redirects")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(v.get("/old-page").await.status, StatusCode::NOT_FOUND);
        assert_eq!(v.get("/b/gone").await.status, StatusCode::NOT_FOUND);
    })
    .await;
}
