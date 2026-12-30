---
title: "운영자 승인은 이메일 인증으로 기록하지 않는다"
author: Byunjongwon
date: 2026-12-30
branch: fix/approval-email-verified
cost: { minutes: 1, tokens: 1471 }
id: l-6d3ae40c
scope: repo
status: active
src: agent
touches:
  - src/app/services/member_admin.rs
  - src/app/services/social_auth.rs
---

## Decided
- 운영자가 대기 회원을 활성으로 바꿔도 이메일 인증 시각은 채우지 않는다(메일 설정과 상관없이), because 승인은 이메일 주인인지 확인한 것이 아니다. otherwise 남의 이메일로 가입한 계정에 실제 주인의 소셜 로그인이 자동 연결된다.
- 기존 기록은 미사용 인증 토큰이 남은 회원과, 인증 토큰도 같은 이메일의 소셜 연결도 없는 비밀번호 회원만 비운다, because 메일로 인증하면 가장 새 토큰이 사용 처리되고 재발송은 이전 토큰을 사용 처리해서 둘이 갈린다.

## Tried and ruled out
- 메일이 없는 설치에서만 채우지 않는 방식, because 메일이 있는 설치에 같은 위험이 남는다.

## Watch out
- 오래된 인증 토큰을 삭제하는 기능을 먼저 넣으면 정리 대상을 가려낼 수 없다, because 구분 기준이 남아 있는 토큰이다.

In the code: `src/app/services/member_admin.rs` 의 `update`, `src/app/services/social_auth.rs` 의 `link_existing`, 마이그레이션 `20261230140000_clear_approval_email_verified`.
