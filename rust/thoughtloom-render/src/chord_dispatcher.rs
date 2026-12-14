//! Phase 4: Chord-Dispatcher des Renderers (reine Abbildung, kein Store).
//!
//! Bildet Steno-Eingaben auf die Kommandos ab, die [`crate::app::App`] heute
//! ausfuehren kann: Spawn mit Rolle, Rolle setzen, Kante mit Praedikat, die
//! Kartei-Aktionen (Toggle/Reveal/Review/Skip), die Canvas-Richtungen
//! (Springen/Bewegen/Spawnen je Himmelsrichtung, Edit, Breite, Undo, Fit),
//! die Kamera-Bewegung (Gleiten/Sprung je Hex-Richtung),
//! den Raum-Umzug (`/steno-umzug` → [`Command::MoveWorkspace`]) und die
//! Bookmarks ([`Command::SaveBookmark`]/[`Command::RestoreBookmark`], Slot
//! 1-9 als Argument).
//! Zwei Pfade, eine Tabelle:
//!
//! * **Token-Pfad** ([`parse_line`]): eine `/steno-...`-Zeile in (Token,
//!   Inhalt) zerlegen (Token klein, Rest Inhalt, Default
//!   [`DEFAULT_CONTENT`]) und das Token ueber die `tokens`-Tabelle aus
//!   `chords.json` auf eine Op-Id abbilden.
//! * **Chord-Pfad** ([`dispatch_stroke`]): die rohen Steno-Tasten einer
//!   `StrokeMessage` ([`normalize_chord`]: Duplikate raus, Ordnung nach
//!   [`STENO_ORDER`], mit `+` verbunden) ueber die `chords`-Tabelle derselben
//!   Datei auf eine Token-Zeile abbilden und dann wie oben parsen.
//!
//! Nur die unterstuetzten Familien ergeben ein [`Command`]; alles andere
//! ist ein expliziter [`DispatchError`]: unbekanntes Token, unbekannter Chord,
//! leere Eingabe oder fehlgebildete Argumente (etwa `/steno-review` ohne Grade
//! 0-4) — keine stille No-Ops, kein Raten. Jedes Token der Tabelle dispatcht
//! auch; die Tabelle kennt keine Ops mehr, die dieser Slice nicht ausfuehrt.
//!
//! Geometrie-Varianten der Spawn-Ops (`spawn_chain_down`,
//! `spawn_pipeline_right`, `spawn_branch_child`) landen wie `spawn_free` auf
//! [`Command::Spawn`]: dieser Slice spawnt in der Bildmitte (derselbe Pfad wie
//! `/spawn`), keine erfundenen Positionen. Hardware- oder Abhoer-Smoke gehoert
//! nicht hierher — nur reine Mapping-Tests (siehe `tests` unten).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use thoughtloom_core::Role;

/// Eingebettete Dispatcher-Tabellen (`tokens`, `chords`); geprueft eincheckt
/// unter `rust/thoughtloom-render/chords.json`.
const CHORDS_JSON: &str = include_str!("../chords.json");

/// Standardinhalt, wenn keine Zeile mitkommt (`parse_steno_line`: `neu`).
pub const DEFAULT_CONTENT: &str = "neu";

/// Steno-Reihenfolge wie `tools/steno_engine.py::STENO_ORDER`
/// (`#STKPWHRAO*EUFRPBLGTSDZ`), ausgeschrieben auf die Tastennamen des
/// inputd-Links. Der Daemon sendet lexikographisch sortiert; der Lookup hier
/// ordnet kanonisch, damit `S-+K-` unabhaengig von der Drahtreihenfolge trifft.
pub const STENO_ORDER: &[&str] = &[
    "#", "S-", "T-", "K-", "P-", "W-", "H-", "R-", "A", "O", "*", "E", "U", "-F", "-R", "-P",
    "-B", "-L", "-G", "-T", "-S", "-D", "-Z",
];

/// Kartei-Aktionen, die [`crate::app::App`] heute anbietet
/// (`toggle_kartei`, `kartei_reveal`, `kartei_review`, `kartei_skip`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KarteiAction {
    /// Kartei-Seitenleiste oeffnen/schliessen.
    Toggle,
    /// Naechste verdeckte OID der aktuellen Karte aufdecken.
    Reveal,
    /// Aktuelle Karte mit Grade bewerten und weitergehen (0-4).
    Review {
        /// Bewertung (`Rating::from_grade`: 0-4).
        grade: i64,
    },
    /// Alle verdeckten OIDs der aktuellen Karte auf einmal aufdecken.
    RevealAll,
    /// Loesung der aktuellen Karte separat aufdecken/verbergen (`cards.loesung`,
    /// unabhaengig von den Zetteln). Leere Loesung = sichtbarer No-op.
    Loesung,
    /// Weiter zur naechsten Karte ohne Bewertung.
    Skip,
}

/// Typisiertes Chord-Kommando dieses Slices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Zettel in der Bildmitte anlegen (Rolle und Inhalt wie `/spawn`).
    Spawn {
        /// Rolle als Attributwert (`statement`, `question`, ...).
        role: String,
        /// Inhalt (`neu`, wenn keiner mitkam).
        content: String,
    },
    /// Rolle der Auswahl setzen.
    SetRole {
        /// Rolle als Attributwert.
        role: String,
    },
    /// Kante zwischen genau zwei Ausgewaehlten anlegen (Endpunkte liefert die
    /// Auswahl der App, nicht der Chord).
    Connect {
        /// Praedikat in Normalform (`sys:...`).
        predicate: String,
    },
    /// Kartei-Aktion.
    Kartei(KarteiAction),
    /// Naechste Note im 60°-Sektor (`canvas.jump_*`): Fokus + Kamera.
    Navigate { dx: i32, dy: i32 },
    /// Neue Notiz in Richtung (`canvas.spawn_*`): anlegen + fokussieren.
    SpawnDir { dx: i32, dy: i32 },
    /// Fokussierte Notiz bewegen (`canvas.nudge_*`): `big` = drei Schritte.
    MoveDir { dx: i32, dy: i32, big: bool },
    /// Kamera sanft zur naechsten Note im 60°-Sektor gleiten lassen
    /// (`canvas.fly_*`, Steno `-F` + Richtungstaste).
    ///
    /// Nur die Kamera bewegt sich — Auswahl und Zettel bleiben, wie sie sind
    /// (das Fokussieren ist [`Command::Navigate`]). Das Ziel ist die Mitte der
    /// naechsten Note in Richtung; ohne eine solche Note bleibt es bei einem
    /// sichtbaren No-op.
    Fly { dx: i32, dy: i32 },
    /// Kamera hart zur naechsten Note im 60°-Sektor setzen (`canvas.hop_*`,
    /// Steno `#` + Richtungstaste) — dieselbe Zielwahl wie [`Command::Fly`],
    /// nur ohne Gleiten.
    Hop { dx: i32, dy: i32 },
    /// Fokussierte Notiz bearbeiten (`canvas.edit`).
    Edit,
    /// Fokussierte Notiz breiter/schmaler (`canvas.wider`/`narrower`).
    Wider,
    Narrower,
    /// Letzten Schritt zurueck (`canvas.undo`).
    Undo,
    /// Letzten rueckgaengig gemachten Schritt wiederherstellen (`canvas.redo`).
    Redo,
    /// Alles einpassen (`view.fit`).
    Fit,
    /// Zettel in einen anderen Raum verschieben (`canvas.umzug_dialog`,
    /// Steno `/steno-umzug`).
    ///
    /// Traegt **kein** Argument: den Zielraum liefert die App, die dazu die
    /// Command-Zeile vorbelegt mit `/move-to ` oeffnet — derselbe Schnitt wie
    /// beim Kanten-Chord, dessen Endpunkte die Auswahl stellt.
    MoveWorkspace,
    /// Bookmark speichern (Ctrl+Shift+1-9): Pose + Auswahl in Slot 1-9.
    SaveBookmark(u8),
    /// Bookmark laden (Ctrl+1-9): Pose + Auswahl aus Slot 1-9.
    RestoreBookmark(u8),
    /// Kante von der Quelle zum Ziel (`canvas.link_dialog`, Steno
    /// `/steno-link`): oeffnet die Command-Zeile mit `/link ` — Praedikat und
    /// Ziel tippt der Nutzer, wie bei [`Command::MoveWorkspace`].
    Link,
    /// Neuen Raum anlegen und hineinwechseln (`canvas.new_room`, Steno
    /// `/steno-neuer-raum`). Traegt kein Argument: ohne Namen entsteht die
    /// kleinste freie Zahl; den eigenen Namen tippt `/newroom name`.
    NewRoom,
    /// Zeigermodus des linken Knopfs weiterschalten (`canvas.pointer_mode`,
    /// Steno `/steno-zeigermodus`): Auswaehlen <-> Box. Pan ist keine dritte
    /// Auswahloption; freie Flaeche im Auswahl-Modus und Mittelklick pannt.
    /// Traegt kein Argument.
    PointerMode,
}

/// Warum eine Eingabe kein Kommando ergibt — kein stilles No-Op.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DispatchError {
    /// Leere Eingabe (oder Chord ohne Tasten).
    Empty,
    /// Token weder im Atlas noch in den Phase-4-Extensionen.
    UnknownToken {
        /// Token in Normalform (klein).
        token: String,
    },
    /// Tastenbelegung ohne Eintrag in der `chords`-Tabelle.
    UnknownChord {
        /// Kanonischer Chord ([`normalize_chord`]).
        chord: String,
    },
    /// Token bekannt, Argumente fehlen oder sind unbrauchbar.
    Malformed {
        /// Token in Normalform.
        token: String,
        /// Grund in einem Satz.
        reason: String,
    },
    /// Token bekannt, aber diese Op fuehrt der Slice nicht aus.
    Unsupported {
        /// Token in Normalform.
        token: String,
        /// Op-Id aus der `tokens`-Tabelle.
        op: String,
    },
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DispatchError::Empty => f.write_str("leere Eingabe — kein Kommando"),
            DispatchError::UnknownToken { token } => {
                write!(f, "unbekanntes Token {token} — kein Kommando")
            }
            DispatchError::UnknownChord { chord } => {
                write!(f, "unbelegter Chord {chord} — kein Kommando")
            }
            DispatchError::Malformed { token, reason } => {
                write!(f, "{token}: {reason}")
            }
            DispatchError::Unsupported { token, op } => {
                write!(f, "{token} ({op}) — in diesem Slice nicht umgesetzt")
            }
        }
    }
}

impl std::error::Error for DispatchError {}

/// Geparste Tabellen aus `chords.json`.
struct Tables {
    /// Token (klein) -> Op-Id; `None` = Atlas-Platzhalter ohne Dispatch.
    tokens: HashMap<String, Option<String>>,
    /// Kanonischer Chord -> Token-Zeile (mit Argumenten, etwa
    /// `/steno-review 3`).
    chords: HashMap<String, String>,
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let value: serde_json::Value =
            serde_json::from_str(CHORDS_JSON).expect("chords.json ist gueltiges JSON");
        let tokens = value
            .get("tokens")
            .and_then(|tokens| tokens.as_object())
            .expect("chords.json enthaelt tokens");
        let chords = value
            .get("chords")
            .and_then(|chords| chords.as_object())
            .expect("chords.json enthaelt chords");
        Tables {
            tokens: tokens
                .iter()
                .map(|(token, op)| {
                    let op = match op {
                        serde_json::Value::String(op) => Some(op.clone()),
                        serde_json::Value::Null => None,
                        other => panic!("tokens[{token}] ist String oder null, war {other}"),
                    };
                    (token.to_lowercase(), op)
                })
                .collect(),
            chords: chords
                .iter()
                .map(|(chord, line)| {
                    let line = line
                        .as_str()
                        .unwrap_or_else(|| panic!("chords[{chord}] ist eine Token-Zeile"));
                    (chord.clone(), line.to_string())
                })
                .collect(),
        }
    })
}

/// Rang einer Steno-Taste in [`STENO_ORDER`]; Unbekanntes sortiert hinten
/// (lexikographisch, stabil).
fn order_of(key: &str) -> (usize, &str) {
    match STENO_ORDER.iter().position(|known| *known == key) {
        Some(rank) => (rank, ""),
        None => (STENO_ORDER.len(), key),
    }
}

/// Kanonischer Chord-Schluessel roher Steno-Tasten: Duplikate fallen weg,
/// geordnet nach [`STENO_ORDER`], mit `+` verbunden. Leer bei leerer Eingabe.
///
/// Die Ordnung macht den Lookup reihenfolgenunabhaengig: der Daemon sendet
/// lexikographisch sortiert, `chords.json` schreibt in Steno-Ordnung —
/// beide treffen denselben Schluessel.
pub fn normalize_chord(keys: &[String]) -> String {
    let unique: HashSet<&str> = keys
        .iter()
        .map(String::as_str)
        .filter(|key| !key.is_empty())
        .collect();
    let mut ordered: Vec<&str> = unique.into_iter().collect();
    ordered.sort_by(|left, right| order_of(left).cmp(&order_of(right)));
    ordered.join("+")
}

///Eine `/steno-...`-Zeile in ein [`Command`] zerlegen.
///
/// Token wird kleingeschrieben (`/STENO-FREE` == `/steno-free`), der Rest ist
/// Inhalt wie in `parse_steno_line`. Leere und unbekannte Eingaben sind
/// Fehler, keine No-Ops.
pub fn parse_line(raw: &str) -> Result<Command, DispatchError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(DispatchError::Empty);
    }
    let (token_raw, rest) = match text.split_once(char::is_whitespace) {
        Some((token, rest)) => (token, rest.trim()),
        None => (text, ""),
    };
    let token = token_raw.to_lowercase();
    let op = tables()
        .tokens
        .get(&token)
        .ok_or_else(|| DispatchError::UnknownToken {
            token: token.clone(),
        })?;
    let Some(op) = op else {
        return Err(DispatchError::Malformed {
            token,
            reason: "Platzhalter ohne Dispatch (Rel-Praefix) — kein Kommando".to_string(),
        });
    };
    dispatch_token(&token, op, rest)
}

/// Einen Steno-Chord (rohe Tasten einer `StrokeMessage`) auf ein [`Command`]
/// abbilden. Unbelegte oder leere Chords sind Fehler.
pub fn dispatch_stroke(keys: &[String]) -> Result<Command, DispatchError> {
    let chord = normalize_chord(keys);
    if chord.is_empty() {
        return Err(DispatchError::Empty);
    }
    let line = tables()
        .chords
        .get(&chord)
        .ok_or_else(|| DispatchError::UnknownChord {
            chord: chord.clone(),
        })?;
    parse_line(line)
}

/// Token mit Op-Id und Rest auf ein [`Command`] abbilden.
fn dispatch_token(token: &str, op: &str, rest: &str) -> Result<Command, DispatchError> {
    // Spawn-Geometrie faellt auf die Bildmitte zusammen (derselbe Pfad wie
    // `/spawn`); keine erfundenen Positionen.
    if matches!(
        op,
        "graph.spawn_chain_down"
            | "graph.spawn_pipeline_right"
            | "graph.spawn_branch_child"
            | "graph.spawn_free"
    ) {
        let (role, content) = spawn_args(rest);
        return Ok(Command::Spawn { role, content });
    }
    if let Some(role) = op.strip_prefix("graph.set_role_") {
        if !rest.is_empty() {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: "Rollen-Chord traegt keine Argumente".to_string(),
            });
        }
        return Ok(Command::SetRole {
            role: role.to_string(),
        });
    }
    if let Some(rel) = op.strip_prefix("graph.spawn_rel_") {
        let Some(predicate) = rel_predicate(rel) else {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: format!("unbekannte Relation {rel}"),
            });
        };
        if !rest.is_empty() {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: "Rel-Chord traegt keine Argumente (Endpunkte liefert die Auswahl)"
                    .to_string(),
            });
        }
        return Ok(Command::Connect { predicate });
    }
    // Canvas-Richtungen (Phase 5): Springen/Bewegen/Spawnen je Himmelsrichtung,
    // Editieren, Breite, Undo, Fit. `b`-Nudges sind drei Schritte.
    if let Some(dir) = op.strip_prefix("canvas.jump_") {
        let Some(dir) = compass(dir) else {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: format!("unbekannte Richtung {dir}"),
            });
        };
        reject_rest(token, rest)?;
        return Ok(Command::Navigate { dx: dir.0, dy: dir.1 });
    }
    if let Some(dir) = op.strip_prefix("canvas.spawn_") {
        let Some(dir) = compass(dir) else {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: format!("unbekannte Richtung {dir}"),
            });
        };
        reject_rest(token, rest)?;
        return Ok(Command::SpawnDir { dx: dir.0, dy: dir.1 });
    }
    if let Some(nudge) = op.strip_prefix("canvas.nudge_") {
        let (big, dir) = match nudge.strip_prefix('b') {
            Some(rest) => (true, rest),
            None => (false, nudge),
        };
        let Some(dir) = compass(dir) else {
            return Err(DispatchError::Malformed {
                token: token.to_string(),
                reason: format!("unbekannte Richtung {nudge}"),
            });
        };
        reject_rest(token, rest)?;
        return Ok(Command::MoveDir {
            dx: dir.0,
            dy: dir.1,
            big,
        });
    }
    // Kamera-Bewegung (Phase 9): gleiten (`canvas.fly_*`) und springen
    // (`canvas.hop_*`) je Hex-Richtung.
    if let Some(dir) = op.strip_prefix("canvas.fly_") {
        if let Some(dir) = hex_dir(dir) {
            reject_rest(token, rest)?;
            return Ok(Command::Fly {
                dx: dir.0,
                dy: dir.1,
            });
        }
    }
    if let Some(dir) = op.strip_prefix("canvas.hop_") {
        if let Some(dir) = hex_dir(dir) {
            reject_rest(token, rest)?;
            return Ok(Command::Hop {
                dx: dir.0,
                dy: dir.1,
            });
        }
    }
    match op {
        "canvas.edit" => {
            reject_rest(token, rest)?;
            Ok(Command::Edit)
        }
        "canvas.wider" => {
            reject_rest(token, rest)?;
            Ok(Command::Wider)
        }
        "canvas.narrower" => {
            reject_rest(token, rest)?;
            Ok(Command::Narrower)
        }
        "canvas.undo" => {
            reject_rest(token, rest)?;
            Ok(Command::Undo)
        }
        "canvas.redo" => {
            reject_rest(token, rest)?;
            Ok(Command::Redo)
        }
        "view.fit" => {
            reject_rest(token, rest)?;
            Ok(Command::Fit)
        }
        "canvas.umzug_dialog" => {
            reject_rest(token, rest)?;
            Ok(Command::MoveWorkspace)
        }
        "canvas.link_dialog" => {
            reject_rest(token, rest)?;
            Ok(Command::Link)
        }
        "canvas.new_room" => {
            reject_rest(token, rest)?;
            Ok(Command::NewRoom)
        }
        "canvas.pointer_mode" => {
            reject_rest(token, rest)?;
            Ok(Command::PointerMode)
        }
        "kartei.toggle" => {
            reject_rest(token, rest)?;
            Ok(Command::Kartei(KarteiAction::Toggle))
        }
        "kartei.reveal" => {
            reject_rest(token, rest)?;
            Ok(Command::Kartei(KarteiAction::Reveal))
        }
        "kartei.reveal_all" => {
            reject_rest(token, rest)?;
            Ok(Command::Kartei(KarteiAction::RevealAll))
        }
        "kartei.loesung" => {
            reject_rest(token, rest)?;
            Ok(Command::Kartei(KarteiAction::Loesung))
        }
        "kartei.skip" => {
            reject_rest(token, rest)?;
            Ok(Command::Kartei(KarteiAction::Skip))
        }
        "kartei.review" => {
            let grade = rest.parse::<i64>().map_err(|_| DispatchError::Malformed {
                token: token.to_string(),
                reason: "/steno-review <grade> mit Grade 0-4 erwartet".to_string(),
            })?;
            if !(0..=4).contains(&grade) {
                return Err(DispatchError::Malformed {
                    token: token.to_string(),
                    reason: "/steno-review <grade> mit Grade 0-4 erwartet".to_string(),
                });
            }
            Ok(Command::Kartei(KarteiAction::Review { grade }))
        }
        // Bookmarks (Pose + Auswahl je Slot 1-9). Beide Ops tragen den Slot
        // als Argument: ohne ihn gaebe es keine Slot-Wahl, und ein Default
        // waere geraten. Tokens: `/steno-merken` (Atlas) und `/steno-goto`
        // (Rust-Extension). Beide bleiben bewusst ohne Chord: das Steno-Board
        // hat keine Ziffern, ein Chord koennte den Slot also nicht tragen
        // (vgl. `_meta.phase11` in `chords.json`). Die 9 Slots erreichen die
        // Zifferntasten (Ctrl+Shift+1-9 / Ctrl+1-9, `app.rs`).
        "view.bookmark_add" => Ok(Command::SaveBookmark(bookmark_slot(token, rest)?)),
        "canvas.bookmark_goto" => Ok(Command::RestoreBookmark(bookmark_slot(token, rest)?)),
        _ => Err(DispatchError::Unsupported {
            token: token.to_string(),
            op: op.to_string(),
        }),
    }
}

/// Bookmark-Slot aus dem Argument eines Bookmark-Chords (`1`-`9`).
///
/// Nur der explizite Slot ist ein Kommando: ein fehlendes oder
/// unbrauchbares Argument ist ein [`DispatchError::Malformed`], kein
/// stiller Default auf einen bestimmten Slot (sonst ueberschriebe ein
/// verstuemmelter Chord einen fremden Merker).
fn bookmark_slot(token: &str, rest: &str) -> Result<u8, DispatchError> {
    let malformed = || DispatchError::Malformed {
        token: token.to_string(),
        reason: "Bookmark-Slot 1-9 erwartet (z. B. /steno-merken 5)".to_string(),
    };
    let slot = rest.parse::<u8>().map_err(|_| malformed())?;
    if (1..=9).contains(&slot) {
        Ok(slot)
    } else {
        Err(malformed())
    }
}

/// Himmelsrichtung (`jump`/`spawn`/`nudge`-Suffix) als Einheitsvektor
/// (y nach unten, Kompass): 6 Hex-Richtungen (N, NE, SE, S, SW, NW).
/// Aliase `u`=N, `d`=S bleiben fuer Abwaertskompatibilitaet.
fn compass(dir: &str) -> Option<(i32, i32)> {
    match dir {
        "n" | "u" => Some((0, -1)),
        "ne" => Some((1, -1)),
        "se" => Some((1, 1)),
        "s" | "d" => Some((0, 1)),
        "sw" => Some((-1, 1)),
        "nw" => Some((-1, -1)),
        _ => None,
    }
}

/// Richtung eines Fly-/Hop-Ops: nur die sechs Hex-Richtungen. Die Aliase
/// `u`/`d` (Abwaertskompatibilitaet der Sprung-Tokens) und die Alt-Tokens
/// (`fly_l`, `fly_r`, `fly_u`, `fly_d`, `fly_stop`, `hop_e`,
/// `hop_w`) sind keine Hex-Richtungen und ergeben hier `None` — der Dispatcher
/// laesst sie damit als [`DispatchError::Unsupported`] stehen.
fn hex_dir(dir: &str) -> Option<(i32, i32)> {
    match dir {
        "n" | "ne" | "se" | "s" | "sw" | "nw" => compass(dir),
        _ => None,
    }
}

/// Kein Rest erlaubt (Rollen-, Rel- und Kartei-Chords ohne Auswahl-Endpunkte
/// im Chord selbst).
fn reject_rest(token: &str, rest: &str) -> Result<(), DispatchError> {
    if rest.is_empty() {
        Ok(())
    } else {
        Err(DispatchError::Malformed {
            token: token.to_string(),
            reason: "Chord traegt keine Argumente".to_string(),
        })
    }
}

/// Spawn-Rest in (Rolle, Inhalt): fuehrendes bekanntes Rollenwort gilt als
/// Rolle (wie `/spawn [rolle] text`), sonst Default `statement`; leer heisst
/// [`DEFAULT_CONTENT`].
fn spawn_args(rest: &str) -> (String, String) {
    if rest.is_empty() {
        return ("statement".to_string(), DEFAULT_CONTENT.to_string());
    }
    match rest.split_once(char::is_whitespace) {
        Some((first, tail)) => {
            let lower = first.to_ascii_lowercase();
            if Role::is_known(&lower) {
                let content = tail.trim_start();
                (
                    lower,
                    if content.is_empty() {
                        DEFAULT_CONTENT.to_string()
                    } else {
                        content.to_string()
                    },
                )
            } else {
                ("statement".to_string(), rest.to_string())
            }
        }
        None => {
            let lower = rest.to_ascii_lowercase();
            if Role::is_known(&lower) {
                (lower, DEFAULT_CONTENT.to_string())
            } else {
                ("statement".to_string(), rest.to_string())
            }
        }
    }
}

/// Rel-Name des Atlas (`spawn_rel_*` ohne Praefix) in Keeper-Praedikat.
/// `part` und `conflict` heissen im Keeper anders (`sys:part_of`,
/// `sys:conflicts`).
fn rel_predicate(rel: &str) -> Option<String> {
    let predicate = match rel {
        "because" => "sys:because",
        "example" => "sys:example",
        "conflict" => "sys:conflicts",
        "child" => "sys:child",
        "part" => "sys:part_of",
        "alternative" => "sys:alternative",
        "relates" => "sys:relates",
        "causes" => "sys:causes",
        "pipeline" => "sys:pipeline",
        _ => return None,
    };
    Some(predicate.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn chord_sortiert_nach_steno_order_reihenfolge_unabhaengig() {
        assert_eq!(normalize_chord(&keys(&["S-", "T-"])), "S-+T-");
        assert_eq!(normalize_chord(&keys(&["T-", "S-"])), "S-+T-");
        assert_eq!(normalize_chord(&keys(&["K-", "S-"])), "S-+K-");
        assert_eq!(normalize_chord(&keys(&["T-", "K-"])), "T-+K-");
        assert_eq!(normalize_chord(&keys(&[])), "");
        assert_eq!(
            normalize_chord(&keys(&["S-", "S-", "T-"])),
            "S-+T-",
            "Duplikate fallen weg"
        );
    }

    #[test]
    fn rollen_chords_setzen_rollen() {
        assert_eq!(
            dispatch_stroke(&keys(&["S-"])),
            Ok(Command::SetRole {
                role: "statement".to_string()
            })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["R-"])),
            Ok(Command::SetRole {
                role: "beleg".to_string()
            })
        );
        // Drahtreihenfolge ist egal (Daemon sortiert lexikographisch).
        assert_eq!(
            dispatch_stroke(&keys(&["K-", "S-"])),
            Ok(Command::SetRole {
                role: "entscheidung".to_string()
            })
        );
    }

    #[test]
    fn kanten_chords_verbinden_mit_keeper_praedikat() {
        assert_eq!(
            dispatch_stroke(&keys(&["T-", "K-"])),
            Ok(Command::Connect {
                predicate: "sys:child".to_string()
            })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["P-", "W-"])),
            Ok(Command::Connect {
                predicate: "sys:part_of".to_string()
            })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["T-", "H-"])),
            Ok(Command::Connect {
                predicate: "sys:conflicts".to_string()
            })
        );
    }

    #[test]
    fn vokal_chords_spawnen_mit_rolle() {
        assert_eq!(
            dispatch_stroke(&keys(&["A"])),
            Ok(Command::Spawn {
                role: "statement".to_string(),
                content: DEFAULT_CONTENT.to_string(),
            })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["O"])),
            Ok(Command::Spawn {
                role: "question".to_string(),
                content: DEFAULT_CONTENT.to_string(),
            })
        );
    }

    #[test]
    fn kartei_chords_mappen_auf_kartei_aktionen() {
        assert_eq!(
            dispatch_stroke(&keys(&["-F"])),
            Ok(Command::Kartei(KarteiAction::Toggle))
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-R"])),
            Ok(Command::Kartei(KarteiAction::Reveal))
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-P"])),
            Ok(Command::Kartei(KarteiAction::Skip))
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-B"])),
            Ok(Command::Kartei(KarteiAction::Review { grade: 3 }))
        );
    }

    #[test]
    fn token_gross_klein_unabhaengig_spawn_default() {
        assert_eq!(
            parse_line("/STENO-FREE"),
            Ok(Command::Spawn {
                role: "statement".to_string(),
                content: DEFAULT_CONTENT.to_string(),
            })
        );
        assert_eq!(
            parse_line("/steno-free question Was tun?"),
            Ok(Command::Spawn {
                role: "question".to_string(),
                content: "Was tun?".to_string(),
            })
        );
        // Geometrie-Varianten spawnen mittig wie /steno-free.
        assert_eq!(
            parse_line("/steno-chain"),
            Ok(Command::Spawn {
                role: "statement".to_string(),
                content: DEFAULT_CONTENT.to_string(),
            })
        );
    }

    #[test]
    fn review_braucht_grade_0_bis_4() {
        assert_eq!(
            parse_line("/steno-review 3"),
            Ok(Command::Kartei(KarteiAction::Review { grade: 3 }))
        );
        assert!(matches!(
            parse_line("/steno-review"),
            Err(DispatchError::Malformed { .. })
        ));
        assert!(matches!(
            parse_line("/steno-review 5"),
            Err(DispatchError::Malformed { .. })
        ));
        assert!(matches!(
            parse_line("/steno-review gut"),
            Err(DispatchError::Malformed { .. })
        ));
    }

    #[test]
    fn leere_unbekannte_chords_sind_fehler() {
        assert_eq!(parse_line(""), Err(DispatchError::Empty));
        assert_eq!(parse_line("   "), Err(DispatchError::Empty));
        assert_eq!(dispatch_stroke(&[]), Err(DispatchError::Empty));
        assert_eq!(
            dispatch_stroke(&keys(&["-Z"])),
            Err(DispatchError::UnknownChord {
                chord: "-Z".to_string()
            })
        );
        assert_eq!(
            parse_line("/steno-quatsch foo"),
            Err(DispatchError::UnknownToken {
                token: "/steno-quatsch".to_string()
            })
        );
    }

    #[test]
    fn alle_chord_schluessel_sind_kanonisch() {
        // Faengt verdrehte Schreibungen (etwa "-F+-L-" statt "-F+-L" oder
        // "U+*" statt "*+U") — der Lookup traefe sie nie.
        for chord in tables().chords.keys() {
            let keys: Vec<String> = chord.split('+').map(str::to_string).collect();
            assert_eq!(normalize_chord(&keys), *chord, "Chord {chord} nicht kanonisch");
        }
    }

    #[test]
    fn jeder_chord_eintrag_loest_seinen_token_aus() {
        // Die Kanonik-Pruefung oben faengt verdrehte Schluessel; hier geht es
        // um die andere Haelfte: ein Tippfehler im *Wert* (etwa
        // "/steno-jupm-n") ergaebe einen Chord, der beim Tippen still nichts
        // tut. Geprueft wird der volle Weg Schluessel -> keys-Liste ->
        // Command und derselbe Token als Zeile -> Command: genau der Draht,
        // den lapwing-desktop schickt. Argumente wie "/steno-review 3" sind
        // enthalten, deshalb wird das Command verglichen, nicht der String.
        for (chord, token) in &tables().chords {
            let keys: Vec<String> = chord.split('+').map(str::to_string).collect();
            let command = dispatch_stroke(&keys)
                .unwrap_or_else(|e| panic!("Chord {chord} dispatcht nicht: {e:?}"));
            assert_eq!(
                parse_line(token),
                Ok(command),
                "Chord {chord} und Token {token} ergeben verschiedene Kommandos"
            );
        }
    }

    /// Jede Op der `tokens`-Tabelle hat einen Dispatch-Pfad. Ein Token ohne
    /// (brauchbares) Argument darf `Malformed` sein — etwa `/steno-review`
    /// ohne Grade —, aber nie `Unsupported`: sonst stuende in `chords.json`
    /// eine Op, die dieser Slice nicht ausfuehrt.
    #[test]
    fn keine_token_op_bleibt_unsupported() {
        for (token, _op) in &tables().tokens {
            let ergebnis = parse_line(token);
            if let Err(DispatchError::Unsupported { op, .. }) = &ergebnis {
                panic!("Token {token} landet in Unsupported ({op})");
            }
            assert!(
                !matches!(ergebnis, Err(DispatchError::UnknownToken { .. })),
                "Token {token} fehlt in der Tabelle"
            );
        }
    }

    #[test]
    fn richtungs_chords_springen_bewegen_spawnen() {
        // 6 Hex-Richtungen: K-Reihe = Nord/Nordost/Nordwest, F-Reihe = Sued/Suedost/Suedwest.
        assert_eq!(
            dispatch_stroke(&keys(&["W-", "K-"])),
            Ok(Command::Navigate { dx: 0, dy: -1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-L", "-F"])),
            Ok(Command::Navigate { dx: 0, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["K-", "H-"])),
            Ok(Command::Navigate { dx: 1, dy: -1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "-B"])),
            Ok(Command::Navigate { dx: 1, dy: 1 })
        );
        // Stern = anfassen (bewegen), Raute = neu (spawnen).
        assert_eq!(
            dispatch_stroke(&keys(&["K-", "W-", "*"])),
            Ok(Command::MoveDir {
                dx: 0,
                dy: -1,
                big: false
            })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "K-", "W-"])),
            Ok(Command::SpawnDir { dx: 0, dy: -1 })
        );
        assert_eq!(dispatch_stroke(&keys(&["*"])), Ok(Command::Edit));
        assert_eq!(dispatch_stroke(&keys(&["A", "*"])), Ok(Command::Wider));
        assert_eq!(
            dispatch_stroke(&keys(&["O", "*"])),
            Ok(Command::Narrower)
        );
        assert_eq!(dispatch_stroke(&keys(&["U", "*"])), Ok(Command::Undo));
        assert_eq!(dispatch_stroke(&keys(&["O", "E"])), Ok(Command::Fit));
    }

    #[test]
    fn richtungs_tokens_ohne_chord() {
        // 6 Hex-Richtungen bleiben addressierbar per Token (ohne Chord).
        assert_eq!(
            parse_line("/steno-jump-se"),
            Ok(Command::Navigate { dx: 1, dy: 1 })
        );
        assert_eq!(
            parse_line("/steno-jump-n"),
            Ok(Command::Navigate { dx: 0, dy: -1 })
        );
        assert_eq!(
            parse_line("/steno-spawn-sw"),
            Ok(Command::SpawnDir { dx: -1, dy: 1 })
        );
        assert_eq!(
            parse_line("/steno-move-u"),
            Ok(Command::MoveDir {
                dx: 0,
                dy: -1,
                big: false
            })
        );
        assert_eq!(
            parse_line("/steno-move-bne"),
            Ok(Command::MoveDir {
                dx: 1,
                dy: -1,
                big: true
            })
        );
        assert_eq!(parse_line("/steno-edit"), Ok(Command::Edit));
        assert_eq!(parse_line("/steno-wider"), Ok(Command::Wider));
        assert_eq!(
            parse_line("/steno-narrower"),
            Ok(Command::Narrower)
        );
        assert_eq!(parse_line("/steno-undo"), Ok(Command::Undo));
        assert_eq!(parse_line("/steno-fit"), Ok(Command::Fit));
    }

    #[test]
    fn fly_chord_gleitet_die_kamera_je_hex_richtung() {
        // Akzeptanz: der Chord `-F+K-` (Draht-Reihenfolge des Daemons;
        // kanonisch steht er als `K-+-F` in der Tabelle) gleitet nach Norden.
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "K-"])),
            Ok(Command::Fly { dx: 0, dy: -1 })
        );
        // Die uebrigen fuenf Hex-Richtungen folgen derselben Reihe.
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "P-"])),
            Ok(Command::Fly { dx: 1, dy: -1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "W-"])),
            Ok(Command::Fly { dx: 1, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "H-"])),
            Ok(Command::Fly { dx: 0, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "R-"])),
            Ok(Command::Fly { dx: -1, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["-F", "S-"])),
            Ok(Command::Fly { dx: -1, dy: -1 })
        );
        // Derselbe Weg per Token (ohne Chord).
        assert_eq!(
            parse_line("/steno-fly-ne"),
            Ok(Command::Fly { dx: 1, dy: -1 })
        );
        // Ein Gleit-Chord traegt kein Argument.
        assert!(matches!(
            parse_line("/steno-fly-n jetzt"),
            Err(DispatchError::Malformed { .. })
        ));
    }

    #[test]
    fn hop_chord_springt_die_kamera_je_hex_richtung() {
        assert_eq!(
            dispatch_stroke(&keys(&["#", "K-"])),
            Ok(Command::Hop { dx: 0, dy: -1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "P-"])),
            Ok(Command::Hop { dx: 1, dy: -1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "W-"])),
            Ok(Command::Hop { dx: 1, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "H-"])),
            Ok(Command::Hop { dx: 0, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "R-"])),
            Ok(Command::Hop { dx: -1, dy: 1 })
        );
        assert_eq!(
            dispatch_stroke(&keys(&["#", "S-"])),
            Ok(Command::Hop { dx: -1, dy: -1 })
        );
        // Der Token-Pfad liefert dasselbe Kommando.
        assert_eq!(
            parse_line("/steno-hop-s"),
            Ok(Command::Hop { dx: 0, dy: 1 })
        );
    }

    #[test]
    fn umzug_token_ergibt_raumwechsel_kommando() {
        // `/steno-umzug` steht schon in der Token-Tabelle und zeigt auf
        // `canvas.umzug_dialog` — hier wird es
        // erstmals dispatcht. Der Chord traegt kein Argument: den Zielraum
        // fragt die App nach (`/move-to <raum>`).
        assert_eq!(
            parse_line("/steno-umzug"),
            Ok(Command::MoveWorkspace)
        );
        assert_eq!(
            parse_line("/STENO-UMZUG"),
            Ok(Command::MoveWorkspace),
            "Token klein geschrieben unabhaengig"
        );
    }

    #[test]
    fn umzug_mit_argument_ist_fehler() {
        // Anders als `/steno-review 3` traegt dieser Chord kein Argument;
        // still schlucken waere ein Raten des Zielraums.
        assert!(matches!(
            parse_line("/steno-umzug main"),
            Err(DispatchError::Malformed { .. })
        ));
    }

    /// Zeigermodus-Chord: `-S` (Einzeldruck, rechte Hand) schaltet den
    /// Zeigermodus des linken Knopfs. Der Drahtweg (Daemon sortiert
    /// lexikographisch) und der Token-Pfad ergeben dasselbe Kommando.
    #[test]
    fn zeigermodus_chord_und_token_ergeben_dasselbe_kommando() {
        assert_eq!(
            dispatch_stroke(&keys(&["-S"])),
            Ok(Command::PointerMode),
            "Steno -S schaltet den Zeigermodus"
        );
        assert_eq!(
            parse_line("/steno-zeigermodus"),
            Ok(Command::PointerMode),
            "Token-Pfad ergibt dasselbe Kommando"
        );
        // Kein Argument: die Wahl trifft der Umschalter (Kreis), nicht die
        // Zeile — ein angehaengtes Wort ist ein Fehler, kein stiller Default.
        assert!(matches!(
            parse_line("/steno-zeigermodus pan"),
            Err(DispatchError::Malformed { .. })
        ));
    }

    /// Ein Token, das nicht im Atlas steht, ist ein Fehler — kein stiller
    /// Default und keine geratene Op.
    #[test]
    fn unbekanntes_token_ist_ein_fehler() {
        assert!(matches!(
            parse_line("/steno-gibtsnicht"),
            Err(DispatchError::UnknownToken { .. })
        ));
        assert!(matches!(
            parse_line("/steno-role-statement extra"),
            Err(DispatchError::Malformed { .. })
        ));
    }

    #[test]
    fn bookmark_chords_tragen_den_slot_als_argument() {
        // Beide Bookmark-Kommandos entstehen aus einem Token-Pfad; der Slot
        // 1-9 ist Argument, kein Default.
        assert_eq!(
            parse_line("/steno-merken 5"),
            Ok(Command::SaveBookmark(5)),
            "/steno-merken ist die Atlas-Op view.bookmark_add"
        );
        assert_eq!(
            parse_line("/STENO-MERKEN 9"),
            Ok(Command::SaveBookmark(9)),
            "Token klein geschrieben unabhaengig"
        );
        // Anspringen laeuft ueber `canvas.bookmark_goto`.
        assert_eq!(
            dispatch_token("/steno-x", "canvas.bookmark_goto", "1"),
            Ok(Command::RestoreBookmark(1)),
            "Op-Id fuers Anspringen"
        );
        assert_eq!(
            dispatch_token("/steno-x", "canvas.bookmark_goto", "9"),
            Ok(Command::RestoreBookmark(9))
        );
    }

    #[test]
    fn bookmark_ohne_brauchbaren_slot_ist_fehler() {
        // Kein Default, kein stiller Griff auf einen fremden Slot: fehlendes,
        // nichtnumerisches und ausserhalb 1-9 liegendes Argument sind Fehler.
        for rest in ["", "0", "10", "255", "gut", "-1", "5 6"] {
            assert!(
                matches!(
                    dispatch_token("/steno-merken", "view.bookmark_add", rest),
                    Err(DispatchError::Malformed { .. })
                ),
                "/steno-merken {rest:?} muss ein Fehler sein"
            );
            assert!(
                matches!(
                    dispatch_token("/steno-x", "canvas.bookmark_goto", rest),
                    Err(DispatchError::Malformed { .. })
                ),
                "bookmark_goto {rest:?} muss ein Fehler sein"
            );
        }
    }

    /// Der Anspring-Token `/steno-goto` ist die Rust-Extension zu
    /// `canvas.bookmark_goto` (vgl. `_meta.phase11` in `chords.json`): derselbe
    /// Draht wie `/steno-merken`, nur ueber die Token-Tabelle statt direkt
    /// ueber `dispatch_token`. Beide Bookmarks tragen den Slot als Argument;
    /// einen Chord haben sie bewusst nicht, weil das Steno-Board keine Ziffern
    /// hat und ein Chord den Slot nicht tragen koennte.
    #[test]
    fn goto_token_springt_slot_an_und_hat_keinen_chord() {
        assert_eq!(
            parse_line("/steno-goto 3"),
            Ok(Command::RestoreBookmark(3)),
            "/steno-goto ist die Op canvas.bookmark_goto"
        );
        assert_eq!(
            parse_line("/STENO-GOTO 9"),
            Ok(Command::RestoreBookmark(9)),
            "Token klein geschrieben unabhaengig"
        );
        assert!(matches!(
            parse_line("/steno-goto"),
            Err(DispatchError::Malformed { .. })
        ));
        // Ein freier rechter-Hand-Chord (`-D` traegt heute keinen Eintrag)
        // darf ebenfalls kein Bookmark ausloesen: erfundene Chords gibt es
        // nicht.
        assert!(
            !matches!(
                dispatch_stroke(&keys(&["-D"])),
                Ok(Command::SaveBookmark(_)) | Ok(Command::RestoreBookmark(_))
            ),
            "-D darf kein Bookmark-Kommando tragen"
        );
        // Und kein Chord der Tabelle loest ein Bookmark-Kommando aus (der
        // Slot kaeme sonst aus dem Nichts).
        for chord in tables().chords.keys() {
            let keys: Vec<String> = chord.split('+').map(str::to_string).collect();
            let command = dispatch_stroke(&keys)
                .unwrap_or_else(|e| panic!("Chord {chord} dispatcht nicht: {e:?}"));
            assert!(
                !matches!(
                    command,
                    Command::SaveBookmark(_) | Command::RestoreBookmark(_)
                ),
                "Bookmark-Chord {chord} erfindet eine Slot-Wahl"
            );
        }
    }

    #[test]
    fn bookmark_chords_sind_canonical_wenn_sie_kommen() {
        // Guard fuer den Chord-Pfad: sobald PrincipalChicken Bookmark-Chords
        // in `chords.json` eintraegt, muessen sie kanonisch sein und ueber
        // `dispatch_stroke` genau dasselbe Kommando ergeben wie ihre
        // Token-Zeile (der Durchlauf oben `jeder_chord_eintrag_loest_seinen_
        // token_aus` deckt neue Eintraege automatisch mit ab).
        for (chord, token) in &tables().chords {
            if !token.contains("bookmark") {
                continue;
            }
            let keys: Vec<String> = chord.split('+').map(str::to_string).collect();
            assert_eq!(normalize_chord(&keys), *chord, "Chord {chord} nicht kanonisch");
            assert_eq!(
                dispatch_stroke(&keys),
                parse_line(token),
                "Chord {chord} und Token {token} ergeben verschiedene Kommandos"
            );
        }
    }
}
