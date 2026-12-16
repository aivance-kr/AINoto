//! 동적 페이지 테스트 (이슈 #153). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::with_app_exclusive;
use crate::app::services::page;
use crate::app::site_tests::{admin, Reset};
use crate::framework::db::DbPool;
use axum::http::StatusCode;

const BASE: &str = "/admin/pages";

fn fields<'a>(slug: &'a str, title: &'a str, content: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("slug", slug),
        ("title", title),
        ("content", content),
        ("enabled", "1"),
    ]
}

async fn count(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM pages")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn raw_insert(pool: &DbPool, slug: &str, content: &str, enabled: bool) {
    crate::framework::dialect::query(
        "INSERT INTO pages (slug, title, content, enabled) VALUES (?, '제목', ?, ?)",
    )
    .bind(slug)
    .bind(content)
    .bind(enabled)
    .execute(pool)
    .await
    .unwrap();
}

#[test]
fn validate_slug_rules() {
    for ok in ["about", "a-b-1", "ab", "-ab-"] {
        assert!(page::validate_slug(ok).is_ok(), "{ok}");
    }
    for bad in [
        "a", "A", "About", "회사", "a b", "a_b", "new", "edit", "admin", "api", "login", "logout",
        "register", "page", "",
    ] {
        assert!(page::validate_slug(bad).is_err(), "{bad:?} 가 통과했다");
    }
    assert!(page::validate_slug(&"a".repeat(100)).is_ok());
    assert!(page::validate_slug(&"a".repeat(101)).is_err());
}

#[test]
fn clean_content_sanitizes_and_rejects_empty() {
    let c = page::clean_content("<p>안녕</p><script>alert(1)</script>").unwrap();
    assert_eq!(c, "<p>안녕</p>");
    assert!(page::clean_content("<script>x</script>").is_err());
    assert!(page::clean_content("  <p> </p> ").is_err());
    assert!(page::validate_title("").is_err());
    assert!(page::validate_title(&"가".repeat(201)).is_err());
}

#[tokio::test]
async fn public_page_shows_sanitized_content() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        // 저장을 우회해 DB 에 오염된 본문이 있어도 렌더 시 한 번 더 걸러진다
        raw_insert(
            &pool,
            "dirty",
            "<p>안녕하세요</p><script>alert(1)</script>",
            true,
        )
        .await;
        let r = c.fresh().get("/page/dirty").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("안녕하세요"));
        assert!(!r.body.contains("<script>alert"), "{}", r.body);
        assert!(r.body.contains(r#"rel="canonical""#));
        // 운영자 저장 경로에서도 script 는 저장되지 않는다
        let mut a = admin(&c, &pool).await;
        let r = a
            .post(
                BASE,
                &fields("about", "소개", "<p>본문</p><script>alert(2)</script>"),
            )
            .await;
        assert_eq!(r.location(), Some(BASE));
        let stored: String = crate::framework::dialect::query_scalar(
            "SELECT content FROM pages WHERE slug = 'about'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!stored.contains("script"), "{stored}");
    })
    .await;
}

#[tokio::test]
async fn disabled_or_missing_page_is_404_and_counted() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        raw_insert(&pool, "hidden", "<p>비공개</p>", false).await;
        let mut v = c.fresh().with_ip("203.0.113.77");
        assert_eq!(v.get("/page/hidden").await.status, StatusCode::NOT_FOUND);
        for i in 1..=9 {
            let r = v.get(&format!("/page/none-{i}")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
        // 서로 다른 경로 10개의 404 는 자동 차단된다
        assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
    })
    .await;
}

#[tokio::test]
async fn slug_rules_in_admin_and_slug_change_with_redirect() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &fields("about", "소개", "<p>a</p>")).await;
        assert_eq!(count(&pool).await, 1);
        // 중복·예약어·형식 거부
        for slug in ["about", "new", "admin", "About", "한글", "a"] {
            a.post(BASE, &fields(slug, "t", "<p>x</p>")).await;
        }
        assert_eq!(count(&pool).await, 1);
        // 빈 본문 거부
        a.post(BASE, &fields("empty", "t", "<p> </p>")).await;
        assert_eq!(count(&pool).await, 1);
        // 슬러그 변경은 허용되고 옛 주소는 404
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM pages")
            .fetch_one(&pool)
            .await
            .unwrap();
        a.post(
            &format!("{BASE}/{id}"),
            &fields("company", "소개", "<p>a</p>"),
        )
        .await;
        let mut v = c.fresh();
        assert_eq!(v.get("/page/company").await.status, StatusCode::OK);
        assert_eq!(v.get("/page/about").await.status, StatusCode::NOT_FOUND);
        // 리다이렉트 화면에 등록하면 옛 주소가 새 주소로 간다
        a.post(
            "/admin/redirects",
            &[
                ("from_path", "/page/about"),
                ("to_path", "/page/company"),
                ("status_code", "301"),
            ],
        )
        .await;
        let r = c.fresh().get("/page/about").await;
        assert_eq!(r.status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(r.location(), Some("/page/company"));
        // 삭제
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(count(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn sitemap_includes_enabled_pages_only_and_refreshes() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let mut v = c.fresh();
        let first = v.get("/sitemap.xml").await.body; // 캐시에 올린다
        assert!(!first.contains("/page/"));
        a.post(BASE, &fields("about", "소개", "<p>a</p>")).await;
        let off = [
            ("slug", "draft"),
            ("title", "초안"),
            ("content", "<p>b</p>"),
        ];
        a.post(BASE, &off).await; // enabled 없음 = 비공개
        let sm = v.get("/sitemap.xml").await.body;
        assert!(sm.contains("/page/about</loc>"), "{sm}");
        assert!(!sm.contains("/page/draft"), "{sm}");
        let id: i64 =
            crate::framework::dialect::query_scalar("SELECT id FROM pages WHERE slug = 'about'")
                .fetch_one(&pool)
                .await
                .unwrap();
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert!(!v.get("/sitemap.xml").await.body.contains("/page/about"));
    })
    .await;
}

#[tokio::test]
async fn admin_page_screens_require_admin_and_editor_uploads_images() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        assert_eq!(c.get(BASE).await.location(), Some("/admin/login"));
        let r = c.post(BASE, &fields("x1", "t", "<p>x</p>")).await;
        assert_ne!(r.status, StatusCode::OK);
        assert_eq!(count(&pool).await, 0);
        let mut a = admin(&c, &pool).await;
        assert_eq!(a.get(BASE).await.status, StatusCode::OK);
        let new = a.get(&format!("{BASE}/new")).await;
        assert_eq!(new.status, StatusCode::OK);
        assert!(
            new.body.contains(r#"data-upload="/admin/pages/image""#),
            "{}",
            new.body
        );
        assert!(new.body.contains("tinymce"));
    })
    .await;
}

#[tokio::test]
async fn validation_error_keeps_what_the_operator_typed() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &fields("about", "소개", "<p>a</p>")).await;
        // 새 페이지: 슬러그 중복이어도 폼이 입력값과 오류를 그대로 보여준다
        let r = a
            .post(BASE, &fields("about", "긴 제목", "<p>오래 쓴 본문</p>"))
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        for want in [
            "이미 사용 중인 슬러그입니다.",
            "긴 제목",
            "오래 쓴 본문",
            r#"value="about""#,
            r#"action="/admin/pages""#,
        ] {
            assert!(r.body.contains(want), "{want}: {}", r.body);
        }
        // 수정: 같은 주소로 다시 저장할 수 있고 저장분은 그대로다
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM pages")
            .fetch_one(&pool)
            .await
            .unwrap();
        let r = a
            .post(
                &format!("{BASE}/{id}"),
                &fields("new", "바꾼 제목", "<p>고친 본문</p>"),
            )
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(r.body.contains("고친 본문"), "{}", r.body);
        assert!(r.body.contains(&format!(r#"action="/admin/pages/{id}""#)));
        assert_eq!(count(&pool).await, 1);
    })
    .await;
}

const DESIGNED: &str = r#"<style>.hero > p{color:#123}</style><div id="hero" class="hero" style="padding:8px"><p>본문</p></div>"#;

#[test]
fn style_only_content_is_empty_and_style_is_not_summarized() {
    assert!(page::clean_content("<style>p{color:red}</style>").is_err());
    let c = page::clean_content(DESIGNED).unwrap();
    assert_eq!(crate::app::services::post_write::make_summary(&c), "본문");
}

#[tokio::test]
async fn operator_design_survives_save_edit_and_public_render() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let r = a.post(BASE, &fields("about", "소개", DESIGNED)).await;
        assert_eq!(r.location(), Some(BASE));
        let (id, stored): (i64, String) =
            crate::framework::dialect::query_as("SELECT id, content FROM pages")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, DESIGNED);
        // 편집 화면에서 받은 본문을 그대로 다시 저장해도 변하지 않는다
        a.post(&format!("{BASE}/{id}"), &fields("about", "소개", &stored))
            .await;
        let again: String = crate::framework::dialect::query_scalar("SELECT content FROM pages")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(again, DESIGNED);
        let r = c.fresh().get("/page/about").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(DESIGNED), "{}", r.body);
        assert!(!r.body.contains(r#"content=".hero"#), "{}", r.body);
    })
    .await;
}
