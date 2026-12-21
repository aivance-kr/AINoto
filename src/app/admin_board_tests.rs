//! 운영자 게시판 관리 통합 테스트 (이슈 #80). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn login_admin(c: &mut Client, pool: &DbPool) -> i64 {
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

fn form<'a>(slug: &'a str, name: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("slug", slug),
        ("name", name),
        ("description", "설명"),
        ("skin", "list"),
        ("per_page", "15"),
        ("perm_list", "all"),
        ("perm_read", "all"),
        ("perm_write", "member"),
        ("perm_comment", "member"),
    ]
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn guest_and_member_cannot_reach_board_admin() {
    with_app(|mut c, pool| async move {
        let r = c.get("/admin/boards").await;
        assert_eq!(r.location(), Some("/admin/login"));
        let r = c.post("/admin/boards", &form("free", "자유")).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 0);
    })
    .await;
}

#[tokio::test]
async fn create_list_edit_roundtrip() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        let r = c.post("/admin/boards", &form("free-1", "자유게시판")).await;
        assert_eq!(r.location(), Some("/admin/boards"));
        let list = c.get("/admin/boards").await;
        assert_eq!(list.status, 200);
        assert!(list.body.contains("free-1") && list.body.contains("자유게시판"));

        let id: i64 =
            crate::framework::dialect::query_scalar("SELECT id FROM boards WHERE slug = 'free-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let edit = c.get(&format!("/admin/boards/{id}/edit")).await;
        assert_eq!(edit.status, 200, "{}", edit.body);
        assert!(edit.body.contains(r#"value="free-1""#));

        let mut f = form("free-2", "바뀐 이름");
        f.retain(|(k, _)| !matches!(*k, "skin" | "per_page" | "perm_write"));
        f.extend([
            ("skin", "blog"),
            ("per_page", "30"),
            ("perm_write", "admin"),
        ]);
        let r = c.post(&format!("/admin/boards/{id}"), &f).await;
        assert_eq!(r.location(), Some("/admin/boards"));
        let row: (String, String, String, i16, String) = crate::framework::dialect::query_as(
            "SELECT slug, name, skin, per_page, perm_write FROM boards WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "free-2".into(),
                "바뀐 이름".into(),
                "blog".into(),
                30,
                "admin".into()
            )
        );
        // 자기 슬러그 그대로 저장은 유니크 위반이 아니다
        let r = c.post(&format!("/admin/boards/{id}"), &f).await;
        assert_eq!(r.location(), Some("/admin/boards"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 1);
    })
    .await;
}

#[tokio::test]
async fn slug_format_and_uniqueness_are_validated() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        for bad in [
            "a",
            "Free",
            "has space",
            "under_score",
            "한글",
            &"a".repeat(41),
            "a/b",
        ] {
            c.post("/admin/boards", &form(bad, "이름")).await;
            assert_eq!(
                count(&pool, "SELECT COUNT(*) FROM boards").await,
                0,
                "잘못된 슬러그 통과: {bad}"
            );
        }
        c.post("/admin/boards", &form("ab", "최소")).await;
        c.post("/admin/boards", &form(&"a".repeat(40), "최대"))
            .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 2);
        // 중복
        c.post("/admin/boards", &form("ab", "중복")).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 2);
        // 수정 시 다른 게시판 슬러그로 변경 불가
        let id: i64 =
            crate::framework::dialect::query_scalar("SELECT id FROM boards WHERE slug = 'ab'")
                .fetch_one(&pool)
                .await
                .unwrap();
        c.post(
            &format!("/admin/boards/{id}"),
            &form(&"a".repeat(40), "충돌"),
        )
        .await;
        let slug: String =
            crate::framework::dialect::query_scalar("SELECT slug FROM boards WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(slug, "ab");
    })
    .await;
}

#[tokio::test]
async fn enum_and_range_values_are_validated() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        let cases: [(&str, &str); 8] = [
            ("perm_write", "all"),
            ("perm_comment", "all"),
            ("perm_write", "root"),
            ("perm_list", "x"),
            ("skin", "wiki"),
            ("per_page", "0"),
            ("per_page", "101"),
            ("per_page", "abc"),
        ];
        for (k, v) in cases {
            let mut f = form("okslug", "이름");
            f.retain(|(key, _)| *key != k);
            f.push((k, v));
            c.post("/admin/boards", &f).await;
            assert_eq!(
                count(&pool, "SELECT COUNT(*) FROM boards").await,
                0,
                "잘못된 값 통과: {k}={v}"
            );
        }
        // 필수값 누락
        c.post("/admin/boards", &[("slug", "okslug")]).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 0);
        // admin 전용 읽기·목록은 허용
        let mut f = form("okslug", "이름");
        f.retain(|(k, _)| !matches!(*k, "perm_list" | "perm_read"));
        f.extend([("perm_list", "member"), ("perm_read", "admin")]);
        c.post("/admin/boards", &f).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 1);
    })
    .await;
}

async fn seed_board_with_content(pool: &DbPool, slug: &str, uid: i64) -> (i64, Vec<String>) {
    let bid = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name) VALUES (?, '삭제대상')",
    )
    .bind(slug)
    .fetch(pool)
    .await
    .unwrap() as i64;
    let pid = crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, 't', 'c', 's')",
    )
    .bind(bid)
    .bind(uid)
    .fetch(pool)
    .await
    .unwrap()
     as i64;
    crate::framework::dialect::query(
        "INSERT INTO comments (post_id, user_id, content) VALUES (?, ?, '댓글')",
    )
    .bind(pid)
    .bind(uid)
    .execute(pool)
    .await
    .unwrap();
    let tag = crate::framework::dialect::insert_id("INSERT INTO tags (name) VALUES (?)")
        .bind(format!("t-{slug}"))
        .fetch(pool)
        .await
        .unwrap() as i64;
    crate::framework::dialect::query("INSERT INTO post_tags (post_id, tag_id) VALUES (?, ?)")
        .bind(pid)
        .bind(tag)
        .execute(pool)
        .await
        .unwrap();
    std::fs::create_dir_all("public/uploads/board/img").unwrap();
    std::fs::create_dir_all("storage/attachments").unwrap();
    let mut paths = vec![];
    for (kind, path) in [
        (
            "image",
            format!("/public/uploads/board/img/adminboard-{slug}.png"),
        ),
        (
            "attachment",
            format!("storage/attachments/adminboard-{slug}.txt"),
        ),
    ] {
        let disk = path.trim_start_matches('/').to_string();
        std::fs::write(&disk, b"x").unwrap();
        crate::framework::dialect::query("INSERT INTO files (post_id, user_id, kind, original_name, path, size) VALUES (?, ?, ?, 'a', ?, 1)")
            .bind(pid)
            .bind(uid)
            .bind(kind)
            .bind(&path)
            .execute(pool)
            .await
            .unwrap();
        paths.push(disk);
    }
    (bid, paths)
}

#[tokio::test]
async fn delete_requires_confirmation_then_cascades_including_disk() {
    with_app(|mut c, pool| async move {
        let uid = login_admin(&mut c, &pool).await;
        let (bid, paths) = seed_board_with_content(&pool, "doomed", uid).await;
        let (other, other_paths) = seed_board_with_content(&pool, "keeper", uid).await;

        // 확인 화면: 이름·건수 표시, 아직 아무것도 지우지 않는다
        let page = c.get(&format!("/admin/boards/{bid}/delete")).await;
        assert_eq!(page.status, 200);
        assert!(page.body.contains("삭제대상"));
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 2);

        // 슬러그 확인 문자열이 다르면 삭제하지 않는다
        c.post(
            &format!("/admin/boards/{bid}/delete"),
            &[("confirm_slug", "nope")],
        )
        .await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM boards").await, 2);
        assert!(paths.iter().all(|p| std::path::Path::new(p).exists()));

        let r = c
            .post(
                &format!("/admin/boards/{bid}/delete"),
                &[("confirm_slug", "doomed")],
            )
            .await;
        assert_eq!(r.location(), Some("/admin/boards"));

        // 다른 게시판의 글·댓글·태그 연결 1건씩, 파일은 글당 2건이 남는다
        for (t, want) in [
            ("posts", 1),
            ("comments", 1),
            ("post_tags", 1),
            ("files", 2),
        ] {
            assert_eq!(
                count(&pool, &format!("SELECT COUNT(*) FROM {t}")).await,
                want,
                "{t}"
            );
        }
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM boards WHERE slug = 'doomed'").await,
            0
        );
        assert!(
            paths.iter().all(|p| !std::path::Path::new(p).exists()),
            "디스크 파일 삭제"
        );
        // 다른 게시판은 그대로
        assert_eq!(
            count(
                &pool,
                &format!("SELECT COUNT(*) FROM posts WHERE board_id = {other}")
            )
            .await,
            1
        );
        assert!(other_paths.iter().all(|p| std::path::Path::new(p).exists()));
        for p in other_paths {
            let _ = std::fs::remove_file(p);
        }
    })
    .await;
}

#[tokio::test]
async fn unknown_board_is_404() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        assert_eq!(c.get("/admin/boards/999/edit").await.status, 404);
        assert_eq!(c.get("/admin/boards/999/delete").await.status, 404);
        assert_eq!(c.get("/admin/boards/abc/edit").await.status, 404);
    })
    .await;
}
