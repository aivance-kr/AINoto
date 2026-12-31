//! 조회수: IP 해시 1일 1회 (TRD §6.3). 원문 IP 는 저장하지 않는다.

use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// 개발 기본값. production 에서는 이 값을 거부한다.
pub const DEFAULT_SALT: &str = "change-me-in-production";

/// 한국 표준시(UTC+9, 서머타임 없음) 기준 날짜.
pub fn seoul_today(now: DateTime<Utc>) -> NaiveDate {
    (now + Duration::hours(9)).date_naive()
}

/// `sha256(ip + ":" + salt)` 의 64자리 hex.
pub fn ip_hash(ip: &str, salt: &str) -> String {
    let digest = Sha256::digest(format!("{ip}:{salt}").as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn salt() -> String {
    crate::framework::config::env("VIEW_HASH_SALT", DEFAULT_SALT)
}

/// production·desktop 에서 salt 가 비었거나 기본값이면 오류(IPv4 공간이 작아 해시가 역산된다).
pub fn check_salt(strict: bool, salt: &str) -> Result<(), String> {
    if strict && (salt.trim().is_empty() || salt == DEFAULT_SALT) {
        return Err(
            "운영·데스크톱 환경에서는 VIEW_HASH_SALT 를 임의의 긴 값으로 설정해야 합니다.".into(),
        );
    }
    Ok(())
}

/// 이 IP 의 오늘 첫 조회면 조회수를 1 올리고 `true`.
pub async fn record_view(
    pool: &DbPool,
    post_id: i64,
    ip: &str,
    salt: &str,
    today: NaiveDate,
) -> Result<bool, sqlx::Error> {
    let inserted = crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore(
            "post_views",
            "post_id, ip_hash, view_date",
            "?, ?, ?",
        ),
    ))
    .bind(post_id)
    .bind(ip_hash(ip, salt))
    .bind(today)
    .execute(pool)
    .await?
    .rows_affected()
        == 1;
    if inserted {
        crate::framework::dialect::query(
            "UPDATE posts SET view_count = view_count + 1 WHERE id = ?",
        )
        .bind(post_id)
        .execute(pool)
        .await?;
    }
    Ok(inserted)
}

/// 2일 이전 기록 삭제(중복 방지는 당일 기준이라 시간대 여유만 남긴다). 삭제 건수를 돌려준다.
pub async fn purge_old(pool: &DbPool, today: NaiveDate) -> Result<u64, sqlx::Error> {
    Ok(
        crate::framework::dialect::query("DELETE FROM post_views WHERE view_date < ?")
            .bind(today - Duration::days(2))
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn seoul_date_rolls_at_15_utc() {
        let before = Utc.with_ymd_and_hms(2026, 12, 9, 14, 59, 59).unwrap();
        let after = Utc.with_ymd_and_hms(2026, 12, 9, 15, 0, 0).unwrap();
        assert_eq!(seoul_today(before).to_string(), "2026-12-09");
        assert_eq!(seoul_today(after).to_string(), "2026-12-10");
    }

    #[test]
    fn hash_is_64_hex_salted_and_hides_ip() {
        let h = ip_hash("1.2.3.4", "s");
        assert_eq!(h.len(), 64);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!h.contains("1.2.3.4"));
        assert_ne!(h, ip_hash("1.2.3.4", "other"));
        assert_ne!(h, ip_hash("1.2.3.5", "s"));
    }

    #[test]
    fn salt_check() {
        assert!(check_salt(false, DEFAULT_SALT).is_ok());
        assert!(check_salt(true, DEFAULT_SALT).is_err());
        assert!(check_salt(true, "").is_err());
        assert!(check_salt(true, "long-random-value").is_ok());
    }
}
