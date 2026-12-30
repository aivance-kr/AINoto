//! 운영자 회원 관리: 목록 검색·수정·강제 탈퇴 (PRD A-04~A-06). HTTP 에 의존하지 않는다.
//! 마지막 활성 운영자 보호는 대상 행과 운영자 행을 `FOR UPDATE` 로 잠근 한 트랜잭션에서 판정한다.

use crate::app::services::account::withdraw_user_tx;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::{escape_like, ListQuery};
use crate::app::services::db_compat::for_update;
use crate::app::services::mailer;
use crate::framework::db::Db;
use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 회원 목록 검색 대상: `all`(이메일+닉네임) | `email` | `nickname`
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("email") => "email",
        Some("nickname") => "nickname",
        _ => "all",
    }
}

#[derive(FromRow)]
struct Row {
    id: i64,
    email: String,
    nickname: String,
    role: String,
    status: String,
    created_at: DateTime<Utc>,
}

/// 템플릿에 넘기는 목록 항목 (날짜는 Asia/Seoul 문자열)
#[derive(Debug, Serialize)]
pub struct MemberItem {
    pub id: i64,
    pub email: String,
    pub nickname: String,
    pub role: String,
    pub status: String,
    pub created_at: String,
}

/// (WHERE 절 조각, 바인딩할 LIKE 패턴 개수)
fn filter(q: &ListQuery) -> (&'static str, usize) {
    if !q.has_search() {
        return ("", 0);
    }
    match q.field {
        "email" => (" WHERE lower(email) LIKE lower(?) ESCAPE '!'", 1),
        "nickname" => (" WHERE lower(nickname) LIKE lower(?) ESCAPE '!'", 1),
        _ => (
            " WHERE (lower(email) LIKE lower(?) ESCAPE '!' OR lower(nickname) LIKE lower(?) ESCAPE '!')",
            2,
        ),
    }
}

/// 한 페이지 분량과 전체 건수(탈퇴 회원 포함). 최신 가입 순.
pub async fn list(
    pool: &DbPool,
    q: &ListQuery,
    per_page: u32,
) -> Result<(Vec<MemberItem>, i64), sqlx::Error> {
    let (cond, n) = filter(q);
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) FROM users{cond}");
    let mut cq =
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str()));
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let sql = format!(
        "SELECT id, email, nickname, role, status, created_at FROM users{cond} \
         ORDER BY id DESC LIMIT ? OFFSET ?"
    );
    let mut rq = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()));
    for _ in 0..n {
        rq = rq.bind(&pattern);
    }
    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let rows = rq
        .bind(i64::from(per_page))
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
    let items = rows
        .into_iter()
        .map(|r| MemberItem {
            id: r.id,
            email: r.email,
            nickname: r.nickname,
            role: r.role,
            status: r.status,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    NotFound,
    /// 탈퇴한 회원은 수정할 수 없다
    Withdrawn,
    /// 마지막 활성 운영자의 강등·비활성·탈퇴
    LastAdmin,
}

/// 대상이 활성 운영자이고 다른 활성 운영자가 없으면 `true`(잠금 포함).
async fn is_last_active_admin(
    tx: &mut sqlx::Transaction<'_, Db>,
    user_id: i64,
    role: &str,
    status: &str,
) -> Result<bool, sqlx::Error> {
    if role != "admin" || status != "active" {
        return Ok(false);
    }
    let other: Option<i64> = crate::framework::dialect::query_scalar(concat!(
        "SELECT id FROM users WHERE role = 'admin' AND status = 'active' AND id <> ? \
         LIMIT 1",
        for_update!()
    ))
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(other.is_none())
}

/// 대상 행을 잠그고 (role, status) 를 읽는다.
async fn lock_target(
    tx: &mut sqlx::Transaction<'_, Db>,
    user_id: i64,
) -> Result<Option<(String, String)>, sqlx::Error> {
    crate::framework::dialect::query_as(concat!(
        "SELECT role, status FROM users WHERE id = ?",
        for_update!()
    ))
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
}

/// 닉네임·역할·상태를 수정한다. 값 검증(`role`∈member|admin, `status`∈pending|active)은 호출자 몫.
/// 대기→활성 전환 시 이메일 인증 시각이 비어 있으면 지금으로 채운다. 메일이 없는 설치의 승인은
/// 이메일 소유를 확인한 것이 아니므로 비워 둔다(소셜 로그인이 그 계정에 자동 연동하지 않게 한다).
pub async fn update(
    pool: &DbPool,
    user_id: i64,
    nickname: &str,
    role: &str,
    status: &str,
) -> Result<Outcome, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let Some((cur_role, cur_status)) = lock_target(&mut tx, user_id).await? else {
        return Ok(Outcome::NotFound);
    };
    if cur_status == "withdrawn" {
        return Ok(Outcome::Withdrawn);
    }
    let stays_active_admin = role == "admin" && status == "active";
    if !stays_active_admin && is_last_active_admin(&mut tx, user_id, &cur_role, &cur_status).await?
    {
        return Ok(Outcome::LastAdmin);
    }
    let verifies_email = cur_status == "pending" && status == "active" && !mailer::is_offline();
    crate::framework::dialect::query(
        sqlx::AssertSqlSafe(format!("UPDATE users SET nickname = ?, role = ?, status = ?, \
         email_verified_at = CASE WHEN ? = 1 THEN COALESCE(email_verified_at, {UTC_NOW}) ELSE email_verified_at END \
         WHERE id = ?")),
    )
    .bind(nickname)
    .bind(role)
    .bind(status)
    .bind(i32::from(verifies_email))
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}

/// 강제 탈퇴: #73 의 익명화(`withdraw_user_tx`)를 재사용한다.
pub async fn force_withdraw(pool: &DbPool, user_id: i64) -> Result<Outcome, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let Some((role, status)) = lock_target(&mut tx, user_id).await? else {
        return Ok(Outcome::NotFound);
    };
    if status == "withdrawn" {
        return Ok(Outcome::Withdrawn);
    }
    if is_last_active_admin(&mut tx, user_id, &role, &status).await? {
        return Ok(Outcome::LastAdmin);
    }
    withdraw_user_tx(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(Outcome::Done)
}
