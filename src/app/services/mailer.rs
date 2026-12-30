//! 메일러. 운영은 SMTP(`lettre`) 또는 Brevo API 키 방식, 개발은 로그로만 출력하는 `LogMailer`.
//!
//! 드라이버 선택: `MAIL_DRIVER=smtp|brevo`. 비어 있으면 `BREVO_API_KEY` → `SMTP_HOST` 순으로 자동 선택한다.
//! 메일은 직접 보내지 않고 `SendMailJob` 으로 영속 큐에 넣어 재시도 가능하게 보낸다.
//! `APP_ENV=production` 에서 메일 설정이 없으면 부팅을 거부한다(`init`).

use super::env_profile;
use crate::framework::config::{env, env_num, AppConfig};
use crate::framework::view_globals;
use lettre::{
    message::{header::ContentType, Mailbox},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use std::sync::atomic::{AtomicBool, Ordering};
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

const BREVO_DEFAULT_URL: &str = "https://api.brevo.com/v3/smtp/email";

/// Brevo(구 Sendinblue) 트랜잭션 메일 API 설정. 키는 로그·오류 메시지에 남기지 않는다.
#[derive(Clone)]
pub struct BrevoSettings {
    pub api_key: String,
    pub from: String,
    pub url: String,
}

impl std::fmt::Debug for BrevoSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrevoSettings")
            .field("api_key", &"***")
            .field("from", &self.from)
            .field("url", &self.url)
            .finish()
    }
}

/// 발송 방식 설정 (SMTP 또는 API 키).
#[derive(Debug, Clone)]
pub enum MailSettings {
    Smtp(SmtpSettings),
    Brevo(BrevoSettings),
}

impl MailSettings {
    pub fn from_env() -> Option<Self> {
        Self::select(
            &env("MAIL_DRIVER", ""),
            SmtpSettings::from_env(),
            BrevoSettings::from_env(),
        )
    }

    /// 순수 선택 로직 (테스트 가능). 명시한 드라이버의 설정이 없으면 None.
    fn select(
        driver: &str,
        smtp: Option<SmtpSettings>,
        brevo: Option<BrevoSettings>,
    ) -> Option<Self> {
        match driver.trim().to_ascii_lowercase().as_str() {
            "smtp" => smtp.map(Self::Smtp),
            "brevo" => brevo.map(Self::Brevo),
            _ => brevo.map(Self::Brevo).or_else(|| smtp.map(Self::Smtp)),
        }
    }
}

impl BrevoSettings {
    /// `BREVO_API_KEY` 가 비어 있으면 미설정(None). 발신 주소는 `MAIL_FROM`, 없으면 `SMTP_FROM`.
    pub fn from_env() -> Option<Self> {
        let api_key = env("BREVO_API_KEY", "");
        if api_key.trim().is_empty() {
            return None;
        }
        let mut from = env("MAIL_FROM", "");
        if from.trim().is_empty() {
            from = env("SMTP_FROM", "");
        }
        Some(Self {
            api_key: api_key.trim().to_string(),
            from,
            url: env("BREVO_API_URL", BREVO_DEFAULT_URL),
        })
    }
}

/// 운영에서 메일 미설정이면 거부하기 위한 순수 검증 (테스트 가능).
pub fn validate(is_production: bool, mail: Option<&MailSettings>) -> Result<(), String> {
    if !is_production {
        return Ok(());
    }
    match mail {
        None => {
            Err("APP_ENV=production 에서는 BREVO_API_KEY 또는 SMTP_HOST 설정이 필요합니다".into())
        }
        Some(MailSettings::Smtp(s)) if s.from.trim().is_empty() => {
            Err("SMTP_FROM(발신 주소)이 필요합니다".into())
        }
        Some(MailSettings::Brevo(b)) if b.from.trim().is_empty() => {
            Err("MAIL_FROM(발신 주소)이 필요합니다".into())
        }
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

    fn message(&self, mail: &Mail) -> Result<Message, String> {
        let to = mail
            .to
            .parse::<Mailbox>()
            .map_err(|e| format!("수신 주소 오류: {e}"))?;
        Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(mail.subject.clone())
            // 없으면 메일 앱이 본문을 us-ascii 로 읽어 한글이 깨질 수 있다
            .header(ContentType::TEXT_PLAIN)
            .body(mail.body.clone())
            .map_err(|e| format!("메일 생성 실패: {e}"))
    }

    async fn send(&self, mail: &Mail) -> Result<(), String> {
        let msg = self.message(mail)?;
        self.transport
            .send(msg)
            .await
            .map(|_| ())
            .map_err(|e| format!("SMTP 발송 실패: {e}"))
    }
}

/// Brevo API 키 방식 발송기 (HTTPS POST, `api-key` 헤더).
pub struct BrevoMailer {
    client: reqwest::Client,
    api_key: String,
    sender: Mailbox,
    url: String,
}

impl BrevoMailer {
    pub fn new(s: &BrevoSettings) -> Result<Self, String> {
        let sender = s
            .from
            .parse::<Mailbox>()
            .map_err(|e| format!("MAIL_FROM 형식 오류: {e}"))?;
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| format!("HTTP 클라이언트 생성 실패: {e}"))?;
        Ok(Self {
            client,
            api_key: s.api_key.clone(),
            sender,
            url: s.url.clone(),
        })
    }

    /// Brevo 요청 본문. 평문 본문은 `textContent` 로 보낸다.
    fn payload(&self, mail: &Mail) -> Result<serde_json::Value, String> {
        let to = mail
            .to
            .parse::<Mailbox>()
            .map_err(|e| format!("수신 주소 오류: {e}"))?;
        let mut sender = serde_json::json!({ "email": self.sender.email.to_string() });
        if let Some(name) = &self.sender.name {
            sender["name"] = serde_json::Value::String(name.clone());
        }
        Ok(serde_json::json!({
            "sender": sender,
            "to": [{ "email": to.email.to_string() }],
            "subject": mail.subject,
            "textContent": mail.body,
        }))
    }

    async fn send(&self, mail: &Mail) -> Result<(), String> {
        let payload = self.payload(mail)?;
        let resp = self
            .client
            .post(&self.url)
            .header("api-key", &self.api_key)
            .header("accept", "application/json")
            .json(&payload)
            .send()
            .await
            .map_err(|e| format!("Brevo 요청 실패: {}", e.without_url()))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        // 응답 본문에는 원인(code/message)만 있고 키는 없다. 길이만 제한한다.
        let body: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        Err(format!("Brevo 발송 실패({status}): {body}"))
    }
}

pub enum Mailer {
    Smtp(SmtpMailer),
    Brevo(BrevoMailer),
    Log(LogMailer),
}

impl Mailer {
    /// 설정이 있으면 해당 드라이버, 없으면 LogMailer (운영 미설정은 `validate` 가 먼저 거부).
    pub fn build(is_dev: bool, mail: Option<&MailSettings>) -> Result<Self, String> {
        match mail {
            Some(MailSettings::Smtp(s)) => Ok(Self::Smtp(SmtpMailer::new(s)?)),
            Some(MailSettings::Brevo(b)) => Ok(Self::Brevo(BrevoMailer::new(b)?)),
            None => Ok(Self::Log(LogMailer::new(is_dev))),
        }
    }

    pub async fn send(&self, mail: &Mail) -> Result<(), String> {
        match self {
            Self::Smtp(m) => m.send(mail).await,
            Self::Brevo(m) => m.send(mail).await,
            Self::Log(m) => {
                m.send(mail);
                Ok(())
            }
        }
    }
}

static MAILER: OnceLock<Mailer> = OnceLock::new();

/// 메일 없이 운영하는 설치인지(데스크톱 프로필 + 메일 미설정). 부팅 때 한 번 정해진다.
static OFFLINE: AtomicBool = AtomicBool::new(false);

/// true 면 메일을 보낼 수 없다. 가입은 운영자 승인으로, 비밀번호 재설정은 운영자가 만든 링크로 대신한다.
/// 개발 환경의 LogMailer 는 해당하지 않는다(링크를 로그로 볼 수 있다).
pub fn is_offline() -> bool {
    OFFLINE.load(Ordering::Relaxed)
}

fn offline_for(app_env: &str, mail: Option<&MailSettings>) -> bool {
    env_profile::is_desktop(app_env) && mail.is_none()
}

/// 뷰 전역 함수 `mail_offline()` 을 등록한다. 부팅 때 한 번 호출한다.
pub fn register_view() {
    view_globals::set("mail_offline", minijinja::Value::from_function(is_offline));
}

/// 테스트에서 메일 없는 상태를 흉내 낸다. 전역 값이라 `with_app_exclusive` 안에서만 쓴다.
#[cfg(test)]
pub struct OfflineGuard;

#[cfg(test)]
impl OfflineGuard {
    pub fn new() -> Self {
        OFFLINE.store(true, Ordering::Relaxed);
        Self
    }
}

#[cfg(test)]
impl Drop for OfflineGuard {
    fn drop(&mut self) {
        OFFLINE.store(false, Ordering::Relaxed);
    }
}

/// 부팅 시 한 번 호출. 운영에서 메일 미설정/오류면 `Err` (호출 측이 종료한다). 데스크톱은 미설정을 허용한다.
pub fn init(config: &AppConfig) -> Result<(), String> {
    let is_production = config.app_env.eq_ignore_ascii_case("production");
    let mail = MailSettings::from_env();
    // 데스크톱도 메일을 설정했다면 운영과 같은 기준(발신 주소)으로 확인한다
    let desktop_with_mail = env_profile::is_desktop(&config.app_env) && mail.is_some();
    validate(is_production || desktop_with_mail, mail.as_ref())?;
    let mailer = Mailer::build(config.is_dev(), mail.as_ref())?;
    let _ = MAILER.set(mailer);
    OFFLINE.store(
        offline_for(&config.app_env, mail.as_ref()),
        Ordering::Relaxed,
    );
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

    fn brevo(from: &str) -> BrevoSettings {
        BrevoSettings {
            api_key: "xkeysib-test".into(),
            from: from.into(),
            url: BREVO_DEFAULT_URL.into(),
        }
    }

    #[test]
    fn production_without_mail_is_rejected() {
        let smtp_ok = MailSettings::Smtp(smtp("AINoto <no-reply@example.com>"));
        assert!(validate(true, None).is_err());
        assert!(validate(true, Some(&MailSettings::Smtp(smtp("")))).is_err());
        assert!(validate(true, Some(&smtp_ok)).is_ok());
        assert!(validate(true, Some(&MailSettings::Brevo(brevo("")))).is_err());
        let brevo_ok = MailSettings::Brevo(brevo("AINoto <no-reply@example.com>"));
        assert!(validate(true, Some(&brevo_ok)).is_ok());
    }

    #[test]
    fn driver_selection() {
        let pick = |d: &str, s: bool, b: bool| {
            MailSettings::select(d, s.then(|| smtp("a@x.com")), b.then(|| brevo("a@x.com")))
        };
        assert!(matches!(pick("", true, true), Some(MailSettings::Brevo(_))));
        assert!(matches!(pick("", true, false), Some(MailSettings::Smtp(_))));
        assert!(matches!(
            pick("smtp", true, true),
            Some(MailSettings::Smtp(_))
        ));
        assert!(matches!(
            pick(" Brevo ", true, true),
            Some(MailSettings::Brevo(_))
        ));
        assert!(pick("brevo", true, false).is_none());
        assert!(pick("", false, false).is_none());
    }

    #[test]
    fn brevo_payload_and_debug_hides_key() {
        let m = BrevoMailer::new(&brevo("AINoto <no-reply@example.com>")).unwrap();
        let mail = Mail {
            to: "a@example.com".into(),
            subject: "s".into(),
            body: "b".into(),
        };
        let p = m.payload(&mail).unwrap();
        assert_eq!(p["sender"]["email"], "no-reply@example.com");
        assert_eq!(p["sender"]["name"], "AINoto");
        assert_eq!(p["to"][0]["email"], "a@example.com");
        assert_eq!(p["textContent"], "b");
        assert!(BrevoMailer::new(&brevo("not an address")).is_err());
        assert!(!format!("{:?}", brevo("a@x.com")).contains("xkeysib"));
    }

    #[test]
    fn only_desktop_without_mail_is_offline() {
        let mail = MailSettings::Smtp(smtp("a@x.com"));
        assert!(offline_for("desktop", None));
        assert!(!offline_for("desktop", Some(&mail)));
        for env in ["production", "development", "test", ""] {
            assert!(!offline_for(env, None), "{env}");
        }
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
    fn smtp_message_declares_utf8_plain_text() {
        let mailer = SmtpMailer::new(&smtp("AINoto <no-reply@example.com>")).unwrap();
        let mail = Mail {
            to: "a@example.com".into(),
            subject: "제목".into(),
            body: "한글 본문".into(),
        };
        let raw = String::from_utf8(mailer.message(&mail).unwrap().formatted()).unwrap();
        assert!(
            raw.contains("Content-Type: text/plain; charset=utf-8"),
            "{raw}"
        );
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
