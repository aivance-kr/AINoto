//! 운영자 대시보드 통계 통합 테스트 (이슈 #127). DB 필요: login_tests.rs 와 같은 환경.

use crate::app::login_tests::{add_user, with_app};
use crate::app::services::admin_stats;
use crate::framework::db::DbPool;
use chrono::{DateTime, TimeZone, Utc};

const PW: &str = "password123";

fn utc(d: u32, h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap()
}

async fn add_board(pool: &DbPool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page) VALUES ('free', '자유게시판', 10)",
    )
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_post(
    pool: &DbPool,
    board: i64,
    user: i64,
    title: &str,
    at: DateTime<Utc>,
    trashed: bool,
) -> i64 {
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, created_at) \
         VALUES (?, ?, ?, '<p>본문</p>', '본문', ?)",
    )
    .bind(board)
    .bind(user)
    .bind(title)
    .bind(crate::app::services::db_compat::db_time(at))
    .fetch(pool)
    .await
    .unwrap() as i64;
    if trashed {
        crate::framework::dialect::query("UPDATE posts SET deleted_at = ? WHERE id = ?")
            .bind(crate::app::services::db_compat::db_time(at))
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }
    id
}

async fn add_comment(pool: &DbPool, post: i64, user: i64, status: &str, trashed: bool) {
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO comments (post_id, user_id, content, status) VALUES (?, ?, '댓글', ?)",
    )
    .bind(post)
    .bind(user)
    .bind(status)
    .fetch(pool)
    .await
    .unwrap() as i64;
    if trashed {
        crate::framework::dialect::query("UPDATE comments SET deleted_at = ? WHERE id = ?")
            .bind(crate::app::services::db_compat::db_time(utc(10, 0, 0)))
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }
}

async fn set_created(pool: &DbPool, user: i64, at: DateTime<Utc>) {
    crate::framework::dialect::query("UPDATE users SET created_at = ? WHERE id = ?")
        .bind(crate::app::services::db_compat::db_time(at))
        .bind(user)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn counts_match_db_and_roll_at_seoul_midnight() {
    with_app(|_, pool| async move {
        // 기준 시각 12-10 03:00 UTC = 서울 12-10 12:00 → 오늘은 [12-09 15:00, 12-10 15:00) UTC
        let now = utc(10, 3, 0);
        let u1 = add_user(&pool, "u1@test.dev", "active").await;
        let u2 = add_user(&pool, "u2@test.dev", "active").await;
        let u3 = add_user(&pool, "u3@test.dev", "pending").await;
        set_created(&pool, u1, utc(9, 14, 59)).await; // 서울 어제 23:59
        set_created(&pool, u2, utc(9, 15, 0)).await; // 서울 오늘 00:00
        set_created(&pool, u3, utc(10, 1, 0)).await;

        let b = add_board(&pool).await;
        add_post(&pool, b, u1, "어제", utc(9, 14, 59), false).await;
        let p2 = add_post(&pool, b, u1, "오늘1", utc(9, 15, 0), false).await;
        add_post(&pool, b, u1, "오늘2", utc(10, 2, 0), false).await;
        add_post(&pool, b, u1, "휴지통", utc(10, 2, 0), true).await;

        add_comment(&pool, p2, u1, "approved", false).await;
        add_comment(&pool, p2, u2, "approved", false).await;
        add_comment(&pool, p2, u2, "pending", false).await;
        add_comment(&pool, p2, u2, "approved", true).await;

        let s = admin_stats::stats_at(&pool, now).await.unwrap();
        assert_eq!(s.total_posts, 3);
        assert_eq!(s.total_boards, 1);
        assert_eq!(s.total_members, 2, "pending 회원은 제외");
        assert_eq!(s.today_signups, 2, "서울 00:00 이후만");
        assert_eq!(s.today_posts, 2);
        assert_eq!(s.total_comments, 2);
        assert_eq!(s.pending_comments, 1);
        assert_eq!(s.trashed_posts, 1);
        assert_eq!(s.trashed_comments, 1);

        // 최근 목록은 최신순 5건까지, 휴지통 글 제외
        assert_eq!(s.recent_posts.len(), 3);
        assert_eq!(s.recent_posts[0].title, "오늘2");
        assert_eq!(s.recent_posts[0].created_at, "2026-12-10 11:00");
        assert_eq!(s.recent_members[0].email, "u3@test.dev");
        assert!(s.recent_admin_logs.is_empty());
    })
    .await;
}

#[tokio::test]
async fn recent_lists_are_capped_at_five() {
    with_app(|_, pool| async move {
        let u = add_user(&pool, "u@test.dev", "active").await;
        let b = add_board(&pool).await;
        for i in 0..7 {
            add_post(&pool, b, u, &format!("글{i}"), utc(10, 1, i), false).await;
            crate::framework::dialect::query(
                "INSERT INTO admin_logs (admin_id, admin_email, method, path, ip_hash) \
                 VALUES (1, 'root@test.dev', 'POST', '/admin/x', 'h')",
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        let s = admin_stats::stats(&pool).await.unwrap();
        assert_eq!(s.recent_posts.len(), 5);
        assert_eq!(s.recent_posts[0].title, "글6");
        assert_eq!(s.recent_admin_logs.len(), 5);
    })
    .await;
}

#[tokio::test]
async fn dashboard_renders_stats_and_escapes_titles() {
    with_app(|mut c, pool| async move {
        let admin = add_user(&pool, "root@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        let b = add_board(&pool).await;
        let p = add_post(&pool, b, admin, "<b>굵게</b>", Utc::now(), false).await;
        add_comment(&pool, p, admin, "pending", false).await;
        add_post(&pool, b, admin, "삭제됨", Utc::now(), true).await;

        let r = c
            .post(
                "/admin/login",
                &[("email", "root@test.dev"), ("password", PW)],
            )
            .await;
        assert_eq!(r.location(), Some("/admin"));
        let d = c.get("/admin").await;
        assert_eq!(d.status, 200);
        assert!(d.body.contains("<strong>1</strong><span>전체 글</span>"));
        assert!(d
            .body
            .contains("<strong>1</strong><span>승인 대기 댓글</span>"));
        assert!(d.body.contains("<strong>1</strong><span>휴지통 글</span>"));
        assert!(d.body.contains("<strong>1</strong><span>오늘 글</span>"));
        assert!(d.body.contains("&lt;b&gt;굵게"), "제목은 이스케이프된다");
        assert!(!d.body.contains("<b>굵게"));
        assert!(!d.body.contains("삭제됨</a>"), "휴지통 글은 최근 글에 없다");
        assert!(d.body.contains("/b/free/"));
    })
    .await;
}

async fn add_backup(pool: &DbPool, status: &str, finished: DateTime<Utc>) {
    let at = crate::app::services::db_compat::db_time(finished);
    crate::framework::dialect::insert_id(
        "INSERT INTO backups (filename, status, created_at, finished_at) VALUES (?, ?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(status)
    .bind(at)
    .bind(at)
    .fetch(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn backup_check_follows_latest_backup() {
    use crate::app::services::ops_health::{backup_check, Level};
    with_app(|_c, pool| async move {
        let now = utc(20, 3, 0);
        assert_eq!(backup_check(&pool, now).await.level, Level::Warn, "없음");

        add_backup(&pool, "ready", utc(12, 3, 0)).await;
        let old = backup_check(&pool, now).await;
        assert_eq!(old.level, Level::Warn, "8일 전");
        assert_eq!(old.value, "2026-12-12 12:00", "서울 시각");

        add_backup(&pool, "ready", utc(19, 3, 0)).await;
        assert_eq!(backup_check(&pool, now).await.level, Level::Ok);

        add_backup(&pool, "failed", utc(20, 2, 0)).await;
        let failed = backup_check(&pool, now).await;
        assert_eq!(failed.level, Level::Warn, "최근 시도가 실패");
        assert_eq!(failed.value, "2026-12-19 12:00", "마지막 성공 시각");
    })
    .await;
}

#[tokio::test]
async fn dashboard_shows_ops_health() {
    with_app(|mut c, pool| async move {
        let admin = add_user(&pool, "root@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        c.post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
        let d = c.get("/admin").await;
        assert_eq!(d.status, 200);
        for name in ["디스크 여유", "마지막 백업", "인증서 만료"] {
            assert!(d.body.contains(name), "{name}");
        }
        assert!(d
            .body
            .contains(r#"<span class="health health-warn">주의</span>"#));
        add_backup(&pool, "ready", Utc::now()).await;
        let d = c.get("/admin").await;
        assert!(d
            .body
            .contains(r#"<span class="health health-ok">정상</span>"#));
    })
    .await;
}
