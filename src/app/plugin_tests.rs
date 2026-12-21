//! 플러그인 관리·홈 슬롯 통합 테스트 (이슈 #115). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app, with_app_exclusive_extra, Client};
use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;

const PW: &str = "password123";
const WASM: &[u8] = b"\0asm\x01\0\0\0";

async fn login_admin(c: &mut Client, pool: &DbPool) {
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
    assert_eq!(r.location(), Some("/admin"));
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn add_board_post(pool: &DbPool, slug: &str, perm_read: &str, title: &str) {
    let uid: i64 = crate::framework::dialect::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_optional(pool)
        .await
        .unwrap()
        .unwrap_or(0);
    let bid = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, perm_read) VALUES (?, ?, ?)",
    )
    .bind(slug)
    .bind(format!("{slug}-board"))
    .bind(perm_read)
    .fetch(pool)
    .await
    .unwrap();
    crate::framework::dialect::query(
        "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, ?, '', '')",
    )
    .bind(bid as i64)
    .bind(uid)
    .bind(title)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn guest_cannot_reach_plugin_admin() {
    with_app(|mut c, pool| async move {
        for p in ["/admin/plugins", "/admin/plugins/new", "/admin/plugins/1"] {
            assert_eq!(c.get(p).await.location(), Some("/admin/login"), "{p}");
        }
        let r = c.post("/admin/plugins/1/disable", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM plugins WHERE enabled = TRUE").await,
            1
        );
    })
    .await;
}

#[tokio::test]
async fn list_search_toggle_slot_and_detail() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        let list = c.get("/admin/plugins").await;
        assert_eq!(list.status, 200, "{}", list.body);
        assert!(list.body.contains("latest-posts") && list.body.contains("사용 중"));
        // 검색
        let hit = c.get("/admin/plugins?q=latest&field=slug").await;
        assert!(hit.body.contains("latest-posts"));
        let miss = c.get("/admin/plugins?q=nothing").await;
        assert!(miss.body.contains("검색 결과가 없습니다"));
        // 상세
        let id: i64 = count(&pool, "SELECT id FROM plugins WHERE slug = 'latest-posts'").await;
        let show = c.get(&format!("/admin/plugins/{id}")).await;
        assert_eq!(show.status, 200);
        assert!(show.body.contains("홈 본문"));
        // 사용 중지 → 재사용
        let r = c.post(&format!("/admin/plugins/{id}/disable"), &[]).await;
        assert_eq!(r.location(), Some(&*format!("/admin/plugins/{id}")));
        assert_eq!(
            count(
                &pool,
                &format!("SELECT CAST(CASE WHEN enabled THEN 1 ELSE 0 END AS {}) FROM plugins WHERE slug = 'latest-posts'", crate::framework::dialect::SIGNED)
            )
            .await,
            0
        );
        c.post(&format!("/admin/plugins/{id}/enable"), &[]).await;
        assert_eq!(
            count(
                &pool,
                &format!("SELECT CAST(CASE WHEN enabled THEN 1 ELSE 0 END AS {}) FROM plugins WHERE slug = 'latest-posts'", crate::framework::dialect::SIGNED)
            )
            .await,
            1
        );
        // 적용 위치: 허용 값만
        c.post(
            &format!("/admin/plugins/{id}/slot"),
            &[("slot", "home_top")],
        )
        .await;
        let slot: String =
            crate::framework::dialect::query_scalar("SELECT slot FROM plugins WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(slot, "home_top");
        c.post(&format!("/admin/plugins/{id}/slot"), &[("slot", "evil")])
            .await;
        let slot: String =
            crate::framework::dialect::query_scalar("SELECT slot FROM plugins WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(slot, "home_top", "잘못된 슬롯은 무시");
        assert_eq!(c.get("/admin/plugins/99999").await.status, 404);
    })
    .await;
}

#[tokio::test]
async fn paging_splits_the_list() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        for i in 0..25 {
            crate::framework::dialect::query("INSERT INTO plugins (slug, name) VALUES (?, ?)")
                .bind(format!("p-{i:02}"))
                .bind(format!("플러그인{i}"))
                .execute(&pool)
                .await
                .unwrap();
        }
        let p1 = c.get("/admin/plugins").await;
        assert!(p1.body.contains("총 26개") && p1.body.contains("p-24"));
        assert!(!p1.body.contains("p-00"), "첫 페이지는 20개");
        let p2 = c.get("/admin/plugins?page=2").await;
        assert!(p2.body.contains("p-00"));
    })
    .await;
}

#[tokio::test]
async fn upload_validates_and_registers_disabled() {
    with_app(|mut c, pool| async move {
        login_admin(&mut c, &pool).await;
        let fields = [
            ("slug", "my-plugin"),
            ("name", "내 플러그인"),
            ("description", ""),
            ("version", "1.0.0"),
            ("slot", "home_bottom"),
        ];
        // 매직 바이트 위반
        let r = c
            .post_multipart(
                "/admin/plugins",
                &fields,
                &[("file", "a.wasm", "application/wasm", b"<html>")],
                false,
            )
            .await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM plugins WHERE kind = 'wasm'").await,
            0,
            "{}",
            r.body
        );
        // 확장자 위반
        c.post_multipart(
            "/admin/plugins",
            &fields,
            &[("file", "a.txt", "text/plain", WASM)],
            false,
        )
        .await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM plugins WHERE kind = 'wasm'").await,
            0
        );
        // 정상
        let r = c
            .post_multipart(
                "/admin/plugins",
                &fields,
                &[("file", "a.wasm", "application/wasm", WASM)],
                false,
            )
            .await;
        assert!(
            r.location()
                .is_some_and(|l| l.starts_with("/admin/plugins/")),
            "{:?}",
            r.location()
        );
        let (enabled, path, hash): (bool, String, String) = crate::framework::dialect::query_as(
            "SELECT enabled, wasm_path, wasm_hash FROM plugins WHERE slug = 'my-plugin'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!enabled, "업로드는 기본 사용 안 함");
        assert_eq!(hash.len(), 64);
        assert!(path.starts_with("storage/plugins/"));
        let _ = std::fs::remove_file(&path);
        // 슬러그 중복
        c.post_multipart(
            "/admin/plugins",
            &fields,
            &[("file", "a.wasm", "application/wasm", WASM)],
            false,
        )
        .await;
        assert_eq!(
            count(
                &pool,
                "SELECT COUNT(*) FROM plugins WHERE slug = 'my-plugin'"
            )
            .await,
            1
        );
        let _ = std::fs::remove_dir("storage/plugins");
    })
    .await;
}

/// 테스트가 SQL 로 글을 직접 바꾼 뒤 홈 캐시를 비우는 테스트 전용 라우트(앱 코드는 글 쓰기 때 `invalidate` 호출).
async fn invalidate_home(ctx: crate::framework::core::Ctx) -> crate::framework::core::AppResult {
    crate::app::services::home_feed::invalidate(&ctx.cache).await;
    ctx.redirect("/")
}

fn with_invalidate_route(app: crate::framework::core::App) -> crate::framework::core::App {
    app.get("/__test/invalidate-home", invalidate_home)
}

#[tokio::test]
async fn home_shows_latest_posts_respecting_read_permission_and_toggle() {
    with_app_exclusive_extra(with_invalidate_route, |mut c, pool| async move {
        add_user(&pool, "m@test.dev", "active").await;
        add_board_post(&pool, "open", "all", "공개글<script>").await;
        add_board_post(&pool, "secret", "admin", "비밀글").await;
        let home = c.get("/").await;
        assert_eq!(home.status, 200, "{}", home.body);
        assert!(
            home.body.contains("공개글&lt;script&gt;"),
            "제목은 이스케이프: {}",
            home.body
        );
        assert!(!home.body.contains("<script>") || !home.body.contains("공개글<script>"));
        assert!(
            !home.body.contains("비밀글"),
            "읽기 권한 없는 게시판 글은 숨김"
        );
        // 휴지통 글은 위젯에서도 빠진다(이슈 #121)
        add_board_post(&pool, "gone", "all", "휴지통에 간 글").await;
        c.get("/__test/invalidate-home").await;
        assert!(c.get("/").await.body.contains("휴지통에 간 글"));
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "UPDATE posts SET deleted_at = {UTC_NOW} WHERE title = '휴지통에 간 글'"
        )))
        .execute(&pool)
        .await
        .unwrap();
        c.get("/__test/invalidate-home").await;
        assert!(!c.get("/").await.body.contains("휴지통에 간 글"));
        // 사용 중지하면 사라진다
        crate::framework::dialect::query("UPDATE plugins SET enabled = FALSE")
            .execute(&pool)
            .await
            .unwrap();
        // 홈 기본 최신글 행(#258)은 남으므로 위젯 마크업으로 확인한다
        assert!(!c.get("/").await.body.contains("plugin-latest-posts"));
    })
    .await;
}
