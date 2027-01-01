//! 실패한 큐 작업 화면 통합 테스트 (이슈 #136). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::jobs::{send_mail::SendMailJob, webhook::WebhookJob};
use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::{email_verification as ev, newsletter, password_reset as pr};
use crate::framework::db::DbPool;
use crate::framework::dialect::{query, query_as, query_scalar, utc_ago, SIGNED};
use crate::framework::worker::JobQueue;
use axum::http::StatusCode;

const PW: &str = "password123";
const BASE: &str = "/admin/jobs";

async fn admin(c: &Client, pool: &DbPool) -> Client {
    let id = add_user(pool, "root@test.dev", "active").await;
    query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let mut a = c.fresh();
    let r = a
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"), "운영자 로그인 실패");
    a
}

async fn last_id(pool: &DbPool) -> i64 {
    query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT CAST(MAX(id) AS {SIGNED}) FROM queue_jobs"
    )))
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 마지막에 넣은 작업을 재시도 한도를 넘긴 상태로 바꾸고 id 를 돌려준다.
async fn kill_last(pool: &DbPool, error: &str) -> i64 {
    let id = last_id(pool).await;
    query("UPDATE queue_jobs SET status = 'dead', attempts = 4, last_error = ? WHERE id = ?")
        .bind(error)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

pub(crate) async fn dead_mail(pool: &DbPool, (subject, body): (String, String)) -> i64 {
    JobQueue::new(pool.clone())
        .dispatch(SendMailJob {
            to: "reader@test.dev".into(),
            subject,
            body,
        })
        .await;
    kill_last(pool, "SMTP 발송 실패: connection refused").await
}

async fn status(pool: &DbPool, id: i64) -> Option<(String, i64)> {
    query_as(sqlx::AssertSqlSafe(format!(
        "SELECT status, CAST(attempts AS {SIGNED}) FROM queue_jobs WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
    .unwrap()
}

fn dead() -> Option<(String, i64)> {
    Some(("dead".into(), 4))
}

fn requeued() -> Option<(String, i64)> {
    Some(("pending".into(), 0))
}

fn plain() -> (String, String) {
    ("안내".into(), "링크 없는 메일".into())
}

#[tokio::test]
async fn list_shows_dead_jobs_without_secrets() {
    with_app(|c, pool| async move {
        let mut a = admin(&c, &pool).await;
        dead_mail(
            &pool,
            (
                "<b>제목</b>".into(),
                "비밀 본문 https://x.kr/verify-email?token=RAWTOKEN".into(),
            ),
        )
        .await;
        JobQueue::new(pool.clone())
            .dispatch(WebhookJob {
                webhook_id: 7,
                event: "post.created".into(),
                payload: serde_json::json!({"data": {"title": "웹훅 본문"}}),
            })
            .await;
        kill_last(
            &pool,
            "웹훅 응답 500 https://hooks.test/services/SECRETPATH",
        )
        .await;
        // 아직 재시도 중인 작업은 목록에 없다
        JobQueue::new(pool.clone())
            .dispatch(SendMailJob {
                to: "pending@test.dev".into(),
                subject: "대기 중".into(),
                body: String::new(),
            })
            .await;

        let r = a.get(BASE).await;
        assert_eq!(r.status, StatusCode::OK);
        for shown in [
            "총 2건",
            "reader@test.dev",
            "&lt;b&gt;제목",
            "connection refused",
            "post.created",
            "웹훅 응답 500",
        ] {
            assert!(r.body.contains(shown), "{shown}");
        }
        for hidden in [
            "비밀 본문",
            "RAWTOKEN",
            "웹훅 본문",
            "SECRETPATH",
            "<b>제목",
            "pending@test.dev",
        ] {
            assert!(!r.body.contains(hidden), "{hidden}");
        }
    })
    .await;
}

#[tokio::test]
async fn retry_requeues_and_delete_removes_only_dead_jobs() {
    with_app(|c, pool| async move {
        let mut a = admin(&c, &pool).await;
        let id = dead_mail(&pool, plain()).await;
        let retry = format!("{BASE}/{id}/retry");
        let delete = format!("{BASE}/{id}/delete");

        // CSRF 토큰이 없거나 운영자가 아니면 바뀌지 않는다
        assert_eq!(a.post_no_csrf(&retry).await.status, StatusCode::FORBIDDEN);
        let mut guest = c.fresh();
        guest.post(&retry, &[]).await;
        guest.post(&delete, &[]).await;
        assert_eq!(status(&pool, id).await, dead());

        assert_eq!(a.post(&retry, &[]).await.location(), Some(BASE));
        assert_eq!(status(&pool, id).await, requeued());
        // 이미 큐로 돌아간 작업은 다시 실행하거나 지울 수 없다
        assert_eq!(a.post(&retry, &[]).await.status, StatusCode::NOT_FOUND);
        assert_eq!(a.post(&delete, &[]).await.status, StatusCode::NOT_FOUND);
        assert_eq!(status(&pool, id).await, requeued());

        let id = dead_mail(&pool, plain()).await;
        let delete = format!("{BASE}/{id}/delete");
        assert_eq!(a.post(&delete, &[]).await.location(), Some(BASE));
        assert_eq!(status(&pool, id).await, None);

        let logged: i64 = query_scalar("SELECT COUNT(*) FROM admin_logs WHERE path = ?")
            .bind(&delete)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(logged, 1, "활동 로그");
    })
    .await;
}

#[tokio::test]
async fn mail_with_dead_link_is_not_resent() {
    with_app(|c, pool| async move {
        let mut a = admin(&c, &pool).await;
        let user = add_user(&pool, "reader@test.dev", "pending").await;
        let site = "https://x.kr";

        let verify = ev::issue_verify_token(&pool, user).await.unwrap();
        let verify = dead_mail(&pool, ev::verify_mail(site, "독자", &verify)).await;
        let reset = pr::issue_reset_token(&pool, user).await.unwrap();
        let reset = dead_mail(&pool, pr::reset_mail(site, "독자", &reset)).await;
        let sub = newsletter::subscribe(&pool, "reader@test.dev")
            .await
            .unwrap()
            .unwrap();
        let confirm = dead_mail(&pool, newsletter::confirm_mail(site, "사이트", &sub)).await;

        // 유효한 동안에는 다시 보낸다
        for id in [verify, reset, confirm] {
            a.post(&format!("{BASE}/{id}/retry"), &[]).await;
            assert_eq!(status(&pool, id).await, requeued(), "{id}");
            query("UPDATE queue_jobs SET status = 'dead', attempts = 4 WHERE id = ?")
                .bind(id)
                .execute(&pool)
                .await
                .unwrap();
        }

        // 확인을 마쳤으므로 확인 링크는 죽고, 새 글 알림의 해지 링크는 살아 있다
        assert!(newsletter::confirm(&pool, &sub).await.unwrap());
        let unsub: String = query_scalar("SELECT unsub_token FROM newsletter_subscribers")
            .fetch_one(&pool)
            .await
            .unwrap();
        let mail = || newsletter::post_mail(site, "사이트", "새 글", "/b/free/1", &unsub);
        let news = dead_mail(&pool, mail()).await;
        a.post(&format!("{BASE}/{news}/retry"), &[]).await;
        assert_eq!(status(&pool, news).await, requeued());

        // 인증은 만료, 재설정은 사용됨, 뉴스레터는 해지
        query(sqlx::AssertSqlSafe(format!(
            "UPDATE email_tokens SET expires_at = {} WHERE kind = 'verify'",
            utc_ago("1", "HOUR")
        )))
        .execute(&pool)
        .await
        .unwrap();
        query("UPDATE email_tokens SET used_at = CURRENT_TIMESTAMP WHERE kind = 'reset'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(newsletter::unsubscribe(&pool, &unsub).await.unwrap());
        let news = dead_mail(&pool, mail()).await;

        for id in [verify, reset, confirm, news] {
            let r = a.post(&format!("{BASE}/{id}/retry"), &[]).await;
            assert_eq!(r.location(), Some(BASE));
            assert_eq!(status(&pool, id).await, dead(), "{id}");
            assert!(a.get(BASE).await.body.contains("다시 보내지 않았습니다"));
        }
    })
    .await;
}

#[tokio::test]
async fn dashboard_warns_about_dead_jobs() {
    with_app(|c, pool| async move {
        let mut a = admin(&c, &pool).await;
        let id = dead_mail(&pool, plain()).await;
        let row = |level: &str, label: &str, value: &str| {
            format!(
                r#"<a href="{BASE}">실패한 작업</a></td><td><span class="health health-{level}">{label}</span></td><td>{value}</td>"#
            )
        };
        let d = a.get("/admin").await;
        assert!(d.body.contains(&row("warn", "주의", "1건")));
        a.post(&format!("{BASE}/{id}/delete"), &[]).await;
        let d = a.get("/admin").await;
        assert!(d.body.contains(&row("ok", "정상", "0건")));
    })
    .await;
}
