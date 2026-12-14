//! thoughtloom-render — Rust-Renderer der thoughtloom-Oberflaeche.
//!
//! Ein Fenster, ein GPU-Renderpass, drei instanzierte Draw-Calls: Kanten
//! (Alpha, unter den Nodes), gebatchte Rechtecke fuer sehr viele Nodes und
//! Node-Text als Glyph-Quads aus dem Atlas. Kein Widget und kein
//! Scenegraph-Objekt pro Node oder Kante, sondern flache Instanzlisten plus
//! Spatial-Grid-Culling. Pan/Zoom laufen ueber die Kamera aus `thoughtloom-core`
//! (Zoom-Klemmung `[0.09, 2.5]`, dieselbe Radformel), damit dieselbe Pose in
//! `views.config.last_pose` passt.
//!
//! # Anschluss an thoughtloom-core
//!
//! Standardquelle ist der echte Store. `Database::canvas_view` liefert die
//! `CanvasView` (platzierte Nodes in Zeichenreihenfolge), `Database::workspace`
//! den Raumnamen. `--overview` nimmt `Database::snapshot`, also den ganzen
//! Raum als `WorkspaceSnapshot` inklusive Objekten ohne Platzierung.
//! `--synthetic` ist die einzige Quelle ohne Store — ein Store-Fehler
//! schaltet **nicht** still auf synthetisch um.
//!
//! Drei Kommandos lesen den Store ohne Fenster bzw. vor dem Fensterstart:
//! `--list-workspaces` und `--list-views` geben echte Store-Zeilen aus und
//! beenden ohne GPU, `--search QUERY` gibt die echten FTS-Treffer
//! (`Database::search_fts`, dieselbe Praefix-Semantik wie `Store.search_notes`)
//! aus und startet danach normal; `Ctrl+F` zeigt diesen Stand im Status.
//!
//! Gelesen wird ausschliesslich; die Kamerapose geht beim Beenden als
//! `thoughtloom_core::Mutation::SetCameraPose` an den Host (Store bzw.
//! Unix-Socket-Protokoll), nicht als eigener Schreibzugriff.
//!
//! # Steuerung
//!
//! Zeigermodus des linken Knopfs (`M`, Steno `-S`, Knoepfe unten und im
//! Menue: Zeiger Auswaehlen | Box; Titel zeigt "Zeiger: <Label>"): Auswaehlen (Vorgabe) =
//! Klick/Zug auf einem Zettel waehlt und bewegt die Auswahl, Doppelklick
//! bearbeitet, Zug auf freier Flaeche schiebt die Kamera (Klick dort hebt die
//! Auswahl auf); Box = jeder Links-Zug zieht ein Auswahl-Rechteck (auch ueber
//! Zetteln). Mittelklick-Zug = Pan und Mausrad = Zoom um den Cursor gelten
//! in allen Modi,
//! `F` = alles einpassen, `R` = Startpose, `Ctrl+F` = Suchstand, `Esc` = Ende.
//! Pfeile = navigieren (Platzhalter; Hauptweg Steno), `Enter` = bearbeiten,
//! `Ctrl+Pfeil` = neue Notiz in Richtung, `Alt+Pfeil` = Note bewegen (Kamera folgt),
//! `Shift+Left/Right` = schmaler/breiter.
//! Texteditor (Enter = Umbruch, Tab = vier Leerzeichen, Backspace = loeschen,
//! Ctrl+Enter/Ctrl+S/Fokusverlust = uebernehmen, Esc = verwerfen). `Ctrl+F` oeffnet
//! die modale FTS-Suche; Text eingeben, Enter fokussiert den ersten Treffer auf
//! der aktuellen Canvas-View, Escape bricht ab. Danach blaettert `F3`/`Ctrl+G`
//! zyklisch zum naechsten, `Shift+F3`/`Ctrl+Shift+G` zum vorigen Treffer (die
//! Liste bleibt stehen, der Status zeigt "n/gesamt"). Der Entwurf ist sofort im
//! Textpass sichtbar; beim Uebernehmen entsteht eine typisierte
//! `Mutation::SetContent`, die beim Beenden ueber den StoreWriter persistiert.
//!
//! `/` oeffnet die Command-Zeile: `/spawn [rolle] text` legt eine Notiz in der
//! Bildmitte an (`Mutation::SpawnObject` ueber `CanvasSession`, Default-Rolle
//! `statement`), `/help` und unbekannte Befehle erzeugen nur Status. Enter
//! fuehrt aus, Escape bricht ab; der Slash selbst steht nicht im Puffer. Die
//! neue Notiz ist ausgewaehlt, der Editor oeffnet sich nicht von selbst.
//!
//! # Eingabe
//!
//! `--input-socket [PFAD]` haengt den Renderer an den inputd-Link
//! (`lapwing-desktop`, JSON-Zeilen ueber UNIX-Socket; Standardpfad
//! `$XDG_RUNTIME_DIR/thoughtloom-input.sock`). Der Leserthread in [`input`] weckt
//! den Eventloop ueber einen winit-Proxy; Steno-Chords erscheinen als Status im
//! Fenstertitel. Ohne den Schalter bleibt der Renderer unveraendert und braucht
//! keinen Daemon.

mod app;
mod chord_dispatcher;
mod color;
mod cull;
mod edges;
mod gpu;
mod image;
mod input;
mod kartei;
mod media;
mod scene;
mod source;
mod text;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use thoughtloom_core::{CoreError, Database, SearchHit};

use app::App;
use source::Source;

/// Node-Zahl der synthetischen Szene.
const DEFAULT_SYNTHETIC_NODES: usize = 100_000;

/// Trefferlimit der CLI-Suche (wie `Store.search_notes(..., limit=50)`).
const SEARCH_LIMIT: usize = 50;

/// Wie viele Treffer die Statuszeile (Ctrl+F) nennt.
const STATUS_HITS: usize = 3;

/// Zeichen je Treffer in Startausgabe und Status.
const SNIPPET_CHARS: usize = 60;

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("thoughtloom-render: {message}\n");
            eprintln!("{}", Args::usage());
            return ExitCode::from(2);
        }
    };
    if args.help {
        println!("{}", Args::usage());
        return ExitCode::SUCCESS;
    }

    // Listen-Kommandos lesen echte Store-Zeilen und beenden ohne Fenster/GPU.
    if args.list_workspaces || args.list_views {
        return match list_store(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("thoughtloom-render: Store konnte nicht gelesen werden: {err}");
                ExitCode::FAILURE
            }
        };
    }

    // CLI-Suche: echte FTS-Treffer read-only vor dem Fensterstart. Ein Fehler
    // wird sichtbar gemeldet (kein stiller Fallback) und bleibt als Status
    // fuer Ctrl+F stehen; der Canvas startet trotzdem.
    let search_report = match args.search.as_deref() {
        Some(query) => match run_search(&args, query) {
            Ok(status) => Some(status),
            Err(err) => {
                eprintln!("thoughtloom-render: Suche fehlgeschlagen: {err}");
                Some(format!("Suche »{query}« fehlgeschlagen: {err}"))
            }
        },
        None => None,
    };

    let source = if args.synthetic {
        Source::synthetic(args.nodes)
    } else {
        let loaded = if args.overview {
            Source::open_overview(args.store.as_deref(), &args.workspace)
        } else {
            Source::open_store(args.store.as_deref(), &args.workspace)
        };
        match loaded {
            Ok(source) => source,
            Err(err) => {
                eprintln!("thoughtloom-render: Szene konnte nicht geladen werden: {err}");
                eprintln!(
                    "  Store: {}\n  Raum:  {}\n  \
                     Tipp: --store <pfad> setzen oder --synthetic fuer eine Szene ohne Store",
                    args.store
                        .as_ref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| ".thoughtloom-data/store.sqlite3".to_string()),
                    args.workspace,
                );
                return ExitCode::FAILURE;
            }
        }
    };

    let label = source.label();
    let overview = args.overview;
    let mut app = App::new(source, label, overview);
    app.set_search_report(search_report);

    // Nutzerereignisse: der inputd-Leserthread weckt den Eventloop ueber den
    // Proxy (auch ohne --input-socket erzeugt, dann aber unbenutzt).
    let event_loop = match winit::event_loop::EventLoop::<input::InputWake>::with_user_event()
        .build()
    {
        Ok(event_loop) => event_loop,
        Err(err) => {
            eprintln!("thoughtloom-render: Eventloop konnte nicht starten: {err}");
            return ExitCode::FAILURE;
        }
    };

    // Optionaler inputd-Link. Nur der Pfad wird hier gemerkt: der Link
    // entsteht in `App::resumed`, weil erst mit dem Fenster die X11-ID
    // existiert, die der Daemon zum Erkennen von thoughtloom braucht.
    if let Some(path) = args.input_socket.as_deref() {
        app.attach_input(path, event_loop.create_proxy());
    }
    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("thoughtloom-render: Eventloop abgebrochen: {err}");
        return ExitCode::FAILURE;
    }
    app.exit_code()
}

/// Kommandozeile.
struct Args {
    store: Option<PathBuf>,
    workspace: String,
    overview: bool,
    synthetic: bool,
    nodes: usize,
    help: bool,
    /// `--list-workspaces`: Raeume ausgeben und ohne Fenster beenden.
    list_workspaces: bool,
    /// `--list-views`: Views des Raums ausgeben und ohne Fenster beenden.
    list_views: bool,
    /// `--search QUERY`: FTS-Anfrage, deren Treffer vor dem Fensterstart
    /// ausgegeben werden (und die Ctrl+F danach als Status zeigt).
    search: Option<String>,
    /// `--input-socket [PFAD]`: inputd-Link lesen; ohne Pfad gilt der
    /// Standardpfad des Daemons (`$XDG_RUNTIME_DIR/thoughtloom-input.sock`).
    input_socket: Option<PathBuf>,
}

impl Args {
    fn usage() -> String {
        format!(
            "thoughtloom-render — Rust-Renderer der thoughtloom-Oberflaeche\n\
             \n\
             Verwendung:\n  thoughtloom-render [OPTIONEN]\n\
             \n\
             Optionen:\n  \
             --store <PFAD>       Store-SQLite (Standard: .thoughtloom-data/store.sqlite3)\n  \
             --workspace <NAME>   Raum im Store (Standard: test)\n  \
             --list-workspaces    Raeume des Stores ausgeben und beenden (ohne Fenster)\n  \
             --list-views         Views des Raums (--workspace) ausgeben und beenden\n  \
             --search <QUERY>     FTS-Suche im Raum (--workspace); Treffer vor dem Fensterstart\n  \
             --input-socket        inputd-Link lesen: Steno-Chords als Status; \n  \
                                   optional PFAD (Standard: $XDG_RUNTIME_DIR/thoughtloom-input.sock)\n  \
             --overview           ganzen Raum als WorkspaceSnapshot statt der Canvas-View\n  \
             --synthetic [N]      synthetische Szene ohne Store (Standard: {} Nodes)\n  \
             -h, --help           diese Hilfe\n\
             \n\
             Steuerung:\n  \
             Zeigermodus (M)         M = Auswaehlen -> Box; Steno -S; Knoepfe unten und im Menue\n  \
              Menue oben              Maus-Bedienung ohne Steno-Board: Befehl (/... + OK), Gehen/Fly/Hop,\n  \
                                      Notiz/Kante/Rolle, Suchen, Raum/Workflow/Kartei/Zeiger/Merk\n  \
             Links-Zug Auswaehlen    Klick waehlt, Zug auf Zettel bewegt, Zug frei = Kamera schieben\n  \
             Links-Zug Box           jeder Links-Zug zieht ein Auswahl-Rechteck (auch ueber Zetteln)\n  \
             Mittelklick-Zug         pan (in allen Modi)\n  \
             Mausrad                 zoom um den Cursor\n  \
             Doppelklick auf Node    Text bearbeiten (Enter = Umbruch, Tab = Einrueckung,\n  \
             /                       Command-Zeile: /spawn [rolle] text = Notiz in der Bildmitte,\n  \
                                     /move-to raum = Auswahl in einen anderen Raum schieben,\n  \
                                     /help = Befehle; Enter = ausfuehren, Esc = abbrechen\n  \
             Ctrl+F                  Suchmodus; Enter = ersten Treffer fokussieren\n  \
             F3 / Shift+F3           naechster/voriger Suchtreffer (zyklisch, auch Ctrl+G)\n  \
             Pfeile  Platzhalter-Navigation (4 Richtungen); Enter = bearbeiten; Ctrl+Pfeil = Spawn; Alt+Pfeil = bewegen; Shift+Left/Right = schmaler/breiter; Steno (Hauptweg, chords.json): K../F.. = springen, +Stern = bewegen, +Raute = spawnen, Stern = Edit
  \
             Esc                     Zug/Lasso abbrechen/Auswahl aufheben/Suche abbrechen/Ende
\
             \n\
             Umgebung:\n  \
             XDG_RUNTIME_DIR         Verzeichnis des inputd-Sockets (Standard: /tmp)\n  \
             WGPU_BACKEND            z. B. vulkan, gl\n  \
             WGPU_POWER_PREF         low | high | none (Standard: low, sparsam)\n",
            DEFAULT_SYNTHETIC_NODES
        )
    }

    fn parse(args: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut parsed = Args {
            store: None,
            workspace: "test".to_string(),
            overview: false,
            synthetic: false,
            nodes: DEFAULT_SYNTHETIC_NODES,
            help: false,
            list_workspaces: false,
            list_views: false,
            search: None,
            input_socket: None,
        };

        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--store" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--store braucht einen Pfad".to_string())?;
                    parsed.store = Some(PathBuf::from(value));
                }
                "--workspace" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--workspace braucht einen Namen".to_string())?;
                    parsed.workspace = value;
                }
                "--overview" => parsed.overview = true,
                "--list-workspaces" => parsed.list_workspaces = true,
                "--list-views" => parsed.list_views = true,
                "--search" => {
                    let value = args
                        .next()
                        .ok_or_else(|| "--search braucht eine Anfrage".to_string())?;
                    parsed.search = Some(value);
                }
                "--input-socket" => {
                    // Der Pfad ist optional: ohne Wert gilt der Standardpfad
                    // des Daemons, damit ein blankes Flag schon genuegt.
                    let explicit = args
                        .peek()
                        .filter(|value| !value.starts_with('-'))
                        .cloned();
                    parsed.input_socket = Some(match explicit {
                        Some(path) => {
                            args.next();
                            PathBuf::from(path)
                        }
                        None => thoughtloom_input::default_socket_path(),
                    });
                }
                "--synthetic" => {
                    parsed.synthetic = true;
                    // Die Node-Zahl ist optional: nur uebernehmen, wenn sie
                    // wirklich als Zahl dasteht.
                    if let Some(value) = args.peek() {
                        if let Ok(count) = value.parse::<usize>() {
                            parsed.nodes = count.max(1);
                            args.next();
                        }
                    }
                }
                "-h" | "--help" => parsed.help = true,
                other => return Err(format!("unbekannte Option: {other}")),
            }
        }
        Ok(parsed)
    }
}

/// Oeffnet den Store am expliziten Pfad oder am Standardpfad — read-only, wie
/// [`source::Source::open_store`].
fn open_store_db(path: Option<&Path>) -> Result<Database, CoreError> {
    match path {
        Some(path) => Database::open(path),
        None => Database::open_default(),
    }
}

/// `--list-workspaces` / `--list-views`: echte Store-Zeilen auf stdout, ohne
/// Fenster und ohne GPU.
fn list_store(args: &Args) -> Result<(), CoreError> {
    let db = open_store_db(args.store.as_deref())?;

    if args.list_workspaces {
        let workspaces = db.workspaces()?;
        println!(
            "Raeume in {} ({}):",
            db.path().display(),
            workspaces.len()
        );
        for workspace in workspaces {
            println!(
                "  {}  {}  (angelegt {})",
                workspace.id, workspace.name, workspace.created
            );
        }
    }

    if args.list_views {
        let room = db.workspace(&args.workspace)?;
        let views = db.views(&args.workspace)?;
        let canvas = db.canvas_view_id(&args.workspace)?;
        println!(
            "Views in Raum {} ({}), {}:",
            args.workspace,
            room.name,
            views.len()
        );
        for view in views {
            let marker = if canvas.as_deref() == Some(view.id.as_str()) {
                "  [canvas]"
            } else {
                ""
            };
            println!("  {}  {}{}", view.id, view.name, marker);
        }
    }

    Ok(())
}

/// `--search QUERY`: echte FTS-Treffer des Raums auf stdout und die
/// zugehoerige Statuszeile fuer Ctrl+F zurueck.
fn run_search(args: &Args, query: &str) -> Result<String, CoreError> {
    let db = open_store_db(args.store.as_deref())?;
    // Ein unbekannter Raum ist ein sichtbarer Fehler — nicht still 0 Treffer.
    let room = db.workspace(&args.workspace)?;
    let hits = db.search_fts(Some(args.workspace.as_str()), query, SEARCH_LIMIT)?;
    println!(
        "Suche »{}« in Raum {} ({}), Store {}: {} Treffer",
        query,
        args.workspace,
        room.name,
        db.path().display(),
        hits.len()
    );
    for (index, hit) in hits.iter().enumerate() {
        println!(
            "  {}. {} [{}] {}",
            index + 1,
            hit.object_id,
            hit.kind,
            snippet(&hit.content, SNIPPET_CHARS)
        );
    }
    Ok(search_status(query, &hits))
}

/// Statuszeile fuer Fenstertitel/Ctrl+F: Anfrage, Trefferzahl und die ersten
/// Treffer.
fn search_status(query: &str, hits: &[SearchHit]) -> String {
    let mut status = format!("Suche »{query}«: {} Treffer", hits.len());
    for hit in hits.iter().take(STATUS_HITS) {
        status.push_str(" · ");
        status.push_str(&snippet(&hit.content, SNIPPET_CHARS));
    }
    status
}

/// Eine Zeile aus dem Volltext: Umbrueche zu Leerzeichen, auf `max_chars`
/// Zeichen gekuerzt.
fn snippet(content: &str, max_chars: usize) -> String {
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        return flat;
    }
    let mut short: String = flat.chars().take(max_chars).collect();
    short.push('…');
    short
}
