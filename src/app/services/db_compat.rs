//! DB 별로 갈리는 SQL 조각과 바인딩 값. 프레임워크 `dialect` 에 없는 것만 둔다.

use chrono::{DateTime, Utc};

/// 시각 컬럼에 직접 `.bind()` 할 때 쓰는 타입.
#[cfg(not(feature = "sqlite"))]
pub type DbTime = DateTime<Utc>;
/// SQLite 는 시각을 문자열로 저장한다. `DateTime<Utc>` 는 `T` 가 든 RFC 3339 로 써져
/// `CURRENT_TIMESTAMP`(`YYYY-MM-DD HH:MM:SS`)와 대소 비교가 어긋나므로 시간대 없는 값으로 바꾼다.
#[cfg(feature = "sqlite")]
pub type DbTime = chrono::NaiveDateTime;

/// 원시 SQL 에 시각을 바인딩하기 전에 거친다(모델 쓰기는 프레임워크가 알아서 바꾼다).
#[cfg(not(feature = "sqlite"))]
pub fn db_time(t: DateTime<Utc>) -> DbTime {
    t
}
#[cfg(feature = "sqlite")]
pub fn db_time(t: DateTime<Utc>) -> DbTime {
    t.naive_utc()
}

/// `col` 에 바인딩한 문자열이 들어 있는지 보는 조건식.
#[cfg(not(feature = "sqlite"))]
pub fn contains(col: &str) -> String {
    format!("POSITION(? IN {col}) > 0")
}
#[cfg(feature = "sqlite")]
pub fn contains(col: &str) -> String {
    format!("instr({col}, ?) > 0")
}

/// 행 잠금 절. SQLite 에는 없고, `dialect::begin_write` 가 쓰기 트랜잭션을 한 번에 하나로 만든다.
#[cfg(not(feature = "sqlite"))]
macro_rules! for_update {
    () => {
        " FOR UPDATE"
    };
}
#[cfg(feature = "sqlite")]
macro_rules! for_update {
    () => {
        ""
    };
}
pub(crate) use for_update;
