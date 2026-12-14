# AINoto 사이트 설정 · 메뉴 · 동적 페이지 설계 (이슈 #153)

- 작성: 2026-12-11 · 기준: `dev` `ff331d2`
- 상위 이슈 #144, 로드맵 `docs/ainoto/aicreo-feature-roadmap.md` §4 3-9 · §7 Q1

## 1. 의도

AINoto 를 커뮤니티뿐 아니라 **회사 사이트형 설치**에도 쓸 수 있게 한다(Q1 답: 지원).
운영자가 코드·환경변수를 고치지 않고 사이트명·로고·푸터·SNS·상단 메뉴·소개 페이지를 바꾼다.

### 목표
- 운영자 화면에서 바꾼 값이 모든 공개 화면에 반영된다. 설정이 없으면 지금과 똑같이 보인다.
- 소개 페이지를 만들어 `/page/<슬러그>` 로 공개하고 메뉴에 건다.

### 하지 않는 것
- 홈(`/`)을 소개 페이지로 바꾸는 기능, 하위 메뉴(드롭다운), 드래그 정렬.
- 페이지의 이미지 업로드·첨부, 권한별 공개, 수정 이력.
- 슬러그 변경 시 자동 리다이렉트, 다국어(#147), 배너·팝업(#154, 별도 spec).
- `boards`·`posts` 스키마와 기존 라우트 변경, `APP_NAME` 제거.

## 2. 제약

- `/p/:token` 은 미리보기 공유 링크(#135)가 쓰므로 페이지 경로는 `/page/:slug` 이다.
- 프레임워크 `Ctx::view` 는 `app_name` 등 자체 값만 주입한다. 앱이 전역 값을 넣을 방법이 없다.
- 내장 테마 3종(dark·spring·violet)과 업로드 테마는 `layouts/base.html` 을 통째로 덮어쓴다.
- 마이그레이션은 `migrations/`(MySQL·MariaDB)와 `migrations-postgres/` 둘 다 만든다.

## 3. 검토한 방식 (설정·메뉴를 모든 화면에 전달)

| 방식 | 장점 | 단점 |
|------|------|------|
| **A. 프레임워크에 전역 뷰 값 통로 추가 (선택)** | 화면 누락이 생기지 않음 | `crates/aileno` 수정 |
| B. 컨트롤러마다 `site` 전달 | 코어 무수정 | 화면 수십 곳 수정, 새 화면에서 누락 |
| C. 테마 오버레이로 HTML 조각 생성 | 코어 무수정 | 테마 동기화와 충돌, 직접 이스케이프 필요 |

2026-12-11 에 A 로 정했고 코어 수정을 승인받았다.

## 4. 설계

### 4.1 코어: 전역 뷰 값

새 모듈 `crates/aileno/src/view_globals.rs`:

```rust
/// 모든 뷰에 주입할 값을 등록·교체한다(프로세스 전역).
pub fn set(name: &str, value: minijinja::Value);
/// 등록을 지운다.
pub fn remove(name: &str);
```

- `Ctx::view` 는 `app_name` 기본값을 넣은 **직후** 전역 값을 덮어쓴다. 따라서 `app_name` 은 앱이 바꿀 수 있고, `errors`·`flash`·`csrf_*`·`old` 는 못 바꾼다. 컨트롤러가 넘긴 데이터가 마지막에 이긴다(기존 규칙 유지).
- 기본 테마 폴백 렌더에도 같은 값이 들어간다.
- 등록이 없으면 기존 동작과 같다.
- `.claude/rules/app-api.md`, `views.md` 에 API 를 적는다.

### 4.2 테이블

| 테이블 | 컬럼 |
|--------|------|
| `site_settings` | `setting_key VARCHAR(50)` PK, `value TEXT NOT NULL`, `updated_at` |
| `menus` | `id`, `label VARCHAR(40)`, `url VARCHAR(500)`, `sort_order INT`, `enabled`, `created_at`, `updated_at` |
| `pages` | `id`, `slug VARCHAR(100)` UNIQUE, `title VARCHAR(200)`, `content` (MySQL `MEDIUMTEXT`, PostgreSQL `TEXT`), `enabled`, `created_at`, `updated_at` |

`schema_tests.rs` 의 기대 테이블 목록에 셋을 더한다. 백업·복원(#150)은 테이블을 스키마에서 읽고 `public/uploads` 를 담으므로 추가 작업이 없다.

### 4.3 설정 항목 (`/admin/settings`, 폼 하나)

| 키 | 형식 | 비어 있으면 |
|----|------|-------------|
| `site_name` | 1~60자 | `APP_NAME` |
| `logo` | png·jpg·webp, 1MB 이하 | 사이트명 텍스트 |
| `footer_text` | 500자 이하 평문, 줄바꿈 유지 | 사이트명 |
| `sns` | 이름(20자)+URL(`http`/`https`) 최대 6쌍, JSON 으로 저장 | 표시 안 함 |

- 전부 선택 항목이다. 빈 값으로 저장하면 행을 지운다.
- 로고: 기존 이미지 검증(`services/upload.rs` 의 확장자·MIME·매직바이트)을 통과하고 gif 는 거부한다. `public/uploads/site/` 에 `file.store` 로 저장하고, 교체·삭제(체크박스) 시 옛 파일을 지운다. `<img>` 의 `alt` 는 사이트명이다.

### 4.4 메뉴 (`/admin/menus`)

- 목록 화면에서 추가, 별도 화면에서 수정, 삭제. 1단, 최대 20개.
- 순서는 숫자 입력, 정렬은 `sort_order, id`.
- URL 은 내부 경로(`redirect::validate_path` 규칙) 또는 `http(s)://` 주소만. 그 밖의 스킴과 `//host` 는 거부한다.
- `http(s)` 링크는 `target="_blank" rel="noopener noreferrer"`.
- 활성 메뉴가 하나라도 있으면 GNB 의 "홈" 자리를 메뉴 목록으로 바꾼다(홈 링크도 필요하면 운영자가 등록, 브랜드는 항상 `/`). 없으면 "홈"만 보인다. 로그인·로그아웃은 항상 남는다.

### 4.5 동적 페이지 (`/admin/pages`, `GET /page/:slug`)

- 슬러그: 소문자·숫자·하이픈 2~100자. 중복과 예약어(`new`, `edit`, `admin`, `api`, `login`, `logout`, `register`, `page`)는 거부한다.
- 본문: TinyMCE, 저장 시와 렌더 시 `html_sanitizer::sanitize`. 이미지 버튼은 끈다(`post-editor.js` 에 끄는 속성 추가). 정화 후 빈 본문은 거부한다.
- 없거나 비공개면 404. 404 직전에 게시판과 같이 `redirect::response_for_404` 를 조회하고, 404 는 `not_found_counted` 로 센다.
- 슬러그는 바꿀 수 있다. 옛 주소는 운영자가 리다이렉트 화면에서 등록한다(수정 폼에 안내 문구).
- 공개 템플릿은 `views/page/show.html` 하나. `<head>` 메타는 기존 `_seo.html` 을 쓰고, 설명은 본문 앞부분이다.
- 공개 페이지는 `sitemap.xml` 에 넣는다. RSS·llms.txt 에는 넣지 않는다.
- 저장·삭제 시 SEO 캐시를 비운다.

### 4.6 반영과 동기화

- `services/site.rs` 가 설정과 활성 메뉴를 읽어 스냅샷을 만들고 전역 값을 등록한다.
  - `site` = `{ logo_url, footer_text, sns: [{label,url}], menus: [{label,url,external}] }`
  - `app_name` = `site_name` 이 있으면 그 값, 없으면 등록 해제
- 갱신 시점: 부팅, 운영자 저장 직후(그 프로세스는 즉시), `SiteSyncFilter` 가 5초에 한 번(다른 인스턴스 따라가기. `ThemeSyncFilter` 와 같은 방식, `/public/` 제외). 요청마다 DB 를 읽지 않는다.
- 조회가 실패하면 직전 값을 유지하고 경고 로그만 남긴다.
- `seo::site_name()` 이 DB 사이트명을 돌려주고, `controllers/seo.rs` 의 `AppConfig` 직접 참조 두 곳도 이를 쓴다. 설정 저장 시 SEO 캐시를 비운다.

### 4.7 레이아웃·운영자 화면

- `layouts/base.html` 과 내장 테마 3종: 로고 브랜드, GNB 메뉴, 푸터(문구+SNS). `site` 가 없어도 렌더가 깨지지 않게 `site is defined` 로 감싼다.
- 업로드 테마는 고치지 않으면 메뉴·로고·푸터가 기본 모양이다(사이트명은 반영). 위 변수를 테마 작성 안내에 적는다.
- `layouts/admin.html` 사이드바에 "사이트 설정", "메뉴", "페이지" 를 더한다.
- 모든 POST 폼에 `{{ csrf_field() | safe }}`. 새 화면은 접근성 점검(#152)을 통과해야 한다.

## 5. 테스트

전역 값은 프로세스 공유이므로, 설정을 저장하는 DB 테스트는 테마 테스트처럼 `APP_LOCK` 쓰기 잠금을 잡고 끝에 전역 값을 지운다.

- 코어: 전역 값 주입, `app_name` 덮어쓰기, 컨트롤러 데이터 우선, 해제 후 기본값.
- 설정: 저장·조회·삭제, 값이 없을 때 지금과 같은 화면, 저장 직후 반영, 로고 형식·크기 거부, SNS URL 스킴 거부.
- 메뉴: 순서, 비활성 숨김, 외부 링크 속성, 잘못된 URL 거부, 20개 상한.
- 페이지: 중복·예약어·형식 거부, 비공개 404, 본문 정화, sitemap 포함·제외, 슬러그 변경 후 리다이렉트.
- 내장 테마 3종에서 메뉴가 보인다.
- 비운영자는 `/admin/settings`·`/admin/menus`·`/admin/pages` 에 접근할 수 없다.

검증: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo check`, `cargo test`(MySQL·PostgreSQL), `pre-push` 훅.

## 6. 구현 순서

1. 코어 `view_globals` + 문서
2. 마이그레이션·모델
3. `services/site.rs` + 동기화 필터
4. 사이트 설정 화면 + 레이아웃·내장 테마
5. 메뉴
6. 동적 페이지 + sitemap

## 7. 구현자 재량

서비스·컨트롤러 파일 나누기, CSS, 운영자 화면 문구, 메뉴 URL 입력란의 도움말.
