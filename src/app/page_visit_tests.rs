//! 방문 통계 통합 테스트 (이슈 #140). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::page_visit;
use crate::framework::db::DbPool;
use axum::http::StatusCode;
use chrono::{Duration, Utc};

const PW: &str = "password123";

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn admin(base: &Client, pool: &DbPool) -> Client {
    let id = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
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

#[tokio::test]
async fn same_ip_same_page_counts_once_per_day() {
    with_app(|c, pool| async move {
        let mut c = c.with_ip("203.0.113.7");
        for _ in 0..5 {
            c.get("/login?next=1").await;
        }
        c.get("/register").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 2);
        // 쿼리스트링은 경로에 넣지 않는다
        let paths: Vec<String> =
            crate::framework::dialect::query_scalar("SELECT path FROM page_visits ORDER BY path")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(paths, vec!["/login", "/register"]);
        // 다른 IP 는 따로 센다
        let mut other = c.fresh().with_ip("203.0.113.8");
        other.get("/login").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 3);
        // 다른 날짜는 따로 센다
        let tomorrow = Utc::now() + Duration::days(1);
        let ok = page_visit::record(&pool, "/login", None, "203.0.113.7", "s", tomorrow).await;
        assert!(ok.unwrap());
    })
    .await;
}

#[tokio::test]
async fn raw_ip_is_never_stored() {
    with_app(|c, pool| async move {
        let mut c = c.with_ip("203.0.113.7");
        c.get("/login").await;
        let (hash, ref_col): (String, Option<String>) =
            crate::framework::dialect::query_as("SELECT ip_hash, referrer FROM page_visits")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(hash.len(), 64);
        assert!(!hash.contains("203.0.113.7"));
        assert_eq!(ref_col, None);
    })
    .await;
}

#[tokio::test]
async fn skipped_paths_and_methods_are_not_recorded() {
    with_app(|c, pool| async move {
        let mut c = c.with_ip("203.0.113.7");
        c.get("/public/css/style.css").await;
        c.get("/admin/login").await;
        c.get("/api/v1/boards").await;
        // POST 는 방문이 아니다(`post()` 는 CSRF 토큰용 GET 이 끼므로 쓰지 않는다)
        c.post_no_csrf("/login").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 0);
    })
    .await;
}

#[tokio::test]
async fn external_referrer_keeps_host_and_path_only() {
    with_app(|c, pool| async move {
        let mut c = c.with_ip("203.0.113.7");
        c.get_with_referer("/login", "https://Search.Example.com/q/abc?token=secret#x")
            .await;
        let mut d = c.fresh().with_ip("203.0.113.9");
        // 자기 사이트(APP_BASE_URL 호스트)에서 온 요청은 NULL
        let own = crate::app::services::seo::site_base_url();
        d.get_with_referer("/login", &format!("{own}/register"))
            .await;
        let rows: Vec<Option<String>> =
            crate::framework::dialect::query_scalar("SELECT referrer FROM page_visits ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![Some("Search.Example.com/q/abc".to_string()), None]
        );
    })
    .await;
}

#[tokio::test]
async fn collection_failure_does_not_break_the_page() {
    with_app(|c, pool| async move {
        crate::framework::dialect::query("DROP TABLE page_visits")
            .execute(&pool)
            .await
            .unwrap();
        let mut c = c.with_ip("203.0.113.7");
        assert_eq!(c.get("/login").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn purge_removes_only_rows_older_than_90_days() {
    with_app(|_c, pool| async move {
        let now = Utc::now();
        let old = now - Duration::days(page_visit::RETENTION_DAYS + 2);
        let edge = now - Duration::days(page_visit::RETENTION_DAYS - 2);
        page_visit::record(&pool, "/old", None, "1.1.1.1", "s", old)
            .await
            .unwrap();
        page_visit::record(&pool, "/edge", None, "1.1.1.1", "s", edge)
            .await
            .unwrap();
        page_visit::record(&pool, "/new", None, "1.1.1.1", "s", now)
            .await
            .unwrap();
        let today = crate::app::services::view_count::seoul_today(now);
        assert_eq!(page_visit::purge_old(&pool, today).await.unwrap(), 1);
        assert_eq!(page_visit::purge_old(&pool, today).await.unwrap(), 0);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 2);
    })
    .await;
}

#[tokio::test]
async fn stats_page_is_admin_only_and_shows_three_sections() {
    with_app(|c, pool| async move {
        let mut anon = c.fresh().with_ip("203.0.113.1");
        let r = anon.get("/admin/stats").await;
        assert_ne!(r.status, StatusCode::OK);
        assert!(!r.body.contains("인기 페이지"));

        let now = Utc::now();
        let d10 = now - Duration::days(10);
        let d40 = now - Duration::days(40);
        for (path, rf, ip, when) in [
            ("/hot", Some("a.com/x"), "1.1.1.1", now),
            ("/hot", Some("A.com/y"), "1.1.1.2", now),
            ("/cold", None, "1.1.1.1", d10),
            ("/ancient", Some("z.com"), "1.1.1.1", d40),
        ] {
            page_visit::record(&pool, path, rf, ip, "s", when)
                .await
                .unwrap();
        }
        let mut a = admin(&c, &pool).await;
        let r = a.get("/admin/stats").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("/hot") && r.body.contains("/cold"));
        assert!(!r.body.contains("/ancient"), "30일 밖은 제외");
        assert!(r.body.contains("a.com") && !r.body.contains("z.com"));

        // 7일로 줄이면 10일 전 기록이 빠지고, 90일로 늘리면 40일 전 기록이 들어온다
        let r = a.get("/admin/stats?days=7").await;
        assert!(r.body.contains("/hot") && !r.body.contains("/cold"));
        let r = a.get("/admin/stats?days=90").await;
        assert!(r.body.contains("/ancient") && r.body.contains("z.com"));
        // 허용 값 밖은 30일
        let r = a.get("/admin/stats?days=15").await;
        assert!(r.body.contains("/cold") && !r.body.contains("/ancient"));
    })
    .await;
}

#[tokio::test]
async fn exit_page_is_last_seen_and_rows_do_not_grow() {
    with_app(|c, pool| async move {
        let t0 = Utc::now() - Duration::minutes(10);
        let t = |m| t0 + Duration::minutes(m);
        assert!(page_visit::record(&pool, "/a", None, "1.1.1.1", "s", t(0))
            .await
            .unwrap());
        assert!(page_visit::record(&pool, "/b", None, "1.1.1.1", "s", t(1))
            .await
            .unwrap());
        // A 재방문: 신규 행 없음, last_seen_at 만 갱신
        assert!(!page_visit::record(&pool, "/a", None, "1.1.1.1", "s", t(2))
            .await
            .unwrap());
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 2);
        // 다른 방문자는 따로 센다
        page_visit::record(&pool, "/b", None, "2.2.2.2", "s", t(3))
            .await
            .unwrap();
        // /p/ 토큰 경로는 수집되지 않는다
        let mut cl = c.with_ip("203.0.113.9");
        cl.get("/p/abcdef0123456789").await;
        let today = crate::app::services::view_count::seoul_today(Utc::now());
        let exits = page_visit::top_exits(&pool, today, 7).await.unwrap();
        let got: Vec<(String, i64)> = exits.into_iter().map(|p| (p.path, p.visits)).collect();
        assert_eq!(got, vec![("/a".to_string(), 1), ("/b".to_string(), 1)]);
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM page_visits WHERE path LIKE '/p/%'"
            )
            .await,
            0
        );
    })
    .await;
}

#[tokio::test]
async fn stats_page_shows_exit_section() {
    with_app(|c, pool| async move {
        page_visit::record(&pool, "/exit-here", None, "1.1.1.1", "s", Utc::now())
            .await
            .unwrap();
        let mut a = admin(&c, &pool).await;
        let r = a.get("/admin/stats").await;
        assert!(r.body.contains("이탈 페이지") && r.body.contains("/exit-here"));
    })
    .await;
}

#[tokio::test]
async fn not_found_paths_are_not_counted_as_visits() {
    with_app(|c, pool| async move {
        let mut v = c.with_ip("203.0.113.9");
        // 라우트 미매칭(catch-all) 404 와 앱 코드 404(없는 게시판)
        assert_eq!(v.get("/en/").await.status, StatusCode::NOT_FOUND);
        assert_eq!(
            v.get("/b/no-such-board").await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 0);
        // 정상 페이지는 그대로 센다
        assert_eq!(v.get("/").await.status, StatusCode::OK);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM page_visits").await, 1);
    })
    .await;
}

#[tokio::test]
async fn stats_page_title_has_no_body_html() {
    with_app(|c, pool| async move {
        let mut a = admin(&c, &pool).await;
        let r = a.get("/admin/stats").await;
        assert_eq!(r.status, StatusCode::OK);
        let start = r.body.find("<title>").unwrap() + "<title>".len();
        let end = r.body.find("</title>").unwrap();
        let title = &r.body[start..end];
        assert!(!title.contains('<'), "title: {title}");
        assert!(!title.contains("이탈 페이지"), "title: {title}");
        assert_eq!(r.body.matches("이탈 페이지 (상위 20)").count(), 1);
    })
    .await;
}
