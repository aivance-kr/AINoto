---
title: Mail-less installs use their own desktop environment instead of relaxing production
author: Byunjongwon
date: 2026-12-30
branch: feature/desk-profile
cost: { minutes: 1, tokens: 1548 }
id: l-c7935000
scope: repo
status: active
src: agent
touches:
  - src/app/services/mailer.rs
  - src/app/controllers/admin_member.rs
---

## Decided
- Installs without mail (own PC, office LAN) run as a separate `desktop` environment. It keeps production's secret checks and fail-closed defaults; only mail is optional. Production still refuses to start without mail, because the user settled that earlier.
- Desktop refuses to start with secure cookies, proxy trust or forced HTTPS on. It is plain HTTP only and internet exposure is unsupported, so those values can only be mistakes (login breaks, or client IPs can be spoofed).
- Without mail, sign-ups stay pending until an operator activates them through the existing member edit screen; no separate approval screen was added.
- Operators hand a one-time reset link to members who forgot their password. It is refused for operator accounts, so it can't be used to take over another operator.

## Tried and ruled out
- A "no mail" flag on production: it would weaken the rule for public servers.

## Watch out
- Social sign-up still creates active accounts, so it skips operator approval when keys are configured.
- An operator who forgets their own password on a mail-less install has no recovery path yet.
- In the code: "no mail" is a process-wide value; tests set it with `mailer::OfflineGuard`, only inside `with_app_exclusive`.
