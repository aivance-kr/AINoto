//! 운영자 미디어 라이브러리 통합 테스트 (이슈 #143). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn setup_admin(c: &mut Client, pool: &DbPool) -> i64 {
    let id = add_user(pool, "root@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    id
}

async fn add_post(pool: &DbPool, user: i64, title: &str) -> i64 {
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page) VALUES ('free', '자유', 20)",
    )
    .fetch(pool)
    .await
    .unwrap() as i64;
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, ?, '<p>본문</p>', '본문')",
    )
    .bind(board)
    .bind(user)
    .bind(title)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_file(pool: &DbPool, user: i64, post: Option<i64>, kind: &str, name: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO files (post_id, user_id, kind, original_name, path, mime, size) \
         VALUES (?, ?, ?, ?, 'storage/images/media_test_missing.png', 'image/png', 2048)",
    )
    .bind(post)
    .bind(user)
    .bind(kind)
    .bind(name)
    .fetch(pool)
    .await
    .unwrap() as i64
}

#[tokio::test]
async fn guest_cannot_access() {
    with_app(|mut c, _pool| async move {
        assert_eq!(c.get("/admin/media").await.location(), Some("/admin/login"));
        let r = c.post("/admin/media/1/delete", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn list_filters_and_shows_usage() {
    with_app(|mut c, pool| async move {
        let admin = setup_admin(&mut c, &pool).await;
        let post = add_post(&pool, admin, "사용처글").await;
        add_file(&pool, admin, Some(post), "image", "cat.png").await;
        add_file(&pool, admin, None, "attachment", "doc.pdf").await;

        let r = c.get("/admin/media").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("cat.png") && r.body.contains("doc.pdf"));
        assert!(r.body.contains("사용처글") && r.body.contains("미연결"));
        assert!(!r.body.contains("storage/images"), "디스크 경로 노출 금지");

        let r = c.get("/admin/media?field=image").await;
        assert!(r.body.contains("cat.png") && !r.body.contains("doc.pdf"));
        let r = c.get("/admin/media?q=DOC").await;
        assert!(r.body.contains("doc.pdf") && !r.body.contains("cat.png"));
        let r = c.get("/admin/media?q=tester").await;
        assert!(r.body.contains("cat.png"), "올린 사람 닉네임 검색");
    })
    .await;
}

#[tokio::test]
async fn delete_clears_thumbnail_and_row() {
    with_app(|mut c, pool| async move {
        let admin = setup_admin(&mut c, &pool).await;
        let post = add_post(&pool, admin, "글").await;
        let fid = add_file(&pool, admin, Some(post), "image", "cat.png").await;
        crate::framework::dialect::query("UPDATE posts SET thumbnail_file_id = ? WHERE id = ?")
            .bind(fid)
            .bind(post)
            .execute(&pool)
            .await
            .unwrap();

        let r = c.get(&format!("/admin/media/{fid}/delete")).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("사용 중"));

        let r = c.post(&format!("/admin/media/{fid}/delete"), &[]).await;
        assert_eq!(r.location(), Some("/admin/media"));
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM files")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let t: Option<i64> = crate::framework::dialect::query_scalar(
            "SELECT thumbnail_file_id FROM posts WHERE id = ?",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(t, None);
        // 두 번째 삭제는 오류 안내 후 목록으로
        let r = c.post(&format!("/admin/media/{fid}/delete"), &[]).await;
        assert_eq!(r.location(), Some("/admin/media"));
        assert_eq!(c.get("/admin/media/999999/delete").await.status, 404);
    })
    .await;
}
