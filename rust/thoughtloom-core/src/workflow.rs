//! Phase 2: Rhai-Workflows ueber [`crate::CanvasSession`].
//!
//! Workflows sind Rhai-Skripte (`workflows/*.rhai`). Die Engine laedt jede
//! `.rhai`-Datei, kompiliert sie zu einem AST und feuert Event-Handler
//! (`on_node_create`/`on_node_created`) mit Rhai-`Dynamic`-Daten.
//!
//! # API-Anpassung (begruendet, kein globales State)
//!
//! Rhai-Funktionen muessen `'static` (plus `Send + Sync`) sein und Custom
//! Types muessen `Clone` sein: ein direktes `&mut CanvasSession`- bzw.
//! `&mut StoreWriter`-Borrow laesst sich deshalb nicht in die Skript-Engine
//! hineinreichen (weder als Custom Type noch als Closure-Capture, ohne
//! `unsafe` oder globale Zellen — beides ist hier verboten).
//!
//! Kleinste kohaerente sichere Form: [`WorkflowContext`] sammelt waehrend des
//! Skriptlaufs **Intents** (`spawn`/`relate`) und liest aus einem
//! Sitzungs-Snapshot (`get_content`/`get_role`); danach wendet
//! [`WorkflowContext::drain`] sie ueber die echten Sitzungs-APIs an
//! ([`CanvasSession::spawn_node_at`], [`CanvasSession::spawn_relation`]).
//! Pro Feuerung bekommt die Rhai-Engine frische Bindings auf einen
//! `Arc<Mutex<WorkflowContext>>` (Thread-sicher, kein Global, keine
//! `'static`-Referenz auf die Sitzung). Der Drain laeuft in
//! Intent-Reihenfolge; der erste unerfuellbare Intent bricht mit
//! [`CoreError::Workflow`] ab (bereits angewandte Intents bleiben in der
//! lokalen Sicht — anders als der atomare [`crate::StoreWriter`]-Batch, weil
//! die Sitzung optimistisch arbeitet).
//!
//! Skripte sprechen diese Globale (`spawn` ist in Rhai reserviert, deshalb die
//! `_node`/`_edge`-Namen des [`WorkflowContext`]):
//!
//! * `spawn_node(content, role, x, y) -> id` (Temporaer-ID `wf:<n>`)
//! * `spawn_edge(source, predicate, target)` (Temporaer-IDs werden aufgeloest)
//! * `get_content(id) -> String` (fehlt die ID: `""`)
//! * `get_role(id) -> String` (fehlt die ID: `""`)
//! * `get_position(id) -> [x, y]` (fehlt die ID: leeres Array)
//!
//! Das Event-Argument ist eine Map mit dem Schluessel `kind`
//! (`"create"`, `"selection"`, `"edge_create"`, `"edge_delete"`,
//! `"node_edit"`, `"role_change"`, `"node_move"`) plus der
//! Nutzlast des Events. Gelesen wird es ueber die freien Funktionen `kind`,
//! `selection` und `edge` — in Rhai damit auch als Methode (`event.kind()`,
//! `event.selection()`, `event.edge()`):
//!
//! * `create`: `{id, content, role, x, y}` (obere linke Ecke wie
//!   `placements.x/y`) — unveraendert zur Create-Phase.
//! * `selection`: `event.selection()` -> Array der Objekt-IDs.
//! * `edge_create` / `edge_delete`: `event.edge()` -> `{from, to, role}`
//!   (`role` ist das Praedikat der Kante — beim Loeschen das, das eben
//!   gefallen ist).
//! * `node_edit`: `{id, old, new}` (alter/neuer Volltext).
//! * `role_change`: `{id, old, new}` (alter/neuer Rollen-Rohwert).
//! * `node_move`: `{id, old_x, old_y, new_x, new_y}` (obere linke Ecken).
//!
//! Rollen laufen ueber [`Role::from_attr`] (unbekannt -> `statement`); das
//! Praedikat wird roh durchgereicht (kein `EDGE_REMAP` — spaetere Phase).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rhai::{Dynamic, Engine, EvalAltResult, Map as RhaiMap, Scope, AST};

use crate::commands::CanvasSession;
use crate::error::{CoreError, Result};
use crate::model::{Point, Role};

/// Handler-Namen je Event-Art: der erste Name, den das Skript kennt, gewinnt.
/// Die Namen folgen der Konvention der Skripte.
const HANDLERS: [(&str, &[&str]); 7] = [
    ("create", &["on_node_create", "on_node_created"]),
    ("selection", &["on_selection_changed"]),
    ("edge_create", &["on_edge_created"]),
    ("edge_delete", &["on_edge_deleted"]),
    ("node_edit", &["on_node_edited"]),
    ("role_change", &["on_role_changed"]),
    ("node_move", &["on_node_moved"]),
];

/// Ein Canvas-Ereignis, das der aktive Workflow hoert.
///
/// Die Nutzlast ist die Sicht des Hosts zum Zeitpunkt des Ereignisses. Nur
/// [`WorkflowEvent::Create`] holt seine Geometrie aus der Sitzung — alle
/// anderen Events bringen sie selbst mit.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkflowEvent {
    /// Node angelegt: Objekt-ID, Rollen-Rohwert und Text.
    Create {
        /// Objekt-ID der neuen Node.
        oid: String,
        /// Rollen-Rohwert (wie `get_role`).
        role: String,
        /// Inhalt der neuen Node.
        text: String,
    },
    /// Auswahl geaendert: Objekt-IDs der neuen Auswahl (Reihenfolge und
    /// Duplikate sind Sache des Hosts, das Skript sieht sie wie uebergeben).
    SelectionChanged {
        /// Objekt-IDs der Auswahl.
        oids: Vec<String>,
    },
    /// Kante angelegt (`from`/`to` sind Objekt-IDs, `role` das Praedikat).
    EdgeCreated {
        /// Quell-Objekt-ID.
        from: String,
        /// Ziel-Objekt-ID.
        to: String,
        /// Praedikat (roh).
        role: String,
    },
    /// Kante geloescht (`from`/`to` sind Objekt-IDs, `role` das Praedikat zum
    /// Zeitpunkt des Loeschens — der Host kennt es noch, bevor die Kante
    /// faellt).
    EdgeDeleted {
        /// Quell-Objekt-ID.
        from: String,
        /// Ziel-Objekt-ID.
        to: String,
        /// Praedikat der geloeschten Kante (roh).
        role: String,
    },
    /// Node-Text geaendert: Objekt-ID plus alter/neuer Volltext.
    NodeEdited {
        /// Objekt-ID der geaenderten Node.
        oid: String,
        /// Alter Volltext (vor der Aenderung).
        old: String,
        /// Neuer Volltext (nach der Aenderung).
        new: String,
    },
    /// Node-Rolle geaendert: Objekt-ID plus alter/neuer Rollen-Rohwert.
    RoleChanged {
        /// Objekt-ID der Node.
        oid: String,
        /// Alter Rollen-Rohwert.
        old: String,
        /// Neuer Rollen-Rohwert.
        new: String,
    },
    /// Node verschoben: Objekt-ID plus alte/neue obere linke Ecke.
    NodeMoved {
        /// Objekt-ID der verschobenen Node.
        oid: String,
        /// Alte X-Koordinate.
        old_x: f64,
        /// Alte Y-Koordinate.
        old_y: f64,
        /// Neue X-Koordinate.
        new_x: f64,
        /// Neue Y-Koordinate.
        new_y: f64,
    },
}

impl WorkflowEvent {
    /// Event-Art wie im Skript (`kind()`).
    pub fn kind(&self) -> &'static str {
        match self {
            WorkflowEvent::Create { .. } => "create",
            WorkflowEvent::SelectionChanged { .. } => "selection",
            WorkflowEvent::EdgeCreated { .. } => "edge_create",
            WorkflowEvent::EdgeDeleted { .. } => "edge_delete",
            WorkflowEvent::NodeEdited { .. } => "node_edit",
            WorkflowEvent::RoleChanged { .. } => "role_change",
            WorkflowEvent::NodeMoved { .. } => "node_move",
        }
    }

    /// Handler-Namen dieses Events (erster Treffer gewinnt).
    fn handlers(&self) -> &'static [&'static str] {
        HANDLERS
            .iter()
            .find(|(kind, _)| *kind == self.kind())
            .map(|(_, handlers)| *handlers)
            .unwrap_or_default()
    }
}

/// Eine waehrend des Skriptlaufs gewuenschte Node-Anlage.
#[derive(Clone, Debug, PartialEq)]
pub struct SpawnRequest {
    /// Inhalt der neuen Node.
    pub content: String,
    /// Rolle als Rohwert (wird beim Drain ueber [`Role::from_attr`] aufgeloest).
    pub role: String,
    /// Obere linke Ecke (wie `placements.x/y`).
    pub x: f64,
    /// Obere linke Ecke (wie `placements.x/y`).
    pub y: f64,
    /// Temporaer-ID (`wf:<n>`), die `relate` referenzieren kann.
    pub temp_id: String,
}

/// Eine waehrend des Skriptlaufs gewuenschte Kante.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelateRequest {
    /// Quelle (Objekt-ID oder Temporaer-ID aus [`SpawnRequest::temp_id`]).
    pub source: String,
    /// Praedikat (roh, kein Alias-Remap).
    pub predicate: String,
    /// Ziel (Objekt-ID oder Temporaer-ID).
    pub target: String,
}

/// Gelesene Node-Sicht fuer `get_content`/`get_role`/`get_position`.
#[derive(Clone, Debug, PartialEq)]
struct NodeView {
    content: String,
    role: String,
    /// Obere linke Ecke (wie `placements.x/y`), `NaN` wenn unbekannt.
    x: f64,
    y: f64,
}

/// Minimaler Workflow-Kontext: Snapshot-Lesen plus Intent-Sammeln.
///
/// Direkt in Rust nutzbar (ohne Rhai): `spawn`/`relate` einreihen, dann
/// [`WorkflowContext::drain`] gegen eine_mutable Sitzung fahren.
#[derive(Clone, Debug, Default)]
pub struct WorkflowContext {
    workspace: String,
    nodes: HashMap<String, NodeView>,
    spawned: Vec<SpawnRequest>,
    related: Vec<RelateRequest>,
}

impl WorkflowContext {
    /// Leerer Kontext fuer `workspace`.
    pub fn new(workspace: impl Into<String>) -> Self {
        WorkflowContext {
            workspace: workspace.into(),
            nodes: HashMap::new(),
            spawned: Vec::new(),
            related: Vec::new(),
        }
    }

    /// Raum dieses Kontexts (aus der Sitzung beim Feuern uebernommen).
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// Beobachtete Node in den Snapshot aufnehmen (Sitzungs-Stand vor dem Lauf).
    pub fn observe(&mut self, id: &str, content: &str, role: &str, x: f64, y: f64) {
        self.nodes.insert(
            id.to_string(),
            NodeView {
                content: content.to_string(),
                role: role.to_string(),
                x,
                y,
            },
        );
    }

    /// Node-Intent einreihen; gibt die Temporaer-ID (`wf:<n>`) zurueck.
    pub fn spawn(&mut self, content: &str, role: &str, x: f64, y: f64) -> String {
        let temp_id = format!("wf:{}", self.spawned.len());
        self.nodes.insert(
            temp_id.clone(),
            NodeView {
                content: content.to_string(),
                role: role.to_string(),
                x,
                y,
            },
        );
        self.spawned.push(SpawnRequest {
            content: content.to_string(),
            role: role.to_string(),
            x,
            y,
            temp_id: temp_id.clone(),
        });
        temp_id
    }

    /// Kanten-Intent einreihen (Enden: Objekt- oder Temporaer-IDs).
    pub fn relate(&mut self, source: &str, predicate: &str, target: &str) {
        self.related.push(RelateRequest {
            source: source.to_string(),
            predicate: predicate.to_string(),
            target: target.to_string(),
        });
    }

    /// Volltext einer beobachteten (oder per `spawn` angelegten) Node.
    pub fn get_content(&self, id: &str) -> Option<&str> {
        self.nodes.get(id).map(|view| view.content.as_str())
    }

    /// Rollen-Rohwert einer beobachteten (oder per `spawn` angelegten) Node.
    pub fn get_role(&self, id: &str) -> Option<&str> {
        self.nodes.get(id).map(|view| view.role.as_str())
    }

    /// Obere linke Ecke einer beobachteten (oder per `spawn` angelegten)
    /// Node — `None`, wenn die ID unbekannt oder die Lage nicht endlich ist
    /// (die Skript-Bindung gibt dann ein leeres Array zurueck).
    pub fn get_position(&self, id: &str) -> Option<Point> {
        let view = self.nodes.get(id)?;
        (view.x.is_finite() && view.y.is_finite()).then(|| Point::new(view.x, view.y))
    }

    /// Eingereihte Spawn-Intents in Reihenfolge.
    pub fn spawned(&self) -> &[SpawnRequest] {
        &self.spawned
    }

    /// Eingereihte Relate-Intents in Reihenfolge.
    pub fn related(&self) -> &[RelateRequest] {
        &self.related
    }

    /// Wendet alle Intents ueber die echten Sitzungs-APIs an und leert die
    /// Warteschlangen. Gibt Temporaer-ID -> Objekt-ID zurueck.
    ///
    /// Reihenfolge: erst alle Spawns ([`CanvasSession::spawn_node_at`]), dann
    /// alle Kanten ([`CanvasSession::spawn_relation`], Temporaer-IDs
    /// aufgeloest). Fehler: [`CoreError::Workflow`] (leere Enden/Praedikate,
    /// unbekannte IDs, bereits lebende Kante zwischen dem Paar).
    pub fn drain(&mut self, session: &mut CanvasSession) -> Result<HashMap<String, String>> {
        let spawned = std::mem::take(&mut self.spawned);
        let related = std::mem::take(&mut self.related);
        let mut resolved = HashMap::new();
        for request in &spawned {
            let rank = session.spawn_node_at(
                Point::new(request.x, request.y),
                request.content.clone(),
                Role::from_attr(&request.role),
            );
            let real = session
                .node(rank)
                .map(|node| node.node.id.clone())
                .unwrap_or_default();
            resolved.insert(request.temp_id.clone(), real);
        }
        for edge in &related {
            let source = resolved
                .get(&edge.source)
                .map(String::as_str)
                .unwrap_or(edge.source.as_str());
            let target = resolved
                .get(&edge.target)
                .map(String::as_str)
                .unwrap_or(edge.target.as_str());
            if source.trim().is_empty() || target.trim().is_empty() {
                return Err(CoreError::Workflow(format!(
                    "spawn_edge: Quelle oder Ziel fehlt ('{source}' -> '{target}')"
                )));
            }
            if edge.predicate.trim().is_empty() {
                return Err(CoreError::Workflow(
                    "spawn_edge ohne Praedikat".to_string(),
                ));
            }
            session
                .spawn_relation(source, edge.predicate.as_str(), target)
                .ok_or_else(|| {
                    CoreError::Workflow(format!(
                        "spawn_edge: Kante '{source}' -> '{target}' nicht anlegbar \
                         (Ende fehlt oder Paar bereits verbunden)"
                    ))
                })?;
        }
        Ok(resolved)
    }
}

/// Rhai-Workflow-Engine: kompilierte Skripte plus aktiver Name.
///
/// Skripte liegen als `workflows/*.rhai` (Dateistemm = Workflow-Name).
/// Genau ein Workflow ist aktiv (oder keiner); nur er wird gefeuert. Der
/// aktive Name selbst wird hier gehalten — die Datei-Persistenz dazu liegt in
/// [`crate::workflow_persistence`].
#[derive(Debug, Default)]
pub struct WorkflowEngine {
    dir: PathBuf,
    scripts: HashMap<String, AST>,
    active: Option<String>,
}

impl WorkflowEngine {
    /// Engine mit Skriptverzeichnis `dir` (noch nichts geladen).
    pub fn new(dir: impl AsRef<Path>) -> Self {
        WorkflowEngine {
            dir: dir.as_ref().to_path_buf(),
            scripts: HashMap::new(),
            active: None,
        }
    }

    /// Skriptverzeichnis dieser Engine.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Laedt alle `*.rhai`-Skripte (Dateistemm = Name, sortiert) und
    /// kompiliert sie. Gibt die Anzahl zurueck. Fehler: [`CoreError::Io`]
    /// (Verzeichnis unlesbar) oder [`CoreError::Workflow`] (Parse-Fehler mit
    /// Dateiname). Ein fehlender Handler ist kein Fehler (No-Op beim Feuern).
    pub fn load_dir(&mut self) -> Result<usize> {
        let entries = std::fs::read_dir(&self.dir).map_err(|err| {
            CoreError::Io(format!("{}: {err}", self.dir.display()))
        })?;
        let mut paths: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|err| {
                CoreError::Io(format!("{}: {err}", self.dir.display()))
            })?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("rhai") {
                paths.push(path);
            }
        }
        paths.sort();
        let compiler = Engine::new();
        self.scripts.clear();
        for path in &paths {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            let source = std::fs::read_to_string(path)
                .map_err(|err| CoreError::Io(format!("{}: {err}", path.display())))?;
            let ast = compiler.compile(&source).map_err(|err| {
                CoreError::Workflow(format!("Workflow '{name}': {err}"))
            })?;
            self.scripts.insert(name, ast);
        }
        Ok(self.scripts.len())
    }

    /// Kompilierte Workflow-Namen, sortiert.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.scripts.keys().cloned().collect();
        names.sort();
        names
    }

    /// `true`, wenn `name` geladen ist.
    pub fn has(&self, name: &str) -> bool {
        self.scripts.contains_key(name)
    }

    /// Anzahl geladener Skripte.
    pub fn len(&self) -> usize {
        self.scripts.len()
    }

    /// `true`, wenn nichts geladen ist.
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    /// Aktiviert `name`. Fehler ([`CoreError::Workflow`]), wenn nicht geladen.
    pub fn activate(&mut self, name: &str) -> Result<()> {
        if !self.scripts.contains_key(name) {
            return Err(CoreError::Workflow(format!(
                "Workflow '{name}' nicht geladen"
            )));
        }
        self.active = Some(name.to_string());
        Ok(())
    }

    /// Deaktiviert den aktiven Workflow (danach feuert nichts mehr).
    pub fn deactivate(&mut self) {
        self.active = None;
    }

    /// Name des aktiven Workflows (`None` = keiner aktiv).
    pub fn active_name(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// `true`, wenn ein Workflow aktiv ist (und geladen bleibt).
    pub fn is_active(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|name| self.scripts.contains_key(name))
    }

    /// Feuert "Node erstellt" fuer `node_id` — Kurzform von [`Self::fire`] mit
    /// [`WorkflowEvent::Create`].
    ///
    /// Rolle und Text kommen aus der Sitzung; fehlt die Node dort, ist der
    /// Text leer und die Rolle `statement` (kein Fehler, wie bisher).
    pub fn fire_on_node_created(
        &self,
        session: &mut CanvasSession,
        node_id: &str,
    ) -> Result<()> {
        let (text, role) = session
            .node_by_id(node_id)
            .map(|node| {
                (
                    node.node.content.clone(),
                    node.node
                        .role_attr
                        .clone()
                        .unwrap_or_else(|| node.node.role.as_str().to_string()),
                )
            })
            .unwrap_or_default();
        self.fire(
            session,
            WorkflowEvent::Create {
                oid: node_id.to_string(),
                role,
                text,
            },
        )
    }

    /// Feuert "Node editiert" — Kurzform von [`Self::fire`] mit
    /// [`WorkflowEvent::NodeEdited`].
    ///
    /// `old`/`new` sind alter/neuer Volltext (bringt der Host mit, wie das
    /// Praedikat bei [`WorkflowEvent::EdgeDeleted`]).
    pub fn fire_on_node_edited(
        &self,
        session: &mut CanvasSession,
        oid: &str,
        old: &str,
        new: &str,
    ) -> Result<()> {
        self.fire(
            session,
            WorkflowEvent::NodeEdited {
                oid: oid.to_string(),
                old: old.to_string(),
                new: new.to_string(),
            },
        )
    }

    /// Feuert "Rolle geaendert" — Kurzform von [`Self::fire`] mit
    /// [`WorkflowEvent::RoleChanged`].
    ///
    /// `old`/`new` sind alter/neuer Rollen-Rohwert (wie `get_role`).
    pub fn fire_on_role_changed(
        &self,
        session: &mut CanvasSession,
        oid: &str,
        old: &str,
        new: &str,
    ) -> Result<()> {
        self.fire(
            session,
            WorkflowEvent::RoleChanged {
                oid: oid.to_string(),
                old: old.to_string(),
                new: new.to_string(),
            },
        )
    }

    /// Feuert "Node verschoben" — Kurzform von [`Self::fire`] mit
    /// [`WorkflowEvent::NodeMoved`].
    ///
    /// Koordinaten sind obere linke Ecken (wie `placements.x/y`).
    pub fn fire_on_node_moved(
        &self,
        session: &mut CanvasSession,
        oid: &str,
        old_x: f64,
        old_y: f64,
        new_x: f64,
        new_y: f64,
    ) -> Result<()> {
        self.fire(
            session,
            WorkflowEvent::NodeMoved {
                oid: oid.to_string(),
                old_x,
                old_y,
                new_x,
                new_y,
            },
        )
    }

    /// Feuert `event` fuer den aktiven Workflow: Snapshot aus `session` bauen,
    /// den passenden Handler des aktiven Skripts aufrufen, Intents ueber die
    /// echten Sitzungs-APIs drainen.
    ///
    /// Der Aufruf feuert **genau einen** Handler: den ersten Namen aus
    /// [`WorkflowEvent::handlers`], den das Skript kennt (fehlt jeder: No-Op
    /// `Ok`). Die Geometrie der Create-Node kommt aus der Sitzung; fuer alle
    /// anderen Events liefert das Event selbst die Nutzlast.
    ///
    /// Kein aktiver Workflow: No-Op (`Ok`). Fehler:
    /// [`CoreError::Workflow`] (Skript-Laufzeitfehler, unerfuellbare Intents).
    pub fn fire(&self, session: &mut CanvasSession, event: WorkflowEvent) -> Result<()> {
        let Some(name) = self.active.clone() else {
            return Ok(());
        };
        let Some(ast) = self.scripts.get(&name).cloned() else {
            return Ok(());
        };
        let mut context = WorkflowContext::new(session.workspace().to_string());
        for node in session.nodes() {
            let role = node
                .node
                .role_attr
                .as_deref()
                .unwrap_or(node.node.role.as_str());
            context.observe(
                &node.node.id,
                &node.node.content,
                role,
                node.placement.x,
                node.placement.y,
            );
        }
        let payload = match &event {
            WorkflowEvent::Create { oid, role, text } => {
                let (x, y) = session
                    .node_by_id(oid)
                    .map(|node| (node.placement.x, node.placement.y))
                    .unwrap_or_default();
                create_dynamic(oid, text, role, x, y)
            }
            WorkflowEvent::SelectionChanged { oids } => selection_dynamic(oids),
            WorkflowEvent::EdgeCreated { from, to, role } => {
                edge_dynamic("edge_create", from, to, role)
            }
            WorkflowEvent::EdgeDeleted { from, to, role } => {
                edge_dynamic("edge_delete", from, to, role)
            }
            WorkflowEvent::NodeEdited { oid, old, new } => {
                edit_like_dynamic("node_edit", oid, old, new)
            }
            WorkflowEvent::RoleChanged { oid, old, new } => {
                edit_like_dynamic("role_change", oid, old, new)
            }
            WorkflowEvent::NodeMoved {
                oid,
                old_x,
                old_y,
                new_x,
                new_y,
            } => node_moved_dynamic(oid, *old_x, *old_y, *new_x, *new_y),
        };
        let shared = Arc::new(Mutex::new(context));
        let mut engine = Engine::new();
        register_bindings(&mut engine, Arc::clone(&shared));
        let mut scope = Scope::new();
        let mut handled = false;
        for handler in event.handlers() {
            // `Dynamic` statt `()`: Rhai gibt den letzten Ausdruck des Rumpfs
            // zurueck — ein Handler, der einen Wert liefert, ist damit kein
            // Laufzeitfehler. Der Wert selbst ist bedeutungslos: Workflows
            // wirken ueber Intents.
            match engine.call_fn::<Dynamic>(&mut scope, &ast, handler, (payload.clone(),)) {
                Ok(_) => {
                    handled = true;
                    break;
                }
                Err(err) if is_missing_fn(&err) => {}
                Err(err) => {
                    return Err(CoreError::Workflow(format!(
                        "Workflow '{name}': {err}"
                    )));
                }
            }
        }
        if !handled {
            return Ok(());
        }
        let mut context = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        context.drain(session)?;
        Ok(())
    }
}

/// Bindet die vier Skript-Globale an `shared` (kein Global, `'static` via
/// `Arc<Mutex<..>>`).
fn register_bindings(engine: &mut Engine, shared: Arc<Mutex<WorkflowContext>>) {
    let spawns = Arc::clone(&shared);
    engine.register_fn(
        "spawn_node",
        move |content: &str, role: &str, x: f64, y: f64| -> Result<String, Box<EvalAltResult>> {
            if !x.is_finite() || !y.is_finite() {
                return Err(runtime_error(format!(
                    "spawn_node: nicht-endliche Koordinaten ({x}, {y})"
                )));
            }
            let mut context = spawns.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            Ok(context.spawn(content, role, x, y))
        },
    );
    let relates = Arc::clone(&shared);
    engine.register_fn(
        "spawn_edge",
        move |source: &str, predicate: &str, target: &str| -> Result<(), Box<EvalAltResult>> {
            let mut context = relates
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            context.relate(source, predicate, target);
            Ok(())
        },
    );
    let contents = Arc::clone(&shared);
    engine.register_fn("get_content", move |id: &str| -> String {
        contents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_content(id)
            .unwrap_or_default()
            .to_string()
    });
    let roles = Arc::clone(&shared);
    engine.register_fn("get_role", move |id: &str| -> String {
        roles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_role(id)
            .unwrap_or_default()
            .to_string()
    });
    let positions = Arc::clone(&shared);
    engine.register_fn("get_position", move |id: &str| -> Vec<Dynamic> {
        positions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_position(id)
            .map(|point| vec![Dynamic::from(point.x), Dynamic::from(point.y)])
            .unwrap_or_default()
    });
    // Event-Zugriff: `event.kind()` / `event.selection()` / `event.edge()`.
    // Rhai bindet eine Funktion mit `Map` als erstem Parameter zugleich als
    // Methode auf Map-Werten.
    engine.register_fn("kind", |event: RhaiMap| -> String {
        event
            .get("kind")
            .cloned()
            .and_then(|value| value.try_cast::<String>())
            .unwrap_or_default()
    });
    engine.register_fn("selection", |event: RhaiMap| -> Vec<Dynamic> {
        event
            .get("selection")
            .cloned()
            .and_then(|value| value.try_cast::<Vec<Dynamic>>())
            .unwrap_or_default()
    });
    engine.register_fn("edge", |event: RhaiMap| -> RhaiMap {
        event
            .get("edge")
            .cloned()
            .and_then(|value| value.try_cast::<RhaiMap>())
            .unwrap_or_default()
    });
}

/// Event-Map `{kind, id, content, role, x, y}` als Rhai-`Dynamic`.
fn create_dynamic(id: &str, content: &str, role: &str, x: f64, y: f64) -> Dynamic {
    let mut map = RhaiMap::new();
    map.insert("kind".into(), Dynamic::from("create".to_string()));
    map.insert("id".into(), Dynamic::from(id.to_string()));
    map.insert("content".into(), Dynamic::from(content.to_string()));
    map.insert("role".into(), Dynamic::from(role.to_string()));
    map.insert("x".into(), Dynamic::from(x));
    map.insert("y".into(), Dynamic::from(y));
    Dynamic::from(map)
}

/// Event-Map `{kind, selection}` als Rhai-`Dynamic`.
fn selection_dynamic(oids: &[String]) -> Dynamic {
    let mut map = RhaiMap::new();
    map.insert("kind".into(), Dynamic::from("selection".to_string()));
    let selection: Vec<Dynamic> = oids
        .iter()
        .map(|oid| Dynamic::from(oid.clone()))
        .collect();
    map.insert("selection".into(), Dynamic::from(selection));
    Dynamic::from(map)
}

/// Event-Map `{kind, edge: {from, to, role}}` als Rhai-`Dynamic`.
///
/// `kind` ist `"edge_create"` oder `"edge_delete"`; `role` traegt in beiden
/// Faellen das Praedikat der Kante (beim Loeschen das, das eben gefallen ist).
fn edge_dynamic(kind: &str, from: &str, to: &str, role: &str) -> Dynamic {
    let mut edge = RhaiMap::new();
    edge.insert("from".into(), Dynamic::from(from.to_string()));
    edge.insert("to".into(), Dynamic::from(to.to_string()));
    edge.insert("role".into(), Dynamic::from(role.to_string()));
    let mut map = RhaiMap::new();
    map.insert("kind".into(), Dynamic::from(kind.to_string()));
    map.insert("edge".into(), Dynamic::from(edge));
    Dynamic::from(map)
}

/// Event-Map `{kind, id, old, new}` als Rhai-`Dynamic`.
///
/// `kind` ist `"node_edit"` oder `"role_change"`; `old`/`new` tragen je nach
/// Event Volltext (edit) oder Rollen-Rohwert (role_change).
fn edit_like_dynamic(kind: &str, oid: &str, old: &str, new: &str) -> Dynamic {
    let mut map = RhaiMap::new();
    map.insert("kind".into(), Dynamic::from(kind.to_string()));
    map.insert("id".into(), Dynamic::from(oid.to_string()));
    map.insert("old".into(), Dynamic::from(old.to_string()));
    map.insert("new".into(), Dynamic::from(new.to_string()));
    Dynamic::from(map)
}

/// Event-Map `{kind, id, old_x, old_y, new_x, new_y}` als Rhai-`Dynamic`.
fn node_moved_dynamic(oid: &str, old_x: f64, old_y: f64, new_x: f64, new_y: f64) -> Dynamic {
    let mut map = RhaiMap::new();
    map.insert("kind".into(), Dynamic::from("node_move".to_string()));
    map.insert("id".into(), Dynamic::from(oid.to_string()));
    map.insert("old_x".into(), Dynamic::from(old_x));
    map.insert("old_y".into(), Dynamic::from(old_y));
    map.insert("new_x".into(), Dynamic::from(new_x));
    map.insert("new_y".into(), Dynamic::from(new_y));
    Dynamic::from(map)
}

fn runtime_error(message: String) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        message.into(),
        rhai::Position::NONE,
    ))
}

fn is_missing_fn(err: &EvalAltResult) -> bool {
    matches!(err, EvalAltResult::ErrorFunctionNotFound(..))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Camera, CanvasView, Viewport};

    fn empty_session() -> CanvasSession {
        let view = CanvasView {
            view_id: "view-1".to_string(),
            workspace: "main".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: Vec::new(),
            edges: Vec::new(),
        };
        CanvasSession::from_view(view, Viewport::new(800.0, 600.0))
    }

    fn script_dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
        // Zaehler statt nur PID: Tests desselben Prozesses (und parallele
        // Testlaeufe, die denselben Temp-Pfad treffen) bekaemen sonst
        // dasselbe Verzeichnis und loeschten es sich gegenseitig unter den
        // Fuessen weg.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "thoughtloom-wf-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, source) in files {
            std::fs::write(dir.join(file), source).unwrap();
        }
        dir
    }

    const ANSWER_SCRIPT: &str = r#"
fn on_node_create(node) {
    if get_role(node.id) == "question" {
        let answer = spawn_node("Antwort auf " + get_content(node.id), "statement", node.x + 20.0, node.y + 120.0);
        spawn_edge(node.id, "sys:child", answer);
    }
}
"#;

    #[test]
    fn on_node_create_spawns_related_answer() {
        let dir = script_dir("create", &[("answer.rhai", ANSWER_SCRIPT)]);
        let mut engine = WorkflowEngine::new(&dir);
        assert_eq!(engine.load_dir().unwrap(), 1);
        assert_eq!(engine.names(), vec!["answer".to_string()]);
        engine.activate("answer").unwrap();

        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(10.0, 20.0), "Was tun?", Role::Question);
        let trigger = session.nodes()[rank].node.id.clone();

        engine.fire_on_node_created(&mut session, &trigger).unwrap();

        assert_eq!(session.nodes().len(), 2);
        let answer = session
            .nodes()
            .iter()
            .find(|node| node.node.id != trigger)
            .expect("Antwort-Node fehlt");
        assert!(answer.node.content.starts_with("Antwort auf Was tun?"));
        assert_eq!(answer.node.role, Role::Statement);
        assert!(
            session.relation_between(&trigger, &answer.node.id).is_some(),
            "Antwort muss per sys:child mit der Frage verbunden sein"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn statement_trigger_spawns_nothing() {
        let dir = script_dir("guard", &[("answer.rhai", ANSWER_SCRIPT)]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("answer").unwrap();

        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "Notiz", Role::Statement);
        let trigger = session.nodes()[rank].node.id.clone();

        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 1);
        assert!(session.pending().iter().any(|mutation| matches!(
            mutation,
            crate::model::Mutation::SpawnObject { .. }
        )));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_handler_is_noop_and_unknown_script_fails() {
        let dir = script_dir("noop", &[("empty.rhai", "fn helper() { 42; }\n")]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("empty").unwrap();

        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "Frage?", Role::Question);
        let trigger = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 1);

        assert!(matches!(
            engine.activate("fehlt"),
            Err(CoreError::Workflow(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_drain_uses_real_session_paths() {
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(5.0, 5.0), "Q", Role::Question);
        let trigger = session.nodes()[rank].node.id.clone();

        let mut context = WorkflowContext::new("main");
        context.observe(&trigger, "Q", "question", 5.0, 5.0);
        assert_eq!(context.get_content(&trigger), Some("Q"));
        assert_eq!(context.get_role(&trigger), Some("question"));
        assert_eq!(context.get_position(&trigger), Some(Point::new(5.0, 5.0)));
        assert_eq!(context.get_position("fehlt"), None);
        let temp = context.spawn("A", "statement", 5.0, 125.0);
        assert_eq!(temp, "wf:0");
        // Eine per `spawn` angelegte Node kennt ihre Lage sofort.
        assert_eq!(context.get_position(&temp), Some(Point::new(5.0, 125.0)));
        assert_eq!(context.get_position("wf:99"), None);
        context.relate(&trigger, "sys:child", &temp);
        let resolved = context.drain(&mut session).unwrap();
        assert_eq!(session.nodes().len(), 2);
        let real = &resolved["wf:0"];
        assert!(session.relation_between(&trigger, real).is_some());
        assert!(context.spawned().is_empty() && context.related().is_empty());
    }

    /// Die ausgelieferten Skripte (`workflows/*.rhai`, Quelle des Renderers)
    /// feuern mit der echten Geometrie: Anzahlen, Rollen, Praedikate.
    fn shipped_engine() -> (WorkflowEngine, PathBuf) {
        let dir = script_dir(
            "shipped",
            &[
                (
                    "brainstorm.rhai",
                    include_str!("../../../workflows/brainstorm.rhai"),
                ),
                (
                    "firstprinciples.rhai",
                    include_str!("../../../workflows/firstprinciples.rhai"),
                ),
                (
                    "kritisch.rhai",
                    include_str!("../../../workflows/kritisch.rhai"),
                ),
                (
                    "cluster.rhai",
                    include_str!("../../../workflows/cluster.rhai"),
                ),
                (
                    "konflikt.rhai",
                    include_str!("../../../workflows/konflikt.rhai"),
                ),
            ],
        );
        let mut engine = WorkflowEngine::new(&dir);
        assert_eq!(engine.load_dir().unwrap(), 5);
        (engine, dir)
    }

    #[test]
    fn shipped_brainstorm_faechert_fuenf_ideen_auf() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("brainstorm").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "Was tun?", Role::Question);
        let trigger = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 6);
        let ideas: Vec<_> = session.nodes()[1..]
            .iter()
            .map(|node| node.node.content.clone())
            .collect();
        assert_eq!(
            ideas,
            vec!["Idee 1", "Idee 2", "Idee 3", "Idee 4", "Idee 5"]
        );
        for idea in &session.nodes()[1..] {
            assert_eq!(idea.node.role, Role::Statement);
            assert!(session.relation_between(&trigger, &idea.node.id).is_some());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_firstprinciples_zerlegt_lange_statements() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("firstprinciples").unwrap();
        let mut session = empty_session();
        // Kurz bleibt allein, lang wird zerlegt.
        let short = session.spawn_node_at(Point::new(0.0, 0.0), "Kurz.", Role::Statement);
        let trigger = session.nodes()[short].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 1);
        let long = session.spawn_node_at(
            Point::new(0.0, 0.0),
            "Diese Behauptung ist lang genug fuer eine Zerlegung.",
            Role::Statement,
        );
        let trigger = session.nodes()[long].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 2 + 4);
        let synthesis = session
            .nodes()
            .iter()
            .find(|node| node.node.content.starts_with("Synthesis"))
            .expect("Synthesis fehlt");
        assert_eq!(synthesis.node.role, Role::Statement);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_kritisch_prueft_jede_behauptung() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("kritisch").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "X ist wahr.", Role::Statement);
        let trigger = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        assert_eq!(session.nodes().len(), 1 + 3);
        let mut contents: Vec<_> = session.nodes()[1..]
            .iter()
            .map(|node| node.node.content.clone())
            .collect();
        contents.sort();
        assert_eq!(contents, vec!["Beweis?", "Gegenargument?", "Quelle?"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Handler, der den Event-Kind ueber `event.kind()` nennt und die Nutzlast
    /// des jeweiligen Events einsammelt — ein Skript fuer alle vier Arten.
    const EVENT_PROBE: &str = r#"
fn on_node_create(event) {
    spawn_node(event.kind() + ":" + event.role, "statement", event.x, event.y);
}
fn on_selection_changed(event) {
    let oids = event.selection();
    let joined = "";
    for oid in oids { joined += oid + ","; }
    spawn_node(event.kind() + ":" + oids.len().to_string() + ":" + joined, "statement", 0.0, 0.0);
}
fn on_edge_created(event) {
    let edge = event.edge();
    let pos = get_position(edge.from);
    let y = if pos.len() >= 2 { pos[1] } else { -1.0 };
    spawn_node(event.kind() + ":" + edge.role + ":" + edge.from + "->" + edge.to, "statement", 0.0, y);
}
fn on_edge_deleted(event) {
    let edge = event.edge();
    spawn_node(event.kind() + ":" + edge.role, "statement", 0.0, 0.0);
}
"#;

    fn probe_engine() -> (WorkflowEngine, PathBuf) {
        let dir = script_dir("events", &[("probe.rhai", EVENT_PROBE)]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("probe").unwrap();
        (engine, dir)
    }

    /// Content der zuletzt angelegten Node (die Probe haengt hinten an).
    fn last_content(session: &CanvasSession) -> String {
        session
            .nodes()
            .last()
            .map(|node| node.node.content.clone())
            .unwrap_or_default()
    }

    #[test]
    fn selection_event_traegt_oids_in_reihenfolge() {
        let (engine, dir) = probe_engine();
        let mut session = empty_session();
        session.spawn_node_at(Point::new(1.0, 2.0), "A", Role::Statement);
        session.spawn_node_at(Point::new(3.0, 4.0), "B", Role::Statement);
        session.spawn_node_at(Point::new(5.0, 6.0), "C", Role::Statement);
        let oids: Vec<String> = session
            .nodes()
            .iter()
            .map(|node| node.node.id.clone())
            .collect();

        engine
            .fire(
                &mut session,
                WorkflowEvent::SelectionChanged {
                    oids: vec![oids[2].clone(), oids[0].clone()],
                },
            )
            .unwrap();

        assert_eq!(
            last_content(&session),
            // Das Probe-Skript baut die Liste per `joined += oid + ","`,
            // also mit Abschluss-Komma — die Erwartung muss das tragen.
            format!("selection:2:{},{},", oids[2], oids[0]),
            "Reihenfolge und Anzahl kommen unveraendert beim Skript an"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selection_handler_feuert_nicht_bei_create() {
        let (engine, dir) = probe_engine();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Statement);
        let trigger = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_created(&mut session, &trigger).unwrap();
        // Nur der Create-Handler laeuft: `on_selection_changed` bleibt stumm.
        assert_eq!(last_content(&session), "create:statement");
        assert_eq!(session.nodes().len(), 2, "kein zweiter Spawn aus dem Selektions-Handler");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_events_tragen_praedikat_und_enden() {
        let (engine, dir) = probe_engine();
        let mut session = empty_session();
        session.spawn_node_at(Point::new(7.0, 8.0), "A", Role::Statement);
        session.spawn_node_at(Point::new(9.0, 10.0), "B", Role::Statement);
        let from = session.nodes()[0].node.id.clone();
        let to = session.nodes()[1].node.id.clone();

        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeCreated {
                    from: from.clone(),
                    to: to.clone(),
                    role: "sys:conflicts".to_string(),
                },
            )
            .unwrap();
        assert_eq!(
            last_content(&session),
            format!("edge_create:sys:conflicts:{from}->{to}")
        );
        // `get_position` der Quelle liefert die echte Platzierung (y = 8).
        let probe = session.nodes().last().unwrap();
        assert_eq!(probe.placement.y, 8.0);

        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeDeleted {
                    from: from.clone(),
                    to: to.clone(),
                    role: "sys:conflicts".to_string(),
                },
            )
            .unwrap();
        assert_eq!(last_content(&session), "edge_delete:sys:conflicts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn event_kind_und_handler_tabelle_passen_zusammen() {
        assert_eq!(
            WorkflowEvent::Create {
                oid: "x".into(),
                role: "statement".into(),
                text: "t".into()
            }
            .kind(),
            "create"
        );
        assert_eq!(
            WorkflowEvent::SelectionChanged { oids: Vec::new() }.kind(),
            "selection"
        );
        assert_eq!(
            WorkflowEvent::EdgeCreated {
                from: "a".into(),
                to: "b".into(),
                role: "sys:child".into()
            }
            .kind(),
            "edge_create"
        );
        assert_eq!(
            WorkflowEvent::EdgeDeleted {
                from: "a".into(),
                to: "b".into(),
                role: "sys:child".into()
            }
            .kind(),
            "edge_delete"
        );
        assert_eq!(
            WorkflowEvent::NodeEdited {
                oid: "a".into(),
                old: "x".into(),
                new: "y".into()
            }
            .kind(),
            "node_edit"
        );
        assert_eq!(
            WorkflowEvent::RoleChanged {
                oid: "a".into(),
                old: "question".into(),
                new: "statement".into()
            }
            .kind(),
            "role_change"
        );
        assert_eq!(
            WorkflowEvent::NodeMoved {
                oid: "a".into(),
                old_x: 1.0,
                old_y: 2.0,
                new_x: 3.0,
                new_y: 4.0,
            }
            .kind(),
            "node_move"
        );
        // Jede Event-Art hat mindestens einen Handler-Namen (kein Event ins Leere).
        for (kind, handlers) in HANDLERS {
            assert!(!kind.is_empty() && !handlers.is_empty(), "{kind} ohne Handler");
        }
    }

    #[test]
    fn shipped_cluster_buendelt_drei_statements() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("cluster").unwrap();
        let mut session = empty_session();
        for i in 0..3 {
            session.spawn_node_at(Point::new(i as f64 * 100.0, 50.0), "Idee", Role::Statement);
        }
        let oids: Vec<String> = session
            .nodes()
            .iter()
            .map(|node| node.node.id.clone())
            .collect();
        engine
            .fire(
                &mut session,
                WorkflowEvent::SelectionChanged { oids: oids.clone() },
            )
            .unwrap();

        assert_eq!(session.nodes().len(), 4);
        let cluster = session.nodes().last().unwrap();
        assert_eq!(cluster.node.content, "Cluster-Name?");
        assert_eq!(cluster.node.role, Role::Statement);
        // Schwerpunkt der Auswahl, 200 ueber der Mitte.
        assert_eq!(cluster.placement.x, 100.0);
        assert_eq!(cluster.placement.y, -150.0);
        for oid in &oids {
            assert!(
                session.relation_between(&cluster.node.id, oid).is_some(),
                "Cluster muss alle Gewaehlten als sys:child fuehren"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_cluster_haelt_bei_zu_wenig_oder_fremder_rolle_still() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("cluster").unwrap();
        let mut session = empty_session();
        session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Statement);
        session.spawn_node_at(Point::new(10.0, 0.0), "B", Role::Statement);
        let two: Vec<String> = session
            .nodes()
            .iter()
            .map(|node| node.node.id.clone())
            .collect();
        engine
            .fire(&mut session, WorkflowEvent::SelectionChanged { oids: two })
            .unwrap();
        assert_eq!(session.nodes().len(), 2, "zwei Nodes clustern nicht");

        session.spawn_node_at(Point::new(20.0, 0.0), "Frage?", Role::Question);
        let mixed: Vec<String> = session
            .nodes()
            .iter()
            .map(|node| node.node.id.clone())
            .collect();
        engine
            .fire(&mut session, WorkflowEvent::SelectionChanged { oids: mixed })
            .unwrap();
        assert_eq!(session.nodes().len(), 3, "eine Frage faellt aus dem Cluster");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shipped_konflikt_loest_nur_widersprueche_auf() {
        let (mut engine, dir) = shipped_engine();
        engine.activate("konflikt").unwrap();
        let mut session = empty_session();
        session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Statement);
        session.spawn_node_at(Point::new(200.0, 100.0), "B", Role::Statement);
        let from = session.nodes()[0].node.id.clone();
        let to = session.nodes()[1].node.id.clone();

        // Anderes Praedikat: kein Aufloesungs-Knoten.
        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeCreated {
                    from: from.clone(),
                    to: to.clone(),
                    role: "sys:child".to_string(),
                },
            )
            .unwrap();
        assert_eq!(session.nodes().len(), 2);

        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeCreated {
                    from: from.clone(),
                    to: to.clone(),
                    role: "sys:conflicts".to_string(),
                },
            )
            .unwrap();
        assert_eq!(session.nodes().len(), 3);
        let resolution = session.nodes().last().unwrap();
        assert_eq!(resolution.node.content, "Aufloesung?");
        assert_eq!(resolution.node.role, Role::Question);
        // Mitte beider Enden (100|50) plus 150 darunter.
        assert_eq!(resolution.placement.x, 100.0);
        assert_eq!(resolution.placement.y, 200.0);
        assert!(session.relation_between(&from, &resolution.node.id).is_some());
        assert!(session.relation_between(&to, &resolution.node.id).is_some());

        // Loeschen hinterlaesst eine Spur, ein fremdes Praedikat nicht.
        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeDeleted {
                    from: from.clone(),
                    to: to.clone(),
                    role: "sys:child".to_string(),
                },
            )
            .unwrap();
        assert_eq!(session.nodes().len(), 3, "fremdes Praedikat bleibt still");
        engine
            .fire(
                &mut session,
                WorkflowEvent::EdgeDeleted {
                    from,
                    to,
                    role: "sys:conflicts".to_string(),
                },
            )
            .unwrap();
        assert_eq!(session.nodes().len(), 4);
        assert_eq!(last_content(&session), "Streit offen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const EDIT_PROBE: &str = r#"
fn on_node_edited(event) {
    spawn_node(event.kind() + ":" + event.id + ":" + event.old + "->" + event["new"], "statement", 0.0, 0.0);
}
"#;

    const ROLE_PROBE: &str = r#"
fn on_role_changed(event) {
    spawn_node(event.kind() + ":" + event.id + ":" + event.old + "->" + event["new"], "statement", 0.0, 0.0);
}
"#;

    const MOVE_PROBE: &str = r#"
fn on_node_moved(event) {
    spawn_node(event.kind() + ":" + event.id, "statement", event.new_x, event.new_y);
    spawn_node("old", "statement", event.old_x, event.old_y);
}
"#;

    #[test]
    fn node_edited_handler_sieht_nutzlast() {
        let dir = script_dir("edit", &[("probe.rhai", EDIT_PROBE)]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("probe").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "neu", Role::Statement);
        let oid = session.nodes()[rank].node.id.clone();
        engine
            .fire_on_node_edited(&mut session, &oid, "alt", "neu")
            .unwrap();
        assert_eq!(last_content(&session), format!("node_edit:{oid}:alt->neu"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn role_changed_handler_sieht_nutzlast() {
        let dir = script_dir("role", &[("probe.rhai", ROLE_PROBE)]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("probe").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Question);
        let oid = session.nodes()[rank].node.id.clone();
        engine
            .fire_on_role_changed(&mut session, &oid, "question", "statement")
            .unwrap();
        assert_eq!(
            last_content(&session),
            format!("role_change:{oid}:question->statement")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn node_moved_handler_sieht_koordinaten() {
        let dir = script_dir("move", &[("probe.rhai", MOVE_PROBE)]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("probe").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(1.0, 2.0), "A", Role::Statement);
        let oid = session.nodes()[rank].node.id.clone();
        engine
            .fire_on_node_moved(&mut session, &oid, 1.0, 2.0, 30.0, 40.0)
            .unwrap();
        assert_eq!(session.nodes().len(), 3);
        let moved: Vec<_> = session.nodes()[1..].to_vec();
        assert_eq!(moved[0].node.content, format!("node_move:{oid}"));
        assert_eq!(moved[0].placement.x, 30.0);
        assert_eq!(moved[0].placement.y, 40.0);
        assert_eq!(moved[1].node.content, "old");
        assert_eq!(moved[1].placement.x, 1.0);
        assert_eq!(moved[1].placement.y, 2.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn neue_events_ohne_handler_laufen_still_durch() {
        let dir = script_dir("noop2", &[("empty.rhai", "fn helper() { 42; }\n")]);
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("empty").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Statement);
        let oid = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_edited(&mut session, &oid, "a", "b").unwrap();
        engine
            .fire_on_role_changed(&mut session, &oid, "question", "statement")
            .unwrap();
        engine
            .fire_on_node_moved(&mut session, &oid, 0.0, 0.0, 5.0, 6.0)
            .unwrap();
        assert_eq!(session.nodes().len(), 1, "ohne Handler darf nichts spawnen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_handler_feuert_nicht_bei_node_edited() {
        let dir = script_dir(
            "nofalse",
            &[(
                "only_create.rhai",
                "fn on_node_created(event) { spawn_node(\"falsch\", \"statement\", 0.0, 0.0); }\n",
            )],
        );
        let mut engine = WorkflowEngine::new(&dir);
        engine.load_dir().unwrap();
        engine.activate("only_create").unwrap();
        let mut session = empty_session();
        let rank = session.spawn_node_at(Point::new(0.0, 0.0), "A", Role::Statement);
        let oid = session.nodes()[rank].node.id.clone();
        engine.fire_on_node_edited(&mut session, &oid, "a", "b").unwrap();
        assert_eq!(
            session.nodes().len(),
            1,
            "on_node_created darf bei fire_on_node_edited nicht laufen"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
