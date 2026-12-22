//! 사이트 설정·메뉴 스냅샷 (이슈 #153). DB 값을 읽어 전역 뷰 값(`site`, `app_name`)으로 등록한다.
//! 다중 인스턴스는 `SiteSyncFilter` 가 주기적으로 다시 읽는다(테마 오버레이와 같은 방식).

use crate::app::models::menu::Menu;
use crate::app::services::redirect;
use crate::framework::db::DbPool;
use crate::framework::view_globals;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::RwLock;

pub const KEY_SITE_NAME: &str = "site_name";
pub const KEY_LOGO: &str = "logo";
pub const KEY_FOOTER: &str = "footer_text";
pub const KEY_SNS: &str = "sns";
pub const KEY_INDEXNOW: &str = "indexnow_key";
/// 채팅 사용 여부. `1` 이면 켜짐, 행이 없으면 꺼짐(이슈 #39)
pub const KEY_CHAT_ENABLED: &str = "chat_enabled";
/// AIVoca 위젯(이슈 #51). 내장 채팅과 따로 켜고 끈다. `1` 이면 켜짐, 행이 없으면 꺼짐
pub const KEY_AIVOCA_ENABLED: &str = "aivoca_enabled";
pub const KEY_AIVOCA_SERVER_URL: &str = "aivoca_server_url";
pub const KEY_AIVOCA_SITE_KEY: &str = "aivoca_site_key";
/// 채팅 메시지 보존 일수. 없으면 기본값, 0 은 무기한
pub const KEY_CHAT_RETENTION: &str = "chat_retention_days";
pub const KEY_UPLOAD_IMAGE_MB: &str = "upload_image_max_mb";
pub const KEY_UPLOAD_FILE_MB: &str = "upload_file_max_mb";
pub const KEY_UPLOAD_ORPHAN: &str = "upload_orphan_max";
pub const KEY_UPLOAD_ORPHAN_MB: &str = "upload_orphan_max_mb";
pub const KEY_UPLOAD_RATE: &str = "upload_rate_per_min";

/// 운영자가 화면에서 바꾸는 업로드 한도. 값 순서: DB → `env`(구버전 `.env` 호환) → `default`
pub struct Limit {
    pub key: &'static str,
    pub env: &'static str,
    pub default: u64,
    pub label: &'static str,
    /// 요청 본문 크기(MB) 항목은 `MAX_BODY_MB` 를 넘길 수 없다
    pub body_bound: bool,
}

const fn limit(
    key: &'static str,
    env: &'static str,
    default: u64,
    label: &'static str,
    body_bound: bool,
) -> Limit {
    Limit {
        key,
        env,
        default,
        label,
        body_bound,
    }
}

pub const LIMITS: [Limit; 5] = [
    limit(
        KEY_UPLOAD_IMAGE_MB,
        "UPLOAD_IMAGE_MAX_MB",
        5,
        "이미지 1개 최대 크기(MB)",
        true,
    ),
    limit(
        KEY_UPLOAD_FILE_MB,
        "UPLOAD_FILE_MAX_MB",
        10,
        "첨부파일 1개 최대 크기(MB)",
        true,
    ),
    limit(
        KEY_UPLOAD_ORPHAN,
        "UPLOAD_ORPHAN_MAX",
        20,
        "글에 쓰지 않은 이미지 개수 한도(회원별)",
        false,
    ),
    limit(
        KEY_UPLOAD_ORPHAN_MB,
        "UPLOAD_ORPHAN_MAX_MB",
        50,
        "글에 쓰지 않은 이미지 용량 한도(회원별, MB)",
        false,
    ),
    limit(
        KEY_UPLOAD_RATE,
        "UPLOAD_RATE_PER_MIN",
        30,
        "분당 이미지 업로드 횟수(회원별)",
        false,
    ),
];
/// 본문 크기와 무관한 한도 항목의 상한
pub const MAX_LIMIT: u64 = 10_000;

/// DB 값이 없을 때 쓰는 값: `.env` → 기본값
pub fn limit_fallback(l: &Limit) -> u64 {
    std::env::var(l.env)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(l.default)
}

/// 지금 적용되는 업로드 한도
pub fn limit_value(key: &str) -> u64 {
    let l = LIMITS
        .iter()
        .find(|l| l.key == key)
        .expect("LIMITS 에 등록된 키");
    option(key)
        .and_then(|v| v.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or_else(|| limit_fallback(l))
}

/// 스냅샷에 담긴 운영 설정 값(한도·IndexNow 키). DB 에 없으면 `None`
pub fn option(key: &str) -> Option<String> {
    SNAPSHOT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.options.get(key).cloned())
}

/// 채팅을 켰는가(이슈 #39). 설정이 없으면 꺼짐이다.
pub fn chat_enabled() -> bool {
    option(KEY_CHAT_ENABLED).as_deref() == Some("1")
}

/// 채팅 화면으로 가는 메뉴 주소인가
fn is_chat_url(url: &str) -> bool {
    url == "/chat" || url.starts_with("/chat/")
}

/// 한도 입력값: 빈 값은 "설정 없음", 그 외에는 1~`max` 정수
pub fn validate_limit(raw: &str, max: u64) -> Result<Option<String>, ()> {
    let v = raw.trim();
    if v.is_empty() {
        return Ok(None);
    }
    match v.parse::<u64>() {
        Ok(n) if (1..=max).contains(&n) => Ok(Some(n.to_string())),
        _ => Err(()),
    }
}

pub const MAX_SITE_NAME: usize = 60;
pub const MAX_FOOTER: usize = 500;
pub const MAX_SNS: usize = 6;
pub const MAX_SNS_LABEL: usize = 20;
pub const MAX_URL: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SnsLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MenuLink {
    pub label: String,
    pub url: String,
    pub external: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteSnapshot {
    pub site_name: Option<String>,
    pub logo_url: Option<String>,
    pub footer_text: Option<String>,
    pub sns: Vec<SnsLink>,
    pub menus: Vec<MenuLink>,
    pub options: BTreeMap<String, String>,
}

static SNAPSHOT: RwLock<Option<SiteSnapshot>> = RwLock::new(None);

/// 사이트명이 설정돼 있으면 그 값, 없으면 `APP_NAME`.
pub fn site_name() -> String {
    SNAPSHOT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.site_name.clone())
        .unwrap_or_else(|| crate::framework::config::AppConfig::get().app_name.clone())
}

/// 설정과 활성 메뉴를 DB 에서 읽는다.
pub async fn load(pool: &DbPool) -> Result<SiteSnapshot, sqlx::Error> {
    let rows: Vec<(String, String)> =
        crate::framework::dialect::query_as("SELECT setting_key, value FROM site_settings")
            .fetch_all(pool)
            .await?;
    let get = |k: &str| {
        rows.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let sns = get(KEY_SNS)
        .and_then(|j| serde_json::from_str::<Vec<SnsLink>>(&j).ok())
        .unwrap_or_default();
    let menus: Vec<Menu> = crate::framework::dialect::query_as(
        "SELECT * FROM menus WHERE enabled = ? ORDER BY sort_order, id",
    )
    .bind(true)
    .fetch_all(pool)
    .await?;
    let options = LIMITS
        .iter()
        .map(|l| l.key)
        .chain([
            KEY_INDEXNOW,
            KEY_CHAT_ENABLED,
            KEY_AIVOCA_ENABLED,
            KEY_AIVOCA_SERVER_URL,
            KEY_AIVOCA_SITE_KEY,
        ])
        .filter_map(|k| get(k).map(|v| (k.to_string(), v)))
        .collect();
    let chat_on = get(KEY_CHAT_ENABLED).as_deref() == Some("1");
    Ok(SiteSnapshot {
        options,
        site_name: get(KEY_SITE_NAME),
        logo_url: get(KEY_LOGO),
        footer_text: get(KEY_FOOTER),
        sns,
        menus: menus
            .into_iter()
            // 채팅이 꺼져 있으면 404 로 가는 링크를 보이지 않는다(메뉴 설정은 그대로 둔다)
            .filter(|m| chat_on || !is_chat_url(&m.url))
            .map(|m| MenuLink {
                external: is_external(&m.url),
                label: m.label,
                url: m.url,
            })
            .collect(),
    })
}

/// 스냅샷을 보관하고 전역 뷰 값(`site`, `app_name`)으로 등록한다.
pub fn publish(s: &SiteSnapshot) {
    view_globals::set(
        "site",
        minijinja::Value::from_serialize(json!({
            "logo_url": s.logo_url,
            "footer_text": s.footer_text,
            "sns": s.sns,
            "menus": s.menus,
        })),
    );
    match &s.site_name {
        Some(n) => view_globals::set("app_name", minijinja::Value::from(n.clone())),
        None => view_globals::remove("app_name"),
    }
    *SNAPSHOT.write().unwrap_or_else(|e| e.into_inner()) = Some(s.clone());
}

/// DB 를 다시 읽어 등록한다. 실패하면 직전 값을 그대로 둔다.
pub async fn refresh(pool: &DbPool) -> Result<(), sqlx::Error> {
    let s = load(pool).await?;
    publish(&s);
    Ok(())
}

/// 설정 한 줄을 저장한다. `None`·빈 문자열이면 행을 지운다.
pub async fn set_setting(pool: &DbPool, key: &str, value: Option<&str>) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    crate::framework::dialect::query("DELETE FROM site_settings WHERE setting_key = ?")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        crate::framework::dialect::query(
            "INSERT INTO site_settings (setting_key, value) VALUES (?, ?)",
        )
        .bind(key)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// 테스트 정리용: 보관 스냅샷과 전역 뷰 값을 지운다.
#[cfg(test)]
pub fn reset_for_tests() {
    *SNAPSHOT.write().unwrap_or_else(|e| e.into_inner()) = None;
    view_globals::remove("site");
    view_globals::remove("app_name");
}

pub fn is_external(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// 사이트명: 앞뒤 공백 제거 후 1~60자.
pub fn validate_site_name(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("사이트명을 입력하세요.");
    }
    if v.chars().count() > MAX_SITE_NAME {
        return Err("사이트명은 60자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

/// 푸터 문구: 줄바꿈을 `\n` 으로 통일, 500자 이하. 빈 문자열은 "설정 없음"이다.
pub fn validate_footer(raw: &str) -> Result<String, &'static str> {
    let v = raw.replace("\r\n", "\n").replace('\r', "\n");
    let v = v.trim();
    if v.chars().count() > MAX_FOOTER {
        return Err("푸터 문구는 500자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

fn bad_chars(v: &str) -> bool {
    v.chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

/// 외부 주소: `http(s)://호스트…` 만, 공백·제어문자·`\` 없음, 500자 이하.
fn validate_external(v: &str) -> Result<String, &'static str> {
    if v.chars().count() > MAX_URL || bad_chars(v) {
        return Err("주소에 공백·제어문자를 쓸 수 없고 500자 이하여야 합니다.");
    }
    let rest = v.split_once("://").map(|(_, r)| r).unwrap_or_default();
    if rest.is_empty() || rest.starts_with('/') {
        return Err("주소에 호스트가 없습니다.");
    }
    Ok(v.to_string())
}

/// 메뉴 링크: 내부 경로(`/`로 시작, 쿼리·`#` 없음) 또는 `http(s)` 주소만.
pub fn validate_link(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("주소를 입력하세요.");
    }
    if is_external(v) {
        return validate_external(v);
    }
    redirect::validate_path(v)
        .map_err(|_| "주소는 /로 시작하는 내부 경로이거나 http(s):// 주소여야 합니다.")
}

/// SNS 입력(이름, URL 쌍). 둘 다 빈 쌍은 건너뛰고, 하나만 비면 거부한다. 최대 6개.
pub fn validate_sns(pairs: &[(String, String)]) -> Result<Vec<SnsLink>, &'static str> {
    let mut out = Vec::new();
    for (label, url) in pairs {
        let (label, url) = (label.trim(), url.trim());
        if label.is_empty() && url.is_empty() {
            continue;
        }
        if label.is_empty() || url.is_empty() {
            return Err("SNS 는 이름과 주소를 함께 입력하세요.");
        }
        if label.chars().count() > MAX_SNS_LABEL || label.chars().any(char::is_control) {
            return Err("SNS 이름은 20자 이하여야 합니다.");
        }
        if !is_external(url) {
            return Err("SNS 주소는 http:// 또는 https:// 로 시작해야 합니다.");
        }
        out.push(SnsLink {
            label: label.to_string(),
            url: validate_external(url)?,
        });
    }
    if out.len() > MAX_SNS {
        return Err("SNS 는 최대 6개입니다.");
    }
    Ok(out)
}

const LOGO_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
const LOGO_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];
pub const MAX_LOGO_BYTES: usize = 1024 * 1024;

/// 로고 업로드 검증: png·jpg·webp, 1MB 이하, 매직 바이트가 확장자와 맞아야 한다.
pub fn validate_logo(f: &crate::framework::upload::UploadedFile) -> Result<(), String> {
    let ext = f.extension();
    if !LOGO_EXTS.contains(&ext.as_str()) || !f.is_valid_mime(&LOGO_MIMES) {
        return Err("로고는 png, jpg, webp 이미지만 올릴 수 있습니다.".to_string());
    }
    if f.size() == 0 || f.size() > MAX_LOGO_BYTES {
        return Err("로고는 1MB 이하만 올릴 수 있습니다.".to_string());
    }
    if !crate::app::services::upload::image_magic_ok(&ext, &f.bytes) {
        return Err("이미지 파일이 올바르지 않습니다.".to_string());
    }
    Ok(())
}
