//! 검색·공유 메타 통합 테스트 (이슈 #129). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn add_board(pool: &DbPool, skin: &str, perm_read: &str) {
    crate::framework::dialect::query(
        "INSERT INTO boards (slug, name, description, per_page, perm_write, perm_read, skin) \
         VALUES (?, '게시판', '게시판 소개', 20, 'member', ?, ?)",
    )
    .bind(skin)
    .bind(perm_read)
    .bind(skin)
    .execute(pool)
    .await
    .unwrap();
}

async fn add_post(
    pool: &DbPool,
    user_id: i64,
    skin: &str,
    summary: &str,
    meta: Option<&str>,
) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, meta_description) \
         VALUES ((SELECT id FROM boards WHERE slug = ?), ?, '글제목', '<p>본문</p>', ?, ?)",
    )
    .bind(skin)
    .bind(user_id)
    .bind(summary)
    .bind(meta)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn login(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

#[tokio::test]
async fn post_head_has_meta_and_falls_back() {
    with_app(|mut c, pool| async move {
        let user = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "list", "all").await;
        let id = add_post(&pool, user, "list", "본문 요약", Some("글별 설명")).await;
        let url = format!("/b/list/{id}");

        let b = c.get(&url).await.body;
        assert!(b.contains(r#"<meta name="description" content="글별 설명">"#));
        assert!(b.contains(&format!(
            r#"<link rel="canonical" href="http://127.0.0.1:3000/b/list/{id}">"#
        )));
        assert!(b.contains(r#"<meta property="og:type" content="article">"#));
        assert!(b.contains(r#"<meta property="og:title" content="글제목">"#));
        assert!(b.contains(r#"<meta property="og:description" content="글별 설명">"#));
        assert!(b.contains(&format!(
            r#"<meta property="og:url" content="http://127.0.0.1:3000/b/list/{id}">"#
        )));
        assert!(b.contains("article:published_time"));
        assert!(!b.contains("noindex"));
        // 썸네일이 없는 공개 글은 서버 생성 OG 이미지(이슈 #131)
        assert!(b.contains(&format!(
            r#"<meta property="og:image" content="http://127.0.0.1:3000/og/{id}.png?v="#
        )));

        // 글별 설명을 비우면 summary, summary 도 비면 사이트 기본값(APP_NAME)
        crate::framework::dialect::query("UPDATE posts SET meta_description = NULL")
            .execute(&pool)
            .await
            .unwrap();
        assert!(c
            .get(&url)
            .await
            .body
            .contains(r#"<meta name="description" content="본문 요약">"#));
        crate::framework::dialect::query("UPDATE posts SET summary = ''")
            .execute(&pool)
            .await
            .unwrap();
        let b = c.get(&url).await.body;
        let site = crate::framework::config::AppConfig::get().app_name.clone();
        assert!(b.contains(&format!(r#"<meta name="description" content="{site}">"#)));
    })
    .await;
}

#[tokio::test]
async fn list_head_in_both_skins_and_noindex_on_search() {
    with_app(|mut c, pool| async move {
        for skin in ["list", "blog"] {
            add_board(&pool, skin, "all").await;
            let b = c.get(&format!("/b/{skin}")).await.body;
            assert!(
                b.contains(r#"<meta property="og:type" content="website">"#),
                "{skin}"
            );
            assert!(
                b.contains(r#"<meta property="og:title" content="게시판">"#),
                "{skin}"
            );
            assert!(
                b.contains(r#"<meta name="description" content="게시판 소개">"#),
                "{skin}"
            );
            assert!(
                b.contains(&format!(r#"href="http://127.0.0.1:3000/b/{skin}""#)),
                "{skin}"
            );
            assert!(!b.contains("noindex"), "{skin}");
            let s = c.get(&format!("/b/{skin}?q=abc")).await.body;
            assert!(
                s.contains(r#"<meta name="robots" content="noindex">"#),
                "{skin} 검색"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn private_board_post_is_noindex_and_home_has_og() {
    with_app(|c, pool| async move {
        let user = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "list", "member").await;
        let id = add_post(&pool, user, "list", "요약", None).await;
        let b = login(&c, "a@test.dev")
            .await
            .get(&format!("/b/list/{id}"))
            .await
            .body;
        assert!(b.contains(r#"<meta name="robots" content="noindex">"#));
        assert!(!b.contains("og:image"));

        let mut g = c.fresh();
        let h = g.get("/").await.body;
        assert!(h.contains(r#"<meta property="og:type" content="website">"#));
        assert!(!h.contains("noindex"));
    })
    .await;
}

#[tokio::test]
async fn author_can_save_edit_and_keep_meta_description() {
    with_app(|c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "list", "all").await;
        let meta = || async {
            crate::framework::dialect::query_scalar::<Option<String>>(
                "SELECT meta_description FROM posts",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let mut v = login(&c, "a@test.dev").await;
        assert!(v
            .get("/b/list/write")
            .await
            .body
            .contains(r#"name="meta_description""#));
        let base = [("title", "제목"), ("content", "<p>본문</p>")];
        let mut with = base.to_vec();
        with.push(("meta_description", " 검색   설명 "));
        v.post("/b/list/write", &with).await;
        assert_eq!(meta().await.as_deref(), Some("검색 설명"));

        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        let edit = format!("/b/list/{id}/edit");
        assert!(v.get(&edit).await.body.contains(r#"value="검색 설명""#));
        // 검색 설명 항목이 없는 폼(업로드 테마)으로 수정하면 유지된다
        v.post(&edit, &base).await;
        assert_eq!(meta().await.as_deref(), Some("검색 설명"));
        // 300자 초과는 거부, 저장값 그대로
        let long = "가".repeat(301);
        let mut bad = base.to_vec();
        bad.push(("meta_description", long.as_str()));
        v.post(&edit, &bad).await;
        assert_eq!(meta().await.as_deref(), Some("검색 설명"));
        // 빈 값으로 보내면 지워진다
        let mut empty = base.to_vec();
        empty.push(("meta_description", ""));
        v.post(&edit, &empty).await;
        assert_eq!(meta().await, None);
    })
    .await;
}
