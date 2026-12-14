//! Phase 2: Datei-Persistenz des aktiven Workflows.
//!
//! Exaktes On-Disk-Schema des Workflow-Sidecars:
//! `{"active": <name|null>, "items": {<name>: {"template": {...},
//! "triggers": [...]}}}`. Der Pfad wird aus dem Store-Pfad abgeleitet
//! (`store.sqlite3` -> `store.workflows.json`, sonst `<pfad>/workflows.json`).
//!
//! Ladeverhalten: [`WorkflowPersistence::load`] bei
//! fehlender/korrupter Datei ohne Fehler (aktiv `None`, keine Items);
//! `create`/`toggle`/`set_active`/`delete` schreiben sofort. `set_active`
//! validiert die Mitgliedschaft bewusst **nicht** (das JSON ist reine
//! Persistenz des aktiven Namens, die Module leben als Dateien). Einzige
//! Format-Abweichung: die Einrueckung
//! (`serde_json::to_string_pretty`, 2 statt 1 Leerzeichen) — das Schema
//! (Schluessel, Sortierung via `BTreeMap`) ist identisch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::error::{CoreError, Result};

/// Leeres Template (`{}`), Vorgabe ohne explizites Template.
fn default_template() -> Json {
    Json::Object(Default::default())
}

/// Eine Workflow-Definition im Sidecar (`template` + `triggers`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkflowItem {
    /// Startstruktur (`template`); `{}` wenn nie gesetzt.
    #[serde(default = "default_template")]
    pub template: Json,
    /// Trigger-Definitionen (`triggers`); leer wenn nie gesetzt.
    #[serde(default)]
    pub triggers: Vec<Json>,
}

/// Datei-Persistenz des Workflow-Sidecars zu einem Store-Pfad.
#[derive(Clone, Debug, Default)]
pub struct WorkflowPersistence {
    path: PathBuf,
    active: Option<String>,
    items: BTreeMap<String, WorkflowItem>,
}

/// Sidecar-Pfad zu einem Store-Pfad, aus der Store-Endung abgeleitet.
pub fn sidecar_path(store_path: &Path) -> PathBuf {
    match store_path.extension().and_then(|ext| ext.to_str()) {
        Some("sqlite3") | Some("db") | Some("sqlite") => {
            store_path.with_extension("workflows.json")
        }
        _ => store_path.join("workflows.json"),
    }
}

impl WorkflowPersistence {
    /// Laedt den Sidecar zu `store_path`. Fehlt die Datei oder ist sie
    /// unlesbar/korrupt: aktiv `None`, keine Items (wie `workflows.load`).
    pub fn load(store_path: impl AsRef<Path>) -> Self {
        let path = sidecar_path(store_path.as_ref());
        let mut persistence = WorkflowPersistence {
            path,
            active: None,
            items: BTreeMap::new(),
        };
        let Ok(raw) = std::fs::read_to_string(&persistence.path) else {
            return persistence;
        };
        let Ok(value) = serde_json::from_str::<Json>(&raw) else {
            return persistence;
        };
        let Some(object) = value.as_object() else {
            return persistence;
        };
        persistence.active = object
            .get("active")
            .and_then(Json::as_str)
            .map(str::to_string);
        if let Some(Json::Object(entries)) = object.get("items") {
            for (name, definition) in entries {
                let template = definition
                    .get("template")
                    .cloned()
                    .unwrap_or_else(default_template);
                let triggers = definition
                    .get("triggers")
                    .and_then(Json::as_array)
                    .cloned()
                    .unwrap_or_default();
                persistence.items.insert(
                    name.clone(),
                    WorkflowItem { template, triggers },
                );
            }
        }
        persistence
    }

    /// Sidecar-Datei dieser Persistenz.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Schreibt den aktuellen Stand (`active` + `items`, sortiert).
    pub fn save(&self) -> Result<()> {
        let mut entries = serde_json::Map::new();
        for (name, item) in &self.items {
            entries.insert(
                name.clone(),
                Json::Object(
                    [
                        ("template".to_string(), item.template.clone()),
                        (
                            "triggers".to_string(),
                            Json::Array(item.triggers.clone()),
                        ),
                    ]
                    .into_iter()
                    .collect(),
                ),
            );
        }
        let value = Json::Object(
            [
                (
                    "active".to_string(),
                    self.active
                        .clone()
                        .map(Json::String)
                        .unwrap_or(Json::Null),
                ),
                ("items".to_string(), Json::Object(entries)),
            ]
            .into_iter()
            .collect(),
        );
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    CoreError::Io(format!("{}: {err}", parent.display()))
                })?;
            }
        }
        std::fs::write(
            &self.path,
            serde_json::to_string_pretty(&value).map_err(CoreError::Json)?,
        )
        .map_err(|err| CoreError::Io(format!("{}: {err}", self.path.display())))?;
        Ok(())
    }

    /// Legt `name` mit Template/Triggern an (ueberschreibt) und speichert.
    pub fn create(
        &mut self,
        name: &str,
        template: Option<Json>,
        triggers: Option<Vec<Json>>,
    ) -> Result<()> {
        self.items.insert(
            name.to_string(),
            WorkflowItem {
                template: template.unwrap_or_else(default_template),
                triggers: triggers.unwrap_or_default(),
            },
        );
        self.save()
    }

    /// Workflow-Definition zu `name` (`None` = unbekannt).
    pub fn get(&self, name: &str) -> Option<&WorkflowItem> {
        self.items.get(name)
    }

    /// Schalter an->aus/aus->an; gibt den aktiven Namen (oder `None`) zurueck.
    /// Unbekannte Namen: `None` ohne Speichern.
    pub fn toggle(&mut self, name: &str) -> Result<Option<String>> {
        if !self.items.contains_key(name) {
            return Ok(None);
        }
        if self.active.as_deref() == Some(name) {
            self.active = None;
        } else {
            self.active = Some(name.to_string());
        }
        self.save()?;
        Ok(self.active.clone())
    }

    /// Setzt nur das `active`-Feld (ohne Mitgliedspruefung) und speichert.
    pub fn set_active(&mut self, name: Option<&str>) -> Result<()> {
        self.active = name.map(str::to_string);
        self.save()
    }

    /// Loescht `name` (aktiver Name faellt mit); `false` = unbekannt.
    pub fn delete(&mut self, name: &str) -> Result<bool> {
        if self.items.remove(name).is_none() {
            return Ok(false);
        }
        if self.active.as_deref() == Some(name) {
            self.active = None;
        }
        self.save()?;
        Ok(true)
    }

    /// Aktiver Workflow (`None` = keiner).
    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    /// Alle Namen, sortiert.
    pub fn list_names(&self) -> Vec<String> {
        self.items.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store_path(case: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "thoughtloom-wfpersist-{case}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("store.sqlite3")
    }

    #[test]
    fn sidecar_path_liegt_neben_dem_store() {
        assert_eq!(
            sidecar_path(Path::new("/d/.thoughtloom-data/store.sqlite3")),
            PathBuf::from("/d/.thoughtloom-data/store.workflows.json")
        );
        assert_eq!(
            sidecar_path(Path::new("/d/store.db")),
            PathBuf::from("/d/store.workflows.json")
        );
        assert_eq!(
            sidecar_path(Path::new("/d/store.sqlite")),
            PathBuf::from("/d/store.workflows.json")
        );
        assert_eq!(
            sidecar_path(Path::new("/d/data")),
            PathBuf::from("/d/data/workflows.json")
        );
    }

    #[test]
    fn missing_file_loads_empty_safely() {
        let store = store_path("missing");
        let persistence = WorkflowPersistence::load(&store);
        assert!(persistence.active().is_none());
        assert!(persistence.list_names().is_empty());
        assert!(persistence.get("x").is_none());
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }

    #[test]
    fn corrupt_file_loads_empty_safely() {
        let store = store_path("corrupt");
        let sidecar = sidecar_path(&store);
        std::fs::write(&sidecar, "{kein json").unwrap();
        let persistence = WorkflowPersistence::load(&store);
        assert!(persistence.active().is_none());
        assert!(persistence.list_names().is_empty());
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }

    #[test]
    fn create_get_toggle_set_active_delete_roundtrip() {
        let store = store_path("roundtrip");
        let mut persistence = WorkflowPersistence::load(&store);
        persistence
            .create(
                "kritisch",
                Some(json!({"root": 1})),
                Some(vec![json!({"on": "node_created"})]),
            )
            .unwrap();
        persistence.create("brainstorm", None, None).unwrap();
        assert_eq!(
            persistence.list_names(),
            vec!["brainstorm".to_string(), "kritisch".to_string()]
        );
        let item = persistence.get("kritisch").unwrap();
        assert_eq!(item.template, json!({"root": 1}));
        assert_eq!(item.triggers.len(), 1);
        let fresh = WorkflowPersistence::load(&store);
        assert_eq!(fresh.list_names().len(), 2);
        assert_eq!(fresh.get("brainstorm").unwrap().template, json!({}));

        assert_eq!(persistence.toggle("kritisch").unwrap().as_deref(), Some("kritisch"));
        assert_eq!(persistence.active(), Some("kritisch"));
        assert_eq!(persistence.toggle("kritisch").unwrap(), None);

        persistence.set_active(Some("brainstorm")).unwrap();
        assert_eq!(WorkflowPersistence::load(&store).active(), Some("brainstorm"));
        // set_active ohne Mitgliedspruefung: fremder Name ok.
        persistence.set_active(Some("datei-modul")).unwrap();
        assert_eq!(persistence.active(), Some("datei-modul"));

        assert!(persistence.toggle("unbekannt").unwrap().is_none());
        persistence.set_active(Some("kritisch")).unwrap();
        assert!(persistence.delete("kritisch").unwrap());
        assert!(persistence.active().is_none());
        assert!(!persistence.delete("kritisch").unwrap());
        assert_eq!(persistence.list_names(), vec!["brainstorm".to_string()]);
        let _ = std::fs::remove_dir_all(store.parent().unwrap());
    }
}
