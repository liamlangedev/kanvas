# Codekarte

Orientierung für die Arbeit am Quelltext. **Keine Zeilenangaben** — die driften
und sind dann schlimmer als keine. Stattdessen: Datei, Aufgabe, wichtigste
Symbole. Suche sie mit `grep -n "fn name"`.

Zum Bedienen: `lapwing-desktop/LERNEN.md`. Zum Warum: dort
`design/ENTSCHEIDUNGEN.md`.

## Crates

| Crate | Aufgabe |
|---|---|
| `thoughtloom-core` | Graph, SQLite-Store, CanvasSession, Mutationen, Rhai-Workflows |
| `thoughtloom-kartei` | Lern-DB, FSRS, Karten gegen den Graph auflösen |
| `thoughtloom-input` | Socket- und JSON-Vertrag zum Steno-Daemon |
| `thoughtloom-render` | Fenster, GPU, UI, Eingabeintegration |

Abhängigkeiten: `render` → `kartei` → `core`, `render` → `input`.
`input` hängt an nichts außer `serde_json`.

## Wo was liegt

### `thoughtloom-core`

| Datei | Aufgabe |
|---|---|
| `db.rs` | Store öffnen (read-only), `snapshot`, `canvas_view`, `DEFAULT_DB_REL_PATH` |
| `model.rs` | Node, Edge, Placement, View, Workspace |
| `commands.rs` | Kommandos wie `spawn_node_at`, `spawn_node_at_view_center` |
| `writer.rs` | Schreibseite: `StoreWriter::apply`, `Mutation::*` in einer Transaktion |
| `grid.rs` | `SpatialGrid`, Hit-Test |
| `search.rs` | FTS-Suche |
| `workflow.rs` | Rhai: Engine, `WorkflowContext::drain`, `wf:<n>` |
| `kernel.rs` | GUI-freie Operatoren |

### `thoughtloom-kartei`

| Datei | Aufgabe |
|---|---|
| `db.rs` | Lern-DB (`.thoughtloom-data/kartei.sqlite3`), `KarteiStore::open_default` |
| `fsrs.rs` | Grades, Scheduler |
| `live.rs` | Karte live gegen den Graph auflösen, `revealed`/`hidden_oids` |
| `model.rs`, `schema.rs` | Kartenschema |

### `thoughtloom-input`

| Datei | Aufgabe |
|---|---|
| `message.rs` | Drahtformat: ein JSON-Objekt pro Zeile |
| `link.rs` | `InputLink::connect_path`, `next_message`, `announce` |

### `thoughtloom-render`

| Datei | Aufgabe |
|---|---|
| `main.rs` | Kommandozeile, Store wählen, Eventloop starten |
| `app.rs` | Alles, was das Fenster tut. Groß; nach Symbolnamen suchen, nie nach Zeile. |
| `source.rs` | `Source`, `Provenance`, Commit beim Beenden |
| `scene.rs` | `Scene`, `adopt_view`, `cull`, `nodes_in_rect` |
| `gpu.rs` | `Renderer`, Pässe, Frame |
| `input.rs` | Leserthread, Backoff, `connect_for_window` |
| `chord_dispatcher.rs` | Chord → Command, `normalize_chord`, `STENO_ORDER` |
| `kartei.rs` | `KarteiSession`, Queue, Verdeckung |
| `media.rs`, `image.rs` | Bildimport und -anzeige |
| `text.rs` | Glyph-Atlas |

## Wiederkehrende Begriffe

| Begriff | Bedeutung |
|---|---|
| `Scene` | sichtbare Projektion, kein Scenegraph |
| `CanvasSession` | lokale Arbeitssicht mit Pending-Mutationen |
| `Provenance` | woher die Szene kommt; schreibt beim Beenden |
| `Mutation` | eine Änderung, die der Writer anwendet |
| `Placement` | wo eine Node auf welchem View liegt |
| `wf:<n>` | temporäre ID einer im Workflow erzeugten Node |
| `hello` | Meldung des Renderers an den Daemon mit seiner Fenster-ID |

## Regeln für Änderungen

1. **Lesen statt raten.** `grep -n` nach dem Symbol, dann die Umgebung lesen.
2. **Persistenz nur über den Writer.** Wer direkt in SQLite schreibt, umgeht die
   Transaktion und den Pending-Puffer.
3. **`app.rs` ist groß.** Eine Änderung dort braucht `cargo test` und einen
   echten Start (`./thoughtloom`), nicht nur Kompilieren.
4. **Nichts doppelt dokumentieren.** Chords stehen in `chords.json`, nicht in
   Prosa. Wenn ein Dokument eine Liste wiederholt, veraltet sie.
