//! sitemap.xml · robots.txt · RSS 통합 테스트 (이슈 #130). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app};
use crate::framework::db::DbPool;

async fn add_board(pool: &DbPool, slug: &str, perm_list: &str, perm_read: &str) {
    crate::framework::dialect::query(
        "INSERT INTO boards (slug, name, per_page, perm_write, perm_list, perm_read, skin) \
         VALUES (?, ?, 20, 'member', ?, ?, 'list')",
    )
    .bind(slug)
    .bind(format!("{slug}-게시판"))
    .bind(perm_list)
    .bind(perm_read)
    .execute(pool)
    .await
    .unwrap();
}

async fn add_post(pool: &DbPool, user_id: i64, slug: &str, title: &str, extra: &str) -> i64 {
    let sql = format!(
        "INSERT INTO posts (board_id, user_id, title, content, summary{}) \
         VALUES ((SELECT id FROM boards WHERE slug = ?), ?, ?, '<p>본문</p>', '요약'{})",
        if extra.is_empty() { "" } else { ", is_secret" },
        if extra.is_empty() { "" } else { ", TRUE" },
    );
    crate::framework::dialect::insert_id(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(slug)
        .bind(user_id)
        .bind(title)
        .fetch(pool)
        .await
        .unwrap() as i64
}

#[tokio::test]
async fn only_public_posts_appear_in_sitemap_and_feed() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        add_board(&pool, "members", "all", "member").await;
        add_board(&pool, "hidden", "member", "member").await;
        let ok = add_post(&pool, u, "open", "공개글", "").await;
        let secret = add_post(&pool, u, "open", "비밀글", "secret").await;
        let trashed = add_post(&pool, u, "open", "삭제글", "").await;
        crate::framework::dialect::query(
            "UPDATE posts SET deleted_at = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(trashed)
        .execute(&pool)
        .await
        .unwrap();
        let m = add_post(&pool, u, "members", "회원글", "").await;
        let h = add_post(&pool, u, "hidden", "숨김글", "").await;

        let sm = c.get("/sitemap.xml").await;
        assert_eq!(sm.status, 200);
        assert!(sm
            .content_type
            .as_deref()
            .unwrap()
            .starts_with("application/xml"));
        assert!(sm.body.contains("<loc>http://127.0.0.1:3000/b/open</loc>"));
        assert!(sm
            .body
            .contains(&format!("<loc>http://127.0.0.1:3000/b/open/{ok}</loc>")));
        for id in [secret, trashed, m, h] {
            assert!(
                !sm.body.contains(&format!("/{id}</loc>")),
                "비공개 글 {id} 노출"
            );
        }
        assert!(!sm.body.contains("/b/members") && !sm.body.contains("/b/hidden"));

        let feed = c.get("/feed").await;
        assert_eq!(feed.status, 200);
        assert!(feed
            .content_type
            .as_deref()
            .unwrap()
            .starts_with("application/rss+xml"));
        assert!(feed.body.contains("<title>공개글</title>"));
        for t in ["비밀글", "삭제글", "회원글", "숨김글"] {
            assert!(!feed.body.contains(t), "{t} 노출");
        }

        let robots = c.get("/robots.txt").await;
        assert!(robots.body.contains("Disallow: /me/"));
        assert!(!robots.body.contains("/admin"));
        assert!(robots
            .body
            .contains("Sitemap: http://127.0.0.1:3000/sitemap.xml"));
    })
    .await;
}

#[tokio::test]
async fn feed_is_capped_at_50_and_cache_is_busted_on_write() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        for i in 0..52 {
            add_post(&pool, u, "open", &format!("글{i}"), "").await;
        }
        let feed = c.get("/feed").await;
        assert_eq!(feed.body.matches("<item>").count(), 50);

        // 캐시 적중: DB 에 직접 넣은 글은 TTL 안에서는 안 보인다
        let late = add_post(&pool, u, "open", "새글", "").await;
        assert!(!c.get("/feed").await.body.contains("새글"));

        // 글 작성 후 무효화
        let mut w = c.fresh();
        let r = w
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "password123")],
            )
            .await;
        assert_eq!(r.location(), Some("/"));
        let r = w
            .post(
                "/b/open/write",
                &[("title", "작성글"), ("content", "<p>내용입니다</p>")],
            )
            .await;
        assert!(r.location().is_some(), "작성 실패: {}", r.body);
        let feed = c.get("/feed").await.body;
        assert!(feed.contains("작성글") && feed.contains("새글"));
        assert!(c
            .get("/sitemap.xml")
            .await
            .body
            .contains(&format!("/{late}</loc>")));
    })
    .await;
}

#[tokio::test]
async fn llms_txt_has_only_public_boards_and_posts() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        add_board(&pool, "members", "all", "member").await;
        add_board(&pool, "hidden", "member", "member").await;
        crate::framework::dialect::query(
            "UPDATE boards SET description = '공개 게시판 소개' WHERE slug = 'open'",
        )
        .execute(&pool)
        .await
        .unwrap();
        let ok = add_post(&pool, u, "open", "공개글", "").await;
        add_post(&pool, u, "open", "비밀글", "secret").await;
        let trashed = add_post(&pool, u, "open", "삭제글", "").await;
        crate::framework::dialect::query(
            "UPDATE posts SET deleted_at = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(trashed)
        .execute(&pool)
        .await
        .unwrap();
        add_post(&pool, u, "members", "회원글", "").await;
        add_post(&pool, u, "hidden", "숨김글", "").await;

        let r = c.get("/llms.txt").await;
        assert_eq!(r.status, 200);
        assert!(r
            .content_type
            .as_deref()
            .unwrap()
            .starts_with("text/plain; charset=utf-8"));
        assert!(r
            .body
            .contains("open-게시판: 공개 게시판 소개 — http://127.0.0.1:3000/b/open"));
        assert!(r.body.contains(&format!(
            "[공개글](http://127.0.0.1:3000/b/open/{ok}) — 요약"
        )));
        for t in ["비밀글", "삭제글", "회원글", "숨김글", "members", "hidden"] {
            assert!(!r.body.contains(t), "{t} 노출");
        }
    })
    .await;
}

#[tokio::test]
async fn llms_txt_caps_posts_and_cache_is_busted_on_write() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        for i in 0..52 {
            add_post(&pool, u, "open", &format!("글{i}"), "").await;
        }
        let body = c.get("/llms.txt").await.body;
        assert_eq!(body.matches("](http://").count(), 50);

        add_post(&pool, u, "open", "새글", "").await;
        assert!(!c.get("/llms.txt").await.body.contains("새글"));

        let mut w = c.fresh();
        let r = w
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "password123")],
            )
            .await;
        assert_eq!(r.location(), Some("/"));
        let r = w
            .post(
                "/b/open/write",
                &[("title", "작성글"), ("content", "<p>내용입니다</p>")],
            )
            .await;
        assert!(r.location().is_some(), "작성 실패: {}", r.body);
        let body = c.get("/llms.txt").await.body;
        assert!(body.contains("작성글") && body.contains("새글"));
    })
    .await;
}
