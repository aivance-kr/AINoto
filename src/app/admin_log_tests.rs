//! 관리자 활동 로그 통합 테스트 (이슈 #123). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::admin_log;
use crate::framework::db::DbPool;

const PW: &str = "password123";
const ROOT: &str = "root@test.dev";

async fn add_admin(pool: &DbPool) -> i64 {
    let id = add_user(pool, ROOT, "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn setup_admin(c: &mut Client, pool: &DbPool) -> i64 {
    let id = add_admin(pool).await;
    let r = c
        .post("/admin/login", &[("email", ROOT), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    id
}

fn board_form(slug: &str) -> Vec<(&str, &str)> {
    vec![
        ("slug", slug),
        ("name", "자유"),
        ("description", "본문에만있는값"),
        ("skin", "list"),
        ("per_page", "15"),
        ("perm_list", "all"),
        ("perm_read", "all"),
        ("perm_write", "member"),
        ("perm_comment", "member"),
    ]
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn log_count(pool: &DbPool) -> i64 {
    count(pool, "SELECT COUNT(*) FROM admin_logs").await
}

#[tokio::test]
async fn admin_write_is_logged_without_query_or_body() {
    with_app(|mut c, pool| async move {
        let id = setup_admin(&mut c, &pool).await;
        let r = c
            .post("/admin/boards?token=secret", &board_form("free"))
            .await;
        assert_eq!(r.location(), Some("/admin/boards"));
        let rows: Vec<(i64, String, String, String, String)> = crate::framework::dialect::query_as(
            "SELECT admin_id, admin_email, method, path, ip_hash FROM admin_logs",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 1);
        let (admin_id, email, method, path, ip_hash) = &rows[0];
        assert_eq!(*admin_id, id);
        assert_eq!(email, ROOT);
        assert_eq!(method, "POST");
        assert_eq!(path, "/admin/boards");
        assert_eq!(ip_hash.len(), 64);
        assert!(ip_hash.chars().all(|c| c.is_ascii_hexdigit()));
    })
    .await;
}

#[tokio::test]
async fn reads_are_not_logged_and_screen_lists_writes() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        c.get("/admin/boards").await;
        c.get("/admin/logs").await;
        assert_eq!(log_count(&pool).await, 0);

        c.post("/admin/boards", &board_form("free")).await;
        let r = c.get("/admin/logs").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains(ROOT));
        assert!(r.body.contains("/admin/boards</td>"));
        assert!(r.body.contains(r#"href="/admin/logs""#));
        assert_eq!(log_count(&pool).await, 1);
    })
    .await;
}

#[tokio::test]
async fn screen_is_paged_newest_first() {
    with_app(|mut c, pool| async move {
        let id = setup_admin(&mut c, &pool).await;
        for i in 1..=21 {
            admin_log::record(&pool, id, ROOT, "POST", &format!("/admin/p{i:02}"), "h")
                .await
                .unwrap();
        }
        let first = c.get("/admin/logs").await.body;
        assert!(first.contains("/admin/p21") && !first.contains("/admin/p01"));
        let second = c.get("/admin/logs?page=2").await.body;
        assert!(second.contains("/admin/p01") && !second.contains("/admin/p21"));
    })
    .await;
}

#[tokio::test]
async fn guest_cannot_see_screen_or_leave_a_log() {
    with_app(|mut c, pool| async move {
        assert_eq!(c.get("/admin/logs").await.location(), Some("/admin/login"));
        // AdminFilter 가 먼저 막으므로 로그 필터까지 가지 않는다
        let r = c.post("/admin/boards", &board_form("free")).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(log_count(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn login_attempts_are_not_logged() {
    with_app(|mut c, pool| async move {
        add_admin(&pool).await;
        c.post(
            "/admin/login",
            &[("email", ROOT), ("password", "wrong-pass-1")],
        )
        .await;
        c.post("/admin/login", &[("email", ROOT), ("password", PW)])
            .await;
        // 로그인한 상태에서 다시 시도해도 남지 않는다
        c.post("/admin/login", &[("email", ROOT), ("password", PW)])
            .await;
        assert_eq!(log_count(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn failed_log_insert_does_not_block_the_write() {
    with_app(|mut c, pool| async move {
        let id = setup_admin(&mut c, &pool).await;
        crate::framework::dialect::query("DROP TABLE admin_logs")
            .execute(&pool)
            .await
            .unwrap();
        assert!(admin_log::record(&pool, id, ROOT, "POST", "/admin/x", "h")
            .await
            .is_err());
        let r = c.post("/admin/boards", &board_form("free")).await;
        assert_eq!(r.location(), Some("/admin/boards"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 1);
    })
    .await;
}

#[tokio::test]
async fn long_path_is_cut_instead_of_dropping_the_log() {
    with_app(|_, pool| async move {
        let path = format!("/admin/{}", "a".repeat(600));
        admin_log::record(&pool, 1, ROOT, "POST", &path, "h")
            .await
            .unwrap();
        assert_eq!(
            count(
                &pool,
                &format!(
                    "SELECT CAST(CHAR_LENGTH(path) AS {}) FROM admin_logs",
                    crate::framework::dialect::SIGNED
                )
            )
            .await,
            500
        );
    })
    .await;
}

#[tokio::test]
async fn purge_removes_only_logs_older_than_six_months() {
    with_app(|_, pool| async move {
        for path in ["/admin/old", "/admin/recent", "/admin/new"] {
            admin_log::record(&pool, 1, ROOT, "POST", path, "h")
                .await
                .unwrap();
        }
        for (path, months) in [("/admin/old", 7), ("/admin/recent", 5)] {
            crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
                "UPDATE admin_logs SET created_at = NOW() - {} WHERE path = ?",
                crate::framework::dialect::interval(&months.to_string(), "MONTH")
            )))
            .bind(path)
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_eq!(admin_log::purge_old(&pool).await.unwrap(), 1);
        assert_eq!(admin_log::purge_old(&pool).await.unwrap(), 0);
        assert_eq!(log_count(&pool).await, 2);
    })
    .await;
}
