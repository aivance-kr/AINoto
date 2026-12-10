//! sitemap.xml · robots.txt · RSS(`/feed`) (이슈 #130) · llms.txt (이슈 #131). 비회원에게 공개된 글만 낸다.

use crate::app::services::seo;
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::{
    http::header,
    response::{IntoResponse, Response},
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
            Ok::<_, AppError>(seo::build_sitemap(&seo::site_base_url(), &boards, &posts))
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

/// `GET /feed` — 공개 글 최신 50개
pub async fn feed(ctx: Ctx) -> AppResult {
    let xml: String = ctx
        .cache
        .remember(seo::FEED_KEY, seo::FEED_TTL, || async {
            let items = seo::feed_items(&ctx.db, seo::FEED_LIMIT).await?;
            let name = crate::framework::config::AppConfig::get().app_name.clone();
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
            let name = crate::framework::config::AppConfig::get().app_name.clone();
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
