//! 운영자 게시판 관리 (이슈 #80, PRD A-02·A-03). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::controllers::board::valid_slug;
use crate::app::models::board::Board;
use crate::app::services::{board_admin, redirect, seo};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use crate::framework::db_value::DbValue;
use axum::http::StatusCode;
use serde::Serialize;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
const MAX_PER_PAGE: i16 = 100;

/// 폼 기본값(생성) 또는 기존 값(수정). `old()` 가 검증 실패 시 입력값으로 덮어쓴다.
#[derive(Serialize)]
struct FormVals {
    slug: String,
    name: String,
    description: String,
    skin: String,
    /// `old()` 기본값은 문자열만 받으므로 숫자도 문자열로 둔다
    per_page: String,
    perm_list: String,
    perm_read: String,
    perm_write: String,
    perm_comment: String,
}

impl Default for FormVals {
    fn default() -> Self {
        Self {
            slug: String::new(),
            name: String::new(),
            description: String::new(),
            skin: "list".into(),
            per_page: "20".into(),
            perm_list: "all".into(),
            perm_read: "all".into(),
            perm_write: "member".into(),
            perm_comment: "member".into(),
        }
    }
}

impl From<&Board> for FormVals {
    fn from(b: &Board) -> Self {
        Self {
            slug: b.slug.clone(),
            name: b.name.clone(),
            description: b.description.clone().unwrap_or_default(),
            skin: b.skin.clone(),
            per_page: b.per_page.to_string(),
            perm_list: b.perm_list.clone(),
            perm_read: b.perm_read.clone(),
            perm_write: b.perm_write.clone(),
            perm_comment: b.perm_comment.clone(),
        }
    }
}

async fn load(ctx: &Ctx) -> Result<Board, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(Board::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

#[derive(sqlx::FromRow, Serialize)]
struct Row {
    #[sqlx(flatten)]
    board: Board,
    post_count: i64,
}

pub async fn index(ctx: Ctx) -> AppResult {
    let rows: Vec<Row> = crate::framework::dialect::query_as(
        "SELECT b.*, (SELECT COUNT(*) FROM posts p WHERE p.board_id = b.id) AS post_count \
         FROM boards b ORDER BY b.id",
    )
    .fetch_all(&ctx.db)
    .await?;
    ctx.view(
        "admin/boards/index.html",
        minijinja::context! { boards => rows },
    )
}

pub async fn create_form(ctx: Ctx) -> AppResult {
    ctx.view(
        "admin/boards/form.html",
        minijinja::context! { v => FormVals::default(), action => "/admin/boards", is_edit => false },
    )
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    ctx.view(
        "admin/boards/form.html",
        minijinja::context! {
            v => FormVals::from(&b),
            action => format!("/admin/boards/{}", b.id),
            is_edit => true,
        },
    )
}

/// 오류 안내 후 이전 화면으로 돌려보낸다.
async fn reject(ctx: &Ctx, msg: &str) -> AppResult {
    ctx.session.set_flashdata("error", msg).await?;
    ctx.redirect_back()
}

/// 폼 검증. 통과하면 (slug, name, description, skin, per_page, perms…) 를 문자열 슬라이스로 돌려준다.
async fn validate(
    ctx: &Ctx,
    slug_rule: &str,
) -> Result<Result<Vec<(&'static str, DbValue)>, String>, AppError> {
    ctx.validate_or_back(&[
        ("slug=슬러그", slug_rule),
        ("name=이름", "required|max_length[80]"),
        ("description=설명", "max_length[255]"),
        ("skin=스킨", "required|in_list[list,blog,gallery,faq]"),
        ("per_page=페이지당 글 수", "required|numeric"),
        ("perm_list=목록 권한", "required|in_list[all,member,admin]"),
        ("perm_read=상세 권한", "required|in_list[all,member,admin]"),
        ("perm_write=쓰기 권한", "required|in_list[member,admin]"),
        ("perm_comment=댓글 권한", "required|in_list[member,admin]"),
    ])
    .await?;
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim()).to_string();
    let slug = get("slug");
    if !valid_slug(&slug) {
        return Ok(Err(
            "슬러그는 영소문자·숫자·하이픈 2~40자여야 합니다.".into()
        ));
    }
    let per_page: i16 = match get("per_page").parse() {
        Ok(n) if (1..=MAX_PER_PAGE).contains(&n) => n,
        _ => {
            return Ok(Err(format!(
                "페이지당 글 수는 1~{MAX_PER_PAGE} 사이여야 합니다."
            )))
        }
    };
    Ok(Ok(vec![
        ("slug", slug.into()),
        ("name", get("name").into()),
        ("description", get("description").into()),
        ("skin", get("skin").into()),
        ("per_page", per_page.into()),
        ("perm_list", get("perm_list").into()),
        ("perm_read", get("perm_read").into()),
        ("perm_write", get("perm_write").into()),
        ("perm_comment", get("perm_comment").into()),
    ]))
}

/// 검증된 값 목록의 첫 항목(슬러그) 문자열.
fn slug_of<'a>(v: &'a [(&'static str, DbValue)]) -> &'a str {
    match v.first() {
        Some((_, DbValue::Text(s))) => s,
        _ => "",
    }
}

fn as_pairs(v: &[(&'static str, DbValue)]) -> Vec<(&'static str, DbValue)> {
    v.to_vec()
}

/// 쓰기 실패가 사전 검증 뒤 동시 생성 경쟁(슬러그 UNIQUE 위반)인지 확인한다.
async fn slug_taken(ctx: &Ctx, slug: &str, except_id: i64) -> bool {
    crate::framework::dialect::query_scalar::<i64>(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM boards WHERE {} AND id <> ?",
        crate::framework::dialect::eq_ci("slug")
    )))
    .bind(slug)
    .bind(except_id)
    .fetch_one(&ctx.db)
    .await
    .map(|n| n > 0)
    .unwrap_or(false)
}

pub async fn store(ctx: Ctx) -> AppResult {
    let vals = match validate(&ctx, "required|unique[boards.slug]").await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, &msg).await,
    };
    if let Err(e) = Board::insert(&ctx.db, &as_pairs(&vals)).await {
        if slug_taken(&ctx, slug_of(&vals), 0).await {
            return reject(&ctx, "이미 사용 중인 슬러그입니다.").await;
        }
        return Err(e);
    }
    ctx.session
        .set_flashdata("success", "게시판을 만들었습니다.")
        .await?;
    ctx.redirect("/admin/boards")
}

pub async fn update(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    let rule = format!("required|unique[boards.slug,{}]", b.id);
    let vals = match validate(&ctx, &rule).await? {
        Ok(v) => v,
        Err(msg) => return reject(&ctx, &msg).await,
    };
    if let Err(e) = Board::update(&ctx.db, b.id, &as_pairs(&vals)).await {
        if slug_taken(&ctx, slug_of(&vals), b.id).await {
            return reject(&ctx, "이미 사용 중인 슬러그입니다.").await;
        }
        return Err(e);
    }
    // 슬러그가 바뀌면 옛 주소를 새 주소로 보내는 301 을 등록한다(이슈 #139). 실패해도 수정은 유지한다
    if b.slug != slug_of(&vals) {
        if let Err(e) = redirect::register_slug_change(&ctx.db, &b.slug, slug_of(&vals)).await {
            tracing::warn!(error = %e, "슬러그 변경 리다이렉트 등록 실패");
        }
    }
    seo::forget_caches(&ctx).await;
    ctx.session
        .set_flashdata("success", "게시판을 수정했습니다.")
        .await?;
    ctx.redirect("/admin/boards")
}

/// 삭제 확인 화면. 연쇄 삭제될 건수를 보여 주고 슬러그를 다시 입력받는다.
pub async fn delete_form(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    let counts = board_admin::counts(&ctx.db, b.id).await?;
    ctx.view(
        "admin/boards/delete.html",
        minijinja::context! { board => b, counts => counts },
    )
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let b = load(&ctx).await?;
    if ctx.post("confirm_slug").map(|s| s.trim()) != Some(b.slug.as_str()) {
        return reject(&ctx, "확인용 슬러그가 일치하지 않아 삭제하지 않았습니다.").await;
    }
    board_admin::delete_board(&ctx.db, b.id).await?;
    seo::forget_caches(&ctx).await;
    ctx.session
        .set_flashdata("success", "게시판을 삭제했습니다.")
        .await?;
    ctx.redirect("/admin/boards")
}
