//! Phase 1.2: GUI-freier Konfigurationskern.
//!
//! Enthalten: [`OperatorRegistry`] (stabile Operator-IDs als Closures gegen
//! [`CanvasSession`]), [`Settings`] (vier TOML-Schichten in der Preazedenz
//! `personal -> project -> package -> default`, erster Treffer gewinnt) und
//! [`ProfileManager`] (`.thoughtloom/profiles/*.toml` plus
//! `.thoughtloom/active_profile`).
//!
//! Nicht enthalten (spaetere Phasen): Bindings, graph-Operatoren,
//! motion-Defaults, Rollen-/Praedikat-Tabellen. Rollen und Praedikate stehen
//! bereits in [`crate::model`] und werden hier bewusst nicht dupliziert.
//!
//! # Closure-API gegen `CanvasSession`
//!
//! Die Registry kennt keine Canvas-Interna: ein Handler bekommt
//! `&mut CanvasSession` plus [`OperatorContext`] und ruft darin die
//! bestehende Sitzungs-API (`move_node`, `spawn_node_at`, `set_role`, ...).
//! Das ist die kleinste kohaerente Form — keine eigenen Args-/Outcome-Typen,
//! keine Duplikate der Sitzungsmethoden. Fehler laufen ueber
//! [`CoreError`]/[`Result`].

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use crate::commands::CanvasSession;
use crate::error::{CoreError, Result};

// ---------------------------------------------------------- OperatorRegistry

/// Metadaten eines Operators (ohne Handler).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorMeta {
    pub label: String,
    pub group: String,
    pub token: Option<String>,
    pub scope: String,
    pub desc: String,
    pub requires: Vec<String>,
}

impl Default for OperatorMeta {
    fn default() -> Self {
        OperatorMeta {
            label: String::new(),
            group: "general".to_string(),
            token: None,
            scope: "global".to_string(),
            desc: String::new(),
            requires: Vec::new(),
        }
    }
}

impl OperatorMeta {
    pub fn new(
        label: impl Into<String>,
        group: impl Into<String>,
        token: Option<String>,
        scope: impl Into<String>,
        desc: impl Into<String>,
        requires: Vec<String>,
    ) -> Self {
        OperatorMeta {
            label: label.into(),
            group: group.into(),
            token,
            scope: scope.into(),
            desc: desc.into(),
            requires,
        }
    }
}

/// Kontextschluessel eines Operator-Aufrufs: fehlend oder leer heisst
/// "fehlt".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperatorContext {
    values: HashMap<String, String>,
}

impl OperatorContext {
    pub fn new() -> Self {
        OperatorContext {
            values: HashMap::new(),
        }
    }

    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.values.insert(key.to_string(), value.to_string());
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// `true`, wenn der Schluessel gesetzt und nicht leer ist.
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some_and(|v| !v.is_empty())
    }
}

/// Handler-Signatur: bestehende [`CanvasSession`]-API plus Kontext.
pub type OperatorHandler =
    Box<dyn Fn(&mut CanvasSession, &OperatorContext) -> Result<()> + Send + Sync>;

/// Ein registrierter Operator (ID + Meta; Handler ist nicht klonbar).
pub struct Operator {
    op_id: String,
    meta: OperatorMeta,
    handler: OperatorHandler,
}

impl std::fmt::Debug for Operator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Operator")
            .field("op_id", &self.op_id)
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

impl Operator {
    pub fn op_id(&self) -> &str {
        &self.op_id
    }

    pub fn meta(&self) -> &OperatorMeta {
        &self.meta
    }
}

/// Registry stabiler Operator-IDs (Registrierung per Closure).
#[derive(Default)]
pub struct OperatorRegistry {
    items: HashMap<String, Operator>,
}

impl std::fmt::Debug for OperatorRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OperatorRegistry")
            .field("op_ids", &self.op_ids())
            .finish()
    }
}

impl OperatorRegistry {
    pub fn new() -> Self {
        OperatorRegistry {
            items: HashMap::new(),
        }
    }

    /// Registriert `handler` unter `op_id` mit Default-Meta (Label = ID,
    /// Gruppe `general`, Scope `global`). Fehler bei Doppelregistrierung.
    pub fn register<F>(&mut self, op_id: &str, handler: F) -> Result<()>
    where
        F: Fn(&mut CanvasSession, &OperatorContext) -> Result<()> + Send + Sync + 'static,
    {
        let mut meta = OperatorMeta::default();
        meta.label = op_id.to_string();
        self.register_with_meta(op_id, meta, handler)
    }

    /// Wie [`OperatorRegistry::register`], mit expliziten Metadaten
    /// (Label/Gruppe/Token/Scope/Desc/Requires).
    pub fn register_with_meta<F>(
        &mut self,
        op_id: &str,
        meta: OperatorMeta,
        handler: F,
    ) -> Result<()>
    where
        F: Fn(&mut CanvasSession, &OperatorContext) -> Result<()> + Send + Sync + 'static,
    {
        if op_id.trim().is_empty() {
            return Err(CoreError::InvalidMutation(
                "register ohne Operator-ID".to_string(),
            ));
        }
        if self.items.contains_key(op_id) {
            return Err(CoreError::DuplicateOperator(op_id.to_string()));
        }
        self.items.insert(
            op_id.to_string(),
            Operator {
                op_id: op_id.to_string(),
                meta,
                handler: Box::new(handler),
            },
        );
        Ok(())
    }

    /// Ruft einen Operator auf: erst `requires`-Pruefung gegen `ctx`
    /// (fehlende Schluessel -> [`CoreError::InvalidMutation`]), dann der
    /// Handler.
    pub fn call(
        &self,
        op_id: &str,
        session: &mut CanvasSession,
        ctx: &OperatorContext,
    ) -> Result<()> {
        let item = self
            .items
            .get(op_id)
            .ok_or_else(|| CoreError::UnknownOperator(op_id.to_string()))?;
        let missing: Vec<&str> = item
            .meta
            .requires
            .iter()
            .map(String::as_str)
            .filter(|key| !ctx.has(key))
            .collect();
        if !missing.is_empty() {
            return Err(CoreError::InvalidMutation(format!(
                "Operator {op_id} nicht ausfuehrbar; fehlt: {}",
                missing.join(", ")
            )));
        }
        (item.handler)(session, ctx)
    }

    pub fn get(&self, op_id: &str) -> Result<&Operator> {
        self.items
            .get(op_id)
            .ok_or_else(|| CoreError::UnknownOperator(op_id.to_string()))
    }

    pub fn contains(&self, op_id: &str) -> bool {
        self.items.contains_key(op_id)
    }

    /// Alle IDs in stabiler Sortierung.
    pub fn op_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.items.keys().cloned().collect();
        ids.sort();
        ids
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

// ----------------------------------------------------------------- Settings

/// Vier TOML-Schichten in Preazedenzordnung (erste gewinnt):
/// `personal -> project -> package -> default`.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    layers: Vec<toml::Value>,
}

impl Settings {
    /// Leere Settings (keine Schicht).
    pub fn empty() -> Self {
        Settings { layers: Vec::new() }
    }

    /// Schichten direkt aus Werten (Reihenfolge = Preazedenz, erste gewinnt).
    pub fn from_values(layers: Vec<toml::Value>) -> Self {
        Settings { layers }
    }

    /// Laedt vier Dateien als Schichten; `None` ueberspringt die Schicht.
    /// Fehlende oder unlesbare Dateien und kaputtes TOML ergeben eine leere
    /// Schicht (robustes Verhalten, kein Fehler).
    pub fn from_files(
        personal: Option<&Path>,
        project: Option<&Path>,
        package: Option<&Path>,
        default: Option<&Path>,
    ) -> Self {
        Settings {
            layers: [personal, project, package, default]
                .into_iter()
                .map(read_layer)
                .collect(),
        }
    }

    /// Konventionelle Pfade ab dem Arbeitsverzeichnis:
    /// personal `$HOME/.config/thoughtloom/settings.toml` (fehlt ohne `HOME`),
    /// project `.thoughtloom/settings.toml`, package `package/settings.toml`,
    /// default `settings/default.toml`. Fehlendes bleibt leer.
    pub fn load() -> Self {
        let personal = std::env::var("HOME")
            .ok()
            .map(|home| PathBuf::from(home).join(".config/thoughtloom/settings.toml"));
        Settings::from_files(
            personal.as_deref(),
            Some(Path::new(".thoughtloom/settings.toml")),
            Some(Path::new("package/settings.toml")),
            Some(Path::new("settings/default.toml")),
        )
    }

    /// Anzahl der Schichten (immer 4 bei `from_files`/`load`, sonst beliebig).
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Roher Schichtwert zum Punkt-Schluessel (`a.b.c` wandert durch
    /// TOML-Tabellen); erste Schicht mit Treffer gewinnt.
    pub fn raw(&self, key: &str) -> Option<&toml::Value> {
        for layer in &self.layers {
            if let Some(value) = lookup(layer, key) {
                return Some(value);
            }
        }
        None
    }

    /// Getypter Zugriff: erster Treffer ueber die Schichten, als `T`
    /// deserialisiert; `None` bei fehlendem Schluessel oder Typfehler.
    /// Fehlende Dateien sind leere Schichten (siehe `from_files`).
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let value = self.raw(key)?.clone();
        T::deserialize(value).ok()
    }
}

/// Eine Schicht lesen; alles Nicht-Lesbare wird eine leere Tabelle.
fn read_layer(path: Option<&Path>) -> toml::Value {
    let Some(path) = path else {
        return empty_table();
    };
    let text = std::fs::read_to_string(path).unwrap_or_default();
    if text.trim().is_empty() {
        return empty_table();
    }
    toml::from_str(&text).unwrap_or_else(|_| empty_table())
}

fn empty_table() -> toml::Value {
    toml::Value::Table(toml::map::Map::new())
}

/// Punkt-Schluessel in TOML-Tabellen aufloesen.
fn lookup<'a>(value: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    if key.trim().is_empty() {
        return None;
    }
    let mut current = value;
    for part in key.split('.') {
        current = current.get(part)?;
    }
    Some(current)
}

// ------------------------------------------------------------ ProfileManager

/// Ein Profil: Name (Dateistemm) plus TOML-Werte.
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub values: toml::Value,
}

/// Profile aus `.thoughtloom/profiles/*.toml` plus aktivem Zustand aus
/// `.thoughtloom/active_profile` (getrimmter Name, fehlende Datei = kein aktives
/// Profil). Laden ist robust: fehlende Verzeichnisse/Dateien und kaputte
/// TOML-Dateien werden uebersprungen, nie als Fehler gemeldet.
#[derive(Clone, Debug)]
pub struct ProfileManager {
    root: PathBuf,
    profiles: BTreeMap<String, toml::Value>,
    active: Option<String>,
}

impl ProfileManager {
    /// Laedt alle Profile unter `root` (`.thoughtloom/...` haengt an `root`).
    pub fn load(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let base = root.join(".thoughtloom");
        let mut profiles = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(base.join("profiles")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }
                let name = match path.file_stem().and_then(|s| s.to_str()) {
                    Some(name) if !name.trim().is_empty() => name.to_string(),
                    _ => continue,
                };
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                if text.trim().is_empty() {
                    continue;
                }
                if let Ok(value) = toml::from_str::<toml::Value>(&text) {
                    profiles.insert(name, value);
                }
            }
        }
        let active = std::fs::read_to_string(base.join("active_profile"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .filter(|s| profiles.contains_key(s));
        ProfileManager {
            root,
            profiles,
            active,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Alle Profilnamen, sortiert.
    pub fn list(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    pub fn contains(&self, name: &str) -> bool {
        self.profiles.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&toml::Value> {
        self.profiles.get(name)
    }

    /// Aktives Profil (Name aus `.thoughtloom/active_profile`, nur wenn die
    /// Profildatei dazu existiert).
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// Werte des aktiven Profils, falls eines gesetzt ist.
    pub fn active_values(&self) -> Option<&toml::Value> {
        self.active.as_ref().and_then(|name| self.profiles.get(name))
    }

    /// Aktiviert ein vorhandenes Profil und persistiert den Namen in
    /// `.thoughtloom/active_profile`. Unbekannte Namen melden
    /// [`CoreError::UnknownProfile`].
    pub fn set_active(&mut self, name: &str) -> Result<()> {
        if !self.profiles.contains_key(name) {
            return Err(CoreError::UnknownProfile(name.to_string()));
        }
        let base = self.root.join(".thoughtloom");
        std::fs::create_dir_all(&base).map_err(|err| {
            CoreError::Io(format!("{}: {err}", base.display()))
        })?;
        std::fs::write(base.join("active_profile"), format!("{name}\n")).map_err(|err| {
            CoreError::Io(format!("active_profile: {err}"))
        })?;
        self.active = Some(name.to_string());
        Ok(())
    }

    /// Deaktiviert das Profil (Datei entfernen; fehlende Datei ist ok).
    pub fn clear_active(&mut self) -> Result<()> {
        let path = self.root.join(".thoughtloom/active_profile");
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(CoreError::Io(format!("{}: {err}", path.display()))),
        }
        self.active = None;
        Ok(())
    }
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

    #[test]
    fn register_call_and_ids_sorted() {
        let mut registry = OperatorRegistry::new();
        assert!(registry.is_empty());
        registry
            .register("b.op", |session, _ctx| {
                session.pan_pixels(10.0, 0.0);
                Ok(())
            })
            .unwrap();
        registry
            .register("a.op", |_session, _ctx| Ok(()))
            .unwrap();
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.op_ids(), vec!["a.op".to_string(), "b.op".to_string()]);

        let mut session = empty_session();
        let before = session.camera().center.x;
        registry
            .call("b.op", &mut session, &OperatorContext::new())
            .unwrap();
        assert!(session.camera().center.x < before);
    }

    #[test]
    fn duplicate_and_unknown_operator_errors() {
        let mut registry = OperatorRegistry::new();
        registry.register("x.op", |_, _| Ok(())).unwrap();
        let err = registry.register("x.op", |_, _| Ok(())).unwrap_err();
        assert!(matches!(err, CoreError::DuplicateOperator(id) if id == "x.op"));

        let mut session = empty_session();
        let err = registry
            .call("missing.op", &mut session, &OperatorContext::new())
            .unwrap_err();
        assert!(matches!(err, CoreError::UnknownOperator(id) if id == "missing.op"));
        assert!(registry.get("missing.op").is_err());
    }

    #[test]
    fn requires_context_checked_before_handler() {
        let mut registry = OperatorRegistry::new();
        let meta = OperatorMeta::new(
            "Guarded",
            "test",
            None,
            "global",
            "",
            vec!["spatial_view".to_string()],
        );
        registry
            .register_with_meta(
                "guarded.op",
                meta,
                |session, _ctx| {
                    session.pan_pixels(1.0, 0.0);
                    Ok(())
                },
            )
            .unwrap();

        let mut session = empty_session();
        let before = session.camera().center.x;
        let err = registry
            .call("guarded.op", &mut session, &OperatorContext::new())
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
        assert_eq!(session.camera().center.x, before);

        registry
            .call(
                "guarded.op",
                &mut session,
                &OperatorContext::new().with("spatial_view", "yes"),
            )
            .unwrap();
        assert!(session.camera().center.x < before);
    }

    #[test]
    fn empty_op_id_rejected() {
        let mut registry = OperatorRegistry::new();
        let err = registry.register("  ", |_, _| Ok(())).unwrap_err();
        assert!(matches!(err, CoreError::InvalidMutation(_)));
    }
}
