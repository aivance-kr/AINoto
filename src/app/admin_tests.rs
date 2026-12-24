//! 운영자 로그인 · AdminFilter · 대시보드 통합 테스트 (이슈 #79). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::config::AppConfig;
use crate::framework::db::DbPool;

const PW: &str = "password123";
const FAIL: &str = "이메일 또는 비밀번호가 일치하지 않습니다.";

async fn add_admin(pool: &DbPool, email: &str, status: &str) -> i64 {
    let id = add_user(pool, email, status).await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn admin_login(c: &mut Client, email: &str) -> crate::app::login_tests::Res {
    c.post("/admin/login", &[("email", email), ("password", PW)])
        .await
}

#[tokio::test]
async fn login_page_renders_form_with_noindex() {
    with_app(|mut c, _| async move {
        let r = c.get("/admin/login").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains(r#"action="/admin/login""#));
        assert!(r.body.contains("_csrf_token"));
        assert_eq!(r.x_robots.as_deref(), Some("noindex, nofollow"));
    })
    .await;
}

#[tokio::test]
async fn admin_can_login_and_see_dashboard() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        let r = admin_login(&mut c, "root@test.dev").await;
        assert_eq!(r.location(), Some("/admin"));
        let d = c.get("/admin").await;
        assert_eq!(d.status, 200);
        assert!(d.body.contains("/admin/boards"));
        assert!(d.body.contains("/admin/members"));
        assert!(d.body.contains(r#"action="/admin/logout""#));
        assert_eq!(d.x_robots.as_deref(), Some("noindex, nofollow"));
    })
    .await;
}

#[tokio::test]
async fn member_account_cannot_login_at_admin() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "m@test.dev", "active").await;
        let r = admin_login(&mut c, "m@test.dev").await;
        assert!(r.body.contains(FAIL));
        assert!(r.location().is_none());
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

/// 비로그인 때 받은 리다이렉트가 브라우저에 저장되면 로그인 후 회원 메뉴가 대시보드로 간다
#[tokio::test]
async fn login_redirect_is_not_cached_and_member_list_opens_after_login() {
    with_app(|mut c, pool| async move {
        let r = c.get("/admin/members").await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(r.cache_control.as_deref(), Some("no-store"));

        add_admin(&pool, "a@test.dev", "active").await;
        admin_login(&mut c, "a@test.dev").await;
        let r = c.get("/admin/members").await;
        assert!(r.location().is_none());
        assert!(r.body.contains("회원 관리"));
    })
    .await;
}

#[tokio::test]
async fn non_active_admin_cannot_login() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "p@test.dev", "pending").await;
        add_admin(&pool, "w@test.dev", "withdrawn").await;
        for e in ["p@test.dev", "w@test.dev", "nobody@test.dev"] {
            let r = admin_login(&mut c, e).await;
            assert!(r.body.contains(FAIL), "{e}");
        }
    })
    .await;
}

#[tokio::test]
async fn wrong_password_fails() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        let r = c
            .post(
                "/admin/login",
                &[("email", "root@test.dev"), ("password", "wrong-pass-1")],
            )
            .await;
        assert!(r.body.contains(FAIL));
    })
    .await;
}

#[tokio::test]
async fn guest_is_redirected_to_admin_login() {
    with_app(|mut c, _| async move {
        let r = c.get("/admin").await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(r.x_robots.as_deref(), Some("noindex, nofollow"));
    })
    .await;
}

#[tokio::test]
async fn member_session_cannot_enter_admin() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "m@test.dev", "active").await;
        c.post("/login", &[("email", "m@test.dev"), ("password", PW)])
            .await;
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn admin_login_does_not_grant_user_features() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        admin_login(&mut c, "root@test.dev").await;
        // 운영자 세션만으로는 사용자 전용 영역(/my/page, AuthFilter)에 들어갈 수 없다
        let r = c.get("/my/page").await;
        assert!(r.location().unwrap().starts_with("/login?next="));
    })
    .await;
}

#[tokio::test]
async fn logouts_are_independent() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        c.post("/login", &[("email", "root@test.dev"), ("password", PW)])
            .await;
        admin_login(&mut c, "root@test.dev").await;
        assert_eq!(c.get("/admin").await.status, 200);
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
        // 운영자 로그아웃은 사용자 로그인을 유지한다
        let r = c.post("/admin/logout", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
        // 반대로 사용자 로그아웃은 운영자 로그인을 유지한다
        admin_login(&mut c, "root@test.dev").await;
        c.post("/logout", &[]).await;
        assert_eq!(c.get("/admin").await.status, 200);
    })
    .await;
}

#[tokio::test]
async fn user_logout_rotates_session_id_when_admin_session_remains() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        c.post("/login", &[("email", "root@test.dev"), ("password", PW)])
            .await;
        admin_login(&mut c, "root@test.dev").await;
        let before = c.sid().unwrap();
        c.post("/logout", &[]).await;
        // 운영자 세션은 유지되지만 세션 ID 는 새로 발급된다
        assert_eq!(c.get("/admin").await.status, 200);
        assert_ne!(
            Some(before.clone()),
            c.sid(),
            "로그아웃 후 세션 ID 가 바뀌어야 한다"
        );
        // 이전(유출 가능) 세션 ID 로는 운영자 영역에 들어갈 수 없다
        let mut old = c.fresh();
        old.set_sid(&before);
        assert_eq!(old.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn demoted_or_withdrawn_admin_session_is_rejected() {
    with_app(|mut c, pool| async move {
        let id = add_admin(&pool, "root@test.dev", "active").await;
        admin_login(&mut c, "root@test.dev").await;
        assert_eq!(c.get("/admin").await.status, 200);
        crate::framework::dialect::query("UPDATE users SET role = 'member' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
        // 되살려도 세션이 파기되어 다시 로그인해야 한다
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn logged_in_admin_visiting_login_goes_to_dashboard() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        admin_login(&mut c, "root@test.dev").await;
        assert_eq!(c.get("/admin/login").await.location(), Some("/admin"));
    })
    .await;
}

#[tokio::test]
async fn admin_throttle_is_separate_from_user_throttle() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        let max = AppConfig::get().login_max_attempts;
        // 사용자 로그인 화면에서 같은 계정으로 실패를 쌓아도
        for _ in 0..max {
            c.post(
                "/login",
                &[("email", "root@test.dev"), ("password", "wrong-pass-1")],
            )
            .await;
        }
        let r = c
            .post("/login", &[("email", "root@test.dev"), ("password", PW)])
            .await;
        assert!(r.body.contains("너무 많습니다"));
        // 운영자 로그인은 잠기지 않는다
        let r = admin_login(&mut c, "root@test.dev").await;
        assert_eq!(r.location(), Some("/admin"));
    })
    .await;
}

#[tokio::test]
async fn admin_lockout_after_max_attempts() {
    with_app(|mut c, pool| async move {
        add_admin(&pool, "root@test.dev", "active").await;
        for _ in 0..AppConfig::get().login_max_attempts {
            let r = c
                .post(
                    "/admin/login",
                    &[("email", "root@test.dev"), ("password", "wrong-pass-1")],
                )
                .await;
            assert!(r.body.contains(FAIL));
        }
        let r = admin_login(&mut c, "root@test.dev").await;
        assert!(r.body.contains("너무 많습니다"));
        assert!(r.location().is_none());
    })
    .await;
}
