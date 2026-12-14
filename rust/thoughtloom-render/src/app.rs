//! Fenster, Eingabe und der dirty-getriebene Renderzustand.
//!
//! # Frame-Takt
//!
//! Es gibt **keine** 60-FPS-Schleife. Gerendert wird nur, wenn
//! [`App::mark_dirty`] einen sichtbaren Zustand gemeldet hat (Start, Pan,
//! Zoom, Resize, Fokus, Auswahl, Zug). Danach laeuft der Loop kurz mit
//! `WaitUntil` als Nachlauf; ist nichts zu tun, steht er auf
//! `ControlFlow::Wait` und der Prozess schlaeft — ein sichtbares Fenster
//! kostet dann keine CPU und keinen Akku. Der Frame selbst wird nie gepollt:
//! `request_redraw` weckt den Loop, und `present` bremst auf die
//! Bildwiederholrate.
//!
//! # Interaktion
//!
//! Klick und Zug arbeiten auf den flachen Szenendaten: der Hit-Test laeuft in
//! Weltkoordinaten ueber den Spatial-Grid-Index der [`Scene`], die Auswahl
//! liegt als Rang-Menge in der Szene und wird im Node-Pass nur als Farbraum
//! sichtbar (kein Widget). Ziehen aktualisiert zuerst das lokale Modell
//! (Instanz und Gitter) und schreibt beim Loslassen je Node eine
//! `thoughtloom_core::Mutation::MoveObject` in die [`CanvasSession`]; persistiert
//! wird der Puffer beim Beenden — Kamera und Mutationen in einer Transaktion
//! ueber `thoughtloom_core::StoreWriter` ([`Provenance::commit`]). Ohne
//! Store-Projektion (synthetische Szene) gibt es keine Sitzung — dann bleibt
//! die Verschiebung lokal.
//!
//! Auf freier Flaeche schiebt der linke Knopf die **Kamera** (Auswahl-Modus);
//! im **Box**-Modus zieht er stattdessen ein **Lasso** auf: der Startpunkt
//! liegt in [`App::lasso`], die aktuelle Ecke folgt dem Zeiger
//! ([`App::on_cursor_moved`]), und beim Loslassen waehlt
//! [`Scene::nodes_in_rect`] alles, was das Welt-Rechteck schneidet
//! ([`App::finish_lasso`]). Ein Klick ohne Bewegung auf freier Flaeche hebt
//! die Auswahl auf, `Ctrl`/`Shift` vereinigen mit der bestehenden,
//! `Esc` verwirft das Rechteck. Gezeichnet wird die gestrichelte Linie im
//! egui-Pass ([`App::lasso_screen_rect`]) — der Canvas selbst bleibt unberuehrt.
//! Die mittlere Taste pannt in jedem Modus.
//!
//! # Graph-Kommandos der Tastatur
//!
//! `Entf`/`Backspace` verwerfen die Auswahl: je Node liefert
//! [`CanvasSession::tombstone_node`] beide Mutationen in einem Griff —
//! `Mutation::TombstoneObject` (Store `delete_object`) und
//! `Mutation::DeletePlacement` (Store `unplace`); lokal verschwinden Node und
//! Kanten sofort. `Ctrl+D` loescht die lebende
//! Kante genau zweier Ausgewaehlter (`Mutation::DeleteRelation`), `Ctrl+Z`
//! nimmt den letzten Schritt zurueck ([`CanvasSession::undo`] — die inversen
//! Mutationen bleiben im Puffer). Nach jedem dieser Kommandos verschieben
//! sich Raenge; die Szene wird deshalb als reine Projektion aus der Sitzung
//! neu gebaut ([`Scene::adopt_view`]), nie stale angezeigt. `Ctrl+K` oeffnet
//! die Kartei-Seitenleiste (rechte egui-Leiste mit Queue, aktueller Karte,
//! Reveal/Review) und traegt die Verdeckungsmodi in die Szene ein
//! (`Instance::hidden_mode` 0/1/2). Persistiert wird alles beim Beenden ueber
//! [`Provenance::commit`].
//!
//! # Drag&Drop
//!
//! Eine abgelegte Bilddatei (`WindowEvent::DroppedFile`, XDND) importiert
//! [`App::import_dropped_file`]: [`crate::media::import_image`] kopiert die
//! Bytes unter `media/<sha256>.<ext>` neben den Store (Dedup per Hash) und
//! legt ein `kind=image`-Objekt plus Placement in der Kameramitte an, mit der
//! Referenz in `media`/`media_path`. Diese Mutation geht **sofort** in den
//! Store (kein Sitzungspuffer); die Sitzung zieht per
//! [`CanvasSession::reload`] nach, danach wird die Szene wie nach jedem Spawn
//! neu projiziert. Ohne Store-Herkunft (synthetische Szene) bleibt es bei
//! einer Statusmeldung.
//!
//! # Command-Zeile
//!
//! `/` oeffnet die modale Command-Zeile ([`App::begin_command`]); der Slash
//! ist das Kommandozeichen und landet **nicht** im Puffer. Zeichen,
//! Leerzeichen und Backspace sammeln den Text, `Enter` fuehrt aus, `Esc`
//! bricht ab; der Fenstertitel zeigt den getippten Befehl und danach das
//! Ergebnis.
//!
//! Syntax dieses Slices: `/spawn [rolle] text` — die Rolle ist optional
//! (Default `statement`), der Text darf nicht leer sein. Der Spawn laeuft
//! ueber [`CanvasSession::spawn_node_at_view_center`], also ueber dieselbe
//! typisierte Mutation wie jeder andere Neuzugang
//! (`Mutation::SpawnObject` im Sitzungspuffer, persistiert beim Beenden ueber
//! [`Provenance::commit`]). Die neue Node ist danach ausgewaehlt und der
//! Editor **offen** — der freie Spawn fuehrt direkt ins Tippen; das
//! Vorbild oeffnet den Editor beim freien Spawn ebenso. Der Richtungs-Spawn
//! (`Alt`/`Ctrl+Pfeil`, Steno `SpawnDir`) waehlt dagegen nur aus. `/help`
//! und unbekannte oder fehlerhafte Befehle erzeugen nur einen sichtbaren
//! Status — keine Mutation.
//!
//! `/move-to <raum>` schiebt die **Auswahl** in einen anderen Raum
//! (wie der Raum-Umzug des Vorbild-Stores): die Sitzung
//! liefert je Zettel [`CanvasSession::move_to_workspace`] /
//! [`CanvasSession::move_node_to_workspace`]
//! (`Mutation::MoveObjectToWorkspace` je Zettel im Puffer), Objekt, FTS-Zeile
//! und Placement wandern in den Zielraum, Kanten mit beiden Enden dort ziehen
//! mit.
//! Der Steno-Token `/steno-umzug` oeffnet dieselbe Zeile vorbelegt
//! ([`App::begin_command_prefilled`]) — den Zielraum tippt der Nutzer, ein
//! unbekannter Name aendert nichts. `Ctrl+Z` nimmt den Umzug zurueck.
//!
//! `/jump <term>` sucht ohne Suchdialog und springt auf den ersten Treffer
//! (derselbe Weg wie `Ctrl+F`/`/find`, [`App::run_find`]); `/next` springt
//! zum naechsten Treffer der letzten Suche — zyklisch wie `F3`. Die letzte
//! Anfrage bleibt in [`App`] gemerkt (`search_term`): nach einem
//! Szenen-Neuaufbau verwirft die App zwar die Trefferliste (Raenge sind
//! stale), `/next` sucht sie dann erneut und landet wieder beim ersten
//! Treffer.
//!
//! # Eingabe aus dem inputd-Link
//!
//! Mit `--input-socket <PFAD>` haengt der Renderer am Daemon `lapwing-desktop`:
//! Der Input-Link laeuft in einem Hintergrundthread — auch nach
//! einem Daemon-Neustart erneut — und weckt den Eventloop ueber einen
//! winit-Proxy ([`ApplicationHandler::user_event`]). Die Nachrichten holt der
//! Loop dann aus dem Kanal und macht sie als Status sichtbar (Fenstertitel);
//! der Loop bleibt dabei dirty-getrieben — kein Pollen, kein Dauerlauf. Ohne
//! den Schalter aendert sich nichts.
//!
//! # Textbearbeitung
//!
//! Ein Doppelklick auf eine Node oeffnet den Editor ([`App::begin_edit`]); ein
//! Widget gibt es nicht. Der Entwurf liegt in [`Editor`] und wird ueber
//! [`Scene::set_node_content`] in das lokale Szenenmodell geschrieben — der
//! GPU-Textpass zeichnet ihn im naechsten Frame (die bearbeitete Node ohne
//! Boxhoehe, damit der Entwurf mehrzeilig sichtbar ist). Tasten kommen aus
//! `KeyboardInput` (Enter = `\n`, Tab = vier Leerzeichen, Backspace loescht,
//! Escape verwirft, Ctrl+Enter/Ctrl+S uebernimmt) und aus dem IME
//! ([`WindowEvent::Ime`]: Preedit wird angezeigt, Commit eingefuegt).
//!
//! Unterhalb der Text-LOD ([`TEXT_MIN_ZOOM`]) zeichnet der Textpass gar
//! nichts; ein Editorstart waere dort eine unsichtbare Eingabe-Falle. Deshalb
//! holt [`App::focus_for_edit`] die Node in diesem Fall lesbar heran — sonst
//! bleibt die Kamera unangetastet.
//!
//! Uebernommen wird zuerst lokal: [`App::edit_commit`] legt den Text in Szene
//! und [`CanvasSession`] ab und sammelt genau eine typisierte
//! `thoughtloom_core::Mutation::SetContent` im Puffer. Persistiert wird der Puffer
//! beim Beenden ueber [`Provenance::commit`] (echter Store, eine Transaktion);
//! die Statuszeile sagt bis dahin ausdruecklich "noch nicht persistiert". Die
//! Boxbreite kommt weiter aus der vorhandenen Node-Geometrie.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use thoughtloom_core::{
    NOTE_H_DEFAULT, NOTE_W_DEFAULT, NOTE_W_MAX, NOTE_W_MIN, is_empty_query, ranks_for_hits, Camera, CanvasSession,
    CanvasView, CoreError, Database, Mutation, Point, Rect, Role, StoreWriter, Viewport,
    WorkflowEngine, WorkflowEvent, WorkflowPersistence,
};
use thoughtloom_input::InputMessage;
use thoughtloom_kartei::{GraphView, cards_containing, today_local, Card};

use crate::chord_dispatcher::{self, Command, KarteiAction};
use crate::cull::CULL_MARGIN_PX;
use crate::gpu::{FrameStats, Renderer, SurfaceIssue};
use crate::input::{self, InputSession, InputWake};
use crate::kartei::{
    KarteiSession, browser_due_text, browser_filter, browser_title, grade_intervals,
};
use crate::scene::Scene;
use crate::source::{Provenance, Source};
use crate::text::TEXT_MIN_ZOOM;

/// Nachlauf nach der letzten Eingabe: danach wird der Loop wieder passiv.
const IDLE_TAIL: Duration = Duration::from_millis(160);

/// Glaettung fuer Framezeit- und fps-Anzeige.
const EMA_ALPHA: f64 = 0.15;

const WINDOW_W: u32 = 1600;
const WINDOW_H: u32 = 1000;

/// Rand fuer "alles einpassen" in Geraetepixeln.
const FIT_MARGIN_PX: f64 = 48.0;

/// Ab dieser Mausstrecke in Geraetepixeln gilt ein Druck als Zug, nicht als
/// Klick — so erzeugt ein Klick mit leichter Bewegung keine Mikro-Verschiebung.
const DRAG_THRESHOLD_PX: f64 = 3.0;

/// Mausrad: ungefaehr so viele Pixel entsprechen einer Raste
/// (eine Raste = 120 Winkeleinheiten).
const PIXELS_PER_NOTCH: f64 = 50.0;
const ANGLE_PER_NOTCH: f64 = 120.0;

/// Zeitfenster, in dem zwei Linksdrucke als Doppelklick gelten. winit liefert
/// keine Klickzahl, die Erkennung liegt deshalb hier.
const DOUBLE_CLICK_MS: u128 = 400;

/// Mausstrecke, innerhalb derer zwei Linksdrucke als Doppelklick gelten.
const DOUBLE_CLICK_PX: f64 = 6.0;

/// Praedikat der Ctrl+C-Verkettung. Im Vorbild nutzt die Verkettung
/// `sys:causes`; dessen Combo-Auswahl (M2.5) hat hier noch kein Gegenstueck.
const CHAIN_PREDICATE: &str = "sys:causes";

/// Zoom, auf den der Editorstart eine Node holt, deren Text unter der
/// Text-LOD liegt: 14 pt bei Zoom 0.9 sind rund 17 Geraetepixel.
const EDITOR_ZOOM: f64 = 0.9;

/// Kurzhilfe der Acht-Richtungs-Tastatur (sichtbar als untere egui-Leiste
/// und in der Startmeldung; identische Bindeworte wie in `main.rs`).
const NAV_HELP: &str = "Pfeile = navigieren · Enter = bearbeiten · M = Zeigermodus \
    · Ziehen = je Modus (Auswaehlen: Zettel bewegen, freie Flaeche = Kamera · Box: Rechteck) \
    · Mittelklick-Zug = pan · Rad = zoom \
    · Ctrl+Pfeil = neue Notiz · Alt+Pfeil = bewegen · Shift+Left/Right = breiter/schmaler \
    · Steno: K../F.. = springen, +Stern = bewegen, +Raute = spawnen, Stern = Edit, -S = Zeigermodus \
    · Suche: Ctrl+F, dann F3 = naechster, Shift+F3 = voriger Treffer \
    · Editor: Ctrl+Enter/Ctrl+S = speichern, Esc = verwerfen";

/// Modal-Marker im Fenstertitel — **Vertrag mit `lapwing-desktop`**.
///
/// Der Daemon liest genau diese drei Suffixe und schaltet dann von Chords
/// auf Text. Die Schreibweise (Mittelpunkt, Leerzeichen, Grossbuchstabe)
/// ist deshalb bindend: eine Umbenennung hier ohne Anpassung dort laesst
/// Steno-Strokes im Editor/Suche/Befehl wieder als Chords feuern.
const TITLE_MARK_EDITOR: &str = " · Editor";
const TITLE_MARK_SEARCH: &str = " · Suche";
const TITLE_MARK_COMMAND: &str = " · Befehl";

/// Abstand zwischen benachbarten Notizen bei Tastatur-Spawn/Bewegung
/// (Weltkoordinaten): eine Zettelbreite/-hoehe plus diese Luecke.
const NAV_STEP_GAP: f64 = 40.0;

/// Schrittweite der Tastatur-Breitenaenderung (Weltkoordinaten):
/// `Shift+Left/Right` macht die fokussierte Notiz schmaler/breiter.
const NAV_WIDTH_STEP: f64 = 40.0;

/// Rand (Weltkoordinaten) um die Zettel-Auswahl beim Anlegen einer Karte:
/// fit-to-selection ueber `bounding_box`, der Rand haelt die Kamera- und
/// Modus-Darstellung lesbar (das Vorbild polstert die Region ebenso um 80).
const CARD_REGION_PAD: f64 = 80.0;

/// Kosinus der halben Sektorbreite (22.5°): Kandidaten innerhalb ±22.5° um
/// die Richtungsachse gehoeren zum Sektor, alles dahinter faellt weg.
const SECTOR_COS: f64 = 0.9238795325112867;

/// Dauer eines Fly-Gleits in Sekunden (Steno `-F` + Richtungstaste). Kurz
/// genug, um nicht zu warten, lang genug, um die Bewegung zu sehen — das
/// Vorbild gleitet mit OutCubic ueber eine feste kurze Strecke, nicht
/// ueber eine feste Geschwindigkeit.
const FLY_DURATION_S: f64 = 0.25;

/// Physische Pfeiltaste -> Richtungsvektor (y nach unten). `None` fuer alle
/// anderen Tasten. Physischer KeyCode, damit das Layout egal ist.
fn arrow_direction(code: KeyCode) -> Option<(i32, i32)> {
    match code {
        KeyCode::ArrowUp => Some((0, -1)),
        KeyCode::ArrowDown => Some((0, 1)),
        KeyCode::ArrowLeft => Some((-1, 0)),
        KeyCode::ArrowRight => Some((1, 0)),
        _ => None,
    }
}

/// Physische Zifferntaste 1-9 -> Bookmark-Slot. `None` fuer alle anderen
/// Tasten und fuer Digit0 (kein Slot 0). Physischer KeyCode wie bei den
/// Pfeilen, damit das Layout egal ist (Ctrl+1-9 auf QWERTZ/QWERTY/AZERTY).
fn digit_to_bookmark_slot(code: KeyCode) -> Option<u8> {
    match code {
        KeyCode::Digit1 => Some(1),
        KeyCode::Digit2 => Some(2),
        KeyCode::Digit3 => Some(3),
        KeyCode::Digit4 => Some(4),
        KeyCode::Digit5 => Some(5),
        KeyCode::Digit6 => Some(6),
        KeyCode::Digit7 => Some(7),
        KeyCode::Digit8 => Some(8),
        KeyCode::Digit9 => Some(9),
        _ => None,
    }
}

/// Grade-Taste der Kartei (Block B): physische Taste `1`-`4` → FSRS-Grade.
/// Andere Tasten (Numpad, `0`, `5`+) sind keine Grade, damit die Ziffern
/// dort weiter als Text durchgehen.
fn kartei_grade_from_key(code: KeyCode) -> Option<i64> {
    match code {
        KeyCode::Digit1 => Some(1),
        KeyCode::Digit2 => Some(2),
        KeyCode::Digit3 => Some(3),
        KeyCode::Digit4 => Some(4),
        _ => None,
    }
}

/// `true`, wenn der Vektor `(vx, vy)` im 45°-Sektor um `dir` liegt.
/// Der Nullvektor und alles hinter der Achse (Skalarprodukt <= 0) faellt weg.
fn in_direction_sector(vx: f64, vy: f64, dir: (i32, i32)) -> bool {
    let (dx, dy) = (dir.0 as f64, dir.1 as f64);
    if !vx.is_finite() || !vy.is_finite() {
        return false;
    }
    let len_v = vx.hypot(vy);
    let len_d = dx.hypot(dy);
    if len_v <= 0.0 || len_d <= 0.0 {
        return false;
    }
    let dot = vx * dx + vy * dy;
    if dot <= 0.0 {
        return false;
    }
    dot / (len_v * len_d) >= SECTOR_COS
}

/// Naechste filter-sichtbare Note im Sektor um `origin`.
/// `candidates` traegt `(Rang, MitteX, MitteY)`; der Ausgangsrang steht nicht
/// darin. Stabiler Gleichstands-Bruch: erst quadrierte Distanz, dann Rang.
fn nearest_in_direction(
    origin: (f64, f64),
    dir: (i32, i32),
    candidates: &[(usize, f64, f64)],
) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (rank, cx, cy) in candidates.iter().copied() {
        let vx = cx - origin.0;
        let vy = cy - origin.1;
        if !in_direction_sector(vx, vy, dir) {
            continue;
        }
        let dist2 = vx * vx + vy * vy;
        let replace = match best {
            None => true,
            Some((best_rank, best_dist)) => {
                dist2 < best_dist || (dist2 == best_dist && rank < best_rank)
            }
        };
        if replace {
            best = Some((rank, dist2));
        }
    }
    best.map(|(rank, _)| rank)
}

/// Obere linke Ecke einer per Tastatur gespawnten/bewegten Notiz:
/// Ausgangsbox plus eine Zettelgroesse plus Luecke in `dir`.
fn step_top_left(origin: Rect, dir: (i32, i32)) -> Point {
    let w = if origin.w > 0.0 {
        origin.w
    } else {
        NOTE_W_DEFAULT
    };
    let h = if origin.h > 0.0 {
        origin.h
    } else {
        NOTE_H_DEFAULT
    };
    Point::new(
        origin.x + dir.0 as f64 * (w + NAV_STEP_GAP),
        origin.y + dir.1 as f64 * (h + NAV_STEP_GAP),
    )
}

/// Hex-Zellgroesse aus der Fokus-Box: Zettel plus Luecke (adaptiv, damit
/// grosse Notizen keine Nachbarn ueberdecken).
fn hex_pitch(origin: Rect) -> (f64, f64) {
    let w = if origin.w > 0.0 { origin.w } else { NOTE_W_DEFAULT };
    let h = if origin.h > 0.0 { origin.h } else { NOTE_H_DEFAULT };
    (w + NAV_STEP_GAP, h + NAV_STEP_GAP)
}

/// Obere linke Ecke der Hex-Zelle (`col`, `row`): ungerade Reihen sind um
/// eine halbe Zelle versetzt (odd-r), damit Nachbarn automatisch Abstand
/// halten und niemand manuell aufraeumen muss.
fn hex_origin(col: i32, row: i32, pitch: (f64, f64)) -> Point {
    Point::new(
        col as f64 * pitch.0 + (row.abs() % 2) as f64 * pitch.0 * 0.5,
        row as f64 * pitch.1,
    )
}

/// Zelle zu einem Punkt (invers zu [`hex_origin`]).
fn hex_cell(point: Point, pitch: (f64, f64)) -> (i32, i32) {
    let row = (point.y / pitch.1).round() as i32;
    let col = (point.x / pitch.0 - (row.abs() % 2) as f64 * 0.5).round() as i32;
    (col, row)
}

/// Sechs Hex-Nachbarn (odd-r): Reihenfolge deterministisch (E, W, dann im
/// Uhrzeigersinn), damit Gleichstaende stabil brechen.
fn hex_neighbors(col: i32, row: i32) -> [(i32, i32); 6] {
    if row.abs() % 2 == 0 {
        [
            (col + 1, row),
            (col - 1, row),
            (col, row - 1),
            (col - 1, row - 1),
            (col, row + 1),
            (col - 1, row + 1),
        ]
    } else {
        [
            (col + 1, row),
            (col - 1, row),
            (col + 1, row - 1),
            (col, row - 1),
            (col + 1, row + 1),
            (col, row + 1),
        ]
    }
}

/// Naechste freie Hex-Zelle ab `ideal` in Richtung `dir`: Startzelle, sonst
/// der bestausgerichtete Nachbar (Skalarprodukt), hoechstens 12 Schritte.
/// `occupied` traegt belegte Zellmitten; eine Zelle gilt als belegt, wenn
/// eine Mitte naeher als 45 % der kleineren Pitch liegt. Deterministisch.
fn free_hex_cell(
    ideal: Point,
    dir: (i32, i32),
    pitch: (f64, f64),
    occupied: &[(f64, f64)],
) -> Point {
    fn is_free(center: Point, pitch: (f64, f64), occupied: &[(f64, f64)]) -> bool {
        let limit = pitch.0.min(pitch.1) * 0.45;
        !occupied.iter().any(|(x, y)| {
            ((x - center.x).powi(2) + (y - center.y).powi(2)).sqrt() < limit
        })
    }
    fn center_of(col: i32, row: i32, pitch: (f64, f64)) -> Point {
        let top = hex_origin(col, row, pitch);
        Point::new(top.x + pitch.0 * 0.5, top.y + pitch.1 * 0.5)
    }
    let (dx, dy) = (dir.0 as f64, dir.1 as f64);
    let mut cell = hex_cell(ideal, pitch);
    for _ in 0..12 {
        if is_free(center_of(cell.0, cell.1, pitch), pitch, occupied) {
            let top = hex_origin(cell.0, cell.1, pitch);
            return top;
        }
        let mut best: Option<((i32, i32), f64)> = None;
        for next in hex_neighbors(cell.0, cell.1) {
            let here = center_of(cell.0, cell.1, pitch);
            let there = center_of(next.0, next.1, pitch);
            let score = (there.x - here.x) * dx + (there.y - here.y) * dy;
            if best.map_or(true, |(_, s)| score > s) {
                best = Some((next, score));
            }
        }
        cell = best.map_or(cell, |(next, _)| next);
    }
    ideal
}

/// Ausgelieferte Rhai-Workflows (Quelle in `workflows/*.rhai`): Beim ersten
/// Start mit Store werden sie ins Workflow-Verzeichnis neben dem Store
/// kopiert (nur angelegt, nie ueberschrieben) — dort live editierbar.
const WORKFLOW_DEFAULTS: &[(&str, &str)] = &[
    (
        "brainstorm",
        include_str!("../../../workflows/brainstorm.rhai"),
    ),
    (
        "firstprinciples",
        include_str!("../../../workflows/firstprinciples.rhai"),
    ),
    (
        "kritisch",
        include_str!("../../../workflows/kritisch.rhai"),
    ),
    (
        "cluster",
        include_str!("../../../workflows/cluster.rhai"),
    ),
    (
        "konflikt",
        include_str!("../../../workflows/konflikt.rhai"),
    ),
];
/// Bedienhinweis der Command-Zeile — zugleich die Antwort auf `/help`.
const COMMAND_HELP: &str = "Command: /spawn [rolle] text legt eine Notiz in der Bildmitte an \
     (Rollen: statement, question, axiom, action, definition, code, beleg, ziel, entscheidung) \
     · /find text sucht und markiert Treffer (Ctrl+F ebenso; F3/Shift+F3 blaettert) \
     · /jump text sucht und springt zum ersten Treffer (ohne Suchdialog) \
     · /next springt zum naechsten Treffer der letzten Suche (zyklisch, wie F3) \
     · /role rolle|all filtert nach Rolle · /predicate praedikat|all filtert nach Kantenpraedikat \
     · /workspace name wechselt den Raum (Kamera wird persistiert) \
     · /move-to raum schiebt die Auswahl in einen anderen Raum (Ctrl+Z holt sie zurueck) \
     · /workflow name|off|list schaltet Denk-Workflows (brainstorm, firstprinciples, kritisch) \
     · /card create legt eine Karte aus der Auswahl an (Aufgabe Pflicht, Zettel je an/aus + verdeckt) \
     · /card edit <id> bearbeitet eine Karte \
     · /card remove <karten-id> <zettel-id> loest die Zettel-Bindung (Loesch-Guard) \
     · /link praedikat ziel verbindet Quelle (Auswahl, sonst juengster Zettel) mit dem Ziel (ID oder Inhalt) \
     · /newroom [name] legt einen Raum an und wechselt hinein (ohne Namen: Raum N) \
     · Enter = ausfuehren · Esc = abbrechen";

pub struct App {
    source: Option<Source>,
    label: String,
    overview: bool,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    scene: Option<Scene>,
    provenance: Option<Provenance>,
    /// Startpose fuer "Kamera zuruecksetzen".
    home_camera: Option<Camera>,
    cursor: PhysicalPosition<f64>,
    panning: bool,
    /// Laufender Pan, den der **linke** Knopf auf freier Flaeche gestartet
    /// hat. `None` beim Mittelklick-Pan: der loest keine Auswahl aus. Ein
    /// Links-Pan ohne Bewegung (unter [`DRAG_THRESHOLD_PX`]) gilt beim
    /// Loslassen als Klick auf leere Flaeche und hebt die Auswahl auf.
    left_pan: Option<LeftPan>,
    /// Zeigermodus des linken Knopfs (Auswaehlen/Box). Sitzungszustand,
    /// kein Store-Schluessel: er beschreibt die Bedienung, nicht den Inhalt.
    pointer_mode: PointerMode,
    /// Laufender Node-Zug mit den Ausgangsposen — `None` ausserhalb eines Zugs.
    drag: Option<DragState>,
    /// Laufendes Lasso (Ziehen auf leerer Flaeche): Start- und aktueller
    /// Punkt als Weltkoordinaten (`x1, y1, x2, y2`). `None` ausserhalb eines
    /// Lasso-Zugs. Die Auswahl entsteht erst beim Loslassen
    /// ([`App::finish_lasso`]).
    lasso: Option<(f64, f64, f64, f64)>,
    /// Laufendes Fly-Gleiten der Kamera (Steno `-F` + Richtungstaste).
    /// `None` heisst: die Kamera steht (Hop und Pan beenden es).
    fly: Option<FlyAnim>,
    /// Modifikatortasten (Ctrl/Shift) fuer die Mehrfachauswahl.
    modifiers: ModifiersState,
    /// Interaktionssitzung des Kerns (nur Store-Szenen): sie sammelt
    /// Verschiebungen als `Mutation::MoveObject` fuer den Host. Die Szene
    /// bleibt das lokale, sichtbare Modell; beide teilen die Raenge.
    session: Option<CanvasSession>,
    /// Kurzer Status fuer den Fenstertitel (Auswahl, Abbruch, nicht
    /// verfuegbare Aktionen).
    status: Option<String>,
    /// Laufende Command-Zeile (`/`): das Getippte ohne das Kommandozeichen.
    /// Enter fuehrt aus, Esc verwirft; der Slash steht nie im Puffer.
    command_query: String,
    command_active: bool,
    /// Laufende modale Suche (`Ctrl+F`): Anfrage und Modus. Waehrend der
    /// Suche gehoeren alle Tasten der Anfrage.
    search_query: String,
    search_active: bool,
    /// Treffer-Raenge der letzten Suche auf dieser Canvas-View, in
    /// Trefferreihenfolge (`thoughtloom_core::search::ranks_for_hits`). Sie
    /// bleiben nach dem Suchdialog stehen, damit [`App::search_next`] und
    /// [`App::search_prev`] ohne neue FTS-Abfrage weiterspringen koennen.
    /// Leer heisst: keine Trefferliste (noch nicht gesucht oder invalidiert).
    search_hits: Vec<usize>,
    /// Zeiger in [`App::search_hits`]: der zuletzt fokussierte Treffer.
    /// Nur gueltig, solange `search_hits` nicht leer ist.
    search_pos: usize,
    /// Anfrage der letzten Suche (`last_term`). Sie ueberlebt das Verwerfen
    /// der Trefferliste (Szenen-Neuaufbau, Workspace-Wechsel): `/next` sucht
    /// damit ohne neue Eingabe erneut und springt auf den ersten Treffer.
    /// Leer heisst: noch nie gesucht.
    search_term: String,
    /// Stand der CLI-Suche (`--search QUERY`): Trefferzahl und erste Treffer
    /// aus `thoughtloom_core::Database::search_fts`. `None` heisst: ohne Anfrage
    /// gestartet. Dieser Stand bleibt als initiale Statuszeile verfuegbar.
    search_report: Option<String>,
    /// Laufender inputd-Link (`--input-socket`); `None` ohne den Schalter.
    input: Option<InputSession>,
    /// Socket-Pfad, solange der Link noch nicht haengt. `main` ruft
    /// [`App::attach_input`] **vor** dem Eventloop, dort gibt es noch kein
    /// Fenster — und ohne Fenster keine X11-ID, die der Daemon zum Erkennen
    /// von thoughtloom braucht. Der Link wird deshalb erst in
    /// [`App::resumed`] aufgebaut, wenn das Fenster steht.
    pending_input: Option<PathBuf>,
    /// Weckt den Eventloop, wenn der inputd-Leser eine Nachricht hat.
    input_wake: Option<EventLoopProxy<InputWake>>,
    /// Laufende Textbearbeitung einer Node (Doppelklick); `None` = keine.
    editor: Option<Editor>,
    /// `true` direkt nach [`App::begin_edit`]: das Popup fordert den
    /// Tastaturfokus an, bis das TextEdit ihn hat — kein Extraklick noetig.
    editor_wants_focus: bool,
    /// Zeitpunkt eines von egui gewuenschten Nachzeichnens
    /// (`repaint_delay`, z. B. Cursor-Blink): der Loop wacht dafuer auf und
    /// zeichnet genau einen Frame — sonst stuende das Overlay bis zur
    /// naechsten Eingabe still (dunkles Popup bis Klick/Taste).
    repaint_at: Option<Instant>,
    /// Letzter Linksdruck fuer die Doppelklick-Erkennung.
    last_click: Option<(Instant, PhysicalPosition<f64>)>,
    dirty: bool,
    /// Bis hierhin laeuft der Poll/WaitUntil-Nachlauf nach einer Eingabe.
    active_until: Option<Instant>,
    last_frame_at: Option<Instant>,
    cpu_ms_ema: f64,
    fps_ema: f64,
    frames: u64,
    shut_down: bool,
    fatal: Option<String>,
    /// egui-Kontext für Editor-Overlay.
    egui_ctx: egui::Context,
    /// Zuletzt gezeichnetes Editor-Rechteck (logische Punkte). Klicks darin
    /// gehoeren dem Widget, nicht dem Canvas.
    overlay_rect: Option<egui::Rect>,
    /// Zuletzt gezeichnete Kartei-Seitenleiste (logische Punkte). Klicks darin
    /// gehoeren egui, nicht dem Canvas.
    kartei_rect: Option<egui::Rect>,
    /// Kartei-Sitzung (Ctrl+K): faellige Karten des aktuellen Workspace,
    /// aktuelle Karte und aufgedeckte OIDs. `None`, bis die Leiste erstmals
    /// geoeffnet wird.
    kartei: Option<KarteiSession>,
    /// `true`, solange die Kartei-Seitenleiste offen ist.
    kartei_open: bool,
    /// Gemerkte Kamerapose vor dem Kartei-Review (Block B): beim Oeffnen der
    /// Leiste gesichert, beim Schliessen/Ende (Esc) zurueckgeholt. `None`,
    /// solange keine Pose gesichert ist (mehrfaches Oeffnen ueberschreibt
    /// nicht blind — sie wird erst beim Ruecksprung verbraucht).
    kartei_pose: Option<Camera>,
    /// Laufender Karten-Dialog (`/card create`, `/card edit`, Block A):
    /// Aufgabe, Loesung, Zettel-Liste mit Mitgliedschaft + Verdeckung.
    /// `None` = kein Dialog. Modal wie Editor/Suche/Command.
    card_dialog: Option<CardDialog>,
    /// Zuletzt gezeichnetes Dialog-Rechteck (logische Punkte). Klicks darin
    /// gehoeren egui, nicht dem Canvas.
    card_dialog_rect: Option<egui::Rect>,
    /// Browser-Filter der Kartei-Seitenleiste (Block D): `true` = nur
    /// faellige Karten, `false` = alle Karten des Workspace.
    kartei_due_only: bool,
    /// Browser-Set-Auswahl (Block D): `None` = alle Sets, sonst die Set-ID.
    kartei_set_filter: Option<String>,
    /// Im Browser ausgewaehlte Karte (Karten-ID) fuer die Aktionen
    /// Lernen/Bearbeiten/Loeschen/Suspendieren.
    kartei_selected: Option<String>,
    /// Browser-Cache (Block D): alle lebenden Karten des Workspace plus
    /// Sets. Wird beim Oeffnen und nach jeder Review/Skip/Lern-Aktion ueber
    /// [`App::refresh_kartei_browser`] neu geladen — nicht pro Frame.
    kartei_cards: Vec<Card>,
    kartei_sets: Vec<thoughtloom_kartei::model::CardSet>,
    /// Zettelzahl je Karte (Karten-ID -> Szenen-Nodes aus der Live-Aufloesung,
    /// sonst Fallback). Gehoert zum Browser-Cache.
    kartei_zettel: HashMap<String, usize>,
    /// Set-Mitgliedschaft je Set (Set-ID -> Karten-IDs) fuer den
    /// Browser-Filter. Gehoert zum Browser-Cache.
    kartei_set_members: HashMap<String, HashSet<String>>,
    /// Raeume des Stores fuer die Umschaltleiste (Raum-Buttons) und `/workspace`.
    /// Leer ohne Store-Provenienz oder vor dem Laden in `resumed`.
    workspace_options: Vec<String>,
    /// Rhai-Denk-Workflows (`workflows/*.rhai` neben dem Store): genau einer
    /// aktiv oder keiner; feuert bei erstellten Nodes
    /// ([`App::run_workflow_for`]). Ohne Store leer und stumm.
    workflows: WorkflowEngine,
    /// Auswahl beim letzten sync_scene (Objekt-IDs) fuer Selection-Change-Trigger.
    previous_selection: HashSet<String>,
    /// Zuletzt gezeichnete Workspace-Leiste (logische Punkte). Klicks darin
    /// gehoeren egui, nicht dem Canvas.
    workspace_rect: Option<egui::Rect>,
    /// Zuletzt gezeichnete untere Leiste (Zeigermodus-Knoepfe + Kurzhilfe).
    /// Sie wird immer gezeichnet, wenn Fenster und Renderer stehen; Klicks
    /// darin gehoeren egui.
    modes_rect: Option<egui::Rect>,
    /// Eingabepuffer der Menue-Befehlszeile (ohne fuehrendes `/`): `Enter` oder
    /// der Ausfuehren-Knopf laeuft ueber [`App::execute_command`], also durch
    /// dieselbe Command-Abfertigung wie `/` — keine zweite Logik.
    menu_command: String,
    /// Zuletzt gezeichnete obere Menue-Leiste (logische Punkte). Klicks darin
    /// gehoeren egui, nicht dem Canvas; nicht modal wie die untere Leiste.
    menu_rect: Option<egui::Rect>,
    egui_state: Option<egui_winit::State>,
}

/// Was der **linke** Knopf auf der Flaeche ausloest.
///
/// Zwei Zustaende, ein Umschalter ([`App::cycle_pointer_mode`], Laptop `M`,
/// Steno `-S`, zwei Knoepfe in der unteren Leiste). Vorgabe ist
/// [`PointerMode::Select`]: der produktive Modus (Zettel greifen, bewegen,
/// bearbeiten; freie Flaeche schiebt die Kamera).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerMode {
    /// Vorgabe: Klick/Zug auf einem Zettel waehlt und bewegt die Auswahl
    /// (Doppelklick bearbeitet), ein Zug auf freier Flaeche schiebt die
    /// Kamera, ein Klick dort hebt die Auswahl auf.
    Select,
    /// Jeder Zug zieht ein Auswahl-Rechteck auf — auch **ueber** Zetteln, wo
    /// der Auswahl-Modus stattdessen greift. Kein Zettel-Zug, kein
    /// Doppelklick-Edit.
    Box,
}

impl PointerMode {
    /// Alle Modi in Umschalt-Reihenfolge (Reihenfolge des Umschalters).
    const ALL: [PointerMode; 2] = [PointerMode::Select, PointerMode::Box];

    /// Der naechste Modus im Kreis ([`Self::ALL`] ist der Kreis).
    fn next(self) -> PointerMode {
        match self {
            PointerMode::Select => PointerMode::Box,
            PointerMode::Box => PointerMode::Select,
        }
    }

    /// Beschriftung des Knopfs in der Leiste (deutsch, ohne Umlaute wie der
    /// Rest der Oberflaeche).
    fn label(self) -> &'static str {
        match self {
            PointerMode::Select => "Auswaehlen",
            PointerMode::Box => "Box",
        }
    }

    /// Was der Modus mit einem Zug tut — Statuszeile und Leiste zeigen den
    /// Satz, damit der Modus nicht geraten werden muss.
    fn hint(self) -> &'static str {
        match self {
            PointerMode::Select => "Zettel = bewegen, freie Flaeche = Kamera schieben",
            PointerMode::Box => "Zug ueberall = Auswahl-Rechteck",
        }
    }
}


/// Was ein Linksdruck ausloest — die Entscheidung aus Zeigermodus und
/// Treffer, als reine Funktion ([`pointer_gesture`]) und damit ohne GPU und
/// ohne Fenster pruefbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerGesture {
    /// Zettel-Zug: Auswahl bewegen (nur mit Treffer, nur im Auswahl-Modus).
    Drag,
    /// Auswahl-Rechteck aufziehen ([`App::finish_lasso`] entscheidet beim
    /// Loslassen).
    Lasso,
    /// Kamera schieben ([`App::begin_middle_pan`]) — freie Flaeche im
    /// Auswahl-Modus und die mittlere Taste.
    Pan,
}

/// Zeigergeste eines Linksdrucks: der Auswahl-Modus unterscheidet nach
/// Treffer (Zettel = Zug, freie Flaeche = Kamera schieben), Box zieht immer
/// ein Rechteck.
fn pointer_gesture(mode: PointerMode, hit: Option<usize>) -> PointerGesture {
    match mode {
        PointerMode::Select => match hit {
            Some(_) => PointerGesture::Drag,
            None => PointerGesture::Pan,
        },
        PointerMode::Box => PointerGesture::Lasso,
    }
}

/// Laufender Links-Pan auf freier Flaeche: Startpunkt und die Schwelle.
struct LeftPan {
    /// Fensterpunkt, an dem der linke Knopf gedrueckt wurde.
    start: PhysicalPosition<f64>,
    /// `true`, sobald die Bewegung die Klickschwelle ueberschritten hat —
    /// darunter gilt das Loslassen als Klick (Auswahl aufheben).
    moved: bool,
}

/// Laufender Node-Zug: Weltanker beim Druck plus die Ausgangsposen der
/// ausgewaehlten Nodes. `origins` sind Raenge in [`Scene::instances`].
struct DragState {
    /// Weltpunkt, an dem die Maustaste gedrueckt wurde.
    anchor: Point,
    /// Rang und obere linke Ecke (Weltkoordinaten) beim Druck.
    origins: Vec<(usize, Point)>,
    /// `true`, sobald die Bewegung die Klickschwelle ueberschritten hat.
    moved: bool,
}

/// Laufendes Fly-Gleiten der Kamera (`Command::Fly`, Steno `-F` +
/// Richtungstaste): Startpunkt, Zielpunkt und Startzeit. Der Fortschritt
/// kommt aus der verstrichenen Zeit (OutCubic, siehe [`out_cubic`]), nicht aus
/// der Bildrate — ein Frame-Aussetzer verkuerzt die Bewegung, statt sie zu
/// verlangsamen. `None` heisst: die Kamera steht.
#[derive(Clone, Copy, Debug)]
struct FlyAnim {
    /// Kameramitte beim Start des Gleits.
    from: Point,
    /// Zielmitte (Mitte der Note in der Richtung).
    to: Point,
    /// Startzeitpunkt; die verstrichene Zeit ist der Fortschritt.
    started: Instant,
    /// Kameramitte, die dieses Gleiten zuletzt geschrieben hat. Steht dort
    /// etwas anderes, hat ein anderer Weg die Kamera uebernommen (Pan, Zoom,
    /// Sprung, Fit) — dann endet das Gleiten, statt die Kamera
    /// zurueckzuziehen.
    last: Point,
}

/// OutCubic-Ease (`1 - (1 - t)^3`, `t` auf 0..1 geklemmt): schnell los, weich
/// ankommen — dieselbe Kurve wie im Vorbild.
fn out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Laufende Textbearbeitung einer Node.
///
/// Es gibt kein Widget: der Entwurf liegt hier, sichtbar wird er ueber
/// [`Scene::set_node_content`] im Textpass (die bearbeitete Node wird ohne
/// Boxhoehe gelegt). Beim Abschluss entsteht aus dem Puffer genau eine
/// typisierte Mutation (`thoughtloom_core::Mutation::SetContent`); bis dahin ist
/// nichts persistiert — den Puffer schreibt beim Beenden
/// [`Provenance::commit`].
/// Editor-Zustand: egui verwaltet Text und Cursor intern, wir halten nur
/// Rang, Objekt-ID und Original für Cancel.
struct Editor {
    /// Rang der bearbeiteten Node (Index in [`Scene::instances`]).
    rank: usize,
    /// Kurzform der Objekt-ID fuer den Status (`synthetisch#3` ohne Store).
    object: String,
    /// Entwurf — egui::TextEdit arbeitet mit `&mut String`.
    text: String,
    /// Stand beim Beginn der Bearbeitung — Escape stellt ihn wieder her.
    original: String,
}

/// Laufender Karten-Dialog (`/card create`, `/card edit`, Block A).
///
/// Ein Zettelnetz-Ausschnitt wird zusammengebaut: **Aufgabe** (Pflicht),
/// **Loesung** (leer erlaubt) und die Zettel-Liste, in der je Zettel zwei
/// Schalter stehen — Mitgliedschaft (an/aus) und verdeckt/sichtbar
/// (Default sichtbar). Beim **Anlegen** wird der Ausschnitt aus den
/// gewaehlten Zetteln ueber [`thoughtloom_kartei::bounding_box`] berechnet
/// (fit-to-selection); beim **Bearbeiten** bleibt der gespeicherte
/// Ausschnitt (sonst verschuebe sich die Karte bei jedem Edit).
///
/// Der Zustand ist bewusst flach und komplett: der egui-Pass zeichnet nur,
/// alle Aenderungen kommen aus [`App::card_dialog_key`] und den Widget-
/// Antworten desselben Passes.
struct CardDialog {
    /// Kennung der bearbeiteten Karte; `None` beim Anlegen.
    id: Option<String>,
    /// Aufgabenstellung (Pflicht).
    aufgabe: String,
    /// Loesung (leer erlaubt — dann gibt es nur das Aufdecken).
    loesung: String,
    /// Zettel im Dialog: OID, erster Zeilen-Anzeigetext, Mitgliedschaft,
    /// verdeckt. Die Liste enthaelt **alle** Zettel der View in
    /// Zeichenreihenfolge; nicht ausgewaehlte bleiben sichtbar grau.
    items: Vec<CardDialogItem>,
    /// Position des fokussierten Listeneintrags (Index in `items`), 0-basiert.
    focus: Option<usize>,
    /// Rand in Weltkoordinaten um die Auswahl beim Anlegen
    /// (fit-to-selection, wie im Vorbild).
    region_pad: f64,
}

/// Ein Zettel im Karten-Dialog.
struct CardDialogItem {
    oid: String,
    /// Kurzform des Inhalts fuer die Liste (eine Zeile, begrenzt).
    label: String,
    /// Mitgliedschaft an/aus.
    member: bool,
    /// Verdeckt/sichtbar. **Default: sichtbar.**
    hidden: bool,
}


/// Content-abgeleitete Zettelhoee einer Node: Box und Text aus der Szene,
/// die Metrik (Schrift, Zeilenhoehe, Umbruch) aus dem Textpass.
///
/// `None`, wenn der Rang keine Text-Node ist — Bild-Nodes und unbekannte
/// Raenge (siehe [`Scene::node_content`]); sie behalten ihre Box.
fn node_height_for(renderer: &Renderer, scene: &Scene, rank: usize) -> Option<f32> {
    let text = scene.node_content(rank)?;
    let role = scene.node_role(rank);
    let node_width = scene.instances.get(rank)?.size[0];
    Some(renderer.text().height_for_content(text, node_width, role))
}

/// Hoehen aller Nodes aus dem Inhalt setzen — dieselbe Hoehe in Szene und
/// Sitzung (gleiche Raenge), danach die Szenengrenzen nachziehen.
///
/// Wird beim Laden und nach jedem Neuaufbau der Szene gebraucht: die
/// Platzierung kennt nur den Default (`h = 0`), die Hoehe entsteht aus dem
/// Text. Es entsteht keine Mutation — nichts davon geht in den Store.
fn apply_node_heights(
    renderer: &Renderer,
    scene: &mut Scene,
    mut session: Option<&mut CanvasSession>,
) {
    for rank in 0..scene.len() {
        let Some(height) = node_height_for(renderer, scene, rank) else {
            continue;
        };
        scene.set_node_height(rank, height);
        if let Some(session) = session.as_deref_mut() {
            session.set_node_height(rank, height as f64);
        }
    }
    scene.recompute_bounds();
}

impl App {
    pub fn new(source: Source, label: String, overview: bool) -> App {
        App {
            source: Some(source),
            label,
            overview,
            window: None,
            renderer: None,
            scene: None,
            provenance: None,
            home_camera: None,
            cursor: PhysicalPosition::new(0.0, 0.0),
            panning: false,
            left_pan: None,
            pointer_mode: PointerMode::Select,
            drag: None,
            lasso: None,
            fly: None,
            modifiers: ModifiersState::default(),
            session: None,
            status: None,
            input: None,
            pending_input: None,
            input_wake: None,
            command_query: String::new(),
            command_active: false,
            search_query: String::new(),
            search_active: false,
            search_hits: Vec::new(),
            search_pos: 0,
            search_term: String::new(),
            search_report: None,
            editor: None,
            editor_wants_focus: false,
            repaint_at: None,
            last_click: None,
            dirty: false,
            active_until: None,
            last_frame_at: None,
            cpu_ms_ema: 0.0,
            fps_ema: 0.0,
            frames: 0,
            fatal: None,
            shut_down: false,
            egui_ctx: egui::Context::default(),
            overlay_rect: None,
            kartei_rect: None,
            kartei: None,
            kartei_open: false,
            kartei_pose: None,
            card_dialog: None,
            card_dialog_rect: None,
            kartei_due_only: true,
            kartei_set_filter: None,
            kartei_selected: None,
            kartei_cards: Vec::new(),
            kartei_sets: Vec::new(),
            kartei_zettel: HashMap::new(),
            kartei_set_members: HashMap::new(),
            workspace_options: Vec::new(),
            workflows: WorkflowEngine::new(""),
            previous_selection: HashSet::new(),
            workspace_rect: None,
            modes_rect: None,
            menu_command: String::new(),
            menu_rect: None,
            egui_state: None,
        }
    }

    /// Uebernimmt den Stand der CLI-Suche (`--search QUERY`). Die Treffer hat
    /// der Aufrufer schon ueber `thoughtloom_core::Database::search_fts` gelesen;
    /// hier landet nur die fertige Statuszeile.
    pub fn set_search_report(&mut self, report: Option<String>) {
        self.search_report = report;
    }

    /// Exit-Code nach `run_app`: `FAILURE`, wenn der Aufbau abgebrochen ist.
    pub fn exit_code(&self) -> ExitCode {
        if self.fatal.is_some() {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }

    fn fail(&mut self, message: String) {
        if self.fatal.is_none() {
            eprintln!("thoughtloom-render: {message}");
        }
        self.fatal = Some(message);
    }

    /// Haengt den inputd-Link an die App: startet den Leserthread
    /// ([`crate::input`]), der den Socket selbst verbindet und bei fehlendem
    /// Daemon mit Backoff wartet.
    ///
    /// Wird aus `main` vor `run_app` gerufen. `Some` gibt es nur, wenn der
    /// Thread nicht startet (den Text protokolliert `main`); ein noch
    /// fehlender Socket ist kein Fehler, sondern der Zustand "wartet" im
    /// Fenstertitel.
    /// Merkt sich den inputd-Pfad. Der Link selbst entsteht in [`App::resumed`],
    /// weil erst dort das Fenster und damit die X11-ID existiert, die der
    /// Daemon zum Erkennen von thoughtloom braucht. Frueher lief der Aufbau hier
    /// — dann war `self.window` immer `None` und es ging nie eine
    /// `hello`-Meldung an den Daemon.
    pub fn attach_input(&mut self, path: &Path, wake: EventLoopProxy<InputWake>) {
        self.pending_input = Some(path.to_path_buf());
        self.input_wake = Some(wake);
    }

    /// Baut den inputd-Link auf, sobald das Fenster existiert. Idempotent:
    /// ein zweiter Aufruf (etwa ein weiteres `resumed`) tut nichts.
    fn attach_input_now(&mut self) {
        if self.input.is_some() {
            return;
        }
        let Some(path) = self.pending_input.take() else {
            return;
        };
        let Some(wake) = self.input_wake.take() else {
            return;
        };
        let window = self.window.as_deref().and_then(Self::window_handle_id);
        let connected = match window {
            Some(id) => input::connect_for_window(&path, id, wake),
            None => input::connect(&path, wake),
        };
        match connected {
            Ok(session) => self.input = Some(session),
            Err(failure) => {
                let line = failure.status_line();
                self.status = Some(line.clone());
                eprintln!("thoughtloom-render: {line}");
            }
        }
    }

    /// X11-Fenster-ID (`0x…`) des winit-Fensters.
///
/// Nur unter X11: Wayland hat keine globalen Fenster-IDs, dort bleibt der
/// Daemon bei der WM_CLASS-Heuristik.
fn window_handle_id(window: &Window) -> Option<u64> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => Some(handle.window as u64),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get() as u64),
        _ => None,
    }
}

/// Sichtbaren Zustand als geaendert melden: naechster Frame wird
    /// gezeichnet, der Loop bleibt kurz aktiv.
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.active_until = Some(Instant::now() + IDLE_TAIL);
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Zeichnet einen Frame. Wird ausschliesslich aus
    /// [`WindowEvent::RedrawRequested`] gerufen — winit schickt das Ereignis
    /// auf unsere Anforderung (siehe [`App::mark_dirty`]) **oder** wenn die
    /// Oberflaeche neu zu zeichnen ist, etwa nachdem das Fenster wieder
    /// sichtbar wurde (X11 `Expose`). Deshalb wird hier nicht erneut auf
    /// `dirty` geprueft: ein liegengebliebener Ausschnitt soll nicht leer
    /// bleiben.
    ///
    /// `pre_present_notify` wird bewusst **nicht** gerufen: auf Wayland
    /// fordert es einen Frame-Callback an, der sofort das naechste
    /// `RedrawRequested` nach sich zieht — und damit genau die
    /// Dauer-Renderschleife, die dieser Renderer vermeidet.
    fn redraw(&mut self) {
        // Laufendes Fly-Gleiten zuerst: Kamera fuer diesen Frame setzen, bevor
        // Overlay, Culling und Upload sie lesen.
        self.advance_fly();
        // egui-Overlay zuerst: Editor (viewport-zentriert), Kartei, Workspace
        // und die kurze Hilfe-Leiste. Laeuft immer bei Fenster+Renderer, damit
        // Zentrierung und Hilfe auch nach Resize stimmen; Draw-Daten liefern
        // Commit/Verwerfen des Editors nach.
        if self.window.is_some() && self.renderer.is_some() {
            self.update_overlay();
        }
        // Erst Culling auf "sichtbares Rechteck plus Rand", dann der Upload
        // genau dieser Instanzen. Der Scope trennt die Borrows von der
        // Auswertung, damit die Fehlerzweige `self` wieder anfassen duerfen.
        let outcome = {
            let (Some(renderer), Some(scene)) =
                (self.renderer.as_mut(), self.scene.as_mut())
            else {
                return;
            };
            let viewport = renderer.viewport();
            scene.cull(viewport, CULL_MARGIN_PX);
            // Auswahl als Farbraum im Node-Pass: nur die Frame-Kopien werden
            // umgefaerbt, die Grundfarben bleiben unberuehrt. Suchtreffer
            // (/find, Ctrl+F) bekommen danach ihren eigenen Rahmen — die
            // Auswahl behaelt Vorrang.
            scene.highlight_selection(renderer.is_srgb());
            scene.highlight_search_results(renderer.is_srgb());
            renderer.render(scene)
        };

        match outcome {
            Ok(stats) => {
                self.dirty = false;
                self.record(&stats);
            }
            Err(SurfaceIssue::Outdated) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.reconfigure();
                }
            }
            Err(SurfaceIssue::Lost) => {
                let window = self.window.clone();
                if let (Some(renderer), Some(window)) = (self.renderer.as_mut(), window) {
                    if let Err(err) = renderer.recreate_surface(window) {
                        self.fail(format!("Surface verloren und nicht neu erzeugbar: {err}"));
                    }
                }
            }
            Err(SurfaceIssue::Skipped) => {
                // Fenster verdeckt oder Surface-Timeout. Kein Frame moeglich —
                // deshalb `dirty` loeschen und den Loop schlafen legen. Sonst
                // wuerde `about_to_wait` endlos neu anfordern. Geweckt wird
                // ueber `Occluded(false)`/`Focused(true)` oder die naechste
                // Eingabe.
                self.dirty = false;
                self.active_until = None;
            }
            Err(SurfaceIssue::Failed) => {
                self.fail("Validierungsfehler beim Abholen des Swapchain-Bildes".to_string());
            }
        }
    }

    fn record(&mut self, stats: &FrameStats) {
        let now = Instant::now();
        self.cpu_ms_ema = ema(self.cpu_ms_ema, stats.cpu_ms, EMA_ALPHA);

        if let Some(last) = self.last_frame_at {
            let dt = now.duration_since(last).as_secs_f64();
            // Grosse Abstaende sind Leerlauf, keine Bildrate.
            if dt > 0.0 && dt < 0.5 {
                let fps = 1.0 / dt;
                self.fps_ema = if self.fps_ema > 0.0 {
                    ema(self.fps_ema, fps, EMA_ALPHA)
                } else {
                    fps
                };
            }
        }
        self.last_frame_at = Some(now);
        self.frames += 1;

        self.update_title(stats);
    }

    fn update_title(&self, stats: &FrameStats) {
        let (Some(window), Some(scene)) = (&self.window, &self.scene) else {
            return;
        };
        let text = if stats.text_suppressed {
            "Text aus (LOD)".to_string()
        } else {
            format!("{} Textquads", stats.text_quads)
        };
        let mut state = format!("{} gewaehlt", scene.selection_count());
        if self.editor.is_some() {
            state.push_str(TITLE_MARK_EDITOR);
        }
        // Die Modal-Marker sind der Vertrag mit `lapwing-desktop` (siehe
        // `TITLE_MARK_*`): sie schalten dort Strokes von Chords auf Text.
        if self.search_active {
            state.push_str(TITLE_MARK_SEARCH);
        }
        if self.command_active {
            state.push_str(TITLE_MARK_COMMAND);
        }
        // Der Karten-Dialog ist ebenso modal: Strokes muessen dort Text
        // sein, nicht Chords. Derselbe Suffix-Vertrag mit `lapwing-desktop`.
        if self.card_dialog.is_some() {
            state.push_str(" · Karte");
        }
        if self.kartei_open {
            match self.kartei.as_ref() {
                Some(kartei) => {
                    state.push_str(&format!(
                        " · Kartei {}/{}",
                        kartei.pos().min(kartei.queue_len()),
                        kartei.queue_len()
                    ));
                }
                None => state.push_str(" · Kartei"),
            }
        }
        if self.session.as_ref().map_or(false, |session| session.is_dirty()) {
            state.push_str(" · ungespeichert");
        }
        if let Some(status) = &self.status {
            state.push_str(" · ");
            state.push_str(status);
        }
        // Der Zeigermodus steht dauerhaft im Titel: er aendert, was der linke
        // Knopf tut — ohne Anzeige waere ein Zug im falschen Modus ein
        // Raetsel. Reihenfolge wie im Umschalter (Auswaehlen -> Box).
        state.push_str(" · Zeiger: ");
        state.push_str(self.pointer_mode.label());
        // Zustand des inputd-Links steht dauerhaft im Titel: verbunden bzw.
        // getrennt (mit Grund) — auch ohne laufenden Daemon.
        if let Some(input) = &self.input {
            state.push_str(" · ");
            state.push_str(&input.status_line());
        }
        window.set_title(&format!(
            "thoughtloom-render — {}/{} Nodes · {} Kanten ({}) · {} · {:.2} ms CPU · {:.0} fps · \
             zoom {:.3} · LOD {} · {} · {}",
            stats.visible,
            scene.len(),
            stats.edges,
            stats.edge_lod.label(),
            text,
            self.cpu_ms_ema,
            self.fps_ema,
            scene.camera.zoom,
            scene.lod().label(),
            self.label,
            state
        ));
    }

    fn on_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        let previous = self.cursor;
        self.cursor = position;
        if self.lasso.is_some() {
            // Nur die Ecke nachziehen — die Weltkoordinaten kommen aus
            // derselben Projektion wie der Startpunkt.
            if let Some(world) = self.cursor_world(position) {
                if let Some(lasso) = self.lasso.as_mut() {
                    lasso.2 = world.x;
                    lasso.3 = world.y;
                }
                self.mark_dirty();
            }
            return;
        }
        if self.drag.is_some() {
            self.update_drag();
            return;
        }
        if !self.panning {
            return;
        }
        let dx = position.x - previous.x;
        let dy = position.y - previous.y;
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        // Links-Pan: erst ab der Klickschwelle ist es ein Zug. Darunter bleibt
        // das Loslassen ein Klick (Auswahl aufheben).
        if let Some(pan) = self.left_pan.as_mut() {
            if !pan.moved {
                let sx = position.x - pan.start.x;
                let sy = position.y - pan.start.y;
                if (sx * sx + sy * sy).sqrt() >= DRAG_THRESHOLD_PX {
                    pan.moved = true;
                }
            }
        }
        // Der Inhalt folgt dem Maus-Delta (Kamera-Primitive aus thoughtloom-core).
        if let Some(scene) = self.scene.as_mut() {
            scene.camera.pan_pixels(dx, dy);
        }
        self.mark_dirty();
    }

    /// Weltpunkt unter einem Fensterpunkt — ueber Kamera und Viewport der
    /// Szene, also dieselbe Projektion wie Culling und Hit-Test.
    fn cursor_world(&self, screen: PhysicalPosition<f64>) -> Option<Point> {
        let scene = self.scene.as_ref()?;
        let viewport = self.renderer.as_ref().map(Renderer::viewport)?;
        Some(scene.camera.screen_to_world(Point::new(screen.x, screen.y), viewport))
    }

    /// Das laufende Lasso in egui-Punkten (logisch, Ursprung links oben) —
    /// `None` ohne Lasso, ohne Szene oder ohne Renderer.
    ///
    /// Die Weltkoordinaten des Lassos gehen durch dieselbe Kamera/Viewport-
    /// Projektion wie Culling und Hit-Test (nur umgekehrt); der Faktor des
    /// Fensters macht aus Geraetepixeln die logischen Punkte, in denen egui
    /// zeichnet.
    fn lasso_screen_rect(&self) -> Option<egui::Rect> {
        let (x1, y1, x2, y2) = self.lasso?;
        let scene = self.scene.as_ref()?;
        let viewport = self.renderer.as_ref().map(Renderer::viewport)?;
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        let a = scene.camera.world_to_screen(Point::new(x1, y1), viewport);
        let b = scene.camera.world_to_screen(Point::new(x2, y2), viewport);
        let min = egui::pos2(
            (a.x.min(b.x) / scale) as f32,
            (a.y.min(b.y) / scale) as f32,
        );
        let max = egui::pos2(
            (a.x.max(b.x) / scale) as f32,
            (a.y.max(b.y) / scale) as f32,
        );
        Some(egui::Rect::from_min_max(min, max))
    }

    /// `true`, wenn Ctrl oder Shift gedrueckt ist (Mehrfachauswahl).
    fn multi_select(&self) -> bool {
        self.modifiers.control_key() || self.modifiers.shift_key()
    }

    /// `true`, wenn ein **modales** egui-Overlay im Bild ist: Editor,
    /// Karten-Dialog, Kartei-Leiste oder Workspace-Leiste (Raum-Buttons).
    /// Die Guards (Bookmarks, Chords) lesen das und lassen dem Dialog den
    /// Vortritt; die untere Zeigermodus-Leiste ist **nicht** modal und zaehlt
    /// hier bewusst nicht mit ([`App::egui_has_widgets`]).
    fn overlay_active(&self) -> bool {
        self.editor.is_some()
            || self.card_dialog.is_some()
            || self.kartei_open
            || self.workspace_bar_visible()
    }

    /// `true`, wenn egui ueberhaupt Widgets im Bild hat — modale Overlays
    /// ([`App::overlay_active`]), die untere Leiste mit den Zeigermodus-
    /// Knoepfen oder die obere Menue-Leiste. Nur dann darf egui Ereignisse
    /// bekommen; sonst bliebe der Knopf unklickbar. Die Menue-Leiste wird
    /// immer gezeichnet, sobald Fenster und Renderer stehen.
    fn egui_has_widgets(&self) -> bool {
        self.overlay_active() || self.modes_rect.is_some() || self.menu_rect.is_some()
    }

    /// `true`, wenn die Workspace-Umschaltleiste gezeichnet wird: Store-Herkunft
    /// mit mindestens einem bekannten Raum.
    fn workspace_bar_visible(&self) -> bool {
        matches!(self.provenance, Some(Provenance::Store { .. }))
            && !self.workspace_options.is_empty()
    }

    /// `true`, wenn der Mauszeiger im zuletzt gezeichneten Editor-Fenster,
    /// im Karten-Dialog, in der Kartei-Seitenleiste, in der Workspace-Leiste,
    /// in der oberen Menue-Leiste oder in der unteren Zeigermodus-Leiste steht. Klicks dort gehoeren egui
    /// (Textcursor, Auswahl, Buttons), nicht dem Canvas — sonst schloesse
    /// jeder Klick in den Text die Bearbeitung.
    ///
    /// egui rechnet in logischen Punkten, der Cursor kommt in physischen
    /// Pixeln: der Skalierungsfaktor kommt vom Fenster.
    fn cursor_in_overlay(&self) -> bool {
        let Some(window) = self.window.as_ref() else {
            return false;
        };
        let scale = window.scale_factor();
        let at = egui::pos2((self.cursor.x / scale) as f32, (self.cursor.y / scale) as f32);
        if let Some(rect) = self.overlay_rect {
            if rect.contains(at) {
                return true;
            }
        }
        if let Some(rect) = self.card_dialog_rect {
            if rect.contains(at) {
                return true;
            }
        }
        if let Some(rect) = self.kartei_rect {
            if rect.contains(at) {
                return true;
            }
        }
        if let Some(rect) = self.workspace_rect {
            if rect.contains(at) {
                return true;
            }
        }
        if let Some(rect) = self.menu_rect {
            if rect.contains(at) {
                return true;
            }
        }
        if let Some(rect) = self.modes_rect {
            if rect.contains(at) {
                return true;
            }
        }
        false
    }

    /// Linke Maustaste gedrueckt: Zeigerpunkt und Treffer holen, dann
    /// [`App::begin_gesture`] entscheiden lassen.
    ///
    /// Ein Druck im egui-Overlay (Editor, Kartei, Leisten) gehoert dem Widget
    /// und kommt hier nicht an.
    fn on_left_press(&mut self) {
        // Ein Druck im Editor-Fenster gehoert dem Widget: egui setzt dort den
        // Textcursor. Sonst wuerde derselbe Druck die Bearbeitung schliessen.
        if self.cursor_in_overlay() {
            // egui bekommt den Druck ueber `route_to_egui` und setzt dort den
            // Textcursor; der Canvas braucht dafuer nur einen neuen Frame.
            self.mark_dirty();
            return;
        }
        let double = self.is_double_click();
        let Some(world) = self.cursor_world(self.cursor) else {
            return;
        };
        let hit = self
            .scene
            .as_ref()
            .and_then(|scene| scene.grid.hit_test(world));
        self.begin_gesture(world, hit, double);
    }

    /// Druck ausfuehren: Auswahl setzen und ggf. einen Zug beginnen.
    ///
    /// Was der Druck ausloest, entscheidet der Zeigermodus
    /// ([`pointer_gesture`]): im Auswahl-Modus (Vorgabe) setzt der Klick auf
    /// einen Zettel die Auswahl und ein Zug bewegt sie, auf freier Flaeche
    /// schiebt der Zug die Kamera ([`App::begin_middle_pan`], derselbe Weg wie
    /// die mittlere Taste); im Box-Modus zieht jeder Zug ein Auswahl-Rechteck
    /// auf.
    ///
    /// Im Auswahl-Modus: ohne Modifikator ersetzt der Klick die Auswahl; ist
    /// die Node schon ausgewaehlt, bleibt die Mehrfachauswahl stehen
    /// (Gruppenzug). Ctrl schaltet den Node um, Shift nimmt ihn dazu.
    ///
    /// Ein Doppelklick auf eine Node startet statt des Zugs die
    /// Textbearbeitung ([`App::begin_edit`]) — nur im Auswahl-Modus; ein
    /// Druck daneben schliesst eine laufende Bearbeitung ab.
    ///
    /// `world` ist der Weltpunkt des Drucks, `hit` der Treffer dort (aus
    /// [`Scene::grid`], vom Aufrufer — so bleibt der Weg ohne Renderer
    /// pruefbar), `double` die Doppelklick-Erkennung.
    fn begin_gesture(&mut self, world: Point, hit: Option<usize>, double: bool) {
        // Jeder Druck beendet eine laufende Bearbeitung — auch der Doppelklick
        // auf eine andere Node. Die Meldung dazu bleibt neben der neuen
        // Auswahl stehen.
        let was_editing = self.editor.is_some();
        self.edit_commit();
        let committed = if was_editing { self.status.take() } else { None };
        // Freie Flaeche im Auswahl-Modus: der Zug schiebt die Kamera —
        // derselbe Weg wie der Mittelklick. Keine Auswahlwirkung, kein
        // Editor; ein Loslassen ohne Bewegung hebt die Auswahl auf
        // ([`App::on_left_release`]).
        if pointer_gesture(self.pointer_mode, hit) == PointerGesture::Pan {
            self.begin_middle_pan();
            self.left_pan = Some(LeftPan {
                start: self.cursor,
                moved: false,
            });
            self.append_status(committed);
            return;
        }
        // Doppelklick-Edit nur im Auswahl-Modus: Box zieht Rechtecke — dort
        // waere ein Editor-Fenster eine zweite Bedeutung desselben Drucks.
        if double && self.pointer_mode == PointerMode::Select {
            if let Some(rank) = hit {
                if let Some(scene) = self.scene.as_mut() {
                    scene.select_only(rank);
                }
                self.panning = false;
                self.drag = None;
                self.lasso = None;
                self.begin_edit(rank);
                self.append_status(committed);
                return;
            }
        }
        // Klick-Reveal (Block B): ein Klick auf einen kartei-verdeckten
        // Zettel deckt genau diesen auf, statt ihn auszuwaehlen/zu ziehen.
        // Hit-Test wie die Auswahl (`Scene::grid.hit_test`), derselbe Weg.
        // Gilt im Auswahl- **und** Box-Modus (beide kennen den Klick auf
        // einen Zettel); auf freier Flaeche greift der Pan oben.
        if !double && self.kartei_open && self.kartei_reveal_at(world) {
            self.append_status(committed);
            return;
        }
        let rank = match pointer_gesture(self.pointer_mode, hit) {
            // Box-Modus: der Zug zieht immer ein Rechteck — auch ueber einem
            // Zettel, den der Auswahl-Modus stattdessen greifen wuerde. Die
            // Auswahl entscheidet erst das Loslassen ([`App::finish_lasso`]):
            // der Rechteckinhalt ersetzt sie (mit Ctrl/Shift vereinigt er
            // sich), ein Rechteck ohne Groesse hebt sie auf wie der Klick auf
            // freie Flaeche.
            PointerGesture::Lasso => {
                self.lasso = Some((world.x, world.y, world.x, world.y));
                self.drag = None;
                self.panning = false;
                self.append_status(committed);
                self.mark_dirty();
                return;
            }
            // Zettel-Zug im Auswahl-Modus: der Treffer liegt vor (sonst
            // haette `pointer_gesture` Lasso gewaehlt). `None` bleibt hier
            // trotzdem ein stiller Ausstieg statt einer Panik.
            PointerGesture::Drag => hit,
            // Pan ist oben abgefangen; der Zweig existiert nur, damit das
            // Match vollstaendig bleibt.
            PointerGesture::Pan => None,
        };
        let Some(rank) = rank else {
            return;
        };

        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let (count, origins) = {
            let Some(scene) = self.scene.as_mut() else {
                return;
            };
            if ctrl {
                scene.toggle_selected(rank);
            } else if shift {
                scene.add_selected(rank);
            } else if !scene.is_selected(rank) {
                scene.select_only(rank);
            }
            let mut origins: Vec<(usize, Point)> = Vec::with_capacity(scene.selection().len());
            for &selected in scene.selection() {
                if let Some(pos) = scene.node_pos(selected) {
                    origins.push((selected, pos));
                }
            }
            let count = origins.len();
            let origins = if scene.is_selected(rank) && !origins.is_empty() {
                Some(origins)
            } else {
                None
            };
            (count, origins)
        };

        self.lasso = None;
        self.drag = origins.map(|origins| DragState {
            anchor: world,
            origins,
            moved: false,
        });
        self.panning = false;
        self.status = Some(format!("{count} Node(s) ausgewaehlt"));
        self.append_status(committed);
        self.mark_dirty();
    }

    /// Haengt eine zweite Meldung an den Status (etwa der gerade
    /// abgeschlossene Editor neben der neuen Auswahl).
    fn append_status(&mut self, extra: Option<String>) {
        let Some(extra) = extra else {
            return;
        };
        let base = self.status.take().unwrap_or_default();
        self.status = Some(if base.is_empty() {
            extra
        } else {
            format!("{base} · {extra}")
        });
    }

    /// Linke Maustaste losgelassen: einen laufenden Zug oder ein Lasso
    /// abschliessen. Auch der Mittelklick-Pan endet hier (er hat kein
    /// eigenes Lasso — [`App::lasso`] ist dann `None`).
    ///
    /// Ein Links-Pan, der die Klickschwelle nie ueberschritt, war ein Klick
    /// auf leere Flaeche: er hebt die Auswahl auf (wie zuvor das Lasso ohne
    /// Groesse). Mit Ctrl/Shift bleibt sie stehen.
    fn on_left_release(&mut self) {
        self.panning = false;
        let clicked_empty = self.left_pan.take().is_some_and(|pan| !pan.moved);
        self.finish_drag();
        self.finish_lasso();
        if clicked_empty && !self.multi_select() {
            if let Some(scene) = self.scene.as_mut() {
                scene.clear_selection();
            }
            self.status = Some("Auswahl aufgehoben".to_string());
            self.persist_selection();
            self.mark_dirty();
        }
    }

    /// Lasso loslassen: alles im aufgezogenen Welt-Rechteck auswaehlen.
    ///
    /// Ein Ziehen **unter** [`DRAG_THRESHOLD_PX`] gilt als Klick auf leere
    /// Flaeche und hebt ohne Modifikator die Auswahl auf (das alte
    /// Klick-Verhalten, das frueher am Druck hing). Sonst ersetzt die
    /// Auswahl das Rechteck-Ergebnis; mit Ctrl/Shift kommt es zur bestehenden
    /// Auswahl dazu (Vereinigung — ein Rechteck toggelt nicht). Die Zahl der
    /// gewaehlten Raenge geht als Zeile nach stderr, damit der headless
    /// Smoke sie ohne GPU-Auslese greifen kann.
    fn finish_lasso(&mut self) {
        let Some((x1, y1, x2, y2)) = self.lasso.take() else {
            return;
        };
        let (click, ranks) = match self.scene.as_ref() {
            Some(scene) => {
                let threshold = DRAG_THRESHOLD_PX * scene.camera.world_per_pixel();
                let click = (x2 - x1).abs() < threshold && (y2 - y1).abs() < threshold;
                let ranks = if click {
                    Vec::new()
                } else {
                    scene.nodes_in_rect(x1, y1, x2, y2)
                };
                (click, ranks)
            }
            None => return,
        };
        if click {
            if self.multi_select() {
                return;
            }
            if let Some(scene) = self.scene.as_mut() {
                scene.clear_selection();
            }
            self.status = Some("Auswahl aufgehoben".to_string());
            self.persist_selection();
            self.mark_dirty();
            return;
        }
        let add = self.multi_select();
        let count = match self.scene.as_mut() {
            Some(scene) => {
                if !add {
                    scene.clear_selection();
                }
                for &rank in &ranks {
                    scene.add_selected(rank);
                }
                scene.selection_count()
            }
            None => return,
        };
        eprintln!(
            "thoughtloom-render: Lasso {x1:.0},{y1:.0}..{x2:.0},{y2:.0} -> {count} Node(s) ausgewaehlt"
        );
        self.status = Some(format!("{count} Node(s) ausgewaehlt (Lasso)"));
        self.persist_selection();
        self.poll_selection_change();
        self.mark_dirty();
    }

    /// Die aktuelle Auswahl als Objekt-IDs nach `views.config["selection"]`
    /// schreiben (`StoreWriter::set_view_config_key`, derselbe Weg wie die
    /// Bookmark-Slots). Ohne Store-Provenienz oder ohne Sitzung bleibt es
    /// lokal; eine leere Auswahl **entfernt** den Schluessel wieder (wie
    /// `CanvasSession::save_bookmark` ihn ohne Auswahl weglaesst). Die
    /// Auswahl selbst gehoert weiter der Szene — der Store-Eintrag ist nur
    /// ihre sichtbare Spur.
    fn persist_selection(&mut self) {
        let ids: Vec<String> = match self.scene.as_ref() {
            Some(scene) => {
                let mut ids: Vec<String> = scene.selection_ids_set().into_iter().collect();
                ids.sort();
                ids
            }
            None => return,
        };
        let (Some(session), Some(Provenance::Store { path, .. })) =
            (self.session.as_ref(), self.provenance.as_ref())
        else {
            return;
        };
        let value = serde_json::json!(ids);
        let value = if ids.is_empty() { None } else { Some(&value) };
        if let Err(err) = StoreWriter::open(path).and_then(|mut writer| {
            writer.set_view_config_key(session.view_id(), "selection", value)
        }) {
            self.status = Some(format!("Auswahl nicht persistiert: {err}"));
        }
    }

    /// Pan: Kamera ziehen, Auswahl unberuehrt.
    ///
    /// Setzt nur `panning`; den Versatz rechnet [`App::on_cursor_moved`] mit
    /// dem Maus-Delta. Zwei Wege fuehren hierher: die **mittlere** Taste
    /// (immer) und der **linke** Knopf auf freier Flaeche im
    /// [`PointerMode::Select`]. Ein Zug/Editor wird **nicht** abgebrochen —
    /// Pan ist reine Navigation; ein halb aufgezogenes Lasso faellt weg (der
    /// Pan uebernimmt die Bewegung).
    fn begin_middle_pan(&mut self) {
        self.drag = None;
        self.lasso = None;
        self.panning = true;
        self.mark_dirty();
    }

    /// Zeigermodus auf den naechsten im Kreis schalten
    /// (Auswaehlen -> Box) — Laptop `M`, Steno `-S` und die Knoepfe der
    /// unteren Leiste rufen denselben Weg.
    ///
    /// Ein laufender Zug (Zettel, Lasso, Pan) wird dabei **beendet**: die
    /// Geste gehoert dem Modus, in dem sie begann, und ein Moduswechsel mitten
    /// im Zug waere ein ueberraschender Wechsel der Bedeutung.
    fn cycle_pointer_mode(&mut self) {
        self.set_pointer_mode(self.pointer_mode.next());
    }

    /// Zeigermodus setzen (No-op, wenn er schon gilt) — die Statuszeile zieht
    /// mit. Der Mauszeiger bleibt in allen Modi derselbe.
    fn set_pointer_mode(&mut self, mode: PointerMode) {
        if self.pointer_mode != mode {
            self.cancel_drag();
            self.cancel_lasso();
            self.panning = false;
            self.left_pan = None;
            self.pointer_mode = mode;
        }
        self.status = Some(format!("Zeiger: {} — {}", mode.label(), mode.hint()));
        self.mark_dirty();
    }

    /// Ctrl+C: die Auswahl in Reihenfolge verketten (`sys:child`), wie die
    /// Verkettung des Vorbilds.
    ///
    /// Sortiert **nach Position (y, dann x)** wie das Vorbild — nicht
    /// nach Auswahlrang, denn der haengt an der Klickfolge. Praedikat ist
    /// `sys:causes` (der Vorbild-Vertrag; die Combo-Auswahl dort fehlt hier
    /// noch). Unter zwei Zetteln gibt es nichts zu verketten.
    fn chain_selection(&mut self) {
        let mut ranks: Vec<usize> = match self.scene.as_ref() {
            Some(scene) => scene.selection().iter().copied().collect(),
            None => Vec::new(),
        };
        // Sortiert wird nach Position (y, dann x), wie im Vorbild. Der Rang
        // taugt nicht, weil `selection` ein `HashSet` ist — die
        // Iterationsreihenfolge waere zufaellig und die Kantenrichtung damit
        // nicht reproduzierbar.
        if let Some(scene) = self.scene.as_ref() {
            ranks.sort_by(|a, b| {
                let pa = scene.node_pos(*a);
                let pb = scene.node_pos(*b);
                match (pa, pb) {
                    (Some(pa), Some(pb)) => pa
                        .y
                        .partial_cmp(&pb.y)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then(
                            pa.x.partial_cmp(&pb.x)
                                .unwrap_or(std::cmp::Ordering::Equal),
                        ),
                    _ => a.cmp(b),
                }
            });
        }
        if ranks.len() < 2 {
            self.status = Some(
                "Verketten: mindestens zwei Zettel auswaehlen (Ctrl/Shift+Klick)".to_string(),
            );
            self.mark_dirty();
            return;
        }
        let ids: Vec<String> = match self.scene.as_ref() {
            Some(scene) => ranks
                .iter()
                .filter_map(|rank| scene.node_id(*rank).map(str::to_string))
                .collect(),
            None => Vec::new(),
        };
        if ids.len() < 2 {
            self.status = Some("Verketten: Zettel ohne Objekt-ID (synthetische Szene)".to_string());
            self.mark_dirty();
            return;
        }
        // Je Paar: nur anlegen, wenn die Kante nicht schon steht — sonst
        // meldet `spawn_relation` nichts und die Zahl waere gelogen.
        let mut done = 0usize;
        let mut skipped = 0usize;
        let mut failed: Option<String> = None;
        for pair in ids.windows(2) {
            let (source, target) = (pair[0].clone(), pair[1].clone());
            let outcome = match self.session.as_mut() {
                Some(session) => {
                    if session.relation_between(&source, &target).is_some() {
                        Ok(false)
                    } else if session
                        .spawn_relation(&source, CHAIN_PREDICATE, &target)
                        .is_some()
                    {
                        Ok(true)
                    } else {
                        Err(format!(
                            "Kante {} -> {} nicht anlegbar",
                            short_id(&source),
                            short_id(&target)
                        ))
                    }
                }
                None => Err("keine Store-Sitzung (synthetische Szene)".to_string()),
            };
            match outcome {
                Ok(true) => done += 1,
                Ok(false) => skipped += 1,
                Err(err) => {
                    failed = Some(err);
                    break;
                }
            }
        }
        self.sync_scene_from_session();
        self.refresh_all_node_heights();
        self.status = Some(match failed {
            None if skipped == 0 => {
                format!("Verketten: {done} Kante(n) {CHAIN_PREDICATE} angelegt")
            }
            None => format!("Verketten: {done} angelegt, {skipped} bestanden schon"),
            Some(err) if done == 0 => format!("Verketten fehlgeschlagen: {err}"),
            Some(err) => format!("Verketten: {done} angelegt, dann Fehler: {err}"),
        });
        self.mark_dirty();
    }

    /// Zugfortschritt: die Auswahl folgt dem Maus-Delta in Weltkoordinaten.
    ///
    /// Erst ab [`DRAG_THRESHOLD_PX`] gilt der Druck als Zug — ein Klick bleibt
    /// ein Klick. Das lokale Modell (Instanzen und Gitter) wird sofort
    /// aktualisiert; die Store-Mutation entsteht erst beim Loslassen.
    fn update_drag(&mut self) {
        let Some(world) = self.cursor_world(self.cursor) else {
            return;
        };
        let zoom = self
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.camera.zoom)
            .max(1e-6);
        let (anchor, count, started) = match self.drag.as_ref() {
            Some(drag) => (drag.anchor, drag.origins.len(), drag.moved),
            None => return,
        };
        let dx = world.x - anchor.x;
        let dy = world.y - anchor.y;
        if !started && (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD_PX / zoom {
            return;
        }
        if let Some(drag) = self.drag.as_mut() {
            drag.moved = true;
        }
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let Some(drag) = self.drag.as_ref() else {
            return;
        };
        for index in 0..count {
            let (rank, origin) = drag.origins[index];
            scene.set_node_pos(rank, Point::new(origin.x + dx, origin.y + dy));
        }
        self.mark_dirty();
    }

    /// Beendet einen Zug: je verschobener Node entsteht eine
    /// `Mutation::MoveObject` in der Interaktionssitzung. Ohne Sitzung
    /// (synthetische Szene) bleibt die Verschiebung lokal — sie hat kein
    /// Store-Objekt, das zu schreiben waere.
    fn finish_drag(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.moved {
            return;
        }
        let finals: Vec<(usize, Point)> = match self.scene.as_ref() {
            Some(scene) => drag
                .origins
                .iter()
                .filter_map(|(rank, _)| scene.node_pos(*rank).map(|pos| (*rank, pos)))
                .collect(),
            None => return,
        };
        let total = finals.len();
        let mut moved = 0usize;
        if let Some(session) = self.session.as_mut() {
            for (rank, pos) in &finals {
                if session.move_node(*rank, *pos) {
                    moved += 1;
                }
            }
        }
        // Workflow-Hook `on_node_moved` je Node mit echter Aenderung: die
        // Startpose steht in `drag.origins`, das Ziel in `finals`. Nodes ohne
        // Store-Objekt (synthetisch) haben keine oid und feuern nicht.
        let moves: Vec<(String, f64, f64, f64, f64)> = match self.scene.as_ref() {
            Some(scene) => finals
                .iter()
                .filter_map(|(rank, pos)| {
                    let (_, origin) = drag.origins.iter().find(|(r, _)| r == rank)?;
                    if origin.x == pos.x && origin.y == pos.y {
                        return None;
                    }
                    let oid = scene.node_id(*rank)?.to_string();
                    Some((oid, origin.x, origin.y, pos.x, pos.y))
                })
                .collect(),
            None => Vec::new(),
        };
        for (oid, ox, oy, nx, ny) in moves {
            self.fire_workflow(WorkflowEvent::NodeMoved {
                oid,
                old_x: ox,
                old_y: oy,
                new_x: nx,
                new_y: ny,
            });
        }
        self.status = Some(if self.session.is_some() {
            format!("{moved} Node(s) verschoben — Writer schreibt beim Beenden in den Store")
        } else {
            format!("{total} Node(s) lokal verschoben — synthetische Szene ohne Store-Mutation")
        });
        self.mark_dirty();
    }

    /// Escape waehrend eines Zugs: Ausgangsposen wiederherstellen, ohne
    /// Mutation.
    ///
    /// Ein laufendes Lasso faellt mit weg — beide Gesten gehoeren demselben
    /// Maustastendruck, und die Kommandopfade ([`App::delete_selection`],
    /// Undo, Spawn) brechen den Zug ueber denselben Aufruf ab.
    fn cancel_drag(&mut self) {
        let drag = self.drag.take();
        let lasso = self.lasso.take().is_some();
        if let Some(drag) = drag {
            if let Some(scene) = self.scene.as_mut() {
                for (rank, origin) in &drag.origins {
                    scene.set_node_pos(*rank, *origin);
                }
            }
            self.status = Some("Zug abgebrochen".to_string());
            self.mark_dirty();
        } else if lasso {
            self.status = Some("Lasso abgebrochen".to_string());
            self.mark_dirty();
        }
    }

    /// Escape waehrend eines Lasso: Rechteck wegwerfen, Auswahl unberuehrt.
    fn cancel_lasso(&mut self) {
        if self.lasso.take().is_none() {
            return;
        }
        self.status = Some("Lasso abgebrochen".to_string());
        self.mark_dirty();
    }

    /// Auswahl aufheben (Escape ohne Zug).
    fn clear_selection(&mut self) {
        if let Some(scene) = self.scene.as_mut() {
            scene.clear_selection();
        }
        self.status = Some("Auswahl aufgehoben".to_string());
        self.mark_dirty();
    }

    /// Alle Nodes auswaehlen (Ctrl+A).
    fn select_all(&mut self) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        scene.select_all();
        let count = scene.selection_count();
        self.status = Some(format!("{count} Node(s) ausgewaehlt"));
        self.mark_dirty();
    }

    /// Objekt-IDs der aktuellen Auswahl, aufsteigend nach Zeichenrang.
    ///
    /// Raenge sind nur innerhalb **eines** Modells stabil: Szene und Sitzung
    /// teilen sie zwar, aber jedes Entfernen verschiebt sie. Vor jeder
    /// Mutation werden die IDs deshalb ueber die Szene aufgeloest.
    fn selected_ids(&self) -> Vec<(usize, String)> {
        let Some(scene) = self.scene.as_ref() else {
            return Vec::new();
        };
        let mut ranks: Vec<usize> = scene.selection().iter().copied().collect();
        ranks.sort_unstable();
        ranks
            .into_iter()
            .filter_map(|rank| scene.node_id(rank).map(|id| (rank, id.to_string())))
            .collect()
    }

    /// Delete/Backspace: die Auswahl als echten Graph-Befehl verwerfen.
    ///
    /// Je Node liefert [`CanvasSession::tombstone_node`] beide Mutationen in
    /// einem Griff — `Mutation::TombstoneObject` (Store `delete_object`) und
    /// `Mutation::DeletePlacement` (Store `unplace`); beide warten im
    /// Sitzungspuffer auf den Writer beim Beenden.
    /// Danach wird die Szene aus der Sitzung neu projiziert, weil sich die
    /// Raenge verschoben haben.
    fn delete_selection(&mut self) {
        let count = self.scene.as_ref().map_or(0, Scene::selection_count);
        if count == 0 {
            self.status = Some("Loeschen: nichts ausgewaehlt — keine Mutation".to_string());
            self.mark_dirty();
            return;
        }
        // Laufender Zug und laufende Bearbeitung enden zuerst wie bei Escape
        // bzw. Fokusverlust: beide haengen an Raengen, die der Tombstone
        // gleich verschiebt. Der Zug wird verworfen (die Node verschwindet
        // ohnehin), die Bearbeitung uebernommen.
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        let was_editing = self.editor.is_some();
        self.edit_commit();
        let committed = if was_editing { self.status.take() } else { None };
        let selected = self.selected_ids();
        // Block E — Loesch-Guard, vor jeder Mutation: steckt irgendein
        // ausgewaehlter Zettel in einer Karte, wird **nichts** geloescht
        // (keine halbe Ausfuehrung). Die Reihenfolge ist bewusst: Zug-Abbruch
        // und Editor-Uebernahme laufen zuerst — die getippte Arbeit soll
        // erhalten bleiben, auch wenn das Loeschen blockiert — erst danach
        // prueft der Guard und kehrt ohne Tombstone zurueck.
        if let Some(blocked) = self.kartei_delete_guard(&selected) {
            self.status = Some(blocked);
            self.append_status(cancelled);
            self.append_status(committed);
            self.mark_dirty();
            return;
        }
        // Der Tombstone laeuft in einem eigenen Scope: danach ist die
        // Sitzungs-Borrow weg, und die Statuszweige duerfen wieder an `self`.
        let plan = self.session.as_mut().map(|session| {
            let mut tombstoned = 0usize;
            let mut mutations = 0usize;
            for (_, id) in &selected {
                if let Some(queued) = session.tombstone_node(id) {
                    tombstoned += 1;
                    mutations += queued.len();
                }
            }
            (tombstoned, mutations)
        });
        let Some((tombstoned, mutations)) = plan else {
            self.status = Some(format!(
                "Loeschen: {count} Node(s) — keine Store-Sitzung, rein lokale Szene ohne Mutation"
            ));
            self.append_status(cancelled);
            self.append_status(committed);
            self.mark_dirty();
            return;
        };
        if tombstoned == 0 {
            self.status = Some(format!(
                "Loeschen: {count} Node(s) ohne Store-Objekt — keine Mutation"
            ));
            self.append_status(cancelled);
            self.append_status(committed);
            self.mark_dirty();
            return;
        }
        self.sync_scene_from_session();
        self.poll_selection_change();
        self.status = Some(format!(
            "{tombstoned} Node(s) verworfen — {mutations} Mutation(en) vorgemerkt \
             (TombstoneObject + DeletePlacement), Writer schreibt beim Beenden"
        ));
        self.append_status(cancelled);
        self.append_status(committed);
        self.mark_dirty();
    }

    /// Block E — Loesch-Guard: haelt irgendeine Karte einen der Zettel?
    ///
    /// **None** = niemand haelt einen Zettel, Loeschen erlaubt (Verhalten
    /// unveraendert). **Some(Meldung)** = mindestens eine Karte haelt einen —
    /// die Meldung nennt die erste Karte (Titel ueber
    /// [`browser_title`]) und, wenn es mehr sind, deren Zahl.
    ///
    /// Quelle der Karten ist die Lern-DB **des aktuellen Workspace**, frisch
    /// gelesen — nicht der Browser-Cache (`refresh_kartei_browser` laeuft nur
    /// bei Kartei-Aktionen und waere beim Entf-Druck leicht stale). Die
    /// raeumliche Mitgliedschaft fragt `cards_containing` gegen den
    /// `GraphView` der **Session-View** (nicht der Szenen-Instanzen): der
    /// Browser-Cache loest dieselbe Quelle auf, und laufende Zuege sind vor
    /// dem Guard bereits abgebrochen.
    ///
    /// Kein Store (Kartei-DB nicht zu oeffnen oder synthetische Szene):
    /// kein Guard — das war vorher auch so, und Daten erfinden ist schlimmer
    /// als die Luecke. Nur bei einem **echten Lesefehler** wird blockiert und
    /// der Grund genannt, statt still zu loeschen (keine zweite Wahrheit).
    fn kartei_delete_guard(&mut self, selected: &[(usize, String)]) -> Option<String> {
        if selected.is_empty() {
            return None;
        }
        let workspace = self.kartei_workspace()?;
        // Kartei-Sitzung oeffnen, falls sie noch nicht steht — der Guard gilt
        // auch bei geschlossener Leiste (Delete kennt keine Leiste).
        if self.kartei.is_none() {
            self.kartei = Some(KarteiSession::open(&workspace));
        }
        let cards: Vec<Card> = {
            let store = self.kartei.as_ref().and_then(|k| k.store())?;
            let cards = store.cards();
            match cards {
                Ok(cards) => cards
                    .into_iter()
                    .filter(|card| card.workspace == workspace)
                    .collect(),
                Err(err) => {
                    return Some(format!(
                        "Loeschen blockiert: Kartei-DB nicht lesbar ({err}) — erst \
                         pruefen, dann erneut loeschen"
                    ));
                }
            }
        };
        if cards.is_empty() {
            return None;
        }
        // View aus der Sitzung bauen (wie `sync_scene_from_session`): die
        // Session ist das massgebliche Modell, `nodes()`/`edges()` fuehren
        // die aufgeloesten Boxen. Ohne Session gibt es keinen Store und damit
        // keine Kartei — dann haelt niemand etwas.
        let Some(session) = self.session.as_ref() else {
            return None;
        };
        let view = CanvasView {
            view_id: session.view_id().to_string(),
            workspace: session.workspace().to_string(),
            name: String::new(),
            config: session.config().clone(),
            camera: session.camera(),
            nodes: session.nodes().to_vec(),
            edges: session.edges().to_vec(),
        };
        let graph = GraphView::from_view(&view);
        let mut holders: Vec<Card> = Vec::new();
        for (_, id) in selected {
            for card in cards_containing(&cards, &graph, id) {
                if !holders.iter().any(|h| h.id == card.id) {
                    holders.push(card);
                }
            }
        }
        let first = holders.first()?;
        let mut meldung = format!(
            "Loeschen blockiert: Zettel steckt in Karte \"{}\", erst dort entfernen \
             (/card remove {} <zettel-id>)",
            browser_title(first),
            first.id.chars().take(8).collect::<String>()
        );
        let rest = holders.len() - 1;
        if rest > 0 {
            meldung.push_str(&format!(" — und {rest} weitere Karte(n)"));
        }
        Some(meldung)
    }

    /// Projiziert die Sitzung neu in die Szene.
    ///
    /// Nach einem Kommando, das Raenge verschiebt (Verwerfen, Undo), ist die
    /// Sitzung das massgebliche lokale Modell; die Szene wird als reine
    /// Projektion daraus neu gebaut. Die Kamera des Renderers bleibt stehen —
    /// die Sitzung fuehrt ihre eigene, vom Pan unabhaengige Pose.
    fn sync_scene_from_session(&mut self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let target_is_srgb = self.renderer.as_ref().map_or(true, Renderer::is_srgb);
        let name = self
            .scene
            .as_ref()
            .and_then(Scene::view)
            .map(|view| view.name.clone())
            .unwrap_or_default();
        let view = CanvasView {
            view_id: session.view_id().to_string(),
            workspace: session.workspace().to_string(),
            name,
            config: session.config().clone(),
            camera: session.camera(),
            nodes: session.nodes().to_vec(),
            edges: session.edges().to_vec(),
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.adopt_view(&view, target_is_srgb);
        }
        // `adopt_view` loescht die markierten Suchtreffer — und die Raenge der
        // Trefferliste sind nach dem Neuaufbau stale (Raenge verschieben sich
        // je nach Kommando). Der Zyklus verwirft sie sichtbar, statt still
        // falsch zu springen.
        self.search_hits.clear();
        self.search_pos = 0;
        // `adopt_view` leitet die Boxen wieder aus der Platzierung ab (h = 0
        // -> Standardhoehe). Die content-abgeleitete Hoehe gehoert danach
        // erneut gesetzt — sonst faellt ein gewachsener Zettel nach Undo,
        // Verwerfen oder Wiederherstellen auf 84 zurueck.
        self.refresh_all_node_heights();
        // `adopt_view` baut die Instanzen neu (hidden_mode faellt auf 0) —
        // die Kartei-Modi gehoeren danach erneut eingetragen.
        self.apply_kartei_modes();
    }

    /// Ctrl+D: die lebende Kante zwischen **genau zwei** ausgewaehlten Nodes
    /// loeschen (`Mutation::DeleteRelation`).
    ///
    /// Ohne Kante oder ohne genau zwei Objekte bleibt es bei einem sichtbaren
    /// No-op — es entsteht keine Mutation und keine erfundene Kante.
    fn delete_relation_between_selection(&mut self) {
        let count = self.scene.as_ref().map_or(0, Scene::selection_count);
        if count != 2 {
            self.status = Some(format!(
                "Ctrl+D: genau zwei Nodes auswaehlen (aktuell {count}) — nichts geaendert"
            ));
            self.mark_dirty();
            return;
        }
        let selected = self.selected_ids();
        if selected.len() != 2 {
            self.status = Some(
                "Ctrl+D: Auswahl ohne Store-Objekt — synthetische Szene ohne Kante".to_string(),
            );
            self.mark_dirty();
            return;
        }
        let (rank_a, id_a) = selected[0].clone();
        let (rank_b, id_b) = selected[1].clone();
        // Suche und Loeschen getrennt: die Sitzungs-Borrow endet vor den
        // Statuszweigen. Die Kante muss VOR dem Loeschen gelesen werden, um
        // from/to/role fuer den EdgeDeleted-Trigger zu haben.
        let edge_data = self
            .session
            .as_ref()
            .and_then(|session| session.relation_between(&id_a, &id_b))
            .map(|edge| (edge.id.clone(), edge.source.clone(), edge.target.clone(), edge.predicate.clone()));
        let Some((relation, edge_from, edge_to, edge_role)) = edge_data else {
            self.status = Some(if self.session.is_some() {
                format!(
                    "Ctrl+D: keine lebende Kante zwischen {} und {} — nichts geaendert",
                    short_id(&id_a),
                    short_id(&id_b)
                )
            } else {
                "Ctrl+D: keine Store-Sitzung — synthetische Szene ohne Kante".to_string()
            });
            self.mark_dirty();
            return;
        };
        let deleted = self
            .session
            .as_mut()
            .map_or(false, |session| session.delete_relation(&relation).is_some());
        if !deleted {
            self.status = Some(format!(
                "Ctrl+D: Kante {} nicht loeschbar — nichts geaendert",
                short_id(&relation)
            ));
            self.mark_dirty();
            return;
        }
        // Die Kante ist gefallen: ein laufender Zug haengt an der alten
        // Projektion, die gleich neu gebaut wird.
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        self.sync_scene_from_session();
        // Nur die Kante ist gefallen, die Node-Raenge sind unveraendert:
        // die beiden Ausgewaehlten bleiben ausgewaehlt.
        if let Some(scene) = self.scene.as_mut() {
            scene.select_only(rank_a);
            scene.add_selected(rank_b);
        }
        // Die Kante ist gefallen: Workflow feuern (edge_delete), danach Poll
        // (die Auswahl bleibt dieselbe).
        self.fire_workflow(WorkflowEvent::EdgeDeleted {
            from: edge_from,
            to: edge_to,
            role: edge_role,
        });
        self.poll_selection_change();
        self.status = Some(format!(
            "Kante {} zwischen {} und {} geloescht (DeleteRelation) — Writer schreibt beim Beenden",
            short_id(&relation),
            short_id(&id_a),
            short_id(&id_b)
        ));
        self.append_status(cancelled);
        self.mark_dirty();
    }

    /// Ctrl+Z: den letzten Schritt der Sitzung rueckgaengig machen.
    ///
    /// [`CanvasSession::undo`] stellt die lokale Sicht wieder her und legt die
    /// **inversen** Mutationen in den Puffer — sie bleiben dort und gehen beim
    /// Beenden an den Writer. Die Szene wird danach aus der Sitzung neu
    /// projiziert, damit keine stale Anzeige stehen bleibt.
    fn undo_last(&mut self) {
        // Ein laufender Zug endet zuerst (wie bei Escape): er haengt an
        // Raengen, die das Undo verschieben kann, und ein halb gezogener
        // Zustand darf nicht als letzter Schritt gelten.
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        // Die Sitzungs-Borrow endet mit dem Aufruf; die inversen Mutationen
        // liegen danach als eigene Liste vor.
        let mutations = self.session.as_mut().and_then(CanvasSession::undo);
        let Some(mutations) = mutations else {
            self.status = Some(if self.session.is_some() {
                "Undo: nichts rueckgaengig zu machen".to_string()
            } else {
                "Undo: keine Store-Sitzung — nichts rueckgaengig zu machen".to_string()
            });
            self.append_status(cancelled);
            self.mark_dirty();
            return;
        };
        let count = mutations.len();
        self.sync_scene_from_session();
        self.poll_selection_change();
        self.status = Some(format!(
            "Undo: {count} inverse Mutation(en) vorgemerkt (Writer schreibt beim Beenden) — \
             lokale Sicht wiederhergestellt"
        ));
        self.append_status(cancelled);
        self.mark_dirty();
    }

    /// Ctrl+Y: den letzten Undo-Schritt wieder vorwaerts anwenden.
    ///
    /// Gegenstueck zu [`App::undo_last`] ueber `CanvasSession::redo`: der
    /// Core liefert die Vorwaerts-Mutationen, die Szene wird neu projiziert.
    /// Ein neues Kommando verwirft den Redo-Stapel (Core-Vertrag) — dann
    /// meldet die App das statt zu raten.
    fn redo_last(&mut self) {
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        let mutations = self.session.as_mut().and_then(CanvasSession::redo);
        let Some(mutations) = mutations else {
            self.status = Some(if self.session.is_some() {
                "Redo: nichts vorwaerts zu machen".to_string()
            } else {
                "Redo: keine Store-Sitzung — nichts vorwaerts zu machen".to_string()
            });
            self.append_status(cancelled);
            self.mark_dirty();
            return;
        };
        let count = mutations.len();
        self.sync_scene_from_session();
        self.poll_selection_change();
        self.status = Some(format!(
            "Redo: {count} Mutation(en) vorgemerkt (Writer schreibt beim Beenden) — \
             lokale Sicht wiederhergestellt"
        ));
        self.append_status(cancelled);
        self.mark_dirty();
    }

    /// Ctrl+Shift+1-9: Pose und Auswahl in einem Bookmark-Slot merken.
    ///
    /// Modal-Guard wie [`App::undo_last`]: Editor, Suche und Command-Zeile
    /// ignorieren Bookmark-Tasten. Die Sitzung schreibt Kamera und
    /// Selection-IDs in `views.config[bookmark_N]`; persistiert wird sofort
    /// ueber [`StoreWriter::set_view_config_key`] — nicht erst beim Beenden,
    /// sonst verliert ein Raum-Wechsel den Slot. Synthetische Szenen (kein
    /// Store) bleiben lokal (der Slot steht, aber ohne Persistenz).
    fn save_bookmark(&mut self, slot: u8) {
        if self.overlay_active() || self.search_active || self.command_active {
            self.status = Some(format!(
                "Bookmark {slot} setzen: Modal aktiv — ignoriert"
            ));
            self.mark_dirty();
            return;
        }
        // Selection-IDs aus der Szene ziehen (Raenge sind instabil).
        let selection: Vec<String> = self
            .selected_ids()
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        let Some(session) = self.session.as_mut() else {
            self.status = Some(format!(
                "Bookmark {slot} setzen: synthetische Szene ohne Store — lokal gesetzt, \
                 nicht persistiert"
            ));
            self.mark_dirty();
            return;
        };
        // Scene-Kamera ist die massgebliche (Pan/Zoom dort); Session-Kamera
        // wird nur bei Spawn/Navigate synchronisiert. Vor dem Merken angleichen.
        if let Some(scene) = self.scene.as_ref() {
            session.center_on(scene.camera.center);
            session.set_zoom(scene.camera.zoom);
        }
        let Some(pose) = session.save_bookmark(slot, &selection) else {
            self.status = Some(format!("Bookmark: Slot {slot} ungueltig (nur 1-9)"));
            self.mark_dirty();
            return;
        };
        // Sofort persistieren: ein Raum-Wechsel stuende sonst ohne Slot da.
        if let Some(Provenance::Store { path, .. }) = self.provenance.as_ref() {
            let key = thoughtloom_core::db::bookmark_key(slot).unwrap();
            match StoreWriter::open(path)
                .and_then(|mut writer| writer.set_view_config_key(session.view_id(), key, Some(&pose)))
            {
                Ok(()) => {
                    self.status = Some(format!("Bookmark {slot} gesetzt"));
                }
                Err(err) => {
                    self.status = Some(format!("Bookmark {slot}: Writer-Fehler: {err}"));
                }
            }
        } else {
            self.status = Some(format!(
                "Bookmark {slot} gesetzt (synthetisch, nicht persistiert)"
            ));
        }
        self.mark_dirty();
    }

    /// Ctrl+1-9: zu einem gemerkten Bookmark springen.
    ///
    /// Modal-Guard wie [`App::save_bookmark`]. Die Sitzung liest
    /// `views.config[bookmark_N]`, setzt ihre Kamera und loest die
    /// Selection-IDs auf; Scene und Session-Kamera werden synchronisiert, die
    /// Auswahl wiederhergestellt. Leerer Slot (Schluessel fehlt) oder kaputte
    /// Pose gibt einen sichtbaren Status — kein Crash, kein stiller Leerlauf.
    fn restore_bookmark(&mut self, slot: u8) {
        if self.overlay_active() || self.search_active || self.command_active {
            self.status = Some(format!(
                "Bookmark {slot} anspringen: Modal aktiv — ignoriert"
            ));
            self.mark_dirty();
            return;
        }
        let Some(session) = self.session.as_mut() else {
            self.status = Some(format!(
                "Bookmark {slot}: synthetische Szene ohne Store — nichts zu laden"
            ));
            self.mark_dirty();
            return;
        };
        let (camera, ranks) = match session.restore_bookmark(slot) {
            Ok(result) => result,
            Err(err) => {
                self.status = Some(format!("Bookmark {slot}: {err}"));
                self.mark_dirty();
                return;
            }
        };
        // Scene-Kamera nachziehen: sie ist die massgebliche (Pan/Zoom).
        if let Some(scene) = self.scene.as_mut() {
            scene.camera = camera;
        }
        // Auswahl aus den aufgeloesten Raengen wiederherstellen.
        if let Some(scene) = self.scene.as_mut() {
            scene.clear_selection();
            for rank in ranks {
                scene.add_selected(rank);
            }
        }
        let count = self.scene.as_ref().map_or(0, Scene::selection_count);
        self.status = Some(format!("Bookmark {slot} ({count} Node(s) ausgewaehlt)"));
        self.mark_dirty();
    }

    /// Ctrl+K: Kartei-Seitenleiste oeffnen/schliessen.
    ///
    /// Beim ersten Oeffnen wird die [`KarteiSession`] fuer den aktuellen
    /// Workspace geladen (faellige Karten ab heute, lokal). Danach traegt
    /// jede Aenderung (Oeffnen, Reveal, Review, Weiter) die Verdeckungsmodi
    /// in die Szene ein (`hidden_mode` 0/1/2); beim Schliessen wird
    /// zurueckgesetzt. Ohne Store-Projektion gibt es keine Live-Aufloesung —
    /// das steht dann in der Leiste, statt Daten zu erfinden.
    fn toggle_kartei(&mut self) {
        self.kartei_open = !self.kartei_open;
        if self.kartei_open && self.kartei.is_none() {
            let workspace = self.kartei_workspace();
            match workspace {
                Some(workspace) => {
                    self.kartei = Some(KarteiSession::open(&workspace));
                }
                None => {
                    self.kartei = Some(KarteiSession::empty(
                        "synthetisch",
                        "Kartei: synthetische Szene ohne Store — keine Live-Aufloesung".to_string(),
                    ));
                }
            }
        }
        if self.kartei_open {
            // Kamerapose vormerken (Block B): Ruecksprung beim Schliessen.
            // Beim Re-Oeffnen ohne verbrauchte Pose bleibt die alte stehen
            // (mehrfaches Ctrl+K soll nicht auf den letzten Review-Ausschnitt
            // zurueckfallen).
            if self.kartei_pose.is_none() {
                if let Some(scene) = self.scene.as_ref() {
                    self.kartei_pose = Some(scene.camera);
                }
            }
            self.apply_kartei_modes();
            self.kartei_camera_to_region();
            self.refresh_kartei_browser();
            let line = self.kartei_status_line();
            self.status = Some(line);
        } else {
            if let Some(scene) = self.scene.as_mut() {
                scene.clear_hidden_modes();
                scene.clear_kartei_focus();
            }
            // Kamera zurueck auf die gemerkte Pose (Block B): Ende/Esc kehrt
            // dorthin zurueck, wo der Nutzer vor dem Review stand.
            self.restore_kartei_pose();
            self.kartei_rect = None;
            // Geschlossen heisst: kein Overlay mehr — verbrauchte Draw-Daten
            // wuerden sonst einen toten Frame malen. Ein offener Karten-Dialog
            // (Block A) ist selbst ein Overlay und bleibt stehen.
            if self.editor.is_none() && self.card_dialog.is_none() {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.set_overlay(
                        Vec::new(),
                        egui_wgpu::ScreenDescriptor {
                            size_in_pixels: [1, 1],
                            pixels_per_point: 1.0,
                        },
                        egui::TexturesDelta::default(),
                    );
                }
                self.overlay_rect = None;
                self.card_dialog_rect = None;
            }
            self.status = Some("Kartei geschlossen".to_string());
        }
        self.mark_dirty();
    }

    /// Workspace fuer die Kartei: aus der Store-Herkunft oder der laufenden
    /// Sitzung. `None` bei synthetischen Szenen.
    fn kartei_workspace(&self) -> Option<String> {
        if let Some(session) = self.session.as_ref() {
            return Some(session.workspace().to_string());
        }
        match self.provenance.as_ref() {
            Some(Provenance::Store { workspace, .. }) => Some(workspace.clone()),
            _ => None,
        }
    }

    /// Kurzer Kartei-Stand fuer die Statuszeile.
    fn kartei_status_line(&self) -> String {
        match self.kartei.as_ref() {
            Some(kartei) => {
                if let Some(err) = kartei.error() {
                    format!("Kartei offen · {err}")
                } else if kartei.queue_len() == 0 {
                    format!("Kartei offen · Raum {}: nichts faellig", kartei.workspace())
                } else if let Some(card) = kartei.current() {
                    format!(
                        "Kartei offen · {}/{} · Karte {} ({} verdeckt)",
                        kartei.pos() + 1,
                        kartei.queue_len(),
                        card.id.chars().take(8).collect::<String>(),
                        card.hidden_oids.len()
                    )
                } else {
                    format!(
                        "Kartei offen · Raum {}: alle {} durchgegangen",
                        kartei.workspace(),
                        kartei.queue_len()
                    )
                }
            }
            None => "Kartei offen".to_string(),
        }
    }

    /// Traegt die Verdeckungsmodi der aktuellen Karte in die Szene ein und
    /// setzt den Kartei-Fokus (Block B: Dimmen ausserhalb des Zettelnetzes).
    ///
    /// Aufloesung ueber `GraphView::from_view` + `scene_for_card` gegen die
    /// aktuelle Canvas-View; Luecken (geloeschte/nicht platzierte OIDs) fallen
    /// weg. Ohne offene Leiste, ohne aktuelle Karte oder ohne View werden
    /// alle Modi zurueckgesetzt (normales Canvas-Verhalten). Tote Karten
    /// (kein lebender Zettel) werden **uebersprungen**, nicht abgebrochen.
    fn apply_kartei_modes(&mut self) {
        // Tote Karten wegskippen, bevor irgendetwas eingetragen wird: der
        // Session-Zyklus des Vorbilds macht dasselbe vor dem Zeichnen.
        self.skip_dead_kartei_cards();
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        scene.clear_hidden_modes();
        scene.clear_kartei_focus();
        if !self.kartei_open {
            return;
        }
        let (view, card, revealed) = match (scene.view(), self.kartei.as_ref()) {
            (Some(view), Some(kartei)) => match kartei.current() {
                Some(card) => (view.clone(), card.clone(), kartei.revealed().to_vec()),
                None => return,
            },
            _ => return,
        };
        let graph = thoughtloom_kartei::GraphView::from_view(&view);
        let Ok(card_scene) = thoughtloom_kartei::scene_for_card(&graph, &card, &revealed, None) else {
            return;
        };
        // Kartei-Fokus: OIDs des Zettelnetzes — alles darueber hinaus wird
        // gedimmt (Boxen im Shader, Kanten in `rebuild_edges`).
        let focus: HashSet<String> = card_scene
            .nodes
            .iter()
            .map(|node| node.oid.clone())
            .collect();
        scene.set_kartei_focus(&focus);
        let modes = crate::kartei::modes_for_scene(&card_scene);
        let ranks: Vec<(usize, String)> = (0..scene.len())
            .filter_map(|rank| scene.node_id(rank).map(|id| (rank, id.to_string())))
            .collect();
        for (rank, oid) in ranks {
            if let Some(mode) = modes.get(&oid) {
                scene.set_hidden_mode(rank, *mode);
            }
        }
    }

    /// Ueberspringt Karten, deren Zettel allesamt tot sind (geloescht oder
    /// nicht platziert) — die Review laeuft weiter, statt ins Leere zu zeigen
    /// (das Vorbild ueberspringt sie ebenso: kein View → Skip).
    fn skip_dead_kartei_cards(&mut self) {
        let Some(view) = self.scene.as_ref().and_then(|scene| scene.view()) else {
            return;
        };
        let view = view.clone();
        let Some(kartei) = self.kartei.as_mut() else {
            return;
        };
        kartei.skip_dead(&view);
    }

    /// Kamera auf den Region-Ausschnitt der aktuellen Karte (Block B).
    ///
    /// Nutzt dieselbe Fit-Logik wie `Scene::fit` (`FIT_MARGIN_PX` Rand,
    /// Zoom-Klemmung aus `thoughtloom-core`) — keine zweite Kamera-Abstraktion.
    /// Ohne Karte oder ohne Region (None) passiert nichts.
    fn kartei_camera_to_region(&mut self) {
        let Some(kartei) = self.kartei.as_ref() else {
            return;
        };
        let Some(card) = kartei.current() else {
            return;
        };
        let Some(region) = card.region else {
            return;
        };
        let Some(viewport) = self.renderer.as_ref().map(Renderer::viewport) else {
            return;
        };
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let rect = Rect::new(region.x, region.y, region.w, region.h);
        scene.fit_rect(viewport, rect, FIT_MARGIN_PX);
    }

    /// Kamera auf die vor dem Review gemerkte Pose zurueckstellen (Block B).
    ///
    /// Verwendet die Pose genau einmal — danach ist `kartei_pose` leer, damit
    /// ein erneutes Oeffnen von der aktuellen (gesprungenen) Pose aus merkt.
    fn restore_kartei_pose(&mut self) {
        if let Some(pose) = self.kartei_pose.take() {
            if let Some(scene) = self.scene.as_mut() {
                scene.camera = pose;
            }
        }
    }

    /// Naechste verdeckte OID der aktuellen Karte aufdecken.
    fn kartei_reveal(&mut self) {
        let view = match self.scene.as_ref().and_then(|s| s.view()) {
            Some(view) => view.clone(),
            None => {
                self.status = Some("Kartei: ohne Store-View kein Reveal".to_string());
                self.mark_dirty();
                return;
            }
        };
        let revealed = match self.kartei.as_mut() {
            Some(kartei) => kartei.reveal_next(&view),
            None => None,
        };
        self.apply_kartei_modes();
        self.status = Some(match revealed {
            Some(oid) => format!(
                "Kartei: {} aufgedeckt",
                oid.chars().take(8).collect::<String>()
            ),
            None => "Kartei: nichts mehr verdeckt".to_string(),
        });
        self.mark_dirty();
    }

    /// Alle verdeckten OIDs der aktuellen Karte auf einmal aufdecken.
    fn kartei_reveal_all(&mut self) {
        let view = match self.scene.as_ref().and_then(|s| s.view()) {
            Some(view) => view.clone(),
            None => {
                self.status = Some("Kartei: ohne Store-View kein Reveal".to_string());
                self.mark_dirty();
                return;
            }
        };
        let revealed = match self.kartei.as_mut() {
            Some(kartei) => kartei.reveal_all(&view),
            None => None,
        };
        self.apply_kartei_modes();
        self.refresh_kartei_browser();
        self.status = Some(match revealed {
            Some(oids) if oids.is_empty() => "Kartei: nichts mehr verdeckt".to_string(),
            Some(oids) => format!("Kartei: {} Zettel aufgedeckt", oids.len()),
            None => "Kartei: ohne Store-View kein Reveal".to_string(),
        });
        self.mark_dirty();
    }

    /// Aktuelle Karte mit `grade` bewerten und weitergehen; die Kamera springt
    /// auf die Region der naechsten Karte (Block B).
    fn kartei_review(&mut self, grade: i64) {
        let line = match self.kartei.as_mut() {
            Some(kartei) => kartei
                .review(grade)
                .unwrap_or_else(|| "Kartei: keine aktuelle Karte".to_string()),
            None => "Kartei: keine Sitzung".to_string(),
        };
        self.apply_kartei_modes();
        self.kartei_camera_to_region();
        self.refresh_kartei_browser();
        self.status = Some(line);
        self.mark_dirty();
    }

    /// Weiter zur naechsten Karte ohne Bewertung; die Kamera folgt der
    /// Region (Block B).
    fn kartei_skip(&mut self) {
        if let Some(kartei) = self.kartei.as_mut() {
            kartei.skip();
        }
        self.apply_kartei_modes();
        self.kartei_camera_to_region();
        self.refresh_kartei_browser();
        self.status = Some(self.kartei_status_line());
        self.mark_dirty();
    }

    /// Loesung der aktuellen Karte aufdecken/verdecken (Taste `L`, Block B).
    fn kartei_toggle_loesung(&mut self) {
        let shown = match self.kartei.as_mut() {
            Some(kartei) => kartei.toggle_loesung(),
            None => None,
        };
        self.status = Some(match shown {
            Some(true) => "Kartei: Loesung aufgedeckt".to_string(),
            Some(false) => "Kartei: Loesung verdeckt".to_string(),
            None => "Kartei: keine Loesung (leer oder keine Karte)".to_string(),
        });
        self.mark_dirty();
    }

    /// Klick-Reveal (Block B): deckt genau den angeklickten verdeckten
    /// Zettel der aktuellen Karte auf. `true`, wenn aufgedeckt wurde.
    fn kartei_reveal_at(&mut self, world: Point) -> bool {
        if !self.kartei_open {
            return false;
        }
        // Hit-Test wie die Auswahl: derselbe Grid-Weg, keine zweite Logik.
        let hit = self
            .scene
            .as_ref()
            .and_then(|scene| scene.grid.hit_test(world));
        let Some(rank) = hit else {
            return false;
        };
        // Nur kartei-verdeckte Zettel sind Kandidaten (Huelle/Block-Regel).
        let (oid, hidden) = {
            let Some(scene) = self.scene.as_ref() else {
                return false;
            };
            (scene.node_id(rank).map(str::to_string), scene.hidden_mode(rank) > 0.5)
        };
        let Some(oid) = oid else {
            return false;
        };
        if !hidden {
            return false;
        }
        let view = match self.scene.as_ref().and_then(|s| s.view()) {
            Some(view) => view.clone(),
            None => return false,
        };
        let revealed = match self.kartei.as_mut() {
            Some(kartei) => kartei.reveal_oid(&view, &oid),
            None => None,
        };
        match revealed {
            Some(true) => {
                self.apply_kartei_modes();
                self.status = Some(format!(
                    "Kartei: {} aufgedeckt",
                    oid.chars().take(8).collect::<String>()
                ));
                self.mark_dirty();
                true
            }
            Some(false) => {
                self.status = Some("Kartei: Zettel nicht verdeckt oder nicht in der Karte"
                    .to_string());
                self.mark_dirty();
                false
            }
            None => false,
        }
    }

    // -------------------------------------------- Karten-Dialog (Block A)

    /// `/card create` und `/card edit <id>`: Dialog oeffnen.
    ///
    /// Ohne Argument wird **angelegt**: die aktuelle Auswahl ist der
    /// Startzettel-Satz (alle angewaehlten Zettel Mitglied, **sichtbar** —
    /// Verdecken ist die Ausnahme, nicht der Default). Mit Kennung wird
    /// **bearbeitet**: Aufgabe, Loesung, Zettel und Verdeckung kommen aus der
    /// Karte vorbefuellt, der gespeicherte Ausschnitt bleibt erhalten.
    ///
    /// Eine synthetische Szene (keine View/Store-Sitzung) oeffnet nichts —
    /// Zettel-IDs gibt es nur mit Store.
    fn command_card(&mut self, rest: &str) {
        let arg = rest.trim();
        // Unterbefehle: `create` (Dialog aus Auswahl), `edit <id>` (Dialog
        // vorbefuellt) — Block A; `remove <karten-id> <zettel-id>` — Block E.
        // Kein Unterbefehl: ebenfalls Anlegen (kein Argument = create).
        let (sub, tail) = match arg.split_once(char::is_whitespace) {
            Some((sub, tail)) => (sub, tail.trim_start()),
            None => (arg, ""),
        };
        if sub.eq_ignore_ascii_case("remove") {
            self.command_card_remove(tail);
        } else if sub.eq_ignore_ascii_case("edit") {
            if tail.is_empty() {
                self.status = Some(
                    "Command: /card edit ohne Kennung — Karte in der Kartei-Leiste anwaehlen"
                        .to_string(),
                );
                self.mark_dirty();
            } else {
                self.card_dialog_open(Some(tail));
            }
        } else if arg.is_empty() || sub.eq_ignore_ascii_case("create") {
            self.card_dialog_open(None);
        } else {
            // Bloße Karten-Kennung: als Edit-Aufruf werten.
            self.card_dialog_open(Some(arg));
        }
    }

    /// `/card remove <karten-id> <zettel-id>` (Block E): die Bindung eines
    /// Zettels an eine Karte loesen — der Loesch-Guard nennt genau diesen Weg.
    ///
    /// Kennungen duerken **kurz** (8 Zeichen, wie in den Meldungen) oder
    /// vollstaendig sein; Praefix reicht. Karte fehlt oder Zettel nicht
    /// gebunden = sichtbarer Fehler, kein stiller No-Op.
    ///
    /// **Was geloest wird — ehrlich, nicht halb:**
    /// * Region-Karte **ohne** Ausschnitt: die Zugehoerigkeit ist
    ///   `card_items`/`hidden_oids` — `remove_card_item` loest sie wirklich;
    ///   danach laesst der Loesch-Guard den Zettel durch.
    /// * Region-Karte **mit** Ausschnitt: `remove_card_item` loescht nur die
    ///   Verdeckungszeile. Die Zugehoerigkeit ist **raeumlich** — der Zettel
    ///   bleibt Mitglied, solange seine Box den Ausschnitt schneidet. Hier
    ///   wird das gemeldet statt still halb geloest: der Ausschnitt muss
    ///   kleiner werden (`/card edit`, Block A) oder der Zettel rausbewegt
    ///   werden. Keine Ausnahmeliste, kein heimliches Regions-Shrinking —
    ///   das waere erfundene Semantik.
    /// * Frage-Karte: die Zettel stehen in `cards.question_oid`/`answer_oid`,
    ///   nicht in `card_items` — eine `card_items`-Loeschung haette keine
    ///   Wirkung. Meldung, kein Basteln an der Karte.
    fn command_card_remove(&mut self, rest: &str) {
        let args: Vec<&str> = rest.split_whitespace().collect();
        if args.len() != 2 {
            self.status = Some(
                "Command: /card remove <karten-id> <zettel-id> — zwei Kennungen noetig".to_string(),
            );
            self.mark_dirty();
            return;
        }
        let (card_key, oid) = (args[0], args[1]);
        // Kartei-Sitzung oeffnen, falls sie noch nicht steht (wie /card edit).
        let workspace = match self.kartei_workspace() {
            Some(ws) => ws,
            None => {
                self.status = Some(
                    "Command: /card remove — keine Store-Sitzung (synthetische Szene)".to_string(),
                );
                self.mark_dirty();
                return;
            }
        };
        if self.kartei.is_none() {
            self.kartei = Some(KarteiSession::open(&workspace));
        }
        // Karte per Kennung (kurz oder voll): exakt, dann Praefix.
        let card = self
            .kartei
            .as_ref()
            .and_then(|k| k.store())
            .and_then(|store| {
                store
                    .cards()
                    .ok()
                    .and_then(|cards| {
                        let ws_cards: Vec<Card> = cards
                            .into_iter()
                            .filter(|c| c.workspace == workspace)
                            .collect();
                        ws_cards
                            .iter()
                            .find(|c| c.id == card_key)
                            .cloned()
                            .or_else(|| {
                                ws_cards
                                    .iter()
                                    .find(|c| c.id.starts_with(card_key))
                                    .cloned()
                            })
                    })
            });
        let Some(card) = card else {
            self.status = Some(format!(
                "Command: /card remove — Karte \"{card_key}\" unbekannt"
            ));
            self.mark_dirty();
            return;
        };
        // Frage-Karten tragen ihre Zettel in cards-Spalten — card_items
        // loeschen waere wirkungslos. Melden, nicht basteln.
        if !card.is_region() {
            self.status = Some(format!(
                "Command: /card remove — {} ist eine Frage-Karte: ihre Zettel stehen in \
                 question_oid/answer_oid, nicht in card_items — Bindung nur ueber \
                 /card edit der Karte loesbar",
                browser_title(&card)
            ));
            self.mark_dirty();
            return;
        }
        // Bindung loesen (card_items-Zeile). `store_mut` ohne Zwischenspeicher:
        // die Kartei-Sitzung bleibt Eignerin des Stores.
        let removed = self
            .kartei
            .as_mut()
            .and_then(|k| k.store_mut())
            .and_then(|store| store.remove_card_item(&card.id, oid).ok());
        let removed = match removed {
            Some(removed) => removed,
            None => {
                self.status = Some(
                    "Command: /card remove — kein Kartei-Store, keine Mutation".to_string(),
                );
                self.mark_dirty();
                return;
            }
        };
        let card_title = browser_title(&card);
        if !removed {
            self.status = Some(format!(
                "Command: /card remove — Zettel {oid} ist nicht an Karte \"{card_title}\" \
                 gebunden (card_items)"
            ));
            self.mark_dirty();
            return;
        }
        // Region-Karte mit Ausschnitt: raeumliche Zugehoerigkeit bleibt —
        // ehrlich melden statt still halb zu loesen.
        let ausschnitt_hinweis = if card.region.is_some() {
            format!(
                " — Achtung: Ausschnitt-Karte, der Zettel bleibt raeumlich Mitglied, \
                 solange seine Box den Ausschnitt schneidet (Ausschnitt verkleinern: \
                 /card edit {short}); Loeschen bleibt blockiert, solange er drin liegt",
                short = card.id.chars().take(8).collect::<String>()
            )
        } else {
            String::new()
        };
        self.status = Some(format!(
            "Karte \"{card_title}\": Zettel {oid} entfernt (Verdeckung aufgehoben){ausschnitt_hinweis}"
        ));
        // Browser-Cache nachziehen: Zettelzahl und Modus koennten sich
        // aendern.
        self.refresh_kartei_browser();
        self.apply_kartei_modes();
        self.mark_dirty();
    }

    /// Dialog oeffnen (vorbefuellt fuer `id`, sonst Anlegen aus der Auswahl).
    fn card_dialog_open(&mut self, id: Option<&str>) {
        // Ohne Store-Sitzung keine Zettel-IDs — der Dialog haette nichts, worauf
        // er sich beziehen koennte. Kein Ersatzweg, kein Fake.
        let Some(session) = self.session.as_ref() else {
            self.status = Some(
                "Command: /card — keine Store-Sitzung (synthetische Szene), kein Dialog".to_string(),
            );
            self.mark_dirty();
            return;
        };
        let Some(scene) = self.scene.as_ref() else {
            self.status = Some("Command: /card — keine Szene".to_string());
            self.mark_dirty();
            return;
        };

        // Zettel der View in Zeichenreihenfolge, mit Kurzetikett.
        let mut items: Vec<CardDialogItem> = Vec::new();
        for rank in 0..scene.len() {
            let (Some(oid), label) = (
                scene.node_id(rank).map(str::to_string),
                scene
                    .node_content(rank)
                    .map(|text| dialog_label(text))
                    .unwrap_or_default(),
            ) else {
                continue;
            };
            items.push(CardDialogItem {
                oid,
                label,
                member: false,
                hidden: false,
            });
        }

        let aufgabe;
        let loesung;
        let focus;
        // Beim Bearbeiten die **volle** Karten-Kennung (ein Praefix aus der
        // Statuszeile wird aufgeloest); beim Anlegen leer.
        let mut resolved: Option<String> = None;
        match id {
            // Bearbeiten: Karte lesen, Items vorbefuellen, gespeicherten
            // Ausschnitt behalten (der Dialog haengt an `region`).
            Some(id) => {
                // Die Kartei-Sitzung oeffnen, falls sie noch nicht steht —
                // `/card edit` funktioniert auch ohne offene Leiste.
                if self.kartei.is_none() {
                    let workspace = session.workspace().to_string();
                    self.kartei = Some(KarteiSession::open(&workspace));
                }
                // Kennung aufloesen: die Statuszeile und die Leiste zeigen
                // nur die ersten acht Zeichen — ein Praefix muss deshalb
                // genau wie bei `/card remove` genuegen. Der Dialog merkt
                // sich die **volle** Kennung, sonst scheitert das Speichern
                // am Ausschnitt-Lookup.
                let card = self
                    .kartei
                    .as_ref()
                    .and_then(|k| k.card(id))
                    .or_else(|| {
                        let workspace = session.workspace();
                        self.kartei.as_ref().and_then(|k| k.store()).and_then(|store| {
                            store.cards().ok().and_then(|cards| {
                                cards.into_iter().find(|c| {
                                    c.workspace == workspace && c.id.starts_with(id)
                                })
                            })
                        })
                    });
                let Some(card) = card else {
                    self.status = Some(format!(
                        "Command: /card edit {id} — Karte unbekannt"
                    ));
                    self.mark_dirty();
                    return;
                };
                let id: &str = card.id.as_str();
                resolved = Some(card.id.clone());
                aufgabe = card.aufgabe.clone().unwrap_or_default();
                loesung = card.loesung.clone().unwrap_or_default();
                // Mitgliedschaft vorbefuellen: die gespeicherten card_items
                // (oid, hidden) — Zettel, die inzwischen nicht mehr in der
                // View stehen, bleiben als Luecke unmarkiert.
                let stored = self
                    .kartei
                    .as_ref()
                    .and_then(|k| k.card_items(id).ok())
                    .unwrap_or_default();
                for item in &mut items {
                    if let Some((_, hidden)) = stored.iter().find(|(oid, _)| *oid == item.oid) {
                        item.member = true;
                        item.hidden = *hidden;
                    }
                }
                // Fokus = **Feldindex**: 0 Aufgabe, 1 Loesung, ab 2 die
                // Zettel — die Aufgabe ist das erste Pflichtfeld und
                // bekommt den Fokus, nicht die Liste.
                focus = Some(0);
                self.status = Some(format!(
                    "Karten-Dialog: Karte {} bearbeiten — Aufgabe/Lösung/Zettel anpassen, \
                     Ctrl+Enter = speichern, Esc = abbrechen",
                    card.id.chars().take(8).collect::<String>()
                ));
            }
            // Anlegen: aktuelle Auswahl ist der Startzettel-Satz, sichtbar.
            None => {
                let selected: Vec<String> = scene.selection().iter().map(|&rank| {
                    scene.node_id(rank).map(str::to_string).unwrap_or_default()
                }).collect();
                for item in &mut items {
                    if selected.contains(&item.oid) {
                        item.member = true;
                    }
                }
                aufgabe = String::new();
                loesung = String::new();
                // Fokus = Feldindex (0 = Aufgabe): dort wird getippt, die
                // Zettel-Auswahl ist aus der Szene schon gesetzt.
                focus = Some(0);
                let count = selected.len();
                self.status = Some(format!(
                    "Karten-Dialog: {count} Zettel ausgewählt — Aufgabe eingeben, \
                     Ctrl+Enter = erstellen, Esc = abbrechen"
                ));
            }
        }

        self.card_dialog = Some(CardDialog {
            id: resolved,
            aufgabe,
            loesung,
            items,
            focus,
            region_pad: CARD_REGION_PAD,
        });
        self.editor = None;
        self.mark_dirty();
    }

    /// Dialog speichern: Anlegen (fit-to-selection) oder Bearbeiten
    /// (gespeicherter Ausschnitt). Leere Aufgabe wird abgelehnt.
    ///
    /// Beim Anlegen wird der Ausschnitt aus den gewaehlten Zetteln ueber
    /// `bounding_box` + Rand berechnet (User: fit-to-selection); beim
    /// Bearbeiten bleibt der gespeicherte Ausschnitt — sonst verschuebe sich
    /// die Karte bei jedem Edit (und der FSRS-Fortschritt in `schedule`
    /// haenge an einem wandernden Zettelnetz).
    fn card_dialog_save(&mut self) {
        let Some(dialog) = self.card_dialog.take() else {
            return;
        };
        let aufgabe = dialog.aufgabe.trim();
        if aufgabe.is_empty() {
            self.status = Some("Karten-Dialog: Aufgabe fehlt — sie ist Pflicht".to_string());
            self.card_dialog = Some(dialog);
            self.mark_dirty();
            return;
        }
        let members: Vec<(String, bool)> = dialog
            .items
            .iter()
            .filter(|item| item.member)
            .map(|item| (item.oid.clone(), item.hidden))
            .collect();

        // Kartei-Sitzung muss stehen (auch ohne offene Leiste).
        if self.kartei.is_none() {
            let Some(session) = self.session.as_ref() else {
                self.status = Some("Karten-Dialog: keine Store-Sitzung — keine Mutation".to_string());
                self.card_dialog = Some(dialog);
                self.mark_dirty();
                return;
            };
            let workspace = session.workspace().to_string();
            self.kartei = Some(KarteiSession::open(&workspace));
        }

        let result: Result<String, String> = match &dialog.id {
            Some(id) => {
                // Bearbeiten: gespeicherten Ausschnitt behalten.
                let region = self
                    .kartei
                    .as_ref()
                    .and_then(|k| k.card(id))
                    .and_then(|card| card.region);
                let Some(region) = region else {
                    self.status = Some(format!(
                        "Karten-Dialog: Karte {id} hat keinen Ausschnitt — nicht editierbar"
                    ));
                    self.card_dialog = Some(dialog);
                    self.mark_dirty();
                    return;
                };
                self.kartei
                    .as_mut()
                    .ok_or_else(|| "keine Kartei-Sitzung".to_string())
                    .and_then(|k| k.update_card(id, region, aufgabe, loesung_text(&dialog), &members))
                    .map(|()| {
                        format!(
                            "Karte {} bearbeitet — Zettelnetz aktualisiert, Lernstand unverändert",
                            short_id(id)
                        )
                    })
            }
            None => {
                // Anlegen: Ausschnitt aus den gewaehlten Zetteln + Rand.
                let view = self.scene.as_ref().and_then(|scene| scene.view().cloned());
                let Some(view) = view else {
                    self.status = Some(
                        "Karten-Dialog: keine View — Ausschnitt nicht berechenbar".to_string(),
                    );
                    self.card_dialog = Some(dialog);
                    self.mark_dirty();
                    return;
                };
                let oids: Vec<String> = members.iter().map(|(oid, _)| oid.clone()).collect();
                let graph = thoughtloom_kartei::GraphView::from_view(&view);
                let region = match thoughtloom_kartei::bounding_box(&graph, oids.iter(), dialog.region_pad) {
                    Some(region) => region,
                    None => {
                        self.status = Some(
                            "Karten-Dialog: keine Zettel gewählt — kein Ausschnitt".to_string(),
                        );
                        self.card_dialog = Some(dialog);
                        self.mark_dirty();
                        return;
                    }
                };
                let count = members.len();
                let loesung_note = if loesung_text(&dialog).is_some() {
                    " · Lösung hinterlegt"
                } else {
                    ""
                };
                self.kartei
                    .as_mut()
                    .ok_or_else(|| "keine Kartei-Sitzung".to_string())
                    .and_then(|k| k.create_card(region, aufgabe, loesung_text(&dialog), &members))
                    .map(|id| {
                        format!(
                            "Karte {} angelegt · {count} Zettel · heute fällig{loesung_note}",
                            short_id(&id)
                        )
                    })
            }
        };

        match result {
            Ok(outcome) => {
                // Refresh des Browsers, damit die neue/geaenderte Karte
                // sofort erscheint (falls die Leiste offen ist).
                self.refresh_kartei_browser();
                self.apply_kartei_modes();
                self.status = Some(outcome);
            }
            Err(err) => {
                self.card_dialog = Some(dialog);
                self.status = Some(format!("Karten-Dialog: {err}"));
            }
        }
        self.mark_dirty();
    }

    /// Tasten des Karten-Dialogs: Tab = naechstes Feld, Space = Schalter
    /// umlegen, Ctrl+Enter = speichern, Esc = abbrechen.
    ///
    /// Textfelder (Aufgabe/Loesung) laufen im egui-Textedit: Zeichen-Tasten
    /// kommen dorthin, solange `focus < 2` gilt — die Liste ist dann per Tab
    /// erreichbar. In der Liste toggelt Space den Fokussierten (Space im
    /// Textfeld bleibt Leerzeichen; egui entscheidet das im Pass selbst).
    fn card_dialog_key(&mut self, event: KeyEvent) {
        self.card_dialog_logical_key(event.logical_key);
    }

    /// Der eigentliche Tastenpfad, ohne die Huelle von `winit` — so ist er
    /// auch ohne Fenster pruefbar (`KeyEvent` hat private Felder).
    fn card_dialog_logical_key(&mut self, key: Key) {
        let ctrl = self.modifiers.control_key();
        match key {
            Key::Named(NamedKey::Escape) => {
                self.card_dialog = None;
                self.status = Some("Karten-Dialog abgebrochen — keine Mutation".to_string());
                self.mark_dirty();
            }
            Key::Named(NamedKey::Enter) if ctrl => self.card_dialog_save(),
            Key::Named(NamedKey::Tab) => {
                let Some(dialog) = self.card_dialog.as_mut() else {
                    return;
                };
                let n_fields = 2 + dialog.items.len();
                dialog.focus = Some(match dialog.focus {
                    None | Some(usize::MAX) => 0,
                    Some(i) => (i + 1) % n_fields,
                });
                self.mark_dirty();
            }
            Key::Named(NamedKey::Space) => {
                let Some(dialog) = self.card_dialog.as_mut() else {
                    return;
                };
                // Space wirkt nur in der Liste (Feld >= 2): dort toggelt er
                // Mitgliedschaft des fokussierten Zettels. In den Textfeldern
                // (Feld 0/1) bleibt Space ein Leerzeichen — `checked_sub`
                // statt `saturating_sub`, sonst traefe ein Leerzeichen in der
                // Aufgabe den ersten Zettel.
                if let Some(focus) = dialog.focus {
                    if let Some(item) = focus
                        .checked_sub(2)
                        .and_then(|index| dialog.items.get_mut(index))
                    {
                        item.member = !item.member;
                        self.mark_dirty();
                    }
                }
            }
            _ => {
                // Alles andere (Text, Backspace etc.) geht an das egui-Widget.
                self.mark_dirty();
            }
        }
    }

    // --------------------------------------- Kartei-Browser (Block D)

    /// Browser-Cache neu laden: alle lebenden Karten des Workspace plus Sets.
    ///
    /// Laeuft nur beim Oeffnen und nach Review/Skip/Lern-Aktionen — nicht pro
    /// Frame. Die Zettelzahl kommt aus der Live-Aufloesung gegen die aktuelle
    /// View (`scene_for_card`), sonst aus `card_oids` als Fallback. Ohne
    /// Sitzung/Store bleibt der Cache leer statt Daten zu erfinden.
    fn refresh_kartei_browser(&mut self) {
        self.kartei_cards.clear();
        self.kartei_sets.clear();
        self.kartei_zettel.clear();
        self.kartei_set_members.clear();
        let (Some(kartei), Some(workspace)) =
            (self.kartei.as_ref(), self.kartei_workspace())
        else {
            return;
        };
        let Some(store) = kartei.store() else {
            return;
        };
        let mut cards: Vec<Card> = match store.cards() {
            Ok(all) => all
                .into_iter()
                .filter(|card| card.workspace == workspace)
                .collect(),
            Err(_) => return,
        };
        // Faellige zuerst, dann nach Faelligkeitsdatum, dann Anlagefolge.
        cards.sort_by(|a, b| {
            let today = today_local();
            let a_due = a.is_due(today);
            let b_due = b.is_due(today);
            (b_due.cmp(&a_due))
                .then_with(|| a.due.cmp(&b.due))
                .then_with(|| a.id.cmp(&b.id))
        });
        if let Ok(sets) = store.sets(&workspace) {
            self.kartei_sets = sets;
        }
        for set in &self.kartei_sets.clone() {
            if let Ok(members) = store.set_cards(&set.id) {
                self.kartei_set_members.insert(
                    set.id.clone(),
                    members.into_iter().map(|card| card.id).collect(),
                );
            }
        }
        // Zettelzahl je Karte: Live-Aufloesung, wenn eine View da ist.
        let graph = self
            .scene
            .as_ref()
            .and_then(|scene| scene.view())
            .map(|view| thoughtloom_kartei::GraphView::from_view(&view.clone()));
        for card in &cards {
            let total = match &graph {
                Some(graph) => thoughtloom_kartei::scene_for_card(graph, card, &[], None)
                    .map(|scene| scene.nodes.len())
                    .unwrap_or_else(|_| card.card_oids().len()),
                None => card.card_oids().len(),
            };
            self.kartei_zettel.insert(card.id.clone(), total);
        }
        self.kartei_cards = cards;
        // Auswahl/Set-Filter muessen noch zeigen: sonst zuruecksetzen.
        if let Some(selected) = self.kartei_selected.as_deref() {
            if !self.kartei_cards.iter().any(|card| card.id == selected) {
                self.kartei_selected = None;
            }
        }
        if let Some(set_id) = self.kartei_set_filter.as_deref() {
            if !self.kartei_sets.iter().any(|set| set.id == set_id) {
                self.kartei_set_filter = None;
            }
        }
    }

    /// „Lernen (diese Karte)": Review nur mit der einen Karte starten.
    fn kartei_learn_one(&mut self, card_id: &str) {
        let card = self
            .kartei_cards
            .iter()
            .find(|card| card.id == card_id)
            .cloned();
        match (card, self.kartei.as_mut()) {
            (Some(card), Some(kartei)) => {
                kartei.start_with(vec![card.clone()]);
                self.kartei_selected = Some(card.id.clone());
                self.apply_kartei_modes();
                self.status = Some(format!(
                    "Kartei: lerne {}",
                    browser_title(&card)
                ));
            }
            _ => {
                self.status = Some("Kartei: keine Sitzung — nichts zu lernen".to_string());
            }
        }
        self.mark_dirty();
    }

    /// „Set lernen": Review nur mit den faelligen Karten des Sets starten.
    /// Leeres Set bzw. nichts faellig → Status statt leerer Queue.
    fn kartei_learn_set(&mut self, set_id: &str) {
        let set_name = self
            .kartei_sets
            .iter()
            .find(|set| set.id == set_id)
            .map(|set| set.name.clone())
            .unwrap_or_else(|| set_id.to_string());
        let due: Vec<Card> = self
            .kartei
            .as_ref()
            .and_then(|kartei| kartei.store())
            .and_then(|store| store.due_cards_in_set(set_id, today_local()).ok())
            .unwrap_or_default();
        match self.kartei.as_mut() {
            Some(kartei) if !due.is_empty() => {
                let count = due.len();
                kartei.start_with(due);
                self.apply_kartei_modes();
                self.status = Some(format!(
                    "Kartei: Set {set_name} — {count} faellige Karte(n)"
                ));
            }
            Some(_) => {
                self.status = Some(format!(
                    "Kartei: nichts faellig in Set {set_name}"
                ));
            }
            None => {
                self.status = Some("Kartei: keine Sitzung — nichts zu lernen".to_string());
            }
        }
        self.mark_dirty();
    }

    /// „Entsperren" (stillgelegte Karte): nutzt die vorhandene Store-API
    /// `release`.
    fn kartei_release(&mut self, card_id: &str) {
        let done = self
            .kartei
            .as_mut()
            .and_then(|kartei| kartei.store_mut())
            .and_then(|store| store.release(card_id).ok())
            .is_some();
        if done {
            self.refresh_kartei_browser();
            self.status = Some("Kartei: Karte entsperrt (Resets zurueckgesetzt)".to_string());
        } else {
            self.status = Some("Kartei: Entsperren fehlgeschlagen (kein Store?)".to_string());
        }
        self.mark_dirty();
    }

    /// „Suspendieren": stilllegen ueber die Store-API `suspend_card`.
    fn kartei_suspend(&mut self, card_id: &str) {
        let done = self
            .kartei
            .as_mut()
            .and_then(|kartei| kartei.store_mut())
            .and_then(|store| store.suspend_card(card_id).ok())
            .is_some();
        if done {
            self.refresh_kartei_browser();
            self.status = Some("Kartei: Karte stillgelegt".to_string());
        } else {
            self.status = Some("Kartei: Suspendieren fehlgeschlagen (kein Store?)".to_string());
        }
        self.mark_dirty();
    }

    /// „Loeschen": Soft-Delete ueber die Sitzung (Store plus Queue-Reload),
    /// damit die Karte sofort aus der faelligen Runde faellt.
    fn kartei_delete(&mut self, card_id: &str) {
        match self.kartei.as_mut().map(|kartei| kartei.delete_card(card_id)) {
            Some(Ok(())) => {
                self.refresh_kartei_browser();
                self.status = Some("Kartei: Karte geloescht".to_string());
            }
            Some(Err(err)) => {
                self.status = Some(format!("Kartei: Loeschen fehlgeschlagen — {err}"));
            }
            None => {
                self.status = Some("Kartei: keine Sitzung — nichts geloescht".to_string());
            }
        }
        self.mark_dirty();
    }

    // ------------------------------------------------- Workspace (Phase 5)

    /// Laedt die Raumliste des Stores neu (fuer Raum-Buttons und `/workspace`).
    /// Ohne Store-Herkunft bleibt die Liste leer; ein Lesefehler leert sie
    /// ebenfalls statt alte Namen anzubieten.
    fn refresh_workspace_options(&mut self) {
        let path = match self.provenance.as_ref() {
            Some(Provenance::Store { path, .. }) => path.clone(),
            _ => {
                self.workspace_options.clear();
                return;
            }
        };
        match Database::open(&path).and_then(|db| db.workspaces()) {
            Ok(workspaces) => {
                self.workspace_options = workspaces.into_iter().map(|w| w.id).collect();
            }
            Err(_) => self.workspace_options.clear(),
        }
    }

    /// Rhai-Workflows einrichten: Verzeichnis neben dem Store
    /// (`<store>/workflows`), Defaults beim Anlegen seeden (nie
    /// ueberschreiben), Skripte laden, aktiven Namen aus dem Sidecar
    /// (`store.workflows.json`) uebernehmen. Ohne Store bleibt die Engine
    /// leer und stumm. Rueckweg bei Raumwechsel derselbe.
    fn setup_workflows(&mut self) {
        let store_path = match self.provenance.as_ref() {
            Some(Provenance::Store { path, .. }) => path.clone(),
            _ => {
                self.workflows = WorkflowEngine::new("");
                return;
            }
        };
        let dir: PathBuf = store_path
            .parent()
            .map(|parent| parent.join("workflows"))
            .unwrap_or_else(|| PathBuf::from("workflows"));
        // Je Datei seeden, nicht je Verzeichnis: ein fehlendes Skript kommt
        // zurueck (auch wenn das Verzeichnis schon steht), ein vorhandenes
        // bleibt unangetastet — es ist live editierbar.
        let mut seeded = Vec::new();
        if std::fs::create_dir_all(&dir).is_ok() {
            for (name, source) in WORKFLOW_DEFAULTS {
                let path = dir.join(format!("{name}.rhai"));
                if !path.exists() && std::fs::write(&path, source).is_ok() {
                    seeded.push(*name);
                }
            }
        }
        if !seeded.is_empty() {
            eprintln!(
                "thoughtloom-render: Workflow-Skripte angelegt in {}: {}",
                dir.display(),
                seeded.join(", ")
            );
        }
        let mut engine = WorkflowEngine::new(&dir);
        match engine.load_dir() {
            Ok(count) => {
                eprintln!(
                    "thoughtloom-render: {} Workflow-Skripte in {}",
                    count,
                    dir.display()
                );
                let active = WorkflowPersistence::load(&store_path)
                    .active()
                    .map(str::to_string);
                if let Some(name) = active.as_deref() {
                    if engine.has(name) {
                        if engine.activate(name).is_ok() {
                            eprintln!("thoughtloom-render: Workflow aktiv: {name}");
                        }
                    }
                }
            }
            Err(err) => {
                self.status = Some(format!("Workflows laden fehlgeschlagen: {err}"));
                self.mark_dirty();
            }
        }
        self.workflows = engine;
    }

    /// Aktiven Workflow auf die erstellte Node feuern: Skript-Intents laufen
    /// ueber die Sitzung, danach wird die Szene neu aufgebaut (neue Raenge)
    /// und die Hoehen folgen. Gibt die Zahl zugelegter Nodes zurueck (0 =
    /// nichts passiert / kein Workflow aktiv / Fehler mit Status).
    fn run_workflow_for(&mut self, rank: usize) -> usize {
        if !self.workflows.is_active() {
            return 0;
        }
        let before = self
            .session
            .as_ref()
            .map_or(0, |session| session.nodes().len());
        let id = self
            .session
            .as_ref()
            .and_then(|session| session.node(rank))
            .map(|node| node.node.id.clone());
        let Some(id) = id else {
            return 0;
        };
        let engine = &self.workflows;
        let Some(session) = self.session.as_mut() else {
            return 0;
        };
        if let Err(err) = engine.fire_on_node_created(session, &id) {
            self.status = Some(format!("Workflow: {err}"));
            self.mark_dirty();
            return 0;
        }
        let after = self
            .session
            .as_ref()
            .map_or(before, |session| session.nodes().len());
        if after > before {
            self.sync_scene_from_session();
            self.refresh_all_node_heights();
            // `adopt_view` loescht die Auswahl — die erstellte Note bleibt
            // selektiert (Raenge sind stabil, Drain haengt hinten an).
            if let Some(scene) = self.scene.as_mut() {
                if rank < scene.len() {
                    scene.select_only(rank);
                }
            }
            after - before
        } else {
            0
        }
    }

    /// Aktiven Workflow mit einem Event feuern: Skript-Intents laufen ueber die
    /// Sitzung; legt der Workflow Nodes an, wird die Szene danach neu projiziert
    /// (neue Raenge) und die Hoehen folgen — die Auswahl kommt zurueck.
    ///
    /// Ohne aktiven Workflow, ohne Sitzung oder bei Skriptfehler passiert
    /// nichts (ein Fehler steht als Status im Titel).
    fn fire_workflow(&mut self, event: WorkflowEvent) {
        if !self.workflows.is_active() {
            return;
        }
        let before = self
            .session
            .as_ref()
            .map_or(0, |session| session.nodes().len());
        // Die Auswahl vor dem Neuaufbau merken: `adopt_view` loescht sie, die
        // Raenge sind aber stabil (Workflow-Nodes haengen hinten an).
        let selected: Vec<usize> = self
            .scene
            .as_ref()
            .map(|scene| scene.selection().iter().copied().collect())
            .unwrap_or_default();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(err) = self.workflows.fire(session, event) {
            self.status = Some(format!("Workflow: {err}"));
            self.mark_dirty();
            return;
        }
        let after = self
            .session
            .as_ref()
            .map_or(before, |session| session.nodes().len());
        if after <= before {
            return;
        }
        self.sync_scene_from_session();
        self.refresh_all_node_heights();
        if let Some(scene) = self.scene.as_mut() {
            for rank in selected {
                if rank < scene.len() {
                    scene.add_selected(rank);
                }
            }
        }
    }

    /// Auswahl-Poll: meldet dem aktiven Workflow eine geaenderte Auswahl.
    ///
    /// Wird nach jedem [`App::sync_scene_from_session`] aufgerufen und
    /// vergleicht die Objekt-IDs der Auswahl mit dem letzten Stand
    /// ([`App::previous_selection`]) — Raenge sind nach einem Neuaufbau
    /// bedeutungslos, IDs nicht. Nur eine echte Aenderung feuert.
    fn poll_selection_change(&mut self) {
        let current = match self.scene.as_ref() {
            Some(scene) => scene.selection_ids_set(),
            None => return,
        };
        if current == self.previous_selection {
            return;
        }
        self.previous_selection = current.clone();
        self.fire_workflow(WorkflowEvent::SelectionChanged {
            oids: current.into_iter().collect(),
        });
    }

    /// Wechselt den Raum: persistiert zuerst die aktuelle Kamera per
    /// [`StoreWriter::set_view_camera`] in die alte View (View-Persistenz),
    /// laedt dann per [`Database::canvas_view`] die neue Projektion und baut
    /// Szene plus Sitzung neu auf.
    ///
    /// Rollen-/Praedikatfilter bleiben bestehen (rollen-/praedikatgebunden),
    /// Suchtreffer, Auswahl und Kartei-Modi fallen weg (ranggebunden bzw.
    /// view-lokal); die Kartei-Sitzung wird zurueckgesetzt und beim naechsten
    /// Oeffnen fuer den neuen Raum geladen. Ohne Store-Herkunft oder bei
    /// unbekanntem Raum kommt [`CoreError`] zurueck und nichts aendert sich.
    fn switch_workspace(&mut self, workspace: &str) -> Result<(), CoreError> {
        let workspace = workspace.trim();
        if workspace.is_empty() {
            return Err(CoreError::UnknownWorkspace(workspace.to_string()));
        }
        let (path, current_view) = match self.provenance.as_ref() {
            Some(Provenance::Store {
                path, view_id, ..
            }) => (path.clone(), view_id.clone()),
            _ => return Err(CoreError::UnknownWorkspace(workspace.to_string())),
        };
        // View-Persistenz zuerst: die Pose des alten Raums geht sofort in den
        // Store, nicht erst beim Beenden — sonst verliert der Wechsel sie.
        if let (Some(view_id), Some(scene)) = (current_view, self.scene.as_ref()) {
            StoreWriter::open(&path)?.set_view_camera(&view_id, scene.camera)?;
        }
        let db = Database::open(&path)?;
        let room = db.workspace(workspace)?.name;
        let view = db.canvas_view(workspace)?;
        let target_is_srgb = self.renderer.as_ref().map_or(true, Renderer::is_srgb);
        let (role_filter, predicate_filter) = match self.scene.as_ref() {
            Some(scene) => (scene.role_filter(), scene.predicate_filter()),
            None => (None, None),
        };
        let mut scene = Scene::from_canvas_view(&view, target_is_srgb);
        scene.set_role_filter(role_filter);
        scene.set_predicate_filter(predicate_filter);
        let viewport = self
            .renderer
            .as_ref()
            .map(Renderer::viewport)
            .unwrap_or(Viewport::new(WINDOW_W as f64, WINDOW_H as f64));
        let session = CanvasSession::from_view(view.clone(), viewport);
        self.scene = Some(scene);
        self.session = Some(session);
        self.provenance = Some(Provenance::Store {
            path,
            workspace: workspace.to_string(),
            view_id: Some(view.view_id),
        });
        // Neue View, neue Raenge: die Trefferliste der alten View ist
        // wertlos (siehe [`App::clear_search_hits`]).
        self.clear_search_hits();
        self.home_camera = self.scene.as_ref().map(|scene| scene.camera);
        self.label = format!("{room} · Raum {workspace} · View {}", view.name);
        self.kartei = None;
        // Browser-Cache gehoert zum alten Raum (Block D).
        self.kartei_cards.clear();
        self.kartei_sets.clear();
        self.kartei_zettel.clear();
        self.kartei_set_members.clear();
        self.kartei_set_filter = None;
        self.kartei_selected = None;
        self.refresh_workspace_options();
        self.setup_workflows();
        // Content-Hoehen entstehen aus dem Text neu (wie beim Start).
        self.refresh_all_node_heights();
        self.apply_kartei_modes();
        Ok(())
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        // In egui-Rechtecken (Editor, Kartei-Leiste, Workspace-Leiste,
        // Zeigermodus-Leiste) scrollt egui; der Canvas zoomt nicht.
        if self.egui_has_widgets() && self.cursor_in_overlay() {
            return;
        }
        let angle = match delta {
            MouseScrollDelta::LineDelta(_, lines) => lines as f64 * ANGLE_PER_NOTCH,
            MouseScrollDelta::PixelDelta(pixels) => pixels.y / PIXELS_PER_NOTCH * ANGLE_PER_NOTCH,
        };
        if angle == 0.0 {
            return;
        }
        let Some(viewport) = self.renderer.as_ref().map(Renderer::viewport) else {
            return;
        };
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let anchor = Point::new(self.cursor.x, self.cursor.y);
        scene.camera.wheel_zoom(anchor, angle, viewport);
        self.mark_dirty();
    }

    // ---------------------------------------------------------- Texteditor

    /// `true`, wenn zwei Linksdrucke zeitlich und raeumlich zusammenfallen.
    ///
    /// winit liefert keine Klickzahl, deshalb wird der Doppelklick hier aus
    /// Zeit und Strecke erkannt. Nach einem erkannten Paar beginnt die
    /// Erkennung von vorn — der dritte Druck ist kein dritter Klick.
    fn is_double_click(&mut self) -> bool {
        let now = Instant::now();
        let double = self.last_click.map_or(false, |(at, pos)| {
            now.duration_since(at).as_millis() <= DOUBLE_CLICK_MS
                && (pos.x - self.cursor.x).abs() <= DOUBLE_CLICK_PX
                && (pos.y - self.cursor.y).abs() <= DOUBLE_CLICK_PX
        });
        self.last_click = if double {
            None
        } else {
            Some((now, self.cursor))
        };
        double
    }

    /// Doppelklick auf eine Node: Textbearbeitung beginnen.
    ///
    /// Der Puffer startet mit dem, was die Node gerade zeigt; der Canvas-Text
    /// der Node ist waehrenddessen ausgeblendet (kein Geister-Doppel unter dem
    /// Popup), das IME wird freigeschaltet, damit Preedit/Commit ankommen.
    fn begin_edit(&mut self, rank: usize) {
        let loaded = match self.scene.as_ref() {
            Some(scene) => scene
                .node_content(rank)
                .map(|content| (content.to_string(), scene.node_id(rank).map(short_id))),
            None => return,
        };
        let Some((text, id)) = loaded else {
            self.status = Some("Bild-Node — kein Texteditor".to_string());
            self.mark_dirty();
            return;
        };
        let object = id.unwrap_or_else(|| format!("synthetisch#{rank}"));
        self.editor = Some(Editor {
            rank,
            object: object.clone(),
            original: text.clone(),
            text,
        });
        self.editor_wants_focus = true;
        if let Some(scene) = self.scene.as_mut() {
            scene.begin_edit(rank);
        }
        self.refresh_node_height(rank);
        self.focus_for_edit(rank);
        if let Some(window) = &self.window {
            window.set_ime_allowed(true);
        }
        self.status = Some(format!("Editor {object} — Ctrl+Enter/Ctrl+S = speichern, Esc = verwerfen"));
        self.mark_dirty();
    }

    /// Bearbeitung abschliessen: der Entwurf wird Text der Node.
    ///
    /// Der Text geht als `thoughtloom_core::Mutation::SetContent` an die Sitzung;
    /// persistiert wird er damit noch nicht — den Puffer schreibt beim Beenden
    /// [`Provenance::commit`] in einer Transaktion.
    fn edit_commit(&mut self) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        self.editor_wants_focus = false;
        if let Some(window) = &self.window {
            window.set_ime_allowed(false);
        }
        let text = editor.text;
        // Fuer den Hook braucht der neue Text eine eigene Bindung: `text`
        // wandert gleich in die Szene (`set_node_content` nimmt ihn by value).
        let committed_text = text.clone();
        let chars = text.chars().count();
        let lines = text.matches('\n').count() + 1;
        let has_session = self.session.is_some();
        let before = self
            .session
            .as_ref()
            .map_or(0, |session| session.pending().len());
        let known = match self.session.as_mut() {
            Some(session) => session.set_node_content(editor.rank, text.clone()),
            None => false,
        };
        let queued = self
            .session
            .as_ref()
            .map_or(0, |session| session.pending().len())
            > before;
        if let Some(scene) = self.scene.as_mut() {
            scene.set_node_content(editor.rank, text);
            scene.end_edit();
        }
        // Der Entwurf ist jetzt der Text der Node: die Zettelhoee folgt ihm
        // (statt der Editor-Hoehe), weiterhin ohne Placement-Mutation.
        self.refresh_node_height(editor.rank);
        let object = editor.object;
        // Workflow-Hook `on_node_edited` (nur bei echter Aenderung): der
        // Core-Vertrag traegt oid, alten und neuen Text. Ohne Store-Objekt
        // (synthetische Szene) gibt es keine oid — dann kein Event.
        if editor.original != committed_text {
            let oid = self
                .scene
                .as_ref()
                .and_then(|scene| scene.node_id(editor.rank))
                .map(str::to_string);
            if let Some(oid) = oid {
                self.fire_workflow(WorkflowEvent::NodeEdited {
                    oid,
                    old: editor.original,
                    new: committed_text,
                });
            }
        }
        self.status = Some(match (has_session && known, queued) {
            (true, true) => format!(
                "Node {object}: {chars} Zeichen, {lines} Zeilen — als Mutation::SetContent \
                 vorgemerkt (Writer schreibt beim Beenden)"
            ),
            (true, false) => format!("Node {object}: Text unveraendert — keine Mutation"),
            (false, _) if has_session => format!(
                "Node {object}: {chars} Zeichen lokal uebernommen — Rang ohne Store-Objekt, \
                 keine Mutation"
            ),
            (false, _) => format!(
                "Node {object}: {chars} Zeichen, {lines} Zeilen lokal uebernommen — \
                 synthetische Szene ohne Store-Mutation"
            ),
        });
        self.mark_dirty();
    }

    /// Bearbeitung verwerfen: der Stand vom Beginn wird wiederhergestellt,
    /// es entsteht keine Mutation.
    fn edit_cancel(&mut self) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        self.editor_wants_focus = false;
        if let Some(window) = &self.window {
            window.set_ime_allowed(false);
        }
        if let Some(scene) = self.scene.as_mut() {
            scene.set_node_content(editor.rank, editor.original);
            scene.end_edit();
        }
        // Zurueck auf den Ausgangstext heisst auch: zurueck auf dessen Hoehe.
        self.refresh_node_height(editor.rank);
        self.status = Some(format!(
            "Bearbeitung von Node {} verworfen — Ausgangstext wiederhergestellt, keine Mutation",
            editor.object
        ));
        self.mark_dirty();
    }


    /// Holt die bearbeitete Node in den Blick, wenn die Kamera unter
    /// [`TEXT_MIN_ZOOM`] steht: Mitte auf die Node, Zoom auf [`EDITOR_ZOOM`].
    ///
    /// `true`, wenn die Kamera bewegt wurde. Oberhalb der Text-LOD aendert
    /// sich nichts — die Pose des Nutzers bleibt sonst unangetastet.
    fn focus_for_edit(&mut self, rank: usize) -> bool {
        let Some(scene) = self.scene.as_mut() else {
            return false;
        };
        if scene.camera.zoom >= TEXT_MIN_ZOOM {
            return false;
        }
        let center = match scene.instances.get(rank) {
            Some(instance) => Point::new(
                instance.min[0] as f64 + instance.size[0] as f64 * 0.5,
                instance.min[1] as f64 + instance.size[1] as f64 * 0.5,
            ),
            None => return false,
        };
        scene.camera.center = center;
        scene.camera.zoom = EDITOR_ZOOM;
        true
    }

    /// Hoehe einer Node aus dem Inhalt neu berechnen und in **Szene und
    /// Sitzung** setzen (dieselbe Hoehe, dieselben Raenge).
    ///
    /// Der TextRenderer wird nur lesend geborgt, Text/Breite/Rolle kommen aus
    /// der Szene; erst danach wird mutiert. `false`, wenn kein Renderer, keine
    /// Szene oder keine Text-Node am Rang steht.
    fn refresh_node_height(&mut self, rank: usize) -> bool {
        let (Some(renderer), Some(scene)) = (self.renderer.as_ref(), self.scene.as_mut()) else {
            return false;
        };
        let Some(height) = node_height_for(renderer, scene, rank) else {
            return false;
        };
        let scene_ok = scene.set_node_height(rank, height);
        let session_ok = self
            .session
            .as_mut()
            .map_or(false, |session| session.set_node_height(rank, height as f64));
        scene_ok || session_ok
    }

    /// Hoehen aller Nodes aus dem Inhalt setzen — nach dem Laden und nach
    /// jedem Neuaufbau der Szene (Verwerfen/Wiederherstellen/Undo), weil
    /// [`Scene::adopt_view`] die Boxen wieder aus der Platzierung ableitet.
    fn refresh_all_node_heights(&mut self) {
        let (Some(renderer), Some(scene)) = (self.renderer.as_ref(), self.scene.as_mut()) else {
            return;
        };
        apply_node_heights(renderer, scene, self.session.as_mut());
    }


    fn on_key(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) {
        // Der Editor ist modal: laeuft er, gehoeren alle Tasten egui.
        // Pfeile bleiben dort Text (Ctrl+Enter/Ctrl+S = Commit, Esc = Cancel via Overlay).
        if self.editor.is_some() {
            self.mark_dirty();
            return;
        }
        if event.state != ElementState::Pressed {
            return;
        }
        if self.search_active {
            self.search_key(event);
            return;
        }
        if self.command_active {
            self.command_key(event);
            return;
        }
        // Karten-Dialog (`/card create`/`/card edit`, Block A): modal wie
        // Editor/Suche/Command — der Dialog haelt seinen eigenen Zustand
        // (Feld-Fokus, Space-Toggles) und verwirft jede Taste, die die
        // Chords/Grade-Tasten sonst feuern wuerden. Muss VOR allen
        // Kartei-Tasten (Grades 1-4, Loesung L) stehen.
        if self.card_dialog.is_some() {
            self.card_dialog_key(event);
            return;
        }
        if self.command_active {
            self.command_key(event);
            return;
        }
        if event.repeat {
            return;
        }
        // Kartei-Grade-Tasten (Block B): `1`-`4` bewerten die aktuelle Karte
        // — nur wenn die Kartei offen ist und kein Modal (Editor/Suche/
        // Command/Dialog, alle oben bereits zurueckgekehrt) und kein
        // Modifikator aktiv ist; sonst tippen sie als Ziffer in Textfelder.
        // Physischer KeyCode wie bei den Bookmarks: das Layout ist egal.
        if self.kartei_open {
            if let PhysicalKey::Code(code) = event.physical_key {
                if let Some(grade) = kartei_grade_from_key(code) {
                    let ctrl = self.modifiers.control_key();
                    let alt = self.modifiers.alt_key();
                    let shift = self.modifiers.shift_key();
                    if !ctrl && !alt && !shift {
                        self.kartei_review(grade);
                        return;
                    }
                }
                // Loesung aufdecken (`L`): nur ohne Modifikatoren — der
                // Karten-Dialog (Strg-feldbezogene Shortcuts) ist oben
                // bereits bedient.
                if code == KeyCode::KeyL {
                    let ctrl = self.modifiers.control_key();
                    let alt = self.modifiers.alt_key();
                    let shift = self.modifiers.shift_key();
                    if !ctrl && !alt && !shift {
                        self.kartei_toggle_loesung();
                        return;
                    }
                }
            }
        }
        // Richtungs-Platzhalter fuers Laptop (Steno ist der Hauptweg):
        // Pfeile navigieren, Ctrl+Pfeil spawnt, Alt+Pfeil bewegt,
        // Shift+Links/Rechts macht schmaler/breiter (nur 4 Richtungen —
        // Diagonalen kann Steno). Modale sind oben bereits zurueckgekehrt;
        // Ctrl+F / Ctrl+K sind Character-Shortcuts und bleiben unberuehrt.
        // AltGr (Ctrl+Alt) faellt bewusst durch.
        if let PhysicalKey::Code(code) = event.physical_key {
            if let Some(dir) = arrow_direction(code) {
                let ctrl = self.modifiers.control_key();
                let alt = self.modifiers.alt_key();
                let shift = self.modifiers.shift_key();
                let ctrl_only = ctrl && !alt;
                let alt_only = alt && !ctrl;
                let shift_only = shift && !ctrl && !alt;
                if ctrl && alt {
                    // AltGr: kein Canvas-Kommando.
                } else if ctrl_only {
                    self.spawn_in_direction(dir);
                    return;
                } else if alt_only {
                    self.move_focused_in_direction(dir);
                    return;
                } else if shift_only && dir == (-1, 0) {
                    self.resize_focused_width(-NAV_WIDTH_STEP);
                    return;
                } else if shift_only && dir == (1, 0) {
                    self.resize_focused_width(NAV_WIDTH_STEP);
                    return;
                } else {
                    self.navigate_in_direction(dir);
                    return;
                }
            }
            // Bookmarks (Ctrl+Shift+1-9 = setzen, Ctrl+1-9 = anspringen): Pose
            // und Auswahl merken bzw. laden. Physischer KeyCode, damit das
            // Layout egal ist (wie bei den Pfeilen). Modale (Editor, Suche,
            // Command) sind oben bereits zurueckgekehrt.
            if let Some(slot) = digit_to_bookmark_slot(code) {
                let ctrl = self.modifiers.control_key();
                let shift = self.modifiers.shift_key();
                let alt = self.modifiers.alt_key();
                // Ctrl+Shift = setzen, Ctrl allein = anspringen, sonst Ziffer als Text.
                if ctrl && shift && !alt {
                    self.save_bookmark(slot);
                    return;
                } else if ctrl && !shift && !alt {
                    self.restore_bookmark(slot);
                    return;
                }
            }
        }
        // `/` oeffnet die Command-Zeile: der Slash ist das Kommandozeichen und
        // wird nicht in den Puffer uebernommen (sonst stuende er doppelt
        // darin). AltGr meldet sich auf manchen Plattformen als Ctrl+Alt und
        // bleibt deshalb wie im Editor als Zeichen erlaubt.
        let ctrl = self.modifiers.control_key();
        let alt_graph = ctrl && self.modifiers.alt_key();
        if (!ctrl || alt_graph)
            && matches!(&event.logical_key, Key::Character(text) if text.as_str() == "/")
        {
            self.begin_command();
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Enter)) {
            let rank = self.scene.as_ref().and_then(|scene| {
                (scene.selection_count() == 1)
                    .then(|| scene.selection().iter().next().copied())
                    .flatten()
            });
            if let Some(rank) = rank {
                self.begin_edit(rank);
                return;
            }
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.drag.is_some() {
                    // Escape bricht den Zug ab, statt zu beenden.
                    self.cancel_drag();
                } else if self.lasso.is_some() {
                    // Lasso abbrechen: keine Auswahl-Aenderung.
                    self.cancel_lasso();
                } else if self.kartei_open {
                    // Kartei offen (Block B): Escape beendet das Review und
                    // holt die Kamera auf die vormals gemerkte Pose zurueck.
                    self.toggle_kartei();
                } else if self.scene.as_ref().map_or(false, Scene::has_selection) {
                    self.clear_selection();
                } else {
                    self.shutdown();
                    event_loop.exit();
                }
            }
            Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) => {
                self.delete_selection()
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("f") =>
            {
                self.begin_search()
            }
            // Treffer-Zyklus der letzten Suche. Er gilt auch **nach** dem
            // Suchdialog: die Trefferliste bleibt stehen, damit man ohne neue
            // Anfrage durchblaettern kann. Shift dreht die Richtung um.
            Key::Named(NamedKey::F3) => {
                if self.modifiers.shift_key() {
                    self.search_prev()
                } else {
                    self.search_next()
                }
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("g") =>
            {
                if self.modifiers.shift_key() {
                    self.search_prev()
                } else {
                    self.search_next()
                }
            }
            Key::Character(text) if text.as_str().eq_ignore_ascii_case("f") => self.fit_all(),
            Key::Character(text) if text.as_str().eq_ignore_ascii_case("r") => self.reset_camera(),
            // `M` schaltet den Zeigermodus (Auswaehlen -> Box). Kein
            // Modifikator: mit Ctrl/Alt traefe es die App-Shortcuts oben
            // (Ctrl+... faellt hier durch, weil die Zweige vorher greifen).
            Key::Character(text)
                if text.as_str().eq_ignore_ascii_case("m")
                    && !self.modifiers.control_key()
                    && !self.modifiers.alt_key() =>
            {
                self.cycle_pointer_mode()
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("a") =>
            {
                self.select_all()
            }
            // Ctrl+C: Auswahl in Zeichenreihenfolge verketten (`sys:child`).
            // Unter zwei Zetteln nur eine Meldung, keine stille Wirkung.
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("c") =>
            {
                self.chain_selection()
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("d") =>
            {
                self.delete_relation_between_selection()
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("z") =>
            {
                self.undo_last()
            }
            // Ctrl+Y = Redo (Gegenstueck zu Ctrl+Z, wie im Core-Stapel).
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("y") =>
            {
                self.redo_last()
            }
            Key::Character(text)
                if self.modifiers.control_key() && text.as_str().eq_ignore_ascii_case("k") =>
            {
                self.toggle_kartei()
            }
            _ => {}
        }
    }

    /// Startet die modale Suche im aktuellen Store-Raum.
    fn begin_search(&mut self) {
        self.search_query.clear();
        self.search_active = true;
        self.status = Some("Suche: Anfrage eingeben, Enter = suchen, Esc = abbrechen".to_string());
        self.mark_dirty();
    }

    fn search_key(&mut self, event: KeyEvent) {
        if event.repeat {
            return;
        }
        match event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.search_active = false;
                self.status = Some("Suche abgebrochen".to_string());
                self.mark_dirty();
            }
            Key::Named(NamedKey::Enter) => self.execute_search(),
            Key::Named(NamedKey::Backspace) => {
                self.search_query.pop();
                self.status = Some(format!("Suche: {}", self.search_query));
                self.mark_dirty();
            }
            Key::Named(NamedKey::Space) => {
                self.search_query.push(' ');
                self.status = Some(format!("Suche: {}", self.search_query));
                self.mark_dirty();
            }
            Key::Character(text) => {
                if !self.modifiers.control_key() && !self.modifiers.alt_key() {
                    self.search_query.push_str(text.as_str());
                    self.status = Some(format!("Suche: {}", self.search_query));
                    self.mark_dirty();
                }
            }
            _ => {}
        }
    }

    fn execute_search(&mut self) {
        let query = self.search_query.trim().to_string();
        if is_empty_query(&query) {
            self.status = Some("Suche: leere Anfrage".to_string());
            self.mark_dirty();
            return;
        }
        self.search_active = false;
        self.run_find(&query);
    }

    /// Sucht `query` im aktuellen Store-Raum und markiert **alle** Treffer auf
    /// dieser Canvas-View als Suchtreffer ([`Scene::set_search_hits`], sichtbar
    /// ueber [`Scene::highlight_search_results`]); der erste Treffer wird
    /// zusaetzlich fokussiert und ausgewaehlt. Gemeinsamer Pfad von `Ctrl+F`
    /// ([`App::execute_search`]) und `/find` ([`App::command_find`]).
    ///
    /// Die vollstaendige Rangfolge bleibt in [`App::search_hits`] stehen: sie
    /// ist die Grundlage des Treffer-Zyklus (`F3`/`Ctrl+G` = naechster,
    /// `Shift+F3`/`Ctrl+Shift+G` = voriger, siehe [`App::search_next`]); der
    /// Zeiger beginnt beim ersten Treffer.
    fn run_find(&mut self, query: &str) {
        let query = query.trim();
        if is_empty_query(query) {
            self.status = Some("Suche: leere Anfrage".to_string());
            self.mark_dirty();
            return;
        }
        // Die Anfrage ueberlebt das Verwerfen der Liste: `/next` wiederholt
        // sie, wenn die Szene neu projiziert wurde.
        self.search_term = query.to_string();
        let (path, workspace) = match self.provenance.as_ref() {
            Some(Provenance::Store { path, workspace, .. }) => (path.clone(), workspace.clone()),
            _ => {
                self.status = Some("Suche: synthetische Szene ohne Store".to_string());
                self.mark_dirty();
                return;
            }
        };
        let db = match Database::open(path) {
            Ok(db) => db,
            Err(err) => {
                self.status = Some(format!("Suche fehlgeschlagen: {err}"));
                self.mark_dirty();
                return;
            }
        };
        let hits = match db.search_fts(Some(workspace.as_str()), query, 50) {
            Ok(hits) => hits,
            Err(err) => {
                self.status = Some(format!("Suche fehlgeschlagen: {err}"));
                self.mark_dirty();
                return;
            }
        };
        let ranks = match self.scene.as_ref().and_then(|scene| scene.view()) {
            Some(view) => ranks_for_hits(view, &hits),
            None => Vec::new(),
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.set_search_hits(&ranks);
        }
        let total = ranks.len();
        // Neue Liste, neuer Zeiger: der Zyklus beginnt beim ersten Treffer —
        // auch wenn die vorige Suche weiter hinten stand. `rank` wandert in die
        // Liste, die Anzeige zaehlt vorher ab (`total`).
        self.search_hits = ranks;
        self.search_pos = 0;
        match self.search_hits.first().copied() {
            Some(rank) => {
                self.focus_search_hit(rank);
                self.status = Some(format!(
                    "Suche: {} Treffer, {} auf dieser View markiert — Treffer 1/{} \
                     fokussiert (F3 = naechster, Shift+F3 = voriger)",
                    hits.len(),
                    total,
                    total
                ));
            }
            None => {
                self.status = Some(format!(
                    "Suche: {} Treffer, kein Treffer auf dieser Canvas-View",
                    hits.len()
                ));
            }
        }
        self.mark_dirty();
    }

    /// Fokussiert einen Treffer-Rang: Auswahl ersetzen, Kamera auf die Mitte
    /// holen und unter der Text-LOD heranzoomen — derselbe Griff wie beim
    /// ersten Treffer von `Ctrl+F`.
    fn focus_search_hit(&mut self, rank: usize) {
        if !self.scene.as_ref().map_or(false, |scene| rank < scene.len()) {
            return;
        }
        if let Some(scene) = self.scene.as_mut() {
            scene.select_only(rank);
        }
        // Kamera plus Sitzung, wie jede andere Fokus-Bewegung
        // ([`App::follow_rank`]) — sonst startet der naechste Mitte-Spawn an
        // der alten Stelle.
        self.follow_rank(rank);
        if let Some(scene) = self.scene.as_mut() {
            if scene.camera.zoom < TEXT_MIN_ZOOM {
                scene.camera.zoom = EDITOR_ZOOM;
            }
        }
    }

    /// `F3`/`Ctrl+G`: naechster Treffer der letzten Suche (zyklisch).
    fn search_next(&mut self) {
        self.step_search(true);
    }

    /// `Shift+F3`/`Ctrl+Shift+G`: voriger Treffer der letzten Suche (zyklisch).
    fn search_prev(&mut self) {
        self.step_search(false);
    }

    /// Ein Schritt im Treffer-Zyklus der letzten Suche.
    ///
    /// Der Zeiger laeuft ueber [`App::search_hits`] und **wrappt** an beiden
    /// Enden; die Liste bleibt nach dem Suchdialog stehen, damit der Zyklus
    /// ohne neue FTS-Abfrage weitergeht. Stale Raenge (die Szene wurde neu
    /// projiziert) verwerfen die Liste sichtbar, statt still falsch zu
    /// springen.
    fn step_search(&mut self, forward: bool) {
        if self.search_hits.is_empty() {
            self.status = Some(
                "Suche: keine Trefferliste — erst mit Ctrl+F oder /find suchen".to_string(),
            );
            self.mark_dirty();
            return;
        }
        let stale = self
            .scene
            .as_ref()
            .map_or(true, |scene| self.search_hits.iter().any(|rank| *rank >= scene.len()));
        if stale {
            self.clear_search_hits();
            self.status = Some(
                "Suche: Szenenaufbau hat die Raenge verschoben — Trefferliste verworfen, \
                 erneut suchen"
                    .to_string(),
            );
            self.mark_dirty();
            return;
        }
        let total = self.search_hits.len();
        self.search_pos = cycle_index(total, self.search_pos, forward);
        let rank = self.search_hits[self.search_pos];
        self.focus_search_hit(rank);
        self.status = Some(format!(
            "Suche: Treffer {}/{} fokussiert (F3 = naechster, Shift+F3 = voriger)",
            self.search_pos + 1,
            total
        ));
        self.mark_dirty();
    }

    /// Vergisst die Trefferliste samt Markierung (Workspace-Wechsel,
    /// Szenen-Neuaufbau): Raenge sind view-lokal und danach stale.
    fn clear_search_hits(&mut self) {
        self.search_hits.clear();
        self.search_pos = 0;
        if let Some(scene) = self.scene.as_mut() {
            scene.clear_search_hits();
        }
    }

    // -------------------------------------------------------- Command-Zeile

    /// `/`: Command-Zeile oeffnen.
    ///
    /// Der Slash selbst ist das Kommandozeichen und landet **nicht** im
    /// Puffer — sonst stuende er doppelt darin (einmal aus dem Oeffnen, einmal
    /// aus der Zeicheneingabe).
    fn begin_command(&mut self) {
        self.begin_command_prefilled("");
    }

    /// Wie [`App::begin_command`], aber mit vorbelegtem Puffer: der Chord
    /// traegt kein Argument, er oeffnet die Zeile (`/move-to ` bzw. `/link `)
    /// und der Rest wird getippt (Dialog-Semantik des Vorbilds). Der Hinweis
    /// nennt den jeweiligen Rest — ein generisches „Zielraum tippen" waere
    /// beim `/link ` falsch.
    fn begin_command_prefilled(&mut self, prefill: &str) {
        self.command_query.clear();
        self.command_query.push_str(prefill);
        self.command_active = true;
        self.status = Some(if prefill.is_empty() {
            COMMAND_HELP.to_string()
        } else {
            let hint = if prefill.trim_start().starts_with("link") {
                "Praedikat und Ziel tippen"
            } else {
                "Zielraum tippen"
            };
            format!("Command: /{prefill} — {hint}, Enter = ausfuehren")
        });
        self.mark_dirty();
    }

    /// Sichtbarer Stand der Command-Zeile: Kommandozeichen plus Getipptes.
    fn command_line(&self) -> String {
        format!("Command: /{}", self.command_query)
    }

    /// Tasten der Command-Zeile: sammeln, ausfuehren, abbrechen.
    ///
    /// Die Zeile ist modal wie die Suche, aber ohne Entwurf an einer Node:
    /// Zeichen (auch Wiederholung beim Halten), Leerzeichen und Backspace
    /// fuellen [`App::command_query`], `Enter` fuehrt aus, `Esc` verwirft.
    fn command_key(&mut self, event: KeyEvent) {
        let ctrl = self.modifiers.control_key();
        // AltGr meldet sich auf manchen Plattformen als Ctrl+Alt; solche
        // Zeichen (`@`, `~`, `{` …) gehoeren in den Befehlstext.
        let alt_graph = ctrl && self.modifiers.alt_key();
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.command_active = false;
                self.command_query.clear();
                self.status = Some("Command abgebrochen — keine Mutation".to_string());
                self.mark_dirty();
            }
            // Auch Ctrl+Enter fuehrt aus: die vorgemerkte Mutation persistiert
            // ohnehin erst beim Beenden ueber [`Provenance::commit`].
            Key::Named(NamedKey::Enter) => self.execute_command(),
            Key::Named(NamedKey::Backspace) => {
                self.command_query.pop();
                self.status = Some(self.command_line());
                self.mark_dirty();
            }
            Key::Named(NamedKey::Space) => {
                self.command_query.push(' ');
                self.status = Some(self.command_line());
                self.mark_dirty();
            }
            Key::Character(text) if !ctrl || alt_graph => {
                self.command_query.push_str(text.as_str());
                self.status = Some(self.command_line());
                self.mark_dirty();
            }
            // Strg-Kuerzel und alles andere: in der Command-Zeile ohne Wirkung.
            _ => {}
        }
    }

    /// Fuehrt den eingegebenen Befehl aus und schliesst die Zeile.
    ///
    /// Syntax dieses Slices: `/spawn [rolle] text` und `/help`. Leere,
    /// unbekannte oder fehlerhafte Befehle erzeugen nur einen sichtbaren
    /// Status — keine Mutation, kein Ersatzweg.
    fn execute_command(&mut self) {
        let query = std::mem::take(&mut self.command_query);
        self.command_active = false;
        let query = query.trim();
        let (name, rest) = match query.split_once(char::is_whitespace) {
            Some((name, rest)) => (name, rest.trim_start()),
            None => (query, ""),
        };
        match name.to_ascii_lowercase().as_str() {
            "spawn" => self.command_spawn(rest),
            "find" => self.command_find(rest),
            "jump" => self.command_jump(rest),
            "next" => self.command_next(),
            "role" => self.command_role(rest),
            "predicate" | "pred" => self.command_predicate(rest),
            "workspace" | "ws" => self.command_workspace(rest),
            "move-to" => self.command_move_to(rest),
            "card" | "karte" => self.command_card(rest),
            "link" => self.command_link(rest),
            "newroom" => self.command_new_room(rest),
            "workflow" | "wf" => self.command_workflow(rest),
            "help" => {
                self.status = Some(COMMAND_HELP.to_string());
                self.mark_dirty();
            }
            "" => {
                self.status = Some(format!("Command: leer — {COMMAND_HELP}"));
                self.mark_dirty();
            }
            other => {
                self.status = Some(format!("Command: /{other} unbekannt — {COMMAND_HELP}"));
                self.mark_dirty();
            }
        }
    }

    /// Fuehrt eine Command-Zeile aus, wie es der Enter-Druck tut: Puffer
    /// setzen, Modus schliessen, [`App::execute_command`] rufen. Nur fuer
    /// Tests — im Betrieb fuellt `command_key` den Puffer Zeichen fuer Zeichen.
    #[cfg(test)]
    fn run_command(&mut self, line: &str) {
        self.command_query = line.trim_start_matches('/').to_string();
        self.command_active = true;
        self.execute_command();
    }

    /// Fuehrt die Menue-Befehlszeile aus: derselbe Weg wie `Enter` in der
    /// `/`-Zeile ([`App::execute_command`]), nur kommt der Text aus dem
    /// Menue-Textfeld statt aus [`App::command_key`]. Keine zweite Logik.
    fn execute_menu_command(&mut self, line: &str) {
        self.command_query = line.trim_start_matches('/').to_string();
        self.command_active = true;
        self.execute_command();
    }

    /// `/spawn [rolle] text`: neue Notiz in der Bildmitte.
    ///
    /// Die Rolle ist optional (Default `statement`); ist das erste Wort des
    /// Rests eine der neun bekannten Rollen, gilt es als Rolle und der Rest als
    /// Text. Ohne Text entsteht keine Mutation — der Befehl wird mit dem
    /// Bedienhinweis abgelehnt.
    fn command_spawn(&mut self, rest: &str) {
        if rest.is_empty() {
            self.status = Some(format!("Command: /spawn ohne Text — {COMMAND_HELP}"));
            self.mark_dirty();
            return;
        }
        let (role, text) = match rest.split_once(char::is_whitespace) {
            Some((first, tail)) => {
                let lower = first.to_ascii_lowercase();
                if Role::is_known(&lower) {
                    (Role::from_attr(&lower), tail.trim_start())
                } else {
                    (Role::Statement, rest)
                }
            }
            None => (Role::Statement, rest),
        };
        if text.is_empty() {
            self.status = Some(format!(
                "Command: /spawn {} ohne Text — {COMMAND_HELP}",
                role.as_str()
            ));
            self.mark_dirty();
            return;
        }
        // Ein laufender Zug haengt an der alten Projektion: er endet zuerst wie
        // bei Escape, damit die halb gezogene Verschiebung nicht still
        // verschwindet.
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        // Die Sitzung fuehrt ihre eigene Kamera (vom Pan unabhaengig);
        // `spawn_node_at_view_center` nimmt deren Mitte. Ohne diesen Abgleich
        // landete die neue Notiz bei gepannter Ansicht ausserhalb des Bildes.
        if let (Some(session), Some(scene)) = (self.session.as_mut(), self.scene.as_ref()) {
            session.center_on(scene.camera.center);
        }
        let Some(session) = self.session.as_mut() else {
            self.status = Some(format!(
                "Command: /spawn {} \"{text}\" — keine Store-Sitzung (synthetische Szene), \
                 keine Mutation",
                role.as_str()
            ));
            self.append_status(cancelled);
            self.mark_dirty();
            return;
        };
        let rank = session.spawn_node_at_view_center(text, role);
        // Der Spawn haengt hinten an: die Raenge der bestehenden Nodes bleiben,
        // die neue Node hat den letzten Rang. Die Szene wird als reine
        // Projektion neu gebaut (Auswahl und Editorstand fallen dabei weg).
        self.sync_scene_from_session();
        if let Some(scene) = self.scene.as_mut() {
            // Erfolgreicher Spawn: die neue Node ist ausgewaehlt. `/spawn` ist
            // der freie Weg (wie im Vorbild), der Editor folgt
            // gleich unten — hier wird nur ausgewaehlt.
            scene.select_only(rank);
        }
        let object = self
            .scene
            .as_ref()
            .and_then(|scene| scene.node_id(rank))
            .map(short_id)
            .unwrap_or_default();
        let grown = self.run_workflow_for(rank);
        self.poll_selection_change();
        self.status = Some(format!(
            "Node {object} ({}) angelegt — Mutation::SpawnObject vorgemerkt, \
             Writer schreibt beim Beenden{}",
            role.as_str(),
            if grown > 0 {
                format!(" · Workflow: +{grown} Nodes")
            } else {
                String::new()
            }
        ));
        self.append_status(cancelled);
        // `/spawn` entspricht dem freien Spawn des Vorbilds ("Create an empty
        // note centered in the visible canvas **and edit it**"): der Editor
        // oeffnet direkt, damit der Steno-Schreibfluss ohne zweiten
        // Tastendruck laeuft.
        // Der Text ist schon gesetzt — der Nutzer kann ihn ueberschreiben.
        if rank < self.scene.as_ref().map_or(0, |scene| scene.len()) {
            self.begin_edit(rank);
        }
        self.mark_dirty();
    }

    /// `/link [sys:]praedikat ziel`: Kante von der Quelle zum Ziel.
    ///
    /// Quelle ist die fokussierte Node, sonst — wie im Vorbild — die zuletzt
    /// erzeugte, sonst die juengste im Raum. Ziel wird erst als **ID**, dann
    /// als **exakter Inhalt**, dann als **Teiltreffer** aufgeloest (in
    /// derselben Reihenfolge wie im Vorbild). Ohne eindeutige Quelle
    /// oder Ziel passiert nichts — es wird nichts geraten.
    fn command_link(&mut self, rest: &str) {
        let Some((pred_raw, target_raw)) = rest.split_once(char::is_whitespace) else {
            self.status = Some(format!("Command: /link <praedikat> <ziel> — {COMMAND_HELP}"));
            self.mark_dirty();
            return;
        };
        let target_raw = target_raw.trim();
        if target_raw.is_empty() || pred_raw.trim().is_empty() {
            self.status = Some(format!("Command: /link <praedikat> <ziel> — {COMMAND_HELP}"));
            self.mark_dirty();
            return;
        }
        // Ein fehlendes `sys:` wird praefixt (Praedikate sind systemnamig).
        let predicate = match pred_raw.trim() {
            raw if raw.starts_with("sys:") => raw.to_string(),
            raw => format!("sys:{raw}"),
        };
        // Quelle: fokussierte Node, sonst der letzte Rang (juengster Zettel).
        let source = match (self.focused_rank(), self.scene.as_ref()) {
            (Some(rank), Some(scene)) => scene.node_id(rank).map(str::to_string),
            (None, Some(scene)) => scene
                .len()
                .checked_sub(1)
                .and_then(|rank| scene.node_id(rank).map(str::to_string)),
            _ => None,
        };
        let Some(source) = source else {
            self.status =
                Some("Command: /link — keine Quelle (leerer Raum, nichts ausgewaehlt)".to_string());
            self.mark_dirty();
            return;
        };
        let Some(target) = self.resolve_link_target(target_raw) else {
            self.status = Some(format!(
                "Command: /link {predicate} {target_raw} — Ziel unbekannt (weder ID noch Inhalt)"
            ));
            self.mark_dirty();
            return;
        };
        if source == target {
            self.status = Some("Command: /link — Quelle und Ziel sind dieselbe Node".to_string());
            self.mark_dirty();
            return;
        }
        let outcome = match self.session.as_mut() {
            Some(session) => {
                if session.relation_between(&source, &target).is_some() {
                    Err("Kante existiert bereits — nichts geaendert".to_string())
                } else if session
                    .spawn_relation(&source, &predicate, &target)
                    .is_some()
                {
                    Ok(())
                } else {
                    Err(format!("Kante {predicate} nicht anlegbar — nichts geaendert"))
                }
            }
            None => Err("keine Store-Sitzung (synthetische Szene)".to_string()),
        };
        match outcome {
            Ok(()) => {
                self.sync_scene_from_session();
                self.refresh_all_node_heights();
                self.status = Some(format!(
                    "Kante {predicate}: {} -> {} angelegt",
                    short_id(&source),
                    short_id(&target)
                ));
            }
            Err(err) => self.status = Some(format!("Command: /link — {err}")),
        }
        self.mark_dirty();
    }

    /// Ziel-Aufloesung fuer [`App::command_link`]: ID, exakter Inhalt, dann
    /// Teiltreffer. Reihenfolge und Kleinschreibung des Teilvergleichs folgen
    /// dem Vorbild.
    fn resolve_link_target(&self, needle: &str) -> Option<String> {
        let scene = self.scene.as_ref()?;
        // 1. exakte Objekt-ID.
        if let Some(rank) = scene.rank_of_id(needle) {
            return scene.node_id(rank).map(str::to_string);
        }
        // 2./3. exakter Inhalt, dann Teiltreffer (kleingeschrieben).
        let lower = needle.to_lowercase();
        let mut partial: Option<String> = None;
        for rank in 0..scene.len() {
            let (Some(content), Some(id)) = (scene.node_content(rank), scene.node_id(rank)) else {
                continue;
            };
            if content == needle {
                return Some(id.to_string());
            }
            if partial.is_none() && content.to_lowercase().contains(&lower) {
                partial = Some(id.to_string());
            }
        }
        partial
    }

    /// `/find text`: wie `Ctrl+F`, aber mit der Anfrage aus der Command-Zeile.
    /// Alle Treffer auf dieser View werden markiert
    /// ([`Scene::highlight_search_results`]), der erste fokussiert.
    fn command_find(&mut self, rest: &str) {
        if is_empty_query(rest) {
            self.status = Some(format!("Command: /find ohne Anfrage — {COMMAND_HELP}"));
            self.mark_dirty();
            return;
        }
        self.run_find(rest);
    }

    /// `/jump <term>`: sucht und springt zum ersten Treffer — derselbe Weg wie
    /// `/find`, aber ohne Suchdialog (der Term steht in der Command-Zeile).
    /// Die Trefferliste bleibt stehen, damit `/next` weiterspringt.
    fn command_jump(&mut self, rest: &str) {
        if is_empty_query(rest) {
            self.status = Some(format!("Command: /jump ohne Anfrage — {COMMAND_HELP}"));
            self.mark_dirty();
            return;
        }
        self.run_find(rest);
    }

    /// `/next`: naechster Treffer der letzten Suche (zyklisch, wie `F3`).
    ///
    /// Steht keine Trefferliste mehr (Szenen-Neuaufbau, Workspace-Wechsel),
    /// wiederholt der Befehl die letzte Anfrage ([`App::search_term`]) und
    /// springt auf den ersten Treffer; ohne vorige Suche bleibt es bei einer
    /// sichtbaren Meldung — kein stiller No-op.
    fn command_next(&mut self) {
        if self.search_hits.is_empty() {
            if self.search_term.is_empty() {
                self.status =
                    Some(format!("Command: /next ohne vorige Suche — {COMMAND_HELP}"));
                self.mark_dirty();
                return;
            }
            let term = self.search_term.clone();
            self.run_find(&term);
            return;
        }
        self.search_next();
    }

    /// `/role rolle|all`: Rollenfilter setzen (`all` hebt auf). Nur Nodes mit
    /// der Rolle bleiben sichtbar; die Instanzen bleiben erhalten.
    fn command_role(&mut self, rest: &str) {
        let arg = rest.trim().to_ascii_lowercase();
        let Some(scene) = self.scene.as_mut() else {
            self.status = Some("Command: /role ohne Szene — nichts geaendert".to_string());
            self.mark_dirty();
            return;
        };
        if arg.is_empty() || arg == "all" || arg == "clear" {
            // Nur der Rollenfilter faellt — ein Praedikatfilter bleibt stehen.
            let predicate = scene.predicate_filter();
            scene.set_role_filter(None);
            scene.set_predicate_filter(predicate);
            self.status = Some(format!(
                "Rollenfilter aufgehoben — {} von {} Nodes sichtbar",
                scene.filter_visible_count(),
                scene.len()
            ));
            self.mark_dirty();
            return;
        }
        if !Role::is_known(&arg) {
            self.status = Some(format!(
                "Command: /role {arg} unbekannt (statement, question, axiom, action, \
                 definition, code, beleg, ziel, entscheidung, all) — nichts geaendert"
            ));
            self.mark_dirty();
            return;
        }
        let mut roles = HashSet::new();
        roles.insert(Role::from_attr(&arg));
        // Einen bestehenden Praedikatfilter behalten: beide wirken konjunktiv.
        let predicate = scene.predicate_filter();
        scene.set_role_filter(Some(roles));
        scene.set_predicate_filter(predicate);
        self.status = Some(format!(
            "Rollenfilter: {arg} — {} von {} Nodes sichtbar",
            scene.filter_visible_count(),
            scene.len()
        ));
        self.mark_dirty();
    }

    /// `/predicate praedikat|all`: Praedikatfilter setzen (`all` hebt auf).
    /// Nur Nodes an Kanten mit dem Praedikat bleiben sichtbar; andere Kanten
    /// werden nicht gebaut.
    fn command_predicate(&mut self, rest: &str) {
        let arg = rest.trim();
        let Some(scene) = self.scene.as_mut() else {
            self.status = Some("Command: /predicate ohne Szene — nichts geaendert".to_string());
            self.mark_dirty();
            return;
        };
        if arg.is_empty() || arg.eq_ignore_ascii_case("all") || arg.eq_ignore_ascii_case("clear")
        {
            let role = scene.role_filter();
            scene.set_predicate_filter(None);
            scene.set_role_filter(role);
            self.status = Some(format!(
                "Praedikatfilter aufgehoben — {} von {} Nodes, {} Kanten sichtbar",
                scene.filter_visible_count(),
                scene.len(),
                scene.filtered_edge_count()
            ));
            self.mark_dirty();
            return;
        }
        let mut predicates = HashSet::new();
        predicates.insert(arg.to_string());
        let role = scene.role_filter();
        scene.set_predicate_filter(Some(predicates));
        scene.set_role_filter(role);
        self.status = Some(format!(
            "Praedikatfilter: {arg} — {} von {} Nodes, {} Kanten sichtbar",
            scene.filter_visible_count(),
            scene.len(),
            scene.filtered_edge_count()
        ));
        self.mark_dirty();
    }

    /// `/workspace name`: Raum wechseln. Die aktuelle Kamera wird zuerst per
    /// `StoreWriter::set_view_camera` in die alte View persistiert, dann laedt
    /// `Database::canvas_view` die neue Projektion. Filter bleiben bestehen,
    /// Suchtreffer und Auswahl fallen weg (Raenge sind view-lokal).
    fn command_workspace(&mut self, rest: &str) {
        let name = rest.trim();
        if name.is_empty() {
            let known = self.workspace_options.join(", ");
            self.status = Some(if known.is_empty() {
                format!("Command: /workspace braucht einen Namen — {COMMAND_HELP}")
            } else {
                format!("Command: /workspace braucht einen Namen — bekannt: {known}")
            });
            self.mark_dirty();
            return;
        }
        match self.switch_workspace(name) {
            Ok(()) => {
                self.status = Some(format!(
                    "Raum {name} geladen — Kamera der alten View persistiert"
                ));
                self.mark_dirty();
            }
            Err(err) => {
                self.status = Some(format!("Raumwechsel nach {name} fehlgeschlagen: {err}"));
                self.mark_dirty();
            }
        }
    }

    /// `/newroom [name]`: neuen Raum samt Canvas-View anlegen und direkt
    /// hineinwechseln — das Gegenstueck zum „Neuer Raum"-Button des
    /// Vorbilds (dort immer `"Raum"`).
    ///
    /// Ohne Namen entsteht `Raum N` mit der kleinsten freien Zahl, damit
    /// mehrfaches Anlegen nicht am Eindeutigkeits-Guard scheitert. Ohne
    /// Store-Provenienz (synthetische Szene) passiert nichts.
    fn command_new_room(&mut self, rest: &str) {
        let Some(Provenance::Store { path, .. }) = self.provenance.as_ref() else {
            self.status = Some("Command: /newroom braucht einen Store — nichts angelegt".to_string());
            self.mark_dirty();
            return;
        };
        let path = path.clone();
        let name = rest.trim().to_string();
        // Kamera des alten Raums zuerst persistieren, wie beim Wechsel.
        if let (Some(Provenance::Store { view_id: Some(view_id), .. }), Some(scene)) =
            (self.provenance.as_ref(), self.scene.as_ref())
        {
            let view_id = view_id.clone();
            if let Err(err) =
                StoreWriter::open(&path).and_then(|mut w| w.set_view_camera(&view_id, scene.camera))
            {
                self.status = Some(format!("Command: /newroom — Kamera nicht gesichert: {err}"));
                self.mark_dirty();
                return;
            }
        }
        let db = match Database::open(&path) {
            Ok(db) => db,
            Err(err) => {
                self.status = Some(format!("Command: /newroom — Store nicht lesbar: {err}"));
                self.mark_dirty();
                return;
            }
        };
        // Ohne Namen: kleinste freie Zahl ab 1 ("Raum 1", "Raum 2", ...).
        let name = if name.is_empty() {
            let taken: HashSet<String> = db
                .workspaces()
                .map(|list| list.into_iter().map(|w| w.name).collect())
                .unwrap_or_default();
            let mut n = 1usize;
            loop {
                let candidate = format!("Raum {n}");
                if !taken.contains(&candidate) {
                    break candidate;
                }
                n += 1;
            }
        } else {
            name
        };
        let created = match db.add_workspace(&name) {
            Ok(id) => id,
            Err(err) => {
                self.status = Some(format!("Command: /newroom {name} — {err}"));
                self.mark_dirty();
                return;
            }
        };
        // `add_workspace` schreibt die Canvas-View mit; der Wechsel laedt sie
        // ueber denselben Pfad wie `/workspace`.
        match self.switch_workspace(&created) {
            Ok(()) => {
                self.status = Some(format!("Raum {name} angelegt und geladen"));
            }
            Err(err) => {
                self.status = Some(format!("Raum {name} angelegt, Wechsel scheiterte: {err}"));
            }
        }
        self.mark_dirty();
    }

    /// `/move-to raum`: die **Auswahl** in einen anderen Raum schieben
    /// (wie der Raum-Umzug des Vorbild-Stores).
    ///
    /// Anders als der Einzel-Umzug braucht der Befehl keine genau eine
    /// fokussierte Node: **alle** ausgewaehlten Zettel wandern zusammen, der
    /// Raum kommt aus der Zeile ([`CanvasSession::move_to_workspace`]). Der
    /// Zielraum wird gegen den Store geprueft (unbekannte Namen aendern
    /// nichts); der eigene Raum ist ein Leerlauf. Danach wird die Szene als
    /// reine Projektion neu gebaut (die Raenge verschieben sich).
    ///
    /// Persistiert werden die Mutationen erst beim Beenden wie jede andere
    /// ([`Provenance::commit`]); `Ctrl+Z` nimmt sie einzeln zurueck.
    fn command_move_to(&mut self, rest: &str) {
        let target = rest.trim();
        if target.is_empty() {
            let known = self.workspace_options.join(", ");
            self.status = Some(if known.is_empty() {
                format!("Command: /move-to braucht einen Zielraum — {COMMAND_HELP}")
            } else {
                format!("Command: /move-to braucht einen Zielraum — bekannt: {known}")
            });
            self.mark_dirty();
            return;
        }
        // Die Raenge der Auswahl — Szene und Sitzung teilen sie (beide
        // projizieren dieselbe `CanvasView`), deshalb wandern sie so in die
        // Sitzung; die loest sie vor dem Entfernen zu IDs auf.
        let ranks: Vec<usize> = self.selected_ids().into_iter().map(|(rank, _)| rank).collect();
        if ranks.is_empty() {
            self.status = Some(
                "Command: /move-to braucht eine Auswahl — nichts ausgewaehlt".to_string(),
            );
            self.mark_dirty();
            return;
        }
        // Zielraum gegen den Store pruefen: ein Tippfehler darf keine
        // Mutation erzeugen (der Writer wuerde sie ohnehin zurueckrollen).
        let path = match self.provenance.as_ref() {
            Some(Provenance::Store { path, .. }) => path.clone(),
            _ => {
                self.status = Some(
                    "Command: /move-to ohne Store — kein Raumwechsel moeglich".to_string(),
                );
                self.mark_dirty();
                return;
            }
        };
        let room = match Database::open(&path).and_then(|db| db.workspace(target)) {
            Ok(room) => room,
            Err(err) => {
                let known = self.workspace_options.join(", ");
                self.status = Some(format!(
                    "Command: /move-to {target} fehlgeschlagen: {err} — bekannt: {known}"
                ));
                self.mark_dirty();
                return;
            }
        };
        // Der Quellraum steht nur bis zum Aufruf in der Sitzung; fuer die
        // Meldung wird er vorher festgehalten.
        let from_workspace = self
            .session
            .as_ref()
            .map(|session| session.workspace().to_string())
            .unwrap_or_default();
        let moved = self
            .session
            .as_mut()
            .map(|session| session.move_to_workspace(&ranks, target))
            .unwrap_or(0);
        if moved == 0 {
            self.status = Some(format!(
                "Command: /move-to {target}: kein Zettel der Auswahl liegt in dieser View oder \
                 alle sind schon dort — nichts geaendert"
            ));
            self.mark_dirty();
            return;
        }
        self.sync_scene_from_session();
        self.poll_selection_change();
        // Die Mutationen selbst sind der Beleg; die Meldung nennt beide
        // Raeume, damit ein Leerlauf nicht als Umzug durchgeht.
        self.status = Some(format!(
            "{moved} Node(s) von Raum {} nach {} ({}) geschoben — Mutation::MoveObjectToWorkspace \
             je Zettel vorgemerkt (Ctrl+Z nimmt sie einzeln zurueck), Writer schreibt beim Beenden",
            from_workspace,
            room.name,
            room.id
        ));
        self.mark_dirty();
    }

    /// `/workflow [name|off|list]`: Rhai-Denk-Workflow schalten oder zeigen.
    /// Schreibt den aktiven Namen in den Sidecar (`store.workflows.json`),
    /// die Engine folgt. Ohne Store gibt es keine Workflows.
    fn command_workflow(&mut self, rest: &str) {
        let store_path = match self.provenance.as_ref() {
            Some(Provenance::Store { path, .. }) => path.clone(),
            _ => {
                self.status = Some("Command: /workflow ohne Store — keine Workflows".to_string());
                self.mark_dirty();
                return;
            }
        };
        let arg = rest.trim().to_ascii_lowercase();
        if arg.is_empty() || arg == "list" {
            let names = self.workflows.names().join(", ");
            let active = self.workflows.active_name().unwrap_or("(keiner)");
            self.status = Some(format!("Workflows aktiv: {active} · geladen: {names}"));
            self.mark_dirty();
            return;
        }
        let mut persistence = WorkflowPersistence::load(&store_path);
        if arg == "off" {
            if persistence.set_active(None).is_err() {
                self.status = Some("Command: /workflow off konnte nicht persistiert werden".to_string());
            } else {
                self.workflows.deactivate();
                self.status = Some("Workflow deaktiviert".to_string());
            }
            self.mark_dirty();
            return;
        }
        if !self.workflows.has(&arg) {
            let names = self.workflows.names().join(", ");
            self.status = Some(format!("Command: /workflow {arg} unbekannt — geladen: {names}"));
            self.mark_dirty();
            return;
        }
        match persistence.set_active(Some(&arg)) {
            Ok(()) => match self.workflows.activate(&arg) {
                Ok(()) => {
                    self.status = Some(format!("Workflow {arg} aktiv — feuert bei neuen Nodes"));
                }
                Err(err) => {
                    self.status = Some(format!("Workflow {arg} laedt nicht: {err}"));
                }
            },
            Err(_) => {
                self.status = Some("Command: /workflow konnte nicht persistiert werden".to_string());
            }
        }
        self.mark_dirty();
    }

    fn fit_all(&mut self) {
        let Some(viewport) = self.renderer.as_ref().map(Renderer::viewport) else {
            return;
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.fit(viewport, FIT_MARGIN_PX);
        }
        self.mark_dirty();
    }


    fn reset_camera(&mut self) {
        let Some(home) = self.home_camera else {
            return;
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.camera = home;
        }
        self.mark_dirty();
    }

    /// Fokussierte Note der Acht-Richtungs-Tastatur: genau eine ausgewaehlte
    /// Node. Bei keiner oder mehreren ist nichts fokussiert — Navigation und
    /// Spawn starten dann an der Kameramitte.
    fn focused_rank(&self) -> Option<usize> {
        let scene = self.scene.as_ref()?;
        if scene.selection_count() != 1 {
            return None;
        }
        scene.selection().iter().next().copied()
    }

    /// Mitte der fokussierten Note oder — ohne Fokus — die Kameramitte.
    /// Keine Auswahl startet an der Kameramitte, nie an einem erfundenen Ort.
    fn nav_origin(&self) -> Option<(Point, Option<usize>)> {
        let scene = self.scene.as_ref()?;
        if let Some(rank) = self.focused_rank() {
            Some((self.instance_center(rank)?, Some(rank)))
        } else {
            Some((scene.camera.center, None))
        }
    }

    /// Navigierbare Kandidaten als `(Rang, MitteX, MitteY)`: filter-sichtbar,
    /// nicht karteiverdeckt (`hidden_mode <= 0.5`), ohne den Ausgangsrang.
    /// Versteckte Nodes sind nie erreichbar.
    fn navigable_candidates(&self, exclude: Option<usize>) -> Vec<(usize, f64, f64)> {
        let Some(scene) = self.scene.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for rank in 0..scene.len() {
            if Some(rank) == exclude {
                continue;
            }
            if !scene.is_filter_visible(rank) {
                continue;
            }
            if scene.hidden_mode(rank) > 0.5 {
                continue;
            }
            let Some(instance) = scene.instances.get(rank) else {
                continue;
            };
            out.push((
                rank,
                instance.min[0] as f64 + instance.size[0] as f64 * 0.5,
                instance.min[1] as f64 + instance.size[1] as f64 * 0.5,
            ));
        }
        out
    }

    /// Kamera auf die Mitte einer Note holen (Szene plus Sitzung, damit der
    /// naechste Mitte-Spawn denselben Ort nimmt).
    fn follow_rank(&mut self, rank: usize) {
        let Some(center) = self.instance_center(rank) else {
            return;
        };
        self.set_camera_center(center);
    }

    /// Mitte der Note mit Rang `rank` (Weltkoordinaten). `None`, wenn es den
    /// Rang in der Szene nicht gibt.
    fn instance_center(&self, rank: usize) -> Option<Point> {
        let scene = self.scene.as_ref()?;
        let instance = scene.instances.get(rank)?;
        Some(Point::new(
            instance.min[0] as f64 + instance.size[0] as f64 * 0.5,
            instance.min[1] as f64 + instance.size[1] as f64 * 0.5,
        ))
    }

    /// Kamera (Szene und Sitzung) auf `center` setzen — derselbe Griff wie
    /// [`App::follow_rank`], damit der naechste Mitte-Spawn denselben Ort
    /// nimmt.
    fn set_camera_center(&mut self, center: Point) {
        if let Some(scene) = self.scene.as_mut() {
            scene.camera.center = center;
        }
        if let Some(session) = self.session.as_mut() {
            session.center_on(center);
        }
    }

    /// Zielpunkt der Kamera-Bewegung in `dir`: Mitte der naechsten Note im
    /// 60°-Sektor um den Fokus (ohne Fokus um die Kameramitte) — dieselbe
    /// Zielwahl wie [`App::navigate_in_direction`], nur ohne Fokuswechsel.
    /// `None`, wenn dort keine sichtbare Note liegt: es wird keine Position
    /// erfunden.
    fn camera_target_in_direction(&self, dir: (i32, i32)) -> Option<Point> {
        let (origin, exclude) = self.nav_origin()?;
        let candidates = self.navigable_candidates(exclude);
        let target = nearest_in_direction((origin.x, origin.y), dir, &candidates)?;
        self.instance_center(target)
    }

    /// Fly (Steno `-F` + Richtungstaste, `canvas.fly_*`): die Kamera gleitet
    /// sanft zur naechsten Note in `dir`. Ohne Note in der Richtung bleibt es
    /// bei einem sichtbaren No-op. Die Bewegung selbst rechnet
    /// [`App::advance_fly`] pro Frame; die Auswahl bleibt unberuehrt (das
    /// Fokussieren ist [`App::navigate_in_direction`]).
    fn fly_in_direction(&mut self, dir: (i32, i32)) {
        let Some(to) = self.camera_target_in_direction(dir) else {
            self.status = Some(format!(
                "Fly Richtung {},{}: keine Note in dieser Richtung",
                dir.0, dir.1
            ));
            self.mark_dirty();
            return;
        };
        let from = self
            .scene
            .as_ref()
            .map_or(to, |scene| scene.camera.center);
        self.fly = Some(FlyAnim {
            from,
            to,
            started: Instant::now(),
            last: from,
        });
        self.status = Some(format!(
            "Fly Richtung {},{} — Kamera gleitet zur Note",
            dir.0, dir.1
        ));
        self.mark_dirty();
    }

    /// Hop (Steno `#` + Richtungstaste, `canvas.hop_*`): die Kamera springt
    /// sofort auf die naechste Note in `dir` — derselbe Zielpunkt wie
    /// [`App::fly_in_direction`], nur ohne Gleiten. Ein laufendes Gleiten
    /// endet damit, sonst zoege es die Kamera gleich wieder weg.
    fn hop_in_direction(&mut self, dir: (i32, i32)) {
        let Some(target) = self.camera_target_in_direction(dir) else {
            self.status = Some(format!(
                "Hop Richtung {},{}: keine Note in dieser Richtung",
                dir.0, dir.1
            ));
            self.mark_dirty();
            return;
        };
        self.fly = None;
        self.set_camera_center(target);
        self.status = Some(format!(
            "Hop Richtung {},{} — Kamera auf der Note",
            dir.0, dir.1
        ));
        self.mark_dirty();
    }

    /// Einen Frame des laufenden Fly-Gleits rechnen: Position aus der
    /// verstrichenen Zeit (OutCubic), am Ziel genau aufsetzen und die
    /// Bewegung beenden. Solange sie laeuft, wird der naechste Frame
    /// angefordert — sonst stuende die Kamera zwischen zwei Eingaben still.
    ///
    /// Steht die Kamera nicht mehr dort, wo dieses Gleiten sie zuletzt
    /// abgelegt hat, hat ein anderer Weg sie uebernommen (Pan, Zoom, Sprung,
    /// Fit): dann endet das Gleiten, statt sie zurueckzuziehen.
    fn advance_fly(&mut self) {
        let Some(anim) = self.fly else {
            return;
        };
        if self.scene.as_ref().map(|scene| scene.camera.center) != Some(anim.last) {
            self.fly = None;
            return;
        }
        let t = anim.started.elapsed().as_secs_f64() / FLY_DURATION_S;
        let eased = out_cubic(t);
        let center = Point::new(
            anim.from.x + (anim.to.x - anim.from.x) * eased,
            anim.from.y + (anim.to.y - anim.from.y) * eased,
        );
        let done = t >= 1.0;
        let center = if done { anim.to } else { center };
        self.set_camera_center(center);
        self.fly = if done {
            None
        } else {
            Some(FlyAnim {
                last: center,
                ..anim
            })
        };
        self.mark_dirty();
    }

    /// Richtung ohne Modifier: naechste Note im 45°-Sektor fokussieren
    /// (Auswahl ersetzen) und Kamera folgen lassen.
    fn navigate_in_direction(&mut self, dir: (i32, i32)) {
        let Some((origin, exclude)) = self.nav_origin() else {
            return;
        };
        let candidates = self.navigable_candidates(exclude);
        let origin_tuple = (origin.x, origin.y);
        let Some(target) = nearest_in_direction(origin_tuple, dir, &candidates) else {
            self.status = Some("Navigation: keine Note in dieser Richtung".to_string());
            self.mark_dirty();
            return;
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.select_only(target);
        }
        self.follow_rank(target);
        self.status = Some(format!(
            "Navigation Richtung {},{} — Note fokussiert, Kamera folgt",
            dir.0, dir.1
        ));
        self.mark_dirty();
    }

    /// Drag&Drop: die abgelegte Datei als `kind=image`-Objekt importieren.
    ///
    /// Der Drop landet direkt hier — `DroppedFile` steht nicht in `is_input`,
    /// der egui-Guard in [`App::window_event`] greift also nicht, und
    /// `egui-winit` legt den Drop nur in sein Roh-Input (`consumed` bleibt
    /// aus). Die Datei geht ueber [`crate::media::import_image`] in den Store
    /// (Kopie unter `media/<sha256>.<ext>`, Referenz in `media`/`media_path`)
    /// und ist damit sofort persistiert — kein Sitzungspuffer. Danach zieht
    /// die Sitzung den Store nach ([`CanvasSession::reload`]) und die Szene
    /// wird wie nach jedem Spawn neu projiziert. Ohne Store-Herkunft
    /// (synthetische Szene) gibt es keine Mutation, nur eine Statusmeldung.
    fn import_dropped_file(&mut self, path: PathBuf) {
        let Some(Provenance::Store {
            path: store,
            workspace,
            ..
        }) = self.provenance.as_ref()
        else {
            self.status = Some(format!(
                "Import {}: keine Store-Sitzung (synthetische Szene), keine Mutation",
                path.display()
            ));
            self.mark_dirty();
            return;
        };
        let (store, workspace) = (store.clone(), workspace.clone());
        if !crate::media::is_image_file(&path) {
            self.status = Some(format!(
                "Import fehlgeschlagen: {} ist kein Bildformat",
                path.display()
            ));
            self.mark_dirty();
            return;
        }
        // Position wie `CanvasSession::spawn_node_at_view_center`: die
        // Kameramitte ist das Zentrum des neuen Objekts, die obere linke Ecke
        // liegt eine halbe Standardbox davor (`w`/`h` sind beim Import noch 0,
        // die Projektion leitet daraus dieselbe Box ab).
        let center = self
            .scene
            .as_ref()
            .map(|scene| scene.camera.center)
            .or_else(|| self.session.as_ref().map(|session| session.camera().center))
            .unwrap_or_else(|| Point::new(0.0, 0.0));
        let (x, y) = (
            center.x - NOTE_W_DEFAULT * 0.5,
            center.y - NOTE_H_DEFAULT * 0.5,
        );
        let outcome = StoreWriter::open(&store).and_then(|mut writer| {
            crate::media::import_image(&path, &mut writer, &workspace, x, y)
        });
        match outcome {
            Ok(_) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                self.status = Some(format!("importiert: {name}"));
                // Die Mutation liegt direkt im Store; die Sitzung kennt sie
                // erst nach einem Nachladen. `reload` ersetzt Nodes/Kanten aus
                // dem Store — mit offenen lokalen Aenderungen wuerden
                // ungespeicherte Spawns aus der Sicht fallen, deshalb nur bei
                // leerem Puffer.
                let no_pending = self
                    .session
                    .as_ref()
                    .map_or(true, |session| !session.is_dirty());
                if no_pending {
                    if let (Some(session), Ok(db)) =
                        (self.session.as_mut(), Database::open(&store))
                    {
                        let _ = session.reload(&db);
                    }
                }
                self.sync_scene_from_session();
                self.refresh_all_node_heights();
            }
            Err(err) => {
                self.status = Some(format!("Import fehlgeschlagen: {err}"));
            }
        }
        self.mark_dirty();
    }

    /// Tastatur/Steno-Spawn: neue Notiz in `dir` ab der fokussierten Note
    /// anlegen und fokussieren (Kamera folgt). Der Platz snappt aufs
    /// Hex-Gitter (adaptiv aus der Fokus-Box, naechste freie Zelle) — kein
    /// manuelles Aufraeumen. Ohne Fokus startet der Spawn exakt an der
    /// Kameramitte. Laeuft ueber `CanvasSession::spawn_node_at` bzw.
    /// `spawn_node_at_view_center`, also dieselben typisierten Mutationen mit
    /// Undo und Writer-Persistenz wie jeder andere Spawn.
    fn spawn_in_direction(&mut self, dir: (i32, i32)) {
        let was_dragging = self.drag.is_some();
        self.cancel_drag();
        let cancelled = if was_dragging { self.status.take() } else { None };
        let focus = self.focused_rank();
        // Sitzung an die sichtbare Kamera angleichen, damit ein Mitte-Spawn
        // wirklich in der Bildmitte landet.
        if let (Some(session), Some(scene)) = (self.session.as_mut(), self.scene.as_ref()) {
            session.center_on(scene.camera.center);
        }
        let origin_rect: Option<Rect> = match (focus, self.scene.as_ref()) {
            (Some(rank), Some(scene)) => scene.instances.get(rank).map(|instance| {
                Rect::new(
                    instance.min[0] as f64,
                    instance.min[1] as f64,
                    instance.size[0] as f64,
                    instance.size[1] as f64,
                )
            }),
            _ => None,
        };
        let Some(session) = self.session.as_mut() else {
            self.status = Some(
                "Spawn: keine Store-Sitzung (synthetische Szene), keine Mutation".to_string(),
            );
            self.append_status(cancelled);
            self.mark_dirty();
            return;
        };
        // `auto_edit` ist nur beim freien Spawn gesetzt: das Vorbild oeffnet
        // den Editor genau dort, der Richtungs- und der Pipeline-Spawn
        // waehlen dagegen nur aus.
        let (rank, auto_edit) = match origin_rect {
            Some(rect) => {
                let ideal = step_top_left(rect, dir);
                let pitch = hex_pitch(rect);
                let occupied: Vec<(f64, f64)> = self
                    .scene
                    .as_ref()
                    .map(|scene| {
                        scene
                            .instances
                            .iter()
                            .map(|instance| {
                                (
                                    instance.min[0] as f64 + instance.size[0] as f64 * 0.5,
                                    instance.min[1] as f64 + instance.size[1] as f64 * 0.5,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let top_left = free_hex_cell(ideal, dir, pitch, &occupied);
                (
                    session.spawn_node_at(top_left, String::new(), Role::Statement),
                    false,
                )
            }
            None => (
                session.spawn_node_at_view_center(String::new(), Role::Statement),
                true,
            ),
        };
        self.sync_scene_from_session();
        self.refresh_all_node_heights();
        if let Some(scene) = self.scene.as_mut() {
            if rank < scene.len() {
                scene.select_only(rank);
            }
        }
        self.follow_rank(rank);
        let grown = self.run_workflow_for(rank);
        self.poll_selection_change();
        self.status = Some(format!(
            "Node angelegt Richtung {},{} — Mutation::SpawnObject vorgemerkt, Writer schreibt beim Beenden{}",
            dir.0, dir.1,
            if grown > 0 {
                format!(" · Workflow: +{grown} Nodes")
            } else {
                String::new()
            }
        ));
        self.append_status(cancelled);
        // Erst nach dem Workflow oeffnen: legt der Workflow Nodes an, wird die
        // Szene neu projiziert und der Editor-Rang bliebe sonst auf einer
        // anderen Note stehen. Der freie Spawn fuehrt direkt ins Tippen
        // (wie im Vorbild), der Richtungs-Spawn waehlt nur aus.
        if auto_edit && rank < self.scene.as_ref().map_or(0, |scene| scene.len()) {
            self.begin_edit(rank);
        }
        self.mark_dirty();
    }

    /// Richtungs-Move: fokussierte Note um einen Zettelschritt in `dir` bewegen.
    /// Ohne Fokus kein Ziel — es wird nichts erfunden und nichts bewegt.
    /// Laeuft ueber `CanvasSession::move_node` (Mutation + Undo) plus
    /// `Scene::set_node_pos`; die Kamera folgt.
    fn move_focused_in_direction(&mut self, dir: (i32, i32)) {
        let Some(rank) = self.focused_rank() else {
            self.status = Some("Bewegen: keine fokussierte Note (genau eine auswaehlen)".to_string());
            self.mark_dirty();
            return;
        };
        let rect = self.scene.as_ref().and_then(|scene| {
            scene.instances.get(rank).map(|instance| {
                Rect::new(
                    instance.min[0] as f64,
                    instance.min[1] as f64,
                    instance.size[0] as f64,
                    instance.size[1] as f64,
                )
            })
        });
        let Some(rect) = rect else {
            return;
        };
        let target = step_top_left(rect, dir);
        if let Some(scene) = self.scene.as_mut() {
            scene.set_node_pos(rank, target);
        }
        let moved = self
            .session
            .as_mut()
            .map_or(false, |session| session.move_node(rank, target));
        self.follow_rank(rank);
        self.status = Some(if self.session.is_some() {
            if moved {
                format!(
                    "Note bewegt Richtung {},{} — Mutation::MoveObject vorgemerkt, Kamera folgt",
                    dir.0, dir.1
                )
            } else {
                format!(
                    "Note bewegt Richtung {},{} — lokal, Rang ohne Store-Objekt",
                    dir.0, dir.1
                )
            }
        } else {
            format!(
                "Note bewegt Richtung {},{} — lokal (synthetische Szene)",
                dir.0, dir.1
            )
        });
        self.mark_dirty();
    }

    /// Shift+Left/Right: fokussierte Notiz schmaler/breiter (`step` in
    /// Weltkoordinaten, negativ = schmaler). Laeuft ueber
    /// `CanvasSession::resize_node` (`Mutation::ResizeObject`, Undo,
    /// persistentes `placements.w`) plus `Scene::set_node_width`; die
    /// Zettelhoehe folgt dem Umbruch neu. Ohne Fokus kein Ziel.
    fn resize_focused_width(&mut self, step: f64) {
        let Some(rank) = self.focused_rank() else {
            self.status = Some("Breite: keine fokussierte Note (genau eine auswaehlen)".to_string());
            self.mark_dirty();
            return;
        };
        let current = self.scene.as_ref().and_then(|scene| {
            scene.instances.get(rank).map(|instance| instance.size[0] as f64)
        });
        let Some(current) = current else {
            return;
        };
        // Sitzung klemmt auf NOTE_W_MIN..MAX und meldet die Breite zurueck;
        // ohne Sitzung (synthetisch) klemmt der Renderer selbst.
        let width = match self.session.as_mut() {
            Some(session) => {
                session.resize_node(rank, current + step);
                session
                    .node_rect(rank)
                    .map(|rect| rect.w as f32)
                    .unwrap_or(current as f32)
            }
            None => (current + step).clamp(NOTE_W_MIN, NOTE_W_MAX) as f32,
        };
        if let Some(scene) = self.scene.as_mut() {
            scene.set_node_width(rank, width);
        }
        // Schmaler/breiter bricht den Text neu um — die Hoehe folgt.
        self.refresh_node_height(rank);
        let changed = (width - current as f32).abs() > f32::EPSILON;
        self.status = Some(if changed {
            if self.session.is_some() {
                format!(
                    "Notizbreite {width:.0} — Mutation::ResizeObject vorgemerkt, Writer schreibt beim Beenden"
                )
            } else {
                format!("Notizbreite {width:.0} — lokal (synthetische Szene)")
            }
        } else {
            "Notizbreite unveraendert (Minimum/Maximum erreicht)".to_string()
        });
        self.mark_dirty();
    }

    /// Beim Beenden: Kamerapose und alle vorgemerkten Mutationen
    /// (Verschiebungen, Text, Verwerfen/Unplace, Relationen, Undo) in einer
    /// Transaktion in den echten Store schreiben.
    ///
    /// Zuerst werden Editor und Zug abgeschlossen (beide fuellen den
    /// Mutationspuffer), danach geht Kamera plus Puffer als **ein** Batch an
    /// [`Provenance::commit`] — eine Transaktion ueber den
    /// `thoughtloom_core::StoreWriter`. Synthetische Szenen haben keinen Store;
    /// dort wird kein Writer geoeffnet. Ein Writer-Fehler wird als
    /// stderr-Fehler gemeldet (kein Panic, keine Erfolgsmeldung), und der
    /// Puffer gilt erst nach erfolgreichem Apply als verbraucht.
    fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;

        // Laufende Textbearbeitung abschliessen (Commit, kein Verwerfen) —
        // der Entwurf soll nicht verloren gehen.
        self.edit_commit();

        // Laufenden Zug noch abschliessen, damit die Verschiebung nicht
        // verloren geht.
        self.finish_drag();

        if self.frames > 0 {
            eprintln!(
                "thoughtloom-render: {} Frames gezeichnet, CPU-Zeit zuletzt {:.2} ms",
                self.frames, self.cpu_ms_ema
            );
        }

        // Kamera zuerst, dann alle Mutationen der Sitzung in Reihenfolge ihrer
        // Entstehung (Move/Text/Spawn, Tombstone+Unplace, Relation, Undo) —
        // ein Batch, eine Transaktion.
        let camera = match (self.scene.as_ref(), self.provenance.as_ref()) {
            (Some(scene), Some(provenance)) => provenance.camera_mutation(scene.camera),
            _ => None,
        };
        let pending: Vec<Mutation> = self
            .session
            .as_ref()
            .map(|session| session.pending().to_vec())
            .unwrap_or_default();
        let mut batch: Vec<Mutation> = Vec::with_capacity(pending.len() + 1);
        batch.extend(camera);
        batch.extend_from_slice(&pending);

        let Some(provenance) = self.provenance.as_ref() else {
            if !batch.is_empty() {
                eprintln!(
                    "thoughtloom-render: keine Store-Quelle — {} Mutation(en) bleiben lokal: {batch:?}",
                    batch.len()
                );
            }
            return;
        };
        let path = provenance
            .store_path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "ohne Store".to_string());

        match provenance.commit(&batch) {
            // Synthetische Szene: kein Store, kein Writer, rein lokal.
            None => {
                if !batch.is_empty() {
                    eprintln!(
                        "thoughtloom-render: synthetische Szene — {} Mutation(en) bleiben lokal",
                        batch.len()
                    );
                }
            }
            Some(Ok(_)) if batch.is_empty() => {
                eprintln!("thoughtloom-render: {path}: keine Aenderungen zu schreiben");
            }
            Some(Ok(report)) => {
                // Erst jetzt gilt der Puffer als verbraucht.
                if let Some(session) = self.session.as_mut() {
                    session.take_pending();
                }
                eprintln!(
                    "thoughtloom-render: {path}: {} Mutation(en) geschrieben, {} Event(s)",
                    report.applied,
                    report.event_ids.len()
                );
            }
            Some(Err(err)) => {
                eprintln!(
                    "thoughtloom-render: Schreiben fehlgeschlagen ({path}): {err} — \
                     {} Mutation(en) NICHT persistiert: {batch:?}",
                    batch.len()
                );
            }
        }
    }

    /// Alle anliegenden Nachrichten des inputd-Links abarbeiten.
    ///
    /// Gerufen aus [`ApplicationHandler::user_event`], nachdem der
    /// Leserthread den Loop geweckt hat. Es wird nie gepollt: nur wenn der
    /// Kanal wirklich etwas hat (oder der Leser geendet hat), aendert sich der
    /// sichtbare Status.
    fn handle_input_event(&mut self) {
        let messages: Vec<InputMessage> = match self.input.as_mut() {
            Some(session) => std::iter::from_fn(|| session.next_message()).collect(),
            None => return,
        };
        for message in messages {
            self.handle_input_message(message);
        }

        // Zustandswechsel des Links (wartet/verbunden/getrennt): der Titel
        // traegt `status_line` ohnehin, es genuegt also ein Repaint. Nur ein
        // echter Wechsel ist einer — im Leerlauf weckt nichts.
        let changed = self
            .input
            .as_mut()
            .map(InputSession::take_state_change)
            .unwrap_or(false);
        if changed {
            self.mark_dirty();
        }

        let ended = self
            .input
            .as_mut()
            .map(InputSession::take_end)
            .unwrap_or(false);
        if ended {
            // Der Titel traegt `status_line` mit dem Grund schon; hier steht
            // nur, was das fuer die Bedienung heisst.
            self.status = Some("Eingabe bleibt ohne Daemon nutzbar".to_string());
            self.mark_dirty();
        }
    }

    /// Eine inputd-Nachricht in sichtbaren Zustand uebersetzen.
    ///
    /// Steno-Chords gehen durch den Chord-Dispatcher ([`crate::chord_dispatcher`]):
    /// belegte Chords fuehren echte App-Kommandos aus (Spawn/Rolle/Kante/Kartei
    /// ueber die bestehenden Methoden), unbelegte oder fehlgebildete bleiben als
    /// Status sichtbar.
    fn handle_input_message(&mut self, message: InputMessage) {
        match message {
            InputMessage::Stroke(stroke) => {
                match chord_dispatcher::dispatch_stroke(&stroke.keys) {
                    Ok(command) => {
                        let chord = chord_dispatcher::normalize_chord(&stroke.keys);
                        self.apply_chord_command(command, &chord);
                    }
                    Err(error) => {
                        let shown = if stroke.keys.is_empty() {
                            "(leer)".to_string()
                        } else {
                            stroke.keys.join(" ")
                        };
                        self.status = Some(format!("Steno-Chord {shown} — {error}"));
                        self.mark_dirty();
                    }
                }
            }
            InputMessage::Unknown(message) => {
                self.status = Some(format!(
                    "inputd: unbekannter Nachrichtentyp '{}' — ignoriert",
                    message.kind
                ));
                self.mark_dirty();
            }
            other => {
                // `InputMessage` ist nicht-erschoepfend: eine neuere
                // Daemon-Version darf den Renderer nicht abschiessen.
                self.status = Some(format!(
                    "inputd: Nachrichtentyp '{}' nicht unterstuetzt",
                    other.kind()
                ));
                self.mark_dirty();
            }
        }
    }


    /// Chord-Kommando ausfuehren (Dispatcher-Pfad aus `user_event`).
    ///
    /// Spawn laeuft ueber die bestehende Command-Zeilen-Methode
    /// ([`App::command_spawn`]), die Kartei ueber die bestehenden
    /// Kartei-Methoden; Rolle und Kante nutzen direkt die aktuellen
    /// Sitzungsmethoden (`set_role`, `spawn_relation`) plus Neuaufbau. Es
    /// entsteht kein zweiter Eingabepfad: der Leserthread und der
    /// `user_event`-Weckruf bleiben wie sie sind. Die Meldung der Methode
    /// bleibt stehen, der Chord steht davor.
    fn apply_chord_command(&mut self, command: Command, chord: &str) {
        // Modale zuerst: Editor, Suche und Command-Zeile gehoeren allein dem
        // getippten Text (Steno tippt via uinput direkt ins Widget). Der
        // Karten-Dialog ist ebenso modal — auch Kartei-Chords (Reveal,
        // Grades) wuerden in seine Textfelder tippen bzw. die laufende
        // Bearbeitung uebertoelpen; er blockiert deshalb **alles**.
        if self.card_dialog.is_some() {
            self.status = Some(format!("Chord {chord} — Karten-Dialog aktiv, ignoriert"));
            self.mark_dirty();
            return;
        }
        if self.editor.is_some() || self.search_active || self.command_active {
            if !matches!(command, Command::Kartei(_)) {
                self.status = Some(format!("Chord {chord} — Modal aktiv, ignoriert"));
                self.mark_dirty();
                return;
            }
        }
        match command {
            Command::Spawn { role, content } => {
                self.command_spawn(&format!("{role} {content}"));
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::SetRole { role } => self.chord_set_role(&role, chord),
            Command::Connect { predicate } => self.chord_connect(&predicate, chord),
            Command::Navigate { dx, dy } => {
                self.navigate_in_direction((dx, dy));
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::SpawnDir { dx, dy } => {
                self.spawn_in_direction((dx, dy));
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::MoveDir { dx, dy, big } => {
                let steps = if big { 3 } else { 1 };
                for _ in 0..steps {
                    if self.focused_rank().is_none() {
                        break;
                    }
                    self.move_focused_in_direction((dx, dy));
                }
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Fly { dx, dy } => {
                self.fly_in_direction((dx, dy));
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Hop { dx, dy } => {
                self.hop_in_direction((dx, dy));
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Edit => {
                match self.focused_rank() {
                    Some(rank) => self.begin_edit(rank),
                    None => {
                        self.status = Some("Edit: keine fokussierte Note".to_string());
                        self.mark_dirty();
                    }
                }
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Wider => {
                self.resize_focused_width(NAV_WIDTH_STEP);
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Narrower => {
                self.resize_focused_width(-NAV_WIDTH_STEP);
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Undo => {
                self.undo_last();
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Redo => {
                self.redo_last();
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Fit => {
                self.fit_all();
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Kartei(action) => {
                match action {
                    KarteiAction::Toggle => self.toggle_kartei(),
                    KarteiAction::Reveal => self.kartei_reveal(),
                    KarteiAction::RevealAll => self.kartei_reveal_all(),
                    KarteiAction::Loesung => self.kartei_toggle_loesung(),
                    KarteiAction::Review { grade } => self.kartei_review(grade),
                    KarteiAction::Skip => self.kartei_skip(),
                }
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::MoveWorkspace => {
                // Der Chord traegt kein Argument: er oeffnet nur die
                // Command-Zeile vorbelegt mit `/move-to ` — den Zielraum
                // tippt der Nutzer (Dialog-Semantik des Vorbilds).
                self.begin_command_prefilled("move-to ");
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::Link => {
                // Wie der Umzug-Chord: kein Argument im Chord, nur die
                // vorbelegte Zeile — Praedikat und Ziel tippt der Nutzer.
                self.begin_command_prefilled("link ");
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::NewRoom => {
                self.command_new_room("");
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::SaveBookmark(slot) => {
                self.save_bookmark(slot);
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::RestoreBookmark(slot) => {
                self.restore_bookmark(slot);
                self.prefix_status(&format!("Chord {chord}"));
            }
            Command::PointerMode => {
                self.cycle_pointer_mode();
                self.prefix_status(&format!("Chord {chord}"));
            }
        }
    }

    /// Stellt `prefix` vor den aktuellen Status (`Chord ...: ...`).
    fn prefix_status(&mut self, prefix: &str) {
        let base = self.status.take().unwrap_or_default();
        self.status = Some(if base.is_empty() {
            prefix.to_string()
        } else {
            format!("{prefix}: {base}")
        });
        self.mark_dirty();
    }

    /// Chord-Rolle auf die Auswahl anwenden.
    ///
    /// Je ausgewaehlter Node laeuft [`CanvasSession::set_role`]; danach wird
    /// die Szene als Projektion neu gebaut (Rollenfarben kommen aus der
    /// Rolle) und die Auswahl wiederhergestellt — derselbe Griff wie nach
    /// Kantenloeschung. Ohne Auswahl oder ohne Sitzung bleibt es bei einem
    /// sichtbaren No-op.
    fn chord_set_role(&mut self, role: &str, chord: &str) {
        let selected = self.selected_ids();
        if selected.is_empty() {
            self.status = Some(format!(
                "Chord {chord}: keine Auswahl — Rolle {role} nicht gesetzt"
            ));
            self.mark_dirty();
            return;
        }
        let role_value = Role::from_attr(role);
        // Alte Rollen vor der Mutation festhalten: der Hook braucht old/new,
        // nach `set_role` ist der alte Wert weg.
        let old_roles: Vec<(String, String)> = self
            .scene
            .as_ref()
            .map(|scene| {
                selected
                    .iter()
                    .filter_map(|(rank, id)| {
                        scene
                            .node_id(*rank)
                            .map(|_| (id.clone(), scene.node_role(*rank).as_str().to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let applied = match self.session.as_mut() {
            Some(session) => {
                let mut applied = 0usize;
                for (_, id) in &selected {
                    if session.set_role(id, role_value).is_some() {
                        applied += 1;
                    }
                }
                applied
            }
            None => {
                self.status = Some(format!(
                    "Chord {chord}: Rolle {role} — keine Store-Sitzung \
                     (synthetische Szene), keine Mutation"
                ));
                self.mark_dirty();
                return;
            }
        };
        if applied == 0 {
            self.status = Some(format!(
                "Chord {chord}: Rolle {role} steht bereits — keine Mutation"
            ));
            self.mark_dirty();
            return;
        }
        let ranks: Vec<usize> = selected.iter().map(|(rank, _)| *rank).collect();
        self.sync_scene_from_session();
        if let Some(scene) = self.scene.as_mut() {
            for rank in &ranks {
                scene.add_selected(*rank);
            }
        }
        self.poll_selection_change();
        // Workflow-Hook `on_role_changed` je geaenderter Node (old != new;
        // `applied` zaehlt nur echte Aenderungen, die Liste deckt alle).
        for (oid, old) in old_roles {
            if old != role_value.as_str() {
                self.fire_workflow(WorkflowEvent::RoleChanged {
                    oid,
                    old,
                    new: role_value.as_str().to_string(),
                });
            }
        }
        self.status = Some(format!(
            "Chord {chord}: Rolle {role} bei {applied} Node(s) gesetzt (SetRole) — \
             Writer schreibt beim Beenden"
        ));
        self.mark_dirty();
    }

    /// Chord-Kante zwischen genau zwei Ausgewaehlten anlegen.
    ///
    /// Die Endpunkte liefert die Auswahl, das Praedikat der Chord. Wie bei
    /// Ctrl+D braucht es genau zwei Store-Objekte ohne lebende Kante;
    /// angelegt wird [`Mutation::SpawnRelation`] in der Sitzung, danach wird
    /// die Szene neu aufgebaut und die Auswahl wiederhergestellt.
    fn chord_connect(&mut self, predicate: &str, chord: &str) {
        let selected = self.selected_ids();
        if selected.len() != 2 {
            self.status = Some(format!(
                "Chord {chord}: genau zwei Nodes auswaehlen (aktuell {}) — nichts geaendert",
                selected.len()
            ));
            self.mark_dirty();
            return;
        }
        let (rank_a, id_a) = selected[0].clone();
        let (rank_b, id_b) = selected[1].clone();
        let outcome = match self.session.as_mut() {
            Some(session) => {
                if session.relation_between(&id_a, &id_b).is_some() {
                    Err(format!(
                        "Chord {chord}: Kante zwischen {} und {} existiert bereits — \
                         nichts geaendert",
                        short_id(&id_a),
                        short_id(&id_b)
                    ))
                } else if session
                    .spawn_relation(&id_a, predicate, &id_b)
                    .is_some()
                {
                    Ok(())
                } else {
                    Err(format!(
                        "Chord {chord}: Kante {predicate} nicht anlegbar — nichts geaendert"
                    ))
                }
            }
            None => Err(format!(
                "Chord {chord}: Kante {predicate} — keine Store-Sitzung \
                 (synthetische Szene), keine Mutation"
            )),
        };
        if let Err(line) = outcome {
            self.status = Some(line);
            self.mark_dirty();
            return;
        }
        self.sync_scene_from_session();
        if let Some(scene) = self.scene.as_mut() {
            scene.select_only(rank_a);
            scene.add_selected(rank_b);
        }
        // Die neue Kante ist der Trigger des Workflows (edge_create); die
        // Auswahl ist dieselbe wie vorher, der Poll feuert hier nicht.
        self.fire_workflow(WorkflowEvent::EdgeCreated {
            from: id_a.clone(),
            to: id_b.clone(),
            role: predicate.to_string(),
        });
        self.poll_selection_change();
        self.status = Some(format!(
            "Chord {chord}: Kante {predicate} zwischen {} und {} angelegt \
             (SpawnRelation) — Writer schreibt beim Beenden",
            short_id(&id_a),
            short_id(&id_b)
        ));
        self.mark_dirty();
    }
    /// Fensterereignis an egui geben. `true`, wenn egui es beansprucht —
    /// dann geht es nicht mehr an den Canvas.
    fn route_to_egui(&mut self, event: &WindowEvent) -> bool {
        // Ohne egui-Widget (Editor, Kartei-Leiste, Workspace-Leiste,
        // Zeigermodus-Leiste) bleibt jede Eingabe dem Canvas.
        if !self.egui_has_widgets() {
            return false;
        }
        let Some(window) = self.window.clone() else {
            return false;
        };
        let Some(state) = self.egui_state.as_mut() else {
            return false;
        };
        state.on_window_event(&window, event).consumed
    }
    /// `true`, wenn eine Taste trotz egui-Verbrauch den Canvas-Pfad erreichen
    /// muss: der Karten-Dialog haelt seine Tasten in [`App::card_dialog_key`]
    /// (Modal wie Editor/Suche/Command), bekommt beim Oeffnen aber den
    /// egui-Fokus des Aufgaben-Feldes — `egui-winit` meldet dann jede Taste als
    /// verbraucht (`consumed = wants_keyboard_input()` = irgendein Widget hat
    /// Fokus). Ohne diese Ausnahme waeren Ctrl+Enter, Esc, Tab und Space im
    /// Dialog tot, obwohl seine Widgets normal bedienbar blieben.
    fn dialog_owns_keyboard(&self, is_keyboard_event: bool) -> bool {
        is_keyboard_event && self.card_dialog.is_some()
    }

    /// egui-Overlay bauen und die Draw-Daten an den Renderer geben.
    ///
    /// Der Editor sitzt viewport-zentriert ueber dem Canvas, damit Tastatur,
    /// Mausposition, Textauswahl, Copy/Paste und IME die Arbeit des Widgets
    /// sind — nicht die des Canvas. Die Kartei sitzt als rechte Seitenleiste
    /// im selben Pass (kein zweites UI-Framework): Queue, aktuelle Karte und
    /// Reveal/Review-Aktionen. Die Workspace-Leiste oben nennt den aktuellen
    /// Raum und schaltet per Raum-Button um ([`App::switch_workspace`], Kamera
    /// wird dabei persistiert). Unten steht immer die kurze Hilfe-Leiste.
    /// Ganz oben steht immer die Menue-Leiste: sichtbare Maus-Bedienung aller
    /// Wege ohne Steno-Board (Befehlseingabe, Gehen, Notiz, Kante, Suchen,
    /// Raum, Workflow, Kartei, Zeiger, Merk) — jede Wahl laeuft nach dem Pass
    /// ueber die bestehende Methode, es gibt keine zweite Fachlogik.
    fn update_overlay(&mut self) {
        // Lasso-Rechteck (Ziehen auf freier Flaeche) in egui-Punkten: einmal
        // vor dem Pass gerechnet — die Closure des Passes malt es dann nur
        // noch. Die Rechnung steht **vor** dem `egui_state`-Borrow, sonst
        // kollidiert ein `&self`-Aufruf mit dem gehaltenen `&mut`.
        let lasso_rect = self.lasso_screen_rect();
        let (Some(window), Some(state)) = (self.window.clone(), self.egui_state.as_mut()) else {
            return;
        };
        let raw_input = state.take_egui_input(&window);
        let ctx = self.egui_ctx.clone();

        // Ergebnis des Widgets, das erst nach dem Pass feststeht.
        let mut committed = false;
        let mut cancelled = false;
        let mut editor = self.editor.as_mut();
        // Einmaliger Fokus-Wunsch nach dem Oeffnen (kein Extraklick); danach
        // entscheidet die Fallback-Regel am Widget (klaut keinen Fokus).
        let mut focus_request = self.editor_wants_focus;
        let mut rect: Option<egui::Rect> = None;

        // Karten-Dialog (Block A): Stand vor dem Pass kopieren — die Closure
        // bekommt `&mut CardDialog`, die Flags kommen nach dem Pass zurueck
        // in [`App::card_dialog_save`] bzw. den Abbruch.
        let mut card_dialog = self.card_dialog.as_mut();
        let mut card_dialog_save = false;
        let mut card_dialog_cancel = false;
        let mut card_dialog_rect: Option<egui::Rect> = None;
        // Kartei-Anzeige: Stand vor dem Pass kopieren (der Closure gehoeren
        // nur eigene Strings, keine `self`-Borrows).
        let kartei_open = self.kartei_open;
        let (k_queue, k_pos, k_current, k_revealed, k_error, k_last, k_loesung_visible) =
            match self.kartei.as_ref() {
                Some(kartei) => (
                    kartei.queue_len(),
                    kartei.pos(),
                    kartei.current().cloned(),
                    kartei.revealed().len(),
                    kartei.error().map(str::to_string),
                    kartei.last_review().map(str::to_string),
                    kartei.loesung_visible(),
                ),
                None => (0, 0, None, 0, None, None, false),
            };
        let mut kartei_reveal = false;
        let mut kartei_reveal_all = false;
        let mut kartei_grade: Option<i64> = None;
        let mut kartei_loesung = false;
        let mut kartei_skip = false;
        let mut kartei_close = false;
        let mut kartei_rect: Option<egui::Rect> = None;
        // Browser-Snapshots (Block D): Cache-Kopien fuer die Closure.
        let k_today = today_local();
        let k_cards = self.kartei_cards.clone();
        let k_sets = self.kartei_sets.clone();
        let k_zettel = self.kartei_zettel.clone();
        let k_set_members = self.kartei_set_members.clone();
        let k_due_only = self.kartei_due_only;
        let k_set_filter = self.kartei_set_filter.clone();
        let k_selected = self.kartei_selected.clone();
        let mut kartei_pick: Option<String> = None;
        let mut kartei_due_only_set: Option<bool> = None;
        let mut kartei_set_pick: Option<Option<String>> = None;
        let mut kartei_learn_one: Option<String> = None;
        let mut kartei_learn_set: Option<String> = None;
        let mut kartei_edit_pick: Option<String> = None;
        let mut kartei_delete_pick: Option<String> = None;
        let mut kartei_suspend_pick: Option<String> = None;
        let mut kartei_release_pick: Option<String> = None;
        let mut kartei_browser_refresh = false;

        // Workspace-Leiste: Stand vor dem Pass kopieren (der Closure gehoeren
        // nur eigene Strings, keine `self`-Borrows).
        let (ws_current, ws_options) = match self.provenance.as_ref() {
            Some(Provenance::Store { workspace, .. }) => {
                (workspace.clone(), self.workspace_options.clone())
            }
            _ => (String::new(), Vec::new()),
        };
        let ws_show = !ws_options.is_empty();
        let mut ws_picked: Option<String> = None;
        let mut ws_rect: Option<egui::Rect> = None;
        // Zeigermodus (untere Leiste): Stand vor dem Pass kopieren, Wahl nach
        // dem Pass anwenden — der Closure gehoeren nur eigene Werte.
        let mode_now = self.pointer_mode;
        let mut mode_picked: Option<PointerMode> = None;
        let mut modes_rect: Option<egui::Rect> = None;
        // Obere Menue-Leiste: sichtbare Maus-Bedienung aller Thoughtloom-Wege ohne
        // Steno-Tastatur. Der Pass sammelt nur Flags und den Befehlszeilen-
        // Puffer; ausgefuehrt wird erst danach ueber die bestehenden
        // App-Methoden (keine zweite Fachlogik).
        let mut menu_command = self.menu_command.clone();
        let mut menu_rect: Option<egui::Rect> = None;
        let mut menu_run = false;
        let mut menu_prefill: Option<String> = None;
        let mut menu_begin_command = false;
        let mut menu_begin_search = false;
        let mut menu_search_next = false;
        let mut menu_search_prev = false;
        let mut menu_navigate: Option<(i32, i32)> = None;
        let mut menu_fly: Option<(i32, i32)> = None;
        let mut menu_hop: Option<(i32, i32)> = None;
        let mut menu_spawn_dir: Option<(i32, i32)> = None;
        let mut menu_move_dir: Option<(i32, i32)> = None;
        let mut menu_move_dir_big: Option<(i32, i32)> = None;
        let mut menu_edit_focused = false;
        let mut menu_delete = false;
        let mut menu_delete_relation = false;
        let mut menu_undo = false;
        let mut menu_redo = false;
        let mut menu_chain = false;
        let mut menu_select_all = false;
        let mut menu_clear_selection = false;
        let mut menu_fit = false;
        let mut menu_reset_camera = false;
        let mut menu_wider = false;
        let mut menu_narrower = false;
        let mut menu_set_role: Option<String> = None;
        let mut menu_connect: Option<String> = None;
        let mut menu_link_dialog = false;
        let mut menu_move_to_dialog = false;
        let mut menu_new_room = false;
        let mut menu_ws_switch: Option<String> = None;
        let mut menu_workflow: Option<String> = None;
        let mut menu_kartei_toggle = false;
        let mut menu_card_create = false;
        let mut menu_save_bookmark: Option<u8> = None;
        let mut menu_restore_bookmark: Option<u8> = None;
        // Sechs Hex-Richtungen (Kompass, y nach unten) fuer alle
        // Richtungs-Menues — dieselben Vektoren wie die Steno-Navigation.
        const MENU_DIRS: &[(&str, (i32, i32))] = &[
            ("N", (0, -1)),
            ("NE", (1, -1)),
            ("SE", (1, 1)),
            ("S", (0, 1)),
            ("SW", (-1, 1)),
            ("NW", (-1, -1)),
        ];
        const MENU_ROLES: &[&str] = &[
            "statement",
            "question",
            "axiom",
            "action",
            "definition",
            "code",
            "beleg",
            "ziel",
            "entscheidung",
        ];
        const MENU_PREDICATES: &[&str] = &[
            "sys:because",
            "sys:example",
            "sys:conflicts",
            "sys:child",
            "sys:part_of",
            "sys:alternative",
            "sys:relates",
            "sys:causes",
            "sys:pipeline",
        ];
        let wf_names = self.workflows.names();
        let wf_active = self.workflows.active_name().map(str::to_string);

        let full_output = ctx.run_ui(raw_input, |ui| {
            // Obere Menue-Leiste (immer sichtbar): alle Wege ohne Steno-Board —
            // Befehlseingabe, Navigation, Notiz/Kante, Suche, Raum, Workflow,
            // Kartei. Nur Flags und Textfeld-Puffer; die Wirkung entsteht nach
            // dem Pass ueber die bestehenden Methoden.
            let menu_bar = egui::Panel::top("menu_bar").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button("Befehl", |ui| {
                        if ui.button("/-Zeile oeffnen").clicked() {
                            menu_begin_command = true;
                        }
                        if ui.button("Hilfe (/help)").clicked() {
                            menu_command = "help".to_string();
                            menu_run = true;
                        }
                        ui.separator();
                        if ui.button("/spawn ... (Dialog)").clicked() {
                            menu_prefill = Some("spawn ".to_string());
                        }
                        if ui.button("/find ... (Dialog)").clicked() {
                            menu_prefill = Some("find ".to_string());
                        }
                        if ui.button("/jump ... (Dialog)").clicked() {
                            menu_prefill = Some("jump ".to_string());
                        }
                        if ui.button("/link ... (Dialog)").clicked() {
                            menu_prefill = Some("link ".to_string());
                        }
                        if ui.button("/move-to ... (Dialog)").clicked() {
                            menu_prefill = Some("move-to ".to_string());
                        }
                        if ui.button("/role ... (Dialog)").clicked() {
                            menu_prefill = Some("role ".to_string());
                        }
                        if ui.button("/predicate ... (Dialog)").clicked() {
                            menu_prefill = Some("predicate ".to_string());
                        }
                        if ui.button("/workspace ... (Dialog)").clicked() {
                            menu_prefill = Some("workspace ".to_string());
                        }
                        if ui.button("/workflow ... (Dialog)").clicked() {
                            menu_prefill = Some("workflow ".to_string());
                        }
                        if ui.button("/card ... (Dialog)").clicked() {
                            menu_prefill = Some("card ".to_string());
                        }
                        if ui.button("/newroom ... (Dialog)").clicked() {
                            menu_prefill = Some("newroom ".to_string());
                        }
                    });
                    ui.menu_button("Gehen", |ui| {
                        ui.label("Fokus (Pfeile-Ersatz):");
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Fokus {label}")).clicked() {
                                menu_navigate = Some(*dir);
                            }
                        }
                        ui.separator();
                        ui.label("Kamera gleiten / springen:");
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Fly {label}")).clicked() {
                                menu_fly = Some(*dir);
                            }
                        }
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Hop {label}")).clicked() {
                                menu_hop = Some(*dir);
                            }
                        }
                        ui.separator();
                        if ui.button("Alles einpassen (F)").clicked() {
                            menu_fit = true;
                        }
                        if ui.button("Startpose (R)").clicked() {
                            menu_reset_camera = true;
                        }
                    });
                    ui.menu_button("Notiz", |ui| {
                        ui.label("Anlegen in Richtung (Ctrl+Pfeil-Ersatz):");
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Neu {label}")).clicked() {
                                menu_spawn_dir = Some(*dir);
                            }
                        }
                        ui.separator();
                        if ui.button("Bearbeiten (Enter)").clicked() {
                            menu_edit_focused = true;
                        }
                        if ui.button("Breiter (Shift+Right)").clicked() {
                            menu_wider = true;
                        }
                        if ui.button("Schmaler (Shift+Left)").clicked() {
                            menu_narrower = true;
                        }
                        ui.separator();
                        ui.label("Bewegen (Alt+Pfeil-Ersatz):");
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Zug {label}")).clicked() {
                                menu_move_dir = Some(*dir);
                            }
                        }
                        for (label, dir) in MENU_DIRS {
                            if ui.button(format!("Weit {label} (3x)")).clicked() {
                                menu_move_dir_big = Some(*dir);
                            }
                        }
                        ui.separator();
                        ui.label("Rolle setzen (Steno-Rollen-Ersatz):");
                        for role in MENU_ROLES {
                            if ui.button(*role).clicked() {
                                menu_set_role = Some(role.to_string());
                            }
                        }
                        ui.separator();
                        ui.label("Rollenfilter (/role-Ersatz):");
                        if ui.button("Filter aufheben (all)").clicked() {
                            menu_command = "role all".to_string();
                            menu_run = true;
                        }
                        for role in MENU_ROLES {
                            if ui.button(format!("Filter {role}")).clicked() {
                                menu_command = format!("role {role}");
                                menu_run = true;
                            }
                        }
                        ui.separator();
                        if ui.button("Alle (Ctrl+A)").clicked() {
                            menu_select_all = true;
                        }
                        if ui.button("Auswahl aufheben (Esc)").clicked() {
                            menu_clear_selection = true;
                        }
                        if ui.button("Loeschen (Entf)").clicked() {
                            menu_delete = true;
                        }
                        if ui.button("Undo (Ctrl+Z)").clicked() {
                            menu_undo = true;
                        }
                        if ui.button("Redo (Ctrl+Y)").clicked() {
                            menu_redo = true;
                        }
                    });
                    ui.menu_button("Kante", |ui| {
                        if ui.button("Verketten (Ctrl+C)").clicked() {
                            menu_chain = true;
                        }
                        ui.separator();
                        ui.label("Anlegen (genau zwei ausgewaehlt):");
                        for predicate in MENU_PREDICATES {
                            if ui.button(*predicate).clicked() {
                                menu_connect = Some(predicate.to_string());
                            }
                        }
                        ui.separator();
                        if ui.button("Kante loeschen (Ctrl+D)").clicked() {
                            menu_delete_relation = true;
                        }
                        if ui.button("/link ... (Dialog)").clicked() {
                            menu_link_dialog = true;
                        }
                    });
                    ui.menu_button("Suchen", |ui| {
                        if ui.button("Suchen (Ctrl+F)").clicked() {
                            menu_begin_search = true;
                        }
                        if ui.button("Naechster (F3)").clicked() {
                            menu_search_next = true;
                        }
                        if ui.button("Voriger (Shift+F3)").clicked() {
                            menu_search_prev = true;
                        }
                    });
                    ui.menu_button("Raum", |ui| {
                        ui.label("Wechseln (/workspace-Ersatz):");
                        for opt in &ws_options {
                            let current = ws_current == *opt;
                            if ui.selectable_label(current, opt).clicked() && !current {
                                menu_ws_switch = Some(opt.clone());
                            }
                        }
                        ui.separator();
                        if ui.button("Neuer Raum").clicked() {
                            menu_new_room = true;
                        }
                        if ui.button("Auswahl umziehen (/move-to ...)").clicked() {
                            menu_move_to_dialog = true;
                        }
                    });
                    ui.menu_button("Workflow", |ui| {
                        ui.label(format!(
                            "Aktiv: {}",
                            wf_active.as_deref().unwrap_or("(keiner)")
                        ));
                        if ui.button("Liste zeigen").clicked() {
                            menu_workflow = Some("list".to_string());
                        }
                        for name in &wf_names {
                            if ui.button(format!("Aktiv: {name}")).clicked() {
                                menu_workflow = Some(name.clone());
                            }
                        }
                        if ui.button("Aus (off)").clicked() {
                            menu_workflow = Some("off".to_string());
                        }
                    });
                    ui.menu_button("Kartei", |ui| {
                        if ui.button("Oeffnen/Schliessen (Ctrl+K)").clicked() {
                            menu_kartei_toggle = true;
                        }
                        if ui.button("Aufdecken").clicked() {
                            kartei_reveal = true;
                        }
                        if ui.button("Alle aufdecken").clicked() {
                            kartei_reveal_all = true;
                        }
                        if ui.button("Loesung (L)").clicked() {
                            kartei_loesung = true;
                        }
                        for grade in [1i64, 2, 3, 4] {
                            if ui.button(format!("Bewerten {grade}")).clicked() {
                                kartei_grade = Some(grade);
                            }
                        }
                        if ui.button("Weiter ohne Bewertung").clicked() {
                            kartei_skip = true;
                        }
                        ui.separator();
                        if ui.button("Karte anlegen (/card)").clicked() {
                            menu_card_create = true;
                        }
                        if ui.button("Auswahl bearbeiten (/card edit)").clicked() {
                            if let Some(id) = k_selected.clone() {
                                kartei_edit_pick = Some(id);
                            }
                        }
                        if ui.button("Auswahl lernen").clicked() {
                            if let Some(id) = k_selected.clone() {
                                kartei_learn_one = Some(id);
                            }
                        }
                        if ui.button("Auswahl loeschen").clicked() {
                            if let Some(id) = k_selected.clone() {
                                kartei_delete_pick = Some(id);
                            }
                        }
                        if ui.button("Auswahl suspendieren").clicked() {
                            if let Some(id) = k_selected.clone() {
                                kartei_suspend_pick = Some(id);
                            }
                        }
                        if ui.button("Auswahl entsperren").clicked() {
                            if let Some(id) = k_selected.clone() {
                                kartei_release_pick = Some(id);
                            }
                        }
                        if ui.button("Nur faellige").clicked() {
                            kartei_due_only_set = Some(true);
                        }
                        if ui.button("Alle Karten").clicked() {
                            kartei_due_only_set = Some(false);
                        }
                        if ui.button("Aktualisieren").clicked() {
                            kartei_browser_refresh = true;
                        }
                        if ui.button("Schliessen").clicked() {
                            kartei_close = true;
                        }
                    });
                    ui.menu_button("Zeiger", |ui| {
                        for mode in PointerMode::ALL {
                            let current = mode == mode_now;
                            if ui.selectable_label(current, mode.label()).clicked() && !current
                            {
                                mode_picked = Some(mode);
                            }
                        }
                        if ui.button("Weiter (M)").clicked() {
                            mode_picked = Some(mode_now.next());
                        }
                    });
                    ui.menu_button("Merk", |ui| {
                        ui.label("Setzen (Ctrl+Shift+1-9):");
                        for slot in 1u8..=9 {
                            if ui.button(format!("Merken {slot}")).clicked() {
                                menu_save_bookmark = Some(slot);
                            }
                        }
                        ui.separator();
                        ui.label("Anspringen (Ctrl+1-9):");
                        for slot in 1u8..=9 {
                            if ui.button(format!("Goto {slot}")).clicked() {
                                menu_restore_bookmark = Some(slot);
                            }
                        }
                    });
                    ui.separator();
                    ui.label("/");
                    let command_response =
                        ui.text_edit_singleline(&mut menu_command);
                    if command_response.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        menu_run = true;
                    }
                    if ui.button("OK").clicked() {
                        menu_run = true;
                    }
                });
            });
            menu_rect = Some(menu_bar.response.rect);
            // Lasso zuerst: die gestrichelte Linie liegt in der Hintergrund-
            // Ebene, alle Widgets (Editor, Dialoge, Leisten) malen darueber.
            if let Some(rect) = lasso_rect {
                let corners = [
                    rect.left_top(),
                    rect.right_top(),
                    rect.right_bottom(),
                    rect.left_bottom(),
                    rect.left_top(),
                ];
                // Gruvbox-Gelb wie die Auswahl-Eckklammern, damit das Lasso
                // als Auswahl-Geste lesbar bleibt.
                let stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(0xeb, 0xdb, 0xb2));
                ui.painter()
                    .extend(egui::Shape::dashed_line(&corners, stroke, 8.0, 5.0));
            }
            if let Some(editor) = editor.as_deref_mut() {
                // Viewport-zentriert (egui 0.36-Area-Anker): bleibt bei Resize
                // in der Mitte; Fokus/IME/Commit/Cancel wie bisher im Widget.
                let area = egui::Area::new("edit_popup".into())
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .show(ui.ctx(), |ui| {
                        // Gruvbox-Dark + 25 % groessere Schrift (relativ zur
                        // Body-Groesse des aktuellen Styles).
                        if let Some(body) = ui
                            .style()
                            .text_styles
                            .get(&egui::TextStyle::Body)
                            .cloned()
                        {
                            ui.style_mut().text_styles.insert(
                                egui::TextStyle::Body,
                                egui::FontId::new(body.size * 1.25, body.family),
                            );
                        }
                        let visuals = &mut ui.style_mut().visuals;
                        visuals.window_fill = egui::Color32::from_rgb(0x28, 0x28, 0x28);
                        visuals.extreme_bg_color =
                            egui::Color32::from_rgb(0x1d, 0x20, 0x21);
                        visuals.override_text_color =
                            Some(egui::Color32::from_rgb(0xeb, 0xdb, 0xb2));
                        visuals.selection.bg_fill =
                            egui::Color32::from_rgb(0x45, 0x85, 0x88);
                        visuals.selection.stroke = egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgb(0xeb, 0xdb, 0xb2),
                        );
                        egui::Frame::popup(ui.style())
                            .fill(egui::Color32::from_rgb(0x28, 0x28, 0x28))
                            .stroke(egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(0x3c, 0x38, 0x36),
                            ))
                            .corner_radius(egui::CornerRadius::ZERO)
                            .shadow(egui::Shadow {
                                offset: [0, 2],
                                blur: 14,
                                spread: 0,
                                color: egui::Color32::from_black_alpha(110),
                            })
                            .show(ui, |ui| {
                                ui.set_min_width(520.0);
                                let response = ui.add(
                                    egui::TextEdit::multiline(&mut editor.text)
                                        .desired_width(520.0)
                                        .desired_rows(8)
                                        .code_editor(),
                                );
                                if !response.has_focus()
                                    && !ui.ctx().memory(|m| m.focused().is_some())
                                {
                                    response.request_focus();
                                }
                                if focus_request {
                                    response.request_focus();
                                    focus_request = false;
                                }
                                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    cancelled = true;
                                }
                                if ui.input(|i| {
                                    i.key_pressed(egui::Key::Enter) && i.modifiers.command
                                }) {
                                    committed = true;
                                }
                                // Ctrl+S ist ein Alias fuer Ctrl+Enter
                                // (speichern); plain `s` bleibt Text.
                                if ui.input(|i| {
                                    i.key_pressed(egui::Key::S) && i.modifiers.command
                                }) {
                                    committed = true;
                                }
                            })
                    });
                rect = Some(area.response.rect);
            }
            // Karten-Dialog (Block A, `/card create` + `/card edit`):
            // viewport-zentriertes Modal wie der Editor. Der Dialog zeichnet
            // Aufgabe (Pflicht), Loesung (leer erlaubt) und die Zettel-Liste
            // mit je zwei Schaltern: Mitgliedschaft und verdeckt/sichtbar.
            if let Some(dialog) = card_dialog.as_deref_mut() {
                let area = egui::Area::new("card_dialog".into())
                    .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                    .show(ui.ctx(), |ui| {
                        // Tasten-Handwerk: der Dialog haelt seine Tasten selbst
                        // ([`App::card_dialog_key`]), egui bekommt sie parallel
                        // fuer die Textfelder. Liegt der Dialog-Fokus auf der
                        // Zettel-Liste, gibt egui seinen Widget-Fokus ab — sonst
                        // schriebe Space ein Leerzeichen ins letzte Textfeld,
                        // statt den Zettel zu toggeln.
                        if dialog.focus.is_some_and(|field| field >= 2) {
                            let ctx = ui.ctx().clone();
                            if let Some(id) = ctx.memory(|memory| memory.focused()) {
                                ctx.memory_mut(|memory| memory.surrender_focus(id));
                            }
                        }

                        // Dasselbe Gruvbox-Setting wie im Editor-Popup.
                        if let Some(body) = ui
                            .style()
                            .text_styles
                            .get(&egui::TextStyle::Body)
                            .cloned()
                        {
                            ui.style_mut().text_styles.insert(
                                egui::TextStyle::Body,
                                egui::FontId::new(body.size * 1.25, body.family),
                            );
                        }
                        let visuals = &mut ui.style_mut().visuals;
                        visuals.window_fill = egui::Color32::from_rgb(0x28, 0x28, 0x28);
                        visuals.extreme_bg_color =
                            egui::Color32::from_rgb(0x1d, 0x20, 0x21);
                        visuals.override_text_color =
                            Some(egui::Color32::from_rgb(0xeb, 0xdb, 0xb2));
                        visuals.selection.bg_fill =
                            egui::Color32::from_rgb(0x45, 0x85, 0x88);
                        visuals.selection.stroke = egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgb(0xeb, 0xdb, 0xb2),
                        );
                        egui::Frame::popup(ui.style())
                            .fill(egui::Color32::from_rgb(0x28, 0x28, 0x28))
                            .stroke(egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(0x3c, 0x38, 0x36),
                            ))
                            .corner_radius(egui::CornerRadius::ZERO)
                            .shadow(egui::Shadow {
                                offset: [0, 2],
                                blur: 14,
                                spread: 0,
                                color: egui::Color32::from_black_alpha(110),
                            })
                            .show(ui, |ui| {
                                ui.set_min_width(560.0);
                                ui.heading(match &dialog.id {
                                    Some(id) => {
                                        format!("Karte bearbeiten ({})", short_id(id))
                                    }
                                    None => "Karte anlegen (Zettelnetz-Ausschnitt)".to_string(),
                                });
                                ui.label(
                                    "Aufgabe (Pflicht) · Lösung (leer erlaubt) · \
                                     Ctrl+Enter = speichern · Esc = abbrechen · Tab = Feld",
                                );
                                ui.separator();

                                // Aufgabe: Pflicht. Fokus: Feld 0.
                                ui.label("Aufgabe:");
                                let aufgabe_response = ui.add(
                                    egui::TextEdit::singleline(&mut dialog.aufgabe)
                                        .desired_width(560.0)
                                        .hint_text("z. B. „Nenne die drei Startereigenschaften“"),
                                );
                                if dialog.focus == Some(0) {
                                    aufgabe_response.request_focus();
                                }
                                if aufgabe_response.changed() {
                                    dialog.focus = Some(0);
                                }
                                ui.add_space(6.0);

                                // Loesung: leer erlaubt. Fokus: Feld 1.
                                ui.label("Lösung (optional — leer = nur Aufdecken):");
                                let loesung_response = ui.add(
                                    egui::TextEdit::singleline(&mut dialog.loesung)
                                        .desired_width(560.0)
                                        .hint_text("leer lassen für reines Aufdecken"),
                                );
                                if dialog.focus == Some(1) {
                                    loesung_response.request_focus();
                                }
                                if loesung_response.changed() {
                                    dialog.focus = Some(1);
                                }
                                ui.add_space(6.0);

                                // Zettel-Liste: Mitgliedschaft + Verdeckung.
                                let member_count = dialog
                                    .items
                                    .iter()
                                    .filter(|item| item.member)
                                    .count();
                                let hidden_count = dialog
                                    .items
                                    .iter()
                                    .filter(|item| item.member && item.hidden)
                                    .count();
                                ui.label(format!(
                                    "Zettel ({}): {} gewählt · {} verdeckt",
                                    dialog.items.len(),
                                    member_count,
                                    hidden_count
                                ));
                                ui.separator();

                                // Liste der Zettel: je Zeile Mitgliedschaft
                                // (an/aus) und verdeckt/sichtbar. Der
                                // fokussierte Eintrag (Tab) ist farblich
                                // hinterlegt; Space toggelt ihn (Tastenpfad
                                // in [`App::card_dialog_key`]).
                                for (index, item) in dialog.items.iter_mut().enumerate() {
                                    let focus_here = dialog.focus == Some(2 + index);
                                    let selected = if focus_here {
                                        ui.style().visuals.selection.bg_fill
                                    } else {
                                        egui::Color32::from_rgb(0x1d, 0x20, 0x21)
                                    };
                                    egui::Frame::new().fill(selected).show(ui, |ui| {
                                        ui.set_min_width(560.0);
                                        ui.checkbox(&mut item.member, "");
                                        ui.label(&item.label);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.checkbox(&mut item.hidden, "verdeckt");
                                            },
                                        );
                                    });
                                }

                                ui.separator();
                                ui.horizontal(|ui| {
                                    let create_label = if dialog.id.is_some() {
                                        "Speichern (Ctrl+Enter)"
                                    } else {
                                        "Erstellen (Ctrl+Enter)"
                                    };
                                    if ui.button(create_label).clicked() {
                                        card_dialog_save = true;
                                    }
                                    if ui.button("Abbrechen (Esc)").clicked() {
                                        card_dialog_cancel = true;
                                    }
                                });
                                if dialog.aufgabe.trim().is_empty() {
                                    ui.label(
                                        egui::RichText::new(
                                            "Aufgabe fehlt — sie ist Pflicht",
                                        )
                                        .color(egui::Color32::from_rgb(0xfb, 0x49, 0x34)),
                                    );
                                }
                            })
                    });
                card_dialog_rect = Some(area.response.rect);
            }
            if kartei_open {
                let panel = egui::Panel::right("kartei_panel")
                    .resizable(false)
                    .default_size(300.0)
                    .show(ui, |ui| {
                        ui.heading("Kartei (Ctrl+K)");
                        if let Some(err) = k_error.as_deref() {
                            ui.label(format!("Fehler: {err}"));
                        }
                        if k_queue == 0 {
                            ui.label("Nichts faellig.");
                        } else if let Some(card) = k_current.as_ref() {
                            let short: String = card.id.chars().take(8).collect();
                            ui.label(format!("Karte {}/{}: {short}", k_pos + 1, k_queue));
                            // Aufgabe oben (Block D): `frage_text`, sonst Fallback.
                            ui.heading(browser_title(card));
                            ui.label(format!(
                                "Art: {} · Form: {} · Stufe: {} · {}",
                                card.kind,
                                card.form.map_or("—".to_string(), |f| f.as_str().to_string()),
                                card.stage,
                                browser_due_text(card, k_today)
                            ));
                            // Loesung (Block B): separat aufdeckbar wie im
                            // Vorbild-Canvas; leer heisst nur Aufdecken ohne
                            // Text (der Zettel-Hinweis hat dann alles).
                            if ui
                                .button(if k_loesung_visible {
                                    "Loesung verdecken (L)"
                                } else {
                                    "Loesung aufdecken (L)"
                                })
                                .clicked()
                            {
                                kartei_loesung = true;
                            }
                            match (card.loesung.as_deref(), k_loesung_visible) {
                                (Some(text), true) => {
                                    ui.label(egui::RichText::new(text).italics());
                                }
                                (Some(_), false) => {
                                    ui.label("Loesung: verdeckt");
                                }
                                (None, _) => {
                                    ui.label("Loesung: — (leer)");
                                }
                            }
                            ui.label(format!(
                                "Verdeckt: {} OIDs · aufgedeckt: {k_revealed}",
                                card.hidden_oids.len()
                            ));
                            if ui.button("Aufdecken (naechste OID)").clicked() {
                                kartei_reveal = true;
                            }
                            // Grade 1-4 mit Intervall-Vorschau (reine FSRS-Rechnung).
                            let intervals = grade_intervals(card, k_today);
                            ui.horizontal_wrapped(|ui| {
                                for (index, (label, grade)) in [("Again", 1), ("Hard", 2), ("Good", 3), ("Easy", 4)]
                                    .into_iter()
                                    .enumerate()
                                {
                                    let days = intervals[index];
                                    if ui.button(format!("{label} {grade} ({days}T)")).clicked() {
                                        kartei_grade = Some(grade);
                                    }
                                }
                            });
                            if ui.button("Weiter ohne Bewertung").clicked() {
                                kartei_skip = true;
                            }
                        } else {
                            ui.label(format!("Alle {k_queue} durchgegangen."));
                        }
                        // Karten-Browser (Block D).
                        ui.separator();
                        ui.label(egui::RichText::new("Browser").strong());
                        ui.horizontal(|ui| {
                            if ui.selectable_label(k_due_only, "fällig").clicked() {
                                kartei_due_only_set = Some(true);
                            }
                            if ui.selectable_label(!k_due_only, "alle").clicked() {
                                kartei_due_only_set = Some(false);
                            }
                        });
                        let set_name = k_set_filter
                            .as_ref()
                            .and_then(|id| k_sets.iter().find(|set| &set.id == id))
                            .map(|set| set.name.clone())
                            .unwrap_or_else(|| "alle".to_string());
                        ui.collapsing(format!("Set: {set_name}"), |ui| {
                            if ui.selectable_label(k_set_filter.is_none(), "alle").clicked() {
                                kartei_set_pick = Some(None);
                            }
                            for set in &k_sets {
                                let current = k_set_filter.as_deref() == Some(set.id.as_str());
                                if ui.selectable_label(current, &set.name).clicked() {
                                    kartei_set_pick = Some(Some(set.id.clone()));
                                }
                            }
                        });
                        if k_set_filter.as_deref().is_some() {
                            let set_id = k_set_filter.as_deref().unwrap_or_default().to_string();
                            if ui.button("Set lernen").clicked() {
                                kartei_learn_set = Some(set_id);
                            }
                        }
                        let members = k_set_filter
                            .as_ref()
                            .and_then(|id| k_set_members.get(id));
                        let rows = browser_filter(&k_cards, k_due_only, k_today, members);
                        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                            for card in rows {
                                let selected = k_selected.as_deref() == Some(card.id.as_str());
                                if ui.selectable_label(selected, format!("▸ {}", browser_title(card))).clicked() {
                                    kartei_pick = Some(card.id.clone());
                                }
                                let zettel = k_zettel
                                    .get(&card.id)
                                    .copied()
                                    .unwrap_or_else(|| card.card_oids().len());
                                let still = if card.suspended { " · stillgelegt" } else { "" };
                                ui.label(format!(
                                    "  {zettel} Zettel · {}{still}",
                                    browser_due_text(card, k_today)
                                ));
                            }
                        });
                        if let Some(selected_id) = k_selected.as_deref() {
                            if let Some(card) = k_cards.iter().find(|item| item.id == selected_id) {
                                let suspended = card.suspended;
                                ui.horizontal(|ui| {
                                    if ui.button("Lernen").clicked() {
                                        kartei_learn_one = Some(selected_id.to_string());
                                    }
                                    if ui.button("Bearbeiten").clicked() {
                                        kartei_edit_pick = Some(selected_id.to_string());
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if ui.button("Loeschen").clicked() {
                                        kartei_delete_pick = Some(selected_id.to_string());
                                    }
                                    if suspended {
                                        if ui.button("Entsperren").clicked() {
                                            kartei_release_pick = Some(selected_id.to_string());
                                        }
                                    } else if ui.button("Suspendieren").clicked() {
                                        kartei_suspend_pick = Some(selected_id.to_string());
                                    }
                                });
                            }
                        }
                        if ui.button("Aktualisieren").clicked() {
                            kartei_browser_refresh = true;
                        }
                        if let Some(last) = k_last.as_deref() {
                            ui.separator();
                            ui.label(format!("Zuletzt: {last}"));
                        }
                        ui.separator();
                        if ui.button("Schliessen (Ctrl+K)").clicked() {
                            kartei_close = true;
                        }
                    });
                kartei_rect = Some(panel.response.rect);
            }
            if ws_show {
                // Direkte Raum-Buttons statt ComboBox: kein Popup-Menue, das
                // sich bei dirty-gesteuerten Frames sofort wieder schliesst.
                let bar = egui::Panel::top("workspace_bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Raum:");
                        for opt in &ws_options {
                            let current = ws_current == *opt;
                            if ui.selectable_label(current, opt).clicked() && !current {
                                ws_picked = Some(opt.clone());
                            }
                        }
                    });
                });
                ws_rect = Some(bar.response.rect);
            }
            // Kurze sichtbare Hilfe mit den tatsaechlichen Bindings (unten,
            // kein Overlay-Blocker: Klicks gehoeren weiter dem Canvas).
            // Darueber die Zeigermodi als Knopfreihe (wie die Raum-
            // Buttons, kein Popup-Menue): der aktive Modus ist markiert und
            // ein Klick schaltet um — dieselbe Wirkung wie `M` oder Steno `-S`.
            let panel = egui::Panel::bottom("nav_help").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Zeiger:");
                    for mode in PointerMode::ALL {
                        let current = mode == mode_now;
                        if ui
                            .selectable_label(current, mode.label())
                            .on_hover_text(mode.hint())
                            .clicked()
                            && !current
                        {
                            mode_picked = Some(mode);
                        }
                    }
                    ui.separator();
                    ui.label(mode_now.hint());
                });
                ui.label(NAV_HELP);
            });
            modes_rect = Some(panel.response.rect);
        });
        self.overlay_rect = rect;
        self.card_dialog_rect = card_dialog_rect;
        self.kartei_rect = kartei_rect;
        self.workspace_rect = ws_rect;
        self.modes_rect = modes_rect;
        self.menu_rect = menu_rect;
        self.menu_command = menu_command;
        self.editor_wants_focus = focus_request;
        // egui-Repaint-Wunsch merken (Auswertung weiter unten, sobald der
        // `egui_state`-Borrow beendet ist): `ZERO` braucht sofort den
        // naechsten Frame (Fokus/Settle — sonst dunkles Popup bis zur
        // naechsten Eingabe), endliche Delays (Cursor-Blink) genau einen
        // Frame zum Faelligkeitszeitpunkt. `MAX` heisst Ruhe.
        let repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .unwrap_or(Duration::MAX);
        state.handle_platform_output(&window, full_output.platform_output);

        let primitives = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let size = window.inner_size();
        let descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [size.width.max(1), size.height.max(1)],
            pixels_per_point: full_output.pixels_per_point,
        };
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_overlay(primitives, descriptor, full_output.textures_delta);
        }
        // Gemerkten Repaint-Wunsch jetzt einspeisen (Borrows oben beendet).
        if repaint_delay.is_zero() {
            self.mark_dirty();
        } else if repaint_delay != Duration::MAX {
            let at = Instant::now() + repaint_delay;
            if self.repaint_at.map_or(true, |prev| at < prev) {
                self.repaint_at = Some(at);
            }
            if self.active_until.map_or(true, |prev| at < prev) {
                self.active_until = Some(at);
            }
        }

        if cancelled {
            self.edit_cancel();
        } else if committed {
            self.edit_commit();
        }
        // Zeigermodus-Wahl der Leiste anwenden: derselbe Weg wie `M` und
        // Steno `-S`. Erst hier, weil der `egui_state`-Borrow bis
        // `handle_platform_output` oben laeuft.
        if let Some(mode) = mode_picked {
            self.set_pointer_mode(mode);
        }
        // Karten-Dialog-Aktionen (Block A): Flags aus dem Pass, ausgefuehrt
        // erst hier — Save braucht `&mut self` (Store, Browser-Refresh,
        // Status) und der `egui_state`-Borrow ist beendet.
        if card_dialog_cancel {
            self.card_dialog = None;
            self.status = Some("Karten-Dialog abgebrochen — keine Mutation".to_string());
        } else if card_dialog_save {
            self.card_dialog_save();
        }
        // Kartei-Aktionen erst nach dem Pass: sie brauchen `&mut self`
        // (Store-Review, Graph-Aufloesung, Status).
        if kartei_close {
            if self.kartei_open {
                self.toggle_kartei();
            }
        } else {
            if kartei_reveal {
                self.kartei_reveal();
            }
            if kartei_reveal_all {
                self.kartei_reveal_all();
            }
            if kartei_loesung {
                self.kartei_toggle_loesung();
            }
            if let Some(grade) = kartei_grade {
                self.kartei_review(grade);
            }
            if kartei_skip {
                self.kartei_skip();
            }
            // Browser-Aktionen (Block D).
            if let Some(due_only) = kartei_due_only_set {
                self.kartei_due_only = due_only;
                self.mark_dirty();
            }
            if let Some(set_pick) = kartei_set_pick {
                self.kartei_set_filter = set_pick;
                self.mark_dirty();
            }
            if let Some(picked) = kartei_pick {
                self.kartei_selected = Some(picked);
                self.mark_dirty();
            }
            if let Some(card_id) = kartei_learn_one {
                self.kartei_learn_one(&card_id);
            }
            if let Some(set_id) = kartei_learn_set {
                self.kartei_learn_set(&set_id);
            }
            if let Some(card_id) = kartei_edit_pick {
                self.card_dialog_open(Some(card_id.as_str()));
            }
            if let Some(card_id) = kartei_delete_pick {
                self.kartei_delete(&card_id);
            }
            if let Some(card_id) = kartei_suspend_pick {
                self.kartei_suspend(&card_id);
            }
            if let Some(card_id) = kartei_release_pick {
                self.kartei_release(&card_id);
            }
            if kartei_browser_refresh {
                self.refresh_kartei_browser();
                self.mark_dirty();
            }
        }
        // Workspace-Wechsel per Raum-Button erst nach dem Pass: er braucht
        // `&mut self` (Kamera persistieren, Szene/Sitzung neu aufbauen).
        if let Some(name) = ws_picked {
            match self.switch_workspace(&name) {
                Ok(()) => {
                    self.status = Some(format!(
                        "Raum {name} geladen — Kamera der alten View persistiert"
                    ));
                }
                Err(err) => {
                    self.status = Some(format!("Raumwechsel nach {name} fehlgeschlagen: {err}"));
                }
            }
            self.mark_dirty();
        }
        // Menue-Leiste: alle Flags laufen ueber die bestehenden Methoden —
        // dieselben Wege wie Tasten und Steno-Chords, keine zweite Fachlogik.
        if menu_run {
            let line = self.menu_command.clone();
            self.menu_command.clear();
            self.execute_menu_command(&line);
        }
        if let Some(prefill) = menu_prefill {
            self.begin_command_prefilled(&prefill);
        }
        if menu_begin_command {
            self.begin_command();
        }
        if menu_begin_search {
            self.begin_search();
        }
        if menu_search_next {
            self.command_next();
        }
        if menu_search_prev {
            self.search_prev();
        }
        if let Some(dir) = menu_navigate {
            self.navigate_in_direction(dir);
        }
        if let Some(dir) = menu_fly {
            self.fly_in_direction(dir);
        }
        if let Some(dir) = menu_hop {
            self.hop_in_direction(dir);
        }
        if let Some(dir) = menu_spawn_dir {
            self.spawn_in_direction(dir);
        }
        if let Some(dir) = menu_move_dir {
            self.move_focused_in_direction(dir);
        }
        if let Some(dir) = menu_move_dir_big {
            // Wie der Steno-Pfad (`Command::MoveDir` mit `big`): drei Schritte.
            for _ in 0..3 {
                if self.focused_rank().is_none() {
                    break;
                }
                self.move_focused_in_direction(dir);
            }
        }
        if menu_edit_focused {
            // Wie der Steno-Pfad (`Command::Edit`): nur die fokussierte Note.
            match self.focused_rank() {
                Some(rank) => self.begin_edit(rank),
                None => {
                    self.status = Some("Edit: keine fokussierte Note".to_string());
                    self.mark_dirty();
                }
            }
        }
        if menu_wider {
            self.resize_focused_width(NAV_WIDTH_STEP);
        }
        if menu_narrower {
            self.resize_focused_width(-NAV_WIDTH_STEP);
        }
        if let Some(role) = menu_set_role {
            // Derselbe Weg wie der Rollen-Chord; das Label nennt den wahren
            // Ausloeser statt eines erfundenen Chords.
            self.chord_set_role(&role, "Menue");
        }
        if let Some(predicate) = menu_connect {
            // Derselbe Weg wie der Kanten-Chord (Auswahl stellt die Endpunkte).
            self.chord_connect(&predicate, "Menue");
        }
        if menu_chain {
            self.chain_selection();
        }
        if menu_delete {
            self.delete_selection();
        }
        if menu_delete_relation {
            self.delete_relation_between_selection();
        }
        if menu_undo {
            self.undo_last();
        }
        if menu_redo {
            self.redo_last();
        }
        if menu_select_all {
            self.select_all();
        }
        if menu_clear_selection {
            self.clear_selection();
        }
        if menu_fit {
            self.fit_all();
        }
        if menu_reset_camera {
            self.reset_camera();
        }
        if menu_link_dialog {
            self.begin_command_prefilled("link ");
        }
        if menu_move_to_dialog {
            self.begin_command_prefilled("move-to ");
        }
        if menu_new_room {
            self.command_new_room("");
        }
        if let Some(name) = menu_ws_switch {
            match self.switch_workspace(&name) {
                Ok(()) => {
                    self.status = Some(format!(
                        "Raum {name} geladen — Kamera der alten View persistiert"
                    ));
                }
                Err(err) => {
                    self.status = Some(format!("Raumwechsel nach {name} fehlgeschlagen: {err}"));
                }
            }
            self.mark_dirty();
        }
        if let Some(arg) = menu_workflow {
            self.command_workflow(&arg);
        }
        if menu_kartei_toggle {
            self.toggle_kartei();
        }
        if menu_card_create {
            self.card_dialog_open(None);
        }
        if let Some(slot) = menu_save_bookmark {
            self.save_bookmark(slot);
        }
        if let Some(slot) = menu_restore_bookmark {
            self.restore_bookmark(slot);
        }
    }

}

impl ApplicationHandler<InputWake> for App {
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if Some(window_id) != self.window.as_ref().map(|window| window.id()) {
            return;
        }

        // egui zuerst: der Editor-Overlay ist modal und bekommt Tasten,
        // Mausrad und Klicks vor dem Canvas. `RedrawRequested`/`Resized`
        // laufen unabhaengig davon weiter.
        let egui_consumed = self.route_to_egui(&event);
        let is_input = matches!(
            event,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::CursorMoved { .. }
                | WindowEvent::Ime(_)
        );
        // Tasten, die der Karten-Dialog fuer sich beansprucht, laufen unten
        // trotzdem durch [`App::on_key`] (siehe `dialog_owns_keyboard`).
        let is_keyboard = matches!(event, WindowEvent::KeyboardInput { .. });

        if egui_consumed && is_input && !self.dialog_owns_keyboard(is_keyboard) {
            // egui hat das Ereignis angenommen: die Wirkung entsteht erst im
            // naechsten Pass. Ohne diesen Anstoss bliebe sie unsichtbar.
            self.mark_dirty();
            return;
        }

        match event {
            WindowEvent::CloseRequested => {
                self.shutdown();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
                self.mark_dirty();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let (Some(renderer), Some(window)) =
                    (self.renderer.as_mut(), self.window.as_ref())
                {
                    let size = window.inner_size();
                    renderer.resize(size.width, size.height);
                }
                self.mark_dirty();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            // Nach verdecktem Fenster (Frame uebersprungen) ist das der Weckruf
            // fuer einen frischen Frame — kein Dauerlauf im Hintergrund.
            WindowEvent::Occluded(false) => self.mark_dirty(),
            WindowEvent::Focused(true) => self.mark_dirty(),
            // A release can be delivered outside the window. Cancel any
            // gesture here so Pan/Drag/Lasso cannot remain latched.
            WindowEvent::Focused(false) => {
                self.panning = false;
                self.cancel_drag();
                self.edit_commit();
            }
            // IME und Zeicheneingabe des Editors laufen ueber egui: der
            // Editor-Overlay bekommt die Ereignisse vor dem Canvas.
            WindowEvent::CursorMoved { position, .. } => self.on_cursor_moved(position),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => self.on_left_press(),
                (MouseButton::Left, ElementState::Released) => self.on_left_release(),
                // Mittelklick-Pan (wie im Vorbild): ziehen
                // verschiebt die Kamera, ohne die Auswahl anzufassen. Der linke
                // Weg (Ziehen auf freier Flaeche) bleibt daneben bestehen.
                (MouseButton::Middle, ElementState::Pressed) => self.begin_middle_pan(),
                (MouseButton::Middle, ElementState::Released) => self.on_left_release(),
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::KeyboardInput { event, .. } => self.on_key(event_loop, event),
            // Drag&Drop: eine abgelegte Bilddatei importieren. Der Guard oben
            // greift hier nicht (`DroppedFile` ist kein `is_input`, und
            // egui-winit nimmt den Drop nur in sein Roh-Input auf) — der Drop
            // laeuft also genau einmal.
            WindowEvent::DroppedFile(path) => self.import_dropped_file(path),
            _ => {}
        }
    }

    /// Weckruf des inputd-Leserthreads.
    ///
    /// Das Token traegt nichts: die Nachrichten holt
    /// [`App::handle_input_event`] aus dem Kanal. Der Proxy wird nur von
    /// unserem Thread benutzt, deshalb genuegt hier das Leeren.
    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: InputWake) {
        self.handle_input_event();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let Some(source) = self.source.take() else {
            return;
        };

        let attributes = Window::default_attributes()
            .with_title(format!("thoughtloom-render — {}", self.label))
            .with_inner_size(LogicalSize::new(WINDOW_W, WINDOW_H));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.fail(format!("Fenster konnte nicht erzeugt werden: {err}"));
                event_loop.exit();
                return;
            }
        };

        let mut renderer = match Renderer::new(window.clone(), event_loop.owned_display_handle()) {
            Ok(renderer) => renderer,
            Err(err) => {
                self.fail(format!("GPU-Aufbau fehlgeschlagen: {err}"));
                event_loop.exit();
                return;
            }
        };

        // egui-State fuer das Overlay. Argumentreihenfolge laut
        // egui-winit 0.36: (ctx, viewport, display_target,
        // native_pixels_per_point, theme, max_texture_side).
        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            None,
            Some(renderer.device().limits().max_texture_dimension_2d as usize),
        );
        self.egui_state = Some(egui_state);
        renderer.enable_overlay();

        // Farbraum des Zielformats: die Instanzfarben werden einmal passend
        // gebacken, nicht pro Frame gewandelt.
        let (mut scene, provenance) = match source.into_scene(renderer.is_srgb()) {
            Ok(pair) => pair,
            Err(err) => {
                self.fail(format!("Szene konnte nicht geladen werden: {err}"));
                event_loop.exit();
                return;
            }
        };

        if self.overview {
            // Uebersicht: alles einpassen statt der gespeicherten Pose.
            scene.fit(renderer.viewport(), FIT_MARGIN_PX);
        }
        self.home_camera = Some(scene.camera);

        // Interaktionssitzung des Kerns: dieselben Nodes in derselben
        // Zeichenreihenfolge wie die Szene, also dieselben Raenge. Sie
        // sammelt Verschiebungen als `Mutation::MoveObject`; ohne
        // Store-Projektion (synthetische Szene) bleibt sie aus.
        self.session = scene
            .view()
            .map(|view| CanvasSession::from_view(view.clone(), renderer.viewport()));

        // Zettelhoehen aus dem Inhalt: die Projektion kennt nur den
        // Store-Default (`Placement.h = 0`), die Hoehe entsteht beim Laden
        // neu. Danach wird die Startpose bestimmt, damit die Uebersicht die
        // gewachsenen Zettel einschliesst.
        apply_node_heights(&renderer, &mut scene, self.session.as_mut());
        if self.overview {
            scene.fit(renderer.viewport(), FIT_MARGIN_PX);
        }
        self.home_camera = Some(scene.camera);

        let info = renderer.adapter_info();
        let (width, height) = renderer.size();
        eprintln!(
            "thoughtloom-render\n  Szene: {}\n  Quelle: {}\n  GPU: {} [{:?}, {:?}]\n  \
             Format: {:?} (sRGB-Ziel: {})\n  Text: {} · {} Kanten in der View\n  \
             Fenster: {width}x{height}\n  \
             Steuerung: Klick = auswaehlen, Ctrl/Shift+Klick = Mehrfachauswahl, Ctrl+A = alle, \
             Ziehen auf Node = verschieben, Ziehen auf leerer Flaeche = Lasso, Mittelklick-Zug = pan, \
             Rad = zoom, \
             Doppelklick auf Node = Text bearbeiten (Enter = Umbruch, Tab = 4 Leerzeichen, \
             Backspace = loeschen, Ctrl+Enter/Ctrl+S/Fokusverlust = uebernehmen, Esc = verwerfen), \
             F = einpassen, R = zuruecksetzen, Ctrl+F = Suchstand, \
             Entf/Backspace = Auswahl verwerfen (TombstoneObject+DeletePlacement, Writer beim Beenden), \
             Ctrl+D = Kante der zwei Ausgewaehlten loeschen, Ctrl+Z = Undo, \
             Ctrl+K = Kartei-Leiste (Queue, Reveal, Review 1-4), \
             / = Command-Zeile (/spawn [rolle] text = Notiz in der Bildmitte, /help = Befehle), \
             {} · \
             Esc = Zug abbrechen/Auswahl aufheben/Ende",
            self.label,
            provenance.describe(),
            info.name,
            info.backend,
            info.device_type,
            renderer.format(),
            renderer.is_srgb(),
            renderer.font_label(),
            scene.edge_count(),
            NAV_HELP,
        );

        if let Some(session) = &self.input {
            eprintln!("  Eingabe: {}", session.status_line());
        }

        self.scene = Some(scene);
        self.provenance = Some(provenance);
        self.renderer = Some(renderer);
        self.window = Some(window);

        // inputd-Link erst jetzt: erst mit dem Fenster gibt es die X11-ID,
        // die der Daemon zum Erkennen von thoughtloom braucht.
        self.attach_input_now();

        // Raumliste fuer die Workspace-Leiste (Raum-Buttons) und `/workspace`.
        self.refresh_workspace_options();
        // Rhai-Workflows aus dem Store-Verzeichnis (inkl. Default-Seed).
        self.setup_workflows();

        // Startframe.
        self.mark_dirty();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.fatal.is_some() {
            event_loop.exit();
            return;
        }
        // Faelliger egui-Repaint-Wunsch (z. B. Cursor-Blink): genau ein Frame,
        // danach entscheidet das Overlay neu. Ohne das stuende das Overlay
        // bis zur naechsten Eingabe still.
        if let Some(at) = self.repaint_at {
            if Instant::now() >= at {
                self.repaint_at = None;
                self.mark_dirty();
            }
        }
        if self.dirty {
            // Ein Frame steht an. `request_redraw` weckt den Loop auf jeder
            // Plattform selbst (X11/Wayland: Wakeup-Kanal), deshalb genuegt
            // `Wait` — kein `Poll`-Dauerlauf. Mehrere Eingaben im selben
            // Ereignisstapel fallen dabei zu einem Frame zusammen.
            if let Some(window) = &self.window {
                window.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        match self.active_until {
            Some(deadline) if deadline > Instant::now() => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
            _ => {
                // Ruhe: kein Timer, kein Spinning — der Loop schlaeft bis zum
                // naechsten Eingabeereignis.
                self.active_until = None;
                event_loop.set_control_flow(ControlFlow::Wait);
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.shutdown();
    }
}

fn ema(previous: f64, sample: f64, alpha: f64) -> f64 {
    if previous == 0.0 {
        sample
    } else {
        previous + (sample - previous) * alpha
    }
}

/// Kurzform einer Objekt-ID fuer Statuszeilen (uuid4: die ersten acht Zeichen).
fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Kurzform eines Zettel-Inhalts fuer die Dialog-Liste: eine Zeile, auf 32
/// Zeichen begrenzt, Zeilenumbrueche durch Leerzeichen ersetzt.
fn dialog_label(content: &str) -> String {
    let flat: String = content
        .chars()
        .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
        .collect();
    let trimmed = flat.trim();
    let mut out: String = trimmed.chars().take(32).collect();
    if trimmed.chars().count() > 32 {
        out.push('…');
    }
    if out.is_empty() {
        out.push_str("(leerer Zettel)");
    }
    out
}

/// Loesungstext des Dialogs als `Option`: leerer Text wird `None` (keine
/// Loesung — dann gibt es nur das Aufdecken), Whitespace am Rand faellt weg.
fn loesung_text(dialog: &CardDialog) -> Option<&str> {
    let trimmed = dialog.loesung.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Naechster/voriger Zeiger in einem Ring der Laenge `len` (`len = 0` gibt 0
/// zurueck; der Aufrufer prueft die leere Liste selbst). Reine Rechnung, damit
/// der Treffer-Zyklus ohne GPU testbar bleibt.
fn cycle_index(len: usize, pos: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let pos = pos % len;
    if forward {
        (pos + 1) % len
    } else {
        (pos + len - 1) % len
    }
}

#[cfg(test)]
mod nav_tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    fn canvas_node(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement { x, y, w: 0.0, h: 0.0, z: 0, ord: x, collapsed: false };
        let rect = Rect::new(x, y, NOTE_W_DEFAULT, NOTE_H_DEFAULT);
        CanvasNode { node, placement, rect }
    }

    fn test_view() -> CanvasView {
        CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![
                canvas_node("center", 0.0, 0.0),
                canvas_node("east", 1000.0, 0.0),
                canvas_node("west", -1000.0, 0.0),
                canvas_node("south", 0.0, 1000.0),
                canvas_node("north", 0.0, -1000.0),
                canvas_node("south-east", 1000.0, 1000.0),
            ],
            edges: vec![],
        }
    }

    #[test]
    fn pfeil_richtungen_nur_kardinal() {
        assert_eq!(arrow_direction(KeyCode::ArrowUp), Some((0, -1)));
        assert_eq!(arrow_direction(KeyCode::ArrowDown), Some((0, 1)));
        assert_eq!(arrow_direction(KeyCode::ArrowLeft), Some((-1, 0)));
        assert_eq!(arrow_direction(KeyCode::ArrowRight), Some((1, 0)));
        assert_eq!(arrow_direction(KeyCode::Numpad8), None);
        assert_eq!(arrow_direction(KeyCode::KeyA), None);
    }

    #[test]
    fn sektor_trifft_achse_lehnt_diagonale_und_hinten_ab() {
        assert!(in_direction_sector(10.0, 0.0, (1, 0)));
        assert!(!in_direction_sector(-10.0, 0.0, (1, 0)), "hinten faellt weg");
        assert!(!in_direction_sector(0.0, 0.0, (1, 0)), "nullvektor faellt weg");
        assert!(!in_direction_sector(0.0, 10.0, (1, 0)), "90 Grad ist ausserhalb");
        assert!(!in_direction_sector(10.0, 10.0, (1, 0)), "45 Grad ist ausserhalb des 45-Grad-Sektors");
        assert!(in_direction_sector(10.0, 2.0, (1, 0)), "ca. 11 Grad ist drin");
        assert!(!in_direction_sector(10.0, 5.0, (1, 0)), "ca. 26 Grad ist draussen");
        assert!(in_direction_sector(10.0, 10.0, (1, 1)), "diagonale trifft diagonal");
        assert!(!in_direction_sector(10.0, 0.0, (1, 1)), "ost ist nicht suedost");
        assert!(!in_direction_sector(-10.0, -10.0, (1, 1)), "gegenueber faellt weg");
    }

    #[test]
    fn naechster_im_sektor_mit_stabilem_gleichstand() {
        let origin = (0.0, 0.0);
        let candidates = vec![(5usize, 100.0, 0.0), (2usize, 200.0, 0.0), (7usize, -100.0, 0.0)];
        assert_eq!(nearest_in_direction(origin, (1, 0), &candidates), Some(5));
        assert_eq!(nearest_in_direction(origin, (-1, 0), &candidates), Some(7));
        assert_eq!(nearest_in_direction(origin, (0, 1), &candidates), None);
        // Gleichstand: kleinerer Rang gewinnt deterministisch.
        let tied = vec![(4usize, 100.0, 0.0), (1usize, 100.0, 0.0)];
        assert_eq!(nearest_in_direction(origin, (1, 0), &tied), Some(1));
    }

    #[test]
    fn filter_und_verdeckung_schliessen_kandidaten_aus() {
        let view = test_view();
        let mut scene = Scene::from_canvas_view(&view, true);
        // Osten filtern: nur statement bleibt, alle sichtbar (alle statement).
        assert_eq!(scene.filter_visible_count(), 6);
        let mut roles = HashSet::new();
        roles.insert(Role::Question);
        scene.set_role_filter(Some(roles));
        assert_eq!(scene.filter_visible_count(), 0, "alle statement fallen weg");
        scene.clear_filters();
        // Kartei-Verdeckung: Osten verdeckt.
        scene.set_hidden_mode(1, 2.0);
        let app_candidates = {
            let mut out = Vec::new();
            for rank in 0..scene.len() {
                if Some(rank) == Some(0) { continue; }
                if !scene.is_filter_visible(rank) { continue; }
                if scene.hidden_mode(rank) > 0.5 { continue; }
                let instance = &scene.instances[rank];
                out.push((rank, instance.min[0] as f64 + instance.size[0] as f64 * 0.5, instance.min[1] as f64 + instance.size[1] as f64 * 0.5));
            }
            out
        };
        assert!(!app_candidates.iter().any(|(r, _, _)| *r == 1), "verdeckter Osten nicht navigierbar");
        assert!(app_candidates.iter().any(|(r, _, _)| *r == 2));
        // Mitte -> Osten waere Rang 1, faellt verdeckt weg; Suedost liegt
        // 45 Grad daneben und damit ausserhalb des 45-Grad-Sektors.
        let origin = (190.0, 42.0);
        assert_eq!(nearest_in_direction(origin, (1, 0), &app_candidates), None);
    }

    #[test]
    fn setzen_der_nodebreite_folgt_instanz_und_projektion() {
        let view = test_view();
        let mut scene = Scene::from_canvas_view(&view, true);
        let before = scene.instances[0].size[0];
        assert!(scene.set_node_width(0, before + 40.0));
        assert_eq!(scene.instances[0].size[0], before + 40.0);
        let node = &scene.view().unwrap().nodes[0];
        assert_eq!(node.rect.w as f32, before + 40.0);
        assert_eq!(node.placement.w as f32, before + 40.0);
        assert!(!scene.set_node_width(99, 500.0));
        assert!(!scene.set_node_width(0, f32::NAN));
    }

    #[test]
    fn hex_snap_runde_und_freie_zelle() {
        let pitch = (420.0, 124.0);
        // Runde: Zelle -> Ursprung -> Zelle stabil.
        for (col, row) in [(0, 0), (3, 1), (-2, -3), (5, 2)] {
            let top = hex_origin(col, row, pitch);
            assert_eq!(hex_cell(top, pitch), (col, row));
            // Ungerade Reihen sind um eine halbe Zelle versetzt.
            let expected_x = col as f64 * pitch.0 + (row.abs() % 2) as f64 * pitch.0 * 0.5;
            assert_eq!(top.x, expected_x);
            assert_eq!(top.y, row as f64 * pitch.1);
        }
        // Freie Wunschzelle bleibt.
        let ideal = Point::new(420.0, 0.0);
        let top = free_hex_cell(ideal, (1, 0), pitch, &[]);
        assert_eq!((top.x, top.y), (hex_origin(1, 0, pitch).x, 0.0));
        // Belegte Wunschzelle weicht in Wunschrichtung aus (deterministisch).
        let occupied = vec![(630.0, 62.0)];
        let top = free_hex_cell(ideal, (1, 0), pitch, &occupied);
        assert!(top.x > 420.0, "weicht nach Osten aus, war {}", top.x);
        let again = free_hex_cell(ideal, (1, 0), pitch, &occupied);
        assert_eq!((top.x, top.y), (again.x, again.y));
    }

    #[test]
    fn spawn_und_move_koordinaten_sind_ein_zettelschritt() {
        let rect = Rect::new(0.0, 0.0, NOTE_W_DEFAULT, NOTE_H_DEFAULT);
        let east = step_top_left(rect, (1, 0));
        assert_eq!(east, Point::new(NOTE_W_DEFAULT + NAV_STEP_GAP, 0.0));
        let south = step_top_left(rect, (0, 1));
        assert_eq!(south, Point::new(0.0, NOTE_H_DEFAULT + NAV_STEP_GAP));
        let north_west = step_top_left(rect, (-1, -1));
        assert_eq!(north_west, Point::new(-(NOTE_W_DEFAULT + NAV_STEP_GAP), -(NOTE_H_DEFAULT + NAV_STEP_GAP)));
        let south_east = step_top_left(rect, (1, 1));
        assert_eq!(south_east, Point::new(NOTE_W_DEFAULT + NAV_STEP_GAP, NOTE_H_DEFAULT + NAV_STEP_GAP));
    }

    /// Grade-Tasten (Block B): nur `1`-`4` sind Grade — Ziffern ohne Grade
    /// (Numpad, `0`, `5`+) bleiben Text und duerfen die Review nicht feuern.
    #[test]
    fn grade_tasten_sind_nur_eins_bis_vier() {
        assert_eq!(kartei_grade_from_key(KeyCode::Digit1), Some(1));
        assert_eq!(kartei_grade_from_key(KeyCode::Digit2), Some(2));
        assert_eq!(kartei_grade_from_key(KeyCode::Digit3), Some(3));
        assert_eq!(kartei_grade_from_key(KeyCode::Digit4), Some(4));
        for code in [
            KeyCode::Digit0,
            KeyCode::Digit5,
            KeyCode::Digit9,
            KeyCode::Numpad1,
            KeyCode::Numpad4,
            KeyCode::KeyL,
        ] {
            assert_eq!(kartei_grade_from_key(code), None, "{code:?} ist kein Grade");
        }
    }
}

#[cfg(test)]
mod fly_hop_tests {
    use super::*;
    use std::collections::HashMap;
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    fn canvas_node(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement { x, y, w: 0.0, h: 0.0, z: 0, ord: x, collapsed: false };
        let rect = Rect::new(x, y, NOTE_W_DEFAULT, NOTE_H_DEFAULT);
        CanvasNode { node, placement, rect }
    }

    /// Fuenf Noten als Kreuz: von der Mitte aus liegt je eine Note im Nord-,
    /// Sued-, Ost- und Westsektor — Nordost ist bewusst leer (No-op-Fall).
    fn kreuz_view() -> CanvasView {
        CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![
                canvas_node("mitte", 0.0, 0.0),
                canvas_node("ost", 1000.0, 0.0),
                canvas_node("west", -1000.0, 0.0),
                canvas_node("sued", 0.0, 1000.0),
                canvas_node("nord", 0.0, -1000.0),
            ],
            edges: vec![],
        }
    }

    fn app_mit_kreuz() -> App {
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.scene = Some(Scene::from_canvas_view(&kreuz_view(), false));
        app
    }

    fn status_of(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    /// Zettelmitte aus der Platzierung — dieselbe Rechnung wie `Instance::for_role`
    /// (obere linke Ecke plus halbe Zettelgroesse), unabhaengig vom Code unter Test.
    fn mitte(x: f64, y: f64) -> Point {
        Point::new(x + NOTE_W_DEFAULT * 0.5, y + NOTE_H_DEFAULT * 0.5)
    }

    fn kamera(app: &App) -> Point {
        app.scene.as_ref().unwrap().camera.center
    }

    /// Der Chord-Weg des Daemons: rohe Tasten durch den Dispatcher, das
    /// Kommando durch die App — genau der Draht, den `lapwing-desktop` schickt.
    fn chord(app: &mut App, keys: &[&str]) {
        let keys: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
        let command = chord_dispatcher::dispatch_stroke(&keys).expect("Chord ist belegt");
        let chord = chord_dispatcher::normalize_chord(&keys);
        app.apply_chord_command(command, &chord);
    }

    /// Akzeptanz-Chord `-F+K-` als Draht-Tasten, Fokus auf der Mitte.
    fn fokus_mitte(app: &mut App) {
        app.scene.as_mut().unwrap().select_only(0);
    }

    #[test]
    fn out_cubic_ist_weich_und_geklemmt() {
        assert_eq!(out_cubic(0.0), 0.0);
        assert_eq!(out_cubic(1.0), 1.0);
        assert_eq!(out_cubic(0.5), 0.875, "OutCubic ist nach der Haelfte weiter als linear");
        assert_eq!(out_cubic(-1.0), 0.0, "negatives t klemmt auf den Start");
        assert_eq!(out_cubic(2.0), 1.0, "t > 1 klemmt aufs Ziel");
    }

    #[test]
    fn hop_setzt_die_kamera_sofort_aufs_ziel() {
        let mut app = app_mit_kreuz();
        fokus_mitte(&mut app);
        chord(&mut app, &["#", "K-"]);
        assert_eq!(kamera(&app), mitte(0.0, -1000.0), "Kamera sitzt auf der Nord-Note");
        assert!(app.fly.is_none(), "Hop gleitet nicht");
        assert!(status_of(&app).contains("Hop"), "Status war {:?}", status_of(&app));
    }

    #[test]
    fn fly_gleitet_ueber_die_frames_aufs_ziel() {
        let mut app = app_mit_kreuz();
        fokus_mitte(&mut app);
        let start = kamera(&app);
        // Akzeptanz-Chord `-F+K-` (Draht-Reihenfolge) — Gleiten nach Norden.
        chord(&mut app, &["-F", "K-"]);
        assert_eq!(kamera(&app), start, "der Chord setzt die Kamera noch nicht um");
        assert!(app.fly.is_some(), "das Gleiten laeuft");
        assert!(status_of(&app).contains("Fly"), "Status war {:?}", status_of(&app));

        // Die halbe Gleitdauer: deutlich unterwegs, aber noch nicht am Ziel.
        if let Some(anim) = app.fly.as_mut() {
            anim.started = Instant::now() - Duration::from_secs_f64(FLY_DURATION_S / 2.0);
        }
        app.advance_fly();
        let unterwegs = kamera(&app);
        assert_ne!(unterwegs, start, "der Frame hat die Kamera bewegt");
        assert_ne!(unterwegs, mitte(0.0, -1000.0), "noch nicht am Ziel");
        assert!(app.fly.is_some(), "das Gleiten laeuft noch");

        // Nach Ablauf der Dauer sitzt sie genau auf dem Ziel und haelt an.
        if let Some(anim) = app.fly.as_mut() {
            anim.started = Instant::now() - Duration::from_secs(1);
        }
        app.advance_fly();
        assert_eq!(kamera(&app), mitte(0.0, -1000.0), "Ziel exakt getroffen");
        assert!(app.fly.is_none(), "das Gleiten ist beendet");
    }

    #[test]
    fn hop_beendet_ein_laufendes_gleiten() {
        let mut app = app_mit_kreuz();
        fokus_mitte(&mut app);
        chord(&mut app, &["-F", "K-"]);
        assert!(app.fly.is_some());
        chord(&mut app, &["#", "H-"]);
        assert!(app.fly.is_none(), "der Sprung beendet das Gleiten");
        assert_eq!(kamera(&app), mitte(0.0, 1000.0), "Kamera sitzt auf der Sued-Note");
    }

    #[test]
    fn fremde_kamera_bewegung_beendet_das_gleiten() {
        // Pan, Zoom, Fit und Spruenge fassen die Kamera direkt an. Ein
        // laufendes Gleiten darf sie nicht zurueckziehen — es endet.
        let mut app = app_mit_kreuz();
        fokus_mitte(&mut app);
        chord(&mut app, &["-F", "K-"]);
        let woanders = Point::new(-500.0, -500.0);
        app.scene.as_mut().unwrap().camera.center = woanders;
        app.advance_fly();
        assert!(app.fly.is_none(), "das Gleiten ist abgeloest");
        assert_eq!(kamera(&app), woanders, "die Kamera bleibt, wo der andere Weg sie setzte");
    }

    #[test]
    fn ohne_note_in_der_richtung_bleibt_es_beim_no_op() {
        let mut app = app_mit_kreuz();
        // Fokus auf die Nord-Note: von dort liegt nichts mehr noerdlich
        // (Mitte, Ost und West sind Sued bzw. quer).
        app.scene.as_mut().unwrap().select_only(4);
        let start = kamera(&app);
        chord(&mut app, &["-F", "K-"]);
        assert!(app.fly.is_none(), "kein Gleiten ohne Ziel");
        assert_eq!(kamera(&app), start, "die Kamera bleibt stehen");
        assert!(
            status_of(&app).contains("keine Note"),
            "Status war {:?}",
            status_of(&app)
        );
    }

    #[test]
    fn ohne_fokus_startet_die_bewegung_an_der_kameramitte() {
        let mut app = app_mit_kreuz();
        assert!(app.focused_rank().is_none(), "keine Auswahl");
        assert_eq!(kamera(&app), Point::new(0.0, 0.0));
        chord(&mut app, &["#", "K-"]);
        assert_eq!(kamera(&app), mitte(0.0, -1000.0));
    }
}

#[cfg(test)]
mod titel_vertrag_tests {
    use super::{TITLE_MARK_COMMAND, TITLE_MARK_EDITOR, TITLE_MARK_SEARCH};

    /// Die Marker muessen **woertlich** zu `lapwing-desktop` passen.
    ///
    /// Der Daemon sucht per `in`-Test nach genau diesen drei
    /// Zeichenketten und schaltet dann von Chords auf Text (KB-13). Wird
    /// hier etwas umbenannt, faellt es nur auf, wenn diese Erwartung
    /// mitgezogen wird — sonst tippt der User im Editor Chords statt Text,
    /// und das ohne Fehlermeldung.
    #[test]
    fn lapwing_marker_stimmen_woertlich() {
        // Bewusst als Literale wiederholt (statt die Konstanten zu
        // vergleichen): der Test soll die *fremde* Erwartung festhalten,
        // nicht die eigene Definition spiegeln.
        assert_eq!(TITLE_MARK_EDITOR, " · Editor");
        assert_eq!(TITLE_MARK_SEARCH, " · Suche");
        assert_eq!(TITLE_MARK_COMMAND, " · Befehl");
    }

    #[test]
    fn marker_sind_eindeutig_unterscheidbar() {
        // Ein gemeinsamer Praefix waere harmlos, aber ein Marker, der in
        // einem anderen enthalten ist ("· Su" in "· Suche"), wuerde eine
        // falsche Modal-Auflösung erlauben.
        let alle = [TITLE_MARK_EDITOR, TITLE_MARK_SEARCH, TITLE_MARK_COMMAND];
        for (i, a) in alle.iter().enumerate() {
            for (j, b) in alle.iter().enumerate() {
                assert_eq!(i == j, a == b, "{a:?} und {b:?} nicht trennscharf");
            }
        }
    }
}

/// Treffer-Zyklus der Suche (`F3`/`Shift+F3`): reine Index-Logik plus der
/// sichtbare Griff (Auswahl und Kamera je Treffer). Beides ohne GPU — das
/// Fenster ist im Test `None`, [`App::mark_dirty`] laeuft dann ohne Redraw.
#[cfg(test)]
mod search_zyklus_tests {
    use super::*;
    use std::collections::HashMap;
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    fn canvas_node(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement { x, y, w: 0.0, h: 0.0, z: 0, ord: x, collapsed: false };
        let rect = Rect::new(x, y, NOTE_W_DEFAULT, NOTE_H_DEFAULT);
        CanvasNode { node, placement, rect }
    }

    /// Drei Treffer (Raenge 0/1/2) plus eine Node ausserhalb der Liste.
    fn test_view(zoom: f64) -> CanvasView {
        let camera = Camera::new(Point::ZERO, zoom);
        CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera,
            nodes: vec![
                canvas_node("treffer-a", 0.0, 0.0),
                canvas_node("treffer-b", 1000.0, 0.0),
                canvas_node("treffer-c", 0.0, 1000.0),
                canvas_node("kein-treffer", -1000.0, -1000.0),
            ],
            edges: vec![],
        }
    }

    fn app_with(view: &CanvasView) -> App {
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.scene = Some(Scene::from_canvas_view(view, false));
        app
    }

    fn status_of(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    fn selected(app: &App) -> Vec<usize> {
        let mut ranks: Vec<usize> = app
            .scene
            .as_ref()
            .unwrap()
            .selection()
            .iter()
            .copied()
            .collect();
        ranks.sort_unstable();
        ranks
    }

    #[test]
    fn zyklus_index_laeuft_vorwaerts_und_wrappt() {
        // Ring der Laenge 3: 0 -> 1 -> 2 -> 0.
        assert_eq!(cycle_index(3, 0, true), 1);
        assert_eq!(cycle_index(3, 1, true), 2);
        assert_eq!(cycle_index(3, 2, true), 0, "das Ende wrappt auf den Anfang");
        // Ein einziger Treffer bleibt bei sich selbst.
        assert_eq!(cycle_index(1, 0, true), 0);
        // Leere Liste ist kein Panikpfad (der Aufrufer prueft sie vorher).
        assert_eq!(cycle_index(0, 0, true), 0);
    }

    #[test]
    fn zyklus_index_laeuft_rueckwaerts_und_wrappt() {
        assert_eq!(cycle_index(3, 0, false), 2, "der Anfang wrappt ans Ende");
        assert_eq!(cycle_index(3, 2, false), 1);
        assert_eq!(cycle_index(3, 1, false), 0);
        assert_eq!(cycle_index(1, 0, false), 0);
        assert_eq!(cycle_index(0, 0, false), 0);
    }

    #[test]
    fn zyklus_vorwaerts_trifft_jeden_treffer_und_kehrt_zurueck() {
        let view = test_view(1.0);
        let mut app = app_with(&view);
        app.search_hits = vec![0, 1, 2];
        app.search_pos = 0;
        for (step, expected) in [(1usize, 1usize), (2, 2), (3, 0)] {
            app.search_next();
            assert_eq!(app.search_pos, expected, "Schritt {step}");
            assert_eq!(selected(&app), vec![expected], "Auswahl folgt dem Treffer");
            assert!(
                status_of(&app).contains(&format!("Treffer {}/3", expected + 1)),
                "Status zeigt n/gesamt, war {:?}",
                status_of(&app)
            );
        }
    }

    #[test]
    fn zyklus_rueckwaerts_trifft_die_gegenrichtung() {
        let view = test_view(1.0);
        let mut app = app_with(&view);
        app.search_hits = vec![0, 1, 2];
        app.search_pos = 0;
        app.search_prev();
        assert_eq!(app.search_pos, 2, "rueckwaerts vom ersten ans Ende");
        assert!(status_of(&app).contains("Treffer 3/3"));
        app.search_prev();
        assert_eq!(app.search_pos, 1);
        assert_eq!(selected(&app), vec![1]);
    }

    #[test]
    fn kamera_landet_auf_jedem_treffer() {
        // Zoom unter der Text-LOD: der Fokus holt die Node lesbar heran.
        let view = test_view(0.25);
        let mut app = app_with(&view);
        let centers: Vec<Point> = (0..3)
            .map(|rank| {
                let instance = &app.scene.as_ref().unwrap().instances[rank];
                Point::new(
                    instance.min[0] as f64 + instance.size[0] as f64 * 0.5,
                    instance.min[1] as f64 + instance.size[1] as f64 * 0.5,
                )
            })
            .collect();
        app.search_hits = vec![0, 1, 2];
        app.search_pos = 0;
        // Der Start ist Rang 0 (wie `run_find`): der erste `search_next` landet
        // auf Rang 1, der zweite auf 2, der dritte auf 0 (wrap).
        for (step, expected_pos) in [(1usize, 1usize), (2, 2), (3, 0)] {
            app.search_next();
            let camera = app.scene.as_ref().unwrap().camera;
            let center = centers[expected_pos];
            assert_eq!(camera.center, center, "Schritt {step}: Treffer {expected_pos} ist zentriert");
            assert_eq!(camera.zoom, EDITOR_ZOOM, "Zoom ueber die Text-LOD geholt");
            assert_eq!(app.search_pos, expected_pos);
        }
    }

    #[test]
    fn ohne_trefferliste_ist_der_sprung_ein_sichtbarer_no_op() {
        let view = test_view(1.0);
        let mut app = app_with(&view);
        assert!(app.search_hits.is_empty());
        app.search_next();
        assert!(status_of(&app).contains("keine Trefferliste"));
        app.search_prev();
        assert!(status_of(&app).contains("keine Trefferliste"));
        assert_eq!(app.search_pos, 0);
    }

    #[test]
    fn stale_raenge_verwerfen_die_liste_statt_falsch_zu_springen() {
        let view = test_view(1.0);
        let mut app = app_with(&view);
        app.search_hits = vec![0, 1, 2];
        // Kleinere Szene (Neuaufbau): Rang 1 und 2 gibt es nicht mehr.
        let smaller = CanvasView {
            nodes: vec![canvas_node("treffer-a", 0.0, 0.0)],
            ..view.clone()
        };
        app.scene = Some(Scene::from_canvas_view(&smaller, false));
        app.search_next();
        assert!(app.search_hits.is_empty(), "stale Liste ist verworfen");
        assert_eq!(app.search_pos, 0);
        assert!(status_of(&app).contains("verworfen"));
    }

    #[test]
    fn clear_search_hits_loescht_liste_und_markierung() {
        let view = test_view(1.0);
        let mut app = app_with(&view);
        app.search_hits = vec![0, 1];
        app.search_pos = 1;
        if let Some(scene) = app.scene.as_mut() {
            scene.set_search_hits(&[0, 1]);
        }
        app.clear_search_hits();
        assert!(app.search_hits.is_empty());
        assert_eq!(app.search_pos, 0);
        assert_eq!(app.scene.as_ref().unwrap().search_hit_count(), 0);
    }

    // ------------------------------------------------ Ende-zu-Ende mit Store

    /// Kleiner Store mit FTS5 (`Schema v6`) — dieselbe Form wie
    /// `media.rs::TempStore`, hier mit Textknoten fuer die Suche.
    struct SuchStore {
        dir: PathBuf,
        path: PathBuf,
    }

    const SUCH_SCHEMA: &str = "
        CREATE TABLE workspaces (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE TABLE objects (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
            content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE attributes (
            object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
            type TEXT NOT NULL, PRIMARY KEY(object_id, key)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE views (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL,
            config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE placements (
            view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL,
            y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL,
            ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(view_id, object_id)
        );
        CREATE TABLE view_edges (
            view_id TEXT NOT NULL, relation_id TEXT NOT NULL, style TEXT NOT NULL,
            PRIMARY KEY(view_id, relation_id)
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    impl SuchStore {
        /// Drei Notizen mit dem Wort "alpha" plus eine ohne.
        fn new() -> SuchStore {
            SuchStore::with_nodes(&[
                ("a", "alpha eins", 0.0, 0.0),
                ("b", "alpha zwei", 1000.0, 0.0),
                ("c", "alpha drei", 0.0, 1000.0),
                ("d", "beta ohne treffer", -1000.0, 0.0),
            ])
        }

        /// Store mit eigenen Notizen `(id, text, x, y)`; Rang ist die
        /// Reihenfolge der Liste (`placements.ord`).
        fn with_nodes(nodes: &[(&str, &str, f64, f64)]) -> SuchStore {
            let dir = std::env::temp_dir().join(format!("thoughtloom-suche-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("store.sqlite3");
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(SUCH_SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO workspaces VALUES('ws', 'Raum', '2026-01-01T00:00:00')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO views VALUES('view-1', 'ws', 'canvas', '{}', '2026-01-01T00:00:00', 0)",
                [],
            )
            .unwrap();
            // Rang = Zeichenreihenfolge (placements.ord).
            for (ord, &(id, text, x, y)) in nodes.iter().enumerate() {
                conn.execute(
                    "INSERT INTO objects VALUES(?1, 'ws', 'note', ?2, \
                     '2026-01-01T00:00:00', '2026-01-01T00:00:00', 0)",
                    rusqlite::params![id, text],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO attributes VALUES(?1, 'role', 'statement', 'text')",
                    rusqlite::params![id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES('view-1', ?1, ?2, ?3, 0, 0, 0, ?4, 0)",
                    rusqlite::params![id, x, y, ord as f64],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, 'ws', ?2)",
                    rusqlite::params![text, id],
                )
                .unwrap();
            }
            drop(conn);
            SuchStore { dir, path }
        }

        /// App auf der Canvas-View dieses Stores (ohne GPU/Fenster).
        fn app(&self) -> App {
            let db = Database::open(&self.path).unwrap();
            let view = db.canvas_view("ws").unwrap();
            let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
            app.scene = Some(Scene::from_canvas_view(&view, false));
            app.provenance = Some(Provenance::Store {
                path: self.path.clone(),
                workspace: "ws".to_string(),
                view_id: Some(view.view_id),
            });
            app
        }
    }

    impl Drop for SuchStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn run_find_merkt_die_ganze_liste_und_der_zyklus_laeuft_durch() {
        let store = SuchStore::new();
        let mut app = store.app();
        assert_eq!(app.scene.as_ref().unwrap().len(), 4, "drei Treffer plus eine ohne");

        app.run_find("alpha");
        assert_eq!(app.search_hits.len(), 3, "alle drei Treffer gemerkt");
        assert_eq!(app.search_pos, 0, "der erste Treffer ist fokussiert");
        assert_eq!(selected(&app), vec![app.search_hits[0]]);
        assert!(
            status_of(&app).contains("Treffer 1/3"),
            "Status zeigt n/gesamt, war {:?}",
            status_of(&app)
        );
        assert_eq!(
            app.scene.as_ref().unwrap().search_hit_count(),
            3,
            "die Szene kennt dieselben Treffer"
        );

        // Zyklisch durch alle drei: 1 -> 2 -> 3 -> wieder 1.
        let first = app.search_hits[0];
        for (step, want_pos) in [(1usize, 1usize), (2, 2), (3, 0)] {
            app.search_next();
            assert_eq!(app.search_pos, want_pos, "Schritt {step}");
            assert_eq!(selected(&app), vec![app.search_hits[want_pos]]);
            assert!(
                status_of(&app).contains(&format!("Treffer {}/3", want_pos + 1)),
                "Schritt {step}: {:?}",
                status_of(&app)
            );
        }
        assert_eq!(app.search_hits[0], first, "die Liste selbst bleibt stabil");

        // Rueckwaerts aus dem Stand 0 (wrap ans Ende).
        app.search_prev();
        assert_eq!(app.search_pos, 2);
        assert_eq!(selected(&app), vec![app.search_hits[2]]);
    }

    #[test]
    fn run_find_ohne_treffer_laesst_die_liste_leer() {
        let store = SuchStore::new();
        let mut app = store.app();
        app.run_find("gibtesnicht");
        assert!(app.search_hits.is_empty());
        assert_eq!(app.search_pos, 0);
        assert_eq!(app.scene.as_ref().unwrap().search_hit_count(), 0);
        // Ein Sprung danach ist ein sichtbarer No-op.
        app.search_next();
        assert!(status_of(&app).contains("keine Trefferliste"));
    }

    #[test]
    fn neue_suche_setzt_den_zyklus_auf_den_ersten_treffer_zurueck() {
        let store = SuchStore::new();
        let mut app = store.app();
        app.run_find("alpha");
        app.search_next();
        app.search_next();
        assert_eq!(app.search_pos, 2);
        app.run_find("alpha");
        assert_eq!(app.search_pos, 0, "neue Suche beginnt wieder beim ersten");
        assert_eq!(selected(&app), vec![app.search_hits[0]]);
        assert!(status_of(&app).contains("Treffer 1/3"));
    }

    /// Abnahme: drei Nodes, `/jump alpha` sucht ohne Dialog und fokussiert die
    /// Node mit "alpha".
    #[test]
    fn jump_fokussiert_den_treffer_ohne_dialog() {
        let store = SuchStore::with_nodes(&[
            ("a", "alpha eins", 0.0, 0.0),
            ("b", "beta zwei", 100.0, 0.0),
            ("c", "gamma drei", 0.0, 100.0),
        ]);
        let mut app = store.app();
        assert_eq!(app.scene.as_ref().unwrap().len(), 3, "drei Nodes");
        app.run_command("/jump alpha");
        assert!(!app.search_active, "/jump oeffnet keinen Suchdialog");
        assert_eq!(app.search_hits.len(), 1, "der eine alpha-Treffer ist gemerkt");
        assert_eq!(app.search_pos, 0);
        let focus = selected(&app);
        assert_eq!(focus.len(), 1, "genau ein Treffer ist ausgewaehlt");
        let content = app
            .scene
            .as_ref()
            .unwrap()
            .node_content(focus[0])
            .unwrap_or_default()
            .to_string();
        assert!(content.contains("alpha"), "fokussiert war {content:?}");
        assert!(status_of(&app).contains("Treffer 1/1"));
    }

    /// Abnahme: zwei Treffer, `/next` zweimal springt 1 -> 2 -> 1 (wrap auf 0).
    #[test]
    fn next_springt_zyklisch_und_wrappt_bei_zwei_treffern() {
        let store = SuchStore::with_nodes(&[
            ("a", "alpha eins", 0.0, 0.0),
            ("b", "alpha zwei", 100.0, 0.0),
        ]);
        let mut app = store.app();
        app.run_command("/jump alpha");
        assert_eq!(app.search_hits.len(), 2, "genau zwei Treffer");
        assert_eq!(app.search_pos, 0);

        app.run_command("/next");
        assert_eq!(app.search_pos, 1, "erster /next springt auf Treffer 2");
        assert_eq!(selected(&app), vec![app.search_hits[1]]);
        assert!(status_of(&app).contains("Treffer 2/2"));

        app.run_command("/next");
        assert_eq!(app.search_pos, 0, "zweiter /next wrappt auf den ersten");
        assert_eq!(selected(&app), vec![app.search_hits[0]]);
        assert!(status_of(&app).contains("Treffer 1/2"));
    }

    /// `/next` ohne vorige Suche ist eine sichtbare Meldung; nach verworfenen
    /// Raengen wiederholt es die letzte Anfrage (Szenen-Neuaufbau).
    #[test]
    fn next_ohne_liste_wiederholt_die_letzte_anfrage() {
        let store = SuchStore::new();
        let mut app = store.app();
        app.run_command("/next");
        assert!(status_of(&app).contains("ohne vorige Suche"));

        app.run_command("/jump alpha");
        app.clear_search_hits();
        assert!(app.search_hits.is_empty());
        app.run_command("/next");
        assert_eq!(app.search_hits.len(), 3, "letzte Anfrage erneut gesucht");
        assert_eq!(app.search_pos, 0, "und beim ersten Treffer gelandet");
        assert!(status_of(&app).contains("Treffer 1/3"));
    }
}

/// Drag&Drop-Import: `WindowEvent::DroppedFile` bis in den Store. Ohne
/// GPU/Fenster wie `search_zyklus_tests`, aber mit echtem `StoreWriter` und
/// einer Sitzung — der Drop muss den ganzen Weg pruefen (Datei kopieren,
/// `kind=image`-Objekt plus Platzierung, Sitzung nachladen, Status).
#[cfg(test)]
mod media_import_tests {
    use super::*;

    /// Schema v6 wie im Store (nur so viel, wie der Import liest/schreibt).
    const SCHEMA: &str = "
        CREATE TABLE workspaces (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE TABLE objects (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
            content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE attributes (
            object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
            type TEXT NOT NULL, PRIMARY KEY(object_id, key)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE views (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL,
            config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE placements (
            view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL,
            y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL,
            ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(view_id, object_id)
        );
        CREATE TABLE view_edges (
            view_id TEXT NOT NULL, relation_id TEXT NOT NULL, style TEXT NOT NULL,
            PRIMARY KEY(view_id, relation_id)
        );
        CREATE TABLE events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL,
            action TEXT NOT NULL, payload TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    /// 1x1-PNG (roter Pixel): gueltiger Kopf fuer `media::looks_like_image`.
    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x00, 0x03, 0x00, 0x01, 0x00, 0x05, 0xFE, 0xD4, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    struct DropStore {
        dir: PathBuf,
        path: PathBuf,
    }

    impl DropStore {
        fn new() -> DropStore {
            let dir = std::env::temp_dir().join(format!("thoughtloom-drop-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("store.sqlite3");
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO workspaces VALUES('ws', 'Raum', '2026-01-01T00:00:00')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO views VALUES('view-1', 'ws', 'canvas', '{}', '2026-01-01T00:00:00', 0)",
                [],
            )
            .unwrap();
            drop(conn);
            DropStore { dir, path }
        }

        /// App mit Szene, Sitzung und Store-Provenienz (wie beim Start).
        fn app(&self) -> App {
            let db = Database::open(&self.path).unwrap();
            let view = db.canvas_view("ws").unwrap();
            let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
            app.scene = Some(Scene::from_canvas_view(&view, false));
            app.session = Some(CanvasSession::from_view(
                view.clone(),
                Viewport::new(1600.0, 1000.0),
            ));
            app.provenance = Some(Provenance::Store {
                path: self.path.clone(),
                workspace: "ws".to_string(),
                view_id: Some(view.view_id),
            });
            app
        }

        /// Bilddatei neben dem Store (Quelle des Drops).
        fn png(&self) -> PathBuf {
            let src = self.dir.join("bild.png");
            std::fs::write(&src, TINY_PNG).unwrap();
            src
        }
    }

    impl Drop for DropStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn status_of(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    /// Abnahme: der Drop legt `kind=image` mit `media`/`media_path` an,
    /// kopiert die Datei unter `media/<sha256>.png` und zeigt die Node sofort.
    #[test]
    fn dropped_file_importiert_bild_in_den_store() {
        let store = DropStore::new();
        let mut app = store.app();
        let before = app.scene.as_ref().unwrap().len();

        app.import_dropped_file(store.png());

        assert!(
            status_of(&app).contains("importiert: bild.png"),
            "Status war {:?}",
            status_of(&app)
        );
        assert_eq!(
            app.scene.as_ref().unwrap().len(),
            before + 1,
            "die importierte Node steht sofort in der Szene"
        );

        let db = Database::open(&store.path).unwrap();
        let view = db.canvas_view("ws").unwrap();
        assert_eq!(view.nodes.len(), 1, "genau die importierte Node");
        let node = &view.nodes[0].node;
        assert_eq!(node.kind.as_str(), "image");
        assert_eq!(node.content, "bild.png");
        let rel = node
            .attr(crate::media::MEDIA_ATTR)
            .expect("Attribut media fehlt")
            .to_string();
        assert_eq!(node.attr(crate::media::MEDIA_PATH_ATTR), Some(rel.as_str()));
        assert!(
            rel.starts_with("media/") && rel.ends_with(".png"),
            "Referenz war {rel}"
        );
        let abs = store.dir.join(&rel);
        assert!(abs.is_file(), "Mediendatei fehlt: {}", abs.display());
        assert_eq!(std::fs::read(&abs).unwrap(), TINY_PNG);
        // Platzierung: Bildmitte der Kamera, Standardbox davor.
        let placement = view.nodes[0].placement;
        let center = app.scene.as_ref().unwrap().camera.center;
        assert_eq!(placement.x, center.x - NOTE_W_DEFAULT * 0.5);
        assert_eq!(placement.y, center.y - NOTE_H_DEFAULT * 0.5);
    }

    /// Ohne Store (synthetische Szene) gibt es keine Mutation, nur Status.
    #[test]
    fn dropped_file_ohne_store_bleibt_status() {
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.import_dropped_file(PathBuf::from("/tmp/gibtsnicht.png"));
        assert!(
            status_of(&app).contains("synthetische Szene"),
            "Status war {:?}",
            status_of(&app)
        );
    }

    /// Fremdes Format und falscher Kopf bleiben Fehler ohne Store-Zeile.
    #[test]
    fn dropped_file_weist_fremdformat_ab() {
        let store = DropStore::new();
        let mut app = store.app();
        let txt = store.dir.join("notiz.txt");
        std::fs::write(&txt, b"kein bild").unwrap();
        app.import_dropped_file(txt);
        assert!(
            status_of(&app).contains("Import fehlgeschlagen"),
            "Status war {:?}",
            status_of(&app)
        );
        let fake = store.dir.join("fake.png");
        std::fs::write(&fake, vec![0u8; 64]).unwrap();
        app.import_dropped_file(fake);
        assert!(status_of(&app).contains("Import fehlgeschlagen"));
        let db = Database::open(&store.path).unwrap();
        assert!(
            db.canvas_view("ws").unwrap().nodes.is_empty(),
            "es darf keine Node entstanden sein"
        );
    }
}

/// Raum-Umzug der Command-Zeile: `/move-to <raum>` vom Befehl bis in den
/// Store. Ohne GPU/Fenster wie `search_zyklus_tests`, aber mit echtem
/// `StoreWriter` — der Umzug muss den ganzen Weg pruefen (Sitzung,
/// Persistenz, Projektion im Zielraum, Undo).
#[cfg(test)]
mod move_to_tests {
    use super::*;
    use crate::chord_dispatcher::parse_line;

    /// Schema v6 wie im Store (ohne Indizes — fuer den Umzug ohne
    /// Belang), inkl. `events` fuer die Event-Pruefung.
    const SCHEMA: &str = "
        CREATE TABLE workspaces (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE TABLE objects (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
            content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE attributes (
            object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
            type TEXT NOT NULL, PRIMARY KEY(object_id, key)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE views (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL,
            config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE placements (
            view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL,
            y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL,
            ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(view_id, object_id)
        );
        CREATE TABLE view_edges (
            view_id TEXT NOT NULL, relation_id TEXT NOT NULL, style TEXT NOT NULL,
            PRIMARY KEY(view_id, relation_id)
        );
        CREATE TABLE events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL,
            action TEXT NOT NULL, payload TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    /// Zwei Raeume mit je einer Canvas-View; `ws` traegt zwei Notizen
    /// ("a", "b"), `ziel` ist leer.
    ///
    /// `pub(crate)`, damit `lasso_tests` denselben echten Store benutzt
    /// (Auswahl-Persistenz braucht eine View in der DB).
    pub(crate) struct UmzugStore {
        dir: PathBuf,
        pub(crate) path: PathBuf,
    }

    impl UmzugStore {
        pub(crate) fn new() -> UmzugStore {
            let dir = std::env::temp_dir().join(format!("thoughtloom-umzug-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("store.sqlite3");
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            for (ws, name) in [("ws", "Quelle"), ("ziel", "Zielraum")] {
                conn.execute(
                    "INSERT INTO workspaces VALUES(?1, ?2, '2026-01-01T00:00:00')",
                    rusqlite::params![ws, name],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO views VALUES(?1, ?2, 'canvas', '{}', \
                     '2026-01-01T00:00:00', 0)",
                    rusqlite::params![format!("view-{ws}"), ws],
                )
                .unwrap();
            }
            for (ord, (id, text)) in [("a", "alpha"), ("b", "beta")].into_iter().enumerate() {
                conn.execute(
                    "INSERT INTO objects VALUES(?1, 'ws', 'note', ?2, \
                     '2026-01-01T00:00:00', '2026-01-01T00:00:00', 0)",
                    rusqlite::params![id, text],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO attributes VALUES(?1, 'role', 'statement', 'text')",
                    rusqlite::params![id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES('view-ws', ?1, ?2, 0, 0, 0, 0, ?3, 0)",
                    rusqlite::params![id, ord as f64 * 100.0, ord as f64],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, 'ws', ?2)",
                    rusqlite::params![text, id],
                )
                .unwrap();
            }
            drop(conn);
            UmzugStore { dir, path }
        }

        /// App mit Sitzung auf dem Quellraum — derselbe Aufbau wie beim Start.
        pub(crate) fn app(&self) -> App {
            let db = Database::open(&self.path).unwrap();
            let view = db.canvas_view("ws").unwrap();
            let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
            app.scene = Some(Scene::from_canvas_view(&view, false));
            app.session = Some(CanvasSession::from_view(
                view.clone(),
                Viewport::new(1600.0, 1000.0),
            ));
            app.provenance = Some(Provenance::Store {
                path: self.path.clone(),
                workspace: "ws".to_string(),
                view_id: Some(view.view_id.clone()),
            });
            app.refresh_workspace_options();
            app
        }

        /// Schreibt den Sitzungspuffer wie beim Beenden
        /// ([`Provenance::commit`]) und leert ihn danach.
        fn flush(&self, app: &mut App) -> thoughtloom_core::ApplyReport {
            let pending: Vec<Mutation> = app
                .session
                .as_ref()
                .map(|session| session.pending().to_vec())
                .unwrap_or_default();
            let Some(provenance) = app.provenance.as_ref() else {
                panic!("Test-Store ohne Provenienz");
            };
            provenance.commit(&pending).unwrap().unwrap()
        }
    }

    impl Drop for UmzugStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn status_of(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    /// Genau eine Node auswaehlen — der Einzel-Umzug.
    fn focus(app: &mut App, rank: usize) {
        app.scene.as_mut().unwrap().select_only(rank);
    }

    /// Die ganze Szene auswaehlen — der Sammel-Umzug der Auswahl.
    fn select_all(app: &mut App) {
        app.scene.as_mut().unwrap().select_all();
    }

    #[test]
    fn move_to_schiebt_die_fokussierte_node_in_den_zielraum_und_persistiert() {
        let store = UmzugStore::new();
        let mut app = store.app();
        assert_eq!(app.scene.as_ref().unwrap().len(), 2);
        focus(&mut app, 0);

        app.run_command("move-to ziel");
        assert!(
            status_of(&app).contains("geschoben"),
            "Status war {:?}",
            status_of(&app)
        );
        // Lokal ist die Node aus der View verschwunden.
        assert_eq!(app.scene.as_ref().unwrap().len(), 1);
        assert_eq!(app.session.as_ref().unwrap().pending().len(), 1);
        let report = store.flush(&mut app);
        assert_eq!(report.applied, 1);

        // Im Zielraum sichtbar, im Quellraum nicht mehr — die Projektion,
        // die ein Reload sieht.
        let db = Database::open(&store.path).unwrap();
        assert_eq!(db.node("a").unwrap().unwrap().workspace, "ziel");
        let ziel = db.canvas_view("ziel").unwrap();
        assert_eq!(ziel.nodes.len(), 1);
        assert_eq!(ziel.nodes[0].node.id, "a");
        let quelle = db.canvas_view("ws").unwrap();
        assert_eq!(quelle.nodes.len(), 1);
        assert_eq!(quelle.nodes[0].node.id, "b");
        // Und die Suche findet sie im Zielraum, nicht mehr im Quellraum.
        assert_eq!(db.search_fts(Some("ziel"), "alpha", 10).unwrap().len(), 1);
        assert!(db.search_fts(Some("ws"), "alpha", 10).unwrap().is_empty());
    }

    #[test]
    fn move_to_undo_holt_die_node_zurueck_in_den_quellraum() {
        let store = UmzugStore::new();
        let mut app = store.app();
        focus(&mut app, 0);
        app.run_command("move-to ziel");
        assert_eq!(app.scene.as_ref().unwrap().len(), 1);

        // Ctrl+Z: lokale Sicht und Gegen-Mutation.
        app.undo_last();
        assert_eq!(app.scene.as_ref().unwrap().len(), 2, "Node ist wieder da");
        assert_eq!(app.scene.as_ref().unwrap().node_id(0), Some("a"));
        store.flush(&mut app);

        let db = Database::open(&store.path).unwrap();
        assert_eq!(db.node("a").unwrap().unwrap().workspace, "ws");
        let quelle = db.canvas_view("ws").unwrap();
        assert_eq!(quelle.nodes.len(), 2);
        assert!(db.canvas_view("ziel").unwrap().nodes.is_empty());
    }

    #[test]
    fn move_to_ohne_auswahl_und_mit_unbekanntem_raum_aendert_nichts() {
        let store = UmzugStore::new();
        let mut app = store.app();
        // Ohne Auswahl keine Mutation.
        app.run_command("move-to ziel");
        assert!(
            status_of(&app).contains("braucht eine Auswahl"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(app.session.as_ref().unwrap().pending().is_empty());
        // Unbekannter Zielraum: kein Tippfehler-Umzug.
        focus(&mut app, 0);
        app.run_command("move-to gibtsnicht");
        assert!(
            status_of(&app).contains("fehlgeschlagen"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(app.session.as_ref().unwrap().pending().is_empty());
        assert_eq!(app.scene.as_ref().unwrap().len(), 2);
        // Der eigene Raum ist Leerlauf.
        app.run_command("move-to ws");
        assert!(app.session.as_ref().unwrap().pending().is_empty());
        assert_eq!(app.scene.as_ref().unwrap().len(), 2);
        // Ohne Zielraum nur der Hinweis.
        app.run_command("move-to");
        assert!(
            status_of(&app).contains("braucht einen Zielraum"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(app.session.as_ref().unwrap().pending().is_empty());
    }

    /// Sammel-Umzug: **die ganze Auswahl** wandert in einem Befehl — der
    /// Fall, den der Einzel-Umzug nicht kann. Je Zettel eine Mutation, die DB
    /// zeigt nach dem Commit beide im Zielraum (Abnahme des Features).
    #[test]
    fn move_to_schiebt_die_ganze_auswahl_und_persistiert_sie() {
        let store = UmzugStore::new();
        let mut app = store.app();
        select_all(&mut app);
        assert_eq!(app.scene.as_ref().unwrap().selection_count(), 2);

        app.run_command("move-to ziel");
        assert!(
            status_of(&app).contains("2 Node(s)"),
            "Status war {:?}",
            status_of(&app)
        );
        // Beide sind aus der View verschwunden, je eine Mutation im Puffer.
        assert_eq!(app.scene.as_ref().unwrap().len(), 0);
        assert_eq!(app.session.as_ref().unwrap().pending().len(), 2);
        let report = store.flush(&mut app);
        assert_eq!(report.applied, 2);

        // Die Projektion eines Reloads: beide im Zielraum, keiner mehr in ws.
        let db = Database::open(&store.path).unwrap();
        assert_eq!(db.node("a").unwrap().unwrap().workspace, "ziel");
        assert_eq!(db.node("b").unwrap().unwrap().workspace, "ziel");
        assert_eq!(db.canvas_view("ziel").unwrap().nodes.len(), 2);
        assert!(db.canvas_view("ws").unwrap().nodes.is_empty());
        // Die Suche folgt beiden Zeilen.
        assert!(db.search_fts(Some("ws"), "alpha", 10).unwrap().is_empty());
        assert_eq!(db.search_fts(Some("ziel"), "alpha", 10).unwrap().len(), 1);
        assert_eq!(db.search_fts(Some("ziel"), "beta", 10).unwrap().len(), 1);
    }

    #[test]
    fn steno_umzug_token_oeffnet_die_vorbelegte_zeile() {
        // Der Token-Pfad `/steno-umzug` endet in derselben Command-Zeile:
        // kein Argument, der Zielraum wird getippt.
        let command = parse_line("/steno-umzug").expect("Token ist belegt");
        let store = UmzugStore::new();
        let mut app = store.app();
        app.apply_chord_command(command, "*+U");
        assert!(app.command_active, "Command-Zeile ist offen");
        assert_eq!(app.command_query, "move-to ");
        assert_eq!(app.command_line(), "Command: /move-to ");
    }

    /// `/link` legt die Kante mit `sys:`-Praefix an und persistiert sie —
    /// Ziel per ID, per exaktem Inhalt und per Teiltreffer.
    #[test]
    fn link_legt_kante_mit_praefix_an_und_persistiert() {
        let store = UmzugStore::new();
        let mut app = store.app();
        focus(&mut app, 0);
        // Ohne Praefix getippt: die Kante heisst trotzdem `sys:testet`.
        app.run_command("link testet beta");
        let status = status_of(&app);
        assert!(status.contains("sys:testet"), "Status war {status:?}");
        assert!(status.contains("angelegt"), "Status war {status:?}");
        assert_eq!(app.session.as_ref().unwrap().pending().len(), 1);

        let report = store.flush(&mut app);
        assert_eq!(report.applied, 1);
        let db = Database::open(&store.path).unwrap();
        let rels = db.relations("ws").unwrap();
        assert_eq!(rels.len(), 1);
        assert_eq!(rels[0].source, "a");
        assert_eq!(rels[0].target, "b");
        assert_eq!(rels[0].predicate, "sys:testet");
    }

    /// Ziel-Aufloesung: ID gewinnt, exakter Inhalt schlaegt Teiltreffer.
    #[test]
    fn link_zielaufloesung_id_exakt_und_teiltreffer() {
        let store = UmzugStore::new();
        let mut app = store.app();
        // Per ID.
        focus(&mut app, 0);
        app.run_command("link sys:folgt b");
        assert!(status_of(&app).contains("angelegt"), "{:?}", status_of(&app));
        // Per exaktem Inhalt ("beta" -> b), aber die Kante steht schon.
        focus(&mut app, 1);
        app.run_command("link sys:folgt alpha");
        assert!(
            status_of(&app).contains("existiert bereits"),
            "{:?}",
            status_of(&app)
        );
        // Teiltreffer ("alp" trifft "alpha"): das Ziel wird aufgeloest. Die
        // Kante entsteht nicht, weil der Store pro Zettelpaar nur **eine**
        // zulaesst — unabhaengig vom Praedikat (`spawn_relation`,
        // commands.rs:1180). Der Duplikat-Guard beweist hier also, dass die
        // Aufloesung gegriffen hat (sonst stuende "Ziel unbekannt").
        focus(&mut app, 1);
        app.run_command("link sys:folgt alp");
        assert!(
            status_of(&app).contains("existiert bereits"),
            "{:?}",
            status_of(&app)
        );

        // Aufloesung direkt geprueft: ID schlaegt Inhalt, exakt schlaegt
        // Teiltreffer (Reihenfolge wie im Vorbild).
        assert_eq!(app.resolve_link_target("b").as_deref(), Some("b"));
        assert_eq!(app.resolve_link_target("beta").as_deref(), Some("b"));
        assert_eq!(app.resolve_link_target("alp").as_deref(), Some("a"));
        assert_eq!(app.resolve_link_target("BET").as_deref(), Some("b"));
        assert_eq!(app.resolve_link_target("nichts"), None);
        // Unbekanntes Ziel aendert nichts.
        let before = app.session.as_ref().unwrap().pending().len();
        focus(&mut app, 0);
        app.run_command("link sys:folgt gibtsnicht");
        assert!(
            status_of(&app).contains("Ziel unbekannt"),
            "{:?}",
            status_of(&app)
        );
        assert_eq!(app.session.as_ref().unwrap().pending().len(), before);
    }

    /// Ohne Quelle (leerer Fokus-Begriff) und bei fehlendem Ziel passiert
    /// nichts — kein geratener Zettel.
    #[test]
    fn link_ohne_argumente_oder_quelle_aendert_nichts() {
        let store = UmzugStore::new();
        let mut app = store.app();
        app.run_command("link");
        assert!(status_of(&app).contains("/link <praedikat>"), "{:?}", status_of(&app));
        app.run_command("link sys:folgt");
        assert!(status_of(&app).contains("/link <praedikat>"), "{:?}", status_of(&app));
        assert!(app.session.as_ref().unwrap().pending().is_empty());
        // Quelle = letzter Rang, aber dieselbe Node ist kein Ziel.
        focus(&mut app, 1);
        app.run_command("link sys:folgt b");
        assert!(
            status_of(&app).contains("dieselbe Node"),
            "{:?}",
            status_of(&app)
        );
        assert!(app.session.as_ref().unwrap().pending().is_empty());
    }

    /// `/newroom` legt Raum + Canvas-View an und wechselt hinein; ohne Namen
    /// entsteht die kleinste freie Zahl, mehrfaches Anlegen scheitert nicht am
    /// Eindeutigkeits-Guard.
    #[test]
    fn newroom_legt_raum_an_und_wechselt_hinein() {
        let store = UmzugStore::new();
        let mut app = store.app();
        app.run_command("newroom");
        let status = status_of(&app);
        assert!(status.contains("angelegt"), "Status war {status:?}");
        assert!(status.contains("Raum 1"), "Status war {status:?}");

        let db = Database::open(&store.path).unwrap();
        let names: Vec<String> = db.workspaces().unwrap().into_iter().map(|w| w.name).collect();
        assert!(names.contains(&"Raum 1".to_string()), "Raeume: {names:?}");
        // Der neue Raum hat eine Canvas-View und ist der aktive.
        let new_id = db
            .workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.name == "Raum 1")
            .map(|w| w.id)
            .unwrap();
        assert!(db.canvas_view(&new_id).is_ok(), "Canvas-View fehlt");
        match app.provenance.as_ref() {
            Some(Provenance::Store { workspace, .. }) => assert_eq!(workspace, &new_id),
            _ => panic!("Provenienz ist kein Store"),
        }

        // Zweiter Aufruf: naechste freie Zahl, kein Duplikat-Fehler.
        app.run_command("newroom");
        assert!(status_of(&app).contains("Raum 2"), "{:?}", status_of(&app));
        // Mit Namen.
        app.run_command("newroom Denkraum");
        assert!(status_of(&app).contains("Denkraum"), "{:?}", status_of(&app));
        // Doppelter Name: der Guard greift, es bleibt bei drei neuen Raeumen.
        app.run_command("newroom Denkraum");
        assert!(
            status_of(&app).contains("existiert bereits"),
            "{:?}",
            status_of(&app)
        );
        let count = Database::open(&store.path).unwrap().workspaces().unwrap().len();
        assert_eq!(count, 5, "Quelle + Ziel + drei neue Raeume");
    }

    /// Ctrl+Y-Pfad: `redo_last` wendet den Undo-Schritt wieder an, die
    /// Mutationen landen im Puffer, die lokale Sicht folgt.
    #[test]
    fn redo_last_macht_undo_rueckgaengig_und_puffert() {
        let store = UmzugStore::new();
        let mut app = store.app();
        focus(&mut app, 0);
        app.run_command("move-to ziel");
        assert_eq!(app.scene.as_ref().unwrap().len(), 1);
        // Undo holt sie zurueck.
        app.undo_last();
        assert_eq!(app.scene.as_ref().unwrap().len(), 2);
        let after_undo = app.session.as_ref().unwrap().pending().len();
        // Redo schiebt sie wieder weg.
        app.redo_last();
        assert!(
            status_of(&app).contains("Redo"),
            "Status war {:?}",
            status_of(&app)
        );
        assert_eq!(app.scene.as_ref().unwrap().len(), 1);
        assert!(
            app.session.as_ref().unwrap().pending().len() > after_undo,
            "Redo hat keine Mutation vorgemerkt"
        );
        // Frische Sitzung ohne Redo-Stapel meldet das statt zu raten.
        let mut fresh = store.app();
        fresh.redo_last();
        assert!(
            status_of(&fresh).contains("nichts vorwaerts"),
            "Status war {:?}",
            status_of(&fresh)
        );
    }

    /// `on_node_edited` kommt aus dem echten App-Pfad (`edit_commit`): Text
    /// aendern -> Handler sieht alt und neu; unveraendert -> kein Feuern.
    #[test]
    fn edit_commit_feuert_node_edited_nur_bei_aenderung() {
        let store = UmzugStore::new();
        let mut app = store.app();
        let dir = store.dir.clone();
        std::fs::write(
            dir.join("hook.rhai"),
            "fn on_node_edited(event) { spawn_node(event.kind() + \":\" + event.id + \":\" + \
             event.old + \"->\" + event[\"new\"], \"statement\", 0.0, 0.0); }\n",
        )
        .unwrap();
        app.workflows = WorkflowEngine::new(&dir);
        app.workflows.load_dir().unwrap();
        app.workflows.activate("hook").unwrap();

        // Editor auf Node a oeffnen und Text aendern.
        focus(&mut app, 0);
        app.begin_edit(0);
        assert!(app.editor.is_some(), "Editor ist nicht offen");
        app.editor.as_mut().unwrap().text = "alpha neu".to_string();
        app.edit_commit();
        assert!(
            status_of(&app).contains("SetContent"),
            "Status war {:?}",
            status_of(&app)
        );
        // Der Hook hat gefeuert: ein Zettel mehr, mit der Nutzlast als Text.
        let spawned = app
            .session
            .as_ref()
            .unwrap()
            .nodes()
            .iter()
            .find(|n| n.node.content.starts_with("node_edit:"))
            .expect("Hook-Zettel fehlt — on_node_edited hat nicht gefeuert")
            .node
            .content
            .clone();
        assert_eq!(spawned, "node_edit:a:alpha->alpha neu");

        // Unveraendert committen: kein neues Event, kein Fehler.
        let before = app.session.as_ref().unwrap().nodes().len();
        app.begin_edit(0);
        app.edit_commit();
        assert!(
            status_of(&app).contains("unveraendert"),
            "Status war {:?}",
            status_of(&app)
        );
        assert_eq!(
            app.session.as_ref().unwrap().nodes().len(),
            before,
            "unveraenderter Commit hat den Hook gefeuert"
        );
    }

    /// `on_role_changed` kommt aus dem Rollen-Chord: old/new stimmen, ein
    /// unveraenderter Rollenwechsel feuert nicht.
    #[test]
    fn rollen_chord_feuert_role_changed_mit_alt_und_neu() {
        let store = UmzugStore::new();
        let mut app = store.app();
        let dir = store.dir.clone();
        std::fs::write(
            dir.join("hook.rhai"),
            "fn on_role_changed(event) { spawn_node(event.kind() + \":\" + event.old + \"->\" + \
             event[\"new\"], \"statement\", 0.0, 0.0); }\n",
        )
        .unwrap();
        app.workflows = WorkflowEngine::new(&dir);
        app.workflows.load_dir().unwrap();
        app.workflows.activate("hook").unwrap();

        focus(&mut app, 0);
        app.chord_set_role("question", "O");
        assert!(
            status_of(&app).contains("gesetzt"),
            "Status war {:?}",
            status_of(&app)
        );
        // Der Hook hat gefeuert und die Nutzlast als Zettel hinterlegt.
        let spawned = app
            .session
            .as_ref()
            .unwrap()
            .nodes()
            .iter()
            .find(|n| n.node.content.starts_with("role_change:"))
            .expect("Hook-Zettel fehlt — on_role_changed hat nicht gefeuert")
            .node
            .content
            .clone();
        assert_eq!(spawned, "role_change:statement->question");
        // Dieselbe Rolle erneut: keine Mutation, kein zweites Feuern.
        let before = app.session.as_ref().unwrap().nodes().len();
        app.chord_set_role("question", "O");
        assert!(
            status_of(&app).contains("bereits"),
            "Status war {:?}",
            status_of(&app)
        );
        assert_eq!(
            app.session.as_ref().unwrap().nodes().len(),
            before,
            "unveraenderter Rollenwechsel hat den Hook gefeuert"
        );
    }
}


/// Karten-Dialog (`/card create`, `/card edit`, Block A): Anlegen aus der
/// Auswahl, Vorbefuellen beim Bearbeiten, Pflicht-Aufgabe, Tastaturpfad
/// (Tab/Space/Ctrl+Enter/Esc) — alles ohne GPU/Fenster, gegen einen echten
/// Store mit Lern-DB.
#[cfg(test)]
mod card_dialog_tests {
    use super::*;
    use thoughtloom_core::Viewport;
    use thoughtloom_kartei::{KarteiStore, RegionRect};
    use crate::chord_dispatcher::parse_line;

    /// Store mit vier Zetteln + eigene Lern-DB daneben (der Pfad der
    /// `KarteiSession` ist im Test explizit, nicht das CWD-Default).
    struct KarteStore {
        dir: PathBuf,
        path: PathBuf,
        kartei_path: PathBuf,
    }

    const KARTE_SCHEMA: &str = "
        CREATE TABLE workspaces (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE TABLE objects (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
            content TEXT NOT NULL, created TEXT NOT NULL, updated TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE attributes (
            object_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
            type TEXT NOT NULL, PRIMARY KEY(object_id, key)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE views (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, name TEXT NOT NULL,
            config TEXT NOT NULL, created TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE placements (
            view_id TEXT NOT NULL, object_id TEXT NOT NULL, x REAL NOT NULL,
            y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL, z INTEGER NOT NULL,
            ord REAL NOT NULL, collapsed INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(view_id, object_id)
        );
        CREATE TABLE view_edges (
            view_id TEXT NOT NULL, relation_id TEXT NOT NULL, style TEXT NOT NULL,
            PRIMARY KEY(view_id, relation_id)
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    impl KarteStore {
        fn new() -> KarteStore {
            let dir = std::env::temp_dir().join(format!("thoughtloom-karte-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("store.sqlite3");
            let kartei_path = dir.join("kartei.sqlite3");
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(KARTE_SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO workspaces VALUES('ws', 'Raum', '2026-01-01T00:00:00')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO views VALUES('view-1', 'ws', 'canvas', '{}', '2026-01-01T00:00:00', 0)",
                [],
            )
            .unwrap();
            for (ord, (id, x)) in [
                ("a", 0.0_f64),
                ("b", 500.0),
                ("c", 1000.0),
                ("d", -500.0),
            ]
            .into_iter()
            .enumerate()
            {
                conn.execute(
                    "INSERT INTO objects VALUES(?1, 'ws', 'note', ?2, \
                     '2026-01-01T00:00:00', '2026-01-01T00:00:00', 0)",
                    rusqlite::params![id, format!("Inhalt {id}")],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO attributes VALUES(?1, 'role', 'statement', 'text')",
                    rusqlite::params![id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES('view-1', ?1, ?2, 0, 0, 0, 0, ?3, 0)",
                    rusqlite::params![id, x, ord as f64],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, 'ws', ?2)",
                    rusqlite::params![format!("Inhalt {id}"), id],
                )
                .unwrap();
            }
            drop(conn);
            KarteStore {
                dir,
                path,
                kartei_path,
            }
        }

        /// App mit Szene, Provenienz, Sitzung und Kartei-Session am
        /// **expliziten** Lern-DB-Pfad (das Default-CWD gehoert dem Betrieb).
        fn app(&self) -> App {
            let db = Database::open(&self.path).unwrap();
            let view = db.canvas_view("ws").unwrap();
            let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
            app.scene = Some(Scene::from_canvas_view(&view, false));
            app.provenance = Some(Provenance::Store {
                path: self.path.clone(),
                workspace: "ws".to_string(),
                view_id: Some(view.view_id),
            });
            app.session = Some(
                CanvasSession::open(&db, "ws", Viewport::new(1.0, 1.0)).unwrap(),
            );
            let store = KarteiStore::open(&self.kartei_path).unwrap();
            app.kartei = Some(crate::kartei::KarteiSession::from_store(store, "ws"));
            app
        }

        /// Karten-Store direkt oeffnen (fuer DB-Zustaende der Tests).
        fn store(&self) -> KarteiStore {
            KarteiStore::open(&self.kartei_path).unwrap()
        }
    }

    impl Drop for KarteStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn status_of(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    /// Dialog holen (Panik, wenn er nicht offen ist — der Test will ihn).
    fn dialog(app: &mut App) -> &mut CardDialog {
        app.card_dialog.as_mut().expect("Dialog ist offen")
    }

    #[test]
    fn card_create_oeffnet_dialog_mit_auswahl_als_startzettel() {
        let store = KarteStore::new();
        let mut app = store.app();
        // Drei Zettel auswaehlen: a, b, c (Raenge 0/1/2).
        let scene = app.scene.as_mut().unwrap();
        scene.select_only(0);
        scene.add_selected(1);
        scene.add_selected(2);

        app.run_command("card create");
        let dlg = dialog(&mut app);
        assert!(dlg.id.is_none(), "Anlegen, nicht Bearbeiten");
        assert!(dlg.aufgabe.is_empty(), "Aufgabe startet leer");
        assert!(dlg.loesung.is_empty(), "Loesung startet leer");
        assert_eq!(dlg.items.len(), 4, "alle Zettel der View stehen in der Liste");
        let members: Vec<&str> = dlg
            .items
            .iter()
            .filter(|item| item.member)
            .map(|item| item.oid.as_str())
            .collect();
        assert_eq!(members, vec!["a", "b", "c"], "Auswahl ist vorbefuellt");
        assert!(
            dlg.items.iter().all(|item| !item.hidden),
            "Default ist SICHTBAR"
        );
    }

    #[test]
    fn card_create_speichert_karte_mit_items_und_faelligkeit() {
        let store = KarteStore::new();
        let mut app = store.app();
        let scene = app.scene.as_mut().unwrap();
        scene.select_only(0);
        scene.add_selected(1);
        scene.add_selected(2);

        app.run_command("card create");
        dialog(&mut app).aufgabe = "Welche Zettel?".to_string();
        dialog(&mut app).loesung = "a, b und c".to_string();
        // Einen verdecken: b (Index 1 in der Liste).
        dialog(&mut app).items[1].hidden = true;
        app.card_dialog_save();

        assert!(app.card_dialog.is_none(), "Dialog ist nach dem Speichern zu");
        assert!(
            status_of(&app).contains("angelegt"),
            "Status war {:?}",
            status_of(&app)
        );

        // DB-Stand: Karte, Items, Faelligkeit.
        let kartei = store.store();
        let cards = kartei.cards().unwrap();
        assert_eq!(cards.len(), 1);
        let card = &cards[0];
        assert_eq!(card.kind, "region");
        assert_eq!(card.aufgabe.as_deref(), Some("Welche Zettel?"));
        assert_eq!(card.loesung.as_deref(), Some("a, b und c"));
        assert_eq!(card.hidden_oids, vec!["b".to_string()], "nur b ist verdeckt");
        let items = kartei.card_items(&card.id).unwrap();
        assert_eq!(
            items,
            vec![
                ("a".to_string(), false),
                ("b".to_string(), true),
                ("c".to_string(), false),
            ],
            "card_items traegt die Mitgliedschaft samt Verdeckung"
        );
        // Faellig sofort: due <= heute und interval 1.
        assert!(
            kartei
                .due_cards(thoughtloom_kartei::today_local())
                .unwrap()
                .iter()
                .any(|due| due.id == card.id)
        );
        assert_eq!(card.interval, 1);
        // Ausschnitt = fit-to-selection: die Box der drei gewaehlten Zettel
        // (Placements x = 0/500/1000, Breite 380) plus Rand 80.
        let region = card.region.expect("Anlegen setzt einen Ausschnitt");
        assert!(
            (region.x - (0.0 - CARD_REGION_PAD)).abs() < 1e-6,
            "linke Kante: {region:?}"
        );
        assert!(
            (region.y - (0.0 - CARD_REGION_PAD)).abs() < 1e-6,
            "obere Kante: {region:?}"
        );
        assert!(
            (region.w - (1380.0 + 2.0 * CARD_REGION_PAD)).abs() < 1e-6,
            "Breite deckt a..c plus Rand: {region:?}"
        );
    }

    #[test]
    fn card_create_ohne_aufgabe_wird_abgelehnt() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);

        app.run_command("card create");
        app.card_dialog_save();

        assert!(
            app.card_dialog.is_some(),
            "Dialog bleibt offen — die Karte ist nicht gespeichert"
        );
        assert!(
            status_of(&app).contains("Aufgabe fehlt"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(store.store().cards().unwrap().is_empty(), "keine Zeile ensteht");

        // Jetzt Aufgabe eintippen und erneut speichern: es klappt.
        dialog(&mut app).aufgabe = "Nachtraeg".to_string();
        app.card_dialog_save();
        assert_eq!(store.store().cards().unwrap().len(), 1);
    }

    #[test]
    fn card_edit_vorbefuellen_und_speichern_ohne_schedule_aenderung() {
        let store = KarteStore::new();
        let mut app = store.app();
        // Karte anlegen und einmal bewerten — damit `schedule` einen echten
        // FSRS-Zustand traegt, der den Edit ueberleben muss.
        let scene = app.scene.as_mut().unwrap();
        scene.select_only(0);
        scene.add_selected(1);
        app.run_command("card create");
        dialog(&mut app).aufgabe = "Original".to_string();
        app.card_dialog_save();
        let id = store.store().cards().unwrap()[0].id.clone();
        {
            let mut kartei = store.store();
            kartei
                .review(&id, 3, thoughtloom_kartei::today_local())
                .unwrap()
                .unwrap();
        }
        let before: (String, i64, Option<f64>, Option<f64>, Option<RegionRect>) = {
            let kartei = store.store();
            let card = kartei.card(&id).unwrap().unwrap();
            (
                card.due.clone(),
                card.interval,
                card.stability,
                card.difficulty,
                card.region,
            )
        };

        // Edit oeffnen: vorbefuellt mit Aufgabe, Loesung, Items.
        app.run_command(&format!("card edit {id}"));
        let dlg = dialog(&mut app);
        assert_eq!(dlg.id.as_deref(), Some(id.as_str()));
        assert_eq!(dlg.aufgabe, "Original");
        let members: Vec<(&String, bool)> = dlg
            .items
            .iter()
            .filter(|item| item.member)
            .map(|item| (&item.oid, item.hidden))
            .collect();
        assert_eq!(
            members,
            vec![(&"a".to_string(), false), (&"b".to_string(), false)],
            "gespeicherte Mitgliedschaft ist vorbefuellt"
        );

        // Aendern: Aufgabe, Loesung, einen zusaetzlichen Zettel + verdecken.
        app.card_dialog.as_mut().unwrap().aufgabe = "Geaendert".to_string();
        app.card_dialog.as_mut().unwrap().loesung = "c ist der Schluessel".to_string();
        app.card_dialog.as_mut().unwrap().items[2].member = true;
        app.card_dialog.as_mut().unwrap().items[2].hidden = true;
        app.card_dialog_save();

        let kartei = store.store();
        let card = kartei.card(&id).unwrap().unwrap();
        assert_eq!(card.aufgabe.as_deref(), Some("Geaendert"));
        assert_eq!(card.loesung.as_deref(), Some("c ist der Schluessel"));
        assert_eq!(
            card.hidden_oids,
            vec!["c".to_string()],
            "Items sind vollstaendig ersetzt"
        );
        assert_eq!(
            kartei.card_items(&id).unwrap().len(),
            3,
            "c ist dazu gekommen, a und b bleiben"
        );
        // schedule bleibt byteweise unveraendert.
        assert_eq!(card.due, before.0);
        assert_eq!(card.interval, before.1);
        assert_eq!(card.stability, before.2);
        assert_eq!(card.difficulty, before.3);
        // Der gespeicherte Ausschnitt bleibt stehen: sonst verschoebe sich
        // die Karte beim Bearbeiten (ausdrueckliche Vorgabe).
        assert_eq!(card.region, before.4, "Ausschnitt bleibt beim Edit");
    }

    #[test]
    fn card_edit_unbekannte_karte() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.run_command("card edit gibtsnicht");
        assert!(app.card_dialog.is_none(), "kein Dialog ohne Karte");
        assert!(status_of(&app).contains("unbekannt"));
    }

    /// `/card edit` nimmt die Kurz-Kennung an, die die Statuszeile zeigt —
    /// und merkt sich die **volle** Kennung, sonst scheitert das Speichern.
    #[test]
    fn card_edit_akzeptiert_kurze_kennung() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);
        app.run_command("card create");
        dialog(&mut app).aufgabe = "Original".to_string();
        app.card_dialog_save();
        let full = store.store().cards().unwrap()[0].id.clone();
        let short: String = full.chars().take(8).collect();

        app.run_command(&format!("card edit {short}"));
        let dlg = dialog(&mut app);
        assert_eq!(
            dlg.id.as_deref(),
            Some(full.as_str()),
            "die volle Kennung steht im Dialog"
        );
        // Speichern laeuft durch (Ausschnitt-Lookup braucht die volle Kennung).
        app.card_dialog.as_mut().unwrap().aufgabe = "Kurzform".to_string();
        app.card_dialog_save();
        assert!(app.card_dialog.is_none(), "gespeichert");
        assert_eq!(
            store.store().card(&full).unwrap().unwrap().aufgabe.as_deref(),
            Some("Kurzform")
        );
    }

    #[test]
    fn dialog_tasten_tab_space_esc() {
        use winit::keyboard::{Key, NamedKey};

        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);
        app.run_command("card create");

        let tab = Key::Named(NamedKey::Tab);
        let space = Key::Named(NamedKey::Space);
        let escape = Key::Named(NamedKey::Escape);

        // Fokus startet im ersten Textfeld (Aufgabe).
        assert_eq!(dialog(&mut app).focus, Some(0));
        // Tab wandert Aufgabe -> Loesung -> erster Zettel.
        app.card_dialog_logical_key(tab.clone());
        assert_eq!(dialog(&mut app).focus, Some(1), "Tab: Loesung");
        app.card_dialog_logical_key(tab.clone());
        assert_eq!(dialog(&mut app).focus, Some(2), "Tab: erster Zettel");
        // Space toggelt Mitgliedschaft des fokussierten Zettels (a).
        app.card_dialog_logical_key(space.clone());
        assert!(!dialog(&mut app).items[0].member, "Space hat a abgewaehlt");
        app.card_dialog_logical_key(space.clone());
        assert!(dialog(&mut app).items[0].member, "nochmal Space: wieder an");
        // Tab wechselt ins naechste Feld.
        app.card_dialog_logical_key(tab);
        assert_eq!(dialog(&mut app).focus, Some(3), "Tab: naechster Zettel");
        // Esc bricht ab, ohne zu speichern.
        app.card_dialog_logical_key(escape);
        assert!(app.card_dialog.is_none());
        assert!(store.store().cards().unwrap().is_empty(), "keine Mutation");
    }

    /// Der Dialog ist modal wie der Editor, haelt seine Tasten aber in
    /// [`App::card_dialog_key`] statt in egui-Closures. Seit egui Fokus hat
    /// (Aufgaben-Feld), meldet `egui-winit` **jede** Taste als verbraucht
    /// (`consumed = egui_wants_keyboard_input()`); ohne die Ausnahme waeren
    /// Ctrl+Enter, Esc, Tab und Space im Dialog tot — die Widgets blieben
    /// bedienbar, der Dialog selbst nicht. Genau dieses Loch faehrt der Test
    /// an: der Entscheid muss die Tasten durchlassen, Maus aber nicht.
    #[test]
    fn dialog_beansprucht_tasten_trotz_egui_fokus() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);

        // Ohne Dialog gehoert jede Taste dem Canvas (egui-Verbrauch gilt).
        assert!(!app.dialog_owns_keyboard(true));
        assert!(!app.dialog_owns_keyboard(false));

        app.run_command("card create");
        assert!(
            app.dialog_owns_keyboard(true),
            "offener Dialog muss Tasten bekommen (Ctrl+Enter/Esc/Tab/Space)"
        );
        assert!(
            !app.dialog_owns_keyboard(false),
            "Nicht-Tastatur-Ereignisse bleiben bei egui"
        );

        // Und die durchgelassenen Tasten wirken wirklich: Ctrl+Enter speichert
        // mit gefuellter Aufgabe eine Karte.
        dialog(&mut app).aufgabe = "Was macht die Hex-Navigation?".to_string();
        app.modifiers = ModifiersState::CONTROL;
        app.card_dialog_logical_key(Key::Named(NamedKey::Enter));
        assert!(app.card_dialog.is_none(), "Ctrl+Enter schliesst den Dialog");
        assert_eq!(
            store.store().cards().unwrap().len(),
            1,
            "Ctrl+Enter hat die Karte angelegt"
        );
    }

    /// Space in den **Textfeldern** bleibt ein Leerzeichen: Feld 0/1 sind
    /// Aufgabe/Loesung, erst ab Feld 2 gibt es Zettel. `saturating_sub(2)`
    /// bildete Feld 0 und 1 auf Zettel 0 ab — ein Leerzeichen in der Aufgabe
    /// haette den ersten Zettel ab- und wieder angewaehlt.
    #[test]
    fn space_im_textfeld_toggelt_keinen_zettel() {
        use winit::keyboard::{Key, NamedKey};

        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);
        app.run_command("card create");
        assert_eq!(dialog(&mut app).focus, Some(0), "Fokus startet in der Aufgabe");

        let space = Key::Named(NamedKey::Space);
        for feld in [0usize, 1] {
            app.card_dialog.as_mut().unwrap().focus = Some(feld);
            // **Ein** Druck vergleichen, nicht zwei: zwei Toggles heben sich
            // auf und der Test wuerde den Fehler nicht sehen.
            let vorher: Vec<bool> =
                dialog(&mut app).items.iter().map(|item| item.member).collect();
            app.card_dialog_logical_key(space.clone());
            let nachher: Vec<bool> =
                dialog(&mut app).items.iter().map(|item| item.member).collect();
            assert_eq!(
                nachher, vorher,
                "Feld {feld}: Space im Textfeld darf keine Mitgliedschaft aendern"
            );
        }
    }

    /// Chord-Guard: mit offenem Dialog feuert kein Chord mehr — auch keine
    /// Kartei-Chords, sie wuerden sonst in die Textfelder tippen.
    #[test]
    fn dialog_blockiert_chords() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.scene.as_mut().unwrap().select_only(0);
        app.run_command("card create");
        let command = parse_line("/steno-reveal").expect("Token ist belegt");
        app.apply_chord_command(command, "-F");
        assert!(
            status_of(&app).contains("Karten-Dialog aktiv"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(app.card_dialog.is_some(), "der Dialog ueberlebt den Chord");
    }

    /// `overlay_active` meldet den Dialog — nur dann bekommt egui Eingaben.
    #[test]
    fn dialog_zaehlt_als_overlay() {
        let store = KarteStore::new();
        let mut app = store.app();
        assert!(!app.overlay_active());
        app.scene.as_mut().unwrap().select_only(0);
        app.run_command("card create");
        assert!(app.overlay_active());
    }

    // -- Block E: Loesch-Guard + /card remove ------------------------------

    /// Region-Karte ueber a: Entf auf a blockiert — keine Mutation, keine
    /// halbe Ausfuehrung. Die Meldung nennt die Karte.
    #[test]
    fn loeschen_blockiert_wenn_zettel_in_region_karte() {
        let store = KarteStore::new();
        let mut app = store.app();
        // Karte ueber die Box von a (Placements: a links oben bei 0/0, Box
        // 380 breit / 84 hoch — der Ausschnitt schneidet nur a).
        let mut kartei = store.store();
        let card_id = kartei
            .create_region_card(
                thoughtloom_kartei::today_local(),
                "ws",
                RegionRect {
                    x: -10.0,
                    y: -10.0,
                    w: 400.0,
                    h: 110.0,
                },
                "Region-Aufgabe",
                None,
                &[("a".to_string(), false)],
            )
            .unwrap();
        drop(kartei);

        app.scene.as_mut().unwrap().select_only(0);
        app.delete_selection();
        let status = status_of(&app);
        assert!(
            status.contains("Loeschen blockiert"),
            "Status war {status:?}"
        );
        assert!(
            status.contains("Region-Aufgabe") || status.contains(&card_id[..8]),
            "Meldung nennt die Karte: {status:?}"
        );
        assert!(
            status.contains("/card remove"),
            "Meldung nennt den Loeseweg: {status:?}"
        );
        // Nichts geloescht: Szene vollstaendig, keine Mutation vorgemerkt.
        assert_eq!(app.scene.as_ref().unwrap().len(), 4);
        assert!(app.session.as_ref().unwrap().pending().is_empty());
    }

    /// Blockierter Multi-Delete: a steckt in der Karte, b ist frei — die
    /// Auswahl bleibt **komplett** stehen (kein halbes Loeschen von b).
    #[test]
    fn loesch_guard_laesst_keine_halbe_ausfuehrung() {
        let store = KarteStore::new();
        let mut app = store.app();
        let mut kartei = store.store();
        kartei
            .create_region_card(
                thoughtloom_kartei::today_local(),
                "ws",
                RegionRect {
                    x: -10.0,
                    y: -10.0,
                    w: 400.0,
                    h: 110.0,
                },
                "Nur a",
                None,
                &[("a".to_string(), true)],
            )
            .unwrap();
        drop(kartei);

        let scene = app.scene.as_mut().unwrap();
        scene.select_only(0);
        scene.add_selected(1);
        app.delete_selection();
        assert!(status_of(&app).contains("Loeschen blockiert"));
        assert_eq!(app.scene.as_ref().unwrap().len(), 4, "b bleibt stehen");
        assert!(app.session.as_ref().unwrap().pending().is_empty());
    }

    /// Kein Mitglied: Verhalten unveraendert — kein zusaetzlicher Status,
    /// Loeschen laeuft wie vorher durch.
    #[test]
    fn loeschen_ohne_mitgliedschaft_laesst_durch() {
        let store = KarteStore::new();
        let mut app = store.app();
        // Karte weit weg: niemand der Auswahl ist Mitglied.
        let mut kartei = store.store();
        kartei
            .create_region_card(
                thoughtloom_kartei::today_local(),
                "ws",
                RegionRect {
                    x: 50_000.0,
                    y: 50_000.0,
                    w: 100.0,
                    h: 100.0,
                },
                "Leer",
                None,
                &[],
            )
            .unwrap();
        drop(kartei);

        app.scene.as_mut().unwrap().select_only(1);
        app.delete_selection();
        assert!(
            status_of(&app).contains("verworfen"),
            "Loeschen lief durch: {:?}",
            status_of(&app)
        );
        assert_eq!(app.scene.as_ref().unwrap().len(), 3);
        assert_eq!(app.session.as_ref().unwrap().pending().len(), 2);
    }

    /// Nach `/card remove` erlaubt der Guard das Loeschen — hier ueber eine
    /// Region-Karte **ohne** Ausschnitt (Mitgliedschaft = card_items).
    /// Mit Ausschnitt bleibt die raeumliche Bindung, das meldet der Befehl.
    #[test]
    fn nach_card_remove_erlaubt_und_region_ohne_ausschnitt() {
        let store = KarteStore::new();
        let mut app = store.app();
        let mut kartei = store.store();
        let card_id = kartei
            .create_region_card(
                thoughtloom_kartei::today_local(),
                "ws",
                RegionRect {
                    x: -10.0,
                    y: -10.0,
                    w: 400.0,
                    h: 110.0,
                },
                "Ohne Ausschnitt",
                None,
                &[("a".to_string(), false)],
            )
            .unwrap();
        drop(kartei);

        // Erst blockiert ...
        app.scene.as_mut().unwrap().select_only(0);
        app.delete_selection();
        assert!(status_of(&app).contains("Loeschen blockiert"));

        // ... dann den Ausschnitt wegnehmen: Mitgliedschaft nur noch ueber
        // card_items (Fallback wie scene_for_card).
        let mut kartei = store.store();
        kartei
            .update_region_card(
                &card_id,
                RegionRect {
                    x: -10.0,
                    y: -10.0,
                    w: 400.0,
                    h: 110.0,
                },
                "Ohne Ausschnitt",
                None,
                &[("a".to_string(), true)],
            )
            .unwrap();
        // Region auf NULL setzen — wie die Alt-Daten (region=None,
        // Mitgliedschaft nur ueber card_items). Eine zweite Verbindung auf
        // dieselbe Datei: `conn` ist privat, der Weg ist legitim.
        {
            let conn = rusqlite::Connection::open(&store.kartei_path).unwrap();
            conn.execute(
                "UPDATE cards SET region=NULL WHERE id=?",
                rusqlite::params![card_id],
            )
            .unwrap();
        }
        drop(kartei);

        // Session-Kartei neu laden: die Karte aenderte sich hinter der
        // Sitzung her.
        let store2 = KarteiStore::open(&store.kartei_path).unwrap();
        app.kartei = Some(crate::kartei::KarteiSession::from_store(store2, "ws"));

        // remove loest die Bindung (Kurz-ID reicht) ...
        let short: String = card_id.chars().take(8).collect();
        app.run_command(&format!("card remove {short} a"));
        assert!(
            status_of(&app).contains("entfernt"),
            "Status war {:?}",
            status_of(&app)
        );
        assert!(
            !status_of(&app).contains("Achtung"),
            "ohne Ausschnitt kein Region-Hinweis: {:?}",
            status_of(&app)
        );

        // ... und Loeschen geht durch.
        app.delete_selection();
        assert_eq!(app.scene.as_ref().unwrap().len(), 3, "a ist verworfen");
        assert_eq!(app.session.as_ref().unwrap().pending().len(), 2);
    }

    /// Region-Karte **mit** Ausschnitt: `/card remove` nimmt die
    /// card_items-Zeile weg, meldet aber ehrlich, dass die raeumliche
    /// Bindung bleibt — und der Guard blockiert weiter.
    #[test]
    fn card_remove_mit_ausschnitt_meldet_raeumliche_bindung() {
        let store = KarteStore::new();
        let mut app = store.app();
        let mut kartei = store.store();
        let card_id = kartei
            .create_region_card(
                thoughtloom_kartei::today_local(),
                "ws",
                RegionRect {
                    x: -10.0,
                    y: -10.0,
                    w: 400.0,
                    h: 110.0,
                },
                "Mit Ausschnitt",
                None,
                &[("a".to_string(), true)],
            )
            .unwrap();
        drop(kartei);

        let short: String = card_id.chars().take(8).collect();
        app.run_command(&format!("card remove {short} a"));
        let status = status_of(&app);
        assert!(
            status.contains("entfernt") && status.contains("raeumlich"),
            "Erfolg + ehrlicher Hinweis: {status:?}"
        );

        // Guard blockiert weiterhin: die Box schneidet den Ausschnitt.
        app.scene.as_mut().unwrap().select_only(0);
        app.delete_selection();
        assert!(status_of(&app).contains("Loeschen blockiert"));
        assert_eq!(app.scene.as_ref().unwrap().len(), 4);

        // Und die Verdeckungs-Bindung ist wirklich weg.
        let kartei = store.store();
        assert!(kartei.hidden_oids(&card_id).unwrap().is_empty());
    }

    /// Frage-Karten werden von `/card remove` abgewiesen — ihre Zettel
    /// stehen in question_oid/answer_oid, nicht in card_items.
    #[test]
    fn card_remove_frage_karte_wird_abgewiesen() {
        let store = KarteStore::new();
        let mut app = store.app();
        // Frage-Karte direkt in die DB legen (der Rust-Schreiber legt nur
        // Region-Karten — das Vorbild legt Frage-Karten, hier simuliert).
        // Zweite Verbindung: `conn` ist privat.
        {
            let conn = rusqlite::Connection::open(&store.kartei_path).unwrap();
            conn.execute(
                "INSERT INTO cards(id,workspace,kind,created,question_oid,answer_oid,form) \
                 VALUES('frage-1','ws','frage','2026-01-01T00:00:00','a','b','frage')",
                [],
            )
            .unwrap();
        }

        app.run_command("card remove frage-1 a");
        let status = status_of(&app);
        assert!(
            status.contains("Frage-Karte"),
            "Status war {status:?}"
        );
        // Keine Mutation: Frage-Karte bleibt unberuehrt.
        let conn = rusqlite::Connection::open(&store.kartei_path).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM cards WHERE id='frage-1' AND \
                 question_oid='a' AND answer_oid='b'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    /// Argumentfehler: zwei Kennungen noetig, unbekannte Karte sichtbar.
    #[test]
    fn card_remove_argumentfehler() {
        let store = KarteStore::new();
        let mut app = store.app();
        app.run_command("card remove");
        assert!(status_of(&app).contains("zwei Kennungen"));
        app.run_command("card remove nur-eine");
        assert!(status_of(&app).contains("zwei Kennungen"));
        app.run_command("card remove gibtsnicht a");
        assert!(status_of(&app).contains("unbekannt"));
    }
}

/// Lasso (Ziehen auf freier Flaeche): Auswahl aus dem Welt-Rechteck, Klick
/// hebt auf, Ctrl/Shift vereinigt, Esc verwirft.
///
/// Ohne GPU/Fenster: die Mauspfade brauchen einen Viewport
/// ([`App::cursor_world`]), der Test setzt den Lassozustand deshalb so, wie
/// er nach Press+Move stuende, und faehrt das Loslassen direkt. Den vollen
/// Weg mit echten Mausereignissen faehrt der Headless-Smoke
/// (`tools/smoke/smoke_lasso.sh`).
#[cfg(test)]
mod lasso_tests {
    use super::*;
    use std::collections::HashMap;
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    const W: f64 = 60.0;
    const H: f64 = 40.0;

    fn node_at(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement {
            x,
            y,
            w: W,
            h: H,
            z: 0,
            ord: x,
            collapsed: false,
        };
        CanvasNode {
            node,
            placement,
            rect: Rect::new(x, y, W, H),
        }
    }

    /// Abnahme-Szene: drei Notizen bei (0,0), (100,100), (200,0).
    fn app_with_nodes() -> App {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![
                node_at("a", 0.0, 0.0),
                node_at("b", 100.0, 100.0),
                node_at("c", 200.0, 0.0),
            ],
            edges: vec![],
        };
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.scene = Some(Scene::from_canvas_view(&view, false));
        app
    }

    fn ranks(app: &App) -> Vec<usize> {
        let mut ranks: Vec<usize> = app
            .scene
            .as_ref()
            .unwrap()
            .selection()
            .iter()
            .copied()
            .collect();
        ranks.sort_unstable();
        ranks
    }

    fn status(app: &App) -> String {
        app.status.clone().unwrap_or_default()
    }

    /// Abnahme: Lasso (−10,−10)..(150,150) selektiert 2 der 3 Nodes.
    #[test]
    fn lasso_selektiert_zwei_von_drei() {
        let mut app = app_with_nodes();
        app.lasso = Some((-10.0, -10.0, 150.0, 150.0));
        app.finish_lasso();
        assert!(app.lasso.is_none(), "Lasso ist nach dem Loslassen weg");
        assert_eq!(ranks(&app), vec![0, 1]);
        assert!(
            status(&app).contains("2 Node(s) ausgewaehlt"),
            "Status war {:?}",
            status(&app)
        );
    }

    /// Ohne Ziehen (unter der Klickschwelle) bleibt es beim Klick: die
    /// Auswahl faellt weg, das Rechteck faengt nichts.
    #[test]
    fn lasso_klick_hebt_auswahl_auf() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().select_only(2);
        app.lasso = Some((0.0, 0.0, 0.0, 0.0));
        app.finish_lasso();
        assert!(ranks(&app).is_empty());
        assert_eq!(status(&app), "Auswahl aufgehoben");
    }

    /// Ctrl/Shift vereinigen mit der bestehenden Auswahl (ein Rechteck
    /// toggelt nicht); Esc verwirft ein laufendes Lasso ohne Auswahlwirkung.
    #[test]
    fn lasso_mit_ctrl_vereinigt_und_esc_verwirft() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().select_only(2);
        app.modifiers = winit::keyboard::ModifiersState::CONTROL;
        app.lasso = Some((-10.0, -10.0, 150.0, 150.0));
        app.finish_lasso();
        assert_eq!(ranks(&app), vec![0, 1, 2], "Ctrl vereinigt, ersetzt nicht");

        app.lasso = Some((-10.0, -10.0, 150.0, 150.0));
        app.cancel_lasso();
        assert!(app.lasso.is_none(), "Esc wirft das Rechteck weg");
        assert_eq!(ranks(&app), vec![0, 1, 2], "Auswahl bleibt unberuehrt");
        assert_eq!(status(&app), "Lasso abgebrochen");
    }

    /// Der Lasso-Release schreibt die Auswahl-IDs nach
    /// `views.config["selection"]` (echter Store, `StoreWriter`), eine leere
    /// Auswahl entfernt den Schluessel wieder.
    #[test]
    fn lasso_persistiert_auswahl_ids_in_views_config() {
        let store = super::move_to_tests::UmzugStore::new();
        let mut app = store.app();
        // Beide Zettel ("a" bei x=0, "b" bei x=100, je 380 breit) liegen im
        // Rechteck (−10,−10)..(200,200).
        app.lasso = Some((-10.0, -10.0, 200.0, 200.0));
        app.finish_lasso();
        assert_eq!(ranks(&app), vec![0, 1]);

        let config = view_config(&store.path, "view-ws");
        let mut ids: Vec<String> = config["selection"]
            .as_array()
            .expect("selection-Schluessel in views.config")
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        ids.sort();
        assert_eq!(ids, vec!["a".to_string(), "b".to_string()]);

        // Klick (unter der Schwelle) hebt die Auswahl auf — der Schluessel
        // verschwindet wieder, wie beim Bookmark ohne Auswahl.
        app.lasso = Some((0.0, 0.0, 0.0, 0.0));
        app.finish_lasso();
        assert!(ranks(&app).is_empty());
        let config = view_config(&store.path, "view-ws");
        assert!(
            config.get("selection").is_none(),
            "leere Auswahl entfernt den Schluessel: {config:?}"
        );
    }

    /// `views.config` einer View aus dem Store lesen.
    fn view_config(path: &std::path::Path, view_id: &str) -> serde_json::Value {
        let conn = rusqlite::Connection::open(path).unwrap();
        let raw: String = conn
            .query_row(
                "SELECT config FROM views WHERE id=?1",
                rusqlite::params![view_id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&raw).unwrap()
    }
}

/// Mittelklick-Pan (mittlere Taste ziehen): verschiebt nur die Kamera um das
/// Maus-Delta — die Auswahl bleibt unberuehrt, die linke Taste zieht daneben
/// das Lasso. Gezoomt wird ausschliesslich mit dem Rad ([`App::on_wheel`]).
///
/// Ohne GPU/Fenster fahren die Tests die Handler direkt (Druck -> Move ->
/// Loslassen); den vollen Weg mit echten Mausereignissen bis zur
/// persistierten Kamera faehrt `tools/smoke/smoke_pan.sh`.
#[cfg(test)]
mod pan_tests {
    use super::*;
    use std::collections::HashMap;
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    const W: f64 = 60.0;
    const H: f64 = 40.0;

    fn node_at(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement {
            x,
            y,
            w: W,
            h: H,
            z: 0,
            ord: x,
            collapsed: false,
        };
        CanvasNode {
            node,
            placement,
            rect: Rect::new(x, y, W, H),
        }
    }

    fn app_with_nodes() -> App {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![node_at("a", 0.0, 0.0), node_at("b", 100.0, 100.0)],
            edges: vec![],
        };
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.scene = Some(Scene::from_canvas_view(&view, false));
        app
    }

    /// Kameramitte (Weltpunkt unter der Viewport-Mitte) als Tupel.
    fn center(app: &App) -> (f64, f64) {
        let c = app.scene.as_ref().unwrap().camera.center;
        (c.x, c.y)
    }

    /// Abnahme: Middle-Down (100,100), Move (150,150), Middle-Up — die Kamera
    /// wandert um das Delta (der Inhalt folgt der Maus), danach steht sie.
    #[test]
    fn mittelklick_zieht_die_kamera() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().select_only(1);

        app.cursor = PhysicalPosition::new(100.0, 100.0);
        app.begin_middle_pan();
        assert!(app.panning, "Middle-Down startet den Pan");

        app.on_cursor_moved(PhysicalPosition::new(150.0, 150.0));
        assert_eq!(center(&app), (-50.0, -50.0), "Delta 50/50 bei Zoom 1");

        // Middle-Up laeuft ueber denselben Release-Pfad wie die linke Taste.
        app.on_left_release();
        assert!(!app.panning, "Middle-Up beendet den Pan");
        app.on_cursor_moved(PhysicalPosition::new(400.0, 400.0));
        assert_eq!(
            center(&app),
            (-50.0, -50.0),
            "nach dem Loslassen bewegt sich nichts mehr"
        );

        let mut ranks: Vec<usize> = app
            .scene
            .as_ref()
            .unwrap()
            .selection()
            .iter()
            .copied()
            .collect();
        ranks.sort_unstable();
        assert_eq!(ranks, vec![1], "Pan fasst die Auswahl nicht an");
    }

    /// Dasselbe Maus-Delta ist bei Zoom 2 nur halb so weit in der Welt —
    /// gepannt wird in Weltkoordinaten (`Camera::pan_pixels`).
    #[test]
    fn mittelklick_pan_skaliert_mit_dem_zoom() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().camera.zoom = 2.0;
        app.cursor = PhysicalPosition::new(0.0, 0.0);
        app.begin_middle_pan();
        app.on_cursor_moved(PhysicalPosition::new(50.0, -50.0));
        assert_eq!(center(&app), (-25.0, 25.0));
    }
}

/// Zeigermodus des linken Knopfs: Vorgabe, Kreis des Umschalters und die
/// Wirkung je Modus auf den Druck ([`App::begin_gesture`]).
///
/// Ohne GPU/Fenster fahren die Tests den Druckpfad direkt — `begin_gesture`
/// bekommt Weltpunkt und Treffer vom Aufrufer, genau wie `on_left_press` sie
/// aus Kamera und Gitter holt. Den vollen Weg mit echten Mausereignissen
/// faehrt `tools/smoke/smoke_modes.sh`.
#[cfg(test)]
mod pointer_mode_tests {
    use super::*;
    use std::collections::HashMap;
    use thoughtloom_core::{CanvasNode, CanvasView, Node, NodeKind, Placement};

    const W: f64 = 60.0;
    const H: f64 = 40.0;

    fn node_at(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            NodeKind::note(),
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement {
            x,
            y,
            w: W,
            h: H,
            z: 0,
            ord: x,
            collapsed: false,
        };
        CanvasNode {
            node,
            placement,
            rect: Rect::new(x, y, W, H),
        }
    }

    /// Zwei Zettel: `a` bei (0,0), `b` bei (100,100).
    fn app_with_nodes() -> App {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![node_at("a", 0.0, 0.0), node_at("b", 100.0, 100.0)],
            edges: vec![],
        };
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.scene = Some(Scene::from_canvas_view(&view, false));
        app
    }

    /// Rang der Zettel nach ihrer linken oberen Ecke — stabil ueber Mutationen.
    fn rank_at(app: &App, x: f64, y: f64) -> usize {
        let scene = app.scene.as_ref().unwrap();
        (0..scene.len())
            .find(|&rank| {
                scene
                    .node_pos(rank)
                    .map_or(false, |p| (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6)
            })
            .unwrap_or_else(|| panic!("kein Zettel bei {x}/{y}"))
    }

    fn selection(app: &App) -> Vec<usize> {
        let mut ranks: Vec<usize> = app
            .scene
            .as_ref()
            .unwrap()
            .selection()
            .iter()
            .copied()
            .collect();
        ranks.sort_unstable();
        ranks
    }

    fn center(app: &App) -> (f64, f64) {
        let c = app.scene.as_ref().unwrap().camera.center;
        (c.x, c.y)
    }

    /// Die Entscheidung selbst: Auswahl-Modus unterscheidet nach Treffer
    /// (Zettel = Zug, freie Flaeche = Kamera schieben), Box zieht immer ein
    /// Rechteck.
    #[test]
    fn geste_je_modus_und_treffer() {
        assert_eq!(
            pointer_gesture(PointerMode::Select, Some(3)),
            PointerGesture::Drag
        );
        assert_eq!(
            pointer_gesture(PointerMode::Select, None),
            PointerGesture::Pan
        );
        // Box kennt keinen Zettel-Zug: auch mit Treffer ein Rechteck.
        assert_eq!(
            pointer_gesture(PointerMode::Box, Some(3)),
            PointerGesture::Lasso
        );
        assert_eq!(
            pointer_gesture(PointerMode::Box, None),
            PointerGesture::Lasso
        );
    }

    /// Vorgabe ist der Auswahl-Modus (der produktive Griff), und der
    /// Umschalter laeuft im Kreis zurueck — kein Modus ist eine Sackgasse.
    #[test]
    fn vorgabe_ist_auswaehlen_und_der_kreis_schliesst() {
        let app = app_with_nodes();
        assert_eq!(
            app.pointer_mode,
            PointerMode::Select,
            "Vorgabe ist der Auswahl-Modus"
        );
        assert_eq!(PointerMode::Select.next(), PointerMode::Box);
        assert_eq!(PointerMode::Box.next(), PointerMode::Select);
        // Beide Modi sind im Kreis erreichbar (Reihenfolge der Leiste).
        assert_eq!(PointerMode::ALL, [PointerMode::Select, PointerMode::Box]);
    }

    /// Auswahl-Modus: Druck auf einen Zettel startet den Zug und waehlt ihn;
    /// Druck auf freie Flaeche startet den Kamera-Zug.
    #[test]
    fn auswahl_modus_zieht_zettel_und_pannt_auf_freier_flaeche() {
        let mut app = app_with_nodes();
        let rank = rank_at(&app, 0.0, 0.0);
        app.begin_gesture(Point::new(10.0, 10.0), Some(rank), false);
        assert!(app.drag.is_some(), "Treffer startet den Zettel-Zug");
        assert!(app.lasso.is_none());
        assert_eq!(selection(&app), vec![rank]);

        app.drag = None;
        app.begin_gesture(Point::new(500.0, 500.0), None, false);
        assert!(app.drag.is_none(), "freie Flaeche zieht keinen Zettel");
        assert!(
            app.panning,
            "freie Flaeche schiebt die Kamera (derselbe Weg wie die mittlere Taste)"
        );
        assert!(app.lasso.is_none(), "kein Lasso mehr auf freier Flaeche");
    }

    /// Box-Modus: derselbe Druck auf einen Zettel zieht **kein** Zettel-Zug,
    /// sondern ein Auswahl-Rechteck — genau der Grund fuer den Modus
    /// (Karten ueber Zetteln aufziehen).
    #[test]
    fn box_modus_zieht_rechteck_auch_ueber_zetteln() {
        let mut app = app_with_nodes();
        app.set_pointer_mode(PointerMode::Box);
        let rank = rank_at(&app, 0.0, 0.0);

        app.begin_gesture(Point::new(10.0, 10.0), Some(rank), false);
        assert!(app.drag.is_none(), "Box greift keinen Zettel");
        assert!(
            app.lasso.is_some(),
            "Box zieht ein Rechteck — auch ueber einem Zettel"
        );
    }

    /// Freie Flaeche im Auswahl-Modus: der Zug schiebt die Kamera (kein
    /// Zettel-Zug, kein Lasso), die Auswahl bleibt stehen.
    #[test]
    fn freie_flaeche_pannt_und_laesst_die_auswahl_stehen() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().select_only(1);

        app.cursor = PhysicalPosition::new(100.0, 100.0);
        app.begin_gesture(Point::new(500.0, 500.0), None, false);
        assert!(app.panning, "freie Flaeche startet den Kamera-Zug");
        assert!(app.drag.is_none(), "kein Zettel gegriffen");
        assert!(app.lasso.is_none(), "kein Rechteck");

        app.on_cursor_moved(PhysicalPosition::new(150.0, 150.0));
        assert_eq!(center(&app), (-50.0, -50.0), "Delta 50/50 bei Zoom 1");
        app.on_left_release();
        assert!(!app.panning);
        assert_eq!(selection(&app), vec![1], "der Zug fasst die Auswahl nicht an");
    }

    /// Ein Klick auf freie Flaeche (Pan unter der Klickschwelle) hebt die
    /// Auswahl auf — mit Ctrl/Shift bleibt sie stehen.
    #[test]
    fn klick_auf_freie_flaeche_hebt_die_auswahl_auf() {
        let mut app = app_with_nodes();
        app.scene.as_mut().unwrap().select_only(1);

        app.cursor = PhysicalPosition::new(500.0, 500.0);
        app.begin_gesture(Point::new(500.0, 500.0), None, false);
        // Nur ein Pixel: unter der Klickschwelle, also ein Klick.
        app.on_cursor_moved(PhysicalPosition::new(501.0, 500.0));
        app.on_left_release();
        assert!(selection(&app).is_empty(), "Klick auf leere Flaeche waehlt ab");

        // Mit Shift bleibt die Auswahl stehen.
        app.scene.as_mut().unwrap().select_only(1);
        app.modifiers = ModifiersState::SHIFT;
        app.cursor = PhysicalPosition::new(500.0, 500.0);
        app.begin_gesture(Point::new(500.0, 500.0), None, false);
        app.on_left_release();
        assert_eq!(
            selection(&app),
            vec![1],
            "mit Modifikator bleibt die Auswahl"
        );
    }

    /// Der Umschalter setzt den Modus und die Statuszeile — und beendet einen
    /// laufenden Zug (die Geste gehoert dem Modus, in dem sie begann).
    #[test]
    fn umschalter_setzt_modus_status_und_beendet_den_zug() {
        let mut app = app_with_nodes();
        let rank = rank_at(&app, 0.0, 0.0);
        app.begin_gesture(Point::new(10.0, 10.0), Some(rank), false);
        assert!(app.drag.is_some());

        app.cycle_pointer_mode();
        assert_eq!(app.pointer_mode, PointerMode::Box);
        assert!(app.drag.is_none(), "Moduswechsel beendet den laufenden Zug");
        let status = app.status.clone().unwrap_or_default();
        assert!(
            status.starts_with("Zeiger: Box — "),
            "Statuszeile nennt den Modus: {status}"
        );

        app.cycle_pointer_mode();
        assert_eq!(
            app.pointer_mode,
            PointerMode::Select,
            "zwei Schritte sind wieder am Anfang"
        );
    }

    /// Ein laufendes Lasso faellt beim Moduswechsel weg (kein Rechteck, das
    /// ploetzlich eine andere Bedeutung bekommt).
    #[test]
    fn moduswechsel_verwirft_ein_laufendes_lasso() {
        let mut app = app_with_nodes();
        app.set_pointer_mode(PointerMode::Box);
        app.begin_gesture(Point::new(500.0, 500.0), None, false);
        assert!(app.lasso.is_some());
        app.set_pointer_mode(PointerMode::Select);
        assert!(app.lasso.is_none(), "Moduswechsel verwirft das Lasso");
        assert!(!app.panning, "der Wechsel selbst pannt nicht");
    }

    /// Doppelklick bearbeitet nur im Auswahl-Modus: Box zieht ein Rechteck —
    /// dort waere ein Editor-Fenster eine zweite Bedeutung desselben Drucks.
    #[test]
    fn doppelklick_edit_nur_im_auswahl_modus() {
        let mut app = app_with_nodes();
        let rank = rank_at(&app, 0.0, 0.0);
        app.begin_gesture(Point::new(10.0, 10.0), Some(rank), true);
        assert!(app.editor.is_some(), "Auswahl-Modus: Doppelklick editiert");

        let mut app = app_with_nodes();
        app.set_pointer_mode(PointerMode::Box);
        app.begin_gesture(Point::new(10.0, 10.0), Some(rank), true);
        assert!(app.editor.is_none(), "Box: kein Editor");
        assert!(app.lasso.is_some(), "Box: der Druck zieht ein Rechteck");
    }
}

#[cfg(test)]
mod kartei_aktionen_tests {
    use super::*;
    use thoughtloom_kartei::{KarteiStore, RegionRect};

    /// Temporaere Kartei-DB (einmalige Datei je Aufruf, vom OS aufgeraeumt).
    fn temp_db_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "thoughtloom-kartei-aktion-{}.sqlite3",
            uuid::Uuid::new_v4()
        ))
    }

    fn app_mit_kartei() -> (App, String) {
        let mut store = KarteiStore::open(temp_db_path()).expect("Kartei-Store");
        let id = store
            .create_region_card(
                today_local(),
                "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe",
                None,
                &[("a".to_string(), true)],
            )
            .expect("Karte anlegen");
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.kartei = Some(KarteiSession::from_store(store, "main"));
        (app, id)
    }

    /// Der Leisten-Knopf „Loeschen" ist verdrahtet: die Karte verschwindet aus
    /// dem Store (Soft-Delete), nicht nur aus der Anzeige.
    #[test]
    fn loeschen_entfernt_die_karte_aus_dem_store() {
        let (mut app, id) = app_mit_kartei();
        app.kartei_delete(&id);
        let noch_da = app
            .kartei
            .as_ref()
            .and_then(|kartei| kartei.store())
            .and_then(|store| store.card(&id).ok())
            .flatten();
        assert!(noch_da.is_none(), "Karte ist nach dem Loeschen weg");
        assert!(
            app.kartei_cards.iter().all(|card| card.id != id),
            "der Browser listet die Karte nicht mehr"
        );
    }

    /// „Suspendieren" ist verdrahtet: das Flag steht im Store.
    #[test]
    fn suspendieren_setzt_das_stillgelegt_flag() {
        let (mut app, id) = app_mit_kartei();
        app.kartei_suspend(&id);
        let card = app
            .kartei
            .as_ref()
            .and_then(|kartei| kartei.store())
            .and_then(|store| store.card(&id).ok())
            .flatten()
            .expect("Karte noch lesbar (stillgelegt, nicht geloescht)");
        assert!(card.suspended, "Karte ist stillgelegt");
    }

    /// Ohne Kartei-Sitzung wird nichts mutiert und der Grund genannt.
    #[test]
    fn ohne_sitzung_meldet_loeschen_statt_zu_mutieren() {
        let mut app = App::new(Source::synthetic(0), "test".to_string(), false);
        app.kartei_delete("gibtsnicht");
        assert!(
            app.status.clone().unwrap_or_default().contains("keine Sitzung"),
            "Status nennt die fehlende Sitzung: {:?}",
            app.status
        );
    }
}

