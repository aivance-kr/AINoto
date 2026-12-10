//! 금칙어 운영 화면 통합 테스트 (이슈 #122 후속). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;
use axum::http::StatusCode;

const PW: &str = "password123";
const BASE: &str = "/admin/words";

/// 게시판 `free` 와 회원·운영자를 만들고 (글 id) 를 돌려준다.
async fn setup(pool: &DbPool) -> i64 {
    let uid = add_user(pool, "w@test.dev", "active").await;
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page) VALUES ('free', '자유', 10)",
    )
    .fetch(pool)
    .await
    .unwrap();
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, '제목', '<p>본문</p>', '본문')",
    )
    .bind(board as i64)
    .bind(uid)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn member(base: &Client) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", "w@test.dev"), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

async fn admin(base: &Client) -> Client {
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

async fn words(pool: &DbPool) -> Vec<String> {
    crate::framework::dialect::query_scalar("SELECT word FROM blocked_words ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn id_of(pool: &DbPool, word: &str) -> i64 {
    crate::framework::dialect::query_scalar("SELECT id FROM blocked_words WHERE word = ?")
        .bind(word)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn comment(c: &mut Client, pool: &DbPool, post: i64, content: &str) -> String {
    c.post(&format!("/b/free/{post}/comments"), &[("content", content)])
        .await;
    crate::framework::dialect::query_scalar("SELECT status FROM comments WHERE content = ?")
        .bind(content)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn initial_words_are_seeded_and_listed() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let seeded = ["카지노", "바카라", "대출", "텔레그램", "성인"];
        assert_eq!(words(&pool).await, seeded);
        let body = admin(&c).await.get(BASE).await.body;
        for w in seeded {
            assert!(body.contains(w), "목록에 {w} 없음");
        }
        assert!(body.contains("name=\"_csrf_token\""));
        assert!(body.contains("href=\"/admin/words\""), "내비 링크 없음");
    })
    .await;
}

#[tokio::test]
async fn added_word_holds_comments_until_deleted() {
    with_app(|c, pool| async move {
        let post = setup(&pool).await;
        let mut m = member(&c).await;
        let mut a = admin(&c).await;
        assert_eq!(comment(&mut m, &pool, post, "Bitcoin 1").await, "approved");

        // 앞뒤 공백은 버리고 저장한다
        let r = a.post(BASE, &[("word", "  bitCOIN ")]).await;
        assert_eq!(r.location(), Some(BASE));
        assert!(words(&pool).await.contains(&"bitCOIN".to_string()));
        assert_eq!(comment(&mut m, &pool, post, "BITCOIN 2").await, "pending");

        let id = id_of(&pool, "bitCOIN").await;
        let r = a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(r.location(), Some(BASE));
        assert_eq!(comment(&mut m, &pool, post, "Bitcoin 3").await, "approved");

        // 초기 단어도 지울 수 있다
        let id = id_of(&pool, "텔레그램").await;
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(comment(&mut m, &pool, post, "텔레그램").await, "approved");
        // 이미 지운 단어
        let r = a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    })
    .await;
}

#[tokio::test]
async fn invalid_and_duplicate_words_are_rejected() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let mut a = admin(&c).await;
        let before = words(&pool).await;
        let long = "가".repeat(51);
        for (input, message) in [
            ("   ", "금칙어를 입력해 주세요."),
            (long.as_str(), "금칙어는 50자 이하여야 합니다."),
            ("카지노", "이미 등록된 금칙어입니다."),
        ] {
            a.post(BASE, &[("word", input)]).await;
            let body = a.get(BASE).await.body;
            assert!(body.contains(message), "{message}");
        }
        assert_eq!(words(&pool).await, before);

        // 경계값 50자는 저장
        a.post(BASE, &[("word", &"가".repeat(50))]).await;
        assert_eq!(words(&pool).await.len(), before.len() + 1);
    })
    .await;
}

#[tokio::test]
async fn only_admin_can_manage_words() {
    with_app(|c, pool| async move {
        setup(&pool).await;
        let id = id_of(&pool, "카지노").await;
        let before = words(&pool).await;
        for mut v in [c.fresh(), member(&c).await] {
            assert_eq!(v.get(BASE).await.location(), Some("/admin/login"));
            for (path, form) in [
                (BASE.to_string(), vec![("word", "몰래")]),
                (format!("{BASE}/{id}/delete"), vec![]),
            ] {
                let r = v.post(&path, &form).await;
                assert_eq!(r.location(), Some("/admin/login"), "{path}");
            }
        }
        assert_eq!(words(&pool).await, before);
    })
    .await;
}
