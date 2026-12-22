//! 방문 통계 (이슈 #140). 일별 순방문자(경로×IP 해시×날짜 1행)·인기 페이지·유입 호스트.
//! 원문 IP·User-Agent·쿼리스트링은 저장하지 않는다. IP 해시는 조회수(`view_count`)와 같은 방식이다.

use crate::app::services::view_count::{self, seoul_today};
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Serialize;
use sqlx::FromRow;
use std::collections::HashMap;

/// 기록 보관 기간(일).
pub const RETENTION_DAYS: i64 = 90;
/// 통계 화면 상위 목록 길이.
pub const TOP_N: i64 = 20;
/// 통계 화면에서 고를 수 있는 기간(일). 그 외 값은 `DEFAULT_DAYS`.
pub const ALLOWED_DAYS: [i64; 3] = [7, 30, 90];
pub const DEFAULT_DAYS: i64 = 30;
/// `page_visits.path`·`referrer` 컬럼 길이(문자 수).
const MAX_CHARS: usize = 255;
/// 수집하지 않는 경로 접두(정적 파일·운영 화면·API)와 인프라 프로브.
/// `/p/` 는 미리보기 공유 링크로 토큰이 경로에 있어(토큰이 곧 권한) 평문으로 저장하지 않는다.
const SKIP_PREFIXES: [&str; 4] = ["/public/", "/admin/", "/api/", "/p/"];
const SKIP_PATHS: [&str; 3] = ["/admin", "/healthz", "/readyz"];

/// 수집 대상 경로인가.
pub fn is_tracked(path: &str) -> bool {
    !SKIP_PATHS.contains(&path)
        && !SKIP_PREFIXES.iter().any(|p| path.starts_with(p))
        && !is_chat_api(path)
}

/// 채팅 화면이 스스로 부르는 요청(`/chat/ws`, `/chat/ws/online`, `/chat/<방>/messages`). 방문이 아니다(이슈 #39).
fn is_chat_api(path: &str) -> bool {
    path.strip_prefix("/chat/")
        .is_some_and(|rest| rest == "ws" || rest == "ws/online" || rest.ends_with("/messages"))
}

/// `Referer` 헤더에서 `호스트+경로`만 남긴다(스킴·쿼리·프래그먼트 제거, 255자 제한).
/// 비었거나 자기 사이트(`own_host`)에서 온 요청이면 `None`.
pub fn referrer_of(header: Option<&str>, own_host: Option<&str>) -> Option<String> {
    let raw = header?.trim();
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let host = host_of(rest);
    if host.is_empty() || own_host.is_some_and(|o| o.eq_ignore_ascii_case(&host)) {
        return None;
    }
    Some(rest.chars().take(MAX_CHARS).collect())
}

/// `host/path` 형태 문자열에서 호스트(소문자, 포트 유지)만 떼어낸다. 사용자 정보(`user@`)는 버린다.
pub fn host_of(referrer: &str) -> String {
    let authority = referrer.split('/').next().unwrap_or("");
    authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 기록 한 건. 새로 들어갔으면 `true`, 이미 있는 (경로, IP 해시, 날짜) 행이면 `last_seen_at` 만 갱신하고 `false`.
/// 경합으로 갱신이 누락될 수 있으나 통계 근사 범위라 허용한다.
pub async fn record(
    pool: &DbPool,
    path: &str,
    referrer: Option<&str>,
    ip: &str,
    salt: &str,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    let path: String = path.chars().take(MAX_CHARS).collect();
    let hash = view_count::ip_hash(ip, salt);
    let day = seoul_today(now);
    // MySQL 은 값이 같으면(같은 초) 영향 행이 0 이므로, 0 이면 insert_ignore 로 넘어가도 중복이라 무시되어 `false` 가 된다.
    let updated = crate::framework::dialect::query(
        "UPDATE page_visits SET last_seen_at = ? WHERE path = ? AND ip_hash = ? AND visit_date = ?",
    )
    .bind(now)
    .bind(path.clone())
    .bind(hash.clone())
    .bind(day)
    .execute(pool)
    .await?
    .rows_affected();
    if updated > 0 {
        return Ok(false);
    }
    Ok(crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore(
            "page_visits",
            "path, referrer, ip_hash, visit_date, created_at, last_seen_at",
            "?, ?, ?, ?, ?, ?",
        ),
    ))
    .bind(path)
    .bind(referrer.map(str::to_string))
    .bind(hash)
    .bind(day)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// 404 로 끝난 요청의 기록을 지운다(필터는 응답 상태를 모른 채 먼저 기록하므로 404 를 낸 쪽이 되돌린다, 이슈 #244).
/// 같은 (경로, IP 해시, 오늘) 행만 지우며 멱등이다. 실패는 통계 근사 범위라 경고만 남긴다.
pub async fn forget(pool: &DbPool, ip: &str, path: &str) {
    let path: String = path.chars().take(MAX_CHARS).collect();
    let r = crate::framework::dialect::query(
        "DELETE FROM page_visits WHERE path = ? AND ip_hash = ? AND visit_date = ?",
    )
    .bind(path)
    .bind(view_count::ip_hash(ip, &view_count::salt()))
    .bind(seoul_today(Utc::now()))
    .execute(pool)
    .await;
    if let Err(e) = r {
        tracing::warn!(error = %e, "방문 통계 404 기록 제거 실패");
    }
}

/// 보관 기간(90일)이 지난 기록 삭제(멱등). 삭제 건수를 돌려준다.
pub async fn purge_old(pool: &DbPool, today: NaiveDate) -> Result<u64, sqlx::Error> {
    Ok(
        crate::framework::dialect::query("DELETE FROM page_visits WHERE visit_date < ?")
            .bind(today - Duration::days(RETENTION_DAYS))
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// `?days=` 값을 허용 목록으로 거른다(그 외는 30).
pub fn normalize_days(raw: Option<&str>) -> i64 {
    raw.and_then(|v| v.parse::<i64>().ok())
        .filter(|d| ALLOWED_DAYS.contains(d))
        .unwrap_or(DEFAULT_DAYS)
}

#[derive(Debug, Serialize, FromRow)]
pub struct DayCount {
    pub day: NaiveDate,
    pub visits: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct PathCount {
    pub path: String,
    pub visits: i64,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct HostCount {
    pub host: String,
    pub visits: i64,
}

/// 서울 오늘을 포함해 최근 `days`일의 시작 날짜.
fn since(today: NaiveDate, days: i64) -> NaiveDate {
    today - Duration::days(days - 1)
}

/// 일별 방문(최신순).
pub async fn daily(
    pool: &DbPool,
    today: NaiveDate,
    days: i64,
) -> Result<Vec<DayCount>, sqlx::Error> {
    crate::framework::dialect::query_as(
        "SELECT visit_date AS day, COUNT(*) AS visits FROM page_visits \
         WHERE visit_date >= ? GROUP BY visit_date ORDER BY visit_date DESC",
    )
    .bind(since(today, days))
    .fetch_all(pool)
    .await
}

/// 인기 페이지 상위 `TOP_N`.
pub async fn top_paths(
    pool: &DbPool,
    today: NaiveDate,
    days: i64,
) -> Result<Vec<PathCount>, sqlx::Error> {
    crate::framework::dialect::query_as(
        "SELECT path, COUNT(*) AS visits FROM page_visits WHERE visit_date >= ? \
         GROUP BY path ORDER BY COUNT(*) DESC, path LIMIT ?",
    )
    .bind(since(today, days))
    .bind(TOP_N)
    .fetch_all(pool)
    .await
}

/// 호스트별로 합산해 많은 순으로 정렬하고 `TOP_N` 개만 남긴다(호스트 추출은 SQL 이 아니라 Rust 에서 한다).
pub fn fold_hosts(rows: Vec<(String, i64)>) -> Vec<HostCount> {
    let mut by_host: HashMap<String, i64> = HashMap::new();
    for (referrer, n) in rows {
        let host = host_of(&referrer);
        if !host.is_empty() {
            *by_host.entry(host).or_default() += n;
        }
    }
    let mut out: Vec<HostCount> = by_host
        .into_iter()
        .map(|(host, visits)| HostCount { host, visits })
        .collect();
    out.sort_by(|a, b| b.visits.cmp(&a.visits).then_with(|| a.host.cmp(&b.host)));
    out.truncate(TOP_N as usize);
    out
}

/// 유입 호스트 상위 `TOP_N`.
pub async fn top_referrers(
    pool: &DbPool,
    today: NaiveDate,
    days: i64,
) -> Result<Vec<HostCount>, sqlx::Error> {
    let rows: Vec<(String, i64)> = crate::framework::dialect::query_as(
        "SELECT referrer, COUNT(*) FROM page_visits \
         WHERE visit_date >= ? AND referrer IS NOT NULL GROUP BY referrer",
    )
    .bind(since(today, days))
    .fetch_all(pool)
    .await?;
    Ok(fold_hosts(rows))
}

/// (날짜, IP 해시)별로 `last_seen_at` 이 가장 늦은 행(같으면 `id` 큰 쪽)의 경로를 이탈 페이지로 보고
/// 경로별 건수를 센 뒤 많은 순으로 `TOP_N` 개만 남긴다.
/// 세션 단위가 아니라 (IP 해시 × 날짜) 단위 근사다: 하루에 여러 번 나가도 1회, 공유 IP 는 한 방문자로 합쳐진다.
/// 행: `(visit_date, ip_hash, path, last_seen_at, id)`.
pub fn fold_exits(rows: Vec<(NaiveDate, String, String, DateTime<Utc>, i64)>) -> Vec<PathCount> {
    let mut last: HashMap<(NaiveDate, String), (DateTime<Utc>, i64, String)> = HashMap::new();
    for (day, ip, path, seen, id) in rows {
        let e = last.entry((day, ip)).or_insert((seen, id, path.clone()));
        if (seen, id) > (e.0, e.1) {
            *e = (seen, id, path);
        }
    }
    let mut by_path: HashMap<String, i64> = HashMap::new();
    for (_, _, path) in last.into_values() {
        *by_path.entry(path).or_default() += 1;
    }
    let mut out: Vec<PathCount> = by_path
        .into_iter()
        .map(|(path, visits)| PathCount { path, visits })
        .collect();
    out.sort_by(|a, b| b.visits.cmp(&a.visits).then_with(|| a.path.cmp(&b.path)));
    out.truncate(TOP_N as usize);
    out
}

/// 이탈 페이지 상위 `TOP_N` (근사: `fold_exits` 참고).
pub async fn top_exits(
    pool: &DbPool,
    today: NaiveDate,
    days: i64,
) -> Result<Vec<PathCount>, sqlx::Error> {
    let rows: Vec<(NaiveDate, String, String, DateTime<Utc>, i64)> =
        crate::framework::dialect::query_as(
            "SELECT visit_date, ip_hash, path, last_seen_at, id FROM page_visits WHERE visit_date >= ?",
        )
        .bind(since(today, days))
        .fetch_all(pool)
        .await?;
    Ok(fold_exits(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_paths() {
        assert!(is_tracked("/"));
        assert!(is_tracked("/b/free/12"));
        assert!(!is_tracked("/public/app.css"));
        assert!(!is_tracked("/admin/stats"));
        assert!(!is_tracked("/admin"));
        assert!(!is_tracked("/api/v1/boards"));
        assert!(!is_tracked("/healthz"));
        assert!(!is_tracked("/p/abcdef0123456789"));
        assert!(is_tracked("/popular"));
        // 접두 일치만 거른다(`/administrator` 같은 공개 경로는 수집)
        assert!(is_tracked("/administrator"));
        // 채팅 기록 API 와 웹소켓은 화면이 부르는 요청이라 방문이 아니다(이슈 #39)
        assert!(is_tracked("/chat"));
        assert!(is_tracked("/chat/lobby"));
        assert!(!is_tracked("/chat/lobby/messages"));
        assert!(!is_tracked("/chat/ws"));
        assert!(!is_tracked("/chat/ws/online"));
        assert!(is_tracked("/b/chat/messages"));
    }

    #[test]
    fn referrer_keeps_host_and_path_only() {
        let r = referrer_of(
            Some("https://Example.com/a/b?q=secret#frag"),
            Some("my.site"),
        );
        assert_eq!(r.as_deref(), Some("Example.com/a/b"));
        assert_eq!(
            referrer_of(Some("http://example.com"), None).as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn own_host_empty_and_garbage_are_null() {
        assert_eq!(
            referrer_of(Some("https://my.site/x"), Some("my.site")),
            None
        );
        assert_eq!(
            referrer_of(Some("https://MY.site/x"), Some("my.site")),
            None
        );
        assert_eq!(referrer_of(None, None), None);
        assert_eq!(referrer_of(Some(""), None), None);
        assert_eq!(referrer_of(Some("android-app://com.x"), None), None);
        assert_eq!(referrer_of(Some("https:///x"), None), None);
    }

    #[test]
    fn referrer_is_capped() {
        let long = format!("https://a.com/{}", "가".repeat(400));
        let r = referrer_of(Some(&long), None).unwrap();
        assert_eq!(r.chars().count(), MAX_CHARS);
    }

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("Example.COM/a/b"), "example.com");
        assert_eq!(host_of("example.com:8080/a"), "example.com:8080");
        assert_eq!(host_of("user:pw@example.com/a"), "example.com");
    }

    #[test]
    fn days_whitelist() {
        assert_eq!(normalize_days(None), 30);
        assert_eq!(normalize_days(Some("7")), 7);
        assert_eq!(normalize_days(Some("90")), 90);
        assert_eq!(normalize_days(Some("15")), 30);
        assert_eq!(normalize_days(Some("-7")), 30);
        assert_eq!(normalize_days(Some("abc")), 30);
    }

    #[test]
    fn hosts_are_folded_and_sorted() {
        let out = fold_hosts(vec![
            ("a.com/x".into(), 2),
            ("A.com/y".into(), 3),
            ("b.com".into(), 5),
            ("c.com/z".into(), 1),
        ]);
        assert_eq!(
            out,
            vec![
                HostCount {
                    host: "a.com".into(),
                    visits: 5
                },
                HostCount {
                    host: "b.com".into(),
                    visits: 5
                },
                HostCount {
                    host: "c.com".into(),
                    visits: 1
                },
            ]
        );
    }

    #[test]
    fn exits_pick_last_page_per_visitor_day() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let t = |s: i64| DateTime::<Utc>::from_timestamp(1_800_000_000 + s, 0).unwrap();
        let out = fold_exits(vec![
            (d, "a".into(), "/a".into(), t(30), 1),
            (d, "a".into(), "/b".into(), t(10), 2),
            // 같은 초 → id 큰 쪽
            (d, "b".into(), "/x".into(), t(5), 3),
            (d, "b".into(), "/y".into(), t(5), 4),
            // 다른 날짜는 따로
            (d2, "a".into(), "/b".into(), t(1), 5),
        ]);
        let got: Vec<(&str, i64)> = out.iter().map(|p| (p.path.as_str(), p.visits)).collect();
        assert_eq!(got, vec![("/a", 1), ("/b", 1), ("/y", 1)]);
    }

    #[test]
    fn since_includes_today() {
        let t = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        assert_eq!(since(t, 7).to_string(), "2026-12-05");
        assert_eq!(since(t, 1), t);
    }
}
