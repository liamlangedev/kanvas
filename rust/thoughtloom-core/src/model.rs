//! Datenmodelle des thoughtloom-Workbench-Stores.
//!
//! Diese Datei bildet die SQLite-Tabellen `objects`, `attributes`,
//! `placements`, `views` und `relations` auf reine Datentypen ab. Es gibt
//! bewusst keine UI-Abhaengigkeit und keinen Zustand ausserhalb der Daten
//! ("Object-per-widget" entfaellt): ein Renderer bekommt Werte, keine Widgets.
//!
//! Zwei Konventionen des Stores werden hier fortgefuehrt:
//!
//! * `placements.x`/`placements.y` ist die **obere linke Ecke** der
//!   Zettelbox, **nicht** der Mittelpunkt. (Die Kartei deutet dieselben
//!   Spalten als Mittelpunkt — das gilt nur fuer die Kartei-Karte, nicht
//!   fuer den Canvas.)
//! * Die Reihenfolge der Placements (`ord`, danach Einfuege-Reihenfolge) ist
//!   die Zeichenreihenfolge; spaeter gezeichnete Nodes liegen oben.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Object-ID aus der Store-Tabelle `objects` (UUID als Text).
pub type ObjectId = String;

/// Relations-ID aus der Store-Tabelle `relations` (UUID als Text).
pub type RelationId = String;

/// Aktueller Zeitstempel als lokale ISO-Zeit auf Sekunden genau
/// (`YYYY-MM-DDTHH:MM:SS`).
///
/// Sitzung ([`crate::CanvasSession`]) und [`crate::StoreWriter`] benutzen
/// denselben Erzeuger, damit `created`/`updated` nicht auseinanderdriften.
pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

// --------------------------------------------------------------- Geometrie

/// Welt- oder Bildschirmpunkt.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };

    pub fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }

    pub fn distance(self, other: Point) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }

    pub fn translated(self, dx: f64, dy: f64) -> Point {
        Point::new(self.x + dx, self.y + dy)
    }
}

/// Achsenparallele Box (obere linke Ecke + Ausdehnung).
///
/// Negative Breite/Hoehe werden in [`Rect::new`] normalisiert, damit
/// `min_x() <= max_x()` immer gilt.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        let (x, w) = if w < 0.0 { (x + w, -w) } else { (x, w) };
        let (y, h) = if h < 0.0 { (y + h, -h) } else { (y, h) };
        Rect { x, y, w, h }
    }

    pub fn from_min_max(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
    }

    pub fn min_x(self) -> f64 {
        self.x
    }

    pub fn min_y(self) -> f64 {
        self.y
    }

    pub fn max_x(self) -> f64 {
        self.x + self.w
    }

    pub fn max_y(self) -> f64 {
        self.y + self.h
    }

    pub fn center(self) -> Point {
        Point::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn area(self) -> f64 {
        self.w * self.h
    }

    /// Beruehrung zaehlt als Schnitt (gleiche Regel wie das Frustum-Culling).
    pub fn intersects(self, other: Rect) -> bool {
        self.min_x() <= other.max_x()
            && other.min_x() <= self.max_x()
            && self.min_y() <= other.max_y()
            && other.min_y() <= self.max_y()
    }

    pub fn contains(self, p: Point) -> bool {
        p.x >= self.min_x() && p.x <= self.max_x() && p.y >= self.min_y() && p.y <= self.max_y()
    }

    pub fn expand(self, margin: f64) -> Rect {
        Rect::new(
            self.x - margin,
            self.y - margin,
            self.w + 2.0 * margin,
            self.h + 2.0 * margin,
        )
    }

    pub fn union(self, other: Rect) -> Rect {
        Rect::from_min_max(
            self.min_x().min(other.min_x()),
            self.min_y().min(other.min_y()),
            self.max_x().max(other.max_x()),
            self.max_y().max(other.max_y()),
        )
    }
}

/// Sichtfenster in Pixeln (logische Renderer-Einheiten).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
}

impl Viewport {
    pub fn new(width: f64, height: f64) -> Self {
        Viewport { width, height }
    }

    pub fn center(self) -> Point {
        Point::new(self.width * 0.5, self.height * 0.5)
    }

    pub fn rect(self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }
}

// ------------------------------------------------------------------ Rollen

/// Zettelrolle aus dem Attribut `role`.
///
/// Es gibt neun bekannte Rollen. Ein unbekannter oder fehlender Wert wird zu
/// [`Role::Statement`] — die Rollenaufloesung kennt also keinen Fehlerfall,
/// und die UI muss nie "unbekannte Rolle" behandeln. Der Rohwert bleibt in
/// [`Node::role_attr`] erhalten.
///
/// Serialisiert wird der DB-Wert (`as_str`); beim Deserialisieren gilt
/// dieselbe Toleranz wie beim Laden (unbekannt -> `statement`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Role {
    #[default]
    Statement,
    Question,
    Axiom,
    Action,
    Definition,
    Code,
    Beleg,
    Ziel,
    Entscheidung,
}

impl Role {
    /// Alle Rollen in fester Reihenfolge.
    pub const ALL: [Role; 9] = [
        Role::Statement,
        Role::Question,
        Role::Axiom,
        Role::Action,
        Role::Definition,
        Role::Code,
        Role::Beleg,
        Role::Ziel,
        Role::Entscheidung,
    ];

    /// Der in der DB gespeicherte Wert (Attribut `role`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::Statement => "statement",
            Role::Question => "question",
            Role::Axiom => "axiom",
            Role::Action => "action",
            Role::Definition => "definition",
            Role::Code => "code",
            Role::Beleg => "beleg",
            Role::Ziel => "ziel",
            Role::Entscheidung => "entscheidung",
        }
    }

    /// Rollenaufloesung: bekannt -> Rolle, alles andere -> `statement`.
    pub fn from_attr(value: &str) -> Role {
        match value {
            "question" => Role::Question,
            "axiom" => Role::Axiom,
            "action" => Role::Action,
            "definition" => Role::Definition,
            "code" => Role::Code,
            "beleg" => Role::Beleg,
            "ziel" => Role::Ziel,
            "entscheidung" => Role::Entscheidung,
            _ => Role::Statement,
        }
    }

    /// `true`, wenn `value` eine der neun bekannten Rollen ist.
    pub fn is_known(value: &str) -> bool {
        Role::ALL.iter().any(|r| r.as_str() == value)
    }

    /// Deutsche Bezeichnung der Rolle.
    pub const fn label(self) -> &'static str {
        match self {
            Role::Statement => "Aussage",
            Role::Question => "Frage",
            Role::Axiom => "Kernpunkt",
            Role::Action => "Aufgabe",
            Role::Definition => "Begriff",
            Role::Code => "Code",
            Role::Beleg => "Beleg",
            Role::Ziel => "Ziel",
            Role::Entscheidung => "Entscheidung",
        }
    }

    /// Marker vor dem Text.
    pub const fn marker(self) -> &'static str {
        match self {
            Role::Statement => "",
            Role::Question => "?",
            Role::Axiom => "!",
            Role::Action => "[ ]",
            Role::Definition => "#",
            Role::Code => "{}",
            Role::Beleg => "\u{25ae}",
            Role::Ziel => "\u{25ce}",
            Role::Entscheidung => "\u{2713}",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Role {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Role, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Role::from_attr(&raw))
    }
}

// ------------------------------------------------------------------ Knoten

/// Objektart aus `objects.kind` (offen gehalten: unbekannte Arten bleiben
/// unveraendert erhalten, statt beim Laden zu verschwinden).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NodeKind(String);

impl NodeKind {
    pub const NOTE: &'static str = "note";
    pub const IMAGE: &'static str = "image";

    pub fn from_db(value: &str) -> NodeKind {
        NodeKind(value.to_string())
    }

    pub fn note() -> NodeKind {
        NodeKind(NodeKind::NOTE.to_string())
    }

    pub fn image() -> NodeKind {
        NodeKind(NodeKind::IMAGE.to_string())
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn is_note(&self) -> bool {
        self.0 == NodeKind::NOTE
    }

    pub fn is_image(&self) -> bool {
        self.0 == NodeKind::IMAGE
    }
}

impl std::fmt::Display for NodeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Standardmasse fuer Zettel und Bilder.
pub const NOTE_W_DEFAULT: f64 = 380.0;
pub const NOTE_H_DEFAULT: f64 = 84.0;
pub const NOTE_W_MIN: f64 = 120.0;
pub const NOTE_W_MAX: f64 = 1200.0;
pub const IMAGE_W_DEFAULT: f64 = 480.0;
pub const IMAGE_H_DEFAULT: f64 = 360.0;

/// Ein lebender Zettel (`objects` + zugehoerige `attributes`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: ObjectId,
    pub workspace: String,
    pub kind: NodeKind,
    pub content: String,
    /// ISO-Zeitstempel wie in der DB (`YYYY-MM-DDTHH:MM:SS`).
    pub created: String,
    pub updated: String,
    /// Aufgeloeste Rolle (unbekannte Werte -> `statement`).
    pub role: Role,
    /// Rohwert des Attributs `role`, falls gesetzt (auch unbekannt/leer).
    pub role_attr: Option<String>,
    /// Alle Attribute des Objekts (Schluessel -> Wert, wie in der DB).
    pub attrs: HashMap<String, String>,
}

impl Node {
    /// Baut einen Node und loest dabei `role` auf.
    pub fn new(
        id: ObjectId,
        workspace: String,
        kind: NodeKind,
        content: String,
        created: String,
        updated: String,
        attrs: HashMap<String, String>,
    ) -> Node {
        let role_attr = attrs.get("role").cloned();
        let role = match role_attr.as_deref() {
            Some(value) => Role::from_attr(value),
            None => Role::Statement,
        };
        Node {
            id,
            workspace,
            kind,
            content,
            created,
            updated,
            role,
            role_attr,
            attrs,
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.get(key).map(String::as_str)
    }

    /// Attribut als Zahl (Attribute liegen in der DB als Text).
    pub fn attr_f64(&self, key: &str) -> Option<f64> {
        self.attr(key).and_then(|v| v.trim().parse::<f64>().ok())
    }

    /// Relativer Medienpfad eines Bildes (`attributes.media`).
    pub fn media(&self) -> Option<&str> {
        self.attr("media")
    }

    /// Feste Breite aus `attributes.width` (Zettelbreite, nur wenn sinnvoll).
    pub fn width_hint(&self) -> Option<f64> {
        self.attr_f64("width").filter(|v| *v > 0.0)
    }
}

/// Eine Zeile aus `placements`: Position/Groesse eines Objekts in einer View.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Placement {
    /// Obere linke Ecke in Szenenkoordinaten (siehe Modul-Doku).
    pub x: f64,
    pub y: f64,
    /// Gespeicherte Breite/Hoehe; `0.0` heisst "nicht gespeichert" (Zettel).
    pub w: f64,
    pub h: f64,
    pub z: i64,
    /// Sortierschluessel; bestimmt die Zeichenreihenfolge.
    pub ord: f64,
    pub collapsed: bool,
}

/// Zettel + Placement in einer View: genau das, was der Renderer pro Node
/// braucht. `rect` ist die aufgeloeste Box (Groesse aus Placement bzw.
/// Attributen bzw. Standardmassen).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CanvasNode {
    pub node: Node,
    pub placement: Placement,
    pub rect: Rect,
}

impl CanvasNode {
    pub fn id(&self) -> &str {
        self.node.id.as_str()
    }

    pub fn role(&self) -> Role {
        self.node.role
    }

    pub fn center(&self) -> Point {
        self.rect.center()
    }
}

/// Loest die Zettelgroesse auf: gespeicherte Placement-Masse schlagen
/// Standardmasse, Attribute (`w`/`h` fuer Bilder, `width` fuer Zettel)
/// schlagen das Placement.
pub fn resolve_size(node: &Node, placement: &Placement) -> (f64, f64) {
    if node.kind.is_image() {
        let w = node
            .attr_f64("w")
            .filter(|v| *v > 0.0)
            .or(Some(placement.w).filter(|v| *v > 0.0))
            .unwrap_or(IMAGE_W_DEFAULT);
        let h = node
            .attr_f64("h")
            .filter(|v| *v > 0.0)
            .or(Some(placement.h).filter(|v| *v > 0.0))
            .unwrap_or(IMAGE_H_DEFAULT);
        (w, h)
    } else {
        let w = node
            .width_hint()
            .or(Some(placement.w).filter(|v| *v > 0.0))
            .map(|v| v.clamp(NOTE_W_MIN, NOTE_W_MAX))
            .unwrap_or(NOTE_W_DEFAULT);
        let h = if placement.h > 0.0 {
            placement.h
        } else {
            NOTE_H_DEFAULT
        };
        (w, h)
    }
}

/// Box eines Zettels in Szenenkoordinaten.
pub fn resolve_rect(node: &Node, placement: &Placement) -> Rect {
    let (w, h) = resolve_size(node, placement);
    Rect::new(placement.x, placement.y, w, h)
}

// ------------------------------------------------------------------ Kanten

/// Eine lebende Relation (`relations`), optional mit Ansichts-Style aus
/// `view_edges`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edge {
    pub id: String,
    pub workspace: String,
    pub source: ObjectId,
    pub predicate: String,
    pub target: ObjectId,
    pub created: String,
    /// `true`: die Kante entstand durch Kaskade (Relation war geloescht).
    pub cascaded: bool,
    /// Style-Dict aus `view_edges` (nur gesetzt, wenn die View einen hat).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub style: Option<serde_json::Value>,
}

// ----------------------------------------------------------------- Kamera

/// Kamera des Canvas.
///
/// `center` ist der Weltpunkt unter der **Viewport-Mitte** — genau die
/// Semantik von `views.config["last_pose"]` (`x`, `y`, `z=zoom`). Damit ist
/// die Pose direkt speicherbar und wieder ladbar.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub center: Point,
    pub zoom: f64,
}

impl Camera {
    /// Zoom-Untergrenze des Canvas.
    pub const ZOOM_MIN: f64 = 0.09;
    /// Zoom-Obergrenze des Canvas.
    pub const ZOOM_MAX: f64 = 2.5;

    pub fn new(center: Point, zoom: f64) -> Self {
        Camera {
            center,
            zoom: Camera::clamp_zoom(zoom),
        }
    }

    /// Kamera aus einer gespeicherten Pose (`last_pose`).
    pub fn from_pose(x: f64, y: f64, zoom: f64) -> Self {
        Camera::new(Point::new(x, y), zoom)
    }

    pub fn clamp_zoom(zoom: f64) -> f64 {
        if !zoom.is_finite() {
            return 1.0;
        }
        zoom.clamp(Camera::ZOOM_MIN, Camera::ZOOM_MAX)
    }

    /// Welt -> Pixel.
    pub fn world_to_screen(&self, p: Point, viewport: Viewport) -> Point {
        Point::new(
            (p.x - self.center.x) * self.zoom + viewport.width * 0.5,
            (p.y - self.center.y) * self.zoom + viewport.height * 0.5,
        )
    }

    /// Pixel -> Welt.
    pub fn screen_to_world(&self, s: Point, viewport: Viewport) -> Point {
        Point::new(
            (s.x - viewport.width * 0.5) / self.zoom + self.center.x,
            (s.y - viewport.height * 0.5) / self.zoom + self.center.y,
        )
    }

    /// Sichtbarer Weltausschnitt (ohne Marge).
    pub fn visible_rect(&self, viewport: Viewport) -> Rect {
        let half_w = viewport.width * 0.5 / self.zoom;
        let half_h = viewport.height * 0.5 / self.zoom;
        Rect::new(
            self.center.x - half_w,
            self.center.y - half_h,
            half_w * 2.0,
            half_h * 2.0,
        )
    }

    /// Weltkoordinaten pro Pixel (`1/zoom`).
    pub fn world_per_pixel(&self) -> f64 {
        1.0 / self.zoom
    }

    /// Verschieben um eine Pixelstrecke (Maus-Delta).
    pub fn pan_pixels(&mut self, dx: f64, dy: f64) {
        self.center.x -= dx / self.zoom;
        self.center.y -= dy / self.zoom;
    }

    /// Zoom um einen Pixel-Anker: der Weltpunkt unter `anchor_screen` bleibt
    /// stehen. Der Faktor wird vorher auf die Zoom-Grenzen geklemmt, damit
    /// an der Grenze kein Drift entsteht.
    pub fn zoom_at(&mut self, anchor_screen: Point, factor: f64, viewport: Viewport) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let new_zoom = Camera::clamp_zoom(self.zoom * factor);
        if new_zoom == self.zoom {
            return;
        }
        let anchor_world = self.screen_to_world(anchor_screen, viewport);
        self.zoom = new_zoom;
        self.center.x = anchor_world.x - (anchor_screen.x - viewport.width * 0.5) / new_zoom;
        self.center.y = anchor_world.y - (anchor_screen.y - viewport.height * 0.5) / new_zoom;
    }

    /// Mausrad-Zoom mit der Formel des Canvas.
    pub fn wheel_zoom(&mut self, anchor_screen: Point, angle_delta_y: f64, viewport: Viewport) {
        self.zoom_at(anchor_screen, Camera::wheel_factor(angle_delta_y), viewport);
    }

    /// Rad-Faktor des Canvas: `1.0015^(delta_y / 8 * 2)`.
    pub fn wheel_factor(angle_delta_y: f64) -> f64 {
        1.0015f64.powf(angle_delta_y / 8.0 * 2.0)
    }

    /// Pose im Format von `views.config["last_pose"]` (x/y auf 2, zoom auf 4
    /// Nachkommastellen).
    pub fn to_pose(&self) -> serde_json::Value {
        serde_json::json!({
            "x": round_to(self.center.x, 2),
            "y": round_to(self.center.y, 2),
            "z": round_to(self.zoom, 4),
        })
    }
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            center: Point::ZERO,
            zoom: 1.0,
        }
    }
}

fn round_to(value: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (value * factor).round() / factor
}

// ------------------------------------------------------------- Momentaufnahmen

/// Eine technische View-Zeile aus `views` (Name, Config-JSON).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ViewInfo {
    pub id: String,
    pub name: String,
    /// Roh-Config der View (`last_pose` u. a.) — absichtlich als JSON, weil
    /// das Schema diesen Schluesselraum offen laesst.
    pub config: serde_json::Value,
}

/// Ein Workspace (Raum) aus `workspaces`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub created: String,
}

/// Vollstaendiger, renderbarer Inhalt eines Raums: alle lebenden Objekte
/// (auch die ohne Placement), alle lebenden Relationen und die Views.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub workspace: String,
    pub name: String,
    pub created: String,
    /// Die Canvas-View des Raums (View `canvas`, sonst die aelteste).
    pub canvas_view_id: Option<String>,
    /// Kamera der Canvas-View (`last_pose`), sonst Standard.
    pub camera: Camera,
    /// Alle lebenden Objekte, sortiert wie in der DB (`created`).
    pub nodes: Vec<Node>,
    /// Alle lebenden Relationen des Raums.
    pub edges: Vec<Edge>,
    /// Alle lebenden Views des Raums (aelteste zuerst).
    pub views: Vec<ViewInfo>,
}

/// Die Canvas-View eines Raums als flache, zeichenfertige Projektion.
///
/// `nodes` enthaelt **nur platzierte** Objekte, in DB-Reihenfolge
/// (`placements.ord`, danach Einfuege-Reihenfolge) = Zeichenreihenfolge.
/// `edges` enthaelt nur Relationen, deren **beide** Enden platziert sind.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CanvasView {
    pub view_id: String,
    pub workspace: String,
    pub name: String,
    /// Roh-Config der View (JSON).
    pub config: serde_json::Value,
    /// Kamera aus `config.last_pose`.
    pub camera: Camera,
    pub nodes: Vec<CanvasNode>,
    pub edges: Vec<Edge>,
}

impl CanvasView {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Box aller platzierten Nodes (fuer "alles einpassen").
    pub fn bounds(&self) -> Option<Rect> {
        let mut iter = self.nodes.iter();
        let first = iter.next()?;
        let mut rect = first.rect;
        for node in iter {
            rect = rect.union(node.rect);
        }
        Some(rect)
    }
}

// ------------------------------------------------------------------ Suche

/// Ein Volltexttreffer aus der FTS5-Tabelle `search_fts`: die Objektzeile
/// zum Treffer (`objects.*` ohne `deleted`, das die Anfrage auf `0` festlegt).
///
/// Die Suche selbst liegt in [`crate::Database::search_fts`]; der Kern liest
/// auch dafuer nur (`PRAGMA query_only=1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    /// Object-ID (`objects.id`).
    pub object_id: ObjectId,
    /// Raum des Treffers (`objects.workspace`, zugleich `search_fts.workspace`).
    pub workspace: String,
    /// Objektart (`objects.kind`, in der Praxis `note`).
    pub kind: String,
    /// Volltext (`objects.content`).
    pub content: String,
    /// ISO-Zeitstempel der Anlage.
    pub created: String,
    /// ISO-Zeitstempel der letzten Aenderung.
    pub updated: String,
}

// --------------------------------------------------------------- Mutationen

/// Eine beabsichtigte Aenderung, die der Host persistiert.
///
/// Der Kern **liest** ueber [`crate::Database`] nur (`PRAGMA query_only=1`);
/// geschrieben werden Mutationen ueber [`crate::StoreWriter::apply`], das den
/// Batch in **einer** Transaktion in den Store uebertraegt (Fehler rollen
/// alles zurueck). Die Vorgaenge entsprechen 1:1 den Store-Aufrufen
/// (`place`, `update_object`, `create_placed_object`,
/// `view_config_set("last_pose")`, `unplace`, `delete_object`,
/// `restore_object`, `add_relation`, `delete_relation`, `set_attr`),
/// inklusive Event-Namen.
///
/// Jede Variante traegt alle Felder, die der Schema-v6-Schreibzug braucht
/// (Raum, IDs, Geometrie, Praedikat, Rolle): der Writer erfindet beim
/// Anwenden nichts und muss nichts nachschlagen, was der Kern nicht kennt.
/// Die Varianten sind zugleich die Bausteine der lokalen
/// Undo-Schicht ([`crate::commands::UndoStack`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mutation {
    /// `Store.place(view, object, x, y)` — Platzierung setzen/verschieben
    /// (Event `placement.set`).
    MoveObject {
        view: String,
        object: ObjectId,
        x: f64,
        y: f64,
    },
    /// Breite einer Notiz persistieren (`placements.w`, Event
    /// `placement.set`): `x`/`y`/`h` der Zeile bleiben unberuehrt. Die Hoehe
    /// ist bewusst nicht dabei — sie leitet der Renderer aus dem umbrochenen
    /// Text ab und speichert sie nie.
    ResizeObject {
        view: String,
        object: ObjectId,
        w: f64,
    },
    /// `Store.update_object(object, content=...)` — Volltext eines Objekts
    /// (Event `object.update`, FTS-Zeile folgt dem Inhalt).
    ///
    /// Entsteht beim Abschluss einer Textbearbeitung im Renderer; `view`
    /// benennt wie bei [`Mutation::MoveObject`] die Projektion, aus der die
    /// Aenderung stammt.
    SetContent {
        view: String,
        object: ObjectId,
        content: String,
    },
    /// `Store.create_placed_object(...)` — Objekt + Placement in einem Schritt
    /// (Events `object.create` + `placement.set`, FTS bei Notizen).
    ///
    /// `id` ist die in der Sitzung erzeugte Objekt-ID (uuid4 wie im Store).
    /// Der Host soll genau diese ID persistieren, sonst weichen lokale
    /// Projektion und Store auseinander; wird stattdessen eine eigene ID
    /// vergeben, muss die Sitzung danach [`crate::CanvasSession::reload`]
    /// aufrufen.
    SpawnObject {
        view: String,
        workspace: String,
        id: ObjectId,
        kind: NodeKind,
        content: String,
        /// Attribute in Einfuege-Reihenfolge (inkl. `role`).
        attrs: Vec<(String, String)>,
        x: f64,
        y: f64,
        /// Placement-Masse (`0.0` = nicht gespeichert, z. B. bei Zetteln).
        w: f64,
        h: f64,
        /// Sortierschluessel des Placements (`0.0` = Spawn-Standard).
        ord: f64,
    },
    /// `Store.view_config_set(view, "last_pose", {...})` — Kamerapose in
    /// `views.config` (Event `view.config`); andere Config-Felder bleiben.
    SetCameraPose { view: String, camera: Camera },
    /// `Store.unplace(view, object)` — Platzierung entfernen (Event
    /// `placement.remove`); Objekt und Kanten bleiben unberuehrt.
    ///
    /// Der Verwerf-Griff der Oberflaeche kombiniert das mit
    /// [`Mutation::TombstoneObject`] in **einem** Batch (Entf):
    /// `Store.delete_object` laesst die `placements`-Zeile stehen — sie muss
    /// eigens weg.
    ///
    /// Inverse: [`Mutation::MoveObject`] mit der gemerkten Position — die
    /// Felder `w`/`h`/`z`/`ord` der alten Platzierung setzt der Writer mit den
    /// Defaults seines INSERT-Pfads (siehe
    /// [`crate::commands::UndoEntry::PlacementDeleted`]).
    DeletePlacement { view: String, object: ObjectId },
    /// `Store.delete_object(object)` — Objekt tombstonen (Event
    /// `object.delete`), inklusive Kaskade auf seine lebenden Relationen
    /// (`cascaded=1`). Die `placements`-Zeile bleibt stehen — fuer ein
    /// sauberes Verwerfen gehoert [`Mutation::DeletePlacement`] dahinter.
    ///
    /// `workspace` ist der Raum des Objekts; er ist im lokalen Modell bereits
    /// bekannt und erspart dem Writer den Lookup.
    ///
    /// Inverse: [`Mutation::RestoreObject`] **plus** [`Mutation::MoveObject`]
    /// — die Kaskade ist reversibel, weil `restore_object` genau die
    /// `cascaded`-Kanten wiederbelebt, und die mitentfernte Platzierung kommt
    /// an ihre alte Stelle zurueck.
    TombstoneObject {
        workspace: String,
        object: ObjectId,
    },
    /// `Store.restore_object(object)` — Tombstone wiederbeleben (Event
    /// `object.restore`); nur kaskadierte Relationen kommen mit zurueck,
    /// manuell geloeschte bleiben verworfen. Ein Placement legt der Store
    /// dabei **nicht** an — dafuer steht [`Mutation::MoveObject`] dahinter.
    ///
    /// Inverse: [`Mutation::TombstoneObject`] **plus**
    /// [`Mutation::DeletePlacement`].
    RestoreObject {
        workspace: String,
        object: ObjectId,
    },
    /// `Store.add_relation(workspace, source, predicate, target)` — Kante
    /// anlegen (Event `relation.create`).
    ///
    /// `id` ist die in der Sitzung erzeugte Relations-ID (uuid4 wie im
    /// Store): der Writer soll **genau diese** ID persistieren, sonst weichen
    /// lokale Projektion und Store auseinander (dieselbe Regel wie bei
    /// [`Mutation::SpawnObject`]). `predicate` ist der bereits auf die
    /// Keeper umgebogene Wert (`EDGE_REMAP`), kein Alias.
    ///
    /// Inverse: [`Mutation::DeleteRelation`] mit derselben `id`.
    SpawnRelation {
        workspace: String,
        id: String,
        source: ObjectId,
        predicate: String,
        target: ObjectId,
    },
    /// `Store.delete_relation(relation)` — Kante tombstonen (Event
    /// `relation.delete`); manuelle Loeschung setzt den Kaskaden-Marker
    /// zurueck.
    ///
    /// Inverse: [`Mutation::SpawnRelation`] bzw. eine Neuanlage mit
    /// derselben `id` (siehe [`crate::commands::UndoEntry::RelationDeleted`]).
    DeleteRelation {
        workspace: String,
        relation: String,
    },
    /// `Store.set_attr(object, "role", role)` — Zettelrolle setzen (Event
    /// `attribute.set`); die uebrigen Attribute bleiben.
    ///
    /// `role` ist der in `attributes` gespeicherte Text
    /// ([`Role::as_str`]).
    ///
    /// Inverse: [`Mutation::SetRole`] mit dem zuvor gemerkten Rohwert des
    /// Attributs. Bekannte Werte und ein fehlendes Attribut (lokale
    /// Aufloesung `statement`) kehren exakt zurueck; ein unbekannter Rohwert
    /// — den das Laden toleriert — faellt dabei auf `statement`
    /// ([`Role::from_attr`]), weil diese Variante nur die neun Rollen kennt.
    SetRole {
        workspace: String,
        object: ObjectId,
        role: Role,
    },
    /// `Store.umzug(object, ws_ziel)` — Zettel in einen anderen Raum
    /// verschieben (Event `object.move`): `objects.workspace`, die FTS-Zeile
    /// und das Placement wandern mit, die Position bleibt.
    ///
    /// Kanten, deren **beide** Enden danach im Zielraum stehen, wandern mit
    /// (`relations.workspace`); Kanten nach draussen bleiben im Quellraum und
    /// leben weiter (kein Datenverlust). Die Canvas-Views der beiden Raeume
    /// loest der Writer auf (Ziel-View wird angelegt, falls der Raum keine
    /// hat), wie `Store.umzug`.
    ///
    /// `x`/`y`/`w`/`h` ist die uebernommene Platzierung: `w`/`h` bleiben
    /// erhalten (eine verbreiterte Notiz faellt nicht auf die Standardbreite
    /// zurueck), `z`/`ord` setzt der INSERT-Pfad des Writers auf die Defaults
    /// wie `Store.umzug`.
    ///
    /// Inverse: dieselbe Variante mit vertauschten Raeumen.
    MoveObjectToWorkspace {
        object: ObjectId,
        from_workspace: String,
        to_workspace: String,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    },
}
