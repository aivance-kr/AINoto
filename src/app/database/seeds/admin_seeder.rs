//! 첫 운영자 계정 생성 시더: `cargo spark db:seed AdminSeeder`
//! `ADMIN_SEED_EMAIL`, `ADMIN_SEED_PASSWORD` 환경변수로만 받는다(코드에 하드코딩 금지).
//! 이미 같은 이메일이 있으면 아무것도 바꾸지 않는다(멱등).

use crate::framework::core::AppError;
use crate::framework::db::DbPool;
use crate::framework::dialect::{insert_ignore, UTC_NOW};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Argon2,
};

const MIN_PASSWORD: usize = 8;
const MAX_PASSWORD: usize = 72;

/// 시드 입력 검증 (순수 함수)
pub fn validate(email: &str, password: &str) -> Result<(), String> {
    let (local, domain) = email
        .split_once('@')
        .ok_or("ADMIN_SEED_EMAIL 형식이 올바르지 않습니다")?;
    if local.is_empty() || !domain.contains('.') || email.len() > 190 || email.contains(' ') {
        return Err("ADMIN_SEED_EMAIL 형식이 올바르지 않습니다".into());
    }
    let n = password.chars().count();
    if !(MIN_PASSWORD..=MAX_PASSWORD).contains(&n) {
        return Err(format!(
            "ADMIN_SEED_PASSWORD 는 {MIN_PASSWORD}~{MAX_PASSWORD}자여야 합니다"
        ));
    }
    Ok(())
}

fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("비밀번호 해시 실패: {e}"))
}

pub async fn run(db: &DbPool) -> Result<(), AppError> {
    let email = std::env::var("ADMIN_SEED_EMAIL").unwrap_or_default();
    let password = std::env::var("ADMIN_SEED_PASSWORD").unwrap_or_default();
    let email = email.trim();
    if email.is_empty() || password.is_empty() {
        return Err(AppError::msg(
            "ADMIN_SEED_EMAIL / ADMIN_SEED_PASSWORD 환경변수를 설정하세요",
        ));
    }
    if create(db, email, &password).await? {
        println!("   -> 운영자 계정 생성 완료");
    } else {
        println!("   -> 이미 존재하는 이메일이라 건너뜀 (변경 없음)");
    }
    Ok(())
}

/// 운영자 계정 생성. 같은 이메일이 이미 있으면 아무것도 바꾸지 않고 `false`.
pub async fn create(db: &DbPool, email: &str, password: &str) -> Result<bool, AppError> {
    validate(email, password).map_err(AppError::msg)?;
    let hash = hash_password(password).map_err(AppError::msg)?;

    let result = crate::framework::dialect::query(&insert_ignore(
        "users",
        "email, password_hash, nickname, role, status, email_verified_at",
        &format!("?, ?, '운영자', 'admin', 'active', {UTC_NOW}"),
    ))
    .bind(email)
    .bind(hash)
    .execute(db)
    .await
    .map_err(|e| AppError::msg(format!("운영자 생성 실패: {e}")))?;

    Ok(result.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_email_and_password_length() {
        assert!(validate("admin@example.com", "password1").is_ok());
        assert!(validate("admin", "password1").is_err());
        assert!(validate("admin@example.com", "short").is_err());
        assert!(validate("admin@example.com", &"x".repeat(73)).is_err());
    }

    #[test]
    fn hash_is_argon2_and_salted() {
        let a = hash_password("password1").unwrap();
        let b = hash_password("password1").unwrap();
        assert!(a.starts_with("$argon2"));
        assert_ne!(a, b);
    }
}
