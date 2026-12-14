# AINoto 사이트 설정 · 메뉴 · 동적 페이지 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 운영자가 화면에서 사이트명·로고·푸터·SNS·상단 메뉴·소개 페이지를 관리하고, 값이 모든 공개 화면에 반영된다(이슈 #153).

**Architecture:** 코어에 프로세스 전역 뷰 값 등록(`view_globals`)을 더하고, 앱의 `services/site.rs` 가 DB 스냅샷을 만들어 `site`·`app_name` 으로 등록한다. 저장 즉시 갱신하고 `SiteSyncFilter` 가 5초마다 DB 와 다시 맞춘다(`ThemeSyncFilter` 와 같은 방식). 페이지는 `/page/:slug`, 운영자 화면은 `/admin/{settings,menus,pages}`.

**Tech Stack:** Rust, Axum, MiniJinja, SQLx(MySQL·PostgreSQL 이중), `ammonia`, TinyMCE(설치형).

**Spec:** `docs/superpowers/specs/2026-12-11-ainoto-site-settings-design.md`

## Global Constraints

- `crates/aileno` 는 Task 1 의 `view_globals` 외에는 고치지 않는다(코어 수정 승인 범위).
- 마이그레이션은 `apps/ainoto/migrations/` 와 `migrations-postgres/` 에 같은 이름으로 만든다. 생성은 `cargo spark make:migration <name>` 으로 하고 PostgreSQL 쪽은 같은 타임스탬프로 맞춘다. down 파일 필수.
- SQL 은 `crate::framework::dialect::{query, query_as, query_scalar, insert_id}` 로 쓰고 `?` 바인딩만 쓴다. DB 전용 문법은 `dialect`/`cfg` 밖에 쓰지 않는다.
- 모든 POST 폼에 `{{ csrf_field() | safe }}`. 파일 업로드 폼은 `enctype="multipart/form-data"`.
- 로그는 `tracing` 만 쓴다.
- 새 공개·운영 화면은 `a11y_tests.rs` 의 페이지 목록에 넣어 접근성 점검을 통과시킨다.
- 사이트명 1~60자, 푸터 500자 이하, SNS 최대 6쌍(이름 20자 이하, `http`/`https` URL), 로고 png·jpg·webp 1MB 이하, 메뉴 라벨 40자 이하·최대 20개, 슬러그 `[a-z0-9-]` 2~100자.
- 예약 슬러그: `new`, `edit`, `admin`, `api`, `login`, `logout`, `register`, `page`.
- DB 테스트는 `TEST_DATABASE_URL` 을 같은 명령에서 export 해야 돈다(없으면 조용히 건너뜀).
- 커밋 메시지: 이모지 + prefix + 한글, 끝에 `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`.

## Review Focus

1. 전역 뷰 값이 비어 있거나 `site` 가 정의되지 않은 렌더(스키마 테스트의 별도 환경 포함)에서도 레이아웃이 깨지지 않는다 → Task 4.
2. `javascript:`·`//host`·`data:` 형태의 메뉴·SNS URL 은 저장되지 않는다 → Task 3, 5.
3. 본문에 `<script>` 가 든 페이지는 저장 시와 렌더 시 모두 정화된다 → Task 6.
4. 비활성·없는 페이지를 반복 조회한 IP 는 기존 404 집계(자동 차단)에 포함된다 → Task 6.
5. 설정을 저장한 테스트가 전역 값을 남겨 다른 테스트를 오염시키지 않는다 → Task 3 `reset_for_tests`, 모든 설정 저장 테스트는 `with_app_exclusive`.

---

### Task 1: 코어 전역 뷰 값

**Files:**
- Create: `crates/aileno/src/view_globals.rs`
- Modify: `crates/aileno/src/lib.rs`(`pub mod view_globals;`), `crates/aileno/src/core.rs:397-410`(`Ctx::view`), `.claude/rules/app-api.md`, `.claude/rules/views.md`
- Test: `crates/aileno/src/integration_tests.rs`

**Interfaces:**
- Produces: `aileno::view_globals::set(name: &str, value: minijinja::Value)`, `aileno::view_globals::remove(name: &str)`, `aileno::view_globals::all() -> Vec<(String, minijinja::Value)>`

- [ ] **Step 1: 실패하는 테스트** — `integration_tests.rs` 에 `view_globals_are_injected_and_overridable`: 전역 값 `site`(맵)와 `app_name` 을 `set` 한 뒤 템플릿 `{{ app_name }}|{{ site.x }}` 을 `ctx.view` 로 렌더해 `바뀐이름|1` 을 단언. 같은 템플릿에 컨트롤러가 `site` 를 넘기면 컨트롤러 값이 이긴다. `remove` 후에는 `app_name` 이 `AppConfig` 값으로 돌아온다. `csrf_token`·`flash` 를 `set` 해도 프레임워크 값이 이긴다. 테스트 끝에 `remove` 로 정리한다(전역이므로 다른 테스트와 키가 겹치지 않게 `site`·`app_name` 대신 고유 키 `vg_test` 로 `site`/`app_name` 검증 외 케이스를 만든다).
- [ ] **Step 2: 실패 확인** — `cargo test -p aileno view_globals -- --nocapture` → 컴파일 실패 또는 FAIL.
- [ ] **Step 3: 구현** — `view_globals.rs`: `static GLOBALS: RwLock<BTreeMap<String, Value>>`, 위 세 함수(락 중독은 `into_inner` 로 무시, `theme.rs` 와 같은 방식). `Ctx::view` 는 `app_name` 기본값을 넣은 직후, `errors`·`flash`·`csrf_*`·`old` 를 넣기 **전에** `all()` 을 `vars` 에 넣는다(뒤에서 프레임워크 값이 덮는다). 컨트롤러 데이터가 마지막에 덮는 기존 규칙은 그대로.
- [ ] **Step 4: 문서** — `app-api.md`·`views.md` 에 `view_globals::set/remove` 의 의미(프로세스 전역, 다중 인스턴스는 앱이 동기화, 프레임워크 값이 우선)를 한 문단씩 적는다.
- [ ] **Step 5: 통과 확인** — `cargo test -p aileno` → PASS, `cargo clippy -p aileno -- -D warnings`.
- [ ] **Step 6: 커밋** — `✨ feat: 프레임워크 전역 뷰 값 등록(view_globals) (#153)`

---

### Task 2: 마이그레이션과 모델

**Files:**
- Create: `apps/ainoto/migrations{,-postgres}/<ts>_create_site_settings.{up,down}.sql`, `<ts>_create_menus.*`, `<ts>_create_pages.*`(6쌍), `apps/ainoto/src/app/models/{site_setting,menu,page}.rs`
- Modify: `apps/ainoto/src/app/models/mod.rs`, `apps/ainoto/src/app/schema_tests.rs:123-148`(기대 테이블 목록에 `menus`, `pages`, `site_settings` 를 바이트 순서로 삽입)

**Interfaces:**
- Produces: `SiteSetting { setting_key: String, value: String, updated_at: DateTime<Utc> }`(`TABLE="site_settings"`), `Menu { id: i64, label: String, url: String, sort_order: i32, enabled: bool, created_at, updated_at }`(`TABLE="menus"`), `Page { id: i64, slug: String, title: String, content: String, enabled: bool, created_at, updated_at }`(`TABLE="pages"`). 모두 `Serialize + FromRow + Model`.

- [ ] **Step 1: 실패하는 테스트** — `schema_tests.rs` 의 `migrations_apply_and_roll_back` 기대 목록을 먼저 고친다.
- [ ] **Step 2: 실패 확인** — `TEST_DATABASE_URL=<로컬 MySQL _test URL> cargo test -p ainoto migrations_apply_and_roll_back` → FAIL(테이블 누락).
- [ ] **Step 3: 마이그레이션** — 컬럼은 spec 4.2 표 그대로. `site_settings.setting_key VARCHAR(50)` PK, `value TEXT NOT NULL`. `menus` 는 `idx_menus_order (sort_order, id)`. `pages.slug` UNIQUE, `content` 는 MySQL `MEDIUMTEXT`/PostgreSQL `TEXT`, `enabled` 는 MySQL `TINYINT(1)`/PostgreSQL `BOOLEAN` 으로 기존 마이그레이션(예: `create_webhooks`)의 불리언 표기를 따른다. PostgreSQL 은 `updated_at` 자동 갱신이 없으므로 앱이 UPDATE 때 `updated_at` 을 직접 쓴다(기존 `redirects` 선례).
- [ ] **Step 4: 모델** — 위 세 구조체(`Webhook` 모델 형식).
- [ ] **Step 5: 통과 확인** — MySQL 과 PostgreSQL(`--no-default-features --features postgres`, `PG_TEST_DATABASE_URL`) 양쪽에서 같은 테스트 PASS.
- [ ] **Step 6: 커밋** — `✨ feat: [ainoto] 사이트 설정·메뉴·페이지 테이블 (#153)`

---

### Task 3: 사이트 서비스와 동기화

**Files:**
- Create: `apps/ainoto/src/app/services/site.rs`, `apps/ainoto/src/app/filters/site_sync.rs`, `apps/ainoto/src/app/site_tests.rs`
- Modify: `apps/ainoto/src/app/services/mod.rs`, `filters/mod.rs`, `app/mod.rs`(`#[cfg(test)] mod site_tests;`), `apps/ainoto/src/main.rs`(전역 필터 등록·부팅 동기화), `apps/ainoto/src/app/services/seo.rs:18`(`site_name`)

**Interfaces:**
- Produces(`services/site.rs`):
  - `pub const KEYS: [&str; 4] = ["site_name","logo","footer_text","sns"]`
  - `pub struct SnsLink { pub label: String, pub url: String }`, `pub struct MenuLink { pub label: String, pub url: String, pub external: bool }`
  - `pub struct SiteSnapshot { pub site_name: Option<String>, pub logo_url: Option<String>, pub footer_text: Option<String>, pub sns: Vec<SnsLink>, pub menus: Vec<MenuLink> }`
  - `pub async fn load(pool: &DbPool) -> Result<SiteSnapshot, sqlx::Error>`(활성 메뉴만, `sort_order, id` 순)
  - `pub fn publish(s: &SiteSnapshot)` — 스냅샷을 정적 보관하고 `view_globals::set("site", …)` 및 `site_name` 이 있으면 `set("app_name", …)`, 없으면 `remove("app_name")`
  - `pub async fn refresh(pool: &DbPool) -> Result<(), sqlx::Error>` = `load` + `publish`
  - `pub async fn set_setting(pool: &DbPool, key: &str, value: Option<&str>) -> Result<(), sqlx::Error>`(None·빈 문자열이면 행 삭제, 아니면 저장. `dialect` 에 upsert 도우미가 없으므로 한 트랜잭션에서 `DELETE` 후 `INSERT`)
  - `pub fn site_name() -> String`(보관된 스냅샷의 `site_name`, 없으면 `AppConfig::get().app_name`)
  - `pub fn validate_site_name(raw:&str)->Result<String,&'static str>`, `validate_footer(raw)`, `validate_sns(pairs:&[(String,String)])->Result<Vec<SnsLink>,&'static str>`, `pub fn validate_link(raw:&str)->Result<String,&'static str>`(내부 경로는 `redirect::validate_path` 규칙, 외부는 `http(s)://` 만; 그 밖의 스킴·`//host` 거부)
  - `pub fn is_external(url:&str)->bool`
  - `pub fn reset_for_tests()` — 보관 스냅샷과 전역 값(`site`, `app_name`)을 지운다
- Produces(`filters/site_sync.rs`): `SiteSyncFilter::with_db(db: DbPool) -> BoxedFilter`, `pub fn mark_synced()`. `ThemeSyncFilter` 와 같은 구조(TTL 5초, CAS, 2초 타임아웃, `/public/` 제외, 실패 시 경고만).

- [ ] **Step 1: 실패하는 테스트**(`site_tests.rs`, 모두 `with_app_exclusive`, 끝에 `reset_for_tests()`):
  - `defaults_when_no_settings`: 빈 DB 에서 `refresh` 후 `site_name() == AppConfig app_name`, `GET /` 본문에 기본 `app_name`.
  - `save_and_refresh_reflect_immediately`: `set_setting("site_name","회사")` + `refresh` → `site_name()=="회사"`, `GET /` 본문에 `회사`.
  - `blank_value_deletes_row`: `set_setting(.., Some(""))` 후 행 수 0.
  - `validate_link_rejects_dangerous`: `javascript:alert(1)`, `//evil.test`, `data:text/html,x`, `ftp://x`, 공백 포함, 빈 값 → Err. `/about`, `https://a.test/x` → Ok.
  - `validate_sns_limits`: 7쌍 Err, 이름 21자 Err, `javascript:` Err, 이름·URL 둘 다 빈 쌍은 건너뜀.
  - `validate_site_name_bounds`: 61자 Err, 공백만 Err.
  - 순수 함수 테스트(`try_claim`/`should_sync` 류)는 `site_sync.rs` 안 단위 테스트로 `theme_sync.rs` 의 것을 본뜬다.
- [ ] **Step 2: 실패 확인** — `TEST_DATABASE_URL=… cargo test -p ainoto site_tests` → 컴파일 실패.
- [ ] **Step 3: 구현** — 위 인터페이스. 보관 스냅샷은 `static SNAPSHOT: RwLock<Option<SiteSnapshot>>`. `site` 전역 값은 `{ logo_url, footer_text, sns:[{label,url}], menus:[{label,url,external}] }` 맵(없는 값은 `none`/빈 배열). `seo::site_name()` 은 `site::site_name()` 을 돌려준다. `main.rs` 에 `SiteSyncFilter::with_db(app.db_handle())` 를 `theme_sync` 옆에 등록하고, 부팅에서 `site::refresh` 후 `mark_synced()`(`theme::apply_active` 호출 자리 바로 아래).
- [ ] **Step 4: 통과 확인** — 같은 명령 PASS.
- [ ] **Step 5: 커밋** — `✨ feat: [ainoto] 사이트 설정 서비스와 동기화 필터 (#153)`

---

### Task 4: 사이트 설정 화면과 레이아웃 반영

**Files:**
- Create: `apps/ainoto/src/app/controllers/admin_site.rs`, `apps/ainoto/views/admin/site/index.html`
- Modify: `controllers/mod.rs`, `main.rs`(`.get("/settings", …)`, `.post("/settings", …)` 를 `/admin` 그룹에), `views/layouts/admin.html`(사이드바 "사이트 설정" `/admin/settings`), `views/layouts/base.html`, `views/themes/{dark,spring,violet}/layouts/base.html`, `controllers/seo.rs:66,84`(`AppConfig` 직접 참조 → `seo::site_name()`), `public/css/ainoto.css`, `a11y_tests.rs`(운영자 페이지 목록에 `("/admin/settings".into(), "사이트명")`)
- Test: `apps/ainoto/src/app/site_tests.rs` 에 추가

**Interfaces:**
- Consumes: Task 3 의 `site::*`, `seo::forget_caches(ctx: &Ctx)`, `upload::validate_image`(gif 는 이 화면에서 따로 거부).
- Produces: `GET /admin/settings`, `POST /admin/settings`(multipart; 필드 `site_name`, `footer_text`, `sns_label_1..6`, `sns_url_1..6`, 파일 `logo`, 체크박스 `remove_logo`).

- [ ] **Step 1: 실패하는 테스트**:
  - `settings_page_requires_admin`: 비로그인·일반 회원은 접근 불가(기존 `/admin` 가드와 같은 응답).
  - `saving_settings_changes_layout`: 운영자가 사이트명 `회사`, 푸터 `ⓒ 회사`, SNS 1쌍 저장 → `GET /` 에 `회사`, `ⓒ 회사`, SNS 링크가 보이고 SNS 링크는 `rel="noopener noreferrer"`.
  - `invalid_values_are_rejected_without_saving`: 61자 사이트명, `javascript:` SNS URL → 저장 안 되고 flash 오류.
  - `logo_upload_and_remove`: png 업로드 → `GET /` 에 `<img` 로고(`alt` 는 사이트명), 경로가 `/public/uploads/site/` 로 시작하고 파일이 디스크에 있음. gif·1MB 초과·확장자 위조(내용이 png 가 아닌 `.png`)는 거부. `remove_logo` 체크 시 행·디스크 파일 삭제 후 텍스트 브랜드. 새 로고로 교체하면 옛 파일이 지워진다.
  - `saving_clears_seo_caches`: 저장 뒤 `GET /sitemap.xml` 이 캐시 키가 비워진 상태(`seo::SITEMAP_KEY` 가 없음)임을 단언.
  - `layout_renders_without_site_global`: `site` 전역이 없는 상태(`reset_for_tests`)에서 `/` 가 200 이고 기존 모양(브랜드 `app_name`, "홈" 링크) 유지. `schema_tests.rs` 의 별도 환경 렌더도 통과.
  - `builtin_themes_show_site_settings`: 내장 테마를 활성화하고(`crate::resources::register()` 필요) 사이트명·푸터가 보인다(`a11y_tests` 의 `builtin_theme_layouts_are_accessible` 와 같은 설정).
- [ ] **Step 2: 실패 확인** — `TEST_DATABASE_URL=… cargo test -p ainoto site_tests` → FAIL.
- [ ] **Step 3: 컨트롤러** — `index` 는 현재 설정값을 폼에 채운다. `update` 는 전부 검증한 뒤(하나라도 실패하면 아무것도 저장하지 않고 `redirect_back` + flash) `site::set_setting` 으로 저장하고 `site::refresh` 후 `seo::forget_caches` 호출. 로고는 `ctx.file("logo")` → `upload::validate_image` + gif 거부 + 1MB 제한 → `file.store("uploads/site")` 로 저장해 `logo` 설정에 경로를 기록하고 옛 파일을 `upload::remove_disk` 로 지운다(`public/uploads/` 접두사는 `disk_path` 허용 범위다). SNS 는 `validate_sns` 결과를 JSON 문자열로 `sns` 키에 저장.
- [ ] **Step 4: 뷰·레이아웃** — 설정 폼(`admin/site/index.html`). `base.html` 및 테마 3종: 브랜드는 `{% if site is defined and site.logo_url %}<img … alt="{{ app_name }}">{% else %}{{ app_name }}{% endif %}`, `{% block nav %}` 안은 `site.menus` 가 있으면 메뉴 링크(`external` 이면 `target="_blank" rel="noopener noreferrer"`), 없으면 기존 `<a href="/">홈</a>`. 푸터는 `site.footer_text`(줄바꿈은 CSS `white-space: pre-line`)가 있으면 그것, 없으면 `app_name`, 그리고 SNS 링크. 모든 참조는 `site is defined` 로 보호한다. CSS 는 `ainoto.css` 에 최소한만.
- [ ] **Step 5: 통과 확인** — `TEST_DATABASE_URL=… cargo test -p ainoto site_tests a11y_tests seo_tests schema_tests` → PASS.
- [ ] **Step 6: 커밋** — `✨ feat: [ainoto] 사이트 설정 화면과 레이아웃 반영 (#153)`

---

### Task 5: 메뉴

**Files:**
- Create: `apps/ainoto/src/app/services/menu.rs`, `controllers/admin_menu.rs`, `views/admin/menus/{index,edit}.html`, `apps/ainoto/src/app/menu_tests.rs`
- Modify: `services/mod.rs`, `controllers/mod.rs`, `app/mod.rs`, `main.rs`(`/admin` 그룹: `GET /menus`, `POST /menus`, `GET /menus/:id/edit`, `POST /menus/:id`, `POST /menus/:id/delete`), `views/layouts/admin.html`(사이드바 "메뉴"), `a11y_tests.rs`(목록·수정 화면)

**Interfaces:**
- Consumes: `models::menu::Menu`, `site::validate_link`, `site::refresh`.
- Produces(`services/menu.rs`): `pub const MAX_MENUS: i64 = 20`, `pub async fn list(pool)->Result<Vec<Menu>,sqlx::Error>`(`sort_order, id`), `find(pool,id)`, `insert(pool,label,url,sort_order,enabled)->Result<(),MenuError>`, `update(pool,id,…)`, `delete(pool,id)`, `pub fn validate_label(raw:&str)->Result<String,&'static str>`(1~40자). 20개 초과 삽입은 `MenuError::TooMany`.

- [ ] **Step 1: 실패하는 테스트**(`menu_tests.rs`, `with_app_exclusive`, 끝에 `reset_for_tests()`):
  - `menus_follow_sort_order_and_hide_disabled`: 메뉴 3개(순서 3·1·2, 하나는 비활성) 저장 → `GET /` 의 GNB 에 활성 둘이 순서대로, 비활성은 없음. 활성 메뉴가 0개면 "홈" 링크.
  - `external_menu_opens_in_new_tab`: `https://a.test` 메뉴에 `target="_blank"` 와 `rel="noopener noreferrer"`, 내부 메뉴에는 없음.
  - `invalid_url_rejected`: `javascript:alert(1)`, `//evil.test` → 저장 안 됨.
  - `max_twenty_menus`: 21번째는 거부.
  - `edit_and_delete_reflect_immediately`: 수정·삭제 직후 `GET /` 반영.
  - `menu_screens_require_admin`.
- [ ] **Step 2: 실패 확인** — `TEST_DATABASE_URL=… cargo test -p ainoto menu_tests` → FAIL.
- [ ] **Step 3: 구현** — `admin_redirect.rs` 패턴(목록 화면에 추가 폼, 검증 실패는 flash + `redirect_back`). 변경(추가·수정·삭제) 뒤 `site::refresh(&ctx.db)` 호출. 순서 입력은 정수(음수·비숫자는 0).
- [ ] **Step 4: 통과 확인** — 위 명령 + `a11y_tests` PASS.
- [ ] **Step 5: 커밋** — `✨ feat: [ainoto] GNB 메뉴 관리 (#153)`

---

### Task 6: 동적 페이지와 사이트맵

**Files:**
- Create: `services/page.rs`, `controllers/page.rs`, `controllers/admin_page.rs`, `views/page/show.html`, `views/admin/pages/{index,edit}.html`, `apps/ainoto/src/app/page_tests.rs`
- Modify: `services/mod.rs`, `controllers/mod.rs`, `app/mod.rs`, `main.rs`(공개 `GET /page/:slug` 를 `/p/:token` 근처, catch-all 보다 앞에. 운영자 `GET/POST /pages`, `GET /pages/new`, `GET /pages/:id/edit`, `POST /pages/:id`, `POST /pages/:id/delete` — `/pages/new` 가 `:id` 보다 앞), `views/layouts/admin.html`(사이드바 "페이지"), `public/js/post-editor.js`(`data-images="off"` 이면 툴바·플러그인에서 `image` 제외), `services/seo.rs`(`SitemapPage`, `sitemap_pages`, `build_sitemap` 에 페이지 인자, `for_page`), `controllers/seo.rs`(`sitemap` 이 페이지를 넣음), `sitemap_tests.rs`(기존 `build_sitemap` 호출부 수정), `a11y_tests.rs`(공개 `/page/<slug>`, 운영자 목록·수정 화면)

**Interfaces:**
- Consumes: `models::page::Page`, `html_sanitizer::sanitize`, `redirect::response_for_404`, `board::not_found_counted`(`pub(super)` 라 `controllers/page.rs` 에서 쓰려면 `pub(crate)` 로 올리거나 같은 호출 `ip_block::record_not_found` 를 직접 사용), `seo::forget_caches`.
- Produces(`services/page.rs`): `pub const RESERVED_SLUGS: [&str; 8]`, `pub fn validate_slug(raw:&str)->Result<String,&'static str>`, `pub fn validate_title(raw:&str)->Result<String,&'static str>`(1~200자), `pub fn clean_content(raw:&str)->Result<String,&'static str>`(정화 후 태그를 뺀 텍스트가 비면 Err), `pub async fn slug_taken(pool,slug,except_id)->Result<bool,sqlx::Error>`, `list`, `find`, `find_enabled_by_slug(pool,slug)->Result<Option<Page>,sqlx::Error>`, `insert(pool,slug,title,content,enabled)->Result<i64,sqlx::Error>`, `update`, `delete`.
- Produces(`seo.rs`): `pub struct SitemapPage { pub slug: String, pub updated_at: DateTime<Utc> }`, `pub async fn sitemap_pages(pool)->Result<Vec<SitemapPage>,sqlx::Error>`(활성만), `pub fn for_page(page:&Page, summary:&str)->Seo`, `build_sitemap(base, boards, posts, pages)`(페이지는 `/page/<slug>`, `weekly`, `0.5`).

- [ ] **Step 1: 실패하는 테스트**(`page_tests.rs`):
  - `public_page_shows_sanitized_content`: 본문 `<p>안녕</p><script>alert(1)</script>` 를 DB 에 직접 넣어도(저장 우회) `GET /page/about` 본문에 `안녕` 이 있고 `<script>` 가 없다. 운영자 화면 저장 경로에서도 `<script>` 가 저장되지 않는다.
  - `disabled_or_missing_page_is_404`: 비활성·없는 슬러그는 404, 같은 IP 가 3회 반복하면 기존 자동 차단 규칙에 걸린다(`ip_block_tests.rs` 의 방식을 따른다).
  - `slug_rules`: 중복, 예약어(`new`, `admin`, `page`), 대문자·한글·1자·101자 거부. 슬러그 변경은 허용(`/page/old` 404, `/page/new-slug` 200). 변경 후 리다이렉트 화면에 `/page/old → /page/new-slug` 를 등록하면 301.
  - `empty_content_rejected`: 정화 후 빈 본문 거부.
  - `sitemap_includes_enabled_pages_only`: 활성 페이지만 `<loc>…/page/about</loc>`. 저장·삭제 후 사이트맵 캐시가 비워진다.
  - `admin_page_screens_require_admin`, `editor_hides_image_button`(편집 화면 textarea 에 `data-images="off"`).
  - 순수 함수: `validate_slug`, `clean_content` 단위 테스트.
- [ ] **Step 2: 실패 확인** — `TEST_DATABASE_URL=… cargo test -p ainoto page_tests sitemap_tests` → FAIL.
- [ ] **Step 3: 구현** — 공개 컨트롤러는 슬러그로 활성 페이지를 찾고 없으면 `redirect::response_for_404` 를 먼저 시도한 뒤 404(카운트 포함). `show.html` 은 `layouts/base.html` 을 확장하고 `<head>` 에 `layouts/_seo.html` 을 include, 본문은 `{{ content | safe }}` 이되 컨트롤러가 렌더 직전에 `sanitize` 한 값을 넘긴다. 설명은 정화된 본문에서 태그를 뺀 앞 160자(`effective_description` 과 `board.rs` 의 요약 방식을 재사용). 운영자 컨트롤러는 변경 뒤 `seo::forget_caches`. 수정 폼에 "슬러그를 바꾸면 옛 주소는 리다이렉트 화면에서 등록하세요" 안내.
- [ ] **Step 4: 통과 확인** — 위 명령 + `a11y_tests` + `board_tests`(기존 라우트 영향 없음) PASS.
- [ ] **Step 5: 커밋** — `✨ feat: [ainoto] 동적 페이지와 사이트맵 반영 (#153)`

---

### Task 7: 문서와 전체 검증

**Files:**
- Modify: 테마 작성 안내(`docs/superpowers/specs/2026-12-10-ainoto-runtime-theme-design.md` 와 같은 폴더의 사용자용 안내가 있으면 그쪽, 없으면 `apps/ainoto/PRODUCT.md`)에 `site.logo_url`·`site.footer_text`·`site.sns`·`site.menus`·`app_name` 변수와 `site is defined` 보호를 적는다. 로드맵 `docs/ainoto/aicreo-feature-roadmap.md` 의 3-9 상태가 있으면 갱신.

- [ ] **Step 1:** `cargo fmt --check` → 출력 없음.
- [ ] **Step 2:** `cargo clippy --workspace --all-targets -- -D warnings` → 경고 0.
- [ ] **Step 3:** `cargo check --release` → 성공.
- [ ] **Step 4:** MySQL: `TEST_DATABASE_URL=… cargo test --workspace` → 전부 PASS(0.00s 로 건너뛰지 않았는지 확인).
- [ ] **Step 5:** PostgreSQL: `cargo test -p ainoto --no-default-features --features postgres`(`PG_TEST_DATABASE_URL` 설정) → 전부 PASS.
- [ ] **Step 6:** `trail check` → 충돌 없음.
- [ ] **Step 7: 커밋** — `📝 docs: [ainoto] 사이트 설정 변수와 테마 작성 안내 (#153)`
