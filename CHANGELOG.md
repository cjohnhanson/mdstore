# Changelog

## Unreleased

### Added

- `StoreDir::lock` waits for the store's write lock and returns a
  `StoreLock` guard. Hold it while reading, changing, and writing a
  document so concurrent processes or threads do not lose each other's
  changes. The guard releases the lock when it drops and cannot move
  to another thread. Readers need no lock; each write is an atomic
  rename. The lock uses an exclusive flock on a new open of the store
  directory, so no lock file appears in the store. The operating
  system releases it when the process exits.

- `Error::LockHeld { root }` reports a second lock request from the
  thread that already holds the store's lock, instead of waiting on
  itself forever. `Error` is already `#[non_exhaustive]`, so the variant
  is additive. No existing signature changes.

### Changed

- The minimum supported Rust version is now 1.89, which stabilizes
  `std::fs::File::lock`. Consumers that declare an older `rust-version`
  in Cargo.toml must raise it to use this release.

### Fixed

- `StoreDir::write` now preserves an existing regular file's read,
  write and execute permission bits for owner, group and others.
  Previously, a write replaced the file with one using the default
  mode, typically changing `0600` to `0644` and making a private
  document readable by every account on the machine. The new file
  belongs to the writer; its setuid, setgid and sticky bits stay off,
  as with `cp`. New files and writes over symlinks use the default
  mode.
- `document::parse` now preserves indentation on the first body line.
  Previously, trimming the whole body removed that indentation,
  turning an indented code block into a paragraph on the next save.
  Parsing now removes only surrounding blank lines and trailing
  whitespace.

## 0.6.1

Version 0.6.0 never reached crates.io. In Cargo.toml, `version = "0.6"`
resolves to 0.6.1.

### Added

- The optional `tui` feature adds configurable key bindings and a
  markdown body editor. The Emacs preset includes movement, a kill
  ring, mark and region, `C-g`, `C-x` prefixes, `M-` keys, and
  incremental search. Each tool supplies its keys file path; no
  environment variable selects it. An absent file uses the default
  preset. Errors name the file and, where applicable, the section
  and key. The tool owns the terminal and event loop. The editor
  returns text to save and keep editing or to save and close.
  It can also signal cancellation without a write. The tool writes
  through its own core operation. `Editor::single_line` provides a
  one-line prompt that acts as Emacs's minibuffer.

### Security

- mdstore-core 0.6.1 raises the cap-std minimum to 4.0.3 for
  RUSTSEC-2026-0482. cap-std 4.0.2 could follow symlinks outside a
  confined store when the caller's path or symlink target ended in `/`.
  This minimum applies when consumers upgrade to mdstore-core 0.6.1.
  Consumers on 0.5.x can update cap-std with `cargo update -p cap-std`.

## 0.5.0

### Changed

- `serialize_with` refuses a comment-fenced document whose frontmatter
  closes the comment early, with `Error::CommentFenceEscape`. The error
  names the line and its text, so a caller can find the value. An HTML
  parser ends a comment on `-->` and on `--!>` alike, and both are
  refused.

  Such a value ends the comment where it sits. A renderer then shows the
  rest of the frontmatter, and the closing delimiter, as text. The
  document still round-tripped, because the parser reads a closing
  delimiter on its own line, so nothing caught it later. The comment
  fence exists so that no reader sees the frontmatter.

- The package publishes as `mdstore-core`, because `mdstore` on
  crates.io belongs to another author. The lib keeps the name consumers
  import, so a dependency reads
  `mdstore = { version = "0.5", package = "mdstore-core" }` and no source
  changes.

- `parse` and `parse_with` name the other form rather than reporting
  nothing. A document written in the fence that was not asked for gave
  `MissingFrontmatter`, the same answer as a file carrying no
  frontmatter, so a caller could not tell them apart. It now gives
  `Error::WrongFence`, which names the form found and points at
  `parse_any`.

### Added

- A document records the fence its frontmatter used, and writes it back
  the same way. `Fence` names the two forms, `parse_any` reads either,
  and `serialize_with` writes the one asked for. A store that reads a
  file with a comment fence no longer rewrites it as the other form.

## 0.4.0

This version reached `main` with no entry. The entry is written after the
fact, from the commits it carries: ea739c4 for the config path, and
b7c8454 for the book feature.

### Changed

- Each tool owns its user config path, and the three functions that read
  or write it now take the tool. `config_path`, `UserConfig::load` and
  `UserConfig::save_root` each gained a `ToolName` argument. Every caller
  changes, which is what moves the minor field: under Cargo's 0.x rules
  the minor field is the breaking slot.

  One shared config path meant two tools on one machine read each
  other's roots. `ToolName` names the owner, and each tool resolves to
  its own file.

### Added

- `ToolName`, in `src/tool.rs`, naming the tool a config belongs to.

- A store renders as a book, behind the `book` feature. `src/book.rs`
  holds the pages, their order, and the rendering.

## 0.3.6

### Changed

- A first sync writes one pack instead of a loose file per object. A
  68 MB source produced 10,395 loose files, and the slot only ever
  grew. The mirror's walk collects the closure, the pack pipeline
  recompresses it from the source odb, and the bundle writer indexes
  the stream into objects/pack. An update still writes its small delta
  loose. gix-pack and gix-odb become direct dependencies; both were
  already in the graph through gix.

  Deltas are not carried over: every object is re-encoded as a full
  base, so a history-heavy source packs larger than git would pack it
  — measured 11x on a 150-commit single-file history. Still far
  smaller than loose, which is what this replaces: 908 KB packed
  against 3,600 KB loose on that source.


## 0.3.5

### Fixed

- A relative `git:` declaration in the ROOT store resolves against
  that store. A dependency's never reaches the rewrite: the
  anchored-to-one-machine guard refuses it first, because the guard
  resolves a relative git url against the process directory and so
  sees an absolute path. That guard behaviour is pre-existing and
  wrong on its own terms; filed separately. The declared text
  reached the cache untouched, so
  `git: ../up` in two roots keyed one slot, the second root read the
  first root's mirror, and the fetch resolved the path against the
  process cwd. The walk resolves it once, after the location guards,
  and locate, identity and a consumer's sync all see one absolute
  path.
- A staging directory from a create that died is swept before the
  next create. The sweep ran only when the slot already existed, so a
  create that never completed left its `<slot>.tmp-<pid>` forever.
  Only a sibling of THIS slot, older than an hour, goes. The age is a
  weaker signal than it looks: a write under objects/ does not move
  the staging root's mtime, so a create running over an hour looks
  stale to a concurrent peer of the same slot. The damage is bounded
  to one failed rename, because the rename is the only publish. The
  issue proposed a pid-liveness check; `nix` is already a dependency
  and would need one more feature, but it does not exist on Windows,
  which is why age was chosen.
- An `@` in a local path is not scp syntax. `canonical_url` read any
  scheme-less `@` as `user@host`, so `/x/at1/x@1` and `/x/at2/y@1`
  both keyed the cache slot as `1`, and the lowercasing merged local
  repositories that differ by case. scp form now requires a user name
  with no slash and a colon after the @. That is close to git's rule
  and not identical: git takes the first colon before the first slash,
  so `up@2/kb:x` is local to git and folds here. Reachable only
  outside the graph walk, which resolves such text to an absolute path
  first. A cache slot keyed under the old rule for
  such a path gets a new key and re-clones on the next sync; the old
  slot stays on disk, because no cache GC exists.


## 0.3.4

### Fixed

- `sync_source` verifies the declared pin. A fetch that moved bytes
  reported synced with a rev the source does not hold, and the pin
  failed later, on read, as a gix-internal message. sync now says
  `pin <rev> not found in <url>`, and a source with no commits is said
  plainly instead of surfacing `could not peel HEAD`.

## 0.3.3

### Changed

- A store-relative name never contains `..`, and every `StoreDir`
  operation refuses one, uniformly, before the operating system is
  asked. The answers disagreed: `read` followed `docs/../docs`, `scan`
  refused `docs/../absent` and accepted `docs/../docs`, and
  `dir_is_empty` answered through the climb. A lexical refusal carries
  the same shape as a cap-std escape, so
  `Error::refused_by_confinement` covers both. No consumer builds a
  name with `..`; one that did was relying on unspecified behaviour.
- `Scan.skipped` documents that its paths are store-relative, a break
  that happened in 0.3.0 beside `ScanEntry.path` and was logged for
  one field and not the other.

## 0.3.2

### Changed

- `Error` is `#[non_exhaustive]`. A variant added to an exhaustive
  public enum is a major change, and this release adds one. Every
  consumer already matched with a wildcard arm; the attribute makes the
  compiler require it. A consumer matching exhaustively without a
  wildcard would not compile against 0.3.2, and none exists.

### Added

- `Error::StorePath { rel, root, source }`, carrying the io error a
  store path operation failed with. `InvalidStore` had a formatted
  string in its place.
- `Error::refused_by_confinement` and `Error::io_kind`. A consumer must
  tell a refusal from a fault: a directory the store refuses holds no
  documents, and a directory it cannot read is a fault that must not
  read as empty. cap-std reports both as PermissionDenied, and the
  errno is what separates them, so the error now carries it.

## 0.3.1

### Added

- `StoreDir::rename`, `StoreDir::remove_dir` and `StoreDir::dir_is_empty`.
  A consumer that moves a document between directories of one store had
  no confined way to do it, so it fell back to `std::fs` on a path it
  built. Both ends of a rename go through the handle. A rename replaces
  an existing destination, and moves a directory as well as a file.

  Additive, so the patch field moves. Under Cargo's 0.x rules the minor
  field is the breaking slot, and a bump there would make every consumer
  pinned at 0.3 edit a manifest for a change that only adds.

## 0.3.0

Breaking. A store now reads and writes through a capability handle, so
a path that leaves the store is refused. A caller cannot forget a
check, because there is no check to forget. See the `confined` module
for what each platform gives.

### Breaking changes

- `StoreContent::Dir` carries a `confined::StoreDir` in place of a
  `PathBuf`. Code that matched the variant for its path calls
  `StoreContent::dir()`, which still answers `Option<&Path>`.
- `ScanEntry.path` is relative to the store root. It was absolute. A
  consumer that passed it to `std::fs` reached the right file only
  while the store was the process's own directory tree.
- `store::read_document`, `store::write_document`,
  `store::is_regular_file` and `store::scan_documents` are gone. They
  built a path by joining and had no bound, so a caller that passed
  `../outside/secret.md` read it. `confined::StoreDir` replaces all
  four: `read`, `write`, `is_document`, `scan`. `store::document_dir`
  stays, and resolves the root a handle opens on.

### Fixes

- A write no longer removes a staging file it did not create. The
  error path destroyed another writer's staged content.
- A scan of a climbing path is refused. A missing leading directory
  made the operating system answer NotFound before it evaluated the
  climb, and the arm for a store with no document directory yet
  swallowed the refusal.
- A store holds one open handle. Re-opening the root per operation
  resolved it through ambient authority every time, so a root swapped
  between two calls was followed. Holding it also makes a scan of 500
  documents one root open rather than 501.
