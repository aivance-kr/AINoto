//! 게시글 글쓰기·수정·삭제 (이슈 #76, TRD §6.4·§6.5).
//! 권한 판정은 `policy` 로만 한다: 글쓰기 `can_write`, 수정·삭제 `can_edit`(작성자·운영자).

use super::board::{load_board, not_found_counted, NOT_FOUND_POST};
use crate::app::jobs::index_now::{self, IndexNowJob};
use crate::app::models::{board::Board, post::Post};
use crate::app::services::{
    board_search::{self, seoul_datetime},
    board_url::ListQuery,
    hooks,
    policy::{self, Viewer},
    post_write::{self, PostInput},
    preview, scheduled_publish, seo, series, spam, upload, webhook,
};
use crate::framework::core::{AppError, AppResult, Ctx};
use crate::framework::db::Model;

/// 수정 화면의 미리보기 링크 한 줄(이슈 #135). 원문 토큰은 저장하지 않으므로 만료 시각만 보인다
#[derive(serde::Serialize)]
struct PreviewLinkView {
    id: i64,
    expires_at: String,
}

/// 글쓰기 폼의 시리즈 체크박스 한 줄(이슈 #138)
#[derive(serde::Serialize)]
struct SeriesChoice {
    id: i64,
    title: String,
    checked: bool,
}

/// 폼에 다시 채울 값
struct FormValues {
    title: String,
    content: String,
    tags: String,
    meta_description: String,
    published_at: String,
    is_notice: bool,
    is_secret: bool,
}

pub(super) async fn load_post(ctx: &Ctx, board: &Board) -> Result<Post, AppError> {
    let id = ctx
        .param("id")
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| *id > 0);
    let post = match id {
        Some(id) => Post::find(&ctx.db, id)
            .await?
            .filter(|p| p.board_id == board.id && p.deleted_at.is_none()),
        None => None,
    };
    match post {
        Some(p) => Ok(p),
        None => Err(not_found_counted(ctx, NOT_FOUND_POST).await),
    }
}

async fn render_form(
    ctx: &Ctx,
    board: &Board,
    lq: &ListQuery,
    action: &str,
    post_id: Option<i64>,
    v: FormValues,
    error: Option<String>,
) -> AppResult {
    let viewer = policy::viewer(ctx).await;
    let is_admin = matches!(viewer, Viewer::Admin(_));
    let captcha_question = if spam::needs_captcha(ctx, viewer).await? {
        Some(spam::issue_captcha(ctx).await?)
    } else {
        None
    };
    let attachment_count = match post_id {
        Some(id) => upload::attachment_count(&ctx.db, id).await?,
        None => 0,
    };
    // 수정 화면에만: 유효한 미리보기 링크 목록(이슈 #135). 권한(can_edit)은 호출한 쪽이 이미 확인했다
    let (preview_links, preview_base) = match post_id {
        Some(id) => (
            preview::list(&ctx.db, id)
                .await?
                .into_iter()
                .map(|l| PreviewLinkView {
                    id: l.id,
                    expires_at: seoul_datetime(l.expires_at, "%Y-%m-%d %H:%M"),
                })
                .collect(),
            format!("/b/{}/{id}/preview", board.slug),
        ),
        None => (Vec::new(), String::new()),
    };
    // 시리즈 선택란(이슈 #138): 고를 수 있는 시리즈와 체크 상태. 다시 그리는 경우 제출한 체크를 유지한다
    let checked: Vec<i64> = if ctx.post("series_field").is_some() {
        series::parse_series_ids(ctx.post_data.keys())
    } else if let Some(id) = post_id {
        series::ids_of_post(&ctx.db, id).await?
    } else {
        Vec::new()
    };
    let series_choices: Vec<SeriesChoice> = series::selectable(&ctx.db, viewer)
        .await?
        .into_iter()
        .map(|(id, title)| SeriesChoice {
            checked: checked.contains(&id),
            id,
            title,
        })
        .collect();
    ctx.view(
        "board/write.html",
        minijinja::context! {
            user => true,
            board,
            action,
            series_choices,
            preview_links,
            preview_base,
            is_edit => post_id.is_some(),
            title => v.title,
            content => v.content,
            tags => v.tags,
            meta_description => v.meta_description,
            published_at => v.published_at,
            is_notice => v.is_notice,
            is_secret => v.is_secret,
            is_admin,
            captcha_question,
            attachment_count,
            form_error => error,
            cancel_url => format!("/b/{}{}", board.slug, lq.to_query()),
        },
    )
}

fn form_values(ctx: &Ctx) -> FormValues {
    let get = |k: &str| ctx.post(k).cloned().unwrap_or_default();
    FormValues {
        title: get("title"),
        content: get("content"),
        tags: get("tags"),
        meta_description: get("meta_description"),
        published_at: get("published_at"),
        is_notice: ctx.post("is_notice").is_some(),
        is_secret: ctx.post("is_secret").is_some(),
    }
}

/// 폼 입력 → 저장할 값. 실패하면 사용자에게 보일 메시지.
/// 공지 체크박스는 운영자 입력만 반영한다(`is_admin`). 그 외에는 `None` 으로 기존 값을 유지한다.
fn build_input(ctx: &Ctx, is_admin: bool) -> Result<PostInput, Box<(String, FormValues)>> {
    let get = |k: &str| ctx.post(k).map(String::as_str).unwrap_or("");
    let values = || FormValues {
        title: get("title").to_string(),
        content: get("content").to_string(),
        tags: get("tags").to_string(),
        meta_description: get("meta_description").to_string(),
        published_at: get("published_at").to_string(),
        is_notice: ctx.post("is_notice").is_some(),
        is_secret: ctx.post("is_secret").is_some(),
    };
    let tags = post_write::parse_tags(get("tags")).map_err(|e| Box::new((e, values())))?;
    let meta = post_write::parse_meta_description(get("meta_description"))
        .map_err(|e| Box::new((e, values())))?;
    let publish_at = scheduled_publish::parse_publish_at(get("published_at"), chrono::Utc::now())
        .map_err(|e| Box::new((e, values())))?;
    let mut input = PostInput::build(get("title"), get("content"), tags)
        .map_err(|e| Box::new((e, values())))?;
    // 업로드 테마의 write.html 에 검색 설명 항목이 없으면 키 자체가 오지 않는다. 그때는 기존 값을 유지한다.
    input.meta_description = ctx.post("meta_description").is_some().then_some(meta);
    // 예약 발행은 작성자 본인이면 누구나 쓴다. 업로드 테마의 write.html 에 항목이 없으면(`published_field` 없음) 기존 값을 유지한다.
    input.published_at = ctx.post("published_field").is_some().then_some(publish_at);
    // 비밀글은 운영자 전용이 아니다. 호출 전에 `can_write`/`can_edit` 를 통과한 사용자면 설정한다.
    // 업로드 테마의 write.html 에는 비밀글 항목이 없을 수 있다. 그때 `false` 로 읽으면 비밀글이 공개되므로,
    // 항목이 있는 폼(`secret_field`)이거나 체크된 값이 온 경우에만 반영하고 아니면 기존 값을 유지한다.
    let checked = ctx.post("is_secret").is_some();
    input.is_secret = (checked || ctx.post("secret_field").is_some()).then_some(checked);
    if is_admin {
        input.is_notice = Some(ctx.post("is_notice").is_some());
    }
    // 시리즈 소속(이슈 #138). 항목이 있는 폼(`series_field`)일 때만 반영하고, 아니면 기존 소속을 유지한다.
    // 체크박스마다 이름이 `series_<id>` 다(폼 값은 키당 하나). 관리 권한은 저장 트랜잭션이 다시 판정한다.
    input.series_ids = ctx
        .post("series_field")
        .is_some()
        .then(|| series::parse_series_ids(ctx.post_data.keys()));
    Ok(input)
}

/// 공지 지정 요청이 게시판당 한도를 넘으면 사용자에게 보일 메시지
async fn notice_limit_error(
    ctx: &Ctx,
    board: &Board,
    exclude_post_id: Option<i64>,
    input: &PostInput,
) -> Result<Option<String>, AppError> {
    if input.is_notice == Some(true)
        && post_write::notice_limit_reached(&ctx.db, board.id, exclude_post_id).await?
    {
        return Ok(Some(format!(
            "공지글은 게시판당 최대 {}개까지 지정할 수 있습니다.",
            post_write::MAX_NOTICES
        )));
    }
    Ok(None)
}

/// 폼의 첨부파일 목록(빈 입력은 프레임워크가 걸러 준다)
fn uploaded(ctx: &Ctx) -> Vec<&crate::framework::upload::UploadedFile> {
    ctx.files("attachments")
        .map(|v| v.iter().collect())
        .unwrap_or_default()
}

/// 검증을 통과한 첨부를 저장한다. 일부 실패는 로그만 남기고 글 저장은 유지한다.
async fn save_attachments(ctx: &Ctx, post_id: i64, user_id: i64) {
    for f in uploaded(ctx) {
        if let Err(e) = upload::save_attachment(&ctx.db, post_id, user_id, f).await {
            tracing::warn!(error = %e, post_id, "첨부파일 저장 실패");
        }
    }
}

/// 공개 글이면 IndexNow 제출 작업을 큐에 넣는다(이슈 #132). 키 미설정·비공개 글은 건너뛰며,
/// 큐 저장 실패는 `dispatch` 가 로그만 남겨 글 저장을 막지 않는다.
pub(super) async fn submit_index_now(ctx: &Ctx, board: &Board, post_id: i64) {
    if board.perm_read != "all" || index_now::key().is_none() {
        return;
    }
    match Post::find(&ctx.db, post_id).await {
        Ok(Some(post)) if index_now::is_public(board, &post) => {
            ctx.dispatch(IndexNowJob { post_id }).await
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, post_id, "IndexNow 대상 글 조회 실패"),
    }
}

/// 공개 글이면 웹훅 알림을 큐에 넣는다(이슈 #142). 비공개 게시판·비밀글·예약 글은 보내지 않는다.
/// 페이로드에는 id·제목·URL 만 담는다(본문 제외).
async fn notify_webhook(ctx: &Ctx, board: &Board, post_id: i64, event: &'static str) {
    if board.perm_read != "all" {
        return;
    }
    match Post::find(&ctx.db, post_id).await {
        Ok(Some(post)) if index_now::is_public(board, &post) => {
            let url = format!(
                "{}/b/{}/{}",
                crate::app::services::seo::site_base_url(),
                board.slug,
                post.id
            );
            hooks::emit(
                ctx,
                event,
                &post.title,
                serde_json::json!({ "id": post.id, "title": post.title, "url": url, "board": board.slug }),
            )
            .await;
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e, post_id, "웹훅 대상 글 조회 실패"),
    }
}

/// 글 삭제 알림(이슈 #149). 삭제 전 공개 글만 보내고, id·제목·게시판만 담는다(본문 제외).
async fn emit_post_deleted(ctx: &Ctx, board: &Board, post: &Post) {
    hooks::emit(
        ctx,
        webhook::POST_DELETED,
        &post.title,
        serde_json::json!({ "id": post.id, "title": post.title, "board": board.slug }),
    )
    .await;
}

const CAPTCHA_ERROR: &str = "자동가입 방지 답이 올바르지 않습니다.";

pub async fn write_form(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    if !policy::can_write(&board, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/b/{}/write{}", board.slug, lq.to_query()),
        ));
    }
    let action = format!("/b/{}/write{}", board.slug, lq.to_query());
    let empty = FormValues {
        title: String::new(),
        content: String::new(),
        tags: String::new(),
        meta_description: String::new(),
        published_at: String::new(),
        is_notice: false,
        is_secret: false,
    };
    render_form(&ctx, &board, &lq, &action, None, empty, None).await
}

pub async fn store(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/write{}", board.slug, lq.to_query());
    if !policy::can_write(&board, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    let (Viewer::Member(uid) | Viewer::Admin(uid)) = viewer else {
        return Err(policy::denied(viewer, &action));
    };
    // 허니팟: 봇에게 알려 주지 않도록 성공한 것처럼 돌려보낸다
    if spam::honeypot_tripped(&ctx) {
        ctx.session
            .set_flashdata("success", "글을 등록했습니다.")
            .await?;
        return ctx.redirect(&format!("/b/{}{}", board.slug, lq.with_page(1).to_query()));
    }
    if spam::needs_captcha(&ctx, viewer).await? && !spam::verify_captcha(&ctx).await? {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            None,
            form_values(&ctx),
            Some(CAPTCHA_ERROR.into()),
        )
        .await;
    }
    let input = match build_input(&ctx, matches!(viewer, Viewer::Admin(_))) {
        Ok(i) => i,
        Err(boxed) => {
            let (msg, v) = *boxed;
            return render_form(&ctx, &board, &lq, &action, None, v, Some(msg)).await;
        }
    };
    if let Some(msg) = notice_limit_error(&ctx, &board, None, &input).await? {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            None,
            form_values(&ctx),
            Some(msg),
        )
        .await;
    }
    if let Err(msg) = upload::validate_attachments(&uploaded(&ctx), 0) {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            None,
            form_values(&ctx),
            Some(msg),
        )
        .await;
    }
    let post_id = post_write::create_post(&ctx.db, board.id, uid, &input).await?;
    save_attachments(&ctx, post_id, uid).await;
    seo::forget_caches(&ctx).await;
    board_search::forget_board_caches(&ctx, board.id).await;
    submit_index_now(&ctx, &board, post_id).await;
    notify_webhook(&ctx, &board, post_id, webhook::POST_CREATED).await;
    ctx.session
        .set_flashdata("success", "글을 등록했습니다.")
        .await?;
    // 작성 직후: 1페이지(검색어 유지)
    ctx.redirect(&format!("/b/{}{}", board.slug, lq.with_page(1).to_query()))
}

pub async fn edit_form(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/{}/edit{}", board.slug, post.id, lq.to_query());
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    let tags: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id \
         WHERE pt.post_id = ? ORDER BY t.name",
    )
    .bind(post.id)
    .fetch_all(&ctx.db)
    .await?;
    let v = FormValues {
        title: post.title.clone(),
        content: post.content.clone(),
        tags: tags.join(", "),
        meta_description: post.meta_description.clone().unwrap_or_default(),
        published_at: scheduled_publish::format_for_input(post.published_at),
        is_notice: post.is_notice,
        is_secret: post.is_secret,
    };
    render_form(&ctx, &board, &lq, &action, Some(post.id), v, None).await
}

pub async fn update(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    let action = format!("/b/{}/{}/edit{}", board.slug, post.id, lq.to_query());
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(viewer, &action));
    }
    if spam::honeypot_tripped(&ctx) {
        ctx.session
            .set_flashdata("success", "글을 수정했습니다.")
            .await?;
        return ctx.redirect(&format!("/b/{}/{}{}", board.slug, post.id, lq.to_query()));
    }
    if spam::needs_captcha(&ctx, viewer).await? && !spam::verify_captcha(&ctx).await? {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            Some(post.id),
            form_values(&ctx),
            Some(CAPTCHA_ERROR.into()),
        )
        .await;
    }
    let input = match build_input(&ctx, matches!(viewer, Viewer::Admin(_))) {
        Ok(i) => i,
        Err(boxed) => {
            let (msg, v) = *boxed;
            return render_form(&ctx, &board, &lq, &action, Some(post.id), v, Some(msg)).await;
        }
    };
    if let Some(msg) = notice_limit_error(&ctx, &board, Some(post.id), &input).await? {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            Some(post.id),
            form_values(&ctx),
            Some(msg),
        )
        .await;
    }
    let existing = upload::attachment_count(&ctx.db, post.id).await?;
    if let Err(msg) = upload::validate_attachments(&uploaded(&ctx), existing) {
        return render_form(
            &ctx,
            &board,
            &lq,
            &action,
            Some(post.id),
            form_values(&ctx),
            Some(msg),
        )
        .await;
    }
    // 이미지 연결은 글 작성자 기준(운영자가 고쳐도 작성자 파일만 연결)
    let editor_id = match viewer {
        Viewer::Member(id) | Viewer::Admin(id) => id,
        Viewer::Guest => post.user_id,
    };
    post_write::update_post(&ctx.db, post.id, post.user_id, editor_id, &input).await?;
    save_attachments(&ctx, post.id, post.user_id).await;
    seo::forget_caches(&ctx).await;
    board_search::forget_board_caches(&ctx, board.id).await;
    submit_index_now(&ctx, &board, post.id).await;
    notify_webhook(&ctx, &board, post.id, webhook::POST_UPDATED).await;
    ctx.session
        .set_flashdata("success", "글을 수정했습니다.")
        .await?;
    // 수정 후: 수정한 글 상세로(목록 복귀용 검색어·페이지 유지)
    ctx.redirect(&format!("/b/{}/{}{}", board.slug, post.id, lq.to_query()))
}

pub async fn delete(ctx: Ctx) -> AppResult {
    let board = load_board(&ctx).await?;
    let post = load_post(&ctx, &board).await?;
    let viewer = policy::viewer(&ctx).await;
    let lq = ListQuery::from_ctx(&ctx);
    if !policy::can_edit(&post, viewer) {
        return Err(policy::denied(
            viewer,
            &format!("/b/{}/{}{}", board.slug, post.id, lq.to_query()),
        ));
    }
    let was_public = index_now::is_public(&board, &post);
    post_write::trash_post(&ctx.db, post.id).await?;
    if was_public {
        emit_post_deleted(&ctx, &board, &post).await;
    }
    seo::forget_caches(&ctx).await;
    board_search::forget_board_caches(&ctx, board.id).await;
    ctx.session
        .set_flashdata("success", "휴지통으로 이동했습니다.")
        .await?;
    ctx.redirect(&format!("/b/{}{}", board.slug, lq.to_query()))
}
