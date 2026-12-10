//! 서버 생성 OG 이미지 통합 테스트 (이슈 #131). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app_exclusive};
use crate::app::services::og;
use crate::framework::db::DbPool;

async fn add_board(pool: &DbPool, slug: &str, perm_list: &str, perm_read: &str) {
    crate::framework::dialect::query(
        "INSERT INTO boards (slug, name, per_page, perm_write, perm_list, perm_read, skin) \
         VALUES (?, ?, 20, 'member', ?, ?, 'list')",
    )
    .bind(slug)
    .bind(format!("{slug}-게시판"))
    .bind(perm_list)
    .bind(perm_read)
    .execute(pool)
    .await
    .unwrap();
}

async fn add_post(pool: &DbPool, user_id: i64, slug: &str, title: &str, secret: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_secret) \
         VALUES ((SELECT id FROM boards WHERE slug = ?), ?, ?, '<p>본문</p>', '요약', ?)",
    )
    .bind(slug)
    .bind(user_id)
    .bind(title)
    .bind(secret)
    .fetch(pool)
    .await
    .unwrap() as i64
}

fn files_of(id: i64) -> Vec<String> {
    let prefix = format!("{id}-");
    std::fs::read_dir(og::OG_DIR)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.starts_with(&prefix))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn public_post_gets_generated_png_and_title_change_regenerates() {
    with_app_exclusive(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        let id = add_post(&pool, u, "open", "처음 제목", false).await;

        let page = c.get(&format!("/b/open/{id}")).await.body;
        assert!(page.contains(&format!("/og/{id}.png?v=")), "og:image 없음");

        let r = c.get(&format!("/og/{id}.png")).await;
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type.as_deref(), Some("image/png"));
        assert_eq!(files_of(id).len(), 1);
        let first = files_of(id);

        // 제목을 바꾸면 새 버전이 만들어지고 이전 버전은 지워진다
        crate::framework::dialect::query("UPDATE posts SET title = '바뀐 제목' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(c.get(&format!("/og/{id}.png")).await.status, 200);
        let second = files_of(id);
        assert_eq!(second.len(), 1);
        assert_ne!(first, second);

        // 영구 삭제하면 생성물도 사라진다
        crate::app::services::post_write::delete_post(&pool, id)
            .await
            .unwrap();
        assert!(files_of(id).is_empty());
        assert_eq!(c.get(&format!("/og/{id}.png")).await.status, 404);
    })
    .await;
}

#[tokio::test]
async fn non_public_posts_have_no_og_image() {
    with_app_exclusive(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        add_board(&pool, "members", "all", "member").await;
        let secret = add_post(&pool, u, "open", "비밀", true).await;
        let member = add_post(&pool, u, "members", "회원", false).await;
        let trashed = add_post(&pool, u, "open", "휴지통", false).await;
        crate::framework::dialect::query(
            "UPDATE posts SET deleted_at = CURRENT_TIMESTAMP WHERE id = ?",
        )
        .bind(trashed)
        .execute(&pool)
        .await
        .unwrap();
        for id in [secret, member, trashed] {
            assert_eq!(c.get(&format!("/og/{id}.png")).await.status, 404, "{id}");
            assert!(files_of(id).is_empty());
        }
        assert_eq!(c.get("/og/abc.png").await.status, 404);
        assert_eq!(c.get("/og/999999.png").await.status, 404);
    })
    .await;
}

#[tokio::test]
async fn generation_failure_falls_back_to_default_image() {
    with_app_exclusive(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_board(&pool, "open", "all", "all").await;
        let id = add_post(&pool, u, "open", "폴백", false).await;
        // 저장 디렉터리 자리에 파일을 둬 쓰기를 실패시킨다
        let _ = std::fs::remove_dir_all(og::OG_DIR);
        std::fs::create_dir_all("storage").unwrap();
        std::fs::write(og::OG_DIR, b"x").unwrap();
        let r = c.get(&format!("/og/{id}.png")).await;
        std::fs::remove_file(og::OG_DIR).unwrap();
        assert_eq!(r.status, 307);
        assert_eq!(r.location(), Some("/public/og-default.png"));
    })
    .await;
}
