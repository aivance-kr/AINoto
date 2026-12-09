use crate::app::services::mailer::{self, Mail};
use crate::framework::{core::AppState, worker::Job};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// 메일 발송 작업. 영속 큐(DB)에 JSON 으로 저장되고 실패 시 재시도(at-least-once)되므로
/// 같은 메일이 중복 발송돼도 문제 없는 내용(인증/재설정 링크)만 담는다.
/// main.rs 에서 `.register_job::<SendMailJob>()` 로 등록한다.
#[derive(Debug, Serialize, Deserialize)]
pub struct SendMailJob {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[async_trait]
impl Job for SendMailJob {
    fn name() -> &'static str {
        "SendMailJob"
    }

    async fn handle(&self, _state: &AppState) -> Result<(), String> {
        mailer::global()
            .send(&Mail {
                to: self.to.clone(),
                subject: self.subject.clone(),
                body: self.body.clone(),
            })
            .await
    }

    /// SMTP 일시 장애를 견디도록 기본(2회)보다 넉넉히 재시도한다.
    fn max_retries(&self) -> u32 {
        5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_roundtrips_through_json() {
        let job = SendMailJob {
            to: "a@example.com".into(),
            subject: "s".into(),
            body: "b".into(),
        };
        let json = serde_json::to_string(&job).unwrap();
        let back: SendMailJob = serde_json::from_str(&json).unwrap();
        assert_eq!(back.to, "a@example.com");
        assert_eq!(SendMailJob::name(), "SendMailJob");
    }
}
