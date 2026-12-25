# mdstore

A library for stores of YAML-frontmatter markdown documents. It is the
storage layer under [tisket](https://github.com/cjohnhanson/tisket),
[zettel](https://github.com/cjohnhanson/zettel), and
[almanac](https://github.com/cjohnhanson/almanac). Use it when you want
structured data in markdown files in git, and you do not want to write
the frontmatter parser, the link graph, or the composition rules again.

The crate has two halves. The document half parses and serializes one
file. The store half composes many stores into one graph you can read
from a single vantage point.

## Install

```sh
cargo add mdstore-core --rename mdstore
```

Or in `Cargo.toml`:

```toml
[dependencies]
mdstore = { version = "0.6", package = "mdstore-core" }
serde = { version = "1", features = ["derive"] }
```

The crate is `mdstore-core` and the import path is `mdstore`.
`mdstore` on crates.io belongs to an unrelated project, and a registry
name is first-come and permanent, so this crate took a qualified one.
`[lib] name` keeps the import path, so every `use mdstore::…` reads the
same and only the dependency line carries the registry name.

See the [quickstart](docs/quickstart.md) to parse a markdown file and serialize changes back.

## Documents

`Document<T>` holds typed frontmatter and a string body. The
frontmatter type is any `Serialize + DeserializeOwned`. `parse` reads
the YAML between the `---` fences. `serialize` writes the canonical
form back.

```rust
use mdstore::{parse, serialize, Document};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct Note {
    title: String,
    tags: Vec<String>,
}

fn main() -> mdstore::Result<()> {
    let raw = "---\ntitle: Hello\ntags: [a, b]\n---\n\nbody text";
    let doc: Document<Note> = parse(raw)?;
    println!("{} {:?}", doc.frontmatter.title, doc.body);

    let out: String = serialize(&doc)?;
    let _: Document<Note> = parse(&out)?;
    Ok(())
}
```

## Provenance

The `provenance` module records who wrote each part of a body. A span
carries an origin: `human`, `agent`, or `citation`. A missing origin
means `unknown`, and nothing promotes it to `human`.

The markers are HTML comments, so any markdown reader ignores them:

```markdown
<!-- prov agent:summary -->
The trial enrolled 214 patients across nine sites.
<!-- /prov -->
```

`parse_spans` reads a body into spans. `render_spans` writes them back.
`ends_open` reports a body with a marker that no `/prov` closes.

## Stores and composition

A store is a directory with a `stores.yml` file. That file declares the
other stores this one may link into, under local aliases. A store sees
only the stores it declares, and the stores those declare in turn. This
makes a directed graph, and a cycle is allowed.

```yaml
format: 2
shared: false
stores:
  - alias: method
    git: https://github.com/example/method-notes
    rev: main
  - alias: archive
    path: ../archive
```

A declaration carries one source: `path`, `git` with an optional `rev`,
or `blob`. Set `shared: true` when other people clone the store.
`StoresConfig::unshareable` then reports a dependency path that only
resolves on the declaring machine.

`StoreGraph::open` walks that declaration into a closure of members.
A store's identity is its resolved source, not a name it gives itself,
so one store reached two ways stays one member and a cycle terminates.
An alias resolves through the alias table of the store that holds the
referring document, never through the vantage store's table.

`Snapshot::load` reads every document in the closure once and builds
the link graph over them. It answers `forward`, `backlinks`,
`neighborhood`, `orphans`, and `missing`.

## The user layer

`~/.config/<tool>/config.yml` holds one key, `root_store`: the user's
private store, the fallback vantage for a read that finds no store at
or above its working directory. A write never falls back.

Each consumer owns its file, named by the tool the user runs. A user
configures tisket, zettel, or almanac, and never this library, so this
library's name stays out of the config directory. Parsing, the format
gate, and the atomic write live here, and the caller supplies its name.

For `config.yml` the path shape is fixed and the home directory comes
from the passwd database, never `$HOME` or `XDG_CONFIG_HOME`: every
environment channel is repo-settable (direnv, mise), and this file names
where a write can land. Consumers expose the resolution as one rule
through `mdstore::resolve` and set the file with their `store root`
subcommand.

`registry.yml` sits in the same per-tool directory, and its resolution
is weaker: `MDSTORE_REGISTRY` names it outright, and `XDG_CONFIG_HOME`
or `$HOME` supply the base. A repo can therefore set which registry
answers, and the registry decides which content a declared URL
resolves to. Tightening that to the rule above is open work.

## Sources

A member store can be local or remote:

- `path` — a directory on this machine.
- `git` — a bare clone in a per-URL cache slot, read at each consumer's
  declared rev through git objects. Two consumers that pin different
  revisions share one fetch, and neither overwrites the other. Only an
  explicit sync reaches the network. All of it runs in-process on gix:
  https and git:// over gix's own transports, and a local repository by
  reading its object database. No git process runs. An ssh URL is
  refused, because gix would spawn ssh for it; declare https.
- `blob` — an https prefix that publishes an `index.txt`, synced into a
  cache directory by plain GET. No vendor CLI runs; `s3://` and `gs://`
  are refused.

The `registry` module holds local overrides. An override changes where
a dependency resolves. It never changes what a store declares.

A remote store is third-party content. `StoreGraph` marks a member
remote transitively, and it refuses a local path that a remote member
declares.

## Selectors and slugs

`Selector::parse` reads a `key:value` filter, and `matches_all` applies
a set of them to one item.

For stable file names beside human-readable ones:

- `slugify("Fix the Widget!")` returns `"fix-the-widget"`
- `generate_prefix(&existing)` returns a 4-character id such as `"ab12"`, avoiding the ids already in `existing`
- `extract_prefix("ab12-fix-the-widget")` returns `Some(("ab12", "fix-the-widget"))`
- `has_prefix("ab12-fix-the-widget")` returns `true`

## Serving over MCP

The `mcp` feature carries the pieces the three tools share when they
serve a store to a Model Context Protocol client: the surface
configuration, the access mode, the document URI form, and the content
digest.

```toml
mdstore = { version = "0.6", package = "mdstore-core", features = ["mcp"] }
```

The feature is off by default, so a consumer that builds only a CLI
does not pull in the server stack.

## Terminal UI

The optional `tui` feature provides key bindings and a markdown body
editor in `mdstore::tui`. The tool owns the terminal and event loop.
It is off by default so CLIs and MCP servers do not compile the
terminal stack.

```toml
mdstore = { version = "0.6", package = "mdstore-core", features = ["tui"] }
```

`keymap::keys_path(tool)` gives `~/.config/<tool>/keys.yml`. The file
overrides the `default` or `emacs` preset. An absent file uses `default`.
Keys use Emacs notation, with one space between keys in a sequence.

```yaml
format: 1
preset: emacs
editor:
  "M-y": unbound       # remove yank-pop
  "C-c C-s": save-buffer
list:
  "C-x C-c": quit
```

Other sections and their commands, such as `list` and `quit`, belong to
the tool. A tool refuses a section it does not read. Commands in the
`editor` section use `EditAction::name`, mostly Emacs command names.
An unknown command is refused with the valid names. Binding a preset
prefix, such as `C-c` in the Emacs preset, replaces all preset bindings
under it. A user key that extends a preset key drops that preset
binding. For example, binding `C-c C-s` in the default preset drops
`C-c` (`kill-ring-save`).

Load the file and build an editor on `body: &str`:

```rust
use mdstore::tui::{editor, keymap, Editor, KeysFile};
let tool = mdstore::ToolName::new("notes").unwrap();
let path = keymap::keys_path(tool).ok_or("no home directory")?;
let file = KeysFile::load(&path)?;
file.check_sections(&["editor", "list"])?;
let keymap = file.keymap(&editor::SECTION)?;
let mut editor = Editor::new(body, keymap);
```

`Editor::handle` returns `Outcome::Save(text)` for `save-buffer`
(`C-x C-s` in the Emacs preset, `C-s` in the default one): the tool
writes, calls `Editor::saved()`, and keeps editing.
`Outcome::Finish(text)` asks the tool to write and close
(`with-editor-finish`, `C-c C-c` or `C-x #` in the Emacs preset).
`Outcome::Cancel` closes without writing. Before either write, the tool
compares the document's body on disk with `Editor::original()` and
refuses if it changed. Writes go through the tool's own core operation.
A refused write keeps the editor open.
`saved()` sets the comparison baseline to `text()`, which uses `\n` and
ends nonempty bodies with exactly one newline. To avoid false
conflicts, write `text()` unchanged or apply the same normalisation to
the body before comparing.

`&Editor` is a ratatui widget. A body editor draws text above an echo
line for a pending prefix, search, discard question, or message.
`Editor::handle` takes a `KeyEvent` from `ratatui_crossterm::crossterm`.
With unsaved body changes, `kill-buffer` asks "Discard changes? (y or n)"
before returning `Outcome::Cancel`. `Editor::single_line` provides a
one-line prompt that acts as Emacs's minibuffer. `RET` and save return
`Outcome::Finish`; keyboard-quit and kill-buffer cancel without asking.
Search does nothing. A prompt draws only its text. The tool draws
`Editor::echo()` beside the prompt to show pending prefixes or messages.

## Related

- [tisket](https://github.com/cjohnhanson/tisket) — issue tracker. Markdown issues with YAML frontmatter, in the repository
- [zettel](https://github.com/cjohnhanson/zettel) — zettelkasten notes for a repository
- [almanac](https://github.com/cjohnhanson/almanac) — agent skill index, over pluggable sources
- [gaff](https://github.com/cjohnhanson/gaff) — context-lifecycle handler for coding agents
- [missouri](https://github.com/cjohnhanson/missouri) — end-to-end tests as directed graphs of filesystem states

tisket, zettel, and almanac store their documents with mdstore.

## License

MIT.
