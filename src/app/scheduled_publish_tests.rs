//! 예약 발행 통합 테스트 (이슈 #134). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn as_user(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

async fn setup(pool: &DbPool) -> (i64, i64) {
    let bid = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write) VALUES ('free', '자유', 20, 'member')",
    )
    .fetch(pool)
    .await
    .unwrap() as i64;
    let author = add_user(pool, "author@test.dev", "active").await;
    add_user(pool, "other@test.dev", "active").await;
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    (bid, author)
}

/// `offset_secs` 만큼 지금에서 떨어진 UTC 시각으로 예약된 글을 넣는다(음수면 이미 지난 예약).
async fn add_scheduled(pool: &DbPool, bid: i64, uid: i64, title: &str, offset_secs: i64) -> i64 {
    let t = chrono::Utc::now() + chrono::Duration::seconds(offset_secs);
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, published_at) \
         VALUES (?, ?, ?, '<p>본문</p>', '요약', ?)",
    )
    .bind(bid)
    .bind(uid)
    .bind(title)
    .bind(crate::app::services::db_compat::db_time(t))
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn views(pool: &DbPool, id: i64) -> i32 {
    crate::framework::dialect::query_scalar("SELECT view_count FROM posts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn scheduled_post_is_hidden_from_guests_and_others_but_not_author_or_admin() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_scheduled(&pool, bid, author, "예약된글", 3600).await;

        let mut guest = c.fresh();
        assert!(!guest.get("/b/free").await.body.contains("예약된글"));
        assert_eq!(guest.get(&format!("/b/free/{id}")).await.status, 404);

        let mut other = as_user(&c, "other@test.dev").await;
        assert!(!other.get("/b/free").await.body.contains("예약된글"));
        assert_eq!(other.get(&format!("/b/free/{id}")).await.status, 404);

        for email in ["author@test.dev", "admin@test.dev"] {
            let mut u = as_user(&c, email).await;
            assert!(u.get("/b/free").await.body.contains("예약된글"), "{email}");
            let r = u.get(&format!("/b/free/{id}")).await;
            assert_eq!(r.status, 200, "{email}");
            assert!(r.body.contains("예약 발행"), "{email}");
        }
        // 공개 전에는 조회수가 오르지 않는다
        assert_eq!(views(&pool, id).await, 0);
    })
    .await;
}

#[tokio::test]
async fn due_post_is_visible_to_everyone_and_counts_views() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_scheduled(&pool, bid, author, "지난예약", -60).await;
        let mut guest = c.fresh();
        assert!(guest.get("/b/free").await.body.contains("지난예약"));
        let r = guest.get(&format!("/b/free/{id}")).await;
        assert_eq!(r.status, 200);
        assert!(!r.body.contains("공개됩니다"));
        assert_eq!(views(&pool, id).await, 1);
    })
    .await;
}

#[tokio::test]
async fn sitemap_excludes_scheduled_until_due() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let future = add_scheduled(&pool, bid, author, "미래", 3600).await;
        let past = add_scheduled(&pool, bid, author, "과거", -60).await;
        let mut g = c.fresh();
        let xml = g.get("/sitemap.xml").await.body;
        assert!(xml.contains(&format!("/b/free/{past}")));
        assert!(!xml.contains(&format!("/b/free/{future}")));
    })
    .await;
}

#[tokio::test]
async fn write_form_schedules_and_clearing_publishes_now() {
    with_app(|c, pool| async move {
        let (_bid, _author) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        let mut viewer = as_user(&c, "author@test.dev").await;
        assert!(viewer
            .get("/b/free/write")
            .await
            .body
            .contains(r#"name="published_at""#));
        // 먼 미래(서울 시각) 예약
        a.post(
            "/b/free/write",
            &[
                ("title", "예약글"),
                ("content", "<p>x</p>"),
                ("published_field", "1"),
                ("published_at", "2036-01-01T09:00"),
            ],
        )
        .await;
        let (id, at): (i64, Option<chrono::DateTime<chrono::Utc>>) =
            crate::framework::dialect::query_as("SELECT id, published_at FROM posts")
                .fetch_one(&pool)
                .await
                .unwrap();
        // 서울 09:00 = UTC 00:00
        assert_eq!(at.unwrap().to_rfc3339(), "2036-01-01T00:00:00+00:00");
        assert_eq!(c.fresh().get(&format!("/b/free/{id}")).await.status, 404);
        // 수정 폼은 서울 시각으로 채운다
        let edit = viewer.get(&format!("/b/free/{id}/edit")).await.body;
        assert!(edit.contains(r#"value="2036-01-01T09:00""#));
        // 비운 채 저장하면 즉시 공개
        a.post(
            &format!("/b/free/{id}/edit"),
            &[
                ("title", "예약글"),
                ("content", "<p>x</p>"),
                ("published_field", "1"),
                ("published_at", ""),
            ],
        )
        .await;
        let at: Option<chrono::DateTime<chrono::Utc>> =
            crate::framework::dialect::query_scalar("SELECT published_at FROM posts WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(at.is_none());
        assert_eq!(c.fresh().get(&format!("/b/free/{id}")).await.status, 200);
    })
    .await;
}

#[tokio::test]
async fn past_input_publishes_immediately_and_missing_field_keeps_schedule() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        a.post(
            "/b/free/write",
            &[
                ("title", "과거입력"),
                ("content", "<p>x</p>"),
                ("published_field", "1"),
                ("published_at", "2000-01-01T00:00"),
            ],
        )
        .await;
        let at: Option<chrono::DateTime<chrono::Utc>> =
            crate::framework::dialect::query_scalar("SELECT published_at FROM posts")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(at.is_none());

        // 폼에 예약 항목이 없는(테마) 요청은 기존 예약을 유지한다
        let id = add_scheduled(&pool, bid, author, "유지", 3600).await;
        a.post(
            &format!("/b/free/{id}/edit"),
            &[("title", "유지2"), ("content", "<p>x</p>")],
        )
        .await;
        let at: Option<chrono::DateTime<chrono::Utc>> =
            crate::framework::dialect::query_scalar("SELECT published_at FROM posts WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(at.is_some());
    })
    .await;
}

#[tokio::test]
async fn publish_due_scans_new_window_and_is_idempotent() {
    with_app(|c, pool| async move {
        let _ = c;
        let (bid, author) = setup(&pool).await;
        add_scheduled(&pool, bid, author, "방금공개", -30).await;
        add_scheduled(&pool, bid, author, "아직", 3600).await;
        let state = crate::framework::core::AppState {
            view_dir: "views".into(),
            db: pool.clone(),
            realtime: crate::framework::realtime::RealtimeHub::new(16),
            queue: crate::framework::worker::JobQueue::new(pool.clone()),
            cache: crate::framework::cache::Cache::memory(),
        };
        let n = crate::app::services::scheduled_publish::publish_due(&state)
            .await
            .unwrap();
        assert_eq!(n, 1);
        // 같은 구간을 다시 훑어도 새로 공개된 글은 없다
        let n = crate::app::services::scheduled_publish::publish_due(&state)
            .await
            .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}

#[tokio::test]
async fn comments_on_scheduled_post_are_not_found_for_outsiders() {
    with_app(|c, pool| async move {
        let (bid, author) = setup(&pool).await;
        let id = add_scheduled(&pool, bid, author, "예약", 3600).await;
        let form = [("content", "댓글")];
        let mut other = as_user(&c, "other@test.dev").await;
        assert_eq!(
            other
                .post(&format!("/b/free/{id}/comments"), &form)
                .await
                .status,
            404
        );
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM comments")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}
