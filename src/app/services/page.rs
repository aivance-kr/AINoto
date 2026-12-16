//! 동적 페이지 (이슈 #153). 슬러그는 `/page/:slug`, 본문은 저장·렌더 시 `sanitize_page` 로 정화한다.
//!
//! 본문이 참조하는 업로드 이미지(`/img/<id>`, 글에 미연결)는 공개 페이지면 누구나 볼 수 있고 정리 대상에서 빠진다.
//! 수정·삭제로 참조가 사라진 파일은 그 시점부터 24시간 뒤 다시 정리 대상이 된다.

use crate::app::models::page::Page;
use crate::app::services::{html_sanitizer, post_write::make_summary, upload};
use crate::framework::db::DbPool;
use crate::framework::dialect;

pub const MIN_SLUG: usize = 2;
pub const MAX_SLUG: usize = 100;
pub const MAX_TITLE: usize = 200;
pub const RESERVED_SLUGS: [&str; 8] = [
    "new", "edit", "admin", "api", "login", "logout", "register", "page",
];

/// 슬러그: 영소문자·숫자·하이픈 2~100자, 예약어 거부.
pub fn validate_slug(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    let n = v.chars().count();
    if !(MIN_SLUG..=MAX_SLUG).contains(&n)
        || !v
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err("슬러그는 영소문자·숫자·하이픈 2~100자여야 합니다.");
    }
    if RESERVED_SLUGS.contains(&v) {
        return Err("예약된 슬러그입니다.");
    }
    Ok(v.to_string())
}

pub fn validate_title(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("제목을 입력하세요.");
    }
    if v.chars().count() > MAX_TITLE || v.chars().any(char::is_control) {
        return Err("제목은 200자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

/// 본문을 정화한다. 정화 뒤 보이는 글자가 없으면 거부한다.
pub fn clean_content(raw: &str) -> Result<String, &'static str> {
    let clean = html_sanitizer::sanitize_page(raw);
    if make_summary(&clean).is_empty() {
        return Err("본문을 입력하세요.");
    }
    Ok(clean)
}

pub async fn list(pool: &DbPool) -> Result<Vec<Page>, sqlx::Error> {
    dialect::query_as::<Page>("SELECT * FROM pages ORDER BY id DESC")
        .fetch_all(pool)
        .await
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Page>, sqlx::Error> {
    dialect::query_as::<Page>("SELECT * FROM pages WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 공개(활성) 페이지만.
pub async fn find_enabled_by_slug(pool: &DbPool, slug: &str) -> Result<Option<Page>, sqlx::Error> {
    dialect::query_as::<Page>("SELECT * FROM pages WHERE slug = ? AND enabled = ?")
        .bind(slug)
        .bind(true)
        .fetch_optional(pool)
        .await
}

/// `slug` 를 쓰는 다른 행이 있는지.
pub async fn slug_taken(pool: &DbPool, slug: &str, except_id: i64) -> Result<bool, sqlx::Error> {
    dialect::query_scalar::<i64>("SELECT COUNT(*) FROM pages WHERE slug = ? AND id <> ?")
        .bind(slug)
        .bind(except_id)
        .fetch_one(pool)
        .await
        .map(|n| n > 0)
}

pub async fn insert(
    pool: &DbPool,
    slug: &str,
    title: &str,
    content: &str,
    enabled: bool,
) -> Result<i64, sqlx::Error> {
    dialect::insert_id("INSERT INTO pages (slug, title, content, enabled) VALUES (?, ?, ?, ?)")
        .bind(slug)
        .bind(title)
        .bind(content)
        .bind(enabled)
        .fetch(pool)
        .await
        .map(|id| id as i64)
}

pub async fn update(
    pool: &DbPool,
    id: i64,
    slug: &str,
    title: &str,
    content: &str,
    enabled: bool,
) -> Result<(), sqlx::Error> {
    let old = find(pool, id).await?.map(|p| p.content);
    dialect::query(
        "UPDATE pages SET slug = ?, title = ?, content = ?, enabled = ?, \
         updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(slug)
    .bind(title)
    .bind(content)
    .bind(enabled)
    .bind(id)
    .execute(pool)
    .await?;
    match old {
        Some(old) => upload::release_page_refs(pool, &old, content).await,
        None => Ok(()),
    }
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    let old = find(pool, id).await?.map(|p| p.content);
    let deleted = dialect::query("DELETE FROM pages WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected()
        > 0;
    if let Some(old) = old {
        upload::release_page_refs(pool, &old, "").await?;
    }
    Ok(deleted)
}
