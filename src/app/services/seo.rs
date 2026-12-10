//! 검색·공유용 `<head>` 메타 값 (이슈 #129). 순수 함수로 두고 컨트롤러는 결과를 뷰에 넘긴다.

use crate::app::models::{board::Board, post::Post};
use crate::app::services::post_write::effective_description;
use serde::Serialize;

/// 서비스 절대 주소(끝 `/` 제거). 메일 링크·canonical·OG 에 같이 쓴다.
pub fn site_base_url() -> String {
    crate::framework::config::env("APP_BASE_URL", "http://127.0.0.1:3000")
        .trim_end_matches('/')
        .to_string()
}

fn site_name() -> String {
    crate::framework::config::AppConfig::get().app_name.clone()
}

/// `layouts/_seo.html` 이 그리는 값
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Seo {
    pub title: String,
    pub description: String,
    pub canonical: String,
    /// `website` | `article`
    pub og_type: &'static str,
    /// 절대 URL. 없으면 태그를 생략한다.
    pub image: Option<String>,
    /// 글 작성 시각(UTC, RFC 3339). 글 상세만.
    pub published: Option<String>,
    pub noindex: bool,
}

/// 홈
pub fn for_home() -> Seo {
    let name = site_name();
    Seo {
        title: name.clone(),
        description: name,
        canonical: format!("{}/", site_base_url()),
        og_type: "website",
        image: None,
        published: None,
        noindex: false,
    }
}

/// 게시판 목록. `query` 는 `ListQuery::to_query()` 결과(`?q=..&page=..` 또는 빈 문자열).
/// 검색 결과 페이지는 색인 대상이 아니므로 `noindex`. 비공개 게시판도 `noindex`.
pub fn for_board(board: &Board, query: &str, has_search: bool) -> Seo {
    Seo {
        title: board.name.clone(),
        description: effective_description(board.description.as_deref(), "", &site_name()),
        canonical: format!("{}/b/{}{}", site_base_url(), board.slug, query),
        og_type: "website",
        image: None,
        published: None,
        noindex: has_search || !is_public(board),
    }
}

/// 게시글 상세. 비공개 게시판·비밀글은 `noindex` 이고 대표 이미지도 싣지 않는다.
pub fn for_post(board: &Board, post: &Post) -> Seo {
    let public = is_public(board) && !post.is_secret;
    let base = site_base_url();
    Seo {
        title: post.title.clone(),
        description: effective_description(
            post.meta_description.as_deref(),
            &post.summary,
            &site_name(),
        ),
        canonical: format!("{base}/b/{}/{}", board.slug, post.id),
        og_type: "article",
        image: post
            .thumbnail_file_id
            .filter(|_| public)
            .map(|id| format!("{base}/img/{id}")),
        published: Some(post.created_at.to_rfc3339()),
        noindex: !public,
    }
}

/// 비회원이 목록·본문을 모두 볼 수 있는 게시판인가
fn is_public(board: &Board) -> bool {
    board.perm_list == "all" && board.perm_read == "all"
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn board(perm_read: &str) -> Board {
        let now = Utc::now();
        Board {
            id: 1,
            slug: "news".into(),
            name: "공지".into(),
            description: None,
            skin: "list".into(),
            per_page: 20,
            perm_list: "all".into(),
            perm_read: perm_read.into(),
            perm_write: "member".into(),
            perm_comment: "member".into(),
            created_at: now,
            updated_at: now,
        }
    }

    fn post() -> Post {
        let now = Utc::now();
        Post {
            id: 7,
            board_id: 1,
            user_id: 1,
            title: "제목".into(),
            content: String::new(),
            summary: "요약".into(),
            meta_description: None,
            thumbnail_file_id: Some(3),
            view_count: 0,
            comment_count: 0,
            is_notice: false,
            is_secret: false,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        }
    }

    #[test]
    fn post_uses_summary_then_meta_then_site_default() {
        let b = board("all");
        let mut p = post();
        assert_eq!(for_post(&b, &p).description, "요약");
        p.meta_description = Some("글별 설명".into());
        assert_eq!(for_post(&b, &p).description, "글별 설명");
        p.meta_description = Some("  ".into());
        assert_eq!(for_post(&b, &p).description, "요약");
        p.summary.clear();
        assert_eq!(for_post(&b, &p).description, site_name());
    }

    #[test]
    fn post_canonical_type_and_image() {
        let s = for_post(&board("all"), &post());
        assert!(s.canonical.ends_with("/b/news/7"));
        assert!(s.canonical.starts_with("http"));
        assert_eq!(s.og_type, "article");
        assert!(s.image.unwrap().ends_with("/img/3"));
        assert!(s.published.is_some());
        assert!(!s.noindex);
    }

    #[test]
    fn private_board_or_secret_post_is_noindex_without_image() {
        let s = for_post(&board("member"), &post());
        assert!(s.noindex && s.image.is_none());
        let mut p = post();
        p.is_secret = true;
        let s = for_post(&board("all"), &p);
        assert!(s.noindex && s.image.is_none());
    }

    #[test]
    fn board_search_page_is_noindex_and_keeps_query_in_canonical() {
        let b = board("all");
        let plain = for_board(&b, "", false);
        assert!(!plain.noindex);
        assert!(plain.canonical.ends_with("/b/news"));
        assert_eq!(plain.og_type, "website");
        assert_eq!(plain.description, site_name());
        let searched = for_board(&b, "?q=rust", true);
        assert!(searched.noindex);
        assert!(searched.canonical.ends_with("/b/news?q=rust"));
        assert!(for_board(&board("member"), "", false).noindex);
    }
}
