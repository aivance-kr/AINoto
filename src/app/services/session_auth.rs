//! 로그인 세션 저장·확인.
//! 세션에 계정 ID 와 함께 비밀번호 해시의 지문을 저장하고 요청마다 DB 와 비교한다.
//! 비밀번호가 변경·재설정되면 지문이 달라져, 그 전에 만든 다른 세션은 모두 로그아웃된다.

use super::policy::{viewer_from_row, Viewer};
use crate::framework::core::{AppError, AppSession};
use crate::framework::db::DbPool;
use sha2::{Digest, Sha256};

/// 세션에 담는 로그인 종류. 서로 권한이 섞이지 않게 키를 분리한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// 사용자 로그인
    User,
    /// `/admin` 로그인
    Admin,
    /// `/login` 에서 비밀번호만 통과하고 2단계 인증을 기다리는 운영자
    PendingUser,
    /// `/admin/login` 에서 비밀번호만 통과하고 2단계 인증을 기다리는 운영자
    PendingAdmin,
}

impl Slot {
    fn id_key(self) -> &'static str {
        match self {
            Slot::User => "user_id",
            Slot::Admin => "admin_id",
            Slot::PendingUser => "totp_pending_user_id",
            Slot::PendingAdmin => "totp_pending_admin_id",
        }
    }

    fn stamp_key(self) -> &'static str {
        match self {
            Slot::User => "user_stamp",
            Slot::Admin => "admin_stamp",
            Slot::PendingUser => "totp_pending_user_stamp",
            Slot::PendingAdmin => "totp_pending_admin_stamp",
        }
    }
}

/// 비밀번호 해시의 지문. 세션 저장소에 해시 원본을 남기지 않으려고 한 번 더 해시한다.
fn stamp(password_hash: &str) -> String {
    Sha256::digest(format!("session-stamp:{password_hash}"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 세션에 저장된 비밀번호 지문. 세션 없이 이어지는 웹소켓이 들고 다니며 비교한다.
pub async fn saved_stamp(session: &AppSession, slot: Slot) -> Option<String> {
    session.get::<String>(slot.stamp_key()).await
}

/// 지문이 지금 비밀번호 해시와 맞는가
pub fn stamp_matches(password_hash: &str, saved: &str) -> bool {
    stamp(password_hash) == saved
}

/// 로그인 상태를 저장한다. `password_hash` 는 방금 인증에 쓴 DB 값이어야 한다.
/// 세션 ID 재발급(`regenerate`)은 호출하는 쪽에서 먼저 한다.
pub async fn store(
    session: &AppSession,
    slot: Slot,
    id: i64,
    password_hash: &str,
) -> Result<(), AppError> {
    session.set(slot.stamp_key(), stamp(password_hash)).await?;
    session.set(slot.id_key(), id).await
}

pub async fn clear(session: &AppSession, slot: Slot) -> Result<(), AppError> {
    session.remove(slot.id_key()).await?;
    session.remove(slot.stamp_key()).await
}

/// 세션의 계정을 DB 로 확인한다. 세션이 없거나, 계정이 활성 상태가 아니거나,
/// 지문이 없거나 다르면 Guest.
pub async fn check(pool: &DbPool, session: &AppSession, slot: Slot) -> Result<Viewer, sqlx::Error> {
    let Some(id) = session.get::<i64>(slot.id_key()).await else {
        return Ok(Viewer::Guest);
    };
    let Some(saved) = session.get::<String>(slot.stamp_key()).await else {
        return Ok(Viewer::Guest);
    };
    let row: Option<(String, String, String)> = crate::framework::dialect::query_as(
        "SELECT role, status, password_hash FROM users WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((role, status, hash)) if stamp(&hash) == saved => viewer_from_row(id, &role, &status),
        _ => Viewer::Guest,
    })
}

/// `check` 와 같지만 DB 오류도 Guest 로 본다(fail-closed).
pub async fn check_or_guest(pool: &DbPool, session: &AppSession, slot: Slot) -> Viewer {
    check(pool, session, slot).await.unwrap_or_else(|e| {
        tracing::error!(error = %e, "세션 계정 조회 실패 → Guest");
        Viewer::Guest
    })
}
