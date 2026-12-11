//! 공지글(상단 고정) 통합 테스트 (이슈 #119). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn add_board(pool: &DbPool, skin: &str) -> i64 {
    crate::framework::dialect::insert_id("INSERT INTO boards (slug, name, per_page, perm_write, skin) VALUES ('free', '자유', 2, 'member', ?)")
        .bind(skin)
        .fetch(pool)
        .await
        .unwrap()
         as i64
}

async fn make_admin(pool: &DbPool, id: i64) {
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn add_post(pool: &DbPool, board_id: i64, user_id: i64, title: &str, notice: bool) -> i64 {
    crate::framework::dialect::insert_id("INSERT INTO posts (board_id, user_id, title, content, summary, is_notice) VALUES (?, ?, ?, '<p>c</p>', 'c', ?)")
        .bind(board_id)
        .bind(user_id)
        .bind(title)
        .bind(notice)
        .fetch(pool)
        .await
        .unwrap()
         as i64
}

async fn is_notice(pool: &DbPool, id: i64) -> bool {
    crate::framework::dialect::query_scalar("SELECT is_notice FROM posts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn post_count(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM posts")
        .fetch_one(pool)
        .await
        .unwrap()
}

const FORM: [(&str, &str); 2] = [("title", "공지 제목"), ("content", "<p>본문</p>")];

#[tokio::test]
async fn only_admin_sees_checkbox_and_can_create_notice() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "list").await;
        add_user(&pool, "m@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;

        login(&mut c, "m@test.dev").await;
        assert!(!c
            .get("/b/free/write")
            .await
            .body
            .contains(r#"name="is_notice""#));
        // 회원이 값을 직접 보내도 무시
        let mut f = FORM.to_vec();
        f.push(("is_notice", "1"));
        c.post("/b/free/write", &f).await;
        assert_eq!(post_count(&pool).await, 1);
        let id: i64 = crate::framework::dialect::query_scalar("SELECT MAX(id) FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!is_notice(&pool, id).await, "회원은 공지 지정 불가");

        let mut a = c.fresh();
        login(&mut a, "admin@test.dev").await;
        assert!(a
            .get("/b/free/write")
            .await
            .body
            .contains(r#"name="is_notice""#));
        a.post("/b/free/write", &f).await;
        let nid: i64 = crate::framework::dialect::query_scalar("SELECT MAX(id) FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(is_notice(&pool, nid).await, "운영자는 공지 지정 가능");
    })
    .await;
}

#[tokio::test]
async fn notices_pinned_on_first_page_only_and_not_duplicated() {
    for skin in ["list", "blog", "gallery", "faq"] {
        with_app(move |mut c, pool| async move {
            let bid = add_board(&pool, skin).await;
            let uid = add_user(&pool, "m@test.dev", "active").await;
            let n = add_post(&pool, bid, uid, "공지-하나", true).await;
            for i in 1..=3 {
                add_post(&pool, bid, uid, &format!("일반-{i}"), false).await;
            }
            // 공지는 가장 오래됐어도 1페이지 맨 위
            let p1 = c.get("/b/free").await.body;
            let pos_notice = p1.find("공지-하나").expect("공지 표시");
            let pos_normal = p1.find("일반-3").expect("일반 글 표시");
            assert!(pos_notice < pos_normal, "[{skin}] 공지가 위에 있어야 함");
            assert_eq!(p1.matches("공지-하나").count(), 1, "중복 표시 금지");
            // 2페이지에는 공지가 없다 (일반 글 3건 / per_page 2)
            let p2 = c.get("/b/free?page=2").await.body;
            assert!(!p2.contains("공지-하나"), "[{skin}] 2페이지에는 공지 없음");
            // 검색 중에는 일반 글처럼 취급(고정 없음, 조건에 맞으면 한 번만)
            let s = c.get("/b/free?q=%EA%B3%B5%EC%A7%80").await.body;
            assert_eq!(s.matches("공지-하나").count(), 1);
            assert!(
                !s.contains(r#"data-notice"#),
                "[{skin}] 검색 중에는 고정 안 함"
            );
            let _ = n;
        })
        .await;
    }
}

#[tokio::test]
async fn max_five_notices_per_board() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "list").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;
        login(&mut c, "admin@test.dev").await;
        for i in 0..5 {
            add_post(&pool, bid, admin, &format!("공지{i}"), true).await;
        }
        let mut f = FORM.to_vec();
        f.push(("is_notice", "1"));
        let r = c.post("/b/free/write", &f).await;
        assert_eq!(r.status, 200, "폼 재표시");
        assert!(r.body.contains("최대 5개"), "오류 안내");
        assert_eq!(post_count(&pool).await, 5, "6번째 공지는 저장 안 됨");
        // 일반 글은 계속 쓸 수 있다
        c.post("/b/free/write", &FORM).await;
        assert_eq!(post_count(&pool).await, 6);
    })
    .await;
}

#[tokio::test]
async fn edit_keeps_or_toggles_notice_by_role() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "list").await;
        let author = add_user(&pool, "a@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;
        // 작성자가 쓴 공지(예: 운영자 시절) 를 작성자(현재 일반 회원)가 수정해도 공지 상태 유지
        let id = add_post(&pool, bid, author, "공지", true).await;
        login(&mut c, "a@test.dev").await;
        c.post(&format!("/b/free/{id}/edit"), &FORM).await;
        assert!(
            is_notice(&pool, id).await,
            "비운영자 수정은 공지 상태를 바꾸지 않음"
        );

        let mut a = c.fresh();
        login(&mut a, "admin@test.dev").await;
        // 체크박스를 보내지 않으면 해제
        a.post(&format!("/b/free/{id}/edit"), &FORM).await;
        assert!(!is_notice(&pool, id).await, "운영자는 해제 가능");
        let mut f = FORM.to_vec();
        f.push(("is_notice", "1"));
        a.post(&format!("/b/free/{id}/edit"), &f).await;
        assert!(is_notice(&pool, id).await, "운영자는 지정 가능");
    })
    .await;
}
