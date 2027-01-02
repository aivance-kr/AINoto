//! 운영 점검 (이슈 #90). 대시보드에 디스크 여유·마지막 백업·인증서 만료·실패한 작업(#136)을 보여 준다.
//! 점검이 실패해도 대시보드는 떠야 하므로 오류를 돌려주지 않고 "주의 · 확인 불가" 로 표시한다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::{backup, failed_job, seo};
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use std::time::{Duration as StdDuration, Instant};

const FMT: &str = "%Y-%m-%d %H:%M";
/// 글·업로드·SQLite DB·백업이 쌓이는 디렉터리
const DATA_DIR: &str = "storage";
const GIB: u64 = 1024 * 1024 * 1024;
/// 여유가 이 비율(%) 또는 이 용량보다 적으면 주의
const DISK_MIN_PERCENT: u64 = 10;
const DISK_MIN_BYTES: u64 = GIB;
/// 자동 백업을 꺼 두면 운영자가 직접 만든다. 일주일 넘게 없으면 주의
const BACKUP_MAX_DAYS: i64 = 7;
/// Let's Encrypt 는 만료 30일 전부터 갱신하므로 14일 남았으면 자동 갱신이 멈춘 것이다
const CERT_MIN_DAYS: i64 = 14;
const CERT_TIMEOUT: StdDuration = StdDuration::from_secs(3);
/// 대시보드를 열 때마다 접속하지 않도록 결과를 재사용한다. 실패는 짧게만 둔다.
const CERT_TTL: StdDuration = StdDuration::from_secs(3600);
const CERT_FAIL_TTL: StdDuration = StdDuration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Warn,
    /// 점검 대상이 아님(HTTPS 를 쓰지 않는 설치)
    None,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub value: String,
    pub note: String,
    pub href: Option<&'static str>,
    /// 조회에 실패해 상태를 모름. 화면에는 주의로 보이지만 알림(#137)은 보내지 않는다
    pub unknown: bool,
}

impl Check {
    pub fn new(name: &'static str, warn: bool, value: String, note: impl Into<String>) -> Self {
        Self {
            name,
            level: if warn { Level::Warn } else { Level::Ok },
            value,
            note: note.into(),
            href: None,
            unknown: false,
        }
    }

    pub fn unknown(name: &'static str, note: impl Into<String>) -> Self {
        Self {
            unknown: true,
            ..Self::new(name, true, "확인 불가".into(), note)
        }
    }
}

pub async fn checks(db: &DbPool) -> Vec<Check> {
    let now = Utc::now();
    let (backup, cert, jobs) = tokio::join!(backup_check(db, now), cert_check(now), jobs_check(db));
    vec![disk_check(), backup, cert, jobs]
}

fn disk_check() -> Check {
    // 첫 업로드 전에는 storage 가 없을 수 있다
    match disk_space(DATA_DIR).or_else(|_| disk_space(".")) {
        Ok((free, total)) => disk_result(free, total),
        Err(e) => {
            tracing::warn!(error = %e, "디스크 여유 조회 실패");
            Check::unknown("디스크 여유", "디스크 정보를 읽지 못했습니다.")
        }
    }
}

/// `path` 가 있는 디스크의 (쓸 수 있는 용량, 전체 용량). 단위는 바이트
#[cfg(unix)]
fn disk_space(path: &str) -> std::io::Result<(u64, u64)> {
    let s = rustix::fs::statvfs(path)?;
    Ok((s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))
}

#[cfg(windows)]
fn disk_space(path: &str) -> std::io::Result<(u64, u64)> {
    let s = fs4::statvfs(path)?;
    Ok((s.available_space(), s.total_space()))
}

fn disk_result(free: u64, total: u64) -> Check {
    let percent = (free as u128 * 100 / total.max(1) as u128) as u64;
    Check::new(
        "디스크 여유",
        percent < DISK_MIN_PERCENT || free < DISK_MIN_BYTES,
        format!(
            "{:.1} GB / {:.1} GB ({percent}%)",
            free as f64 / GIB as f64,
            total as f64 / GIB as f64
        ),
        format!("여유가 {DISK_MIN_PERCENT}% 또는 1 GB 보다 적으면 주의"),
    )
}

pub async fn backup_check(db: &DbPool, now: DateTime<Utc>) -> Check {
    const NAME: &str = "마지막 백업";
    let mut check = match backup::list(db).await {
        // 최신순이라 처음 나오는 완료 백업이 마지막 백업이다
        Ok(items) => match items.iter().position(|b| b.status == "ready") {
            Some(i) => {
                let at = items[i].finished_at.unwrap_or(items[i].created_at);
                let failed = items[..i].iter().any(|b| b.status == "failed");
                Check::new(
                    NAME,
                    failed || now - at > Duration::days(BACKUP_MAX_DAYS),
                    seoul_datetime(at, FMT),
                    if failed {
                        "이후에 시도한 백업이 실패했습니다.".to_string()
                    } else {
                        format!("{BACKUP_MAX_DAYS}일이 지나면 주의")
                    },
                )
            }
            None => Check::new(NAME, true, "없음".into(), "완료된 백업이 없습니다."),
        },
        Err(e) => {
            tracing::warn!(error = %e, "백업 목록 조회 실패");
            Check::unknown(NAME, "백업 목록을 읽지 못했습니다.")
        }
    };
    check.href = Some("/admin/backups");
    check
}

async fn jobs_check(db: &DbPool) -> Check {
    const NAME: &str = "실패한 작업";
    let mut check = match failed_job::count(db).await {
        Ok(n) => Check::new(
            NAME,
            n > 0,
            format!("{n}건"),
            "메일·웹훅 등이 재시도까지 모두 실패하면 주의",
        ),
        Err(e) => {
            tracing::warn!(error = %e, "실패한 작업 조회 실패");
            Check::unknown(NAME, "작업 큐를 읽지 못했습니다.")
        }
    };
    check.href = Some("/admin/jobs");
    check
}

async fn cert_check(now: DateTime<Utc>) -> Check {
    let base = seo::site_base_url();
    if !base.starts_with("https://") {
        let mut c = cert_result(None, now);
        c.level = Level::None;
        c.unknown = false;
        c.value = "-".into();
        c.note = "서비스 주소(APP_BASE_URL)가 HTTPS 가 아닙니다.".into();
        return c;
    }
    cert_result(cached_expiry(&base).await, now)
}

fn cert_result(expiry: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Check {
    const NAME: &str = "인증서 만료";
    let Some(at) = expiry else {
        return Check::unknown(NAME, "서비스 주소에 접속해 인증서를 읽지 못했습니다.");
    };
    let left = at - now;
    Check::new(
        NAME,
        left < Duration::days(CERT_MIN_DAYS),
        seoul_datetime(at, FMT),
        if left <= Duration::zero() {
            "만료되었습니다.".to_string()
        } else {
            format!(
                "{}일 남음 · {CERT_MIN_DAYS}일보다 적으면 주의",
                left.num_days()
            )
        },
    )
}

async fn cached_expiry(base: &str) -> Option<DateTime<Utc>> {
    static CACHE: tokio::sync::Mutex<Option<(Instant, Option<DateTime<Utc>>)>> =
        tokio::sync::Mutex::const_new(None);
    // 잠금을 쥔 채 조회해 동시에 열어도 접속은 한 번만 한다
    let mut cache = CACHE.lock().await;
    if let Some((at, value)) = *cache {
        let ttl = if value.is_some() {
            CERT_TTL
        } else {
            CERT_FAIL_TTL
        };
        if at.elapsed() < ttl {
            return value;
        }
    }
    let value = match fetch_expiry(base).await {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(error = %e, "인증서 만료일 조회 실패");
            None
        }
    };
    *cache = Some((Instant::now(), value));
    value
}

/// 인증서 파일은 root 만 읽을 수 있고 프록시마다 위치가 달라서, 방문자처럼 서비스 주소에 접속해 읽는다.
async fn fetch_expiry(base: &str) -> Result<DateTime<Utc>, String> {
    let res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(CERT_TIMEOUT)
        .tls_info(true)
        // 이미 만료된 인증서의 날짜도 읽어야 한다. 비밀 값을 보내지 않고 응답 본문도 쓰지 않는다.
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|e| e.to_string())?
        .head(format!("{}/healthz", base.trim_end_matches('/')))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let der = res
        .extensions()
        .get::<reqwest::tls::TlsInfo>()
        .and_then(|t| t.peer_certificate())
        .ok_or("인증서 정보 없음")?;
    not_after(der)
}

fn not_after(der: &[u8]) -> Result<DateTime<Utc>, String> {
    let (_, cert) = x509_parser::parse_x509_certificate(der).map_err(|e| e.to_string())?;
    DateTime::from_timestamp(cert.validity().not_after.timestamp(), 0)
        .ok_or_else(|| "만료일 범위 오류".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use chrono::TimeZone;

    /// 시험용 자체 서명 인증서(test.example, 개인키는 버렸다). notAfter = 2036-12-27 11:04:58 UTC
    const CERT: &str = "MIIBYjCCAQigAwIBAgIUC8+L/9G/3FROVkbthi4ry1z7Kl8wCgYIKoZIzj0EAwIwFzEVMBMGA1UEAwwMdGVzdC5leGFtcGxlMB4XDTI2MTIzMDExMDQ1OFoXDTM2MTIyNzExMDQ1OFowFzEVMBMGA1UEAwwMdGVzdC5leGFtcGxlMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEFV65FZWsYmQd0cJbmr6oCxs4C3iDeCAHBOKcEWz5536uIVcgkVpbTLW2bW6nVq20WedzT5TtxuGn79iQiwnsYqMyMDAwHQYDVR0OBBYEFPuVHi+Wj2NyYDKIYdIds7pdb6bYMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIhAP33TZI/rYCrffsbP7pZzb1eiuboRDEohhY/gMSIcdx+AiATXhChoJ8sg3tnGtrn/jzaICuiuluTvxaFV81ImkvmXQ==";

    #[test]
    fn reads_not_after() {
        let der = base64::engine::general_purpose::STANDARD
            .decode(CERT)
            .unwrap();
        assert_eq!(
            not_after(&der).unwrap(),
            Utc.with_ymd_and_hms(2036, 12, 27, 11, 4, 58).unwrap()
        );
        assert!(not_after(b"garbage").is_err());
    }

    #[test]
    fn disk_space_reads_current_dir() {
        let (free, total) = disk_space(".").unwrap();
        assert!(total > 0 && free <= total, "{free} / {total}");
        // 윈도우는 없는 경로도 그 경로가 속할 볼륨으로 조회한다
        assert_eq!(disk_space("no-such-dir-for-test").is_err(), cfg!(unix));
    }

    #[test]
    fn disk_thresholds() {
        assert_eq!(disk_result(50 * GIB, 100 * GIB).level, Level::Ok);
        assert_eq!(disk_result(10 * GIB, 100 * GIB).level, Level::Ok);
        assert_eq!(disk_result(9 * GIB, 100 * GIB).level, Level::Warn);
        assert_eq!(disk_result(GIB / 2, GIB).level, Level::Warn, "1 GB 미만");
        assert_eq!(disk_result(0, 0).level, Level::Warn);
    }

    #[test]
    fn cert_thresholds() {
        let now = Utc.with_ymd_and_hms(2026, 12, 30, 0, 0, 0).unwrap();
        let after = |d| cert_result(Some(now + Duration::days(d)), now);
        assert_eq!(after(60).level, Level::Ok);
        assert_eq!(after(14).level, Level::Ok);
        assert_eq!(after(13).level, Level::Warn);
        assert_eq!(after(-1).note, "만료되었습니다.");
        assert_eq!(cert_result(None, now).level, Level::Warn);
    }
}
