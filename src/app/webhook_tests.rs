//! 웹훅 통합 테스트 (이슈 #142). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::jobs::webhook::deliver;
use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::models::webhook::Webhook;
use crate::framework::db::{DbPool, Model};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PW: &str = "password123";

pub(crate) async fn add_hook(pool: &DbPool, events: &str, active: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO webhooks (url, events, is_active) VALUES ('https://hook.test/x', ?, ?)",
    )
    .bind(events)
    .bind(active)
    .fetch(pool)
    .await
    .unwrap() as i64
}

pub(crate) async fn jobs(pool: &DbPool) -> Vec<serde_json::Value> {
    let rows: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT payload FROM queue_jobs WHERE name = 'WebhookJob' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let jobs: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    // 모든 이벤트의 본문이 계약 문서와 같아야 한다(이슈 #77)
    for j in &jobs {
        crate::app::contract_tests::assert_documented_payload(&j["payload"]);
    }
    jobs
}

async fn add_board(pool: &DbPool, perm_read: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_read, perm_write, perm_comment) \
         VALUES ('free', '자유', 10, ?, 'member', 'member')",
    )
    .bind(perm_read)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn write(c: &mut Client, extra: &[(&str, &str)]) {
    let mut f = vec![("title", "새 글 제목"), ("content", "<p>비밀 본문</p>")];
    f.extend_from_slice(extra);
    let r = c.post("/b/free/write", &f).await;
    assert!(r.location().is_some(), "글쓰기 실패: {}", r.status);
}

#[tokio::test]
async fn public_post_queues_job_with_slack_text_and_no_body() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        let hid = add_hook(&pool, "post.created,comment.created", true).await;
        add_hook(&pool, "comment.created", true).await; // 구독 안 함
        add_hook(&pool, "post.created", false).await; // 비활성
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, &[]).await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["webhook_id"], hid);
        assert_eq!(j[0]["event"], "post.created");
        let p = &j[0]["payload"];
        assert_eq!(p["text"], "post.created 발생: 새 글 제목");
        assert_eq!(p["data"]["title"], "새 글 제목");
        assert!(p["data"]["url"].as_str().unwrap().contains("/b/free/"));
        assert!(!p.to_string().contains("비밀 본문"), "본문이 새면 안 된다");
    })
    .await;
}

#[tokio::test]
async fn no_webhooks_means_no_jobs_and_writing_still_works() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, &[]).await;
        assert!(jobs(&pool).await.is_empty());
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1);
    })
    .await;
}

#[tokio::test]
async fn private_board_and_secret_post_are_not_sent() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "member").await;
        add_hook(&pool, "post.created,post.updated", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, &[]).await;
        assert!(
            jobs(&pool).await.is_empty(),
            "회원 전용 게시판은 새면 안 된다"
        );
    })
    .await;
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        add_hook(&pool, "post.created", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, &[("is_secret", "1")]).await;
        assert!(jobs(&pool).await.is_empty(), "비밀글은 새면 안 된다");
    })
    .await;
}

#[tokio::test]
async fn comment_queues_job_without_body() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        let bid = add_board(&pool, "all").await;
        let pid = crate::framework::dialect::insert_id(
            "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '글', '<p>x</p>', 'x')",
        )
        .bind(bid)
        .bind(uid)
        .fetch(&pool)
        .await
        .unwrap() as i64;
        add_hook(&pool, "comment.created", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post(&format!("/b/free/{pid}/comments"), &[("content", "안녕하세요")])
            .await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1, "댓글 알림 1건");
        assert_eq!(j[0]["event"], "comment.created");
        assert_eq!(j[0]["payload"]["data"]["post_id"], pid);
        assert!(!j[0]["payload"].to_string().contains("안녕하세요"));
    })
    .await;
}

async fn add_post(pool: &DbPool, bid: i64, uid: i64, secret: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_secret) \
         VALUES (?, ?, '삭제될 글', '<p>비밀 본문</p>', 'x', ?)",
    )
    .bind(bid)
    .bind(uid)
    .bind(secret)
    .fetch(pool)
    .await
    .unwrap() as i64
}

#[tokio::test]
async fn deleting_public_post_queues_post_deleted_without_body() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        let bid = add_board(&pool, "all").await;
        let pid = add_post(&pool, bid, uid, false).await;
        add_hook(&pool, "post.deleted", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post(&format!("/b/free/{pid}/delete"), &[]).await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1, "삭제 알림 정확히 1건");
        assert_eq!(j[0]["event"], "post.deleted");
        assert_eq!(j[0]["payload"]["data"]["id"], pid);
        assert!(!j[0]["payload"].to_string().contains("비밀 본문"));
    })
    .await;
}

#[tokio::test]
async fn deleting_secret_post_is_not_sent() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        let bid = add_board(&pool, "all").await;
        let pid = add_post(&pool, bid, uid, true).await;
        add_hook(&pool, "post.deleted", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post(&format!("/b/free/{pid}/delete"), &[]).await;
        assert!(jobs(&pool).await.is_empty(), "비밀글 삭제는 새면 안 된다");
    })
    .await;
}

#[tokio::test]
async fn deleting_comment_queues_comment_deleted() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        let bid = add_board(&pool, "all").await;
        let pid = add_post(&pool, bid, uid, false).await;
        let cid = crate::framework::dialect::insert_id(
            "INSERT INTO comments (post_id, user_id, content, status) VALUES (?, ?, '댓글 본문', 'approved')",
        )
        .bind(pid)
        .bind(uid)
        .fetch(&pool)
        .await
        .unwrap() as i64;
        add_hook(&pool, "comment.deleted", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post(&format!("/b/free/{pid}/comments/{cid}/delete"), &[])
            .await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["event"], "comment.deleted");
        assert_eq!(j[0]["payload"]["data"]["id"], cid);
        assert!(!j[0]["payload"].to_string().contains("댓글 본문"));
    })
    .await;
}

#[tokio::test]
async fn editing_public_post_queues_post_updated() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        let bid = add_board(&pool, "all").await;
        let pid = add_post(&pool, bid, uid, false).await;
        add_hook(&pool, "post.updated", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post(
            &format!("/b/free/{pid}/edit"),
            &[("title", "고친 제목"), ("content", "<p>비밀 본문</p>")],
        )
        .await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["event"], "post.updated");
        assert_eq!(j[0]["payload"]["data"]["title"], "고친 제목");
        assert!(!j[0]["payload"].to_string().contains("비밀 본문"));
    })
    .await;
}

#[tokio::test]
async fn registration_queues_user_registered_without_password() {
    with_app(|mut c, pool| async move {
        add_hook(&pool, "user.registered", true).await;
        let form = c.get("/register").await;
        let answer = crate::app::login_tests::solve_captcha(&form.body);
        c.post(
            "/register",
            &[
                ("email", "new@test.dev"),
                ("password", PW),
                ("password_confirm", PW),
                ("nickname", "새회원"),
                ("captcha_answer", &answer),
            ],
        )
        .await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["event"], "user.registered");
        assert_eq!(j[0]["payload"]["data"]["nickname"], "새회원");
        assert!(!j[0]["payload"].to_string().contains(PW));
    })
    .await;
}

#[tokio::test]
async fn email_verification_queues_user_verified_once() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "pending").await;
        let raw = crate::app::services::email_verification::issue_verify_token(&pool, uid)
            .await
            .unwrap();
        add_hook(&pool, "user.verified", true).await;
        c.get(&format!("/verify-email?token={raw}")).await;
        c.get(&format!("/verify-email?token={raw}")).await; // 재사용은 발행 안 함
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1, "인증 완료 알림 정확히 1건");
        assert_eq!(j[0]["event"], "user.verified");
        assert_eq!(j[0]["payload"]["data"]["id"], uid);
    })
    .await;
}

#[tokio::test]
async fn withdrawal_queues_user_withdrawn_with_id_only() {
    with_app(|c, pool| async move {
        let uid = add_user(&pool, "u@test.dev", "active").await;
        add_hook(&pool, "user.withdrawn", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        u.post("/me/withdraw", &[("password", PW)]).await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["event"], "user.withdrawn");
        assert_eq!(j[0]["payload"]["data"]["id"], uid);
        assert!(!j[0]["payload"].to_string().contains("u@test.dev"));
    })
    .await;
}

/// 한 번 응답하고 끝나는 로컬 수신 서버. (요청 헤더+본문 전체, 응답 상태줄)를 돌려준다.
async fn one_shot_server(status: &'static str) -> (String, tokio::task::JoinHandle<String>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", l.local_addr().unwrap());
    let h = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = vec![0u8; 8192];
        let mut got = Vec::new();
        loop {
            let n = s.read(&mut buf).await.unwrap();
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some(i) = text.find("\r\n\r\n") {
                let len = text[..i]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if got.len() >= i + 4 + len {
                    break;
                }
            }
            if n == 0 {
                break;
            }
        }
        let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        s.write_all(resp.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&got).to_string()
    });
    (url, h)
}

fn hook(url: &str, secret: Option<&str>) -> Webhook {
    Webhook {
        id: 1,
        url: url.into(),
        events: "post.created".into(),
        secret: secret.map(String::from),
        is_active: true,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

#[tokio::test]
async fn deliver_signs_when_secret_and_skips_signature_without() {
    let payload = serde_json::json!({"text": "t", "event": "post.created"});
    let (url, h) = one_shot_server("200 OK").await;
    deliver(&hook(&url, Some("s3cret")), &payload)
        .await
        .unwrap();
    let req = h.await.unwrap().to_ascii_lowercase();
    let body = serde_json::to_vec(&payload).unwrap();
    let expected = crate::app::services::webhook::signature("s3cret", &body);
    assert!(
        req.contains(&format!("x-aileno-signature: {expected}")),
        "{req}"
    );

    let (url, h) = one_shot_server("200 OK").await;
    deliver(&hook(&url, None), &payload).await.unwrap();
    assert!(!h
        .await
        .unwrap()
        .to_ascii_lowercase()
        .contains("x-aileno-signature"));
}

#[tokio::test]
async fn deliver_errors_on_non_2xx_so_the_queue_retries() {
    let (url, _h) = one_shot_server("500 Internal Server Error").await;
    let err = deliver(&hook(&url, None), &serde_json::json!({"text": "t"}))
        .await
        .unwrap_err();
    assert!(err.contains("500"), "{err}");
}

#[tokio::test]
async fn admin_crud_validates_and_hides_secret() {
    with_app(|c, pool| async move {
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
            .bind(admin)
            .execute(&pool)
            .await
            .unwrap();
        let mut a = c.fresh();
        let r = a
            .post(
                "/admin/login",
                &[("email", "admin@test.dev"), ("password", PW)],
            )
            .await;
        assert_eq!(r.location(), Some("/admin"));
        let n = |pool: DbPool| async move { Webhook::all(&pool).await.unwrap().len() };
        // http 는 development 가 아니면 거부된다(테스트 환경은 development 일 수 있어 ftp 로 확인)
        a.post(
            "/admin/webhooks",
            &[("url", "ftp://x.test/h"), ("ev_post_created", "1")],
        )
        .await;
        a.post("/admin/webhooks", &[("url", "https://x.test/h")])
            .await;
        assert_eq!(n(pool.clone()).await, 0, "잘못된 입력은 저장되지 않는다");
        let r = a
            .post(
                "/admin/webhooks",
                &[
                    ("url", "https://x.test/h"),
                    ("ev_post_created", "1"),
                    ("secret", "topsecret"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/admin/webhooks"));
        let w = Webhook::all(&pool).await.unwrap().remove(0);
        assert_eq!(w.events, "post.created");
        assert!(w.is_active);
        let page = a.get("/admin/webhooks").await.body;
        assert!(!page.contains("topsecret"));
        let edit = a.get(&format!("/admin/webhooks/{}/edit", w.id)).await.body;
        assert!(!edit.contains("topsecret"));
        // 비우면 시크릿 유지
        a.post(
            &format!("/admin/webhooks/{}", w.id),
            &[
                ("url", "https://y.test/h"),
                ("ev_comment_created", "1"),
                ("secret", ""),
            ],
        )
        .await;
        let w = Webhook::find(&pool, w.id).await.unwrap().unwrap();
        assert_eq!(w.url, "https://y.test/h");
        assert_eq!(w.events, "comment.created");
        assert_eq!(w.secret.as_deref(), Some("topsecret"));
        a.post(&format!("/admin/webhooks/{}/toggle", w.id), &[])
            .await;
        assert!(!Webhook::find(&pool, w.id).await.unwrap().unwrap().is_active);
        a.post(&format!("/admin/webhooks/{}/delete", w.id), &[])
            .await;
        assert_eq!(n(pool.clone()).await, 0);
    })
    .await;
}

/// 캐시가 빈(=재시작 직후) 상태로 예약 발행 스캔을 한 번 돌린다.
async fn scan(pool: &DbPool) {
    let state = crate::framework::core::AppState {
        view_dir: "views".into(),
        db: pool.clone(),
        realtime: crate::framework::realtime::RealtimeHub::new(16),
        queue: crate::framework::worker::JobQueue::new(pool.clone()),
        cache: crate::framework::cache::Cache::memory(),
    };
    crate::app::services::scheduled_publish::publish_due(&state)
        .await
        .unwrap();
}

/// 글의 예약 시각을 지금에서 `offset_secs` 떨어진 시각으로 바꾼다(음수면 이미 공개됨).
async fn set_schedule(pool: &DbPool, offset_secs: i64) {
    let t = chrono::Utc::now() + chrono::Duration::seconds(offset_secs);
    crate::framework::dialect::query("UPDATE posts SET published_at = ?")
        .bind(crate::app::services::db_compat::db_time(t))
        .execute(pool)
        .await
        .unwrap();
}

const SCHEDULED: &[(&str, &str)] = &[
    ("published_field", "1"),
    ("published_at", "2037-01-01T09:00"),
];

async fn events(pool: &DbPool) -> Vec<String> {
    jobs(pool)
        .await
        .iter()
        .map(|j| j["event"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn scheduled_post_sends_created_once_when_it_becomes_public() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        add_hook(&pool, "post.created", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, SCHEDULED).await;
        scan(&pool).await;
        assert!(jobs(&pool).await.is_empty(), "공개 전에는 보내지 않는다");

        set_schedule(&pool, -30).await;
        scan(&pool).await;
        // 재시작으로 스캔 시각을 잃어 같은 구간을 다시 훑어도 한 번만 보낸다
        scan(&pool).await;
        let j = jobs(&pool).await;
        assert_eq!(j.len(), 1);
        assert_eq!(j[0]["event"], "post.created");
        let p = &j[0]["payload"];
        assert_eq!(p["data"]["title"], "새 글 제목");
        assert_eq!(p["data"]["board"], "free");
        assert!(p["data"]["url"].as_str().unwrap().contains("/b/free/"));
    })
    .await;
}

#[tokio::test]
async fn post_sent_at_store_is_not_sent_again_by_scan() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        add_hook(&pool, "post.created", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, &[]).await;
        assert_eq!(jobs(&pool).await.len(), 1);
        // 공개했던 글을 다시 예약으로 돌렸다가 그 시각이 지난 경우
        set_schedule(&pool, -30).await;
        scan(&pool).await;
        assert_eq!(jobs(&pool).await.len(), 1);
    })
    .await;
}

#[tokio::test]
async fn scheduled_post_on_private_board_is_never_sent() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "member").await;
        add_hook(&pool, "post.created", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, SCHEDULED).await;
        set_schedule(&pool, -30).await;
        scan(&pool).await;
        // 나중에 게시판을 공개로 바꿔도 지난 글이 새 글로 쏟아지지 않는다
        crate::framework::dialect::query("UPDATE boards SET perm_read = 'all'")
            .execute(&pool)
            .await
            .unwrap();
        scan(&pool).await;
        assert!(jobs(&pool).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn clearing_schedule_by_edit_sends_created_once() {
    with_app(|c, pool| async move {
        add_user(&pool, "u@test.dev", "active").await;
        add_board(&pool, "all").await;
        add_hook(&pool, "post.created,post.updated", true).await;
        let mut u = c.fresh();
        login(&mut u, "u@test.dev").await;
        write(&mut u, SCHEDULED).await;
        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        let form = [
            ("title", "새 글 제목"),
            ("content", "<p>본문</p>"),
            ("published_field", "1"),
            ("published_at", ""),
        ];
        for _ in 0..2 {
            let r = u.post(&format!("/b/free/{id}/edit"), &form).await;
            assert!(r.location().is_some(), "수정 실패: {}", r.status);
        }
        scan(&pool).await;
        assert_eq!(
            events(&pool).await,
            ["post.created", "post.updated", "post.updated"]
        );
    })
    .await;
}
