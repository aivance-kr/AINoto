# AINoto TRD (기술 요구사항·설계 문서)

- 상태: 초안 v0.1 (2026-12-09)
- 관련: [PRD](PRD.md), 프레임워크 [TRD](../TRD.md), `.claude/rules/app-api.md`, `.claude/rules/views.md`
- 위치: `apps/ainoto/` (프레임워크 코어 `crates/aileno` 는 수정하지 않는다)

## 1. 기술 선택

| 영역 | 선택 | 비고 |
|------|------|------|
| 프레임워크 | AILeno (`Ctx`/`Model`/`Filter`/`Validator`) | 생성기: `cargo spark make:*` 를 `apps/ainoto` 에서 실행 |
| 뷰 | MiniJinja SSR, `views/` | 레이아웃 `layouts/base.html`(사용자), `layouts/admin.html`(운영자) |
| 세션 | `SESSION_DRIVER=mysql`(기본) | 사용자 `user_id`, 운영자 `admin_id` 키 분리 |
| 에디터 | TinyMCE (self-hosted, `public/vendor/tinymce/`) | 정적 파일을 저장소에 포함(CDN 미사용), 라이선스 고지 포함 |
| HTML 정화 | `ammonia` 크레이트 (신규 의존성, `apps/ainoto/Cargo.toml`) | 직접 구현 금지 |
| 메일 | `lettre` SMTP 또는 Brevo API 키(`reqwest`, 앱 레벨 의존성) + `SendMailJob`(영속 큐) | 코어에 메일 기능 추가하지 않음 |
| 해시 | argon2(프레임워크), 토큰/IP 는 SHA-256 | `sha2` 의존성 추가 |
| DB | MySQL, `apps/ainoto/migrations/` | UTC 저장 |

신규 의존성(`ammonia`, `lettre`, `sha2`)은 `cargo audit` 확인 후 추가한다.

- **UI/디자인은 `impeccable` 스킬로 작업한다**(PRD §5.1). 템플릿·CSS 를 새로 만들거나 크게 바꾸는 이슈는 구현 전 스킬로 방향을 정하고, 완료 전 리뷰를 거친다. 산출물은 `views/`, `public/css/` 안의 정적 파일로 두며 프런트 빌드 도구는 쓰지 않는다.

## 2. 디렉터리 구조 (`apps/ainoto/`)

```text
src/app/
├── controllers/   auth, password, member, board, post, comment, upload, admin/{auth,board,member}
├── models/        user, email_token, board, post, comment, tag, file, post_view
├── filters/       auth_filter(회원), admin_filter(운영자)
├── jobs/          send_mail_job, purge_job(cron 에서 사용)
├── services/      policy(권한 판정), mailer, sanitize, view_counter, board_url(검색·페이지 유지)
views/             layouts/, auth/, member/, board/{list,blog,show,form}, admin/...
public/vendor/tinymce/   에디터 정적 파일
migrations/
```

## 3. 데이터 모델 (MySQL, UTF8MB4)

```sql
users(
  id BIGINT PK AI, email VARCHAR(190) UNIQUE NOT NULL, password_hash VARCHAR(255) NOT NULL,
  nickname VARCHAR(40) NOT NULL, role ENUM('member','admin') NOT NULL DEFAULT 'member',
  status ENUM('pending','active','withdrawn') NOT NULL DEFAULT 'pending',
  email_verified_at TIMESTAMP NULL, withdrawn_at TIMESTAMP NULL,
  created_at TIMESTAMP, updated_at TIMESTAMP)

email_tokens(                      -- 인증/재설정 1회용 토큰
  id BIGINT PK AI, user_id BIGINT NOT NULL, kind ENUM('verify','reset') NOT NULL,
  token_hash CHAR(64) NOT NULL UNIQUE, expires_at TIMESTAMP NOT NULL, used_at TIMESTAMP NULL,
  created_at TIMESTAMP, INDEX(user_id, kind))

boards(
  id BIGINT PK AI, slug VARCHAR(40) UNIQUE NOT NULL, name VARCHAR(80) NOT NULL, description VARCHAR(255),
  skin ENUM('list','blog') NOT NULL DEFAULT 'list', per_page SMALLINT NOT NULL DEFAULT 20,
  perm_list ENUM('all','member','admin') NOT NULL DEFAULT 'all',
  perm_read ENUM('all','member','admin') NOT NULL DEFAULT 'all',
  perm_write ENUM('all','member','admin') NOT NULL DEFAULT 'member',
  perm_comment ENUM('all','member','admin') NOT NULL DEFAULT 'member',
  created_at TIMESTAMP, updated_at TIMESTAMP)

posts(
  id BIGINT PK AI, board_id BIGINT NOT NULL, user_id BIGINT NOT NULL, title VARCHAR(200) NOT NULL,
  content MEDIUMTEXT NOT NULL,         -- 정화된 HTML
  summary VARCHAR(300) NOT NULL DEFAULT '',  -- 블로그형 요약(태그 제거 텍스트)
  thumbnail_file_id BIGINT NULL, view_count INT NOT NULL DEFAULT 0, comment_count INT NOT NULL DEFAULT 0,
  created_at TIMESTAMP, updated_at TIMESTAMP,
  INDEX(board_id, id DESC), FULLTEXT(title, content) ngram 파서 → 불가 시 LIKE 로 대체)

tags(id BIGINT PK AI, name VARCHAR(40) UNIQUE NOT NULL)
post_tags(post_id BIGINT, tag_id BIGINT, PRIMARY KEY(post_id, tag_id), INDEX(tag_id))

files(
  id BIGINT PK AI, post_id BIGINT NULL, user_id BIGINT NOT NULL, kind ENUM('image','attachment') NOT NULL,
  original_name VARCHAR(255) NOT NULL, path VARCHAR(255) NOT NULL, mime VARCHAR(100), size BIGINT NOT NULL,
  created_at TIMESTAMP, INDEX(post_id))   -- post_id NULL = 저장 전 업로드(고아 파일)

post_views(
  post_id BIGINT, ip_hash CHAR(64), view_date DATE,      -- view_date: Asia/Seoul 기준 날짜
  PRIMARY KEY(post_id, ip_hash, view_date))

comments(
  id BIGINT PK AI, post_id BIGINT NOT NULL, user_id BIGINT NOT NULL, content VARCHAR(2000) NOT NULL,
  created_at TIMESTAMP, INDEX(post_id, id))
```

- 외래키는 `posts→boards`, `comments→posts`, `post_tags→posts` 에 `ON DELETE CASCADE` (게시판/글 삭제 시 함께 삭제). 파일 레코드 삭제 시 디스크 파일은 컨트롤러/잡에서 삭제한다.
- 탈퇴 회원은 행을 남기고 `email=withdrawn-<id>@invalid`, `nickname='탈퇴한 회원'`, `password_hash=''`, `status='withdrawn'` 으로 익명화한다.
- TIMESTAMP 컬럼은 `chrono::DateTime<Utc>` 로 매핑, 화면에서 Asia/Seoul 로 표시.

## 4. 권한 모델 (`services/policy.rs`)

```text
Viewer = Guest | Member(id) | Admin(id)
rank(Guest)=0(all) < rank(Member)=1 < rank(Admin)=2
can_list(board, viewer)    = rank(viewer) >= rank(board.perm_list)
can_read(board, viewer)    = rank(viewer) >= rank(board.perm_read)
can_write(board, viewer)   = rank(viewer) >= rank(board.perm_write)
can_comment(board, viewer) = rank(viewer) >= rank(board.perm_comment)
can_edit(post, viewer)     = viewer is Admin || post.user_id == viewer.id
```

- **모든 판정은 이 한 모듈에서만** 한다(컨트롤러 인라인 비교 금지). 순수 함수로 두고 조합 표 테스트로 고정한다.
- `perm_write='all'`(비회원 쓰기)은 작성자 `user_id` 가 필요해 **허용하지 않는다** — 관리자 폼과 모델 검증에서 `perm_write`, `perm_comment` 는 `member|admin` 만 허용(§7 확정 필요 시 변경).
- 로그인 상태는 `viewer(ctx)` 헬퍼가 세션의 `user_id`/`admin_id` 로 DB 를 조회해 만든다(탈퇴·정지 계정은 Guest 취급).
- 세션에는 계정 ID 와 비밀번호 해시의 지문을 함께 저장하고 요청마다 비교한다(`services/session_auth.rs`). 비밀번호를 변경·재설정하면 그 계정의 다른 세션은 모두 로그아웃되고, 변경한 세션만 유지된다.

## 5. 인증 설계

### 5.1 가입 · 이메일 인증
1. `POST /register`: `email=이메일|required|valid_email|max_length[190]|unique[users.email]`, `password=비밀번호|required|min_length[8]|max_length[72]`, `password_confirm|matches[password]`, `nickname|required|min_length[2]|max_length[20]`. 레이트 리밋(IP).
2. `users(status='pending')` 저장 → 토큰 생성: 32바이트 난수(base64url) 원문은 메일 링크에만, DB 에는 SHA-256 해시만(`email_tokens`, 24h).
3. `SendMailJob`(영속 큐, 멱등)으로 발송. SMTP 실패는 잡 재시도(백오프)에 맡기고 사용자에겐 "메일을 보냈습니다"만 표시.
4. `GET /verify-email?token=`: 해시 조회 → 미사용·미만료면 `status='active'`, `email_verified_at` 기록, 토큰 `used_at` 기록(원자적 `UPDATE ... WHERE used_at IS NULL`). 인증 완료 후 자동 로그인하지 않고 로그인 화면으로 보낸다.
5. 재발송 `POST /verify-email/resend`: 이전 `verify` 토큰 무효화 후 새 토큰. 계정 존재 여부를 응답으로 구분하지 않는다. IP+이메일 단위 제한.

### 5.2 로그인 · 이전 페이지 복귀
- `GET /login?next=/b/free/12?page=2` 로 진입. `next` 는 **내부 경로만 허용**(`/` 로 시작, `//`·`\`·스킴 포함 거부, 길이 제한) — 오픈 리다이렉트 방지. `next` 가 없으면 `Referer` 의 내부 경로를 사용하고, 그것도 없으면 `/`.
- `AuthFilter`(미로그인 시 `/login?next=<현재 경로+쿼리>` 로 리다이렉트).
- 처리 순서: `LoginThrottle::attempt(email, ip)` → 비밀번호 검증(없는 계정도 더미 해시로 같은 시간 소비) → `status != active` 이면 같은 오류 문구 + (pending 인 경우 재발송 안내) → `session.regenerate()` → `set("user_id")` → `LoginThrottle::clear` → `redirect(next)`.
- 로그아웃은 `POST /logout`(CSRF) + `session.destroy()`.

### 5.3 비밀번호 찾기
- `POST /password/forgot`: 이메일이 존재·active 여부와 무관하게 항상 동일한 완료 화면. 존재하면 `reset` 토큰(1h) 메일 발송. IP 제한.
- `POST /password/reset`: 토큰 검증(해시·만료·미사용) → 새 비밀번호 argon2 저장 → 토큰 사용 처리 → **그 사용자의 다른 `reset` 토큰 전부 무효화**. 세션 저장소가 사용자별 일괄 폐기를 지원하지 않으므로 기존 세션은 유지된다(알려진 한계, 필요 시 후속).

### 5.4 운영자 인증
- 별도 주소 `/admin/login`, 같은 `users` 테이블에서 `role='admin' AND status='active'` 만 통과. 세션 키 `admin_id` 사용(사용자 `user_id` 와 별개) → 사용자 로그인만으로 `/admin` 접근 불가, 반대도 마찬가지. 2단계 인증을 켠 운영자는 사용자 로그인(`/login`)에서도 `/login/totp` 를 통과해야 로그인된다.
- `AdminFilter`: `/admin/*`(로그인 화면 제외) 보호. 미인증이면 `/admin/login`. 운영자 로그인에도 `LoginThrottle`(스코프 구분) 적용. 운영자 화면은 `X-Robots-Tag: noindex`.
- 첫 운영자: `cargo spark db:seed AdminSeeder`(이메일/비밀번호는 환경변수 `ADMIN_SEED_EMAIL`, `ADMIN_SEED_PASSWORD`; 코드에 하드코딩 금지).

## 6. 게시판 설계

### 6.1 목록 · 검색 · 페이징 유지
- 쿼리 파라미터: `q`(검색어), `field`(`all|title|content|tag`), `page`. `Post::query()...paginate(&ctx, per_page)` 와 `pager.links()` 는 현재 쿼리를 보존한다(검증 완료: `Pager::url`).
- **복귀 규칙**: 목록에서 상세/글쓰기/수정 링크에 `?q=..&field=..&page=..` 를 그대로 붙인다(`services/board_url.rs` 의 `list_query(&ctx)` 로 화이트리스트 3개만 전달). 상세의 "목록" 버튼, 쓰기·수정·삭제 후 리다이렉트도 같은 쿼리로 돌아간다. 글쓰기 저장 직후는 1페이지(검색어 유지)로, 수정·삭제 후는 원래 페이지로 이동한다.
- 검색: `LIKE` 이스케이프(`%`, `_`) 처리. 태그 검색은 `post_tags` 조인. 검색어 길이 ≤ 50.

### 6.2 스킨
- `boards.skin` 값으로 템플릿을 선택: `board/skin_list.html`, `board/skin_blog.html`. 두 스킨은 같은 컨텍스트(`posts`, `pager`, `board`)를 받아 목록 영역만 다르다. 새 스킨 추가 = 템플릿 1개 + enum 값 1개.
- 블로그형은 `thumbnail_file_id`(본문 첫 이미지) + `summary` 를 사용. 저장 시 서버가 계산한다.

### 6.3 조회수 (IP 기준 1일 1회)
```text
ip   = ctx.ip                            -- TRUST_PROXY=true 일 때만 프록시 헤더 신뢰
hash = sha256(ip + ":" + VIEW_HASH_SALT) -- 원문 IP 저장 금지, salt 는 .env
day  = Asia/Seoul 기준 오늘 날짜
INSERT IGNORE INTO post_views(post_id, ip_hash, view_date) VALUES (?,?,?)
if rows_affected == 1 { UPDATE posts SET view_count = view_count + 1 WHERE id = ? }
```
- `GET` 상세에서만 증가. 작성자 본인 조회도 동일 규칙(예외 없음, 단순화).
- `purge_job`(cron `0 30 4 * * *`, 멱등): `post_views` 중 `view_date < 오늘-1일` 삭제. 크론은 `main` 에서 `with_scheduler`, `routes()` 에는 부수효과 금지.

### 6.4 에디터 · 업로드 · 정화
- TinyMCE 는 `public/vendor/tinymce/` 에서 서빙. 폼 제출 시 `X-CSRF-TOKEN`/`_csrf_token` 포함. 이미지 삽입은 `images_upload_handler` → `POST /upload/image`(multipart, CSRF 헤더) → `is_valid_ext`/`is_valid_mime`(jpg/png/gif/webp) 확인 후 `file.store("uploads/board/img")` → `files(kind='image', post_id NULL)` 기록, `{ "location": "/public/uploads/..." }` 반환.
- 글 저장 시 **서버에서 `ammonia` 로 정화**(허용: p, br, strong, em, u, s, h1-h4, ul, ol, li, blockquote, pre, code, a[href http/https/mailto, rel=nofollow noopener], img[src 내부 `/public/uploads/` 만], table 계열). `script`, 이벤트 핸들러, `javascript:` 제거. 정화된 HTML 만 DB 에 저장하고 템플릿에서 `| safe` 출력.
- 저장 후 본문에서 참조된 `/public/uploads/...` 이미지의 `files.post_id` 를 연결한다. 연결되지 않은 채 24시간 지난 `post_id IS NULL` 파일은 `purge_job` 이 디스크 파일과 함께 삭제한다.
- 첨부파일(`kind='attachment'`): 폼 `multipart` 의 `attachments`(여러 개, 최대 5개) → 확장자 블록리스트(프레임워크) + 허용 목록 + 크기 제한(기본 10MB). 다운로드는 `GET /files/:id`(게시판 `can_read` 확인 후 `Content-Disposition: attachment`, 원본 파일명은 헤더 인젝션 방지를 위해 정제). 업로드 파일명은 uuid 로 저장된다(프레임워크 `store`).
- 전체 본문 크기 제한(예: 1MB)과 `MAX_BODY_MB` 를 업로드 한도와 맞춘다.

### 6.5 태그
- 입력 `tags` 는 쉼표 구분, 앞뒤 공백 제거·소문자 정규화 없음(한글 유지)·중복 제거·최대 10개·각 1~20자·`<>` 금지. `tags` upsert 후 `post_tags` 를 교체(수정 시 delete+insert, 트랜잭션).

### 6.6 댓글
- `POST /b/:slug/:id/comments`: `can_comment` 확인, 길이 1~2000, 평문(줄바꿈은 CSS `white-space: pre-wrap`). 저장과 `posts.comment_count` 증가를 한 트랜잭션으로. 삭제는 작성자·운영자(`comment_count` 감소 동일 트랜잭션).

## 7. 라우트 · 필터 구성 (`apps/ainoto/src/main.rs`)

```rust
app.global_filter(RateLimitFilter::from_config(...)).global_filter(CsrfFilter::boxed())
   // 공개
   .get("/b/:slug", board::index).get("/b/:slug/:id", board::show)
   .get("/register", ..).post("/register", ..).get("/verify-email", ..)
   .get("/login", ..).post("/login", ..).get("/password/forgot", ..) ...
   // 회원 전용
   .group("/", &[AuthFilter::boxed()], |g| g.post("/logout", ..).get("/me", ..)
        .get("/b/:slug/write", ..).post("/b/:slug/write", ..) ... .post("/upload/image", ..))
   // 운영자
   .get("/admin/login", ..).post("/admin/login", ..)
   .group("/admin", &[AdminFilter::boxed()], |g| ...)
```

- 정적 경로(`/b/:slug/write`)가 `/b/:slug/:id` 보다 우선하므로, 게시글 id 는 숫자만 허용하고(`parse::<i64>` 실패 시 404) 슬러그는 `^[a-z0-9-]{2,40}$` 로 제한한다.
- 읽기 권한이 `member` 인 게시판에서 비회원이 접근하면 로그인 화면으로 `next` 와 함께 보내고(AuthFilter 와 같은 동작), `admin` 전용이면 403.
- `/b/*`, `/login` 등 HTML 응답은 `Cache-Control: no-store` 를 쓰지 않아도 되지만 개인화된 화면(권한별 버튼)이 있으므로 `Vary: Cookie` 를 고려한다.

## 8. 설정 (`apps/ainoto/.env.example` 추가 키)

`MAIL_DRIVER`(smtp|brevo, 비면 자동) `BREVO_API_KEY` `MAIL_FROM` `SMTP_HOST` `SMTP_PORT` `SMTP_USER` `SMTP_PASSWORD` `SMTP_FROM` `SMTP_TLS`(starttls|tls|none) `APP_BASE_URL`(메일 링크 생성용) `VIEW_HASH_SALT` `TOTP_ENCRYPTION_KEY`(운영자 2단계 인증 시크릿 암호화 키, base64 32바이트, production 필수. 분실 시 복구 코드로 로그인한 뒤 TOTP 를 해제·재설정하고, 복구 코드도 없으면 DB 에서 `admin_totp` 행을 직접 삭제) `ADMIN_SEED_EMAIL` `ADMIN_SEED_PASSWORD`.
- 운영자 사이트 설정(`/admin/settings`, `site_settings` 테이블): 업로드 한도 5종(이미지·첨부 크기, 미연결 이미지 개수·용량, 분당 업로드 횟수)과 IndexNow 키. 비우면 구버전 `.env` 값(`UPLOAD_*`, `INDEXNOW_KEY`), 그것도 없으면 기본값. 비밀값이 섞인 묶음(메일·소셜 로그인·Groq)은 `.env` 에 둔다.
- 개발 환경에서 SMTP 미설정이면 **메일을 로그(tracing)에 링크만 남기는 `LogMailer`** 로 대체(운영 `APP_ENV=production` 에서 SMTP 미설정이면 기동 거부). 링크의 토큰은 개발 환경에서만 로그에 남긴다.
- `APP_ENV=desktop`(내 PC·사내망, http 전용): 비밀값 검사·fail-closed 는 production 과 같고 메일만 선택이다. `SESSION_SECURE`·`TRUST_PROXY`·`FORCE_HTTPS` 중 하나라도 true 면 기동을 거부한다. 메일이 없으면 가입자는 `pending` 으로 남아 운영자가 회원 수정에서 활성으로 바꾸고, 비밀번호 재설정은 운영자가 만든 1회용 링크로 한다. 인터넷 공개는 지원하지 않는다.
- 운영: `SESSION_SECURE=true`, `TRUST_PROXY` 는 프록시 뒤에서만, 레이트 리밋/로그인 잠금은 `CACHE_DRIVER=redis`.

## 9. 테스트 전략

- 단위: `policy` 조합 표, `next` 경로 검증, HTML 정화, 태그 파싱, 토큰 해시/만료.
- 통합(`apps/ainoto/tests/`, 로컬 MySQL 사용 — 컨테이너 대신): 가입→인증→로그인 흐름(`LogMailer` 캡처 사용), 권한 매트릭스, 검색·페이지 유지 리다이렉트, 조회수 같은 IP 하루 1회/다른 날 재증가, 업로드 차단(확장자·MIME), 운영자/사용자 세션 분리, 마지막 운영자 보호.
- 완료 기준(이슈마다): `cargo fmt`, `cargo clippy -D warnings`, `cargo check --release`, `cargo test`.

## 10. 위험 · 열린 문제

| 위험 | 대응 |
|------|------|
| 에디터 HTML 로 인한 저장형 XSS | 서버 정화(화이트리스트) + CSP(보고 전용 → 점검 후 강제) + 출력 시 정화본만 `safe` |
| 메일 발송 실패/지연 | 영속 큐 + 재시도, 재발송 기능, 사용자에게 동기 응답 불필요 |
| 계정 열거(가입·재설정) | 응답 문구 통일, 시간 균등화, IP·이메일 제한 |
| 고아 업로드 누적 | `purge_job` 로 24h 경과 파일 정리 |
| 단일 프로세스 한계 | 조회수·세션이 DB 기반이라 다중 인스턴스 안전. SSE 는 사용하지 않음 |
| 한글 검색 성능 | 초기엔 `LIKE`, 필요 시 FULLTEXT ngram 으로 교체(별도 이슈) |
| 세션 일괄 폐기 미지원 | 비밀번호 변경 시 기존 세션 유지(알려진 한계) |
