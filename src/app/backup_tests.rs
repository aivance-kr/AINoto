//! 백업·복원 통합 테스트 (이슈 #150). DB 필요: schema_tests.rs 와 같은 환경변수(`TEST_DATABASE_URL`).
//! 복원은 임시 디렉터리를 root 로 써서 실제 `storage/` 를 건드리지 않는다(임시 스키마라 운영 DB 도 안전).
//! 파괴적인 `ainoto-restore` 바이너리 자체는 CI 에서 돌리지 않고, 같은 `backup_core::restore_backup` 을 여기서 검증한다.

use crate::app::login_tests::add_user;
use crate::app::schema_tests::{with_schema, MIGRATOR};
use crate::app::services::backup_core as core;
use crate::framework::db::DbPool;
use crate::framework::dialect;
use std::io::Read;
use std::path::Path;

/// 외래 키 때문에 지우는 순서(금지 → 메시지 → 방)로 둔다
const CHAT_TABLES: [&str; 3] = ["chat_bans", "chat_messages", "chat_rooms"];

async fn count(pool: &DbPool, table: &str) -> i64 {
    dialect::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn titles(pool: &DbPool) -> Vec<String> {
    dialect::query_scalar("SELECT title FROM posts ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

#[test]
fn backup_roundtrip() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap();
        let author = add_user(&pool, "author@test.dev", "active").await;
        let bid = dialect::insert_id(
            "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) VALUES ('free', '자유', 20, 'all', 'member')",
        )
        .fetch(&pool)
        .await
        .unwrap() as i64;
        for t in ["첫 글", "둘째 글 \"따옴표\" 한글 ✓"] {
            dialect::query("INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, ?, '<p>본문</p>', '요약')")
                .bind(bid)
                .bind(author)
                .bind(t)
                .execute(&pool)
                .await
                .unwrap();
        }
        // 채팅 테이블(이슈 #39)도 백업·복원 대상이다
        for sql in [
            "INSERT INTO chat_rooms (slug, name) VALUES ('lobby', '로비')",
            "INSERT INTO chat_messages (room_id, user_id, content, client_msg_id) VALUES (1, 1, '남길 말', 'cccccccccccccccccccccccccccccccccccc')",
            "INSERT INTO chat_bans (user_id, reason, created_by) VALUES (1, '도배', 1)",
        ] {
            dialect::query(sql).execute(&pool).await.unwrap();
        }
        let users_before = count(&pool, "users").await;
        let titles_before = titles(&pool).await;

        let root = std::env::temp_dir().join(format!("ainoto-bk-{}", uuid::Uuid::new_v4()));
        write(&root, "storage/images/a.png", "IMG-A");
        write(&root, "public/uploads/themes/x/a.css", "CSS");
        write(&root, ".env", "JWT_SECRET=never-in-backup");
        write(&root, "storage/backups/old.zip", "OLD");
        let zip = root.join("b.zip");

        let m = core::create_backup(&pool, &zip, &root).await.unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&zip).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(m.files, 2);
        assert_eq!(m.migration_version, latest);
        assert!(m.tables.iter().all(|t| !["sessions", "backups", "queue_jobs", "cron_locks"].contains(&t.name.as_str())));

        for t in CHAT_TABLES {
            assert!(m.tables.iter().any(|x| x.name == t), "{t} 가 백업에 없다");
        }

        // ZIP 내용: 파일은 대상 디렉터리만, .env·backups 는 없다. 비밀값이 평문으로 들어가지 않는다.
        let mut ar = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        let names: Vec<String> = (0..ar.len()).map(|i| ar.by_index(i).unwrap().name().unwrap().to_string()).collect();
        assert!(names.contains(&"db/posts.jsonl".to_string()));
        assert!(names.contains(&"files/storage/images/a.png".to_string()));
        assert!(!names.iter().any(|n| n.contains(".env") || n.contains("backups")));
        for i in 0..ar.len() {
            let mut s = String::new();
            let _ = ar.by_index(i).unwrap().read_to_string(&mut s);
            assert!(!s.contains("never-in-backup"));
        }

        // 변경: 글 삭제·추가, 회원 추가, 파일 변경
        dialect::query("DELETE FROM posts").execute(&pool).await.unwrap();
        dialect::query("INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '새 글', 'x', 'x')")
            .bind(bid)
            .bind(author)
            .execute(&pool)
            .await
            .unwrap();
        add_user(&pool, "later@test.dev", "active").await;
        for t in CHAT_TABLES {
            dialect::query(sqlx::AssertSqlSafe(format!("DELETE FROM {t}"))).execute(&pool).await.unwrap();
        }
        write(&root, "storage/images/a.png", "CHANGED");
        write(&root, "storage/images/extra.png", "EXTRA");

        // 대조: 바뀐 표·파일을 모두 짚는다. DB·파일은 건드리지 않고 임시 덤프도 남기지 않는다.
        let diffs = core::verify_backup(&pool, &zip, &root).await.unwrap();
        for want in ["posts", "users", "chat_messages", "storage/images/a.png", "storage/images/extra.png"] {
            assert!(diffs.iter().any(|d| d.contains(want)), "{want} 차이를 못 찾음: {diffs:?}");
        }
        assert!(!diffs.iter().any(|d| d.contains("boards")), "{diffs:?}");
        assert_eq!(std::fs::read_to_string(root.join("storage/images/a.png")).unwrap(), "CHANGED");
        assert!(!std::fs::read_dir(root.join("storage")).unwrap().any(|f| {
            f.unwrap().file_name().to_string_lossy().starts_with("verify-")
        }));

        let r = core::restore_backup(&pool, &zip, &root, latest).await.unwrap();
        assert_eq!(core::verify_backup(&pool, &zip, &root).await.unwrap(), Vec::<String>::new());
        assert_eq!(r.files, 2);
        assert_eq!(titles(&pool).await, titles_before);
        assert_eq!(count(&pool, "users").await, users_before);
        for t in CHAT_TABLES {
            assert_eq!(count(&pool, t).await, 1, "{t} 복원");
        }
        let said: String = dialect::query_scalar("SELECT content FROM chat_messages").fetch_one(&pool).await.unwrap();
        assert_eq!(said, "남길 말");
        assert_eq!(std::fs::read_to_string(root.join("storage/images/a.png")).unwrap(), "IMG-A");
        assert!(!root.join("storage/images/extra.png").exists());
        // 기존 파일은 지우지 않고 옮겨 둔다. 백업 디렉터리는 건드리지 않는다.
        assert_eq!(std::fs::read_to_string(r.old_dir.join("storage/images/a.png")).unwrap(), "CHANGED");
        assert!(root.join("storage/backups/old.zip").exists());

        // 복원 뒤에도 새 행이 들어간다(자동 증가 값 정상)
        dialect::query("INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '복원 뒤', 'x', 'x')")
            .bind(bid)
            .bind(author)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(count(&pool, "posts").await, 3);

        // 더 새로운 마이그레이션 버전의 백업은 거부한다
        let err = core::restore_backup(&pool, &zip, &root, latest - 1).await.unwrap_err();
        assert!(err.contains("새롭습니다"), "{err}");
        std::fs::remove_dir_all(&root).ok();
    }));
}

/// 행이 많은 표도 빠짐·중복 없이 담고, 행 순서와 무관하게 대조·복원이 맞는다.
#[test]
fn backup_dumps_every_row_of_a_large_table() {
    const ROWS: usize = 4001;
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap();
        let author = add_user(&pool, "author@test.dev", "active").await;
        let bid = dialect::insert_id(
            "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) VALUES ('free', '자유', 20, 'all', 'member')",
        )
        .fetch(&pool)
        .await
        .unwrap() as i64;
        let numbers: Vec<usize> = (0..ROWS).collect();
        for chunk in numbers.chunks(500) {
            let values: Vec<String> = chunk
                .iter()
                .map(|i| format!("({bid}, {author}, '글 {i}', '본문', '요약')"))
                .collect();
            dialect::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES {}",
                values.join(", ")
            )))
            .execute(&pool)
            .await
            .unwrap();
        }
        let mut before = titles(&pool).await;
        before.sort();

        let root = std::env::temp_dir().join(format!("ainoto-bk-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let zip = root.join("b.zip");
        let m = core::create_backup(&pool, &zip, &root).await.unwrap();
        assert_eq!(m.tables.iter().find(|t| t.name == "posts").unwrap().rows, ROWS as u64);
        assert_eq!(core::verify_backup(&pool, &zip, &root).await.unwrap(), Vec::<String>::new());

        dialect::query("DELETE FROM posts").execute(&pool).await.unwrap();
        core::restore_backup(&pool, &zip, &root, latest).await.unwrap();
        let mut after = titles(&pool).await;
        after.sort();
        assert_eq!(after, before);
        std::fs::remove_dir_all(&root).ok();
    }));
}

use crate::app::login_tests::with_app;

#[tokio::test]
async fn guest_cannot_access_backups() {
    with_app(|mut c, _pool| async move {
        assert_eq!(
            c.get("/admin/backups").await.location(),
            Some("/admin/login")
        );
        let r = c.post("/admin/backups", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        let r = c.get("/admin/backups/1/download").await;
        assert_eq!(r.location(), Some("/admin/login"));
    })
    .await;
}

#[tokio::test]
async fn admin_requests_one_backup_at_a_time() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "root@test.dev", "active").await;
        dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let r = c
            .post(
                "/admin/login",
                &[("email", "root@test.dev"), ("password", "password123")],
            )
            .await;
        assert_eq!(r.location(), Some("/admin"));

        let r = c.get("/admin/backups").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("백업이 없습니다"));
        assert!(!r.body.contains("복원 버튼"));
        assert!(r.body.contains("자동 백업"));

        // 요청하면 백업 행이 하나 생긴다
        assert_eq!(
            c.post("/admin/backups", &[]).await.location(),
            Some("/admin/backups")
        );
        assert_eq!(count(&pool, "backups").await, 1);

        // 큐 워커가 백그라운드에서 그 잡을 바로 끝낼 수 있으므로(빠른 DB 에선 다음 요청 전에 ready 가 된다)
        // 요청 행을 지우고 생성 중(running) 행을 직접 넣어 상태를 고정한다.
        // 앞의 잡은 지워진 id 만 가리키므로 이 행을 건드리지 않는다.
        dialect::query("DELETE FROM backups")
            .execute(&pool)
            .await
            .unwrap();
        dialect::query("INSERT INTO backups (filename, status) VALUES (?, 'running')")
            .bind("ainoto-backup-test.zip")
            .execute(&pool)
            .await
            .unwrap();
        let bid: i64 = dialect::query_scalar("SELECT id FROM backups")
            .fetch_one(&pool)
            .await
            .unwrap();

        // 생성 중에는 다시 요청하거나 지울 수 없다
        c.post("/admin/backups", &[]).await;
        assert_eq!(count(&pool, "backups").await, 1);
        c.post(&format!("/admin/backups/{bid}/delete"), &[]).await;
        assert_eq!(count(&pool, "backups").await, 1);
        // 완료 전에는 내려받을 수 없다
        assert_eq!(
            c.get(&format!("/admin/backups/{bid}/download"))
                .await
                .status,
            404
        );

        // 이미 처리된 행에 대한 잡 재실행은 아무것도 바꾸지 않는다(멱등)
        dialect::query("UPDATE backups SET status = 'ready', size_bytes = 5")
            .execute(&pool)
            .await
            .unwrap();
        crate::app::services::backup::run(&pool, bid).await;
        let (st, size): (String, i64) = dialect::query_as("SELECT status, size_bytes FROM backups")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((st.as_str(), size), ("ready", 5));
    })
    .await;
}

#[tokio::test]
async fn auto_backup_follows_setting_and_skips_when_busy() {
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        use crate::app::services::backup as svc;

        // 끄면 만들지 않는다
        assert_eq!(svc::request_auto(&pool, false).await.unwrap(), None);
        assert_eq!(count(&pool, "backups").await, 0);

        // 켜면 요청 행이 하나 생기고, 만드는 중에는 건너뛴다
        let first = svc::request_auto(&pool, true).await.unwrap().unwrap();
        assert_eq!(svc::request_auto(&pool, true).await.unwrap(), None);
        assert_eq!(count(&pool, "backups").await, 1);

        // 서버가 죽어 멈춘 행(pending·running)은 실패 처리하고 새로 만든다
        let mut last = first;
        for status in ["pending", "running"] {
            let sql = format!(
                "UPDATE backups SET status = ?, created_at = {} WHERE id = ?",
                dialect::utc_ago("?", "MINUTE")
            );
            dialect::query(sqlx::AssertSqlSafe(sql.as_str()))
                .bind(status)
                .bind(61_i64)
                .bind(last)
                .execute(&pool)
                .await
                .unwrap();
            let next = svc::request_auto(&pool, true).await.unwrap().unwrap();
            assert_ne!(next, last);
            let st: String = dialect::query_scalar("SELECT status FROM backups WHERE id = ?")
                .bind(last)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(st, "failed");
            last = next;
        }

        // 보관 개수를 넘으면 오래된 것부터 지운다
        dialect::query("UPDATE backups SET status = 'ready'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(svc::prune(&pool, 1).await.unwrap(), 2);
        let left: i64 = dialect::query_scalar("SELECT id FROM backups")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, last);
    })
    .await;
}
