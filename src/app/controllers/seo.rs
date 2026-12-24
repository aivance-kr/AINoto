//! sitemap.xml · robots.txt · RSS(`/feed`) (이슈 #130) · llms.txt (이슈 #131). 비회원에게 공개된 글만 낸다.

use crate::app::models::{board::Board, post::Post};
use crate::app::services::{og, seo};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Redirect, Response},
};

fn respond(content_type: &'static str, cache: &'static str, body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache),
        ],
        body,
    )
        .into_response()
}

/// `GET /sitemap.xml`
pub async fn sitemap(ctx: Ctx) -> AppResult {
    let xml: String = ctx
        .cache
        .remember(seo::SITEMAP_KEY, seo::SITEMAP_TTL, || async {
            let boards = seo::sitemap_boards(&ctx.db).await?;
            let posts = seo::sitemap_posts(&ctx.db, seo::SITEMAP_POST_LIMIT).await?;
            let pages = seo::sitemap_pages(&ctx.db).await?;
            Ok::<_, AppError>(seo::build_sitemap(
                &seo::site_base_url(),
                &boards,
                &posts,
                &pages,
            ))
        })
        .await?;
    Ok(respond(
        "application/xml; charset=utf-8",
        "public, max-age=3600",
        xml,
    ))
}

/// `GET /robots.txt`
pub async fn robots(_ctx: Ctx) -> AppResult {
    Ok(respond(
        "text/plain; charset=utf-8",
        "public, max-age=3600",
        seo::build_robots(&seo::site_base_url()),
    ))
}

/// `GET /.well-known/security.txt` — 취약점 신고 창구(RFC 9116). `SECURITY_CONTACT` 가 없으면 404.
pub async fn security_txt(_ctx: Ctx) -> AppResult {
    let contact = std::env::var("SECURITY_CONTACT").unwrap_or_default();
    let body = seo::build_security_txt(&contact, &seo::site_base_url(), chrono::Utc::now())
        .ok_or_else(|| {
            AppError::Status(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.".into())
        })?;
    Ok(respond(
        "text/plain; charset=utf-8",
        "public, max-age=3600",
        body,
    ))
}

/// `GET /{IndexNow 키}.txt` — 소유 확인용 키 파일. 경로가 현재 키와 같을 때만 응답한다.
pub fn indexnow_key_file(path: &str) -> Option<axum::response::Response> {
    let key = crate::app::jobs::index_now::key()?;
    (path == format!("/{key}.txt"))
        .then(|| respond("text/plain; charset=utf-8", "public, max-age=3600", key))
}

/// `GET /feed` — 공개 글 최신 50개
pub async fn feed(ctx: Ctx) -> AppResult {
    let xml: String = ctx
        .cache
        .remember(seo::FEED_KEY, seo::FEED_TTL, || async {
            let items = seo::feed_items(&ctx.db, seo::FEED_LIMIT).await?;
            let name = seo::site_name();
            Ok::<_, AppError>(seo::build_feed(&seo::site_base_url(), &name, &items))
        })
        .await?;
    Ok(respond(
        "application/rss+xml; charset=utf-8",
        "public, max-age=900",
        xml,
    ))
}

/// `GET /llms.txt` — 공개 게시판·공개 글 최신 50개 요약
pub async fn llms(ctx: Ctx) -> AppResult {
    let txt: String = ctx
        .cache
        .remember(seo::LLMS_KEY, seo::LLMS_TTL, || async {
            let boards = seo::llms_boards(&ctx.db).await?;
            let items = seo::feed_items(&ctx.db, seo::LLMS_POST_LIMIT).await?;
            let name = seo::site_name();
            // 사이트 설명 기본값은 #129 의 홈 메타와 같다(APP_NAME)
            Ok::<_, AppError>(seo::build_llms(
                &seo::site_base_url(),
                &name,
                &name,
                &boards,
                &items,
            ))
        })
        .await?;
    Ok(respond(
        "text/plain; charset=utf-8",
        "public, max-age=3600",
        txt,
    ))
}

/// `GET /og/:file` (`<글id>.png`) — 공개 글의 제목을 그린 OG 이미지(이슈 #131).
/// 비회원이 볼 수 없는 글(비공개 게시판·비밀글·휴지통)은 404. 생성에 실패하면 기본 이미지로 돌린다.
pub async fn og_image(ctx: Ctx) -> AppResult {
    let not_found = || AppError::Status(StatusCode::NOT_FOUND, "이미지를 찾을 수 없습니다.".into());
    let id = ctx
        .param("file")
        .and_then(|f| f.strip_suffix(".png").and_then(|n| n.parse::<i64>().ok()))
        .filter(|id| *id > 0)
        .ok_or_else(not_found)?;
    let post = Post::find(&ctx.db, id)
        .await?
        .filter(|p| {
            p.deleted_at.is_none()
                && !p.is_secret
                && crate::app::services::scheduled_publish::post_is_published(p)
        })
        .ok_or_else(not_found)?;
    let board = Board::find(&ctx.db, post.board_id)
        .await?
        .filter(seo::is_public)
        .ok_or_else(not_found)?;
    let _ = board;
    match og::ensure(post.id, &post.title, &seo::site_name()).await {
        Ok(path) => match tokio::fs::read(&path).await {
            Ok(bytes) => Ok((
                [
                    (header::CONTENT_TYPE, "image/png"),
                    (header::CACHE_CONTROL, "public, max-age=3600"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                bytes,
            )
                .into_response()),
            Err(e) => {
                tracing::warn!(error = %e, post_id = id, "OG 이미지 읽기 실패 — 기본 이미지로 대체");
                Ok(default_redirect())
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, post_id = id, "OG 이미지 생성 실패 — 기본 이미지로 대체");
            Ok(default_redirect())
        }
    }
}

fn default_redirect() -> Response {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Redirect::temporary(seo::DEFAULT_OG_IMAGE),
    )
        .into_response()
}
