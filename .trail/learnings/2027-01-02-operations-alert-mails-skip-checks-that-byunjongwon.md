---
title: "Operations alert mails skip checks that could not be read, and the first check only sets a baseline"
author: Byunjongwon
date: 2027-01-02
branch: feature/ops-health-alert
cost: { minutes: 5, tokens: 96618 }
id: l-5d37a11d
scope: repo
status: active
src: agent
touches:
  - src/app/services/ops_health.rs
  - src/main.rs
  - src/app/jobs/send_mail.rs
---

## Decided
An alert mail goes out only when a check is known to go from normal to warning. "Could not read" is shown as a warning on the dashboard but leaves the saved state alone, so a brief lookup failure never mails and never causes a second mail while a warning continues.
The first result for each check is saved without mailing, because a fresh install always starts with "no backup yet".
The state is changed before the mail is queued: a crash in between loses that mail rather than sending it twice, same as the post webhook.
In the code: `newly_warned` in src/app/services/ops_alert.rs, table `ops_health_states`, settings `OPS_ALERT_EMAIL` and `OPS_ALERT`.
## Watch out
A check that stays unreadable forever (e.g. the server cannot reach its own public address) is never mailed; it is only visible on the dashboard.
Saved state is keyed by the check's display name, so renaming a check resets its baseline.
