//! 이미지·첨부 업로드/다운로드 통합 테스트 (이슈 #77). DB 필요: schema_tests.rs 와 같은 환경변수.
//! 디스크에 쓴 파일은 테스트가 직접 지운다(상대 경로 `public/uploads`, `storage/attachments`).

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::trash_admin;
use crate::framework::db::DbPool;
use crate::framework::dialect::interval;

const PW: &str = "password123";
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3, 4];

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn add_board(pool: &DbPool, slug: &str, perm_read: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write, perm_read) VALUES (?, ?, 2, 'member', ?)",
    )
    .bind(slug)
    .bind(format!("게시판-{slug}"))
    .bind(perm_read)
    .fetch(pool)
    .await
    .unwrap()
     as i64
}

async fn last_post_id(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT MAX(id) FROM posts")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn files_of(pool: &DbPool) -> Vec<(i64, String, Option<i64>)> {
    crate::framework::dialect::query_as("SELECT id, path, post_id FROM files ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

fn on_disk(path: &str) -> bool {
    crate::app::services::upload::disk_path(path).is_some_and(|p| p.exists())
}

fn rm(path: &str) {
    if let Some(p) = crate::app::services::upload::disk_path(path) {
        let _ = std::fs::remove_file(p);
    }
}

#[tokio::test]
async fn image_upload_stores_file_and_returns_location() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "free")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let rows = files_of(&pool).await;
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].1.starts_with("storage/images/"),
            "정적 루트(public) 밖 비공개 저장소: {}",
            rows[0].1
        );
        assert!(
            r.body.contains(&format!("/img/{}", rows[0].0)),
            "location 은 /img/<id>: {}",
            r.body
        );
        assert_eq!(rows[0].2, None, "글 연결 전에는 post_id NULL");
        assert!(on_disk(&rows[0].1));
        rm(&rows[0].1);
    })
    .await;
}

#[tokio::test]
async fn image_upload_rejects_bad_input_with_422_and_requires_login_and_csrf() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        // 비로그인 → 401
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "free")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 401);
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        // 확장자·MIME·내용(매직 바이트) 위반 → 422
        for (name, mime, bytes) in [
            ("a.svg", "image/svg+xml", &b"<svg/>"[..]),
            ("a.html", "text/html", &b"<html>"[..]),
            ("a.png", "text/html", PNG),
            ("a.png", "image/png", &b"<html>"[..]),
            ("a.pdf", "application/pdf", &b"%PDF"[..]),
        ] {
            let r = c
                .post_multipart(
                    "/upload/image",
                    &[("board", "free")],
                    &[("file", name, mime, bytes)],
                    true,
                )
                .await;
            assert_eq!(r.status, 422, "{name} {mime}");
        }
        // 용량 초과(5MB) → 422
        let big = [PNG, &vec![0u8; 5 * 1024 * 1024]].concat();
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "free")],
                &[("file", "big.png", "image/png", &big)],
                true,
            )
            .await;
        assert_eq!(r.status, 422);
        // 파일 없음 → 422
        assert_eq!(
            c.post_multipart("/upload/image", &[("board", "free")], &[], true)
                .await
                .status,
            422
        );
        // CSRF 없음 → 거부
        let r = c.post_multipart_no_csrf("/upload/image").await;
        assert_eq!(r.status, 403);
        assert!(
            files_of(&pool).await.is_empty(),
            "거부된 업로드는 행을 남기지 않는다"
        );
    })
    .await;
}

#[tokio::test]
async fn attachments_validated_saved_and_downloaded_with_permission() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "priv", "member").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let pdf = |n: &'static str| (n, "report.pdf", "application/pdf", &b"%PDF-1"[..]);
        let fields = [("title", "t"), ("content", "<p>본문</p>"), ("tags", "")];
        // 6개 → 422 (글 미저장)
        let six: Vec<_> = (0..6)
            .map(|_| ("attachments", "a.pdf", "application/pdf", &b"x"[..]))
            .collect();
        let r = c
            .post_multipart("/b/priv/write", &fields, &six, false)
            .await;
        assert_eq!(r.status, 200, "폼 재표시");
        assert!(r.body.contains("최대 5개"), "{}", r.body);
        // 금지 확장자·10MB 초과 → 폼 오류, 글 미저장
        let exe = [(
            "attachments",
            "a.exe",
            "application/octet-stream",
            &b"x"[..],
        )];
        assert!(c
            .post_multipart("/b/priv/write", &fields, &exe, false)
            .await
            .body
            .contains("허용되지 않는"));
        let big = vec![0u8; 10 * 1024 * 1024 + 1];
        let bigf = [("attachments", "a.pdf", "application/pdf", &big[..])];
        assert!(c
            .post_multipart("/b/priv/write", &fields, &bigf, false)
            .await
            .body
            .contains("10MB"));
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        // 정상 저장
        let (f, n, m, b) = pdf("attachments");
        let r = c
            .post_multipart("/b/priv/write", &fields, &[(f, n, m, b)], false)
            .await;
        assert_eq!(r.location(), Some("/b/priv"), "{}", r.body);
        let pid = last_post_id(&pool).await;
        let rows = files_of(&pool).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].2, Some(pid));
        assert!(
            rows[0].1.starts_with("storage/attachments/"),
            "비공개 저장소"
        );
        // 작성자(회원) 다운로드: attachment + 정제된 이름
        let d = c.get(&format!("/files/{}", rows[0].0)).await;
        assert_eq!(d.status, 200);
        let cd = d.content_disposition.unwrap();
        assert!(
            cd.starts_with("attachment;") && cd.contains("report.pdf"),
            "{cd}"
        );
        // 비회원 → 로그인으로, 존재하지 않는 id → 404
        let mut guest = c.fresh();
        let g = guest.get(&format!("/files/{}", rows[0].0)).await;
        assert!(
            g.location().is_some_and(|l| l.starts_with("/login")),
            "{:?}",
            g.location()
        );
        assert_eq!(c.get("/files/999999").await.status, 404);
        assert_eq!(c.get("/files/abc").await.status, 404);
        // admin 전용 게시판이면 일반 회원은 403
        crate::framework::dialect::query("UPDATE boards SET perm_read = 'admin'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(c.get(&format!("/files/{}", rows[0].0)).await.status, 403);
        // 글 삭제(휴지통) → 영구 삭제하면 행·디스크 파일 삭제
        let r = c.post(&format!("/b/priv/{pid}/delete"), &[]).await;
        assert!(r.location().is_some());
        assert_eq!(files_of(&pool).await.len(), 1, "휴지통 글은 파일 유지");
        assert!(trash_admin::purge_post(&pool, pid).await.unwrap());
        assert!(files_of(&pool).await.is_empty());
        assert!(!on_disk(&rows[0].1));
        rm(&rows[0].1);
    })
    .await;
}

#[tokio::test]
async fn deleting_post_removes_file_rows_and_disk_files() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "free")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 200);
        let img = format!("/img/{}", files_of(&pool).await[0].0);
        let html = format!(r#"<p><img src="{img}"></p>"#);
        let att = [("attachments", "a.txt", "text/plain", &b"hello"[..])];
        let r = c
            .post_multipart(
                "/b/free/write",
                &[("title", "t"), ("content", &html), ("tags", "")],
                &att,
                false,
            )
            .await;
        assert_eq!(r.location(), Some("/b/free"), "{}", r.body);
        let pid = last_post_id(&pool).await;
        let rows = files_of(&pool).await;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.2 == Some(pid) && on_disk(&r.1)));
        let r = c.post(&format!("/b/free/{pid}/delete"), &[]).await;
        assert!(r.location().is_some());
        assert!(rows.iter().all(|r| on_disk(&r.1)), "휴지통 글은 파일 유지");
        assert!(trash_admin::purge_post(&pool, pid).await.unwrap());
        assert!(files_of(&pool).await.is_empty());
        assert!(rows.iter().all(|r| !on_disk(&r.1)), "디스크 파일도 삭제");
    })
    .await;
}

#[tokio::test]
async fn orphan_purge_removes_only_old_unlinked_files() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@test.dev", "active").await;
        std::fs::create_dir_all("public/uploads/board/img").unwrap();
        let mut ids = vec![];
        // (이름, post 연결 여부, 경과 시간)
        for (name, linked, old) in [("old", false, true), ("recent", false, false), ("linked", true, true)] {
            let path = format!("/public/uploads/board/img/purge-{name}.png");
            std::fs::write(&path[1..], PNG).unwrap();
            let post_id: Option<i64> = if linked {
                let board = add_board(&pool, "b1", "all").await;
                Some(
                    crate::framework::dialect::insert_id("INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, 't', 'c', 's')")
                        .bind(board).bind(uid).fetch(&pool).await.unwrap() as i64,
                )
            } else {
                None
            };
            let id = crate::framework::dialect::insert_id(sqlx::AssertSqlSafe(format!("INSERT INTO files (post_id, user_id, kind, original_name, path, size, created_at) VALUES (?, ?, 'image', 'a.png', ?, 1, NOW() - {iv0})", iv0=interval("?", "HOUR"))))
                .bind(post_id).bind(uid).bind(&path).bind(if old { 25 } else { 1 })
                .fetch(&pool).await.unwrap() as i64;
            ids.push((id, path));
        }
        let n = crate::app::services::upload::purge_orphan_files(&pool).await.unwrap();
        assert_eq!(n, 1);
        let left: Vec<i64> = files_of(&pool).await.iter().map(|r| r.0).collect();
        assert_eq!(left, vec![ids[1].0, ids[2].0]);
        assert!(!on_disk(&ids[0].1));
        assert!(on_disk(&ids[1].1) && on_disk(&ids[2].1));
        ids.iter().for_each(|(_, p)| rm(p));
    })
    .await;
}

#[tokio::test]
async fn body_image_is_served_only_through_can_read() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "imgboard", "member").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "imgboard")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let (id, path, _) = files_of(&pool).await.remove(0);
        let url = format!("/img/{id}");
        let mut guest = c.fresh();
        // 글에 연결되기 전: 올린 사람만(비회원은 로그인으로)
        assert_eq!(c.get(&url).await.status, 200);
        assert!(guest
            .get(&url)
            .await
            .location()
            .is_some_and(|l| l.starts_with("/login")));
        // 글에 연결(본문이 /img/<id> 참조)
        let html = format!("<p>x</p><img src=\"{url}\">");
        c.post(
            "/b/imgboard/write",
            &[("title", "t"), ("content", &html), ("tags", "")],
        )
        .await;
        let pid = last_post_id(&pool).await;
        assert_eq!(
            files_of(&pool).await[0].2,
            Some(pid),
            "이미지가 글에 연결됨"
        );
        // 회원 전용 게시판: 비회원 로그인 유도, 회원 200(inline + image mime + no-store)
        assert!(guest
            .get(&url)
            .await
            .location()
            .is_some_and(|l| l.starts_with("/login")));
        let ok = c.get(&url).await;
        assert_eq!(ok.status, 200);
        assert_eq!(ok.content_type.as_deref(), Some("image/png"));
        assert_eq!(ok.cache_control.as_deref(), Some("private, no-store"));
        // 운영자 전용 게시판: 일반 회원 403
        crate::framework::dialect::query("UPDATE boards SET perm_read = 'admin' WHERE id = ?")
            .bind(bid)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(c.get(&url).await.status, 403);
        // 공개 게시판: 비회원도 200, 공유 캐시 허용
        crate::framework::dialect::query("UPDATE boards SET perm_read = 'all' WHERE id = ?")
            .bind(bid)
            .execute(&pool)
            .await
            .unwrap();
        let g = guest.get(&url).await;
        assert_eq!(g.status, 200);
        assert!(g.cache_control.unwrap().starts_with("public"));
        // 존재하지 않거나 이미지가 아닌 id → 404
        assert_eq!(c.get("/img/999999").await.status, 404);
        assert_eq!(c.get("/img/abc").await.status, 404);
        // 디스크 경로가 정적 루트로 직접 열리지 않는다
        assert_eq!(c.get(&format!("/public/{path}")).await.status, 404);
        rm(&path);
    })
    .await;
}

#[tokio::test]
async fn image_upload_requires_board_write_permission() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        crate::framework::dialect::query("UPDATE boards SET perm_write='admin' WHERE slug='free'")
            .execute(&pool)
            .await
            .unwrap();
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let up = |board: &'static str| {
            let f = [("board", board)];
            (f, [("file", "a.png", "image/png", PNG)])
        };
        // 쓰기 권한 없는 게시판 → 403
        let (f, files) = up("free");
        assert_eq!(
            c.post_multipart("/upload/image", &f, &files, true)
                .await
                .status,
            403
        );
        // 게시판 미지정·형식 오류 → 422, 없는 게시판 → 404
        assert_eq!(
            c.post_multipart("/upload/image", &[], &files, true)
                .await
                .status,
            422
        );
        let (f, files) = up("x");
        assert_eq!(
            c.post_multipart("/upload/image", &f, &files, true)
                .await
                .status,
            422
        );
        let (f, files) = up("nope-board");
        assert_eq!(
            c.post_multipart("/upload/image", &f, &files, true)
                .await
                .status,
            404
        );
        assert!(
            files_of(&pool).await.is_empty(),
            "거부된 업로드는 흔적이 없다"
        );
    })
    .await;
}

#[tokio::test]
async fn image_upload_enforces_orphan_quota_before_storing() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        // 한도(기본 20개)만큼 미연결 이미지를 DB 에 직접 채운다
        for i in 0..20 {
            crate::framework::dialect::query(
                "INSERT INTO files (user_id, kind, original_name, path, mime, size) \
                 VALUES (?, 'image', 'x.png', ?, 'image/png', 10)",
            )
            .bind(uid)
            .bind(format!("/public/uploads/board/img/quota-{i}.png"))
            .execute(&pool)
            .await
            .unwrap();
        }
        let r = c
            .post_multipart(
                "/upload/image",
                &[("board", "free")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 429, "{}", r.body);
        assert_eq!(
            files_of(&pool).await.len(),
            20,
            "한도 초과 시 저장하지 않는다"
        );
    })
    .await;
}

/// 미연결 이미지 한 장(디스크 + 행). `hours` 시간 전에 올린 것으로 만든다.
async fn add_unlinked_image(pool: &DbPool, uid: i64, name: &str, hours: i64) -> (i64, String) {
    let path = format!("storage/images/ref-{name}.png");
    std::fs::create_dir_all("storage/images").unwrap();
    std::fs::write(crate::app::services::upload::disk_path(&path).unwrap(), PNG).unwrap();
    let id = crate::framework::dialect::insert_id(sqlx::AssertSqlSafe(format!(
        "INSERT INTO files (user_id, kind, original_name, path, size, created_at) VALUES (?, 'image', 'a.png', ?, 8, NOW() - {iv0})",
        iv0 = interval("?", "HOUR")
    )))
    .bind(uid)
    .bind(&path)
    .bind(hours)
    .fetch(pool)
    .await
    .unwrap() as i64;
    (id, path)
}

async fn add_page(pool: &DbPool, slug: &str, content: &str, enabled: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO pages (slug, title, content, enabled) VALUES (?, 't', ?, ?)",
    )
    .bind(slug)
    .bind(content)
    .bind(enabled)
    .fetch(pool)
    .await
    .unwrap() as i64
}

#[tokio::test]
async fn image_referenced_by_enabled_page_is_public() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let (shown, p1) = add_unlinked_image(&pool, uid, "shown", 1).await;
        let (css, p2) = add_unlinked_image(&pool, uid, "css", 1).await;
        let (draft, p3) = add_unlinked_image(&pool, uid, "draft", 1).await;
        let (loose, p4) = add_unlinked_image(&pool, uid, "loose", 1).await;
        add_page(
            &pool,
            "live",
            &format!(r#"<img src="/img/{shown}"><div style="background:url(/img/{css})">x</div><img src="/img/{loose}0">"#),
            true,
        )
        .await;
        add_page(&pool, "draft", &format!(r#"<img src="/img/{draft}">"#), false).await;
        let mut v = c.fresh();
        for id in [shown, css] {
            let r = v.get(&format!("/img/{id}")).await;
            assert_eq!(r.status, 200, "{id}: {}", r.body);
            assert_eq!(r.content_type.as_deref(), Some("image/png"));
            assert_eq!(r.cache_control.as_deref(), Some("public, max-age=3600"));
        }
        for id in [draft, loose] {
            let r = v.get(&format!("/img/{id}")).await;
            assert!(r.status.is_redirection(), "{id}: {}", r.status);
        }
        [p1, p2, p3, p4].iter().for_each(|p| rm(p));
    })
    .await;
}

#[tokio::test]
async fn orphan_purge_keeps_page_referenced_files() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let (used, p1) = add_unlinked_image(&pool, uid, "p-used", 25).await;
        let (draft, p2) = add_unlinked_image(&pool, uid, "p-draft", 25).await;
        let (_, p3) = add_unlinked_image(&pool, uid, "p-gone", 25).await;
        add_page(&pool, "live", &format!(r#"<img src="/img/{used}">"#), true).await;
        add_page(
            &pool,
            "draft",
            &format!(r#"<img src="/img/{draft}">"#),
            false,
        )
        .await;
        let n = crate::app::services::upload::purge_orphan_files(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1);
        let left: Vec<i64> = files_of(&pool).await.iter().map(|r| r.0).collect();
        assert_eq!(left, vec![used, draft]);
        assert!(on_disk(&p1) && on_disk(&p2) && !on_disk(&p3));
        [p1, p2].iter().for_each(|p| rm(p));
    })
    .await;
}

#[tokio::test]
async fn removing_a_page_reference_restarts_the_grace_period() {
    with_app(|_c, pool| async move {
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let (a, p1) = add_unlinked_image(&pool, uid, "g-edit", 25).await;
        let (b, p2) = add_unlinked_image(&pool, uid, "g-del", 25).await;
        let pa = add_page(&pool, "a", &format!(r#"<img src="/img/{a}">"#), true).await;
        let pb = add_page(&pool, "b", &format!(r#"<img src="/img/{b}">"#), true).await;
        use crate::app::services::page;
        page::update(&pool, pa, "a", "t", "<p>x</p>", true)
            .await
            .unwrap();
        assert!(page::delete(&pool, pb).await.unwrap());
        let purge = crate::app::services::upload::purge_orphan_files;
        assert_eq!(purge(&pool).await.unwrap(), 0, "참조 제거 직후에는 남는다");
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE files SET created_at = NOW() - {iv0}",
            iv0 = interval("?", "HOUR")
        )))
        .bind(25)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(purge(&pool).await.unwrap(), 2);
        assert!(!on_disk(&p1) && !on_disk(&p2));
    })
    .await;
}

/// `/admin/login` 만 거친 운영자(`admin_id` 세션만 있음).
async fn admin_only(base: &Client, pool: &DbPool) -> (Client, i64) {
    let id = add_user(pool, "root@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let mut c = base.fresh();
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    (c, id)
}

const PAGE_UPLOAD: &str = "/admin/pages/image";
const PNG_FILE: (&str, &str, &str, &[u8]) = ("file", "a.png", "image/png", PNG);

#[tokio::test]
async fn page_image_upload_is_admin_only_and_public_once_the_page_uses_it() {
    with_app(|c, pool| async move {
        let (mut a, admin_id) = admin_only(&c, &pool).await;
        let r = a.post_multipart(PAGE_UPLOAD, &[], &[PNG_FILE], true).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let rows = files_of(&pool).await;
        assert_eq!(rows.len(), 1);
        let (id, path, post_id) = rows[0].clone();
        assert!(r.body.contains(&format!("/img/{id}")), "{}", r.body);
        assert_eq!(post_id, None);
        let owner: i64 =
            crate::framework::dialect::query_scalar("SELECT user_id FROM files WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(owner, admin_id);

        // 저장 전: 편집기 미리보기용으로 운영자만, 방문자는 볼 수 없다
        let preview = a.get(&format!("/img/{id}")).await;
        assert_eq!(preview.status, 200, "{}", preview.body);
        assert_eq!(preview.cache_control.as_deref(), Some("private, no-store"));
        let mut v = c.fresh();
        assert!(v.get(&format!("/img/{id}")).await.status.is_redirection());

        add_page(&pool, "live", &format!(r#"<img src="/img/{id}">"#), true).await;
        assert_eq!(v.get(&format!("/img/{id}")).await.status, 200);
        rm(&path);
    })
    .await;
}

#[tokio::test]
async fn page_image_upload_rejects_non_admins_csrf_and_non_images() {
    with_app(|mut c, pool| async move {
        let mut guest = c.fresh();
        let r = guest
            .post_multipart(PAGE_UPLOAD, &[], &[PNG_FILE], true)
            .await;
        assert!(r.status.is_redirection(), "{}", r.status);
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c.post_multipart(PAGE_UPLOAD, &[], &[PNG_FILE], true).await;
        assert!(r.status.is_redirection(), "{}", r.status);

        let (mut a, _) = admin_only(&c, &pool).await;
        let r = a.post_multipart_no_csrf(PAGE_UPLOAD).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let bad = ("file", "a.png", "image/png", &b"<svg></svg>"[..]);
        let r = a.post_multipart(PAGE_UPLOAD, &[], &[bad], true).await;
        assert_eq!(r.status, 422, "{}", r.body);
        assert!(files_of(&pool).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn page_referenced_images_do_not_count_toward_orphan_quota() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "all").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let mut body = String::new();
        let mut paths = Vec::new();
        for i in 0..20 {
            let (id, path) = add_unlinked_image(&pool, uid, &format!("quota-{i}"), 1).await;
            body.push_str(&format!(r#"<img src="/img/{id}">"#));
            paths.push(path);
        }
        // 비공개 페이지의 참조도 정리되지 않는 파일이므로 한도에서 뺀다
        add_page(&pool, "draft", &body, false).await;
        assert_eq!(
            crate::app::services::upload::orphan_usage(&pool, uid)
                .await
                .unwrap(),
            (0, 0)
        );
        let r = c
            .post_multipart("/upload/image", &[("board", "free")], &[PNG_FILE], true)
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        paths.extend(files_of(&pool).await.into_iter().map(|f| f.1));
        paths.iter().for_each(|p| rm(p));
    })
    .await;
}

#[tokio::test]
async fn page_image_upload_is_not_limited_by_orphan_quota() {
    with_app(|c, pool| async move {
        let (mut a, admin_id) = admin_only(&c, &pool).await;
        let mut paths = Vec::new();
        for i in 0..20 {
            let name = format!("adm-{i}");
            paths.push(add_unlinked_image(&pool, admin_id, &name, 1).await.1);
        }
        let r = a.post_multipart(PAGE_UPLOAD, &[], &[PNG_FILE], true).await;
        assert_eq!(r.status, 200, "{}", r.body);
        paths.extend(files_of(&pool).await.into_iter().map(|f| f.1));
        paths.iter().for_each(|p| rm(p));
    })
    .await;
}
