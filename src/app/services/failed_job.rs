//! 실패한 큐 작업 (이슈 #136). 재시도 한도를 넘겨 `queue_jobs` 에 `dead` 로 남은 작업을 보여 주고 다시 실행·삭제한다.
//! 표는 프레임워크(aileno worker)가 만들고 처리한다. 여기서는 `dead` 행만 건드린다.
//! 페이로드에는 메일 본문과 토큰이 있으므로 화면에는 [`summary`] 가 고른 값만 내보낸다.

use crate::app::jobs::{
    backup::BackupCreateJob, index_now::IndexNowJob, newsletter::NewsletterPostJob,
    send_mail::SendMailJob, webhook::WebhookJob,
};
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::email_verification::hash_token;
use crate::framework::db::DbPool;
use crate::framework::dialect::{query, query_as, query_scalar, SIGNED, UTC_NOW};
use crate::framework::worker::Job;
use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;
use sqlx::AssertSqlSafe;

/// 이보다 긴 영숫자 덩어리는 토큰·키로 보고 오류 문구에서 가린다
const SECRET_MIN_LEN: usize = 32;
const MASK: &str = "[숨김]";

#[derive(Debug, Serialize)]
pub struct FailedJob {
    pub id: i64,
    pub label: String,
    pub summary: String,
    pub attempts: i64,
    pub error: String,
    pub created_at: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Retry {
    Queued,
    /// 메일에 담긴 링크가 만료·사용·해지되어 보내도 소용없다
    DeadLink,
    NotFound,
}

pub async fn count(pool: &DbPool) -> Result<i64, sqlx::Error> {
    query_scalar("SELECT COUNT(*) FROM queue_jobs WHERE status = 'dead'")
        .fetch_one(pool)
        .await
}

/// 최신순 목록과 전체 건수
pub async fn list(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<FailedJob>, i64), sqlx::Error> {
    let total = count(pool).await?;
    // MySQL 은 id·attempts 가 UNSIGNED 라 부호 있는 정수로 바꿔 읽는다
    let rows: Vec<(i64, String, String, i64, Option<String>, i64)> =
        query_as(AssertSqlSafe(format!(
            "SELECT CAST(id AS {SIGNED}), name, payload, CAST(attempts AS {SIGNED}), last_error, \
             created_at FROM queue_jobs WHERE status = 'dead' ORDER BY id DESC LIMIT ? OFFSET ?"
        )))
        .bind(i64::from(per_page))
        .bind(i64::from(page.saturating_sub(1)) * i64::from(per_page))
        .fetch_all(pool)
        .await?;
    let items = rows
        .into_iter()
        .map(
            |(id, name, payload, attempts, error, created_at)| FailedJob {
                id,
                summary: summary(&name, &payload),
                label: label(&name).map_or(name, String::from),
                attempts,
                error: redact(&error.unwrap_or_default()),
                created_at: DateTime::from_timestamp(created_at, 0)
                    .map(|t| seoul_datetime(t, "%Y-%m-%d %H:%M"))
                    .unwrap_or_default(),
            },
        )
        .collect();
    Ok((items, total))
}

/// 시도 횟수를 0 으로 되돌려 큐에 다시 넣는다. 워커가 1초 안에 집어 간다.
pub async fn retry(pool: &DbPool, id: i64) -> Result<Retry, sqlx::Error> {
    let row: Option<(String, String)> =
        query_as("SELECT name, payload FROM queue_jobs WHERE id = ? AND status = 'dead'")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some((name, payload)) = row else {
        return Ok(Retry::NotFound);
    };
    if name == SendMailJob::name() {
        // 읽지 못하는 페이로드는 그대로 넣는다: 워커가 이유를 `last_error` 에 남긴다
        if let Ok(mail) = serde_json::from_str::<SendMailJob>(&payload) {
            if !links_alive(pool, &mail.body).await? {
                return Ok(Retry::DeadLink);
            }
        }
    }
    // status 조건: 동시에 눌러도 한 번만 되돌린다
    let res = query(
        "UPDATE queue_jobs SET status = 'pending', attempts = 0, available_at = 0, \
         locked_until = 0, last_error = NULL WHERE id = ? AND status = 'dead'",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(if res.rows_affected() == 1 {
        Retry::Queued
    } else {
        Retry::NotFound
    })
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    let res = query("DELETE FROM queue_jobs WHERE id = ? AND status = 'dead'")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

/// 메일 본문의 링크가 모두 아직 쓸 수 있는가. 해지한 구독자에게 새 글 알림을 다시 보내지 않는 데도 쓴다.
async fn links_alive(pool: &DbPool, body: &str) -> Result<bool, sqlx::Error> {
    let email_token = |kind: &str| {
        format!(
            "SELECT COUNT(*) FROM email_tokens WHERE kind = '{kind}' AND token_hash = ? \
             AND used_at IS NULL AND expires_at > {UTC_NOW}"
        )
    };
    let subscriber = |cond: &str| {
        format!("SELECT COUNT(*) FROM newsletter_subscribers WHERE {cond} AND status = ")
    };
    let checks = [
        ("/verify-email", true, email_token("verify")),
        ("/password/reset", true, email_token("reset")),
        (
            "/newsletter/confirm",
            false,
            subscriber("confirm_token = ?") + "'pending'",
        ),
        (
            "/newsletter/unsubscribe",
            false,
            subscriber("unsub_token = ?") + "'confirmed'",
        ),
    ];
    for (path, hashed, sql) in checks {
        for token in tokens(body, path) {
            let key = if hashed {
                hash_token(token)
            } else {
                token.to_string()
            };
            // 보간 값은 위의 상수뿐이다(토큰은 bind)
            let alive: i64 = query_scalar(AssertSqlSafe(sql.as_str()))
                .bind(key)
                .fetch_one(pool)
                .await?;
            if alive == 0 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// 본문에서 `{path}?token=` 뒤의 토큰을 모두 꺼낸다.
fn tokens<'a>(body: &'a str, path: &str) -> Vec<&'a str> {
    body.split(&format!("{path}?token="))
        .skip(1)
        .map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .collect()
}

/// 작업 종류의 화면 이름. 모르는 종류는 `None` (저장된 이름을 그대로 보여 준다).
fn label(name: &str) -> Option<&'static str> {
    [
        (SendMailJob::name(), "메일"),
        (WebhookJob::name(), "웹훅"),
        (NewsletterPostJob::name(), "뉴스레터 발송 준비"),
        (IndexNowJob::name(), "IndexNow 제출"),
        (BackupCreateJob::name(), "백업"),
    ]
    .into_iter()
    .find_map(|(n, l)| (n == name).then_some(l))
}

/// 무엇이 실패했는지 알아볼 값만 고른다. 여기에 없는 필드(메일 본문, 웹훅 본문)는 화면에 나가지 않는다.
fn summary(name: &str, payload: &str) -> String {
    let v: Value = serde_json::from_str(payload).unwrap_or_default();
    let text = |key: &str| v[key].as_str().unwrap_or("?").to_string();
    let number = |key: &str| v[key].as_i64().map_or("?".into(), |n| n.to_string());
    if name == SendMailJob::name() {
        format!("{} → {}", text("subject"), text("to"))
    } else if name == WebhookJob::name() {
        format!("{} → 웹훅 #{}", text("event"), number("webhook_id"))
    } else if name == NewsletterPostJob::name() || name == IndexNowJob::name() {
        format!("글 #{}", number("post_id"))
    } else if name == BackupCreateJob::name() {
        format!("백업 #{}", number("backup_id"))
    } else {
        String::new()
    }
}

/// 오류 문구에서 주소와 토큰으로 보이는 부분을 가린다. 외부 서버의 응답이 그대로 들어올 수 있다.
fn redact(error: &str) -> String {
    let secret = |word: &str| {
        word.contains("://")
            || word.contains("token=")
            || (word.len() >= SECRET_MIN_LEN
                && word
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_+/=.".contains(&b)))
    };
    error
        .split_inclusive(|c: char| c.is_whitespace() || "\"'`<>(),;".contains(c))
        .map(|part| {
            let word =
                part.trim_end_matches(|c: char| c.is_whitespace() || "\"'`<>(),;".contains(c));
            if secret(word) {
                format!("{MASK}{}", &part[word.len()..])
            } else {
                part.to_string()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 오류_문구의_주소와_토큰을_가린다() {
        assert_eq!(
            redact("요청 실패 (https://hooks.test/a/b): 500"),
            "요청 실패 ([숨김]): 500"
        );
        let key = "a1".repeat(20);
        assert_eq!(
            redact(&format!(r#"{{"key":"{key}"}}"#)),
            r#"{"key":"[숨김]"}"#
        );
        let plain = "SMTP 발송 실패: 550 mailbox unavailable, try later";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn 요약은_본문을_담지_않는다() {
        let mail = r#"{"to":"a@x.kr","subject":"안내","body":"비밀"}"#;
        assert_eq!(summary("SendMailJob", mail), "안내 → a@x.kr");
        let hook = r#"{"webhook_id":3,"event":"post.created","payload":{"x":"비밀"}}"#;
        assert_eq!(summary("WebhookJob", hook), "post.created → 웹훅 #3");
        assert_eq!(summary("OtherJob", mail), "");
        assert_eq!(summary("SendMailJob", "깨진 값"), "? → ?");
    }

    #[test]
    fn 본문에서_토큰을_모두_꺼낸다() {
        let body = "https://x/verify-email?token=a-b_1\n\nhttps://x/verify-email?token=c.";
        assert_eq!(tokens(body, "/verify-email"), ["a-b_1", "c"]);
        assert!(tokens(body, "/password/reset").is_empty());
    }
}
