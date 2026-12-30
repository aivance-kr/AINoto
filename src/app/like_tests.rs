//! 공감(좋아요) 통합 테스트 (이슈 #136). DB 필요: schema_tests.rs 와 같은 환경변수.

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

async fn setup(pool: &DbPool, perm_read: &str) -> (i64, i64) {
    let bid = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) VALUES ('free', '자유', 20, ?, 'member')",
    )
    .bind(perm_read)
    .fetch(pool)
    .await
    .unwrap() as i64;
    let author = add_user(pool, "author@test.dev", "active").await;
    add_user(pool, "other@test.dev", "active").await;
    let pid = crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '제목', '<p>본문</p>', '요약')",
    )
    .bind(bid)
    .bind(author)
    .fetch(pool)
    .await
    .unwrap() as i64;
    (bid, pid)
}

async fn likes(pool: &DbPool, pid: i64) -> (i32, i64) {
    let c: i32 =
        crate::framework::dialect::query_scalar("SELECT like_count FROM posts WHERE id = ?")
            .bind(pid)
            .fetch_one(pool)
            .await
            .unwrap();
    let n: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM post_likes WHERE post_id = ?",
    )
    .bind(pid)
    .fetch_one(pool)
    .await
    .unwrap();
    (c, n)
}

#[tokio::test]
async fn toggle_likes_once_per_member_and_cancels() {
    with_app(|c, pool| async move {
        let (_, pid) = setup(&pool, "all").await;
        let url = format!("/b/free/{pid}/like");
        let mut a = as_user(&c, "author@test.dev").await;
        let mut b = as_user(&c, "other@test.dev").await;

        let r = a.post(&url, &[]).await;
        assert_eq!(r.location(), Some(format!("/b/free/{pid}").as_str()));
        assert_eq!(likes(&pool, pid).await, (1, 1));
        assert!(a
            .get(&format!("/b/free/{pid}"))
            .await
            .body
            .contains("공감 취소"));
        assert!(a.get("/b/free").await.body.contains("공감"));

        b.post(&url, &[]).await;
        assert_eq!(likes(&pool, pid).await, (2, 2));

        a.post(&url, &[]).await;
        assert_eq!(likes(&pool, pid).await, (1, 1));
        b.post(&url, &[]).await;
        assert_eq!(likes(&pool, pid).await, (0, 0));
    })
    .await;
}

#[tokio::test]
async fn guest_is_sent_to_login() {
    with_app(|c, pool| async move {
        let (_, pid) = setup(&pool, "all").await;
        let r = c.fresh().post(&format!("/b/free/{pid}/like"), &[]).await;
        assert!(r.location().unwrap().starts_with("/login"));
        assert_eq!(likes(&pool, pid).await, (0, 0));
    })
    .await;
}

#[tokio::test]
async fn unreadable_or_scheduled_post_cannot_be_liked() {
    with_app(|c, pool| async move {
        let (_, pid) = setup(&pool, "admin").await;
        let mut b = as_user(&c, "other@test.dev").await;
        let r = b.post(&format!("/b/free/{pid}/like"), &[]).await;
        assert_eq!(r.status, 403);
        assert_eq!(likes(&pool, pid).await, (0, 0));

        crate::framework::dialect::query("UPDATE boards SET perm_read = 'all'")
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query("UPDATE posts SET published_at = ?")
            .bind(crate::app::services::db_compat::db_time(
                chrono::Utc::now() + chrono::Duration::hours(1),
            ))
            .execute(&pool)
            .await
            .unwrap();
        let r = b.post(&format!("/b/free/{pid}/like"), &[]).await;
        assert_eq!(r.status, 404);
        assert_eq!(likes(&pool, pid).await, (0, 0));
    })
    .await;
}
