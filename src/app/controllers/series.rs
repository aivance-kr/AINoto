//! 시리즈(연재) 목록·상세·생성·수정·삭제 (이슈 #138).
//! 목록·상세는 비회원도 본다. 생성은 회원, 수정·삭제는 소유자·운영자(`series::can_manage`).
//! 상세의 소속 글은 열람자가 볼 수 있는 글만 낸다(`series::visible_cond`).

use super::board::not_found_counted;
use crate::app::models::series::Series;
use crate::app::services::{
    policy::{self, Viewer},
    series as svc,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use axum::http::StatusCode;

const NOT_FOUND_SERIES: (StatusCode, &str) = (StatusCode::NOT_FOUND, "시리즈를 찾을 수 없습니다.");

async fn load(ctx: &Ctx) -> Result<Series, AppError> {
    let id = ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0);
    let found = match id {
        Some(id) => svc::find(&ctx.db, id).await?,
        None => None,
    };
    match found {
        Some(s) => Ok(s),
        None => Err(not_found_counted(ctx, NOT_FOUND_SERIES).await),
    }
}

async fn render_index(
    ctx: &Ctx,
    viewer: Viewer,
    error: Option<String>,
    title: String,
    description: String,
) -> AppResult {
    let items = svc::list(&ctx.db, viewer).await?;
    ctx.view(
        "series/index.html",
        minijinja::context! {
            user => viewer != Viewer::Guest,
            can_create => viewer != Viewer::Guest,
            items,
            form_error => error,
            title,
            description,
        },
    )
}

/// 전체 시리즈 목록 (GET /series)
pub async fn index(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    render_index(&ctx, viewer, None, String::new(), String::new()).await
}

/// 시리즈 상세 (GET /series/:id)
pub async fn show(ctx: Ctx) -> AppResult {
    let series = load(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let posts = svc::posts(&ctx.db, series.id, viewer).await?;
    let nickname: String =
        crate::framework::dialect::query_scalar("SELECT nickname FROM users WHERE id = ?")
            .bind(series.user_id)
            .fetch_optional(&ctx.db)
            .await?
            .unwrap_or_default();
    ctx.view(
        "series/show.html",
        minijinja::context! {
            user => viewer != Viewer::Guest,
            can_manage => svc::can_manage(series.user_id, viewer),
            series,
            nickname,
            posts,
        },
    )
}

/// 시리즈 생성 (POST /series). 회원만.
pub async fn store(ctx: Ctx) -> AppResult {
    let viewer = policy::viewer(&ctx).await;
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return Err(policy::denied(viewer, "/series"));
    };
    let title = ctx.post("title").cloned().unwrap_or_default();
    let description = ctx.post("description").cloned().unwrap_or_default();
    match svc::parse_input(&title, &description) {
        Ok((t, d)) => {
            let id = svc::create(&ctx.db, uid, &t, d.as_deref()).await?;
            ctx.session
                .set_flashdata("success", "시리즈를 만들었습니다.")
                .await?;
            ctx.redirect(&format!("/series/{id}"))
        }
        Err(msg) => render_index(&ctx, viewer, Some(msg), title, description).await,
    }
}

/// 수정 화면 (GET /series/:id/edit). 소유자·운영자만.
pub async fn edit_form(ctx: Ctx) -> AppResult {
    let series = load(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    if !svc::can_manage(series.user_id, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/series/{}/edit", series.id),
        ));
    }
    let (title, description) = (
        series.title.clone(),
        series.description.clone().unwrap_or_default(),
    );
    ctx.view(
        "series/edit.html",
        minijinja::context! { user => true, series, title, description, form_error => None::<String> },
    )
}

/// 제목·설명 수정 (POST /series/:id). 소유자·운영자만.
pub async fn update(ctx: Ctx) -> AppResult {
    let series = load(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    if !svc::can_manage(series.user_id, viewer) {
        return Err(policy::denied(viewer, &format!("/series/{}", series.id)));
    }
    let title = ctx.post("title").cloned().unwrap_or_default();
    let description = ctx.post("description").cloned().unwrap_or_default();
    match svc::parse_input(&title, &description) {
        Ok((t, d)) => {
            svc::update(&ctx.db, series.id, &t, d.as_deref()).await?;
            ctx.session
                .set_flashdata("success", "시리즈를 수정했습니다.")
                .await?;
            ctx.redirect(&format!("/series/{}", series.id))
        }
        Err(msg) => ctx.view(
            "series/edit.html",
            minijinja::context! { user => true, series, title, description, form_error => Some(msg) },
        ),
    }
}

/// 시리즈 삭제 (POST /series/:id/delete). 글은 남고 소속만 지워진다. 소유자·운영자만.
pub async fn delete(ctx: Ctx) -> AppResult {
    let series = load(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    if !svc::can_manage(series.user_id, viewer) {
        return Err(policy::denied(viewer, &format!("/series/{}", series.id)));
    }
    svc::delete(&ctx.db, series.id).await?;
    ctx.session
        .set_flashdata("success", "시리즈를 삭제했습니다.")
        .await?;
    ctx.redirect("/series")
}
