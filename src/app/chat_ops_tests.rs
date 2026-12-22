//! 채팅 운영 기능 테스트 (이슈 #41): 회원 차단, 방 단위 강제 종료, 보존 기간, 운영자 삭제 기록.
//! 켜기/끄기가 전역 스냅샷이라 단독 실행한다.

use crate::app::chat_tests::{add_message, add_room, enable, json, member};
use crate::app::chat_ws_tests::{admin_member, enter, exec, ticket};
use crate::app::login_tests::{add_user, with_app_exclusive, Client};
use crate::app::services::{chat_admin, site};
use crate::app::site_tests::{admin, Reset};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::json as j;

const BANS: &str = "/admin/chat/bans";

/// 서울 시각 `datetime-local` 입력값
fn seoul_input(after: Duration) -> String {
    (Utc::now() + after + Duration::hours(9))
        .format("%Y-%m-%dT%H:%M")
        .to_string()
}

async fn ban(root: &mut Client, who: &str, expires: &str) {
    let form = [("member", who), ("reason", "도배"), ("expires_at", expires)];
    assert_eq!(root.post(BANS, &form).await.location(), Some(BANS));
}

async fn count(pool: &DbPool, sql: &'static str) -> i64 {
    dialect::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn ban_id(pool: &DbPool) -> i64 {
    count(pool, "SELECT MAX(id) FROM chat_bans").await
}

// ---- 차단 ----

#[tokio::test]
async fn ban_closes_every_connection_and_unban_lets_back_in() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "other", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let (mut chief, _) = admin_member(&c, &pool).await;
        let mut root = admin(&c, &pool).await;
        let addr = c.serve().await;
        let mut here = enter(addr, &mut m, "lobby").await;
        let mut there = enter(addr, &mut m, "other").await;
        let mut bystander = enter(addr, &mut chief, "lobby").await;

        ban(&mut root, "m@test.dev", "").await;
        here.expect_closed("banned", 4403).await;
        there.expect_closed("banned", 4403).await;
        bystander.say_ok("저는 남아 있습니다").await;
        let r = m.post("/chat/lobby/ticket", &[]).await;
        assert_eq!(json(&r.body)["code"], "banned");
        let page = root.get(BANS).await.body;
        assert!(page.contains("도배") && page.contains("무기한"), "{page}");

        // 번호로 다시 차단하면 기존 차단을 바꾼다. 그래야 해제 한 번으로 풀린다
        ban(&mut root, &id.to_string(), &seoul_input(Duration::days(1))).await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM chat_bans").await, 1);
        let path = format!("{BANS}/{}/delete", ban_id(&pool).await);
        assert_eq!(root.post(&path, &[]).await.location(), Some(BANS));
        ticket(&mut m, "lobby").await;
        assert_eq!(root.post(&path, &[]).await.status, StatusCode::NOT_FOUND);
    })
    .await;
}

#[tokio::test]
async fn expired_ban_has_no_effect_and_stays_listed() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let mut root = admin(&c, &pool).await;
        ban(&mut root, "m@test.dev", &seoul_input(Duration::hours(1))).await;
        let r = m.post("/chat/lobby/ticket", &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert!(root.get(BANS).await.body.contains("까지"));

        exec(
            &pool,
            "UPDATE chat_bans SET expires_at = '2020-01-01 00:00:00' WHERE user_id = ?",
            id,
        )
        .await;
        ticket(&mut m, "lobby").await;
        assert!(root.get(BANS).await.body.contains("만료됨"));
        // 지난 차단은 기록으로 남는다
        ban(&mut root, "m@test.dev", "").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM chat_bans").await, 2);
    })
    .await;
}

#[tokio::test]
async fn bans_work_while_chat_is_off_and_reject_bad_input() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        assert!(!site::chat_enabled());
        let (mut m, _) = member(&c, &pool).await;
        assert_eq!(m.post(BANS, &[]).await.location(), Some("/admin/login"));
        let gone = add_user(&pool, "gone@test.dev", "withdrawn")
            .await
            .to_string();
        let mut root = admin(&c, &pool).await;
        assert_eq!(root.post_no_csrf(BANS).await.status, StatusCode::FORBIDDEN);
        assert!(root.get("/admin/chat").await.body.contains(BANS));

        let long = "가".repeat(256);
        let past = seoul_input(Duration::hours(-1));
        for (who, reason, expires) in [
            ("", "", ""),
            ("nobody@test.dev", "", ""),
            ("999999", "", ""),
            (gone.as_str(), "", ""),
            ("root@test.dev", "", ""),
            ("m@test.dev", long.as_str(), ""),
            ("m@test.dev", "", past.as_str()),
            ("m@test.dev", "", "내일"),
        ] {
            let form = [("member", who), ("reason", reason), ("expires_at", expires)];
            root.post(BANS, &form).await;
            let n = count(&pool, "SELECT COUNT(*) FROM chat_bans").await;
            assert_eq!(n, 0, "거절: {who} {expires}");
        }
        ban(&mut root, " m@test.dev ", "").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM chat_bans").await, 1);
    })
    .await;
}

// ---- 방 단위 종료 ----

#[tokio::test]
async fn room_changes_close_everyone_in_that_room_only() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "other", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let (mut chief, _) = admin_member(&c, &pool).await;
        let mut root = admin(&c, &pool).await;
        let addr = c.serve().await;
        let mut far = enter(addr, &mut m, "other").await;
        let path = format!("/admin/chat/{lobby}");
        for (perm, active, error, code) in [
            ("admin", "1", "server_error", 4408),
            ("member", "0", "room_closed", 4404),
        ] {
            exec(
                &pool,
                "UPDATE chat_rooms SET perm = 'member', is_active = '1' WHERE id = ?",
                lobby,
            )
            .await;
            let mut a = enter(addr, &mut m, "lobby").await;
            let mut b = enter(addr, &mut chief, "lobby").await;
            let form = [
                ("slug", "lobby"),
                ("name", "로비"),
                ("description", ""),
                ("perm", perm),
                ("sort_order", "0"),
                ("is_active", active),
            ];
            root.post(&path, &form).await;
            a.expect_closed(error, code).await;
            b.expect_closed(error, code).await;
        }
        far.say_ok("다른 방은 그대로").await;
    })
    .await;
}

// ---- 운영자 삭제 기록 ----

#[tokio::test]
async fn only_admin_deleting_others_messages_is_logged() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let (mut chief, chief_id) = admin_member(&c, &pool).await;
        let addr = c.serve().await;
        let own = add_message(&pool, lobby, id, "내 글", false).await;
        let bad = add_message(&pool, lobby, id, "나쁜 글", false).await;
        let chiefs = add_message(&pool, lobby, chief_id, "운영자 글", false).await;
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut a = enter(addr, &mut chief, "lobby").await;
        s.send(j!({"type":"delete","message_id":own})).await;
        a.expect("deleted").await;
        for id in [chiefs, bad, bad] {
            a.send(j!({"type":"delete","message_id":id})).await;
        }
        // 앞선 요청이 모두 끝난 뒤에야 응답이 온다
        a.expect("deleted").await;
        a.expect("deleted").await;
        a.say_ok("끝").await;
        let logs: Vec<(i64, String, String, String)> =
            dialect::query_as("SELECT admin_id, admin_email, method, path FROM admin_logs")
                .fetch_all(&pool)
                .await
                .unwrap();
        let want = (
            chief_id,
            "chief@test.dev".to_string(),
            "DELETE".to_string(),
            format!("/chat/lobby/messages/{bad}"),
        );
        assert_eq!(logs, [want]);
        let hashes = "SELECT COUNT(*) FROM admin_logs WHERE LENGTH(TRIM(ip_hash)) = 64";
        assert_eq!(count(&pool, hashes).await, 1);
    })
    .await;
}

// ---- 보존 기간 ----

async fn aged(pool: &DbPool, room: i64, days: i64) -> i64 {
    let id = add_message(pool, room, 1, "글", false).await;
    dialect::query("UPDATE chat_messages SET created_at = ? WHERE id = ?")
        .bind(Utc::now() - Duration::days(days))
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn purge_follows_retention_and_is_repeatable() {
    with_app_exclusive(|_, pool| async move {
        let room = add_room(&pool, "lobby", "member", true).await;
        for days in [400, 91, 89, 8, 0] {
            aged(&pool, room, days).await;
        }
        let total = "SELECT COUNT(*) FROM chat_messages";
        let keep = |v: &'static str| {
            let pool = pool.clone();
            async move {
                site::set_setting(&pool, site::KEY_CHAT_RETENTION, Some(v))
                    .await
                    .unwrap();
            }
        };
        // 0 은 무기한이고, 알아볼 수 없는 값이면 지우지 않는다
        for v in ["0", "-5", "abc"] {
            keep(v).await;
            assert_eq!(chat_admin::purge_old(&pool).await.unwrap(), 0, "{v}");
        }
        site::set_setting(&pool, site::KEY_CHAT_RETENTION, None)
            .await
            .unwrap();
        assert_eq!(chat_admin::purge_old(&pool).await.unwrap(), 2, "기본 90일");
        assert_eq!(chat_admin::purge_old(&pool).await.unwrap(), 0);
        keep("7").await;
        assert_eq!(chat_admin::purge_old(&pool).await.unwrap(), 2);
        assert_eq!(count(&pool, total).await, 1);
    })
    .await;
}

#[tokio::test]
async fn purge_deletes_more_than_one_batch() {
    with_app_exclusive(|_, pool| async move {
        let room = add_room(&pool, "lobby", "member", true).await;
        for _ in 0..5 {
            aged(&pool, room, 100).await;
        }
        let fresh = aged(&pool, room, 1).await;
        aged(&pool, room, 100).await;
        let cutoff = Utc::now() - Duration::days(90);
        let n = chat_admin::purge_before(&pool, cutoff, 2).await.unwrap();
        assert_eq!(n, 6);
        assert_eq!(
            count(&pool, "SELECT MIN(id) FROM chat_messages").await,
            fresh
        );
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM chat_messages").await, 1);
    })
    .await;
}

#[tokio::test]
async fn admin_sets_retention_days() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        let mut root = admin(&c, &pool).await;
        let path = "/admin/chat/retention";
        assert!(root.get("/admin/chat").await.body.contains(r#"value="90""#));
        for (raw, saved) in [
            ("30", 30),
            ("0", 0),
            ("3651", 0),
            ("-1", 0),
            ("", 0),
            ("x", 0),
        ] {
            root.post(path, &[("days", raw)]).await;
            let days = chat_admin::retention_days(&pool).await.unwrap();
            assert_eq!(days, Some(saved), "입력 {raw:?}");
        }
        assert!(root.get("/admin/chat").await.body.contains(r#"value="0""#));
    })
    .await;
}
