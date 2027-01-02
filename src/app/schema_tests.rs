//! 마이그레이션·모델 통합 테스트 (MySQL·MariaDB·PostgreSQL).
//! 실행: `TEST_DATABASE_URL=mysql://user:pw@127.0.0.1:3306/aileno_test cargo test -p ainoto`
//! (PostgreSQL 빌드는 `postgres://…` 와 `--no-default-features --features postgres`)
//! SQLite 빌드(`--no-default-features --features sqlite`)는 서버도 `TEST_DATABASE_URL` 도 필요 없다.
//! 미설정이면 로컬에서는 건너뛰고 CI 에서는 실패한다. DB 이름은 `_test` 로 끝나야 한다.
//! 테스트마다 임시 스키마를 만들었다가 지운다.

use crate::app::{database::seeds::admin_seeder, models::*};
use crate::framework::db::DbPool;
use crate::framework::db::Model;
use crate::framework::dialect::utc_after;
use sqlx::migrate::Migrator;
#[cfg(feature = "mysql")]
use sqlx::mysql::MySqlConnectOptions as ConnectOptions;
#[cfg(not(feature = "sqlite"))]
use sqlx::pool::PoolOptions;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgConnectOptions as ConnectOptions;
#[cfg(not(feature = "sqlite"))]
use std::str::FromStr;

#[cfg(feature = "mysql")]
pub(crate) static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
#[cfg(feature = "postgres")]
pub(crate) static MIGRATOR: Migrator = sqlx::migrate!("./migrations-postgres");
#[cfg(feature = "sqlite")]
pub(crate) static MIGRATOR: Migrator = sqlx::migrate!("./migrations-sqlite");

/// 테스트마다 만드는 임시 DB 의 생성·삭제 SQL.
#[cfg(feature = "mysql")]
fn create_db_sql(name: &str) -> String {
    format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4")
}
#[cfg(feature = "mysql")]
fn drop_db_sql(name: &str) -> String {
    format!("DROP DATABASE `{name}`")
}
#[cfg(feature = "postgres")]
fn create_db_sql(name: &str) -> String {
    format!("CREATE DATABASE \"{name}\"")
}
// WITH (FORCE)(PostgreSQL 13+): 앱 상태가 쥔 풀 복제본이 연결을 열어 두면 그냥 DROP 은 연결이
// 사라지기를 몇 초 기다리다 실패해 DB 가 남는다(테스트당 수 초 지연 + 임시 DB 누수).
#[cfg(feature = "postgres")]
fn drop_db_sql(name: &str) -> String {
    format!("DROP DATABASE \"{name}\" WITH (FORCE)")
}

/// 테스트마다 임시 파일 DB 를 만들어 `body` 를 실행하고 항상 지운다.
/// 앱과 같은 연결 설정(WAL·외래 키·잠금 대기)을 쓰려고 프레임워크의 `connect` 로 연다.
#[cfg(feature = "sqlite")]
pub(crate) async fn with_schema<F, Fut>(body: F)
where
    F: FnOnce(DbPool) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let dir = std::env::temp_dir().join(format!("ainoto_test_{}", uuid_like()));
    let url = format!("sqlite://{}", dir.join("test.db").display());
    let pool = crate::framework::db::connect(&url, 2).await.unwrap();

    let result = tokio::spawn(body(pool.clone())).await;
    let bad = if result.is_ok() {
        rfc3339_columns(&pool).await
    } else {
        Vec::new()
    };

    pool.close().await;
    std::fs::remove_dir_all(&dir).ok();
    result.unwrap();
    assert!(
        bad.is_empty(),
        "시각이 RFC 3339 문자열로 저장됐습니다(db_time 을 거쳐 바인딩하세요): {bad:?}"
    );
}

/// `T` 가 든 시각이 저장된 `표.컬럼` 목록. 오류 없이 대소 비교만 어긋나므로 모든 테스트에서 확인한다.
#[cfg(feature = "sqlite")]
async fn rfc3339_columns(pool: &DbPool) -> Vec<String> {
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.name, c.name FROM sqlite_master m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table' AND m.name NOT LIKE '!_%' ESCAPE '!' AND c.type = 'TIMESTAMP'",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut bad = Vec::new();
    for (table, column) in columns {
        let sql = format!("SELECT COUNT(*) FROM `{table}` WHERE `{column}` LIKE '%T%'");
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap();
        if n > 0 {
            bad.push(format!("{table}.{column}"));
        }
    }
    bad
}

/// 임시 스키마에서 `body` 를 실행하고 항상 스키마를 정리한다. 설정이 없으면 건너뛴다.
#[cfg(not(feature = "sqlite"))]
pub(crate) async fn with_schema<F, Fut>(body: F)
where
    F: FnOnce(DbPool) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        assert!(
            std::env::var("CI").is_err(),
            "CI에서는 TEST_DATABASE_URL이 필요합니다."
        );
        eprintln!("⏭️  TEST_DATABASE_URL 미설정 → DB 테스트 건너뜀");
        return;
    };
    let options = ConnectOptions::from_str(&url).expect("TEST_DATABASE_URL 형식 오류");
    let base = options.get_database().expect("DB 이름 필요").to_string();
    assert!(
        base.ends_with("_test"),
        "TEST_DATABASE_URL 의 DB 이름은 '_test' 로 끝나야 합니다: '{base}'"
    );
    let schema = format!("{base}_{}", uuid_like());
    let admin = DbPool::connect_with(options.clone()).await.unwrap();
    crate::framework::dialect::query(sqlx::AssertSqlSafe(create_db_sql(&schema)))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PoolOptions::<crate::framework::db::Db>::new()
        .max_connections(2)
        .connect_with(options.database(&schema))
        .await
        .unwrap();

    let result = tokio::spawn(body(pool.clone())).await;

    pool.close().await;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(drop_db_sql(&schema)))
        .execute(&admin)
        .await
        .ok();
    admin.close().await;
    result.unwrap();
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // 병렬 테스트에서 시각이 겹쳐도 스키마명이 충돌하지 않도록 카운터를 섞는다
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{:x}{:x}{:x}", n, std::process::id(), seq)
}

#[cfg(feature = "mysql")]
const TABLES_SQL: &str = "SELECT CAST(TABLE_NAME AS CHAR) FROM information_schema.TABLES \
     WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME <> '_sqlx_migrations'";
#[cfg(feature = "postgres")]
const TABLES_SQL: &str = "SELECT CAST(table_name AS TEXT) FROM information_schema.tables \
     WHERE table_schema = current_schema() AND table_name <> '_sqlx_migrations'";
#[cfg(feature = "sqlite")]
const TABLES_SQL: &str = "SELECT name FROM sqlite_master WHERE type = 'table' \
     AND name <> '_sqlx_migrations' AND name NOT LIKE 'sqlite!_%' ESCAPE '!'";

async fn tables(pool: &DbPool) -> Vec<String> {
    let rows: Vec<(String,)> = crate::framework::dialect::query_as(TABLES_SQL)
        .fetch_all(pool)
        .await
        .unwrap();
    // 정렬은 DB 콜레이션(MySQL·MariaDB 가 `_` 순서를 달리 둔다)에 맡기지 않고 바이트 순으로 한다
    let mut names: Vec<String> = rows.into_iter().map(|r| r.0).collect();
    names.sort();
    names
}

#[tokio::test]
async fn migrations_apply_and_roll_back() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.expect("up 실패");
        let expected = [
            "admin_logs",
            "admin_recovery_codes",
            "admin_totp",
            "backups",
            "banners",
            "blocked_ips",
            "blocked_words",
            "boards",
            "chat_bans",
            "chat_messages",
            "chat_rooms",
            "comments",
            "email_tokens",
            "files",
            "menus",
            "newsletter_posts",
            "newsletter_subscribers",
            "ops_health_states",
            "page_visits",
            "pages",
            "plugins",
            "post_likes",
            "post_revisions",
            "post_tags",
            "post_views",
            "posts",
            "preview_tokens",
            "redirects",
            "series",
            "series_posts",
            "site_settings",
            "social_accounts",
            "tags",
            "themes",
            "users",
            "webhook_created_posts",
            "webhooks",
        ];
        assert_eq!(tables(&pool).await, expected);

        MIGRATOR.undo(&pool, 0).await.expect("down 실패");
        assert!(tables(&pool).await.is_empty(), "down 후 테이블이 남음");

        // 롤백 후 다시 올려도 성공해야 한다
        MIGRATOR.run(&pool).await.expect("재적용 실패");
    })
    .await;
}

#[tokio::test]
async fn models_decode_every_table_and_cascade_works() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO users (email, password_hash, nickname) VALUES ('a@example.com', 'h', 'nick')")
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!("INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) VALUES (1, 'verify', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', {iv0})", iv0=utc_after("1", "DAY"))))
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO boards (slug, name) VALUES ('free', '자유')")
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO posts (board_id, user_id, title, content) VALUES (1, 1, '제목', '<p>내용</p>')")
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO tags (name) VALUES ('rust')").execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO post_tags (post_id, tag_id) VALUES (1, 1)").execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO files (user_id, kind, original_name, path, size) VALUES (1, 'image', 'a.png', 'uploads/a.png', 10)")
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO post_views (post_id, ip_hash, view_date) VALUES (1, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', CURRENT_DATE)")
            .execute(&pool).await.unwrap();
        crate::framework::dialect::query("INSERT INTO comments (post_id, user_id, content) VALUES (1, 1, '댓글')")
            .execute(&pool).await.unwrap();

        // 기본값 + FromRow 디코딩 (TIMESTAMP → DateTime<Utc>, ENUM → String)
        let user = user::User::find(&pool, 1).await.unwrap().expect("user");
        assert_eq!((user.role.as_str(), user.status.as_str()), ("member", "pending"));
        assert!(user.email_verified_at.is_none());
        let board = board::Board::find(&pool, 1).await.unwrap().expect("board");
        assert_eq!((board.per_page, board.perm_write.as_str()), (20, "member"));
        let post = post::Post::find(&pool, 1).await.unwrap().expect("post");
        assert_eq!((post.view_count, post.comment_count), (0, 0));
        assert!(email_token::EmailToken::find(&pool, 1).await.unwrap().is_some());
        assert!(comment::Comment::find(&pool, 1).await.unwrap().is_some());
        assert!(tag::Tag::find(&pool, 1).await.unwrap().is_some());
        let file = file::File::find(&pool, 1).await.unwrap().expect("file");
        assert!(file.post_id.is_none());
        let views: Vec<post_view::PostView> =
            crate::framework::dialect::query_as("SELECT * FROM post_views").fetch_all(&pool).await.unwrap();
        assert_eq!(views.len(), 1);

        // 이메일 유니크
        let dup = crate::framework::dialect::query("INSERT INTO users (email, password_hash, nickname) VALUES ('a@example.com', 'h', 'x')")
            .execute(&pool).await;
        assert!(dup.is_err());

        // 게시글 삭제 → 댓글·post_tags·post_views 캐스케이드, 파일은 남는다
        crate::framework::dialect::query("DELETE FROM posts WHERE id = 1").execute(&pool).await.unwrap();
        for t in ["comments", "post_tags", "post_views"] {
            let (n,): (i64,) = crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {t}"))).fetch_one(&pool).await.unwrap();
            assert_eq!(n, 0, "{t} 캐스케이드 실패");
        }
        let (n,): (i64,) = crate::framework::dialect::query_as("SELECT COUNT(*) FROM files").fetch_one(&pool).await.unwrap();
        assert_eq!(n, 1);
    })
    .await;
}

#[tokio::test]
async fn admin_seeder_creates_one_admin_and_is_idempotent() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        // 환경변수는 프로세스 전역이므로 이 테스트에서만 설정/해제한다.
        std::env::set_var("ADMIN_SEED_EMAIL", "root@example.com");
        std::env::set_var("ADMIN_SEED_PASSWORD", "seed-password-1");
        admin_seeder::run(&pool).await.expect("1차 실행");
        admin_seeder::run(&pool).await.expect("2차 실행(멱등)");
        std::env::remove_var("ADMIN_SEED_EMAIL");
        std::env::remove_var("ADMIN_SEED_PASSWORD");

        let rows: Vec<user::User> = crate::framework::dialect::query_as("SELECT * FROM users")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let u = &rows[0];
        assert_eq!((u.role.as_str(), u.status.as_str()), ("admin", "active"));
        assert!(u.email_verified_at.is_some());
        assert!(u.password_hash.starts_with("$argon2"));
        assert!(!u.password_hash.contains("seed-password-1"));
    })
    .await;
}

/// 레이아웃 템플릿이 문법 오류 없이 상속·렌더링되는지 확인한다(DB 불필요).
#[test]
fn layouts_render_with_child_blocks() {
    let mut env = minijinja::Environment::new();
    env.add_function("csrf_token", || "tok");
    env.add_function("csrf_field", || "<input>");
    env.add_template(
        "layouts/base.html",
        include_str!("../../views/layouts/base.html"),
    )
    .unwrap();
    env.add_template(
        "layouts/_banners.html",
        include_str!("../../views/layouts/_banners.html"),
    )
    .unwrap();
    env.add_template(
        "layouts/_popups.html",
        include_str!("../../views/layouts/_popups.html"),
    )
    .unwrap();
    env.add_template(
        "layouts/admin.html",
        include_str!("../../views/layouts/admin.html"),
    )
    .unwrap();
    env.add_template(
        "u.html",
        "{% extends \"layouts/base.html\" %}{% block content %}본문{% endblock %}",
    )
    .unwrap();
    env.add_template(
        "a.html",
        "{% extends \"layouts/admin.html\" %}{% block content %}운영본문{% endblock %}",
    )
    .unwrap();
    let ctx = minijinja::context! { app_name => "AINoto", flash => minijinja::context! {} };
    let user = env.get_template("u.html").unwrap().render(&ctx).unwrap();
    assert!(
        user.contains("본문")
            && user.contains("X-CSRF-TOKEN")
            && user.contains("/public/css/ainoto.css")
    );
    let admin = env.get_template("a.html").unwrap().render(&ctx).unwrap();
    assert!(admin.contains("운영본문") && admin.contains("noindex"));
    // 운영 메뉴는 상단 바에 그룹 5개로 묶인다
    assert!(admin.contains(r#"<header class="admin-top">"#));
    assert_eq!(admin.matches(r#"<details class="admin-group""#).count(), 5);
}

#[tokio::test]
async fn themes_seed_has_seven_builtin_rows_with_default_active() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let slugs: Vec<(String, bool, bool)> = crate::framework::dialect::query_as(
            "SELECT slug, builtin, active FROM themes ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let names: Vec<&str> = slugs.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(
            names,
            ["default", "dark", "violet", "spring", "plain", "dawn", "bbs"]
        );
        assert!(slugs.iter().all(|r| r.1), "시드는 모두 builtin");
        let active: Vec<&str> = slugs.iter().filter(|r| r.2).map(|r| r.0.as_str()).collect();
        assert_eq!(active, ["plain"], "활성은 plain 1행");
        let dup = crate::framework::dialect::query(
            "INSERT INTO themes (slug, name) VALUES ('dark', 'x')",
        )
        .execute(&pool)
        .await;
        assert!(dup.is_err(), "slug UNIQUE");
        let all = crate::framework::dialect::query_as::<crate::app::models::theme::Theme>(
            "SELECT * FROM themes",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(all.len(), 7, "Theme 모델 디코드");
    })
    .await;
}

/// 운영자 승인으로만 채워진 이메일 인증 시각을 비운다(#103). 실제로 확인된 회원은 그대로 둔다.
#[tokio::test]
async fn approval_only_email_verification_is_cleared() {
    use crate::app::services::email_verification as ev;
    const VERSION: i64 = 20261230140000;
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let mut ids = Vec::new();
        for name in [
            "approved",
            "tokenless",
            "clicked",
            "resent",
            "social",
            "linked",
            "other",
            "admin",
            "waiting",
        ] {
            let email = format!("{name}@test.dev");
            let id = ev::register_user(&pool, &email, "h", name).await.unwrap();
            if !["tokenless", "social", "linked", "other", "admin"].contains(&name) {
                let first = ev::issue_verify_token(&pool, id).await.unwrap();
                match name {
                    "clicked" => assert!(ev::verify_email(&pool, &first).await.unwrap()),
                    "resent" => {
                        let second = ev::issue_verify_token(&pool, id).await.unwrap();
                        assert!(ev::verify_email(&pool, &second).await.unwrap());
                    }
                    _ => {}
                }
            }
            if !["clicked", "resent", "waiting"].contains(&name) {
                crate::framework::dialect::query(
                    "UPDATE users SET status = 'active', email_verified_at = created_at, \
                     password_hash = ?, role = ? WHERE id = ?",
                )
                .bind(if name == "social" { "" } else { "h" })
                .bind(if name == "admin" { "admin" } else { "member" })
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
            }
            if name == "linked" || name == "other" {
                crate::framework::dialect::query(
                    "INSERT INTO social_accounts \
                     (user_id, provider, provider_user_id, provider_email) \
                     VALUES (?, 'google', ?, ?)",
                )
                .bind(id)
                .bind(name)
                .bind(if name == "linked" {
                    email.as_str()
                } else {
                    "mine@test.dev"
                })
                .execute(&pool)
                .await
                .unwrap();
            }
            ids.push((name, id));
        }
        // 이 마이그레이션이 적용되기 전으로 되돌렸다가 다시 적용한다
        let before = MIGRATOR
            .iter()
            .map(|m| m.version)
            .filter(|v| *v < VERSION)
            .max();
        MIGRATOR.undo(&pool, before.unwrap()).await.unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        for (name, id) in ids {
            let (status, verified): (String, Option<chrono::DateTime<chrono::Utc>>) =
                crate::framework::dialect::query_as(
                    "SELECT status, email_verified_at FROM users WHERE id = ?",
                )
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            let expected = match name {
                "approved" | "tokenless" | "other" => ("active", false),
                "waiting" => ("pending", false),
                _ => ("active", true),
            };
            assert_eq!((status.as_str(), verified.is_some()), expected, "{name}");
        }
    })
    .await;
}

/// 이미 공개된 글은 `post.created` 를 처리한 것으로 채우고, 공개 전인 예약 글만 남긴다(#126).
#[tokio::test]
async fn existing_public_posts_are_backfilled_as_sent() {
    const PREVIOUS: i64 = 20261230140000;
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        MIGRATOR.undo(&pool, PREVIOUS).await.unwrap();
        let uid = crate::app::login_tests::add_user(&pool, "u@test.dev", "active").await;
        let bid = crate::framework::dialect::insert_id(
            "INSERT INTO boards (slug, name, per_page) VALUES ('free', '자유', 20)",
        )
        .fetch(&pool)
        .await
        .unwrap() as i64;
        let mut ids = Vec::new();
        for offset in [None, Some(-60), Some(3600)] {
            let at = offset.map(|s| {
                crate::app::services::db_compat::db_time(
                    chrono::Utc::now() + chrono::Duration::seconds(s),
                )
            });
            let id = crate::framework::dialect::insert_id(
                "INSERT INTO posts (board_id, user_id, title, content, summary, published_at) \
                 VALUES (?, ?, '글', '<p>본문</p>', '요약', ?)",
            )
            .bind(bid)
            .bind(uid)
            .bind(at)
            .fetch(&pool)
            .await
            .unwrap() as i64;
            ids.push(id);
        }
        MIGRATOR.run(&pool).await.unwrap();
        let sent: Vec<i64> = crate::framework::dialect::query_scalar(
            "SELECT post_id FROM webhook_created_posts ORDER BY post_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sent, ids[..2]);
    })
    .await;
}
