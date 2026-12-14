//! Datenstrukturen der Kartei: Karte, Region, Kartenform, Node-Darstellung.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::fsrs::Rating;

/// Ein Ausschnitt des Graphen in Szenenkoordinaten.
///
/// Wird in `cards.region` als JSON-Text abgelegt — und genau so wieder
/// gelesen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegionRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Kartenform der Region-Karte.
///
/// `Kontext` = Zettel im Kontext (`huelle`), `Gegend` = nur Silhouetten
/// (`block`). Die Darstellung selbst entscheidet
/// [`crate::live::scene_for_card`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Kontext,
    Gegend,
}

impl Form {
    /// Der Text, wie er in `cards.form` steht.
    pub fn as_str(self) -> &'static str {
        match self {
            Form::Kontext => "kontext",
            Form::Gegend => "gegend",
        }
    }

    /// Liest die Spalte.
    ///
    /// `cards.form` traegt bei Frage-Karten `"frage"` (zusammen mit
    /// `kind='frage'`) — verglichen wird aber nur auf `== "gegend"`, und
    /// **alles andere** gilt wie `Kontext`. Ein unbekannter Text wird deshalb
    /// wie `Kontext` gelesen; `None` bleibt `None` (die Spalte ist bei
    /// Nicht-Region-Karten schlicht leer). Nur der leere String ist kein
    /// Wert — der kommt aus `Some("")` und wird vom Aufrufer zu `None`.
    pub fn parse(text: &str) -> Form {
        match text {
            "gegend" => Form::Gegend,
            _ => Form::Kontext,
        }
    }
}

/// Darstellung eines Zettels in der Karte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeMode {
    /// Rahmen, Farbe, Text, Marker — wie der Canvas.
    Voll,
    /// Rahmen + Farbe, **kein** Text (Kontext-Form).
    Huelle,
    /// Farbblock, kein Text, kein Rahmen (Gegend-Form).
    Block,
}

impl NodeMode {
    /// Zahlenwert fuer das Instanzfeld im Renderer (Shader-Vertrag).
    ///
    /// `0.0` = voll, `1.0` = Huelle, `2.0` = Block. Die Zuordnung ist
    /// Vertragsbestandteil zwischen `app.rs` und `shader.wgsl`.
    pub fn shader_value(self) -> f32 {
        match self {
            NodeMode::Voll => 0.0,
            NodeMode::Huelle => 1.0,
            NodeMode::Block => 2.0,
        }
    }
}

/// Eine Karte samt Lernstand (Zeile aus `cards` plus `schedule`).
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub workspace: String,
    pub kind: String,
    pub question_oid: Option<String>,
    pub answer_oid: Option<String>,
    pub region: Option<RegionRect>,
    pub form: Option<Form>,
    pub suspended: bool,
    pub stage: i64,
    pub deleted: bool,
    pub frage_text: Option<String>,
    /// Aufgabenstellung der Karte (Pflicht beim Anlegen, siehe
    /// [`crate::KarteiStore::create_region_card`]). Beim Lernen steht sie
    /// ueber dem Zettelnetz.
    pub aufgabe: Option<String>,
    /// Loesung der Karte. `None` heisst: es gibt keine — dann wird beim
    /// Lernen nur aufgedeckt.
    pub loesung: Option<String>,
    /// ISO-Datum `YYYY-MM-DD`, faellig oder frueher = heute faellig.
    pub due: String,
    pub interval: i64,
    pub resets: i64,
    pub last_review: Option<NaiveDate>,
    pub stability: Option<f64>,
    pub difficulty: Option<f64>,
    /// Verdeckte Object-IDs aus `card_items` (`hidden=1`).
    pub hidden_oids: Vec<String>,
}

impl Card {
    /// Fällig, wenn das Datum heute oder frueher liegt.
    ///
    /// Ein kaputtes Datum gilt als faellig: lieber einmal zu oft fragen.
    pub fn is_due(&self, today: NaiveDate) -> bool {
        match NaiveDate::parse_from_str(&self.due, "%Y-%m-%d") {
            Ok(due) => due <= today,
            Err(_) => true,
        }
    }

    /// Region-Karte? Nur dort greift die Fading-Stufe.
    pub fn is_region(&self) -> bool {
        self.kind == "region"
    }

    /// Alle referenzierten Object-IDs.
    ///
    /// Frage- und Antwortzettel zuerst, danach die verdeckten Eintraege,
    /// doppelfrei und in dieser Reihenfolge.
    pub fn card_oids(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for oid in [&self.question_oid, &self.answer_oid].into_iter().flatten() {
            if !out.contains(oid) {
                out.push(oid.clone());
            }
        }
        for oid in &self.hidden_oids {
            if !out.contains(oid) {
                out.push(oid.clone());
            }
        }
        out
    }
}

/// Ein Set (Anki-artiges Deck): benannte Kartengruppe je Workspace.
///
/// Die Mitgliedschaft steht in `set_items`, die Queue-Auswahl in
/// [`crate::db::KarteiStore::due_cards_in_set`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardSet {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub created: String,
    pub deleted: bool,
}

/// Anzahl offener Aufgaben.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: usize,
    pub due: usize,
    pub leeches: usize,
}

/// Ergebnis einer Bewertung.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReviewInfo {
    pub interval: i64,
    pub resets: i64,
    pub suspended: bool,
    pub stability: f64,
    pub difficulty: f64,
    /// Angewandter Grade (1-4) — landet so in `history.result`.
    pub grade: Rating,
}

/// Ein Zettel in der Kartenszene.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneNode {
    pub oid: String,
    pub content: String,
    pub role: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub mode: NodeMode,
}

/// Eine Kante der Kartenszene; nur Kanten mit **beiden** Enden in der Szene.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub predicate: String,
}

/// Der Ausschnitt als Szene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardScene {
    pub nodes: Vec<SceneNode>,
    pub edges: Vec<SceneEdge>,
}