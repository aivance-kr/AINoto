//! 채팅 웹소켓 테스트 (이슈 #40). 앱을 실제 TCP 로 띄우고 `tokio-tungstenite` 로 붙는다.
//! 켜기/끄기가 전역 스냅샷이라 단독 실행한다. 시간·개수 한도는 작은 값의 테스트용 허브로 확인한다.

use crate::app::chat_tests::{add_message, add_room, enable, json, login, member};
use crate::app::controllers::chat as controller;
use crate::app::login_tests::{add_user, with_app_exclusive, with_app_exclusive_extra, Client};
use crate::app::services::chat_hub::{ChatHub, Close, Limits};
use crate::app::services::site;
use crate::app::site_tests::{admin, Reset};
use crate::framework::core::App;
use crate::framework::db::DbPool;
use crate::framework::dialect;
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json as j, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const WAIT: Duration = Duration::from_secs(5);
const WS: &str = "/chat/ws";

pub(super) struct Sock(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Sock {
    async fn open(addr: SocketAddr, path: &str) -> Self {
        let url = format!("ws://{addr}{path}");
        Self(tokio_tungstenite::connect_async(url).await.unwrap().0)
    }

    pub(super) async fn send(&mut self, frame: Value) {
        self.0.send(Message::Text(frame.to_string())).await.unwrap();
    }

    /// 다음 텍스트 프레임. 닫히면 닫기 코드를 `{"closed": 코드}` 로 준다.
    async fn next(&mut self) -> Value {
        loop {
            let got = tokio::time::timeout(WAIT, self.0.next()).await;
            match got.expect("프레임이 오지 않는다") {
                Some(Ok(Message::Text(t))) => return json(&t),
                Some(Ok(Message::Close(f))) => return j!({"closed": f.map(|f| u16::from(f.code))}),
                Some(Ok(_)) => {}
                other => return j!({"closed": null, "why": format!("{other:?}")}),
            }
        }
    }

    /// 접속자 알림은 건너뛰고 `kind` 프레임을 기다린다. 다른 종류가 먼저 오면 실패.
    pub(super) async fn expect(&mut self, kind: &str) -> Value {
        loop {
            let v = self.next().await;
            if v["type"] == "presence" && kind != "presence" {
                continue;
            }
            assert_eq!(v["type"], kind, "{v}");
            return v;
        }
    }

    async fn expect_error(&mut self, code: &str) -> Value {
        let v = self.expect("error").await;
        assert_eq!(v["code"], code, "{v}");
        assert!(
            !v["message"].as_str().unwrap().contains("chat."),
            "번역됨: {v}"
        );
        v
    }

    pub(super) async fn expect_closed(&mut self, error: &str, code: u16) {
        self.expect_error(error).await;
        assert_eq!(self.next().await, j!({"closed": code}));
    }

    async fn say(&mut self, content: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.send(j!({"type":"send","client_msg_id":id,"content":content}))
            .await;
        id
    }

    /// 보내고 자기 전파와 ack 를 모두 받는다.
    pub(super) async fn say_ok(&mut self, content: &str) -> Value {
        let id = self.say(content).await;
        let shown = self.expect("message").await;
        let ack = self.expect("ack").await;
        assert_eq!(ack["client_msg_id"], id.as_str());
        assert_eq!(ack["message"], shown["message"]);
        shown["message"].clone()
    }
}

pub(super) async fn ticket(c: &mut Client, slug: &str) -> String {
    let r = c.post(&format!("/chat/{slug}/ticket"), &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    json(&r.body)["ticket"].as_str().unwrap().to_string()
}

fn auth(ticket: &str, first: Option<i64>, last: Option<i64>) -> Value {
    j!({"type":"auth","ticket":ticket,"first_seen_id":first,"last_seen_id":last})
}

async fn enter_from(
    addr: SocketAddr,
    c: &mut Client,
    slug: &str,
    first: Option<i64>,
    last: Option<i64>,
) -> (Sock, Value) {
    let t = ticket(c, slug).await;
    let mut s = Sock::open(addr, WS).await;
    s.send(auth(&t, first, last)).await;
    let ready = s.next().await;
    assert_eq!(ready["type"], "ready", "{ready}");
    (s, ready)
}

pub(super) async fn enter(addr: SocketAddr, c: &mut Client, slug: &str) -> Sock {
    enter_from(addr, c, slug, None, None).await.0
}

pub(super) async fn exec(pool: &DbPool, sql: &'static str, id: i64) {
    dialect::query(sql).bind(id).execute(pool).await.unwrap();
}

async fn count_messages(pool: &DbPool) -> i64 {
    dialect::query_scalar("SELECT COUNT(*) FROM chat_messages")
        .fetch_one(pool)
        .await
        .unwrap()
}

// ---- 입장권 ----

#[tokio::test]
async fn ticket_needs_chat_on_login_permission_and_no_ban() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "staff", "admin", true).await;
        add_room(&pool, "closed", "member", false).await;
        let (mut m, id) = member(&c, &pool).await;
        let r = m.post("/chat/lobby/ticket", &[]).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "꺼짐");
        enable(&pool).await;

        let mut guest = c.fresh();
        guest.get("/login").await;
        for (who, slug, status, code) in [
            (&mut guest, "lobby", 401, "auth_failed"),
            (&mut m, "staff", 403, "forbidden"),
        ] {
            let r = who.post(&format!("/chat/{slug}/ticket"), &[]).await;
            assert_eq!(r.status.as_u16(), status, "{}", r.body);
            assert_eq!(json(&r.body)["code"], code);
        }
        for slug in ["closed", "none"] {
            let r = m.post(&format!("/chat/{slug}/ticket"), &[]).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND);
        }
        assert_eq!(
            m.post_no_csrf("/chat/lobby/ticket").await.status,
            StatusCode::FORBIDDEN
        );
        let t = ticket(&mut m, "lobby").await;
        assert_eq!(t.len(), 43, "32바이트 base64url");

        // 지난 금지는 막지 않고, 무기한 금지는 막는다
        exec(
            &pool,
            "INSERT INTO chat_bans (user_id, created_by, expires_at) VALUES (?, 1, '2020-01-01 00:00:00')",
            id,
        )
        .await;
        ticket(&mut m, "lobby").await;
        exec(&pool, "INSERT INTO chat_bans (user_id, created_by) VALUES (?, 1)", id).await;
        let r = m.post("/chat/lobby/ticket", &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(json(&r.body)["code"], "banned");
    })
    .await;
}

#[tokio::test]
async fn bad_first_frames_are_closed_with_4401() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let addr = c.serve().await;

        let used = ticket(&mut m, "lobby").await;
        let mut ok = Sock::open(addr, WS).await;
        ok.send(auth(&used, None, None)).await;
        ok.expect("ready").await;
        for first in [
            auth(&used, None, None),
            auth("nope", None, None),
            j!({"type":"send","client_msg_id":"x","content":"y"}),
            j!("hello"),
        ] {
            let mut s = Sock::open(addr, WS).await;
            s.send(first).await;
            s.expect_closed("auth_failed", 4401).await;
        }

        // 발급 뒤 금지·등급 변경·탈퇴는 연결할 때 다시 걸러진다
        let t = ticket(&mut m, "lobby").await;
        exec(
            &pool,
            "INSERT INTO chat_bans (user_id, created_by) VALUES (?, 1)",
            id,
        )
        .await;
        let mut s = Sock::open(addr, WS).await;
        s.send(auth(&t, None, None)).await;
        s.expect_closed("banned", 4403).await;
        exec(&pool, "DELETE FROM chat_bans WHERE user_id = ?", id).await;
        for sql in [
            "UPDATE users SET role = 'admin' WHERE id = ?",
            "UPDATE users SET status = 'withdrawn' WHERE id = ?",
        ] {
            let t = ticket(&mut m, "lobby").await;
            exec(&pool, sql, id).await;
            let mut s = Sock::open(addr, WS).await;
            s.send(auth(&t, None, None)).await;
            s.expect_closed("auth_failed", 4401).await;
        }
    })
    .await;
}

/// 운영자 등급으로 사이트에 로그인한 사람(관리자 화면 로그인과는 세션 키가 다르다)
pub(super) async fn admin_member(c: &Client, pool: &DbPool) -> (Client, i64) {
    let id = add_user(pool, "chief@test.dev", "active").await;
    exec(pool, "UPDATE users SET role = 'admin' WHERE id = ?", id).await;
    (login(c, "chief@test.dev").await, id)
}

// ---- 메시지 ----

#[tokio::test]
async fn messages_reach_everyone_in_saved_order() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "other", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        add_user(&pool, "b@test.dev", "active").await;
        let mut b = login(&c, "b@test.dev").await;
        let addr = c.serve().await;

        let (mut s1, ready) = enter_from(addr, &mut m, "lobby", None, None).await;
        assert_eq!(
            ready["me"],
            j!({"user_id":id,"nickname":"tester","role":"member"})
        );
        assert_eq!(ready["room"], j!({"slug":"lobby","name":"lobby 방"}));
        assert_eq!(ready["presence"], j!([{"user_id":id,"nickname":"tester"}]));
        assert_eq!(ready["reset"], false);
        let mut s2 = enter(addr, &mut b, "lobby").await;
        let mut far = enter(addr, &mut b, "other").await;
        let v = s1.expect("presence").await;
        assert_eq!(v["count"], 2, "{v}");

        // 본문은 HTML 로 바뀌지 않고 평문 그대로 오간다
        let shown = s1.say_ok(" <img src=x onerror=alert(1)>\n둘째 줄 ").await;
        assert_eq!(shown["content"], "<img src=x onerror=alert(1)>\n둘째 줄");
        assert_eq!(shown["user_id"], id);
        assert_eq!(s2.expect("message").await["message"], shown);

        // 두 사람이 동시에 보내도 모두가 저장 순서대로 받는다
        for i in 0..6 {
            s1.say(&format!("가{i}")).await;
            s2.say(&format!("나{i}")).await;
        }
        let mut seen = [Vec::new(), Vec::new()];
        for (s, ids) in [(&mut s1, 0), (&mut s2, 1)] {
            while seen[ids].len() < 12 {
                let v = s.next().await;
                if v["type"] == "message" {
                    seen[ids].push(v["message"]["id"].as_i64().unwrap());
                }
                assert_ne!(v["type"], "error", "{v}");
            }
        }
        let saved: Vec<i64> = dialect::query_scalar(
            "SELECT id FROM chat_messages WHERE room_id = ? AND id > ? ORDER BY id",
        )
        .bind(lobby)
        .bind(shown["id"].as_i64().unwrap())
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(seen[0], saved);
        assert_eq!(seen[1], saved);

        let mine = far.say_ok("다른 방").await;
        assert_eq!(
            mine["id"].as_i64().unwrap(),
            saved[11] + 1,
            "다른 방에는 오지 않는다"
        );
    })
    .await;
}

#[tokio::test]
async fn resending_the_same_id_only_acks() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "other", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let addr = c.serve().await;
        let mut s = enter(addr, &mut m, "lobby").await;

        let id = s.say("한 번만").await;
        let first = s.expect("message").await["message"].clone();
        s.expect("ack").await;
        // 전송 제한(10초 8개)보다 많이 다시 보내도 거절되지 않고 저장도 늘지 않는다
        let again = j!({"type":"send","client_msg_id":id.to_uppercase(),"content":"한 번만"});
        for _ in 0..12 {
            s.send(again.clone()).await;
            let ack = s.expect("ack").await;
            assert_eq!(ack["message"], first);
            assert_eq!(ack["client_msg_id"], id.to_uppercase(), "보낸 값 그대로");
        }
        assert_eq!(count_messages(&pool).await, 1);

        let mut other = enter(addr, &mut m, "other").await;
        other.send(again).await;
        other.expect_error("duplicate").await;
    })
    .await;
}

#[tokio::test]
async fn rejected_messages_answer_only_the_sender() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        dialect::query("INSERT INTO blocked_words (word) VALUES ('나쁜말')")
            .execute(&pool)
            .await
            .unwrap();
        let (mut m, _) = member(&c, &pool).await;
        add_user(&pool, "b@test.dev", "active").await;
        let mut b = login(&c, "b@test.dev").await;
        let addr = c.serve().await;
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut other = enter(addr, &mut b, "lobby").await;

        s.say_ok("안녕").await;
        let long = "가".repeat(501);
        for (text, code) in [
            ("안녕", "duplicate"),
            ("  ", "empty"),
            (long.as_str(), "too_long"),
            ("http://a.kr http://b.kr http://c.kr", "too_many_links"),
            ("나쁜말 금지", "blocked_word"),
        ] {
            let id = s.say(text).await;
            let v = s.expect_error(code).await;
            assert_eq!(v["client_msg_id"], id.as_str());
        }
        // 여기까지 6개. 8개를 넘으면 제한된다
        s.say_ok("일곱").await;
        s.say_ok("여덟").await;
        s.say("아홉").await;
        s.expect_error("rate_limited").await;
        assert_eq!(count_messages(&pool).await, 3);
        for text in ["안녕", "일곱", "여덟"] {
            assert_eq!(other.expect("message").await["message"]["content"], text);
        }
    })
    .await;
}

#[tokio::test]
async fn save_failure_is_not_broadcast() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        add_user(&pool, "b@test.dev", "active").await;
        let mut b = login(&c, "b@test.dev").await;
        let addr = c.serve().await;
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut other = enter(addr, &mut b, "lobby").await;
        for sql in [
            "ALTER TABLE chat_messages RENAME TO chat_messages_away",
            "ALTER TABLE chat_messages_away RENAME TO chat_messages",
        ] {
            dialect::query(sql).execute(&pool).await.unwrap();
            if sql.ends_with("away") {
                s.say("저장 안 됨").await;
                s.expect_error("server_error").await;
            }
        }
        s.say_ok("저장 됨").await;
        assert_eq!(
            other.expect("message").await["message"]["content"],
            "저장 됨"
        );
    })
    .await;
}

#[tokio::test]
async fn malformed_frames_get_an_error_then_close() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let addr = c.serve().await;
        let big = j!({"type":"send","client_msg_id":"x","content":"a".repeat(8_192)});
        for (frame, error, code) in [
            (big, "too_long", 1009),
            (j!({"type":"typing"}), "server_error", 4400),
            (
                j!({"type":"send","client_msg_id":"x","content":"y"}),
                "server_error",
                4400,
            ),
        ] {
            let mut s = enter(addr, &mut m, "lobby").await;
            s.send(frame).await;
            s.expect_closed(error, code).await;
        }
    })
    .await;
}

// ---- 이어받기·삭제 ----

#[tokio::test]
async fn reconnect_gets_missed_messages_or_a_reset() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let other = add_room(&pool, "other", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let addr = c.serve().await;
        let mut ids = Vec::new();
        for i in 0..5 {
            ids.push(add_message(&pool, lobby, id, &format!("{i}"), false).await);
        }
        add_message(&pool, other, id, "다른 방", false).await;
        let list = |v: &Value| -> Vec<i64> {
            let all = v["messages"].as_array().unwrap();
            all.iter().map(|m| m["id"].as_i64().unwrap()).collect()
        };

        let (_s, r) = enter_from(addr, &mut m, "lobby", Some(ids[0]), Some(ids[2])).await;
        assert_eq!(list(&r), ids[3..]);
        assert_eq!((&r["deleted_ids"], &r["reset"]), (&j!([]), &j!(false)));

        // 끊긴 사이 지워진 것: 화면에 있던 범위만 알린다
        for gone in [ids[0], ids[1], ids[4]] {
            exec(
                &pool,
                "UPDATE chat_messages SET content = '', deleted_at = created_at WHERE id = ?",
                gone,
            )
            .await;
        }
        let (_s, r) = enter_from(addr, &mut m, "lobby", Some(ids[1]), Some(ids[2])).await;
        assert_eq!(r["deleted_ids"], j!([ids[1]]));
        assert_eq!(r["messages"][1]["deleted"], true);

        // 정확히 200건은 모두 주고, 하나 더 쌓이면 최근 50건으로 새로 시작한다
        for i in 0..198 {
            ids.push(add_message(&pool, lobby, id, &format!("n{i}"), false).await);
        }
        let (_s, r) = enter_from(addr, &mut m, "lobby", Some(ids[0]), Some(ids[2])).await;
        assert_eq!((list(&r).len(), &r["reset"]), (200, &j!(false)));
        ids.push(add_message(&pool, lobby, id, "넘침", false).await);
        let (_s, r) = enter_from(addr, &mut m, "lobby", Some(ids[0]), Some(ids[2])).await;
        assert_eq!(r["reset"], true);
        assert_eq!(list(&r), ids[ids.len() - 50..]);
        assert_eq!(r["deleted_ids"], j!([]), "새로 그리므로 비운다");
    })
    .await;
}

#[tokio::test]
async fn author_and_admin_delete_messages() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let staff = add_room(&pool, "staff", "admin", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let (mut root, root_id) = admin_member(&c, &pool).await;
        let addr = c.serve().await;
        let mine = add_message(&pool, lobby, id, "내 글", false).await;
        let mine2 = add_message(&pool, lobby, id, "내 글2", false).await;
        let theirs = add_message(&pool, lobby, root_id, "운영자 글", false).await;
        let hidden = add_message(&pool, staff, id, "다른 방 글", false).await;
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut a = enter(addr, &mut root, "lobby").await;

        for no in [theirs, hidden, 999_999] {
            s.send(j!({"type":"delete","message_id":no})).await;
            s.expect_error("forbidden").await;
        }
        s.send(j!({"type":"delete","message_id":mine})).await;
        for sock in [&mut s, &mut a] {
            assert_eq!(sock.expect("deleted").await["message_id"], mine);
        }
        a.send(j!({"type":"delete","message_id":mine2})).await;
        assert_eq!(s.expect("deleted").await["message_id"], mine2);
        // 이미 지운 메시지를 또 지워도 방에 다시 알리지 않는다(다음에 오는 것은 새 메시지)
        s.send(j!({"type":"delete","message_id":mine})).await;
        s.say("다음 글").await;
        assert_eq!(a.expect("deleted").await["message_id"], mine2);
        assert_eq!(a.next().await["type"], "message");
        let left: Vec<String> =
            dialect::query_scalar("SELECT content FROM chat_messages WHERE deleted_at IS NOT NULL")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(left, ["", ""], "본문을 비운다");
    })
    .await;
}

// ---- 강제 종료 ----

#[tokio::test]
async fn turning_off_closes_everyone_and_counts_are_live() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let quiet = add_room(&pool, "quiet", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let mut root = admin(&c, &pool).await;
        let (mut chief, _) = admin_member(&c, &pool).await;
        let addr = c.serve().await;
        let page = root.get("/admin/chat").await;
        assert!(
            !page.body.contains("data-confirm"),
            "아무도 없으면 묻지 않는다"
        );

        let mut tab1 = enter(addr, &mut m, "lobby").await;
        let mut tab2 = enter(addr, &mut m, "lobby").await;
        let mut boss = enter(addr, &mut chief, "quiet").await;
        let page = root.get("/admin/chat").await;
        assert!(
            page.body
                .contains(r#"data-confirm="접속 중인 2명의 연결이 종료됩니다""#),
            "{}",
            page.body
        );
        let mut waiting = Sock::open(addr, WS).await;
        let list = m.get("/chat").await;
        assert_eq!(list.body.matches("접속 1명").count(), 2, "{}", list.body);
        // 목록을 그린 뒤 바뀐 인원은 화면이 따로 물어본다
        assert!(list.body.contains(r#"data-online-url="/chat/ws/online""#));
        assert!(page
            .body
            .contains(r#"data-online-url="/admin/chat/online""#));

        // 비활성으로 바꾼 방만 끊긴다
        let path = format!("/admin/chat/{quiet}");
        let form = [
            ("slug", "quiet"),
            ("name", "조용"),
            ("description", ""),
            ("perm", "member"),
            ("sort_order", "0"),
            ("is_active", "0"),
        ];
        root.post(&path, &form).await;
        boss.expect_closed("room_closed", 4404).await;

        let unused = ticket(&mut m, "lobby").await;
        root.post("/admin/chat/toggle", &[("enabled", "0")]).await;
        for s in [&mut tab1, &mut tab2] {
            s.expect_closed("room_closed", 4404).await;
        }
        // 꺼지기 전에 받은 입장권은 다시 켜도 못 쓴다
        root.post("/admin/chat/toggle", &[("enabled", "1")]).await;
        waiting.send(auth(&unused, None, None)).await;
        waiting.expect_closed("auth_failed", 4401).await;

        // 권한을 올린 방에서는 회원이 나가고 다시 들어오지 못한다
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut form = form;
        (form[0].1, form[3].1, form[5].1) = ("lobby", "admin", "1");
        root.post(&format!("/admin/chat/{lobby}"), &form).await;
        s.expect_closed("server_error", 4408).await;
        let r = m.post("/chat/lobby/ticket", &[]).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
    })
    .await;
}

/// 방을 나가며 연 화면은 이전 연결이 닫히기 전에 그려진다. 그 뒤에 다시 물으면 줄어 있어야 한다.
#[tokio::test]
async fn online_counts_drop_after_leaving_the_room() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let staff = add_room(&pool, "staff", "admin", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let mut root = admin(&c, &pool).await;
        let (mut chief, _) = admin_member(&c, &pool).await;
        let addr = c.serve().await;
        let sock = enter(addr, &mut m, "lobby").await;
        let _boss = enter(addr, &mut chief, "staff").await;

        let (l, s) = (lobby.to_string(), staff.to_string());
        let seen = json(&m.get("/chat/ws/online").await.body);
        // 들어갈 수 없는 방은 있는지도 알리지 않는다
        assert_eq!(seen, j!({ "rooms": { l.clone(): 1 } }));
        let all = json(&root.get("/admin/chat/online").await.body);
        assert_eq!(all["total"], 2);
        assert_eq!(all["rooms"], j!({ l.clone(): 1, s.clone(): 1 }));

        drop(sock);
        let mut left = Value::Null;
        for _ in 0..50 {
            left = json(&m.get("/chat/ws/online").await.body);
            if left["rooms"][&l] == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(left, j!({ "rooms": { l.clone(): 0 } }));
        let all = json(&root.get("/admin/chat/online").await.body);
        assert_eq!(all["total"], 1);
        assert_eq!(all["rooms"], j!({ l: 0, s: 1 }));

        let mut guest = c.fresh();
        let r = guest.get("/chat/ws/online").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        root.post("/admin/chat/toggle", &[("enabled", "0")]).await;
        let r = m.get("/chat/ws/online").await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    })
    .await;
}

#[tokio::test]
async fn losing_access_stops_sending() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        add_room(&pool, "other", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let addr = c.serve().await;
        let mut s = enter(addr, &mut m, "lobby").await;
        let mut far = enter(addr, &mut m, "other").await;
        exec(
            &pool,
            "INSERT INTO chat_bans (user_id, created_by) VALUES (?, 1)",
            id,
        )
        .await;
        s.say("안 됩니다").await;
        s.expect_closed("banned", 4403).await;
        far.expect_closed("banned", 4403).await;
        assert_eq!(count_messages(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn logout_and_password_change_close_open_sockets() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let addr = c.serve().await;
        let mut s = enter(addr, &mut m, "lobby").await;
        exec(
            &pool,
            "UPDATE users SET password_hash = 'changed' WHERE id = ?",
            id,
        )
        .await;
        s.say("안 됩니다").await;
        s.expect_closed("auth_failed", 4401).await;
        assert_eq!(count_messages(&pool).await, 0);

        let (mut other, _) = admin_member(&c, &pool).await;
        let mut s = enter(addr, &mut other, "lobby").await;
        other.post("/logout", &[]).await;
        s.expect_closed("auth_failed", 4401).await;
    })
    .await;
}

#[tokio::test]
async fn sockets_are_refused_before_reading_when_chat_is_off() {
    with_app_exclusive(|c, _pool| async move {
        let _reset = Reset;
        let addr = c.serve().await;
        let mut s = Sock::open(addr, WS).await;
        s.expect_closed("room_closed", 4404).await;
    })
    .await;
}

// ---- 프로토콜 크기 한도 ----

/// `/chat/ws` 의 프로토콜 한도(64KB)
const PROTOCOL_LIMIT: usize = 64 * 1024;

/// 본문이 `len` 바이트라고 알리는 텍스트 프레임의 머리만 보낸다 (마스크 키 0, 본문은 보내지 않음).
async fn announce(s: &mut Sock, len: usize) {
    let mut head = vec![0x81, 0xFF];
    head.extend((len as u64).to_be_bytes());
    head.extend([0; 4]);
    s.0.get_mut().write_all(&head).await.unwrap();
}

#[tokio::test]
async fn oversized_frame_is_cut_before_its_body_is_read() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let addr = c.serve().await;
        let mut s = Sock::open(addr, WS).await;
        announce(&mut s, PROTOCOL_LIMIT + 1).await;
        // 본문을 기다린다면 인증 제한 시간(5초)이 지나야 끊긴다
        let cut = tokio::time::timeout(Duration::from_secs(2), s.next()).await;
        let cut = cut.expect("본문을 기다리느라 끊지 않는다");
        assert!(
            cut["type"] == "error" || cut.get("closed").is_some(),
            "{cut}"
        );
    })
    .await;
}

#[tokio::test]
async fn frames_up_to_the_protocol_limit_still_get_the_too_long_notice() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let addr = c.serve().await;

        let mut s = enter(addr, &mut m, "lobby").await;
        let text = "a".repeat(PROTOCOL_LIMIT);
        s.0.send(Message::Text(text)).await.unwrap();
        s.expect_closed("too_long", 1009).await;

        // 한도를 넘으면 안내 없이 끊긴다. 서버가 먼저 끊으면 전송이 실패할 수 있다
        let mut s = enter(addr, &mut m, "lobby").await;
        let text = "a".repeat(PROTOCOL_LIMIT + 1);
        let _ = s.0.send(Message::Text(text)).await;
        let end = loop {
            let v = s.next().await;
            if v["type"] != "presence" {
                break v;
            }
        };
        assert!(
            end.get("closed").is_some() && end["closed"] != 1009,
            "{end}"
        );
        assert_eq!(count_messages(&pool).await, 0);
    })
    .await;
}

// ---- 작은 한도의 테스트용 허브 ----

static SMALL: Mutex<Option<Arc<ChatHub>>> = Mutex::new(None);
const SMALL_WS: &str = "/t/ws";

fn small() -> Arc<ChatHub> {
    SMALL.lock().unwrap().clone().unwrap()
}

fn small_routes(app: App) -> App {
    let hub = ChatHub::new(Limits {
        per_user: 2,
        queue: 20,
        ping: Duration::from_millis(200),
        pong: Duration::from_millis(700),
        auth: Duration::from_millis(300),
        lifetime: Duration::from_millis(2_500),
        ..Limits::default()
    });
    *SMALL.lock().unwrap() = Some(Arc::clone(&hub));
    let for_ticket = Arc::clone(&hub);
    app.post("/t/:slug/ticket", move |ctx| {
        controller::ticket(ctx, Arc::clone(&for_ticket))
    })
    .ws(SMALL_WS, move |ws, state| {
        controller::socket(ws, state, Arc::clone(&hub))
    })
}

async fn small_enter(addr: SocketAddr, c: &mut Client) -> Sock {
    let r = c.post("/t/lobby/ticket", &[]).await;
    let t = json(&r.body)["ticket"].as_str().unwrap().to_string();
    let mut s = Sock::open(addr, SMALL_WS).await;
    s.send(auth(&t, None, None)).await;
    s
}

#[tokio::test]
async fn time_and_count_limits_close_the_connection() {
    with_app_exclusive_extra(small_routes, |c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, id) = member(&c, &pool).await;
        let addr = c.serve().await;

        let mut silent = Sock::open(addr, SMALL_WS).await;
        silent.expect_closed("auth_failed", 4401).await;

        // 읽는 쪽은 라이브러리가 pong 을 돌려줘 수명까지 살고, 읽지 않는 쪽은 먼저 끊긴다
        let mut live = small_enter(addr, &mut m).await;
        live.expect("ready").await;
        let mut dead = small_enter(addr, &mut m).await;
        dead.expect("ready").await;
        let mut third = small_enter(addr, &mut m).await;
        third.expect_closed("rate_limited", 4429).await;

        let started = tokio::time::Instant::now();
        let alive = tokio::spawn(async move {
            live.expect_closed("server_error", 4408).await;
            started.elapsed()
        });
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        assert_eq!(small().online_total(), 1, "읽는 탭은 살아 있다");
        dead.expect_closed("server_error", 4408).await;
        let lived = alive.await.unwrap();
        assert!(
            lived > Duration::from_millis(1_800),
            "ping 으로 유지: {lived:?}"
        );

        // 듣기만 해도 자격을 잃으면 ping 간격 안에 끊긴다
        let mut quiet = small_enter(addr, &mut m).await;
        quiet.expect("ready").await;
        exec(
            &pool,
            "UPDATE users SET status = 'withdrawn' WHERE id = ?",
            id,
        )
        .await;
        quiet.expect_closed("auth_failed", 4401).await;
    })
    .await;
}

#[tokio::test]
async fn slow_client_is_dropped_without_blocking_the_room() {
    with_app_exclusive_extra(small_routes, |c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let lobby = add_room(&pool, "lobby", "member", true).await;
        let (mut m, slow_id) = member(&c, &pool).await;
        add_user(&pool, "b@test.dev", "active").await;
        let mut b = login(&c, "b@test.dev").await;
        let addr = c.serve().await;
        let mut slow = small_enter(addr, &mut m).await;
        slow.expect("ready").await;
        let mut fast = small_enter(addr, &mut b).await;
        fast.expect("ready").await;

        // slow 는 이제 읽지 않는다. 소켓 버퍼와 대기열(20)을 넘기도록 큰 프레임을 계속 보낸다
        let hub = small();
        let big = j!({"type":"message","pad":"x".repeat(200_000)}).to_string();
        let mut worst = Duration::ZERO;
        let mut sent = 0;
        while hub.presence(lobby).iter().any(|p| p.user_id == slow_id) {
            let at = tokio::time::Instant::now();
            hub.broadcast(lobby, big.clone());
            fast.expect("message").await;
            worst = worst.max(at.elapsed());
            sent += 1;
            assert!(sent < 500, "느린 연결이 끊기지 않는다");
        }
        assert!(sent > 20, "대기열이 찰 때까지는 유지: {sent}");
        assert!(
            worst < Duration::from_secs(1),
            "빠른 연결이 막혔다: {worst:?}"
        );
        hub.kick_all(Close::CLOSED);
        fast.expect_closed("room_closed", 4404).await;
    })
    .await;
}

// ---- 전역 필터 ----

/// 업그레이드 요청의 응답 상태
async fn upgrade_status(addr: SocketAddr) -> u16 {
    match tokio_tungstenite::connect_async(format!("ws://{addr}{WS}")).await {
        Ok((_, r)) => r.status().as_u16(),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => r.status().as_u16(),
        Err(e) => panic!("{e}"),
    }
}

#[tokio::test]
async fn upgrade_passes_through_ip_block_and_rate_limit() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let addr = c.serve().await;
        assert_eq!(upgrade_status(addr).await, 101);
        let visits: i64 =
            dialect::query_scalar("SELECT COUNT(*) FROM page_visits WHERE path LIKE '/chat/ws%'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(visits, 0, "방문 통계에 넣지 않는다");

        let max = crate::framework::config::AppConfig::get().rate_limit_max;
        let mut limited = false;
        for _ in 0..=max {
            if upgrade_status(addr).await == 429 {
                limited = true;
                break;
            }
        }
        assert!(limited, "연결 시도도 IP 별 속도 제한을 받는다({max})");
        assert!(site::chat_enabled());
    })
    .await;
}

#[tokio::test]
async fn blocked_ip_cannot_upgrade() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let addr = c.serve().await;
        dialect::query("INSERT INTO blocked_ips (ip, reason) VALUES ('127.0.0.1', 'test')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(upgrade_status(addr).await, 403);
    })
    .await;
}
