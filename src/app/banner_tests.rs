//! 배너·팝업 테스트 (이슈 #154). DB 필요: login_tests.rs 와 같은 환경.
//! 배너는 전역 뷰 값(`promo`)으로 퍼지므로 `with_app_exclusive` 로 돌리고 끝에 전역 값을 지운다.

use crate::app::login_tests::{with_app_exclusive, Client};
use crate::app::services::banner::{self, Banner, BannerInput};
use crate::app::site_tests::{admin, Reset};
use crate::framework::db::DbPool;
use axum::http::StatusCode;
use chrono::{DateTime, Duration, TimeZone, Utc};

const BASE: &str = "/admin/banners";
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

/// 테스트가 패닉해도 전역 값을 지운다
struct ResetPromo;
impl Drop for ResetPromo {
    fn drop(&mut self) {
        banner::reset_for_tests();
    }
}

fn input(kind: &str, title: &str, position: &str) -> BannerInput {
    BannerInput {
        kind: kind.to_string(),
        title: title.to_string(),
        content: format!("<p>{title}-본문</p>"),
        image_path: None,
        link_url: None,
        position: position.to_string(),
        enabled: true,
        starts_at: None,
        ends_at: None,
        sort_order: 0,
    }
}

async fn add(pool: &DbPool, i: BannerInput) -> i64 {
    let id = banner::insert(pool, &i).await.unwrap();
    banner::refresh(pool).await.unwrap();
    id
}

async fn all(pool: &DbPool) -> Vec<Banner> {
    banner::list(pool).await.unwrap()
}

fn form<'a>(kind: &'a str, title: &'a str, position: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("kind", kind),
        ("title", title),
        ("content", "<p>내용</p>"),
        ("position", position),
        ("sort_order", "0"),
        ("enabled", "1"),
    ]
}

async fn body(c: &Client, path: &str) -> String {
    let r = c.fresh().get(path).await;
    assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
    r.body
}

#[test]
fn period_boundaries() {
    let t = |h| Utc.with_ymd_and_hms(2026, 1, 1, h, 0, 0).unwrap();
    let s = Some(t(10));
    let e = Some(t(12));
    assert!(!banner::is_active(s, e, t(10) - Duration::seconds(1)));
    assert!(banner::is_active(s, e, t(10)), "시작 시각은 포함");
    assert!(banner::is_active(s, e, t(12) - Duration::seconds(1)));
    assert!(!banner::is_active(s, e, t(12)), "종료 시각은 제외");
    assert!(banner::is_active(None, None, t(0)));
    assert!(banner::is_active(None, e, t(0)));
    assert!(banner::is_active(s, None, t(23)));
}

#[test]
fn period_input_is_read_as_kst() {
    let got = banner::parse_period("2026-03-01T09:30").unwrap();
    assert_eq!(
        got,
        Some(Utc.with_ymd_and_hms(2026, 3, 1, 0, 30, 0).unwrap())
    );
    assert_eq!(banner::parse_period("  ").unwrap(), None);
    for bad in [
        "내일",
        "2026-13-01T00:00",
        "2038-01-01T00:00",
        "1969-12-31T00:00",
    ] {
        assert!(banner::parse_period(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn kind_enabled_period_and_position_decide_what_shows() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        let now: DateTime<Utc> = Utc::now();
        let day = Duration::days(1);
        for (kind, position) in [("banner", "home_top"), ("popup", "popup")] {
            let mk = |title: &str, enabled: bool, s: Option<_>, e: Option<_>| {
                let mut i = input(kind, &format!("{kind}-{title}"), position);
                i.enabled = enabled;
                i.starts_at = s;
                i.ends_at = e;
                i
            };
            add(&pool, mk("켜짐", true, None, None)).await;
            add(&pool, mk("꺼짐", false, None, None)).await;
            add(&pool, mk("시작전", true, Some(now + day), None)).await;
            add(&pool, mk("기간중", true, Some(now - day), Some(now + day))).await;
            add(&pool, mk("종료후", true, None, Some(now - day))).await;
        }
        let home = body(&c, "/").await;
        for kind in ["banner", "popup"] {
            for (title, shown) in [
                ("켜짐", true),
                ("꺼짐", false),
                ("시작전", false),
                ("기간중", true),
                ("종료후", false),
            ] {
                let marker = format!("{kind}-{title}-본문");
                assert_eq!(home.contains(&marker), shown, "{marker}: {home}");
            }
        }
        // 위치: 홈 전용 배너는 다른 화면에 없고, 팝업은 공통 레이아웃에 있다
        let login = body(&c, "/login").await;
        assert!(!login.contains("banner-켜짐-본문"), "{login}");
        assert!(login.contains("popup-켜짐-본문"), "{login}");
    })
    .await;
}

#[tokio::test]
async fn positions_place_banners() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        crate::framework::dialect::query("INSERT INTO boards (slug, name) VALUES ('free', '자유')")
            .execute(&pool)
            .await
            .unwrap();
        for p in ["site_top", "home_top", "home_bottom", "board_top"] {
            add(&pool, input("banner", &format!("at-{p}"), p)).await;
        }
        let has = |b: &str, p: &str| b.contains(&format!("at-{p}-본문"));
        let home = body(&c, "/").await;
        assert!(has(&home, "site_top") && has(&home, "home_top") && has(&home, "home_bottom"));
        assert!(!has(&home, "board_top"));
        assert!(home.find("at-home_top-본문") < home.find("at-home_bottom-본문"));
        let board = body(&c, "/b/free").await;
        assert!(
            has(&board, "site_top") && has(&board, "board_top"),
            "{board}"
        );
        assert!(!has(&board, "home_top") && !has(&board, "home_bottom"));
    })
    .await;
}

#[tokio::test]
async fn popups_are_capped_ordered_and_closed_until_script_opens_one() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        for n in (1..=7).rev() {
            let mut i = input("popup", &format!("p{n}"), "popup");
            i.sort_order = n;
            add(&pool, i).await;
        }
        let home = body(&c, "/").await;
        assert_eq!(home.matches("<dialog").count(), banner::MAX_POPUPS);
        assert!(home.find("p1-본문") < home.find("p2-본문"));
        assert!(!home.contains("p6-본문"));
        // 서버는 열린 채로 그리지 않는다. 한 번에 하나만 여는 것은 스크립트 몫
        assert!(!home.contains("<dialog open") && home.contains("/public/js/popup.js"));
        assert!(home.contains("data-popup-hide-today"));
        assert!(home.contains("data-popup-close"));
        assert!(home.contains(r#"aria-modal="true""#));
    })
    .await;
}

#[tokio::test]
async fn output_is_sanitized_and_link_validated_on_read() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        let mut i = input("banner", "위험", "home_top");
        i.content = r#"<p onclick="x()">안전</p><script>alert(1)</script>"#.to_string();
        i.link_url = Some("javascript:alert(1)".to_string());
        add(&pool, i).await;
        // 화이트리스트 밖 위치(DB 직접 수정)는 그리지 않는다
        add(&pool, input("banner", "이상위치", "evil\"><x")).await;
        let home = body(&c, "/").await;
        assert!(home.contains("안전"));
        for bad in ["onclick", "alert(1)", "이상위치-본문"] {
            assert!(!home.contains(bad), "{bad}: {home}");
        }
    })
    .await;
}

#[tokio::test]
async fn screens_require_admin() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = (Reset, ResetPromo);
        assert_eq!(c.get(BASE).await.location(), Some("/admin/login"));
        let r = c.post(BASE, &form("banner", "몰래", "home_top")).await;
        assert_ne!(r.status, StatusCode::OK);
        assert!(all(&pool).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn admin_can_create_edit_toggle_and_delete() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        let mut a = admin(&c, &pool).await;
        assert_eq!(a.get(&format!("{BASE}/new")).await.status, StatusCode::OK);
        let r = a
            .post_multipart(
                BASE,
                &form("banner", "새배너", "home_top"),
                &[("image", "a.png", "image/png", PNG)],
                false,
            )
            .await;
        assert_eq!(r.location(), Some(BASE), "{}", r.body);
        let b = all(&pool).await.pop().unwrap();
        let image = b.image_path.clone().unwrap();
        assert!(image.starts_with("/public/uploads/banners/"), "{image}");
        let disk = image.trim_start_matches('/').to_string();
        assert!(std::path::Path::new(&disk).exists());
        let home = body(&c, "/").await;
        assert!(
            home.contains(&image) && home.contains(r#"alt="새배너""#),
            "{home}"
        );

        assert_eq!(a.get(BASE).await.status, StatusCode::OK);
        assert_eq!(
            a.get(&format!("{BASE}/{}/edit", b.id)).await.status,
            StatusCode::OK
        );
        let r = a
            .post_multipart(
                &format!("{BASE}/{}", b.id),
                &form("banner", "바뀐배너", "home_bottom"),
                &[],
                false,
            )
            .await;
        assert_eq!(r.location(), Some(BASE), "{}", r.body);
        let after = all(&pool).await.pop().unwrap();
        assert_eq!(after.title, "바뀐배너");
        assert_eq!(
            after.image_path.as_deref(),
            Some(image.as_str()),
            "이미지 유지"
        );

        a.post(&format!("{BASE}/{}/toggle", b.id), &[]).await;
        assert!(!all(&pool).await[0].enabled);
        assert!(!body(&c, "/").await.contains("바뀐배너"));
        a.post(&format!("{BASE}/{}/toggle", b.id), &[]).await;
        assert!(body(&c, "/").await.contains("바뀐배너"));

        a.post(&format!("{BASE}/{}/delete", b.id), &[]).await;
        assert!(all(&pool).await.is_empty());
        assert!(!std::path::Path::new(&disk).exists(), "이미지 파일 삭제");
        assert!(!body(&c, "/").await.contains("바뀐배너"));
    })
    .await;
}

#[tokio::test]
async fn invalid_input_keeps_form_and_saves_nothing() {
    with_app_exclusive(|c, pool| async move {
        let _reset = (Reset, ResetPromo);
        let mut a = admin(&c, &pool).await;
        let cases: Vec<Vec<(&str, &str)>> = vec![
            form("banner", " ", "home_top"),
            form("banner", "제목", "nowhere"),
            form("slot", "제목", "home_top"),
            [
                form("banner", "제목", "home_top"),
                vec![("link_url", "javascript:x")],
            ]
            .concat(),
            [
                form("banner", "제목", "home_top"),
                vec![
                    ("starts_at", "2030-01-02T00:00"),
                    ("ends_at", "2030-01-01T00:00"),
                ],
            ]
            .concat(),
            vec![
                ("kind", "banner"),
                ("title", "빈것"),
                ("position", "home_top"),
            ],
        ];
        for f in cases {
            let r = a.post_multipart(BASE, &f, &[], false).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{f:?}");
        }
        let r = a
            .post_multipart(
                BASE,
                &form("banner", "가짜이미지", "home_top"),
                &[("image", "a.png", "image/png", b"<svg/>")],
                false,
            )
            .await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(r.body.contains("가짜이미지"), "입력값 유지");
        assert!(all(&pool).await.is_empty());
    })
    .await;
}
