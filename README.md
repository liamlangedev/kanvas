![kanvas — A spatial canvas for thinking, linking, and recall.](assets/kanvas.png)

<p align="center">
  <img src="https://img.shields.io/badge/status-frozen%20development%20snapshot-6d5dfc?style=flat-square" alt="Frozen development snapshot">
  <img src="https://img.shields.io/badge/rust-2024%20workspace-dea584?style=flat-square&logo=rust&logoColor=white" alt="Rust workspace">
  <img src="https://img.shields.io/badge/license-MIT-2ea44f?style=flat-square" alt="MIT license">
  <img src="https://img.shields.io/badge/network-local--first-111827?style=flat-square" alt="Local first">
</p>

> **Frozen snapshot.** Development has stopped. This is the last working tree, published as a single commit for study and reuse. No releases or support are planned.

[![Watch kanvas: the canvas in motion, from selecting an orbital system to reviewing a graph region.](assets/canvas-demo.gif)](assets/e-ring-canvas.png)

<p align="center"><a href="assets/e-ring-canvas.png">Full-resolution canvas</a> · <a href="#visual-tour">Visual tour</a> · <a href="#quick-start">Quick start</a> · <a href="#architecture">Architecture</a></p>

## Visual tour

### Map a question

How long is a year on each planet? Start with a question, group planets by composition, then follow every branch to its orbital period. These square notes and right-angle edges use the same Gruvbox colors as the renderer.

[![The eight planets arranged in three groups. Squared, orthogonal links connect each orbital period to the original question.](assets/orbits.png)](assets/orbits.png)

### Every relation has its own edge

The graph supports ten real predicates. Their arrows, markers and colors come from the renderer’s relation styles.

[![Ten relationship diagrams show each implemented edge predicate with its direction, marker, and Gruvbox color.](assets/relations.png)](assets/relations.png)

### Nine note roles

Role names are persisted in each canvas note. Frame colors match the actual role palette.

[![Nine squared Gruvbox notes show the supported roles: statement, question, axiom, action, definition, code, evidence, goal and decision.](assets/roles.png)](assets/roles.png)

### Two card types, four review ratings

Region cards have two display forms; question cards connect a question note to an answer note. `Again`, `Hard`, `Good` and `Easy` are FSRS review ratings, not separate card types.

[![Squared Gruvbox diagrams show region and question cards, both region display modes and their actual note links.](assets/cards.png)](assets/cards.png)

[![FSRS rating choices Again, Hard, Good and Easy with their recall meaning.](assets/ratings.png)](assets/ratings.png)

The canvas and review screenshots are captures of the Rust desktop app. Other panels are hand-built illustrations of the relations, note roles and review-card behavior implemented in this snapshot. All examples use original, nonpersonal data. The interface in the app captures is German; the overview panels are English. The sample databases are not included.

## What kanvas is

kanvas is a local desktop workspace for spatial notes:

- notes live on a zoomable canvas instead of a linear list;
- relations make connections visible and editable;
- SQLite stores the graph, workspaces, placements, events, and full-text index;
- a separate FSRS-based card layer turns selected graph regions into recall sessions;
- Rhai workflows can create structured operations without putting an AI in the write path;
- imported images can appear as canvas objects;
- the renderer is built around batched GPU drawing and spatial culling for large scenes;
- an optional JSON-lines UNIX-socket protocol accepts strokes from an external stenography daemon.

The design goal was a loop between **wide thinking** (placing, moving, and connecting ideas) and **dense recall** (reconstructing selected relations from memory). The application stays local and does not require an online service or an AI provider.

## Architecture

![kanvas architecture](assets/kanvas-architecture.svg)

This public repository contains the last development snapshot, as a Rust workspace with four implementation crates:

| Crate | Role |
| --- | --- |
| `thoughtloom-core` | SQLite graph access, models, canvas session, spatial grid, mutations, undo, search, and workflow execution |
| `thoughtloom-kartei` | Learning database, FSRS-6 scheduling, card sets, and live resolution against the graph |
| `thoughtloom-input` | JSON-lines input contract over a UNIX socket |
| `thoughtloom-render` | `winit` window, `wgpu` renderer, text, images, canvas interaction, command line, and card UI |

Kanvas is the public project name. Frozen Rust crate names and the executable keep their implementation names.

## Current capabilities

### Canvas and graph

- workspaces with a persistent camera pose;
- typed notes, roles, relations, and directed edges;
- move, resize, edit, create, connect, copy, cut, paste, and delete operations;
- undo and redo through the canvas session;
- rectangular selection and hit testing through a spatial grid;
- camera pan, cursor-centered zoom, fit-to-content, and bookmarks;
- SQLite FTS5 search with results mapped back to canvas positions.

### Learning layer

- a separate learning database so graph content and review state do not share a write path;
- FSRS-6 scheduling with grades and review history;
- manually defined card prompts and sets;
- cards that resolve live against graph nodes and visible relations;
- a canvas-oriented card view instead of a forced front/back note format.

### Workflows and media

- Rhai workflow scripts bundled as examples;
- workflow persistence beside the store;
- image import by content hash;
- GPU-backed display for supported raster formats;
- explicit mutation and writer boundaries so UI state is not silently written through a second database path.

### Performance direction

The renderer keeps scene data in flat instance lists, uses a spatial grid for culling and hit testing, and renders through batched GPU passes. The repository includes a synthetic scene mode for testing large node counts without a user database.

## Quick start

### Requirements

- Rust stable with Cargo;
- a desktop environment supported by `winit` and a graphics backend supported by `wgpu`;
- Linux users need the normal windowing and input libraries for their chosen desktop session;
- optional: a compatible external input daemon if the stenography socket is used.

The snapshot was developed on Linux. Windows and macOS support were not validated before development stopped.

### Build and run

```bash
cargo test --manifest-path rust/Cargo.toml --workspace
cargo build --manifest-path rust/Cargo.toml --release
./thoughtloom --synthetic 20
```

`./thoughtloom` is the frozen snapshot’s existing local launcher. The Rust workspace, crates, and binary keep their implementation names.

```bash
./thoughtloom --store /path/to/store.sqlite3
```

The root wrapper builds the current checkout before launching the renderer. The default data directory is local to the checkout and is ignored by Git. Do not put personal databases or imported media into a commit.

Useful command-line probes:

```bash
./thoughtloom --help
./thoughtloom --list-workspaces
./thoughtloom --search "some phrase"
```

### Optional stenography input

The renderer does not own a keyboard device. An external daemon can send one JSON object per line through `$XDG_RUNTIME_DIR/thoughtloom-input.sock`:

```json
{"t":"stroke","keys":["K-","W-"]}
```

Use `--input-socket PATH` to override the socket. The protocol is optional; the canvas works without it. The original development setup used a separate Lapwing-based daemon and an X11-specific focus handoff. That integration is documented in [`docs/STENO-ANBINDUNG.md`](docs/STENO-ANBINDUNG.md), but it is not bundled here.

## Data model

Relative to the renderer's working directory, the default local data directory contains two SQLite databases and optional media:

```text
.thoughtloom-data/
├── store.sqlite3       graph, objects, relations, placements, search index
├── kartei.sqlite3      cards, sets, scheduling, review history
├── store.workflows.json
└── media/              imported files addressed by SHA-256
```

The graph reader uses a read-only database connection. Mutations are collected by the canvas session and applied by one writer in a transaction. This separation was a deliberate consistency boundary in the snapshot.

## Repository map

```text
kanvas/
├── rust/
│   ├── thoughtloom-core/       graph and canvas kernel
│   ├── thoughtloom-kartei/     recall and FSRS
│   ├── thoughtloom-input/      socket protocol
│   └── thoughtloom-render/     desktop application
├── workflows/              example Rhai workflows
├── tools/                  documentation and headless smoke checks
├── docs/                   integration notes
├── ARCHITEKTUR.md          detailed internal architecture
└── CODEMAP.md              source orientation
```

<p><img src="assets/kanvas-mark.svg" width="36" alt="Kanvas mark"></p>
For a closer look, see the [architecture notes](ARCHITEKTUR.md) and [source map](CODEMAP.md) (both in German).

## Known limitations

This is a development state, not a polished distribution:

- no packaged installers or signed binaries;
- no supported release matrix for operating systems or GPU drivers;
- the external stenography daemon is not included;
- the input integration was designed around a Linux/X11 workflow and needs platform work for broader portability;
- SVG was intentionally not part of the image import path;
- image support must be checked against the enabled decoder features in `rust/thoughtloom-render/Cargo.toml`;
- the real UI was only validated in the original development environment;
- the project has no active maintainer commitment.

These are boundaries of the snapshot, not a roadmap.

## Why publish a frozen snapshot?

The private development history included planning notes, local integration assumptions, and intermediate work. This public repository starts with one clean commit so the implementation is inspectable without publishing that private history or local environment.

The original private repositories remain unchanged. The public history begins with this snapshot.

## Contributing and reuse

Pull requests and forks are welcome for study or independent continuation, but there is no active upstream development process. If you continue the code, start by checking the store contract, the writer boundary, the renderer input path, and the platform assumptions in the architecture documents.

Please avoid committing:

- local SQLite stores or imported media;
- editor settings and agent instructions;
- absolute home-directory paths;
- credentials, tokens, or private keys;
- generated `target/` output.

## License

Released under the MIT License. See [`LICENSE`](LICENSE).

The published repository is a cleaned snapshot of private development work. It carries no warranty and no promise of compatibility with other projects.
