<p align="center">
  <img src="assets/hero.png" alt="kanvas: a spatial canvas for thinking, linking and recall" width="100%">
</p>

<p align="center">
  <img src="https://img.shields.io/badge/rust-stable-dea584?style=flat-square&logo=rust&logoColor=white" alt="Rust stable">
  <img src="https://img.shields.io/badge/gpu-wgpu-83a598?style=flat-square" alt="wgpu">
  <img src="https://img.shields.io/badge/storage-SQLite-fabd2f?style=flat-square&logo=sqlite&logoColor=white" alt="SQLite">
  <img src="https://img.shields.io/badge/recall-FSRS--6-8ec07c?style=flat-square" alt="FSRS-6">
  <img src="https://img.shields.io/badge/license-MIT-b8bb26?style=flat-square" alt="MIT license">
  <img src="https://img.shields.io/badge/status-frozen-a89984?style=flat-square" alt="Frozen">
</p>

<p align="center">
  <b>Think wide on an infinite canvas. Recall dense from the same graph.</b><br>
  A local-first desktop app in Rust: notes on a GPU-rendered canvas, typed relations between them,<br>
  and spaced repetition that quizzes you on regions of your own graph.
</p>

<p align="center">
  <a href="#-see-it-move">Demo</a> ·
  <a href="#-features">Features</a> ·
  <a href="#-the-visual-language">Visual language</a> ·
  <a href="#-quick-start">Quick start</a> ·
  <a href="#-architecture">Architecture</a>
</p>

---

## 🎬 See it move

<p align="center">
  <a href="assets/e-ring-canvas.png"><img src="assets/canvas-demo.gif" alt="kanvas in motion: navigating a canvas about Saturn, its moons and its rings" width="100%"></a>
</p>

<p align="center"><sub>Real capture of the Rust desktop app. Click for the full-resolution canvas. The UI labels are German.</sub></p>

Most note apps force your thinking into a list or a tree. kanvas gives every thought a place in space, lets you say *how* two thoughts relate, and then turns any region of that map into a flashcard. Building the map and learning it happen in the same place.

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 🗺️ Canvas
- Zoomable, pannable workspaces with a persistent camera
- Notes with **9 roles** and **10 typed relations**
- Move, resize, connect, copy, cut, paste and undo everything
- Rectangle selection and hit testing via a spatial grid
- Bookmarks, fit-to-content, cursor-centred zoom
- Images as first-class canvas objects

</td>
<td width="50%" valign="top">

### 🧠 Recall
- Separate learning database, never mixed with the graph
- **FSRS-6** scheduling with full review history
- **Region cards**: hide part of the map and rebuild it from memory
- **Question cards**: a question note linked to its answer note
- Cards resolve *live*: edit the graph and the card follows

</td>
</tr>
<tr>
<td width="50%" valign="top">

### ⚡ Engine
- `wgpu` renderer with batched instance draws
- Spatial culling, so only what's on screen gets drawn
- Glyph atlas for text, GPU textures for images
- Synthetic scene mode for stress-testing huge graphs

</td>
<td width="50%" valign="top">

### 🔒 Local-first
- Everything lives in SQLite files next to the app
- FTS5 full-text search mapped back to canvas positions
- Rhai workflows for structured edits, no AI in the write path
- No account, no server, no telemetry

</td>
</tr>
</table>

## 📸 Recall, in the real app

Select a region and make it a card. kanvas hides the answer note, you reconstruct it in your head, reveal it and rate yourself.

<table>
<tr>
<td width="50%"><img src="assets/e-ring-question.png" alt="Card prompt: the answer note is hidden as an empty block"></td>
<td width="50%"><img src="assets/e-ring-answer.png" alt="Card revealed: the note reads 'The E ring: some ice grains escape the moon and orbit Saturn instead.'"></td>
</tr>
<tr>
<td align="center"><sub><b>Prompt</b>: the note is covered</sub></td>
<td align="center"><sub><b>Revealed</b>: rate it Again, Hard, Good or Easy</sub></td>
</tr>
</table>

## 🎨 The visual language

### Every edge says what it means

Relations are not just lines. Each predicate has its own colour, marker and direction, ported 1:1 from the renderer's edge table (`kanvas-render/src/edges.rs`), so you can read a canvas without hovering anything.

<p align="center"><img src="assets/relations.png" alt="The ten edge predicates: child, part of, alternative, relates, causes, pipeline, because, example, conflicts, replaces" width="100%"></p>

### Nine roles for notes

A question looks different from an axiom, and a decision looks different from a piece of evidence. Background and frame colours come straight from `kanvas-render/src/color.rs`.

<p align="center"><img src="assets/roles.png" alt="The nine note roles: statement, question, axiom, action, definition, code, evidence, goal, decision" width="100%"></p>

### A canvas in practice

One question, three groups, eight answers, all linked with `sys:child`:

<p align="center"><img src="assets/orbits.png" alt="Example canvas: how long is a year on each planet, grouped into rocky planets, gas giants and ice giants" width="100%"></p>

### From map to memory

<p align="center"><img src="assets/recall.png" alt="Region cards in kontext and gegend form, question cards, and the four FSRS ratings" width="100%"></p>

## 🚀 Quick start

**Requirements:** stable Rust with Cargo, and a desktop supported by `winit` and `wgpu`. Developed on Linux. Windows and macOS were never tested.

```bash
git clone https://github.com/liamlangedev/kanvas
cd kanvas

# run the test suite
cargo test --manifest-path rust/Cargo.toml --workspace

# launch with a synthetic scene (no database needed)
./kanvas --synthetic 20

# or open your own store
./kanvas --store /path/to/store.sqlite3
```

`./kanvas` is a small wrapper that builds the current checkout in release mode before launching, so you never run a stale binary.

```bash
./kanvas --help               # all options
./kanvas --list-workspaces    # what's in the store
./kanvas --search "phrase"    # full-text search from the shell
```

<details>
<summary><b>Where does my data go?</b></summary>

<br>

By default everything lives next to the checkout (and is ignored by Git):

```text
.kanvas-data/
├── store.sqlite3          graph, objects, relations, placements, search index
├── kartei.sqlite3         cards, sets, scheduling, review history
├── store.workflows.json   persisted workflows
└── media/                 imported files, named by SHA-256
```

The graph is read through a read-only connection. All edits are collected by the canvas session and applied by a single writer in one transaction.

</details>

<details>
<summary><b>Optional: stenography input</b></summary>

<br>

kanvas can take chord strokes from an external stenography daemon, one JSON object per line over a UNIX socket at `$XDG_RUNTIME_DIR/kanvas-input.sock`:

```json
{"t":"stroke","keys":["K-","W-"]}
```

Override the path with `--input-socket PATH`. The canvas works fine without it. The original setup used a Lapwing-based daemon and an X11-specific focus handoff, which is documented in [`docs/STENO-ANBINDUNG.md`](docs/STENO-ANBINDUNG.md) but not bundled.

</details>

## 🏗️ Architecture

<p align="center"><img src="assets/architecture.png" alt="Architecture: kanvas-render on top of kanvas-core, kanvas-kartei and kanvas-input" width="100%"></p>

| Crate | What it does |
| --- | --- |
| [`kanvas-core`](rust/kanvas-core) | SQLite graph, models, canvas session, spatial grid, mutations, undo, search, Rhai workflows |
| [`kanvas-kartei`](rust/kanvas-kartei) | Learning database, FSRS-6 scheduling, card sets, live resolution against the graph |
| [`kanvas-input`](rust/kanvas-input) | JSON-lines input protocol over a UNIX socket |
| [`kanvas-render`](rust/kanvas-render) | `winit` window, `wgpu` renderer, text, images, interaction, command line, card UI |

```text
kanvas/
├── kanvas              launcher (builds, then runs)
├── rust/               Cargo workspace with the four crates
├── workflows/          example Rhai workflows
├── tools/              smoke checks, steno tooling, README art generator
├── docs/               integration notes
├── ARCHITEKTUR.md      deep dive into the internals (German)
└── CODEMAP.md          where to find what in the source (German)
```

## 🧊 Status

kanvas is a **frozen snapshot**. Development has stopped, and there are no releases, installers or support. The code is here to read, learn from, fork and continue.

Known boundaries:

- no packaged binaries and no tested OS/GPU matrix
- the steno daemon is external and the input path assumes Linux/X11
- images display as PNG, JPEG, GIF and BMP; WebP is accepted on import but its decoder is not enabled, SVG is excluded on purpose
- the UI was only validated in its original development environment

If you pick it up, start with the store contract, the single-writer boundary and the renderer input path in [`ARCHITEKTUR.md`](ARCHITEKTUR.md).

<details>
<summary><b>Regenerating the README graphics</b></summary>

<br>

The diagrams are generated from code, using the renderer's real colours and edge markers:

```bash
python3 tools/readme-art/gen.py assets/src
bash tools/readme-art/render.sh assets/src assets   # needs headless Chromium
```

</details>

## 📄 License

[MIT](LICENSE). No warranty, no compatibility promises.

<p align="center"><sub>Built with Rust, wgpu and too many sticky notes.</sub></p>
