<!-- metadata
title: "Quickstart"
description: "Create a Rust project, parse a YAML-frontmatter markdown file with mdstore, and serialize changes back."
type: tutorial
-->

# Quickstart

`mdstore` is a Rust library for stores of YAML-frontmatter markdown documents. Its document half parses and serializes one file, and its store half composes many stores into one graph. This tutorial uses the document half. You will parse a markdown file, add a tag, and write the file back.

## Install

Create a Cargo project in `hello`. Add `mdstore-core` and `serde` as dependencies:

```sh
cargo new hello
cd hello
cargo add mdstore-core --rename mdstore
cargo add serde --features derive
```

The crate is `mdstore-core` and the import path is `mdstore`. On crates.io, `mdstore` belongs to an unrelated project.

## Create a document

In the `hello` directory, create `note.md`:

```markdown {filename="note.md"}
---
title: Hello
tags: [a, b]
---

body text
```

## Parse and serialize the document

Replace `src/main.rs`:

```rust {filename="src/main.rs"}
use mdstore::{parse, serialize, Document};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct Note {
    title: String,
    tags: Vec<String>,
}

fn main() -> mdstore::Result<()> {
    let raw = std::fs::read_to_string("note.md")?;
    let mut doc: Document<Note> = parse(&raw)?;
    println!("{} {:?}", doc.frontmatter.title, doc.frontmatter.tags);

    doc.frontmatter.tags.push("read".to_string());
    std::fs::write("note.md", serialize(&doc)?)?;
    Ok(())
}
```

`Document<T>` holds typed frontmatter and a string body. The frontmatter type is any `Serialize + DeserializeOwned`. `parse` reads the YAML between the `---` fences, and `serialize` writes the canonical form back.

## Run the program

Run the program twice. Inspect `note.md` between runs:

```console
$ cargo run --quiet
Hello ["a", "b"]

$ cat note.md
---
title: Hello
tags:
- a
- b
- read
---

body text

$ cargo run --quiet
Hello ["a", "b", "read"]

```

The first run prints the parsed frontmatter, appends `"read"` to `tags`, and writes `note.md` back in canonical form. `cat note.md` shows the updated frontmatter with `body text` unchanged. The second run reads the rewritten file and prints all three tags.

## Next steps

- [Provenance](../README.md#provenance): record who wrote each part of a body
- [Stores and composition](../README.md#stores-and-composition): compose stores into one link graph
- [Selectors and slugs](../README.md#selectors-and-slugs)
- [API docs](https://docs.rs/mdstore-core)

