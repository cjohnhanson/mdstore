---
title: front matter comments disappear on every edit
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

Editing a tisket issue or a zettel note drops comments from its YAML front matter. A line such as `# a comment` disappears even when the edit changes something else, so users lose annotations stored alongside the fields. Both tools lose the comment lines.

This minor defect waits because the current fixes cover only defects that destroy text.

## Cause

In `mdstore-core` 0.6.1 at `b7351cb` on main, `parse_with` in src/document.rs calls `yaml_serde::from_str` to parse the front matter into a typed value. The write serializes that value. Comments are not part of the typed value, so the serializer does not write them back.

## Reproduction

Add a `# a comment` line inside the YAML front matter of a tisket issue, then edit the issue through tisket. Inspect the file: the comment is gone. Repeat with a zettel note and an edit through zettel; the comment disappears there too.

## Acceptance

- A failing test first: parsing and writing a document after changing a field preserves its front matter comment lines.
- An edit through either tisket or zettel keeps the comments and saves the requested change.
