//! 레거시 본문 이미지 이전 통합 테스트 (이슈 #111). DB 필요: schema_tests.rs 와 같은 환경변수.
//! 디스크 파일은 상대 경로(`public/uploads`, `storage/images`)에 쓰고 테스트가 직접 지운다.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::legacy_image_migration::run;
use crate::framework::db::DbPool;
use std::path::Path;

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3, 4];

async fn add_private_post(pool: &DbPool, user_id: i64, content: &str) -> i64 {
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write, perm_read) VALUES (?, '비공개', 2, 'member', 'member')",
    )
    .bind(format!("b{}", uuid::Uuid::new_v4().simple()))
    .fetch(pool)
    .await
    .unwrap()
     as i64;
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content) VALUES (?, ?, 't', ?)",
    )
    .bind(board)
    .bind(user_id)
    .bind(content)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_legacy_image(pool: &DbPool, user_id: i64, post_id: Option<i64>, path: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO files (post_id, user_id, kind, original_name, path, mime, size) \
         VALUES (?, ?, 'image', 'a.png', ?, 'image/png', 8)",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(path)
    .fetch(pool)
    .await
    .unwrap() as i64
}

fn put(rel: &str) {
    let p = Path::new(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, PNG).unwrap();
}

fn rm(rel: &str) {
    let _ = std::fs::remove_file(rel);
}

async fn path_of(pool: &DbPool, id: i64) -> String {
    crate::framework::dialect::query_scalar("SELECT path FROM files WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn content_of(pool: &DbPool, id: i64) -> String {
    crate::framework::dialect::query_scalar("SELECT content FROM posts WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn moves_legacy_image_and_rewrites_body() {
    with_app(|_c: Client, pool| async move {
        let uid = add_user(&pool, "m@test.dev", "active").await;
        let name = format!("{}.png", uuid::Uuid::new_v4());
        let old = format!("public/uploads/board/img/{name}");
        let new = format!("storage/images/{name}");
        put(&old);
        let web = format!("/{old}");
        let post = add_private_post(
            &pool,
            uid,
            &format!(r#"<p>a</p><img src="{web}"><img src="{web}">"#),
        )
        .await;
        // 슬래시 포함 형태(옛 `file.store` 가 돌려주던 웹 경로)로 저장된 행
        let fid = add_legacy_image(&pool, uid, Some(post), &web).await;

        let r = run(&pool).await.unwrap();

        assert_eq!(r.moved, 1);
        assert_eq!(path_of(&pool, fid).await, new);
        assert!(Path::new(&new).exists(), "비공개 저장소에 있어야 함");
        assert!(!Path::new(&old).exists(), "정적 경로 파일은 사라져야 함");
        assert_eq!(
            content_of(&pool, post).await,
            format!(r#"<p>a</p><img src="/img/{fid}"><img src="/img/{fid}">"#)
        );
        rm(&new);
    })
    .await;
}

#[tokio::test]
async fn is_idempotent_and_leaves_new_images_alone() {
    with_app(|_c: Client, pool| async move {
        let uid = add_user(&pool, "i@test.dev", "active").await;
        let name = format!("{}.png", uuid::Uuid::new_v4());
        let old = format!("public/uploads/board/img/{name}");
        put(&old);
        let fid = add_legacy_image(&pool, uid, None, &old).await; // 슬래시 없는 형태
        let keep = add_legacy_image(&pool, uid, None, "storage/images/already.png").await;

        run(&pool).await.unwrap();
        let again = run(&pool).await.unwrap();

        assert_eq!(again.moved, 0, "재실행은 할 일이 없다");
        assert_eq!(path_of(&pool, keep).await, "storage/images/already.png");
        assert_eq!(path_of(&pool, fid).await, format!("storage/images/{name}"));
        rm(&format!("storage/images/{name}"));
    })
    .await;
}

#[tokio::test]
async fn resumes_when_file_already_moved_before_db_update() {
    with_app(|_c: Client, pool| async move {
        let uid = add_user(&pool, "r@test.dev", "active").await;
        let name = format!("{}.png", uuid::Uuid::new_v4());
        let new = format!("storage/images/{name}");
        put(&new); // 이전 실행이 파일만 옮기고 죽은 상태
        let fid = add_legacy_image(
            &pool,
            uid,
            None,
            &format!("/public/uploads/board/img/{name}"),
        )
        .await;

        let r = run(&pool).await.unwrap();

        assert_eq!((r.moved, r.missing), (1, 0));
        assert_eq!(path_of(&pool, fid).await, new);
        rm(&new);
    })
    .await;
}

#[tokio::test]
async fn skips_row_whose_file_is_missing() {
    with_app(|_c: Client, pool| async move {
        let uid = add_user(&pool, "x@test.dev", "active").await;
        let old = format!("/public/uploads/board/img/{}.png", uuid::Uuid::new_v4());
        let post = add_private_post(&pool, uid, &format!(r#"<img src="{old}">"#)).await;
        let fid = add_legacy_image(&pool, uid, Some(post), &old).await;

        let r = run(&pool).await.unwrap();

        assert_eq!((r.moved, r.missing), (0, 1));
        assert_eq!(path_of(&pool, fid).await, old, "행·본문은 그대로");
        assert!(content_of(&pool, post).await.contains(&old));
    })
    .await;
}
