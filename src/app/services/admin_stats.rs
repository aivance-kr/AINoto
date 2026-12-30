//! 운영자 대시보드 통계 (이슈 #127). 읽기 전용 집계라 HTTP 에 의존하지 않는다.
//! "오늘" 은 Asia/Seoul 날짜 기준이다. DB 방언(MySQL/PostgreSQL)에 의존하는 날짜 함수 대신
//! 서울 오늘 0시~내일 0시를 UTC 경계로 바꿔 바인딩하므로 `created_at` 인덱스도 탈 수 있다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::db_compat::db_time;
use crate::app::services::view_count::seoul_today;
use crate::framework::db::DbPool;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use sqlx::FromRow;

const RECENT: i64 = 5;
const FMT: &str = "%Y-%m-%d %H:%M";

#[derive(Debug, Serialize)]
pub struct RecentPost {
    pub id: i64,
    pub board_slug: String,
    pub board_name: String,
    pub title: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct RecentMember {
    pub id: i64,
    pub email: String,
    pub nickname: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct RecentLog {
    pub admin_email: String,
    pub method: String,
    pub path: String,
    pub created_at: String,
}

#[derive(Debug, Serialize)]
pub struct DashboardStats {
    /// 휴지통이 아닌 글
    pub total_posts: i64,
    pub total_boards: i64,
    /// `status = 'active'` 회원
    pub total_members: i64,
    pub today_signups: i64,
    pub today_posts: i64,
    /// 승인된(휴지통이 아닌) 댓글
    pub total_comments: i64,
    pub pending_comments: i64,
    pub trashed_posts: i64,
    pub trashed_comments: i64,
    pub recent_posts: Vec<RecentPost>,
    pub recent_members: Vec<RecentMember>,
    pub recent_admin_logs: Vec<RecentLog>,
}

#[derive(FromRow)]
struct Counts {
    total_posts: i64,
    total_boards: i64,
    total_members: i64,
    today_signups: i64,
    today_posts: i64,
    total_comments: i64,
    pending_comments: i64,
    trashed_posts: i64,
    trashed_comments: i64,
}

#[derive(FromRow)]
struct PostRow {
    id: i64,
    slug: String,
    name: String,
    title: String,
    created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct MemberRow {
    id: i64,
    email: String,
    nickname: String,
    created_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct LogRow {
    admin_email: String,
    method: String,
    path: String,
    created_at: DateTime<Utc>,
}

/// 서울 기준 오늘의 [시작, 끝) 을 UTC 시각으로 돌려준다.
pub fn seoul_today_bounds(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    let start = seoul_today(now)
        .and_hms_opt(0, 0, 0)
        .expect("00:00:00 은 항상 유효")
        .and_utc()
        - Duration::hours(9);
    (start, start + Duration::hours(24))
}

pub async fn stats(pool: &DbPool) -> Result<DashboardStats, sqlx::Error> {
    stats_at(pool, Utc::now()).await
}

pub async fn stats_at(pool: &DbPool, now: DateTime<Utc>) -> Result<DashboardStats, sqlx::Error> {
    let (from, to) = seoul_today_bounds(now);
    let c: Counts = crate::framework::dialect::query_as(
        "SELECT \
           (SELECT COUNT(*) FROM posts WHERE deleted_at IS NULL) AS total_posts, \
           (SELECT COUNT(*) FROM boards) AS total_boards, \
           (SELECT COUNT(*) FROM users WHERE status = 'active') AS total_members, \
           (SELECT COUNT(*) FROM users WHERE created_at >= ? AND created_at < ?) AS today_signups, \
           (SELECT COUNT(*) FROM posts WHERE deleted_at IS NULL \
              AND created_at >= ? AND created_at < ?) AS today_posts, \
           (SELECT COUNT(*) FROM comments WHERE status = 'approved' AND deleted_at IS NULL) \
              AS total_comments, \
           (SELECT COUNT(*) FROM comments WHERE status = 'pending' AND deleted_at IS NULL) \
              AS pending_comments, \
           (SELECT COUNT(*) FROM posts WHERE deleted_at IS NOT NULL) AS trashed_posts, \
           (SELECT COUNT(*) FROM comments WHERE deleted_at IS NOT NULL) AS trashed_comments",
    )
    .bind(db_time(from))
    .bind(db_time(to))
    .bind(db_time(from))
    .bind(db_time(to))
    .fetch_one(pool)
    .await?;

    let posts = crate::framework::dialect::query_as::<PostRow>(
        "SELECT p.id, b.slug, b.name, p.title, p.created_at FROM posts p \
         JOIN boards b ON b.id = p.board_id WHERE p.deleted_at IS NULL \
         ORDER BY p.id DESC LIMIT ?",
    )
    .bind(RECENT)
    .fetch_all(pool)
    .await?;
    let members = crate::framework::dialect::query_as::<MemberRow>(
        "SELECT id, email, nickname, created_at FROM users ORDER BY id DESC LIMIT ?",
    )
    .bind(RECENT)
    .fetch_all(pool)
    .await?;
    let logs = crate::framework::dialect::query_as::<LogRow>(
        "SELECT admin_email, method, path, created_at FROM admin_logs ORDER BY id DESC LIMIT ?",
    )
    .bind(RECENT)
    .fetch_all(pool)
    .await?;

    Ok(DashboardStats {
        total_posts: c.total_posts,
        total_boards: c.total_boards,
        total_members: c.total_members,
        today_signups: c.today_signups,
        today_posts: c.today_posts,
        total_comments: c.total_comments,
        pending_comments: c.pending_comments,
        trashed_posts: c.trashed_posts,
        trashed_comments: c.trashed_comments,
        recent_posts: posts
            .into_iter()
            .map(|r| RecentPost {
                id: r.id,
                board_slug: r.slug,
                board_name: r.name,
                title: r.title,
                created_at: seoul_datetime(r.created_at, FMT),
            })
            .collect(),
        recent_members: members
            .into_iter()
            .map(|r| RecentMember {
                id: r.id,
                email: r.email,
                nickname: r.nickname,
                created_at: seoul_datetime(r.created_at, FMT),
            })
            .collect(),
        recent_admin_logs: logs
            .into_iter()
            .map(|r| RecentLog {
                admin_email: r.admin_email,
                method: r.method,
                path: r.path,
                created_at: seoul_datetime(r.created_at, FMT),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn bounds_roll_at_15_utc() {
        let before = Utc.with_ymd_and_hms(2026, 12, 9, 14, 59, 0).unwrap();
        let after = Utc.with_ymd_and_hms(2026, 12, 9, 15, 0, 0).unwrap();
        let (s1, e1) = seoul_today_bounds(before);
        assert_eq!(s1, Utc.with_ymd_and_hms(2026, 12, 8, 15, 0, 0).unwrap());
        assert_eq!(e1, Utc.with_ymd_and_hms(2026, 12, 9, 15, 0, 0).unwrap());
        let (s2, _) = seoul_today_bounds(after);
        assert_eq!(s2, e1);
    }
}
