//! 운영자 2단계 인증 (TOTP + 복구 코드, 이슈 #124).
//! TOTP 계산은 `totp-lite`(RFC 6238), 시크릿 암호화는 `aes-gcm`(AES-256-GCM)에 맡기고 직접 구현하지 않는다.

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};
use totp_lite::{totp_custom, Sha1, DEFAULT_STEP};

use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;

const ISSUER: &str = "AINoto";
const DIGITS: u32 = 6;
const KEY_ENV: &str = "TOTP_ENCRYPTION_KEY";
/// 개발·테스트에서 키가 없을 때만 쓰는 고정 키. production 은 부팅 때 거부한다
const DEV_KEY: [u8; 32] = *b"ainoto-dev-only-totp-key-000000!";
pub const RECOVERY_CODE_COUNT: usize = 8;

/// 시크릿 16바이트 난수를 base32(RFC4648, 패딩 없음)로 돌려준다.
pub fn generate_secret() -> String {
    base32::encode(
        base32::Alphabet::Rfc4648 { padding: false },
        uuid::Uuid::new_v4().as_bytes(),
    )
}

pub fn otpauth_uri(email: &str, secret: &str) -> String {
    format!(
        "otpauth://totp/{ISSUER}:{}?secret={secret}&issuer={ISSUER}&algorithm=SHA1&digits={DIGITS}&period=30",
        crate::app::services::auth::percent_encode(email)
    )
}

/// 6자리 숫자만 허용한다(복구 코드와 입력 종류를 가르는 기준이기도 하다).
pub fn is_totp_format(code: &str) -> bool {
    code.len() == DIGITS as usize && code.bytes().all(|b| b.is_ascii_digit())
}

/// 현재 시각 ±1 스텝(30초 × 3개 창)을 허용한다. 일치한 시간 스텝을 돌려준다.
/// 재사용은 막지 않으므로 인증에는 `consume_code` 를 쓴다.
pub fn verify_code(secret_base32: &str, code: &str) -> Option<u64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    verify_code_at(secret_base32, code, now)
}

pub fn verify_code_at(secret_base32: &str, code: &str, now: u64) -> Option<u64> {
    if !is_totp_format(code) {
        return None;
    }
    let secret = base32::decode(base32::Alphabet::Rfc4648 { padding: false }, secret_base32)?;
    // 창 3개를 모두 계산해 일치 위치로 응답 시간이 갈리지 않게 한다
    let mut matched = None;
    for t in [now.saturating_sub(DEFAULT_STEP), now, now + DEFAULT_STEP] {
        if totp_custom::<Sha1>(DEFAULT_STEP, DIGITS, &secret, t) == code {
            matched = Some(t / DEFAULT_STEP);
        }
    }
    matched
}

/// 사용자가 붙여 넣은 복구 코드를 비교용으로 정리한다(공백·하이픈 제거, 소문자).
pub fn normalize_recovery(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_lowercase()
}

pub fn hash_recovery_code(code: &str) -> String {
    format!("{:x}", Sha256::digest(code.as_bytes()))
}

/// 12자리 hex 복구 코드 8개(중복 없음). 평문은 발급 화면에서 1회만 보여준다.
pub fn generate_recovery_codes() -> Vec<String> {
    let mut codes: Vec<String> = Vec::with_capacity(RECOVERY_CODE_COUNT);
    while codes.len() < RECOVERY_CODE_COUNT {
        let c = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        if !codes.contains(&c) {
            codes.push(c);
        }
    }
    codes
}

/// 화면 표시용 `abcd-ef01-2345`
pub fn display_code(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect::<Vec<_>>()
        .join("-")
}

// ---- 시크릿 암호화 ----

/// `TOTP_ENCRYPTION_KEY`(base64 32바이트). 개발·테스트에서 비어 있으면 고정 개발 키.
pub fn key() -> Result<[u8; 32], String> {
    parse_key(std::env::var(KEY_ENV).ok().as_deref(), false)
}

fn parse_key(raw: Option<&str>, strict: bool) -> Result<[u8; 32], String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None if !strict => Ok(DEV_KEY),
        None => Err(format!("production 에서는 {KEY_ENV} 가 필요합니다.")),
        Some(s) => STANDARD
            .decode(s)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| format!("{KEY_ENV} 는 base64 로 인코딩한 32바이트여야 합니다.")),
    }
}

/// production 에서 키가 없거나 형식이 틀리면 오류(부팅 거부용).
pub fn check_key(is_production: bool) -> Result<(), String> {
    parse_key(std::env::var(KEY_ENV).ok().as_deref(), is_production).map(|_| ())
}

/// (암호문 base64, nonce hex 24자)
pub fn encrypt_secret(plaintext: &str, key: &[u8; 32]) -> Result<(String, String), String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let nonce_bytes: [u8; 12] = uuid::Uuid::new_v4().as_bytes()[..12]
        .try_into()
        .map_err(|_| "nonce 생성 실패".to_string())?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_bytes())
        .map_err(|_| "시크릿 암호화 실패".to_string())?;
    Ok((STANDARD.encode(ct), hex(&nonce_bytes)))
}

pub fn decrypt_secret(ciphertext: &str, nonce_hex: &str, key: &[u8; 32]) -> Result<String, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| e.to_string())?;
    let nonce = unhex(nonce_hex)
        .filter(|n| n.len() == 12)
        .ok_or("nonce 형식 오류")?;
    let ct = STANDARD.decode(ciphertext).map_err(|e| e.to_string())?;
    let pt = cipher
        .decrypt(Nonce::from_slice(&nonce), ct.as_slice())
        .map_err(|_| "시크릿 복호화 실패(키 불일치 또는 변조)".to_string())?;
    String::from_utf8(pt).map_err(|e| e.to_string())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

// ---- DB ----

/// 저장된 TOTP 행. `enabled` 가 false 면 등록 중(로그인에 요구하지 않음).
pub struct TotpRow {
    pub secret: String,
    pub enabled: bool,
}

pub async fn find(pool: &DbPool, user_id: i64) -> Result<Option<TotpRow>, String> {
    let row: Option<(String, String, bool)> = crate::framework::dialect::query_as(
        "SELECT secret_encrypted, nonce, enabled_at IS NOT NULL FROM admin_totp WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((ct, nonce, enabled)) = row else {
        return Ok(None);
    };
    let secret = decrypt_secret(&ct, &nonce, &key()?)?;
    Ok(Some(TotpRow { secret, enabled }))
}

/// 로그인에 TOTP 를 요구하는지(활성화된 행이 있는지). 복호화는 하지 않는다.
pub async fn is_enabled(pool: &DbPool, user_id: i64) -> Result<bool, sqlx::Error> {
    crate::framework::dialect::query_scalar::<i64>(
        "SELECT COUNT(*) FROM admin_totp WHERE user_id = ? AND enabled_at IS NOT NULL",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .map(|n| n > 0)
}

/// 등록 중 시크릿을 새로 저장한다(이미 있으면 덮어쓰지 않는다 → 새로고침해도 QR 이 같다).
pub async fn create_pending(pool: &DbPool, user_id: i64, secret: &str) -> Result<(), String> {
    let (ct, nonce) = encrypt_secret(secret, &key()?)?;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore(
            "admin_totp",
            "user_id, secret_encrypted, nonce",
            "?, ?, ?",
        ),
    ))
    .bind(user_id)
    .bind(ct)
    .bind(nonce)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 코드를 확인하고 1회용으로 소모한다. 이미 쓴 스텝이거나 그보다 이전 코드면 false.
/// 조건부 UPDATE 한 번으로 처리해 같은 코드가 동시에 들어와도 하나만 통과한다.
pub async fn consume_code(
    pool: &DbPool,
    user_id: i64,
    secret_base32: &str,
    code: &str,
) -> Result<bool, sqlx::Error> {
    let Some(step) = verify_code(secret_base32, code).and_then(|s| i64::try_from(s).ok()) else {
        return Ok(false);
    };
    let n = crate::framework::dialect::query(
        "UPDATE admin_totp SET last_used_step = ? \
         WHERE user_id = ? AND (last_used_step IS NULL OR last_used_step < ?)",
    )
    .bind(step)
    .bind(user_id)
    .bind(step)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// 활성화하고 복구 코드를 새로 발급한다(평문 반환). 한 트랜잭션.
pub async fn enable(pool: &DbPool, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE admin_totp SET enabled_at = {UTC_NOW} WHERE user_id = ?"
    )))
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    let codes = replace_recovery_codes(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(codes)
}

pub async fn regenerate_recovery(pool: &DbPool, user_id: i64) -> Result<Vec<String>, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let codes = replace_recovery_codes(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(codes)
}

async fn replace_recovery_codes(
    tx: &mut sqlx::Transaction<'_, crate::framework::db::Db>,
    user_id: i64,
) -> Result<Vec<String>, sqlx::Error> {
    crate::framework::dialect::query("DELETE FROM admin_recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
    let codes = generate_recovery_codes();
    for c in &codes {
        crate::framework::dialect::query(
            "INSERT INTO admin_recovery_codes (user_id, code_hash) VALUES (?, ?)",
        )
        .bind(user_id)
        .bind(hash_recovery_code(c))
        .execute(&mut **tx)
        .await?;
    }
    Ok(codes)
}

/// 복구 코드를 1회용으로 소모한다. 이미 썼거나 없으면 false.
pub async fn consume_recovery(
    pool: &DbPool,
    user_id: i64,
    input: &str,
) -> Result<bool, sqlx::Error> {
    let code = normalize_recovery(input);
    if code.len() != 12 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let n = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE admin_recovery_codes SET used_at = {UTC_NOW} \
         WHERE user_id = ? AND code_hash = ? AND used_at IS NULL"
    )))
    .bind(user_id)
    .bind(hash_recovery_code(&code))
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

pub async fn remaining_recovery(pool: &DbPool, user_id: i64) -> Result<i64, sqlx::Error> {
    crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM admin_recovery_codes WHERE user_id = ? AND used_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// TOTP 와 복구 코드를 모두 지운다.
pub async fn disable(pool: &DbPool, user_id: i64) -> Result<(), sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    crate::framework::dialect::query("DELETE FROM admin_recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    crate::framework::dialect::query("DELETE FROM admin_totp WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// 등록용 QR(SVG)을 `data:` URI 로 만든다. 파일로 저장하지 않는다.
pub fn qr_data_uri(uri: &str) -> Option<String> {
    let svg = qrcode::QrCode::new(uri.as_bytes())
        .ok()?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .build();
    Some(format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "JBSWY3DPEHPK3PXP";

    fn code_at(secret: &str, t: u64) -> String {
        let s = base32::decode(base32::Alphabet::Rfc4648 { padding: false }, secret).unwrap();
        totp_custom::<Sha1>(DEFAULT_STEP, DIGITS, &s, t)
    }

    #[test]
    fn accepts_current_and_adjacent_steps_only() {
        let now = 1_700_000_000;
        for t in [now - 30, now, now + 30] {
            assert!(verify_code_at(SECRET, &code_at(SECRET, t), now).is_some());
        }
        assert!(verify_code_at(SECRET, &code_at(SECRET, now - 90), now).is_none());
        assert!(verify_code_at(SECRET, &code_at(SECRET, now + 90), now).is_none());
    }

    #[test]
    fn rejects_malformed_codes() {
        let now = 1_700_000_000;
        let good = code_at(SECRET, now);
        assert!(verify_code_at(SECRET, &good[..5], now).is_none());
        assert!(verify_code_at(SECRET, &format!("{good}0"), now).is_none());
        assert!(verify_code_at(SECRET, "12a456", now).is_none());
        assert!(verify_code_at(SECRET, "", now).is_none());
        assert!(verify_code_at("not base32 !!", &good, now).is_none());
    }

    #[test]
    fn generated_secret_round_trips() {
        let s = generate_secret();
        assert_eq!(s.len(), 26);
        let now = 1_700_000_000;
        assert!(verify_code_at(&s, &code_at(&s, now), now).is_some());
        assert!(otpauth_uri("a@b.c", &s).contains(&format!("secret={s}")));
    }

    #[test]
    fn encrypt_round_trip_and_tamper() {
        let key = [7u8; 32];
        let (ct, nonce) = encrypt_secret(SECRET, &key).unwrap();
        assert!(!ct.contains(SECRET));
        assert_eq!(nonce.len(), 24);
        assert_eq!(decrypt_secret(&ct, &nonce, &key).unwrap(), SECRET);
        assert!(decrypt_secret(&ct, &nonce, &[8u8; 32]).is_err());
    }

    #[test]
    fn key_rules() {
        assert!(parse_key(None, false).is_ok());
        assert!(parse_key(None, true).is_err());
        assert!(parse_key(Some("c2hvcnQ="), true).is_err());
        assert!(parse_key(Some(&STANDARD.encode([1u8; 32])), true).is_ok());
    }

    #[test]
    fn recovery_codes_are_unique_hex12_and_hashed() {
        let codes = generate_recovery_codes();
        assert_eq!(codes.len(), 8);
        assert!(codes
            .iter()
            .all(|c| c.len() == 12 && c.bytes().all(|b| b.is_ascii_hexdigit())));
        assert_eq!(hash_recovery_code("abc").len(), 64);
        assert_eq!(normalize_recovery(" AbCd-EF01-2345 "), "abcdef012345");
        assert_eq!(display_code("abcdef012345"), "abcd-ef01-2345");
    }
}
