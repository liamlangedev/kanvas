//! Kern der thoughtloom-Rust-Oberflaeche: Store-Zugriff (lesend und schreibend),
//! Datenmodelle, Workspace-/Canvas-Snapshots, Kamera, Spatial-Grid-Index und
//! die mutable Canvas-Sitzung.
//!
//! **Keine UI-Abhaengigkeit.** Das Crate kennt kein Toolkit; es liefert
//! Werte und Raenge, keine Widgets/Objekte pro Node.
//!
//! # Kompatibilitaet
//!
//! * Das SQLite-Schema (`.thoughtloom-data/store.sqlite3`) bleibt unveraendert:
//!   [`Database`] oeffnet **nur lesend** (`PRAGMA query_only=1`), der
//!   [`StoreWriter`] schreibt in denselben Schema-v6-Store (WAL) — ohne
//!   Migration.
//! * Der Kern spricht selbst kein Socket-Protokoll; Persistenz laeuft ueber
//!   [`Mutation`] und [`StoreWriter::apply`].
//!
//! # Einstieg
//!
//! ```no_run
//! use thoughtloom_core::{CanvasSession, Database, Point, StoreWriter, Viewport};
//!
//! let db = Database::open(".thoughtloom-data/store.sqlite3")?;   // read-only
//! let snap = db.snapshot("main")?;                            // ganzer Raum
//! println!("{} Objekte, {} Kanten", snap.nodes.len(), snap.edges.len());
//!
//! let mut session = CanvasSession::from_view(
//!     db.canvas_view("main")?,
//!     Viewport::new(1920.0, 1080.0),
//! );
//! let sichtbar = session.visible_nodes(600.0);                // Frustum + Marge
//! println!("{} von {} Nodes sichtbar", sichtbar.len(), session.nodes().len());
//!
//! session.pan_pixels(12.0, -4.0);
//! session.wheel(Point::new(960.0, 540.0), 120.0);
//! if let Some(rank) = session.hit_test(Point::new(960.0, 540.0)) {
//!     let pos = session.node(rank).map(|n| n.rect.center()).unwrap();
//!     session.move_node(rank, Point::new(pos.x, pos.y));
//! }
//! session.record_pose();                                      // last_pose
//!
//! let auftraege = session.take_pending();                     // Writer schreibt
//! let mut writer = StoreWriter::open(".thoughtloom-data/store.sqlite3")?;
//! let report = writer.apply(&auftraege)?;                     // eine Transaktion
//! println!("{} Mutationen, {} Events", report.applied, report.event_ids.len());
//! session.reload(&db)?;                                       // Store-Stand
//! # Ok::<(), thoughtloom_core::CoreError>(())
//! ```
//!
//! # Datenkonventionen
//!
//! * `placements.x`/`y` ist die **obere linke Ecke** der Box, nicht der
//!   Mittelpunkt.
//! * Node-Reihenfolge = DB-Reihenfolge (`placements.ord`, danach
//!   Einfuege-Reihenfolge) = Zeichenreihenfolge; spaeter gezeichnet = oben.
//! * Zoom ist auf `[0.09, 2.5]` geklemmt; `views.config.last_pose` ist die
//!   persistierte Kamera.
//! * Unbekannte Rollen werden zu [`Role::Statement`]; der Rohwert bleibt in
//!   [`Node::role_attr`] erhalten.
//!
//! # Zielbild
//!
//! RAM ist keine Zielgroesse: Snapshots, Attribute und der Spatial-Grid-Index
//! liegen vollstaendig im Speicher (10^4+ Objekte), damit der heisse Pfad
//! (Pan/Zoom, Frustum, Hit-Test) ohne DB-Zugriff auskommt und die CPU- bzw.
//! Akku-Last sinkt.

pub mod commands;
pub mod db;
pub mod error;
pub mod grid;
pub mod kernel;
pub mod model;
pub mod search;
pub mod workflow;
pub mod workflow_persistence;
pub mod workspace_io;
pub mod writer;

pub use commands::CanvasSession;
pub use db::{camera_from_config, match_expression, Database, CANVAS_VIEW_NAME, DEFAULT_DB_REL_PATH};
pub use error::{CoreError, Result};
pub use grid::{GridEntry, SpatialGrid, DEFAULT_CELL_SIZE};
pub use kernel::{OperatorContext, OperatorMeta, OperatorRegistry, Profile, ProfileManager, Settings};
pub use model::{
    now_iso, resolve_rect, resolve_size, Camera, CanvasNode, CanvasView, Edge, Mutation, Node,
    NodeKind, ObjectId, Placement, Point, Rect, RelationId, Role, SearchHit, ViewInfo, Viewport,
    Workspace, WorkspaceSnapshot, IMAGE_H_DEFAULT, IMAGE_W_DEFAULT, NOTE_H_DEFAULT, NOTE_W_DEFAULT,
    NOTE_W_MAX, NOTE_W_MIN,
};
pub use search::{bound_hits, first_rank_for_hits, is_empty_query, ranks_for_hits, DEFAULT_SEARCH_LIMIT};
pub use writer::{ApplyReport, StoreWriter, SCHEMA_VERSION};
pub use workflow::{RelateRequest, SpawnRequest, WorkflowContext, WorkflowEngine, WorkflowEvent};
pub use workflow_persistence::{WorkflowItem, WorkflowPersistence, sidecar_path as workflow_sidecar_path};
pub use workspace_io::{
    export_from_json, export_to_json, export_workspace, import_workspace, AttributeRow, IdMap,
    ImportReport, ObjectRow, PlacementRow, RelationRoleRow, RelationRow, SequenceRow, ViewEdgeRow,
    ViewRow, WorkspaceExport, EXPORT_SCHEMA_VERSION,
};

/// Laedt die Canvas-View eines Raums aus dem Standard-Store im aktuellen
/// Arbeitsverzeichnis (`.thoughtloom-data/store.sqlite3`).
pub fn load_canvas_view(workspace: &str) -> Result<CanvasView> {
    Database::open_default()?.canvas_view(workspace)
}

/// Laedt die Canvas-View eines Raums aus einem expliziten Store-Pfad.
pub fn load_canvas_view_from(path: impl AsRef<std::path::Path>, workspace: &str) -> Result<CanvasView> {
    Database::open(path)?.canvas_view(workspace)
}

/// Laedt den vollstaendigen Raum aus dem Standard-Store.
pub fn load_snapshot(workspace: &str) -> Result<WorkspaceSnapshot> {
    Database::open_default()?.snapshot(workspace)
}

/// Laedt den vollstaendigen Raum aus einem expliziten Store-Pfad.
pub fn load_snapshot_from(
    path: impl AsRef<std::path::Path>,
    workspace: &str,
) -> Result<WorkspaceSnapshot> {
    Database::open(path)?.snapshot(workspace)
}

/// Oeffnet den Standard-Store und baut direkt eine Canvas-Sitzung.
pub fn load_session(workspace: &str, viewport: Viewport) -> Result<CanvasSession> {
    CanvasSession::open(&Database::open_default()?, workspace, viewport)
}
