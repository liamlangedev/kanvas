//! Fehlertyp des Kerns.
//!
//! Die Leseseite ([`crate::Database`]) und die Schreibseite
//! ([`crate::StoreWriter`]) teilen sich diesen Typ: die Schreibfehler
//! (`UnknownObject`, `DuplicateObject`, `MissingPlacement`, `UnknownRelation`,
//! `DuplicateRelation`, `InvalidMutation`) sagen genau, welche Mutation den
//! Batch verworfen hat — der Writer rollt dann die ganze Transaktion zurueck.

use std::fmt;
use std::path::PathBuf;

/// Fehler beim Oeffnen oder Lesen des Stores.
#[derive(Debug)]
pub enum CoreError {
    /// SQLite-Fehler (Query, Spalten, Constraints).
    Sqlite(rusqlite::Error),
    /// Unlesbare JSON-Config (`views.config`).
    Json(serde_json::Error),
    /// Der Store existiert nicht (falscher Pfad).
    StoreNotFound(PathBuf),
    /// Der Store hat nicht das erwartete Schema.
    Schema(String),
    /// Der Workspace existiert nicht.
    UnknownWorkspace(String),
    /// Ein Raum mit diesem Namen existiert bereits (der Name ist eindeutig,
    /// auch verworfene Raeume sperren ihn — wie `DuplicateObject` bei IDs).
    DuplicateWorkspace(String),
    /// Die View existiert nicht.
    UnknownView(String),
    /// Der Workspace hat keine View (also keine Canvas-Ansicht).
    NoCanvasView(String),
    /// Das Objekt existiert nicht (unbekannt oder geloescht) — eine Mutation
    /// nennt es direkt (z. B. [`crate::Mutation::SetContent`]).
    UnknownObject(String),
    /// Ein Objekt mit dieser ID existiert bereits (`SpawnObject` wuerde den
    /// Primaerschluessel verletzen, auch gegen einen Tombstone).
    DuplicateObject(String),
    /// Eine Platzierung `(view, object)` hat keine gueltige Objekt-Referenz:
    /// das Objekt fehlt oder ist geloescht.
    MissingPlacement {
        /// View der Platzierung.
        view: String,
        /// Objekt-ID, auf die die Platzierung zeigen sollte.
        object: String,
    },
    /// Die Relation existiert nicht (`Store.delete_relation` wirft dafuer
    /// `Unbekannte Relation`).
    UnknownRelation(String),
    /// Eine Relation mit dieser ID ist bereits **lebend** (`SpawnRelation`
    /// wuerde den Primaerschluessel verletzen). Ein Tombstone derselben ID
    /// ist kein Fehler — der wird wiederbelebt.
    DuplicateRelation(String),
    /// Die Mutation ist unbrauchbar (leere ID, NaN-Koordinate, kaputte
    /// View-Config). Die Meldung nennt den Grund.
    InvalidMutation(String),
    /// Der Operator ist unbekannt (kein Eintrag in der Registry).
    UnknownOperator(String),
    /// Ein Operator mit dieser ID ist bereits registriert.
    DuplicateOperator(String),
    /// Das Profil ist unbekannt (keine Datei in `.thoughtloom/profiles/`).
    UnknownProfile(String),
    /// Datei-/Verzeichnisfehler der TOML-Schichten oder des Profilzustands
    /// (Lesen/Schreiben von `.thoughtloom/...`). Fehlende Dateien beim Laden
    /// sind dagegen kein Fehler (leere Schicht, siehe `kernel`).
    Io(String),
    /// Rhai-Workflow-Fehler der Phase 2 (`workflow`/`workflow_persistence`):
    /// Skript-Parse-/Laufzeitfehler, fehlende Skripte und unerfuellbare
    /// Workflow-Intents (z. B. `relate` auf unbekannte Enden). Die Meldung
    /// nennt Skript und Grund.
    Workflow(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Sqlite(err) => write!(f, "SQLite-Fehler: {err}"),
            CoreError::Json(err) => write!(f, "JSON-Fehler: {err}"),
            CoreError::StoreNotFound(path) => {
                write!(f, "Store nicht gefunden: {}", path.display())
            }
            CoreError::Schema(msg) => write!(f, "Store-Schema unerwartet: {msg}"),
            CoreError::UnknownWorkspace(id) => write!(f, "Unbekannter Workspace: {id}"),
            CoreError::DuplicateWorkspace(name) => write!(f, "Raum existiert bereits: {name}"),
            CoreError::UnknownView(id) => write!(f, "Unbekannte View: {id}"),
            CoreError::NoCanvasView(id) => {
                write!(f, "Workspace {id} hat keine View (keine Canvas-Ansicht)")
            }
            CoreError::UnknownObject(id) => write!(f, "Unbekanntes Objekt: {id}"),
            CoreError::DuplicateObject(id) => write!(f, "Objekt existiert bereits: {id}"),
            CoreError::MissingPlacement { view, object } => write!(
                f,
                "Platzierung ({view}, {object}) ohne lebendes Objekt (fehlt oder geloescht)"
            ),
            CoreError::UnknownRelation(id) => write!(f, "Unbekannte Relation: {id}"),
            CoreError::DuplicateRelation(id) => {
                write!(f, "Relation existiert bereits (lebend): {id}")
            }
            CoreError::InvalidMutation(msg) => write!(f, "Ungueltige Mutation: {msg}"),
            CoreError::UnknownOperator(id) => write!(f, "Unbekannter Operator: {id}"),
            CoreError::DuplicateOperator(id) => write!(f, "Operator bereits registriert: {id}"),
            CoreError::UnknownProfile(name) => write!(f, "Unbekanntes Profil: {name}"),
            CoreError::Io(msg) => write!(f, "IO-Fehler: {msg}"),
            CoreError::Workflow(msg) => write!(f, "Workflow-Fehler: {msg}"),
        }
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CoreError::Sqlite(err) => Some(err),
            CoreError::Json(err) => Some(err),
            CoreError::StoreNotFound(_)
            | CoreError::Schema(_)
            | CoreError::UnknownWorkspace(_)
            | CoreError::DuplicateWorkspace(_)
            | CoreError::UnknownView(_)
            | CoreError::NoCanvasView(_)
            | CoreError::UnknownObject(_)
            | CoreError::DuplicateObject(_)
            | CoreError::MissingPlacement { .. }
            | CoreError::UnknownRelation(_)
            | CoreError::DuplicateRelation(_)
            | CoreError::InvalidMutation(_)
            | CoreError::UnknownOperator(_)
            | CoreError::DuplicateOperator(_)
            | CoreError::UnknownProfile(_)
            | CoreError::Io(_)
            | CoreError::Workflow(_) => None,
        }
    }
}

impl From<rusqlite::Error> for CoreError {
    fn from(err: rusqlite::Error) -> Self {
        CoreError::Sqlite(err)
    }
}

impl From<serde_json::Error> for CoreError {
    fn from(err: serde_json::Error) -> Self {
        CoreError::Json(err)
    }
}

impl From<std::io::Error> for CoreError {
    fn from(err: std::io::Error) -> Self {
        CoreError::Io(err.to_string())
    }
}

/// Ergebnis des Kerns (Fehlertyp voreingestellt, gezielt ueberschreibbar).
pub type Result<T, E = CoreError> = std::result::Result<T, E>;
