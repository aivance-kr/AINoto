# AINoto 소셜 로그인 설계 (이슈 #145, 3-1)

## 1. 의도와 목적

- **목적: 회원 가입 장벽을 낮춘다.** 이메일·비밀번호 입력과 인증 메일 확인 단계를 없애, 제공자 동의 한 번으로 가입·로그인을 끝낸다.
- 대상: 일반 회원(`member`). 제공자는 Google · Naver · Kakao.
- 로드맵 §4 3-1, §7 Q2(이메일 인증 생략 정책)를 이 문서에서 확정한다.

## 2. 목표 / 비목표 / 안티 목표

**목표**
- OAuth 2.0 인가 코드 흐름(+PKCE, `state`)으로 로그인·신규 가입·기존 계정 연동.
- 제공자별 On/Off(환경변수), 키 미설정 제공자는 버튼 비노출.
- 로그인한 회원의 연동 목록·추가·해제(`/me`).
- 소셜로 만든 계정이 기존 로그인·권한(`policy::Viewer`)·탈퇴 흐름에서 일반 계정과 동일하게 동작.

**비목표**
- 운영자 로그인(`/admin/login`, `admin_id`)에 소셜 연동 — 하지 않는다.
- 운영자 화면에서 제공자 On/Off·키 설정(#153 사이트 설정과 겹침) — 환경변수만.
- 제공자 API 호출(친구 목록, 글 공유 등), 토큰 장기 보관·갱신.
- Apple·GitHub 등 그 외 제공자.

**안티 목표 (기술적으로 동작해도 실패)**
- 이메일 소유 증명 없이 기존 계정에 연동되어 계정이 탈취되는 것.
- 로그·플래시·오류 메시지에 `code`·`state`·토큰이 남는 것.
- 기존 이메일 가입·로그인·비밀번호 찾기 동작이 바뀌는 것.

## 3. 제약

- `crates/aileno/` 수정 금지. `apps/ainoto` 안에서만 해결.
- 자체 OAuth 구현 금지 → 검증된 crate 사용.
- DB는 MySQL/PostgreSQL 모두 지원: `migrations/`와 `migrations-postgres/` 양쪽에 마이그레이션, 손으로 쓰는 SQL은 `dialect` 헬퍼 사용.
- `users` 테이블의 `email` UNIQUE·`status` 전이 규칙은 아래 결정 외에는 건드리지 않는다. `email_tokens`의 `kind` ENUM은 건드리지 않는다.

## 4. 접근 방식 (고려한 안)

| 안 | 내용 | 장점 | 단점 |
|----|------|------|------|
| A. `oauth2` crate + `reqwest` 프로필 조회 **(채택)** | 인가 URL·PKCE·`state`·토큰 교환은 `oauth2`, 프로필은 제공자별 JSON을 `reqwest`로 조회해 공통 구조로 매핑 | 검증된 crate가 프로토콜 부분을 맡음. OIDC `id_token` 서명 검증 불필요. 제공자 3곳 모두 동일 흐름 | 프로필 매핑 3종을 직접 작성 |
| B. OIDC 전용 crate(`openidconnect`) | Google은 표준 OIDC. Naver·Kakao는 비표준이라 별도 처리 | Google 쪽 검증 엄격 | 제공자마다 구현이 갈라져 총량이 더 큼 |
| C. `reqwest`만으로 직접 구현 | 의존성 없음 | — | **자체 OAuth 구현 금지 규칙 위반** |

채택 이유: 가입 장벽을 낮추는 것이 목적이고 세 제공자를 같은 흐름으로 다루는 것이 가장 단순하다. (이 선택은 작성자의 판단.)

## 5. 확정한 결정

> 사용자가 "추천안으로 진행"을 지시해 아래를 확정한다. 다르게 하고 싶은 항목은 이 문서를 고쳐 다시 알려 달라.

### 5.1 이메일 인증 생략 (로드맵 Q2)
- 제공자가 **이메일 검증 완료**를 알려주는 경우에만 생략한다: 신규 소셜 가입자는 바로 `status='active'`, `email_verified_at = now`.
  - Google: 프로필 `email_verified == true`.
  - Kakao: `kakao_account.is_email_valid && is_email_verified`.
  - Naver: 프로필 API는 검증 여부 필드를 주지 않고 `email`이 외부 도메인 연락처일 수 있다. 정규화한 주소가 정확히 `@naver.com`으로 끝날 때만 검증된 것으로 취급하고, 그 외 도메인은 `EmailUnverified`로 거부한다(보안 리뷰 지적 반영).
- 검증 표시가 없거나 `false`면 소셜 가입을 거부하고 일반 가입 안내를 보인다.

### 5.2 신규 가입 vs 기존 계정 판정 (프로필 이메일 = 정규화 후 비교)
1. `social_accounts`에 `(provider, provider_user_id)`가 있다 → 그 사용자로 로그인(이메일이 바뀌어도 연동 기준은 제공자 사용자 ID).
2. 없고 같은 이메일의 사용자가 있다(제공자가 이메일을 검증했으므로 소유가 증명됨):
   - 대상이 `active` **member** → 자동 연동 후 로그인.
   - 대상이 `pending`(미인증 선점 가능) → 자동 연동 + `active` 전환 + **`password_hash = ''`로 비움**(선점자가 설정한 비밀번호 무효화), 미사용 `email_tokens` 삭제.
   - 대상이 `admin` 역할 → **연동·로그인 거부**(공통 실패 문구). 운영자 계정은 소셜 연동 불가.
   - `withdrawn` 계정은 이메일이 익명화되어 충돌하지 않는다.
3. 없고 같은 이메일도 없다 → 신규 `active` 회원 생성 + 연동 행 생성(동시 요청 경쟁은 UNIQUE 위반 시 1번부터 재판정).

### 5.3 이메일이 없거나 제공 거부
- 가입 거부. 로그인 화면으로 돌려보내고 "이메일 제공에 동의해야 소셜 로그인을 쓸 수 있습니다" 안내. 제공자 동의 화면에서 이메일 스코프를 필수로 요청한다.

### 5.4 닉네임
- 제공자 닉네임을 정리(공백 정리, 제어문자 제거, 20자 초과 절단)해 쓴다. 2자 미만·빈 값이면 `회원` + 난수 4자리. 중복은 허용(`users.nickname`에 UNIQUE 없음). 가입 후 `/me`에서 변경 가능.

### 5.5 비밀번호 없는 계정
- 소셜 전용 계정은 `password_hash = ''`(탈퇴 계정과 같은 규칙). 컬럼 스키마는 바꾸지 않는다. `verify_password`는 빈 해시에 항상 실패하므로 이메일 로그인은 막힌다.
- "비밀번호 찾기"는 **허용**한다: 이메일 소유를 메일로 증명하므로 안전하고, 비밀번호 로그인 수단을 추가하는 것은 사용자 이익이다.

### 5.6 제공자 On/Off와 키
- 환경변수만 사용, 운영자 화면 없음. 제공자별 `SOCIAL_<GOOGLE|NAVER|KAKAO>_CLIENT_ID`, `..._CLIENT_SECRET`. **둘 다 비어 있지 않을 때만 활성.** 미설정은 실패가 아니며 부팅 거부도 없다.
- 리디렉션 URI는 `site_base_url()` + `/auth/<provider>/callback`로 만든다. `.env.example`에 키 이름·콜백 URL 형식을 적는다.
- 시크릿은 `Debug` 출력에서 마스킹한다(`mailer.rs` 선례).

### 5.7 `state` · PKCE · `next`
- 시작(`GET /auth/:provider`)에서 `state`(난수), PKCE verifier, `next`(검증된 내부 경로), 모드(`login`|`link`), 만료 시각을 **세션**에 저장한다(키 `oauth_flow`). 한 번에 하나, 새 시작은 덮어쓴다.
- 콜백에서 세션 값을 **꺼내며 즉시 삭제**(1회용). `state` 불일치·없음·만료(10분)·제공자 불일치는 거부한다.
- 로그인 성공 직후 `session.regenerate()` 후 `user_id` 저장(기존 `login()`과 같은 순서).

### 5.8 라우트
- `GET /auth/:provider` (시작), `GET /auth/:provider/callback` (콜백). 기존 `/login`·`/register`와 겹치지 않는다. 미설정·미지원 제공자는 404.
- 연동 관리(`/me` 그룹, 로그인 필요): `GET /me/social`(목록), `POST /me/social/:provider/unlink`. 추가 연동은 `GET /auth/:provider?mode=link`.

### 5.9 해제 · 탈퇴
- 해제: 연동이 1개뿐이고 `password_hash == ''`이면(로그인 수단이 사라짐) 거부하고 "비밀번호를 먼저 설정하세요" 안내.
- 탈퇴: `withdraw_user_tx`에서 같은 트랜잭션으로 `social_accounts` 행을 삭제한다(탈퇴 계정에 연동이 남지 않음).

### 5.10 남용 방지 · 오류 안내
- 시작·콜백 모두 IP당 `within_limit`(기본 30회/15분, 기존 `login-ip` 한도와 별도 키).
- 실패·취소·`state` 오류·제공자 장애는 모두 로그인 화면으로 돌아가 공통 문구 한 가지("소셜 로그인에 실패했습니다. 다시 시도해 주세요.")만 보인다. 계정 존재 여부·원인 상세는 노출하지 않는다. 5.3(이메일 없음)·5.1(검증 안 됨)만 사용자가 조치할 수 있도록 별도 문구를 쓴다.
- 로그에는 제공자 이름과 실패 분류만 남긴다.
- 예외(의도한 결정): 연동 모드(`mode=link`) 실패는 `/login` 대신 `/me/social`로 돌아간다. `AlreadyLinkedToOther`·`AlreadyHaveProvider`는 별도 문구를 쓴다(회원이 방금 그 제공자 계정의 소유를 증명했으므로 노출 위험이 없다). 시작·콜백의 횟수 제한 초과는 기존 제한 문구("요청이 너무 많습니다…")를 쓴다.
- 연동 흐름은 시작한 회원 ID(`link_user_id`)에 묶이며, 콜백 시점 회원이 다르면 공통 실패로 거부한다.

## 6. 데이터

```sql
CREATE TABLE social_accounts (
  id BIGINT PK AUTO, user_id BIGINT NOT NULL → users(id) ON DELETE CASCADE,
  provider (google|naver|kakao), provider_user_id VARCHAR(255) NOT NULL,
  provider_email VARCHAR(190) NULL, created_at, updated_at,
  UNIQUE (provider, provider_user_id), UNIQUE (user_id, provider)
);
```
- MySQL은 `ENUM`, PostgreSQL은 `VARCHAR` + `CHECK`(기존 마이그레이션 관례를 따른다). 액세스·리프레시 토큰은 **저장하지 않고** 프로필 조회 직후 버린다.

## 7. 수용 기준

- 제공자 × (신규 가입 / 기존 계정 연동 / pending 계정 연동 / 운영자 계정 거부 / 취소·오류 / 미설정) 조합 검증. 제공자 HTTP는 trait로 분리해 테스트에서 가짜 프로필을 주입한다.
- `state` 위조·재사용·만료 거부, 미설정 제공자 버튼 비노출·직접 접근 404.
- 토큰·`code`·`state`가 로그·플래시·오류에 없음.
- 탈퇴 시 연동 행 삭제, 해제 가드, 소셜 계정의 비밀번호 찾기 동작.
- `cargo fmt`, `cargo clippy -D warnings`, `cargo check`, `cargo test` 통과(MySQL·`postgres` feature 모두).

## 8. 구현자 재량

- `oauth2` crate 버전·`reqwest` 클라이언트 연결 방식(기존 `reqwest 0.12` 호환 버전 선택).
- 프로필 매핑 구조체 이름·서비스 파일 분할, 버튼 문구·스타일(기존 `.btn` 계열 재사용).
- 닉네임 정리의 세부 규칙, 한도 상수의 정확한 값.
