//! 검색·공유용 `<head>` 메타 값 (이슈 #129)·llms.txt (이슈 #131). 순수 함수로 두고 컨트롤러는 결과를 뷰에 넘긴다.

use crate::app::models::{board::Board, page::Page, post::Post};
use crate::app::services::og;
use crate::app::services::post_write::effective_description;
use crate::framework::db::DbPool;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 서비스 절대 주소(끝 `/` 제거). 메일 링크·canonical·OG 에 같이 쓴다.
pub fn site_base_url() -> String {
    crate::framework::config::env("APP_BASE_URL", "http://127.0.0.1:3000")
        .trim_end_matches('/')
        .to_string()
}

pub fn site_name() -> String {
    crate::app::services::site::site_name()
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

/// 생성 실패 시 폴백인 사이트 기본 OG 이미지(`public/` 아래 정적 파일, 1200×630)
pub const DEFAULT_OG_IMAGE: &str = "/public/og-default.png";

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
    let public = is_public(board)
        && !post.is_secret
        && crate::app::services::scheduled_publish::post_is_published(post);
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
        // 공개 글만 대표 이미지를 싣는다: 본문 첫 이미지, 없으면 사이트 기본 이미지(이슈 #131)
        image: public.then(|| match post.thumbnail_file_id {
            Some(id) => format!("{base}/img/{id}"),
            // 서버 생성 이미지(이슈 #131 5번). 생성 실패 시 이 URL 이 기본 이미지로 돌린다
            None => format!("{base}{}", og::url_path(post.id, &post.title, &site_name())),
        }),
        published: Some(post.created_at.to_rfc3339()),
        noindex: !public,
    }
}

/// 동적 페이지(이슈 #153). 공개(활성) 페이지만 이 화면에 오므로 색인 대상이다.
pub fn for_page(page: &Page, summary: &str) -> Seo {
    Seo {
        title: page.title.clone(),
        description: effective_description(None, summary, &site_name()),
        canonical: format!("{}/page/{}", site_base_url(), page.slug),
        og_type: "website",
        image: None,
        published: None,
        noindex: false,
    }
}

/// 비회원이 목록·본문을 모두 볼 수 있는 게시판인가
pub fn is_public(board: &Board) -> bool {
    board.perm_list == "all" && board.perm_read == "all"
}

// ---- sitemap.xml · robots.txt · RSS (이슈 #130) ----

/// 사이트맵 캐시 키·TTL(초)
pub const SITEMAP_KEY: &str = "seo:sitemap";
pub const SITEMAP_TTL: u64 = 3600;
/// RSS 캐시 키·TTL(초)
pub const FEED_KEY: &str = "seo:feed";
pub const FEED_TTL: u64 = 900;
/// 사이트맵 글 상한(최신순). 넘으면 자른다(인덱스 파일 분리는 범위 밖)
pub const SITEMAP_POST_LIMIT: i64 = 1000;
/// RSS 항목 수
pub const FEED_LIMIT: i64 = 50;
/// llms.txt 캐시 키·TTL(초)·최근 글 수 (이슈 #131)
pub const LLMS_KEY: &str = "seo:llms";
pub const LLMS_TTL: u64 = 3600;
pub const LLMS_POST_LIMIT: i64 = 50;

/// 비회원에게 공개되는 글: 목록·열람이 모두 `all` 인 게시판의, 비밀글·휴지통이 아닌 글.
/// `posts p JOIN boards b` 별칭을 쓴다. 예약 발행(#134)으로 아직 공개 전인 글도 뺀다.
pub(crate) fn public_post_cond() -> String {
    format!(
        "b.perm_list = 'all' AND b.perm_read = 'all' \
         AND p.is_secret = FALSE AND p.deleted_at IS NULL AND {}",
        crate::app::services::scheduled_publish::published_cond("p")
    )
}

/// XML 텍스트·속성값 이스케이프. XML 1.0 에서 쓸 수 없는 제어 문자는 버린다.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            // XML 1.0 허용 범위 밖(제어 문자, U+FFFE/U+FFFF)은 버린다
            c if (c as u32) < 0x20 || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
    out
}

/// `sitemap.xml` 의 `<lastmod>` (UTC 날짜)
fn lastmod(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d").to_string()
}

/// RSS `<pubDate>` (RFC 2822, UTC). 로케일에 안 흔들리게 직접 포맷한다.
fn pub_date(t: DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

#[derive(Debug, FromRow)]
pub struct SitemapBoard {
    pub slug: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
pub struct SitemapPost {
    pub id: i64,
    pub slug: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
pub struct SitemapPage {
    pub slug: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
pub struct LlmsBoard {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, FromRow)]
pub struct FeedItem {
    pub id: i64,
    pub slug: String,
    pub board_name: String,
    pub title: String,
    pub summary: String,
    pub created_at: DateTime<Utc>,
}

/// 공개 게시판(목록·열람 `all`)
pub async fn sitemap_boards(pool: &DbPool) -> Result<Vec<SitemapBoard>, sqlx::Error> {
    crate::framework::dialect::query_as::<SitemapBoard>(
        "SELECT b.slug, b.updated_at FROM boards b \
         WHERE b.perm_list = 'all' AND b.perm_read = 'all' ORDER BY b.id",
    )
    .fetch_all(pool)
    .await
}

/// 공개(활성) 동적 페이지(이슈 #153)
pub async fn sitemap_pages(pool: &DbPool) -> Result<Vec<SitemapPage>, sqlx::Error> {
    crate::framework::dialect::query_as::<SitemapPage>(
        "SELECT slug, updated_at FROM pages WHERE enabled = ? ORDER BY id",
    )
    .bind(true)
    .fetch_all(pool)
    .await
}

/// 공개 게시판(목록·열람 `all`)의 이름·설명 (llms.txt)
pub async fn llms_boards(pool: &DbPool) -> Result<Vec<LlmsBoard>, sqlx::Error> {
    crate::framework::dialect::query_as::<LlmsBoard>(
        "SELECT b.slug, b.name, b.description FROM boards b \
         WHERE b.perm_list = 'all' AND b.perm_read = 'all' ORDER BY b.id",
    )
    .fetch_all(pool)
    .await
}

/// 공개 글 최신순 `limit` 개(사이트맵)
pub async fn sitemap_posts(pool: &DbPool, limit: i64) -> Result<Vec<SitemapPost>, sqlx::Error> {
    let sql = format!(
        "SELECT p.id, b.slug, p.updated_at FROM posts p JOIN boards b ON b.id = p.board_id \
         WHERE {} ORDER BY p.created_at DESC, p.id DESC LIMIT ?",
        public_post_cond()
    );
    crate::framework::dialect::query_as::<SitemapPost>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// 공개 글 최신순 `limit` 개(RSS)
pub async fn feed_items(pool: &DbPool, limit: i64) -> Result<Vec<FeedItem>, sqlx::Error> {
    let sql = format!(
        "SELECT p.id, b.slug, b.name AS board_name, p.title, p.summary, p.created_at \
         FROM posts p JOIN boards b ON b.id = p.board_id \
         WHERE {} ORDER BY p.created_at DESC, p.id DESC LIMIT ?",
        public_post_cond()
    );
    crate::framework::dialect::query_as::<FeedItem>(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(limit)
        .fetch_all(pool)
        .await
}

/// `sitemap.xml` 본문. 모든 `<loc>` 은 `base` 기준 절대 URL.
pub fn build_sitemap(
    base: &str,
    boards: &[SitemapBoard],
    posts: &[SitemapPost],
    pages: &[SitemapPage],
) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    let mut entry = |path: String, at: DateTime<Utc>, freq: &str, prio: &str| {
        x.push_str(&format!(
            "<url><loc>{}</loc><lastmod>{}</lastmod><changefreq>{freq}</changefreq>\
             <priority>{prio}</priority></url>\n",
            xml_escape(&format!("{base}{path}")),
            lastmod(at)
        ));
    };
    for b in boards {
        entry(format!("/b/{}", b.slug), b.updated_at, "daily", "0.8");
    }
    for p in posts {
        entry(
            format!("/b/{}/{}", p.slug, p.id),
            p.updated_at,
            "weekly",
            "0.6",
        );
    }
    for p in pages {
        entry(format!("/page/{}", p.slug), p.updated_at, "weekly", "0.5");
    }
    x.push_str("</urlset>\n");
    x
}

/// `robots.txt` 본문. 운영자 경로는 적지 않는다: 공개 파일이라 위치만 알려 주게 되고,
/// 색인은 AdminFilter 의 `X-Robots-Tag: noindex` 가 막는다.
pub fn build_robots(base: &str) -> String {
    format!(
        "User-agent: *\nAllow: /\nDisallow: /login\nDisallow: /me/\n\n\
         Sitemap: {base}/sitemap.xml\n"
    )
}

/// `security.txt` 본문. 연락처는 `mailto:`·`https://` URI 이고 `@` 만 있으면 이메일로 본다.
/// 비었거나 형식이 틀리면 `None`. 만료일은 요청 시점부터 180일 뒤라 따로 갱신하지 않는다.
pub fn build_security_txt(
    contact: &str,
    base: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<String> {
    let c = contact.trim();
    if c.is_empty() || c.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return None;
    }
    let uri = if c.starts_with("mailto:") || c.starts_with("https://") {
        c.to_string()
    } else if c.contains('@') && !c.contains(':') {
        format!("mailto:{c}")
    } else {
        return None;
    };
    let expires = (now + chrono::Duration::days(180)).format("%Y-%m-%dT%H:%M:%SZ");
    Some(format!(
        "Contact: {uri}\nExpires: {expires}\nPreferred-Languages: ko, en\n\
         Canonical: {base}/.well-known/security.txt\n"
    ))
}

/// RSS 2.0 본문
pub fn build_feed(base: &str, site_name: &str, items: &[FeedItem]) -> String {
    let mut x = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel>\n\
         <title>{n}</title><link>{l}</link><description>{n}</description>\n",
        n = xml_escape(site_name),
        l = xml_escape(base)
    );
    for i in items {
        let url = xml_escape(&format!("{base}/b/{}/{}", i.slug, i.id));
        x.push_str(&format!(
            "<item><title>{}</title><link>{url}</link><guid>{url}</guid>\
             <pubDate>{}</pubDate><description>{}</description><category>{}</category></item>\n",
            xml_escape(&i.title),
            pub_date(i.created_at),
            xml_escape(&i.summary),
            xml_escape(&i.board_name)
        ));
    }
    x.push_str("</channel></rss>\n");
    x
}

/// 줄바꿈·연속 공백을 한 칸으로 줄인다. llms.txt 는 항목마다 한 줄이어야 한다.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 제어 문자·bidi 제어·zero-width 문자는 버린다(공백류는 `one_line` 이 정리한다).
fn is_invisible(c: char) -> bool {
    (c.is_control() && !c.is_whitespace())
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// llms.txt 한 줄에 넣을 자유 텍스트: 보이지 않는 문자 제거, 한 줄로, Markdown 링크·이스케이프 문자 무력화.
fn md_text(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !is_invisible(*c)).collect();
    one_line(&clean)
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

/// `llms.txt` 본문(이슈 #131). 공개 게시판과 공개 글 최신순만 담는다.
pub fn build_llms(
    base: &str,
    site_name: &str,
    description: &str,
    boards: &[LlmsBoard],
    items: &[FeedItem],
) -> String {
    let mut x = format!(
        "# {}\n\n> {}\n\n## 게시판\n\n",
        md_text(site_name),
        md_text(description)
    );
    for b in boards {
        let desc = b
            .description
            .as_deref()
            .map(md_text)
            .filter(|d| !d.is_empty());
        x.push_str(&format!("- {}", md_text(&b.name)));
        if let Some(d) = desc {
            x.push_str(&format!(": {d}"));
        }
        x.push_str(&format!(" — {base}/b/{}\n", b.slug));
    }
    x.push_str("\n## 최근 글\n\n");
    for i in items {
        x.push_str(&format!(
            "- [{}]({base}/b/{}/{})",
            md_text(&i.title),
            i.slug,
            i.id
        ));
        let summary = md_text(&i.summary);
        if !summary.is_empty() {
            x.push_str(&format!(" — {summary}"));
        }
        x.push('\n');
    }
    x
}

/// 글 작성·수정·삭제·복원 뒤 사이트맵·RSS·llms.txt 캐시를 비운다. 실패해도 요청은 성공시키고 TTL 만료에 맡긴다.
pub async fn forget_caches(ctx: &crate::framework::core::Ctx) {
    for key in [SITEMAP_KEY, FEED_KEY, LLMS_KEY] {
        if let Err(e) = ctx.cache.forget(key).await {
            tracing::warn!(key, error = %e, "SEO 캐시 무효화 실패");
        }
    }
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
            like_count: 0,
            is_notice: false,
            is_secret: false,
            created_at: now,
            updated_at: now,
            published_at: None,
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
        let mut no_thumb = post();
        no_thumb.thumbnail_file_id = None;
        let s = for_post(&board("all"), &no_thumb);
        assert!(s.image.unwrap().contains("/og/7.png?v="));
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

    #[test]
    fn xml_escape_handles_specials_and_control_chars() {
        assert_eq!(
            xml_escape(r#"a&b<c>"d"'e"#),
            "a&amp;b&lt;c&gt;&quot;d&quot;&apos;e"
        );
        assert_eq!(xml_escape("a\u{0}b\u{8}c\u{FFFF}\n"), "abc\n");
    }

    #[test]
    fn security_txt_needs_a_valid_contact() {
        let now = chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let build = |c| build_security_txt(c, "https://x.dev", now);
        let t = build(" sec@x.dev ").unwrap();
        assert!(t.starts_with("Contact: mailto:sec@x.dev\nExpires: 2027-07-14T"));
        assert!(t.contains("Canonical: https://x.dev/.well-known/security.txt\n"));
        assert!(build("https://x.dev/report").is_some());
        for bad in ["", "  ", "http://x.dev", "a@b.c\nX: y", "javascript:x@y"] {
            assert!(build(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn sitemap_robots_feed_shapes() {
        let t = Utc::now();
        let sm = build_sitemap(
            "http://x.dev",
            &[SitemapBoard {
                slug: "news".into(),
                updated_at: t,
            }],
            &[SitemapPost {
                id: 5,
                slug: "news".into(),
                updated_at: t,
            }],
            &[SitemapPage {
                slug: "about".into(),
                updated_at: t,
            }],
        );
        assert!(sm.contains("<loc>http://x.dev/page/about</loc>"));
        assert!(sm.contains("<loc>http://x.dev/b/news</loc>"));
        assert!(sm.contains("<loc>http://x.dev/b/news/5</loc>"));
        assert!(sm.contains("<priority>0.8</priority>") && sm.contains("<priority>0.6</priority>"));
        let r = build_robots("http://x.dev");
        assert!(
            !r.contains("/admin")
                && !r.contains("/upload")
                && r.contains("Sitemap: http://x.dev/sitemap.xml")
        );
        let f = build_feed(
            "http://x.dev",
            "A&B",
            &[FeedItem {
                id: 5,
                slug: "news".into(),
                board_name: "공지".into(),
                title: "<t>".into(),
                summary: "s".into(),
                created_at: t,
            }],
        );
        assert!(f.contains("<title>A&amp;B</title>"));
        assert!(f.contains("<title>&lt;t&gt;</title>"));
        assert!(f.contains("<guid>http://x.dev/b/news/5</guid>"));
        assert!(f.contains(" GMT</pubDate>"));
    }

    #[test]
    fn md_text_neutralizes_links_escapes_and_invisible_chars() {
        assert_eq!(md_text("a\u{202E}b\u{200B}c\u{0}d"), "abcd");
        assert_eq!(md_text(r"x\]"), r"x\\\]");
        assert_eq!(md_text("[a](http://e.x)"), r"\[a\](http://e.x)");
    }

    #[test]
    fn llms_lists_boards_and_posts_one_line_each() {
        let t = Utc::now();
        let x = build_llms(
            "http://x.dev",
            "사이트",
            "소개\n문장",
            &[
                LlmsBoard {
                    slug: "news".into(),
                    name: "공지".into(),
                    description: Some("공지\n사항".into()),
                },
                LlmsBoard {
                    slug: "free".into(),
                    name: "자유".into(),
                    description: None,
                },
            ],
            &[FeedItem {
                id: 5,
                slug: "news".into(),
                board_name: "공지".into(),
                title: "[긴급] 제목".into(),
                summary: "요약\n두줄".into(),
                created_at: t,
            }],
        );
        assert!(x.starts_with("# 사이트\n\n> 소개 문장\n"));
        assert!(x.contains("- 공지: 공지 사항 — http://x.dev/b/news\n"));
        assert!(x.contains("- 자유 — http://x.dev/b/free\n"));
        assert!(x.contains("- [\\[긴급\\] 제목](http://x.dev/b/news/5) — 요약 두줄\n"));
    }
}
