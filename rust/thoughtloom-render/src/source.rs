//! Woher die Szene kommt: echter Store (`thoughtloom-core`) oder synthetisch.
//!
//! # Anschluss an thoughtloom-core
//!
//! * Standard ist der echte Store (`DEFAULT_DB_REL_PATH` bzw. `--store`).
//!   Aus `Database::canvas_view` kommt die `CanvasView` — die zeichenfertige
//!   Projektion mit Platzierungen in Zeichenreihenfolge. Aus
//!   `Database::workspace` kommt der Raumname fuer den Fenstertitel.
//! * `--overview` nimmt stattdessen `Database::snapshot`: den ganzen Raum
//!   (`WorkspaceSnapshot`) inklusive Objekten ohne Platzierung.
//! * `--synthetic` erzeugt eine Szene ohne Store — die einzige Stelle, an der
//!   die synthetischen Daten ins Spiel kommen. Ein Store-Fehler schaltet
//!   **nicht** still auf synthetisch um, sondern bricht ab.
//! * Zurueckgeschrieben wird beim Beenden: [`Provenance::camera_mutation`]
//!   liefert die Kamerapose als `thoughtloom_core::Mutation`, und
//!   [`Provenance::commit`] schreibt sie zusammen mit den Mutationen der
//!   [`thoughtloom_core::CanvasSession`] (`MoveObject`/`SetContent`/`SpawnObject`)
//!   in **einer** Transaktion ueber `thoughtloom_core::StoreWriter` in den echten
//!   Store. Synthetische Szenen bleiben rein lokal: dort wird kein Writer
//!   geoeffnet.
//!
//! # Zusammenspiel
//!
//! [`crate::scene::Scene`] bleibt das lokale, sichtbare Modell (Nodes, Gitter,
//! Kamera); `thoughtloom_core::CanvasSession` laeuft mit denselben Raengen daneben
//! und sammelt die Aenderungen als typisierte Mutationen. Beim Beenden nimmt
//! [`Provenance::commit`] den Puffer entgegen und persistiert ihn.

use std::path::{Path, PathBuf};

use thoughtloom_core::{
    ApplyReport, Camera, CanvasView, CoreError, Database, Mutation, StoreWriter,
    WorkspaceSnapshot, DEFAULT_DB_REL_PATH,
};

use crate::scene::Scene;

/// Eine geladene Quelle, bevor die GPU-Instanzen daraus gebaut sind.
pub enum Source {
    /// Canvas-Projektion eines Raums aus dem echten Store.
    Store(StoreSource),
    /// Ganzer Raum aus `WorkspaceSnapshot` (inkl. Objekten ohne Placement).
    Overview(OverviewSource),
    /// Synthetische Szene ohne Store.
    Synthetic(SyntheticSource),
}

pub struct StoreSource {
    /// Konkreter Storepfad (wie uebergeben bzw. `DEFAULT_DB_REL_PATH`) — der
    /// Writer oeffnet denselben Store beim Beenden schreibend.
    pub path: PathBuf,
    pub workspace: String,
    pub room: String,
    pub view: CanvasView,
}

pub struct OverviewSource {
    pub db: Database,
    /// Konkreter Storepfad (wie uebergeben bzw. `DEFAULT_DB_REL_PATH`).
    pub path: PathBuf,
    pub workspace: String,
    pub room: String,
    pub snapshot: WorkspaceSnapshot,
}

pub struct SyntheticSource {
    pub count: usize,
}

/// Herkunft der geladenen Szene — bestimmt, was beim Beenden an den Host geht.
pub enum Provenance {
    /// Echter Store: die Kamerapose ist eine Host-Mutation, und Kamera plus
    /// Pending-Mutationen gehen beim Beenden ueber den [`StoreWriter`] an
    /// `path`.
    Store {
        /// Konkreter Storepfad, relativ wie uebergeben bzw.
        /// [`DEFAULT_DB_REL_PATH`].
        path: PathBuf,
        workspace: String,
        view_id: Option<String>,
    },
    /// Synthetische Szene: es gibt nichts zu persistieren.
    Synthetic { count: usize },
}

impl Source {
    /// Oeffnet den Store (Standardpfad oder `path`) und laedt die
    /// Canvas-View eines Raums.
    pub fn open_store(path: Option<&Path>, workspace: &str) -> Result<Source, CoreError> {
        let path = store_path(path);
        let db = open_db(&path)?;
        let room = db.workspace(workspace)?.name;
        let view = db.canvas_view(workspace)?;
        Ok(Source::Store(StoreSource {
            path,
            workspace: workspace.to_string(),
            room,
            view,
        }))
    }

    /// Oeffnet den Store und laedt den vollstaendigen Raum als Snapshot.
    pub fn open_overview(path: Option<&Path>, workspace: &str) -> Result<Source, CoreError> {
        let path = store_path(path);
        let db = open_db(&path)?;
        let snapshot = db.snapshot(workspace)?;
        let room = snapshot.name.clone();
        Ok(Source::Overview(OverviewSource {
            db,
            path,
            workspace: workspace.to_string(),
            room,
            snapshot,
        }))
    }

    /// Synthetische Szene mit `count` Nodes.
    pub fn synthetic(count: usize) -> Source {
        Source::Synthetic(SyntheticSource { count })
    }

    /// Kurzbeschreibung fuer Fenstertitel und Startmeldung.
    pub fn label(&self) -> String {
        match self {
            Source::Store(s) => format!(
                "{} · Raum {} · View {} · {} Nodes",
                s.room,
                s.workspace,
                s.view.name,
                s.view.nodes.len()
            ),
            Source::Overview(s) => format!(
                "{} · Raum {} · Snapshot · {} Objekte",
                s.room,
                s.workspace,
                s.snapshot.nodes.len()
            ),
            Source::Synthetic(s) => format!("synthetisch · {} Nodes", s.count),
        }
    }

    /// Baut die GPU-Szene und behaelt die Herkunft fuer den Host-Anschluss.
    ///
    /// `target_is_srgb` kommt vom Surface-Format des Renderers.
    pub fn into_scene(self, target_is_srgb: bool) -> Result<(Scene, Provenance), CoreError> {
        match self {
            Source::Store(s) => {
                let mut scene = Scene::from_canvas_view(&s.view, target_is_srgb);
                // Bilder liegen neben dem Store (`store.parent/media/...`).
                scene.set_media_root(crate::media::media_root(&s.path));
                let provenance = Provenance::Store {
                    path: s.path,
                    workspace: s.workspace,
                    view_id: Some(s.view.view_id),
                };
                Ok((scene, provenance))
            }
            Source::Overview(s) => {
                let mut scene = Scene::from_snapshot(&s.db, &s.snapshot, target_is_srgb)?;
                scene.set_media_root(crate::media::media_root(&s.path));
                let provenance = Provenance::Store {
                    path: s.path,
                    workspace: s.workspace,
                    view_id: s.snapshot.canvas_view_id,
                };
                Ok((scene, provenance))
            }
            Source::Synthetic(s) => Ok((
                Scene::synthetic(s.count, target_is_srgb),
                Provenance::Synthetic { count: s.count },
            )),
        }
    }
}

impl Provenance {
    /// Die Kamerapose als Mutationsauftrag an den Host.
    ///
    /// `None` bei synthetischen Szenen und bei einem Raum ohne Canvas-View —
    /// dann gibt es keine View, deren `last_pose` zu schreiben waere.
    pub fn camera_mutation(&self, camera: Camera) -> Option<Mutation> {
        match self {
            Provenance::Store { view_id, .. } => view_id.as_ref().map(|view| Mutation::SetCameraPose {
                view: view.clone(),
                camera,
            }),
            Provenance::Synthetic { .. } => None,
        }
    }

    /// Konkreter Storepfad — `None` bei synthetischen Szenen.
    pub fn store_path(&self) -> Option<&Path> {
        match self {
            Provenance::Store { path, .. } => Some(path.as_path()),
            Provenance::Synthetic { .. } => None,
        }
    }

    /// Schreibt `batch` ueber einen eigenen [`StoreWriter`] in den echten
    /// Store — **eine** Transaktion fuer alle Mutationen (Kamera zuerst, dann
    /// die Move/Text/Spawn-Auftraege der Sitzung; ein Fehler rollt alles
    /// zurueck).
    ///
    /// `None` heisst: synthetische Szene, es gibt keinen Store — es wird auch
    /// kein Writer geoeffnet. Bei leerem Batch wird ebenfalls kein Writer
    /// geoeffnet, aber ein leerer [`ApplyReport`] gemeldet.
    pub fn commit(&self, batch: &[Mutation]) -> Option<Result<ApplyReport, CoreError>> {
        let path = self.store_path()?;
        if batch.is_empty() {
            return Some(Ok(ApplyReport::default()));
        }
        let mut writer = match StoreWriter::open(path) {
            Ok(writer) => writer,
            Err(err) => return Some(Err(err)),
        };
        Some(writer.apply(batch))
    }

    /// Kurzbeschreibung fuer die Startmeldung.
    pub fn describe(&self) -> String {
        match self {
            Provenance::Store { path, workspace, .. } => format!(
                "Store-Raum {workspace} ({}): Lesen aktiv, Commit beim Beenden aktiv",
                path.display()
            ),
            Provenance::Synthetic { count } => format!("synthetische Szene, {count} Nodes"),
        }
    }
}

/// Der konkrete Storepfad: wie uebergeben, sonst [`DEFAULT_DB_REL_PATH`]
/// (relativ zum Arbeitsverzeichnis, wie `Database::open_default`).
fn store_path(path: Option<&Path>) -> PathBuf {
    match path {
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(DEFAULT_DB_REL_PATH),
    }
}

/// Oeffnet den Store am konkreten Pfad **lesend** ([`Database`] bleibt
/// `query_only`); schreibend kommt beim Beenden der [`StoreWriter`] dazu.
fn open_db(path: &Path) -> Result<Database, CoreError> {
    Database::open(path)
}
