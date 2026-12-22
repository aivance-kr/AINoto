//! 채팅 운영 (이슈 #41): 회원 차단 목록과 오래된 메시지 정리.

use crate::app::models::chat::ChatBan;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::site;
use crate::framework::db::DbPool;
use crate::framework::dialect;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

/// 설정이 없을 때 메시지를 보관하는 일수
pub const DEFAULT_RETENTION_DAYS: i64 = 90;
pub const MAX_RETENTION_DAYS: i64 = 3650;
/// 한 번에 지우는 행 수. 오래 잠가 대화 저장이 밀리지 않게 나눠 지운다.
const PURGE_BATCH: i64 = 1000;

// ── 차단 ──

#[derive(Debug, Serialize)]
pub struct BanItem {
    pub id: i64,
    pub user_id: i64,
    pub nickname: String,
    pub email: String,
    pub reason: String,
    pub expires_at: Option<String>,
    pub expired: bool,
    pub created_at: String,
}

type BanRow = (
    i64,
    i64,
    Option<String>,
    Option<String>,
    String,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
);

/// 최신순 목록과 전체 건수. 만료된 차단도 기록으로 보여준다.
pub async fn bans(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<BanItem>, i64), sqlx::Error> {
    let total = dialect::query_scalar::<i64>("SELECT COUNT(*) FROM chat_bans")
        .fetch_one(pool)
        .await?;
    let rows: Vec<BanRow> = dialect::query_as(
        "SELECT b.id, b.user_id, u.nickname, u.email, b.reason, b.expires_at, b.created_at \
         FROM chat_bans b LEFT JOIN users u ON u.id = b.user_id \
         ORDER BY b.id DESC LIMIT ? OFFSET ?",
    )
    .bind(i64::from(per_page))
    .bind(i64::from(page.saturating_sub(1)) * i64::from(per_page))
    .fetch_all(pool)
    .await?;
    let now = Utc::now();
    let time = |t| seoul_datetime(t, "%Y-%m-%d %H:%M");
    let items = rows
        .into_iter()
        .map(
            |(id, user_id, nickname, email, reason, expires_at, created_at)| BanItem {
                id,
                user_id,
                nickname: nickname.unwrap_or_default(),
                email: email.unwrap_or_default(),
                reason,
                expires_at: expires_at.map(time),
                expired: expires_at.is_some_and(|t| t <= now),
                created_at: time(created_at),
            },
        )
        .collect();
    Ok((items, total))
}

/// 회원 번호 또는 이메일로 찾은 (번호, 역할). 탈퇴한 회원은 없는 것으로 본다.
pub async fn find_member(pool: &DbPool, who: &str) -> Result<Option<(i64, String)>, sqlx::Error> {
    if let Ok(id) = who.parse::<i64>() {
        return dialect::query_as(
            "SELECT id, role FROM users WHERE id = ? AND status <> 'withdrawn'",
        )
        .bind(id)
        .fetch_optional(pool)
        .await;
    }
    dialect::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, role FROM users WHERE {} AND status <> 'withdrawn'",
        dialect::eq_ci("email")
    )))
    .bind(who)
    .fetch_optional(pool)
    .await
}

/// 차단한다. 유효한 차단이 이미 있으면 새 내용으로 바꾼다(만료된 행은 기록으로 남는다).
pub async fn ban(
    pool: &DbPool,
    user_id: i64,
    reason: &str,
    expires_at: Option<DateTime<Utc>>,
    created_by: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    dialect::query(
        "DELETE FROM chat_bans WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
    )
    .bind(user_id)
    .bind(Utc::now())
    .execute(&mut *tx)
    .await?;
    dialect::query(
        "INSERT INTO chat_bans (user_id, reason, expires_at, created_by) VALUES (?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(reason)
    .bind(expires_at)
    .bind(created_by)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// 해제한다. 동시에 두 번 차단해 유효한 행이 여럿이어도 한 번에 풀린다.
/// 만료된 행이면 그 기록만 지운다. 없는 항목이면 false.
pub async fn unban(pool: &DbPool, ban_id: i64) -> Result<bool, sqlx::Error> {
    let found: Option<ChatBan> = dialect::query_as("SELECT * FROM chat_bans WHERE id = ?")
        .bind(ban_id)
        .fetch_optional(pool)
        .await?;
    let Some(ban) = found else {
        return Ok(false);
    };
    let now = Utc::now();
    if ban.expires_at.is_some_and(|t| t <= now) {
        dialect::query("DELETE FROM chat_bans WHERE id = ?")
            .bind(ban_id)
            .execute(pool)
            .await?;
    } else {
        dialect::query(
            "DELETE FROM chat_bans WHERE user_id = ? AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(ban.user_id)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(true)
}

// ── 보존 기간 ──

/// 보존 일수. 설정이 없으면 기본값, 0 은 무기한, 알아볼 수 없는 값이면 `None`.
/// 화면용 스냅샷은 비어 있을 수 있어(지우면 되돌릴 수 없다) DB 에서 바로 읽는다.
pub async fn retention_days(pool: &DbPool) -> Result<Option<i64>, sqlx::Error> {
    let raw: Option<String> =
        dialect::query_scalar("SELECT value FROM site_settings WHERE setting_key = ?")
            .bind(site::KEY_CHAT_RETENTION)
            .fetch_optional(pool)
            .await?;
    Ok(match raw {
        None => Some(DEFAULT_RETENTION_DAYS),
        Some(v) => parse_retention(&v),
    })
}

pub fn parse_retention(raw: &str) -> Option<i64> {
    let days = raw.trim().parse().ok()?;
    (0..=MAX_RETENTION_DAYS).contains(&days).then_some(days)
}

/// 보존 기간이 지난 메시지를 지운다(멱등). 무기한이거나 설정값이 잘못됐으면 지우지 않는다.
pub async fn purge_old(pool: &DbPool) -> Result<u64, sqlx::Error> {
    match retention_days(pool).await? {
        Some(0) => Ok(0),
        Some(days) => purge_before(pool, Utc::now() - Duration::days(days), PURGE_BATCH).await,
        None => {
            tracing::warn!("채팅 보존 기간 설정값이 잘못돼 정리를 건너뜁니다");
            Ok(0)
        }
    }
}

/// `cutoff` 보다 오래된 메시지를 `batch` 건씩 지운다.
pub async fn purge_before(
    pool: &DbPool,
    cutoff: DateTime<Utc>,
    batch: i64,
) -> Result<u64, sqlx::Error> {
    let (mut after, mut deleted) = (0_i64, 0);
    loop {
        // 지울 범위를 잠금 없이 먼저 구해 삭제가 최근 행을 건드리지 않게 한다
        let upto: Option<i64> = dialect::query_scalar(
            "SELECT MAX(id) FROM (SELECT id FROM chat_messages \
             WHERE id > ? AND created_at < ? ORDER BY id LIMIT ?) AS old",
        )
        .bind(after)
        .bind(cutoff)
        .bind(batch)
        .fetch_one(pool)
        .await?;
        let Some(upto) = upto else {
            return Ok(deleted);
        };
        deleted +=
            dialect::query("DELETE FROM chat_messages WHERE id > ? AND id <= ? AND created_at < ?")
                .bind(after)
                .bind(upto)
                .bind(cutoff)
                .execute(pool)
                .await?
                .rows_affected();
        after = upto;
    }
}
