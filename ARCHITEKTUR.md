# Architektur — thoughtloom

Notiz-Canvas auf einer räumlichen Karte. Ein Fenster, ein Store, ein
Eingabekanal. Alles was hier steht, ist der aktuelle Stand des Codes — es gibt
keine Vorgängerversion mehr im Repo.

## Crates

Rust-Workspace in `rust/` (`rust/Cargo.toml`). Vier Crates, klare Richtung:
`render` → `kartei` → `core`, `render` → `input`.

| Crate | Rolle | Hängt ab von |
|---|---|---|
| `thoughtloom-core` | Store-Zugriff (lesend und schreibend), Modelle, Snapshot, Kamera, Spatial-Grid, Canvas-Sitzung, Rhai-Workflows | — |
| `thoughtloom-kartei` | Lernstand: FSRS-6, eigene Lern-DB, Live-Auflösung der Karten gegen den Graph | `core` |
| `thoughtloom-input` | Eingabe-Vertrag: inputd-Link (JSON-Zeilen über UNIX-Socket) | — |
| `thoughtloom-render` | Fenster (`winit`), GPU (`wgpu`), Szene, Text, Kartei-Oberfläche, Chord-Dispatcher | `core`, `kartei`, `input` |

### `thoughtloom-core`

| Modul | Inhalt |
|---|---|
| `db.rs` | `Database` — read-only (`PRAGMA query_only=1`), Schema v6, FTS5-Suche über `search_fts` |
| `writer.rs` | `StoreWriter` — die einzige Schreibseite, eine Transaktion je `apply` |
| `error.rs` | `CoreError` — gemeinsamer Fehlertyp von Lese- und Schreibseite |
| `model.rs` | `Node`, `Edge`, `Role`, `Workspace`, `CanvasView`, `WorkspaceSnapshot`, `SearchHit` |
| `commands.rs` | `CanvasSession` — Kamera, Sichtbarkeit, Hit-Test, Verschieben, Spawn, Undo |
| `grid.rs` | gleichmäßiger Spatial-Grid-Index für Frustum und Hit-Test |
| `kernel.rs` | GUI-freier Konfigurationskern: Settings, Profile, Bindings, Semantik-Konstanten |
| `search.rs` | FTS-Treffer → Zeichenränge der Canvas-Projektion |
| `workflow.rs` | Rhai-Engine über `CanvasSession` |
| `workflow_persistence.rs` | Sidecar des aktiven Workflows (`store.workflows.json`) |
| `workspace_io.rs` | Raum-Export/Import als selbstbeschreibendes JSON |

### `thoughtloom-kartei`

| Modul | Inhalt |
|---|---|
| `fsrs.rs` | FSRS-6 (21 Gewichte), Referenzwerte im Testmodul |
| `error.rs` | `KarteiError` — Fehlertypen der Kartei-Schicht |
| `db.rs` | `KarteiStore` — der einzige Schreiber der Lern-DB |
| `schema.rs` | Schema der Lern-DB; bestehende Dateien tragen Lernstand, deshalb Vertrag |
| `model.rs` | Karte, Region, Kartenform, Node-Darstellung |
| `live.rs` | Karte → lebender Graph (`GraphView`, `bounding_box`, `scene_for_card`) |

### `thoughtloom-render`

| Modul | Inhalt |
|---|---|
| `main.rs` | Kommandozeile, Store-Auswahl, Fensterstart |
| `app.rs` | Fensterzustand, Eingabe, dirty-getriebener Renderloop, Editor, Suche, Command-Zeile, Kartei-Sidebar |
| `scene.rs` | flache Instanzlisten + Grid-Index (kein Objekt pro Node/Kante); `visible_image_items` liefert die sichtbaren Bild-Nodes |
| `gpu.rs` | Adapter, Device, Pipelines, ein Renderpass pro Frame (darin ein Bildpass: ein Quad je `kind=image`-Zettel) |
| `image.rs` | Bild-Anzeige: Dekodierung, GPU-Texturen und Quads fuer `kind=image`-Zettel (`ImageCache`, `ImageItem`/`ImageInstance`) |
| `edges.rs` | Kanten (Alpha, unter den Nodes) |
| `text.rs` | Systemschrift, CPU-Rasterisierung in einen Glyph-Atlas, zeichengenaues Layout |
| `cull.rs` | Culling: sichtbares Rechteck + Rand gegen den Grid |
| `color.rs` | Rollenfarben und Farbraum-Wandlung |
| `kartei.rs` | Kartei-Sitzung des Renderers |
| `media.rs` | Medienimport (Bytes kopieren, Objekt anlegen); die Anzeige liegt in `image.rs` |
| `chord_dispatcher.rs` | Chord-Dispatcher: reine Abbildung Token/Chord → Kommando |
| `input.rs` | inputd-Link → Renderzustand (eigener Leserthread) |
| `source.rs` | Szene aus echtem Store oder synthetisch |
| `chords.json` | Chord- und Token-Tabellen des Dispatchers |

## Daten

Alles unter `.thoughtloom-data/` (gitignored, lokale Daten):

| Pfad | Rolle |
|---|---|
| `store.sqlite3` | der Graph: Objekte, Attribute, Relationen, Views, Placements, `search_fts`. Schema v6, WAL |
| `kartei.sqlite3` | Lernstand: Karten, Fälligkeit, Historie, Kartensätze (`card_sets`/`set_items`) |
| `store.workflows.json` | aktiver Workflow + Definitionen (Sidecar) |
| `workflows/*.rhai` | Workflow-Skripte; beim ersten Start aus dem Binary (eingebettet) neben den Store gelegt, nie ueberschrieben |
| `media/<sha256>.<ext>` | importierte Bilder |

Der Store-Pfad ist über `--store` überschreibbar, Standard
`.thoughtloom-data/store.sqlite3`.

## Externe Verträge

Nichts hiervon darf ohne Absprache umbenannt oder verschoben werden.

1. **inputd-Link** — `lapwing-desktop` besitzt das Steno-Device exklusiv und
   schickt Strokes als JSON-Zeilen über `$XDG_RUNTIME_DIR/thoughtloom-input.sock`.
   Wire-Format: ein JSON-Objekt pro Zeile (`thoughtloom-input/src/message.rs`).
   Der Renderer hängt sich mit `--input-socket` an; ohne den Schalter braucht er
   keinen Daemon.
2. **Chord-Atlas** — `rust/thoughtloom-render/chords.json` wird vom Daemon gelesen. Der Daemon kann den Checkout über `$LAPWING_THOUGHTLOOM_ROOT` kennen; der Atlas selbst liegt im Repository.
3. **Steno-Übersetzung** — passiert **im Daemon**, nicht hier: Lapwing-Wörter-
   bücher und Formatter liegen in `lapwing-desktop/rust/lapwing-desktop/src/engine.rs`.
   `tools/steno_engine.py` ist ein historisches Python-Werkzeug und wird vom
   laufenden System nicht benutzt. Getippt wird per `xdotool`.

## Konventionen

* `placements.x`/`y` ist die **obere linke Ecke** der Box, nicht der
  Mittelpunkt.
* Node-Reihenfolge = `placements.ord`, danach Einfüge-Reihenfolge =
  Zeichenreihenfolge; später gezeichnet = oben.
* Zoom geklemmt auf `[0.09, 2.5]`; `views.config.last_pose` ist die
  persistierte Kamera.
* Unbekannte Rollen werden zu `Role::Statement`; der Rohwert bleibt in
  `Node::role_attr`.
* Persistenz läuft ausschließlich über `Mutation` + `StoreWriter::apply` —
  kein zweiter Schreibpfad.
* RAM ist keine Zielgröße: Snapshots, Attribute und Grid liegen vollständig im
  Speicher, damit Pan/Zoom, Frustum und Hit-Test ohne DB-Zugriff auskommen.


## Kanonischer Start

Vom Repository-Wurzelverzeichnis immer `./thoughtloom` verwenden. Der Wrapper ruft
`cargo run --release --manifest-path rust/Cargo.toml -p thoughtloom-render` auf,
setzt das Arbeitsverzeichnis **selbst** auf die Repo-Wurzel und baut den
aktuellen Quellstand vor jedem Start; dadurch wird kein veraltetes
`target/debug`- oder `target/release`-Binary versehentlich gestartet. Der
Desktop-Launcher und `Super+G` verwenden denselben Wrapper.

Das Arbeitsverzeichnis ist bindend: Store (`DEFAULT_DB_REL_PATH`) und Lern-DB
(`KarteiSession::open_default`) werden relativ dazu aufgelöst. Ein direkter
Start aus `rust/` heraus zeigt deshalb auf `rust/.thoughtloom-data/` und bricht mit
`Store nicht gefunden` ab — aus Rofi unsichtbar, weil dessen Start stdout/stderr
verwirft.

Zum Bedienen: `../lapwing-desktop/LERNEN.md`. Zum Quelltext: `CODEMAP.md`.
Der sichere Einstieg ohne lokale Store-Änderungen ist `./thoughtloom --synthetic 20`.
## Build und Test

```bash
cd rust
cargo build --workspace
cargo test  --workspace
cargo build --release          # binary: rust/target/release/thoughtloom-render
```

315 Unit-/Integrationstests (168 render, 86 core, 45 kartei, 2 + 14
`thoughtloom-input` inkl. `tests/protocol.rs`), dazu 5 Doc-Tests (3 core, je 1
input/kartei) — gesamt 320. Shader werden per `naga` validiert
(`gpu.rs::shader_tests`) — ein Build allein prüft WGSL nicht.

```bash
cargo run -p thoughtloom-render -- --help
cargo run -p thoughtloom-render -- --list-workspaces
cargo run -p thoughtloom-render -- --search <term>
cargo run -p thoughtloom-render -- --synthetic 100000   # Szene ohne Store
```

## Steuerung (Kurzfassung)

`--help` ist die Quelle. Kurz: Zeigermodus des linken Knopfs `M` (Auswählen |
Box, Steno `-S`) — Auswählen: Zettel bewegen, Doppelklick bearbeiten, freie
Fläche schiebt die Kamera, Klick dort hebt die Auswahl auf; Box: jeder Zug
zieht ein Auswahl-Rechteck. Mittelklick-Zug = Pan, Mausrad = Zoom um den Cursor,
`F` = einpassen, `R` = Startpose, `Ctrl+F` = Volltextsuche, `F3`/`Shift+F3` =
Treffer durchblaettern (ebenso `Ctrl+G`/`Ctrl+Shift+G`), `Enter` = bearbeiten,
`/` = Command-Zeile, `Esc` = abbrechen. Pfeile = navigieren, `Ctrl+Pfeil` =
neue Notiz in Richtung, `Alt+Pfeil` = Note bewegen, `Shift+Left/Right` =
schmaler/breiter. `Ctrl+A` = alles auswaehlen, `Ctrl+C` = kopieren,
`Ctrl+X` = ausschneiden, `Ctrl+V` = einfuegen, `Ctrl+Shift+C` = verketten,
`Ctrl+D` = Kante loeschen, `Ctrl+Z`/`Ctrl+Y` = Undo/Redo, `Ctrl+K` = Kartei.
Command-Befehle (`/help` listet sie): `/spawn`, `/find`, `/jump`, `/next`,
`/role`, `/predicate` (`/pred`), `/workspace` (`/ws`), `/move-to`,
`/workflow` (`/wf`), `/card create|edit|remove`, `/link`, `/newroom`,
`/copy`, `/cut`, `/paste`, `/chain [praedikat]`,
`/set list|create|rename|delete|add|remove`.
Steno-Chords
kommen über den inputd-Link und laufen durch den Chord-Dispatcher.

## Bekannte Lücken

* **Bild-Anzeige.** Import (`media.rs`) und Anzeige (`image.rs`:
  Dekodierung, `ImageCache` mit einer GPU-Textur je Objekt, Bildpass in
  `gpu.rs`, `scene.visible_image_items`) existieren fuer PNG, JPG/JPEG,
  GIF, BMP und WebP; SVG wird schon beim Import abgelehnt.
