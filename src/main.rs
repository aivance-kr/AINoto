//! AINoto — AILeno 위에 만드는 게시판 엔진.
//! 완성되어 공개할 시점에 aivance-kr/AINoto 저장소로 분리한다(그때 `aileno` 는 git 의존성으로 바꾼다).

mod app;
mod resources;

// 생성기(`cargo spark make:*`)가 만드는 코드는 `crate::framework::..` 경로를 쓴다
pub use aileno as framework;

use app::filters::{
    admin_filter::AdminFilter,
    admin_log::AdminLogFilter,
    aivoca_widget::{no_widget, token_page, AivocaWidgetFilter, NoWidgetFilter},
    auth_filter::AuthFilter,
    ip_block::IpBlockFilter,
    site_sync::SiteSyncFilter,
    theme_sync::ThemeSyncFilter,
    visit_stats::VisitStatsFilter,
};
use app::services::chat_hub::{ChatHub, Limits as ChatLimits};
use framework::{
    config::AppConfig,
    core::{App, Ctx, Filter},
    csrf::CsrfFilter,
    observability,
    rate_limit::RateLimitFilter,
    worker::Scheduler,
};
use std::sync::Arc;

/// 핸들러에 채팅 허브를 함께 넘긴다.
fn with_hub<F, Fut>(
    hub: &Arc<ChatHub>,
    handler: F,
) -> impl Fn(Ctx) -> Fut + Clone + Send + Sync + 'static
where
    F: Fn(Ctx, Arc<ChatHub>) -> Fut + Clone + Send + Sync + 'static,
    Fut: 'static,
{
    let hub = Arc::clone(hub);
    move |ctx| handler(ctx, Arc::clone(&hub))
}

/// 라우트·전역 필터 등록. 서버와 `cargo spark routes`가 함께 사용하므로 부수효과를 두지 않는다.
fn routes(app: App, config: &AppConfig) -> App {
    // 채팅 연결 허브(이슈 #40). 웹소켓·입장권·운영자 화면 핸들러가 같은 허브를 나눠 갖는다
    let hub = &ChatHub::new(ChatLimits::default());
    let auth = AuthFilter::with_db(app.db_handle());
    let admin = AdminFilter::with_db(app.db_handle());
    let admin_log = AdminLogFilter::with_db(app.db_handle());
    let ip_block =
        IpBlockFilter::with_db_cache(app.db_handle(), app.cache_handle(), config.trust_proxy);
    let rate_limit = RateLimitFilter::from_config(app.cache_handle(), "global");
    let theme_sync = ThemeSyncFilter::with_db(app.db_handle());
    let site_sync = SiteSyncFilter::with_db(app.db_handle());
    let visit_stats = VisitStatsFilter::with_db(app.db_handle(), config.trust_proxy);
    app.register_job::<app::jobs::send_mail::SendMailJob>()
        .register_job::<app::jobs::index_now::IndexNowJob>()
        .register_job::<app::jobs::newsletter::NewsletterPostJob>()
        .register_job::<app::jobs::webhook::WebhookJob>()
        .register_job::<app::jobs::backup::BackupCreateJob>()
        // 차단 IP·스캐너 경로는 속도 제한보다 먼저 막는다(이슈 #125)
        .global_filter(ip_block)
        .global_filter(rate_limit)
        // 방문 통계 수집(이슈 #140). 속도 제한을 통과한 요청만 센다
        .global_filter(visit_stats)
        .global_filter(CsrfFilter::boxed())
        // 다른 인스턴스가 바꾼 활성 테마를 최대 5초 안에 따라간다(이슈 #116)
        .global_filter(theme_sync)
        // 사이트 설정·메뉴도 다른 인스턴스의 변경을 최대 5초 안에 따라간다(이슈 #153)
        .global_filter(site_sync)
        // 채팅 위젯 스크립트 삽입(이슈 #51). 설정을 맞춘 뒤, 그룹 필터가 끝난 응답에 넣는다
        .global_filter(AivocaWidgetFilter::boxed())
        // 홈
        .get("/", app::controllers::home::index)
        // `no_widget`: 비밀번호·토큰을 다루는 화면에는 채팅 위젯을 넣지 않는다(이슈 #51)
        // `token_page`: 주소에 토큰이 있는 화면. 위젯을 빼고 주소가 다음 화면에 넘어가지 않게 한다
        // 회원가입 + 이메일 인증 (이슈 #70)
        .get(
            "/register",
            no_widget(app::controllers::auth::register_form),
        )
        .post("/register", no_widget(app::controllers::auth::register))
        .get(
            "/verify-email",
            token_page(app::controllers::auth::verify_email),
        )
        .get(
            "/verify-email/resend",
            no_widget(app::controllers::auth::resend_form),
        )
        .post(
            "/verify-email/resend",
            no_widget(app::controllers::auth::resend),
        )
        // 로그인/로그아웃 (이슈 #71)
        .get("/login", no_widget(app::controllers::auth::login_form))
        .post("/login", no_widget(app::controllers::auth::login))
        // 2단계 인증이 켜진 운영자가 사용자 로그인으로 들어올 때의 두 번째 단계
        .get(
            "/login/totp",
            no_widget(app::controllers::admin_totp::user_login_form),
        )
        .post(
            "/login/totp",
            no_widget(app::controllers::admin_totp::user_login_verify),
        )
        .post("/logout", with_hub(hub, app::controllers::auth::logout))
        // 소셜 로그인 시작·콜백 (이슈 #145). 미설정·미지원 제공자는 404
        .get(
            "/auth/:provider",
            no_widget(app::controllers::social_auth::start),
        )
        .get(
            "/auth/:provider/callback",
            token_page(app::controllers::social_auth::callback),
        )
        // 뉴스레터 구독·확인·해지 (이슈 #146)
        .get("/newsletter", app::controllers::newsletter::form)
        .post(
            "/newsletter/subscribe",
            app::controllers::newsletter::subscribe,
        )
        .get(
            "/newsletter/confirm",
            token_page(app::controllers::newsletter::confirm),
        )
        .get(
            "/newsletter/unsubscribe",
            token_page(app::controllers::newsletter::unsubscribe),
        )
        // 비밀번호 찾기 · 재설정 (이슈 #72)
        .get(
            "/password/forgot",
            no_widget(app::controllers::auth::forgot_form),
        )
        .post(
            "/password/forgot",
            no_widget(app::controllers::auth::forgot),
        )
        .get(
            "/password/reset",
            token_page(app::controllers::auth::reset_form),
        )
        .post("/password/reset", token_page(app::controllers::auth::reset))
        // 회원정보 수정 · 탈퇴 (이슈 #73)
        .group("/me", &[auth, NoWidgetFilter::boxed()], |g| {
            use app::controllers::me as m;
            g.get("/", m::index)
                .post("/nickname", m::update_nickname)
                .post("/password", m::change_password)
                .get("/withdraw", m::withdraw_form)
                .post("/withdraw", m::withdraw)
                // 소셜 연동 관리 (이슈 #145)
                .get("/social", m::social)
                .post("/social/:provider/unlink", m::social_unlink)
        })
        // 운영자 로그인·대시보드 (이슈 #79). `/admin/login` 은 AdminFilter 가 통과시킨다
        // 로그 필터는 AdminFilter 뒤라 인증을 통과한 요청만 기록한다(이슈 #123)
        .group("/admin", &[admin, admin_log], |g| {
            use app::controllers::{
                admin as a, admin_auth as aa, admin_backup as abk, admin_banner as abn,
                admin_blocked_ip as abi, admin_board as ab, admin_chat as ach,
                admin_chat_ban as acb, admin_comment as ac, admin_log as al, admin_media as amd,
                admin_member as am, admin_menu as amn, admin_newsletter as ann, admin_page as apg,
                admin_plugin as ap, admin_post as apo, admin_redirect as ar, admin_site as asi,
                admin_stats as ast, admin_theme as at, admin_totp as at2, admin_trash as atr,
                admin_webhook as awh, admin_word as aw,
            };
            g.get("/", a::index)
                // 동적 페이지 (이슈 #153). 정적 경로(/pages/new)가 `:id` 보다 우선한다
                .get("/pages", apg::index)
                .get("/pages/new", apg::create_form)
                .post("/pages", apg::store)
                .post("/pages/image", app::controllers::upload::page_image)
                .get("/pages/:id/edit", apg::edit_form)
                .post("/pages/:id", apg::update)
                .post("/pages/:id/delete", apg::delete)
                // 배너·팝업 (이슈 #154)
                .get("/banners", abn::index)
                .post("/banners", abn::store)
                .get("/banners/new", abn::create_form)
                .get("/banners/:id/edit", abn::edit_form)
                .post("/banners/:id", abn::update)
                .post("/banners/:id/toggle", abn::toggle)
                .post("/banners/:id/delete", abn::delete)
                // 뉴스레터 구독자 (이슈 #146)
                .get("/newsletter", ann::index)
                .get("/newsletter/export.csv", ann::export)
                .post("/newsletter/:id/delete", ann::delete)
                // GNB 메뉴 (이슈 #153)
                .get("/menus", amn::index)
                .post("/menus", amn::store)
                .get("/menus/:id/edit", amn::edit_form)
                .post("/menus/:id", amn::update)
                .post("/menus/:id/delete", amn::delete)
                // 사이트 설정 (이슈 #153)
                .get("/settings", asi::index)
                .post("/settings", asi::update)
                // 방문 통계 (이슈 #140)
                .get("/stats", ast::index)
                .get("/login", aa::login_form)
                .post("/login", aa::login)
                .post("/logout", aa::logout)
                // 2단계 인증 (이슈 #124). `/login/totp` 는 AdminFilter 가 통과시킨다
                .get("/login/totp", at2::login_form)
                .post("/login/totp", at2::login_verify)
                .get("/totp/setup", at2::setup_form)
                .post("/totp/setup", at2::setup_confirm)
                .post("/totp/recovery-codes", at2::regenerate_codes)
                .post("/totp/disable", at2::disable)
                // 댓글 승인 (이슈 #122)
                .get("/comments", ac::index)
                .post("/comments/:id/approve", ac::approve)
                .post("/comments/:id/reject", ac::reject)
                // IP 차단 (이슈 #125)
                .get("/blocked-ips", abi::index)
                .post("/blocked-ips", abi::store)
                .post("/blocked-ips/:id/delete", abi::delete)
                // 댓글 금칙어 관리 (이슈 #122 후속)
                .get("/chat", with_hub(hub, ach::index))
                .post("/chat", ach::store)
                .post("/chat/toggle", with_hub(hub, ach::toggle))
                .post("/chat/retention", ach::retention)
                .get("/chat/online", with_hub(hub, ach::online))
                .get("/chat/bans", acb::index)
                .post("/chat/bans", with_hub(hub, acb::store))
                .post("/chat/bans/:id/delete", acb::delete)
                .get("/chat/:id/edit", ach::edit_form)
                .post("/chat/:id", with_hub(hub, ach::update))
                .get("/words", aw::index)
                .post("/words", aw::store)
                .post("/words/:id/delete", aw::delete)
                // 게시판 관리 (이슈 #80). 정적 경로(/boards/new)가 `:id` 보다 우선한다
                .get("/boards", ab::index)
                .get("/boards/new", ab::create_form)
                .post("/boards", ab::store)
                .get("/boards/:id/edit", ab::edit_form)
                .post("/boards/:id", ab::update)
                .get("/boards/:id/delete", ab::delete_form)
                .post("/boards/:id/delete", ab::delete)
                // 웹훅 관리 (이슈 #142)
                .get("/webhooks", awh::index)
                .post("/webhooks", awh::store)
                .get("/webhooks/:id/edit", awh::edit_form)
                .post("/webhooks/:id", awh::update)
                .post("/webhooks/:id/toggle", awh::toggle)
                .post("/webhooks/:id/delete", awh::delete)
                // 리다이렉트 관리 (이슈 #139)
                .get("/redirects", ar::index)
                .post("/redirects", ar::store)
                .get("/redirects/:id/edit", ar::edit_form)
                .post("/redirects/:id", ar::update)
                .post("/redirects/:id/delete", ar::delete)
                // 전체 게시물 통합 조회·강제 삭제 (이슈 #126)
                .get("/posts", apo::index)
                .post("/posts/:id/delete", apo::delete)
                // 미디어 라이브러리 (이슈 #143)
                .get("/media", amd::index)
                .get("/media/:id/delete", amd::delete_form)
                .post("/media/:id/delete", amd::delete)
                // 회원 관리 (이슈 #81)
                .get("/members", am::index)
                .get("/members/:id", am::show)
                .get("/members/:id/edit", am::edit_form)
                .post("/members/:id", am::update)
                .get("/members/:id/withdraw", am::withdraw_form)
                .post("/members/:id/withdraw", am::withdraw)
                // 플러그인 관리 (이슈 #115). 정적 경로(/plugins/new)가 `:id` 보다 우선한다
                .get("/plugins", ap::index)
                .get("/plugins/new", ap::upload_form)
                .post("/plugins", ap::upload)
                .get("/plugins/:id", ap::show)
                .post("/plugins/:id/enable", ap::enable)
                .post("/plugins/:id/disable", ap::disable)
                .post("/plugins/:id/slot", ap::update_slot)
                // 테마 관리 (이슈 #116). 정적 경로(/themes/new)가 `:id` 보다 우선한다
                .get("/themes", at::index)
                .get("/themes/new", at::upload_form)
                .post("/themes", at::upload)
                .post("/themes/:id/activate", at::activate)
                .post("/themes/:id/delete", at::delete)
                // 백업 (이슈 #150). 복원은 CLI(ainoto-restore) 전용
                .get("/backups", abk::index)
                .post("/backups", abk::create)
                .get("/backups/:id/download", abk::download)
                .post("/backups/:id/delete", abk::delete)
                // 휴지통 (이슈 #121)
                .get("/trash", atr::index)
                .post("/trash/posts/:id/restore", atr::restore_post)
                .post("/trash/posts/:id/delete", atr::delete_post)
                .post("/trash/comments/:id/restore", atr::restore_comment)
                .post("/trash/comments/:id/delete", atr::delete_comment)
                // 활동 로그 (이슈 #123). 읽기 전용
                .get("/logs", al::index)
        })
        // 게시판 목록·상세 (이슈 #75). 정적 경로(/b/:slug/write 등)가 `:id` 보다 우선한다
        // 검색엔진·구독용 (이슈 #130). 공개 글만 낸다
        .get("/sitemap.xml", app::controllers::seo::sitemap)
        .get("/robots.txt", app::controllers::seo::robots)
        .get("/feed", app::controllers::seo::feed)
        .get("/llms.txt", app::controllers::seo::llms)
        .get("/og/:file", app::controllers::seo::og_image)
        // 시리즈(연재) (이슈 #138). 목록·상세는 공개, 생성·수정·삭제 권한은 컨트롤러가 판정한다
        .get("/chat", with_hub(hub, app::controllers::chat::index))
        // AIVoca 위젯용 회원 토큰(이슈 #51)
        .post("/chat/token", app::controllers::aivoca::token)
        .get(
            "/chat/ws/online",
            with_hub(hub, app::controllers::chat::online),
        )
        .ws_with_limits("/chat/ws", app::controllers::chat::WS_LIMITS, {
            let hub = Arc::clone(hub);
            move |ws, state| app::controllers::chat::socket(ws, state, Arc::clone(&hub))
        })
        .post(
            "/chat/:slug/ticket",
            with_hub(hub, app::controllers::chat::ticket),
        )
        .get("/chat/:slug", app::controllers::chat::show)
        .get("/chat/:slug/messages", app::controllers::chat::history)
        .get("/series", app::controllers::series::index)
        .post("/series", app::controllers::series::store)
        .get("/series/:id", app::controllers::series::show)
        .get("/series/:id/edit", app::controllers::series::edit_form)
        .post("/series/:id", app::controllers::series::update)
        .post("/series/:id/delete", app::controllers::series::delete)
        .get("/b/:slug", app::controllers::board::index)
        // 글쓰기·수정·삭제 (이슈 #76). 권한(로그인 포함)은 컨트롤러가 policy 로 판정한다
        .get("/b/:slug/popular", app::controllers::board::popular)
        .get("/b/:slug/tags", app::controllers::board::tags)
        .get("/b/:slug/archive/:ym", app::controllers::board::archive)
        .get("/b/:slug/write", app::controllers::board_write::write_form)
        .post("/b/:slug/write", app::controllers::board_write::store)
        .get(
            "/b/:slug/:id/edit",
            app::controllers::board_write::edit_form,
        )
        .post("/b/:slug/:id/edit", app::controllers::board_write::update)
        // 글 수정 이력·복구 (이슈 #133). 작성자·운영자만, 권한은 컨트롤러가 policy 로 판정한다
        .get("/b/:slug/:id/revisions", app::controllers::revision::index)
        .get(
            "/b/:slug/:id/revisions/:rid",
            app::controllers::revision::show,
        )
        .post(
            "/b/:slug/:id/revisions/:rid/restore",
            app::controllers::revision::restore,
        )
        // 동적 페이지 (이슈 #153). 공개(활성)만
        .get("/page/:slug", app::controllers::page::show)
        // 미리보기 공유 링크 (이슈 #135). 발급·폐기는 작성자·운영자만, `/p/:token` 은 토큰이 곧 권한이다
        .get("/p/:token", token_page(app::controllers::preview::show))
        .post(
            "/b/:slug/:id/preview",
            no_widget(app::controllers::preview::issue),
        )
        .post(
            "/b/:slug/:id/preview/:tid/revoke",
            app::controllers::preview::revoke,
        )
        // 댓글 (이슈 #78). 권한은 컨트롤러가 policy 로 판정한다
        .post("/b/:slug/:id/comments", app::controllers::comment::store)
        .post(
            "/b/:slug/:id/comments/:cid/delete",
            app::controllers::comment::delete,
        )
        // 공감 토글 (이슈 #136). 회원만, 열람 가능한 글에만
        .post("/b/:slug/:id/like", app::controllers::like::toggle)
        .post("/b/:slug/:id/delete", app::controllers::board_write::delete)
        .get("/b/:slug/:id", app::controllers::board::show)
        // 이미지·첨부 업로드/다운로드 (이슈 #77). 권한은 컨트롤러가 판정한다(fetch 용 JSON 응답)
        // AI 제안 (이슈 #151). 키 미설정이면 404
        .post("/ai/suggest", app::controllers::ai_assist::suggest)
        .post("/upload/image", app::controllers::upload::image)
        .get("/files/:id", app::controllers::upload::download)
        .get("/img/:id", app::controllers::upload::image_show)
        // 어떤 라우트에도 맞지 않는 요청도 전역 필터(IP 차단)를 거치게 한다(이슈 #125). 정적 경로가 항상 우선한다
        .get("/*path", app::controllers::not_found::index)
        .post("/*path", app::controllers::not_found::index)
}

#[tokio::main]
async fn main() {
    resources::register();
    aileno::cli::handle_cli(routes, || async {
        let config = AppConfig::init();
        observability::init_logging(config);
        if config.database_url.is_empty() && !std::path::Path::new(".env").exists() {
            tracing::error!(".env 가 없습니다. 이 디렉터리에서 ainoto-install 을 먼저 실행하세요");
            std::process::exit(1);
        }
        // 운영에서 SMTP 미설정이면 부팅 거부 (routes()에는 부수효과를 두지 않으므로 여기서 한다)
        if let Err(e) = app::services::mailer::init(config) {
            tracing::error!(error = %e, "메일러 초기화 실패");
            std::process::exit(1);
        }
        // 조회수 해시 salt: production 에서 기본값이면 부팅 거부
        let is_prod = std::env::var("APP_ENV").is_ok_and(|v| v.eq_ignore_ascii_case("production"));
        if let Err(e) =
            app::services::view_count::check_salt(is_prod, &app::services::view_count::salt())
        {
            tracing::error!(error = %e, "조회수 salt 설정 오류");
            std::process::exit(1);
        }
        // TOTP 시크릿 암호화 키: production 에서 없거나 32바이트가 아니면 부팅 거부
        if let Err(e) = app::services::admin_totp::check_key(is_prod) {
            tracing::error!(error = %e, "TOTP 암호화 키 설정 오류");
            std::process::exit(1);
        }
        // 업로드된 Wasm 플러그인 로드(feature 가 꺼져 있으면 내장 플러그인만). routes() 는 부수효과 금지라 여기서 한다
        #[cfg(feature = "wasm")]
        // 잘못된 .wasm 이 올라와 있어도 사이트는 떠야 하므로 부팅을 막지 않는다(내장 플러그인만 동작)
        if let Err(e) = app::services::plugin::init_widgets() {
            tracing::error!(error = %e, "Wasm 플러그인 초기화 실패: Wasm 플러그인 없이 시작");
        }
        let app = match App::from_config(config).await {
            Ok(app) => app,
            Err(e) => {
                tracing::error!(error = %e, "애플리케이션 초기화 실패 (DB 연결/마이그레이션 확인)");
                std::process::exit(1);
            }
        };
        // 활성 테마 오버레이를 부팅 때 한 번 적용한다(DB·마이그레이션 완료 뒤). 실패해도 내장 테마로 뜬다
        if let Err(e) = app::services::theme::apply_active(&app.db_handle()).await {
            tracing::warn!(error = %e, "부팅 시 활성 테마 적용 실패: 기본 테마로 시작");
        }
        app::filters::theme_sync::mark_synced();
        // 사이트 설정·메뉴(이슈 #153)
        if let Err(e) = app::services::site::refresh(&app.db_handle()).await {
            tracing::warn!(error = %e, "사이트 설정 초기 로드 실패");
        }
        // 배너·팝업(이슈 #154)
        if let Err(e) = app::services::banner::refresh(&app.db_handle()).await {
            tracing::warn!(error = %e, "배너 초기 로드 실패");
        }
        app::filters::site_sync::mark_synced();
        // 뷰 전역 번역 함수 t() (이슈 #147)
        app::services::i18n::register();
        // 크론은 routes() 가 아니라 여기서 등록한다(routes() 는 부수효과 금지)
        let scheduler = Scheduler::new()
            .cron(
                "publish_scheduled_posts",
                "0 * * * * *",
                |state| async move {
                    match app::services::scheduled_publish::publish_due(&state).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(published = n, "예약 발행 글 공개 처리 완료"),
                        Err(e) => tracing::warn!(error = %e, "예약 발행 처리 실패"),
                    }
                },
            )
            .cron("newsletter_enqueue", "30 * * * * *", |state| async move {
                match app::services::newsletter::claim_new_posts(&state.db).await {
                    Ok(ids) => {
                        for post_id in ids {
                            state
                                .queue
                                .dispatch(app::jobs::newsletter::NewsletterPostJob { post_id })
                                .await;
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "뉴스레터 발송 대상 조회 실패"),
                }
            })
            .cron("purge_post_views", "0 30 4 * * *", |state| async move {
                let today = app::services::view_count::seoul_today(chrono::Utc::now());
                match app::services::view_count::purge_old(&state.db, today).await {
                    Ok(n) => tracing::info!(deleted = n, "post_views 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "post_views 정리 실패"),
                }
            })
            .cron("purge_page_visits", "0 0 4 * * *", |state| async move {
                let today = app::services::view_count::seoul_today(chrono::Utc::now());
                match app::services::page_visit::purge_old(&state.db, today).await {
                    Ok(n) => tracing::info!(deleted = n, "page_visits 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "page_visits 정리 실패"),
                }
            })
            .cron("purge_orphan_files", "0 45 4 * * *", |state| async move {
                match app::services::upload::purge_orphan_files(&state.db).await {
                    Ok(n) => tracing::info!(deleted = n, "미연결 파일 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "미연결 파일 정리 실패"),
                }
            })
            .cron("purge_backups", "0 50 4 * * *", |state| async move {
                match app::services::backup::prune(&state.db, app::services::backup::keep()).await {
                    Ok(n) => tracing::info!(deleted = n, "오래된 백업 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "오래된 백업 정리 실패"),
                }
            })
            .cron("purge_trash", "0 0 5 * * *", |state| async move {
                match app::services::trash_admin::purge_trash(&state.db).await {
                    Ok((posts, comments)) => {
                        tracing::info!(posts, comments, "휴지통 자동 비움 완료")
                    }
                    Err(e) => tracing::warn!(error = %e, "휴지통 자동 비움 실패"),
                }
            })
            .cron("purge_admin_logs", "0 15 5 * * *", |state| async move {
                match app::services::admin_log::purge_old(&state.db).await {
                    Ok(n) => tracing::info!(deleted = n, "관리자 활동 로그 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "관리자 활동 로그 정리 실패"),
                }
            })
            .cron("purge_chat_messages", "0 30 5 * * *", |state| async move {
                match app::services::chat_admin::purge_old(&state.db).await {
                    Ok(n) => tracing::info!(deleted = n, "오래된 채팅 메시지 정리 완료"),
                    Err(e) => tracing::warn!(error = %e, "오래된 채팅 메시지 정리 실패"),
                }
            });
        routes(app, config)
            .with_scheduler(scheduler)
            .run(&config.bind_addr())
            .await;
    })
    .await;
}
