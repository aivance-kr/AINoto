//! 운영자 회원 관리 통합 테스트 (이슈 #81). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, with_app_exclusive, Client};
use crate::app::services::{mailer, member_admin, password_reset};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn make_admin(pool: &DbPool, email: &str) -> i64 {
    let id = add_user(pool, email, "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn login_admin(c: &mut Client, email: &str) {
    let r = c
        .post("/admin/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
}

/// 로그인한 운영자 하나(root@test.dev)와 그 id.
async fn setup_admin(c: &mut Client, pool: &DbPool) -> i64 {
    let id = make_admin(pool, "root@test.dev").await;
    login_admin(c, "root@test.dev").await;
    id
}

async fn bulk_users(pool: &DbPool, n: i64, prefix: &str) {
    for i in 0..n {
        crate::framework::dialect::query(
            "INSERT INTO users (email, password_hash, nickname, role, status) \
             VALUES (?, 'x', ?, 'member', 'active')",
        )
        .bind(format!("{prefix}{i:02}@test.dev"))
        .bind(format!("{prefix}닉{i:02}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn col(pool: &DbPool, id: i64, column: &str) -> String {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {column} FROM users WHERE id = ?"
    )))
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn guest_and_member_cannot_access() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "m@test.dev", "active").await;
        assert_eq!(
            c.get("/admin/members").await.location(),
            Some("/admin/login")
        );
        c.post("/login", &[("email", "m@test.dev"), ("password", PW)])
            .await;
        assert_eq!(
            c.get("/admin/members").await.location(),
            Some("/admin/login")
        );
        let r = c
            .post(
                &format!("/admin/members/{id}/withdraw"),
                &[("confirm_email", "m@test.dev")],
            )
            .await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(col(&pool, id, "status").await, "active");
    })
    .await;
}

#[tokio::test]
async fn list_search_by_email_and_nickname() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        bulk_users(&pool, 3, "alpha").await;
        bulk_users(&pool, 2, "beta").await;
        let r = c.get("/admin/members?q=alpha").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("alpha00@test.dev") && !r.body.contains("beta00@test.dev"));
        // 닉네임 검색
        let r = c.get("/admin/members?q=beta닉01&field=nickname").await;
        assert!(r.body.contains("beta01@test.dev") && !r.body.contains("beta00@test.dev"));
        // 필드 한정: 이메일 필드에서 닉네임 문자열은 안 걸린다
        let r = c.get("/admin/members?q=beta닉01&field=email").await;
        assert!(!r.body.contains("beta01@test.dev"));
        // LIKE 와일드카드는 이스케이프된다
        let r = c.get("/admin/members?q=%25").await;
        assert!(!r.body.contains("alpha00@test.dev"));
    })
    .await;
}

#[tokio::test]
async fn paging_keeps_query_across_list_detail_and_edit() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        bulk_users(&pool, 45, "pg").await;
        let r = c.get("/admin/members?q=pg&field=email").await;
        assert!(r.body.contains("pg44@test.dev") && !r.body.contains("pg00@test.dev"));
        // 페이지 링크는 검색어·필드를 유지한다
        assert!(
            r.body.contains("?q=pg&amp;field=email&amp;page=2")
                || r.body.contains("?q=pg&field=email&page=2")
        );
        let r = c.get("/admin/members?q=pg&field=email&page=3").await;
        assert!(r.body.contains("pg00@test.dev") && !r.body.contains("pg44@test.dev"));
        // 상세·수정 링크도 목록 쿼리를 달고 간다
        let id: i64 = crate::framework::dialect::query_scalar(
            "SELECT id FROM users WHERE email = 'pg00@test.dev'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(r.body.contains(&format!("/admin/members/{id}?q=pg")));
        let r = c
            .get(&format!("/admin/members/{id}?q=pg&field=email&page=3"))
            .await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("page=3") && r.body.contains("목록"));
        let r = c
            .get(&format!("/admin/members/{id}/edit?q=pg&field=email&page=3"))
            .await;
        assert!(r.body.contains(&format!(
            r#"action="/admin/members/{id}?q=pg&amp;field=email&amp;page=3""#
        )));
        // 수정 후에도 같은 쿼리로 상세에 돌아온다
        let r = c
            .post(
                &format!("/admin/members/{id}?q=pg&field=email&page=3"),
                &[
                    ("nickname", "새닉네임"),
                    ("role", "member"),
                    ("status", "active"),
                ],
            )
            .await;
        assert_eq!(
            r.location(),
            Some(format!("/admin/members/{id}?q=pg&field=email&page=3").as_str())
        );
    })
    .await;
}

#[tokio::test]
async fn update_nickname_role_status() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        let id = add_user(&pool, "u@test.dev", "pending").await;
        let r = c
            .post(
                &format!("/admin/members/{id}"),
                &[
                    ("nickname", " 바뀐이름 "),
                    ("role", "admin"),
                    ("status", "active"),
                    ("current_password", PW),
                ],
            )
            .await;
        assert_eq!(r.location(), Some(format!("/admin/members/{id}").as_str()));
        assert_eq!(col(&pool, id, "nickname").await, "바뀐이름");
        assert_eq!(col(&pool, id, "role").await, "admin");
        assert_eq!(col(&pool, id, "status").await, "active");
        // 허용되지 않은 값은 거부(탈퇴는 전용 화면으로만)
        for (nick, role, status) in [
            ("가", "member", "active"),
            ("정상닉", "root", "active"),
            ("정상닉", "member", "withdrawn"),
        ] {
            c.post(
                &format!("/admin/members/{id}"),
                &[("nickname", nick), ("role", role), ("status", status)],
            )
            .await;
        }
        assert_eq!(col(&pool, id, "nickname").await, "바뀐이름");
        assert_eq!(col(&pool, id, "role").await, "admin");
        assert_eq!(col(&pool, id, "status").await, "active");
        assert_eq!(c.get("/admin/members/99999").await.status, 404);
    })
    .await;
}

#[tokio::test]
async fn last_admin_cannot_be_demoted_or_deactivated_or_withdrawn() {
    with_app(|mut c, pool| async move {
        let me = setup_admin(&mut c, &pool).await;
        // 유일한 운영자: 강등·상태 변경 모두 거부
        for (role, status) in [("member", "active"), ("admin", "pending")] {
            let r = c
                .post(
                    &format!("/admin/members/{me}"),
                    &[
                        ("nickname", "루트"),
                        ("role", role),
                        ("status", status),
                        ("confirm_self", "1"),
                        ("current_password", PW),
                    ],
                )
                .await;
            assert!(r.location().is_some());
            assert_eq!(col(&pool, me, "role").await, "admin");
            assert_eq!(col(&pool, me, "status").await, "active");
        }
        let r = c.get(&format!("/admin/members/{me}/edit")).await;
        assert_eq!(r.status, 200);
        // 마지막 운영자는 닉네임은 바꿀 수 있다
        c.post(
            &format!("/admin/members/{me}"),
            &[
                ("nickname", "루트새"),
                ("role", "admin"),
                ("status", "active"),
            ],
        )
        .await;
        assert_eq!(col(&pool, me, "nickname").await, "루트새");
        // 강제 탈퇴도 거부(자기 자신 포함)
        c.post(
            &format!("/admin/members/{me}/withdraw"),
            &[("confirm_email", "root@test.dev")],
        )
        .await;
        assert_eq!(col(&pool, me, "status").await, "active");
    })
    .await;
}

#[tokio::test]
async fn two_active_admins_allow_demoting_one() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        // 두 번째 운영자는 pending 이라 '활성 운영자'가 아니다 → root 가 유일한 활성 운영자
        let other = make_admin(&pool, "o@test.dev").await;
        crate::framework::dialect::query("UPDATE users SET status = 'pending' WHERE id = ?")
            .bind(other)
            .execute(&pool)
            .await
            .unwrap();
        // root 를 지키는지는 위 테스트가 다루고, 여기서는 활성 운영자 2명일 때 한 명 강등은 허용
        crate::framework::dialect::query("UPDATE users SET status = 'active' WHERE id = ?")
            .bind(other)
            .execute(&pool)
            .await
            .unwrap();
        c.post(
            &format!("/admin/members/{other}"),
            &[
                ("nickname", "오오"),
                ("role", "member"),
                ("status", "active"),
                ("current_password", PW),
            ],
        )
        .await;
        assert_eq!(col(&pool, other, "role").await, "member");
    })
    .await;
}

#[tokio::test]
async fn self_demotion_needs_confirmation() {
    with_app(|mut c, pool| async move {
        let me = setup_admin(&mut c, &pool).await;
        make_admin(&pool, "second@test.dev").await;
        let body = [
            ("nickname", "루트"),
            ("role", "member"),
            ("status", "active"),
        ];
        // 확인 없이는 강등되지 않고, 확인 화면(수정 폼)으로 돌아간다
        let r = c.post(&format!("/admin/members/{me}"), &body).await;
        assert!(r.location().is_some());
        assert_eq!(col(&pool, me, "role").await, "admin");
        let edit = c.get(&format!("/admin/members/{me}/edit")).await;
        assert!(edit.body.contains("confirm_self"));
        // 확인하면 강등되고 운영자 세션은 끊긴다
        let mut with_confirm = body.to_vec();
        with_confirm.push(("confirm_self", "1"));
        with_confirm.push(("current_password", PW));
        c.post(&format!("/admin/members/{me}"), &with_confirm).await;
        assert_eq!(col(&pool, me, "role").await, "member");
        assert_eq!(c.get("/admin").await.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn force_withdraw_anonymizes_and_blocks_login() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        let id = add_user(&pool, "gone@test.dev", "active").await;
        let mut victim = c.fresh();
        let r = victim
            .post("/login", &[("email", "gone@test.dev"), ("password", PW)])
            .await;
        assert_ne!(r.location(), Some("/login"));
        // 확인 이메일이 틀리면 거부
        c.post(
            &format!("/admin/members/{id}/withdraw"),
            &[("confirm_email", "wrong@test.dev")],
        )
        .await;
        assert_eq!(col(&pool, id, "status").await, "active");
        let r = c
            .post(
                &format!("/admin/members/{id}/withdraw?q=gone"),
                &[("confirm_email", "gone@test.dev")],
            )
            .await;
        assert_eq!(r.location(), Some("/admin/members?q=gone"));
        assert_eq!(col(&pool, id, "status").await, "withdrawn");
        assert_eq!(
            col(&pool, id, "email").await,
            format!("withdrawn-{id}@invalid")
        );
        assert_eq!(col(&pool, id, "nickname").await, "탈퇴한 회원");
        // 로그인 불가 + 남은 세션도 다음 요청에서 거부
        let r = c
            .fresh()
            .post("/login", &[("email", "gone@test.dev"), ("password", PW)])
            .await;
        assert!(r.body.contains("이메일 또는 비밀번호가 일치하지 않습니다."));
        let r = victim.get("/me").await;
        assert_eq!(r.status, 303, "탈퇴 회원의 기존 세션이 통과함");
        // 탈퇴 회원은 수정 불가
        c.post(
            &format!("/admin/members/{id}"),
            &[
                ("nickname", "되살림"),
                ("role", "member"),
                ("status", "active"),
            ],
        )
        .await;
        assert_eq!(col(&pool, id, "status").await, "withdrawn");
        assert_eq!(col(&pool, id, "nickname").await, "탈퇴한 회원");
    })
    .await;
}

// ---- 메일 없는 데스크톱 프로필 (이슈 #101) ----

#[tokio::test]
async fn offline_reset_link_lets_member_set_new_password_once() {
    with_app_exclusive(|mut c, pool| async move {
        let _offline = mailer::OfflineGuard::new();
        setup_admin(&mut c, &pool).await;
        let id = add_user(&pool, "m@test.dev", "active").await;
        assert!(c
            .get(&format!("/admin/members/{id}"))
            .await
            .body
            .contains("비밀번호 재설정 링크 만들기"));

        let r = c
            .post(&format!("/admin/members/{id}/reset-link"), &[])
            .await;
        assert_eq!(r.status, 200);
        assert_eq!(r.cache_control.as_deref(), Some("private, no-store"));
        let token = link_token(&r.body);

        c.post("/logout", &[]).await;
        let fields = [
            ("token", token.as_str()),
            ("password", "brand-new-pw1"),
            ("password_confirm", "brand-new-pw1"),
        ];
        c.post("/password/reset", &fields).await;
        let hash = col(&pool, id, "password_hash").await;
        assert!(crate::app::services::auth::verify_password(
            "brand-new-pw1",
            Some(&hash)
        ));
        // 같은 링크는 다시 쓸 수 없다
        let again = [
            ("token", token.as_str()),
            ("password", "another-pw-22"),
            ("password_confirm", "another-pw-22"),
        ];
        c.post("/password/reset", &again).await;
        assert_eq!(col(&pool, id, "password_hash").await, hash);
    })
    .await;
}

#[tokio::test]
async fn offline_reset_link_is_refused_for_admins_and_inactive_members() {
    with_app_exclusive(|mut c, pool| async move {
        let _offline = mailer::OfflineGuard::new();
        setup_admin(&mut c, &pool).await;
        let other_admin = make_admin(&pool, "other@test.dev").await;
        let pending = add_user(&pool, "p@test.dev", "pending").await;
        for id in [other_admin, pending] {
            let r = c
                .post(&format!("/admin/members/{id}/reset-link"), &[])
                .await;
            assert_eq!(r.location(), Some(format!("/admin/members/{id}").as_str()));
        }
        assert_eq!(reset_tokens(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn reset_link_does_not_exist_when_mail_works_or_for_non_admins() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "m@test.dev", "active").await;
        let path = format!("/admin/members/{id}/reset-link");
        assert_eq!(c.post(&path, &[]).await.location(), Some("/admin/login"));
        setup_admin(&mut c, &pool).await;
        assert_eq!(c.post(&path, &[]).await.status, 404);
        assert!(!c
            .get(&format!("/admin/members/{id}"))
            .await
            .body
            .contains("비밀번호 재설정 링크"));
        assert_eq!(reset_tokens(&pool).await, 0);
    })
    .await;
}

/// 역할이 바뀌면 남은 링크는 못 쓴다. 역할이 그대로인 수정은 링크를 건드리지 않는다(이슈 #109).
#[tokio::test]
async fn role_change_invalidates_outstanding_reset_link() {
    with_app_exclusive(|mut c, pool| async move {
        let _offline = mailer::OfflineGuard::new();
        setup_admin(&mut c, &pool).await;
        let id = add_user(&pool, "m@test.dev", "active").await;
        let path = format!("/admin/members/{id}");
        let r = c.post(&format!("{path}/reset-link"), &[]).await;
        let token = link_token(&r.body);
        let before = col(&pool, id, "password_hash").await;

        for (role, usable) in [("member", true), ("admin", false)] {
            c.post(
                &path,
                &[
                    ("nickname", "새이름"),
                    ("role", role),
                    ("status", "active"),
                    ("current_password", PW),
                ],
            )
            .await;
            assert_eq!(col(&pool, id, "role").await, role);
            assert_eq!(
                password_reset::token_usable(&pool, &token).await.unwrap(),
                usable,
                "role={role}"
            );
        }
        let fields = [
            ("token", token.as_str()),
            ("password", "brand-new-pw1"),
            ("password_confirm", "brand-new-pw1"),
        ];
        c.fresh().post("/password/reset", &fields).await;
        assert_eq!(col(&pool, id, "password_hash").await, before);
    })
    .await;
}

/// 강등 직후 재설정 링크로 계정을 넘겨받지 못하게, 강등에는 본인 비밀번호를 다시 받는다(이슈 #109).
#[tokio::test]
async fn demoting_an_admin_needs_the_actors_password() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        let other = make_admin(&pool, "other@test.dev").await;
        let path = format!("/admin/members/{other}");
        assert!(c
            .get(&format!("{path}/edit"))
            .await
            .body
            .contains("current_password"));
        let body = [
            ("nickname", "다른이"),
            ("role", "member"),
            ("status", "active"),
        ];
        let edit = format!("{path}/edit");
        assert_eq!(c.post(&path, &body).await.location(), Some(edit.as_str()));
        assert_eq!(col(&pool, other, "role").await, "admin");
        let mut wrong = body.to_vec();
        wrong.push(("current_password", "wrong-password"));
        assert_eq!(c.post(&path, &wrong).await.location(), Some(edit.as_str()));
        assert_eq!(col(&pool, other, "role").await, "admin");
        let mut right = body.to_vec();
        right.push(("current_password", PW));
        assert_eq!(c.post(&path, &right).await.location(), Some(path.as_str()));
        assert_eq!(col(&pool, other, "role").await, "member");
    })
    .await;
}

/// 승격에도 비밀번호를 받는다. 아니면 세션만 훔친 사람이 자기 회원 계정을 운영자로 올린 뒤 그 계정의
/// 비밀번호로 강등 확인을 통과한다(이슈 #109).
#[tokio::test]
async fn promoting_a_member_needs_the_actors_password() {
    with_app(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        let id = add_user(&pool, "m@test.dev", "active").await;
        let path = format!("/admin/members/{id}");
        let edit = format!("{path}/edit");
        assert!(c.get(&edit).await.body.contains("current_password"));
        let body = [
            ("nickname", "회원님"),
            ("role", "admin"),
            ("status", "active"),
        ];
        assert_eq!(c.post(&path, &body).await.location(), Some(edit.as_str()));
        assert_eq!(col(&pool, id, "role").await, "member");
        let mut right = body.to_vec();
        right.push(("current_password", PW));
        assert_eq!(c.post(&path, &right).await.location(), Some(path.as_str()));
        assert_eq!(col(&pool, id, "role").await, "admin");
    })
    .await;
}

/// 컨트롤러의 확인을 지나친 뒤 역할이 바뀌어도 서비스가 잠근 행으로 다시 판정한다(이슈 #109).
#[tokio::test]
async fn services_recheck_role_inside_the_transaction() {
    with_app(|_c, pool| async move {
        make_admin(&pool, "root@test.dev").await;
        let admin = make_admin(&pool, "other@test.dev").await;
        let pending = add_user(&pool, "p@test.dev", "pending").await;
        let member = add_user(&pool, "m@test.dev", "active").await;
        for id in [admin, pending, 99_999] {
            let t = password_reset::issue_member_reset_token(&pool, id).await;
            assert_eq!(t.unwrap(), None);
        }
        assert_eq!(reset_tokens(&pool).await, 0);
        let t = password_reset::issue_member_reset_token(&pool, member).await;
        assert!(t.unwrap().is_some());

        let demote = member_admin::update(&pool, admin, "다른이", "member", "active", false).await;
        assert_eq!(demote.unwrap(), member_admin::Outcome::NeedsPassword);
        assert_eq!(col(&pool, admin, "role").await, "admin");
        let promote = member_admin::update(&pool, member, "회원님", "admin", "active", false).await;
        assert_eq!(promote.unwrap(), member_admin::Outcome::NeedsPassword);
        assert_eq!(col(&pool, member, "role").await, "member");
    })
    .await;
}

/// 재설정 링크 본문에서 토큰 원문을 꺼낸다.
fn link_token(body: &str) -> String {
    body.split_once("/password/reset?token=")
        .expect("재설정 링크")
        .1
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
        .collect()
}

async fn reset_tokens(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM email_tokens WHERE kind = 'reset'",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 운영자 승인은 이메일 소유를 확인한 것이 아니다. 메일 설정과 상관없이 인증 시각을 남기지 않는다.
#[tokio::test]
async fn approval_activates_without_marking_email_verified() {
    with_app_exclusive(|mut c, pool| async move {
        setup_admin(&mut c, &pool).await;
        let fields = [
            ("nickname", "승인"),
            ("role", "member"),
            ("status", "active"),
        ];
        let verified = "SELECT COUNT(*) FROM users WHERE id = ? AND email_verified_at IS NOT NULL";
        for offline in [false, true] {
            let _guard = offline.then(mailer::OfflineGuard::new);
            let id = add_user(&pool, &format!("p-{offline}@test.dev"), "pending").await;
            c.post(&format!("/admin/members/{id}"), &fields).await;
            assert_eq!(col(&pool, id, "status").await, "active");
            let n: i64 = crate::framework::dialect::query_scalar(verified)
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "offline={offline}");
        }
    })
    .await;
}
