//! 메일러. 운영은 SMTP(`lettre`), 개발은 로그로만 출력하는 `LogMailer`.
//!
//! 메일은 직접 보내지 않고 `SendMailJob` 으로 영속 큐에 넣어 재시도 가능하게 보낸다.
//! `APP_ENV=production` 에서 SMTP 가 설정되지 않으면 부팅을 거부한다(`init`).

use crate::framework::config::{env, env_num, AppConfig};
use lettre::{
    message::Mailbox, transport::smtp::authentication::Credentials, AsyncSmtpTransport,
    AsyncTransport, Message, Tokio1Executor,
};
use std::sync::{Mutex, OnceLock};

/// 발송할 메일 한 통 (평문 본문)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    StartTls,
    Tls,
    None,
}

impl SmtpTls {
    /// 알 수 없는 값은 가장 안전한 쪽(STARTTLS)으로 처리한다.
    fn parse(v: &str) -> Self {
        match v.trim().to_ascii_lowercase().as_str() {
            "tls" => Self::Tls,
            "none" => Self::None,
            _ => Self::StartTls,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SmtpSettings {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub from: String,
    pub tls: SmtpTls,
}

impl SmtpSettings {
    /// `SMTP_HOST` 가 비어 있으면 SMTP 미설정(None).
    pub fn from_env() -> Option<Self> {
        let host = env("SMTP_HOST", "");
        if host.trim().is_empty() {
            return None;
        }
        let tls = SmtpTls::parse(&env("SMTP_TLS", "starttls"));
        let default_port = if tls == SmtpTls::Tls { 465 } else { 587 };
        Some(Self {
            host: host.trim().to_string(),
            port: env_num("SMTP_PORT", default_port),
            user: env("SMTP_USER", ""),
            password: env("SMTP_PASSWORD", ""),
            from: env("SMTP_FROM", ""),
            tls,
        })
    }
}

/// 운영에서 SMTP 미설정이면 거부하기 위한 순수 검증 (테스트 가능).
pub fn validate(is_production: bool, smtp: Option<&SmtpSettings>) -> Result<(), String> {
    if !is_production {
        return Ok(());
    }
    match smtp {
        None => Err("APP_ENV=production 에서는 SMTP_HOST 설정이 필요합니다".into()),
        Some(s) if s.from.trim().is_empty() => Err("SMTP_FROM(발신 주소)이 필요합니다".into()),
        Some(_) => Ok(()),
    }
}

/// 개발용: 메일을 보내지 않고 로그로 출력하며 테스트용으로 보관한다.
#[derive(Default)]
pub struct LogMailer {
    sent: Mutex<Vec<Mail>>,
    /// true 면 본문(인증·재설정 링크)을 로그에 남긴다. 개발 환경에서만 켠다.
    log_body: bool,
}

impl LogMailer {
    pub fn new(log_body: bool) -> Self {
        Self {
            sent: Mutex::new(Vec::new()),
            log_body,
        }
    }

    fn send(&self, mail: &Mail) {
        if self.log_body {
            tracing::info!(to = %mail.to, subject = %mail.subject, body = %mail.body, "[LogMailer] 메일 발송(로그 출력)");
        } else {
            tracing::info!(to = %mail.to, subject = %mail.subject, "[LogMailer] 메일 발송(로그 출력)");
        }
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(mail.clone());
        }
    }

    /// 지금까지 "보낸" 메일 (테스트용)
    #[cfg(test)]
    pub fn sent(&self) -> Vec<Mail> {
        self.sent.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

pub struct SmtpMailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpMailer {
    pub fn new(s: &SmtpSettings) -> Result<Self, String> {
        let builder = match s.tls {
            SmtpTls::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&s.host),
            SmtpTls::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&s.host),
            SmtpTls::None => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(
                &s.host,
            )),
        }
        .map_err(|e| format!("SMTP 설정 오류: {e}"))?;
        let mut builder = builder.port(s.port);
        if !s.user.is_empty() {
            builder = builder.credentials(Credentials::new(s.user.clone(), s.password.clone()));
        }
        let from = s
            .from
            .parse::<Mailbox>()
            .map_err(|e| format!("SMTP_FROM 형식 오류: {e}"))?;
        Ok(Self {
            transport: builder.build(),
            from,
        })
    }

    async fn send(&self, mail: &Mail) -> Result<(), String> {
        let to = mail
            .to
            .parse::<Mailbox>()
            .map_err(|e| format!("수신 주소 오류: {e}"))?;
        let msg = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(mail.subject.clone())
            .body(mail.body.clone())
            .map_err(|e| format!("메일 생성 실패: {e}"))?;
        self.transport
            .send(msg)
            .await
            .map(|_| ())
            .map_err(|e| format!("SMTP 발송 실패: {e}"))
    }
}

pub enum Mailer {
    Smtp(SmtpMailer),
    Log(LogMailer),
}

impl Mailer {
    /// SMTP 설정이 있으면 SMTP, 없으면 LogMailer (운영 미설정은 `validate` 가 먼저 거부).
    pub fn build(is_dev: bool, smtp: Option<&SmtpSettings>) -> Result<Self, String> {
        match smtp {
            Some(s) => Ok(Self::Smtp(SmtpMailer::new(s)?)),
            None => Ok(Self::Log(LogMailer::new(is_dev))),
        }
    }

    pub async fn send(&self, mail: &Mail) -> Result<(), String> {
        match self {
            Self::Smtp(m) => m.send(mail).await,
            Self::Log(m) => {
                m.send(mail);
                Ok(())
            }
        }
    }
}

static MAILER: OnceLock<Mailer> = OnceLock::new();

/// 부팅 시 한 번 호출. 운영에서 SMTP 미설정/오류면 `Err` (호출 측이 종료한다).
pub fn init(config: &AppConfig) -> Result<(), String> {
    let is_production = config.app_env.eq_ignore_ascii_case("production");
    let smtp = SmtpSettings::from_env();
    validate(is_production, smtp.as_ref())?;
    let mailer = Mailer::build(config.is_dev(), smtp.as_ref())?;
    let _ = MAILER.set(mailer);
    Ok(())
}

/// 전역 메일러. `init` 전(테스트 등)에는 본문 로그 없는 LogMailer 로 동작한다.
pub fn global() -> &'static Mailer {
    MAILER.get_or_init(|| Mailer::Log(LogMailer::new(false)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn smtp(from: &str) -> SmtpSettings {
        SmtpSettings {
            host: "smtp.example.com".into(),
            port: 587,
            user: String::new(),
            password: String::new(),
            from: from.into(),
            tls: SmtpTls::StartTls,
        }
    }

    #[test]
    fn production_without_smtp_is_rejected() {
        assert!(validate(true, None).is_err());
        assert!(validate(true, Some(&smtp(""))).is_err());
        assert!(validate(true, Some(&smtp("AINoto <no-reply@example.com>"))).is_ok());
    }

    #[test]
    fn development_without_smtp_is_allowed() {
        assert!(validate(false, None).is_ok());
    }

    #[test]
    fn tls_mode_parsing_defaults_to_starttls() {
        assert_eq!(SmtpTls::parse("TLS"), SmtpTls::Tls);
        assert_eq!(SmtpTls::parse("none"), SmtpTls::None);
        assert_eq!(SmtpTls::parse("whatever"), SmtpTls::StartTls);
    }

    #[test]
    fn smtp_mailer_builds_and_rejects_bad_from() {
        assert!(SmtpMailer::new(&smtp("AINoto <no-reply@example.com>")).is_ok());
        assert!(SmtpMailer::new(&smtp("not an address")).is_err());
    }

    #[tokio::test]
    async fn log_mailer_captures_mail() {
        let m = LogMailer::new(true);
        let mail = Mail {
            to: "a@example.com".into(),
            subject: "인증".into(),
            body: "https://x/verify?token=abc".into(),
        };
        Mailer::Log(m).send(&mail).await.unwrap();
    }

    #[test]
    fn log_mailer_keeps_sent_list() {
        let m = LogMailer::new(false);
        let mail = Mail {
            to: "a@example.com".into(),
            subject: "s".into(),
            body: "b".into(),
        };
        m.send(&mail);
        assert_eq!(m.sent(), vec![mail]);
    }
}
