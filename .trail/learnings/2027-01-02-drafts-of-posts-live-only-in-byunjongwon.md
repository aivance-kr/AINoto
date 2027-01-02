---
title: Drafts of posts live only in the browser and are cleared when the server confirms the save
author: Byunjongwon
date: 2027-01-02
branch: feature/editor-autosave
cost: { minutes: 8, tokens: 95421 }
id: l-22e4c4d1
scope: repo
status: active
src: agent
touches:
  - src/app/controllers/board_write.rs
  - public/js/confirm.js
  - views/board/write.html
  - public/js/popup.js
---

## Decided
Post drafts are kept per member, board and post in the browser for 3 days. Logging out wipes every draft in that browser because of shared PCs, and secret posts are never stored.
The server tells the browser to drop a draft with a short-lived cookie sent only on a successful save, so a validation error, expired session or server error never loses text.

In the code: src/app/services/draft.rs (`release`, `release_all` for logout and account withdrawal) sets `ainoto_draft_done`; public/js/confirm.js clears (every theme must load it); public/js/post-draft.js saves and restores.

## Tried and ruled out
Clearing on submit, or guessing success from the next page's success message: both can delete the draft when the save did not happen.

## Watch out
The 3-day limit is written in both scripts and in the help text of views/board/write.html; change all three together.
