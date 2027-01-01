//! 예약 발행 (이슈 #134). `posts.published_at` 이 미래면 그 시각까지 작성자·운영자만 본다.
//!
//! 공개 여부는 DB 값을 뒤집지 않고 **조회 시점 술어**(`published_at IS NULL OR published_at <= 지금`)로
//! 판정한다. 그래서 크론이 한 회차를 놓쳐도 시각이 지나면 바로 공개되고, 크론(`publish_due`)은
//! 사이트맵·RSS 캐시 무효화, IndexNow 제출, `post.created` 발행 같은 부수효과만 맡는다.

use crate::app::jobs::index_now::{self, IndexNowJob};
use crate::app::models::post::Post;
use crate::app::services::db_compat::db_time;
use crate::app::services::policy::Viewer;
use crate::app::services::post_events;
use crate::app::services::seo;
use crate::framework::core::AppState;
use crate::framework::dialect::UTC_NOW;
use chrono::{DateTime, Datelike, Duration, NaiveDateTime, Utc};

/// 크론이 마지막으로 훑은 시각(초)을 담는 캐시 키
const LAST_SCAN_KEY: &str = "scheduled_publish:last_scan";
/// 마지막 스캔 기록이 없을 때(재시작 직후 등) 되짚어 볼 시간
const FALLBACK_LOOKBACK_HOURS: i64 = 1;
/// 예약 발행 시각의 상한 연도(UTC)
const MAX_YEAR: i32 = 2037;
/// 서울(UTC+9) 시차
const SEOUL_OFFSET_HOURS: i64 = 9;

/// 지금 공개된 글인가(`published_at` 이 없거나 이미 지남).
pub fn is_published(published_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    published_at.is_none_or(|t| t <= now)
}

/// 비회원에게 공개된 글인가(`seo`·IndexNow·OG 이미지가 쓴다).
pub fn post_is_published(post: &Post) -> bool {
    is_published(post.published_at, Utc::now())
}

/// `alias.published_at` 이 비었거나 지났다는 WHERE 조건(괄호 포함, 바인딩 없음).
pub fn published_cond(alias: &str) -> String {
    format!("({alias}.published_at IS NULL OR {alias}.published_at <= {UTC_NOW})")
}

/// 열람자별 예약 글 필터(WHERE 절 조각, 앞에 `AND ` 포함). 운영자는 모두 보고, 회원은 자기 글도 본다.
/// `Viewer` 의 id 는 정수라 SQL 에 직접 써도 주입 위험이 없다.
pub fn viewer_filter(alias: &str, viewer: Viewer) -> String {
    match viewer {
        Viewer::Admin(_) => String::new(),
        Viewer::Member(id) => format!(
            " AND ({alias}.published_at IS NULL OR {alias}.published_at <= {UTC_NOW} OR {alias}.user_id = {id})"
        ),
        Viewer::Guest => format!(" AND {}", published_cond(alias)),
    }
}

/// 폼의 `datetime-local` 값(서울 시각, `YYYY-MM-DDTHH:MM[:SS]`) → 저장할 UTC 시각.
/// 비었거나 이미 지난 시각이면 `None`(즉시 발행). 형식이 틀리면 사용자에게 보일 메시지.
pub fn parse_publish_at(raw: &str, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let naive = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .map_err(|_| "예약 발행 시각 형식이 올바르지 않습니다.".to_string())?;
    let utc = (naive - Duration::hours(SEOUL_OFFSET_HOURS)).and_utc();
    // MySQL TIMESTAMP 은 2038-01-19 까지만 담을 수 있다
    if utc.year() > MAX_YEAR {
        return Err(format!(
            "예약 발행은 {MAX_YEAR}년까지만 지정할 수 있습니다."
        ));
    }
    Ok((utc > now).then_some(utc))
}

/// 저장된 UTC 시각 → `datetime-local` 입력값(서울 시각). 없으면 빈 문자열.
pub fn format_for_input(t: Option<DateTime<Utc>>) -> String {
    t.map(|t| {
        (t + Duration::hours(SEOUL_OFFSET_HOURS))
            .format("%Y-%m-%dT%H:%M")
            .to_string()
    })
    .unwrap_or_default()
}

/// 이번 회차에 새로 공개된 글을 찾아 캐시를 비우고 IndexNow 제출과 `post.created` 발행을 한다. 멱등이다.
/// 직전 스캔 시각부터 지금까지를 훑고, 성공했을 때만 스캔 시각을 앞으로 옮기므로 실패한 회차는 다음에 다시 본다.
pub async fn publish_due(state: &AppState) -> Result<usize, sqlx::Error> {
    let now = Utc::now();
    let since = match state.cache.get::<i64>(LAST_SCAN_KEY).await {
        Ok(Some(secs)) => DateTime::from_timestamp(secs, 0),
        _ => None,
    }
    .unwrap_or(now - Duration::hours(FALLBACK_LOOKBACK_HOURS));

    // `seo::PUBLIC_POST` 가 이미 `published_at <= 지금` 을 포함한다. 여기서는 새로 공개된 구간만 좁힌다.
    let sql = format!(
        "SELECT p.id FROM posts p JOIN boards b ON b.id = p.board_id \
         WHERE {} AND p.published_at > ? ORDER BY p.id",
        seo::public_post_cond()
    );
    let ids: Vec<i64> = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(db_time(since))
        .fetch_all(&state.db)
        .await?;
    if !ids.is_empty() {
        for key in [seo::SITEMAP_KEY, seo::FEED_KEY, seo::LLMS_KEY] {
            if let Err(e) = state.cache.forget(key).await {
                tracing::warn!(key, error = %e, "SEO 캐시 무효화 실패");
            }
        }
        if index_now::key().is_some() {
            for post_id in &ids {
                state
                    .queue
                    .dispatch(IndexNowJob { post_id: *post_id })
                    .await;
            }
        }
    }
    post_events::created_for_due(state).await?;
    if let Err(e) = state.cache.set(LAST_SCAN_KEY, &now.timestamp(), 0).await {
        tracing::warn!(error = %e, "예약 발행 스캔 시각 저장 실패");
    }
    Ok(ids.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 11, 0, 0, 0).unwrap()
    }

    #[test]
    fn empty_input_means_no_schedule() {
        assert_eq!(parse_publish_at("", now()), Ok(None));
        assert_eq!(parse_publish_at("  ", now()), Ok(None));
    }

    #[test]
    fn seoul_input_is_converted_to_utc() {
        // 서울 12-11 12:30 = UTC 12-11 03:30
        let t = parse_publish_at("2026-12-11T12:30", now())
            .unwrap()
            .unwrap();
        assert_eq!(t, Utc.with_ymd_and_hms(2026, 12, 11, 3, 30, 0).unwrap());
        assert!(parse_publish_at("2026-12-11T12:30:15", now())
            .unwrap()
            .is_some());
    }

    #[test]
    fn past_time_means_publish_now() {
        // 서울 12-11 08:00 = UTC 12-10 23:00, now(UTC 00:00) 보다 과거
        assert_eq!(parse_publish_at("2026-12-11T08:00", now()), Ok(None));
    }

    #[test]
    fn too_far_future_is_rejected() {
        assert!(parse_publish_at("2099-01-01T09:00", now()).is_err());
    }

    #[test]
    fn bad_format_is_rejected() {
        assert!(parse_publish_at("내일", now()).is_err());
        assert!(parse_publish_at("2026-13-40T99:99", now()).is_err());
    }

    #[test]
    fn input_round_trips_through_seoul_time() {
        let t = parse_publish_at("2026-12-20T09:05", now()).unwrap();
        assert_eq!(format_for_input(t), "2026-12-20T09:05");
        assert_eq!(format_for_input(None), "");
    }

    #[test]
    fn published_when_unset_or_reached() {
        assert!(is_published(None, now()));
        assert!(is_published(Some(now()), now()));
        assert!(!is_published(Some(now() + Duration::seconds(1)), now()));
    }

    #[test]
    fn viewer_filter_hides_from_guests_but_not_authors_or_admins() {
        assert!(viewer_filter("p", Viewer::Admin(1)).is_empty());
        assert!(viewer_filter("p", Viewer::Guest).contains("published_at <="));
        let m = viewer_filter("p", Viewer::Member(7));
        assert!(m.contains("p.user_id = 7"));
    }
}
