//! Read-only Zugriff auf den vorhandenen Workbench-Store
//! (`.thoughtloom-data/store.sqlite3`).
//!
//! Dieses Modul oeffnet den Store **nur lesend**: die Verbindung wird im
//! SQLite-Read-Only-Modus geoeffnet (kein Anlegen, kein Schema-Update) und
//! zusaetzlich mit `PRAGMA query_only=1` gesichert. Nur wenn der Read-Only-
//! Open scheitert (eine WAL-Recovery braucht eine schreibende Verbindung),
//! wird mit Schreibrecht geoeffnet — dann begrenzt `query_only` die
//! Verbindung hart auf SELECTs. Eine Migration gibt es hier bewusst nicht;
//! ein zweiter, parallel laufender Zugriff auf den Store ist moeglich.
//! Die schreibende Seite ist [`crate::StoreWriter`] (eigene Datei, eigene
//! Verbindung); [`Database`] bleibt davon unberuehrt.
//!
//! Geladen wird vollstaendig in den RAM — das ist gewollt (RAM ist keine
//! Zielgroesse, Latenz und CPU schon).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value as Json;

use crate::error::{CoreError, Result};
use crate::model::{
    now_iso, resolve_rect, Camera, CanvasNode, CanvasView, Edge, Node, NodeKind, Placement, SearchHit,
    ViewInfo, Workspace, WorkspaceSnapshot,
};

/// Pfad des Stores relativ zum Arbeitsverzeichnis.
pub const DEFAULT_DB_REL_PATH: &str = ".thoughtloom-data/store.sqlite3";

/// Name der Canvas-View (`canvas_view_id` im Snapshot).
pub const CANVAS_VIEW_NAME: &str = "canvas";

/// FTS-Suche ueber alle Raeume (`f.workspace` wird nicht eingeschraenkt).
const SQL_SEARCH_ALL: &str = "SELECT o.id, o.workspace, o.kind, o.content, o.created, o.updated \
     FROM search_fts f JOIN objects o ON o.id=f.object_id \
     WHERE search_fts MATCH ?1 AND o.deleted=0 \
     ORDER BY rank LIMIT ?2";

/// FTS-Suche in einem Raum (`f.workspace` filtert auf den Raum).
const SQL_SEARCH_WORKSPACE: &str =
    "SELECT o.id, o.workspace, o.kind, o.content, o.created, o.updated \
     FROM search_fts f JOIN objects o ON o.id=f.object_id \
     WHERE search_fts MATCH ?1 AND f.workspace=?2 AND o.deleted=0 \
     ORDER BY rank LIMIT ?3";

/// Baut den FTS5-MATCH-Ausdruck fuer die Suche:
/// jedes Wort als Phrase mit Praefix-Stern, FTS5-konform in
/// Anfuehrungszeichen gefasst (eingebettete `"` verdoppelt). `None` fuer eine
/// leere Anfrage — die App liefert dafuer keine Treffer und keine Query.
pub fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|term| format!("\"{}\"*", term.replace('"', "\"\"")))
            .collect::<Vec<String>>()
            .join(" "),
    )
}

/// Ein geoeffneter, nur lesender Store.
///
/// Typischer Ablauf:
///
/// ```no_run
/// use thoughtloom_core::Database;
///
/// let db = Database::open_default()?;            // .thoughtloom-data/store.sqlite3
/// let snap = db.snapshot("main")?;               // ganzer Raum im RAM
/// let view = db.canvas_view("main")?;            // zeichenfertige Canvas-Projektion
/// println!("{} Nodes, Kamera {:?}", view.len(), view.camera);
/// # Ok::<(), thoughtloom_core::CoreError>(())
/// ```
pub struct Database {
    conn: Connection,
    path: PathBuf,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.path)
            .field("read_only", &true)
            .finish()
    }
}

impl Database {
    /// Oeffnet den Store unter `path` explizit (read-only).
    ///
    /// Fehlt die Datei, kommt [`CoreError::StoreNotFound`]; ist sie keine
    /// Store-Datenbank, [`CoreError::Schema`].
    pub fn open(path: impl AsRef<Path>) -> Result<Database> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            return Err(CoreError::StoreNotFound(path));
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let conn = match Connection::open_with_flags(&path, flags) {
            Ok(conn) => conn,
            Err(err) => {
                // Gleiche Regel wie im Modulkopf: eine WAL-Recovery
                // verlangt eine schreibende Verbindung. Der Fallback bleibt
                // durch `PRAGMA query_only=1` hart auf SELECTs begrenzt
                // (CREATE ist nicht gesetzt, die Datei existiert bereits).
                let fallback =
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI;
                Connection::open_with_flags(&path, fallback).map_err(|_| CoreError::Sqlite(err))?
            }
        };
        // Doppelte Absicherung gegen versehentliche Schreibpfade; der
        // busy_timeout faengt kurze Schreib-Locks der Workbench ab.
        conn.execute_batch("PRAGMA query_only=1; PRAGMA busy_timeout=2000;")?;
        let db = Database { conn, path };
        db.require_schema()?;
        Ok(db)
    }

    /// Oeffnet den Store am Standardpfad im **aktuellen Arbeitsverzeichnis**:
    /// `.thoughtloom-data/store.sqlite3`.
    pub fn open_default() -> Result<Database> {
        Database::open(DEFAULT_DB_REL_PATH)
    }

    /// Der geoeffnete Pfad.
    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    /// Roh-Verbindung fuer crate-interne Leser (z. B. [`crate::workspace_io`]).
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Immer `true`: dieser Reader liest ausschliesslich (`PRAGMA
    /// query_only=1`), auch wenn der Store im WAL-Fallback mit Schreibrecht
    /// geoeffnet wurde. Geschrieben wird nur ueber [`crate::StoreWriter`].
    pub fn read_only(&self) -> bool {
        true
    }

    /// `PRAGMA user_version` des Stores (die Schema-Version).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", params![], |row| row.get::<_, i64>(0))?)
    }

    fn require_schema(&self) -> Result<()> {
        for table in ["objects", "attributes", "placements", "views", "relations", "workspaces"] {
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

    // ------------------------------------------------------------- Raeume

    /// Alle Raeume, aelteste zuerst.
    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, created FROM workspaces ORDER BY created")?;
        let rows = stmt.query_map(params![], |row| {
            Ok(Workspace {
                id: row.get(0)?,
                name: row.get(1)?,
                created: row.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Ein Raum per ID.
    pub fn workspace(&self, id: &str) -> Result<Workspace> {
        self.conn
            .query_row(
                "SELECT id, name, created FROM workspaces WHERE id=?1",
                params![id],
                |row| {
                    Ok(Workspace {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        created: row.get(2)?,
                    })
                },
            )
            .map_err(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => CoreError::UnknownWorkspace(id.to_string()),
                other => CoreError::Sqlite(other),
            })
    }

    /// Neuen Raum samt Canvas-View anlegen; gibt die Workspace-ID zurueck.
    ///
    /// Der Name muss **eindeutig** sein: existiert er schon (auch bei
    /// geloeschten Raeumen), kommt `CoreError::DuplicateWorkspace(name)`.
    /// Ein leerer Name ist `CoreError::InvalidMutation`.
    pub fn add_workspace(&self, name: &str) -> Result<String, CoreError> {
        // Leerzeichen tragen keinen Raumnamen: wie `switch_workspace` zaehlt
        // nur der getrimmte Rest, Leere ist keine gueltige Mutation.
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidMutation("Raumname fehlt".to_string()));
        }
        // `workspaces` kennt kein `deleted`: jeder vorhandene Name sperrt,
        // auch ein verworfener Raum bleibt eindeutig.
        let belegt: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM workspaces WHERE name=?1",
                params![trimmed],
                |row| row.get(0),
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        if belegt.is_some() {
            return Err(CoreError::DuplicateWorkspace(trimmed.to_string()));
        }
        // IDs und Zeit wie im uebrigen Store (uuid4, ISO-Sekunden): ein
        // Zeitstempel fuer beide Zeilen, damit `created` nicht driftet.
        let ws_id = uuid::Uuid::new_v4().to_string();
        let view_id = uuid::Uuid::new_v4().to_string();
        let now = now_iso();
        // Die Leseverbindung ist `query_only`/read-only: geschrieben wird ueber
        // einen eigenen schreibenden Griff auf denselben Pfad, damit der Reader
        // seinen Schutz behaelt.
        let mut wconn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_URI,
        )?;
        wconn.execute_batch("PRAGMA busy_timeout=5000;")?;
        let tx = wconn.transaction()?;
        tx.execute(
            "INSERT INTO workspaces VALUES(?1, ?2, ?3)",
            params![ws_id, trimmed, now],
        )?;
        // Canvas-View wie der Seed der Workspace-Tests: Name `canvas`, Grid an.
        tx.execute(
            "INSERT INTO views VALUES(?1, ?2, 'canvas', '{\"grid\": true}', ?3, 0)",
            params![view_id, ws_id, now],
        )?;
        tx.commit()?;
        Ok(ws_id)
    }

    // -------------------------------------------------------------- Views

    /// Alle lebenden Views eines Raums, aelteste zuerst.
    pub fn views(&self, workspace: &str) -> Result<Vec<ViewInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, config FROM views \
             WHERE workspace=?1 AND deleted=0 ORDER BY created",
        )?;
        let rows = stmt.query_map(params![workspace], |row| {
            let config: String = row.get(2)?;
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, config))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, config) = row?;
            out.push(ViewInfo {
                id,
                name,
                config: parse_config(&config)?,
            });
        }
        Ok(out)
    }

    /// Die Canvas-View eines Raums: erste View namens `canvas`, sonst die
    /// aelteste View. `None`, wenn der Raum keine View hat.
    pub fn canvas_view_id(&self, workspace: &str) -> Result<Option<String>> {
        let views = self.views(workspace)?;
        Ok(views
            .iter()
            .find(|v| v.name == CANVAS_VIEW_NAME)
            .or_else(|| views.first())
            .map(|v| v.id.clone()))
    }

    /// Eine einzelne View (auch eine geloeschte, fuer Diagnose).
    pub fn view(&self, view_id: &str) -> Result<Option<ViewInfo>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, name, config FROM views WHERE id=?1",
                params![view_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        match row {
            None => Ok(None),
            Some((id, name, config)) => Ok(Some(ViewInfo {
                id,
                name,
                config: parse_config(&config)?,
            })),
        }
    }

    // ------------------------------------------------------------ Objekte

    /// Alle lebenden Objekte eines Raums, wie in der DB (`created`).
    pub fn objects(&self, workspace: &str) -> Result<Vec<Node>> {
        let attrs = self.attributes_all()?;
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, content, created, updated FROM objects \
             WHERE workspace=?1 AND deleted=0 ORDER BY created",
        )?;
        let rows = stmt.query_map(params![workspace], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, content, created, updated) = row?;
            let node_attrs = attrs.get(&id).cloned().unwrap_or_default();
            out.push(Node::new(
                id,
                workspace.to_string(),
                NodeKind::from_db(&kind),
                content,
                created,
                updated,
                node_attrs,
            ));
        }
        Ok(out)
    }

    /// Ein einzelnes lebendes Objekt.
    pub fn node(&self, object_id: &str) -> Result<Option<Node>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, workspace, kind, content, created, updated FROM objects \
                 WHERE id=?1 AND deleted=0",
                params![object_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        let Some((id, workspace, kind, content, created, updated)) = row else {
            return Ok(None);
        };
        let attrs = self.attrs_of(&id)?;
        Ok(Some(Node::new(
            id,
            workspace,
            NodeKind::from_db(&kind),
            content,
            created,
            updated,
            attrs,
        )))
    }

    /// Alle Attribute **aller** Objekte in einem Rutsch (eine Query statt
    /// einer pro Node — bei 10^4+ Objekten der guenstigere Weg).
    pub fn attributes_all(&self) -> Result<HashMap<String, HashMap<String, String>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT object_id, key, value FROM attributes")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
        for row in rows {
            let (oid, key, value) = row?;
            out.entry(oid).or_default().insert(key, value);
        }
        Ok(out)
    }

    /// Attribute eines Objekts (auch von Tombstones — wie `Store.get_attrs`).
    pub fn attrs_of(&self, object_id: &str) -> Result<HashMap<String, String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM attributes WHERE object_id=?1")?;
        let rows = stmt.query_map(params![object_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (key, value) = row?;
            out.insert(key, value);
        }
        Ok(out)
    }

    // --------------------------------------------------------- Platzierungen

    /// Alle Platzierungen einer View in **Zeichenreihenfolge**
    /// (`ord`, danach Einfuege-Reihenfolge = `rowid`).
    pub fn placements(&self, view_id: &str) -> Result<Vec<(String, Placement)>> {
        let mut stmt = self.conn.prepare(
            "SELECT object_id, x, y, w, h, z, ord, collapsed FROM placements \
             WHERE view_id=?1 ORDER BY ord, rowid",
        )?;
        let rows = stmt.query_map(params![view_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Placement {
                    x: row.get(1)?,
                    y: row.get(2)?,
                    w: row.get(3)?,
                    h: row.get(4)?,
                    z: row.get(5)?,
                    ord: row.get(6)?,
                    collapsed: row.get::<_, i64>(7)? != 0,
                },
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Eine einzelne Platzierung (`view_id` + `object_id`).
    pub fn placement(&self, view_id: &str, object_id: &str) -> Result<Option<Placement>> {
        Ok(self
            .conn
            .query_row(
                "SELECT x, y, w, h, z, ord, collapsed FROM placements \
                 WHERE view_id=?1 AND object_id=?2",
                params![view_id, object_id],
                |row| {
                    Ok(Placement {
                        x: row.get(0)?,
                        y: row.get(1)?,
                        w: row.get(2)?,
                        h: row.get(3)?,
                        z: row.get(4)?,
                        ord: row.get(5)?,
                        collapsed: row.get::<_, i64>(6)? != 0,
                    })
                },
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?)
    }
    /// Der Raum, zu dem eine View gehoert (`views.workspace`, ohne
    /// `deleted`-Filter — auch geloeschte Views werden zugeordnet).
    pub fn workspace_of_view(&self, view_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT workspace FROM views WHERE id=?1",
                params![view_id],
                |row| row.get::<_, String>(0),
            )
            .map(Some)
            .or_else(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?)
    }

    // ------------------------------------------------------------- Kanten

    /// Alle lebenden Relationen eines Raums.
    pub fn relations(&self, workspace: &str) -> Result<Vec<Edge>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, source, predicate, target, created, cascaded FROM relations \
             WHERE workspace=?1 AND deleted=0 ORDER BY created",
        )?;
        let rows = stmt.query_map(params![workspace], |row| {
            Ok(Edge {
                id: row.get(0)?,
                workspace: workspace.to_string(),
                source: row.get(1)?,
                predicate: row.get(2)?,
                target: row.get(3)?,
                created: row.get(4)?,
                cascaded: row.get::<_, i64>(5)? != 0,
                style: None,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Styles einer View aus `view_edges` (`relation_id` -> Style-JSON).
    pub fn view_edge_styles(&self, view_id: &str) -> Result<HashMap<String, Json>> {
        let mut stmt = self
            .conn
            .prepare("SELECT relation_id, style FROM view_edges WHERE view_id=?1")?;
        let rows = stmt.query_map(params![view_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (rid, style) = row?;
            out.insert(rid, parse_config(&style)?);
        }
        Ok(out)
    }

    // ------------------------------------------------------ Momentaufnahmen

    /// Vollstaendiger Inhalt eines Raums (alle Objekte, Relationen, Views,
    /// Kamera) — die Basis fuer [`Database::canvas_view`] und fuer alles,
    /// was der Renderer ausserhalb des sichtbaren Ausschnitts braucht.
    pub fn snapshot(&self, workspace: &str) -> Result<WorkspaceSnapshot> {
        let ws = self.workspace(workspace)?;
        let views = self.views(workspace)?;
        let canvas = views
            .iter()
            .find(|v| v.name == CANVAS_VIEW_NAME)
            .or_else(|| views.first());
        let camera = canvas
            .map(|v| camera_from_config(&v.config))
            .unwrap_or_default();
        Ok(WorkspaceSnapshot {
            workspace: ws.id,
            name: ws.name,
            created: ws.created,
            canvas_view_id: canvas.map(|v| v.id.clone()),
            camera,
            nodes: self.objects(workspace)?,
            edges: self.relations(workspace)?,
            views,
        })
    }

    /// Die Canvas-View eines Raums, zeichenfertig: platzierte Nodes in
    /// Zeichenreihenfolge plus die Relationen, deren **beide** Enden
    /// platziert sind (Kanten ohne Gegenueber wegzulassen ist die Regel der
    /// Kartei und des Canvas).
    pub fn canvas_view(&self, workspace: &str) -> Result<CanvasView> {
        match self.canvas_view_id(workspace)? {
            Some(view_id) => self.canvas_view_by_id(&view_id),
            None => Err(CoreError::NoCanvasView(workspace.to_string())),
        }
    }

    /// Eine beliebige View, zeichenfertig aufbereitet.
    pub fn canvas_view_by_id(&self, view_id: &str) -> Result<CanvasView> {
        let view = self
            .view(view_id)?
            .ok_or_else(|| CoreError::UnknownView(view_id.to_string()))?;
        let workspace = self
            .workspace_of_view(view_id)?
            .ok_or_else(|| CoreError::UnknownView(view_id.to_string()))?;

        let placements = self.placements(view_id)?;
        let objects: HashMap<String, Node> = self
            .objects(&workspace)?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();

        let mut nodes = Vec::with_capacity(placements.len());
        for (oid, placement) in placements {
            // Objekt geloescht oder fremder Raum: Placement faellt weg
            // (kein Platzhalter, keine erfundene Geometrie).
            let Some(node) = objects.get(&oid) else {
                continue;
            };
            let rect = resolve_rect(node, &placement);
            nodes.push(CanvasNode {
                node: node.clone(),
                placement,
                rect,
            });
        }

        let mut edges = self.relations(&workspace)?;
        let present: std::collections::HashSet<&str> =
            nodes.iter().map(|n| n.node.id.as_str()).collect();
        edges.retain(|e| present.contains(e.source.as_str()) && present.contains(e.target.as_str()));
        let styles = self.view_edge_styles(view_id)?;
        for edge in &mut edges {
            if let Some(style) = styles.get(&edge.id) {
                edge.style = Some(style.clone());
            }
        }

        Ok(CanvasView {
            view_id: view.id,
            workspace,
            name: view.name,
            camera: camera_from_config(&view.config),
            config: view.config,
            nodes,
            edges,
        })
    }


    /// Die Kamera einer View aus `config.last_pose` (Standard, wenn keine
    /// Pose gespeichert ist).
    pub fn camera_of_view(&self, view_id: &str) -> Result<Option<Camera>> {
        Ok(self
            .view(view_id)?
            .map(|v| camera_from_config(&v.config)))
    }

    // --------------------------------------------------------------- Suche

    /// Volltextsuche ueber die FTS5-Tabelle `search_fts` — dieselbe Semantik
    /// wie [`match_expression`]: jedes Wort der Anfrage
    /// matcht als Praefix, Treffer kommen in `rank`-Reihenfolge (bm25),
    /// geloeschte Objekte fallen weg.
    ///
    /// `workspace = None` sucht ueber alle Raeume (der Treffer nennt seinen
    /// Raum), `Some(raum)` nur dort. Eine leere Anfrage liefert keine Treffer.
    /// Gelesen wird ausschliesslich — auch diese Verbindung ist auf SELECTs
    /// begrenzt (`PRAGMA query_only=1`).
    pub fn search_fts(
        &self,
        workspace: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        let Some(match_expr) = match_expression(query) else {
            return Ok(Vec::new());
        };
        let limit = limit as i64;
        let mut hits = Vec::new();
        match workspace {
            None => {
                let mut stmt = self.conn.prepare(SQL_SEARCH_ALL)?;
                let rows = stmt.query_map(params![match_expr, limit], row_to_search_hit)?;
                for row in rows {
                    hits.push(row?);
                }
            }
            Some(workspace) => {
                let mut stmt = self.conn.prepare(SQL_SEARCH_WORKSPACE)?;
                let rows =
                    stmt.query_map(params![match_expr, workspace, limit], row_to_search_hit)?;
                for row in rows {
                    hits.push(row?);
                }
            }
        }
        Ok(hits)
    }
}

/// Eine `objects`-Zeile zum FTS-Treffer als [`SearchHit`].
fn row_to_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    Ok(SearchHit {
        object_id: row.get(0)?,
        workspace: row.get(1)?,
        kind: row.get(2)?,
        content: row.get(3)?,
        created: row.get(4)?,
        updated: row.get(5)?,
    })
}

/// Config-Schluessel der Bookmark-Slots 1-9
/// (`bookmark_1` … `bookmark_9`).
///
/// Die Slots liegen als Pose-Dicts in `views.config` — kein eigenes Schema,
/// dieselbe Konvention wie `last_pose`.
pub const BOOKMARK_KEYS: [&str; 9] = [
    "bookmark_1",
    "bookmark_2",
    "bookmark_3",
    "bookmark_4",
    "bookmark_5",
    "bookmark_6",
    "bookmark_7",
    "bookmark_8",
    "bookmark_9",
];

/// Config-Schluessel eines Bookmark-Slots (`1`–`9`), sonst `None`.
pub fn bookmark_key(slot: u8) -> Option<&'static str> {
    BOOKMARK_KEYS.get(usize::from(slot).checked_sub(1)?).copied()
}

/// Liest die Pose unter `key` aus einer View-Config (`{"x","y","z"}` wie
/// [`Camera::to_pose`]). `None`, wenn der Schluessel fehlt oder die Werte
/// unbrauchbar sind: fehlendes `x`/`y`, nicht-endliche Zahl oder Zoom <= 0.
///
/// Ein fehlendes `z` gilt als Zoom 1 (dieselbe Toleranz wie
/// [`camera_from_config`]).
pub fn pose_from_config(config: &Json, key: &str) -> Option<Camera> {
    let pose = config.get(key)?;
    let x = pose.get("x").and_then(Json::as_f64)?;
    let y = pose.get("y").and_then(Json::as_f64)?;
    let z = pose.get("z").and_then(Json::as_f64).unwrap_or(1.0);
    if !x.is_finite() || !y.is_finite() || !z.is_finite() || z <= 0.0 {
        return None;
    }
    Some(Camera::from_pose(x, y, z))
}

/// Liest die Kamera aus einer View-Config; fehlende oder unbrauchbare
/// `last_pose` ergibt die Standardkamera (Zoom 1, Ursprung).
pub fn camera_from_config(config: &Json) -> Camera {
    let pose = config.get("last_pose");
    let x = pose.and_then(|p| p.get("x")).and_then(Json::as_f64);
    let y = pose.and_then(|p| p.get("y")).and_then(Json::as_f64);
    let z = pose.and_then(|p| p.get("z")).and_then(Json::as_f64);
    match (x, y, z) {
        (Some(x), Some(y), Some(z)) => Camera::from_pose(x, y, z),
        (Some(x), Some(y), None) => Camera::new(crate::model::Point::new(x, y), 1.0),
        _ => Camera::default(),
    }
}

/// Parst eine Config-/Style-Spalte; leere Strings (auch nur Leerzeichen)
/// ergeben ein leeres Objekt.
/// Auch der [`crate::StoreWriter`] nutzt das fuer `views.config`.
pub(crate) fn parse_config(raw: &str) -> Result<Json> {
    if raw.trim().is_empty() {
        return Ok(Json::Object(serde_json::Map::new()));
    }
    Ok(serde_json::from_str(raw)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Schema v6 wie der Writer-Test, plus `view_edges` fuer `canvas_view`:
    /// ohne die Tabelle bricht `view_edge_styles` beim Lesen ab.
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

    /// Leerer Store in einer Temp-Datei: `Database` oeffnet ihn read-only,
    /// `add_workspace` schreibt ueber einen eigenen schreibenden Griff.
    struct TempDb {
        path: PathBuf,
    }

    impl TempDb {
        fn new() -> TempDb {
            let path = std::env::temp_dir()
                .join(format!("thoughtloom-db-{}.sqlite3", uuid::Uuid::new_v4()));
            {
                let conn = Connection::open(&path).unwrap();
                conn.execute_batch(TEST_SCHEMA).unwrap();
            }
            TempDb { path }
        }

        fn open(&self) -> Database {
            Database::open(&self.path).unwrap()
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[test]
    fn add_workspace_legt_raum_und_view_an() {
        let store = TempDb::new();
        let db = store.open();
        let name = "Neuer Raum";
        let ws_id = db.add_workspace(name).unwrap();
        assert!(!ws_id.is_empty());
        // Der Raum steht danach in der Raumliste (ID und Name stimmen).
        let found = db.workspaces().unwrap();
        assert!(found.iter().any(|w| w.id == ws_id && w.name == name));
        // Die neue Canvas-View ist sofort zeichenfertig (kein `NoCanvasView`).
        let view = db.canvas_view(&ws_id).unwrap();
        assert!(!view.view_id.is_empty());
    }

    #[test]
    fn add_workspace_lehnt_doppelten_namen_ab() {
        let store = TempDb::new();
        let db = store.open();
        db.add_workspace("Doppelt").unwrap();
        let err = db.add_workspace("Doppelt").unwrap_err();
        assert!(matches!(err, CoreError::DuplicateWorkspace(_)));
    }

    #[test]
    fn add_workspace_lehnt_leeren_namen_ab() {
        let store = TempDb::new();
        let db = store.open();
        for leer in ["", "   "] {
            let err = db.add_workspace(leer).unwrap_err();
            assert!(matches!(err, CoreError::InvalidMutation(_)), "{leer:?}: {err:?}");
        }
    }
}
