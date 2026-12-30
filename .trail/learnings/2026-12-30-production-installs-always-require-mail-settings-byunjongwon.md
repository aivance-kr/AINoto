---
title: "Production installs always require mail settings, and the install guide connects HTTPS before opening the installer"
author: Byunjongwon
date: 2026-12-30
branch: feature/install-guide
cost: { minutes: 4, tokens: 93137 }
id: l-8ea18e15
scope: repo
status: active
src: agent
touches:
  - docs/install.md
  - src/bin/ainoto-install/setup.rs
  - README.md
  - src/bin/ainoto-install/form.html
  - docs/book/src/deploy/deployment-ainoto.md
  - deploy/ainoto.apache.conf
  - src/bin/ainoto-install/main.rs
---

## Decided
The user settled the open question: mail stays mandatory for production installs, so mail is listed as a prerequisite in the guide instead of being made optional.
The guide sets up the HTTPS proxy before the web installer is opened, because the installer takes the admin password and mail key; this also removes the need for an SSH tunnel.

## Tried and ruled out
Allowing a production install without mail: rejected by the user.

## Watch out
A plain clone gets the default branch, which did not have the Docker files as of 2026-12-30. The guide only works for outsiders after dev is released to main.
The installer only checks that mail values are filled in; it does not send a test mail.

In the code: docs/install.md, mail rule in src/bin/ainoto-install/setup.rs, issue #73. To rehearse without public DNS, use a `.internal` domain: Caddy issues its own certificate for it.
