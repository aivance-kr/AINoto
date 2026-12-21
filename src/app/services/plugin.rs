//! 플러그인 관리·홈 슬롯 렌더 (이슈 #115). HTTP 에 의존하지 않는다.
//! - `builtin`: 앱에 내장된 렌더러(`builtin_key`). 샘플은 `latest_posts`.
//! - `wasm`: 운영자가 올린 .wasm. 파일은 비공개 저장소(`storage/plugins/`)에 두고 DB 에는 메타만 둔다.

use crate::app::models::{board::Board, plugin::Plugin};
use crate::app::services::board_search::{secret_filter, seoul_datetime};
use crate::app::services::board_url::{escape_like, ListQuery};
use crate::app::services::policy::{self, Viewer};
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;
use std::collections::BTreeMap;

pub const SLOTS: [&str; 3] = ["home_top", "home_main", "home_bottom"];
/// 홈에 보여 주는 최신글 수
pub const LATEST_LIMIT: u64 = 10;
pub const PLUGIN_DIR: &str = "storage/plugins";
pub const WASM_MAX_BYTES: usize = 2 << 20;

pub fn slot_label(slot: &str) -> &'static str {
    match slot {
        "home_top" => "홈 상단",
        "home_main" => "홈 본문",
        "home_bottom" => "홈 하단",
        _ => "알 수 없음",
    }
}

pub fn is_valid_slot(slot: &str) -> bool {
    SLOTS.contains(&slot)
}

/// 검색 대상: `all`(이름+슬러그) | `name` | `slug`
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("name") => "name",
        Some("slug") => "slug",
        _ => "all",
    }
}

/// 업로드 파일 검증: 크기와 wasm 매직(`\0asm`)·버전 헤더. 실패하면 사용자에게 보일 메시지.
pub fn validate_wasm(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > WASM_MAX_BYTES {
        return Err(format!(
            "플러그인 파일은 {}MB 이하만 올릴 수 있습니다.",
            WASM_MAX_BYTES / 1024 / 1024
        ));
    }
    if bytes.len() < 8 || &bytes[0..4] != b"\0asm" {
        return Err("올바른 .wasm 파일이 아닙니다.".into());
    }
    Ok(())
}

pub fn hash_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(FromRow)]
struct Row {
    id: i64,
    slug: String,
    name: String,
    kind: String,
    slot: String,
    enabled: bool,
    version: String,
    created_at: DateTime<Utc>,
}

/// 템플릿에 넘기는 목록 항목
#[derive(Debug, Serialize)]
pub struct PluginItem {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub kind: String,
    pub slot: String,
    pub slot_label: &'static str,
    pub enabled: bool,
    pub version: String,
    pub created_at: String,
}

fn filter(q: &ListQuery) -> (&'static str, usize) {
    if !q.has_search() {
        return ("", 0);
    }
    match q.field {
        "name" => (" WHERE lower(name) LIKE lower(?) ESCAPE '!'", 1),
        "slug" => (" WHERE lower(slug) LIKE lower(?) ESCAPE '!'", 1),
        _ => (
            " WHERE (lower(name) LIKE lower(?) ESCAPE '!' OR lower(slug) LIKE lower(?) ESCAPE '!')",
            2,
        ),
    }
}

/// 한 페이지 분량과 전체 건수. 최근 등록 순.
pub async fn list(
    pool: &DbPool,
    q: &ListQuery,
    per_page: u32,
) -> Result<(Vec<PluginItem>, i64), sqlx::Error> {
    let (cond, n) = filter(q);
    let pattern = format!("%{}%", escape_like(&q.q));

    let count_sql = format!("SELECT COUNT(*) FROM plugins{cond}");
    let mut cq =
        crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(count_sql.as_str()));
    for _ in 0..n {
        cq = cq.bind(&pattern);
    }
    let total = cq.fetch_one(pool).await?;

    let sql = format!(
        "SELECT id, slug, name, kind, slot, enabled, version, created_at FROM plugins{cond} \
         ORDER BY id DESC LIMIT ? OFFSET ?"
    );
    let mut rq = crate::framework::dialect::query_as::<Row>(sqlx::AssertSqlSafe(sql.as_str()));
    for _ in 0..n {
        rq = rq.bind(&pattern);
    }
    let offset = u64::from(q.page - 1) * u64::from(per_page);
    let rows = rq
        .bind(i64::from(per_page))
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
    let items = rows
        .into_iter()
        .map(|r| PluginItem {
            id: r.id,
            slug: r.slug,
            name: r.name,
            kind: r.kind,
            slot_label: slot_label(&r.slot),
            slot: r.slot,
            enabled: r.enabled,
            version: r.version,
            created_at: seoul_datetime(r.created_at, "%Y-%m-%d %H:%M"),
        })
        .collect();
    Ok((items, total))
}

async fn exists(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    let n: i64 =
        crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM plugins WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
    Ok(n > 0)
}

/// 사용/중지. 행이 없으면 `false`.
pub async fn set_enabled(pool: &DbPool, id: i64, enabled: bool) -> Result<bool, sqlx::Error> {
    let r = crate::framework::dialect::query("UPDATE plugins SET enabled = ? WHERE id = ?")
        .bind(enabled)
        .bind(id)
        .execute(pool)
        .await?;
    // MySQL 은 값이 같으면 affected 가 0 이라 존재 여부를 따로 확인한다
    if r.rows_affected() > 0 {
        return Ok(true);
    }
    exists(pool, id).await
}

/// 적용 위치 변경. 슬롯 값 검증은 여기서도 한다(fail-closed).
pub async fn set_slot(pool: &DbPool, id: i64, slot: &str) -> Result<bool, sqlx::Error> {
    if !is_valid_slot(slot) {
        return Ok(false);
    }
    let r = crate::framework::dialect::query("UPDATE plugins SET slot = ? WHERE id = ?")
        .bind(slot)
        .bind(id)
        .execute(pool)
        .await?;
    if r.rows_affected() > 0 {
        return Ok(true);
    }
    exists(pool, id).await
}

#[derive(Debug, PartialEq, Eq)]
pub enum Upload {
    Created(i64),
    SlugTaken,
}

/// 업로드한 wasm 을 등록한다(기본은 사용 안 함). 파일은 호출자가 검증·저장한 뒤 경로를 넘긴다.
#[allow(clippy::too_many_arguments)]
pub async fn create_wasm(
    pool: &DbPool,
    slug: &str,
    name: &str,
    description: &str,
    version: &str,
    slot: &str,
    wasm_path: &str,
    wasm_hash: &str,
    wasm_size: i32,
) -> Result<Upload, sqlx::Error> {
    let res = crate::framework::dialect::insert_id(
        "INSERT INTO plugins (slug, name, description, version, kind, wasm_path, wasm_hash, wasm_size, slot, enabled) \
         VALUES (?, ?, NULLIF(?, ''), ?, 'wasm', ?, ?, ?, ?, FALSE)",
    )
    .bind(slug)
    .bind(name)
    .bind(description)
    .bind(version)
    .bind(wasm_path)
    .bind(wasm_hash)
    .bind(wasm_size)
    .bind(slot)
    .fetch(pool)
    .await;
    match res {
        Ok(r) => Ok(Upload::Created(r as i64)),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(Upload::SlugTaken),
        Err(e) => Err(e),
    }
}

/// 홈 슬롯에 그릴 조각. 템플릿에서 `kind` 로 분기하고 값은 모두 자동 이스케이프한다.
#[derive(Debug, Serialize)]
pub struct Fragment {
    pub plugin_id: i64,
    pub name: String,
    /// `latest_posts` | `html`
    pub kind: &'static str,
    pub posts: Vec<LatestPost>,
    /// `kind == "html"` 일 때만. 반드시 sanitize 를 거친 값
    pub html: String,
}

#[derive(Debug, Serialize, FromRow)]
pub struct LatestPost {
    pub id: i64,
    pub title: String,
    pub board_slug: String,
    pub board_name: String,
    #[serde(skip)]
    pub created_at: DateTime<Utc>,
    #[sqlx(skip)]
    pub date: String,
}

/// 열람자가 읽을 수 있는 게시판의 최신 글. 게시판 판정은 `policy::can_read`, 비밀글은 `secret_filter`.
pub async fn latest_posts(
    pool: &DbPool,
    viewer: Viewer,
    limit: u64,
) -> Result<Vec<LatestPost>, sqlx::Error> {
    let boards: Vec<Board> = crate::framework::dialect::query_as("SELECT * FROM boards")
        .fetch_all(pool)
        .await?;
    let ids: Vec<i64> = boards
        .iter()
        .filter(|b| policy::can_read(b, viewer))
        .map(|b| b.id)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; ids.len()].join(",");
    let (secret, owner) = secret_filter(viewer);
    let sql = format!(
        "SELECT p.id, p.title, b.slug AS board_slug, b.name AS board_name, p.created_at \
         FROM posts p JOIN boards b ON b.id = p.board_id \
         WHERE p.board_id IN ({marks}) AND p.deleted_at IS NULL{secret}{} ORDER BY p.id DESC LIMIT ?",
        crate::app::services::scheduled_publish::viewer_filter("p", viewer)
    );
    let mut q =
        crate::framework::dialect::query_as::<LatestPost>(sqlx::AssertSqlSafe(sql.as_str()));
    for id in &ids {
        q = q.bind(id);
    }
    if let Some(id) = owner {
        q = q.bind(id);
    }
    let mut rows = q.bind(limit as i64).fetch_all(pool).await?;
    for r in &mut rows {
        r.date = seoul_datetime(r.created_at, "%Y-%m-%d");
    }
    Ok(rows)
}

/// 위젯 출력(HTML 조각)은 신뢰하지 않는다. 화면에 넣기 전에 항상 allowlist sanitize 를 거친다.
#[cfg(any(feature = "wasm", test))]
pub fn widget_html(raw: &str) -> String {
    crate::app::services::html_sanitizer::sanitize(raw)
}

#[cfg(feature = "wasm")]
static WIDGETS: std::sync::OnceLock<aileno_wasm::WasmWidgets> = std::sync::OnceLock::new();

/// 업로드된 Wasm 위젯을 로드하고 감시를 시작한다. `routes()` 가 아니라 `main` 에서 한 번 호출한다.
#[cfg(feature = "wasm")]
pub fn init_widgets() -> Result<(), String> {
    use aileno_wasm::WasmWidgets;
    std::fs::create_dir_all(PLUGIN_DIR).map_err(|e| e.to_string())?;
    let widgets = WasmWidgets::new(WasmWidgets::options(PLUGIN_DIR)).map_err(|e| e.to_string())?;
    let _ = WIDGETS.set(widgets);
    Ok(())
}

/// wasm 플러그인 한 개를 렌더한다. feature 가 꺼져 있거나 실패하면 `None`.
async fn render_wasm(p: &Plugin) -> Option<String> {
    #[cfg(feature = "wasm")]
    {
        let (path, hash) = (p.wasm_path.as_deref()?, p.wasm_hash.as_deref()?);
        let file = std::path::Path::new(path).file_name()?.to_str()?;
        let raw = WIDGETS.get()?.render(file, hash, &p.slot).await?;
        Some(widget_html(&raw))
    }
    #[cfg(not(feature = "wasm"))]
    {
        let _ = p;
        None
    }
}

/// 사용 중인 플러그인을 슬롯별로 렌더한다. 한 플러그인이 실패해도 홈은 뜬다(경고 로그만).
pub async fn render_slots(
    pool: &DbPool,
    viewer: Viewer,
) -> Result<BTreeMap<&'static str, Vec<Fragment>>, sqlx::Error> {
    let mut out: BTreeMap<&'static str, Vec<Fragment>> =
        SLOTS.iter().map(|s| (*s, Vec::new())).collect();
    let plugins: Vec<Plugin> = crate::framework::dialect::query_as(
        "SELECT * FROM plugins WHERE enabled = TRUE ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await?;
    for p in plugins {
        let Some(slot) = SLOTS.iter().find(|s| **s == p.slot) else {
            continue;
        };
        let frag = match (p.kind.as_str(), p.builtin_key.as_deref()) {
            ("builtin", Some("latest_posts")) => {
                match latest_posts(pool, viewer, LATEST_LIMIT).await {
                    Ok(posts) => Fragment {
                        plugin_id: p.id,
                        name: p.name.clone(),
                        kind: "latest_posts",
                        posts,
                        html: String::new(),
                    },
                    Err(e) => {
                        tracing::warn!(plugin = %p.slug, error = %e, "플러그인 렌더 실패");
                        continue;
                    }
                }
            }
            ("wasm", _) => match render_wasm(&p).await {
                Some(html) => Fragment {
                    plugin_id: p.id,
                    name: p.name.clone(),
                    kind: "html",
                    posts: Vec::new(),
                    html,
                },
                None => continue,
            },
            _ => continue,
        };
        out.entry(slot).or_default().push(frag);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_html_is_sanitized() {
        let out =
            widget_html("<p>안녕</p><script>alert(1)</script><a href=\"javascript:x()\">x</a>");
        assert!(out.contains("<p>안녕</p>"));
        assert!(
            !out.contains("script") && !out.contains("javascript:"),
            "{out}"
        );
    }

    #[test]
    fn wasm_validation_rejects_bad_files() {
        assert!(validate_wasm(b"\0asm\x01\0\0\0").is_ok());
        assert!(validate_wasm(b"").is_err());
        assert!(validate_wasm(b"<html>....").is_err());
        assert!(validate_wasm(&vec![0u8; WASM_MAX_BYTES + 1]).is_err());
        assert!(is_valid_slot("home_top") && !is_valid_slot("x"));
    }
}
