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
/// 서로 다른 경로에서 이만큼 404 가 나면 차단한다(같은 경로 반복은 1회). 정책 수치 — 운영자 검토 대상.
const NOT_FOUND_LIMIT: i64 = 10;
/// 삭제·누락된 이미지/첨부, 브라우저·크롤러가 자동으로 묻는 파일은 정상 사용에서도 404 가 나므로 세지 않는 경로 접두사
const NOT_FOUND_EXEMPT_PREFIXES: &[&str] = &[
    "/img/",
    "/files/",
    "/favicon.ico",
    "/apple-touch-icon",
    "/robots.txt",
    "/sitemap",
    "/.well-known/",
];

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

/// IP 문자열을 비교·저장용 표준형으로 만든다. IPv4-mapped IPv6(`::ffff:1.2.3.4`)는 IPv4 로 바꾼다.
/// 파싱할 수 없는 값(`unknown` 등)은 그대로 둔다.
pub fn normalize_ip(ip: &str) -> String {
    match ip.trim().parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => v6
            .to_ipv4_mapped()
            .map_or_else(|| v6.to_string(), |v4| v4.to_string()),
        Ok(addr) => addr.to_string(),
        Err(_) => ip.to_string(),
    }
}

type BlockedRow = (String, Option<chrono::DateTime<chrono::Utc>>);
type Entry = (String, Option<i64>);

/// 차단 중인 IP 의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    /// 풀릴 때까지 남은 초. 무기한이면 `None`.
    pub retry_after: Option<i64>,
}

/// 같은 IP 가 여러 표기로 있으면 가장 늦게 풀리는 것을 따른다(무기한이 최우선).
fn find_block(list: &[Entry], ip: &str, now: i64) -> Option<Block> {
    let mut hits = list
        .iter()
        .filter(|(i, until)| i == ip && until.is_none_or(|t| t > now))
        .map(|(_, until)| *until)
        .peekable();
    hits.peek()?;
    let latest = hits.try_fold(0, |acc: i64, until| until.map(|t| acc.max(t)));
    Some(Block {
        retry_after: latest.map(|t| t - now),
    })
}

/// 지금 유효한 차단 IP 전체(정규화된 표기). DB 에 `::ffff:` 형태 행이 남아 있어도 같은 IP 로 본다.
/// 두 번째 값은 만료 시각(유닉스 초), 무기한이면 `None`.
async fn active_ips(pool: &DbPool) -> Result<Vec<Entry>, sqlx::Error> {
    let rows = query_as::<BlockedRow>(sqlx::AssertSqlSafe(format!(
        "SELECT ip, blocked_until FROM blocked_ips WHERE blocked_until IS NULL OR blocked_until > {UTC_NOW}"
    )))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|(ip, until)| (normalize_ip(ip), until.map(|t| t.timestamp())))
        .collect())
}

/// 캐시 우선으로 차단 여부를 본다. 차단 중이 아니면 `None`. 캐시 오류·미스면 DB 를 읽고, DB 오류는 호출자에게 돌려준다.
pub async fn find_active(
    cache: &Cache,
    pool: &DbPool,
    ip: &str,
) -> Result<Option<Block>, sqlx::Error> {
    let ip = normalize_ip(ip);
    let ip = ip.as_str();
    let now = chrono::Utc::now().timestamp();
    if let Ok(Some(list)) = cache.get::<Vec<Entry>>(CACHE_KEY).await {
        return Ok(find_block(&list, ip, now));
    }
    let list = active_ips(pool).await?;
    let hit = find_block(&list, ip, now);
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
    let ip = normalize_ip(ip);
    let ip = ip.as_str();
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
    let mut q = query(sqlx::AssertSqlSafe(insert.as_str()))
        .bind(ip)
        .bind(reason.as_str());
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
        let mut q = query(sqlx::AssertSqlSafe(update.as_str())).bind(reason.as_str());
        if let Some(h) = hours {
            q = q.bind(h);
        }
        q.bind(&note).bind(admin_id).bind(ip).execute(pool).await?;
    }
    invalidate(cache).await;
    Ok(())
}

/// 404 집계에서 뺄 경로인지(이미지·첨부).
fn is_not_found_exempt(path: &str) -> bool {
    NOT_FOUND_EXEMPT_PREFIXES
        .iter()
        .any(|p| path.starts_with(p))
}

/// 캐시 키에 사용자 입력이 그대로 들어가지 않게 경로를 해시한다(FNV-1a 64).
fn path_key(path: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// 앱 코드가 404 를 내는 지점에서 부른다. 1시간 안에 서로 다른 경로 `NOT_FOUND_LIMIT` 개에서
/// 404 가 나면 24시간 차단한다. 같은 경로 반복과 이미지·첨부 경로는 세지 않는다.
/// 카운터·DB 오류는 로그만 남기고 삼킨다(원래 404 응답은 그대로 나가야 한다).
pub async fn record_not_found(cache: &Cache, pool: &DbPool, ip: &str, path: &str) {
    if ip == crate::app::filters::ip_block::UNKNOWN_IP || is_not_found_exempt(path) {
        return;
    }
    let ip = normalize_ip(ip);
    // 이미 센 경로면 건너뛴다. 확인·기록 오류는 카운트를 포기하지 않고 새 경로로 취급한다.
    let seen_key = format!("nf404p:{ip}:{}", path_key(path));
    if matches!(cache.get::<u8>(&seen_key).await, Ok(Some(_))) {
        return;
    }
    if let Err(e) = cache.set(&seen_key, &1_u8, NOT_FOUND_WINDOW_SECS).await {
        tracing::warn!(error = %e, "404 경로 기록 실패");
    }
    let n = match cache
        .incr(&format!("nf404:{ip}"), 1, NOT_FOUND_WINDOW_SECS)
        .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::error!(error = %e, "404 카운터 실패");
            return;
        }
    };
    // 증가 한 번이 실패해 임계값을 건너뛰어도 다음 새 경로에서 차단되도록 `>=` 로 비교한다.
    if n >= NOT_FOUND_LIMIT {
        // 이미 차단 중이면 다시 호출해 만료 시각을 연장하지 않는다.
        match find_active(cache, pool, &ip).await {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(e) => tracing::error!(error = %e, "차단 여부 조회 실패"),
        }
        if let Err(e) = block_ip(
            cache,
            pool,
            &ip,
            Reason::NotFound,
            Some(AUTO_BLOCK_HOURS),
            None,
            "1시간 내 서로 다른 경로 404 반복",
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
    fn 차단_남은_시간을_계산한다() {
        let e = |ip: &str, t| (ip.to_string(), t);
        let list = [
            e("a", Some(150)),
            e("a", Some(130)),
            e("b", None),
            e("b", Some(150)),
            e("c", Some(100)),
        ];
        let left = |ip| find_block(&list, ip, 100).map(|b| b.retry_after);
        assert_eq!(left("a"), Some(Some(50)));
        assert_eq!(left("b"), Some(None), "무기한 우선");
        assert_eq!(left("c"), None, "만료");
        assert_eq!(left("d"), None);
    }

    #[test]
    fn ipv4_mapped_는_ipv4_로_정규화한다() {
        assert_eq!(normalize_ip("::ffff:1.2.3.4"), "1.2.3.4");
        assert_eq!(normalize_ip("1.2.3.4"), "1.2.3.4");
        assert_eq!(normalize_ip("2001:db8::1"), "2001:db8::1");
        assert_eq!(normalize_ip("2001:0DB8:0:0:0:0:0:1"), "2001:db8::1");
        assert_eq!(normalize_ip("unknown"), "unknown");
    }

    #[test]
    fn 이미지_첨부_경로는_404_집계에서_뺀다() {
        assert!(is_not_found_exempt("/img/5"));
        assert!(is_not_found_exempt("/files/5"));
        assert!(!is_not_found_exempt("/b/free/9"));
        assert!(!is_not_found_exempt("/images"));
    }

    #[test]
    fn 경로_키는_해시라_입력이_그대로_들어가지_않는다() {
        let k = path_key("/b/x y?z");
        assert_eq!(k.len(), 16);
        assert!(k.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(path_key("/a"), path_key("/b"));
    }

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
