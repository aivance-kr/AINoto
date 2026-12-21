//! 대용량 성능 측정용 더미 글 시더 (이슈 #274)
//! - 넣기: `cargo spark db:seed PerfSeeder` (운영 바이너리는 `./ainoto db:seed PerfSeeder`)
//! - 지우기: `cargo spark db:seed PerfCleanup`
//!
//! 더미 글은 전용 게시판(`perf-test`)에만 넣는다. 지울 때는 이 게시판의 글과 게시판만 지우므로
//! 기존 게시판·글은 건드리지 않는다. 설명(`MARKER`)이 다른 같은 slug 게시판은 실제 게시판으로 보고 손대지 않는다.
//! 글쓴이는 기존 첫 운영자 계정이다(계정을 새로 만들지 않는다).
//!
//! 환경변수
//! - `PERF_SEED_COUNT`: 목표 글 수(기본 50000, 1~1000000). 멱등: 부족분만 채운다.
//! - `PERF_SEED_ALLOW_PRODUCTION=true`: `APP_ENV=production` 에서 실행하려면 필요(넣기·지우기 모두).

use crate::framework::core::AppError;
use crate::framework::db::{Db, DbPool};
use crate::framework::dialect::{interval, query, query_scalar, UTC_NOW};
use sqlx::QueryBuilder;

pub const BOARD_SLUG: &str = "perf-test";
/// 이 시더가 만든 게시판임을 표시한다. 정리 때 이 값이 같아야만 지운다.
pub const MARKER: &str = "PerfSeeder 더미 데이터 (PerfCleanup 으로 삭제)";
const DEFAULT_COUNT: i64 = 50_000;
const MAX_COUNT: i64 = 1_000_000;
const INSERT_BATCH: i64 = 500;
const DELETE_BATCH: i64 = 1_000;

/// 검색 측정용 단어. n번째 글에는 `WORDS[n % len]` 과 `WORDS[(n / len) % len]` 이 들어간다
/// (단어별로 약 1/len 이 제목에 걸린다). `없는검색어` 같은 단어로는 전 행 스캔 비용을 잴 수 있다.
const WORDS: [&str; 10] = [
    "알파",
    "브라보",
    "찰리",
    "델타",
    "에코",
    "폭스트롯",
    "골프",
    "호텔",
    "인디아",
    "줄리엣",
];

fn db_err(what: &str, e: sqlx::Error) -> AppError {
    AppError::msg(format!("{what} 실패: {e}"))
}

/// 운영 환경이면 명시적 허용 변수가 있어야 한다.
fn check_env(app_env: Option<&str>, allow: Option<&str>) -> Result<(), String> {
    let is_prod = app_env.is_some_and(|v| v.eq_ignore_ascii_case("production"));
    if is_prod && allow != Some("true") {
        return Err(
            "운영 환경에서는 PERF_SEED_ALLOW_PRODUCTION=true 를 함께 지정해야 합니다".into(),
        );
    }
    Ok(())
}

fn env_guard() -> Result<(), AppError> {
    check_env(
        std::env::var("APP_ENV").ok().as_deref(),
        std::env::var("PERF_SEED_ALLOW_PRODUCTION").ok().as_deref(),
    )
    .map_err(AppError::msg)
}

/// `PERF_SEED_COUNT` 해석. 비었으면 기본값, 범위 밖·숫자 아님은 오류.
fn parse_count(raw: Option<&str>) -> Result<i64, String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_COUNT);
    };
    match s.parse::<i64>() {
        Ok(n) if (1..=MAX_COUNT).contains(&n) => Ok(n),
        _ => Err(format!(
            "PERF_SEED_COUNT 는 1~{MAX_COUNT} 사이 정수여야 합니다"
        )),
    }
}

/// n번째(1부터) 글의 (제목, 본문 HTML, 요약). 본문은 실제 글처럼 1KB 남짓으로 만든다.
fn make_post(n: i64) -> (String, String, String) {
    let len = WORDS.len() as i64;
    let w1 = WORDS[(n % len) as usize];
    let w2 = WORDS[((n / len) % len) as usize];
    let title = format!("성능 측정 더미 글 {n} {w1}");
    let summary = format!("성능 측정용 {n}번째 더미 글입니다. 키워드 {w1}, {w2}.");
    let para = format!(
        "이 문단은 목록·검색·페이지네이션 응답 시간을 재기 위해 생성된 더미 본문입니다. 키워드는 {w2} 입니다."
    );
    let content = format!("<p>{summary}</p>{}", format!("<p>{para}</p>").repeat(8));
    (title, content, summary)
}

async fn board_id(db: &DbPool) -> Result<Option<(i64, Option<String>)>, AppError> {
    let row: Option<(i64, Option<String>)> =
        crate::framework::dialect::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, description FROM boards WHERE {}",
            crate::framework::dialect::eq_ci("slug")
        )))
        .bind(BOARD_SLUG)
        .fetch_optional(db)
        .await
        .map_err(|e| db_err("게시판 조회", e))?;
    Ok(row)
}

/// 같은 slug 의 게시판이 이 시더 것인지 확인한다(실제 게시판 보호).
fn ensure_ours(desc: Option<&str>) -> Result<(), AppError> {
    if desc == Some(MARKER) {
        Ok(())
    } else {
        Err(AppError::msg(format!(
            "'{BOARD_SLUG}' 게시판이 이미 있지만 PerfSeeder 가 만든 게시판이 아닙니다. 건드리지 않습니다"
        )))
    }
}

pub async fn run(db: &DbPool) -> Result<(), AppError> {
    env_guard()?;
    let target =
        parse_count(std::env::var("PERF_SEED_COUNT").ok().as_deref()).map_err(AppError::msg)?;

    let author: Option<i64> =
        query_scalar("SELECT id FROM users WHERE role = 'admin' ORDER BY id LIMIT 1")
            .fetch_optional(db)
            .await
            .map_err(|e| db_err("운영자 조회", e))?;
    let author = author
        .ok_or_else(|| AppError::msg("운영자 계정이 없습니다. AdminSeeder 를 먼저 실행하세요"))?;

    let board = match board_id(db).await? {
        Some((id, desc)) => {
            ensure_ours(desc.as_deref())?;
            id
        }
        None => {
            query("INSERT INTO boards (slug, name, description) VALUES (?, '성능 측정(더미)', ?)")
                .bind(BOARD_SLUG)
                .bind(MARKER)
                .execute(db)
                .await
                .map_err(|e| db_err("게시판 생성", e))?;
            board_id(db)
                .await?
                .map(|(id, _)| id)
                .ok_or_else(|| AppError::msg("게시판 생성 후 조회 실패"))?
        }
    };

    let existing: i64 = query_scalar("SELECT COUNT(*) FROM posts WHERE board_id = ?")
        .bind(board)
        .fetch_one(db)
        .await
        .map_err(|e| db_err("글 수 조회", e))?;
    if existing >= target {
        println!("   -> 이미 글 {existing}개 존재해 건너뜀 (변경 없음)");
        return Ok(());
    }

    let mut n = existing + 1;
    while n <= target {
        let end = (n + INSERT_BATCH - 1).min(target);
        let mut qb: QueryBuilder<Db> = QueryBuilder::new(
            "INSERT INTO posts (board_id, user_id, title, content, summary, created_at) ",
        );
        qb.push_values(n..=end, |mut row, i| {
            let (title, content, summary) = make_post(i);
            // 번호가 클수록 최신 글이 되도록 1분 간격으로 분산
            row.push_bind(board)
                .push_bind(author)
                .push_bind(title)
                .push_bind(content)
                .push_bind(summary)
                .push(format!(
                    "{UTC_NOW} - {}",
                    interval(&(target - i).to_string(), "MINUTE")
                ));
        });
        qb.build()
            .execute(db)
            .await
            .map_err(|e| db_err("글 생성", e))?;
        if end % 10_000 == 0 {
            println!("   -> {end}/{target}");
        }
        n = end + 1;
    }
    println!(
        "   -> 글 {}개 추가 (게시판 /b/{BOARD_SLUG}, 총 {target}개)",
        target - existing
    );
    Ok(())
}

/// 더미 게시판의 글을 조금씩 지운 뒤 게시판을 지운다(한 번에 지워 긴 잠금이 생기지 않게).
/// 딸린 행(조회 기록·태그·댓글 등)은 FK CASCADE 로 함께 지워진다.
pub async fn cleanup(db: &DbPool) -> Result<(), AppError> {
    env_guard()?;
    let Some((board, desc)) = board_id(db).await? else {
        println!("   -> '{BOARD_SLUG}' 게시판이 없어 건너뜀 (변경 없음)");
        return Ok(());
    };
    ensure_ours(desc.as_deref())?;

    // MySQL 은 같은 테이블 서브쿼리에 LIMIT 를 못 쓰므로 파생 테이블로 한 번 감싼다(PostgreSQL 도 허용)
    let sql = "DELETE FROM posts WHERE id IN \
               (SELECT id FROM (SELECT id FROM posts WHERE board_id = ? ORDER BY id LIMIT ?) t)";
    let mut total = 0u64;
    loop {
        let done = query(sql)
            .bind(board)
            .bind(DELETE_BATCH)
            .execute(db)
            .await
            .map_err(|e| db_err("글 삭제", e))?
            .rows_affected();
        if done == 0 {
            break;
        }
        total += done;
    }
    query("DELETE FROM boards WHERE id = ?")
        .bind(board)
        .execute(db)
        .await
        .map_err(|e| db_err("게시판 삭제", e))?;
    println!("   -> 더미 글 {total}개와 '{BOARD_SLUG}' 게시판 삭제");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_requires_explicit_allow() {
        assert!(check_env(Some("production"), None).is_err());
        assert!(check_env(Some("PRODUCTION"), Some("1")).is_err());
        assert!(check_env(Some("production"), Some("true")).is_ok());
        assert!(check_env(Some("development"), None).is_ok());
        assert!(check_env(None, None).is_ok());
    }

    #[test]
    fn count_defaults_and_bounds() {
        assert_eq!(parse_count(None), Ok(DEFAULT_COUNT));
        assert_eq!(parse_count(Some(" ")), Ok(DEFAULT_COUNT));
        assert_eq!(parse_count(Some("1200")), Ok(1200));
        assert!(parse_count(Some("0")).is_err());
        assert!(parse_count(Some("abc")).is_err());
        assert!(parse_count(Some("1000001")).is_err());
    }

    #[test]
    fn post_fits_columns_and_carries_keywords() {
        let (title, content, summary) = make_post(MAX_COUNT);
        assert!(title.chars().count() <= 200);
        assert!(summary.chars().count() <= 300);
        assert!(content.len() > 1000);
        let (t1, c1, _) = make_post(13);
        assert!(t1.contains("델타") && c1.contains("브라보"));
    }

    #[test]
    fn only_marked_board_is_touched() {
        assert!(ensure_ours(Some(MARKER)).is_ok());
        assert!(ensure_ours(Some("실제 게시판")).is_err());
        assert!(ensure_ours(None).is_err());
    }
}
