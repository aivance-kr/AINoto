//! 회원가입·이메일 인증 도메인 로직 (TRD §5.1).
//! 토큰 원문은 메일에만 담고 DB 에는 SHA-256 해시(hex)만 저장한다. 24시간·1회용.

use crate::framework::db::DbPool;
use crate::framework::dialect::{utc_after, UTC_NOW};
use argon2::{
    password_hash::{
        rand_core::{OsRng, RngCore},
        PasswordHasher, SaltString,
    },
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use sha2::{Digest, Sha256};

/// 인증 토큰 유효 시간(시간)
pub const TOKEN_TTL_HOURS: u32 = 24;

#[derive(Debug, PartialEq, Eq)]
pub enum RegisterError {
    /// 이메일 중복 (사전 검증과 INSERT 사이의 경쟁 포함)
    EmailTaken,
    Internal,
}

/// 32바이트 난수를 URL-safe base64 로 만든다 (원문, 메일에만 사용).
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// 토큰 원문의 SHA-256 hex(64자). `email_tokens.token_hash` 에 저장되는 값.
pub fn hash_token(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// 이메일 앞뒤 공백 제거 + 소문자 (중복 검사·조회 기준)
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// `pending` 사용자를 만든다. 이메일 UNIQUE 위반은 `EmailTaken`.
pub async fn register_user(
    pool: &DbPool,
    email: &str,
    password_hash: &str,
    nickname: &str,
) -> Result<i64, RegisterError> {
    let res = crate::framework::dialect::insert_id(
        "INSERT INTO users (email, password_hash, nickname) VALUES (?, ?, ?)",
    )
    .bind(email)
    .bind(password_hash)
    .bind(nickname)
    .fetch(pool)
    .await;
    match res {
        Ok(r) => Ok(r as i64),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(RegisterError::EmailTaken),
        Err(e) => {
            tracing::error!(error = %e, "회원 INSERT 실패");
            Err(RegisterError::Internal)
        }
    }
}

/// 이전 미사용 인증 토큰을 무효화하고 새 토큰을 발급한다. 원문을 돌려준다(메일용).
pub async fn issue_verify_token(pool: &DbPool, user_id: i64) -> Result<String, sqlx::Error> {
    let raw = generate_token();
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE email_tokens SET used_at = {UTC_NOW} \
         WHERE user_id = ? AND kind = 'verify' AND used_at IS NULL"
    )))
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) \
         VALUES (?, 'verify', ?, {iv0})",
        iv0 = utc_after("?", "HOUR")
    )))
    .bind(user_id)
    .bind(hash_token(&raw))
    .bind(i64::from(TOKEN_TTL_HOURS))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(raw)
}

/// 토큰을 소비하고 사용자를 활성화한다. 만료·재사용·변조·이미 활성 계정이면 `false`.
/// 토큰 UPDATE 와 사용자 UPDATE 가 한 트랜잭션이라 동시 요청에도 한 번만 성공한다.
#[cfg(test)]
pub async fn verify_email(pool: &DbPool, raw: &str) -> Result<bool, sqlx::Error> {
    Ok(verify_email_user(pool, raw).await?.is_some())
}

/// `verify_email` 과 같지만 활성화된 사용자 id 를 돌려준다(이벤트 훅용, 이슈 #149).
pub async fn verify_email_user(pool: &DbPool, raw: &str) -> Result<Option<i64>, sqlx::Error> {
    // 형식 검사로 쓸데없는 DB 조회를 줄인다 (32바이트 → base64url 43자)
    if raw.len() != 43 {
        return Ok(None);
    }
    let hash = hash_token(raw);
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let used = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE email_tokens SET used_at = {UTC_NOW} \
         WHERE token_hash = ? AND kind = 'verify' AND used_at IS NULL AND expires_at > {UTC_NOW}"
    )))
    .bind(&hash)
    .execute(&mut *tx)
    .await?;
    if used.rows_affected() != 1 {
        return Ok(None);
    }
    let (user_id,): (i64,) = crate::framework::dialect::query_as(
        "SELECT user_id FROM email_tokens WHERE token_hash = ?",
    )
    .bind(&hash)
    .fetch_one(&mut *tx)
    .await?;
    let activated = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE users SET status = 'active', email_verified_at = {UTC_NOW} \
         WHERE id = ? AND status = 'pending'"
    )))
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    if activated.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(None);
    }
    tx.commit().await?;
    Ok(Some(user_id))
}

/// 재발송: 해당 이메일의 `pending` 사용자가 있으면 새 토큰 원문을, 없으면 `None`.
/// 호출자는 결과와 무관하게 같은 응답을 내야 한다(계정 존재 비노출).
pub async fn resend_token(pool: &DbPool, email: &str) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(i64,)> = crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM users WHERE {} AND status = 'pending'",
        crate::framework::dialect::eq_ci("email")
    )))
    .bind(email)
    .fetch_optional(pool)
    .await?;
    match row {
        Some((id,)) => issue_verify_token(pool, id).await.map(Some),
        None => Ok(None),
    }
}

/// 인증 메일 제목·본문. 링크 외 민감 정보는 담지 않는다.
pub fn verify_mail(base_url: &str, nickname: &str, raw: &str) -> (String, String) {
    let link = format!(
        "{}/verify-email?token={raw}",
        base_url.trim_end_matches('/')
    );
    (
        "[AINoto] 이메일 인증을 완료해 주세요".to_string(),
        format!(
            "{nickname}님, 가입을 환영합니다.\n\n아래 링크를 열어 이메일 인증을 완료해 주세요. \
             링크는 {TOKEN_TTL_HOURS}시간 동안 한 번만 사용할 수 있습니다.\n\n{link}\n\n\
             본인이 요청하지 않았다면 이 메일을 무시해 주세요."
        ),
    )
}
