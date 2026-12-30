---
title: "The installer creates the default board before the admin account, and only when no board exists"
author: Byunjongwon
date: 2026-12-30
branch: feature/install-default-board
cost: { minutes: 13, tokens: 99719 }
id: l-56a96bec
scope: repo
status: active
src: agent
touches:
  - docs/book/src/deploy/deployment-ainoto.md
  - src/bin/ainoto-install/form.html
  - src/bin/ainoto-install/intro.html
  - src/bin/ainoto-install/main.rs
  - src/bin/ainoto-install/setup.rs
  - src/app/database/seeds/admin_seeder.rs
  - src/app/models/board.rs
---

## Decided
The installer adds one board so the first screen is not empty. It runs before the admin account is created, because a failure after the admin exists would make a retry with the same email be refused as a duplicate. Reinstalling on an existing database adds nothing.

## Tried and ruled out
Checking an install with a debug build in development mode from a folder outside the repo: the install succeeded but every page returned 500 with "template not found". A release build in production mode, also outside the repo, served all pages. The likely cause is templates being read from disk in the first case; debug build and development mode were not tested separately.

## Watch out
Production mode refuses to install without mail settings (Brevo key or SMTP), which can block the "admin login within 10 minutes from the docs alone" goal. Not decided yet; settle it with the docker compose and install docs work.

In the code: `create_default_board` in src/bin/ainoto-install/main.rs, slug `free`; mail rule in src/bin/ainoto-install/setup.rs; issue #73.
