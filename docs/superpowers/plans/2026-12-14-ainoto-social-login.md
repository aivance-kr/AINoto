# AINoto 소셜 로그인 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Google·Naver·Kakao OAuth 로그인으로 가입 장벽을 낮추고, 신규 가입·기존 계정 연동·연동 관리를 제공한다.

**Architecture:** 프로토콜(인가 URL·PKCE·`state`·토큰 교환)은 `oauth2` crate, 프로필 조회는 `reqwest`. 순수 로직(설정·프로필 매핑·가입/연동 판정)을 서비스로 분리해 HTTP 없이 테스트하고, 컨트롤러는 얇게 둔다. `state` 등 흐름 정보는 세션에 1회용으로 저장한다.

**Tech Stack:** Rust, `oauth2`(reqwest 0.12 호환 버전), `reqwest`, SQLx(MySQL·PostgreSQL), MiniJinja. 작업 위치 `apps/ainoto`.

**Spec:** `docs/superpowers/specs/2026-12-14-ainoto-social-login-design.md` (이하 "spec §N")

## Global Constraints

- `crates/aileno/` 수정 금지. 자체 OAuth 구현 금지. 토큰은 저장하지 않고 즉시 버린다.
- 마이그레이션은 `cargo spark make:migration`으로 만들고 `migrations/`와 `migrations-postgres/` **양쪽**에 둔다. 손 SQL은 `?` + `dialect::sql()`/`dialect::query*` 사용.
- 환경변수 `SOCIAL_<GOOGLE|NAVER|KAKAO>_CLIENT_ID` / `_CLIENT_SECRET`, 둘 다 비어 있지 않을 때만 활성. 부팅 거부 없음.
- 콜백 경로 `/auth/:provider/callback`, 시작 `/auth/:provider`. 미설정·미지원 제공자는 404.
- 공통 실패 문구: `소셜 로그인에 실패했습니다. 다시 시도해 주세요.`
- `code`·`state`·토큰은 로그·플래시·오류 메시지에 남기지 않는다(`Debug` 마스킹 포함).
- 기존 이메일 가입·로그인·비밀번호 찾기 동작, `/admin/login`, `email_tokens.kind` 불변.
- 커밋 메시지: 이모지 + prefix + 한글(예: `✨ feat: ...`), 끝에 `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`.
- 모든 태스크 종료 시 `cargo fmt`, `cargo clippy -D warnings`, 해당 테스트 통과.

## Review Focus

1. 이메일 대소문자·공백이 다른 같은 이메일 → 같은 사용자로 판정(`normalize_email`).
2. 콜백이 같은 `state`로 두 번 호출 → 두 번째는 거부(1회용).
3. 제공자가 `email_verified=false` 또는 필드 누락 → 가입 거부, 세션 미발급.
4. 소셜 로그인 동시 요청으로 같은 신규 이메일 → 사용자 1명만 생성(UNIQUE 경쟁 재판정).
5. 프로필 닉네임이 빈 값·1자·21자 이상·제어문자 포함 → 2~20자 유효 닉네임으로 정리.

---

### Task 1: 스키마 · 모델 · 의존성 · 탈퇴 연동 삭제

**Files:**
- Create: `migrations/<ts>_create_social_accounts.{up,down}.sql`, `migrations-postgres/<ts>_create_social_accounts.{up,down}.sql`, `src/app/models/social_account.rs`
- Modify: `Cargo.toml`, `src/app/models/mod.rs`, `src/app/services/account.rs:57` (`withdraw_user_tx`)
- Test: `src/app/social_tests.rs` (새 파일, `src/app/mod.rs`에 `#[cfg(test)] mod social_tests;` 추가)

**Interfaces:**
- Produces: `models::social_account::SocialAccount { id: i64, user_id: i64, provider: String, provider_user_id: String, provider_email: Option<String>, created_at, updated_at }` (`Model`, `TABLE = "social_accounts"`).

- [ ] **Step 1: 실패 테스트** `withdraw_removes_social_accounts` — `with_app`으로 `add_user(pool,"a@x.com","active")` 후 `social_accounts`에 `('google','g-1')` 행 INSERT, `account::withdraw_user` 호출 → `SELECT COUNT(*) FROM social_accounts WHERE user_id=?`이 0. (`login_tests::{with_app, add_user}` 재사용; 필요하면 `pub(super)` 확인)
- [ ] **Step 2:** `cargo test withdraw_removes_social_accounts` → 테이블 없음으로 FAIL.
- [ ] **Step 3:** `cargo spark make:migration create_social_accounts`로 만든 뒤 spec §6 스키마대로 작성(MySQL `ENUM`, PG `VARCHAR`+`CHECK`; UNIQUE `(provider, provider_user_id)`·`(user_id, provider)`, FK `ON DELETE CASCADE`). PG 쪽 파일은 `migrations-postgres/`에 같은 타임스탬프로 직접 추가(기존 `create_banners` 쌍을 관례 참고). `cargo spark make:model SocialAccount --table social_accounts`.
- [ ] **Step 4:** `Cargo.toml`에 `oauth2`(reqwest 0.12·rustls 사용, default-features 끄고 `reqwest`·`rustls-tls` 계열 feature만) 추가 후 `cargo check`. `withdraw_user_tx`의 `DELETE FROM email_tokens` 뒤에 `DELETE FROM social_accounts WHERE user_id = ?` 추가.
- [ ] **Step 5:** 테스트 PASS 확인 + `cargo test --no-default-features --features postgres withdraw_removes_social_accounts`(PG 테스트 DB가 있을 때, `.githooks/test-db.env` 참고).
- [ ] **Step 6:** 커밋 `✨ feat: [ainoto] social_accounts 스키마·모델·탈퇴 시 연동 삭제 (#145)`.

---

### Task 2: 제공자 설정 서비스

**Files:**
- Create: `src/app/services/social_config.rs`
- Modify: `src/app/services/mod.rs`, `.env.example`
- Test: 같은 파일 하단 `#[cfg(test)]` 단위 테스트

**Interfaces:**
- Produces:
  - `enum Provider { Google, Naver, Kakao }` with `fn parse(s: &str) -> Option<Provider>`, `fn slug(self) -> &'static str`, `fn label(self) -> &'static str`(`Google`/`네이버`/`카카오`), `fn all() -> [Provider; 3]`.
  - `struct ProviderConfig { client_id: String, client_secret: String, auth_url, token_url, profile_url: &'static str, scopes: &'static [&'static str] }` — `Debug`는 `client_secret`을 `***`로 마스킹.
  - `fn config(p: Provider) -> Option<ProviderConfig>` (환경변수에서 읽음, id·secret 둘 다 비어 있지 않을 때만 `Some`).
  - `fn enabled_providers() -> Vec<Provider>` (뷰용).
  - `fn redirect_uri(p: Provider) -> String` = `site_base_url()` + `/auth/{slug}/callback`.
- 엔드포인트: Google `accounts.google.com/o/oauth2/v2/auth`·`oauth2.googleapis.com/token`·`openidconnect.googleapis.com/v1/userinfo`(스코프 `openid email profile`); Naver `nid.naver.com/oauth2.0/authorize`·`/token`·`openapi.naver.com/v1/nid/me`(스코프 없음, 이메일은 콘솔 설정); Kakao `kauth.kakao.com/oauth/authorize`·`/token`·`kapi.kakao.com/v2/user/me`(스코프 `account_email profile_nickname`).

- [ ] **Step 1: 실패 테스트** `parse_known_and_unknown`(`"google"`→Some, `"github"`→None), `config_none_when_secret_missing`(id만 설정 → None), `config_some_when_both_set`, `debug_masks_secret`(`format!("{:?}")`에 시크릿 문자열 없음). 환경변수 테스트는 직렬화를 위해 단일 테스트 안에서 `std::env::set_var`/`remove_var` 순차 사용(전역 상태라 `#[serial]` 대신 한 테스트로 묶는다).
- [ ] **Step 2:** FAIL 확인 → **Step 3:** 구현 → **Step 4:** PASS.
- [ ] **Step 5:** `.env.example`에 제공자별 `SOCIAL_*_CLIENT_ID/SECRET=` 빈 값과 콜백 URL 형식·콘솔에서 이메일 필수 동의 설정 안내 주석 추가.
- [ ] **Step 6:** 커밋 `✨ feat: [ainoto] 소셜 제공자 환경변수 설정 (#145)`.

---

### Task 3: 프로필 매핑 (순수 로직)

**Files:**
- Create: `src/app/services/social_profile.rs`; Modify: `services/mod.rs`
- Test: 같은 파일 단위 테스트

**Interfaces:**
- Consumes: `Provider` (Task 2).
- Produces:
  - `struct SocialProfile { provider_user_id: String, email: String /*정규화됨*/, nickname: String /*정리됨*/ }`
  - `enum ProfileError { NoEmail, EmailUnverified, Malformed }`
  - `fn parse_profile(p: Provider, body: &serde_json::Value) -> Result<SocialProfile, ProfileError>`
  - `fn sanitize_nickname(raw: &str) -> String` (spec §5.4)

- [ ] **Step 1: 실패 테스트** 제공자별 실제 응답 형태의 JSON 픽스처로:
  - Google `{"sub":"1","email":"A@X.com ","email_verified":true,"name":"홍길동"}` → email `a@x.com`, id `1`. `email_verified:false` → `EmailUnverified`. email 없음 → `NoEmail`.
  - Naver `{"resultcode":"00","response":{"id":"n1","email":"a@x.com","nickname":"닉"}}` → 통과(검증 취급). `response` 없음 → `Malformed`.
  - Kakao `{"id":123,"kakao_account":{"email":"a@x.com","is_email_valid":true,"is_email_verified":true,"profile":{"nickname":"카"}}}` → id `"123"`. `is_email_verified:false` → `EmailUnverified`.
  - `sanitize_nickname`: `""`/`"a"` → `회원`+숫자 4자리(정규식 `^회원\d{4}$`), 25자 한글 → 20자, 제어문자·앞뒤 공백 제거.
- [ ] **Step 2:** FAIL → **Step 3:** 구현(제공자별 포인터 경로로 `serde_json::Value` 탐색) → **Step 4:** PASS → **Step 5:** 커밋 `✨ feat: [ainoto] 소셜 프로필 매핑·닉네임 정리 (#145)`.

---

### Task 4: 가입 · 연동 판정 서비스 (DB)

**Files:**
- Create: `src/app/services/social_auth.rs`; Modify: `services/mod.rs`
- Test: `src/app/social_tests.rs`

**Interfaces:**
- Consumes: `SocialProfile`, `Provider`, `ev::normalize_email`, `ev::register_user`.
- Produces:
  - `enum LoginOutcome { LoggedIn { user_id: i64 }, Rejected }` — `Rejected`는 운영자 계정·탈퇴 상태 등 공통 실패.
  - `async fn resolve_login(pool: &DbPool, p: Provider, profile: &SocialProfile) -> Result<LoginOutcome, sqlx::Error>` — spec §5.2의 1~3번. 신규 생성 시 `status='active'`, `email_verified_at = UTC_NOW`, `password_hash=''`. `pending` 연동 시 `password_hash=''`·`status='active'`·`email_verified_at` 설정·`email_tokens` 삭제를 한 트랜잭션으로. UNIQUE 위반(경쟁)은 처음부터 1회 재판정.
  - `async fn link_account(pool, user_id: i64, p: Provider, profile: &SocialProfile) -> Result<LinkResult, sqlx::Error>`, `enum LinkResult { Linked, AlreadyLinkedToOther, AlreadyHaveProvider }` (로그인한 회원의 추가 연동; 프로필 이메일은 달라도 됨).
  - `async fn unlink_account(pool, user_id: i64, p: Provider) -> Result<UnlinkResult, sqlx::Error>`, `enum UnlinkResult { Unlinked, NotLinked, LastLoginMethod }` (spec §5.9: 연동 1개뿐이고 `password_hash=''`이면 거부).
  - `async fn linked_providers(pool, user_id: i64) -> Result<Vec<String>, sqlx::Error>`.

- [ ] **Step 1: 실패 테스트**(각각 `with_app` + 직접 서비스 호출): `new_user_is_active_and_verified`, `existing_link_logs_in_even_if_email_changed`, `same_email_active_member_gets_linked`(대소문자 다른 이메일), `pending_account_is_activated_and_password_cleared`(`password_hash=''`, 해당 사용자의 `email_tokens` 0건), `admin_account_rejected_and_not_linked`, `withdrawn_user_email_does_not_collide`, `concurrent_new_signup_creates_one_user`(`tokio::join!`로 동시 2회 → `users` 1행, 둘 다 `LoggedIn`), `link_conflict_when_other_user_has_it`, `unlink_last_method_blocked`, `unlink_allowed_when_password_set`.
- [ ] **Step 2:** FAIL → **Step 3:** 구현(모델 `Model` 메서드·`dialect::query*` 사용, `UTC_NOW` 상수) → **Step 4:** PASS(MySQL, 가능하면 PG feature도).
- [ ] **Step 5:** 커밋 `✨ feat: [ainoto] 소셜 가입·연동 판정 서비스 (#145)`.

---

### Task 5: OAuth 흐름 서비스 (`state`·PKCE·토큰 교환·프로필 조회)

**Files:**
- Create: `src/app/services/social_flow.rs`; Modify: `services/mod.rs`
- Test: 같은 파일 단위 테스트(세션 없는 순수 부분) + Task 6 컨트롤러 테스트

**Interfaces:**
- Consumes: `ProviderConfig`, `redirect_uri`, `parse_profile`.
- Produces:
  - `struct Flow { provider: String, state: String, pkce_verifier: String, next: String, mode: FlowMode /*Login|Link*/, expires_at: i64 }` (`Serialize/Deserialize`, `Debug`는 `state`·`pkce_verifier` 마스킹), `const FLOW_TTL_SECS: i64 = 600`, 세션 키 `"oauth_flow"`.
  - `fn start(p: Provider, cfg: &ProviderConfig, next: String, mode: FlowMode, now: i64) -> (String /*인가 URL*/, Flow)` — `oauth2` 사용, PKCE S256, 스코프는 `cfg.scopes`.
  - `fn validate_flow(flow: &Flow, provider: Provider, returned_state: &str, now: i64) -> bool` — 제공자 일치·만료·`state` 상수 시간 비교.
  - `async fn fetch_profile(p: Provider, cfg: &ProviderConfig, code: &str, flow: &Flow) -> Result<SocialProfile, FetchError>` — 토큰 교환(`oauth2`) → 프로필 GET(`reqwest`, 타임아웃 10초, Bearer) → `parse_profile`. 오류 메시지·로그에 `code`·토큰을 넣지 않는다. `#[cfg(test)]`에서 `static FAKE_PROFILE: Mutex<Option<Result<SocialProfile, FetchError>>>`가 설정돼 있으면 네트워크 없이 그 값을 반환(`set_fake_profile(...)` 헬퍼 제공).
  - `enum FetchError { Network, Profile(ProfileError) }`

- [ ] **Step 1: 실패 테스트** `start_builds_url_with_state_and_pkce`(URL에 `state=`·`code_challenge=`·`code_challenge_method=S256`·`redirect_uri=` 포함, `client_secret` 미포함), `validate_flow_rejects_wrong_state`, `validate_flow_rejects_expired`, `validate_flow_rejects_other_provider`, `flow_debug_hides_state`.
- [ ] **Step 2:** FAIL → **Step 3:** 구현 → **Step 4:** PASS → **Step 5:** 커밋 `✨ feat: [ainoto] OAuth 흐름(state·PKCE·토큰 교환) 서비스 (#145)`.

---

### Task 6: 컨트롤러 · 라우트

**Files:**
- Create: `src/app/controllers/social_auth.rs`; Modify: `controllers/mod.rs`, `src/main.rs`(`routes()`의 `/login` 라우트 근처), `controllers/auth.rs`(`within_limit`·`login_view` 재사용 가능하도록 `pub(super)` 확인)
- Test: `src/app/social_tests.rs`

**Interfaces:**
- Produces: `pub async fn start(ctx: Ctx) -> AppResult` (`GET /auth/:provider`), `pub async fn callback(ctx: Ctx) -> AppResult` (`GET /auth/:provider/callback`).
- 동작(spec §5.7·5.10):
  - `start`: 제공자 파싱·`config()` 없으면 404. IP 제한(`social-ip:{ip}`, 30회/15분, 초과 시 로그인 화면 + 제한 문구). 이미 로그인한 상태에서 `mode!=link`이면 `next`로 이동. `next`는 `safe_next`로 검증(기본 `/`). `mode=link`는 로그인 필수(아니면 `/login`으로). 흐름을 세션 `oauth_flow`에 저장 후 인가 URL로 리다이렉트.
  - `callback`: 404 조건 동일. 세션에서 `oauth_flow`를 **꺼내며 삭제**. `error`/`code` 누락, `validate_flow` 실패, `fetch_profile` 실패 → 공통 실패 문구 플래시 후 `/login`. `ProfileError::NoEmail`/`EmailUnverified`는 각각 spec §5.3·5.1 전용 문구. `Login` 모드: `resolve_login` → `LoggedIn`이면 `session.regenerate()` → `user_id` 저장 → `next`로 이동, `Rejected`면 공통 실패. `Link` 모드: `link_account` 결과를 `/me/social`에 플래시.

- [ ] **Step 1: 실패 테스트**(`with_app`, `set_fake_profile` 사용, `Client`의 쿠키·헤더 헬퍼는 `login_tests.rs` 참고): `unconfigured_provider_start_and_callback_are_404`, `start_redirects_to_provider_and_stores_flow`(env 설정 후 302, `Location`에 `state=`), `callback_with_forged_state_is_rejected_without_session`, `callback_state_is_single_use`(같은 요청 두 번째는 실패), `callback_success_creates_session_and_regenerates`(세션 ID 변경, `/my/page` 접근 가능), `callback_unverified_email_shows_specific_message`, `callback_provider_error_param_shows_generic_message`, `callback_next_is_validated`(`//evil.com` → `/`), `callback_for_admin_email_is_rejected`, `no_token_or_code_in_flash_or_logs`(플래시 본문에 `code`·`state` 값 미포함).
- [ ] **Step 2:** FAIL → **Step 3:** 구현·라우트 등록(`cargo spark routes`로 확인) → **Step 4:** PASS → **Step 5:** 커밋 `✨ feat: [ainoto] 소셜 로그인 시작·콜백 라우트 (#145)`.

---

### Task 7: 로그인·가입 화면 버튼

**Files:**
- Modify: `views/auth/login.html`, `views/auth/register.html`, `controllers/auth.rs`(`login_view`·`register_form`이 `social_providers`를 컨텍스트에 전달: `[{slug,label}]`), `public/` 스타일 파일(기존 `.btn` 재사용 우선)
- Test: `src/app/social_tests.rs`

**Interfaces:**
- Consumes: `social_config::enabled_providers()`.

- [ ] **Step 1: 실패 테스트** `buttons_hidden_when_no_provider_configured`(`/login` 본문에 `/auth/` 링크 없음), `only_configured_provider_button_shown`(Google만 설정 → `/auth/google` 있고 `/auth/naver` 없음, `next` 쿼리 보존), `register_page_also_shows_buttons`.
- [ ] **Step 2:** FAIL → **Step 3:** 구현(링크는 `<a href="/auth/{{ p.slug }}?next={{ next | urlencode }}">`) → **Step 4:** PASS → **Step 5:** 커밋 `✨ feat: [ainoto] 로그인·가입 화면 소셜 버튼 (#145)`.

---

### Task 8: `/me/social` 연동 관리

**Files:**
- Create: `views/me/social.html`, 컨트롤러 함수 `me::social`, `me::social_unlink`; Modify: `controllers/me.rs`, `src/main.rs`(`/me` 그룹에 `.get("/social", ..)`, `.post("/social/:provider/unlink", ..)`), `views/me/index.html`(링크 추가)
- Test: `src/app/social_tests.rs`

**Interfaces:**
- Consumes: `linked_providers`, `unlink_account`, `enabled_providers`, `start`(`?mode=link`).

- [ ] **Step 1: 실패 테스트** `social_page_lists_linked_and_connectable`, `unlink_requires_login_and_csrf`, `unlink_last_method_shows_password_hint`(소셜 전용 계정), `unlink_success_flashes`, `link_mode_attaches_provider_to_logged_in_user`(콜백 `Link` 모드 → `social_accounts` 행 생성, 이메일이 달라도 연동).
- [ ] **Step 2:** FAIL → **Step 3:** 구현 → **Step 4:** PASS → **Step 5:** 커밋 `✨ feat: [ainoto] 소셜 연동 관리 화면 (#145)`.

---

### Task 9: 비밀번호 찾기 · 호환 검증 · 문서

**Files:**
- Modify: `docs/ainoto/aicreo-feature-roadmap.md`(§4 3-1 완료 표시, §7 Q2 결정 기록), `docs/PRD.md`·`docs/TRD.md`(비목표 목록·스키마 반영), `.claude/rules/app-api.md`는 코어 변경이 없으므로 수정하지 않음
- Test: `src/app/social_tests.rs`

- [ ] **Step 1: 테스트** `social_only_account_can_reset_password_then_login_with_password`(소셜로 만든 계정 → `/password/forgot`·`/password/reset` 흐름으로 비밀번호 설정 → `/login` 성공), `social_user_is_treated_as_normal_member`(`policy::viewer`가 `Member`), `social_user_can_withdraw`.
- [ ] **Step 2:** 실패하면 `password_reset::find_active` 등을 spec §5.5대로 고친다(빈 해시 계정도 대상). 통과하면 코드 변경 없음.
- [ ] **Step 3:** 문서 갱신, 커밋 `📝 docs: [ainoto] 소셜 로그인 PRD·TRD·로드맵 반영 (#145)`.
- [ ] **Step 4: 최종 검증** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo check --release`, `cargo test`(MySQL), `cargo test --no-default-features --features postgres`(PG 테스트 DB 있을 때). 모두 통과해야 `finish-issue`로 넘어간다.

---

## Self-Review 결과

- spec §5.1~5.10 → 5.1·5.2·5.4: T3·T4, 5.3: T3·T6, 5.5: T9, 5.6: T2, 5.7: T5·T6, 5.8: T6·T8, 5.9: T1·T4·T8, 5.10: T6. §6 스키마: T1. §7 수용 기준: T6·T9.
- 타입 일관성: `Provider`/`ProviderConfig`(T2) → `SocialProfile`(T3) → `LoginOutcome`·`LinkResult`·`UnlinkResult`(T4) → `Flow`·`FlowMode`·`FetchError`(T5)를 T6~T8이 그대로 사용.
- 비율: 구현 본문은 쓰지 않고 시그니처·테스트 이름·규칙 값만 기재.
