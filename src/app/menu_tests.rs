//! GNB 메뉴 관리 테스트 (이슈 #153). DB 필요: login_tests.rs 와 같은 환경.
//! 메뉴는 전역 뷰 값으로 퍼지므로 `with_app_exclusive` 로 돌리고 끝에 전역 값을 지운다.

use crate::app::login_tests::with_app_exclusive;
use crate::app::services::menu;
use crate::app::site_tests::{admin, Reset};
use axum::http::StatusCode;

const BASE: &str = "/admin/menus";

fn add<'a>(label: &'a str, url: &'a str, order: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("label", label),
        ("url", url),
        ("sort_order", order),
        ("enabled", "1"),
    ]
}

async fn menu_count(pool: &crate::framework::db::DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM menus")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn menu_screens_require_admin() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        assert_eq!(c.get(BASE).await.location(), Some("/admin/login"));
        let r = c.post(BASE, &add("a", "/a", "1")).await;
        assert_ne!(r.status, StatusCode::OK);
        assert_eq!(menu_count(&pool).await, 0);
        let mut a = admin(&c, &pool).await;
        assert_eq!(a.get(BASE).await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn menus_follow_sort_order_and_hide_disabled() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &add("셋째메뉴", "/c", "3")).await;
        a.post(BASE, &add("첫째메뉴", "/a", "1")).await;
        let off = [("label", "숨김메뉴"), ("url", "/h"), ("sort_order", "2")];
        a.post(BASE, &off).await; // enabled 체크 없음 = 비활성
        assert_eq!(menu_count(&pool).await, 3);
        let body = c.fresh().get("/login").await.body;
        let (p1, p3) = (body.find("첫째메뉴"), body.find("셋째메뉴"));
        assert!(p1.is_some() && p3.is_some() && p1 < p3, "{body}");
        assert!(!body.contains("숨김메뉴"));
        assert!(
            !body.contains(r#"<a href="/">홈</a>"#),
            "메뉴가 있으면 홈 링크 대신 메뉴"
        );
    })
    .await;
}

#[tokio::test]
async fn no_enabled_menu_shows_home_link() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let _ = admin(&c, &pool).await;
        let body = c.fresh().get("/login").await.body;
        assert!(body.contains(r#"<a href="/">홈</a>"#), "{body}");
    })
    .await;
}

#[tokio::test]
async fn external_menu_opens_in_new_tab() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &add("외부", "https://a.test/x", "1")).await;
        a.post(BASE, &add("내부", "/about", "2")).await;
        let body = c.fresh().get("/login").await.body;
        assert!(
            body.contains(
                r#"<a href="https://a.test/x" target="_blank" rel="noopener noreferrer">외부"#
            ),
            "{body}"
        );
        assert!(body.contains(r#"<a href="/about">내부"#), "{body}");
    })
    .await;
}

#[tokio::test]
async fn invalid_url_and_label_are_rejected() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        for url in [
            "javascript:alert(1)",
            "//evil.test",
            "data:text/html,x",
            "/a?x=1",
        ] {
            a.post(BASE, &add("나쁨", url, "1")).await;
        }
        a.post(BASE, &add("", "/ok", "1")).await;
        a.post(BASE, &add(&"가".repeat(41), "/ok", "1")).await;
        assert_eq!(menu_count(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn max_twenty_menus() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        for i in 0..20 {
            menu::insert(&pool, &format!("m{i}"), "/a", i, true)
                .await
                .unwrap();
        }
        a.post(BASE, &add("스물한번째", "/z", "99")).await;
        assert_eq!(menu_count(&pool).await, 20);
        assert!(matches!(
            menu::insert(&pool, "x", "/a", 0, true).await,
            Err(menu::MenuError::TooMany)
        ));
    })
    .await;
}

#[tokio::test]
async fn edit_and_delete_reflect_immediately() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &add("원래이름", "/a", "1")).await;
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM menus")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            a.get(&format!("{BASE}/{id}/edit")).await.status,
            StatusCode::OK
        );
        a.post(&format!("{BASE}/{id}"), &add("바뀐이름", "/b", "1"))
            .await;
        let body = c.fresh().get("/login").await.body;
        assert!(
            body.contains("바뀐이름") && !body.contains("원래이름"),
            "{body}"
        );
        // 비활성으로 바꾸면 사라진다
        a.post(
            &format!("{BASE}/{id}"),
            &[("label", "바뀐이름"), ("url", "/b"), ("sort_order", "1")],
        )
        .await;
        assert!(!c.fresh().get("/login").await.body.contains("바뀐이름"));
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(menu_count(&pool).await, 0);
        assert_eq!(
            a.get(&format!("{BASE}/{id}/edit")).await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}
