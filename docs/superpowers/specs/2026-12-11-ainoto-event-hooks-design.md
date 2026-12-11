# AINoto 이벤트 훅 · 확장 지점 설계 (이슈 #149)

## 배경과 범위

- #142(웹훅)가 이미 서명·SSRF 검증·잡 재시도·관리 화면을 갖췄다. 이 이슈는 전송기를 새로 만들지 않고, **이벤트 발행 지점을 한 곳(`services/hooks.rs`)으로 모으고 빠진 이벤트를 채운다**.
- 플러그인(#115)은 화면 조각을 그리는 수단이고, 훅은 이벤트에 반응하는 수단이다. 겹치지 않는다.
- 제외: WASM 훅 실행기(별도 검토), `crates/aileno/` 변경, 설정 테이블 신설(기존 `webhooks` 테이블 사용, #153과 통합하지 않음).

## 결정

| 항목 | 결정 |
|------|------|
| 등록 방식 | 컴파일 타임 정적 목록 `HANDLERS`. 재시작 필요 |
| 발행 시점 | DB 트랜잭션 **커밋 후**, 컨트롤러에서 `hooks::emit()` 호출 |
| 실패 처리 | 핸들러 에러·패닉성 실패는 `tracing::warn`만 남기고 다음 핸들러로 진행. 본 요청은 막지 않음 |
| 실행 위치 | 내장 웹훅 핸들러는 잡 큐 dispatch만 한다(비동기). 요청 안에서 외부 호출 없음 |
| 내장 핸들러 | 웹훅(`webhook::notify`) 1개 |
| 웹훅 전송 | #142 재사용 (HMAC 서명·SSRF 검증·재시도·dead 처리 그대로) |
| 페이로드 | 공개 글·댓글만 id·제목·URL. 본문·이메일 외 개인정보 제외. 비밀·비공개·예약 글은 발행하지 않음 |

## 이벤트

| 이름 | 발생 지점 | 페이로드 data |
|------|-----------|---------------|
| `post.created` | `board_write::store` | id, title, url, board (공개 글만) |
| `post.updated` | `board_write::update` | 위와 같음 |
| `post.deleted` | `board_write::delete`, `admin_post::delete` | id, title, board (삭제 직전 공개 글만) |
| `comment.created` | `comment::store` | id, post_id, post_title, url (공개 글의 승인 댓글만) |
| `comment.deleted` | `comment::delete` | id, post_id (공개 글만) |
| `user.registered` | `auth::register` | id, email, nickname (기존 유지) |
| `user.verified` | `auth::verify_email` | id |
| `user.withdrawn` | `me::withdraw`, `admin_member` 강제 탈퇴 | id (익명화 후라 id만) |

로그인·조회수 이벤트는 넣지 않는다(빈도·개인정보).

## 내부 훅 API

```rust
pub struct Event { pub name: &'static str, pub summary: String, pub data: Value }
pub type Handler = for<'a> fn(&'a Ctx, &'a Event) -> BoxFuture<'a, Result<(), String>>;
pub const HANDLERS: &[Handler] = &[webhook_handler];
pub async fn emit(ctx, name, summary, data);        // HANDLERS 실행
pub async fn run(ctx, handlers, &Event) -> usize;   // 테스트용: 주입한 목록 실행, 성공 수 반환
```

새 핸들러는 `HANDLERS`에 함수 하나를 추가하면 된다.

## 테스트

- 단위: 핸들러 하나가 실패해도 다음 핸들러가 실행되고 `run`이 성공 수를 돌려준다.
- 통합(DB): 글 삭제·댓글 삭제·이메일 인증·탈퇴가 구독 웹훅에 잡을 정확히 1개 넣는다. 비밀글 삭제는 잡을 넣지 않는다. 잡 payload에 본문이 없다.
- 기존 #142 테스트(서명 수신 포함)는 그대로 통과해야 한다.
