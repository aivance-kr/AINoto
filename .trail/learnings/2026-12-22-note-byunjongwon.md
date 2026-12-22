---
title: "채팅 운영: 운영자는 차단하지 않고, 남의 메시지 삭제만 활동 로그에 남긴다"
author: Byunjongwon
date: 2026-12-22
branch: feature/chat-ops
cost: { minutes: 1, tokens: 3057 }
id: l-84b51596
scope: repo
status: active
src: agent
touches:
  - src/app/controllers/auth.rs
  - scripts/chat-load.mjs
  - src/app/controllers/chat.rs
---

## Decided
- 운영자는 채팅 차단 대상에서 뺀다. because 스스로 풀 수 있어 차단이 의미가 없다.
- 운영자가 남의 메시지를 지우면 활동 로그에 남긴다. because 삭제하면 본문이 비워져 otherwise 다른 흔적이 없다. 본인 메시지 삭제는 남기지 않는다.
- 보존 기간 설정값이 잘못돼 있으면 아무것도 지우지 않는다. because 지운 메시지는 되돌릴 수 없다.

## Watch out
- 같은 IP 에서 약 60명 넘게 쓰면 서버 재시작 뒤 재연결이 속도 제한에 걸린다. because 재연결 한 번이 요청 2개이고 제한은 60초 120개다. 실측 100명 90초, 200명 207초, 제한 800 이면 200명 5초.
- 부하 측정 때 LOGIN_MAX_ATTEMPTS 를 올려도 로그인이 막힌다. because IP 당 15분 30회 제한이 따로 있다.

In the code: `RATE_LIMIT_MAX`, `LOGIN_IP_MAX`(src/app/controllers/auth.rs), `scripts/chat-load.mjs`(TRUST_PROXY=true 로 우회), `log_moderation`(src/app/controllers/chat.rs)
