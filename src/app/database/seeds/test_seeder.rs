//! 성능 점검용 테스트 데이터 시더: `cargo spark db:seed TestSeeder`
//! 운영자 2명, 회원 5명, 게시판 1개(`seed-test`)에 글 1000개를 넣는다.
//! 비밀번호는 `TEST_SEED_PASSWORD` 환경변수로만 받는다(코드에 하드코딩 금지).
//! 멱등: 계정은 INSERT IGNORE, 글은 시드 게시판의 부족분만 채운다.
//! 운영 환경(`APP_ENV=production`)에서는 실행을 거부한다.

use crate::framework::core::AppError;
use crate::framework::db::Db;
use crate::framework::db::DbPool;
use crate::framework::dialect::{insert_ignore, interval, UTC_NOW};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Argon2,
};
use sqlx::QueryBuilder;

const ADMIN_COUNT: usize = 2;
const MEMBER_COUNT: usize = 5;
const POST_COUNT: i64 = 1000;
const BATCH: usize = 100;
const BOARD_SLUG: &str = "seed-test";
const MIN_PASSWORD: usize = 8;
const MAX_PASSWORD: usize = 72;

/// (email, nickname, role) 목록: admin1..2, member1..5
fn seed_users() -> Vec<(String, String, &'static str)> {
    let admins = (1..=ADMIN_COUNT).map(|i| {
        (
            format!("seed-admin{i}@example.com"),
            format!("시드운영자{i}"),
            "admin",
        )
    });
    let members = (1..=MEMBER_COUNT).map(|i| {
        (
            format!("seed-member{i}@example.com"),
            format!("시드회원{i}"),
            "member",
        )
    });
    admins.chain(members).collect()
}

/// n번째(1부터) 글의 (제목, 본문 HTML, 요약)
fn make_post(n: i64) -> (String, String, String) {
    let title = format!("성능 점검용 테스트 글 {n}");
    let body = format!(
        "이 글은 성능 점검을 위해 생성된 {n}번째 테스트 글입니다. 목록·검색·페이지네이션 동작 확인에 사용합니다."
    );
    let content = format!("<p>{body}</p><p>본문 문단 {n}-2</p>");
    (title, content, body)
}

fn validate_password(password: &str) -> Result<(), String> {
    let n = password.chars().count();
    if (MIN_PASSWORD..=MAX_PASSWORD).contains(&n) {
        Ok(())
    } else {
        Err(format!(
            "TEST_SEED_PASSWORD 는 {MIN_PASSWORD}~{MAX_PASSWORD}자여야 합니다"
        ))
    }
}

fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("비밀번호 해시 실패: {e}"))
}

fn db_err(what: &str, e: sqlx::Error) -> AppError {
    AppError::msg(format!("{what} 실패: {e}"))
}

pub async fn run(db: &DbPool) -> Result<(), AppError> {
    if std::env::var("APP_ENV").is_ok_and(|v| v == "production") {
        return Err(AppError::msg(
            "운영 환경에서는 TestSeeder 를 실행할 수 없습니다",
        ));
    }
    let password = std::env::var("TEST_SEED_PASSWORD").unwrap_or_default();
    if password.is_empty() {
        return Err(AppError::msg("TEST_SEED_PASSWORD 환경변수를 설정하세요"));
    }
    validate_password(&password).map_err(AppError::msg)?;
    // 해시는 한 번만 계산해 7개 계정이 공유한다(솔트가 같아도 검증에는 문제 없음).
    let hash = hash_password(&password).map_err(AppError::msg)?;

    for (email, nickname, role) in seed_users() {
        crate::framework::dialect::query(sqlx::AssertSqlSafe(insert_ignore(
            "users",
            "email, password_hash, nickname, role, status, email_verified_at",
            &format!("?, ?, ?, ?, 'active', {UTC_NOW}"),
        )))
        .bind(email)
        .bind(&hash)
        .bind(nickname)
        .bind(role)
        .execute(db)
        .await
        .map_err(|e| db_err("계정 생성", e))?;
    }
    println!("   -> 운영자 {ADMIN_COUNT}명, 회원 {MEMBER_COUNT}명 준비 완료");

    crate::framework::dialect::query(sqlx::AssertSqlSafe(insert_ignore(
        "boards",
        "slug, name, description",
        "?, '테스트 시드', '성능 점검용'",
    )))
    .bind(BOARD_SLUG)
    .execute(db)
    .await
    .map_err(|e| db_err("게시판 생성", e))?;
    let board_id: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM boards WHERE {}",
        crate::framework::dialect::eq_ci("slug")
    )))
    .bind(BOARD_SLUG)
    .fetch_one(db)
    .await
    .map_err(|e| db_err("게시판 조회", e))?;

    let user_ids: Vec<i64> = crate::framework::dialect::query_scalar(
        "SELECT id FROM users WHERE email LIKE 'seed-%@example.com' ORDER BY id",
    )
    .fetch_all(db)
    .await
    .map_err(|e| db_err("시드 계정 조회", e))?;
    if user_ids.is_empty() {
        return Err(AppError::msg("시드 계정을 찾지 못했습니다"));
    }

    let existing: i64 =
        crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM posts WHERE board_id = ?")
            .bind(board_id)
            .fetch_one(db)
            .await
            .map_err(|e| db_err("글 수 조회", e))?;
    if existing >= POST_COUNT {
        println!("   -> 이미 글 {existing}개 존재해 건너뜀 (변경 없음)");
        return Ok(());
    }

    let mut n = existing + 1;
    while n <= POST_COUNT {
        let end = (n + BATCH as i64 - 1).min(POST_COUNT);
        let mut qb: QueryBuilder<Db> = QueryBuilder::new(
            "INSERT INTO posts (board_id, user_id, title, content, summary, created_at) ",
        );
        qb.push_values(n..=end, |mut row, i| {
            let (title, content, summary) = make_post(i);
            // 최신 글이 큰 번호가 되도록 1분 간격으로 과거에서 현재 방향으로 분산
            row.push_bind(board_id)
                .push_bind(user_ids[(i as usize) % user_ids.len()])
                .push_bind(title)
                .push_bind(content)
                .push_bind(summary)
                .push(format!(
                    "{UTC_NOW} - {}",
                    interval(&(POST_COUNT - i).to_string(), "MINUTE")
                ));
        });
        qb.build()
            .execute(db)
            .await
            .map_err(|e| db_err("글 생성", e))?;
        n = end + 1;
    }
    println!(
        "   -> 글 {} 개 추가 (총 {POST_COUNT}개)",
        POST_COUNT - existing
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_users_are_2_admins_and_5_members_with_unique_emails() {
        let u = seed_users();
        assert_eq!(u.iter().filter(|x| x.2 == "admin").count(), 2);
        assert_eq!(u.iter().filter(|x| x.2 == "member").count(), 5);
        let mut emails: Vec<_> = u.iter().map(|x| x.0.clone()).collect();
        emails.sort();
        emails.dedup();
        assert_eq!(emails.len(), 7);
    }

    #[test]
    fn post_fits_column_limits_and_is_unique() {
        let (t1, c1, s1) = make_post(1);
        let (t2, _, _) = make_post(1000);
        assert_ne!(t1, t2);
        assert!(t1.chars().count() <= 200 && s1.chars().count() <= 300);
        assert!(c1.starts_with("<p>"));
    }

    #[test]
    fn password_length_is_validated() {
        assert!(validate_password("password1").is_ok());
        assert!(validate_password("short").is_err());
        assert!(validate_password(&"x".repeat(73)).is_err());
    }
}
