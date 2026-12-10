//! 목록 ↔ 상세 ↔ 글쓰기/수정/삭제 이동 시 유지할 쿼리(`q`·`field`·`page`) 처리 (TRD §6.1).
//! 화이트리스트 3개 키만 통과시키고 나머지 쿼리 키는 버린다.

use crate::app::services::auth::percent_encode;
use crate::framework::core::Ctx;

/// 검색어 최대 길이(글자 수 기준, 한글 포함)
pub const MAX_Q_CHARS: usize = 50;
const MAX_PAGE: u32 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    pub q: String,
    /// `all` | `title` | `content` | `tag`
    pub field: &'static str,
    pub page: u32,
}

/// 허용 값이 아니면 `all`.
pub fn normalize_field(field: Option<&str>) -> &'static str {
    match field {
        Some("title") => "title",
        Some("content") => "content",
        Some("tag") => "tag",
        _ => "all",
    }
}

impl ListQuery {
    #[cfg(test)]
    pub fn parse(q: Option<&str>, field: Option<&str>, page: Option<&str>) -> Self {
        Self::parse_with(q, field, page, normalize_field)
    }

    /// 허용 필드 화이트리스트를 바꿔 쓰는 변형(운영자 회원 목록 등). `norm` 은 허용 값이 아니면 `"all"`.
    pub fn parse_with(
        q: Option<&str>,
        field: Option<&str>,
        page: Option<&str>,
        norm: fn(Option<&str>) -> &'static str,
    ) -> Self {
        let q: String = q.unwrap_or("").trim().chars().take(MAX_Q_CHARS).collect();
        let page = page
            .and_then(|p| p.trim().parse::<u32>().ok())
            .filter(|p| *p >= 1)
            .map_or(1, |p| p.min(MAX_PAGE));
        Self {
            q,
            field: norm(field),
            page,
        }
    }

    pub fn from_ctx(ctx: &Ctx) -> Self {
        Self::from_ctx_with(ctx, normalize_field)
    }

    pub fn from_ctx_with(ctx: &Ctx, norm: fn(Option<&str>) -> &'static str) -> Self {
        Self::parse_with(
            ctx.get("q").map(String::as_str),
            ctx.get("field").map(String::as_str),
            ctx.get("page").map(String::as_str),
            norm,
        )
    }

    pub fn has_search(&self) -> bool {
        !self.q.is_empty()
    }

    pub fn with_page(&self, page: u32) -> Self {
        Self {
            page,
            ..self.clone()
        }
    }

    /// `?q=..&field=..&page=..`. 기본값(검색어 없음·`all`·1페이지)은 생략하고, 하나도 없으면 빈 문자열.
    pub fn to_query(&self) -> String {
        let mut parts = Vec::new();
        if self.has_search() {
            parts.push(format!("q={}", percent_encode(&self.q)));
            if self.field != "all" {
                parts.push(format!("field={}", self.field));
            }
        }
        if self.page > 1 {
            parts.push(format!("page={}", self.page));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }
}

/// LIKE 패턴용 이스케이프(`!`, `%`, `_`). SQL 에서는 `lower(col) LIKE lower(?) ESCAPE '!'` 와 함께 쓴다
/// (`\` 는 DB 마다 문자열 리터럴 규칙이 달라 이스케이프 문자로 쓰지 않는다).
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '!' | '%' | '_') {
            out.push('!');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_and_defaults() {
        let q = ListQuery::parse(Some("  rust "), Some("bogus"), Some("abc"));
        assert_eq!((q.q.as_str(), q.field, q.page), ("rust", "all", 1));
        assert_eq!(q.to_query(), "?q=rust");
        assert_eq!(ListQuery::parse(None, None, None).to_query(), "");
        assert_eq!(ListQuery::parse(None, Some("title"), Some("0")).page, 1);
        assert_eq!(ListQuery::parse(None, None, Some("-3")).page, 1);
    }

    #[test]
    fn keeps_all_three_and_encodes() {
        let q = ListQuery::parse(Some("a&b=c 한"), Some("tag"), Some("2"));
        assert_eq!(q.to_query(), "?q=a%26b%3Dc%20%ED%95%9C&field=tag&page=2");
    }

    #[test]
    fn field_ignored_without_query_and_page_only() {
        let q = ListQuery::parse(None, Some("title"), Some("3"));
        assert_eq!(q.to_query(), "?page=3");
        assert_eq!(q.with_page(1).to_query(), "");
    }

    #[test]
    fn q_is_limited_by_chars_not_bytes() {
        let long = "가".repeat(80);
        let q = ListQuery::parse(Some(&long), None, None);
        assert_eq!(q.q.chars().count(), MAX_Q_CHARS);
    }

    #[test]
    fn huge_page_is_clamped() {
        assert_eq!(ListQuery::parse(None, None, Some("99999999999")).page, 1);
        assert_eq!(
            ListQuery::parse(None, None, Some("4000000000")).page,
            MAX_PAGE
        );
    }

    #[test]
    fn like_escape() {
        assert_eq!(escape_like("50%_off!"), "50!%!_off!!");
    }
}
