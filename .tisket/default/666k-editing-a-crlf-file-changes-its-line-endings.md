---
title: editing a CRLF file changes its line endings
status: todo
priority: '3'
assignee: null
due_date: null
labels:
- bug
depends_on: []
created: 2026-12-22T19:51:40Z
updated: 2026-12-22T19:51:40Z
---

Editing a Markdown file with CRLF line endings does not preserve those endings. A tisket edit leaves a mixture of CRLF and LF, while `zettel note review --approve` converts the file to LF only. An edit thus changes the file's line endings as well as its intended content.

This minor defect waits because the current fixes cover only defects that destroy text.

## Cause

The parse and write path in src/document.rs does not preserve CRLF throughout the edit. In `mdstore-core` 0.6.1 at `b7351cb` on main, that path includes `split_fences`, `parse_with`, and the serializer.

## Reproduction

Start with a tisket issue whose file uses CRLF throughout. Edit it through tisket, then inspect the line endings: the file contains both CRLF and LF. Separately, start with a zettel note that uses CRLF and approve it with `zettel note review --approve`. Its file contains LF only afterward.

## Acceptance

- A failing test first: editing a document that uses CRLF preserves CRLF throughout the written file.
- Both the tisket edit and `zettel note review --approve` preserve CRLF while saving their intended changes.
- Editing a file that uses LF continues to produce LF throughout.
