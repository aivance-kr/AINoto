//! 미리보기 공유 링크 (이슈 #135). 비공개·비밀·예약 글을 토큰 주소(`/p/<토큰>`)로 공유한다.
//!
//! 토큰 원문은 32바이트 난수(URL-safe base64 43자)이며 화면에 한 번만 보여 준다. DB 에는 SHA-256
//! hex 만 저장한다(`email_verification` 의 생성·해시 함수를 재사용). 토큰 자체가 열람 권한이고
//! 만료 기반이라 횟수 제한 없이 재사용된다. 폐기는 행 삭제, 만료 행은 조회 때 걸러진다.

use super::email_verification::{generate_token, hash_token};
use crate::app::models::preview_token::PreviewToken;
use crate::framework::db::DbPool;
use crate::framework::dialect::{interval, UTC_NOW};

/// 토큰 원문 길이(32바이트 → base64url 43자)
const RAW_LEN: usize = 43;
/// 발급 시 고를 수 있는 만료 기한(일)
pub const TTL_DAYS: [i64; 3] = [1, 7, 30];
/// 기본 만료 기한(일)
pub const DEFAULT_TTL_DAYS: i64 = 7;
/// 글당 유효한 링크 상한. 무한 발급으로 테이블이 불어나는 것을 막는다.
pub const MAX_ACTIVE_PER_POST: i64 = 20;

/// 입력값을 허용 기한으로 고른다. 비었거나 목록에 없으면 기본값.
pub fn parse_ttl(input: Option<&str>) -> i64 {
    input
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|d| TTL_DAYS.contains(d))
        .unwrap_or(DEFAULT_TTL_DAYS)
}

/// 글의 유효한 링크 수
pub async fn active_count(pool: &DbPool, post_id: i64) -> Result<i64, sqlx::Error> {
    let (n,): (i64,) = crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM preview_tokens WHERE post_id = ? AND expires_at > {UTC_NOW}"
    )))
    .bind(post_id)
    .fetch_one(pool)
    .await?;
    Ok(n)
}

/// 토큰을 발급하고 원문을 돌려준다(이후 다시 볼 수 없다). 상한을 넘으면 `None`.
pub async fn issue(
    pool: &DbPool,
    post_id: i64,
    ttl_days: i64,
) -> Result<Option<String>, sqlx::Error> {
    if active_count(pool, post_id).await? >= MAX_ACTIVE_PER_POST {
        return Ok(None);
    }
    let raw = generate_token();
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO preview_tokens (post_id, token_hash, expires_at) \
         VALUES (?, ?, {UTC_NOW} + {iv})",
        iv = interval("?", "DAY")
    )))
    .bind(post_id)
    .bind(hash_token(&raw))
    .bind(ttl_days)
    .execute(pool)
    .await?;
    Ok(Some(raw))
}

/// 글의 유효한 링크 목록(만료 임박 순)
pub async fn list(pool: &DbPool, post_id: i64) -> Result<Vec<PreviewToken>, sqlx::Error> {
    crate::framework::dialect::query_as::<PreviewToken>(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM preview_tokens WHERE post_id = ? AND expires_at > {UTC_NOW} \
         ORDER BY expires_at, id"
    )))
    .bind(post_id)
    .fetch_all(pool)
    .await
}

/// 폐기(행 삭제). 다른 글의 토큰은 지우지 않는다. 지웠으면 `true`.
pub async fn revoke(pool: &DbPool, post_id: i64, token_id: i64) -> Result<bool, sqlx::Error> {
    let done =
        crate::framework::dialect::query("DELETE FROM preview_tokens WHERE id = ? AND post_id = ?")
            .bind(token_id)
            .bind(post_id)
            .execute(pool)
            .await?;
    Ok(done.rows_affected() > 0)
}

/// 토큰 원문 → 글 id. 형식 불일치·없는 토큰·만료·폐기는 모두 `None`(구분해 알리지 않는다).
pub async fn resolve(pool: &DbPool, raw: &str) -> Result<Option<i64>, sqlx::Error> {
    if raw.len() != RAW_LEN {
        return Ok(None);
    }
    let row: Option<(i64,)> = crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT post_id FROM preview_tokens WHERE token_hash = ? AND expires_at > {UTC_NOW}"
    )))
    .bind(hash_token(raw))
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id,)| id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_whitelist() {
        assert_eq!(parse_ttl(Some("1")), 1);
        assert_eq!(parse_ttl(Some("30")), 30);
        assert_eq!(parse_ttl(Some("365")), DEFAULT_TTL_DAYS);
        assert_eq!(parse_ttl(Some("-1")), DEFAULT_TTL_DAYS);
        assert_eq!(parse_ttl(Some("x")), DEFAULT_TTL_DAYS);
        assert_eq!(parse_ttl(None), DEFAULT_TTL_DAYS);
    }
}
