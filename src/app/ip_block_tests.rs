//! IP 차단·스캐너 자동 차단 통합 테스트 (이슈 #125). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;
use crate::framework::dialect::{interval, UTC_NOW};
use axum::http::StatusCode;

const PW: &str = "password123";
const BASE: &str = "/admin/blocked-ips";
/// 테스트마다 서로 다른 클라이언트 IP(문서용 대역)
const SCANNER_IP: &str = "203.0.113.10";
const VISITOR_IP: &str = "203.0.113.20";
const ADMIN_IP: &str = "203.0.113.99";

async fn setup(pool: &DbPool) {
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    for slug in ["free", "wp-admin"] {
        crate::framework::dialect::query(
            "INSERT INTO boards (slug, name, per_page) VALUES (?, '게시판', 10)",
        )
        .bind(slug)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn admin(base: &Client) -> Client {
    let mut c = base.fresh().with_ip(ADMIN_IP);
    let r = c
        .post(
            "/admin/login",
            &[("email", "admin@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    c
}

async fn row(pool: &DbPool, ip: &str) -> Option<(String, bool)> {
    crate::framework::dialect::query_as::<(String, Option<chrono::DateTime<chrono::Utc>>)>(
        "SELECT reason, blocked_until FROM blocked_ips WHERE ip = ?",
    )
    .bind(ip)
    .fetch_optional(pool)
    .await
    .unwrap()
    .map(|(r, until)| (r, until.is_some()))
}

async fn block_id(pool: &DbPool, ip: &str) -> i64 {
    crate::framework::dialect::query_scalar("SELECT id FROM blocked_ips WHERE ip = ?")
        .bind(ip)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn scanner_path_blocks_ip_for_all_paths() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        for (i, path) in [
            "/wp-login.php",
            "/.env",
            "/wp-admin/",
            "/xmlrpc.php",
            "/x/.git/config",
        ]
        .into_iter()
        .enumerate()
        {
            let ip = format!("203.0.113.{}", 100 + i);
            let mut v = c.fresh().with_ip(&ip);
            let r = v.get(path).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
            assert_eq!(r.retry_after.as_deref(), Some("86400"));
            assert_eq!(
                row(&pool, &ip).await,
                Some(("scanner".into(), true)),
                "{path}"
            );
            // 이후에는 정상 경로도 막힌다
            let again = v.get("/").await;
            assert_eq!(again.status, StatusCode::FORBIDDEN);
            let left: i64 = again.retry_after.unwrap().parse().unwrap();
            assert!((86_000..=86_400).contains(&left), "{left}");
            assert_eq!(v.get("/b/free").await.status, StatusCode::FORBIDDEN);
        }
        // 다른 IP 는 영향 없다
        let mut other = c.fresh().with_ip(VISITOR_IP);
        assert_eq!(other.get("/").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn normal_paths_are_not_scanner() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip(VISITOR_IP);
        assert_eq!(v.get("/").await.status, StatusCode::OK);
        assert_eq!(v.get("/b/free").await.status, StatusCode::OK);
        // 슬러그가 wp-admin 인 정상 게시판은 첫 세그먼트가 `b` 라 걸리지 않는다
        assert_eq!(v.get("/b/wp-admin").await.status, StatusCode::OK);
        assert!(row(&pool, VISITOR_IP).await.is_none());
        let a = admin(&c).await;
        let mut a = a;
        assert_eq!(a.get("/admin").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn health_probes_pass_for_blocked_ip() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip(SCANNER_IP);
        assert_eq!(v.get("/wp-login.php").await.status, StatusCode::FORBIDDEN);
        assert_eq!(v.get("/healthz").await.status, StatusCode::OK);
        assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
    })
    .await;
}

#[tokio::test]
async fn manual_block_and_unblock_via_admin() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut a = admin(&c).await;
        let mut v = c.fresh().with_ip(VISITOR_IP);
        assert_eq!(v.get("/").await.status, StatusCode::OK);

        // 잘못된 IP 는 거부
        let r = a.post(BASE, &[("ip", "not-an-ip"), ("note", "")]).await;
        assert_eq!(r.location(), Some(BASE));
        assert!(row(&pool, "not-an-ip").await.is_none());

        // 수동 차단은 무기한
        let r = a.post(BASE, &[("ip", VISITOR_IP), ("note", "스팸")]).await;
        assert_eq!(r.location(), Some(BASE));
        assert_eq!(row(&pool, VISITOR_IP).await, Some(("manual".into(), false)));
        assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
        assert_eq!(v.get("/b/free").await.status, StatusCode::FORBIDDEN);
        assert_eq!(v.get("/healthz").await.status, StatusCode::OK);

        // 목록에 보인다
        let list = a.get(BASE).await;
        assert_eq!(list.status, StatusCode::OK);
        assert!(list.body.contains(VISITOR_IP) && list.body.contains("무기한"));

        // 해제하면 즉시 접근된다(캐시 무효화)
        let id = block_id(&pool, VISITOR_IP).await;
        let r = a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(r.location(), Some(BASE));
        assert!(row(&pool, VISITOR_IP).await.is_none());
        assert_eq!(v.get("/").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn blocked_ip_cannot_reach_admin_login() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip(SCANNER_IP);
        assert_eq!(v.get("/.env").await.status, StatusCode::FORBIDDEN);
        assert_eq!(v.get("/admin/login").await.status, StatusCode::FORBIDDEN);
        // 차단 화면은 운영자만
        let mut anon = c.fresh().with_ip(VISITOR_IP);
        let r = anon.get(BASE).await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn ten_distinct_app_404s_block_ip_but_nine_do_not() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip(VISITOR_IP);
        for i in 0..9 {
            let r = v.get(&format!("/b/free/{}", 9000 + i)).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
        // 9개 경로까지는 차단되지 않는다
        assert!(row(&pool, VISITOR_IP).await.is_none());
        assert_eq!(v.get("/").await.status, StatusCode::OK);
        // 10번째 서로 다른 경로의 404 자체는 그대로 404 이고, 이후부터 막힌다
        assert_eq!(v.get("/b/nope-board").await.status, StatusCode::NOT_FOUND);
        assert_eq!(
            row(&pool, VISITOR_IP).await,
            Some(("not_found".into(), true))
        );
        assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
        // 라우트 미매칭(catch-all) 404 도 서로 다른 경로 10개에서 차단한다(이슈 #243)
        let mut w = c.fresh().with_ip("203.0.113.30");
        for i in 0..9 {
            let r = w.get(&format!("/no/such/route/{i}")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
        assert!(row(&pool, "203.0.113.30").await.is_none());
        assert_eq!(
            w.get("/no/such/route/9").await.status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            row(&pool, "203.0.113.30").await,
            Some(("not_found".into(), true))
        );
        assert_eq!(w.get("/").await.status, StatusCode::FORBIDDEN);
        // 같은 미매칭 경로 반복과 favicon·robots 는 세지 않는다
        let mut x = c.fresh().with_ip("203.0.113.31");
        for _ in 0..15 {
            assert_eq!(x.get("/no/such/route").await.status, StatusCode::NOT_FOUND);
        }
        for p in [
            "/favicon.ico",
            "/robots.txt",
            "/apple-touch-icon.png",
            "/sitemap-1.xml",
            "/.well-known/x",
        ] {
            x.get(p).await;
        }
        assert!(row(&pool, "203.0.113.31").await.is_none());
    })
    .await;
}

#[tokio::test]
async fn same_path_and_asset_404s_do_not_block() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip("203.0.113.40");
        for _ in 0..15 {
            assert_eq!(v.get("/b/free/9999").await.status, StatusCode::NOT_FOUND);
        }
        for i in 0..15 {
            let r = v.get(&format!("/files/{}", 900_000 + i)).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
            let r = v.get(&format!("/img/{}", 900_000 + i)).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
        assert!(row(&pool, "203.0.113.40").await.is_none());
        assert_eq!(v.get("/").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn mapped_ipv6_manual_block_matches_ipv4() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        // 반대 방향(캐시 적재 전에 넣는다): DB 에 mapped 표기로 남은 행도 IPv4 접속을 막는다
        crate::framework::dialect::query(
            "INSERT INTO blocked_ips (ip, reason, note) VALUES ('::ffff:203.0.113.56', 'manual', '')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let mut a = admin(&c).await;
        let r = a
            .post(BASE, &[("ip", "::ffff:203.0.113.55"), ("note", "")])
            .await;
        assert_eq!(r.location(), Some(BASE));
        assert!(row(&pool, "203.0.113.55").await.is_some());
        assert!(row(&pool, "::ffff:203.0.113.55").await.is_none());
        let mut v = c.fresh().with_ip("203.0.113.55");
        assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
        let mut w = c.fresh().with_ip("203.0.113.56");
        assert_eq!(w.get("/").await.status, StatusCode::FORBIDDEN);
    })
    .await;
}

#[tokio::test]
async fn counter_past_limit_still_blocks_without_extending_expiry() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let cache = crate::framework::cache::Cache::memory();
        let ip = "203.0.113.60";
        // 임계값을 건너뛴 카운터(캐시 오류로 정확히 10 을 놓친 상황)
        cache.set(&format!("nf404:{ip}"), &12_i64, 3600).await.ok();
        let _ = &c;
        crate::app::services::ip_block::record_not_found(&cache, &pool, ip, "/x/1").await;
        assert_eq!(row(&pool, ip).await, Some(("not_found".into(), true)));
        let until = |pool: DbPool| async move {
            crate::framework::dialect::query_scalar::<chrono::DateTime<chrono::Utc>>(
                "SELECT blocked_until FROM blocked_ips WHERE ip = '203.0.113.60'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        let first = until(pool.clone()).await;
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        crate::app::services::ip_block::record_not_found(&cache, &pool, ip, "/x/2").await;
        assert_eq!(first, until(pool.clone()).await, "만료 시각이 연장됨");
    })
    .await;
}

#[tokio::test]
async fn expired_block_is_ignored() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut v = c.fresh().with_ip(SCANNER_IP);
        assert_eq!(v.get("/wp-login.php").await.status, StatusCode::FORBIDDEN);
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE blocked_ips SET blocked_until = {UTC_NOW} - {iv0} WHERE ip = ?",
            iv0 = interval("1", "HOUR")
        )))
        .bind(SCANNER_IP)
        .execute(&pool)
        .await
        .unwrap();
        // 캐시는 차단 직후 비워졌으므로 DB 의 만료 시각이 반영된다
        assert_eq!(v.get("/").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn blocked_requests_do_not_consume_rate_limit() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut a = admin(&c).await;
        let mut v = c.fresh().with_ip(VISITOR_IP);
        a.post(BASE, &[("ip", VISITOR_IP), ("note", "")]).await;
        // 기본 한도(분당 120)를 넘는 요청도 모두 403 이고 429 가 아니다
        for _ in 0..130 {
            assert_eq!(v.get("/").await.status, StatusCode::FORBIDDEN);
        }
        let id = block_id(&pool, VISITOR_IP).await;
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(v.get("/").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn auto_block_does_not_override_manual_permanent_block() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut a = admin(&c).await;
        a.post(BASE, &[("ip", SCANNER_IP), ("note", "")]).await;
        // 캐시가 비는 경우(만료 직후 등)를 흉내: 목록 캐시 TTL 안에서는 필터가 먼저 막으므로 서비스를 직접 호출한다
        let cache = crate::framework::cache::Cache::memory();
        crate::app::services::ip_block::block_ip(
            &cache,
            &pool,
            SCANNER_IP,
            crate::app::services::ip_block::Reason::Scanner,
            Some(24),
            None,
            "/wp-login.php",
        )
        .await
        .unwrap();
        assert_eq!(row(&pool, SCANNER_IP).await, Some(("manual".into(), false)));
    })
    .await;
}
