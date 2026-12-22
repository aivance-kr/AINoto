//! 실시간 채팅 1단계 테스트 (이슈 #39): 켜기/끄기, 권한, 운영자 방 관리, 읽기 전용 화면.
//! DB 필요: login_tests.rs 와 같은 환경. 켜기/끄기는 전역 스냅샷이므로 `with_app_exclusive` 로 돌리고 끝에 지운다.

use crate::app::login_tests::{add_user, with_app_exclusive, Client};
use crate::app::services::site;
use crate::app::site_tests::{admin, Reset};
use crate::framework::db::DbPool;
use crate::framework::dialect;
use axum::http::StatusCode;

const BASE: &str = "/admin/chat";

pub(super) async fn enable(pool: &DbPool) {
    site::set_setting(pool, "chat_enabled", Some("1"))
        .await
        .unwrap();
    site::refresh(pool).await.unwrap();
}

pub(super) async fn add_room(pool: &DbPool, slug: &str, perm: &str, active: bool) -> i64 {
    dialect::query(
        "INSERT INTO chat_rooms (slug, name, description, perm, is_active) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(slug)
    .bind(format!("{slug} 방"))
    .bind(format!("{slug} 설명"))
    .bind(perm)
    .bind(active)
    .execute(pool)
    .await
    .unwrap();
    dialect::query_scalar("SELECT id FROM chat_rooms WHERE slug = ?")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

pub(super) async fn add_message(
    pool: &DbPool,
    room: i64,
    user: i64,
    content: &str,
    deleted: bool,
) -> i64 {
    let key = uuid::Uuid::new_v4().to_string();
    dialect::query("INSERT INTO chat_messages (room_id, user_id, content, client_msg_id, deleted_at) VALUES (?, ?, ?, ?, ?)")
        .bind(room)
        .bind(user)
        .bind(content)
        .bind(key.clone())
        .bind(deleted.then(chrono::Utc::now))
        .execute(pool)
        .await
        .unwrap();
    dialect::query_scalar("SELECT id FROM chat_messages WHERE client_msg_id = ?")
        .bind(key)
        .fetch_one(pool)
        .await
        .unwrap()
}

pub(super) async fn login(c: &Client, email: &str) -> Client {
    let mut m = c.fresh();
    let r = m
        .post("/login", &[("email", email), ("password", "password123")])
        .await;
    assert!(r.status.is_redirection(), "{}", r.body);
    m
}

pub(super) async fn member(c: &Client, pool: &DbPool) -> (Client, i64) {
    let id = add_user(pool, "m@test.dev", "active").await;
    (login(c, "m@test.dev").await, id)
}

async fn room_count(pool: &DbPool) -> i64 {
    dialect::query_scalar("SELECT COUNT(*) FROM chat_rooms")
        .fetch_one(pool)
        .await
        .unwrap()
}

pub(super) fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("JSON 아님({e}): {body}"))
}

fn room<'a>(slug: &'a str, name: &'a str, perm: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("slug", slug),
        ("name", name),
        ("description", "소개"),
        ("perm", perm),
        ("sort_order", "0"),
        ("is_active", "1"),
    ]
}

// ---- 켜기/끄기 ----

#[tokio::test]
async fn chat_is_off_by_default_and_returns_404() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        add_room(&pool, "lobby", "member", true).await;
        let (mut m, _) = member(&c, &pool).await;
        let mut a = admin(&c, &pool).await;
        for path in ["/chat", "/chat/lobby", "/chat/lobby/messages?before_id=9"] {
            for (who, cl) in [
                ("비회원", &mut c.fresh()),
                ("회원", &mut m),
                ("운영자", &mut a),
            ] {
                assert_eq!(
                    cl.get(path).await.status,
                    StatusCode::NOT_FOUND,
                    "{who} {path}"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn off_state_does_not_count_toward_ip_block() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        let mut g = c.fresh().with_ip("203.0.113.50");
        for i in 0..15 {
            g.get(&format!("/chat/room-{i}")).await;
        }
        assert_eq!(g.get("/login").await.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn toggle_hides_menu_and_restores_rooms_and_history() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        for (label, url) in [
            ("채팅메뉴", "/chat"),
            ("로비메뉴", "/chat/lobby"),
            ("비슷한메뉴", "/chatter"),
        ] {
            dialect::query("INSERT INTO menus (label, url, enabled) VALUES (?, ?, ?)")
                .bind(label)
                .bind(url)
                .bind(true)
                .execute(&pool)
                .await
                .unwrap();
        }
        let rid = add_room(&pool, "lobby", "member", true).await;
        let (mut m, uid) = member(&c, &pool).await;
        add_message(&pool, rid, uid, "남아 있는 대화", false).await;
        let mut a = admin(&c, &pool).await;

        a.post("/admin/chat/toggle", &[("enabled", "1")]).await;
        let r = m.get("/chat/lobby").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("남아 있는 대화"));
        assert!(r.body.contains("채팅메뉴") && r.body.contains("로비메뉴"));

        a.post("/admin/chat/toggle", &[("enabled", "0")]).await;
        assert_eq!(m.get("/chat/lobby").await.status, StatusCode::NOT_FOUND);
        let page = c.fresh().get("/login").await.body;
        assert!(!page.contains("채팅메뉴") && !page.contains("로비메뉴"));
        assert!(
            page.contains("비슷한메뉴"),
            "/chat 으로 시작하는 다른 경로는 남는다"
        );

        a.post("/admin/chat/toggle", &[("enabled", "1")]).await;
        let r = m.get("/chat/lobby").await;
        assert!(
            r.body.contains("남아 있는 대화"),
            "다시 켜면 기록이 그대로다"
        );
        assert!(r.body.contains("채팅메뉴"));
    })
    .await;
}

#[tokio::test]
async fn toggle_requires_admin_csrf_and_is_logged() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        let (mut m, _) = member(&c, &pool).await;
        let on = [("enabled", "1")];
        assert_eq!(
            m.post("/admin/chat/toggle", &on).await.location(),
            Some("/admin/login")
        );
        let mut a = admin(&c, &pool).await;
        let r = a.post_no_csrf("/admin/chat/toggle").await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        a.post("/admin/chat/toggle", &[("enabled", "x")]).await;
        assert!(
            !site::chat_enabled(),
            "잘못된 값·권한 없음·CSRF 없음은 켜지 않는다"
        );

        assert!(a.get(BASE).await.body.contains("꺼짐"));
        a.post("/admin/chat/toggle", &on).await;
        assert!(site::chat_enabled());
        let body = a.get(BASE).await.body;
        assert!(
            body.contains("켜짐") && body.contains("현재 접속 0명"),
            "{body}"
        );
        let logged: i64 = dialect::query_scalar(
            "SELECT COUNT(*) FROM admin_logs WHERE path = '/admin/chat/toggle'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(logged >= 1, "활동 로그에 남아야 한다");
    })
    .await;
}

// ---- 운영자 방 관리 ----

#[tokio::test]
async fn admin_manages_rooms_while_chat_is_off() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        site::refresh(&pool).await.unwrap();
        assert_eq!(c.fresh().get(BASE).await.location(), Some("/admin/login"));
        let mut a = admin(&c, &pool).await;
        assert!(a.get(BASE).await.body.contains("등록된 채팅방이 없습니다"));
        let r = a.post(BASE, &room("lobby", "로비", "member")).await;
        assert_eq!(r.location(), Some(BASE));
        assert!(a.get(BASE).await.body.contains("로비"));
        let id: i64 = dialect::query_scalar("SELECT id FROM chat_rooms")
            .fetch_one(&pool)
            .await
            .unwrap();

        let edit = a.get(&format!("{BASE}/{id}/edit")).await;
        assert_eq!(edit.status, StatusCode::OK);
        assert!(edit.body.contains(r#"value="lobby""#));
        let mut vals = room("lobby", "새 로비", "admin");
        vals.pop();
        vals.push(("is_active", "0"));
        a.post(&format!("{BASE}/{id}"), &vals).await;
        let (name, perm, active): (String, String, bool) =
            dialect::query_as("SELECT name, perm, is_active FROM chat_rooms WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            (name.as_str(), perm.as_str(), active),
            ("새 로비", "admin", false)
        );
        assert_eq!(
            a.get(&format!("{BASE}/999/edit")).await.status,
            StatusCode::NOT_FOUND
        );
    })
    .await;
}

#[tokio::test]
async fn invalid_rooms_are_rejected() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        let mut a = admin(&c, &pool).await;
        a.post(BASE, &room("lobby", "로비", "member")).await;
        assert_eq!(room_count(&pool).await, 1);
        for slug in ["lobby", "ws", "", "한글", "A B", "a"] {
            a.post(BASE, &room(slug, "이름", "member")).await;
        }
        for perm in ["all", "guest", ""] {
            a.post(BASE, &room("other", "이름", perm)).await;
        }
        a.post(BASE, &room("other", "", "member")).await;
        a.post(BASE, &room("other", &"가".repeat(81), "member"))
            .await;
        for (key, bad) in [("sort_order", "많이"), ("is_active", "2")] {
            let mut vals = room("other", "이름", "member");
            vals.retain(|(k, _)| *k != key);
            vals.push((key, bad));
            a.post(BASE, &vals).await;
        }
        assert_eq!(room_count(&pool).await, 1, "잘못된 값은 저장하지 않는다");

        // 수정에서도 예약어와 다른 방의 슬러그는 거부하고, 자기 슬러그는 그대로 쓸 수 있다
        let other = add_room(&pool, "other", "member", true).await;
        for slug in ["lobby", "ws"] {
            a.post(&format!("{BASE}/{other}"), &room(slug, "바뀜", "member"))
                .await;
        }
        let name =
            || dialect::query_scalar::<String>("SELECT name FROM chat_rooms WHERE slug = 'other'");
        assert_eq!(name().fetch_one(&pool).await.unwrap(), "other 방");
        a.post(&format!("{BASE}/{other}"), &room("other", "바뀜", "member"))
            .await;
        assert_eq!(name().fetch_one(&pool).await.unwrap(), "바뀜");
    })
    .await;
}

// ---- 사용자 화면·권한 ----

#[tokio::test]
async fn guest_is_sent_to_login_and_history_is_401() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        assert_eq!(c.get("/chat").await.location(), Some("/login?next=%2Fchat"));
        assert_eq!(
            c.get("/chat/lobby").await.location(),
            Some("/login?next=%2Fchat%2Flobby")
        );
        let r = c.get("/chat/lobby/messages?before_id=9").await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        assert!(json(&r.body)["error"].is_string());
    })
    .await;
}

#[tokio::test]
async fn member_cannot_see_or_read_admin_room() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "lobby", "member", true).await;
        let staff = add_room(&pool, "staff", "admin", true).await;
        let (mut m, uid) = member(&c, &pool).await;
        add_message(&pool, staff, uid, "운영자만 보는 말", false).await;

        let list = m.get("/chat").await;
        assert_eq!(list.status, StatusCode::OK);
        assert!(list.body.contains("lobby 방") && list.body.contains("lobby 설명"));
        assert!(
            !list.body.contains("staff 방"),
            "권한 없는 방은 목록에서 숨긴다"
        );
        let r = m.get("/chat/staff").await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert!(!r.body.contains("운영자만 보는 말"));
        let r = m.get("/chat/staff/messages?before_id=999").await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert!(!r.body.contains("운영자만 보는 말"));

        admin(&c, &pool).await;
        let mut root = login(&c, "root@test.dev").await;
        assert!(root.get("/chat").await.body.contains("staff 방"));
        assert!(root
            .get("/chat/staff")
            .await
            .body
            .contains("운영자만 보는 말"));
        let r = root.get("/chat/staff/messages?before_id=999").await;
        assert_eq!(r.status, StatusCode::OK);
    })
    .await;
}

#[tokio::test]
async fn inactive_and_unknown_rooms_are_404() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        add_room(&pool, "closed", "member", false).await;
        admin(&c, &pool).await;
        let mut root = login(&c, "root@test.dev").await;
        assert!(!root.get("/chat").await.body.contains("closed 방"));
        for slug in ["closed", "nope"] {
            for path in [
                format!("/chat/{slug}"),
                format!("/chat/{slug}/messages?before_id=9"),
            ] {
                assert_eq!(
                    root.get(&path).await.status,
                    StatusCode::NOT_FOUND,
                    "{path}"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn empty_list_offers_create_link_to_admin_only() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let (mut m, _) = member(&c, &pool).await;
        let body = m.get("/chat").await.body;
        assert!(body.contains("열린 채팅방이 없습니다"), "{body}");
        assert!(!body.contains(r#"href="/admin/chat""#));
        admin(&c, &pool).await;
        let mut root = login(&c, "root@test.dev").await;
        assert!(root
            .get("/chat")
            .await
            .body
            .contains(r#"href="/admin/chat""#));
    })
    .await;
}

#[tokio::test]
async fn room_shows_latest_50_and_history_pages_back() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let rid = add_room(&pool, "lobby", "member", true).await;
        let other = add_room(&pool, "other", "member", true).await;
        let (mut m, uid) = member(&c, &pool).await;
        let mut ids = Vec::new();
        for i in 1..=120 {
            ids.push(add_message(&pool, rid, uid, &format!("말{i:03}"), false).await);
        }
        add_message(&pool, other, uid, "다른 방의 말", false).await;

        let body = m.get("/chat/lobby").await.body;
        assert!(body.contains("말071") && body.contains("말120"));
        assert!(!body.contains("말070") && !body.contains("다른 방의 말"));
        assert!(body.find("말071") < body.find("말120"), "오래된 말이 위");
        assert!(body.contains("이전 메시지 보기"));

        let page = |v: &serde_json::Value| -> Vec<String> {
            v["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["content"].as_str().unwrap().to_string())
                .collect()
        };
        let r = m
            .get(&format!("/chat/lobby/messages?before_id={}", ids[70]))
            .await;
        assert_eq!(r.status, StatusCode::OK);
        let v = json(&r.body);
        let got = page(&v);
        assert_eq!(got.len(), 50);
        assert_eq!((got[0].as_str(), got[49].as_str()), ("말021", "말070"));
        assert_eq!(v["has_more"], true);
        let v = json(
            &m.get(&format!("/chat/lobby/messages?before_id={}", ids[20]))
                .await
                .body,
        );
        assert_eq!(page(&v).len(), 20);
        assert_eq!(v["has_more"], false);

        for q in [
            "",
            "?before_id=",
            "?before_id=abc",
            "?before_id=0",
            "?before_id=-3",
        ] {
            let r = m.get(&format!("/chat/lobby/messages{q}")).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
        }
    })
    .await;
}

#[tokio::test]
async fn deleted_withdrawn_and_html_are_rendered_safely() {
    with_app_exclusive(|c, pool| async move {
        let _reset = Reset;
        enable(&pool).await;
        let rid = add_room(&pool, "lobby", "member", true).await;
        let (mut m, uid) = member(&c, &pool).await;
        let gone = add_user(&pool, "gone@test.dev", "withdrawn").await;
        dialect::query("UPDATE users SET nickname = '떠난사람' WHERE id = ?")
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
        // 본문이 남아 있더라도 삭제 표시가 있으면 내보내지 않는다
        add_message(&pool, rid, uid, "지운 말", true).await;
        add_message(&pool, rid, gone, "탈퇴 전 말", false).await;
        add_message(&pool, rid, 999_999, "주인 없는 말", false).await;
        let last = add_message(&pool, rid, uid, "<script>alert(1)</script>", false).await;

        let body = m.get("/chat/lobby").await.body;
        assert!(body.contains("삭제된 메시지입니다") && !body.contains("지운 말"));
        assert!(body.contains("탈퇴한 회원") && !body.contains("떠난사람"));
        assert!(body.contains("주인 없는 말"));
        assert!(!body.contains("<script>alert(1)"), "본문은 이스케이프한다");

        let r = m
            .get(&format!("/chat/lobby/messages?before_id={}", last + 1))
            .await;
        assert!(!r.body.contains("지운 말") && !r.body.contains("떠난사람"));
        let v = json(&r.body);
        let msgs = v["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(
            (&msgs[0]["deleted"], &msgs[0]["content"]),
            (&true.into(), &"".into())
        );
        assert_eq!(msgs[1]["nickname"], "탈퇴한 회원");
        assert_eq!(msgs[2]["nickname"], "탈퇴한 회원");
        assert_eq!(msgs[3]["content"], "<script>alert(1)</script>");
    })
    .await;
}
