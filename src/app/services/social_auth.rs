//! 소셜 로그인 가입·연동 판정(#145, spec §5.2·§5.9).
//! 연동 기준은 `(provider, provider_user_id)`. 같은 이메일 자동 연동은 제공자가 이메일을 검증했기 때문에만 허용한다.
//! 운영자(`admin`) 계정은 어떤 경로로도 연동·로그인하지 않는다.

use super::email_verification as ev;
use super::social_config::Provider;
use super::social_profile::SocialProfile;
use crate::app::services::db_compat::for_update;
use crate::framework::db::{Db, DbPool};
use crate::framework::dialect::{eq_ci, insert_id, query, query_as, query_scalar, UTC_NOW};
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginOutcome {
    LoggedIn {
        user_id: i64,
        /// 이번 로그인으로 회원이 새로 만들어졌다(기존 회원 로그인·연동이면 `false`)
        created: bool,
    },
    /// 운영자 계정·탈퇴 상태 등 공통 실패(원인은 사용자에게 노출하지 않는다)
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkResult {
    Linked,
    /// 그 제공자 계정이 다른 회원에게 이미 연동됨
    AlreadyLinkedToOther,
    /// 이 회원이 같은 제공자의 다른 계정을 이미 연동함
    AlreadyHaveProvider,
    /// 운영자 계정이거나 active 가 아닌 회원(연동 불가)
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlinkResult {
    Unlinked,
    NotLinked,
    /// 마지막 연동이고 비밀번호가 없어 로그인 수단이 사라짐
    LastLoginMethod,
}

/// 한 번의 판정 결과. `Retry` 는 UNIQUE 위반(동시 요청 경쟁)으로 처음부터 다시 판정해야 함을 뜻한다.
enum Attempt {
    Done(LoginOutcome),
    Retry,
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.is_unique_violation())
}

/// 소셜 로그인 판정(spec §5.2 1~3). UNIQUE 위반 경쟁은 처음부터 한 번 재판정하고, 그래도 경쟁이면 거부한다.
pub async fn resolve_login(
    pool: &DbPool,
    p: Provider,
    profile: &SocialProfile,
) -> Result<LoginOutcome, sqlx::Error> {
    for _ in 0..2 {
        if let Attempt::Done(o) = resolve_once(pool, p, profile).await? {
            return Ok(o);
        }
    }
    tracing::warn!(provider = p.slug(), "소셜 로그인 판정 경쟁 재시도 초과");
    Ok(LoginOutcome::Rejected)
}

async fn resolve_once(
    pool: &DbPool,
    p: Provider,
    profile: &SocialProfile,
) -> Result<Attempt, sqlx::Error> {
    // 1. 연동 행이 있으면 그 사용자(이메일이 바뀌어도 제공자 사용자 ID 기준)
    let linked: Option<(i64, String, String)> = query_as(
        "SELECT u.id, u.role, u.status FROM social_accounts s JOIN users u ON u.id = s.user_id \
         WHERE s.provider = ? AND s.provider_user_id = ?",
    )
    .bind(p.slug())
    .bind(&profile.provider_user_id)
    .fetch_optional(pool)
    .await?;
    if let Some((id, role, status)) = linked {
        return Ok(Attempt::Done(if role == "member" && status == "active" {
            LoginOutcome::LoggedIn {
                user_id: id,
                created: false,
            }
        } else {
            LoginOutcome::Rejected
        }));
    }

    let email = ev::normalize_email(&profile.email);
    let existing: Option<(i64,)> = query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM users WHERE {}",
        eq_ci("email")
    )))
    .bind(&email)
    .fetch_optional(pool)
    .await?;

    match existing {
        // 2. 같은 이메일의 기존 회원
        Some((uid,)) => link_existing(pool, uid, p, profile).await,
        // 3. 신규 회원
        None => create_user(pool, p, profile, &email).await,
    }
}

/// 같은 이메일의 기존 회원에 연동한다. 사용자 행을 잠가 인증·탈퇴와 겹치지 않게 한다.
async fn link_existing(
    pool: &DbPool,
    uid: i64,
    p: Provider,
    profile: &SocialProfile,
) -> Result<Attempt, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let row: Option<(String, String, String, Option<DateTime<Utc>>)> = query_as(concat!(
        "SELECT email, role, status, email_verified_at FROM users WHERE id = ?",
        for_update!()
    ))
    .bind(uid)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((stored_email, role, status, verified_at)) = row else {
        // 판정 사이에 사라졌다 → 처음부터 다시
        tx.rollback().await?;
        return Ok(Attempt::Retry);
    };
    // DB 의 대소문자 무시 비교(MySQL _ci 콜레이션)는 악센트·유사 문자도 같게 볼 수 있다.
    // 자동 연동은 정규화한 이메일이 바이트 단위로 같을 때만 허용한다(계정 탈취 방지).
    if ev::normalize_email(&stored_email) != ev::normalize_email(&profile.email) {
        tx.rollback().await?;
        tracing::warn!(
            provider = p.slug(),
            "소셜 로그인 거부: 이메일 정확 비교 불일치"
        );
        return Ok(Attempt::Done(LoginOutcome::Rejected));
    }
    if role != "member" || (status != "active" && status != "pending") {
        tx.rollback().await?;
        return Ok(Attempt::Done(LoginOutcome::Rejected));
    }
    // 운영자 승인만 받은 계정은 이메일 주인이 만든 것인지 알 수 없다. 자동 연동하면 남의 이메일로
    // 먼저 가입한 사람이 주인의 계정에 함께 들어올 수 있으므로 거부한다(로그인 후 직접 연동은 가능).
    if status == "active" && verified_at.is_none() {
        tx.rollback().await?;
        tracing::warn!(
            provider = p.slug(),
            "소셜 로그인 거부: 이메일 인증이 안 된 기존 계정"
        );
        return Ok(Attempt::Done(LoginOutcome::Rejected));
    }
    if status == "pending" {
        // 미인증 선점 계정: 활성화 + 선점자 비밀번호·닉네임 무효화 + 인증 토큰 삭제(한 트랜잭션)
        query(sqlx::AssertSqlSafe(format!(
            "UPDATE users SET status = 'active', password_hash = '', nickname = ?, \
             email_verified_at = {UTC_NOW} WHERE id = ?"
        )))
        .bind(&profile.nickname)
        .bind(uid)
        .execute(&mut *tx)
        .await?;
        query("DELETE FROM email_tokens WHERE user_id = ?")
            .bind(uid)
            .execute(&mut *tx)
            .await?;
    }
    match insert_link(&mut tx, uid, p, profile).await {
        Ok(()) => {}
        Err(e) if is_unique_violation(&e) => {
            tx.rollback().await?;
            // 그 제공자 계정이 방금 연동됐다면 경쟁 → 재판정
            if provider_account_exists(pool, p, profile).await? {
                return Ok(Attempt::Retry);
            }
            // 이 회원이 같은 제공자의 다른 계정을 이미 연동함 → 덮어쓰지 않고 거부
            tracing::warn!(
                provider = p.slug(),
                "소셜 로그인 거부: 같은 제공자의 다른 계정이 이미 연동됨"
            );
            return Ok(Attempt::Done(LoginOutcome::Rejected));
        }
        Err(e) => return Err(e),
    }
    tx.commit().await?;
    Ok(Attempt::Done(LoginOutcome::LoggedIn {
        user_id: uid,
        created: false,
    }))
}

/// 신규 active 회원(비밀번호 없음, 이메일 인증됨)과 연동 행을 한 트랜잭션으로 만든다.
async fn create_user(
    pool: &DbPool,
    p: Provider,
    profile: &SocialProfile,
    email: &str,
) -> Result<Attempt, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let res = insert_id(sqlx::AssertSqlSafe(format!(
        "INSERT INTO users (email, password_hash, nickname, status, email_verified_at) \
         VALUES (?, '', ?, 'active', {UTC_NOW})"
    )))
    .bind(email)
    .bind(&profile.nickname)
    .fetch(&mut *tx)
    .await;
    let uid = match res {
        Ok(id) => id as i64,
        // 이메일 UNIQUE 위반(경쟁 또는 콜레이션상 같은 이메일) → 재판정. 재판정은 기존 회원 경로의
        // 정확 비교를 거치므로 다른 이메일의 계정에 연동되지 않고, 끝내 충돌하면 Rejected 다.
        Err(e) if is_unique_violation(&e) => {
            tx.rollback().await?;
            return Ok(Attempt::Retry);
        }
        Err(e) => return Err(e),
    };
    match insert_link(&mut tx, uid, p, profile).await {
        Ok(()) => {}
        Err(e) if is_unique_violation(&e) => {
            tx.rollback().await?;
            return Ok(Attempt::Retry);
        }
        Err(e) => return Err(e),
    }
    tx.commit().await?;
    Ok(Attempt::Done(LoginOutcome::LoggedIn {
        user_id: uid,
        created: true,
    }))
}

async fn provider_account_exists(
    pool: &DbPool,
    p: Provider,
    profile: &SocialProfile,
) -> Result<bool, sqlx::Error> {
    let n: i64 = query_scalar(
        "SELECT COUNT(*) FROM social_accounts WHERE provider = ? AND provider_user_id = ?",
    )
    .bind(p.slug())
    .bind(&profile.provider_user_id)
    .fetch_one(pool)
    .await?;
    Ok(n > 0)
}

async fn insert_link(
    tx: &mut sqlx::Transaction<'_, Db>,
    uid: i64,
    p: Provider,
    profile: &SocialProfile,
) -> Result<(), sqlx::Error> {
    query(
        "INSERT INTO social_accounts (user_id, provider, provider_user_id, provider_email) \
         VALUES (?, ?, ?, ?)",
    )
    .bind(uid)
    .bind(p.slug())
    .bind(&profile.provider_user_id)
    .bind(ev::normalize_email(&profile.email))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// 로그인한 회원의 추가 연동. 프로필 이메일은 회원 이메일과 달라도 된다.
pub async fn link_account(
    pool: &DbPool,
    user_id: i64,
    p: Provider,
    profile: &SocialProfile,
) -> Result<LinkResult, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let row: Option<(String, String)> = query_as(concat!(
        "SELECT role, status FROM users WHERE id = ?",
        for_update!()
    ))
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if !matches!(row, Some((ref role, ref status)) if role == "member" && status == "active") {
        tx.rollback().await?;
        return Ok(LinkResult::Rejected);
    }
    let result = match insert_link(&mut tx, user_id, p, profile).await {
        Ok(()) => {
            tx.commit().await?;
            return Ok(LinkResult::Linked);
        }
        Err(e) if is_unique_violation(&e) => {
            tx.rollback().await?;
            classify_conflict(pool, user_id, p, profile).await?
        }
        Err(e) => return Err(e),
    };
    Ok(result)
}

/// 연동 INSERT 의 UNIQUE 위반 원인을 가린다.
async fn classify_conflict(
    pool: &DbPool,
    user_id: i64,
    p: Provider,
    profile: &SocialProfile,
) -> Result<LinkResult, sqlx::Error> {
    let owner: Option<i64> = query_scalar(
        "SELECT user_id FROM social_accounts WHERE provider = ? AND provider_user_id = ?",
    )
    .bind(p.slug())
    .bind(&profile.provider_user_id)
    .fetch_optional(pool)
    .await?;
    Ok(match owner {
        Some(o) if o != user_id => LinkResult::AlreadyLinkedToOther,
        // 같은 계정이 이미 이 회원에게 연동됨 → 결과적으로 연동 상태
        Some(_) => LinkResult::Linked,
        None => LinkResult::AlreadyHaveProvider,
    })
}

/// 연동 해제(spec §5.9). 연동이 1개뿐이고 비밀번호가 없으면 거부한다.
pub async fn unlink_account(
    pool: &DbPool,
    user_id: i64,
    p: Provider,
) -> Result<UnlinkResult, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    // 사용자 행을 잠가 동시 해제 두 건이 모두 통과하지 않게 한다
    let hash: Option<String> = query_scalar(concat!(
        "SELECT password_hash FROM users WHERE id = ?",
        for_update!()
    ))
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(hash) = hash else {
        tx.rollback().await?;
        return Ok(UnlinkResult::NotLinked);
    };
    let providers: Vec<(String,)> =
        query_as("SELECT provider FROM social_accounts WHERE user_id = ?")
            .bind(user_id)
            .fetch_all(&mut *tx)
            .await?;
    if !providers.iter().any(|(s,)| s == p.slug()) {
        tx.rollback().await?;
        return Ok(UnlinkResult::NotLinked);
    }
    if providers.len() == 1 && hash.is_empty() {
        tx.rollback().await?;
        return Ok(UnlinkResult::LastLoginMethod);
    }
    query("DELETE FROM social_accounts WHERE user_id = ? AND provider = ?")
        .bind(user_id)
        .bind(p.slug())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(UnlinkResult::Unlinked)
}

/// 회원이 연동한 제공자 slug 목록(연동 순).
pub async fn linked_providers(pool: &DbPool, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    let rows: Vec<(String,)> =
        query_as("SELECT provider FROM social_accounts WHERE user_id = ? ORDER BY id")
            .bind(user_id)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(s,)| s).collect())
}
