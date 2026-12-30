---
title: "Production installs always require mail settings, and the install guide connects HTTPS before opening the installer"
author: Byunjongwon
date: 2026-12-30
branch: feature/install-guide
cost: { minutes: 14, tokens: 63001 }
id: l-75732ba3
scope: repo
status: active
replaces: l-8ea18e15
src: agent
touches:
  - docs/install.md
  - src/bin/ainoto-install/setup.rs
  - src/app/services/mailer.rs
---

## Decided
The user settled the open question: mail stays mandatory for production installs, so the guide lists it as a prerequisite.
The guide sets up the HTTPS proxy before the web installer is opened, because the installer takes the admin password and mail key; this also removes the need for an SSH tunnel.

## Tried and ruled out
Allowing a production install without mail: rejected by the user.
Rehearsing with a `.internal` domain: the Caddy packaged by Ubuntu 24.04 asks public issuers for it and fails. A `.local` domain gets a local certificate.
Rehearsing in a plain Ubuntu container: the image blocks service autostart, so remove policy-rc.d first.

## Watch out
A plain clone gets the default branch, which did not have the Docker files as of 2026-12-30. The guide only works for outsiders after dev is released to main.
The installer only checks that mail values are filled in; it does not send a test mail.
A large POST rejected for a missing CSRF token can show as 502 behind a proxy, because the app answers without reading the body. Valid uploads are fine.

In the code: docs/install.md, src/bin/ainoto-install/setup.rs, src/app/services/mailer.rs, issue #73.
