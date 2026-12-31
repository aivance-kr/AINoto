//! 웹훅 알림 (이슈 #142). 이벤트가 생기면 구독 중인 활성 웹훅마다 `WebhookJob` 을 큐에 넣는다.
//! 웹훅이 하나도 없으면 아무것도 하지 않는다(미설정이 실패가 되지 않는다).

use crate::app::jobs::webhook::WebhookJob;
use crate::app::models::webhook::Webhook;
use crate::framework::core::AppState;
use crate::framework::db::Model;
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const POST_CREATED: &str = "post.created";
pub const POST_UPDATED: &str = "post.updated";
pub const COMMENT_CREATED: &str = "comment.created";
pub const USER_REGISTERED: &str = "user.registered";
pub const POST_DELETED: &str = "post.deleted";
pub const COMMENT_DELETED: &str = "comment.deleted";
pub const USER_VERIFIED: &str = "user.verified";
pub const USER_WITHDRAWN: &str = "user.withdrawn";

/// (이벤트 이름, 화면 표시 이름). 순서가 화면 순서다. 신고 이벤트는 신고 기능이 없어 뺀다.
pub const EVENTS: [(&str, &str); 8] = [
    (POST_CREATED, "새 글"),
    (POST_UPDATED, "글 수정"),
    (POST_DELETED, "글 삭제"),
    (COMMENT_CREATED, "새 댓글"),
    (COMMENT_DELETED, "댓글 삭제"),
    (USER_REGISTERED, "회원 가입"),
    (USER_VERIFIED, "이메일 인증 완료"),
    (USER_WITHDRAWN, "회원 탈퇴"),
];

/// 웹훅 URL 검증. `https://` 만 허용하고, 개발 환경에서만 `http://` 도 허용한다.
pub fn validate_url(url: &str, allow_http: bool) -> Result<(), &'static str> {
    let ok_scheme = url.starts_with("https://") || (allow_http && url.starts_with("http://"));
    if !ok_scheme {
        return Err(if allow_http {
            "주소는 http:// 또는 https:// 로 시작해야 합니다."
        } else {
            "주소는 https:// 로 시작해야 합니다."
        });
    }
    if url.len() > 255 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("주소가 너무 길거나 공백·제어 문자가 들어 있습니다.");
    }
    let host = url.split("://").nth(1).unwrap_or("");
    if host.split(['/', '?', '#']).next().unwrap_or("").is_empty() {
        return Err("호스트가 비어 있습니다.");
    }
    Ok(())
}

/// 공개 인터넷 주소인가. loopback·사설·link-local(클라우드 메타데이터 포함)·고유 로컬·공유(CGNAT)·
/// 멀티캐스트·미지정 주소는 `false`. IPv4 로 매핑된 IPv6 는 IPv4 규칙으로 본다.
pub fn is_public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_loopback()
                || v.is_private()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            // 전역 유니캐스트(2000::/3)만 허용한다. 6to4(2002::/16)·Teredo(2001::/32)는 IPv4 주소를
            // 품어 내부망으로 우회할 수 있어 거부하고, NAT64(64:ff9b::)·IPv4 호환(::/96)은 범위 밖이라 거부된다
            let seg = v.segments();
            (seg[0] & 0xe000) == 0x2000 && seg[0] != 0x2002 && !(seg[0] == 0x2001 && seg[1] == 0)
        }
    }
}

/// 쉼표로 구분한 구독 목록에 이벤트가 들어 있는가.
pub fn subscribes(events: &str, event: &str) -> bool {
    events.split(',').any(|e| e.trim() == event)
}

/// 허용 이벤트만 남겨 저장용 문자열로 만든다. 하나도 없으면 `None`.
pub fn join_events<'a>(picked: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let picked: Vec<&str> = picked.into_iter().collect();
    let kept: Vec<&str> = EVENTS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| picked.contains(name))
        .collect();
    (!kept.is_empty()).then(|| kept.join(","))
}

/// 본문 바이트에 대한 `sha256={HMAC-SHA256 hex}` 서명 헤더 값.
pub fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC 은 어떤 길이의 키든 받는다");
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={hex}")
}

/// Slack 이 특수 문자로 해석하는 `& < >` 를 이스케이프한다(`<!channel>`·`<url|text>` 주입 방지).
fn escape_slack(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Slack 호환 본문. `text` 가 있어야 Slack Incoming Webhook 이 받는다.
pub fn body(event: &str, summary: &str, data: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "text": format!("{event} 발생: {}", escape_slack(summary)),
        "event": event,
        "data": data,
        "occurred_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    })
}

/// 이벤트를 구독 중인 활성 웹훅마다 작업을 큐에 넣는다. 실패해도 본 동작을 막지 않는다.
pub async fn notify(state: &AppState, event: &str, summary: &str, data: serde_json::Value) {
    let hooks = match Webhook::query()
        .where_eq("is_active", true)
        .get(&state.db)
        .await
    {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(error = %e, event, "웹훅 목록 조회 실패");
            return;
        }
    };
    let targets: Vec<_> = hooks
        .iter()
        .filter(|h| subscribes(&h.events, event))
        .collect();
    if targets.is_empty() {
        return;
    }
    let payload = body(event, summary, data);
    for h in targets {
        state
            .queue
            .dispatch(WebhookJob {
                webhook_id: h.id,
                event: event.to_string(),
                payload: payload.clone(),
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_requires_https_except_dev() {
        assert!(validate_url("https://hooks.slack.com/x", false).is_ok());
        assert!(validate_url("http://localhost:9000/h", false).is_err());
        assert!(validate_url("http://localhost:9000/h", true).is_ok());
        assert!(validate_url("ftp://a.com", true).is_err());
        assert!(validate_url("https://", false).is_err());
        assert!(validate_url("https:///path", false).is_err());
        assert!(validate_url("https://a.com/a b", false).is_err());
    }

    #[test]
    fn internal_addresses_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.3.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
        ] {
            assert!(!is_public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "93.184.216.34", "2606:4700::1111"] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn subscription_matches_exact_event_only() {
        assert!(subscribes(
            "post.created,comment.created",
            "comment.created"
        ));
        assert!(!subscribes("post.created", "post.updated"));
        assert!(!subscribes("", "post.created"));
    }

    #[test]
    fn join_keeps_only_allowed_events_in_order() {
        assert_eq!(
            join_events(["comment.created", "bogus", "post.created"]).as_deref(),
            Some("post.created,comment.created")
        );
        assert_eq!(join_events(["bogus"]), None);
    }

    #[test]
    fn signature_matches_known_hmac_vector() {
        // RFC 4231 test case 2
        assert_eq!(
            signature("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn text_escapes_slack_control_characters() {
        let b = body("user.registered", "<!channel> a&b", serde_json::json!({}));
        assert_eq!(b["text"], "user.registered 발생: &lt;!channel&gt; a&amp;b");
    }

    #[test]
    fn body_has_slack_text_and_no_extra_secrets() {
        let b = body("post.created", "제목", serde_json::json!({"id": 1}));
        assert_eq!(b["text"], "post.created 발생: 제목");
        assert_eq!(b["event"], "post.created");
        assert_eq!(b["data"]["id"], 1);
        assert!(b["occurred_at"].as_str().unwrap().ends_with('Z'));
    }
}
