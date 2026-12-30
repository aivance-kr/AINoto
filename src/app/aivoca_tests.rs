//! AIVoca 위젯 연동 테스트 (이슈 #51). DB 필요: login_tests.rs 와 같은 환경.
//! 설정이 전역 스냅샷이라 단독 실행한다.

use crate::app::login_tests::{add_user, with_app_exclusive, Client};
use crate::app::services::{aivoca, site};
use crate::app::site_tests::{admin, Reset};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use axum::http::StatusCode;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;

const SECRET: &str = "test-widget-secret-value";

async fn login(c: &Client, email: &str) -> Client {
    let mut m = c.fresh();
    let r = m
        .post("/login", &[("email", email), ("password", "password123")])
        .await;
    assert!(r.status.is_redirection(), "{}", r.body);
    m
}

async fn member(c: &Client, pool: &DbPool) -> (Client, i64) {
    let id = add_user(pool, "m@test.dev", "active").await;
    (login(c, "m@test.dev").await, id)
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("JSON 아님({e}): {body}"))
}
const TOKEN: &str = "/chat/token";
const SERVER: &str = "http://localhost:13042";

/// 테스트가 패닉해도 비밀키 환경변수를 지운다
struct Secret;
impl Secret {
    fn set() -> Self {
        std::env::set_var(aivoca::ENV_SECRET, SECRET);
        Self
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        std::env::remove_var(aivoca::ENV_SECRET);
    }
}

async fn enable(pool: &DbPool) {
    for (key, value) in [
        (site::KEY_AIVOCA_ENABLED, "1"),
        (site::KEY_AIVOCA_SERVER_URL, SERVER),
        (site::KEY_AIVOCA_SITE_KEY, "sitekey1"),
    ] {
        site::set_setting(pool, key, Some(value)).await.unwrap();
    }
    site::refresh(pool).await.unwrap();
}

fn claims(body: &str) -> serde_json::Value {
    let token = json(body)["token"].as_str().unwrap().to_string();
    let part = token.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
}

fn scripts(body: &str) -> usize {
    body.matches(aivoca::WIDGET_PATH).count()
}

#[tokio::test]
async fn token_is_issued_to_active_members_only() {
    with_app_exclusive(|c, pool| async move {
        let (_reset, _secret) = (Reset, Secret::set());
        let (mut m, id) = member(&c, &pool).await;
        assert_eq!(m.post(TOKEN, &[]).await.status, StatusCode::NOT_FOUND);
        enable(&pool).await;

        let r = m.post(TOKEN, &[]).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.cache_control.as_deref(), Some("no-store"));
        let one = claims(&r.body);
        let mut names: Vec<_> = one.as_object().unwrap().keys().cloned().collect();
        names.sort();
        assert_eq!(names, ["exp", "jti", "nickname", "role", "site_key", "sub"]);
        assert_eq!(one["site_key"], "sitekey1");
        assert_eq!(one["sub"], id.to_string());
        assert_eq!(one["role"], "member");
        let nickname: String = dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(one["nickname"], nickname);
        let left = one["exp"].as_i64().unwrap() - chrono::Utc::now().timestamp();
        assert!((295..=300).contains(&left), "{left}");
        let two = claims(&m.post(TOKEN, &[]).await.body);
        assert_ne!(one["jti"], two["jti"]);

        // CSRF 없음·GET 은 거부, 비회원은 리다이렉트 없이 401
        assert_eq!(m.post_no_csrf(TOKEN).await.status, StatusCode::FORBIDDEN);
        assert_eq!(m.get(TOKEN).await.status, StatusCode::METHOD_NOT_ALLOWED);
        let guest = c.fresh().post(TOKEN, &[]).await;
        assert_eq!(guest.status, StatusCode::UNAUTHORIZED);

        dialect::query("UPDATE users SET status = 'withdrawn' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(m.post(TOKEN, &[]).await.status, StatusCode::UNAUTHORIZED);
    })
    .await;
}

#[tokio::test]
async fn admin_role_is_carried_in_the_token() {
    with_app_exclusive(|c, pool| async move {
        let (_reset, _secret) = (Reset, Secret::set());
        enable(&pool).await;
        let id = add_user(&pool, "boss@test.dev", "active").await;
        dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let mut a = login(&c, "boss@test.dev").await;
        let r = a.post(TOKEN, &[]).await;
        assert_eq!(claims(&r.body)["role"], "admin");
    })
    .await;
}

#[tokio::test]
async fn missing_secret_means_off() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let (mut m, _) = member(&c, &pool).await;
        assert_eq!(m.post(TOKEN, &[]).await.status, StatusCode::NOT_FOUND);
        assert_eq!(scripts(&m.get("/").await.body), 0);
    })
    .await;
}

#[tokio::test]
async fn script_is_inserted_into_public_pages_only() {
    with_app_exclusive(|c, pool| async move {
        let (_reset, _secret) = (Reset, Secret::set());
        let mut a: Client = admin(&c, &pool).await;
        let mut guest = c.fresh();
        let off = guest.get("/").await;
        assert_eq!(scripts(&off.body), 0, "꺼짐");
        let csp = off.csp.unwrap();
        assert!(csp.contains("script-src 'self';"), "{csp}");
        assert!(csp.contains("frame-src 'none'"), "{csp}");
        enable(&pool).await;

        for path in ["/", "/newsletter"] {
            let r = guest.get(path).await;
            assert_eq!(r.status, StatusCode::OK);
            assert_eq!(scripts(&r.body), 1, "{path}");
            let csp = r.csp.unwrap();
            assert!(
                csp.contains(&format!("script-src 'self' {SERVER}/widget/1.0.0.js;")),
                "{csp}"
            );
            assert!(csp.contains(&format!("frame-src {SERVER};")), "{csp}");
        }
        // 위젯이 없는 화면은 외부 스크립트를 허용하지 않는다
        let login_csp = guest.get("/login").await.csp.unwrap();
        assert!(login_csp.contains("script-src 'self';"), "{login_csp}");
        let body = guest.get("/").await.body;
        let tag = body
            .lines()
            .find(|l| l.contains(aivoca::WIDGET_PATH))
            .unwrap()
            .to_string();
        assert!(
            tag.contains(&format!(r#"src="{SERVER}/widget/1.0.0.js""#)),
            "{tag}"
        );
        assert!(
            tag.contains(
                r#"integrity="sha384-La9zFDN75XfAga9WQBrGz9nCqRlgxoaIG7Ia2SFHUWyhHHbahxhPr/8wjmY422rf" crossorigin="anonymous""#
            ),
            "{tag}"
        );
        assert!(tag.contains(r#"data-site-key="sitekey1""#), "{tag}");
        assert!(!body.contains(SECRET));
        // 태그의 CSRF 토큰이 실제로 통한다(비회원이라 403 이 아니라 401)
        let marker = "data-csrf-token=\"";
        let rest = &tag[tag.find(marker).unwrap() + marker.len()..];
        let csrf = rest[..rest.find('"').unwrap()].to_string();
        let r = guest.post_with_token(TOKEN, &[], &csrf).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);

        assert_eq!(scripts(&guest.get("/no-such-page").await.body), 0, "404");
        for path in ["/admin", "/admin/settings", "/admin/login"] {
            let r = a.get(path).await;
            assert_eq!(scripts(&r.body), 0, "{path}");
        }
        assert_eq!(scripts(&guest.get("/admin/login").await.body), 0);
        // 비밀번호·토큰을 다루는 화면에도 넣지 않는다
        for path in [
            "/login",
            "/register",
            "/verify-email/resend",
            "/password/forgot",
        ] {
            let r = guest.get(path).await;
            assert_eq!((r.status, scripts(&r.body)), (StatusCode::OK, 0), "{path}");
        }
        let (mut m, _) = member(&c, &pool).await;
        for (path, want) in [("/", 1), ("/me", 0), ("/me/withdraw", 0)] {
            let r = m.get(path).await;
            assert_eq!(
                (r.status, scripts(&r.body)),
                (StatusCode::OK, want),
                "{path}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn every_builtin_theme_page_gets_the_script_with_csrf() {
    let cfg = aivoca::Config {
        server_url: SERVER.into(),
        site_key: "k".into(),
        secret: SECRET.into(),
    };
    let id = "6f1c1b1e-6f0a-4a57-9a53-0a4c3e0f2b11";
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/views");
    let mut bases = vec![format!("{root}/layouts/base.html")];
    for dir in std::fs::read_dir(format!("{root}/themes")).unwrap() {
        bases.push(format!(
            "{}/layouts/base.html",
            dir.unwrap().path().display()
        ));
    }
    bases.retain(|p| std::path::Path::new(p).exists());
    assert!(bases.len() >= 7, "{bases:?}");
    for path in bases {
        let html = std::fs::read_to_string(&path)
            .unwrap()
            .replace("{{ csrf_token() }}", id);
        let out = aivoca::inject(&html, &cfg).unwrap_or_else(|| panic!("{path}"));
        assert!(
            out.contains(&format!(r#"data-csrf-token="{id}""#)),
            "{path}"
        );
    }
}

#[tokio::test]
async fn settings_screen_saves_validates_and_hides_the_secret() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let on = |url: &'static str, key: &'static str| {
            [
                ("aivoca_enabled", "1"),
                ("aivoca_server_url", url),
                ("aivoca_site_key", key),
            ]
        };
        let page = a.get("/admin/settings").await.body;
        assert!(page.contains("설정 안 됨"), "{page}");

        // 빠진 항목을 모두 알려 주고 저장하지 않는다
        a.post("/admin/settings", &on("", "")).await;
        let page = a.get("/admin/settings").await.body;
        for name in ["채팅 서버 주소,", "사이트 키,", "비밀키("] {
            assert!(page.contains(name), "{name}");
        }
        assert_eq!(site::option(site::KEY_AIVOCA_ENABLED), None);

        let _secret = Secret::set();
        a.post("/admin/settings", &on("https://chat.test/path", "k1"))
            .await;
        assert_eq!(site::option(site::KEY_AIVOCA_SERVER_URL), None);
        a.post("/admin/settings", &on("https://chat.test/", "k1"))
            .await;
        assert_eq!(
            site::option(site::KEY_AIVOCA_SERVER_URL).as_deref(),
            Some("https://chat.test")
        );
        assert!(aivoca::config().is_some());
        let page = a.get("/admin/settings").await.body;
        assert!(!page.contains("설정 안 됨") && page.contains("설정됨"));
        assert!(!page.contains(SECRET));

        // 체크를 풀면 주소·키는 남고 꺼진다
        a.post(
            "/admin/settings",
            &[
                ("aivoca_server_url", "https://chat.test"),
                ("aivoca_site_key", "k1"),
            ],
        )
        .await;
        assert!(aivoca::config().is_none());
        assert_eq!(
            site::option(site::KEY_AIVOCA_SITE_KEY).as_deref(),
            Some("k1")
        );
    })
    .await;
}

/// 발급 결과 화면에는 새 링크의 토큰이 보인다
#[tokio::test]
async fn preview_link_page_has_no_script() {
    with_app_exclusive(|c, pool| async move {
        let (_reset, _secret) = (Reset, Secret::set());
        enable(&pool).await;
        let (mut m, uid) = member(&c, &pool).await;
        let bid = dialect::insert_id(
            "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) \
             VALUES ('free', '자유', 20, 'member', 'member')",
        )
        .fetch(&pool)
        .await
        .unwrap() as i64;
        let id = dialect::insert_id(
            "INSERT INTO posts (board_id, user_id, title, content, summary, published_at) \
             VALUES (?, ?, '제목', '<p>본문</p>', '요약', ?)",
        )
        .bind(bid)
        .bind(uid)
        .bind(crate::app::services::db_compat::db_time(chrono::Utc::now()))
        .fetch(&pool)
        .await
        .unwrap() as i64;
        let r = m
            .post(&format!("/b/free/{id}/preview"), &[("days", "7")])
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert!(r.body.contains("/p/"));
        assert_eq!(scripts(&r.body), 0);
    })
    .await;
}

/// 소셜 로그인 시도 제한에 걸리면 로그인 폼을 다시 보여 준다
#[tokio::test]
async fn social_limit_login_form_has_no_script() {
    with_app_exclusive(|c, pool| async move {
        let (_reset, _secret) = (Reset, Secret::set());
        enable(&pool).await;
        let keys = ["SOCIAL_GOOGLE_CLIENT_ID", "SOCIAL_GOOGLE_CLIENT_SECRET"];
        let old = keys.map(|k| std::env::var(k).ok());
        keys.iter().for_each(|k| std::env::set_var(k, "test"));
        let mut guest = c.fresh();
        let mut last = guest.get("/auth/google").await;
        for _ in 0..30 {
            last = guest.get("/auth/google").await;
        }
        for (k, v) in keys.iter().zip(old) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!(last.status, StatusCode::OK, "{}", last.body);
        assert!(last.body.contains(r#"type="password""#), "{}", last.body);
        assert_eq!(scripts(&last.body), 0);
    })
    .await;
}

/// 다음 화면의 위젯이 `document.referrer` 로 주소의 토큰을 읽지 못하게 한다. 위젯을 꺼도 적용한다.
#[tokio::test]
async fn token_urls_are_not_passed_on_as_referrer() {
    with_app_exclusive(|c, _pool| async move {
        let mut guest = c.fresh();
        for path in [
            "/verify-email?token=x",
            "/password/reset?token=x",
            "/newsletter/confirm?token=x",
            "/newsletter/unsubscribe?token=x",
            "/p/x",
        ] {
            let r = guest.get(path).await;
            assert_eq!(
                r.referrer_policy.as_deref(),
                Some("strict-origin"),
                "{path}"
            );
        }
        let home = guest.get("/").await;
        assert_ne!(home.referrer_policy.as_deref(), Some("strict-origin"));
    })
    .await;
}

/// 없앤 내장 채팅: 화면·운영자 메뉴가 없고, 메뉴 설정에 남은 `/chat` 링크도 보이지 않는다.
#[tokio::test]
async fn built_in_chat_is_gone() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        for (label, url) in [
            ("옛채팅", "/chat"),
            ("옛로비", "/chat/lobby"),
            ("소개", "/about"),
        ] {
            dialect::query("INSERT INTO menus (label, url, enabled) VALUES (?, ?, ?)")
                .bind(label)
                .bind(url)
                .bind(true)
                .execute(&pool)
                .await
                .unwrap();
        }
        // 예전에 켜 둔 설정이 DB 에 남아 있어도 같다
        site::set_setting(&pool, "chat_enabled", Some("1"))
            .await
            .unwrap();
        site::refresh(&pool).await.unwrap();

        let mut a = admin(&c, &pool).await;
        for path in ["/chat", "/chat/lobby", "/admin/chat", "/admin/chat/bans"] {
            assert_eq!(a.get(path).await.status, StatusCode::NOT_FOUND, "{path}");
        }
        let page = a.get("/admin/settings").await.body;
        assert!(page.contains("/admin/comments") && !page.contains("/admin/chat"));
        let home = c.fresh().get("/").await.body;
        assert!(home.contains("소개"));
        assert!(!home.contains("옛채팅") && !home.contains("옛로비"));
    })
    .await;
}
