---
title: interrupted writes leave staging files and tests do not protect atomic replacement
status: todo
priority: '3'
assignee: null
due_date: null
labels:
- bug
- test
depends_on: []
created: 2026-12-22T19:51:40Z
updated: 2026-12-22T19:51:40Z
---

Killing a process during a write can leave a staging file beside the target. In 15 kills during writes, 7 `.tmp` files remained; no target file was corrupted in any of the 15. The test suite also lacks a test that detects the loss of atomic replacement, leaving that protection against partial writes untested.

This minor defect waits because the current fixes cover only defects that destroy text.

## Cause

In `mdstore-core` 0.6.1 at `b7351cb` on main, `write_staged` and `stage_name` in src/confined.rs create `.<name>.<pid>.<n>.tmp` in the target directory, write and sync the new content, then rename the staging file over the target. A process killed after the staged create and before the rename leaves that file behind.

No test names crash safety. Replacing the staged write with a direct write to the target failed only a symlink test; that failure does not test whether an interrupted write leaves the target intact.

## Reproduction

Interrupt a write by killing the process after it creates the staging file and before it renames the file over the target. Inspect the target directory for the remaining `.tmp` file and check the target's contents.

To check the test gap, temporarily replace the staged write with a direct write to the target and run the suite. The existing failure is confined to a symlink test.

## Acceptance

- Add a crash-safety test that fails when the staged write is replaced by a direct write. It checks that interrupting a replacement leaves the target with complete old or complete new content, never partial content.
- Document and test a policy for stale staging files, such as removal by a later write or reporting by a check.
- The staging-file policy preserves the target and does not remove files belonging to a write still in progress.
