//! 스팸 방지 (이슈 #122): 허니팟 · 산수 캡차 · 금칙어/링크 수 판정.

use crate::app::services::policy::Viewer;
use crate::framework::core::{AppError, Ctx};
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// 가입 후 이 기간 안의 회원은 글·댓글 작성 때 캡차를 푼다
pub const NEW_MEMBER_DAYS: i64 = 7;
/// 링크가 이보다 많은 댓글은 승인 대기
pub const MAX_LINKS: usize = 2;
/// 금칙어 한 개의 최대 글자 수(`blocked_words.word` 컬럼 길이)
pub const MAX_WORD_LEN: usize = 50;

/// 사람에게는 보이지 않는 입력란. 채워져 있으면 봇이다
const HONEYPOT_FIELD: &str = "website";
const CAPTCHA_FIELD: &str = "captcha_answer";
/// 세션에 두는 정답(1회용)
const CAPTCHA_KEY: &str = "captcha_answer";

pub fn honeypot_tripped(ctx: &Ctx) -> bool {
    ctx.post(HONEYPOT_FIELD).is_some_and(|v| !v.is_empty())
}

/// `http://`·`https://`·`www.` 로 시작하는 링크 수. `https://www.…` 는 하나로 센다.
pub fn count_links(content: &str) -> usize {
    let s = content.to_lowercase();
    let schemes = s.matches("http://").count() + s.matches("https://").count();
    let bare_www = s
        .match_indices("www.")
        .filter(|(i, _)| !s[..*i].ends_with("://"))
        .count();
    schemes + bare_www
}

/// 금칙어(대소문자 무시, 부분 일치)가 있거나 링크가 너무 많으면 `true`
pub fn is_suspicious(content: &str, blocked: &[String]) -> bool {
    let s = content.to_lowercase();
    blocked.iter().any(|w| s.contains(&w.to_lowercase())) || count_links(content) > MAX_LINKS
}

/// 운영자 입력을 다듬어 금칙어로 쓸 수 있는지 확인한다. 빈 단어는 모든 댓글에 걸리므로 거부한다.
pub fn validate_word(input: &str) -> Result<String, String> {
    let word = input.trim();
    if word.is_empty() {
        return Err("금칙어를 입력해 주세요.".to_string());
    }
    if word.chars().count() > MAX_WORD_LEN {
        return Err(format!("금칙어는 {MAX_WORD_LEN}자 이하여야 합니다."));
    }
    Ok(word.to_string())
}

/// 운영자가 관리하는 금칙어 목록. 배포 없이 바로 반영되도록 매번 DB 에서 읽는다.
pub async fn blocked_words(pool: &DbPool) -> Result<Vec<String>, sqlx::Error> {
    crate::framework::dialect::query_scalar("SELECT word FROM blocked_words")
        .fetch_all(pool)
        .await
}

/// 이미 있는 단어(대소문자 무시)면 `false`
pub async fn add_blocked_word(pool: &DbPool, word: &str) -> Result<bool, sqlx::Error> {
    match crate::framework::dialect::query("INSERT INTO blocked_words (word) VALUES (?)")
        .bind(word)
        .execute(pool)
        .await
    {
        Ok(_) => Ok(true),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn is_new_member(created_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now - created_at < chrono::Duration::days(NEW_MEMBER_DAYS)
}

/// 글·댓글 작성에 캡차가 필요한 신규회원인지. 운영자·비회원은 대상이 아니다(비회원은 작성 권한이 없다).
/// 가입일은 세션이 아니라 DB 에서 읽고, 행이 없으면 대상으로 본다.
pub async fn needs_captcha(ctx: &Ctx, viewer: Viewer) -> Result<bool, AppError> {
    let Viewer::Member(uid) = viewer else {
        return Ok(false);
    };
    let created_at: Option<DateTime<Utc>> =
        crate::framework::dialect::query_scalar("SELECT created_at FROM users WHERE id = ?")
            .bind(uid)
            .fetch_optional(&ctx.db)
            .await?;
    Ok(created_at.is_none_or(|t| is_new_member(t, Utc::now())))
}

/// 새 문제를 만들어 정답을 세션에 두고 질문 문자열을 돌려준다.
pub async fn issue_captcha(ctx: &Ctx) -> Result<String, AppError> {
    let bytes = *Uuid::new_v4().as_bytes();
    let (a, b) = (1 + bytes[0] % 9, 1 + bytes[1] % 9);
    ctx.session.set(CAPTCHA_KEY, (a + b).to_string()).await?;
    Ok(format!("{a} + {b} = ?"))
}

/// 제출한 답을 확인한다. 성공·실패와 무관하게 정답은 지운다(재사용 방지).
pub async fn verify_captcha(ctx: &Ctx) -> Result<bool, AppError> {
    let expected: Option<String> = ctx.session.get(CAPTCHA_KEY).await;
    ctx.session.remove(CAPTCHA_KEY).await?;
    let given = ctx.post(CAPTCHA_FIELD).map(|v| v.trim());
    Ok(expected.is_some() && expected.as_deref() == given)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_count() {
        assert_eq!(count_links("링크 없음"), 0);
        assert_eq!(count_links("http://a.com HTTPS://b.com www.c.com"), 3);
        assert_eq!(count_links("https://www.a.com http://www.b.com"), 2);
    }

    #[test]
    fn suspicious_by_word_or_links() {
        let words = ["카지노".to_string(), "Bet".to_string()];
        assert!(!is_suspicious("좋은 글 잘 봤습니다", &words));
        assert!(is_suspicious("온라인 카지노 안내", &words));
        assert!(is_suspicious("BETTING", &words));
        assert!(!is_suspicious("온라인 카지노 안내", &[]));
        assert!(!is_suspicious("http://a.com http://b.com", &words));
        assert!(is_suspicious("http://a.com http://b.com http://c.com", &[]));
    }

    #[test]
    fn word_validation() {
        assert_eq!(validate_word("  도박 "), Ok("도박".to_string()));
        assert!(validate_word(" \t ").is_err());
        assert!(validate_word(&"가".repeat(MAX_WORD_LEN)).is_ok());
        assert!(validate_word(&"가".repeat(MAX_WORD_LEN + 1)).is_err());
    }

    #[test]
    fn new_member_boundary() {
        let now = Utc::now();
        let week = chrono::Duration::days(NEW_MEMBER_DAYS);
        assert!(is_new_member(now, now));
        assert!(is_new_member(
            now - week + chrono::Duration::seconds(1),
            now
        ));
        assert!(!is_new_member(now - week, now));
    }
}
