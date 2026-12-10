//! IP 차단 (이슈 #125). 수동 차단(무기한)과 스캐너·404 반복 자동 차단(24시간).
//! 차단 목록은 캐시(60초)에 올려 두고 전역 필터가 요청마다 본다.

use crate::app::models::blocked_ip::BlockedIp;
use crate::app::services::board_search::seoul_datetime;
use crate::framework::cache::Cache;
use crate::framework::db::DbPool;
use crate::framework::dialect::{insert_ignore, interval, query, query_as, query_scalar, UTC_NOW};
use serde::Serialize;

/// 차단 IP 목록 캐시 키·TTL. 목록이 바뀌면 키를 지운다(자동 차단·수동 추가/해제).
pub const CACHE_KEY: &str = "blocked_ips";
const CACHE_TTL_SECS: u64 = 60;
/// 자동 차단 기간(시간)
pub const AUTO_BLOCK_HOURS: i64 = 24;
/// 404 누적 창(초)과 차단 임계값
const NOT_FOUND_WINDOW_SECS: u64 = 3600;
const NOT_FOUND_LIMIT: i64 = 3;

/// 첫 번째 경로 세그먼트가 이 값이면 스캐너로 본다(정상 게시판은 `/b/<slug>` 라 첫 세그먼트가 `b`).
const SCANNER_FIRST_SEGMENTS: &[&str] = &[
    "wp-login.php",
    "wp-login",
    "wp-admin",
    "xmlrpc.php",
    "phpmyadmin",
    "adminer.php",
    "boaform",
    "cgi-bin",
];
/// 어느 위치에 있어도 스캐너로 보는 세그먼트
const SCANNER_ANY_SEGMENTS: &[&str] = &[".env", ".git", ".svn", ".ds_store"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Manual,
    Scanner,
    NotFound,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Manual => "manual",
            Reason::Scanner => "scanner",
            Reason::NotFound => "not_found",
        }
    }
}

/// 요청 경로(쿼리스트링 제외)가 스캐너 탐색 경로인지.
pub fn is_scanner_path(path: &str) -> bool {
    let mut segs = path.split('/').filter(|s| !s.is_empty());
    let first_hit = segs.next().is_some_and(|s| {
        SCANNER_FIRST_SEGMENTS
            .iter()
            .any(|x| s.eq_ignore_ascii_case(x))
    });
    first_hit
        || path.split('/').any(|s| {
            SCANNER_ANY_SEGMENTS
                .iter()
                .any(|x| s.eq_ignore_ascii_case(x))
        })
}

/// 지금 유효한 차단 IP 전체.
async fn active_ips(pool: &DbPool) -> Result<Vec<String>, sqlx::Error> {
    query_scalar::<String>(&format!(
        "SELECT ip FROM blocked_ips WHERE blocked_until IS NULL OR blocked_until > {UTC_NOW}"
    ))
    .fetch_all(pool)
    .await
}

/// 캐시 우선으로 차단 여부를 본다. 캐시 오류·미스면 DB 를 읽고, DB 오류는 호출자에게 돌려준다.
pub async fn is_blocked(cache: &Cache, pool: &DbPool, ip: &str) -> Result<bool, sqlx::Error> {
    if let Ok(Some(list)) = cache.get::<Vec<String>>(CACHE_KEY).await {
        return Ok(list.iter().any(|i| i == ip));
    }
    let list = active_ips(pool).await?;
    let hit = list.iter().any(|i| i == ip);
    if let Err(e) = cache.set(CACHE_KEY, &list, CACHE_TTL_SECS).await {
        tracing::warn!(error = %e, "차단 IP 목록 캐시 저장 실패");
    }
    Ok(hit)
}

async fn invalidate(cache: &Cache) {
    if let Err(e) = cache.forget(CACHE_KEY).await {
        tracing::warn!(error = %e, "차단 IP 목록 캐시 삭제 실패");
    }
}

/// IP 를 차단한다(멱등). 이미 있으면 사유·기한·메모를 갱신한다.
/// `hours` 가 `None` 이면 무기한. 자동 차단(수동이 아닌 사유)은 기존 무기한 차단을 덮어쓰지 않는다.
pub async fn block_ip(
    cache: &Cache,
    pool: &DbPool,
    ip: &str,
    reason: Reason,
    hours: Option<i64>,
    admin_id: Option<i64>,
    note: &str,
) -> Result<(), sqlx::Error> {
    let note: String = note.chars().take(255).collect();
    let until = match hours {
        Some(_) => format!("{UTC_NOW} + {}", interval("?", "HOUR")),
        None => "NULL".to_string(),
    };
    let insert = insert_ignore(
        "blocked_ips",
        "ip, reason, blocked_until, note, created_by_admin_id",
        &format!("?, ?, {until}, ?, ?"),
    );
    let mut q = query(&insert).bind(ip).bind(reason.as_str());
    if let Some(h) = hours {
        q = q.bind(h);
    }
    let inserted = q.bind(&note).bind(admin_id).execute(pool).await?;
    if inserted.rows_affected() == 0 {
        let guard = if reason == Reason::Manual {
            ""
        } else {
            " AND blocked_until IS NOT NULL"
        };
        let update = format!(
            "UPDATE blocked_ips SET reason = ?, blocked_until = {until}, note = ?, \
             created_by_admin_id = ? WHERE ip = ?{guard}"
        );
        let mut q = query(&update).bind(reason.as_str());
        if let Some(h) = hours {
            q = q.bind(h);
        }
        q.bind(&note).bind(admin_id).bind(ip).execute(pool).await?;
    }
    invalidate(cache).await;
    Ok(())
}

/// 앱 코드가 404 를 내는 지점에서 부른다. 1시간 안에 3번째 404 면 24시간 차단한다.
/// 카운터·DB 오류는 로그만 남기고 삼킨다(원래 404 응답은 그대로 나가야 한다).
pub async fn record_not_found(cache: &Cache, pool: &DbPool, ip: &str) {
    if ip == crate::app::filters::ip_block::UNKNOWN_IP {
        return;
    }
    let n = match cache
        .incr(&format!("nf404:{ip}"), 1, NOT_FOUND_WINDOW_SECS)
        .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(error = %e, "404 카운터 실패");
            return;
        }
    };
    if n == NOT_FOUND_LIMIT {
        if let Err(e) = block_ip(
            cache,
            pool,
            ip,
            Reason::NotFound,
            Some(AUTO_BLOCK_HOURS),
            None,
            "1시간 내 404 3회",
        )
        .await
        {
            tracing::error!(error = %e, "404 반복 자동 차단 실패");
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BlockedIpItem {
    pub id: i64,
    pub ip: String,
    pub reason: String,
    pub reason_label: &'static str,
    /// 무기한이면 `None`
    pub blocked_until: Option<String>,
    pub expired: bool,
    pub note: String,
    pub created_at: String,
}

fn reason_label(reason: &str) -> &'static str {
    match reason {
        "manual" => "수동",
        "scanner" => "스캐너",
        "not_found" => "404 반복",
        _ => "기타",
    }
}

/// 최신순 목록과 전체 건수(만료된 행 포함 — 운영자가 해제로 정리한다).
pub async fn list(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<BlockedIpItem>, i64), sqlx::Error> {
    let total = query_scalar::<i64>("SELECT COUNT(*) FROM blocked_ips")
        .fetch_one(pool)
        .await?;
    let rows = query_as::<BlockedIp>(
        "SELECT id, ip, reason, blocked_until, note, created_at FROM blocked_ips \
         ORDER BY id DESC LIMIT ? OFFSET ?",
    )
    .bind(i64::from(per_page))
    .bind(i64::from(page.saturating_sub(1)) * i64::from(per_page))
    .fetch_all(pool)
    .await?;
    let now = chrono::Utc::now();
    let items = rows
        .into_iter()
        .map(|r| BlockedIpItem {
            id: r.id,
            reason_label: reason_label(&r.reason),
            expired: r.blocked_until.is_some_and(|t| t <= now),
            blocked_until: r.blocked_until.map(|t| seoul_datetime(t, "%Y-%m-%d %H:%M")),
            ip: r.ip,
            reason: r.reason,
            note: r.note.unwrap_or_default(),
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 스캐너_경로를_판정한다() {
        for p in [
            "/wp-login.php",
            "/WP-Login.php",
            "/wp-admin/",
            "/wp-admin/setup.php",
            "/xmlrpc.php",
            "/phpmyadmin/index.php",
            "/.env",
            "/x/.env",
            "/.git/config",
            "/a/b/.svn/entries",
            "/cgi-bin/luci",
        ] {
            assert!(is_scanner_path(p), "{p}");
        }
    }

    #[test]
    fn 정상_경로는_스캐너가_아니다() {
        for p in [
            "/",
            "/admin",
            "/admin/login",
            "/b/free",
            "/b/wp-admin",
            "/b/wp-admin/3",
            "/files/1",
            "/healthz",
            "/environment",
        ] {
            assert!(!is_scanner_path(p), "{p}");
        }
    }
}
