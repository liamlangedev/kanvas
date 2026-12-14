//! Lernstand-Kern der thoughtloom-Kartei: FSRS-6 und die eigene Lern-DB.
//!
//! Dieses Crate ist die **Schreibseite** des Lernsystems. Es kennt keine GPU,
//! kein winit, kein egui — nur Daten und Rechnung.
//!
//! # Zwei Dateien, zwei Rollen
//!
//! * `.thoughtloom-data/kartei.sqlite3` — der Lernstand (Karten, Faelligkeit,
//!   Historie). Diese Datei gehoert diesem Crate; [`db::KarteiStore`] ist der
//!   einzige Schreiber. Bestehende Dateien tragen Lernstand, deshalb sind
//!   Schema und Spaltennamen Vertragsbestandteil.
//! * `.thoughtloom-data/store.sqlite3` — der Graph mit den Zetteln. Wird **nur
//!   lesend** ueber [`thoughtloom_core::Database`] gelesen ([`live::GraphView`]).
//!
//! # FSRS, nicht Eigenbau
//!
//! Der Lernalgorithmus ist [`fsrs`] — eine 1:1-Umsetzung von `py-fsrs` 6.3.2
//! mit denselben 21 Gewichten und derselben Formel. Die Referenzwerte im
//! Testmodul sind real mit `py-fsrs` 6.3.2 erzeugt; ohne dieses Crate gaebe
//! es zwei Wahrheiten ueber die Intervalle.
//!
//! # Keine erfundenen Daten
//!
//! Fehlt eine Quelle, ist das ein Fehler ([`KarteiError`]). Es gibt keinen
//! Fake-Fallback und keine erfundene Leerliste; eine geloeschte Object-ID in
//! einer Karte ist dagegen eine **Luecke** und kein Fehler.
//!
//! # Einstieg
//!
//! ```no_run
//! use thoughtloom_kartei::{KarteiStore, GraphView, scene_for_card, today_local};
//!
//! let store = KarteiStore::open_default()?;          // legt Schema an
//! let today = today_local();
//! let due = store.due_cards(today)?;
//! # Ok::<(), thoughtloom_kartei::KarteiError>(())
//! ```

pub mod db;
pub mod error;
pub mod fsrs;
pub mod live;
pub mod model;
pub mod schema;

pub use db::{iso_day, today_local, KarteiStore, DEFAULT_DB_REL_PATH, LEECH_RELEARN_N, LEECH_RESETS, LEECH_VERJAHR};
pub use error::{KarteiError, Result};
pub use fsrs::{CardState, Rating, ReviewOut, DEFAULT_W};
pub use live::{bounding_box, cards_containing, hidden_in_order, scene_for_card, Box2, GraphView};
pub use model::{
    Card, CardScene, Counts, Form, NodeMode, RegionRect, ReviewInfo, SceneEdge, SceneNode,
};