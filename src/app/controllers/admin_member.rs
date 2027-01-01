//! 운영자 회원 관리 (이슈 #81, PRD A-04~A-06). 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.
//! 목록 → 상세 → 수정/강제 탈퇴 이동 시 검색어·필드·페이지(`list_query`)를 유지한다.

use crate::app::controllers::board::{page_links, PageLink};
use crate::app::controllers::me::check_current_password;
use crate::app::models::user::User;
use crate::app::services::board_search::seoul_datetime;
use crate::app::services::board_url::ListQuery;
use crate::app::services::member_admin::{self, normalize_field, Outcome};
use crate::app::services::{mailer, password_reset, seo};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;
use axum::http::{header, HeaderValue, StatusCode};
use serde::Serialize;

const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "회원을 찾을 수 없습니다.");
const PER_PAGE: u32 = 20;
const BASE: &str = "/admin/members";

fn lq(ctx: &Ctx) -> ListQuery {
    ListQuery::from_ctx_with(ctx, normalize_field)
}

async fn load(ctx: &Ctx) -> Result<User, AppError> {
    let id: i64 = ctx
        .param("id")
        .and_then(|s| s.parse().ok())
        .ok_or(NOT_FOUND)?;
    Ok(User::find(&ctx.db, id).await?.ok_or(NOT_FOUND)?)
}

async fn actor_id(ctx: &Ctx) -> Option<i64> {
    ctx.session.get::<i64>("admin_id").await
}

async fn flash_redirect(ctx: &Ctx, kind: &str, msg: &str, to: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(to)
}

fn seoul(t: Option<chrono::DateTime<chrono::Utc>>) -> String {
    t.map(|t| seoul_datetime(t, "%Y-%m-%d %H:%M"))
        .unwrap_or_default()
}

#[derive(Serialize)]
struct Detail {
    id: i64,
    email: String,
    nickname: String,
    role: String,
    status: String,
    created_at: String,
    email_verified_at: String,
    withdrawn_at: String,
}

impl From<&User> for Detail {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            email: u.email.clone(),
            nickname: u.nickname.clone(),
            role: u.role.clone(),
            status: u.status.clone(),
            created_at: seoul(Some(u.created_at)),
            email_verified_at: seoul(u.email_verified_at),
            withdrawn_at: seoul(u.withdrawn_at),
        }
    }
}

pub async fn index(ctx: Ctx) -> AppResult {
    let q = lq(&ctx);
    let (members, total) = member_admin::list(&ctx.db, &q, PER_PAGE).await?;
    let total_pages = u32::try_from(total).unwrap_or(u32::MAX).div_ceil(PER_PAGE);
    let pages: Vec<PageLink> = page_links(BASE, &q, total_pages);
    let prev_url = (q.page > 1).then(|| format!("{BASE}{}", q.with_page(q.page - 1).to_query()));
    let next_url =
        (q.page < total_pages).then(|| format!("{BASE}{}", q.with_page(q.page + 1).to_query()));
    ctx.view(
        "admin/members/index.html",
        minijinja::context! {
            members,
            total,
            total_pages,
            pages,
            prev_url,
            next_url,
            list_query => q.to_query(),
            base => BASE,
            q => q.q.clone(),
            field => q.field,
            has_search => q.has_search(),
        },
    )
}

pub async fn show(ctx: Ctx) -> AppResult {
    let u = load(&ctx).await?;
    let is_self = actor_id(&ctx).await == Some(u.id);
    ctx.view(
        "admin/members/show.html",
        minijinja::context! { m => Detail::from(&u), is_self, list_query => lq(&ctx).to_query() },
    )
}

/// 메일 없는 설치에서 비밀번호를 잊은 회원에게 전할 재설정 링크를 만든다(1시간, 한 번).
/// 링크는 이 응답에만 보여 주고 저장·로그하지 않는다. 메일이 있으면 본인이 직접 요청하므로 404.
pub async fn reset_link(ctx: Ctx) -> AppResult {
    if !mailer::is_offline() {
        return Err(NOT_FOUND.into());
    }
    let u = load(&ctx).await?;
    let list_query = lq(&ctx).to_query();
    // 다른 운영자의 계정을 넘겨받는 통로가 되지 않게 일반 회원만 허용한다(발급과 한 트랜잭션에서 확인)
    let Some(raw) = password_reset::issue_member_reset_token(&ctx.db, u.id).await? else {
        return flash_redirect(
            &ctx,
            "error",
            "활성 상태인 일반 회원에게만 재설정 링크를 만들 수 있습니다.",
            &format!("{BASE}/{}{list_query}", u.id),
        )
        .await;
    };
    let link = password_reset::reset_link(&seo::site_base_url(), &raw);
    let mut resp = ctx.view(
        "admin/members/reset_link.html",
        minijinja::context! { m => Detail::from(&u), link, list_query },
    )?;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(resp)
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let u = load(&ctx).await?;
    if u.status == "withdrawn" {
        return flash_redirect(
            &ctx,
            "error",
            "탈퇴한 회원은 수정할 수 없습니다.",
            &format!("{BASE}/{}{}", u.id, lq(&ctx).to_query()),
        )
        .await;
    }
    let is_self = actor_id(&ctx).await == Some(u.id);
    ctx.view(
        "admin/members/edit.html",
        minijinja::context! { m => Detail::from(&u), is_self, list_query => lq(&ctx).to_query() },
    )
}

pub async fn update(ctx: Ctx) -> AppResult {
    let u = load(&ctx).await?;
    let list_query = lq(&ctx).to_query();
    let edit_url = format!("{BASE}/{}/edit{list_query}", u.id);
    let show_url = format!("{BASE}/{}{list_query}", u.id);
    ctx.validate_or_back(&[
        ("nickname=닉네임", "required|min_length[2]|max_length[20]"),
        ("role=역할", "required|in_list[member,admin]"),
        ("status=상태", "required|in_list[pending,active]"),
    ])
    .await?;
    let get = |k: &str| ctx.post(k).map_or("", |s| s.trim()).to_string();
    let (nickname, role, status) = (get("nickname"), get("role"), get("status"));
    if nickname.chars().count() < 2 {
        return flash_redirect(&ctx, "error", "닉네임은 2자 이상이어야 합니다.", &edit_url).await;
    }
    // 자기 자신의 운영자 권한 해제·비활성화는 확인 체크가 있어야 한다
    let is_self = actor_id(&ctx).await == Some(u.id);
    let loses_admin = u.role == "admin" && (role != "admin" || status != "active");
    if is_self && loses_admin && ctx.post("confirm_self").map(String::as_str) != Some("1") {
        return flash_redirect(
            &ctx,
            "error",
            "본인의 운영자 권한을 해제하려면 확인 항목에 체크해야 합니다.",
            &edit_url,
        )
        .await;
    }
    // 역할 변경(승격·강등)은 수행하는 운영자의 비밀번호를 다시 확인한다(#109)
    let changes_role = u.role != role;
    if changes_role {
        let actor = match actor_id(&ctx).await {
            Some(id) => User::find(&ctx.db, id).await?,
            None => None,
        }
        .ok_or((StatusCode::UNAUTHORIZED, "로그인이 필요합니다."))?;
        if !check_current_password(&ctx, actor.id, "current_password", actor.password_hash).await? {
            return ctx.redirect(&edit_url);
        }
    }
    match member_admin::update(&ctx.db, u.id, &nickname, &role, &status, changes_role).await? {
        Outcome::Done => {
            if is_self && loses_admin {
                // 운영자 세션은 AdminFilter 가 다음 요청에서 끊는다. 사이트 첫 화면으로 보낸다
                return flash_redirect(&ctx, "success", "운영자 권한이 해제되었습니다.", "/").await;
            }
            flash_redirect(&ctx, "success", "회원 정보를 수정했습니다.", &show_url).await
        }
        Outcome::NotFound => Err(NOT_FOUND.into()),
        Outcome::Withdrawn => {
            flash_redirect(
                &ctx,
                "error",
                "탈퇴한 회원은 수정할 수 없습니다.",
                &show_url,
            )
            .await
        }
        Outcome::LastAdmin => {
            flash_redirect(
                &ctx,
                "error",
                "마지막 활성 운영자는 강등하거나 비활성화할 수 없습니다.",
                &edit_url,
            )
            .await
        }
        // 대상을 읽은 뒤 다른 운영자가 역할을 바꾼 경우. 비밀번호를 확인하지 않았으므로 다시 입력받는다
        Outcome::NeedsPassword => {
            flash_redirect(
                &ctx,
                "error",
                "역할을 바꾸려면 현재 비밀번호를 입력해야 합니다.",
                &edit_url,
            )
            .await
        }
    }
}

pub async fn withdraw_form(ctx: Ctx) -> AppResult {
    let u = load(&ctx).await?;
    let list_query = lq(&ctx).to_query();
    if u.status == "withdrawn" {
        return flash_redirect(
            &ctx,
            "error",
            "이미 탈퇴한 회원입니다.",
            &format!("{BASE}/{}{list_query}", u.id),
        )
        .await;
    }
    ctx.view(
        "admin/members/withdraw.html",
        minijinja::context! { m => Detail::from(&u), list_query },
    )
}

pub async fn withdraw(ctx: Ctx) -> AppResult {
    let u = load(&ctx).await?;
    let list_query = lq(&ctx).to_query();
    let back = format!("{BASE}/{}/withdraw{list_query}", u.id);
    // 운영자 본인은 탈퇴시키지 않는다(/me 의 운영자 직접 탈퇴 금지와 같은 규칙)
    if actor_id(&ctx).await == Some(u.id) {
        return flash_redirect(
            &ctx,
            "error",
            "본인 계정은 탈퇴시킬 수 없습니다.",
            &format!("{BASE}/{}{list_query}", u.id),
        )
        .await;
    }
    let typed = ctx.post("confirm_email").map_or("", |s| s.trim());
    if !typed.eq_ignore_ascii_case(&u.email) {
        return flash_redirect(
            &ctx,
            "error",
            "확인용 이메일이 일치하지 않아 탈퇴 처리하지 않았습니다.",
            &back,
        )
        .await;
    }
    match member_admin::force_withdraw(&ctx.db, u.id).await? {
        Outcome::Done => {
            crate::app::services::hooks::emit(
                &ctx.state,
                crate::app::services::webhook::USER_WITHDRAWN,
                "",
                serde_json::json!({ "id": u.id }),
            )
            .await;
            flash_redirect(
                &ctx,
                "success",
                "회원을 탈퇴 처리했습니다.",
                &format!("{BASE}{list_query}"),
            )
            .await
        }
        Outcome::NotFound => Err(NOT_FOUND.into()),
        Outcome::Withdrawn => {
            flash_redirect(
                &ctx,
                "error",
                "이미 탈퇴한 회원입니다.",
                &format!("{BASE}{list_query}"),
            )
            .await
        }
        // 강제 탈퇴는 `NeedsPassword` 를 돌려주지 않는다
        Outcome::LastAdmin | Outcome::NeedsPassword => {
            flash_redirect(
                &ctx,
                "error",
                "마지막 활성 운영자는 탈퇴시킬 수 없습니다.",
                &back,
            )
            .await
        }
    }
}
