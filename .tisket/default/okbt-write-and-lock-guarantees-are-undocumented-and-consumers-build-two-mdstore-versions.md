---
title: write and lock guarantees are undocumented, and consumers build two mdstore versions
status: todo
priority: '3'
assignee: null
due_date: null
labels: []
depends_on: []
created: 2026-12-23T10:50:57Z
updated: 2026-12-23T10:50:57Z
---

These independent follow-ups cover API documentation and dependency alignment after the write lock was added to mdstore-core, the library for stores of markdown files. Mdstore references are to main at `f88a699`.

## Write documentation omits preserved permissions

The `StoreDir::write` doc comment in `src/confined.rs:306` describes the temporary file and rename but omits permission preservation. The implementation keeps the existing regular file's permission bits in `src/confined.rs:363` and reapplies them in `src/confined.rs:382`. Document that behavior, including the exclusion of Unix setuid, setgid, and sticky bits.

## README omits the write lock

`README.md:3` introduces the storage library, but the README contains no mention of locking. Add an example using `StoreDir::lock()` from `src/confined.rs:242`. Show the guard held across the read, change, and write so another cooperating writer cannot overwrite a change based on an old read.

## Lock documentation omits directory read permission

On Unix, `lock()` opens the store root read-only in `src/confined.rs:247`. A process without read permission on that directory cannot take the lock. State this requirement in the method's doc comment.

## Diataxis pulls in an older mdstore-core

Diataxis 0.1.1 depends on mdstore-core 0.5.0. Tisket's `Cargo.lock:821` at `d04c1bb` records that dependency; `Cargo.lock:2652` and `Cargo.lock:2671` record mdstore-core 0.5.0 and 0.6.1. Almanac and zettel also build both versions. After mdstore-core 0.6.2 is published, release diataxis against the current mdstore-core so consumers can resolve one version.

## Acceptance

- The `StoreDir::write` API documentation states which existing permission bits survive replacement and which Unix special bits do not.
- The README contains a lock example that holds the guard from the read through the write.
- The `StoreDir::lock` API documentation states that locking requires read permission on the store directory on Unix.
- After mdstore-core 0.6.2 is published, a published diataxis release uses the current mdstore-core, and updating the dependencies in tisket, zettel, and almanac resolves one mdstore-core version in each.
