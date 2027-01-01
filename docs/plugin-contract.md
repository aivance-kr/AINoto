# 플러그인·웹훅 계약

AINoto 밖에서 연결하는 방법은 두 가지다. **웹훅**은 이벤트를 다른 서버로 보내고, **플러그인**은 홈 화면에 조각을 넣는다. 여기 적힌 것을 비호환으로 바꾸면 [breaking 기준](releasing.md#테마플러그인-breaking-기준)에 따라 minor 버전을 올리고 릴리즈 노트에 표시한다.

표는 `src/app/contract_tests.rs` 와 웹훅 통합 테스트가 읽어 코드와 대조한다.

## 웹훅

`/admin/webhooks` 에서 받을 주소, 구독할 이벤트, 시크릿(선택)을 등록한다. 웹훅이 없으면 아무 일도 하지 않는다.

### 요청

- `POST`, `Content-Type: application/json`, `User-Agent: AINoto-Webhook`.
- 시크릿이 있으면 `X-Aileno-Signature: sha256=<hex>` 가 붙는다. 없으면 이 헤더도 없다.
- 주소는 `https://` 만 된다. 내부망·loopback 주소로는 보내지 않는다. `APP_ENV=development` 에서만 `http://` 와 내부 주소를 허용한다.
- 리다이렉트는 따라가지 않는다. 최종 주소를 등록한다.

### 본문

```json
{
  "text": "post.created 발생: 첫 글",
  "event": "post.created",
  "data": {
    "id": 12,
    "title": "첫 글",
    "url": "https://noto.example.com/b/free/12",
    "board": "free"
  },
  "occurred_at": "2026-12-31T03:00:00Z"
}
```

<!-- contract:envelope -->
| 필드 | 내용 |
|------|------|
| `text` | 사람이 읽을 한 줄. Slack Incoming Webhook 이 그대로 받는다. 문구는 계약이 아니므로 해석하지 않는다 |
| `event` | 이벤트 이름 |
| `data` | 이벤트별 값. 아래 표 |
| `occurred_at` | 이벤트가 생긴 시각. UTC, 초 단위 RFC 3339 |
<!-- /contract -->

### 이벤트

<!-- contract:events -->
| 이벤트 | 언제 | `data` 의 키 |
|--------|------|--------------|
| `post.created` | 공개 글을 등록했거나, 예약 글이 예약 시각이 되거나 예약을 지워 공개됐다. 글마다 한 번만 보낸다 | `id`, `title`, `url`, `board` |
| `post.updated` | 글을 고쳤고 고친 뒤 공개 상태다 | `id`, `title`, `url`, `board` |
| `post.deleted` | 공개 글을 휴지통으로 옮겼다 | `id`, `title`, `board` |
| `comment.created` | 공개 글에 댓글을 등록했고 바로 승인됐다 | `id`, `post_id`, `post_title`, `url` |
| `comment.deleted` | 공개 글의 승인된 댓글을 글 화면에서 휴지통으로 옮겼다 | `id`, `post_id` |
| `user.registered` | 가입 화면이나 소셜 로그인으로 새 회원이 가입했다 | `id`, `email`, `nickname` |
| `user.verified` | 회원이 메일 링크로 이메일을 인증했다 | `id` |
| `user.withdrawn` | 회원이 탈퇴했거나 관리자가 탈퇴시켰다 | `id` |
<!-- /contract -->

- `id`·`post_id` 는 정수, 나머지는 문자열이다. `board` 는 게시판 슬러그다.
- 공개 글은 누구나 읽는 게시판의, 비밀글이 아니고 예약 시각이 지난 글이다. 글과 댓글의 본문은 어떤 이벤트에도 넣지 않는다.
- `user.registered` 에는 이메일과 닉네임이 들어 있다. 개인정보를 받아도 되는 곳에만 구독시킨다.

다음 경우에는 이벤트를 보내지 않는다.

- 비밀글이나 비공개 게시판의 글을 나중에 공개로 바꿀 때의 `post.created`(글을 고쳐 공개했다면 `post.updated` 는 보낸다).
- 소셜 로그인으로 이메일이 인증된 상태가 될 때의 `user.verified`. 새로 가입했다면 `user.registered` 만 보낸다.
- 기존 회원이 소셜 로그인을 하거나 소셜 계정을 연동할 때.
- 승인 대기 댓글을 관리자가 나중에 승인할 때, 관리자 화면에서 댓글을 처리할 때.
- 휴지통에서 되살리거나 완전히 지울 때.

### 서명 확인

받은 본문 **바이트 그대로** 시크릿으로 HMAC-SHA256 을 계산해 헤더와 비교한다. JSON 을 풀었다가 다시 만들면 값이 달라진다.

```php
$body = file_get_contents('php://input');
$expected = 'sha256=' . hash_hmac('sha256', $body, $secret);
if (!hash_equals($expected, $_SERVER['HTTP_X_AILENO_SIGNATURE'] ?? '')) {
    http_response_code(401);
    exit;
}
```

### 실패와 재시도

- 10초 안에 2xx 로 답하면 성공이다. 그 밖의 응답(3xx 포함), 시간 초과, 연결 실패는 모두 실패다.
- 실패하면 1초, 2초, 4초 뒤에 다시 보낸다. 모두 네 번 실패하면 멈추고, 작업은 `queue_jobs` 표에 `status = 'dead'` 로 남는다. 자동으로 다시 보내지 않으며, 운영자가 `/admin/jobs` 에서 다시 실행할 수 있다.
- 웹훅이 실패해도 글쓰기 같은 원래 동작은 성공한다.
- 기다리는 동안 웹훅을 끄거나 구독을 빼면 그 작업은 보내지 않는다. 주소와 시크릿은 보내는 시점의 값을 쓴다.
- **같은 이벤트가 두 번 올 수 있고, 순서는 보장하지 않는다.** 다시 보낼 때도 본문은 같으므로 `event`, `data.id`, `occurred_at` 을 묶어 중복을 거른다.
- 오래 걸리는 일은 먼저 2xx 로 답하고 나서 한다.

## 플러그인

홈 화면의 정해진 위치에 HTML 조각을 넣는다. `/admin/plugins` 에서 관리한다.

- **내장**: AINoto 에 들어 있는 것. 지금은 최신글(`latest_posts`) 하나다.
- **Wasm**: 운영자가 올린 `.wasm`. 서버를 `wasm` feature 로 빌드했을 때만 실행된다. **기본 빌드에서는 등록은 되지만 화면에 나오지 않는다.**

### 위치

<!-- contract:slots -->
| 슬롯 | 위치 |
|------|------|
| `home_top` | 홈 상단 |
| `home_main` | 홈 본문 |
| `home_bottom` | 홈 하단 |
<!-- /contract -->

같은 위치에 여럿이면 등록한 순서대로 나온다.

### Wasm 호출 규약

- AILeno 의 WIT 패키지 `ainex:plugin@0.1.0` 의 `http-filter` world 를 구현한 컴포넌트다. 정의는 AINoto 가 쓰는 AILeno 태그(`Cargo.toml`)의 `crates/ainex-core/wit/ainex.wit` 에 있다.
- `before` 가 가상 요청 `GET /_widget/<슬롯>` 을 받는다. 헤더와 쿼리는 비어 있고 `client-ip` 는 항상 `127.0.0.1` 이다. 방문자가 누구인지는 알 수 없다.
- `respond` 로 상태 200 과 UTF-8 HTML 조각을 돌려준다. 다른 상태나 `next` 는 "보일 것 없음" 이다.
- 돌려준 HTML 은 허용 목록으로 거른다. `<script>` 와 `javascript:` 주소는 지워진다.

| 항목 | 상한 |
|------|------|
| 파일 | 2MB |
| 출력 | 64KB |
| 실행 시간 | 5ms |
| 메모리 | 16MB |

### 실패 시 동작

실행 오류, 상한 초과, 파일 해시 불일치가 생기면 그 조각만 빠지고 홈은 정상으로 나온다. 이유는 서버 로그에 남는다. 다시 시도하지 않고 다음 방문 때 새로 실행한다.

### 이벤트 훅

`src/app/services/hooks.rs` 의 `HANDLERS` 는 AINoto 를 고쳐 빌드하는 사람을 위한 내부 구조다. 계약이 아니다. 밖에서 이벤트를 받으려면 웹훅을 쓴다.
