//! 계정 관리: 닉네임 수정·비밀번호 변경·탈퇴 (PRD M-05·M-06, TRD §3).
//! HTTP 에 의존하지 않아 운영자 강제 탈퇴(A-06)가 `withdraw_user` 를 그대로 재사용한다.

use crate::framework::db::Db;
use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;

/// 탈퇴 회원 닉네임(익명화 값)
pub const WITHDRAWN_NICKNAME: &str = "탈퇴한 회원";

/// 닉네임을 바꾼다. 활성 계정만 대상이며 변경됐으면 `true`.
pub async fn update_nickname(
    pool: &DbPool,
    user_id: i64,
    nickname: &str,
) -> Result<bool, sqlx::Error> {
    let r = crate::framework::dialect::query(
        "UPDATE users SET nickname = ? WHERE id = ? AND status = 'active'",
    )
    .bind(nickname)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// 비밀번호 해시를 교체한다(검증·해시는 호출자 몫). 활성 계정만 대상.
pub async fn set_password_hash(
    pool: &DbPool,
    user_id: i64,
    hash: &str,
) -> Result<bool, sqlx::Error> {
    let r = crate::framework::dialect::query(
        "UPDATE users SET password_hash = ? WHERE id = ? AND status = 'active'",
    )
    .bind(hash)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// 회원을 탈퇴 처리한다: 행은 남기고 이메일·닉네임을 익명화, 비밀번호 해시를 비우며,
/// 미사용 이메일 토큰·소셜 연동을 폐기한다(한 트랜잭션). 글·댓글은 user_id 로 그대로 남는다.
/// 이미 탈퇴했거나 없는 회원이면 `false`(멱등). 세션 파기는 호출자 몫이며,
/// 남은 세션은 `AuthFilter` 가 다음 요청에서 상태를 재확인해 거부한다.
pub async fn withdraw_user(pool: &DbPool, user_id: i64) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let done = withdraw_user_tx(&mut tx, user_id).await?;
    if done {
        tx.commit().await?;
    }
    Ok(done)
}

/// `withdraw_user` 의 트랜잭션 버전(커밋은 호출자). 운영자 강제 탈퇴가 마지막 운영자 검사와 한 트랜잭션으로 묶을 때 쓴다.
pub async fn withdraw_user_tx(
    tx: &mut sqlx::Transaction<'_, Db>,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    let r = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE users SET status = 'withdrawn', email = CONCAT('withdrawn-', id, '@invalid'), \
         nickname = ?, password_hash = '', withdrawn_at = {UTC_NOW} \
         WHERE id = ? AND status <> 'withdrawn'"
    )))
    .bind(WITHDRAWN_NICKNAME)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    crate::framework::dialect::query("DELETE FROM email_tokens WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    crate::framework::dialect::query("DELETE FROM social_accounts WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}
