# AINoto 런타임 테마 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 관리자가 테마 ZIP(HTML 템플릿·CSS·이미지·폰트)을 올려 재시작 없이 전환하고, 내장 샘플 3종(dark/violet/spring)을 제공한다.

**Architecture:** `crates/aileno` 에 "테마 오버레이"(활성 테마의 뷰 디렉터리/임베드 접두사 + 자산 URL 접두사)를 추가해 MiniJinja 로더가 오버레이를 먼저 보고 기본 뷰로 폴백한다. release 템플릿 환경 캐시는 오버레이 세대(generation)별로 재생성한다. `apps/ainoto` 는 `themes` 테이블·서비스·관리자 화면(플러그인 #115 복제)과 활성 테마 동기화 필터를 둔다.

**Tech Stack:** Rust, axum, MiniJinja 2, SQLx(MySQL), rust-embed, `zip` 크레이트(신규, ainoto 전용).

**Spec:** `docs/superpowers/specs/2026-12-10-ainoto-runtime-theme-design.md`

## Global Constraints

- core 수정 범위는 뷰 로더·템플릿 환경 캐시·`theme_asset` 전역 함수뿐(`crates/aileno/src/{core,assets}.rs` + 새 `theme.rs`). 오버레이 미설정 시 기존 동작과 동일해야 한다(`apps/aileno` 회귀 없음).
- 오버레이 제외: 템플릿 이름이 `admin/` 로 시작하거나 `layouts/admin.html`.
- 업로드 테마: 템플릿 `storage/themes/<slug>/views/`, 자산 `public/uploads/themes/<slug>/`(css·png·jpg·jpeg·gif·webp·woff·woff2·ttf). views 는 `.html` 만. JS·SVG 금지.
- 내장 샘플: 템플릿 임베드 `views/themes/<slug>/…`, 자산 `public/themes/<slug>/…`(URL `/public/themes/<slug>/…`). 업로드 자산 URL `/public/uploads/themes/<slug>/…`.
- 필수 파일 `views/layouts/base.html`, `public/css/style.css`. slug 는 `controllers/board.rs` 의 `valid_slug`, `default` 예약.
- ZIP 상한: 압축 5MB, 엔트리 200개, 엔트리당 2MB, 총 해제 10MB. zip-slip(`..`/절대경로/`\`/심볼릭) 거부, 제공된 모든 `.html` 은 MiniJinja 컴파일 통과.
- 활성 테마는 정확히 1개(`default` 행이 시드 시 활성), 활성·내장 테마는 삭제 불가, 테마 파일이 없거나 렌더 실패 시 기본 테마 폴백+`tracing::warn!`.
- `routes()` 부수효과 금지(초기화는 `main`). 문자열 값은 SQLx bind 만. 전역 규칙: `cargo check`·`clippy -D warnings`·`cargo test` 통과, 커밋은 이모지+prefix+한글.

## Review Focus

- 활성 테마 디렉터리가 디스크에서 사라짐 → 사이트는 500 이 아니라 기본 테마로 렌더.
- 테마가 `layouts/base.html` 만 제공 → 나머지 페이지(게시판 목록 등)는 기본 템플릿으로 렌더되고 base 만 테마 적용.
- ZIP 에 `../evil.html`, `/abs`, 심볼릭, 폭탄(압축비) → 업로드 거부, 디스크에 아무것도 남지 않음.
- 같은 slug 재업로드 → 거부(덮어쓰기 없음), 부분 설치 잔여물 없음.
- 활성화 직후 같은 인스턴스는 즉시, 다른 인스턴스는 TTL 이내 반영.

---

## File Structure

- Create `crates/aileno/src/theme.rs` — 오버레이 상태·소스 조회. Modify `core.rs`(env 캐시), `assets.rs`(로더·`theme_asset`), `lib.rs`(mod 선언).
- Create `apps/ainoto/migrations/20261210110000_create_themes.{up,down}.sql`, `src/app/models/theme.rs`, `src/app/services/theme.rs`(검증·설치·활성화·동기화), `src/app/filters/theme_sync.rs`, `src/app/controllers/admin_theme.rs`, `views/admin/themes/{index,upload}.html`, `src/app/theme_tests.rs`.
- Create 샘플: `views/themes/{dark,violet,spring}/layouts/base.html`, `public/themes/{dark,violet,spring}/css/style.css`.
- Modify `apps/ainoto/Cargo.toml`(zip), `src/main.rs`(라우트·부팅), `views/layouts/admin.html`(네비), `src/app/{mod,models/mod,services/mod,filters/mod,controllers/mod}.rs`, `.claude/rules/{app-api,views}.md`.

---

### Task 1: core 테마 오버레이

**Files:**
- Create: `crates/aileno/src/theme.rs`
- Modify: `crates/aileno/src/lib.rs`, `crates/aileno/src/core.rs:243-266`, `crates/aileno/src/assets.rs:10-33`
- Test: `crates/aileno/src/theme.rs` 내 `#[cfg(test)]`

**Interfaces:**
- Produces (`aileno::theme`):
  - `pub struct ThemeOverlay { pub views_dir: Option<PathBuf>, pub embedded_prefix: Option<String>, pub asset_base: String }`
  - `pub fn set_overlay(o: Option<ThemeOverlay>)` — 값이 바뀌면 `generation` 증가
  - `pub fn generation() -> u64`
  - `pub fn asset_base() -> String` — 오버레이 없으면 `""`
  - `pub fn overlay_source(name: &str) -> Option<String>` — 제외 이름·`..` 포함·없는 파일이면 `None`; `views_dir` 우선(디스크), 없으면 `embedded_prefix + name` 을 `crate::resources::view` 로 조회

- [ ] **Step 1: 실패 테스트** — `theme.rs` 에 테스트: (a) `views_dir` 가 임시 디렉터리인 오버레이에 `layouts/base.html` 을 쓰고 `overlay_source("layouts/base.html")` 가 내용을 반환, (b) `overlay_source("layouts/admin.html")`·`"admin/x.html"`·`"../x"` 는 `None`, (c) 없는 파일은 `None`, (d) `set_overlay(None)` 후 `overlay_source` 는 `None`, `generation()` 이 증가, (e) 동일 값 재설정은 generation 불변. 전역 상태이므로 테스트는 하나의 `#[test]` 안에서 순서대로(또는 `Mutex` 직렬화).
- [ ] **Step 2: 실행 → 컴파일 실패 확인** — `cargo test -p aileno theme::`
- [ ] **Step 3: `theme.rs` 구현** — `static STATE: RwLock<(u64, Option<ThemeOverlay>)>`; `ThemeOverlay` 는 `Clone + PartialEq`. 제외 판정 함수 `fn excluded(name:&str)->bool`.
- [ ] **Step 4: 로더 연결** — `assets.rs::configure_jinja_loader` 의 두 로더(디버그 `path_loader`, 릴리즈 클로저) 앞에 `overlay_source` 조회를 끼운 단일 클로저로 합친다(디버그는 오버레이 miss 시 `path_loader` 동작과 동일하게 `view_dir` 파일을 읽음). 같은 함수에서 `env.add_function("theme_asset", ...)`: 인자 `String` → `format!("{base}/{}", path.trim_start_matches('/'))`, `base = theme::asset_base()` 를 환경 구성 시점에 캡처.
- [ ] **Step 5: env 캐시 세대화** — `core.rs` 의 릴리즈 `PROD_JINJA_ENV: OnceLock` 을 `RwLock<Option<(u64, Environment<'static>)>>` 로 교체. `jinja_env()` 는 `theme::generation()` 이 캐시 세대와 같으면 clone, 아니면 재구성 후 저장.
- [ ] **Step 6: 검증** — `cargo test -p aileno` PASS, `cargo clippy -p aileno --all-targets -- -D warnings`, `cargo check --release -p aileno`. 기존 테스트가 모두 통과해야 한다(회귀 없음).
- [ ] **Step 7: 커밋** — `✨ feat: [aileno] 템플릿 테마 오버레이와 theme_asset 함수 (#116)`

### Task 2: themes 스키마·모델·ZIP 검증/설치 서비스

**Files:**
- Create: `apps/ainoto/migrations/20261210110000_create_themes.up.sql` / `.down.sql`, `src/app/models/theme.rs`, `src/app/services/theme.rs`
- Modify: `apps/ainoto/Cargo.toml`(`zip = { version = "2", default-features = false, features = ["deflate"] }`), `models/mod.rs`, `services/mod.rs`
- Test: `apps/ainoto/src/app/services/theme.rs` 내 `#[cfg(test)]`(순수 검증), 설치·DB 는 Task 5 의 `theme_tests.rs`

**Interfaces:**
- Produces:
  - 테이블 `themes(id, slug UNIQUE, name, version, builtin TINYINT, active TINYINT, hash CHAR(64), size INT, created_at, updated_at ON UPDATE)`. 시드 4행: `default`(builtin, active=1), `dark`·`violet`·`spring`(builtin, active=0, 이름·버전 `1.0.0`). 업로드 없는 행의 `hash` 는 빈 문자열 허용.
  - 모델 `Theme` (plugin 모델 패턴, `TABLE = "themes"`).
  - `pub struct ThemeFiles { pub views: Vec<(String, Vec<u8>)>, pub public: Vec<(String, Vec<u8>)> }`
  - `pub fn validate_zip(bytes: &[u8]) -> Result<ThemeFiles, String>` — 상한·zip-slip·필수 파일·확장자·MiniJinja 컴파일 검사(메시지는 한국어)
  - `pub const THEME_DIR: &str = "storage/themes"; pub const THEME_ASSET_DIR: &str = "public/uploads/themes";`
  - `pub enum Install { Created(u64), SlugTaken }`
  - `pub async fn install(pool:&MySqlPool, slug:&str, name:&str, version:&str, hash:&str, size:i32, files:&ThemeFiles) -> Result<Install, InstallError>` — 임시 디렉터리에 쓰고 rename, 실패 시 정리, 행은 비활성으로 INSERT, 중복 slug 는 `SlugTaken`(디스크 잔여물 없음)
  - `pub async fn list(pool) -> Result<Vec<Theme>, sqlx::Error>`, `pub async fn find(pool, id:u64)`
  - `pub async fn activate(pool, id:u64) -> Result<bool, sqlx::Error>` — 트랜잭션으로 전부 `active=0` 후 대상 `active=1`, 후 `apply_active`
  - `pub async fn delete(pool, id:u64) -> Result<DeleteOutcome, sqlx::Error>` — `enum DeleteOutcome { Deleted, Active, Builtin, NotFound }`, 삭제 시 두 디렉터리 제거
  - `pub async fn apply_active(pool) -> Result<(), sqlx::Error>` — 활성 행을 읽어 `aileno::theme::set_overlay` 호출: `default`→`None`; 내장→`embedded_prefix: Some("themes/<slug>/")`, `asset_base: "/public/themes/<slug>"`; 업로드→`views_dir: Some(storage/themes/<slug>/views)`, `asset_base: "/public/uploads/themes/<slug>"`. 업로드 테마 디렉터리가 없으면 경고 로그 후 `None`.

- [ ] **Step 1: 실패 테스트(순수)** — `validate_zip` 테스트(테스트 안에서 `zip::ZipWriter` 로 ZIP 생성): 정상 최소 ZIP OK; `../evil.html`, `/abs.html`, `views\\x.html` 거부; `views/layouts/base.html` 누락 거부; `public/css/style.css` 누락 거부; `views/x.php`·`public/a.js`·`public/a.svg` 거부; 문법 오류 템플릿(`{% if %}`) 거부; 엔트리 201개 거부; 해제 크기 초과(2MB 초과 엔트리) 거부.
- [ ] **Step 2: 실행 → 실패 확인** — `cargo test -p ainoto services::theme`
- [ ] **Step 3: migration·모델·`validate_zip` 구현** — 압축비 폭탄은 엔트리 선언 크기가 아니라 실제 읽은 바이트를 상한으로 센다(`take(limit+1)`). 컴파일 검사는 임시 `minijinja::Environment` 에 `add_template_owned` 후 오류 확인.
- [ ] **Step 4: 통과 확인** — 같은 명령 PASS
- [ ] **Step 5: `install`·`list`·`find`·`activate`·`delete`·`apply_active` 구현** — 플러그인 서비스의 WHERE+bind·`SlugTaken`(unique 위반 판별) 패턴을 따른다. DB 검증은 Task 5 에서 한다.
- [ ] **Step 6: 검증** — `cargo check`, `cargo clippy --all-targets -- -D warnings`, `cargo spark migrate`(로컬 MySQL, 메인 체크아웃 `.env` DB 사용) 후 `cargo spark migrate:rollback` 으로 down 확인 후 다시 migrate. `schema_tests.rs` 에 `themes` 테이블·시드 4행·활성 1행 검증 추가 후 통과.
- [ ] **Step 7: 커밋** — `✨ feat: [ainoto] 테마 테이블·ZIP 검증·설치 서비스 (#116)`

### Task 3: 활성 테마 동기화(부팅 + 다중 인스턴스)

**Files:**
- Create: `apps/ainoto/src/app/filters/theme_sync.rs`
- Modify: `apps/ainoto/src/main.rs`(부팅·전역 필터), `filters/mod.rs`
- Test: `theme_tests.rs`(Task 5 에서 함께)

**Interfaces:**
- Consumes: `services::theme::apply_active`
- Produces: `ThemeSyncFilter`(`cargo spark make:filter ThemeSync` 로 생성, `ThemeSyncFilter::boxed()`) — 요청마다 마지막 동기화 후 5초 경과 시에만 `apply_active` 호출(`static AtomicI64`/`Mutex<Instant>`), 실패 시 경고 로그 후 요청 통과. 부팅 시 `App::from_config` 직후(DB·마이그레이션 완료 뒤) `apply_active` 1회.

- [ ] **Step 1: `cargo spark make:filter ThemeSync`** 로 스캐폴드(수동 생성 금지) 후 `cargo spark routes` 로 확인.
- [ ] **Step 2: 필터 구현**(TTL 5초 상수 `SYNC_TTL_SECS`), `main.rs` 전역 필터 등록과 부팅 호출 추가. `routes()` 에는 부수효과를 넣지 않는다.
- [ ] **Step 3: 검증** — `cargo check`, `cargo spark routes` 에 필터 표시.
- [ ] **Step 4: 커밋** — `✨ feat: [ainoto] 활성 테마 부팅·주기 동기화 필터 (#116)`

### Task 4: 관리자 화면(목록·업로드·활성화·삭제)

**Files:**
- Create: `apps/ainoto/src/app/controllers/admin_theme.rs`, `views/admin/themes/index.html`, `views/admin/themes/upload.html`
- Modify: `controllers/mod.rs`, `main.rs`(`/admin` 그룹), `views/layouts/admin.html:19` 근처 네비 링크
- Test: `theme_tests.rs`(Task 5)

**Interfaces:**
- Consumes: Task 2 서비스, `controllers/board.rs` 의 `valid_slug`
- Produces 라우트(`/admin` 그룹, 정적 경로가 `:id` 앞): `GET /themes`(index), `GET /themes/new`(upload_form), `POST /themes`(upload), `POST /themes/:id/activate`(activate), `POST /themes/:id/delete`(delete). 액션은 모두 `pub async fn x(ctx: Ctx) -> AppResult`.

- [ ] **Step 1: `cargo spark make:controller admin_theme`** 로 스캐폴드 후 플러그인 컨트롤러(`admin_plugin.rs`)의 `reject`/`flash_redirect` 패턴을 따라 구현. `upload`: 검증 필드 slug·name·version, `file` 확장자 `zip`, `validate_zip` → sha256(`services::plugin::hash_hex` 재사용) → `install`. 성공 시 비활성으로 등록하고 목록으로 flash 리다이렉트. `delete` 는 `DeleteOutcome` 별 한국어 오류 메시지(`Active`/`Builtin`).
- [ ] **Step 2: 뷰 작성** — `layouts/admin.html` 확장. 목록: 이름·slug·버전·내장/업로드 뱃지·활성 표시, 활성화·삭제 폼(각 `{{ csrf_field() | safe }}`), 업로드 폼은 `enctype="multipart/form-data"`. 규칙은 `.claude/rules/views.md` 를 먼저 읽고 따른다.
- [ ] **Step 3: 라우트·네비 추가**, `cargo spark routes` 로 `/admin/themes*` 확인.
- [ ] **Step 4: 검증** — `cargo check`, `clippy -D warnings`.
- [ ] **Step 5: 커밋** — `✨ feat: [ainoto] 테마 관리자 화면 (#116)`

### Task 5: 통합 테스트(테마 동작 전반)

**Files:**
- Create: `apps/ainoto/src/app/theme_tests.rs`; Modify: `src/app/mod.rs`(`#[cfg(test)] mod theme_tests;`)
- 패턴: `plugin_tests.rs` 의 `with_app`·`Client`·`login_admin`(복사하지 말고 `login_tests` 의 공용 헬퍼를 import, `login_admin` 은 plugin_tests 와 같은 방식으로 작성)

- [ ] **Step 1: 테스트 작성**(이름·단언):
  - `guest_cannot_reach_theme_admin` — `/admin/themes`, `/admin/themes/new` 는 `/admin/login` 리다이렉트, `POST /admin/themes/1/activate` 는 403 이하 플러그인 테스트와 동일 기준.
  - `upload_installs_inactive_theme_and_activation_changes_layout` — 정상 ZIP(base.html 에 마커 `THEME-MARKER` 포함) 업로드 → 행 `active=0`, 파일이 `storage/themes/<slug>/views/layouts/base.html` 와 `public/uploads/themes/<slug>/css/style.css` 에 존재; 활성화 후 `GET /` 응답 본문에 마커 포함, `default` 활성화 후 마커 없음(재시작·재요청 없이 동일 프로세스).
  - `partial_theme_falls_back_for_other_pages` — base 만 제공 → `GET /b/<slug>` 가 200.
  - `invalid_zip_leaves_nothing_behind` — zip-slip·필수 파일 누락 ZIP 거부, 행 수 불변, 테마 디렉터리 없음.
  - `duplicate_slug_and_reserved_slug_rejected` — 중복·`default` 거부, 첫 테마 파일 불변.
  - `cannot_delete_active_or_builtin` — 활성/내장 삭제 시 행 유지.
  - `missing_theme_dir_falls_back_to_default` — 활성 업로드 테마 디렉터리를 지우고 `apply_active` → 기본 렌더 200, 마커 없음.
  - `admin_pages_ignore_theme_overlay` — 마커 테마 활성 상태에서 `/admin` 본문에 마커 없음.
- [ ] **Step 2: 실행 → 실패 확인 → 부족분 구현** — `cargo test -p ainoto theme_tests`(로컬 MySQL, 컨테이너 사용 금지). 전역 오버레이 상태 때문에 테스트 간 간섭이 있으면 테스트 끝에서 `default` 로 복원하고 필요 시 `serial` 직렬화(뮤텍스)한다.
- [ ] **Step 3: 통과 확인 + 전체** — `cargo test`(전체), `cargo clippy --all-targets -- -D warnings`.
- [ ] **Step 4: 커밋** — `✅ test: [ainoto] 테마 업로드·활성화·폴백 통합 테스트 (#116)`

### Task 6: 샘플 테마 3종(dark/violet/spring)

**Files:**
- Create: `apps/ainoto/views/themes/{dark,violet,spring}/layouts/base.html`, `apps/ainoto/public/themes/{dark,violet,spring}/css/style.css`
- 참고(읽기 전용): `/Users/jongwonbyun/claude-works/AiCreo/` 의 `dark.zip`·`violet.zip`·`spring.zip` 및 README 469-478 비교표, 기존 `apps/ainoto/views/layouts/base.html` 과 `public/css/ainoto.css`

- [ ] **Step 1: 기존 `layouts/base.html` 의 블록·변수 계약을 그대로 복사해 시작** — 샘플 `base.html` 은 같은 `{% block %}` 이름·`app_name`·`user`·flash 출력·`csrf` 를 유지하고, 첫 요소 skip-link·`<main id="main-content" tabindex="-1">` 를 둔다. 스타일은 `<link rel="stylesheet" href="/public/css/ainoto.css">` 다음에 `<link rel="stylesheet" href="{{ theme_asset('css/style.css') }}">` 로 덮어쓴다.
- [ ] **Step 2: CSS** — dark: 짙은 남색 헤더·인디고 `#6366f1`·다크 푸터. violet: 흰 헤더·보라 `#7c3aed`·둥근 버튼·카드 호버. spring: 체리핑크 `#e8698a`·파스텔 배경·와인 푸터 `#3d2c35`. 디자인 방향 정교화가 필요하면 `impeccable` 스킬을 쓴다(선택).
- [ ] **Step 3: 검증** — `cargo build --release` 후 release 바이너리(`APP_ENV` 개발 DB)로 서버 구동, 관리자에서 세 테마를 번갈아 활성화하며 `/`·`/b/<slug>`·글 상세가 각 테마로 렌더되고 CSS 가 200 으로 서빙되는지 curl 로 확인(`/public/themes/<slug>/css/style.css`). 디버그 `cargo spark serve` 에서도 확인. (브라우저 스크린샷은 서브에이전트에 위임, 확인 후 컨텍스트에서 제거.)
- [ ] **Step 4: 샘플 ZIP 규격 자체 테스트** — 샘플 한 개를 ZIP 으로 묶어 업로드 경로(`validate_zip`)를 통과하는지 `theme_tests.rs` 에 `sample_theme_files_pass_zip_validation` 로 추가(디렉터리를 ZIP 으로 묶는 헬퍼 사용).
- [ ] **Step 5: 커밋** — `✨ feat: [ainoto] 샘플 테마 3종 dark/violet/spring (#116)`

### Task 7: 문서·최종 검증

**Files:** Modify `.claude/rules/app-api.md`(테마 오버레이·`theme_asset`·`set_overlay` API), `.claude/rules/views.md`(`theme_asset` 사용법·admin 제외 규칙), `CLAUDE.md` §6 Known Constraints(테마는 로컬 디스크 전제, 오버레이 세대 캐시), `docs/ainoto/aicreo-feature-roadmap.md:38`(테마 ZIP: "대체" → 런타임 업로드 구현)

- [ ] **Step 1: 문서 갱신**(핵심 API 변경은 같은 PR 에서 `.claude/rules/` 갱신 — CLAUDE.md §7 규칙).
- [ ] **Step 2: 전체 로컬 검증** — pre-push 훅과 동일: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo check --release`, `cargo test`, `cargo audit`(설치 시; `zip` 신규 의존성 점검).
- [ ] **Step 3: 커밋** — `📝 docs: 테마 시스템 규칙·로드맵 갱신 (#116)`
- [ ] **Step 4: 마무리** — `finish-issue 116` 로 PR(feature→dev)·머지·정리.

---

## Self-Review

- 스펙 커버리지: 오버레이/캐시/`theme_asset`(T1), ZIP 규격·검증·원자 설치·기본 상태 시드(T2), 부팅·다중 인스턴스 동기화(T3), 관리자 UI·삭제 제한(T4), 폴백·admin 제외·부분 테마(T5), 샘플 3종·접근성 구조(T6), 문서(T7). 비목표(JS·외부 제작자 샌드박스)는 구현하지 않음.
- 타입 일관성: `ThemeOverlay`/`set_overlay`/`asset_base`/`overlay_source`, `ThemeFiles`, `Install`, `DeleteOutcome`, `apply_active` 를 후속 태스크가 같은 이름으로 사용.
- 위험: 전역 오버레이 상태 때문에 병렬 테스트가 간섭할 수 있어 T5 에서 직렬화·복원을 명시. `aileno` 앱 회귀는 T1 Step 6 의 전체 테스트로 확인.
