//! 관리자 활동 로그 (이슈 #123). 쓰기 요청의 메서드·경로만 남긴다.
//! 요청 본문·쿼리스트링·헤더·쿠키·원문 IP 는 저장하지 않는다.

use crate::app::models::admin_log::AdminLog;
use crate::app::services::board_search::seoul_datetime;
use crate::framework::db::DbPool;
use crate::framework::dialect::interval;
use serde::Serialize;

/// `admin_logs.path` 컬럼 길이. 긴 경로 때문에 기록이 빠지지 않도록 잘라 넣는다.
const MAX_PATH_CHARS: usize = 500;

#[derive(Debug, Serialize)]
pub struct AdminLogItem {
    pub id: i64,
    pub admin_id: i64,
    pub admin_email: String,
    pub method: String,
    pub path: String,
    pub created_at: String,
}

pub async fn record(
    pool: &DbPool,
    admin_id: i64,
    admin_email: &str,
    method: &str,
    path: &str,
    ip_hash: &str,
) -> Result<(), sqlx::Error> {
    let path: String = path.chars().take(MAX_PATH_CHARS).collect();
    crate::framework::dialect::query(
        "INSERT INTO admin_logs (admin_id, admin_email, method, path, ip_hash) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(admin_id)
    .bind(admin_email)
    .bind(method)
    .bind(path)
    .bind(ip_hash)
    .execute(pool)
    .await?;
    Ok(())
}

/// 6개월 지난 로그 삭제(멱등). 삭제 건수를 돌려준다.
pub async fn purge_old(pool: &DbPool) -> Result<u64, sqlx::Error> {
    Ok(
        crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM admin_logs WHERE created_at < (NOW() - {iv0})",
            iv0 = interval("6", "MONTH")
        )))
        .execute(pool)
        .await?
        .rows_affected(),
    )
}

/// 최신순 목록과 전체 건수.
pub async fn list(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<AdminLogItem>, i64), sqlx::Error> {
    let total = crate::framework::dialect::query_scalar::<i64>("SELECT COUNT(*) FROM admin_logs")
        .fetch_one(pool)
        .await?;
    let rows = crate::framework::dialect::query_as::<AdminLog>(
        "SELECT id, admin_id, admin_email, method, path, created_at FROM admin_logs \
         ORDER BY id DESC LIMIT ? OFFSET ?",
    )
    .bind(i64::from(per_page))
    .bind(i64::from(page.saturating_sub(1)) * i64::from(per_page))
    .fetch_all(pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|r| AdminLogItem {
            id: r.id,
            admin_id: r.admin_id,
            admin_email: r.admin_email,
            method: r.method,
            path: r.path,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}
