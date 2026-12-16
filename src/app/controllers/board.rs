//! 게시판 목록·상세 (이슈 #75, TRD §6).

use crate::app::models::{board::Board, post::Post};
use crate::app::services::{
    auth::percent_encode,
    board_search::{self, seoul_datetime},
    board_url::ListQuery,
    html_sanitizer, ip_block, page_visit,
    policy::{self, Viewer},
    redirect, scheduled_publish, seo, series, view_count,
};
use crate::framework::core::{AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::StatusCode;
use chrono::Utc;
use serde::Serialize;

const NOT_FOUND_BOARD: (StatusCode, &str) = (StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
pub(super) const NOT_FOUND_POST: (StatusCode, &str) =
    (StatusCode::NOT_FOUND, "게시글을 찾을 수 없습니다.");

/// 슬러그 형식(`^[a-z0-9-]{2,40}$`)
pub(super) fn valid_slug(s: &str) -> bool {
    (2..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) async fn load_board(ctx: &Ctx) -> Result<Board, crate::framework::core::AppError> {
    let slug = ctx.param("slug").map(String::as_str).unwrap_or("");
    let board = if valid_slug(slug) {
        Board::query()
            .where_eq_ci("slug", slug)
            .first(&ctx.db)
            .await?
    } else {
        None
    };
    match board {
        Some(b) => Ok(b),
        None => {
            // 슬러그를 바꾼 게시판의 옛 주소는 리다이렉트로 보낸다(이슈 #139)
            if let Some(r) = redirect::response_for_404(&ctx.db, &ctx.method, &ctx.path).await {
                return Err(crate::framework::core::AppError::Response(r));
            }
            Err(not_found_counted(ctx, NOT_FOUND_BOARD).await)
        }
    }
}

/// 앱 코드가 내는 404 를 IP 별로 센다(1시간 내 서로 다른 경로 10개면 자동 차단, 이슈 #125). 응답은 그대로 404 다.
pub(super) async fn not_found_counted(
    ctx: &Ctx,
    err: (StatusCode, &'static str),
) -> crate::framework::core::AppError {
    ip_block::record_not_found(&ctx.cache, &ctx.db, &ctx.ip, &ctx.path).await;
    // 404 는 방문 통계에서 뺀다(이슈 #244)
    page_visit::forget(&ctx.db, &ctx.ip, &ctx.path).await;
    err.into()
}

/// 스킨 템플릿 경로. DB 값을 그대로 경로에 쓰지 않고 화이트리스트로만 고른다.
fn skin_template(skin: &str) -> &'static str {
    match skin {
        "blog" => "board/skin_blog.html",
        "gallery" => "board/skin_gallery.html",
        "faq" => "board/skin_faq.html",
        _ => "board/skin_list.html",
    }
}

#[derive(Serialize)]
struct TagLink {
    name: String,
    url: String,
}

#[derive(Serialize)]
pub(crate) struct PageLink {
    n: u32,
    url: String,
    current: bool,
}

/// 현재 페이지 주변 링크(검색어·필드 유지). 전체가 10페이지 이하면 모두 보여 준다.
pub(crate) fn page_links(base: &str, q: &ListQuery, total_pages: u32) -> Vec<PageLink> {
    page_links_with(q.page, total_pages, |n| {
        format!("{base}{}", q.with_page(n).to_query())
    })
}

/// `ListQuery` 밖의 쿼리 키를 유지해야 하는 목록(휴지통 `type`)용. 페이지 번호 → URL 을 직접 만든다.
pub(crate) fn page_links_with(
    page: u32,
    total_pages: u32,
    url: impl Fn(u32) -> String,
) -> Vec<PageLink> {
    let (from, to) = if total_pages <= 10 {
        (1, total_pages)
    } else {
        let from = page.saturating_sub(4).max(1);
        (from, (from + 8).min(total_pages))
    };
    (from..=to)
        .map(|n| PageLink {
            n,
            url: url(n),
            current: n == page,
        })
        .collect()
}

/// FAQ 스킨은 목록에 본문 전체를 싣는다. 한 글 본문이 최대 1MB(`MAX_CONTENT_BYTES`)이고
/// 공지(최대 `MAX_NOTICES`건)도 함께 실리므로, 일반 상한(100건)을 그대로 쓰면 응답이 지나치게 커진다.
/// 그래서 FAQ 스킨만 페이지당 건수를 이 값으로 한 번 더 제한한다(관리자 폼 검증은 다른 스킨과 공유하므로 그대로 둔다).
/// 운영 데이터를 보고 조정할 수 있게 상수 한 곳에서만 바꾼다.
const FAQ_MAX_PER_PAGE: u32 = 20;

/// 스킨별 실제 페이지당 건수
fn effective_per_page(skin: &str, per_page: i16) -> u32 {
    let n = u32::try_from(per_page).unwrap_or(20).clamp(1, 100);
    if skin == "faq" {
        n.min(FAQ_MAX_PER_PAGE)
    } else {
        n
    }
}

pub async fn index(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let base = format!("/b/{}", board.slug);
    if !policy::can_list(&board, viewer) {
        return Err(policy::denied(viewer, &format!("{base}{}", lq.to_query())));
    }

    let per_page = effective_per_page(&board.skin, board.per_page);
    // 본문은 FAQ 스킨이고 상세 열람 권한(perm_read)도 있을 때만 싣는다(목록만 볼 수 있는 열람자에게 본문이 새지 않게)
    let include_content = board.skin == "faq" && policy::can_read(&board, viewer);
    let (posts, total) =
        board_search::search(&ctx.db, board.id, &lq, per_page, viewer, include_content).await?;
    // 공지는 검색이 아닌 1페이지에서만 상단에 고정한다
    let notices = if lq.page == 1 && !lq.has_search() {
        board_search::notices(&ctx.db, board.id, viewer, include_content).await?
    } else {
        Vec::new()
    };
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(per_page);
    let pages = page_links(&base, &lq, total_pages);
    let prev_url = (lq.page > 1).then(|| format!("{base}{}", lq.with_page(lq.page - 1).to_query()));
    let next_url =
        (lq.page < total_pages).then(|| format!("{base}{}", lq.with_page(lq.page + 1).to_query()));
    let list_query = lq.to_query();
    let seo = seo::for_board(&board, &list_query, lq.has_search());
    let archive_months = board_search::months_cached(&ctx, board.id).await?;

    ctx.view(
        skin_template(&board.skin),
        minijinja::context! {
            user => viewer != Viewer::Guest,
            can_write => policy::can_write(&board, viewer),
            seo,
            board,
            posts,
            notices,
            total,
            total_pages,
            pages,
            prev_url,
            next_url,
            list_query,
            base,
            archive_months,
            q => lq.q,
            field => lq.field,
            has_search => lq.has_search(),
        },
    )
}

const NOT_FOUND_MONTH: (StatusCode, &str) = (StatusCode::NOT_FOUND, "잘못된 월입니다.");

/// 인기글·아카이브·태그는 제목·태그를 모아 보여 주므로 목록 권한과 열람 권한을 모두 요구한다.
fn can_browse(board: &Board, viewer: Viewer) -> bool {
    policy::can_list(board, viewer) && policy::can_read(board, viewer)
}

/// 인기글(공감 1개 = 조회 10회 가중, 상위 10개, 15분 캐시)
pub async fn popular(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let base = format!("/b/{}", board.slug);
    if !can_browse(&board, viewer) {
        return Err(policy::denied(viewer, &format!("{base}/popular")));
    }
    let posts = board_search::popular_cached(&ctx, board.id).await?;
    ctx.view(
        "board/popular.html",
        minijinja::context! {
            user => viewer != Viewer::Guest,
            board,
            posts,
            base,
            list_query => "",
        },
    )
}

/// 월별 아카이브. `:ym` 은 `YYYY-MM` 만 받는다.
pub async fn archive(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let Some(ym) = ctx.param("ym").and_then(|v| board_search::parse_ym(v)) else {
        return Err(not_found_counted(&ctx, NOT_FOUND_MONTH).await);
    };
    let viewer = policy::viewer(&ctx).await;
    let base = format!("/b/{}", board.slug);
    let ym_label = format!("{:04}-{:02}", ym.0, ym.1);
    let page_base = format!("{base}/archive/{ym_label}");
    if !can_browse(&board, viewer) {
        return Err(policy::denied(viewer, &page_base));
    }
    // 아카이브는 `page` 만 쓴다(검색어·필드는 무시)
    let mut lq = ListQuery::from_ctx(&ctx);
    lq.q.clear();
    lq.field = "all";
    let per_page = u32::try_from(board.per_page).unwrap_or(20).clamp(1, 100);
    let (posts, total) =
        board_search::archive(&ctx.db, board.id, ym, lq.page, per_page, viewer).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(per_page);
    let pages = page_links(&page_base, &lq, total_pages);
    let prev_url =
        (lq.page > 1).then(|| format!("{page_base}{}", lq.with_page(lq.page - 1).to_query()));
    let next_url = (lq.page < total_pages)
        .then(|| format!("{page_base}{}", lq.with_page(lq.page + 1).to_query()));
    let archive_months = board_search::months_cached(&ctx, board.id).await?;
    ctx.view(
        "board/archive.html",
        minijinja::context! {
            user => viewer != Viewer::Guest,
            board,
            posts,
            total,
            total_pages,
            pages,
            prev_url,
            next_url,
            base,
            ym => ym_label,
            archive_months,
            list_query => "",
        },
    )
}

/// 태그 인덱스(태그별 공개 글 수). 클릭하면 기존 태그 검색으로 간다.
pub async fn tags(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let base = format!("/b/{}", board.slug);
    if !can_browse(&board, viewer) {
        return Err(policy::denied(viewer, &format!("{base}/tags")));
    }
    let tags: Vec<TagCountLink> = board_search::tag_counts(&ctx.db, board.id)
        .await?
        .into_iter()
        .map(|t| TagCountLink {
            url: format!("{base}?q={}&field=tag", percent_encode(&t.name)),
            name: t.name,
            count: t.count,
        })
        .collect();
    ctx.view(
        "board/tags.html",
        minijinja::context! { user => viewer != Viewer::Guest, board, tags, base },
    )
}

#[derive(Serialize)]
struct TagCountLink {
    name: String,
    url: String,
    count: i64,
}

/// 상세 화면의 첨부파일 한 줄
#[derive(serde::Serialize, sqlx::FromRow)]
struct Attachment {
    id: i64,
    original_name: String,
    size: i64,
}

/// 상세 화면의 댓글 한 줄
#[derive(serde::Serialize)]
struct CommentView {
    id: i64,
    nickname: String,
    content: String,
    created_at: String,
    can_delete: bool,
}

#[derive(sqlx::FromRow)]
struct CommentRow {
    id: i64,
    user_id: i64,
    content: String,
    created_at: chrono::DateTime<Utc>,
    nickname: Option<String>,
}

pub async fn show(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let Some(id) = ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0)
    else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let base = format!("/b/{}", board.slug);
    if !policy::can_read(&board, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("{base}/{id}{}", lq.to_query()),
        ));
    }
    let Some(post) = Post::find(&ctx.db, id)
        .await?
        .filter(|p| p.board_id == board.id && p.deleted_at.is_none())
    else {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    };
    // 예약 발행 전 글은 작성자·운영자 외에는 존재 자체를 숨긴다(404, 이슈 #134)
    let scheduled_at = post
        .published_at
        .filter(|t| !scheduled_publish::is_published(Some(*t), Utc::now()));
    if scheduled_at.is_some() && !policy::can_edit(&post, viewer) {
        return Err(not_found_counted(&ctx, NOT_FOUND_POST).await);
    }
    if !policy::can_read_post(&post, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("{base}/{id}{}", lq.to_query()),
        ));
    }

    // 조회수는 실패해도 화면을 막지 않는다. 공개 전(예약) 글은 기록하지 않는다
    let mut views = post.view_count;
    if scheduled_at.is_none() {
        let today = view_count::seoul_today(Utc::now());
        match view_count::record_view(&ctx.db, post.id, &ctx.ip, &view_count::salt(), today).await {
            Ok(true) => views += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, post_id = post.id, "조회수 기록 실패"),
        }
    }
    let scheduled_label = scheduled_at.map(|t| seoul_datetime(t, "%Y-%m-%d %H:%M"));
    render_detail(&ctx, &board, &post, viewer, views, scheduled_label, false).await
}

/// 상세 화면 렌더링. `show` 와 미리보기(`preview::show`, 이슈 #135)가 같이 쓴다.
/// 권한·조회수 판정은 호출자가 끝낸 뒤 부른다. `preview` 면 열람자를 비회원으로 보고
/// 댓글 작성·삭제, 수정·삭제 버튼, 목록 링크를 내지 않으며 SEO 메타 대신 `noindex, nofollow` 를 낸다.
pub(super) async fn render_detail(
    ctx: &Ctx,
    board: &Board,
    post: &Post,
    viewer: Viewer,
    views: i32,
    scheduled_label: Option<String>,
    preview: bool,
) -> AppResult {
    let viewer = if preview { Viewer::Guest } else { viewer };
    let lq = ListQuery::from_ctx(ctx);
    let base = format!("/b/{}", board.slug);

    let nickname: String =
        crate::framework::dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
            .bind(post.user_id)
            .fetch_optional(&ctx.db)
            .await?
            .unwrap_or_default();
    let tag_names: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id = ? ORDER BY t.name",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;

    let related = if preview || tag_names.is_empty() {
        Vec::new()
    } else {
        board_search::related(&ctx.db, board.id, post.id).await?
    };
    let tags: Vec<TagLink> = tag_names
        .into_iter()
        .map(|name| TagLink {
            url: format!("{base}?q={}&field=tag", percent_encode(&name)),
            name,
        })
        .collect();
    let attachments: Vec<Attachment> = crate::framework::dialect::query_as(
        "SELECT id, original_name, size FROM files \
         WHERE post_id = ? AND kind = 'attachment' ORDER BY id",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;
    let comment_rows: Vec<CommentRow> = crate::framework::dialect::query_as(
        "SELECT c.id, c.user_id, c.content, c.created_at, u.nickname \
         FROM comments c LEFT JOIN users u ON u.id = c.user_id \
         WHERE c.post_id = ? AND c.status = 'approved' AND c.deleted_at IS NULL ORDER BY c.id",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;
    let comments: Vec<CommentView> = comment_rows
        .into_iter()
        .map(|c| CommentView {
            id: c.id,
            nickname: c.nickname.unwrap_or_else(|| "알 수 없음".into()),
            content: c.content,
            created_at: seoul_datetime(c.created_at, "%Y-%m-%d %H:%M"),
            can_delete: policy::can_delete_comment(c.user_id, viewer),
        })
        .collect();
    let list_query = lq.to_query();
    let can_comment = !preview && policy::can_comment(board, viewer);
    let seo = seo::for_post(board, post);
    // 공감 여부는 회원만 조회한다(미리보기는 비회원 취급)
    let liked = match viewer {
        Viewer::Member(uid) | Viewer::Admin(uid) => {
            crate::app::services::like::liked_by(&ctx.db, post.id, uid).await?
        }
        Viewer::Guest => false,
    };
    // 시리즈 이전·다음 내비(이슈 #138). 미리보기는 비회원 기준이라 비공개 글로 이어지지 않는다
    let series_nav = series::nav_for_post(&ctx.db, post.id, viewer).await?;
    ctx.view(
        "board/show.html",
        minijinja::context! {
            seo,
            series_nav,
            is_preview => preview,
            user => viewer != Viewer::Guest,
            can_edit => policy::can_edit(post, viewer),
            id => post.id,
            base => &base,
            created_at => seoul_datetime(post.created_at, "%Y-%m-%d %H:%M"),
            scheduled_label,
            title => &post.title,
            // 저장 시 정화돼 있어도 렌더 시점에 한 번 더 정화한다(이중 방어)
            content => html_sanitizer::sanitize(&post.content),
            view_count => views,
            comment_count => post.comment_count,
            like_count => post.like_count,
            liked,
            nickname,
            tags,
            related,
            attachments,
            comments,
            can_comment,
            board,
            list_url => format!("{base}{list_query}"),
            list_query,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faq_per_page_is_capped_but_others_are_not() {
        assert_eq!(effective_per_page("faq", 100), FAQ_MAX_PER_PAGE);
        assert_eq!(effective_per_page("faq", 5), 5);
        assert_eq!(effective_per_page("list", 100), 100);
        assert_eq!(effective_per_page("blog", 0), 1);
    }

    #[test]
    fn slug_rules() {
        assert!(valid_slug("free-1"));
        assert!(!valid_slug("a"));
        assert!(!valid_slug("Free"));
        assert!(!valid_slug("a_b"));
        assert!(!valid_slug(&"a".repeat(41)));
    }

    #[test]
    fn skin_whitelist() {
        assert_eq!(skin_template("blog"), "board/skin_blog.html");
        assert_eq!(skin_template("gallery"), "board/skin_gallery.html");
        assert_eq!(skin_template("faq"), "board/skin_faq.html");
        assert_eq!(skin_template("../x"), "board/skin_list.html");
    }

    #[test]
    fn page_window_keeps_query() {
        let q = ListQuery::parse(Some("a"), Some("title"), Some("12"));
        let links = page_links("/b/free", &q, 30);
        assert_eq!(links.first().unwrap().n, 8);
        assert_eq!(links.last().unwrap().n, 16);
        let cur = links.iter().find(|l| l.current).unwrap();
        assert_eq!(cur.url, "/b/free?q=a&field=title&page=12");
    }
}
