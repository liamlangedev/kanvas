//! Fehlertypen der Kartei-Schicht.
//!
//! Kein Fallback, keine erfundene Leerliste: eine fehlende Quelle ist ein
//! Fehler.

use std::path::PathBuf;

/// Fehler der Kartei-Schicht.
#[derive(Debug)]
pub enum KarteiError {
    /// Dateisystem-Fehler (Verzeichnis nicht anlegbar).
    Io(std::io::Error),
    /// SQLite-Fehler der eigenen Lern-DB.
    Sqlite(rusqlite::Error),
    /// Graph-Store-Fehler (nur in der Live-Aufloesung der Karten).
    Core(thoughtloom_core::CoreError),
    /// Kartei-Datei fehlt.
    NotFound(PathBuf),
    /// `cards.region` ist kein gueltiger Ausschnitt.
    Region(String),
    /// Bewertung ausserhalb 1-4.
    Grade(i64),
    /// `cards.aufgabe` ist leer — sie ist Pflicht.
    Aufgabe,
    /// Kennung ohne lebende Karte in der DB.
    UnknownCard(String),
}

impl std::fmt::Display for KarteiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KarteiError::Io(err) => write!(f, "Kartei-Verzeichnis: {err}"),
            KarteiError::Sqlite(err) => write!(f, "Kartei-DB: {err}"),
            KarteiError::Core(err) => write!(f, "Graph-Store: {err}"),
            KarteiError::Region(reason) => write!(f, "Kartei-Ausschnitt: {reason}"),
            KarteiError::NotFound(path) => {
                write!(f, "Kartei-DB {} existiert nicht", path.display())
            }
            KarteiError::Grade(grade) => write!(f, "Bewertung {grade} ist kein Grade 1-4"),
            KarteiError::Aufgabe => {
                write!(f, "Kartei: Aufgabe fehlt — sie ist Pflicht")
            }
            KarteiError::UnknownCard(id) => {
                write!(f, "Kartei: Karte {id} existiert nicht")
            }
        }
    }
}

impl From<std::io::Error> for KarteiError {
    fn from(err: std::io::Error) -> Self {
        KarteiError::Io(err)
    }
}

impl std::error::Error for KarteiError {}

impl From<rusqlite::Error> for KarteiError {
    fn from(err: rusqlite::Error) -> Self {
        KarteiError::Sqlite(err)
    }
}

impl From<thoughtloom_core::CoreError> for KarteiError {
    fn from(err: thoughtloom_core::CoreError) -> Self {
        KarteiError::Core(err)
    }
}

impl From<crate::fsrs::FsrsError> for KarteiError {
    fn from(err: crate::fsrs::FsrsError) -> Self {
        match err {
            crate::fsrs::FsrsError::Grade(grade) => KarteiError::Grade(grade),
        }
    }
}

/// Ergebnis der Kartei-Schicht. Der Fehlertyp ist ueberschreibbar.
pub type Result<T, E = KarteiError> = std::result::Result<T, E>;