//! 리다이렉트 관리 (이슈 #139). 옛 주소를 새 주소로 보낸다. 내부 경로만 허용하고 순환·과도한 체인은 404 로 둔다.

use crate::framework::db::DbPool;
use crate::framework::dialect;
use serde::Serialize;

pub const MAX_PATH_LEN: usize = 255;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Redirect {
    pub id: i64,
    pub from_path: String,
    pub to_path: String,
    pub status_code: i16,
}

/// 저장할 내부 경로 검증. `/` 로 시작하는 쿼리·프래그먼트 없는 경로만 통과한다
/// (`//host`·`/\host`·`http://…` 같은 외부 이동 형태, 공백·제어문자 거부).
pub fn validate_path(raw: &str) -> Result<String, &'static str> {
    let p = raw.trim();
    if !p.starts_with('/') || p.starts_with("//") {
        return Err("경로는 /로 시작하는 내부 경로여야 합니다.");
    }
    if p.len() > MAX_PATH_LEN {
        return Err("경로가 너무 깁니다.");
    }
    if p.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '?' | '#'))
    {
        return Err("경로에 공백·제어문자·?·#·\\ 를 쓸 수 없습니다.");
    }
    Ok(p.to_string())
}

pub fn valid_status(code: i16) -> bool {
    matches!(code, 301 | 302)
}

async fn get(pool: &DbPool, path: &str) -> Result<Option<(String, i16)>, sqlx::Error> {
    dialect::query_as::<(String, i16)>(
        "SELECT to_path, status_code FROM redirects WHERE from_path = ?",
    )
    .bind(path)
    .fetch_optional(pool)
    .await
}

/// `path` 에 정확히 맞는 리다이렉트를 찾는다. 대상이 또 다른 리다이렉트면 1회만 따라가고,
/// 그다음도 리다이렉트이거나 되돌아오면(순환) `None` 으로 404 를 유지한다.
pub async fn lookup(pool: &DbPool, path: &str) -> Result<Option<(String, u16)>, sqlx::Error> {
    let Some((to1, status)) = get(pool, path).await? else {
        return Ok(None);
    };
    if to1 == path {
        return Ok(None);
    }
    let status = u16::try_from(status).unwrap_or(301);
    match get(pool, &to1).await? {
        None => Ok(Some((to1, status))),
        Some((to2, _)) => {
            if to2 == path || to2 == to1 || get(pool, &to2).await?.is_some() {
                Ok(None)
            } else {
                Ok(Some((to2, status)))
            }
        }
    }
}

/// 요청 경로의 리다이렉트 대상. 정확히 맞는 행이 없고 `/b/<slug>/…` 이면 게시판 경로(`/b/<slug>`)로 찾아
/// 대상이 `/b/` 아래일 때 뒤쪽 경로를 이어 붙인다(게시판 슬러그 변경 시 옛 글 주소 유지).
pub async fn resolve(pool: &DbPool, path: &str) -> Result<Option<(String, u16)>, sqlx::Error> {
    if let Some(hit) = lookup(pool, path).await? {
        return Ok(Some(hit));
    }
    let Some(rest) = path.strip_prefix("/b/") else {
        return Ok(None);
    };
    let Some((slug, tail)) = rest.split_once('/') else {
        return Ok(None);
    };
    let board = format!("/b/{slug}");
    Ok(lookup(pool, &board)
        .await?
        .filter(|(to, _)| to.starts_with("/b/"))
        .map(|(to, code)| (format!("{to}/{tail}"), code)))
}

/// 404 응답 대신 쓸 리다이렉트 응답. GET 만, DB 오류는 로그만 남기고 `None`(404 유지).
pub async fn response_for_404(
    pool: &DbPool,
    method: &axum::http::Method,
    path: &str,
) -> Option<axum::response::Response> {
    if *method != axum::http::Method::GET {
        return None;
    }
    match resolve(pool, path).await {
        Ok(Some((to, code))) => {
            let status = axum::http::StatusCode::from_u16(code)
                .unwrap_or(axum::http::StatusCode::MOVED_PERMANENTLY);
            let mut r = axum::response::Response::new(axum::body::Body::empty());
            *r.status_mut() = status;
            r.headers_mut().insert(
                axum::http::header::LOCATION,
                axum::http::HeaderValue::from_str(&to).ok()?,
            );
            Some(r)
        }
        Ok(None) => None,
        Err(e) => {
            tracing::warn!(error = %e, "리다이렉트 조회 실패");
            None
        }
    }
}

/// 저장하려는 `from → to` 가 기존 행과 순환을 만드는지(대상에서 출발해 `from` 으로 되돌아오는지).
pub async fn creates_cycle(
    pool: &DbPool,
    from: &str,
    to: &str,
    except_id: i64,
) -> Result<bool, sqlx::Error> {
    let mut cur = to.to_string();
    for _ in 0..10 {
        if cur == from {
            return Ok(true);
        }
        let next = dialect::query_as::<(String,)>(
            "SELECT to_path FROM redirects WHERE from_path = ? AND id <> ?",
        )
        .bind(&cur)
        .bind(except_id)
        .fetch_optional(pool)
        .await?;
        match next {
            Some((n,)) => cur = n,
            None => return Ok(false),
        }
    }
    Ok(true)
}

pub async fn list(pool: &DbPool) -> Result<Vec<Redirect>, sqlx::Error> {
    dialect::query_as::<Redirect>(
        "SELECT id, from_path, to_path, status_code FROM redirects ORDER BY id DESC",
    )
    .fetch_all(pool)
    .await
}

pub async fn find(pool: &DbPool, id: i64) -> Result<Option<Redirect>, sqlx::Error> {
    dialect::query_as::<Redirect>(
        "SELECT id, from_path, to_path, status_code FROM redirects WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `from_path` 가 이미 있는 다른 행이 있는지.
pub async fn from_taken(pool: &DbPool, from: &str, except_id: i64) -> Result<bool, sqlx::Error> {
    dialect::query_scalar::<i64>("SELECT COUNT(*) FROM redirects WHERE from_path = ? AND id <> ?")
        .bind(from)
        .bind(except_id)
        .fetch_one(pool)
        .await
        .map(|n| n > 0)
}

pub async fn insert(pool: &DbPool, from: &str, to: &str, status: i16) -> Result<(), sqlx::Error> {
    dialect::query("INSERT INTO redirects (from_path, to_path, status_code) VALUES (?, ?, ?)")
        .bind(from)
        .bind(to)
        .bind(status)
        .execute(pool)
        .await
        .map(|_| ())
}

pub async fn update(
    pool: &DbPool,
    id: i64,
    from: &str,
    to: &str,
    status: i16,
) -> Result<(), sqlx::Error> {
    dialect::query(
        "UPDATE redirects SET from_path = ?, to_path = ?, status_code = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(from)
    .bind(to)
    .bind(status)
    .bind(id)
    .execute(pool)
    .await
    .map(|_| ())
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<bool, sqlx::Error> {
    dialect::query("DELETE FROM redirects WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .map(|r| r.rows_affected() > 0)
}

/// 게시판 슬러그가 바뀌면 옛 게시판 주소 → 새 주소 301 을 등록한다. 같은 `from_path` 가 있으면 건드리지 않는다.
/// 새 슬러그가 예전에 쓰던 옛 슬러그(되돌리기)면 그 `from_path` 행은 순환이라 지운다.
pub async fn register_slug_change(pool: &DbPool, old: &str, new: &str) -> Result<(), sqlx::Error> {
    if old == new {
        return Ok(());
    }
    let (from, to) = (format!("/b/{old}"), format!("/b/{new}"));
    dialect::query("DELETE FROM redirects WHERE from_path = ?")
        .bind(&to)
        .execute(pool)
        .await?;
    dialect::query(sqlx::AssertSqlSafe(dialect::insert_ignore(
        "redirects",
        "from_path, to_path, status_code",
        "?, ?, 301",
    )))
    .bind(&from)
    .bind(&to)
    .execute(pool)
    .await
    .map(|_| ())
}
