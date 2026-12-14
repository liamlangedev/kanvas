//! Workspace-Export/Import als selbstbeschreibendes JSON (Schema v2).
//!
//! Das Exportformat traegt die [`EXPORT_SCHEMA_VERSION`] (2); der Name weicht
//! ab, weil [`crate::SCHEMA_VERSION`] bereits die Store-Schema-Version v6
//! bezeichnet.
//!
//! Format:
//! `schema_version`/`exported`/`workspace` plus `objects`, `attributes`,
//! `relations`, `sequences`, `views`, `placements`, `relation_roles`,
//! `view_edges`. Die Zeilen sind hier typisierte Structs mit exakt den
//! DB-Spaltennamen als JSON-Schluesseln (einzige Ausnahme: `attributes.type`
//! heisst im Struct `value_type`, weil `type` ein Rust-Schluesselwort ist).
//!
//! Verhalten bei Sonderfaellen (bewusst, an das Rust-Schema angepasst):
//! * Tabellen, die es im Store nicht gibt (`sequences`, `relation_roles`,
//!   `view_edges` sind kein Pflichtteil des v6-Writers), exportieren als
//!   leere Liste statt zu scheitern; beim Import werden ihre Zeilen dann als
//!   `skipped` gemeldet statt abzubrechen.
//! * `relations.cascaded` fehlt in Alt-Stores ohne die v1.3-Migration —
//!   gelesen wie geschrieben wird dann mit Default `0`.
//! * `sequences.workspace` wird auf den Ziel-Workspace umgebogen.
//! * Lebende Notizen bekommen beim Import ihre `search_fts`-Zeile (wie
//!   [`crate::Mutation::SpawnObject`]) und der Import schreibt ein
//!   `workspace.import`-Event.
//!
//! Der Import ist **atomar** (eine `IMMEDIATE`-Transaktion wie
//! [`crate::StoreWriter::apply`]): jeder Fehler rollt alles zurueck. Alle
//! Objekt-/Relations-/View-IDs werden neu vergeben (uuid4) und konsistent
//! remappt — auch `relation_roles` (reifizierte Relation = Objekt-ID) und
//! `view_edges` (neue Relations-ID). Zeilen mit fremden Referenzen fallen
//! weg und landen in [`ImportReport::skipped`].

use std::collections::HashMap;

use rusqlite::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::model::now_iso;
use crate::writer::StoreWriter;

/// Schema-Version des Exportformats.
pub const EXPORT_SCHEMA_VERSION: i64 = 2;

/// Eine `objects`-Zeile (inkl. Tombstone-Flag — der Export filtert
/// `deleted` nicht weg).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ObjectRow {
    pub id: String,
    pub workspace: String,
    pub kind: String,
    pub content: String,
    pub created: String,
    pub updated: String,
    pub deleted: i64,
}

/// Eine `attributes`-Zeile (`value_type` = DB-Spalte `type`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttributeRow {
    pub object_id: String,
    pub key: String,
    pub value: String,
    #[serde(rename = "type")]
    pub value_type: String,
}

/// Eine `relations`-Zeile (`cascaded` defaultet fuer Alt-Stores ohne v1.3-Migration).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RelationRow {
    pub id: String,
    pub workspace: String,
    pub source: String,
    pub predicate: String,
    pub target: String,
    pub created: String,
    pub deleted: i64,
    #[serde(default)]
    pub cascaded: i64,
}

/// Eine `sequences`-Zeile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequenceRow {
    pub container_id: String,
    pub member_id: String,
    pub ord: f64,
    pub workspace: String,
}

/// Eine `views`-Zeile (`config` roh, wie in der DB).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewRow {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub config: String,
    pub created: String,
    pub deleted: i64,
}

/// Eine `placements`-Zeile (Geometrie roh, `x`/`y` = obere linke Ecke).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacementRow {
    pub view_id: String,
    pub object_id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub z: i64,
    pub ord: f64,
    pub collapsed: i64,
}

/// Eine `relation_roles`-Zeile (Schema 2): `relation_id` ist die **Objekt**-ID
/// der reifizierten Relation (per `objects`-Join).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RelationRoleRow {
    pub relation_id: String,
    pub role: String,
    pub object_id: String,
    pub ord: i64,
}

/// Eine `view_edges`-Zeile (Schema 2, `style` roh).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewEdgeRow {
    pub view_id: String,
    pub relation_id: String,
    pub style: String,
}

/// Der komplette Export eines Workspaces (JSON-faehig).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceExport {
    pub schema_version: i64,
    pub exported: String,
    pub workspace: String,
    pub objects: Vec<ObjectRow>,
    pub attributes: Vec<AttributeRow>,
    pub relations: Vec<RelationRow>,
    #[serde(default)]
    pub sequences: Vec<SequenceRow>,
    #[serde(default)]
    pub views: Vec<ViewRow>,
    #[serde(default)]
    pub placements: Vec<PlacementRow>,
    #[serde(default)]
    pub relation_roles: Vec<RelationRoleRow>,
    #[serde(default)]
    pub view_edges: Vec<ViewEdgeRow>,
}

/// Neu vergebene IDs eines Imports (alt -> neu).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdMap {
    pub objects: HashMap<String, String>,
    pub relations: HashMap<String, String>,
    pub views: HashMap<String, String>,
}

/// Ergebnis eines Imports: Zaehler je Kategorie, verworfene Zeilen und das
/// ID-Mapping (alt -> neu).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    pub objects: usize,
    pub attributes: usize,
    pub relations: usize,
    pub sequences: usize,
    pub views: usize,
    pub placements: usize,
    pub relation_roles: usize,
    pub view_edges: usize,
    pub skipped: Vec<String>,
    pub id_map: IdMap,
}

/// Aktueller UTC-Zeitstempel als ISO-String mit Sekundengenauigkeit
/// (`YYYY-MM-DDTHH:MM:SS+00:00`).
fn utc_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type IN ('table', 'virtual') AND name=?1",
            params![table],
            |row| row.get(0),
        )
        .map(Some)
        .or_else(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })?;
    Ok(found.is_some())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map(params![], |row| row.get::<_, String>(1))?;
    for row in rows {
        if row? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_objects(conn: &Connection, workspace: &str) -> Result<Vec<ObjectRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, workspace, kind, content, created, updated, deleted \
         FROM objects WHERE workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(ObjectRow {
            id: row.get(0)?,
            workspace: row.get(1)?,
            kind: row.get(2)?,
            content: row.get(3)?,
            created: row.get(4)?,
            updated: row.get(5)?,
            deleted: row.get(6)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_attributes(conn: &Connection, workspace: &str) -> Result<Vec<AttributeRow>> {
    let mut stmt = conn.prepare(
        "SELECT a.object_id, a.key, a.value, a.type FROM attributes a \
         JOIN objects o ON o.id=a.object_id WHERE o.workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(AttributeRow {
            object_id: row.get(0)?,
            key: row.get(1)?,
            value: row.get(2)?,
            value_type: row.get(3)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_relations(conn: &Connection, workspace: &str) -> Result<Vec<RelationRow>> {
    if has_column(conn, "relations", "cascaded")? {
        let mut stmt = conn.prepare(
            "SELECT id, workspace, source, predicate, target, created, deleted, cascaded \
             FROM relations WHERE workspace=?1",
        )?;
        let rows = stmt.query_map(params![workspace], |row| {
            Ok(RelationRow {
                id: row.get(0)?,
                workspace: row.get(1)?,
                source: row.get(2)?,
                predicate: row.get(3)?,
                target: row.get(4)?,
                created: row.get(5)?,
                deleted: row.get(6)?,
                cascaded: row.get(7)?,
            })
        })?;
        return rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite);
    }
    let mut stmt = conn.prepare(
        "SELECT id, workspace, source, predicate, target, created, deleted \
         FROM relations WHERE workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(RelationRow {
            id: row.get(0)?,
            workspace: row.get(1)?,
            source: row.get(2)?,
            predicate: row.get(3)?,
            target: row.get(4)?,
            created: row.get(5)?,
            deleted: row.get(6)?,
            cascaded: 0,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_sequences(conn: &Connection, workspace: &str) -> Result<Vec<SequenceRow>> {
    let mut stmt = conn.prepare(
        "SELECT s.container_id, s.member_id, s.ord, s.workspace FROM sequences s \
         JOIN objects o ON o.id=s.container_id WHERE o.workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(SequenceRow {
            container_id: row.get(0)?,
            member_id: row.get(1)?,
            ord: row.get(2)?,
            workspace: row.get(3)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_views(conn: &Connection, workspace: &str) -> Result<Vec<ViewRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, workspace, name, config, created, deleted \
         FROM views WHERE workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(ViewRow {
            id: row.get(0)?,
            workspace: row.get(1)?,
            name: row.get(2)?,
            config: row.get(3)?,
            created: row.get(4)?,
            deleted: row.get(5)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_placements(conn: &Connection, workspace: &str) -> Result<Vec<PlacementRow>> {
    let mut stmt = conn.prepare(
        "SELECT p.view_id, p.object_id, p.x, p.y, p.w, p.h, p.z, p.ord, p.collapsed \
         FROM placements p JOIN views v ON v.id=p.view_id WHERE v.workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(PlacementRow {
            view_id: row.get(0)?,
            object_id: row.get(1)?,
            x: row.get(2)?,
            y: row.get(3)?,
            w: row.get(4)?,
            h: row.get(5)?,
            z: row.get(6)?,
            ord: row.get(7)?,
            collapsed: row.get(8)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_relation_roles(conn: &Connection, workspace: &str) -> Result<Vec<RelationRoleRow>> {
    let mut stmt = conn.prepare(
        "SELECT rr.relation_id, rr.role, rr.object_id, rr.ord FROM relation_roles rr \
         JOIN objects o ON o.id=rr.relation_id WHERE o.workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(RelationRoleRow {
            relation_id: row.get(0)?,
            role: row.get(1)?,
            object_id: row.get(2)?,
            ord: row.get(3)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

fn read_view_edges(conn: &Connection, workspace: &str) -> Result<Vec<ViewEdgeRow>> {
    let mut stmt = conn.prepare(
        "SELECT ve.view_id, ve.relation_id, ve.style FROM view_edges ve \
         JOIN views v ON v.id=ve.view_id WHERE v.workspace=?1",
    )?;
    let rows = stmt.query_map(params![workspace], |row| {
        Ok(ViewEdgeRow {
            view_id: row.get(0)?,
            relation_id: row.get(1)?,
            style: row.get(2)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>().map_err(CoreError::Sqlite)
}

/// Zieht den kompletten Workspace als selbstbeschreibendes Dict (wie
/// `workspace_io.export_workspace`). Optionale Tabellen, die es im Store
/// nicht gibt, ergeben leere Listen.
pub fn export_workspace(db: &Database, workspace: &str) -> Result<WorkspaceExport> {
    let conn = db.conn();
    Ok(WorkspaceExport {
        schema_version: EXPORT_SCHEMA_VERSION,
        exported: utc_now(),
        workspace: workspace.to_string(),
        objects: read_objects(conn, workspace)?,
        attributes: read_attributes(conn, workspace)?,
        relations: read_relations(conn, workspace)?,
        sequences: if table_exists(conn, "sequences")? {
            read_sequences(conn, workspace)?
        } else {
            Vec::new()
        },
        views: read_views(conn, workspace)?,
        placements: read_placements(conn, workspace)?,
        relation_roles: if table_exists(conn, "relation_roles")? {
            read_relation_roles(conn, workspace)?
        } else {
            Vec::new()
        },
        view_edges: if table_exists(conn, "view_edges")? {
            read_view_edges(conn, workspace)?
        } else {
            Vec::new()
        },
    })
}

/// Serialisiert einen Export (wie `workspace_io.to_json`).
pub fn export_to_json(data: &WorkspaceExport) -> Result<String> {
    Ok(serde_json::to_string_pretty(data)?)
}

/// Parst einen Export (wie `workspace_io.from_json`): kein Dict ohne
/// `schema_version`, nichts Neueres als Schema 2.
pub fn export_from_json(text: &str) -> Result<WorkspaceExport> {
    let data: WorkspaceExport = serde_json::from_str(text)?;
    if data.schema_version > EXPORT_SCHEMA_VERSION {
        return Err(CoreError::Schema(format!(
            "Export ist neuer (schema {} > {EXPORT_SCHEMA_VERSION})",
            data.schema_version
        )));
    }
    Ok(data)
}

/// Importiert einen Export in den **bestehenden** Ziel-Workspace: alle IDs
/// werden neu vergeben und konsistent remappt, Objekte vor allen abhaengigen
/// Zeilen eingefuegt. Zeilen mit fremden Referenzen fallen weg und landen in
/// `skipped`. Atomar: jeder Fehler rollt die Transaktion zurueck.
pub fn import_workspace(
    writer: &mut StoreWriter,
    data: &WorkspaceExport,
    target_workspace: &str,
) -> Result<ImportReport> {
    if data.schema_version != EXPORT_SCHEMA_VERSION {
        return Err(CoreError::Schema(format!(
            "workspace-import: schema {} wird nicht unterstuetzt (erwartet {EXPORT_SCHEMA_VERSION})",
            data.schema_version
        )));
    }
    let has_sequences = table_exists(writer.conn(), "sequences")?;
    let has_roles = table_exists(writer.conn(), "relation_roles")?;
    let has_edges = table_exists(writer.conn(), "view_edges")?;
    let has_events = table_exists(writer.conn(), "events")?;
    let has_fts = table_exists(writer.conn(), "search_fts")?;
    let relations_have_cascaded = has_column(writer.conn(), "relations", "cascaded")?;
    let target_ok: Option<i64> = writer
        .conn()
        .query_row(
            "SELECT 1 FROM workspaces WHERE id=?1",
            params![target_workspace],
            |row| row.get(0),
        )
        .map(Some)
        .or_else(|err| match err {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })?;
    if target_ok.is_none() {
        return Err(CoreError::UnknownWorkspace(target_workspace.to_string()));
    }

    let mut object_map: HashMap<String, String> = HashMap::with_capacity(data.objects.len());
    for obj in &data.objects {
        object_map.insert(obj.id.clone(), uuid::Uuid::new_v4().to_string());
    }
    let mut view_map: HashMap<String, String> = HashMap::with_capacity(data.views.len());
    for view in &data.views {
        view_map.insert(view.id.clone(), uuid::Uuid::new_v4().to_string());
    }

    let tx = writer
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut report = ImportReport::default();

    // 1) Objekte zuerst (alle abhaengigen Zeilen verweisen darauf).
    for obj in &data.objects {
        let new_id = &object_map[&obj.id];
        tx.execute(
            "INSERT INTO objects(id, workspace, kind, content, created, updated, deleted) \
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                new_id,
                target_workspace,
                obj.kind,
                obj.content,
                obj.created,
                obj.updated,
                obj.deleted
            ],
        )?;
        report.objects += 1;
        if has_fts && obj.kind == "note" && obj.deleted == 0 {
            tx.execute(
                "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                params![obj.content, target_workspace, new_id],
            )?;
        }
    }

    // 2) Attribute (nur fuer mitkommende Objekte; Rest faellt still weg).
    for attr in &data.attributes {
        let Some(new_oid) = object_map.get(&attr.object_id) else {
            continue;
        };
        tx.execute(
            "INSERT INTO attributes(object_id, key, value, type) VALUES(?1, ?2, ?3, ?4)",
            params![new_oid, attr.key, attr.value, attr.value_type],
        )?;
        report.attributes += 1;
    }

    // 3) Relationen (beide Endpunkte muessen mitkommen).
    let mut relation_map: HashMap<String, String> = HashMap::with_capacity(data.relations.len());
    for rel in &data.relations {
        let (Some(src), Some(tgt)) =
            (object_map.get(&rel.source), object_map.get(&rel.target))
        else {
            report.skipped.push(format!(
                "relation '{}' verworfen (fremde Endpunkte)",
                rel.predicate
            ));
            continue;
        };
        let new_id = uuid::Uuid::new_v4().to_string();
        if relations_have_cascaded {
            tx.execute(
                "INSERT INTO relations(id, workspace, source, predicate, target, \
                 created, deleted, cascaded) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    new_id,
                    target_workspace,
                    src,
                    rel.predicate,
                    tgt,
                    rel.created,
                    rel.deleted,
                    rel.cascaded
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO relations(id, workspace, source, predicate, target, \
                 created, deleted) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    new_id,
                    target_workspace,
                    src,
                    rel.predicate,
                    tgt,
                    rel.created,
                    rel.deleted
                ],
            )?;
        }
        relation_map.insert(rel.id.clone(), new_id);
        report.relations += 1;
    }

    // 4) Sequenzen (Container + Member muessen mitkommen).
    if has_sequences {
        for seq in &data.sequences {
            match (
                object_map.get(&seq.container_id),
                object_map.get(&seq.member_id),
            ) {
                (Some(cid), Some(mid)) => {
                    tx.execute(
                        "INSERT INTO sequences(container_id, member_id, ord, workspace) \
                         VALUES(?1, ?2, ?3, ?4)",
                        params![cid, mid, seq.ord, target_workspace],
                    )?;
                    report.sequences += 1;
                }
                _ => report
                    .skipped
                    .push("sequence verworfen (fremde Mitglieder)".to_string()),
            }
        }
    } else {
        for _ in &data.sequences {
            report
                .skipped
                .push("sequence verworfen (Tabelle fehlt)".to_string());
        }
    }

    // 5) Views (neue IDs) + Placements remappen.
    for view in &data.views {
        let new_vid = &view_map[&view.id];
        tx.execute(
            "INSERT INTO views(id, workspace, name, config, created, deleted) \
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                new_vid,
                target_workspace,
                view.name,
                view.config,
                view.created,
                view.deleted
            ],
        )?;
        report.views += 1;
    }
    for placement in &data.placements {
        match (
            view_map.get(&placement.view_id),
            object_map.get(&placement.object_id),
        ) {
            (Some(vid), Some(oid)) => {
                tx.execute(
                    "INSERT INTO placements(view_id, object_id, x, y, w, h, z, ord, collapsed) \
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        vid,
                        oid,
                        placement.x,
                        placement.y,
                        placement.w,
                        placement.h,
                        placement.z,
                        placement.ord,
                        placement.collapsed
                    ],
                )?;
                report.placements += 1;
            }
            _ => report
                .skipped
                .push("placement verworfen (fremd)".to_string()),
        }
    }

    // 6) Relation-Rollen: reifizierte Relation = Objekt-ID (Objekt-Remap).
    if has_roles {
        for role in &data.relation_roles {
            match (
                object_map.get(&role.relation_id),
                object_map.get(&role.object_id),
            ) {
                (Some(rid), Some(oid)) => {
                    tx.execute(
                        "INSERT INTO relation_roles(relation_id, role, object_id, ord) \
                         VALUES(?1, ?2, ?3, ?4)",
                        params![rid, role.role, oid, role.ord],
                    )?;
                    report.relation_roles += 1;
                }
                _ => report
                    .skipped
                    .push("relation_role verworfen (fremd)".to_string()),
            }
        }
    } else {
        for _ in &data.relation_roles {
            report
                .skipped
                .push("relation_role verworfen (Tabelle fehlt)".to_string());
        }
    }

    // 7) Kanten-Styles: View + Relation muessen mitgekommen sein.
    if has_edges {
        for edge in &data.view_edges {
            match (
                view_map.get(&edge.view_id),
                relation_map.get(&edge.relation_id),
            ) {
                (Some(vid), Some(rid)) => {
                    tx.execute(
                        "INSERT INTO view_edges(view_id, relation_id, style) VALUES(?1, ?2, ?3)",
                        params![vid, rid, edge.style],
                    )?;
                    report.view_edges += 1;
                }
                _ => report
                    .skipped
                    .push("view_edge verworfen (fremd)".to_string()),
            }
        }
    } else {
        for _ in &data.view_edges {
            report
                .skipped
                .push("view_edge verworfen (Tabelle fehlt)".to_string());
        }
    }

    if has_events {
        tx.execute(
            "INSERT INTO events(workspace, action, payload, created) VALUES(?1, 'workspace.import', ?2, ?3)",
            params![
                target_workspace,
                serde_json::to_string(&serde_json::json!({
                    "objects": report.objects,
                    "relations": report.relations,
                }))?,
                now_iso()
            ],
        )?;
    }
    tx.commit()?;

    report.id_map = IdMap {
        objects: object_map,
        relations: relation_map,
        views: view_map,
    };
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use std::path::PathBuf;

    const WS_A: &str = "ws-a";
    const WS_B: &str = "ws-b";
    const VIEW_A: &str = "view-a";
    const VIEW_B: &str = "view-b";
    const OBJ_A: &str = "obj-a";
    const OBJ_B: &str = "obj-b";
    const REL_AB: &str = "rel-ab";
    const T0: &str = "2026-01-01T00:00:00";

    /// Schema v6 ohne die optionalen Tabellen (wie der Writer-Test): der
    /// Export muss sie als leere Listen liefern, der Import ohne sie klarkommen.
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

    struct TempStore {
        path: PathBuf,
    }

    impl TempStore {
        fn new() -> TempStore {
            let path = std::env::temp_dir()
                .join(format!("thoughtloom-wsio-{}.sqlite3", uuid::Uuid::new_v4()));
            {
                let conn = Connection::open(&path).unwrap();
                conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
                conn.execute_batch(TEST_SCHEMA).unwrap();
                conn.execute(
                    "INSERT INTO workspaces VALUES(?1, 'Raum A', ?2)",
                    params![WS_A, T0],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO workspaces VALUES(?1, 'Raum B', ?2)",
                    params![WS_B, T0],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO views VALUES(?1, ?2, 'canvas', '{\"grid\": true}', ?3, 0)",
                    params![VIEW_A, WS_A, T0],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO views VALUES(?1, ?2, 'canvas', '{}', ?3, 0)",
                    params![VIEW_B, WS_B, T0],
                )
                .unwrap();
                for (id, content) in [(OBJ_A, "alpha eins"), (OBJ_B, "beta zwei")] {
                    conn.execute(
                        "INSERT INTO objects VALUES(?1, ?2, 'note', ?3, ?4, ?4, 0)",
                        params![id, WS_A, content, T0],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO attributes VALUES(?1, 'role', 'statement', 'text')",
                        params![id],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO search_fts(content, workspace, object_id) VALUES(?1, ?2, ?3)",
                        params![content, WS_A, id],
                    )
                    .unwrap();
                }
                conn.execute(
                    "INSERT INTO attributes VALUES(?1, 'farbe', 'rot', 'text')",
                    params![OBJ_A],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES(?1, ?2, 10.0, 20.0, 0.0, 0.0, 0, 1.0, 0)",
                    params![VIEW_A, OBJ_A],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO placements VALUES(?1, ?2, 30.0, 40.0, 100.0, 50.0, 2, 3.0, 0)",
                    params![VIEW_A, OBJ_B],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO relations VALUES(?1, ?2, ?3, 'belegt', ?4, ?5, 0, 0)",
                    params![REL_AB, WS_A, OBJ_A, OBJ_B, T0],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO events(workspace, action, payload, created) \
                     VALUES(?1, 'seed', '{}', ?2)",
                    params![WS_A, T0],
                )
                .unwrap();
                conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
            }
            TempStore { path }
        }

        fn db(&self) -> Database {
            Database::open(&self.path).unwrap()
        }

        fn writer(&self) -> StoreWriter {
            StoreWriter::open(&self.path).unwrap()
        }
    }

    impl Drop for TempStore {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.path.display()));
            }
        }
    }

    #[test]
    fn export_import_remappt_ids_und_bewahrt_inhalte() {
        let store = TempStore::new();

        let data = export_workspace(&store.db(), WS_A).unwrap();
        assert_eq!(data.schema_version, EXPORT_SCHEMA_VERSION);
        assert_eq!(data.workspace, WS_A);
        assert_eq!(data.objects.len(), 2);
        // Zwei Rollen + ein Extra-Attribut.
        assert_eq!(data.attributes.len(), 3);
        assert_eq!(data.relations.len(), 1);
        assert_eq!(data.relations[0].predicate, "belegt");
        assert_eq!(data.views.len(), 1);
        assert_eq!(data.placements.len(), 2);
        // Optionale Tabellen fehlen im Store: leere Listen, kein Fehler.
        assert!(data.sequences.is_empty());
        assert!(data.relation_roles.is_empty());
        assert!(data.view_edges.is_empty());

        // JSON-Roundtrip wie `to_json`/`from_json`.
        let again = export_from_json(&export_to_json(&data).unwrap()).unwrap();
        assert_eq!(again, data);

        let mut writer = store.writer();
        let report = import_workspace(&mut writer, &data, WS_B).unwrap();
        drop(writer);
        assert_eq!(report.objects, 2);
        assert_eq!(report.attributes, 3);
        assert_eq!(report.relations, 1);
        assert_eq!(report.views, 1);
        assert_eq!(report.placements, 2);
        assert!(report.skipped.is_empty());

        // IDs sind neu vergeben und konsistent remappt.
        let new_a = report.id_map.objects.get(OBJ_A).unwrap();
        let new_b = report.id_map.objects.get(OBJ_B).unwrap();
        assert_ne!(new_a, OBJ_A);
        assert_ne!(new_b, OBJ_B);
        assert_ne!(new_a, new_b);
        let new_rel = report.id_map.relations.get(REL_AB).unwrap();
        assert_ne!(new_rel, REL_AB);
        let new_view = report.id_map.views.get(VIEW_A).unwrap();
        assert_ne!(new_view, VIEW_A);

        let db = store.db();
        // Quelle unveraendert, Ziel enthaelt die Kopie.
        assert_eq!(db.objects(WS_A).unwrap().len(), 2);
        let nodes = db.objects(WS_B).unwrap();
        assert_eq!(nodes.len(), 2);
        let node_a = db.node(new_a).unwrap().unwrap();
        assert_eq!(node_a.workspace, WS_B);
        assert_eq!(node_a.content, "alpha eins");
        assert_eq!(node_a.attr("farbe"), Some("rot"));
        assert_eq!(node_a.attr("role"), Some("statement"));
        let node_b = db.node(new_b).unwrap().unwrap();
        assert_eq!(node_b.content, "beta zwei");

        let edges = db.relations(WS_B).unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].id, *new_rel);
        assert_eq!(edges[0].predicate, "belegt");
        assert_eq!(edges[0].source, *new_a);
        assert_eq!(edges[0].target, *new_b);

        // Placement-Geometrie bleibt exakt erhalten.
        let placed_a = db.placement(new_view, new_a).unwrap().unwrap();
        assert_eq!(
            (placed_a.x, placed_a.y, placed_a.w, placed_a.h),
            (10.0, 20.0, 0.0, 0.0)
        );
        assert_eq!((placed_a.z, placed_a.ord), (0, 1.0));
        let placed_b = db.placement(new_view, new_b).unwrap().unwrap();
        assert_eq!(
            (placed_b.x, placed_b.y, placed_b.w, placed_b.h),
            (30.0, 40.0, 100.0, 50.0)
        );
        assert_eq!((placed_b.z, placed_b.ord), (2, 3.0));

        // View-Name und Config wandern mit.
        let views = db.views(WS_B).unwrap();
        assert!(views.iter().any(|v| v.id == *new_view && v.name == "canvas"));
        let cfg = db.view(new_view).unwrap().unwrap().config;
        assert_eq!(cfg["grid"], serde_json::json!(true));
    }
}
