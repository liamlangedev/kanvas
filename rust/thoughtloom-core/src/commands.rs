//! Mutable Kern-API einer Canvas-Sitzung: Kamera, Sichtbarkeit, Hit-Test,
//! Node-Verschiebung, Textinhalt, Spawn, Platzierung entfernen,
//! Tombstone/Restore, Relationen und Rollen.
//!
//! Die Sitzung haelt die geladene Projektion (Nodes + Kanten + Kamera) im
//! RAM und bietet die Operationen, die ein Renderer pro Frame bzw. pro
//! Eingabe braucht — ohne UI-Abhaengigkeit und ohne pro Node ein Objekt
//! anzulegen: sichtbare Nodes werden als Raenge (Indizes) in die
//! [`CanvasNode`]-Liste geliefert.
//!
//! Wichtig: Die Sitzung selbst schreibt **nicht** in die Datenbank.
//! Aenderungen (Verschieben, Text, Spawn, Platzierung entfernen, Verwerfen/
//! Wiederbeleben, Relation anlegen/loeschen, Rolle, Kamerapose) werden als
//! [`Mutation`] gesammelt und vom Host ueber [`crate::StoreWriter::apply`]
//! persistiert; die Sitzung ist bis dahin die optimistische lokale Sicht.
//! Nach einem erfolgreichen Apply bringt [`CanvasSession::reload`] die
//! Projektion wieder auf den Store-Stand.
//!
//! # Lokale Invarianten
//!
//! * `index` und Spatial-Grid nennen genau die Nodes aus `nodes`, Rang fuer
//!   Rang (nach jedem Einfuegen/Entfernen neu aufgebaut).
//! * `edges` enthaelt nur Kanten, deren **beide** Enden in `nodes` liegen —
//!   dieselbe Projektionsregel wie [`crate::Database::canvas_view_by_id`].
//!   Verschwindet ein Ende (Platzierung entfernt oder Zettel verworfen), geht
//!   die Kante lokal mit und kehrt beim [`CanvasSession::undo`] zurueck.
//! * Hoechstens eine lebende Kante pro Zettelpaar (Richtung egal), wie
//!   `Store.add_relation`; die Praedikat-Umstellung dieses Falls liefert
//!   dieser Slice nicht (siehe [`CanvasSession::spawn_relation`]).
//!
//! # Undo
//!
//! Jedes erfolgreiche lokale Kommando legt einen [`UndoEntry`] auf den
//! [`UndoStack`] der Sitzung — mit den *Daten von vorher*, nicht nur IDs.
//! [`CanvasSession::undo`] nimmt den letzten Eintrag zurueck, stellt die
//! lokale Sicht wieder her und liefert die **inversen** Mutationen (sie
//! liegen danach auch im Puffer, den [`CanvasSession::take_pending`]
//! entnimmt). [`CanvasSession::redo`] wendet ihn wieder an und liefert die
//! Vorwaerts-Mutationen. Kamera-/Posen-Kommandos
//! sind keine Undo-Schritte (wie im Store, der `last_pose` ohne Historie
//! speichert), ebenso wenig das Setzen des Viewports.
//!
//! # Verwerfen und Wiederbeleben
//!
//! Beide Richtungen sind **Paare** von Mutationen, weil der Store sie nicht
//! koppelt (`Store.delete_object` laesst die `placements`-Zeile stehen, und
//! `Store.restore_object` legt keine an):
//!
//! * [`CanvasSession::tombstone_node`] → `TombstoneObject` + `DeletePlacement`
//! * [`CanvasSession::restore_node`] → `RestoreObject` + `MoveObject`
//!
//! Das ist 1:1 der Griff des Verwerfens (Entf) samt seinem Undo; die
//! Reihenfolge im Batch ist bindend, weil `place`/`MoveObject` einen lebenden
//! Zettel voraussetzt.
//!
//! Alle Kommandos sind bei unbekannten Raengen/IDs stabil: sie melden
//! `false`/`None` und lassen Sitzung und Puffer unveraendert.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::grid::{SpatialGrid, DEFAULT_CELL_SIZE};
use crate::model::{
    now_iso, resolve_rect, resolve_size, Camera, CanvasNode, CanvasView, Edge, Mutation, Node,
    NodeKind, ObjectId, Placement, Point, Rect, Role, Viewport, NOTE_W_MAX, NOTE_W_MIN,
};

// ------------------------------------------------------------------- Undo

/// Ein erfolgreich ausgefuehrtes lokales Kommando, das rueckgaengig gemacht
/// werden kann.
///
/// Die Eintraege tragen die **Daten von vorher** — alte Platzierung, alter
/// Text, alter Rollen-Rohwert, die entfernte Node samt ihrer Kanten bzw. die
/// entfernte Kante komplett. [`UndoEntry::inverse`] baut daraus die
/// Mutationen, die der Host persistiert; [`CanvasSession::undo`] stellt
/// zusaetzlich die lokale Sicht wieder her. Serde-fest, weil beide Wege
/// (Writer und Sitzung) dieselben Daten brauchen.
///
/// `rank` ist der Zeichenrang **vor** dem Entfernen. Der Stapel arbeitet
/// LIFO, deshalb stimmt er beim Rueckwaertsgehen; ist er durch
/// [`CanvasSession::reload`] oder Fremdaenderungen veraltet, wird beim
/// Wiedereinfuegen auf das Listenende ausgewichen (nie ausserhalb der Liste).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UndoEntry {
    /// [`CanvasSession::move_node`]: alte obere linke Ecke.
    NodeMoved {
        view: String,
        object: ObjectId,
        x: f64,
        y: f64,
    },
    /// [`CanvasSession::resize_node`]: alte Breite.
    NodeResized {
        view: String,
        object: ObjectId,
        previous_w: f64,
    },
    /// [`CanvasSession::set_node_content`]: alter Volltext.
    NodeContent {
        view: String,
        object: ObjectId,
        previous: String,
    },
    /// [`CanvasSession::spawn_node_at`]: lokal erzeugtes Objekt; der Rueckweg
    /// ist der Verwerf-Griff (Tombstone **und** Platzierung entfernen), denn
    /// der Spawn hat beides angelegt. Lokal nimmt der Rueckweg die Node ohne
    /// Tombstone-Eintrag aus der Sicht — sie ist ja nie entstanden,
    /// [`CanvasSession::restore_node`] kennt sie danach nicht.
    NodeSpawned {
        view: String,
        workspace: String,
        object: ObjectId,
    },
    /// [`CanvasSession::delete_placement`]: die entfernte Node mit Placement
    /// und Geometrie plus die Kanten, die mit ihr aus der Zeichenliste fielen.
    ///
    /// Der inverse Store-Vorgang ist `place` ([`Mutation::MoveObject`]) — er
    /// traegt nur `x`/`y`; `w`/`h`/`z`/`ord` der alten Platzierung setzt der
    /// Writer mit den Defaults seines INSERT-Pfads.
    PlacementDeleted {
        view: String,
        rank: usize,
        node: CanvasNode,
        /// Mitentfernte Kanten mit ihrem Rang (aufsteigend).
        edges: Vec<(usize, Edge)>,
    },
    /// [`CanvasSession::tombstone_node`]: Zettel samt kaskadierten Kanten.
    /// Der inverse Store-Vorgang ist `restore_object` (belebt genau die
    /// `cascaded`-Kanten) **plus** `place` — das Kommando hat das Placement
    /// mitentfernt, es kommt also an seine alte Stelle zurueck.
    NodeTombstoned {
        view: String,
        workspace: String,
        object: ObjectId,
        rank: usize,
        node: CanvasNode,
        /// Mitverworfene Kanten mit ihrem Rang (aufsteigend).
        edges: Vec<(usize, Edge)>,
    },
    /// [`CanvasSession::restore_node`]: die Wiederbelebung ist selbst ein
    /// Kommando; der Rueckweg ist der volle Verwerf-Griff (Tombstone plus
    /// Platzierung entfernen).
    NodeRestored {
        view: String,
        workspace: String,
        object: ObjectId,
    },
    /// [`CanvasSession::spawn_relation`]: die lokal erzeugte Relation; der
    /// Rueckweg ist ihr Tombstone.
    RelationSpawned {
        workspace: String,
        relation: String,
    },
    /// [`CanvasSession::delete_relation`]: die entfernte Kante komplett
    /// (Quelle, Praedikat, Ziel), damit die Neuanlage exakt dieselbe Zeile
    /// ergibt.
    ///
    /// `created` traegt der Rueckweg nicht mit: der Store setzt beim Anlegen
    /// seinen eigenen Zeitstempel (`Store.add_relation`). Die lokale
    /// Zeichenreihenfolge stellt der Rang exakt wieder her; die Store-Reihenfolge
    /// (`ORDER BY created`) kann die Kante dadurch ans Ende schieben.
    RelationDeleted {
        workspace: String,
        rank: usize,
        edge: Edge,
    },
    /// [`CanvasSession::set_role`]: Rohwert des Attributs `role` vorher
    /// (`None` = Attribut war nicht gesetzt).
    RoleChanged {
        workspace: String,
        object: ObjectId,
        previous: Option<String>,
    },
    /// [`CanvasSession::move_node_to_workspace`]: Zettel in einen anderen Raum
    /// verschoben — mit allem, was fuer den Rueckweg noetig ist. Der
    /// Sammel-Umzug ([`CanvasSession::move_to_workspace`]) legt **je Zettel**
    /// einen solchen Eintrag ab; `Ctrl+Z` nimmt entsprechend einzeln zurueck.
    ///
    /// Der inverse Store-Vorgang ist derselbe Umzug in die Gegenrichtung
    /// ([`Mutation::MoveObjectToWorkspace`] mit vertauschten Raeumen): der
    /// Writer kennt beide Kanten der Beziehung und laesst die mitgewanderten
    /// Kanten ueber dieselbe Regel zurueckwandern (beide Enden im Zielraum).
    ///
    /// Lokal ist das Kommando der Umzug **aus** dieser View: Node und alle
    /// Kanten, die sie beruehrten, fallen hier heraus. `rank`/`node`/`edges`
    /// tragen deshalb genau die Daten von vorher — dieselbe Form wie
    /// [`UndoEntry::NodeTombstoned`], nur ohne Tombstone.
    MovedToWorkspace {
        object: ObjectId,
        from_workspace: String,
        to_workspace: String,
        rank: usize,
        /// Die verschobene Node samt Platzierung (Position und `w`/`h`
        /// wandern mit).
        node: CanvasNode,
        /// Mitentfernte Kanten mit ihrem Rang (aufsteigend): sowohl die
        /// mitgewanderten als auch die im Quellraum gebliebenen — lokal
        /// verschwinden beide, weil ein Ende fehlt.
        edges: Vec<(usize, Edge)>,
    },
}

impl UndoEntry {
    /// Die Mutationen, die diesen Schritt im Store rueckgaengig machen.
    ///
    /// Meist eine, beim Verwerfen/Wiederbeleben zwei — der Store koppelt
    /// Objekt- und Platzierungszustand nicht (siehe Modul-Doku). Die
    /// Reihenfolge im Vektor ist bindend und wird so in den Puffer
    /// uebernommen.
    pub fn inverse(&self) -> Vec<Mutation> {
        match self {
            UndoEntry::NodeMoved {
                view,
                object,
                x,
                y,
            } => vec![Mutation::MoveObject {
                view: view.clone(),
                object: object.clone(),
                x: *x,
                y: *y,
            }],
            UndoEntry::NodeResized {
                view,
                object,
                previous_w,
            } => vec![Mutation::ResizeObject {
                view: view.clone(),
                object: object.clone(),
                w: *previous_w,
            }],
            UndoEntry::NodeContent {
                view,
                object,
                previous,
            } => vec![Mutation::SetContent {
                view: view.clone(),
                object: object.clone(),
                content: previous.clone(),
            }],
            UndoEntry::NodeSpawned {
                view,
                workspace,
                object,
            } => vec![
                Mutation::TombstoneObject {
                    workspace: workspace.clone(),
                    object: object.clone(),
                },
                // Der Spawn hat Objekt + Placement angelegt; der Rueckweg
                // nimmt beides zurueck (wie der Verwerf-Griff).
                Mutation::DeletePlacement {
                    view: view.clone(),
                    object: object.clone(),
                },
            ],
            UndoEntry::PlacementDeleted { view, node, .. } => vec![Mutation::MoveObject {
                view: view.clone(),
                object: node.node.id.clone(),
                x: node.placement.x,
                y: node.placement.y,
            }],
            UndoEntry::NodeTombstoned {
                view,
                workspace,
                object,
                node,
                ..
            } => vec![
                Mutation::RestoreObject {
                    workspace: workspace.clone(),
                    object: object.clone(),
                },
                Mutation::MoveObject {
                    view: view.clone(),
                    object: object.clone(),
                    x: node.placement.x,
                    y: node.placement.y,
                },
            ],
            UndoEntry::NodeRestored {
                view,
                workspace,
                object,
            } => vec![
                Mutation::TombstoneObject {
                    workspace: workspace.clone(),
                    object: object.clone(),
                },
                Mutation::DeletePlacement {
                    view: view.clone(),
                    object: object.clone(),
                },
            ],
            UndoEntry::RelationSpawned {
                workspace,
                relation,
            } => vec![Mutation::DeleteRelation {
                workspace: workspace.clone(),
                relation: relation.clone(),
            }],
            UndoEntry::RelationDeleted { workspace, edge, .. } => vec![Mutation::SpawnRelation {
                workspace: workspace.clone(),
                id: edge.id.clone(),
                source: edge.source.clone(),
                predicate: edge.predicate.clone(),
                target: edge.target.clone(),
            }],
            UndoEntry::RoleChanged {
                workspace,
                object,
                previous,
            } => vec![Mutation::SetRole {
                workspace: workspace.clone(),
                object: object.clone(),
                // Unbekannte Rohwerte (die das Laden toleriert) loesen wie
                // beim Laden zu `statement` auf; die neun bekannten Werte
                // und ein fehlendes Attribut kehren exakt zurueck.
                role: Role::from_attr(previous.as_deref().unwrap_or("")),
            }],
            UndoEntry::MovedToWorkspace {
                object,
                from_workspace,
                to_workspace,
                node,
                ..
            } => vec![Mutation::MoveObjectToWorkspace {
                object: object.clone(),
                // Derselbe Umzug in die Gegenrichtung: der Writer nimmt die
                // Kanten ueber dieselbe Regel mit (beide Enden im Zielraum),
                // also genau die Kanten, die beim Hinweg mitgewandert sind.
                from_workspace: to_workspace.clone(),
                to_workspace: from_workspace.clone(),
                x: node.placement.x,
                y: node.placement.y,
                w: node.placement.w,
                h: node.placement.h,
            }],
        }
    }
}

/// LIFO-Stapel von [`UndoEntry`] — kennt weder Store noch Datenbank.
///
/// Phase 5 erweitert ihn um einen Redo-Stapel: Undo legt den Eintrag dort ab,
/// Redo holt ihn zurueck, jedes neue Kommando leert den Redo-Stapel.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UndoStack {
    entries: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
}

impl UndoStack {
    pub fn new() -> UndoStack {
        UndoStack {
            entries: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Legt einen Schritt oben auf (nach erfolgreichem lokalem Kommando).
    /// Leert den Redo-Stapel — ein neues Kommando verwirft die Vorwaerts-Historie.
    pub fn push(&mut self, entry: UndoEntry) {
        self.entries.push(entry);
        self.redo.clear();
    }
    /// Nimmt den obersten Schritt herunter und legt ihn auf den Redo-Stapel.
    pub fn undo(&mut self) -> Option<UndoEntry> {
        let entry = self.entries.pop()?;
        self.redo.push(entry.clone());
        Some(entry)
    }

    /// Nimmt den obersten Redo-Schritt herunter und legt ihn zurueck auf den Undo-Stapel.
    pub fn redo(&mut self) -> Option<UndoEntry> {
        let entry = self.redo.pop()?;
        self.entries.push(entry.clone());
        Some(entry)
    }

    /// Oberster Schritt, ohne ihn zu nehmen.
    pub fn peek(&self) -> Option<&UndoEntry> {
        self.entries.last()
    }

    pub fn entries(&self) -> &[UndoEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.redo.clear();
    }
}

/// Vorwaerts-Daten eines Undo-Schritts: was [`UndoEntry`] allein nicht
/// traegt (die neue Position, der neue Text, die neue Breite, die neue
/// Rolle, die erzeugte Node/Kante). Wird in [`CanvasSession::undo`] aus der
/// aktuellen Sicht gemerkt (vor dem inversen Anwenden) und in
/// [`CanvasSession::redo`] verbraucht. Varianten ohne Zusatzdaten nutzen
/// `Empty` — ihr Redo folgt allein aus dem Eintrag.
#[derive(Clone, Debug)]
enum RedoForward {
    Empty,
    Move { x: f64, y: f64 },
    Resize { w: f64 },
    Content { content: String },
    Spawn { node: CanvasNode },
    Relation { edge: Edge, rank: usize },
    Role { role: Role, raw: Option<String> },
}

/// Ein lokal verworfener Zettel: alles, was zurueck muss, wenn der Host
/// `Store.restore_object` **und** `Store.place` faehrt — Raum, Zeichenrang,
/// die Node samt Placement/Geometrie und die mitverworfenen (`cascaded`)
/// Kanten. Die View steht in der Sitzung (das Placement gehoert zu ihr).
///
/// Wird von [`CanvasSession::tombstone_node`] gefuellt und von
/// [`CanvasSession::restore_node`] verbraucht (das Undo des Verwerfens
/// arbeitet mit [`UndoEntry::NodeTombstoned`], nicht mit dieser Map).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeTombstone {
    pub workspace: String,
    pub rank: usize,
    pub node: CanvasNode,
    /// Mitverworfene Kanten mit ihrem Rang (aufsteigend).
    pub edges: Vec<(usize, Edge)>,
}


/// Untergrenze der Zettelhoee in Weltpixeln.
const NODE_H_MIN: f64 = 84.0;
/// Anzeige-Deckel der Zettelhoee in Weltpixeln.
const NODE_H_MAX: f64 = 1560.0;

/// Eine geladene Canvas-View mit Kamera, Sichtbarkeitsindex und
/// Mutationspuffer.
#[derive(Debug)]
pub struct CanvasSession {
    workspace: String,
    view_id: String,
    camera: Camera,
    viewport: Viewport,
    nodes: Vec<CanvasNode>,
    edges: Vec<Edge>,
    config: serde_json::Value,
    grid: SpatialGrid,
    /// Objekt-ID -> Zeichenrang (Kanten-Endpunkte, Drag, Auswahl).
    index: HashMap<String, usize>,
    /// Lokal verworfene Zettel (Objekt-ID -> Rueckweg-Daten).
    tombstones: HashMap<String, NodeTombstone>,
    /// Rueckweg der erfolgreichen Kommandos (LIFO, ohne DB).
    undo: UndoStack,
    /// Vorwaerts-Daten parallel zum Redo-Stapel von `undo` (gleiche Laenge,
    /// gleiche Reihenfolge; siehe [`RedoForward`]).
    redo_forward: Vec<RedoForward>,
    pending: Vec<Mutation>,
}

impl CanvasSession {
    /// Baut eine Sitzung aus einer geladenen Canvas-Projektion.
    pub fn from_view(view: CanvasView, viewport: Viewport) -> CanvasSession {
        CanvasSession::from_view_with_cell(view, viewport, DEFAULT_CELL_SIZE)
    }

    /// Wie [`CanvasSession::from_view`], aber mit eigener Zellgroesse fuer
    /// den Spatial-Grid-Index.
    pub fn from_view_with_cell(
        view: CanvasView,
        viewport: Viewport,
        cell_size: f64,
    ) -> CanvasSession {
        let grid = SpatialGrid::from_canvas_nodes(&view.nodes, cell_size);
        let index = view
            .nodes
            .iter()
            .enumerate()
            .map(|(rank, node)| (node.node.id.clone(), rank))
            .collect();
        CanvasSession {
            workspace: view.workspace,
            view_id: view.view_id,
            camera: view.camera,
            viewport,
            nodes: view.nodes,
            edges: view.edges,
            config: view.config,
            grid,
            index,
            tombstones: HashMap::new(),
            undo: UndoStack::new(),
            redo_forward: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Laedt die Canvas-View eines Raums aus dem Store und baut die Sitzung.
    pub fn open(db: &Database, workspace: &str, viewport: Viewport) -> Result<CanvasSession> {
        Ok(CanvasSession::from_view(db.canvas_view(workspace)?, viewport))
    }

    /// Laedt Nodes/Kanten/Config der eigenen View neu (z. B. nachdem der
    /// Host Mutationen persistiert hat). Die lebende Kamera bleibt erhalten.
    ///
    /// Der Undo-Stapel und die lokalen Tombstones bleiben bestehen: ihre IDs
    /// sind stabil, nur Raenge/Geometrie koennen veraltet sein — beim
    /// Wiedereinfuegen wird dann auf das Listenende ausgewichen (siehe
    /// [`UndoEntry`]).
    pub fn reload(&mut self, db: &Database) -> Result<()> {
        let view = db.canvas_view_by_id(&self.view_id)?;
        self.workspace = view.workspace;
        self.config = view.config;
        self.nodes = view.nodes;
        self.edges = view.edges;
        self.reindex();
        Ok(())
    }

    // ------------------------------------------------------------ Zugriff

    pub fn workspace(&self) -> &str {
        self.workspace.as_str()
    }

    pub fn view_id(&self) -> &str {
        self.view_id.as_str()
    }

    pub fn config(&self) -> &serde_json::Value {
        &self.config
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn set_viewport(&mut self, viewport: Viewport) {
        self.viewport = viewport;
    }

    /// Alle Nodes in Zeichenreihenfolge (Index = Zeichenrang).
    pub fn nodes(&self) -> &[CanvasNode] {
        &self.nodes
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Zeichenrang einer Relation in dieser View.
    pub fn edge_rank(&self, relation_id: &str) -> Option<usize> {
        self.edges.iter().position(|edge| edge.id == relation_id)
    }

    /// Lebende Kante zwischen zwei Objekten (Richtung egal).
    ///
    /// Der Store laesst pro Zettelpaar nur **eine** zu (`Store.add_relation`
    /// stellt stattdessen das Praedikat um) — siehe
    /// [`CanvasSession::spawn_relation`].
    pub fn relation_between(&self, source: &str, target: &str) -> Option<&Edge> {
        self.edges.iter().find(|edge| {
            (edge.source == source && edge.target == target)
                || (edge.source == target && edge.target == source)
        })
    }

    /// Lokal verworfene Zettel (Objekt-ID -> Rueckweg-Daten).
    pub fn tombstones(&self) -> &HashMap<String, NodeTombstone> {
        &self.tombstones
    }

    /// Rueckweg der erfolgreichen Kommandos (leer = nichts rueckgaengig zu
    /// machen).
    pub fn undo_stack(&self) -> &UndoStack {
        &self.undo
    }

    /// Verwirft den Rueckweg (z. B. wenn der Host bewusst einen Schnitt
    /// setzt). Die lokale Sicht bleibt, wie sie ist.
    pub fn clear_undo(&mut self) {
        self.undo.clear();
        self.redo_forward.clear();
    }

    /// Legt einen Undo-Schritt ab und verwirft die Vorwaerts-Historie
    /// (Redo-Stapel von `undo` plus [`RedoForward`]-Parallele).
    fn push_undo(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
        self.redo_forward.clear();
    }

    pub fn node(&self, rank: usize) -> Option<&CanvasNode> {
        self.nodes.get(rank)
    }

    /// Aufgeloeste Box einer Node (fuer Geometrie-Abfragen ohne Mutation).
    pub fn node_rect(&self, rank: usize) -> Option<Rect> {
        self.nodes.get(rank).map(|node| node.rect)
    }

    /// Zeichenrang einer Objekt-ID (fuer Kanten-Endpunkte und Auswahl).
    pub fn rank_of(&self, object_id: &str) -> Option<usize> {
        self.index.get(object_id).copied()
    }

    /// Node per Objekt-ID.
    pub fn node_by_id(&self, object_id: &str) -> Option<&CanvasNode> {
        self.rank_of(object_id).and_then(|rank| self.nodes.get(rank))
    }

    pub fn grid(&self) -> &SpatialGrid {
        &self.grid
    }

    /// Noch nicht persistierte Aenderungen in Reihenfolge ihrer Entstehung.
    pub fn pending(&self) -> &[Mutation] {
        &self.pending
    }

    /// `true`, wenn Aenderungen auf die Persistenz warten.
    pub fn is_dirty(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Uebernimmt den Mutationspuffer (der Host persistiert ihn, z. B. mit
    /// [`crate::StoreWriter::apply`]).
    pub fn take_pending(&mut self) -> Vec<Mutation> {
        std::mem::take(&mut self.pending)
    }

    // --------------------------------------------------- Kamera / Ausschnitt

    /// Weltpunkt unter einem Pixelpunkt.
    pub fn world_at(&self, screen: Point) -> Point {
        self.camera.screen_to_world(screen, self.viewport)
    }

    /// Pixelpunkt eines Weltpunkts.
    pub fn screen_at(&self, world: Point) -> Point {
        self.camera.world_to_screen(world, self.viewport)
    }

    /// Sichtbarer Weltausschnitt, optional mit Marge in Pixeln.
    pub fn visible_rect(&self, margin_px: f64) -> Rect {
        let rect = self.camera.visible_rect(self.viewport);
        if margin_px == 0.0 {
            rect
        } else {
            rect.expand(margin_px * self.camera.world_per_pixel())
        }
    }

    /// Raenge der sichtbaren Nodes in Zeichenreihenfolge.
    pub fn visible_ranks(&self, margin_px: f64) -> Vec<usize> {
        self.grid.visible(self.visible_rect(margin_px))
    }

    /// Sichtbare Nodes in Zeichenreihenfolge (Index = Zeichenrang).
    pub fn visible_nodes(&self, margin_px: f64) -> Vec<&CanvasNode> {
        self.visible_ranks(margin_px)
            .into_iter()
            .filter_map(|rank| self.nodes.get(rank))
            .collect()
    }

    /// Pan um eine Pixelstrecke: der Inhalt folgt dem Maus-Delta
    /// (positive `dx` schiebt den Inhalt nach rechts).
    pub fn pan_pixels(&mut self, dx: f64, dy: f64) {
        self.camera.pan_pixels(dx, dy);
    }

    /// Zoom um einen Pixelanker (Weltpunkt unter `anchor_screen` bleibt).
    pub fn zoom_at(&mut self, anchor_screen: Point, factor: f64) {
        self.camera.zoom_at(anchor_screen, factor, self.viewport);
    }

    /// Mausrad-Zoom mit der Formel des Canvas.
    pub fn wheel(&mut self, anchor_screen: Point, angle_delta_y: f64) {
        self.camera
            .wheel_zoom(anchor_screen, angle_delta_y, self.viewport);
    }

    /// Zoom setzen (geklemmt), Mitte bleibt.
    pub fn set_zoom(&mut self, zoom: f64) {
        self.camera.zoom = Camera::clamp_zoom(zoom);
    }

    /// Weltpunkt in die Viewport-Mitte holen.
    pub fn center_on(&mut self, world: Point) {
        self.camera.center = world;
    }

    /// Ausschnitt einpassen (z. B. "alles anzeigen"), mit Rand in Pixeln.
    pub fn fit_rect(&mut self, rect: Rect, margin_px: f64) {
        let margin = margin_px.max(0.0);
        let avail_w = (self.viewport.width - 2.0 * margin).max(1.0);
        let avail_h = (self.viewport.height - 2.0 * margin).max(1.0);
        let zoom = if rect.w > 0.0 && rect.h > 0.0 {
            (avail_w / rect.w).min(avail_h / rect.h)
        } else {
            Camera::ZOOM_MAX
        };
        self.camera.center = rect.center();
        self.camera.zoom = Camera::clamp_zoom(zoom);
    }

    /// Alle Nodes einpassen.
    pub fn fit_all(&mut self, margin_px: f64) {
        if let Some(bounds) = self.grid.exact_bounds() {
            self.fit_rect(bounds, margin_px);
        }
    }

    /// Kamerapose als Mutation vormerken (`view_config_set("last_pose")`).
    pub fn record_pose(&mut self) {
        let view = self.view_id.clone();
        let camera = self.camera;
        self.pending.push(Mutation::SetCameraPose { view, camera });
    }

    /// Die aktuelle Pose als Mutation, ohne sie zu puffern.
    pub fn pose_mutation(&self) -> Mutation {
        Mutation::SetCameraPose {
            view: self.view_id.clone(),
            camera: self.camera,
        }
    }

    // ------------------------------------------------------- Hit-Test

    /// Oberste Node unter einem Pixelpunkt (Raenge als Zeichenrang).
    pub fn hit_test(&self, screen: Point) -> Option<usize> {
        self.grid.hit_test(self.world_at(screen))
    }

    /// Oberste Node unter einem Weltpunkt.
    pub fn hit_test_world(&self, world: Point) -> Option<usize> {
        self.grid.hit_test(world)
    }

    /// Alle Nodes unter einem Pixelpunkt (Zeichenreihenfolge).
    pub fn hit_test_all(&self, screen: Point) -> Vec<usize> {
        self.grid.point(self.world_at(screen))
    }

    /// Naechste Node im Pixelumkreis (z. B. fuer Einrasten beim Ziehen).
    pub fn nearest(&self, screen: Point, radius_px: f64) -> Option<usize> {
        self.grid
            .nearest(self.world_at(screen), radius_px * self.camera.world_per_pixel())
    }

    // -------------------------------------------------------- Mutationen

    /// Verschiebt eine Node so, dass ihre **obere linke Ecke** auf
    /// `world_top_left` liegt.
    ///
    /// `false`, wenn der Rang unbekannt ist. Unveraenderte Position erzeugt
    /// weder Mutation noch Undo-Schritt.
    pub fn move_node(&mut self, rank: usize, world_top_left: Point) -> bool {
        let Some(node) = self.nodes.get(rank) else {
            return false;
        };
        if node.placement.x == world_top_left.x && node.placement.y == world_top_left.y {
            return true;
        }
        let previous = (node.placement.x, node.placement.y);
        let object = node.node.id.clone();
        self.set_node_position(rank, world_top_left.x, world_top_left.y);
        self.push_undo(UndoEntry::NodeMoved {
            view: self.view_id.clone(),
            object: object.clone(),
            x: previous.0,
            y: previous.1,
        });
        self.pending.push(Mutation::MoveObject {
            view: self.view_id.clone(),
            object,
            x: world_top_left.x,
            y: world_top_left.y,
        });
        true
    }

    /// Verschiebt eine Node um eine Weltstrecke (z. B. Drag-Delta).
    pub fn move_node_by(&mut self, rank: usize, dx: f64, dy: f64) -> bool {
        let (x, y) = match self.nodes.get(rank) {
            Some(node) => (node.rect.x, node.rect.y),
            None => return false,
        };
        self.move_node(rank, Point::new(x + dx, y + dy))
    }

    /// Verschiebt mehrere Nodes (Gruppenzug); der Host kann die Mutationen
    /// wie `Store.place_many` in einem Commit schreiben.
    pub fn move_nodes(&mut self, moves: &[(usize, Point)]) -> usize {
        let mut moved = 0;
        for (rank, pos) in moves {
            if self.move_node(*rank, *pos) {
                moved += 1;
            }
        }
        moved
    }

    /// Setzt die Breite einer Notiz (Zettelbreite, Weltkoordinaten): lokale
    /// Sicht (`rect.w`, `placement.w`, Grid) plus [`Mutation::ResizeObject`]
    /// mit Undo — beim naechsten Laden loest [`resolve_rect`] dieselbe Breite
    /// aus `placements.w` auf. Bild-Nodes behalten ihre Masse.
    ///
    /// Geklemmt auf [`NOTE_W_MIN`]..[`NOTE_W_MAX`]; unveraenderte Breite
    /// erzeugt weder Mutation noch Undo-Schritt. `false` bei unbekanntem
    /// Rang, nicht-endlicher Breite und fuer Bild-Nodes.
    pub fn resize_node(&mut self, rank: usize, width: f64) -> bool {
        let Some(node) = self.nodes.get(rank) else {
            return false;
        };
        if node.node.kind.is_image() || !width.is_finite() {
            return false;
        }
        let width = width.clamp(NOTE_W_MIN, NOTE_W_MAX);
        if node.rect.w == width {
            return true;
        }
        let previous_w = node.placement.w;
        let object = node.node.id.clone();
        let Some(node) = self.nodes.get_mut(rank) else {
            return false;
        };
        node.rect.w = width;
        node.placement.w = width;
        let rect = node.rect;
        self.grid.set_rect(rank, rect);
        self.push_undo(UndoEntry::NodeResized {
            view: self.view_id.clone(),
            object: object.clone(),
            previous_w,
        });
        self.pending.push(Mutation::ResizeObject {
            view: self.view_id.clone(),
            object,
            w: width,
        });
        true
    }

    /// Setzt den Volltext einer Node: lokale Sicht plus
    /// [`Mutation::SetContent`] fuer den Host (`Store.update_object`).
    ///
    /// `false`, wenn der Rang unbekannt ist. Unveraenderter Text erzeugt keine
    /// Mutation (wie [`CanvasSession::move_node`]) und keinen Undo-Schritt.
    pub fn set_node_content(&mut self, rank: usize, content: impl Into<String>) -> bool {
        let content = content.into();
        let Some(node) = self.nodes.get_mut(rank) else {
            return false;
        };
        if node.node.content == content {
            return true;
        }
        let previous = std::mem::replace(&mut node.node.content, content.clone());
        let object = node.node.id.clone();
        self.push_undo(UndoEntry::NodeContent {
            view: self.view_id.clone(),
            object: object.clone(),
            previous,
        });
        self.pending.push(Mutation::SetContent {
            view: self.view_id.clone(),
            object,
            content,
        });
        true
    }

    /// Setzt die **content-abgeleitete** Hoehe einer Node lokal: nur
    /// `CanvasNode::rect.h` und der Spatial-Grid-Index aendern sich.
    ///
    /// `Placement.h` bleibt unangetastet (`0` = Store-Default), es entsteht
    /// **keine** [`Mutation`] und kein Undo-Schritt: die Hoehe ist aus dem
    /// umbrochenen Text abgeleitet und entsteht beim naechsten Laden erneut.
    /// Genau deshalb ist sie hier lokal und nicht persistent.
    ///
    /// Die Hoehe wird auf [`NODE_H_MIN`]..[`NODE_H_MAX`] geklemmt. `false`
    /// bei unbekanntem Rang, bei nicht-endlicher Hoehe und fuer Bild-Nodes
    /// (sie tragen keinen Text und behalten ihre Box).
    pub fn set_node_height(&mut self, rank: usize, height: f64) -> bool {
        let Some(node) = self.nodes.get_mut(rank) else {
            return false;
        };
        if node.node.kind.is_image() || !height.is_finite() {
            return false;
        }
        let height = height.clamp(NODE_H_MIN, NODE_H_MAX);
        if node.rect.h == height {
            return true;
        }
        node.rect.h = height;
        let rect = node.rect;
        self.grid.set_rect(rank, rect);
        true
    }

    /// Legt eine neue Notiz mit oberer linker Ecke `world_top_left` an
    /// (lokale Sicht + [`Mutation::SpawnObject`] fuer den Host).
    ///
    /// Es wird nichts erfunden: ID und Zeitstempel entstehen wie im Store
    /// (`uuid4`, ISO-Sekunden), die Geometrie folgt den dortigen
    /// Standardmassen (`placements.w/h = 0`, Zettel 380x84), die
    /// Rolle steht als Attribut `role` im Mutationsauftrag.
    pub fn spawn_node_at(
        &mut self,
        world_top_left: Point,
        content: impl Into<String>,
        role: Role,
    ) -> usize {
        let now = now_iso();
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), role.as_str().to_string());
        let node = Node::new(
            uuid::Uuid::new_v4().to_string(),
            self.workspace.clone(),
            NodeKind::note(),
            content.into(),
            now.clone(),
            now,
            attrs,
        );
        let placement = Placement {
            x: world_top_left.x,
            y: world_top_left.y,
            w: 0.0,
            h: 0.0,
            z: 0,
            // 0.0 ist der Spawn-Standard des Stores; die Store-Order ist
            // (ord, Einfuege-Reihenfolge), neue Zettel landen also oben.
            ord: 0.0,
            collapsed: false,
        };
        let rect = resolve_rect(&node, &placement);
        let id = node.id.clone();
        let rank = self.grid.insert(id.clone(), rect);
        debug_assert_eq!(rank, self.nodes.len());
        self.pending.push(Mutation::SpawnObject {
            view: self.view_id.clone(),
            workspace: self.workspace.clone(),
            id: id.clone(),
            kind: node.kind.clone(),
            content: node.content.clone(),
            attrs: vec![("role".to_string(), role.as_str().to_string())],
            x: world_top_left.x,
            y: world_top_left.y,
            w: placement.w,
            h: placement.h,
            ord: placement.ord,
        });
        self.nodes.push(CanvasNode {
            node,
            placement,
            rect,
        });
        self.index.insert(id.clone(), rank);
        self.push_undo(UndoEntry::NodeSpawned {
            view: self.view_id.clone(),
            workspace: self.workspace.clone(),
            object: id,
        });
        rank
    }

    /// Neue Notiz in der Bildmitte: obere linke Ecke so gesetzt, dass der
    /// Zettel mittig sitzt.
    pub fn spawn_node_at_view_center(&mut self, content: impl Into<String>, role: Role) -> usize {
        let center = self.camera.center;
        let top_left = Point::new(
            center.x - crate::model::NOTE_W_DEFAULT * 0.5,
            center.y - crate::model::NOTE_H_DEFAULT * 0.5,
        );
        self.spawn_node_at(top_left, content, role)
    }

    // ------------------------------------------------- Platzierung / Verwerfen

    /// Nimmt ein Objekt aus dieser View (lokale Sicht +
    /// [`Mutation::DeletePlacement`] fuer den Host, `Store.unplace`).
    ///
    /// `false`, wenn die Objekt-ID in dieser View nicht vorkommt; dann
    /// aendern sich weder Sicht noch Puffer. Objekt und Relationen bleiben
    /// bestehen — nur die Kanten an dieser Node fallen lokal aus der
    /// Zeichenliste (dieselbe Projektionsregel wie im Store) und kehren beim
    /// [`CanvasSession::undo`] zurueck.
    ///
    /// Das ist der **einseitige** Vorgang ("Zettel aus Ansicht nehmen"); der
    /// Verwerf-Griff der Oberflaeche nimmt Objekt und Platzierung zusammen weg
    /// — dafuer [`CanvasSession::tombstone_node`].
    pub fn delete_placement(&mut self, object_id: &str) -> bool {
        let Some(rank) = self.rank_of(object_id) else {
            return false;
        };
        let Some(node) = self.nodes.get(rank).cloned() else {
            return false;
        };
        let edges = self.remove_edges_touching(object_id);
        let node = self.remove_node_at(rank).unwrap_or(node);
        let object = node.node.id.clone();
        self.push_undo(UndoEntry::PlacementDeleted {
            view: self.view_id.clone(),
            rank,
            node,
            edges,
        });
        self.pending.push(Mutation::DeletePlacement {
            view: self.view_id.clone(),
            object,
        });
        true
    }

    /// Wie [`CanvasSession::delete_placement`], aber ueber den Zeichenrang
    /// (z. B. direkt aus einem Hit-Test). `false`, wenn der Rang unbekannt
    /// ist.
    pub fn delete_placement_at(&mut self, rank: usize) -> bool {
        let Some(object) = self.nodes.get(rank).map(|node| node.node.id.clone()) else {
            return false;
        };
        self.delete_placement(&object)
    }

    /// Verwirft einen Zettel samt seiner Kanten (lokale Sicht +
    /// [`Mutation::TombstoneObject`] **und** [`Mutation::DeletePlacement`]
    /// fuer den Host).
    ///
    /// `None`, wenn die ID in dieser View nicht vorkommt oder das Objekt zu
    /// einem anderen Raum gehoert; die Sitzung bleibt dann unveraendert.
    ///
    /// Das ist der Griff fuer Entf/Backspace: Tombstone **und**
    /// DeletePlacement, weil `Store.delete_object` die `placements`-Zeile
    /// stehen laesst — sie muss eigens weg. Beide Vorgaenge liegen in
    /// **einem** Batch und in dieser Reihenfolge; das Placement kommt mit
    /// [`CanvasSession::restore_node`] bzw. [`CanvasSession::undo`] zurueck.
    ///
    /// Die Kaskade (`cascaded=1` auf allen lebenden Relationen des Objekts)
    /// entsteht im Store; lokal verschwinden dieselben Kanten.
    ///
    /// Rueckgabe: die vorgemerkten Mutationen in Reihenfolge
    /// (`TombstoneObject`, dann `DeletePlacement`) — der Host soll sie
    /// **nicht** erneut anhaengen, sie liegen in
    /// [`CanvasSession::take_pending`].
    pub fn tombstone_node(&mut self, object_id: &str) -> Option<Vec<Mutation>> {
        let rank = self.rank_of(object_id)?;
        let node = self.nodes.get(rank)?.clone();
        let workspace = self.node_workspace(&node)?;
        let edges = self.remove_edges_touching(object_id);
        let node = self.remove_node_at(rank)?;
        let object = node.node.id.clone();
        self.tombstones.insert(
            object.clone(),
            NodeTombstone {
                workspace: workspace.clone(),
                rank,
                node: node.clone(),
                edges: edges.clone(),
            },
        );
        self.push_undo(UndoEntry::NodeTombstoned {
            view: self.view_id.clone(),
            workspace: workspace.clone(),
            object: object.clone(),
            rank,
            node,
            edges,
        });
        let mutations = vec![
            Mutation::TombstoneObject {
                workspace,
                object: object.clone(),
            },
            Mutation::DeletePlacement {
                view: self.view_id.clone(),
                object,
            },
        ];
        self.pending.extend(mutations.iter().cloned());
        Some(mutations)
    }

    /// Belebt einen **lokal** verworfenen Zettel wieder (lokale Sicht +
    /// [`Mutation::RestoreObject`] **und** [`Mutation::MoveObject`] fuer den
    /// Host).
    ///
    /// `None`, wenn die ID lokal nicht verworfen ist — der Store-Stand kennt
    /// die Sitzung nicht, fremde Tombstones sind hier nicht sichtbar.
    ///
    /// Gegenstueck von [`CanvasSession::tombstone_node`]: die Wiederbelebung
    /// setzt den Zettel wieder an seine alte Stelle
    /// ([`NodeTombstone::node`] traegt die alte Platzierung) — genau wie das
    /// Undo des Verwerfens (`restore_object` **und** `place`). Die Reihenfolge
    /// ist bindend: `place` setzt einen lebenden Zettel voraus.
    ///
    /// Zurueck kommen nur die mitverworfenen Kanten: genau die
    /// `cascaded`-Regel des Stores (manuell geloeschte Kanten bleiben
    /// verworfen).
    ///
    /// Rueckgabe: die vorgemerkten Mutationen in Reihenfolge
    /// (`RestoreObject`, dann `MoveObject`).
    pub fn restore_node(&mut self, object_id: &str) -> Option<Vec<Mutation>> {
        let tombstone = self.tombstones.remove(object_id)?;
        let NodeTombstone {
            workspace,
            rank,
            node,
            edges,
        } = tombstone;
        let object = node.node.id.clone();
        let x = node.placement.x;
        let y = node.placement.y;
        self.insert_node_at(rank, node);
        for (rank, edge) in edges {
            self.insert_edge_at(rank, edge);
        }
        self.push_undo(UndoEntry::NodeRestored {
            view: self.view_id.clone(),
            workspace: workspace.clone(),
            object: object.clone(),
        });
        let mutations = vec![
            Mutation::RestoreObject {
                workspace,
                object: object.clone(),
            },
            Mutation::MoveObject {
                view: self.view_id.clone(),
                object,
                x,
                y,
            },
        ];
        self.pending.extend(mutations.iter().cloned());
        Some(mutations)
    }

    // ------------------------------------------------------------ Relationen

    /// Legt eine Kante zwischen zwei Nodes dieser View an (lokale Sicht +
    /// [`Mutation::SpawnRelation`] fuer den Host, `Store.add_relation`).
    ///
    /// `None`, wenn ein Ende nicht in dieser View liegt, das Praedikat leer
    /// ist oder zwischen den beiden Zetteln **schon** eine lebende Kante
    /// liegt. Der Store laesst pro Zettelpaar nur eine zu und stellt
    /// stattdessen das Praedikat der bestehenden Kante um
    /// (`Store.add_relation`); diese Umstellung braucht eine eigene Mutation,
    /// die dieser Slice nicht liefert — sie wird deshalb nicht lokal
    /// vorgetaeuscht (nachsehen mit [`CanvasSession::relation_between`]).
    ///
    /// `predicate` ist der fertige Keeper-Wert; die Alias-Umbiegung
    /// (`EDGE_REMAP`) und die Pruefung gegen `PREDICATES` liefert dieser
    /// Slice nicht — abgewiesen wird hier nur Leerraum.
    ///
    /// Die Relations-ID entsteht lokal (`uuid4` wie im Store) und steht in der
    /// Mutation: der Writer soll genau diese ID persistieren, sonst weichen
    /// lokale Projektion und Store auseinander.
    pub fn spawn_relation(
        &mut self,
        source: &str,
        predicate: &str,
        target: &str,
    ) -> Option<Mutation> {
        if predicate.trim().is_empty() {
            return None;
        }
        if self.rank_of(source).is_none() || self.rank_of(target).is_none() {
            return None;
        }
        if self.relation_between(source, target).is_some() {
            return None;
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.edges.push(Edge {
            id: id.clone(),
            workspace: self.workspace.clone(),
            source: source.to_string(),
            predicate: predicate.to_string(),
            target: target.to_string(),
            created: now_iso(),
            cascaded: false,
            style: None,
        });
        self.push_undo(UndoEntry::RelationSpawned {
            workspace: self.workspace.clone(),
            relation: id.clone(),
        });
        let mutation = Mutation::SpawnRelation {
            workspace: self.workspace.clone(),
            id,
            source: source.to_string(),
            predicate: predicate.to_string(),
            target: target.to_string(),
        };
        self.pending.push(mutation.clone());
        Some(mutation)
    }

    /// Verwirft eine Kante (lokale Sicht + [`Mutation::DeleteRelation`] fuer
    /// den Host, `Store.delete_relation`).
    ///
    /// `None`, wenn die Relations-ID in dieser View nicht vorkommt. Die
    /// Zettel bleiben unberuehrt; ein spaeteres
    /// [`CanvasSession::spawn_relation`] desselben Paares legt eine **neue**
    /// Kante an (der Store belebt beim Wiederherstellen nur
    /// `cascaded`-Kanten).
    pub fn delete_relation(&mut self, relation_id: &str) -> Option<Mutation> {
        let rank = self.edge_rank(relation_id)?;
        let edge = self.remove_edge_at(rank)?;
        self.push_undo(UndoEntry::RelationDeleted {
            workspace: self.workspace.clone(),
            rank,
            edge,
        });
        let mutation = Mutation::DeleteRelation {
            workspace: self.workspace.clone(),
            relation: relation_id.to_string(),
        };
        self.pending.push(mutation.clone());
        Some(mutation)
    }

    // ----------------------------------------------------------------- Rollen

    /// Setzt die Rolle eines Zettels (lokale Sicht + [`Mutation::SetRole`]
    /// fuer den Host, `Store.set_attr(object, "role", role)`).
    ///
    /// `None`, wenn die Objekt-ID in dieser View nicht vorkommt oder die Rolle
    /// samt Attribut schon so steht (dann entsteht keine Mutation — dieselbe
    /// Regel wie bei [`CanvasSession::move_node`]).
    ///
    /// Die uebrigen Attribute bleiben; nur `role` wird gesetzt.
    pub fn set_role(&mut self, object_id: &str, role: Role) -> Option<Mutation> {
        let rank = self.rank_of(object_id)?;
        let previous = {
            let node = self.nodes.get_mut(rank)?;
            if node.node.role == role && node.node.role_attr.as_deref() == Some(role.as_str()) {
                return None;
            }
            let previous = node.node.role_attr.clone();
            node.node.role = role;
            node.node.role_attr = Some(role.as_str().to_string());
            node.node
                .attrs
                .insert("role".to_string(), role.as_str().to_string());
            previous
        };
        self.push_undo(UndoEntry::RoleChanged {
            workspace: self.workspace.clone(),
            object: object_id.to_string(),
            previous,
        });
        let mutation = Mutation::SetRole {
            workspace: self.workspace.clone(),
            object: object_id.to_string(),
            role,
        };
        self.pending.push(mutation.clone());
        Some(mutation)
    }

    // -------------------------------------------------------------- Umzug

    /// Schiebt einen Zettel in einen anderen Raum (lokale Sicht +
    /// [`Mutation::MoveObjectToWorkspace`] fuer den Host, `Store.umzug`).
    ///
    /// `None`, wenn die Objekt-ID in dieser View nicht vorkommt, das Objekt zu
    /// einem anderen Raum gehoert oder `workspace` der eigene Raum ist
    /// (Leerlauf wie bei [`CanvasSession::set_role`] — keine Mutation). Die
    /// Sitzung bleibt dann unveraendert.
    ///
    /// Lokal verschwindet die Node mit **allen** Kanten, die sie beruehren: im
    /// Speicher wandern nur die Kanten mit, deren beide Enden danach im
    /// Zielraum liegen — die Regel kennt allein der Store (die uebrigen Enden
    /// stehen nicht in dieser View), deshalb baut der Writer sie aus der
    /// Datenbank nach. Position und `w`/`h` gehen mit (die verbreiterte Notiz
    /// behaelt ihre Breite).
    ///
    /// Rueckgabe: die vorgemerkte Mutation — der Host soll sie **nicht**
    /// erneut anhaengen, sie liegt in [`CanvasSession::take_pending`].
    pub fn move_node_to_workspace(
        &mut self,
        object_id: &str,
        workspace: &str,
    ) -> Option<Mutation> {
        if workspace.is_empty() || workspace == self.workspace {
            return None;
        }
        let rank = self.rank_of(object_id)?;
        let node = self.nodes.get(rank)?.clone();
        // Ein abweichender Raum im Node ist ein Widerspruch (kein Kommando).
        let object_workspace = self.node_workspace(&node)?;
        let edges = self.remove_edges_touching(object_id);
        let node = self.remove_node_at(rank)?;
        let object = node.node.id.clone();
        self.push_undo(UndoEntry::MovedToWorkspace {
            object: object.clone(),
            from_workspace: object_workspace.clone(),
            to_workspace: workspace.to_string(),
            rank,
            node: node.clone(),
            edges,
        });
        let mutation = Mutation::MoveObjectToWorkspace {
            object,
            from_workspace: object_workspace,
            to_workspace: workspace.to_string(),
            x: node.placement.x,
            y: node.placement.y,
            w: node.placement.w,
            h: node.placement.h,
        };
        self.pending.push(mutation.clone());
        Some(mutation)
    }

    /// Schiebt **mehrere** Zettel dieser View zusammen in einen anderen Raum
    /// (Sammel-Umzug der Command-Zeile `/move-to <raum>`).
    ///
    /// `nodes` sind Zeichenraenge wie bei [`CanvasSession::move_nodes`].
    /// Zuerst werden **alle** Raenge zu Objekt-IDs aufgeloest — das Entfernen
    /// der ersten Node verschiebt die uebrigen Raenge, ein direktes Abarbeiten
    /// traefe die falschen. Danach laeuft je Zettel derselbe Einzel-Umzug wie
    /// [`CanvasSession::move_node_to_workspace`]: eine eigene Mutation
    /// ([`Mutation::MoveObjectToWorkspace`]) in Eingabereihenfolge im Puffer
    /// und ein eigener [`UndoEntry::MovedToWorkspace`] fuer `Ctrl+Z`. Der
    /// Writer wendet die Mutationen in dieser Reihenfolge an; die Kanten-Regel
    /// (beide Enden im Zielraum) greift dadurch auch fuer eine Kante zwischen
    /// zwei mitgewanderten Zetteln, sobald der zweite umzieht.
    ///
    /// Unbekannte Raenge, schon im Zielraum liegende oder widerspruechliche
    /// Nodes ([`CanvasSession::node_workspace`]) aendern nichts.
    ///
    /// Rueckgabe: Anzahl der wirklich vorgemerkten Umzuege.
    pub fn move_to_workspace(&mut self, nodes: &[usize], target_ws: &str) -> usize {
        let objects: Vec<String> = nodes
            .iter()
            .filter_map(|rank| self.nodes.get(*rank))
            .map(|node| node.node.id.clone())
            .collect();
        let mut moved = 0;
        for object in objects {
            if self.move_node_to_workspace(&object, target_ws).is_some() {
                moved += 1;
            }
        }
        moved
    }

    // ------------------------------------------------------------ Bookmarks

    /// Merkt Pose und Auswahl in einem Bookmark-Slot (`1`-`9`).
    ///
    /// Der Slot liegt in `views.config` ([`crate::db::bookmark_key`]) —
    /// kein eigenes Schema.
    /// Geschrieben wird die aktuelle Kamerapose (`x`/`y`/`z`, dieselbe Form
    /// wie `last_pose`) plus die uebergebenen Selection-IDs unter
    /// `"selection"`; ohne Auswahl faellt der Schluessel weg (die Pose bleibt
    /// dann in der reinen `last_pose`-Form).
    ///
    /// Die Sitzung haelt die Auswahl **nicht** — sie gehoert der Projektion
    /// ([`crate::CanvasNode`]-Raenge in der Szene des Renderers), deshalb
    /// kommt sie hier als ID-Liste herein statt aus `self`. Die Config der
    /// Sitzung wird sofort mitgezogen, damit ein [`CanvasSession::restore_bookmark`]
    /// ohne Store-Zugriff denselben Slot findet.
    ///
    /// Rueckgabe: die geschriebene Pose als JSON — genau der Wert, den ein
    /// Host ueber [`crate::StoreWriter::set_view_config_key`]
    /// (`key = bookmark_key(slot)`) persistiert. `None` fuer einen Slot
    /// ausserhalb `1`-`9` (dann aendert sich nichts).
    pub fn save_bookmark(&mut self, slot: u8, selection: &[String]) -> Option<serde_json::Value> {
        let key = crate::db::bookmark_key(slot)?;
        let mut pose = self.camera.to_pose();
        if !selection.is_empty() {
            // Der Slot ist ein frisch gebautes Objekt — der Zugriff trifft.
            if let Some(entry) = pose.as_object_mut() {
                entry.insert("selection".to_string(), serde_json::json!(selection));
            }
        }
        // Eine Config, die kein JSON-Objekt ist (fremder Store), wird nicht
        // zum Panikgrund: der Slot legt ein Objekt an.
        if !self.config.is_object() {
            self.config = serde_json::json!({});
        }
        if let Some(entry) = self.config.as_object_mut() {
            entry.insert(key.to_string(), pose.clone());
        }
        Some(pose)
    }

    /// Springt den in Slot `1`-`9` gemerkten Zustand an.
    ///
    /// Liest den Slot `views.config[bookmark_N]`:
    /// `x`/`y`/`z` gehen in die Kamera der Sitzung, die `selection`-IDs werden
    /// ueber den Zeichenrang der Projektion aufgeloest
    /// ([`CanvasSession::rank_of`]); IDs, die es in dieser View nicht (mehr)
    /// gibt, fallen still weg — keine erfundenen Raenge.
    ///
    /// Fehler ([`CoreError::InvalidMutation`]): Slot ausserhalb `1`-`9`, Slot
    /// leer (Schluessel fehlt) oder eine unbrauchbare Pose (fehlendes
    /// `x`/`y`, nicht-endlich, Zoom <= 0). Die Sitzung bleibt in allen
    /// Fehlerfaellen **unveraendert**.
    ///
    /// Rueckgabe: die gesetzte Kamera und die aufgeloesten Auswahl-Raenge —
    /// die Auswahl gehoert der Projektion des Hosts, nicht der Sitzung.
    pub fn restore_bookmark(&mut self, slot: u8) -> Result<(Camera, Vec<usize>)> {
        let Some(key) = crate::db::bookmark_key(slot) else {
            return Err(CoreError::InvalidMutation(format!(
                "restore_bookmark: Slot {slot} ungueltig (nur 1-9)"
            )));
        };
        let Some(pose) = self.config.get(key) else {
            return Err(CoreError::InvalidMutation(format!(
                "restore_bookmark: Bookmark {slot} leer"
            )));
        };
        let Some(camera) = crate::db::pose_from_config(&self.config, key) else {
            return Err(CoreError::InvalidMutation(format!(
                "restore_bookmark: Bookmark {slot} hat unbrauchbare Pose"
            )));
        };
        let ranks = pose
            .get("selection")
            .and_then(|selection| selection.as_array())
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str())
                    .filter_map(|id| self.rank_of(id))
                    .collect()
            })
            .unwrap_or_default();
        self.camera = camera;
        Ok((camera, ranks))
    }

    // ---------------------------------------------------------------- Undo

    /// Macht das zuletzt erfolgreiche Kommando rueckgaengig.
    ///
    /// Stellt die lokale Sicht wieder her, legt die **inversen** Mutationen in
    /// den Puffer (der Host persistiert sie mit dem naechsten
    /// [`CanvasSession::take_pending`]) und liefert sie zurueck. `None`, wenn
    /// nichts rueckgaengig zu machen ist.
    ///
    /// Die Rueckgabe ist derselbe Batch, der im Puffer liegt (fuer Anzeige
    /// oder Protokoll) — der Host soll ihn **nicht** erneut anhaengen. Das
    /// Gegenstueck ist [`CanvasSession::redo`].
    pub fn undo(&mut self) -> Option<Vec<Mutation>> {
        let entry = self.undo.undo()?;
        // Vorwaerts-Daten sichern, solange die Sicht noch den Stand nach dem
        // Kommando zeigt (danach stellt apply_local_inverse den alten her).
        let forward = self.capture_redo_forward(&entry);
        self.redo_forward.push(forward);
        self.apply_local_inverse(&entry);
        let mutations = entry.inverse();
        self.pending.extend(mutations.iter().cloned());
        Some(mutations)
    }

    /// Wendet einen rueckgaengig gemachten Schritt wieder an.
    ///
    /// Nimmt den obersten Redo-Schritt (siehe [`UndoStack::redo`]), stellt die
    /// lokale Sicht auf den Stand nach dem Kommando und liefert die
    /// **Vorwaerts**-Mutationen (derselbe Batch liegt danach auch im Puffer
    /// fuer [`CanvasSession::take_pending`]). `None`, wenn es nichts
    /// wiederherzustellen gibt (frische Sitzung oder neues Kommando nach dem
    /// Undo — [`UndoStack::push`] verwirft die Vorwaerts-Historie).
    ///
    /// Danach liefert [`UndoStack::undo`] wieder denselben Schritt
    /// (Round-Trip undo -> redo -> undo ist stabil).
    pub fn redo(&mut self) -> Option<Vec<Mutation>> {
        let entry = self.undo.redo()?;
        let forward = self.redo_forward.pop().unwrap_or(RedoForward::Empty);
        self.apply_local_forward(&entry, &forward);
        let mutations = self.forward_mutations(&entry, &forward);
        self.pending.extend(mutations.iter().cloned());
        Some(mutations)
    }

    /// Merkt die Vorwaerts-Daten eines Eintrags aus der aktuellen Sicht (vor
    /// dem inversen Anwenden in [`CanvasSession::undo`]).
    fn capture_redo_forward(&self, entry: &UndoEntry) -> RedoForward {
        match entry {
            UndoEntry::NodeMoved { object, .. } => self
                .rank_of(object)
                .and_then(|rank| self.nodes.get(rank))
                .map(|node| RedoForward::Move {
                    x: node.placement.x,
                    y: node.placement.y,
                })
                .unwrap_or(RedoForward::Empty),
            UndoEntry::NodeResized { object, .. } => self
                .rank_of(object)
                .and_then(|rank| self.nodes.get(rank))
                .map(|node| RedoForward::Resize {
                    w: node.placement.w,
                })
                .unwrap_or(RedoForward::Empty),
            UndoEntry::NodeContent { object, .. } => self
                .rank_of(object)
                .and_then(|rank| self.nodes.get(rank))
                .map(|node| RedoForward::Content {
                    content: node.node.content.clone(),
                })
                .unwrap_or(RedoForward::Empty),
            UndoEntry::NodeSpawned { object, .. } => self
                .rank_of(object)
                .and_then(|rank| self.nodes.get(rank))
                .map(|node| RedoForward::Spawn { node: node.clone() })
                .unwrap_or(RedoForward::Empty),
            UndoEntry::RelationSpawned { relation, .. } => self
                .edge_rank(relation)
                .and_then(|rank| self.edges.get(rank).map(|edge| (rank, edge)))
                .map(|(rank, edge)| RedoForward::Relation {
                    edge: edge.clone(),
                    rank,
                })
                .unwrap_or(RedoForward::Empty),
            UndoEntry::RoleChanged { object, .. } => self
                .rank_of(object)
                .and_then(|rank| self.nodes.get(rank))
                .map(|node| RedoForward::Role {
                    role: node.node.role,
                    raw: node.node.role_attr.clone(),
                })
                .unwrap_or(RedoForward::Empty),
            _ => RedoForward::Empty,
        }
    }

    /// Die Vorwaerts-Mutationen eines Redo-Schritts (Gegenstueck von
    /// [`UndoEntry::inverse`]).
    fn forward_mutations(&self, entry: &UndoEntry, forward: &RedoForward) -> Vec<Mutation> {
        match (entry, forward) {
            (
                UndoEntry::NodeMoved { view, object, .. },
                RedoForward::Move { x, y },
            ) => vec![Mutation::MoveObject {
                view: view.clone(),
                object: object.clone(),
                x: *x,
                y: *y,
            }],
            (
                UndoEntry::NodeResized { view, object, .. },
                RedoForward::Resize { w },
            ) => vec![Mutation::ResizeObject {
                view: view.clone(),
                object: object.clone(),
                w: *w,
            }],
            (
                UndoEntry::NodeContent { view, object, .. },
                RedoForward::Content { content },
            ) => vec![Mutation::SetContent {
                view: view.clone(),
                object: object.clone(),
                content: content.clone(),
            }],
            (
                UndoEntry::NodeSpawned {
                    view,
                    workspace,
                    object,
                },
                RedoForward::Spawn { node },
            ) => vec![Mutation::SpawnObject {
                view: view.clone(),
                workspace: workspace.clone(),
                id: object.clone(),
                kind: node.node.kind.clone(),
                content: node.node.content.clone(),
                attrs: node
                    .node
                    .attrs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                x: node.placement.x,
                y: node.placement.y,
                w: node.placement.w,
                h: node.placement.h,
                ord: node.placement.ord,
            }],
            (
                UndoEntry::RelationSpawned { workspace, .. },
                RedoForward::Relation { edge, .. },
            ) => vec![Mutation::SpawnRelation {
                workspace: workspace.clone(),
                id: edge.id.clone(),
                source: edge.source.clone(),
                predicate: edge.predicate.clone(),
                target: edge.target.clone(),
            }],
            (
                UndoEntry::RoleChanged {
                    workspace, object, ..
                },
                RedoForward::Role { role, .. },
            ) => vec![Mutation::SetRole {
                workspace: workspace.clone(),
                object: object.clone(),
                role: *role,
            }],
            // Faelle ohne Zusatzdaten: der Eintrag traegt alles.
            (UndoEntry::PlacementDeleted { view, node, .. }, _) => {
                vec![Mutation::DeletePlacement {
                    view: view.clone(),
                    object: node.node.id.clone(),
                }]
            }
            (
                UndoEntry::NodeTombstoned {
                    view,
                    workspace,
                    object,
                    ..
                },
                _,
            ) => vec![
                Mutation::TombstoneObject {
                    workspace: workspace.clone(),
                    object: object.clone(),
                },
                Mutation::DeletePlacement {
                    view: view.clone(),
                    object: object.clone(),
                },
            ],
            (UndoEntry::NodeRestored { view, workspace, object }, _) => {
                let (x, y) = self
                    .tombstones
                    .get(object)
                    .map(|t| (t.node.placement.x, t.node.placement.y))
                    .unwrap_or((0.0, 0.0));
                vec![
                    Mutation::RestoreObject {
                        workspace: workspace.clone(),
                        object: object.clone(),
                    },
                    Mutation::MoveObject {
                        view: view.clone(),
                        object: object.clone(),
                        x,
                        y,
                    },
                ]
            }
            (UndoEntry::RelationDeleted { workspace, edge, .. }, _) => {
                vec![Mutation::DeleteRelation {
                    workspace: workspace.clone(),
                    relation: edge.id.clone(),
                }]
            }
            (
                UndoEntry::MovedToWorkspace {
                    object,
                    from_workspace,
                    to_workspace,
                    node,
                    ..
                },
                _,
            ) => vec![Mutation::MoveObjectToWorkspace {
                object: object.clone(),
                from_workspace: from_workspace.clone(),
                to_workspace: to_workspace.clone(),
                x: node.placement.x,
                y: node.placement.y,
                w: node.placement.w,
                h: node.placement.h,
            }],
            // Rueckfall (veraltete Sicht nach reload): kein Raten — die
            // inversen Mutationen sind immer noch ein gueltiger Batch.
            (entry, _) => entry.inverse(),
        }
    }

    /// Stellt die lokale Sicht eines Redo-Schritts wieder her (Gegenstueck von
    /// `apply_local_inverse`) — ohne neue Undo-Eintraege und ohne Mutationen
    /// (das macht [`CanvasSession::redo`]).
    fn apply_local_forward(&mut self, entry: &UndoEntry, forward: &RedoForward) {
        match (entry, forward) {
            (
                UndoEntry::NodeMoved { object, .. },
                RedoForward::Move { x, y },
            ) => {
                if let Some(rank) = self.rank_of(object) {
                    self.set_node_position(rank, *x, *y);
                }
            }
            (
                UndoEntry::NodeResized { object, .. },
                RedoForward::Resize { w },
            ) => {
                if let Some(rank) = self.rank_of(object) {
                    if let Some(node) = self.nodes.get_mut(rank) {
                        node.placement.w = *w;
                        node.rect.w = *w;
                        let rect = node.rect;
                        self.grid.set_rect(rank, rect);
                    }
                }
            }
            (
                UndoEntry::NodeContent { object, .. },
                RedoForward::Content { content },
            ) => {
                if let Some(rank) = self.rank_of(object) {
                    if let Some(node) = self.nodes.get_mut(rank) {
                        node.node.content = content.clone();
                    }
                }
            }
            (
                UndoEntry::NodeSpawned { .. },
                RedoForward::Spawn { node },
            ) => {
                let rank = self.nodes.len();
                self.insert_node_at(rank, node.clone());
            }
            (
                UndoEntry::RelationSpawned { .. },
                RedoForward::Relation { edge, rank },
            ) => {
                self.insert_edge_at(*rank, edge.clone());
            }
            (
                UndoEntry::RoleChanged { object, .. },
                RedoForward::Role { raw, .. },
            ) => {
                if let Some(rank) = self.rank_of(object) {
                    self.set_node_role_raw(rank, raw.clone());
                }
            }
            (UndoEntry::PlacementDeleted { node, .. }, _) => {
                let object = node.node.id.clone();
                if let Some(rank) = self.rank_of(&object) {
                    self.remove_edges_touching(&object);
                    self.remove_node_at(rank);
                }
            }
            (
                UndoEntry::NodeTombstoned {
                    workspace,
                    object,
                    ..
                },
                _,
            ) => {
                let Some(rank) = self.rank_of(object) else {
                    return;
                };
                let edges = self.remove_edges_touching(object);
                let Some(node) = self.remove_node_at(rank) else {
                    return;
                };
                self.tombstones.insert(
                    object.clone(),
                    NodeTombstone {
                        workspace: workspace.clone(),
                        rank,
                        node,
                        edges,
                    },
                );
            }
            (UndoEntry::NodeRestored { object, .. }, _) => {
                let Some(tombstone) = self.tombstones.remove(object) else {
                    return;
                };
                let NodeTombstone { rank, node, edges, .. } = tombstone;
                self.insert_node_at(rank, node);
                for (rank, edge) in edges {
                    self.insert_edge_at(rank, edge);
                }
            }
            (UndoEntry::RelationDeleted { edge, .. }, _) => {
                if let Some(rank) = self.edge_rank(&edge.id) {
                    self.remove_edge_at(rank);
                }
            }
            (UndoEntry::MovedToWorkspace { object, .. }, _) => {
                if let Some(rank) = self.rank_of(object) {
                    self.remove_edges_touching(object);
                    self.remove_node_at(rank);
                }
            }
            _ => {}
        }
    }



    // ------------------------------------------------------------ Intern

    /// Raum der Node: ein leerer Wert im Node heisst "Raum dieser View"; ein
    /// abweichender Raum ist ein Widerspruch (kein Kommando).
    fn node_workspace(&self, node: &CanvasNode) -> Option<String> {
        let workspace = node.node.workspace.as_str();
        if workspace.is_empty() || workspace == self.workspace {
            Some(self.workspace.clone())
        } else {
            None
        }
    }

    /// Setzt Position/Box einer Node lokal (ohne Mutation, ohne Undo) und
    /// haelt den Spatial-Grid nach.
    fn set_node_position(&mut self, rank: usize, x: f64, y: f64) {
        let Some(node) = self.nodes.get_mut(rank) else {
            return;
        };
        node.placement.x = x;
        node.placement.y = y;
        let (w, h) = (node.rect.w, node.rect.h);
        node.rect = Rect::new(x, y, w, h);
        let rect = node.rect;
        self.grid.set_rect(rank, rect);
    }

    /// Setzt die Breite einer Node lokal (ohne Mutation, ohne Undo) und
    /// haelt den Spatial-Grid nach — der Rueckweg von
    /// [`UndoEntry::NodeResized`]. `placement.w` bekommt den alten Wert
    /// zurueck, `rect.w` wird daraus aufgeloest (wie beim Laden: `0.0` heisst
    /// "nicht gespeichert" und faellt auf Standard/Hinweis zurueck).
    fn set_node_width_local(&mut self, rank: usize, width: f64) {
        let Some(node) = self.nodes.get_mut(rank) else {
            return;
        };
        node.placement.w = width;
        let (w, _) = resolve_size(&node.node, &node.placement);
        node.rect.w = w;
        let rect = node.rect;
        self.grid.set_rect(rank, rect);
    }

    /// Setzt das Rollen-Attribut lokal aus einem Rohwert (`None` = Attribut
    /// entfernen) — der Rueckweg von [`UndoEntry::RoleChanged`].
    fn set_node_role_raw(&mut self, rank: usize, raw: Option<String>) {
        let Some(node) = self.nodes.get_mut(rank) else {
            return;
        };
        match raw {
            Some(value) => {
                node.node.role = Role::from_attr(&value);
                node.node.attrs.insert("role".to_string(), value.clone());
                node.node.role_attr = Some(value);
            }
            None => {
                node.node.role = Role::Statement;
                node.node.attrs.remove("role");
                node.node.role_attr = None;
            }
        }
    }

    /// Nimmt den Eintrag `rank` aus `nodes` (alle Raenge darueber rutschen um
    /// eins nach unten) und liefert ihn zurueck. `None`, wenn der Rang
    /// unbekannt ist.
    fn remove_node_at(&mut self, rank: usize) -> Option<CanvasNode> {
        if rank >= self.nodes.len() {
            return None;
        }
        let node = self.nodes.remove(rank);
        self.reindex();
        Some(node)
    }

    /// Fuegt eine Node an `rank` ein (Rang auf die Listenlaenge geklemmt) und
    /// haelt Index/Grid konsistent.
    fn insert_node_at(&mut self, rank: usize, node: CanvasNode) {
        let rank = rank.min(self.nodes.len());
        self.nodes.insert(rank, node);
        self.reindex();
    }

    /// Nimmt eine Kante an `rank` aus `edges`. `None`, wenn der Rang
    /// unbekannt ist.
    fn remove_edge_at(&mut self, rank: usize) -> Option<Edge> {
        if rank >= self.edges.len() {
            return None;
        }
        Some(self.edges.remove(rank))
    }

    /// Fuegt eine Kante an `rank` ein (Rang auf die Listenlaenge geklemmt).
    fn insert_edge_at(&mut self, rank: usize, edge: Edge) {
        let rank = rank.min(self.edges.len());
        self.edges.insert(rank, edge);
    }

    /// Entfernt alle Kanten, die `object_id` beruehren, und liefert sie mit
    /// ihrem Rang **vor** dem Entfernen (aufsteigend) zurueck — in dieser
    /// Reihenfolge wieder eingefuegt ergibt genau die alte Zeichenreihenfolge.
    fn remove_edges_touching(&mut self, object_id: &str) -> Vec<(usize, Edge)> {
        let mut removed = Vec::new();
        let mut rank = 0;
        while rank < self.edges.len() {
            if self.edges[rank].source == object_id || self.edges[rank].target == object_id {
                removed.push((rank, self.edges.remove(rank)));
            } else {
                rank += 1;
            }
        }
        removed
    }

    /// Fuegt eine entfernte Node samt ihren Kanten wieder ein: die Node an
    /// `rank`, danach die Kanten in aufsteigender Rangfolge — so entsteht
    /// wieder die alte Zeichenreihenfolge.
    fn restore_removed_node(&mut self, rank: usize, node: &CanvasNode, edges: &[(usize, Edge)]) {
        self.insert_node_at(rank, node.clone());
        for (rank, edge) in edges {
            self.insert_edge_at(*rank, edge.clone());
        }
    }

    /// Baut Objekt-ID-Index und Spatial-Grid aus `nodes` neu auf (O(n); nach
    /// Einfuegen/Entfernen noetig, weil Raenge sich verschieben).
    fn reindex(&mut self) {
        self.index = self
            .nodes
            .iter()
            .enumerate()
            .map(|(rank, node)| (node.node.id.clone(), rank))
            .collect();
        let cell = self.grid.cell_size();
        self.grid = SpatialGrid::from_canvas_nodes(&self.nodes, cell);
    }

    /// Stellt die lokale Sicht zu einem [`UndoEntry`] wieder her — ohne neue
    /// Undo-Eintraege und ohne Mutationen (das macht
    /// [`CanvasSession::undo`]).
    fn apply_local_inverse(&mut self, entry: &UndoEntry) {
        match entry {
            UndoEntry::NodeMoved { object, x, y, .. } => {
                if let Some(rank) = self.rank_of(object) {
                    self.set_node_position(rank, *x, *y);
                }
            }
            UndoEntry::NodeResized {
                object, previous_w, ..
            } => {
                if let Some(rank) = self.rank_of(object) {
                    self.set_node_width_local(rank, *previous_w);
                }
            }
            UndoEntry::NodeContent { object, previous, .. } => {
                if let Some(rank) = self.rank_of(object) {
                    if let Some(node) = self.nodes.get_mut(rank) {
                        node.node.content = previous.clone();
                    }
                }
            }
            UndoEntry::NodeSpawned { object, .. } => {
                if let Some(rank) = self.rank_of(object) {
                    self.remove_edges_touching(object);
                    self.remove_node_at(rank);
                }
            }
            UndoEntry::PlacementDeleted { rank, node, edges, .. } => {
                self.restore_removed_node(*rank, node, edges);
            }
            UndoEntry::NodeTombstoned {
                object,
                rank,
                node,
                edges,
                ..
            } => {
                // Der Zettel ist wieder da — der lokale Tombstone faellt.
                self.tombstones.remove(object);
                self.restore_removed_node(*rank, node, edges);
            }
            UndoEntry::NodeRestored { object, .. } => {
                // Rueckweg der Wiederbelebung: wieder verwerfen (ohne neuen
                // Undo-Eintrag) — mit denselben Rueckweg-Daten wie
                // CanvasSession::tombstone_node.
                let Some(rank) = self.rank_of(object) else {
                    return;
                };
                let edges = self.remove_edges_touching(object);
                let Some(node) = self.remove_node_at(rank) else {
                    return;
                };
                let workspace = self
                    .node_workspace(&node)
                    .unwrap_or_else(|| self.workspace.clone());
                self.tombstones.insert(
                    object.clone(),
                    NodeTombstone {
                        workspace,
                        rank,
                        node,
                        edges,
                    },
                );
            }
            UndoEntry::RelationSpawned { relation, .. } => {
                if let Some(rank) = self.edge_rank(relation) {
                    self.edges.remove(rank);
                }
            }
            UndoEntry::RelationDeleted { rank, edge, .. } => {
                self.insert_edge_at(*rank, edge.clone());
            }
            UndoEntry::RoleChanged { object, previous, .. } => {
                if let Some(rank) = self.rank_of(object) {
                    self.set_node_role_raw(rank, previous.clone());
                }
            }
            UndoEntry::MovedToWorkspace {
                rank,
                node,
                edges,
                ..
            } => {
                // Rueckweg des Umzugs: die Node kehrt an ihren alten Rang
                // zurueck, danach die Kanten in aufsteigender Rangfolge —
                // genau die alte Zeichenreihenfolge (wie beim Verwerfen).
                self.restore_removed_node(*rank, node, edges);
            }
        }
    }
}


#[cfg(test)]
mod session_tests {
    use super::*;
    use crate::model::NOTE_W_DEFAULT;
    use std::collections::HashMap;

    fn test_node(id: &str, kind: NodeKind) -> CanvasNode {
        let mut attrs = HashMap::new();
        attrs.insert("role".to_string(), "statement".to_string());
        let node = Node::new(
            id.to_string(),
            "ws".to_string(),
            kind,
            format!("Inhalt {id}"),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            attrs,
        );
        let placement = Placement {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            z: 0,
            ord: 0.0,
            collapsed: false,
        };
        let rect = resolve_rect(&node, &placement);
        CanvasNode {
            node,
            placement,
            rect,
        }
    }

    fn test_session() -> CanvasSession {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![test_node("a", NodeKind::note())],
            edges: vec![],
        };
        CanvasSession::from_view(view, Viewport::new(1600.0, 1000.0))
    }

    #[test]
    fn resize_node_setzt_breite_mutation_und_undo() {
        let mut session = test_session();
        assert!(session.resize_node(0, 500.0));
        let node = session.node(0).unwrap();
        assert_eq!(node.rect.w, 500.0);
        assert_eq!(node.placement.w, 500.0);
        assert!(matches!(
            session.pending().last(),
            Some(Mutation::ResizeObject { w, .. }) if *w == 500.0
        ));
        // Undo stellt die alte Breite lokal wieder her und merkt die
        // Gegen-Mutation vor.
        let inverse = session.undo().unwrap();
        assert!(matches!(
            inverse.last(),
            Some(Mutation::ResizeObject { .. })
        ));
        assert_eq!(session.node(0).unwrap().rect.w, NOTE_W_DEFAULT);
    }

    #[test]
    fn resize_node_klemmt_und_meldet_leerlauf() {
        let mut session = test_session();
        assert!(session.resize_node(0, 5000.0));
        assert_eq!(session.node(0).unwrap().rect.w, NOTE_W_MAX);
        assert!(session.resize_node(0, 10.0));
        assert_eq!(session.node(0).unwrap().rect.w, NOTE_W_MIN);
        // Unveraenderte Breite: keine neue Mutation.
        let before = session.pending().len();
        assert!(session.resize_node(0, NOTE_W_MIN));
        assert_eq!(session.pending().len(), before);
        // Unbekannter Rang, Bild-Nodes und Unsinn fallen weg.
        assert!(!session.resize_node(9, 500.0));
        assert!(!session.resize_node(0, f64::NAN));
    }

    #[test]
    fn resize_node_lehnt_bild_nodes_ab() {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![
                test_node("a", NodeKind::note()),
                test_node("bild", NodeKind::image()),
            ],
            edges: vec![],
        };
        let mut session = CanvasSession::from_view(view, Viewport::new(1600.0, 1000.0));
        assert!(!session.resize_node(1, 500.0));
        assert!(session.pending().is_empty());
    }

    /// Zwei Nodes mit einer Kante und einer verbreiterten Notiz: genug, um
    /// Umzug, mitgenommene Kante und den Rueckweg zu pruefen.
    fn umzug_session() -> CanvasSession {
        let mut a = test_node("a", NodeKind::note());
        a.placement.w = 500.0;
        // Box nachziehen: `test_node` loest `rect` aus dem Placement auf, die
        // Sitzung fuehrt beides mit (so wie `resize_node` beide setzt) —
        // sonst pruefte der Undo-Test eine Breite, die lokal nie ankam.
        a.rect = resolve_rect(&a.node, &a.placement);
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![a, test_node("b", NodeKind::note())],
            edges: vec![Edge {
                id: "rel".to_string(),
                workspace: "ws".to_string(),
                source: "a".to_string(),
                predicate: "sys:causes".to_string(),
                target: "b".to_string(),
                created: "2026-01-01T00:00:00".to_string(),
                cascaded: false,
                style: None,
            }],
        };
        CanvasSession::from_view(view, Viewport::new(1600.0, 1000.0))
    }

    #[test]
    fn move_node_to_workspace_nimmt_node_kanten_und_masse_mit() {
        let mut session = umzug_session();
        let mutation = session.move_node_to_workspace("a", "ziel").unwrap();
        // Die Mutation traegt den ganzen Umzug: Raeume, Position und Masse
        // (die verbreiterte Notiz behaelt ihre Breite).
        assert!(matches!(
            mutation,
            Mutation::MoveObjectToWorkspace {
                ref object,
                ref from_workspace,
                ref to_workspace,
                x: 0.0,
                y: 0.0,
                w: 500.0,
                h: 0.0,
            } if object == "a" && from_workspace == "ws" && to_workspace == "ziel"
        ));
        // Lokal ist die Node weg — samt der Kante, deren Ende fehlt.
        assert!(session.rank_of("a").is_none());
        assert_eq!(session.nodes().len(), 1);
        assert!(session.edges().is_empty());
        // Der Puffer traegt genau diese eine Mutation.
        assert_eq!(session.pending().len(), 1);
    }

    #[test]
    fn move_node_to_workspace_undo_stellt_node_und_kante_wieder_her() {
        let mut session = umzug_session();
        assert!(session.move_node_to_workspace("a", "ziel").is_some());
        let inverse = session.undo().unwrap();
        // Rueckweg: derselbe Umzug in die Gegenrichtung, mit den alten Massen.
        assert!(matches!(
            inverse.as_slice(),
            [Mutation::MoveObjectToWorkspace {
                object,
                from_workspace,
                to_workspace,
                w: 500.0,
                ..
            }] if object == "a" && from_workspace == "ziel" && to_workspace == "ws"
        ));
        // Lokal steht alles wieder da, inklusive der Kante und der Breite.
        assert_eq!(session.nodes().len(), 2);
        assert_eq!(session.edges().len(), 1);
        assert_eq!(session.node(0).unwrap().node.id, "a");
        assert_eq!(session.node(0).unwrap().rect.w, 500.0);
    }

    #[test]
    fn move_node_to_workspace_lehnt_leerlauf_und_fremdraum_ab() {
        let mut session = umzug_session();
        // Eigener Raum und leere Angabe sind Leerlauf: keine Mutation.
        assert!(session.move_node_to_workspace("a", "ws").is_none());
        assert!(session.move_node_to_workspace("a", "").is_none());
        // Unbekannte ID ebenfalls.
        assert!(session.move_node_to_workspace("gibts-nicht", "ziel").is_none());
        assert!(session.pending().is_empty());
        assert_eq!(session.nodes().len(), 2);
        // Ein widerspruechlicher Raum im Node ist kein Kommando.
        let mut fremd = test_node("c", NodeKind::note());
        fremd.node.workspace = "anderswo".to_string();
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: vec![fremd],
            edges: vec![],
        };
        let mut session = CanvasSession::from_view(view, Viewport::new(1600.0, 1000.0));
        assert!(session.move_node_to_workspace("c", "ziel").is_none());
        assert!(session.pending().is_empty());
    }

    #[test]
    fn move_to_workspace_schiebt_die_ganze_auswahl_und_puffert_je_eine_mutation() {
        let mut session = umzug_session();
        // Raenge 0 ("a") und 1 ("b"); die Kante zwischen beiden faellt lokal mit.
        assert_eq!(session.move_to_workspace(&[0, 1], "ziel"), 2);
        assert!(session.nodes().is_empty());
        assert!(session.edges().is_empty());
        // Je Zettel eine Mutation, in Eingabereihenfolge.
        assert_eq!(session.pending().len(), 2);
        assert!(matches!(
            session.pending()[0],
            Mutation::MoveObjectToWorkspace { ref object, ref to_workspace, .. }
                if object == "a" && to_workspace == "ziel"
        ));
        assert!(matches!(
            session.pending()[1],
            Mutation::MoveObjectToWorkspace { ref object, ref to_workspace, .. }
                if object == "b" && to_workspace == "ziel"
        ));
    }

    #[test]
    fn move_to_workspace_undo_holt_beide_zettel_und_die_kante_zurueck() {
        let mut session = umzug_session();
        assert_eq!(session.move_to_workspace(&[0, 1], "ziel"), 2);
        // LIFO: erst der zuletzt verschobene Zettel, dann der erste.
        assert!(session.undo().is_some());
        assert_eq!(session.nodes().len(), 1);
        assert_eq!(session.node(0).unwrap().node.id, "b");
        assert!(session.undo().is_some());
        assert_eq!(session.nodes().len(), 2);
        assert_eq!(session.node(0).unwrap().node.id, "a");
        // Die Kante kehrt mit dem ersten Zettel zurueck (beide Enden wieder da).
        assert_eq!(session.edges().len(), 1);
    }

    #[test]
    fn move_to_workspace_uebergeht_unbekannte_raenge_leerlauf_und_leere_auswahl() {
        let mut session = umzug_session();
        // Leere Auswahl und unbekannter Rang aendern nichts.
        assert_eq!(session.move_to_workspace(&[], "ziel"), 0);
        assert_eq!(session.move_to_workspace(&[7], "ziel"), 0);
        // Eigener Raum ist Leerlauf.
        assert_eq!(session.move_to_workspace(&[0, 1], "ws"), 0);
        assert_eq!(session.move_to_workspace(&[0], ""), 0);
        assert!(session.pending().is_empty());
        assert_eq!(session.nodes().len(), 2);
        // Gemischt: nur der gueltige Rang wandert.
        assert_eq!(session.move_to_workspace(&[0, 9], "ziel"), 1);
        assert_eq!(session.nodes().len(), 1);
        assert_eq!(session.pending().len(), 1);
    }

    /// Zwei Nodes und eine gesetzte Kamera — Grundlage der Bookmark-Tests
    /// (die Auswahl braucht aufloesbare IDs).
    fn bookmark_session() -> CanvasSession {
        let view = CanvasView {
            view_id: "v".to_string(),
            workspace: "ws".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::from_pose(100.0, 200.0, 1.5),
            nodes: vec![
                test_node("a", NodeKind::note()),
                test_node("b", NodeKind::note()),
            ],
            edges: vec![],
        };
        CanvasSession::from_view(view, Viewport::new(1600.0, 1000.0))
    }

    #[test]
    fn bookmark_roundtrip_merkt_pose_und_auswahl() {
        let mut session = bookmark_session();
        // Slot 5 setzen: Pose (x/y/z) und die Auswahl-IDs landen im Slot.
        let pose = session
            .save_bookmark(5, &["a".to_string(), "b".to_string()])
            .expect("Slot 5 ist gueltig");
        assert_eq!(pose.get("x").and_then(|v| v.as_f64()), Some(100.0));
        assert_eq!(pose.get("y").and_then(|v| v.as_f64()), Some(200.0));
        assert_eq!(pose.get("z").and_then(|v| v.as_f64()), Some(1.5));
        assert_eq!(
            pose.get("selection"),
            Some(&serde_json::json!(["a", "b"])),
            "Auswahl liegt als ID-Liste im Slot"
        );
        assert_eq!(
            session.config().get("bookmark_5"),
            Some(&pose),
            "Slot liegt in views.config (kein eigenes Schema)"
        );
        // Wegfliegen: Kamera und Blick aendern sich.
        session.center_on(Point::new(-40.0, 30.0));
        session.set_zoom(0.5);
        let (camera, ranks) = session.restore_bookmark(5).expect("Slot 5 ist gesetzt");
        assert_eq!(camera, Camera::from_pose(100.0, 200.0, 1.5));
        assert_eq!(
            session.camera(),
            camera,
            "die Kamera der Sitzung folgt dem Slot"
        );
        assert_eq!(ranks, vec![0, 1], "Auswahl ueber Zeichenraenge aufgeloest");
    }

    #[test]
    fn bookmark_leerer_slot_ist_fehler_und_laesst_sitzung_stehen() {
        let mut session = bookmark_session();
        let before = session.camera();
        // Slot 9 ist nie gesetzt worden: sprechender Fehler, keine Panik.
        let err = session.restore_bookmark(9).expect_err("Slot 9 ist leer");
        assert!(matches!(err, CoreError::InvalidMutation(_)), "{err:?}");
        assert!(err.to_string().contains("Bookmark 9 leer"), "{err}");
        assert_eq!(session.camera(), before, "leerer Slot aendert nichts");
        // Eine kaputte Pose (kein x/y) ist ebenfalls ein Fehler, kein Raten.
        session.config["bookmark_1"] = serde_json::json!({ "z": 1.0 });
        let err = session.restore_bookmark(1).expect_err("Pose ohne x/y");
        assert!(matches!(err, CoreError::InvalidMutation(_)), "{err:?}");
        assert_eq!(session.camera(), before);
        // Slots ausserhalb 1-9 kann man weder setzen noch anspringen.
        assert!(session.save_bookmark(0, &[]).is_none());
        assert!(session.save_bookmark(10, &[]).is_none());
        assert!(session.restore_bookmark(0).is_err());
        assert_eq!(session.camera(), before);
    }

    #[test]
    fn bookmark_selection_ueberlebt_unbekannte_ids_fallen_weg() {
        let mut session = bookmark_session();
        // Die zweite ID gibt es in dieser View nicht.
        session
            .save_bookmark(2, &["b".to_string(), "gibts-nicht".to_string()])
            .expect("Slot 2 ist gueltig");
        let (_, ranks) = session.restore_bookmark(2).expect("Slot 2 ist gesetzt");
        assert_eq!(
            ranks,
            vec![1],
            "nur die aufloesbare ID wird zum Rang — keine erfundenen Raenge"
        );
        // Ohne Auswahl traegt der Slot keinen `selection`-Schluessel.
        let pose = session.save_bookmark(3, &[]).expect("Slot 3 ist gueltig");
        assert!(pose.get("selection").is_none());
        assert!(
            session
                .restore_bookmark(3)
                .expect("Slot 3 ist gesetzt")
                .1
                .is_empty()
        );
    }

    #[test]
    fn redo_macht_undo_rueckgaengig() {
        let mut session = test_session();
        assert!(session.move_node(0, Point::new(100.0, 200.0)));
        let nach_move = session.node(0).unwrap().placement;
        let inverse = session.undo().expect("undo liefert Gegen-Mutationen");
        assert!(matches!(
            inverse.as_slice(),
            [Mutation::MoveObject { x, y, .. }] if *x == 0.0 && *y == 0.0
        ));
        let forward = session.redo().expect("redo stellt den Move wieder her");
        assert!(matches!(
            forward.as_slice(),
            [Mutation::MoveObject { x, y, .. }] if *x == 100.0 && *y == 200.0
        ));
        let node = session.node(0).unwrap();
        assert_eq!(node.placement.x, nach_move.x);
        assert_eq!(node.placement.y, nach_move.y);
        assert_eq!(node.rect.x, 100.0);
        assert_eq!(node.rect.y, 200.0);
        assert!(
            session.redo().is_none(),
            "nach dem Redo ist der Redo-Stapel leer"
        );
    }

    #[test]
    fn neues_kommando_verwirft_redo() {
        let mut session = test_session();
        assert!(session.move_node(0, Point::new(10.0, 20.0)));
        assert!(session.undo().is_some());
        // Anderes Kommando: neue Position, leert die Vorwaerts-Historie.
        assert!(session.move_node(0, Point::new(30.0, 40.0)));
        assert!(
            session.redo().is_none(),
            "neues Kommando verwirft den Redo-Stapel"
        );
        let node = session.node(0).unwrap();
        assert_eq!(node.placement.x, 30.0);
        assert_eq!(node.placement.y, 40.0);
    }

    #[test]
    fn undo_redo_undo_ist_stabil() {
        let mut session = test_session();
        assert!(session.move_node(0, Point::new(50.0, 60.0)));
        let erste_inverse = session.undo().expect("erstes undo");
        let erste_redo = session.redo().expect("erstes redo");
        assert!(matches!(
            erste_redo.as_slice(),
            [Mutation::MoveObject { x, y, .. }] if *x == 50.0 && *y == 60.0
        ));
        let zweite_inverse = session.undo().expect("zweites undo");
        assert_eq!(
            erste_inverse, zweite_inverse,
            "undo nach redo liefert denselben Schritt"
        );
        assert_eq!(session.node(0).unwrap().placement.x, 0.0);
        assert_eq!(session.node(0).unwrap().placement.y, 0.0);
        let zweite_redo = session.redo().expect("zweites redo");
        assert_eq!(erste_redo, zweite_redo);
        assert_eq!(session.node(0).unwrap().placement.x, 50.0);
        assert_eq!(session.node(0).unwrap().placement.y, 60.0);
    }

    #[test]
    fn redo_ohne_undo_ist_leer() {
        let mut session = test_session();
        assert!(
            session.redo().is_none(),
            "frische Sitzung hat keinen Redo-Schritt"
        );
    }
}
