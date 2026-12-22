---
title: "Run the two AINoto database suites from separate folders when running them together, or share-image tests can fail at random"
author: Byunjongwon
date: 2026-12-22
branch: dev
id: l-be9b83ac
scope: repo
status: active
src: agent
touches:
  - src/app/services/og.rs
  - src/app/og_tests.rs
---

## Decided
Give each test run its own working folder when running the MySQL and PostgreSQL suites at the same time, because share images are written to and pruned from one folder relative to the working directory, keyed only by post number.

In the code: OG_DIR in src/app/services/og.rs (`prune`), used by src/app/og_tests.rs. Copy the tracked files to a scratch folder for the second suite.

## Tried and ruled out
Blaming the framework upgrade: the failure (307 instead of 200) appeared on the first 0.3.0 run, but the same code passed 618/618 when run alone and again in separate folders.

Command-line patch overrides to test an unreleased framework: the locked 0.2.0 was still compiled. Pin a commit in the manifest instead, and check the "Compiling aileno" line.

## Watch out
A separate build folder is not enough; the working folder must differ. The cause was inferred from the code and the passing reruns, not reproduced on purpose.
