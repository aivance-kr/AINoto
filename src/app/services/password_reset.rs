//! 비밀번호 찾기·재설정 도메인 로직 (TRD §5.3).
//! 토큰 원문은 메일에만 담고 DB 에는 SHA-256 해시만 저장한다. 1시간·1회용.

use super::db_compat::for_update;
use super::email_verification::{generate_token, hash_token};
use crate::framework::db::Db;
use crate::framework::db::DbPool;
use crate::framework::dialect::{utc_after, UTC_NOW};

/// 재설정 토큰 유효 시간(시간)
pub const RESET_TTL_HOURS: u32 = 1;

/// 토큰 원문 길이 (32바이트 → base64url 43자)
const TOKEN_LEN: usize = 43;

/// 재설정 대상 사용자 (DB 저장값)
#[derive(Debug, PartialEq, Eq)]
pub struct ResetTarget {
    pub id: i64,
    pub nickname: String,
    pub email: String,
}

/// 이전 미사용 재설정 토큰을 무효화하고 새 토큰을 발급한다. 원문을 돌려준다(메일용).
pub async fn issue_reset_token(pool: &DbPool, user_id: i64) -> Result<String, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let raw = issue_tx(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(raw)
}

/// 운영자가 대신 만드는 재설정 토큰. 활성 일반 회원이 아니면 `None`(발급하지 않음).
/// 회원 행을 잠근 채 역할 확인과 발급을 한 트랜잭션으로 처리해, 그 사이의 승격과 겹치지 않는다(#109).
pub async fn issue_member_reset_token(
    pool: &DbPool,
    user_id: i64,
) -> Result<Option<String>, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let row: Option<(String, String)> = crate::framework::dialect::query_as(concat!(
        "SELECT role, status FROM users WHERE id = ?",
        for_update!()
    ))
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if !row.is_some_and(|(role, status)| role == "member" && status == "active") {
        return Ok(None);
    }
    let raw = issue_tx(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(Some(raw))
}

async fn issue_tx(tx: &mut sqlx::Transaction<'_, Db>, user_id: i64) -> Result<String, sqlx::Error> {
    let raw = generate_token();
    invalidate_reset_tokens(tx, user_id).await?;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO email_tokens (user_id, kind, token_hash, expires_at) \
         VALUES (?, 'reset', ?, {iv0})",
        iv0 = utc_after("?", "HOUR")
    )))
    .bind(user_id)
    .bind(hash_token(&raw))
    .bind(i64::from(RESET_TTL_HOURS))
    .execute(&mut **tx)
    .await?;
    Ok(raw)
}

/// 남은 미사용 재설정 토큰을 무효화한다(커밋은 호출자).
pub async fn invalidate_reset_tokens(
    tx: &mut sqlx::Transaction<'_, Db>,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE email_tokens SET used_at = {UTC_NOW} \
         WHERE user_id = ? AND kind = 'reset' AND used_at IS NULL"
    )))
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// `active` 사용자를 이메일로 찾는다(토큰은 발급하지 않음).
/// 콜레이션상 같은 주소로 취급되는 변형도 같은 행에 매칭되므로, 제한 키는 이 결과의 `id` 로 잡는다.
pub async fn find_active(pool: &DbPool, email: &str) -> Result<Option<ResetTarget>, sqlx::Error> {
    let row: Option<(i64, String, String)> =
        crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, nickname, email FROM users WHERE {} AND status = 'active'",
            crate::framework::dialect::eq_ci("email")
        )))
        .bind(email)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(id, nickname, email)| ResetTarget {
        id,
        nickname,
        email,
    }))
}

/// 토큰이 지금 쓸 수 있는 상태인지 본다(소비하지 않음 — 메일 링크 스캐너가 토큰을 태우지 않도록 GET 에서 사용).
pub async fn token_usable(pool: &DbPool, raw: &str) -> Result<bool, sqlx::Error> {
    if raw.len() != TOKEN_LEN {
        return Ok(false);
    }
    let n: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM email_tokens WHERE token_hash = ? AND kind = 'reset' \
         AND used_at IS NULL AND expires_at > {UTC_NOW}"
    )))
    .bind(hash_token(raw))
    .fetch_one(pool)
    .await?;
    Ok(n == 1)
}

/// 토큰을 소비하고 비밀번호를 바꾼다. 만료·재사용·변조·비활성 계정이면 `false`.
/// 토큰·비밀번호·나머지 토큰 무효화가 한 트랜잭션이라 동시 요청에도 한 번만 성공한다.
/// `password_hash` 는 트랜잭션 밖에서 미리 만든 argon2 해시.
pub async fn reset_password(
    pool: &DbPool,
    raw: &str,
    password_hash: &str,
) -> Result<bool, sqlx::Error> {
    if raw.len() != TOKEN_LEN {
        return Ok(false);
    }
    let hash = hash_token(raw);
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    // 역할 변경과 같은 순서(회원 행 → 토큰)로 잠가 교착을 피한다. 토큰 상태는 잠근 뒤 UPDATE 로 판정한다
    let user_id: Option<i64> = crate::framework::dialect::query_scalar(concat!(
        "SELECT id FROM users WHERE id = \
         (SELECT user_id FROM email_tokens WHERE token_hash = ? AND kind = 'reset')",
        for_update!()
    ))
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(user_id) = user_id else {
        return Ok(false);
    };
    let used = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE email_tokens SET used_at = {UTC_NOW} \
         WHERE token_hash = ? AND kind = 'reset' AND used_at IS NULL AND expires_at > {UTC_NOW}"
    )))
    .bind(&hash)
    .execute(&mut *tx)
    .await?;
    if used.rows_affected() != 1 {
        return Ok(false);
    }
    let changed = crate::framework::dialect::query(
        "UPDATE users SET password_hash = ? WHERE id = ? AND status = 'active'",
    )
    .bind(password_hash)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() != 1 {
        tx.rollback().await?;
        return Ok(false);
    }
    invalidate_reset_tokens(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(true)
}

/// 재설정 메일 제목·본문. 링크 외 민감 정보는 담지 않는다.
/// 재설정 화면 주소. 토큰이 들어 있으므로 로그에 남기지 않는다.
pub fn reset_link(base_url: &str, raw: &str) -> String {
    format!(
        "{}/password/reset?token={raw}",
        base_url.trim_end_matches('/')
    )
}

pub fn reset_mail(base_url: &str, nickname: &str, raw: &str) -> (String, String) {
    let link = reset_link(base_url, raw);
    (
        "[AINoto] 비밀번호 재설정 안내".to_string(),
        format!(
            "{nickname}님, 비밀번호 재설정을 요청하셨습니다.\n\n아래 링크에서 새 비밀번호를 설정해 주세요. \
             링크는 {RESET_TTL_HOURS}시간 동안 한 번만 사용할 수 있습니다.\n\n{link}\n\n\
             본인이 요청하지 않았다면 이 메일을 무시해 주세요. 비밀번호는 바뀌지 않습니다."
        ),
    )
}
