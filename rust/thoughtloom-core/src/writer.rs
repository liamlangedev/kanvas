//! Schreibende Seite des Workbench-Stores: [`StoreWriter`].
//!
//! [`crate::Database`] bleibt strikt lesend (`PRAGMA query_only=1`); der
//! Writer ist ein **eigener** Typ mit eigener Verbindung und oeffnet denselben
//! Schema-v6-Store schreibend. Beide koennen parallel auf der Datei arbeiten
//! (WAL): Leser blockieren den Schreiber nicht.
//!
//! # Vertrag
//!
//! * Kein DDL, keine Migration: der Writer verlangt einen **vorhandenen**
//!   Schema-v6-Store (`PRAGMA user_version=6`, Tabellen inkl. `search_fts`).
//! * Pro Verbindung: `foreign_keys=ON`, `busy_timeout=5000`,
//!   `synchronous=NORMAL`, `journal_mode=WAL`.
//! * [`StoreWriter::apply`] ist **atomar**: alle Mutationen eines Batches
//!   laufen in einer Transaktion; jeder Fehler rollt den ganzen Batch zurueck
//!   (dann wird nichts geschrieben, auch kein Event).
//!
//! # Zuordnung der Mutationen
//!
//! | [`Mutation`] | Store-Operation | Wirkung | Events |
//! |---|---|---|---|
//! | `MoveObject` | Platzierung setzen | `placements.x/y` (Update, sonst Insert) | `placement.set` |
//! | `SetContent` | Inhalt aktualisieren | `objects.content`/`updated` + FTS | `object.update` |
//! | `SpawnObject` | Objekt anlegen und platzieren | `objects`, `attributes`, `placements`, FTS | `object.create`, `placement.set` |
//! | `SetCameraPose` | Pose in der View-Config ablegen | `views.config` | `view.config` |
//! | `DeletePlacement` | Platzierung entfernen | `placements`-Zeile raus (Objekt/Zeile egal) | `placement.remove` |
//! | `TombstoneObject` | Objekt verwerfen | `objects.deleted=1`, FTS raus, Kaskade `cascaded=1` | `object.delete` |
//! | `RestoreObject` | Objekt wiederherstellen | `objects.deleted=0`, FTS rein, nur Kaskaden zurueck | `object.restore` |
//! | `SpawnRelation` | Relation anlegen | `relations`-Zeile mit vorgegebener ID (Tombstone wird wiederbelebt) | `relation.create` |
//! | `DeleteRelation` | Relation verwerfen | `relations.deleted=1, cascaded=0` | `relation.delete` |
//! | `SetRole` | Rolle setzen | `attributes` (`role`, `text`) als Upsert | `attribute.set` |
//! | `MoveObjectToWorkspace` | Raum-Umzug | `objects.workspace` + FTS + Placement in die Ziel-View, mitwandernde Kanten | `object.move` |
//!
//! Fehlerfaelle sind explizit ([`CoreError`]): unbekannte View/Objekt/Raum/
//! Relation, doppelte Spawn- oder Relations-ID, fehlende Objekt-Referenz einer
//! Platzierung (`MoveObject`), bereits verworfene Objekte/Relationen, lebende
//! Kante zwischen demselben Zettelpaar und unbrauchbare Mutationswerte.
//! `DeletePlacement` ist dagegen wie `Store.unplace` ein reines DELETE ohne
//! Objekt-Pruefung (nur die View muss existieren) — der Verwerf-Griff faehrt
//! `[TombstoneObject, DeletePlacement]` in einem Batch. Ein Tombstone derselben
//! Relations-ID ist ebenfalls **kein** Fehler: `SpawnRelation` belebt ihn
//! wieder (der dokumentierte Rueckweg von `DeleteRelation`, siehe
//! [`crate::commands::UndoEntry::RelationDeleted`]).
//!
//! Alle Arme laufen in **Batch-Reihenfolge** gegen den laufenden
//! Transaktionszustand (kein Vorab-Check gegen den Anfangsstand): der
//! Rueckweg `[RestoreObject, MoveObject]` funktioniert, weil das Objekt nach
//! dem Restore wieder `deleted=0` traegt.
//!
//! # Undo
//!
//! [`ApplyReport::event_ids`] nennt die geschriebenen `events.id` in
//! Schreibreihenfolge — mehr braucht eine spaetere Undo-Schicht nicht, um die
//! betroffenen Objekte wiederzufinden. Der Writer invertiert selbst nichts und
//! haelt keinen Verlauf.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde_json::{json, Value as Json};

use crate::db::{parse_config, DEFAULT_DB_REL_PATH};
use crate::error::{CoreError, Result};
use crate::model::{now_iso, Camera, Mutation, NodeKind, ObjectId, RelationId, Role};

/// Schema-Version, die der Writer erwartet.
pub const SCHEMA_VERSION: i64 = 6;

/// Tabellen, die ein Schema-v6-Store fuer schreibende Zuege haben muss
/// (`search_fts` ist eine FTS5-Virtual-Table und steht als `table` in
/// `sqlite_master`).
const REQUIRED_TABLES: [&str; 8] = [
    "workspaces",
    "objects",
    "attributes",
    "placements",
    "views",
    "relations",
    "events",
    "search_fts",
];

/// Ein schreibend geoeffneter Store.
///
/// Typischer Ablauf:
///
/// ```no_run
/// use thoughtloom_core::{CanvasSession, Database, StoreWriter, Viewport};
///
/// let db = Database::open_default()?;                      // read-only
/// let mut session = CanvasSession::open(&db, "main", Viewport::new(1920.0, 1080.0))?;
/// // ... Bedienung fuellt session.pending() ...
///
/// let auftraege = session.take_pending();
/// let mut writer = StoreWriter::open_default()?;           // schreibend
/// let report = writer.apply(&auftraege)?;                  // eine Transaktion
/// println!("{} Mutationen, {} Events", report.applied, report.event_ids.len());
/// session.reload(&db)?;                                    // Store-Stand
/// # Ok::<(), thoughtloom_core::CoreError>(())
/// ```
pub struct StoreWriter {
    conn: Connection,
    path: PathBuf,
}

impl std::fmt::Debug for StoreWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreWriter")
            .field("path", &self.path)
            .field("read_only", &false)
            .finish()
    }
}

/// Ergebnis eines [`StoreWriter::apply`]-Laufs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// Anzahl der angewandten Mutationen (= Laenge des Batches).
    pub applied: usize,
    /// `events.id` aller geschriebenen Events in Schreibreihenfolge.
    pub event_ids: Vec<i64>,
}

impl StoreWriter {
    /// Oeffnet den Store unter `path` schreibend (ohne `CREATE`: einen
    /// vorhandenen Store, keinen neuen).
    ///
    /// Fehlt die Datei, kommt [`CoreError::StoreNotFound`]; ist sie kein
    /// Schema-v6-Store, [`CoreError::Schema`].
    pub fn open(path: impl AsRef<Path>) -> Result<StoreWriter> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            return Err(CoreError::StoreNotFound(path));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI;
        let conn = Connection::open_with_flags(&path, flags)?;
        // Verbindungs-PRAGMAs setzen; kein Schema-Eingriff.
        conn.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA busy_timeout=5000;
             PRAGMA synchronous=NORMAL;",
        )?;
        let writer = StoreWriter { conn, path };
        writer.require_schema()?;
        // WAL erst nach der Schemapruefung: keine Schreibzugriffe auf eine
        // Datei, die gar kein Store ist.
        writer.conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        Ok(writer)
    }

    /// Oeffnet den Store am Standardpfad im **aktuellen Arbeitsverzeichnis**
    /// (`.thoughtloom-data/store.sqlite3`) schreibend.
    pub fn open_default() -> Result<StoreWriter> {
        StoreWriter::open(DEFAULT_DB_REL_PATH)
    }

    /// Der geoeffnete Pfad.
    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    /// Roh-Verbindung fuer crate-interne Schreiber (z. B. [`crate::workspace_io`]).
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Schreibende Roh-Verbindung fuer crate-interne Schreiber.
    pub(crate) fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// `PRAGMA user_version` des Stores — die Schema-Version.
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", params![], |row| row.get::<_, i64>(0))?)
    }

    fn require_schema(&self) -> Result<()> {
        let version = self.schema_version()?;
        if version != SCHEMA_VERSION {
            return Err(CoreError::Schema(format!(
                "{} hat Schema-Version {version}, erwartet wird {SCHEMA_VERSION}",
                self.path.display()
            )));
        }
        for table in REQUIRED_TABLES {
            let found: Option<i64> = self
                .conn
                .query_row(
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |row| row.get(0),
                )
                .map(Some)
                .or_else(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(other),
                })?;
            if found.is_none() {
                return Err(CoreError::Schema(format!(
                    "Tabelle '{table}' fehlt in {}",
                    self.path.display()
                )));
            }
        }
        Ok(())
    }

    /// Schreibt einen Batch von Mutationen in **einer** Transaktion.
    ///
    /// Die Transaktion ist `IMMEDIATE`: die Schreibsperre wird schon beim
    /// `BEGIN` genommen, damit der `busy_timeout` auch greift, wenn ein
    /// zweiter Schreiber parallel arbeitet (ein spaeterer Lock-Upgrade liefe
    /// sonst ohne Wartezeit auf `SQLITE_BUSY`).
    ///
    /// Alle Mutationen werden vor dem Commit geprueft; der erste Fehler
    /// bricht ab und rollt den **ganzen** Batch zurueck (SQLite-
    /// Transaktionsatomicitaet). `&mut self`, weil die Transaktion exklusiv
    /// auf der Verbindung laeuft — ein Writer ist die eine schreibende Seite
    /// des Stores.
    pub fn apply(&mut self, mutations: &[Mutation]) -> Result<ApplyReport> {
        let mut report = ApplyReport::default();
        if mutations.is_empty() {
            return Ok(report);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for mutation in mutations {
            write_mutation(&tx, mutation, &mut report)?;
            report.applied += 1;
        }
        tx.commit()?;
        Ok(report)
    }

    /// Legt eine Notiz mit Rolle und Platzierung in der Canvas-View an
    /// (`kernel.spawn_node` / `Store.create_placed_object`, direkter Weg ohne
    /// [`Mutation`]).
    ///
    /// Eine Transaktion: `objects` + `attributes(role)` + FTS + `placements`
    /// in der Canvas-View des Raums (`canvas` bevorzugt, sonst die aelteste
    /// lebende View, wie [`crate::Database::canvas_view_id`]) plus Events
    /// `object.create` und `placement.set` in dieser Reihenfolge.
    /// Art ist immer `note`, Geometrie folgt dem Spawn-Standard (`w/h = 0`,
    /// `z/ord = 0`). Gibt die neue Objekt-ID zurueck (uuid4 wie im Store).
    ///
    /// Fehler: [`CoreError::UnknownWorkspace`] (Raum fehlt),
    /// [`CoreError::NoCanvasView`] (Raum ohne lebende View),
    /// [`CoreError::InvalidMutation`] (nicht-endliches `x`/`y`).
    pub fn spawn_node(
        &mut self,
        workspace: &str,
        content: &str,
        role: Role,
        x: f64,
        y: f64,
    ) -> Result<ObjectId> {
        check_finite("spawn_node", &[("x", x), ("y", y)])?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_workspace(&tx, workspace)?;
        let Some(view) = canvas_view_for_workspace(&tx, workspace)? else {
            return Err(CoreError::NoCanvasView(workspace.to_string()));
        };
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_iso();
        let mut report = ApplyReport::default();
        tx.execute(
            "INSERT INTO objects(id, workspace, kind, content, created, updated, deleted) \
             VALUES(?1, ?2, 'note', ?3, ?4, ?4, 0)",
            params![id, workspace, content, now],
        )?;
        tx.execute(
            "INSERT INTO attributes(object_id, key, value, type) VALUES(?1, 'role', ?2, 'text')",
            params![id, role.as_str()],
        )?;
        tx.execute(
            "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
            params![content, workspace, id],
        )?;
        event(&tx, workspace, "object.create", &json!({ "id": id }), &mut report)?;
        tx.execute(
            "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
             VALUES(?1, ?2, ?3, ?4, 0, 0, 0, 0, 0)",
            params![view, id, x, y],
        )?;
        event(
            &tx,
            workspace,
            "placement.set",
            &json!({ "view": view, "object": id }),
            &mut report,
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Legt eine Kante zwischen zwei lebenden Zetteln desselben Raums an
    /// (`Store.add_relation`, direkter Weg ohne [`Mutation`]).
    ///
    /// Eine Transaktion mit Event `relation.create`. Wie der
    /// [`Mutation::SpawnRelation`]-Arm verwirft auch dieser Weg ein Zettelpaar
    /// mit bereits lebender Kante (Richtung egal) mit
    /// [`CoreError::InvalidMutation`] statt das Praedikat umzustellen (dafuer
    /// gibt es keine Mutation). Gibt die neue Relations-ID zurueck (uuid4).
    pub fn spawn_relation(
        &mut self,
        workspace: &str,
        source: &str,
        target: &str,
        predicate: &str,
    ) -> Result<RelationId> {
        if source.trim().is_empty() || target.trim().is_empty() {
            return Err(CoreError::InvalidMutation(
                "spawn_relation: Quelle oder Ziel fehlt".to_string(),
            ));
        }
        if predicate.trim().is_empty() {
            return Err(CoreError::InvalidMutation(
                "spawn_relation ohne Praedikat".to_string(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_workspace(&tx, workspace)?;
        for endpoint in [source, target] {
            let Some((object_workspace, _kind)) = live_object(&tx, endpoint)? else {
                return Err(CoreError::UnknownObject(endpoint.to_string()));
            };
            require_same_workspace("spawn_relation", workspace, &object_workspace)?;
        }
        if let Some(existing) = live_relation_between(&tx, workspace, source, target)? {
            return Err(CoreError::InvalidMutation(format!(
                "spawn_relation: zwischen {source} und {target} lebt bereits Relation {existing}"
            )));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut report = ApplyReport::default();
        tx.execute(
            "INSERT INTO relations(id, workspace, source, predicate, target, \
             created, deleted, cascaded) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, 0)",
            params![id, workspace, source, predicate, target, now_iso()],
        )?;
        event(&tx, workspace, "relation.create", &json!({ "id": id }), &mut report)?;
        tx.commit()?;
        Ok(id)
    }

    /// Setzt den Volltext eines lebenden Zettels (`Store.update_object`,
    /// direkter Weg ohne [`Mutation`]).
    ///
    /// Eine Transaktion: `objects.content`/`updated` plus FTS-Refresh bei
    /// Notizen und Event `object.update`. Verworfene oder unbekannte Objekte
    /// melden [`CoreError::UnknownObject`].
    pub fn update_node_content(&mut self, object: &str, content: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((workspace, kind)) = live_object(&tx, object)? else {
            return Err(CoreError::UnknownObject(object.to_string()));
        };
        let mut report = ApplyReport::default();
        tx.execute(
            "UPDATE objects SET content=?1, updated=?2 WHERE id=?3",
            params![content, now_iso(), object],
        )?;
        if kind == NodeKind::NOTE {
            tx.execute("DELETE FROM search_fts WHERE object_id=?1", params![object])?;
            tx.execute(
                "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                params![content, workspace, object],
            )?;
        }
        event(&tx, &workspace, "object.update", &json!({ "id": object }), &mut report)?;
        tx.commit()?;
        Ok(())
    }

    /// Verwirft einen lebenden Zettel (`Store.delete_object`, direkter Weg ohne
    /// [`Mutation`]).
    ///
    /// Eine Transaktion: Tombstone (`deleted=1`), FTS raus, lebende Kanten mit
    /// `cascaded=1` kaskadieren, Event `object.delete`. Die Platzierung bleibt
    /// erhalten. Unbekannte Objekte melden
    /// [`CoreError::UnknownObject`], bereits verworfene
    /// [`CoreError::InvalidMutation`].
    pub fn delete_node(&mut self, object: &str) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((workspace, _kind)) = live_object(&tx, object)? else {
            return Err(if object_exists(&tx, object)? {
                CoreError::InvalidMutation(format!(
                    "delete_node: Objekt {object} ist bereits geloescht"
                ))
            } else {
                CoreError::UnknownObject(object.to_string())
            });
        };
        let mut report = ApplyReport::default();
        tx.execute(
            "UPDATE objects SET deleted=1, updated=?1 WHERE id=?2",
            params![now_iso(), object],
        )?;
        tx.execute("DELETE FROM search_fts WHERE object_id=?1", params![object])?;
        tx.execute(
            "UPDATE relations SET deleted=1, cascaded=1 \
             WHERE (source=?1 OR target=?1) AND deleted=0",
            params![object],
        )?;
        event(&tx, &workspace, "object.delete", &json!({ "id": object }), &mut report)?;
        tx.commit()?;
        Ok(())
    }

    /// Setzt die Platzierung eines lebenden Zettels in der Canvas-View seines
    /// Raums (`Store.place`, direkter Weg ohne [`Mutation`]).
    ///
    /// Die View wird wie bei [`StoreWriter::spawn_node`] aufgeloest (`canvas`
    /// bevorzugt, sonst die aelteste lebende View). Eine Transaktion:
    /// `placements`-Update, sonst Insert mit Defaults (`z/ord = 0`,
    /// `collapsed = 0`), plus Event `placement.set`.
    pub fn set_placement(
        &mut self,
        object: &str,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    ) -> Result<()> {
        check_finite("set_placement", &[("x", x), ("y", y), ("w", w), ("h", h)])?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((workspace, _kind)) = live_object(&tx, object)? else {
            return Err(CoreError::UnknownObject(object.to_string()));
        };
        let Some(view) = canvas_view_for_workspace(&tx, &workspace)? else {
            return Err(CoreError::NoCanvasView(workspace.clone()));
        };
        let mut report = ApplyReport::default();
        let changed = tx.execute(
            "UPDATE placements SET x=?1, y=?2, w=?3, h=?4 WHERE view_id=?5 AND object_id=?6",
            params![x, y, w, h, view, object],
        )?;
        if changed == 0 {
            tx.execute(
                "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, 0, 0)",
                params![view, object, x, y, w, h],
            )?;
        }
        event(
            &tx,
            &workspace,
            "placement.set",
            &json!({ "view": view, "object": object }),
            &mut report,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Setzt ein Attribut eines lebenden Objekts (`Store.set_attr`, direkter
    /// Weg ohne [`Mutation`]).
    ///
    /// Eine Transaktion mit Upsert (`ON CONFLICT`, damit die Zeile nicht
    /// kurzzeitig verschwindet) und Event `attribute.set`. Leere Schluessel
    /// melden [`CoreError::InvalidMutation`], verworfene oder unbekannte
    /// Objekte [`CoreError::UnknownObject`].
    pub fn set_attribute(&mut self, object: &str, key: &str, value: &str) -> Result<()> {
        if key.trim().is_empty() {
            return Err(CoreError::InvalidMutation(
                "set_attribute mit leerem Schluessel".to_string(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((workspace, _kind)) = live_object(&tx, object)? else {
            return Err(CoreError::UnknownObject(object.to_string()));
        };
        let mut report = ApplyReport::default();
        tx.execute(
            "INSERT INTO attributes(object_id, key, value, type) VALUES(?1, ?2, ?3, 'text') \
             ON CONFLICT(object_id, key) DO UPDATE SET value=excluded.value, type=excluded.type",
            params![object, key, value],
        )?;
        event(
            &tx,
            &workspace,
            "attribute.set",
            &json!({ "id": object, "key": key }),
            &mut report,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Legt eine View an (`Store.create_view`, direkter Weg ohne [`Mutation`]).
    ///
    /// Eine Transaktion mit Event `view.create`. Gibt die neue View-ID zurueck
    /// (uuid4 wie im Store). Die Config muss ein JSON-Objekt sein; der Raum
    /// muss existieren.
    pub fn create_view(
        &mut self,
        workspace: &str,
        name: &str,
        config: &Json,
    ) -> Result<String> {
        if name.trim().is_empty() {
            return Err(CoreError::InvalidMutation(
                "create_view ohne Namen".to_string(),
            ));
        }
        if !config.is_object() {
            return Err(CoreError::InvalidMutation(
                "create_view: config ist kein JSON-Objekt".to_string(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_workspace(&tx, workspace)?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut report = ApplyReport::default();
        tx.execute(
            "INSERT INTO views(id, workspace, name, config, created, deleted) \
             VALUES(?1, ?2, ?3, ?4, ?5, 0)",
            params![id, workspace, name, serde_json::to_string(config)?, now_iso()],
        )?;
        event(&tx, workspace, "view.create", &json!({ "id": id }), &mut report)?;
        tx.commit()?;
        Ok(id)
    }

    /// Ersetzt die Config einer lebenden View (`Store.update_view_config`,
    /// direkter Weg ohne [`Mutation`]).
    ///
    /// Eine Transaktion mit Event `view.update`. Unbekannte Views melden
    /// [`CoreError::UnknownView`], verworfene
    /// [`CoreError::InvalidMutation`], keine JSON-Objekte ebenfalls
    /// [`CoreError::InvalidMutation`].
    pub fn update_view_config(&mut self, view: &str, config: &Json) -> Result<()> {
        if !config.is_object() {
            return Err(CoreError::InvalidMutation(
                "update_view_config: config ist kein JSON-Objekt".to_string(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, i64)> = match tx.query_row(
            "SELECT workspace, deleted FROM views WHERE id=?1",
            params![view],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        ) {
            Ok(row) => Some(row),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(other) => return Err(CoreError::Sqlite(other)),
        };
        let Some((workspace, deleted)) = row else {
            return Err(CoreError::UnknownView(view.to_string()));
        };
        if deleted != 0 {
            return Err(CoreError::InvalidMutation(format!(
                "update_view_config: View {view} ist geloescht"
            )));
        }
        let mut report = ApplyReport::default();
        tx.execute(
            "UPDATE views SET config=?1 WHERE id=?2",
            params![serde_json::to_string(config)?, view],
        )?;
        event(&tx, &workspace, "view.update", &json!({ "id": view }), &mut report)?;
        tx.commit()?;
        Ok(())
    }

    /// Setzt **einen** Config-Schluessel einer lebenden View
    /// (`Store.view_config_set(view, key, value)`).
    ///
    /// Read-merge-write in einer Transaktion: fremde Config-Schluessel bleiben
    /// stehen, Event `view.config` mit `{"view": ..., "key": ...}`.
    /// `value = None` entfernt genau den Schluessel.
    /// Unbekannte Views melden [`CoreError::UnknownView`], eine Config, die
    /// kein JSON-Objekt ist, [`CoreError::InvalidMutation`].
    ///
    /// Der Schluesselraum bleibt offen (Schema unveraendert): auch die
    /// Bookmarks-Slots (`bookmark_1` … `bookmark_9`) sind nur
    /// Config-Schluessel.
    pub fn set_view_config_key(&mut self, view: &str, key: &str, value: Option<&Json>) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (workspace, mut config) = view_config(&tx, view)?;
        let Some(entry) = config.as_object_mut() else {
            return Err(CoreError::InvalidMutation(format!(
                "set_view_config_key: views.config von View {view} ist kein JSON-Objekt"
            )));
        };
        match value {
            Some(value) => {
                entry.insert(key.to_string(), value.clone());
            }
            None => {
                entry.remove(key);
            }
        }
        let mut report = ApplyReport::default();
        tx.execute(
            "UPDATE views SET config=?1 WHERE id=?2",
            params![serde_json::to_string(&config)?, view],
        )?;
        event(
            &tx,
            &workspace,
            "view.config",
            &json!({ "view": view, "key": key }),
            &mut report,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Schreibt die Kamerapose in `views.config.last_pose`
    /// (`Store.view_config_set(view, "last_pose", ...)`).
    ///
    /// Genau der Schluessel-Fall von [`StoreWriter::set_view_config_key`]:
    /// read-merge-write in einer Transaktion, fremde Config-Schluessel
    /// bleiben, Event `view.config` mit `{"view": ..., "key": "last_pose"}`.
    /// Unbrauchbare Posen (nicht-endlich, Zoom <= 0) melden
    /// [`CoreError::InvalidMutation`].
    pub fn set_view_camera(&mut self, view: &str, camera: Camera) -> Result<()> {
        check_camera(view, &camera)?;
        self.set_view_config_key(view, "last_pose", Some(&camera.to_pose()))
    }
}

/// Uebertraegt **eine** Mutation in die offene Transaktion (Event inklusive).
fn write_mutation(
    tx: &Transaction<'_>,
    mutation: &Mutation,
    report: &mut ApplyReport,
) -> Result<()> {
    match mutation {
        Mutation::MoveObject { view, object, x, y } => {
            check_finite("MoveObject", &[("x", *x), ("y", *y)])?;
            let workspace = view_workspace(tx, view)?;
            // Die Platzierung braucht ein lebendes Objekt als Referenz.
            let Some((object_workspace, _kind)) = live_object(tx, object)? else {
                return Err(CoreError::MissingPlacement {
                    view: view.clone(),
                    object: object.clone(),
                });
            };
            // Die Platzierung darf nicht auf ein Objekt eines anderen Raums
            // zeigen (der Store prueft das nicht; in der Projektion
            // waere die Node unsichtbar).
            require_same_workspace("MoveObject", &object_workspace, &workspace)?;
            let changed = tx.execute(
                "UPDATE placements SET x=?1, y=?2 WHERE view_id=?3 AND object_id=?4",
                params![x, y, view, object],
            )?;
            if changed == 0 {
                // Wie `Store.place` (`INSERT OR REPLACE`): eine fehlende
                // Platzierung entsteht hier; Masse/Ordnung bleiben Default.
                tx.execute(
                    "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
                     VALUES(?1, ?2, ?3, ?4, 0, 0, 0, 0, 0)",
                    params![view, object, x, y],
                )?;
            }
            event(
                tx,
                &workspace,
                "placement.set",
                &json!({ "view": view, "object": object }),
                report,
            )?;
        }
        Mutation::ResizeObject { view, object, w } => {
            check_finite("ResizeObject", &[("w", *w)])?;
            let workspace = view_workspace(tx, view)?;
            let Some((object_workspace, _kind)) = live_object(tx, object)? else {
                return Err(CoreError::MissingPlacement {
                    view: view.clone(),
                    object: object.clone(),
                });
            };
            require_same_workspace("ResizeObject", &object_workspace, &workspace)?;
            // Nur die Breite; x/y/h der Zeile bleiben unberuehrt. Ohne
            // Platzierung gibt es nichts zu verbreitern (anders als
            // MoveObject wird hier keine erfunden — x/y waeren geraten).
            let changed = tx.execute(
                "UPDATE placements SET w=?1 WHERE view_id=?2 AND object_id=?3",
                params![w, view, object],
            )?;
            if changed == 0 {
                return Err(CoreError::MissingPlacement {
                    view: view.clone(),
                    object: object.clone(),
                });
            }
            event(
                tx,
                &workspace,
                "placement.set",
                &json!({ "view": view, "object": object }),
                report,
            )?;
        }
        Mutation::SetContent {
            view,
            object,
            content,
        } => {
            let workspace = view_workspace(tx, view)?;
            let Some((object_workspace, kind)) = live_object(tx, object)? else {
                return Err(CoreError::UnknownObject(object.clone()));
            };
            require_same_workspace("SetContent", &object_workspace, &workspace)?;
            tx.execute(
                "UPDATE objects SET content=?1, updated=?2 WHERE id=?3",
                params![content, now_iso(), object],
            )?;
            // FTS-Zeilen gibt es nur fuer Notizen; ohne kind-Wechsel ist das
            // ein reines Refresh (wie `Store._fts_sync`).
            if kind == NodeKind::NOTE {
                tx.execute(
                    "DELETE FROM search_fts WHERE object_id=?1",
                    params![object],
                )?;
                tx.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                    params![content, object_workspace, object],
                )?;
            }
            event(
                tx,
                &object_workspace,
                "object.update",
                &json!({ "id": object }),
                report,
            )?;
        }
        Mutation::SpawnObject {
            view,
            workspace,
            id,
            kind,
            content,
            attrs,
            x,
            y,
            w,
            h,
            ord,
        } => {
            if id.trim().is_empty() {
                return Err(CoreError::InvalidMutation(
                    "SpawnObject ohne Objekt-ID".to_string(),
                ));
            }
            if kind.as_str().trim().is_empty() {
                return Err(CoreError::InvalidMutation(format!(
                    "SpawnObject {id} ohne Objektart"
                )));
            }
            check_finite(
                "SpawnObject",
                &[("x", *x), ("y", *y), ("w", *w), ("h", *h), ("ord", *ord)],
            )?;
            let mut keys: Vec<&str> = Vec::with_capacity(attrs.len());
            for (key, _value) in attrs {
                if key.trim().is_empty() {
                    return Err(CoreError::InvalidMutation(format!(
                        "SpawnObject {id} mit leerem Attributschluessel"
                    )));
                }
                if keys.contains(&key.as_str()) {
                    return Err(CoreError::InvalidMutation(format!(
                        "SpawnObject {id}: Attribut {key} doppelt"
                    )));
                }
                keys.push(key.as_str());
            }
            // Raum und View muessen existieren und zusammenpassen: das
            // Placement landet in der View, das Objekt im Raum.
            let view_ws = view_workspace(tx, view)?;
            require_workspace(tx, workspace)?;
            require_same_workspace("SpawnObject", workspace, &view_ws)?;
            if object_exists(tx, id)? {
                return Err(CoreError::DuplicateObject(id.clone()));
            }
            let now = now_iso();
            tx.execute(
                "INSERT INTO objects(id, workspace, kind, content, created, updated, deleted) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?5, 0)",
                params![id, workspace, kind.as_str(), content, now],
            )?;
            for (key, value) in attrs {
                tx.execute(
                    "INSERT INTO attributes(object_id, key, value, type) VALUES(?1, ?2, ?3, 'text')",
                    params![id, key, value],
                )?;
            }
            if kind.is_note() {
                // Frische uuid4: es kann noch keine FTS-Zeile geben
                // (`_fts_sync(..., fresh=True)`).
                tx.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                    params![content, workspace, id],
                )?;
            }
            // Event-Sequenz wie `Store.create_placed_object`.
            event(tx, workspace, "object.create", &json!({ "id": id }), report)?;
            tx.execute(
                "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, 0)",
                params![view, id, x, y, w, h, ord],
            )?;
            event(
                tx,
                workspace,
                "placement.set",
                &json!({ "view": view, "object": id }),
                report,
            )?;
        }
        Mutation::SetCameraPose { view, camera } => {
            check_camera(view, camera)?;
            let (workspace, mut config) = view_config(tx, view)?;
            let Some(entry) = config.as_object_mut() else {
                return Err(CoreError::InvalidMutation(format!(
                    "SetCameraPose: views.config von View {view} ist kein JSON-Objekt"
                )));
            };
            entry.insert("last_pose".to_string(), camera.to_pose());
            tx.execute(
                "UPDATE views SET config=?1 WHERE id=?2",
                params![serde_json::to_string(&config)?, view],
            )?;
            event(
                tx,
                &workspace,
                "view.config",
                &json!({ "view": view, "key": "last_pose" }),
                report,
            )?;
        }
        Mutation::DeletePlacement { view, object } => {
            // `Store.unplace`: nur die Platzierungszeile faellt, Objekt und
            // Kanten bleiben unberuehrt. Bewusst **kein** Objekt-Lookup und
            // kein Fehler bei fehlender Zeile: der Verwerf-Griff faehrt
            // `[TombstoneObject, DeletePlacement]` in einem Batch, der
            // Tombstone laeuft also vorher (`Store.unplace` prueft nur die
            // View). Der Event-Raum kommt aus der View.
            let workspace = view_workspace(tx, view)?;
            tx.execute(
                "DELETE FROM placements WHERE view_id=?1 AND object_id=?2",
                params![view, object],
            )?;
            event(
                tx,
                &workspace,
                "placement.remove",
                &json!({ "view": view, "object": object }),
                report,
            )?;
        }
        Mutation::TombstoneObject { workspace, object } => {
            let Some((object_workspace, _kind)) = live_object(tx, object)? else {
                // Fehlt oder traegt schon einen Tombstone — beides ist ein
                // Fehler (`Store.delete_object` erwartet ein lebendes Objekt),
                // aber nur das fehlende Objekt ist ein unbekanntes.
                return Err(if object_exists(tx, object)? {
                    CoreError::InvalidMutation(format!(
                        "TombstoneObject: Objekt {object} ist bereits geloescht"
                    ))
                } else {
                    CoreError::UnknownObject(object.clone())
                });
            };
            require_same_workspace("TombstoneObject", workspace, &object_workspace)?;
            tx.execute(
                "UPDATE objects SET deleted=1, updated=?1 WHERE id=?2",
                params![now_iso(), object],
            )?;
            // Ein Tombstone ist keine FTS-Zeile mehr (`_fts_sync` mit
            // `deleted=1`): raus, ohne Wiedereinfuegen.
            tx.execute(
                "DELETE FROM search_fts WHERE object_id=?1",
                params![object],
            )?;
            // Kaskade: nur lebende Kanten mitverwerfen; `cascaded=1` ist die
            // Markierung, die `RestoreObject` wiederbelebt.
            tx.execute(
                "UPDATE relations SET deleted=1, cascaded=1 \
                 WHERE (source=?1 OR target=?1) AND deleted=0",
                params![object],
            )?;
            event(
                tx,
                workspace,
                "object.delete",
                &json!({ "id": object }),
                report,
            )?;
        }
        Mutation::RestoreObject { workspace, object } => {
            // Den Tombstone sieht `live_object` gerade nicht — die Zeile
            // deshalb direkt lesen (Raum, Art, Inhalt, Zustand in einem Zug).
            let row = tx
                .query_row(
                    "SELECT workspace, kind, content, deleted FROM objects WHERE id=?1",
                    params![object],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    },
                )
                .map(Some)
                .or_else(|err| match err {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    other => Err(CoreError::Sqlite(other)),
                })?;
            let Some((object_workspace, kind, content, deleted)) = row else {
                return Err(CoreError::UnknownObject(object.clone()));
            };
            require_same_workspace("RestoreObject", workspace, &object_workspace)?;
            if deleted == 0 {
                return Err(CoreError::InvalidMutation(format!(
                    "RestoreObject: Objekt {object} ist nicht geloescht"
                )));
            }
            tx.execute(
                "UPDATE objects SET deleted=0, updated=?1 WHERE id=?2",
                params![now_iso(), object],
            )?;
            if kind == NodeKind::NOTE {
                // FTS-Zeile der Notiz kommt mit dem Inhalt zurueck
                // (`_fts_sync` ohne `fresh`: raus, dann rein).
                tx.execute(
                    "DELETE FROM search_fts WHERE object_id=?1",
                    params![object],
                )?;
                tx.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                    params![content, object_workspace, object],
                )?;
            }
            // Nur die Kaskade kommt zurueck: manuell verworfene Kanten
            // (`cascaded=0`) bleiben verworfen.
            tx.execute(
                "UPDATE relations SET deleted=0, cascaded=0 \
                 WHERE (source=?1 OR target=?1) AND deleted=1 AND cascaded=1",
                params![object],
            )?;
            event(
                tx,
                workspace,
                "object.restore",
                &json!({ "id": object }),
                report,
            )?;
        }
        Mutation::SpawnRelation {
            workspace,
            id,
            source,
            predicate,
            target,
        } => {
            if id.trim().is_empty() {
                return Err(CoreError::InvalidMutation(
                    "SpawnRelation ohne Relations-ID".to_string(),
                ));
            }
            if source.trim().is_empty() || target.trim().is_empty() {
                return Err(CoreError::InvalidMutation(format!(
                    "SpawnRelation {id}: Quelle oder Ziel fehlt"
                )));
            }
            if predicate.trim().is_empty() {
                return Err(CoreError::InvalidMutation(format!(
                    "SpawnRelation {id} ohne Praedikat"
                )));
            }
            require_workspace(tx, workspace)?;
            // Beide Enden muessen lebende Objekte **dieses** Raums sein.
            for endpoint in [source, target] {
                let Some((object_workspace, _kind)) = live_object(tx, endpoint)? else {
                    return Err(CoreError::UnknownObject(endpoint.clone()));
                };
                require_same_workspace("SpawnRelation", workspace, &object_workspace)?;
            }
            // Paar-Idempotenz des Stores: ein Zettelpaar traegt
            // hoechstens EINE lebende Kante (Richtung egal). Statt das
            // Praedikat der bestehenden Kante umzustellen
            // (`update_relation_predicate`), verwirft der Writer den Auftrag —
            // fuer die Umstellung fehlt eine eigene Mutation.
            if let Some(existing) = live_relation_between(tx, workspace, source, target)? {
                return Err(CoreError::InvalidMutation(format!(
                    "SpawnRelation: zwischen {source} und {target} lebt bereits Relation {existing}"
                )));
            }
            match relation_row(tx, id)? {
                // Lebende Zeile mit dieser ID: der Primaerschluessel ist
                // belegt (`Store.add_relation` vergibt selbst eine frische
                // uuid4).
                Some((_, false)) => return Err(CoreError::DuplicateRelation(id.clone())),
                // Tombstone derselben ID: wiederbeleben. Das ist der Rueckweg
                // von `DeleteRelation`, der genau diese ID nennt — die
                // Alternative waere ein INSERT, der am Primaerschluessel
                // scheitert (`created` bleibt der urspruengliche Zeitstempel).
                Some((relation_workspace, true)) => {
                    require_same_workspace("SpawnRelation", workspace, &relation_workspace)?;
                    tx.execute(
                        "UPDATE relations SET source=?1, predicate=?2, target=?3, \
                         deleted=0, cascaded=0 WHERE id=?4",
                        params![source, predicate, target, id],
                    )?;
                }
                None => {
                    tx.execute(
                        "INSERT INTO relations(id, workspace, source, predicate, target, \
                         created, deleted, cascaded) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, 0)",
                        params![id, workspace, source, predicate, target, now_iso()],
                    )?;
                }
            }
            event(
                tx,
                workspace,
                "relation.create",
                &json!({ "id": id }),
                report,
            )?;
        }
        Mutation::DeleteRelation { workspace, relation } => {
            let Some((relation_workspace, deleted)) = relation_row(tx, relation)? else {
                return Err(CoreError::UnknownRelation(relation.clone()));
            };
            require_same_workspace("DeleteRelation", workspace, &relation_workspace)?;
            if deleted {
                // `Store._relation_state` kennt keinen Zustandsfilter, aber
                // eine Mutation auf eine bereits verworfene Kante ist ein
                // Denkfehler (wie ein zweiter Tombstone beim Objekt).
                return Err(CoreError::InvalidMutation(format!(
                    "DeleteRelation: Relation {relation} ist bereits geloescht"
                )));
            }
            // Manuelle Loeschung setzt den Kaskadenmarker zurueck
            // (`Store._relation_state`): ein spaeteres `RestoreObject` der
            // Enden belebt diese Kante nicht mit.
            tx.execute(
                "UPDATE relations SET deleted=1, cascaded=0 WHERE id=?1",
                params![relation],
            )?;
            event(
                tx,
                &relation_workspace,
                "relation.delete",
                &json!({ "id": relation }),
                report,
            )?;
        }
        Mutation::SetRole {
            workspace,
            object,
            role,
        } => {
            let Some((object_workspace, _kind)) = live_object(tx, object)? else {
                return Err(CoreError::UnknownObject(object.clone()));
            };
            require_same_workspace("SetRole", workspace, &object_workspace)?;
            // Nur `role` wird gesetzt (die uebrigen Attribute bleiben);
            // `ON CONFLICT` statt `INSERT OR REPLACE`, damit
            // die Zeile nicht kurzzeitig verschwindet.
            tx.execute(
                "INSERT INTO attributes(object_id, key, value, type) VALUES(?1, 'role', ?2, 'text') \
                 ON CONFLICT(object_id, key) DO UPDATE SET value=excluded.value, type=excluded.type",
                params![object, role.as_str()],
            )?;
            event(
                tx,
                &object_workspace,
                "attribute.set",
                &json!({ "id": object, "key": "role" }),
                report,
            )?;
        }
        Mutation::MoveObjectToWorkspace {
            object,
            from_workspace,
            to_workspace,
            x,
            y,
            w,
            h,
        } => {
            check_finite(
                "MoveObjectToWorkspace",
                &[("x", *x), ("y", *y), ("w", *w), ("h", *h)],
            )?;
            // Der Zettel muss leben und im genannten Quellraum liegen —
            // `Store.umzug` prueft `workspace, kind` und wirft sonst.
            let Some((object_workspace, kind)) = live_object(tx, object)? else {
                return Err(CoreError::UnknownObject(object.clone()));
            };
            require_same_workspace("MoveObjectToWorkspace", from_workspace, &object_workspace)?;
            if from_workspace == to_workspace {
                return Err(CoreError::InvalidMutation(format!(
                    "MoveObjectToWorkspace: Quell- und Zielraum sind gleich ({to_workspace})"
                )));
            }
            require_workspace(tx, to_workspace)?;

            // Position aus der Canvas-View des Quellraums holen und die
            // Placement-Zeile dort entfernen (`Store.umzug` liest x/y/w/h und
            // faehrt danach DELETE).
            let Some(from_view) = canvas_view_for_workspace(tx, from_workspace)? else {
                return Err(CoreError::NoCanvasView(from_workspace.to_string()));
            };
            tx.execute(
                "DELETE FROM placements WHERE view_id=?1 AND object_id=?2",
                params![from_view, object],
            )?;

            // Objekt umziehen + FTS-Zeile auf den Zielraum umschreiben.
            tx.execute(
                "UPDATE objects SET workspace=?1, updated=?2 WHERE id=?3",
                params![to_workspace, now_iso(), object],
            )?;
            // FTS-Zeilen gibt es nur fuer Notizen (`Store._fts_may_exist`);
            // der Refresh raus/rein auf den neuen Raum ist genau `_fts_sync`.
            if kind == NodeKind::NOTE {
                let content: String = tx.query_row(
                    "SELECT content FROM objects WHERE id=?1",
                    params![object],
                    |row| row.get(0),
                )?;
                tx.execute("DELETE FROM search_fts WHERE object_id=?1", params![object])?;
                tx.execute(
                    "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                    params![content, to_workspace, object],
                )?;
            }

            // Ziel-View (anlegen falls der Raum keine hat, wie `Store.umzug`)
            // und das Placement dort wieder einhaengen. `z`/`ord` sind wie
            // dort die Defaults; `w`/`h` kommen mit.
            let to_view = match canvas_view_for_workspace(tx, to_workspace)? {
                Some(view) => view,
                None => {
                    // Wie `Store.umzug`: die View entsteht per INSERT ohne
                    // eigenes Event — der Umzug protokolliert nur `object.move`.
                    let id = uuid::Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO views(id, workspace, name, config, created, deleted) \
                         VALUES(?1, ?2, 'canvas', '{}', ?3, 0)",
                        params![id, to_workspace, now_iso()],
                    )?;
                    id
                }
            };
            tx.execute(
                "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0, 0, 0)",
                params![to_view, object, x, y, w, h],
            )?;

            // Kanten: beide Enden im Zielraum → wandern mit; der Rest bleibt
            // im Quellraum (Endpunkte leben weiter).
            tx.execute(
                "UPDATE relations SET workspace=?1 WHERE deleted=0 \
                 AND (source=?2 OR target=?2) \
                 AND (source IN (SELECT id FROM objects WHERE workspace=?1 AND deleted=0) \
                      AND target IN (SELECT id FROM objects WHERE workspace=?1 AND deleted=0))",
                params![to_workspace, object],
            )?;

            // Event im ZIELraum — wie `Store.umzug` (`self._commit(ws_ziel, …)`).
            event(
                tx,
                to_workspace,
                "object.move",
                &json!({ "id": object, "von": from_workspace, "nach": to_workspace }),
                report,
            )?;
        }
    }
    Ok(())
}

/// Raum einer View (`views.workspace`, **ohne** `deleted`-Filter — dieselbe
/// Quirk wie `Store.place`/`Store.view_config_set`).
fn view_workspace(tx: &Transaction<'_>, view: &str) -> Result<String> {
    match tx.query_row(
        "SELECT workspace FROM views WHERE id=?1",
        params![view],
        |row| row.get::<_, String>(0),
    ) {
        Ok(workspace) => Ok(workspace),
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            Err(CoreError::UnknownView(view.to_string()))
        }
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// Raum + Roh-Config einer View (`Store.view_config_set` liest beides in
/// einem Zug; leere Config ist ein leeres Objekt).
fn view_config(tx: &Transaction<'_>, view: &str) -> Result<(String, Json)> {
    let row = match tx.query_row(
        "SELECT workspace, config FROM views WHERE id=?1",
        params![view],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ) {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            return Err(CoreError::UnknownView(view.to_string()))
        }
        Err(other) => return Err(CoreError::Sqlite(other)),
    };
    Ok((row.0, parse_config(&row.1)?))
}

/// Canvas-View eines Raums in der offenen Transaktion: lebende Views
/// (`deleted=0`) aelteste zuerst, `canvas` bevorzugt, sonst die erste — wie
/// [`crate::Database::canvas_view_id`]. `None`, wenn der Raum keine lebende
/// View hat.
fn canvas_view_for_workspace(tx: &Transaction<'_>, workspace: &str) -> Result<Option<String>> {
    let mut stmt = tx.prepare(
        "SELECT id, name FROM views WHERE workspace=?1 AND deleted=0 ORDER BY created",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut first: Option<String> = None;
    let mut canvas: Option<String> = None;
    for row in rows {
        let (id, name) = row?;
        if first.is_none() {
            first = Some(id.clone());
        }
        if name == "canvas" {
            canvas = Some(id);
            break;
        }
    }
    Ok(canvas.or(first))
}

/// Raum + Art eines **lebenden** Objekts (`deleted=0`); `None`, wenn es fehlt
/// oder geloescht ist (fuer den Kern kein Objekt mehr, wie
/// [`crate::Database::node`]).
fn live_object(tx: &Transaction<'_>, object: &str) -> Result<Option<(String, String)>> {
    match tx.query_row(
        "SELECT workspace, kind FROM objects WHERE id=?1 AND deleted=0",
        params![object],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ) {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// Raum + Art eines Objekts in **jedem** Zustand, Tombstones eingeschlossen —
/// wie `Store.delete_object`, `restore_object` und `set_attr`, die keinen
/// `deleted`-Filter setzen. `None`, wenn die ID nie existierte.
fn object_row(tx: &Transaction<'_>, object: &str) -> Result<Option<(String, String)>> {
    match tx.query_row(
        "SELECT workspace, kind FROM objects WHERE id=?1",
        params![object],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    ) {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// `(workspace, deleted)` einer Relation in jedem Zustand; `None`, wenn die ID
/// nie existierte (`Store._relation_state` wirft dafuer `Unbekannte Relation`).
fn relation_row(tx: &Transaction<'_>, relation: &str) -> Result<Option<(String, bool)>> {
    match tx.query_row(
        "SELECT workspace, deleted FROM relations WHERE id=?1",
        params![relation],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0)),
    ) {
        Ok(row) => Ok(Some(row)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// ID der lebenden Kante zwischen zwei Zetteln (Richtung egal) — genau die
/// Suche, die `Store.add_relation` vor dem INSERT fahrt.
fn live_relation_between(
    tx: &Transaction<'_>,
    workspace: &str,
    source: &str,
    target: &str,
) -> Result<Option<String>> {
    match tx.query_row(
        "SELECT id FROM relations WHERE workspace=?1 AND deleted=0 \
         AND ((source=?2 AND target=?3) OR (source=?3 AND target=?2))",
        params![workspace, source, target],
        |row| row.get::<_, String>(0),
    ) {
        Ok(id) => Ok(Some(id)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// Der Raum muss existieren (`Store` legt ihn nie implizit an).
fn require_workspace(tx: &Transaction<'_>, workspace: &str) -> Result<()> {
    match tx.query_row(
        "SELECT 1 FROM workspaces WHERE id=?1",
        params![workspace],
        |row| row.get::<_, i64>(0),
    ) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            Err(CoreError::UnknownWorkspace(workspace.to_string()))
        }
        Err(other) => Err(CoreError::Sqlite(other)),
    }
}

/// Objekt-ID belegt? Tombstones zaehlen mit — die ID ist der Primaerschluessel.
fn object_exists(tx: &Transaction<'_>, object: &str) -> Result<bool> {
    Ok(object_row(tx, object)?.is_some())
}

/// Die mitgefuehrte Raum-ID muss zum Store-Zustand passen. Die Mutationen
/// tragen sie, damit der Writer den Lookup spart — geprueft wird trotzdem,
/// damit kein Event (und kein Kaskadenschritt) im falschen Raum landet.
fn require_same_workspace(what: &str, given: &str, actual: &str) -> Result<()> {
    if given == actual {
        return Ok(());
    }
    Err(CoreError::InvalidMutation(format!(
        "{what}: angegebener Raum {given}, im Store steht {actual}"
    )))
}

/// Haengt ein Event an (`Store._event`) und protokolliert seine `events.id`.
fn event(
    tx: &Transaction<'_>,
    workspace: &str,
    action: &str,
    payload: &Json,
    report: &mut ApplyReport,
) -> Result<()> {
    tx.execute(
        "INSERT INTO events(workspace, action, payload, created) VALUES(?1, ?2, ?3, ?4)",
        params![workspace, action, serde_json::to_string(payload)?, now_iso()],
    )?;
    report.event_ids.push(tx.last_insert_rowid());
    Ok(())
}

/// Alle Werte muessen endlich sein: SQLite legt NaN/Inf sonst als REAL ab und
/// die Projektion waere danach unbrauchbar.
fn check_finite(what: &str, values: &[(&str, f64)]) -> Result<()> {
    for (name, value) in values {
        if !value.is_finite() {
            return Err(CoreError::InvalidMutation(format!(
                "{what}: {name} ist nicht endlich"
            )));
        }
    }
    Ok(())
}

/// Eine Pose muss in `views.config` als JSON speicherbar bleiben (`x`/`y`
/// endlich, Zoom positiv) — sonst stuende dort `null`.
fn check_camera(view: &str, camera: &Camera) -> Result<()> {
    if !camera.center.x.is_finite()
        || !camera.center.y.is_finite()
        || !camera.zoom.is_finite()
        || camera.zoom <= 0.0
    {
        return Err(CoreError::InvalidMutation(format!(
            "SetCameraPose: Pose fuer View {view} ist unbrauchbar"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::model::{Point, Role};

    const WS: &str = "ws-1";
    const VIEW: &str = "view-1";
    const NOTE_A: &str = "obj-a";
    const NOTE_B: &str = "obj-b";
    const NOTE_DELETED: &str = "obj-deleted";
    const REL_AB: &str = "rel-ab";
    const SEED_TIME: &str = "2026-01-01T00:00:00";

    /// Schema v6, nur ohne Indizes/Migrationen.
    const TEST_SCHEMA: &str = "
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
            type TEXT NOT NULL, PRIMARY KEY(object_id, key),
            FOREIGN KEY(object_id) REFERENCES objects(id)
        );
        CREATE TABLE relations (
            id TEXT PRIMARY KEY, workspace TEXT NOT NULL, source TEXT NOT NULL,
            predicate TEXT NOT NULL, target TEXT NOT NULL, created TEXT NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0, cascaded INTEGER NOT NULL DEFAULT 0,
            FOREIGN KEY(source) REFERENCES objects(id),
            FOREIGN KEY(target) REFERENCES objects(id)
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
        CREATE TABLE events (
            id INTEGER PRIMARY KEY AUTOINCREMENT, workspace TEXT NOT NULL,
            action TEXT NOT NULL, payload TEXT NOT NULL, created TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE search_fts USING fts5(
            content, workspace, object_id UNINDEXED, tokenize='unicode61'
        );
        PRAGMA user_version=6;
    ";

    /// Store-Kopie in einer Temp-Datei: ein Raum, eine Canvas-View
    /// (`config` mit einem Fremdschluessel), zwei Notizen (A platziert und
    /// mit einem zweiten Attribut, B lebend aber unplatziert), eine
    /// geloeschte Notiz, eine lebende Kante A->B und ein Seed-Event.
    struct TempStore {
        path: PathBuf,
    }

    impl TempStore {
        fn new() -> TempStore {
            let path = std::env::temp_dir().join(format!(
                "thoughtloom-writer-{}.sqlite3",
                uuid::Uuid::new_v4()
            ));
            {
                let conn = Connection::open(&path).unwrap();
                conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
                conn.execute_batch(TEST_SCHEMA).unwrap();
                conn.execute(
                    "INSERT INTO workspaces VALUES(?1, ?2, ?3)",
                    params![WS, "Raum", SEED_TIME],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO views VALUES(?1, ?2, ?3, ?4, ?5, 0)",
                    params![VIEW, WS, "canvas", "{\"grid\": true}", SEED_TIME],
                )
                .unwrap();
                for (id, content) in [(NOTE_A, "alpha"), (NOTE_B, "beta")] {
                    conn.execute(
                        "INSERT INTO objects VALUES(?1, ?2, 'note', ?3, ?4, ?4, 0)",
                        params![id, WS, content, SEED_TIME],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO attributes VALUES(?1, 'role', 'statement', 'text')",
                        params![id],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                        params![content, WS, id],
                    )
                    .unwrap();
                }
                conn.execute(
                    "INSERT INTO attributes VALUES(?1, 'farbe', 'rot', 'text')",
                    params![NOTE_A],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO relations VALUES(?1, ?2, ?3, 'belegt', ?4, ?5, 0, 0)",
                    params![REL_AB, WS, NOTE_A, NOTE_B, SEED_TIME],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO objects VALUES(?1, ?2, 'note', 'weg', ?3, ?3, 1)",
                    params![NOTE_DELETED, WS, SEED_TIME],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES(?1, ?2, 10.0, 20.0, 0.0, 0.0, 0, 0.0, 0)",
                    params![VIEW, NOTE_A],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO events(workspace, action, payload, created) \
                     VALUES(?1, 'seed', '{}', ?2)",
                    params![WS, SEED_TIME],
                )
                .unwrap();
                conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
            }
            TempStore { path }
        }

        fn writer(&self) -> StoreWriter {
            StoreWriter::open(&self.path).unwrap()
        }

        fn db(&self) -> Database {
            Database::open(&self.path).unwrap()
        }

        /// `(workspace, action, payload)` aller Events in Schreibreihenfolge
        /// (der Reader hat bewusst keine Event-API). Schreibend geoeffnet wie
        /// der `Database`-WAL-Fallback, damit eine offene Writer-Verbindung
        /// den Read-only-Open nicht scheitern laesst.
        fn events(&self) -> Vec<(String, String, String)> {
            let conn = Connection::open(&self.path).unwrap();
            let mut stmt = conn
                .prepare("SELECT workspace, action, payload FROM events ORDER BY id")
                .unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .unwrap();
            rows.map(|row| row.unwrap()).collect()
        }

        fn actions(&self) -> Vec<String> {
            self.events().into_iter().map(|(_, action, _)| action).collect()
        }

        /// `(deleted, cascaded)` einer Relations-Zeile — auch als Tombstone
        /// (der Reader zeigt nur lebende Kanten).
        fn relation_state(&self, relation: &str) -> Option<(bool, bool)> {
            let conn = Connection::open(&self.path).unwrap();
            conn.query_row(
                "SELECT deleted, cascaded FROM relations WHERE id=?1",
                params![relation],
                |row| Ok((row.get::<_, i64>(0)? != 0, row.get::<_, i64>(1)? != 0)),
            )
            .ok()
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
            }
        }
    }

    fn spawn_note(id: &str, content: &str, kind: NodeKind) -> Mutation {
        Mutation::SpawnObject {
            view: VIEW.to_string(),
            workspace: WS.to_string(),
            id: id.to_string(),
            kind,
            content: content.to_string(),
            attrs: vec![("role".to_string(), Role::Question.as_str().to_string())],
            x: 5.0,
            y: 6.0,
            w: 0.0,
            h: 0.0,
            ord: 0.0,
        }
    }

    fn hit_ids(db: &Database, query: &str) -> Vec<String> {
        db.search_fts(None, query, 10)
            .unwrap()
            .into_iter()
            .map(|hit| hit.object_id)
            .collect()
    }

    #[test]
    fn open_verlangt_vorhandenen_schema_v6_store() {
        let missing = std::env::temp_dir().join(format!(
            "thoughtloom-writer-fehlt-{}.sqlite3",
            uuid::Uuid::new_v4()
        ));
        assert!(matches!(
            StoreWriter::open(&missing),
            Err(CoreError::StoreNotFound(_))
        ));

        let store = TempStore::new();
        let writer = store.writer();
        assert_eq!(writer.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(writer.path(), store.path.as_path());
        // Der Reader bleibt getrennt und read-only.
        assert!(store.db().read_only());

        // Kein Schema-v6-Store (leere Datei) -> Schema-Fehler.
        let other = std::env::temp_dir().join(format!(
            "thoughtloom-writer-schema-{}.sqlite3",
            uuid::Uuid::new_v4()
        ));
        Connection::open(&other).unwrap();
        assert!(matches!(
            StoreWriter::open(&other),
            Err(CoreError::Schema(_))
        ));
        let _ = std::fs::remove_file(&other);
    }

    #[test]
    fn apply_schreibt_alle_vier_mutationen_atomar() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let report = writer
            .apply(&[
                Mutation::MoveObject {
                    view: VIEW.to_string(),
                    object: NOTE_A.to_string(),
                    x: 100.0,
                    y: 200.0,
                },
                Mutation::SetContent {
                    view: VIEW.to_string(),
                    object: NOTE_A.to_string(),
                    content: "alpha neu".to_string(),
                },
                spawn_note("obj-neu", "frisch", NodeKind::note()),
                Mutation::SetCameraPose {
                    view: VIEW.to_string(),
                    camera: Camera::from_pose(12.5, -3.25, 1.5),
                },
            ])
            .unwrap();
        assert_eq!(report.applied, 4);
        // placement.set, object.update, object.create, placement.set, view.config
        assert_eq!(report.event_ids.len(), 5);
        assert!(report.event_ids.windows(2).all(|w| w[0] < w[1]));
        drop(writer);

        let db = store.db();
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (100.0, 200.0));
        assert_eq!((placement.w, placement.h, placement.z, placement.ord), (0.0, 0.0, 0, 0.0));

        let node = db.node(NOTE_A).unwrap().unwrap();
        assert_eq!(node.content, "alpha neu");
        assert_ne!(node.updated, SEED_TIME);

        let spawned = db.node("obj-neu").unwrap().unwrap();
        assert_eq!(spawned.workspace, WS);
        assert_eq!(spawned.content, "frisch");
        assert_eq!(spawned.attr("role"), Some("question"));
        let spawned_placement = db.placement(VIEW, "obj-neu").unwrap().unwrap();
        assert_eq!((spawned_placement.x, spawned_placement.y), (5.0, 6.0));

        // Config: last_pose gesetzt, Fremdschluessel bleibt erhalten.
        let config = db.view(VIEW).unwrap().unwrap().config;
        assert_eq!(config["grid"], serde_json::json!(true));
        assert_eq!(config["last_pose"]["x"], serde_json::json!(12.5));
        assert_eq!(config["last_pose"]["z"], serde_json::json!(1.5));
        assert_eq!(db.camera_of_view(VIEW).unwrap().unwrap().center, Point::new(12.5, -3.25));

        let events = store.events();
        assert_eq!(
            events.iter().map(|(_, action, _)| action.as_str()).collect::<Vec<_>>(),
            [
                "seed",
                "placement.set",
                "object.update",
                "object.create",
                "placement.set",
                "view.config"
            ]
        );
        for (workspace, _, _) in &events {
            assert_eq!(workspace, WS);
        }
        let payload = |index: usize| -> Json { serde_json::from_str(&events[index].2).unwrap() };
        assert_eq!(payload(1)["view"], serde_json::json!(VIEW));
        assert_eq!(payload(1)["object"], serde_json::json!(NOTE_A));
        assert_eq!(payload(2)["id"], serde_json::json!(NOTE_A));
        assert_eq!(payload(3)["id"], serde_json::json!("obj-neu"));
        assert_eq!(payload(4)["object"], serde_json::json!("obj-neu"));
        assert_eq!(payload(5)["key"], serde_json::json!("last_pose"));
    }

    #[test]
    fn set_content_und_spawn_halten_fts_konsistent() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .apply(&[
                Mutation::SetContent {
                    view: VIEW.to_string(),
                    object: NOTE_A.to_string(),
                    content: "gamma".to_string(),
                },
                spawn_note("obj-note", "delta", NodeKind::note()),
                spawn_note("obj-image", "delta", NodeKind::image()),
            ])
            .unwrap();
        drop(writer);

        let db = store.db();
        assert!(hit_ids(&db, "alpha").is_empty());
        assert_eq!(hit_ids(&db, "gamma"), vec![NOTE_A.to_string()]);
        // Nur die Notiz landet im FTS, das Bild nicht.
        assert_eq!(hit_ids(&db, "delta"), vec!["obj-note".to_string()]);
        assert_eq!(
            db.search_fts(Some(WS), "gamma", 10).unwrap().len(),
            1
        );
        assert_eq!(db.node("obj-image").unwrap().unwrap().kind.as_str(), "image");
    }

    #[test]
    fn fehler_im_batch_rollt_alles_zurueck() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let err = writer
            .apply(&[
                Mutation::MoveObject {
                    view: VIEW.to_string(),
                    object: NOTE_A.to_string(),
                    x: 999.0,
                    y: 999.0,
                },
                Mutation::SetContent {
                    view: VIEW.to_string(),
                    object: NOTE_B.to_string(),
                    content: "beta neu".to_string(),
                },
                spawn_note("obj-neu", "frisch", NodeKind::note()),
                Mutation::MoveObject {
                    view: "view-fehlt".to_string(),
                    object: NOTE_A.to_string(),
                    x: 1.0,
                    y: 1.0,
                },
            ])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownView(id) if id == "view-fehlt"));

        let db = store.db();
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (10.0, 20.0));
        assert_eq!(db.node(NOTE_B).unwrap().unwrap().content, "beta");
        assert!(db.node("obj-neu").unwrap().is_none());
        assert!(db.placement(VIEW, "obj-neu").unwrap().is_none());
        assert_eq!(hit_ids(&db, "alpha"), vec![NOTE_A.to_string()]);
        assert!(hit_ids(&db, "beta").contains(&NOTE_B.to_string()));
        assert!(hit_ids(&db, "frisch").is_empty());
        // Kein Event aus dem verworfenen Batch.
        assert_eq!(store.actions(), vec!["seed"]);
    }

    #[test]
    fn doppelte_spawn_id_ist_duplicate_object_und_rollt_zurueck() {
        let store = TempStore::new();
        let mut writer = store.writer();
        for belegt in [NOTE_B, NOTE_DELETED] {
            let err = writer
                .apply(&[
                    Mutation::MoveObject {
                        view: VIEW.to_string(),
                        object: NOTE_A.to_string(),
                        x: 7.0,
                        y: 8.0,
                    },
                    spawn_note(belegt, "doppelt", NodeKind::note()),
                ])
                .unwrap_err();
            assert!(matches!(&err, CoreError::DuplicateObject(id) if id == belegt));
        }

        let db = store.db();
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (10.0, 20.0));
        assert_eq!(store.actions(), vec!["seed"]);
    }

    #[test]
    fn move_object_legt_fehlendes_placement_an() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .apply(&[Mutation::MoveObject {
                view: VIEW.to_string(),
                object: NOTE_B.to_string(),
                x: 3.0,
                y: 4.0,
            }])
            .unwrap();
        drop(writer);

        let db = store.db();
        let placement = db.placement(VIEW, NOTE_B).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (3.0, 4.0));
        assert_eq!((placement.w, placement.h, placement.z, placement.ord), (0.0, 0.0, 0, 0.0));
        assert!(!placement.collapsed);
        assert_eq!(store.actions(), vec!["seed", "placement.set"]);
    }

    #[test]
    fn resize_object_schreibt_nur_die_breite() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .apply(&[Mutation::ResizeObject {
                view: VIEW.to_string(),
                object: NOTE_A.to_string(),
                w: 500.0,
            }])
            .unwrap();
        drop(writer);

        let db = store.db();
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (10.0, 20.0));
        assert_eq!(placement.w, 500.0);
        assert_eq!(store.actions(), vec!["seed", "placement.set"]);
    }

    #[test]
    fn resize_object_ohne_platzierung_ist_missing_placement() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // NOTE_B lebt, hat aber keine Platzierung; NOTE_DELETED ist verworfen.
        for fehlt in [NOTE_B, NOTE_DELETED, "obj-gibts-nicht"] {
            let err = writer
                .apply(&[Mutation::ResizeObject {
                    view: VIEW.to_string(),
                    object: fehlt.to_string(),
                    w: 500.0,
                }])
                .unwrap_err();
            assert!(
                matches!(&err, CoreError::MissingPlacement { object, .. } if object == fehlt),
                "unerwartet: {err:?}"
            );
        }
        let db = store.db();
        assert_eq!(db.placement(VIEW, NOTE_A).unwrap().unwrap().w, 0.0);
        assert_eq!(store.actions(), vec!["seed"]);
    }

    #[test]
    fn move_object_ohne_lebendes_objekt_ist_missing_placement() {
        let store = TempStore::new();
        let mut writer = store.writer();
        for fehlt in [NOTE_DELETED, "obj-gibts-nicht"] {
            let err = writer
                .apply(&[Mutation::MoveObject {
                    view: VIEW.to_string(),
                    object: fehlt.to_string(),
                    x: 1.0,
                    y: 2.0,
                }])
                .unwrap_err();
            assert!(matches!(
                &err,
                CoreError::MissingPlacement { view, object }
                    if view == VIEW && object == fehlt
            ));
        }
        let err = writer
            .apply(&[Mutation::SetContent {
                view: VIEW.to_string(),
                object: "obj-gibts-nicht".to_string(),
                content: "x".to_string(),
            }])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));

        let db = store.db();
        assert!(db.placement(VIEW, NOTE_DELETED).unwrap().is_none());
        assert_eq!(store.actions(), vec!["seed"]);
    }

    #[test]
    fn unbekannter_raum_und_ungueltige_werte_schreiben_nichts() {
        let store = TempStore::new();
        let mut writer = store.writer();

        let mut fremder_raum = spawn_note("obj-neu", "frisch", NodeKind::note());
        if let Mutation::SpawnObject { workspace, .. } = &mut fremder_raum {
            *workspace = "ws-fehlt".to_string();
        }
        let err = writer.apply(&[fremder_raum]).unwrap_err();
        assert!(matches!(&err, CoreError::UnknownWorkspace(id) if id == "ws-fehlt"));

        let err = writer
            .apply(&[Mutation::MoveObject {
                view: VIEW.to_string(),
                object: NOTE_A.to_string(),
                x: f64::NAN,
                y: 0.0,
            }])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        let err = writer
            .apply(&[Mutation::SetCameraPose {
                view: VIEW.to_string(),
                camera: Camera {
                    center: Point::new(0.0, 0.0),
                    zoom: f64::INFINITY,
                },
            }])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        // Leerer Batch ist ein No-Op.
        assert_eq!(writer.apply(&[]).unwrap(), ApplyReport::default());

        let db = store.db();
        assert!(db.node("obj-neu").unwrap().is_none());
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (10.0, 20.0));
        assert_eq!(store.actions(), vec!["seed"]);
    }

    fn spawn_relation(id: &str, source: &str, target: &str) -> Mutation {
        Mutation::SpawnRelation {
            workspace: WS.to_string(),
            id: id.to_string(),
            source: source.to_string(),
            predicate: "belegt".to_string(),
            target: target.to_string(),
        }
    }

    fn delete_relation(relation: &str) -> Mutation {
        Mutation::DeleteRelation {
            workspace: WS.to_string(),
            relation: relation.to_string(),
        }
    }

    fn delete_placement(view: &str, object: &str) -> Mutation {
        Mutation::DeletePlacement {
            view: view.to_string(),
            object: object.to_string(),
        }
    }

    fn tombstone(object: &str) -> Mutation {
        Mutation::TombstoneObject {
            workspace: WS.to_string(),
            object: object.to_string(),
        }
    }

    fn restore(object: &str) -> Mutation {
        Mutation::RestoreObject {
            workspace: WS.to_string(),
            object: object.to_string(),
        }
    }

    fn set_role(object: &str, role: Role) -> Mutation {
        Mutation::SetRole {
            workspace: WS.to_string(),
            object: object.to_string(),
            role,
        }
    }

    #[test]
    fn relation_create_und_delete_schreiben_je_ein_event() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let report = writer
            .apply(&[
                spawn_note("obj-neu", "frisch", NodeKind::note()),
                spawn_relation("rel-neu", NOTE_B, "obj-neu"),
            ])
            .unwrap();
        // object.create, placement.set, relation.create
        assert_eq!(report.event_ids.len(), 3);
        drop(writer);

        let db = store.db();
        let edge = db
            .relations(WS)
            .unwrap()
            .into_iter()
            .find(|edge| edge.id == "rel-neu")
            .unwrap();
        assert_eq!((edge.source.as_str(), edge.target.as_str()), (NOTE_B, "obj-neu"));
        assert_eq!(edge.predicate, "belegt");
        assert!(!edge.cascaded);
        assert_ne!(edge.created, SEED_TIME);
        assert_eq!(store.relation_state("rel-neu"), Some((false, false)));
        drop(db);

        let mut writer = store.writer();
        let report = writer.apply(&[delete_relation("rel-neu")]).unwrap();
        assert_eq!(report.applied, 1);
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        // Tombstone: aus der lebenden Sicht weg, Kaskadenmarker zurueckgesetzt.
        let db = store.db();
        assert!(db
            .relations(WS)
            .unwrap()
            .iter()
            .all(|edge| edge.id != "rel-neu"));
        assert_eq!(store.relation_state("rel-neu"), Some((true, false)));
        assert_eq!(
            store.actions(),
            [
                "seed",
                "object.create",
                "placement.set",
                "relation.create",
                "relation.delete"
            ]
        );
        let events = store.events();
        let payload: Json = serde_json::from_str(&events[3].2).unwrap();
        assert_eq!(payload["id"], serde_json::json!("rel-neu"));
    }

    #[test]
    fn spawn_relation_lehnt_lebende_paarkante_und_belegte_id_ab() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // A->B lebt im Seed: dasselbe Paar traegt keine zweite lebende Kante
        // (`Store.add_relation`), Richtung egal.
        for (source, target) in [(NOTE_A, NOTE_B), (NOTE_B, NOTE_A)] {
            let err = writer
                .apply(&[spawn_relation("rel-neu", source, target)])
                .unwrap_err();
            assert!(matches!(err, CoreError::InvalidMutation(_)));
        }
        // Lebende Zeile mit derselben ID: Primaerschluessel belegt.
        let err = writer
            .apply(&[
                spawn_note("obj-neu", "frisch", NodeKind::note()),
                spawn_relation(REL_AB, "obj-neu", NOTE_B),
            ])
            .unwrap_err();
        assert!(matches!(&err, CoreError::DuplicateRelation(id) if id == REL_AB));
        // Enden muessen lebende Objekte sein.
        let err = writer
            .apply(&[spawn_relation("rel-neu", NOTE_DELETED, NOTE_B)])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == NOTE_DELETED));
        // Ein fremder Raum existiert nicht.
        let err = writer
            .apply(&[Mutation::SpawnRelation {
                workspace: "ws-fehlt".to_string(),
                id: "rel-neu".to_string(),
                source: NOTE_A.to_string(),
                predicate: "belegt".to_string(),
                target: NOTE_B.to_string(),
            }])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownWorkspace(id) if id == "ws-fehlt"));

        let db = store.db();
        assert!(db.node("obj-neu").unwrap().is_none());
        assert!(store.relation_state("rel-neu").is_none());
        assert_eq!(store.actions(), vec!["seed"]);
    }

    #[test]
    fn spawn_relation_belebt_tombstone_derselben_id() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer.apply(&[delete_relation(REL_AB)]).unwrap();
        assert_eq!(store.relation_state(REL_AB), Some((true, false)));

        // Rueckweg von `DeleteRelation`: dieselbe ID wird wiederbelebt,
        // `created` bleibt der urspruengliche Zeitstempel.
        let report = writer
            .apply(&[spawn_relation(REL_AB, NOTE_A, NOTE_B)])
            .unwrap();
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        assert_eq!(store.relation_state(REL_AB), Some((false, false)));
        let db = store.db();
        let edge = db
            .relations(WS)
            .unwrap()
            .into_iter()
            .find(|edge| edge.id == REL_AB)
            .unwrap();
        assert_eq!(edge.created, SEED_TIME);
        assert_eq!((edge.source.as_str(), edge.target.as_str()), (NOTE_A, NOTE_B));
        assert!(!edge.cascaded);
        assert_eq!(
            store.actions(),
            ["seed", "relation.delete", "relation.create"]
        );
    }

    #[test]
    fn delete_relation_verlangt_eine_lebende_kante_im_raum() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let err = writer
            .apply(&[delete_relation("rel-gibts-nicht")])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownRelation(id) if id == "rel-gibts-nicht"));
        let err = writer
            .apply(&[Mutation::DeleteRelation {
                workspace: "ws-fehlt".to_string(),
                relation: REL_AB.to_string(),
            }])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        // Eine zweite Loeschung derselben Kante ist ein Denkfehler.
        writer.apply(&[delete_relation(REL_AB)]).unwrap();
        let err = writer.apply(&[delete_relation(REL_AB)]).unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        assert_eq!(store.relation_state(REL_AB), Some((true, false)));
        assert_eq!(store.actions(), ["seed", "relation.delete"]);
    }

    #[test]
    fn tombstone_und_restore_kaskadieren_relationen_und_fts() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let report = writer.apply(&[tombstone(NOTE_A)]).unwrap();
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        let db = store.db();
        assert!(db.node(NOTE_A).unwrap().is_none());
        assert!(hit_ids(&db, "alpha").is_empty());
        // Nur lebende Kanten werden kaskadiert; die Platzierung bleibt.
        assert!(db.relations(WS).unwrap().is_empty());
        assert_eq!(store.relation_state(REL_AB), Some((true, true)));
        assert!(db.placement(VIEW, NOTE_A).unwrap().is_some());
        assert_eq!(store.actions(), ["seed", "object.delete"]);
        drop(db);

        let mut writer = store.writer();
        let report = writer.apply(&[restore(NOTE_A)]).unwrap();
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        let db = store.db();
        let node = db.node(NOTE_A).unwrap().unwrap();
        assert_eq!(node.content, "alpha");
        assert_ne!(node.updated, SEED_TIME);
        assert_eq!(hit_ids(&db, "alpha"), vec![NOTE_A.to_string()]);
        let edge = db
            .relations(WS)
            .unwrap()
            .into_iter()
            .find(|edge| edge.id == REL_AB)
            .unwrap();
        assert!(!edge.cascaded);
        assert_eq!(store.relation_state(REL_AB), Some((false, false)));
        assert_eq!(store.actions(), ["seed", "object.delete", "object.restore"]);
    }

    #[test]
    fn restore_belebt_keine_manuell_geloeschte_kante() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .apply(&[delete_relation(REL_AB), tombstone(NOTE_A), restore(NOTE_A)])
            .unwrap();
        drop(writer);

        // `cascaded=0` bleibt verworfen (`Store.restore_object`).
        assert_eq!(store.relation_state(REL_AB), Some((true, false)));
        let db = store.db();
        assert!(db.node(NOTE_A).unwrap().is_some());
        assert!(db.relations(WS).unwrap().is_empty());
        assert_eq!(
            store.actions(),
            ["seed", "relation.delete", "object.delete", "object.restore"]
        );
    }

    #[test]
    fn tombstone_und_restore_verlangen_den_passenden_zustand() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // Ein lebendes Objekt laesst sich nicht wiederbeleben.
        let err = writer.apply(&[restore(NOTE_B)]).unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        // Ein zweiter Tombstone ist kein No-Op.
        let err = writer.apply(&[tombstone(NOTE_DELETED)]).unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        // Unbekannte Objekte in beiden Richtungen.
        let err = writer.apply(&[tombstone("obj-gibts-nicht")]).unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        let err = writer.apply(&[restore("obj-gibts-nicht")]).unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        // Die mitgefuehrte Raum-ID muss stimmen.
        let err = writer
            .apply(&[Mutation::TombstoneObject {
                workspace: "ws-fehlt".to_string(),
                object: NOTE_B.to_string(),
            }])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        let db = store.db();
        assert!(db.node(NOTE_B).unwrap().is_some());
        assert_eq!(hit_ids(&db, "beta"), vec![NOTE_B.to_string()]);
        assert_eq!(store.actions(), ["seed"]);
    }

    #[test]
    fn set_role_aktualisiert_nur_das_rollenattribut() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let report = writer.apply(&[set_role(NOTE_A, Role::Question)]).unwrap();
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        let db = store.db();
        let node = db.node(NOTE_A).unwrap().unwrap();
        assert_eq!(node.role, Role::Question);
        assert_eq!(node.role_attr.as_deref(), Some("question"));
        assert_eq!(node.attr("role"), Some("question"));
        // Das zweite Attribut bleibt stehen, das Objekt selbst unberuehrt.
        assert_eq!(node.attr("farbe"), Some("rot"));
        assert_eq!(node.updated, SEED_TIME);

        let events = store.events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].0, WS);
        assert_eq!(events[1].1, "attribute.set");
        let payload: Json = serde_json::from_str(&events[1].2).unwrap();
        assert_eq!(payload["id"], serde_json::json!(NOTE_A));
        assert_eq!(payload["key"], serde_json::json!("role"));
    }

    #[test]
    fn set_role_verlangt_ein_lebendes_objekt_im_raum() {
        let store = TempStore::new();
        let mut writer = store.writer();
        for object in [NOTE_DELETED, "obj-gibts-nicht"] {
            let err = writer.apply(&[set_role(object, Role::Ziel)]).unwrap_err();
            assert!(matches!(&err, CoreError::UnknownObject(id) if id == object));
        }
        let err = writer
            .apply(&[Mutation::SetRole {
                workspace: "ws-fehlt".to_string(),
                object: NOTE_A.to_string(),
                role: Role::Ziel,
            }])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));

        let db = store.db();
        assert_eq!(db.node(NOTE_A).unwrap().unwrap().attr("role"), Some("statement"));
        assert_eq!(store.actions(), ["seed"]);
    }

    #[test]
    fn delete_placement_entfernt_nur_die_platzierung() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let report = writer.apply(&[delete_placement(VIEW, NOTE_A)]).unwrap();
        assert_eq!(report.event_ids.len(), 1);
        drop(writer);

        let db = store.db();
        assert!(db.placement(VIEW, NOTE_A).unwrap().is_none());
        // Objekt, Kante und FTS bleiben unberuehrt.
        assert!(db.node(NOTE_A).unwrap().is_some());
        assert_eq!(hit_ids(&db, "alpha"), vec![NOTE_A.to_string()]);
        assert_eq!(store.relation_state(REL_AB), Some((false, false)));

        let events = store.events();
        assert_eq!(events[1].0, WS);
        assert_eq!(events[1].1, "placement.remove");
        let payload: Json = serde_json::from_str(&events[1].2).unwrap();
        assert_eq!(payload["view"], serde_json::json!(VIEW));
        assert_eq!(payload["object"], serde_json::json!(NOTE_A));
    }

    #[test]
    fn delete_placement_ohne_zeile_ist_ein_no_op_mit_event() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // NOTE_B lebt, hat in dieser View aber keine Platzierung:
        // `Store.unplace` loescht bedingungslos und meldet trotzdem.
        let report = writer.apply(&[delete_placement(VIEW, NOTE_B)]).unwrap();
        assert_eq!(report.applied, 1);
        assert_eq!(report.event_ids.len(), 1);
        // Unbekannte View bleibt ein Fehler.
        let err = writer
            .apply(&[delete_placement("view-fehlt", NOTE_B)])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownView(id) if id == "view-fehlt"));

        let db = store.db();
        assert!(db.placement(VIEW, NOTE_B).unwrap().is_none());
        assert!(db.node(NOTE_B).unwrap().is_some());
        assert_eq!(store.actions(), ["seed", "placement.remove"]);
        let events = store.events();
        assert_eq!(events[1].0, WS);
        let payload: Json = serde_json::from_str(&events[1].2).unwrap();
        assert_eq!(payload["view"], serde_json::json!(VIEW));
        assert_eq!(payload["object"], serde_json::json!(NOTE_B));
    }

    #[test]
    fn direkt_spawn_node_legt_notiz_mit_rolle_und_placement_an() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let oid = writer
            .spawn_node(WS, "direkt", Role::Question, 11.0, 22.0)
            .unwrap();
        assert!(!oid.is_empty());
        drop(writer);

        let db = store.db();
        let node = db.node(&oid).unwrap().unwrap();
        assert_eq!(node.workspace, WS);
        assert_eq!(node.kind.as_str(), "note");
        assert_eq!(node.content, "direkt");
        assert_eq!(node.attr("role"), Some("question"));
        let placement = db.placement(VIEW, &oid).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (11.0, 22.0));
        assert_eq!((placement.w, placement.h), (0.0, 0.0));
        assert_eq!(hit_ids(&db, "direkt"), vec![oid.clone()]);
        drop(db);

        assert_eq!(
            store.actions(),
            ["seed", "object.create", "placement.set"]
        );
        // Unbekannter Raum und NaN schreiben nichts.
        let mut writer = store.writer();
        let err = writer
            .spawn_node("ws-fehlt", "x", Role::Statement, 0.0, 0.0)
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownWorkspace(id) if id == "ws-fehlt"));
        let err = writer
            .spawn_node(WS, "x", Role::Statement, f64::NAN, 0.0)
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
    }

    #[test]
    fn direkt_spawn_relation_legt_kante_an() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let oid = writer
            .spawn_node(WS, "neu", Role::Statement, 1.0, 2.0)
            .unwrap();
        let rid = writer
            .spawn_relation(WS, NOTE_B, &oid, "belegt")
            .unwrap();
        assert!(!rid.is_empty());
        drop(writer);

        let db = store.db();
        let edge = db
            .relations(WS)
            .unwrap()
            .into_iter()
            .find(|edge| edge.id == rid)
            .unwrap();
        assert_eq!((edge.source.as_str(), edge.target.as_str()), (NOTE_B, oid.as_str()));
        assert_eq!(edge.predicate, "belegt");
        drop(db);

        // Lebendes Paar (A->B aus dem Seed) wird abgewiesen, Richtung egal.
        let mut writer = store.writer();
        let err = writer
            .spawn_relation(WS, NOTE_B, NOTE_A, "belegt")
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        let err = writer
            .spawn_relation(WS, NOTE_DELETED, NOTE_B, "belegt")
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == NOTE_DELETED));
        let err = writer
            .spawn_relation(WS, NOTE_A, NOTE_B, "  ")
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(
            store.actions(),
            ["seed", "object.create", "placement.set", "relation.create"]
        );
    }

    #[test]
    fn direkt_update_node_content_schreibt_text_und_fts() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .update_node_content(NOTE_A, "gamma")
            .unwrap();
        drop(writer);

        let db = store.db();
        assert_eq!(
            db.node(NOTE_A).unwrap().unwrap().content,
            "gamma"
        );
        assert!(hit_ids(&db, "alpha").is_empty());
        assert_eq!(hit_ids(&db, "gamma"), vec![NOTE_A.to_string()]);
        drop(db);

        let mut writer = store.writer();
        let err = writer
            .update_node_content("obj-gibts-nicht", "x")
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        let err = writer.update_node_content(NOTE_DELETED, "x").unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == NOTE_DELETED));
        assert_eq!(store.actions(), ["seed", "object.update"]);
    }

    #[test]
    fn direkt_delete_node_tombstoned_mit_kaskade() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer.delete_node(NOTE_A).unwrap();
        drop(writer);

        let db = store.db();
        assert!(db.node(NOTE_A).unwrap().is_none());
        assert!(hit_ids(&db, "alpha").is_empty());
        assert!(db.relations(WS).unwrap().is_empty());
        assert_eq!(store.relation_state(REL_AB), Some((true, true)));
        // Platzierung bleibt wie in `Store.delete_object`.
        assert!(db.placement(VIEW, NOTE_A).unwrap().is_some());
        drop(db);

        let mut writer = store.writer();
        let err = writer.delete_node(NOTE_A).unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        let err = writer.delete_node("obj-gibts-nicht").unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        assert_eq!(store.actions(), ["seed", "object.delete"]);
    }

    #[test]
    fn direkt_set_placement_schreibt_xywh_in_canvas_view() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // NOTE_B hat noch keine Platzierung: Insert-Pfad.
        writer.set_placement(NOTE_B, 3.0, 4.0, 100.0, 50.0).unwrap();
        // NOTE_A hat eine: Update-Pfad.
        writer.set_placement(NOTE_A, 7.0, 8.0, 10.0, 20.0).unwrap();
        drop(writer);

        let db = store.db();
        let placed = db.placement(VIEW, NOTE_B).unwrap().unwrap();
        assert_eq!((placed.x, placed.y, placed.w, placed.h), (3.0, 4.0, 100.0, 50.0));
        let moved = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((moved.x, moved.y, moved.w, moved.h), (7.0, 8.0, 10.0, 20.0));
        drop(db);

        let mut writer = store.writer();
        let err = writer
            .set_placement("obj-gibts-nicht", 0.0, 0.0, 0.0, 0.0)
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        let err = writer
            .set_placement(NOTE_A, f64::INFINITY, 0.0, 0.0, 0.0)
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(
            store.actions(),
            ["seed", "placement.set", "placement.set"]
        );
    }

    #[test]
    fn direkt_set_attribute_schreibt_beliebigen_schluessel() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer.set_attribute(NOTE_A, "farbe", "blau").unwrap();
        writer.set_attribute(NOTE_A, "neu", "wert").unwrap();
        drop(writer);

        let db = store.db();
        let node = db.node(NOTE_A).unwrap().unwrap();
        assert_eq!(node.attr("farbe"), Some("blau"));
        assert_eq!(node.attr("neu"), Some("wert"));
        assert_eq!(node.attr("role"), Some("statement"));
        drop(db);

        let mut writer = store.writer();
        let err = writer.set_attribute(NOTE_A, "  ", "x").unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        let err = writer.set_attribute("obj-gibts-nicht", "k", "v").unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == "obj-gibts-nicht"));
        assert_eq!(
            store.actions(),
            ["seed", "attribute.set", "attribute.set"]
        );
    }

    #[test]
    fn direkt_create_view_legt_view_an() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let config = serde_json::json!({"grid": false});
        let vid = writer.create_view(WS, "zweit", &config).unwrap();
        assert!(!vid.is_empty());
        drop(writer);

        let db = store.db();
        let view = db.view(&vid).unwrap().unwrap();
        assert_eq!(view.name, "zweit");
        assert_eq!(view.config, config);
        let views = db.views(WS).unwrap();
        assert!(views.iter().any(|v| v.id == vid));
        drop(db);

        let mut writer = store.writer();
        let err = writer
            .create_view("ws-fehlt", "x", &serde_json::json!({}))
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownWorkspace(id) if id == "ws-fehlt"));
        let err = writer
            .create_view(WS, "  ", &serde_json::json!({}))
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(store.actions(), ["seed", "view.create"]);
    }

    #[test]
    fn direkt_update_view_config_ersetzt_config() {
        let store = TempStore::new();
        let mut writer = store.writer();
        let config = serde_json::json!({"grid": false, "neu": 1});
        writer.update_view_config(VIEW, &config).unwrap();
        drop(writer);

        let db = store.db();
        assert_eq!(db.view(VIEW).unwrap().unwrap().config, config);
        drop(db);

        let mut writer = store.writer();
        let err = writer
            .update_view_config("view-fehlt", &serde_json::json!({}))
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownView(id) if id == "view-fehlt"));
        let err = writer
            .update_view_config(VIEW, &serde_json::json!([1, 2]))
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(store.actions(), ["seed", "view.update"]);
    }

    #[test]
    fn direkt_set_view_camera_schreibt_last_pose() {
        let store = TempStore::new();
        let mut writer = store.writer();
        writer
            .set_view_camera(VIEW, Camera::from_pose(12.5, -3.25, 1.5))
            .unwrap();
        drop(writer);

        let db = store.db();
        let config = db.view(VIEW).unwrap().unwrap().config;
        assert_eq!(config["grid"], serde_json::json!(true));
        assert_eq!(config["last_pose"]["x"], serde_json::json!(12.5));
        assert_eq!(config["last_pose"]["z"], serde_json::json!(1.5));
        assert_eq!(
            db.camera_of_view(VIEW).unwrap().unwrap().center,
            Point::new(12.5, -3.25)
        );
        drop(db);

        let mut writer = store.writer();
        let err = writer
            .set_view_camera("view-fehlt", Camera::from_pose(0.0, 0.0, 1.0))
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownView(id) if id == "view-fehlt"));
        let err = writer
            .set_view_camera(
                VIEW,
                Camera {
                    center: Point::new(0.0, 0.0),
                    zoom: 0.0,
                },
            )
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(store.actions(), ["seed", "view.config"]);
    }

    #[test]
    fn verwerf_und_rueckweg_laufen_als_paar_im_batch() {
        let store = TempStore::new();
        let mut writer = store.writer();
        // Verwerf-Griff: der Tombstone laeuft VOR dem DeletePlacement — der
        // DeletePlacement-Arm prueft das Objekt deshalb nicht.
        let report = writer
            .apply(&[tombstone(NOTE_A), delete_placement(VIEW, NOTE_A)])
            .unwrap();
        assert_eq!(report.applied, 2);
        assert_eq!(report.event_ids.len(), 2);
        drop(writer);

        let db = store.db();
        assert!(db.node(NOTE_A).unwrap().is_none());
        assert!(db.placement(VIEW, NOTE_A).unwrap().is_none());
        assert!(hit_ids(&db, "alpha").is_empty());
        assert_eq!(store.actions(), ["seed", "object.delete", "placement.remove"]);
        drop(db);

        // Rueckweg: Restore vor Move, damit `MoveObject` das Objekt wieder
        // lebend vorfindet (Batch-Reihenfolge, kein Vorab-Check).
        let mut writer = store.writer();
        writer
            .apply(&[
                restore(NOTE_A),
                Mutation::MoveObject {
                    view: VIEW.to_string(),
                    object: NOTE_A.to_string(),
                    x: 42.0,
                    y: 43.0,
                },
            ])
            .unwrap();
        drop(writer);

        let db = store.db();
        assert!(db.node(NOTE_A).unwrap().is_some());
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (42.0, 43.0));
        assert_eq!(
            (placement.w, placement.h, placement.z, placement.ord),
            (0.0, 0.0, 0, 0.0)
        );
        assert_eq!(
            store.actions(),
            [
                "seed",
                "object.delete",
                "placement.remove",
                "object.restore",
                "placement.set"
            ]
        );
    }

    /// Ein zweiter Raum **ohne** View: der Umzug muss ihm wie `Store.umzug`
    /// eine Canvas-View anlegen.
    const WS2: &str = "ws-2";

    fn umzug(
        object: &str,
        from: &str,
        to: &str,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    ) -> Mutation {
        Mutation::MoveObjectToWorkspace {
            object: object.to_string(),
            from_workspace: from.to_string(),
            to_workspace: to.to_string(),
            x,
            y,
            w,
            h,
        }
    }

    /// Legt den zweiten Raum an (bewusst ohne View).
    fn add_second_workspace(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "INSERT INTO workspaces VALUES(?1, ?2, ?3)",
            params![WS2, "Zielraum", SEED_TIME],
        )
        .unwrap();
    }

    #[test]
    fn umzug_verschiebt_objekt_fts_placement_und_kante() {
        let store = TempStore::new();
        add_second_workspace(&store.path);
        let mut writer = store.writer();
        // Die verbreiterte Notiz wandert mit ihren Massen; die Kante A->B
        // geht mit, sobald B ebenfalls im Zielraum steht.
        writer
            .apply(&[
                umzug(NOTE_A, WS, WS2, 10.0, 20.0, 500.0, 0.0),
                // B folgt nach: erst danach liegen beide Enden im Ziel.
                umzug(NOTE_B, WS, WS2, 30.0, 40.0, 0.0, 0.0),
            ])
            .unwrap();
        drop(writer);

        let db = store.db();
        assert_eq!(db.node(NOTE_A).unwrap().unwrap().workspace, WS2);
        assert_eq!(db.node(NOTE_B).unwrap().unwrap().workspace, WS2);
        // Der Zielraum hat jetzt eine Canvas-View (angelegt), im Quellraum
        // liegt keine Platzierung mehr.
        let ziel_view = db.canvas_view_id(WS2).unwrap().expect("View angelegt");
        let placement = db.placement(&ziel_view, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y), (10.0, 20.0));
        assert_eq!(placement.w, 500.0, "Breite wandert mit");
        assert!(db.placement(VIEW, NOTE_A).unwrap().is_none());
        // Die Kante liegt im Zielraum, sobald beide Enden dort sind.
        assert_eq!(db.relations(WS2).unwrap().len(), 1);
        assert!(db.relations(WS).unwrap().is_empty());
        // Die FTS-Zeile folgt dem Raum: im Quellraum ist sie weg.
        assert_eq!(db.search_fts(Some(WS2), "alpha", 10).unwrap().len(), 1);
        assert!(db.search_fts(Some(WS), "alpha", 10).unwrap().is_empty());
        drop(db);

        // Event im Zielraum, wie `Store.umzug`.
        let events = store.events();
        assert_eq!(
            events.iter().map(|(_, action, _)| action.as_str()).collect::<Vec<_>>(),
            ["seed", "object.move", "object.move"]
        );
        assert_eq!(events[1].0, WS2);
        let payload: Json = serde_json::from_str(&events[1].2).unwrap();
        assert_eq!(payload["id"], serde_json::json!(NOTE_A));
        assert_eq!(payload["von"], serde_json::json!(WS));
        assert_eq!(payload["nach"], serde_json::json!(WS2));
    }

    #[test]
    fn umzug_laesst_kanten_nach_draussen_im_quellraum() {
        let store = TempStore::new();
        add_second_workspace(&store.path);
        let mut writer = store.writer();
        // Nur A zieht um; B bleibt im Quellraum. Die Kante A->B hat danach
        // ein Ende je Raum und bleibt deshalb im Quellraum stehen.
        writer
            .apply(&[umzug(NOTE_A, WS, WS2, 1.0, 2.0, 0.0, 0.0)])
            .unwrap();
        drop(writer);

        let db = store.db();
        assert_eq!(db.relations(WS).unwrap().len(), 1, "Kante bleibt im Quellraum");
        assert!(db.relations(WS2).unwrap().is_empty());
        // Beide Objekte leben weiter — kein Datenverlust.
        assert_eq!(db.node(NOTE_B).unwrap().unwrap().workspace, WS);
        drop(db);
    }

    #[test]
    fn umzug_ist_reversibel_und_prueft_raum_und_zustand() {
        let store = TempStore::new();
        add_second_workspace(&store.path);
        // Der Rueckweg ist derselbe Umzug in die Gegenrichtung: danach steht
        // die Notiz wieder im Quellraum, an ihrer View und ihren Massen.
        let mut writer = store.writer();
        writer
            .apply(&[umzug(NOTE_A, WS, WS2, 10.0, 20.0, 500.0, 0.0)])
            .unwrap();
        let report = writer
            .apply(&[umzug(NOTE_A, WS2, WS, 10.0, 20.0, 500.0, 0.0)])
            .unwrap();
        assert_eq!(report.applied, 1);
        drop(writer);

        let db = store.db();
        assert_eq!(db.node(NOTE_A).unwrap().unwrap().workspace, WS);
        let placement = db.placement(VIEW, NOTE_A).unwrap().unwrap();
        assert_eq!((placement.x, placement.y, placement.w), (10.0, 20.0, 500.0));
        drop(db);

        let mut writer = store.writer();
        // Gleicher Quell- und Zielraum ist ein Denkfehler, kein No-Op.
        let err = writer
            .apply(&[umzug(NOTE_A, WS, WS, 1.0, 1.0, 0.0, 0.0)])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        // Ein unbekannter Zielraum rollt den Batch zurueck.
        let err = writer
            .apply(&[umzug(NOTE_A, WS, "ws-fehlt", 1.0, 1.0, 0.0, 0.0)])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownWorkspace(id) if id == "ws-fehlt"));
        // Ein falscher Quellraum ebenfalls (der Zettel liegt in WS).
        let err = writer
            .apply(&[umzug(NOTE_A, WS2, WS, 1.0, 1.0, 0.0, 0.0)])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        // Eine verworfene Notiz ist kein Umzugskandidat.
        writer.apply(&[tombstone(NOTE_A)]).unwrap();
        let err = writer
            .apply(&[umzug(NOTE_A, WS, WS2, 1.0, 1.0, 0.0, 0.0)])
            .unwrap_err();
        assert!(matches!(&err, CoreError::UnknownObject(id) if id == NOTE_A));
        // NaN-Koordinaten fallen vor allen Queries weg.
        let err = writer
            .apply(&[umzug(NOTE_B, WS, WS2, f64::NAN, 0.0, 0.0, 0.0)])
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        drop(writer);

        // Keiner der Fehlerfaelle hat geschrieben.
        assert_eq!(store.actions(), ["seed", "object.move", "object.move", "object.delete"]);
        let db = store.db();
        assert_eq!(db.node(NOTE_B).unwrap().unwrap().workspace, WS);
    }

    #[test]
    fn umzug_einer_bildnode_schreibt_keine_fts_zeile() {
        let store = TempStore::new();
        add_second_workspace(&store.path);
        {
            let conn = Connection::open(&store.path).unwrap();
            conn.execute(
                "INSERT INTO objects VALUES('bild', ?1, 'image', 'bild', ?2, ?2, 0)",
                params![WS, SEED_TIME],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO placements VALUES(?1, 'bild', 1.0, 2.0, 0.0, 0.0, 0, 0.0, 0)",
                params![VIEW],
            )
            .unwrap();
        }
        let mut writer = store.writer();
        // Bild-Nodes haben keine FTS-Zeile; `_fts_may_exist(kind, kind)` ist
        // fuer sie false, der Refresh entfaellt — wie in `Store.umzug`.
        writer
            .apply(&[umzug("bild", WS, WS2, 7.0, 8.0, 0.0, 0.0)])
            .unwrap();
        drop(writer);

        let db = store.db();
        assert_eq!(db.node("bild").unwrap().unwrap().workspace, WS2);
        // Die Platzierung ist mitgewandert und im Zielraum auffindbar; das
        // Test-Schema kennt `view_edges` nicht, deshalb ueber die Views statt
        // ueber `canvas_view`.
        let ziel_view = db.canvas_view_id(WS2).unwrap().expect("View im Zielraum");
        assert_eq!(
            db.placements(&ziel_view).unwrap().len(),
            1,
            "Placement ist mitgewandert"
        );
        // Im Quellraum ist das Bild weg — `NOTE_A` der Fixture bleibt dort.
        assert!(db.placement(VIEW, "bild").unwrap().is_none(), "Quell-View ohne das Bild");
        assert!(db.search_fts(None, "bild", 10).unwrap().is_empty());
    }
}
