//! Die GPU-fertige Szene: eine flache Liste von Instanzen plus der
//! Spatial-Grid-Index fuer das Culling.
//!
//! Es gibt **kein Objekt pro Node** — weder Widget noch Scenegraph-Knoten.
//! Ein Node ist ein [`Instance`]-Eintrag in einem `Vec`; gezeichnet wird er
//! als sechs Vertices eines einzigen instanzierten Draw-Calls.
//!
//! Neben den Rechteckinstanzen haelt die Szene, was der Frame sonst noch
//! braucht: die Store-Projektion (Node-Inhalte fuer den Textpass und Kanten
//! fuer den Kantenpass, beides in Zeichenreihenfolge zur flachen
//! Instanzliste) und den wiederverwendbaren [`EdgeBatch`]. Der Text wird
//! **nicht** kopiert — [`Scene::visible_text_items`] borgt die Inhalte aus
//! der Projektion.
//!
//! # Integrationsstelle
//!
//! * [`Scene::from_canvas_view`] ist der Pfad fuer den echten Store: die
//!   Projektion `thoughtloom_core::CanvasView` (aus `Database::canvas_view`) ist
//!   bereits in Zeichenreihenfolge und traegt aufgeloeste Boxen, Inhalte und
//!   Relationen.
//! * [`Scene::from_snapshot`] haengt `thoughtloom_core::WorkspaceSnapshot` an —
//!   den **ganzen** Raum inklusive Objekten ohne Placement; daraus wird eine
//!   eigene `CanvasView` gebaut, damit Text und Kanten denselben Pfad nehmen.
//! * [`Scene::synthetic`] erzeugt eine synthetische Szene ohne Store.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use thoughtloom_core::{
    resolve_rect, Camera, CanvasNode, CanvasView, CoreError, Database, Edge, Node, Placement, Point,
    Rect, Role, SpatialGrid, Viewport, WorkspaceSnapshot, DEFAULT_CELL_SIZE, NOTE_H_DEFAULT,
    NOTE_W_DEFAULT,
};

use crate::color;
use crate::cull::{self, Lod};
use crate::edges::{EdgeBatch, EdgeLod};
use crate::image::ImageItem;
use crate::text::TextItem;

/// Hoehe des rollenfarbenen oberen Balkens in Szenenkoordinaten. Es gibt
/// genau diesen 7.5-Weltpixel-Balken, keinen normalen Vollrahmen.
pub const ROLE_BAR_H: f32 = 7.5;

/// Restdeckkraft gedimmter Zettel im Kartei-Fokus (~25 %, User-Vorgabe).
/// Der Shader ([`shader.wgsl`]) traegt denselben Wert.
pub const DIM_OPACITY: f32 = 0.25;

/// Eine Node-Instanz — genau das, was der Vertexshader pro Rechteck liest.
///
/// Layout muss zu `shader.wgsl::InstanceIn` passen; 80 Byte aus reinen
/// `f32`-Feldern. `hidden_mode` traegt den Kartei-Verdeckungsmodus
/// (0 = voll, 1 = Huelle, 2 = Block; siehe `kartei::hidden_mode_value`) und
/// wird vom Shader als Darstellungsschalter gelesen. `0` heisst normales
/// Canvas-Verhalten. `dim` senkt die Deckkraft auf ~25 %
/// (Kartei-Fokus: alles ausserhalb des Zettelnetzes der aktuellen Karte);
/// der Shader liest ihn vor der `hidden_mode`-Logik. `0` = voll.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    /// Obere linke Ecke in Szenenkoordinaten (`placements.x/y`).
    pub min: [f32; 2],
    /// Ausdehnung in Szenenkoordinaten.
    pub size: [f32; 2],
    /// LOD "Rahmen": Innenflaeche.
    pub fill: [f32; 4],
    /// LOD "Rahmen": Rahmenfarbe.
    pub frame: [f32; 4],
    /// LOD "Block": Blockfarbe.
    pub block: [f32; 4],
    /// Hoehe des Rollenbalkens in Szenenkoordinaten.
    pub border_px: f32,
    /// 1.0 fuer eine selektierte Node: rote Eckklammern um alle vier Ecken
    /// (aussen, 0 Gap, Weltgroesse; `shader.wgsl::selection_corners`). Die
    /// Frame-Farbe bleibt die Rollenfarbe. Suchtreffer tragen 0.0
    /// (nur oranger Rahmen).
    pub selected: f32,
    /// Kartei-Verdeckung: 0.0 voll, 1.0 Huelle, 2.0 Block.
    pub hidden_mode: f32,
    /// Kartei-Fokus: 0.0 = volle Deckkraft, 1.0 = ~25 % Deckkraft im Shader.
    pub dim: f32,
}

impl Instance {
    /// Instanz fuer eine Rolle. `target_is_srgb` steuert den Farbraum
    /// (siehe [`color::Rgb::to_target`]).
    pub fn for_role(role: Role, rect: Rect, target_is_srgb: bool) -> Instance {
        let style = color::role_style(role);
        let block = style.frame.mix(color::FG0, color::BLOCK_LIGHTEN);
        Instance {
            min: [rect.x as f32, rect.y as f32],
            size: [rect.w as f32, rect.h as f32],
            fill: style.bg.to_target(target_is_srgb),
            frame: style.frame.to_target(target_is_srgb),
            block: block.to_target(target_is_srgb),
            border_px: ROLE_BAR_H,
            selected: 0.0,
            hidden_mode: 0.0,
            dim: 0.0,
        }
    }

    /// Kartei-Verdeckungsmodus setzen (0/1/2, andere Werte werden geklemmt).
    pub fn set_hidden_mode(&mut self, mode: f32) {
        self.hidden_mode = if mode < 0.0 {
            0.0
        } else if mode > 2.0 {
            2.0
        } else {
            mode
        };
    }

    /// Kartei-Fokus-Deckkraft setzen (0 = voll, 1 = ~25 %, geklemmt).
    pub fn set_dim(&mut self, dim: f32) {
        self.dim = dim.clamp(0.0, 1.0);
    }
}

/// Sichtbare Szene: alle Instanzen in Zeichenreihenfolge, der Index fuer das
/// Culling und die Kamera.
pub struct Scene {
    /// Alle Nodes, in Zeichenreihenfolge (spaeter = oben).
    pub instances: Vec<Instance>,
    /// Kompaktierte Teilmenge aus dem letzten [`Scene::cull`] — genau der
    /// Bereich, der in den Instanzbuffer hochgeladen wird.
    pub visible: Vec<Instance>,
    /// Raenge der sichtbaren Nodes (Indizes in [`Scene::instances`],
    /// aufsteigend = Zeichenreihenfolge) aus dem letzten [`Scene::cull`].
    /// Genau diese Raenge indizieren auch die Store-Projektion.
    pub visible_ranks: Vec<usize>,
    pub grid: SpatialGrid,
    pub camera: Camera,
    /// Box ueber alle Nodes (fuer "alles einpassen").
    pub bounds: Rect,
    /// Kanteninstanzen des Frames; wird je Frame aus dem sichtbaren Bereich
    /// neu gebaut ([`Scene::rebuild_edges`]).
    pub edges: EdgeBatch,
    /// Ausgewaehlte Raenge (Indizes in [`Scene::instances`]). Flache
    /// Auswahlmetadaten — kein Widget und kein Objekt pro Node.
    pub selected: HashSet<usize>,
    /// Store-Projektion: platzierte Nodes in Zeichenreihenfolge plus deren
    /// Relationen. `None` bei der synthetischen Szene. Massgeblich fuer Text
    /// und Kanten: lokale Bewegungen ([`Scene::set_node_pos`]) schreiben die
    /// neuen Boxen hierher, sonst zeigen Kanten auf alte Endpunkte.
    view: Option<CanvasView>,
    /// Verzeichnis der Medienreferenzen (`store.parent`, siehe
    /// [`crate::media::media_root`]). `None` ohne Store — dann gibt es keine
    /// Bilddatei zu laden. Ueberlebt [`Scene::adopt_view`], weil dasselbe
    /// Store-Verzeichnis bleibt.
    media_root: Option<PathBuf>,
    /// Lokaler Textstand bearbeiteter Nodes (Rang -> Text). Der Textpass
    /// liest ihn vor der Projektion; die Store-Mutation sammelt die Sitzung
    /// (`thoughtloom_core::Mutation::SetContent`), nicht die Szene.
    content_overrides: HashMap<usize, String>,
    /// Rang der Node, die gerade bearbeitet wird — ihr Text wird ohne
    /// Boxhoehe gelegt, siehe [`Scene::visible_text_items`].
    editing: Option<usize>,
    /// Woher der Text der Nodes kommt.
    text_source: TextSource,
    /// Rollenfilter (`None` = kein Filter): nur Nodes, deren Rolle in der
    /// Menge liegt, sind sichtbar. Die Instanzliste bleibt unangetastet —
    /// der Filter wirkt nur auf [`Scene::cull`], [`Scene::rebuild_edges`]
    /// und die `filter_*`-Abfragen.
    role_filter: Option<HashSet<Role>>,
    /// Praedikatfilter (`None` = kein Filter): nur Nodes, die an mindestens
    /// einer Kante mit Praedikat in der Menge haengen, sind sichtbar; Kanten
    /// mit anderem Praedikat werden nicht gebaut. Wie der Rollenfilter eine
    /// reine Sichtfrage — keine Instanz faellt weg.
    predicate_filter: Option<HashSet<String>>,
    /// Kartei-Fokus (`None` = kein Fokus): OIDs des Zettelnetzes der
    /// aktuellen Karte. Zwaengt die Box-Deckkraft (`dim`) und die Kanten-
    /// Regel (beide Enden im Netz = voll, sonst ~25 %). Reine Sichtfrage —
    /// keine Instanz faellt weg.
    kartei_focus: Option<HashSet<String>>,
    /// Suchtreffer als Zeichenraenge (`/find`, `Ctrl+F`): logischer Stand
    /// fuer [`Scene::highlight_search_results`], kein Filter — Treffer
    /// ausserhalb der Auswahl werden farblich markiert, nicht ausgeblendet.
    search_hits: HashSet<usize>,
}

/// Woher der Node-Text stammt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextSource {
    /// Aus der Store-Projektion (`CanvasView::nodes[rank].node.content`).
    View,
    /// Synthetische Szene: Inhalt aus [`SYNTHETIC_TEXTS`], Rolle zyklisch.
    Synthetic,
}

/// Vorlagen fuer synthetischen Node-Text (`--synthetic`).
///
/// Statisch, damit die synthetische Szene ohne Store keine 10^5 Strings
/// allokiert; mehrzeilig, damit Umbruch und Zeilenbudget wirklich greifen.
const SYNTHETIC_TEXTS: &[&str] = &[
    "Synthetischer Zettel\nZeile zwei mit Umlauten: äöüß\nDritte Zeile fuer den Umbruch.",
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt.",
    "Kurzer Inhalt",
    "Eine laengere Beschreibung, die ueber mehrere Zeilen umbricht und zeigt, dass das Layout rechnet.",
    "Notiz",
    "Beispielinhalt mit Zahlen 0123456789 und Symbolen #+*/",
];

impl Scene {
    fn new(
        instances: Vec<Instance>,
        grid: SpatialGrid,
        camera: Camera,
        bounds: Rect,
        view: Option<CanvasView>,
        text_source: TextSource,
    ) -> Scene {
        Scene {
            instances,
            visible: Vec::new(),
            visible_ranks: Vec::new(),
            grid,
            camera,
            bounds,
            edges: EdgeBatch::new(),
            selected: HashSet::new(),
            view,
            media_root: None,
            content_overrides: HashMap::new(),
            editing: None,
            text_source,
            role_filter: None,
            predicate_filter: None,
            kartei_focus: None,
            search_hits: HashSet::new(),
        }
    }

    /// Anzahl aller Nodes (nicht nur der sichtbaren).
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Anzahl der Relationen der Store-Projektion (`0` ohne Store).
    pub fn edge_count(&self) -> usize {
        self.view.as_ref().map_or(0, |view| view.edges.len())
    }

    /// Detailstufe des naechsten Frames.
    pub fn lod(&self) -> Lod {
        cull::lod_for_zoom(self.camera.zoom)
    }

    /// Culling auf "sichtbares Rechteck plus Rand": fuellt [`Scene::visible`]
    /// mit den sichtbaren Instanzen in Zeichenreihenfolge und liefert deren
    /// Anzahl. Die zugehoerigen Raenge bleiben in [`Scene::visible_ranks`]
    /// stehen — Text und Kanten bauen darauf auf.
    ///
    /// Ein aktiver Rollen-/Praedikatfilter blendet Raenge schon hier aus:
    /// sie landen weder in `visible` noch in `visible_ranks`, bleiben aber
    /// als Instanzen erhalten ([`Scene::clear_filters`] holt sie zurueck).
    pub fn cull(&mut self, viewport: Viewport, margin_px: f64) -> usize {
        let ranks = cull::visible_ranks(&self.grid, &self.camera, viewport, margin_px);
        let keep = self.predicate_keep_ids();
        self.visible.clear();
        self.visible_ranks.clear();
        for rank in ranks {
            if !self.is_filter_visible_with(rank, keep.as_ref()) {
                continue;
            }
            if let Some(instance) = self.instances.get(rank) {
                self.visible.push(*instance);
                self.visible_ranks.push(rank);
            }
        }
        self.visible.len()
    }

    /// Baut die sichtbaren Kanten des Frames in [`Scene::edges`].
    ///
    /// Culling und LOD liegen in [`EdgeBatch::rebuild_filtered`]; ohne
    /// Store-Projektion (synthetische Szene) bleibt die Liste leer, nur das
    /// LOD wird gesetzt.
    /// Ein aktiver Praedikatfilter laesst nur Kanten mit passendem Praedikat
    /// zu, ein aktiver Rollenfilter nur Kanten, deren beide Enden sichtbar
    /// sind — dieselbe Sichtfrage wie [`Scene::cull`]. Ein aktiver
    /// Kartei-Fokus ([`Scene::set_kartei_focus`]) dimmt Kanten, die das
    /// Zettelnetz verlassen, auf ~25 % Restdeckkraft.
    pub fn rebuild_edges(&mut self, viewport: Viewport, margin_px: f64, target_is_srgb: bool) {
        let Some(view) = self.view.as_ref() else {
            self.edges.clear();
            self.edges.lod = EdgeLod::for_zoom(self.camera.zoom);
            return;
        };
        let camera = self.camera;
        // Nur kleine Filtermengen kopieren — nie die View (alle Nodes pro
        // Frame klonen war der teuerste Posten im Renderpfad).
        let predicate_filter = self.predicate_filter.clone();
        let role_filter = self.role_filter.clone();
        let keep: HashSet<String> = match predicate_filter.as_ref() {
            Some(wanted) if !wanted.is_empty() => view
                .edges
                .iter()
                .filter(|e| wanted.contains(e.predicate.as_str()))
                .flat_map(|e| [e.source.clone(), e.target.clone()])
                .collect(),
            _ => HashSet::new(),
        };
        // Rollentreffer einmalig aufloesen (O(n)) statt pro Kantenende die
        // Nodes zu scannen (O(Kanten x Nodes)).
        let role_ids: Option<HashSet<&str>> = match role_filter.as_ref() {
            Some(roles) if !roles.is_empty() => Some(
                view.nodes
                    .iter()
                    .filter(|n| roles.contains(&n.node.role))
                    .map(|n| n.node.id.as_str())
                    .collect(),
            ),
            _ => None,
        };
        let node_visible = |id: &str| -> bool {
            if let Some(wanted) = predicate_filter.as_ref() {
                if !wanted.is_empty() && !keep.contains(id) {
                    return false;
                }
            }
            match role_ids.as_ref() {
                Some(ids) => ids.contains(id),
                None => true,
            }
        };
        self.edges.rebuild_filtered(
            view,
            &camera,
            viewport,
            margin_px,
            target_is_srgb,
            predicate_filter.as_ref(),
            &node_visible,
            self.kartei_focus.as_ref(),
        );
    }

    /// Die sichtbaren Nodes als Textquellen, in Zeichenreihenfolge.
    ///
    /// Vorrang hat der lokale Editor-Stand ([`Scene::set_node_content`]);
    /// danach Store-Pfad: `CanvasNode::content` (Bilder und leere Inhalte
    /// fallen weg, siehe [`TextItem::from_canvas_node`]). Synthetisch: Rolle
    /// zyklisch durch [`Role::ALL`], Inhalt aus [`SYNTHETIC_TEXTS`]. Die Box
    /// kommt immer aus der Instanz, damit Culling, Bewegung und Breite
    /// derselben Geometrie folgen. Der Rueckgabewert borgt die Inhalte — es
    /// wird nichts kopiert.
    ///
    /// Die gerade bearbeitete Node liefert **keinen** Canvas-Text: sie steht
    /// als egui-Popup in der Fenstermitte — ein Text darunter waere ein
    /// halbtransparentes Geister-Doppel. Alle anderen Nodes behalten ihre Box.
    ///
    /// Kartei-verdeckte Nodes (`hidden_mode` 1/2) liefern keinen Text — das
    /// ist die Huelle/Block-Regel der Kartei. Ohne Kartei (`hidden_mode` 0
    /// ueberall) aendert sich nichts.
    pub fn visible_text_items(&self) -> Vec<TextItem<'_>> {
        let mut items = Vec::with_capacity(self.visible_ranks.len());
        for &rank in &self.visible_ranks {
            if self.editing == Some(rank) {
                continue;
            }
            let Some(instance) = self.instances.get(rank) else {
                continue;
            };
            if instance.hidden_mode > 0.5 {
                continue;
            }
            let rect = Rect::new(
                instance.min[0] as f64,
                instance.min[1] as f64,
                instance.size[0] as f64,
                instance.size[1] as f64,
            );
            // Kartei-Fokus: Text folgt der Deckkraft der Box.
            let alpha = if instance.dim > 0.5 { DIM_OPACITY } else { 1.0 };
            if let Some(text) = self.content_overrides.get(&rank) {
                items.push(TextItem::new(rect, text.as_str(), self.node_role(rank)));
                if let Some(item) = items.last_mut() {
                    item.alpha = alpha;
                }
                continue;
            }
            match self.text_source {
                TextSource::View => {
                    if let Some(node) = self.view.as_ref().and_then(|view| view.nodes.get(rank)) {
                        if let Some(item) = TextItem::from_canvas_node(node) {
                            let mut item = TextItem { rect, ..item };
                            item.alpha = alpha;
                            items.push(item);
                        }
                    }
                }
                TextSource::Synthetic => {
                    let mut item = TextItem::new(
                        rect,
                        SYNTHETIC_TEXTS[rank % SYNTHETIC_TEXTS.len()],
                        Role::ALL[rank % Role::ALL.len()],
                    );
                    item.alpha = alpha;
                    items.push(item);
                }
            }
        }
        items
    }

    /// Die sichtbaren `kind=image`-Nodes, in Zeichenreihenfolge.
    ///
    /// Ein Bild-Zettel traegt seine Datei im Attribut `media`
    /// ([`thoughtloom_core::Node::media`]); die Box kommt aus der Instanz (wie
    /// beim Text), damit Culling, Bewegung und Breite derselben Geometrie
    /// folgen. Kartei-verdeckte Nodes (`hidden_mode` 1/2) liefern kein Bild —
    /// dieselbe Regel wie beim Text. Ohne Store-Projektion (synthetische
    /// Szene) bleibt die Liste leer; die Bilddatei wird hier **nicht**
    /// angefasst, das macht der [`crate::image::ImageCache`] im Renderer.
    pub fn visible_image_items(&self) -> Vec<ImageItem> {
        if !matches!(self.text_source, TextSource::View) {
            return Vec::new();
        }
        let Some(view) = self.view.as_ref() else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for &rank in &self.visible_ranks {
            let Some(instance) = self.instances.get(rank) else {
                continue;
            };
            if instance.hidden_mode > 0.5 {
                continue;
            }
            let Some(node) = view.nodes.get(rank) else {
                continue;
            };
            if !node.node.kind.is_image() {
                continue;
            }
            let Some(rel) = node.node.media() else {
                continue;
            };
            items.push(ImageItem {
                oid: node.node.id.clone(),
                rect: Rect::new(
                    instance.min[0] as f64,
                    instance.min[1] as f64,
                    instance.size[0] as f64,
                    instance.size[1] as f64,
                ),
                rel: rel.to_string(),
                // Kartei-Fokus: das Bild folgt der Deckkraft der Box.
                alpha: if instance.dim > 0.5 { DIM_OPACITY } else { 1.0 },
            });
        }
        items
    }

    /// Medienverzeichnis des Stores ([`crate::media::media_root`]) — `None`
    /// ohne Store. Der Renderer loest daraus die Bildpfade auf.
    pub fn media_root(&self) -> Option<&Path> {
        self.media_root.as_deref()
    }

    /// Medienverzeichnis setzen (aus der Store-Herkunft, siehe `source.rs`).
    pub fn set_media_root(&mut self, root: Option<PathBuf>) {
        self.media_root = root;
    }

    /// Rolle einer Node (Schrift- und Farbwahl des Textpasses).
    ///
    /// Genau die Rolle, mit der [`Scene::visible_text_items`] den Text legt —
    /// der Aufrufer kann damit dieselbe Hoehe messen
    /// ([`crate::text::TextRenderer::height_for_content`]).
    pub fn node_role(&self, rank: usize) -> Role {
        match self.text_source {
            TextSource::View => self
                .view
                .as_ref()
                .and_then(|view| view.nodes.get(rank))
                .map_or(Role::Statement, CanvasNode::role),
            TextSource::Synthetic => Role::ALL[rank % Role::ALL.len()],
        }
    }

    /// Kamera so setzen, dass `bounds` mit Rand in den Viewport passt.
    ///
    /// Rechnet mit den Kamera-Primitiven aus `thoughtloom-core` (dieselbe
    /// Zoom-Klemmung `[0.09, 2.5]`).
    pub fn fit(&mut self, viewport: Viewport, margin_px: f64) {
        if self.bounds.w <= 0.0 || self.bounds.h <= 0.0 {
            return;
        }
        let margin = margin_px.max(0.0);
        let avail_w = (viewport.width - 2.0 * margin).max(1.0);
        let avail_h = (viewport.height - 2.0 * margin).max(1.0);
        let zoom = Camera::clamp_zoom((avail_w / self.bounds.w).min(avail_h / self.bounds.h));
        self.camera.zoom = zoom;
        self.camera.center = self.bounds.center();
    }

    /// Kamera so setzen, dass `rect` (z. B. der Region-Ausschnitt einer
    /// Kartei-Karte) mit Rand in den Viewport passt — dieselbe Rechenweise
    /// wie [`Scene::fit`], nur mit gegebenem Rechteck statt `bounds`
    /// (Kartei-Kamera-Sprung, Block B).
    pub fn fit_rect(&mut self, viewport: Viewport, rect: Rect, margin_px: f64) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let margin = margin_px.max(0.0);
        let avail_w = (viewport.width - 2.0 * margin).max(1.0);
        let avail_h = (viewport.height - 2.0 * margin).max(1.0);
        let zoom = Camera::clamp_zoom((avail_w / rect.w).min(avail_h / rect.h));
        self.camera.zoom = zoom;
        self.camera.center = rect.center();
    }

    /// Die Store-Projektion, sofern die Szene aus dem Store kommt.
    ///
    /// Grundlage der Interaktionssitzung ([`thoughtloom_core::CanvasSession`]):
    /// dieselben Nodes in derselben Zeichenreihenfolge wie
    /// [`Scene::instances`] — also dieselben Raenge.
    pub fn view(&self) -> Option<&CanvasView> {
        self.view.as_ref()
    }

    // --------------------------------------------------------------- Lasso

    /// Alle Nodes, deren Box das Welt-Rechteck `(x1, y1)`-`(x2, y2)`
    /// **schneidet** — Raenge aufsteigend (Zeichenreihenfolge).
    ///
    /// Die Ecken duerfen in beliebiger Reihenfolge kommen (Ziehen nach links
    /// oben ist der Normalfall); geantwortet wird aus dem Spatial-Grid
    /// ([`thoughtloom_core::SpatialGrid::visible`]), also demselben Index wie
    /// Culling und Hit-Test. Ein Rechteck ohne Ausdehnung (reiner Klick)
    /// faengt nichts. Rollen-/Praedikatfilter blenden nichts aus: wie
    /// [`Scene::select_all`] arbeitet das Lasso auf den Daten, nicht auf der
    /// Sicht.
    pub fn nodes_in_rect(&self, x1: f64, y1: f64, x2: f64, y2: f64) -> Vec<usize> {
        let rect = Rect::new(
            x1.min(x2),
            y1.min(y2),
            (x2 - x1).abs(),
            (y2 - y1).abs(),
        );
        if !(rect.w > 0.0) && !(rect.h > 0.0) {
            return Vec::new();
        }
        self.grid.visible(rect)
    }

    // ------------------------------------------------------------- Auswahl

    /// Anzahl der ausgewaehlten Nodes.
    pub fn selection_count(&self) -> usize {
        self.selected.len()
    }

    /// Objekt-IDs der Auswahl als HashSet (fuer Selection-Change-Trigger).
    /// Raenge ohne Store-ID fallen weg; leer ohne View.
    pub fn selection_ids_set(&self) -> HashSet<String> {
        let Some(view) = self.view.as_ref() else {
            return HashSet::new();
        };
        self.selected
            .iter()
            .filter_map(|&rank| view.nodes.get(rank).map(|n| n.node.id.clone()))
            .collect()
    }

    /// `true`, wenn mindestens eine Node ausgewaehlt ist.
    pub fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    /// `true`, wenn `rank` ausgewaehlt ist.
    pub fn is_selected(&self, rank: usize) -> bool {
        self.selected.contains(&rank)
    }

    /// Die ausgewaehlten Raenge (Ausgangspunkt fuer einen Gruppenzug).
    pub fn selection(&self) -> &HashSet<usize> {
        &self.selected
    }

    /// Auswahl durch genau diese Node ersetzen.
    pub fn select_only(&mut self, rank: usize) {
        self.selected.clear();
        self.selected.insert(rank);
    }

    /// Node zur Auswahl nehmen (Shift-Klick).
    pub fn add_selected(&mut self, rank: usize) {
        self.selected.insert(rank);
    }

    /// Node umschalten (Ctrl-Klick).
    pub fn toggle_selected(&mut self, rank: usize) {
        if !self.selected.remove(&rank) {
            self.selected.insert(rank);
        }
    }

    /// Alle Nodes auswaehlen.
    pub fn select_all(&mut self) {
        self.selected.clear();
        self.selected.extend(0..self.instances.len());
    }

    /// Auswahl aufheben.
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// Markiert die Auswahl im naechsten Frame: `selected` 1.0 schaltet im
    /// Shader rote Eckklammern um alle vier Ecken ein (aussen, 0 Gap,
    /// Weltgroesse — auch im Block-LOD sichtbar). Die Rollenfarbe bleibt
    /// stehen — gerade bei blauen Rollen waere ein blauer Balken kein Marker.
    ///
    /// Wirkt nur auf die Frame-Kopien in [`Scene::visible`]; die Grundfarben
    /// in [`Scene::instances`] bleiben unberuehrt, die Auswahl ist also rein
    /// vom Zustand getrieben. Der Shader zeichnet bewusst keine Eckklammern
    /// und keinen Ersatz-Rahmen.
    pub fn highlight_selection(&mut self, _target_is_srgb: bool) {
        if self.selected.is_empty() {
            return;
        }
        let len = self.visible.len().min(self.visible_ranks.len());
        for index in 0..len {
            if !self.selected.contains(&self.visible_ranks[index]) {
                continue;
            }
            if let Some(instance) = self.visible.get_mut(index) {
                instance.selected = 1.0;
            }
        }
    }

    /// Faerbt Suchtreffer (`/find`, `Ctrl+F`) im naechsten Frame ein:
    /// Treffer ausserhalb der Auswahl bekommen den Highlight-Rahmen
    /// (`ORANGE`), damit sie auch im Block-LOD sichtbar bleiben. Die Auswahl
    /// behaelt Vorrang (roter Streifen statt oranger Rahmen); die Grundfarben in [`Scene::instances`]
    /// bleiben unberuehrt — wie bei [`Scene::highlight_selection`] wirkt das
    /// nur auf die Frame-Kopien in [`Scene::visible`]. Treffer bekommen
    /// bewusst **keinen** roten Auswahlpunkt (`selected` bleibt 0.0).
    pub fn highlight_search_results(&mut self, target_is_srgb: bool) {
        if self.search_hits.is_empty() {
            return;
        }
        let highlight = color::ORANGE.to_target(target_is_srgb);
        let len = self.visible.len().min(self.visible_ranks.len());
        for index in 0..len {
            let rank = self.visible_ranks[index];
            if !self.search_hits.contains(&rank) || self.selected.contains(&rank) {
                continue;
            }
            if let Some(instance) = self.visible.get_mut(index) {
                instance.frame = highlight;
            }
        }
    }

    // ------------------------------------------------- Filter (Phase 5)

    /// Setzt den Rollenfilter: nur Nodes mit Rolle in `roles` sind sichtbar.
    /// `None` oder eine leere Menge hebt den Filter auf. Die Instanzliste
    /// bleibt erhalten — es aendert sich nur die Sicht ([`Scene::cull`]).
    pub fn set_role_filter(&mut self, roles: Option<HashSet<Role>>) {
        self.role_filter = match roles {
            Some(roles) if !roles.is_empty() => Some(roles),
            _ => None,
        };
    }

    /// Setzt den Praedikatfilter: nur Nodes an Kanten mit Praedikat in
    /// `predicates` sind sichtbar; andere Kanten werden nicht gebaut.
    /// `None` oder eine leere Menge hebt den Filter auf. Leere/whitespace
    /// Praedikate fallen weg.
    pub fn set_predicate_filter(&mut self, predicates: Option<HashSet<String>>) {
        let cleaned: HashSet<String> = predicates
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        self.predicate_filter = if cleaned.is_empty() { None } else { Some(cleaned) };
    }

    /// Hebt Rollen- und Praedikatfilter auf; Suchtreffer bleiben stehen.
    #[cfg(test)]
    pub fn clear_filters(&mut self) {
        self.role_filter = None;
        self.predicate_filter = None;
    }

    /// Aktiver Rollenfilter (`None` = kein Filter) — z. B. zum Erhalt beim
    /// Workspace-Wechsel.
    pub fn role_filter(&self) -> Option<HashSet<Role>> {
        self.role_filter.clone()
    }

    /// Aktiver Praedikatfilter (`None` = kein Filter).
    pub fn predicate_filter(&self) -> Option<HashSet<String>> {
        self.predicate_filter.clone()
    }

    /// `true`, wenn ein Rollen- oder Praedikatfilter aktiv ist.
    #[cfg(test)]
    pub fn has_active_filter(&self) -> bool {
        self.role_filter.is_some() || self.predicate_filter.is_some()
    }

    /// Objekt-IDs, die der Praedikatfilter durchlaesst (Enden von Kanten mit
    /// passendem Praedikat). `None` ohne aktiven Praedikatfilter.
    fn predicate_keep_ids(&self) -> Option<HashSet<String>> {
        let wanted = self.predicate_filter.as_ref()?;
        if wanted.is_empty() {
            return None;
        }
        let Some(view) = self.view.as_ref() else {
            return Some(HashSet::new());
        };
        Some(
            view.edges
                .iter()
                .filter(|e| wanted.contains(e.predicate.as_str()))
                .flat_map(|e| [e.source.clone(), e.target.clone()])
                .collect(),
        )
    }

    /// `true`, wenn `rank` unter den aktiven Filtern sichtbar ist (reine
    /// Abfrage, ohne Kamera/Culling). Unbekannte Raenge sind unsichtbar.
    pub fn is_filter_visible(&self, rank: usize) -> bool {
        self.is_filter_visible_with(rank, self.predicate_keep_ids().as_ref())
    }

    fn is_filter_visible_with(&self, rank: usize, keep: Option<&HashSet<String>>) -> bool {
        if rank >= self.instances.len() {
            return false;
        }
        if let Some(roles) = self.role_filter.as_ref() {
            if !roles.is_empty() && !roles.contains(&self.node_role(rank)) {
                return false;
            }
        }
        if let Some(keep) = keep {
            let Some(id) = self.view.as_ref().and_then(|v| v.nodes.get(rank)).map(|n| n.node.id.as_str()) else {
                return false;
            };
            if !keep.contains(id) {
                return false;
            }
        }
        true
    }

    /// Alle filter-sichtbaren Raenge in Zeichenreihenfolge (ohne
    /// Kamera-Culling — reine Filterfrage).
    pub fn filtered_ranks(&self) -> Vec<usize> {
        let keep = self.predicate_keep_ids();
        (0..self.instances.len())
            .filter(|rank| self.is_filter_visible_with(*rank, keep.as_ref()))
            .collect()
    }

    /// Anzahl der filter-sichtbaren Nodes (pruefbare reine Abfrage; die
    /// Instanzliste selbst bleibt unangetastet).
    pub fn filter_visible_count(&self) -> usize {
        self.filtered_ranks().len()
    }

    /// Kanten, die unter den aktiven Filtern sichtbar bleiben: Praedikat im
    /// Filter (wenn gesetzt) und beide Enden filter-sichtbar. Reine Abfrage
    /// ohne GPU; `0` ohne Store-Projektion.
    pub fn filtered_edges(&self) -> Vec<&Edge> {
        let Some(view) = self.view.as_ref() else {
            return Vec::new();
        };
        let keep = self.predicate_keep_ids();
        let rank_of = |id: &str| -> Option<usize> {
            view.nodes.iter().position(|n| n.node.id == id)
        };
        view.edges
            .iter()
            .filter(|edge| {
                if let Some(wanted) = self.predicate_filter.as_ref() {
                    if !wanted.is_empty() && !wanted.contains(edge.predicate.as_str()) {
                        return false;
                    }
                }
                match (rank_of(&edge.source), rank_of(&edge.target)) {
                    (Some(a), Some(b)) => {
                        self.is_filter_visible_with(a, keep.as_ref())
                            && self.is_filter_visible_with(b, keep.as_ref())
                    }
                    _ => false,
                }
            })
            .collect()
    }

    /// Anzahl der unter den aktiven Filtern sichtbaren Kanten.
    pub fn filtered_edge_count(&self) -> usize {
        self.filtered_edges().len()
    }

    // ------------------------------------------------- Suche (Phase 5)

    /// Legt Suchtreffer als Zeichenraenge fest (`/find`, `Ctrl+F` ueber
    /// `thoughtloom_core::search::ranks_for_hits`). Ungueltige Raenge fallen weg,
    /// Dubletten kommen nur einmal vor. Kein Filter — nur logischer Stand
    /// fuer [`Scene::highlight_search_results`].
    pub fn set_search_hits(&mut self, ranks: &[usize]) {
        self.search_hits = ranks
            .iter()
            .copied()
            .filter(|rank| *rank < self.instances.len())
            .collect();
    }

    /// Loescht alle Suchtreffer (z. B. bei Workspace-Wechsel oder `Esc`).
    pub fn clear_search_hits(&mut self) {
        self.search_hits.clear();
    }

    /// Anzahl der Suchtreffer.
    #[cfg(test)]
    pub fn search_hit_count(&self) -> usize {
        self.search_hits.len()
    }

    /// `true`, wenn `rank` ein Suchtreffer ist.
    #[cfg(test)]
    pub fn is_search_hit(&self, rank: usize) -> bool {
        self.search_hits.contains(&rank)
    }

    /// Suchtreffer aufsteigend (Zeichenreihenfolge).
    #[cfg(test)]
    pub fn search_hits_sorted(&self) -> Vec<usize> {
        let mut hits: Vec<usize> = self.search_hits.iter().copied().collect();
        hits.sort_unstable();
        hits
    }

    // ------------------------------------------------ lokales Node-Modell

    /// Obere linke Ecke einer Node in Weltkoordinaten.
    pub fn node_pos(&self, rank: usize) -> Option<Point> {
        self.instances
            .get(rank)
            .map(|instance| Point::new(instance.min[0] as f64, instance.min[1] as f64))
    }

    /// Setzt die obere linke Ecke einer Node im lokalen Modell: Instanz,
    /// Gitter **und** Store-Projektion, damit Culling, Text und Kanten der
    /// Bewegung im selben Frame folgen. Die Store-Mutation sammelt die
    /// Interaktionssitzung, nicht die Szene.
    pub fn set_node_pos(&mut self, rank: usize, top_left: Point) -> bool {
        let (w, h) = match self.instances.get(rank) {
            Some(instance) => (instance.size[0] as f64, instance.size[1] as f64),
            None => return false,
        };
        if let Some(instance) = self.instances.get_mut(rank) {
            instance.min = [top_left.x as f32, top_left.y as f32];
        }
        self.grid.set_rect(rank, Rect::new(top_left.x, top_left.y, w, h));
        if let Some(node) = self
            .view
            .as_mut()
            .and_then(|view| view.nodes.get_mut(rank))
        {
            node.placement.x = top_left.x;
            node.placement.y = top_left.y;
            node.rect = Rect::new(top_left.x, top_left.y, w, h);
        }
        true
    }

    /// Setzt die **content-abgeleitete** Hoehe einer Node lokal: Instanz,
    /// Spatial-Grid und die mitgefuehrte Projektion (`CanvasNode::rect.h`),
    /// damit Culling, Hit-Test, Kantenanker und Textpass derselben Box folgen.
    ///
    /// `Placement.h` bleibt **unveraendert** (Store-Default `0`): die Hoehe ist
    /// lokal aus dem umbrochenen Text abgeleitet und wird nirgends
    /// persistiert — beim naechsten Laden entsteht sie erneut aus dem Inhalt.
    /// Es entsteht deshalb auch keine [`thoughtloom_core::Mutation`].
    ///
    /// `false` bei unbekanntem Rang oder nicht-endlicher Hoehe; die Breite
    /// bleibt unangetastet (die Zettelbreite ist stabil).
    pub fn set_node_height(&mut self, rank: usize, height: f32) -> bool {
        if !height.is_finite() || height <= 0.0 {
            return false;
        }
        let Some(instance) = self.instances.get_mut(rank) else {
            return false;
        };
        instance.size[1] = height;
        let rect = Rect::new(
            instance.min[0] as f64,
            instance.min[1] as f64,
            instance.size[0] as f64,
            height as f64,
        );
        self.grid.set_rect(rank, rect);
        if let Some(node) = self
            .view
            .as_mut()
            .and_then(|view| view.nodes.get_mut(rank))
        {
            node.rect = rect;
        }
        // Gewachsene Zettel gehoeren in die Szenengrenzen, sonst passt
        // [`Scene::fit`] ("alles einpassen") sie nicht mit ein. O(1) und
        // konservativ: die Grenzen wachsen nur, ein spaeteres
        // [`Scene::recompute_bounds`] zieht sie wieder genau.
        if self.bounds.w > 0.0 && self.bounds.h > 0.0 {
            self.bounds = self.bounds.union(rect);
        }
        true
    }

    /// Setzt die Breite einer Notiz lokal: Instanz, Spatial-Grid und die
    /// mitgefuehrte Projektion (`CanvasNode::rect.w` + `placement.w`), damit
    /// Culling, Hit-Test, Kantenanker und Textpass derselben Box folgen. Die
    /// Store-Mutation sammelt die Interaktionssitzung
    /// ([`thoughtloom_core::CanvasSession::resize_node`]).
    ///
    /// `false` bei unbekanntem Rang oder nicht-endlicher/nicht-positiver
    /// Breite.
    pub fn set_node_width(&mut self, rank: usize, width: f32) -> bool {
        if !width.is_finite() || width <= 0.0 {
            return false;
        }
        let Some(instance) = self.instances.get_mut(rank) else {
            return false;
        };
        instance.size[0] = width;
        let rect = Rect::new(
            instance.min[0] as f64,
            instance.min[1] as f64,
            width as f64,
            instance.size[1] as f64,
        );
        self.grid.set_rect(rank, rect);
        if let Some(node) = self
            .view
            .as_mut()
            .and_then(|view| view.nodes.get_mut(rank))
        {
            node.rect = rect;
            node.placement.w = width as f64;
        }
        if self.bounds.w > 0.0 && self.bounds.h > 0.0 {
            self.bounds = self.bounds.union(rect);
        }
        true
    }

    /// Grenzen der Szene aus den aktuellen Instanzen neu berechnen.
    ///
    /// Nach Hoehenaenderungen ([`Scene::set_node_height`]) ist [`Scene::bounds`]
    /// sonst der Ladezeit-Stand; [`Scene::fit`] ("alles einpassen") wuerde die
    /// gewachsenen Zettel abschneiden.
    pub fn recompute_bounds(&mut self) {
        let mut bounds: Option<Rect> = None;
        for instance in &self.instances {
            let rect = Rect::new(
                instance.min[0] as f64,
                instance.min[1] as f64,
                instance.size[0] as f64,
                instance.size[1] as f64,
            );
            bounds = Some(match bounds {
                Some(current) => current.union(rect),
                None => rect,
            });
        }
        if let Some(bounds) = bounds {
            self.bounds = bounds;
        }
    }

    // ----------------------------------------------- Kartei-Verdeckung

    /// Setzt den Kartei-Verdeckungsmodus eines Rangs (0 voll, 1 Huelle,
    /// 2 Block). `false` bei unbekanntem Rang.
    pub fn set_hidden_mode(&mut self, rank: usize, mode: f32) -> bool {
        let Some(instance) = self.instances.get_mut(rank) else {
            return false;
        };
        instance.set_hidden_mode(mode);
        true
    }

    /// Alle Verdeckungsmodi zuruecksetzen (normales Canvas-Verhalten).
    pub fn clear_hidden_modes(&mut self) {
        for instance in &mut self.instances {
            instance.hidden_mode = 0.0;
        }
        for instance in &mut self.visible {
            instance.hidden_mode = 0.0;
        }
    }

    /// Verdeckungsmodus eines Rangs (0 ohne Kartei).
    pub fn hidden_mode(&self, rank: usize) -> f32 {
        self.instances.get(rank).map_or(0.0, |i| i.hidden_mode)
    }

    // ---------------------------------------------------- Kartei-Fokus

    /// Kartei-Fokus-Deckkraft eines Rangs setzen (0 = voll, 1 = ~25 %).
    /// `false` bei unbekanntem Rang.
    #[cfg(test)]
    pub fn set_dim(&mut self, rank: usize, dim: f32) -> bool {
        let Some(instance) = self.instances.get_mut(rank) else {
            return false;
        };
        instance.set_dim(dim);
        true
    }

    /// Alle Fokus-Deckkraefte zuruecksetzen (normales Canvas-Verhalten).
    pub fn clear_dim(&mut self) {
        for instance in &mut self.instances {
            instance.dim = 0.0;
        }
        for instance in &mut self.visible {
            instance.dim = 0.0;
        }
    }

    /// Deckkraft eines Rangs (0 ohne Kartei-Fokus).
    #[cfg(test)]
    pub fn dim(&self, rank: usize) -> f32 {
        self.instances.get(rank).map_or(0.0, |i| i.dim)
    }

    /// Dimmt alles **ausserhalb** des Zettelnetzes: jeder Rang, dessen
    /// Objekt-ID nicht in `oids` steht, bekommt `dim=1` (~25 % Deckkraft im
    /// Shader). Ohne Store-IDs (synthetische Szene) bleibt alles voll.
    ///
    /// Merkt sich die OIDs zusaetzlich in [`Scene::kartei_focus`] — daraus
    /// dimmt [`Scene::rebuild_edges`] Kanten, die das Netz verlassen (nur
    /// ein Ende drin), auf dieselbe Restdeckkraft.
    ///
    /// Vorher wird [`Scene::clear_dim`] gerufen — Aufrufmustermal wie
    /// [`Scene::clear_hidden_modes`] in [`crate::app::App::apply_kartei_modes`].
    pub fn set_kartei_focus(&mut self, oids: &HashSet<String>) {
        self.clear_dim();
        self.kartei_focus = Some(oids.clone());
        if oids.is_empty() {
            return;
        }
        // Ranks erst unveraenderlich aufloesen, dann setzen — `node_id`
        // liest dieselbe Projektion, deren Instanzen gerade veraendert werden.
        let dim_ranks: Vec<usize> = (0..self.instances.len())
            .filter(|&rank| self.node_id(rank).is_some_and(|id| !oids.contains(id)))
            .collect();
        for rank in dim_ranks {
            if let Some(instance) = self.instances.get_mut(rank) {
                instance.set_dim(1.0);
            }
        }
    }

    /// Hebt den Kartei-Fokus auf: alle Deckkraefte voll, Kanten wieder voll.
    pub fn clear_kartei_focus(&mut self) {
        self.clear_dim();
        self.kartei_focus = None;
    }

    /// Die OIDs des aktuellen Kartei-Fokus (Kanten-Dimmung, App-Abfragen).
    /// `None` ohne Fokus.
    #[cfg(test)]
    pub fn kartei_focus(&self) -> Option<&HashSet<String>> {
        self.kartei_focus.as_ref()
    }

    /// IDs der aktuell nicht gedimmten (fokussierten) Nodes.
    #[cfg(test)]
    pub fn kartei_focus_ids(&self) -> HashSet<String> {
        self.instances
            .iter()
            .enumerate()
            .filter(|(_, instance)| instance.dim < 0.5)
            .filter_map(|(rank, _)| self.node_id(rank).map(str::to_string))
            .collect()
    }

    // -------------------------------------------------------- Texteditor

    /// Objekt-ID einer Node — `None` bei synthetischen Szenen.
    pub fn node_id(&self, rank: usize) -> Option<&str> {
        self.view.as_ref()?.nodes.get(rank).map(CanvasNode::id)
    }

    /// Umgekehrter Weg zu [`Scene::node_id`]: der Rang einer Objekt-ID.
    ///
    /// `None` bei synthetischen Szenen und unbekannter ID. Der Scan ist
    /// linear — Aufrufer sind Einzelaktionen (Kommandozeile), kein Frame-Pfad.
    pub fn rank_of_id(&self, id: &str) -> Option<usize> {
        self.view
            .as_ref()?
            .nodes
            .iter()
            .position(|node| node.id() == id)
    }

    /// Der Text, den der Editor fuer diese Node laden wuerde: lokaler
    /// Editor-Stand vor der Store-Projektion.
    ///
    /// `None` fuer Bild-Nodes (sie tragen keinen Text) und fuer Raenge ohne
    /// Node; leerer Text ist ein gueltiger Ausgangspunkt.
    pub fn node_content(&self, rank: usize) -> Option<&str> {
        if let Some(text) = self.content_overrides.get(&rank) {
            return Some(text.as_str());
        }
        match self.text_source {
            TextSource::View => {
                let node = self.view.as_ref()?.nodes.get(rank)?;
                if node.node.kind.is_image() {
                    None
                } else {
                    Some(node.node.content.as_str())
                }
            }
            TextSource::Synthetic => {
                self.instances.get(rank)?;
                Some(SYNTHETIC_TEXTS[rank % SYNTHETIC_TEXTS.len()])
            }
        }
    }

    /// Uebernimmt Text in das lokale Modell: der naechste Textpass zeichnet
    /// ihn, und die Store-Projektion fuehrt denselben Stand. Die
    /// Store-Mutation sammelt die Sitzung
    /// ([`thoughtloom_core::CanvasSession::set_node_content`]).
    ///
    /// `false`, wenn der Rang keine Node ist.
    pub fn set_node_content(&mut self, rank: usize, content: String) -> bool {
        if rank >= self.instances.len() {
            return false;
        }
        if let Some(node) = self.view.as_mut().and_then(|view| view.nodes.get_mut(rank)) {
            node.node.content = content.clone();
        }
        self.content_overrides.insert(rank, content);
        true
    }

    /// Markiert `rank` als bearbeitete Node: ihr Text wird ohne Boxhoehe
    /// gelegt, damit der Entwurf mehrzeilig sichtbar bleibt.
    pub fn begin_edit(&mut self, rank: usize) {
        self.editing = Some(rank);
    }

    /// Beendet den Bearbeitungszustand: der Text der Node wird wieder mit
    /// Boxhoehe gelegt.
    pub fn end_edit(&mut self) {
        self.editing = None;
    }

    /// Die echte Canvas-Projektion aus `thoughtloom_core::Database::canvas_view`.
    ///
    /// Die Projektion wird mitgefuehrt (Inhalte fuer den Textpass, Relationen
    /// fuer den Kantenpass); die Instanzliste bleibt exakt parallel zu
    /// `view.nodes`.
    pub fn from_canvas_view(view: &CanvasView, target_is_srgb: bool) -> Scene {
        let mut instances = Vec::with_capacity(view.nodes.len());
        let mut grid = SpatialGrid::new(DEFAULT_CELL_SIZE);
        let mut bounds: Option<Rect> = None;

        for node in &view.nodes {
            instances.push(Instance::for_role(node.role(), node.rect, target_is_srgb));
            grid.insert(node.node.id.clone(), node.rect);
            bounds = Some(match bounds {
                Some(b) => b.union(node.rect),
                None => node.rect,
            });
        }

        Scene::new(
            instances,
            grid,
            view.camera,
            bounds.unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0)),
            Some(view.clone()),
            TextSource::View,
        )
    }

    /// Uebernimmt eine neue Store-Projektion in die **laufende** Szene:
    /// Instanzen, Gitter, Grenzen und Kantenquelle werden aus `view` neu
    /// gebaut, die Kamera bleibt die des Renderers.
    ///
    /// Gedacht fuer Kommandos, die Raenge verschieben — Verwerfen,
    /// Wiederherstellen, Undo: die Sitzung ist das massgebliche lokale Modell,
    /// die Szene nur ihre sichtbare Projektion. Auswahl und Editorstand werden
    /// verworfen, weil beide an alte Raenge gebunden sind. Suchtreffer fallen
    /// aus demselben Grund weg; Rollen-/Praedikatfilter bleiben bestehen
    /// (sie sind rollen-/praedikat-, nicht ranggebunden) und das
    /// Medienverzeichnis ebenso (dasselbe Store-Verzeichnis).
    pub fn adopt_view(&mut self, view: &CanvasView, target_is_srgb: bool) {
        let rebuilt = Scene::from_canvas_view(view, target_is_srgb);
        self.instances = rebuilt.instances;
        self.grid = rebuilt.grid;
        self.bounds = rebuilt.bounds;
        self.view = rebuilt.view;
        self.visible.clear();
        self.visible_ranks.clear();
        self.selected.clear();
        self.search_hits.clear();
        self.content_overrides.clear();
        self.editing = None;
    }

    /// Der ganze Raum aus `thoughtloom_core::WorkspaceSnapshot`.
    ///
    /// Anders als die Canvas-Projektion kennt der Snapshot **keine**
    /// Placements; sie werden ueber `snap.canvas_view_id` nachgeladen. Damit
    /// zeigt dieser Pfad auch Objekte ohne Platzierung — sie landen in einer
    /// Reihe unterhalb der platzierten Nodes statt zu verschwinden. Aus der
    /// flachen Node-Liste wird eine eigene `CanvasView` gebaut, damit Text und
    /// Kanten denselben Pfad wie im Store-Fall nehmen.
    pub fn from_snapshot(
        db: &Database,
        snap: &WorkspaceSnapshot,
        target_is_srgb: bool,
    ) -> Result<Scene, CoreError> {
        let placements: HashMap<String, Placement> = match &snap.canvas_view_id {
            Some(view_id) => db.placements(view_id)?.into_iter().collect(),
            None => HashMap::new(),
        };

        let mut nodes: Vec<CanvasNode> = Vec::with_capacity(snap.nodes.len());
        let mut instances = Vec::with_capacity(snap.nodes.len());
        let mut grid = SpatialGrid::new(DEFAULT_CELL_SIZE);
        let mut bounds: Option<Rect> = None;
        let mut unplaced: Vec<&Node> = Vec::new();

        for node in &snap.nodes {
            match placements.get(&node.id) {
                Some(placement) => {
                    let rect = resolve_rect(node, placement);
                    nodes.push(CanvasNode {
                        node: node.clone(),
                        placement: *placement,
                        rect,
                    });
                    instances.push(Instance::for_role(node.role, rect, target_is_srgb));
                    grid.insert(node.id.clone(), rect);
                    bounds = Some(match bounds {
                        Some(b) => b.union(rect),
                        None => rect,
                    });
                }
                None => unplaced.push(node),
            }
        }

        // Objekte ohne Platzierung: eigene Reihe unterhalb des Bestands,
        // damit sie sichtbar bleiben (statt bei (0,0) uebereinanderzuliegen).
        let strip_y = bounds.map(|b| b.max_y() + 240.0).unwrap_or(0.0);
        for (i, node) in unplaced.iter().enumerate() {
            let rect = Rect::new(
                i as f64 * (NOTE_W_DEFAULT + 40.0),
                strip_y,
                NOTE_W_DEFAULT,
                NOTE_H_DEFAULT,
            );
            nodes.push(CanvasNode {
                node: (*node).clone(),
                placement: Placement {
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                    z: 0,
                    ord: i as f64,
                    collapsed: false,
                },
                rect,
            });
            instances.push(Instance::for_role(node.role, rect, target_is_srgb));
            grid.insert(node.id.clone(), rect);
            bounds = Some(match bounds {
                Some(b) => b.union(rect),
                None => rect,
            });
        }

        // Nur Relationen, deren beide Enden in dieser Liste stehen.
        let placed: HashSet<&str> = nodes.iter().map(|node| node.id()).collect();
        let edges: Vec<Edge> = snap
            .edges
            .iter()
            .filter(|edge| {
                placed.contains(edge.source.as_str()) && placed.contains(edge.target.as_str())
            })
            .cloned()
            .collect();
        drop(placed);

        let (view_name, config) = match snap
            .views
            .iter()
            .find(|view| Some(&view.id) == snap.canvas_view_id.as_ref())
        {
            Some(view) => (view.name.clone(), view.config.clone()),
            None => (snap.name.clone(), Default::default()),
        };
        let view = CanvasView {
            view_id: snap.canvas_view_id.clone().unwrap_or_default(),
            workspace: snap.workspace.clone(),
            name: view_name,
            config,
            camera: snap.camera,
            nodes,
            edges,
        };

        Ok(Scene::new(
            instances,
            grid,
            snap.camera,
            bounds.unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0)),
            Some(view),
            TextSource::View,
        ))
    }

    /// Synthetische Szene mit `count` Nodes — fuer Messungen ohne Store.
    ///
    /// Deterministisch (fester Seed): gleiche Node-Zahl, gleiches Bild. Das
    /// Layout ist ein gleichmaessiges Raster mit etwas Streuung; die Rollen
    /// laufen zyklisch durch alle neun.
    pub fn synthetic(count: usize, target_is_srgb: bool) -> Scene {
        const CELL_W: f64 = 460.0;
        const CELL_H: f64 = 140.0;
        const WIDTHS: [f64; 3] = [220.0, 380.0, 520.0];

        let count = count.max(1);
        let cols = (count as f64).sqrt().ceil().max(1.0) as usize;

        let mut instances = Vec::with_capacity(count);
        let mut grid = SpatialGrid::new(DEFAULT_CELL_SIZE);
        let mut bounds: Option<Rect> = None;
        let mut rng = XorShift64::new(0x9e37_79b9_7f4a_7c15);

        for i in 0..count {
            let roll = rng.next_u64();
            let w = WIDTHS[(roll % WIDTHS.len() as u64) as usize];
            let h = if (roll >> 8) % 17 == 0 {
                120.0
            } else {
                NOTE_H_DEFAULT
            };
            let jitter_x = ((roll >> 16) % 40) as f64;
            let jitter_y = ((roll >> 24) % 24) as f64;

            let rect = Rect::new(
                (i % cols) as f64 * CELL_W + jitter_x,
                (i / cols) as f64 * CELL_H + jitter_y,
                w,
                h,
            );
            let role = Role::ALL[i % Role::ALL.len()];

            instances.push(Instance::for_role(role, rect, target_is_srgb));
            grid.insert(format!("synthetic:{i}"), rect);
            bounds = Some(match bounds {
                Some(b) => b.union(rect),
                None => rect,
            });
        }

        let bounds = bounds.unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0));
        // Startpose: Mitte der Szene, halber Zoom — so ist beim Start sowohl
        // der Rahmen-LOD als auch beim Herauszoomen der Block-LOD zu sehen.
        let camera = Camera::new(bounds.center(), 0.5);

        Scene::new(
            instances,
            grid,
            camera,
            bounds,
            None,
            TextSource::Synthetic,
        )
    }
}

/// Deterministischer PRNG (xorshift64*): keine Zusatzabhaengigkeit, gleiche
/// Szene bei gleichem Seed.
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> XorShift64 {
        XorShift64(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use thoughtloom_core::NodeKind;

    fn canvas_node(id: &str, role: Role, x: f64) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), role.as_str().to_string());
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
            y: 0.0,
            w: 0.0,
            h: 0.0,
            z: 0,
            ord: x,
            collapsed: false,
        };
        let rect = Rect::new(x, 0.0, 380.0, 84.0);
        CanvasNode {
            node,
            placement,
            rect,
        }
    }

    fn edge(id: &str, source: &str, predicate: &str, target: &str) -> Edge {
        Edge {
            id: id.to_string(),
            workspace: "ws".to_string(),
            source: source.to_string(),
            predicate: predicate.to_string(),
            target: target.to_string(),
            created: "2026-01-01T00:00:00".to_string(),
            cascaded: false,
            style: None,
        }
    }

    /// Drei Nodes (statement/question/action) plus zwei Kanten:
    /// a -sys:child-> b, b -belegt-> c.
    fn test_view() -> CanvasView {
        CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![
                canvas_node("a", Role::Statement, 0.0),
                canvas_node("b", Role::Question, 500.0),
                canvas_node("c", Role::Action, 1000.0),
            ],
            edges: vec![
                edge("e1", "a", "sys:child", "b"),
                edge("e2", "b", "belegt", "c"),
            ],
        }
    }

    fn roles(list: &[Role]) -> Option<HashSet<Role>> {
        Some(list.iter().copied().collect())
    }

    /// Bild-Zettel (kind=image plus Attribut `media`) liefern ein Bild-Item,
    /// normale Zettel nicht; das Medienverzeichnis kommt aus dem Store.
    #[test]
    fn bild_nodes_liefern_bild_items_und_medienverzeichnis() {
        let mut attrs = HashMap::new();
        attrs.insert("media".to_string(), "media/abc.png".to_string());
        let image = CanvasNode {
            node: Node::new(
                "img".to_string(),
                "ws".to_string(),
                NodeKind::image(),
                "bild.png".to_string(),
                "2026-01-01T00:00:00".to_string(),
                "2026-01-01T00:00:00".to_string(),
                attrs,
            ),
            placement: Placement {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                z: 0,
                ord: 0.0,
                collapsed: false,
            },
            rect: Rect::new(0.0, 0.0, 480.0, 360.0),
        };
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![canvas_node("a", Role::Statement, -2000.0), image],
            edges: vec![],
        };
        let mut scene = Scene::from_canvas_view(&view, true);
        assert!(scene.media_root().is_none(), "ohne Store kein Medienpfad");
        scene.set_media_root(Some(PathBuf::from("/tmp/store")));
        assert_eq!(scene.media_root(), Some(Path::new("/tmp/store")));
        // Ohne Culling ist noch nichts sichtbar.
        assert!(scene.visible_image_items().is_empty());
        scene.cull(Viewport::new(800.0, 600.0), 0.0);
        let items = scene.visible_image_items();
        assert_eq!(items.len(), 1, "nur der Bild-Zettel");
        assert_eq!(items[0].oid, "img");
        assert_eq!(items[0].rel, "media/abc.png");
        assert_eq!(items[0].rect, Rect::new(0.0, 0.0, 480.0, 360.0));
        assert_eq!(items[0].alpha, 1.0);
        // Kartei-verdeckt (hidden_mode 2) liefert kein Bild — wie beim Text.
        scene.set_hidden_mode(1, 2.0);
        scene.cull(Viewport::new(800.0, 600.0), 0.0);
        assert!(scene.visible_image_items().is_empty());
    }

    fn predicates(list: &[&str]) -> Option<HashSet<String>> {
        Some(list.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn ohne_filter_alle_sichtbar_instancen_bleiben() {
        let scene = Scene::from_canvas_view(&test_view(), true);
        assert!(!scene.has_active_filter());
        assert_eq!(scene.filter_visible_count(), 3);
        assert_eq!(scene.filtered_ranks(), vec![0, 1, 2]);
        assert_eq!(scene.filtered_edge_count(), 2);
        assert_eq!(scene.len(), 3, "Filter duerfen keine Instanz entfernen");
    }

    #[test]
    fn rollenfilter_blendet_aus_und_clear_holt_zurueck() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        scene.set_role_filter(roles(&[Role::Question]));
        assert!(scene.has_active_filter());
        assert_eq!(scene.filter_visible_count(), 1);
        assert!(!scene.is_filter_visible(0));
        assert!(scene.is_filter_visible(1));
        assert!(!scene.is_filter_visible(2));
        assert!(!scene.is_filter_visible(99), "unbekannter Rang ist unsichtbar");
        assert_eq!(scene.len(), 3, "Original-Instanzen bleiben erhalten");
        // Leere Menge hebt auf wie None.
        scene.set_role_filter(roles(&[]));
        assert!(!scene.has_active_filter());
        assert_eq!(scene.filter_visible_count(), 3);
        scene.set_role_filter(roles(&[Role::Question]));
        scene.clear_filters();
        assert!(!scene.has_active_filter());
        assert_eq!(scene.filter_visible_count(), 3);
    }

    #[test]
    fn praedikatfilter_braucht_kante_mit_praedikat() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        scene.set_predicate_filter(predicates(&["sys:child"]));
        assert!(scene.has_active_filter());
        assert_eq!(scene.filtered_ranks(), vec![0, 1]);
        assert_eq!(scene.filter_visible_count(), 2);
        assert_eq!(scene.filtered_edge_count(), 1);
        assert_eq!(scene.filtered_edges()[0].id, "e1");
        // Unbekanntes Praedikat: keine Node haengt daran.
        scene.set_predicate_filter(predicates(&["gibt-es-nicht"]));
        assert_eq!(scene.filter_visible_count(), 0);
        assert_eq!(scene.filtered_edge_count(), 0);
        assert_eq!(scene.len(), 3, "Original-Instanzen bleiben erhalten");
    }

    #[test]
    fn kombinierter_rollen_und_praedikatfilter() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        scene.set_role_filter(roles(&[Role::Statement, Role::Question]));
        scene.set_predicate_filter(predicates(&["belegt"]));
        // belegt haengt an b, c — c faellt ueber die Rolle weg.
        assert_eq!(scene.filtered_ranks(), vec![1]);
        assert_eq!(scene.filtered_edge_count(), 0, "e2-Endpunkt c ist rollengefiltert");
        scene.clear_filters();
        assert_eq!(scene.filter_visible_count(), 3);
    }

    #[test]
    fn cull_respektiert_filter() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        let viewport = Viewport::new(4000.0, 4000.0);
        scene.camera.center = Point::new(700.0, 40.0);
        let unfiltered = scene.cull(viewport, 0.0);
        assert_eq!(unfiltered, 3);
        scene.set_role_filter(roles(&[Role::Action]));
        let filtered = scene.cull(viewport, 0.0);
        assert_eq!(filtered, 1);
        assert_eq!(scene.visible_ranks, vec![2]);
        assert_eq!(scene.len(), 3, "Culling entfernt keine Instanzen");
    }

    #[test]
    fn suche_grenzen_ungueltig_dedup_clear() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        assert_eq!(scene.search_hit_count(), 0);
        scene.set_search_hits(&[1, 1, 2, 99]);
        assert_eq!(scene.search_hit_count(), 2, "Dublette einmal, 99 faellt weg");
        assert!(scene.is_search_hit(1));
        assert!(!scene.is_search_hit(0));
        assert!(!scene.is_search_hit(99));
        assert_eq!(scene.search_hits_sorted(), vec![1, 2]);
        scene.clear_search_hits();
        assert_eq!(scene.search_hit_count(), 0);
        assert!(!scene.is_search_hit(1));
    }

    #[test]
    fn highlight_trifft_nur_frame_kopien_auswahl_behaelt_vorrang() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        let viewport = Viewport::new(4000.0, 4000.0);
        scene.camera.center = Point::new(700.0, 40.0);
        scene.cull(viewport, 0.0);
        let base_frame = scene.instances[1].frame;
        scene.set_search_hits(&[0, 1]);
        scene.select_only(1);
        scene.highlight_selection(true);
        scene.highlight_search_results(true);
        // Treffer 0: Highlight-Rahmen; Auswahl 1: Rollenfarbe plus Streifen-Flag.
        let orange = color::ORANGE.to_target(true);
        let at = |rank: usize| {
            scene
                .visible_ranks
                .iter()
                .position(|r| *r == rank)
                .map(|i| scene.visible[i])
        };
        assert_eq!(at(0).map(|i| i.frame), Some(orange));
        assert_eq!(at(1).map(|i| i.frame), Some(base_frame));
        assert_eq!(at(1).map(|i| i.selected), Some(1.0));
        assert_eq!(at(0).map(|i| i.selected), Some(0.0));
        assert_eq!(
            scene.instances[1].frame, base_frame,
            "Grundfarben bleiben unberuehrt"
        );
    }

    #[test]
    fn adopt_behaelt_filter_verwirft_suche() {
        let view = test_view();
        let mut scene = Scene::from_canvas_view(&view, true);
        scene.set_role_filter(roles(&[Role::Question]));
        scene.set_search_hits(&[1]);
        scene.adopt_view(&view, true);
        assert!(scene.has_active_filter(), "Filter sind rangunabhaengig");
        assert_eq!(scene.filter_visible_count(), 1);
        assert_eq!(scene.search_hit_count(), 0, "Raenge sind stale nach adopt");
    }

    fn oids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Kartei-Fokus (Block B): `dim` an Rang halten, aussen gedimmt, innen
    /// voll; clear holt alles zurueck.
    #[test]
    fn kartei_fokus_dimmt_aussen_laesst_innen_voll() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        // Netz = a + b (e1 voll drin, e2 verlaesst es).
        scene.set_kartei_focus(&oids(&["a", "b"]));
        assert_eq!(scene.kartei_focus_ids(), oids(&["a", "b"]));
        assert_eq!(scene.dim(0), 0.0, "a ist im Netz");
        assert_eq!(scene.dim(1), 0.0, "b ist im Netz");
        assert_eq!(scene.dim(2), 1.0, "c liegt ausserhalb");
        assert_eq!(
            scene.kartei_focus().cloned(),
            Some(oids(&["a", "b"])),
            "Fokus-OIDs stehen fuer die Kanten-Dimmung bereit"
        );
        // Sichtbarkeit (Culling) bleibt unberuehrt — Dimmen ist keine Filterfrage.
        let viewport = Viewport::new(4000.0, 4000.0);
        scene.camera.center = Point::new(700.0, 40.0);
        assert_eq!(scene.cull(viewport, 0.0), 3);
        // Zuruecksetzen: alles voll.
        scene.clear_kartei_focus();
        assert_eq!(scene.dim(2), 0.0);
        assert!(scene.kartei_focus().is_none());
        assert_eq!(scene.kartei_focus_ids(), oids(&["a", "b", "c"]));
    }

    /// Kantenregel (User Q8): e1 (a→b, beide im Netz) bleibt voll, e2
    /// (b→c, verlaesst das Netz) wird auf ~25 % Restdeckkraft gedimmt.
    #[test]
    fn kartei_fokus_dimmt_nur_kanten_ausserhalb_des_netzes() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        scene.set_kartei_focus(&oids(&["a", "b"]));
        let viewport = Viewport::new(4000.0, 4000.0);
        scene.camera.center = Point::new(700.0, 40.0);
        scene.rebuild_edges(viewport, 0.0, true);
        // Schaft von e1 (beide Enden im Netz) bleibt voll deckend.
        let e1_full = scene
            .edges
            .as_slice()
            .iter()
            .any(|inst| inst.shape == 0.0 && (inst.color[3] - 1.0).abs() < 1e-6);
        assert!(e1_full, "e1-Schaft bleibt voll");
        // e2 (b→c, praedikat `belegt` → Fallback `sys:relates`, Alpha 140/255)
        // verlaesst das Netz: Restdeckkraft multipliziert die Stil-Alpha.
        let base = crate::edges::edge_style("belegt").to_color(true)[3];
        let e2_dim = scene
            .edges
            .as_slice()
            .iter()
            .any(|inst| (inst.color[3] - base * DIM_OPACITY).abs() < 1e-3);
        assert!(e2_dim, "e2 ist auf Restdeckkraft gedimmt");
    }

    /// Kamera-Sprung (Block B): `fit_rect` zentriert auf den Kartenausschnitt
    /// und klemmt den Zoom wie `fit`; ein Ruecksprung auf die gemerkte Pose
    /// stellt Zentrum und Zoom exakt wieder her (reine Rechnung, ohne GPU).
    #[test]
    fn fit_rect_springt_auf_region_und_pose_kommt_zurueck() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        let pose = scene.camera;
        let viewport = Viewport::new(1000.0, 800.0);
        let region = Rect::new(400.0, 100.0, 200.0, 100.0);
        scene.fit_rect(viewport, region, 10.0);
        assert!(
            (scene.camera.center.x - 500.0).abs() < 1e-6
                && (scene.camera.center.y - 150.0).abs() < 1e-6,
            "Zentrum liegt in der Region-Mitte"
        );
        // (1000-20)/200 = 4.9, (800-20)/100 = 7.8 -> min 4.9, geklemmt auf 2.5.
        assert!(
            (scene.camera.zoom - Camera::clamp_zoom(4.9)).abs() < 1e-6,
            "Zoom passt die Region ein und bleibt in der Klemmung"
        );
        // Ruecksprung (App-seitig: `Scene::camera` = gemerkte Pose).
        scene.camera = pose;
        assert_eq!(scene.camera.center, pose.center, "Zentrum zurueck");
        assert_eq!(scene.camera.zoom, pose.zoom, "Zoom zurueck");
    }

    /// Entartete Region (Breite/Hoehe 0) laesst die Kamera unberuehrt.
    #[test]
    fn fit_rect_ignoriert_leere_region() {
        let mut scene = Scene::from_canvas_view(&test_view(), true);
        let pose = scene.camera;
        scene.fit_rect(Viewport::new(1000.0, 800.0), Rect::new(0.0, 0.0, 0.0, 0.0), 10.0);
        assert_eq!(scene.camera.center, pose.center);
        assert_eq!(scene.camera.zoom, pose.zoom);
    }

    /// Node mit fester Box (Breite/Hoehe aus dem Test, nicht der Default).
    fn boxed_node(id: &str, x: f64, y: f64) -> CanvasNode {
        let mut node = canvas_node(id, Role::Statement, x);
        node.placement.y = y;
        node.rect = Rect::new(x, y, LASSO_TEST_W, LASSO_TEST_H);
        node
    }

    const LASSO_TEST_W: f64 = 60.0;
    const LASSO_TEST_H: f64 = 40.0;

    /// Lasso-Abnahme: drei Notizen bei (0,0), (100,100), (200,0); das
    /// Rechteck (−10,−10)..(150,150) faengt genau die ersten zwei. Die zweite
    /// wird nur **angeschnitten** (100..160 gegen 150) — das Lasso schneidet,
    /// es verlangt keine volle Deckung.
    #[test]
    fn lasso_trifft_nodes_im_rechteck() {
        let mut view = test_view();
        view.nodes = vec![
            boxed_node("a", 0.0, 0.0),
            boxed_node("b", 100.0, 100.0),
            boxed_node("c", 200.0, 0.0),
        ];
        let scene = Scene::from_canvas_view(&view, true);
        assert_eq!(scene.nodes_in_rect(-10.0, -10.0, 150.0, 150.0), vec![0, 1]);
        // Ecken in beliebiger Reihenfolge (Ziehen nach links oben).
        assert_eq!(scene.nodes_in_rect(150.0, 150.0, -10.0, -10.0), vec![0, 1]);
        // Rechteck nur um die dritte Notiz.
        assert_eq!(scene.nodes_in_rect(190.0, -10.0, 300.0, 60.0), vec![2]);
        // Ohne Ausdehnung (reiner Klick) faengt auch die getroffene nichts.
        assert!(scene.nodes_in_rect(0.0, 0.0, 0.0, 0.0).is_empty());
        // Ausserhalb bleibt leer.
        assert!(scene.nodes_in_rect(500.0, 500.0, 600.0, 600.0).is_empty());
    }
}
