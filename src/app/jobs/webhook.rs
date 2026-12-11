use crate::app::models::webhook::Webhook;
use crate::app::services::webhook::{is_public_ip, signature, subscribes};
use crate::framework::{core::AppState, db::Model, worker::Job};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// 웹훅 1건 전송(이슈 #142). 영속 큐에 JSON 으로 저장되고 실패 시 재시도(at-least-once)되므로
/// 수신 측이 같은 이벤트를 두 번 받아도 되는 내용(id·제목·URL)만 담는다.
/// URL·구독·시크릿은 잡에 담지 않고 실행 시점에 `webhook_id` 로 다시 읽는다.
#[derive(Debug, Serialize, Deserialize)]
pub struct WebhookJob {
    pub webhook_id: i64,
    pub event: String,
    pub payload: serde_json::Value,
}

#[async_trait]
impl Job for WebhookJob {
    fn name() -> &'static str {
        "WebhookJob"
    }

    async fn handle(&self, state: &AppState) -> Result<(), String> {
        let hook = match Webhook::find(&state.db, self.webhook_id).await {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        // 비활성화되었거나 구독에서 빠진 뒤의 잡은 보내지 않는다
        if !hook.is_active || !subscribes(&hook.events, &self.event) {
            return Ok(());
        }
        deliver(&hook, &self.payload).await
    }

    fn max_retries(&self) -> u32 {
        3
    }
}

/// 웹훅 1건에 본문을 POST 한다. 2xx 가 아니면 `Err` 로 재시도하게 한다.
pub async fn deliver(hook: &Webhook, payload: &serde_json::Value) -> Result<(), String> {
    let body = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    // 리다이렉트는 따라가지 않는다: 검증한 주소 밖(내부망 등)으로 새는 것을 막는다
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    // 운영에서는 전송 직전에 호스트를 풀어 내부 주소를 거부하고, 검사한 IP 로만 연결한다(DNS 리바인딩 방지).
    // 개발 환경은 localhost 수신 서버를 쓸 수 있도록 허용한다.
    if !crate::framework::config::AppConfig::get().is_dev() {
        let url = reqwest::Url::parse(&hook.url).map_err(|_| "웹훅 주소 형식 오류".to_string())?;
        if let Some(host) = url.host_str().map(String::from) {
            let port = url.port_or_known_default().unwrap_or(443);
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|_| "웹훅 호스트를 찾을 수 없습니다".to_string())?
                .collect();
            if addrs.is_empty() || addrs.iter().any(|a| !is_public_ip(a.ip())) {
                // 재시도해도 소용없는 설정 오류지만 큐 규칙상 Err 로 남겨 dead 로 확인하게 한다
                return Err("웹훅 호스트가 내부 주소입니다".into());
            }
            builder = builder.resolve_to_addrs(&host, &addrs);
        }
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    let mut req = client
        .post(&hook.url)
        .timeout(std::time::Duration::from_secs(10))
        .header("Content-Type", "application/json")
        .header("User-Agent", "AINoto-Webhook");
    if let Some(secret) = hook.secret.as_deref().filter(|s| !s.is_empty()) {
        req = req.header("X-Aileno-Signature", signature(secret, &body));
    }
    // 오류 문구에 URL(토큰이 든 Slack 주소 등)이 남지 않게 한다
    let res = req
        .body(body)
        .send()
        .await
        .map_err(|e| format!("웹훅 요청 실패: {}", e.without_url()))?;
    if res.status().is_success() {
        Ok(())
    } else {
        Err(format!("웹훅 응답 {}", res.status()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_roundtrips_through_json() {
        let job = WebhookJob {
            webhook_id: 3,
            event: "post.created".into(),
            payload: serde_json::json!({"text": "t"}),
        };
        let back: WebhookJob = serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
        assert_eq!(back.webhook_id, 3);
        assert_eq!(back.payload["text"], "t");
        assert_eq!(WebhookJob::name(), "WebhookJob");
        assert_eq!(job.max_retries(), 3);
    }
}
