---
title: shared workspace code is duplicated and search regex limits differ between tools
status: todo
priority: '2'
assignee: null
due_date: null
labels:
- refactor
depends_on: []
created: 2026-12-22T19:51:40Z
updated: 2026-12-22T19:51:40Z
---

tisket, zettel, and almanac keep separate copies of the same workspace sync loop, so a fix in one copy does not reach the others. Search regex limits have already drifted: zettel sets size limits, while tisket builds its search matcher without them.

This issue waits for the maintainer to decide whether the shared code belongs in mdstore or stays in each tool with equal limits.

## Cause

`Workspace::sync_all` repeats the same loop in tisket src/workspace.rs:408, zettel src/workspace.rs:472, and almanac src/workspace.rs:378. Each returns `Vec<(String, Result<..>)>`, and each CLI calls it the same way.

In zettel src/repo.rs:595, search builds its regex with `.size_limit(Self::PATTERN_SIZE_LIMIT)` and `.dfa_size_limit(Self::PATTERN_SIZE_LIMIT)`. tisket's search matcher has no corresponding limits. These implementations live outside the shared mdstore library, whose crate is `mdstore-core` and import path is `mdstore`; the library baseline is 0.6.1 at `b7351cb` on main.

## Verification

Compare the three `Workspace::sync_all` implementations and their CLI callers. Then compare zettel's regex builder at the location above with tisket's search matcher construction. The sync loops match, but the regex size limits do not.

## Acceptance

- Record the maintainer's decision about where the shared code belongs and apply it to the sync loop and regex limit handling.
- tisket and zettel use equal regex and DFA size limits, with tests that cover patterns within and beyond those limits.
- Tests cover sync results in all three tools, including a workspace whose sync fails, and preserve the per-workspace results returned to the CLIs.
