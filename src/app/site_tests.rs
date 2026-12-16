//! 사이트 설정 서비스·화면 테스트 (이슈 #153). DB 필요: login_tests.rs 와 같은 환경.
//! 설정은 프로세스 전역 뷰 값으로 퍼지므로 저장하는 테스트는 `with_app_exclusive` 로 돌리고 끝에 전역 값을 지운다.

use crate::app::login_tests::with_app_exclusive;
use crate::app::services::{site, upload};
use crate::framework::config::AppConfig;
use axum::http::StatusCode;

/// 테스트가 패닉해도 전역 값을 지운다
pub(super) struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        site::reset_for_tests();
    }
}

#[tokio::test]
async fn defaults_when_no_settings() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        let base = AppConfig::get().app_name.clone();
        assert_eq!(site::site_name(), base);
        let r = c.get("/").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(&base), "기본 사이트명이 보여야 한다");
    })
    .await;
}

#[tokio::test]
async fn save_and_refresh_reflect_immediately() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        site::set_setting(&pool, "site_name", Some("회사소개"))
            .await
            .unwrap();
        site::refresh(&pool).await.unwrap();
        assert_eq!(site::site_name(), "회사소개");
        let r = c.get("/").await;
        assert!(r.body.contains("회사소개"), "{}", r.body);
        // 값을 지우면 기본값으로 돌아온다
        site::set_setting(&pool, "site_name", None).await.unwrap();
        site::refresh(&pool).await.unwrap();
        assert_eq!(site::site_name(), AppConfig::get().app_name);
    })
    .await;
}

#[tokio::test]
async fn blank_value_deletes_row() {
    with_app_exclusive(|_c, pool| async move {
        let _reset = Reset;
        site::set_setting(&pool, "footer_text", Some("문구"))
            .await
            .unwrap();
        let n = |pool: crate::framework::db::DbPool| async move {
            crate::framework::dialect::query_scalar::<i64>(
                "SELECT COUNT(*) FROM site_settings WHERE setting_key = 'footer_text'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };
        assert_eq!(n(pool.clone()).await, 1);
        site::set_setting(&pool, "footer_text", Some(""))
            .await
            .unwrap();
        assert_eq!(n(pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn load_returns_enabled_menus_in_order() {
    with_app_exclusive(|_c, pool| async move {
        let _reset = Reset;
        for (label, url, order, enabled) in [
            ("셋째", "https://c.test/x", 3, true),
            ("첫째", "/about", 1, true),
            ("숨김", "/hidden", 2, false),
        ] {
            crate::framework::dialect::query(
                "INSERT INTO menus (label, url, sort_order, enabled) VALUES (?, ?, ?, ?)",
            )
            .bind(label)
            .bind(url)
            .bind(order)
            .bind(enabled)
            .execute(&pool)
            .await
            .unwrap();
        }
        let s = site::load(&pool).await.unwrap();
        let got: Vec<_> = s
            .menus
            .iter()
            .map(|m| (m.label.as_str(), m.external))
            .collect();
        assert_eq!(got, [("첫째", false), ("셋째", true)]);
    })
    .await;
}

#[test]
fn validate_link_rejects_dangerous() {
    for bad in [
        "javascript:alert(1)",
        "//evil.test",
        "data:text/html,x",
        "ftp://x.test",
        "/a b",
        "https://",
        "https://a.test/ x",
        "",
        "   ",
        "mailto:a@b.test",
        "/a?x=1",
    ] {
        assert!(site::validate_link(bad).is_err(), "{bad:?} 가 통과했다");
    }
    assert_eq!(site::validate_link(" /about ").unwrap(), "/about");
    assert_eq!(
        site::validate_link("https://a.test/x").unwrap(),
        "https://a.test/x"
    );
    assert!(site::is_external("HTTPS://a.test"));
    assert!(!site::is_external("/about"));
}

#[test]
fn validate_sns_limits() {
    let p = |l: &str, u: &str| (l.to_string(), u.to_string());
    let seven: Vec<_> = (0..7)
        .map(|i| p(&format!("n{i}"), "https://a.test"))
        .collect();
    assert!(site::validate_sns(&seven).is_err());
    assert!(site::validate_sns(&[p(&"가".repeat(21), "https://a.test")]).is_err());
    assert!(site::validate_sns(&[p("x", "javascript:alert(1)")]).is_err());
    assert!(site::validate_sns(&[p("x", "/내부")]).is_err());
    assert!(site::validate_sns(&[p("이름만", "")]).is_err());
    // 둘 다 빈 쌍은 건너뛴다
    let ok = site::validate_sns(&[p("", ""), p("블로그", "https://b.test"), p(" ", " ")]).unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].label, "블로그");
}

#[test]
fn validate_site_name_and_footer_bounds() {
    assert!(site::validate_site_name(&"가".repeat(61)).is_err());
    assert!(site::validate_site_name("   ").is_err());
    assert_eq!(site::validate_site_name(" 회사 ").unwrap(), "회사");
    assert!(site::validate_footer(&"가".repeat(501)).is_err());
    assert_eq!(site::validate_footer("a\r\nb").unwrap(), "a\nb");
}

// ── 사이트 설정 화면 (이슈 #153, Task 4) ──

use crate::app::login_tests::{add_user, Client};
use crate::framework::db::DbPool;

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

pub(super) async fn admin(base: &Client, pool: &DbPool) -> Client {
    let id = add_user(pool, "root@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let mut c = base.fresh();
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", "password123")],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    c
}

fn form<'a>(name: &'a str, footer: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("site_name", name),
        ("footer_text", footer),
        ("sns_label_1", "블로그"),
        ("sns_url_1", "https://blog.test/me"),
    ]
}

async fn logo_files() -> Vec<String> {
    let mut v = vec![];
    if let Ok(mut rd) = tokio::fs::read_dir("public/uploads/site").await {
        while let Ok(Some(e)) = rd.next_entry().await {
            v.push(e.file_name().to_string_lossy().to_string());
        }
    }
    v
}

#[tokio::test]
async fn settings_page_requires_admin() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        assert_eq!(
            c.get("/admin/settings").await.location(),
            Some("/admin/login")
        );
        let r = c.post("/admin/settings", &form("x", "")).await;
        assert_ne!(r.status, StatusCode::OK);
        let mut a = admin(&c, &pool).await;
        let r = a.get("/admin/settings").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("사이트명"));
    })
    .await;
}

#[tokio::test]
async fn saving_settings_changes_layout() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let r = a
            .post_multipart(
                "/admin/settings",
                &form("회사소개", "ⓒ 회사 2026"),
                &[],
                false,
            )
            .await;
        assert_eq!(r.location(), Some("/admin/settings"));
        let mut v = c.fresh();
        let body = v.get("/").await.body;
        assert!(body.contains("회사소개"), "{body}");
        assert!(body.contains("ⓒ 회사 2026"), "{body}");
        assert!(body.contains("https://blog.test/me"), "{body}");
        assert!(body.contains(r#"rel="noopener noreferrer""#));
        // 다른 화면에도 같은 값
        assert!(v.get("/login").await.body.contains("ⓒ 회사 2026"));
    })
    .await;
}

#[tokio::test]
async fn invalid_values_are_rejected_without_saving() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let long = "가".repeat(61);
        let r = a
            .post_multipart("/admin/settings", &form(&long, ""), &[], false)
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER);
        let bad_sns = [
            ("site_name", "정상"),
            ("sns_label_1", "x"),
            ("sns_url_1", "javascript:alert(1)"),
        ];
        a.post_multipart("/admin/settings", &bad_sns, &[], false)
            .await;
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM site_settings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "검증 실패는 아무것도 저장하지 않는다");
    })
    .await;
}

#[tokio::test]
async fn logo_upload_and_remove() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let before = logo_files().await.len();
        let ok = a
            .post_multipart(
                "/admin/settings",
                &[("site_name", "로고사")],
                &[("logo", "logo.png", "image/png", PNG)],
                false,
            )
            .await;
        assert_eq!(ok.location(), Some("/admin/settings"));
        let body = c.fresh().get("/").await.body;
        assert!(body.contains("<img"), "{body}");
        assert!(body.contains("/public/uploads/site/"), "{body}");
        assert!(body.contains(r#"alt="로고사""#), "{body}");
        assert_eq!(logo_files().await.len(), before + 1);

        // 교체하면 옛 파일은 지워진다
        a.post_multipart(
            "/admin/settings",
            &[("site_name", "로고사")],
            &[("logo", "again.png", "image/png", PNG)],
            false,
        )
        .await;
        assert_eq!(logo_files().await.len(), before + 1);

        // 거부: gif, 위조 확장자, 1MB 초과
        let big = vec![0u8; 1024 * 1024 + 1];
        let mut big_png = PNG.to_vec();
        big_png.extend(big);
        for (name, mime, bytes) in [
            ("a.gif", "image/gif", b"GIF89a....".to_vec()),
            ("fake.png", "image/png", b"<html>not png</html>".to_vec()),
            ("big.png", "image/png", big_png),
        ] {
            a.post_multipart(
                "/admin/settings",
                &[("site_name", "로고사")],
                &[("logo", name, mime, &bytes)],
                false,
            )
            .await;
            assert_eq!(logo_files().await.len(), before + 1, "{name} 이 저장됐다");
        }

        // 삭제 체크
        a.post_multipart(
            "/admin/settings",
            &[("site_name", "로고사"), ("remove_logo", "1")],
            &[],
            false,
        )
        .await;
        assert_eq!(logo_files().await.len(), before);
        let body = c.fresh().get("/").await.body;
        assert!(!body.contains("/public/uploads/site/"), "{body}");
    })
    .await;
}

#[tokio::test]
async fn saving_clears_seo_caches() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut v = c.fresh();
        // 피드를 캐시에 올린다(기본 사이트명)
        let first = v.get("/feed").await.body;
        assert!(first.contains(&AppConfig::get().app_name));
        let mut a = admin(&c, &pool).await;
        a.post_multipart("/admin/settings", &[("site_name", "새이름")], &[], false)
            .await;
        let after = v.get("/feed").await.body;
        assert!(after.contains("새이름"), "{after}");
    })
    .await;
}

#[tokio::test]
async fn layout_renders_without_site_global() {
    with_app_exclusive(|mut c, _pool| async move {
        let _reset = Reset;
        site::reset_for_tests();
        let r = c.get("/login").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains(&AppConfig::get().app_name));
        assert!(r.body.contains(r#"href="/""#));
    })
    .await;
}

#[tokio::test]
async fn builtin_themes_show_site_settings() {
    crate::resources::register();
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post_multipart("/admin/settings", &form("테마사", "테마 푸터"), &[], false)
            .await;
        let themes: Vec<_> = crate::app::services::theme::list(&pool)
            .await
            .unwrap()
            .into_iter()
            .filter(|t| t.slug != "default")
            .collect();
        assert!(!themes.is_empty());
        for t in themes {
            assert!(crate::app::services::theme::activate(&pool, t.id)
                .await
                .unwrap());
            let body = c.fresh().get("/login").await.body;
            assert!(
                body.contains(&format!("themes/{}", t.slug)),
                "{} 미적용",
                t.slug
            );
            assert!(body.contains("테마사"), "{}: {body}", t.slug);
            assert!(body.contains("테마 푸터"), "{}", t.slug);
        }
        aileno::theme::set_overlay(None);
    })
    .await;
}

/// DB 값이 있으면 그 값을, 지우면 env·기본값을 쓴다 (업로드 한도·IndexNow 키)
#[tokio::test]
async fn runtime_options_come_from_db_then_fall_back() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let fields = [
            ("upload_image_max_mb", "2"),
            ("upload_file_max_mb", "3"),
            ("upload_orphan_max", "4"),
            ("upload_orphan_max_mb", "6"),
            ("upload_rate_per_min", "7"),
            ("indexnow_key", "abcdef1234567890"),
        ];
        let r = a
            .post_multipart("/admin/settings", &fields, &[], false)
            .await;
        assert_eq!(r.location(), Some("/admin/settings"));
        assert_eq!(upload::image_max_bytes(), 2 * 1024 * 1024);
        assert_eq!(upload::attachment_max_bytes(), 3 * 1024 * 1024);
        assert_eq!(upload::orphan_max_count(), 4);
        assert_eq!(upload::orphan_max_total_bytes(), 6 * 1024 * 1024);
        assert_eq!(upload::upload_rate_per_min(), 7);
        let key = c.get("/abcdef1234567890.txt").await;
        assert_eq!(key.status, StatusCode::OK);
        assert_eq!(key.body, "abcdef1234567890");
        let page = a.get("/admin/settings").await;
        assert!(page.body.contains("value=\"abcdef1234567890\""));

        let r = a
            .post_multipart("/admin/settings", &[("site_name", "")], &[], false)
            .await;
        assert_eq!(r.location(), Some("/admin/settings"));
        assert_eq!(upload::orphan_max_count(), 20);
        assert_eq!(
            c.get("/abcdef1234567890.txt").await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}

#[tokio::test]
async fn invalid_runtime_options_are_rejected() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        let too_big = (AppConfig::get().max_body_mb + 1).to_string();
        for (k, v) in [
            ("upload_image_max_mb", "0"),
            ("upload_file_max_mb", too_big.as_str()),
            ("upload_orphan_max", "abc"),
            ("upload_rate_per_min", "-1"),
            ("indexnow_key", "short"),
            ("indexnow_key", "has/slash-1234"),
        ] {
            a.post_multipart("/admin/settings", &[(k, v)], &[], false)
                .await;
            let n: (i64,) =
                crate::framework::dialect::query_as("SELECT COUNT(*) FROM site_settings")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(n.0, 0, "{k}={v} 는 저장되면 안 된다");
        }
    })
    .await;
}
