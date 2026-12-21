//! 휴지통 통합 테스트 (이슈 #121): 소프트 삭제·복원·영구 삭제·30일 자동 비움.
//! DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::{board_admin, trash_admin};
use crate::framework::db::DbPool;
use crate::framework::dialect::{interval, SIGNED, UTC_NOW};
use axum::http::StatusCode;

const PW: &str = "password123";
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3, 4];
const AUTHOR: &str = "author@test.dev";
const OTHER: &str = "other@test.dev";
const ADMIN: &str = "admin@test.dev";

async fn as_user(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

async fn as_admin(base: &Client) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/admin/login", &[("email", ADMIN), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    c
}

/// 게시판 `free` 와 계정 셋을 만들고 (게시판 id, 작성자 id) 를 돌려준다.
async fn setup(pool: &DbPool) -> (i64, i64) {
    let author = add_user(pool, AUTHOR, "active").await;
    add_user(pool, OTHER, "active").await;
    let admin = add_user(pool, ADMIN, "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write) VALUES ('free', '자유', 20, 'member')",
    )
    .fetch(pool)
    .await
    .unwrap()
     as i64;
    (board, author)
}

async fn add_post(pool: &DbPool, board: i64, user: i64, title: &str, notice: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_notice) \
         VALUES (?, ?, ?, '<p>본문</p>', '본문', ?)",
    )
    .bind(board)
    .bind(user)
    .bind(title)
    .bind(notice)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_comment(pool: &DbPool, post: i64, user: i64, content: &str) -> i64 {
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO comments (post_id, user_id, content) VALUES (?, ?, ?)",
    )
    .bind(post)
    .bind(user)
    .bind(content)
    .fetch(pool)
    .await
    .unwrap() as i64;
    crate::framework::dialect::query(
        "UPDATE posts SET comment_count = comment_count + 1 WHERE id = ?",
    )
    .bind(post)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// 글에 연결된 파일을 디스크와 DB 에 만든다. (파일 id, 디스크 경로)
async fn add_file(pool: &DbPool, post: i64, user: i64, kind: &str) -> (i64, std::path::PathBuf) {
    let dir = if kind == "image" {
        "images"
    } else {
        "attachments"
    };
    let rel = format!("storage/{dir}/trash-test-{}.png", uuid::Uuid::new_v4());
    let disk = crate::app::services::upload::disk_path(&rel).expect("업로드 경로");
    std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
    std::fs::write(&disk, PNG).unwrap();
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO files (post_id, user_id, kind, path, original_name, mime, size) \
         VALUES (?, ?, ?, ?, 'a.png', 'image/png', 8)",
    )
    .bind(post)
    .bind(user)
    .bind(kind)
    .bind(&rel)
    .fetch(pool)
    .await
    .unwrap() as i64;
    (id, disk)
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn comment_count(pool: &DbPool, post: i64) -> i64 {
    count(
        pool,
        &format!("SELECT CAST(comment_count AS {SIGNED}) FROM posts WHERE id = {post}"),
    )
    .await
}

async fn trashed(pool: &DbPool, table: &str, id: i64) -> bool {
    count(
        pool,
        &format!("SELECT COUNT(*) FROM {table} WHERE id = {id} AND deleted_at IS NOT NULL"),
    )
    .await
        == 1
}

#[tokio::test]
async fn trashed_post_is_hidden_everywhere_from_everyone() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "휴지통대상", false).await;
        let notice = add_post(&pool, board, author, "휴지통공지", true).await;
        let cid = add_comment(&pool, id, author, "댓글").await;
        let (img, img_disk) = add_file(&pool, id, author, "image").await;
        let (att, att_disk) = add_file(&pool, id, author, "attachment").await;

        let mut a = as_user(&c, AUTHOR).await;
        for pid in [id, notice] {
            let r = a.post(&format!("/b/free/{pid}/delete"), &[]).await;
            assert_eq!(r.location(), Some("/b/free"));
            assert!(trashed(&pool, "posts", pid).await, "행은 남는다");
        }

        let viewers = [
            c.fresh(),
            as_user(&c, OTHER).await,
            as_user(&c, AUTHOR).await,
            as_user(&c, ADMIN).await,
        ];
        for mut v in viewers {
            for url in [
                "/b/free",
                "/b/free?q=%ED%9C%B4%EC%A7%80%ED%86%B5&field=title",
            ] {
                let r = v.get(url).await;
                assert!(!r.body.contains(&format!("href=\"/b/free/{id}")), "{url}");
                assert!(!r.body.contains("휴지통공지"), "{url}");
                assert!(
                    r.body.contains("전체 0건") || r.body.contains("검색 결과 0건"),
                    "{url}"
                );
            }
            for url in [
                format!("/b/free/{id}"),
                format!("/img/{img}"),
                format!("/files/{att}"),
            ] {
                assert_eq!(v.get(&url).await.status, StatusCode::NOT_FOUND, "{url}");
            }
            let r = v
                .post(&format!("/b/free/{id}/comments"), &[("content", "새 댓글")])
                .await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "댓글 작성");
            let r = v
                .post(&format!("/b/free/{id}/comments/{cid}/delete"), &[])
                .await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "댓글 삭제");
        }
        // 수정·재삭제도 404
        let r = a.get(&format!("/b/free/{id}/edit")).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        let r = a.post(&format!("/b/free/{id}/delete"), &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 1);
        // 게시판 관리의 글 건수에서도 빠진다
        assert_eq!(board_admin::counts(&pool, board).await.unwrap().posts, 0);
        for disk in [img_disk, att_disk] {
            assert!(disk.exists(), "소프트 삭제는 파일을 남긴다");
            std::fs::remove_file(disk).ok();
        }
    })
    .await;
}

#[tokio::test]
async fn trashed_notices_do_not_count_toward_limit() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        for i in 0..5 {
            add_post(&pool, board, author, &format!("공지{i}"), true).await;
        }
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE posts SET deleted_at = {UTC_NOW} WHERE id = (SELECT MIN(id) FROM (SELECT id FROM posts) AS one)"
        )))
        .execute(&pool)
        .await
        .unwrap();
        let mut admin = as_user(&c, ADMIN).await;
        let r = admin
            .post(
                "/b/free/write",
                &[
                    ("title", "새공지"),
                    ("content", "<p>a</p>"),
                    ("is_notice", "1"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/b/free"));
    })
    .await;
}

#[tokio::test]
async fn comment_trash_and_restore_keep_count() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "글", false).await;
        let cid = add_comment(&pool, id, author, "지울댓글").await;
        add_comment(&pool, id, author, "남는댓글").await;

        let mut a = as_user(&c, AUTHOR).await;
        let del = format!("/b/free/{id}/comments/{cid}/delete");
        a.post(&del, &[]).await;
        a.post(&del, &[]).await; // 두 번 눌러도 한 번만 감소
        assert!(trashed(&pool, "comments", cid).await);
        assert_eq!(comment_count(&pool, id).await, 1);
        let body = a.get(&format!("/b/free/{id}")).await.body;
        assert!(!body.contains("지울댓글") && body.contains("남는댓글"));

        let mut admin = as_admin(&c).await;
        let restore = format!("/admin/trash/comments/{cid}/restore");
        let r = admin.post(&restore, &[]).await;
        assert_eq!(r.location(), Some("/admin/trash?type=comment"));
        admin.post(&restore, &[]).await;
        assert_eq!(comment_count(&pool, id).await, 2);
        let body = a.get(&format!("/b/free/{id}")).await.body;
        assert!(body.contains("지울댓글"));

        // 휴지통에 없는 댓글은 영구 삭제되지 않는다
        let purge = format!("/admin/trash/comments/{cid}/delete");
        admin.post(&purge, &[]).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 2);
        // 휴지통 댓글 영구 삭제는 카운트를 다시 줄이지 않는다
        a.post(&del, &[]).await;
        admin.post(&purge, &[]).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 1);
        assert_eq!(comment_count(&pool, id).await, 1);
    })
    .await;
}

#[tokio::test]
async fn admin_lists_restores_and_purges_posts() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "되살릴글", false).await;
        let live = add_post(&pool, board, author, "멀쩡한글", false).await;
        add_comment(&pool, id, author, "딸린댓글").await;
        let (_, disk) = add_file(&pool, id, author, "attachment").await;
        let mut a = as_user(&c, AUTHOR).await;
        a.post(&format!("/b/free/{id}/delete"), &[]).await;

        let mut admin = as_admin(&c).await;
        let body = admin.get("/admin/trash").await.body;
        assert!(body.contains("되살릴글") && !body.contains("멀쩡한글"));
        assert!(body.contains("자유") && body.contains("tester"));

        let r = admin
            .post(&format!("/admin/trash/posts/{id}/restore"), &[])
            .await;
        assert_eq!(r.location(), Some("/admin/trash"));
        assert_eq!(a.get(&format!("/b/free/{id}")).await.status, StatusCode::OK);

        // 휴지통에 없는 글은 영구 삭제되지 않는다
        admin
            .post(&format!("/admin/trash/posts/{live}/delete"), &[])
            .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 2);

        a.post(&format!("/b/free/{id}/delete"), &[]).await;
        admin
            .post(&format!("/admin/trash/posts/{id}/delete"), &[])
            .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 1);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 0);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM files").await, 0);
        assert!(!disk.exists(), "첨부 디스크 파일 삭제");
    })
    .await;
}

#[tokio::test]
async fn trash_list_paginates_and_keeps_type() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "글", false).await;
        for i in 0..21 {
            add_comment(&pool, id, author, &format!("버린댓글{i:02}")).await;
        }
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE comments SET deleted_at = {UTC_NOW}"
        )))
        .execute(&pool)
        .await
        .unwrap();
        let mut admin = as_admin(&c).await;
        let first = admin.get("/admin/trash?type=comment").await.body;
        assert!(first.contains("총 21건"));
        assert!(first.contains("/admin/trash?type=comment&amp;page=2"));
        let second = admin.get("/admin/trash?type=comment&page=2").await.body;
        assert!(second.contains("버린댓글00") && !second.contains("버린댓글20"));
        let cid = count(&pool, "SELECT MIN(id) FROM comments").await;
        let r = admin
            .post(&format!("/admin/trash/comments/{cid}/delete?page=2"), &[])
            .await;
        assert_eq!(r.location(), Some("/admin/trash?type=comment&page=2"));
    })
    .await;
}

#[tokio::test]
async fn only_admin_can_use_trash() {
    with_app(|c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "글", false).await;
        let cid = add_comment(&pool, id, author, "댓글").await;
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE posts SET deleted_at = {UTC_NOW}"
        )))
        .execute(&pool)
        .await
        .unwrap();
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE comments SET deleted_at = {UTC_NOW}"
        )))
        .execute(&pool)
        .await
        .unwrap();
        for mut v in [c.fresh(), as_user(&c, AUTHOR).await] {
            assert_eq!(v.get("/admin/trash").await.location(), Some("/admin/login"));
            for url in [
                format!("/admin/trash/posts/{id}/restore"),
                format!("/admin/trash/posts/{id}/delete"),
                format!("/admin/trash/comments/{cid}/restore"),
                format!("/admin/trash/comments/{cid}/delete"),
            ] {
                let r = v.post(&url, &[]).await;
                assert_eq!(r.location(), Some("/admin/login"), "{url}");
            }
        }
        assert!(trashed(&pool, "posts", id).await);
        assert!(trashed(&pool, "comments", cid).await);
    })
    .await;
}

#[tokio::test]
async fn purge_removes_only_items_older_than_30_days() {
    with_app(|_c, pool| async move {
        let (board, author) = setup(&pool).await;
        let keep = add_post(&pool, board, author, "29일", false).await;
        let old = add_post(&pool, board, author, "31일", false).await;
        let live = add_post(&pool, board, author, "활성", false).await;
        let (_, disk) = add_file(&pool, old, author, "attachment").await;
        let keep_c = add_comment(&pool, live, author, "29일").await;
        let old_c = add_comment(&pool, live, author, "31일").await;
        for (table, id, days) in [
            ("posts", keep, 29),
            ("posts", old, 31),
            ("comments", keep_c, 29),
            ("comments", old_c, 31),
        ] {
            crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET deleted_at = {UTC_NOW} - {} WHERE id = ?",
                interval(&days.to_string(), "DAY")
            )))
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_eq!(trash_admin::purge_trash(&pool).await.unwrap(), (1, 1));
        assert_eq!(trash_admin::purge_trash(&pool).await.unwrap(), (0, 0));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 2);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 1);
        assert!(trashed(&pool, "posts", keep).await);
        assert!(trashed(&pool, "comments", keep_c).await);
        assert!(!disk.exists());
    })
    .await;
}

#[tokio::test]
async fn board_delete_is_hard_delete_including_trash() {
    with_app(|_c, pool| async move {
        let (board, author) = setup(&pool).await;
        let id = add_post(&pool, board, author, "버린글", false).await;
        add_comment(&pool, id, author, "댓글").await;
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE posts SET deleted_at = {UTC_NOW}"
        )))
        .execute(&pool)
        .await
        .unwrap();
        assert!(board_admin::delete_board(&pool, board).await.unwrap());
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM posts").await, 0);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM comments").await, 0);
    })
    .await;
}
