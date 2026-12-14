//! GNB 메뉴 관리 (이슈 #153). 1단, 최대 20개, 순서는 `sort_order` 다음 `id`.

use crate::app::models::menu::Menu;
use crate::framework::db::DbPool;
use crate::framework::dialect;

pub const MAX_MENUS: i64 = 20;
pub const MAX_LABEL: usize = 40;

#[derive(Debug)]
pub enum MenuError {
    TooMany,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for MenuError {
    fn from(e: sqlx::Error) -> Self {
        MenuError::Db(e)
    }
}

/// 라벨: 앞뒤 공백 제거 후 1~40자, 제어문자 없음.
pub fn validate_label(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("메뉴 이름을 입력하세요.");
    }
    if v.chars().count() > MAX_LABEL || v.chars().any(char::is_control) {
        return Err("메뉴 이름은 40자 이하여야 합니다.");
    }
    Ok(v.to_string())
}

pub async fn list(pool: &DbPool) -> Result<Vec<Menu>, sqlx::Error> {
    dialect::query_as::<Menu>("SELECT * FROM menus ORDER BY sort_order, id")
        .fetch_all(pool)
        .await
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Menu>, sqlx::Error> {
    dialect::query_as::<Menu>("SELECT * FROM menus WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn insert(
    pool: &DbPool,
    label: &str,
    url: &str,
    sort_order: i32,
    enabled: bool,
) -> Result<(), MenuError> {
    let n: i64 = dialect::query_scalar("SELECT COUNT(*) FROM menus")
        .fetch_one(pool)
        .await?;
    if n >= MAX_MENUS {
        return Err(MenuError::TooMany);
    }
    dialect::query("INSERT INTO menus (label, url, sort_order, enabled) VALUES (?, ?, ?, ?)")
        .bind(label)
        .bind(url)
        .bind(sort_order)
        .bind(enabled)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn update(
    pool: &DbPool,
    id: i64,
    label: &str,
    url: &str,
    sort_order: i32,
    enabled: bool,
) -> Result<(), sqlx::Error> {
    dialect::query(
        "UPDATE menus SET label = ?, url = ?, sort_order = ?, enabled = ?, \
         updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(label)
    .bind(url)
    .bind(sort_order)
    .bind(enabled)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    dialect::query("DELETE FROM menus WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .map(|r| r.rows_affected() > 0)
}
