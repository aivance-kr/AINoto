---
title: Desk builds fail when a bundled Rust library has no licence text
author: Byunjongwon
date: 2026-12-31
branch: feature/desk-rust-licenses
cost: { minutes: 5, tokens: 80835 }
id: l-f4af0e99
scope: repo
status: active
src: agent
touches:
  - desktop/scripts/rust-licenses.py
  - desktop/scripts/collect-sidecars.py
---

## Decided
- The installer's Rust licence notices are generated at build time by a small script of our own, and the build stops if a library ships no licence text or uses a licence nobody has reviewed. Notices cannot go stale, and the gap shows up in ordinary CI instead of at release time.
- The library list is always computed for Windows x64, whatever machine runs it, because that is the only thing we ship.

## Tried and ruled out
- Following the build machine's own platform: on macOS it failed on 18 Mac-only libraries that never reach the installer.
- A dedicated licence tool (cargo-about): only a handful of libraries lacked a text, so another pinned tool in CI was not worth it.

## Watch out
- This closes the gap noted in the earlier Desk release learning, which says the Rust notices are missing.
- If the server's bundled features change, change them in the licence script too, or the list will not match the binaries.

In the code: `desktop/scripts/rust-licenses.py` (`BUILDS`, `KNOWN`, `SAME_AS`, `TARGET`), `desktop/app/licenses/crates/`, called from `desktop/scripts/collect-sidecars.py`.
