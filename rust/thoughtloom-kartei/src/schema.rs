//! Schema der Lern-DB — Vertrag fuer die bereits vorhandenen Dateien.
//!
//! Sie tragen Daten, deshalb bleiben Tabellen, Spaltennamen, Typen und
//! Vorgabewerte unveraendert; die Rust-Seite schreibt in dieselbe Datei.
//! `kartei_events` wird hier nur einmal angelegt — doppelt waere harmlos
//! wegen `IF NOT EXISTS`, aber ueberfluessig.

/// Tabellen der Lern-DB, in Anlagereihenfolge.
pub const TABLES: &str = "\
CREATE TABLE IF NOT EXISTS cards (
    id TEXT PRIMARY KEY, workspace TEXT NOT NULL, kind TEXT NOT NULL,
    created TEXT NOT NULL,
    question_oid TEXT, answer_oid TEXT,
    region TEXT, form TEXT,
    suspended INTEGER NOT NULL DEFAULT 0,
    stage INTEGER NOT NULL DEFAULT 1,
    deleted INTEGER NOT NULL DEFAULT 0,
    frage_text TEXT
);
CREATE TABLE IF NOT EXISTS card_items (
    card_id TEXT NOT NULL, oid TEXT NOT NULL, hidden INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(card_id, oid)
);
CREATE TABLE IF NOT EXISTS schedule (
    card_id TEXT PRIMARY KEY, due TEXT NOT NULL, interval INTEGER NOT NULL,
    resets INTEGER NOT NULL DEFAULT 0, last_review TEXT,
    stability REAL, difficulty REAL
);
CREATE TABLE IF NOT EXISTS history (
    id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT NOT NULL,
    reviewed TEXT NOT NULL, result INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS inbox (
    id TEXT PRIMARY KEY, created TEXT NOT NULL, label TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT '', done INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS kartei_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT, action TEXT NOT NULL,
    payload TEXT NOT NULL, created TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS card_sets (
    id TEXT PRIMARY KEY, workspace TEXT NOT NULL,
    name TEXT NOT NULL, created TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS set_items (
    set_id TEXT NOT NULL, card_id TEXT NOT NULL,
    ord REAL NOT NULL DEFAULT 0,
    PRIMARY KEY(set_id, card_id)
);
";

/// Nachruestungen fuer aeltere DBs.
///
/// Jede Zeile hier ist eine Spalte, die in alten Dateien fehlen kann. Die
/// Fading-Migration (`stage=2` fuer `kind='region' AND form='gegend'`) ist
/// hier **nicht** noetig: `stage` hat den Spaltenvorgabewert `1`, und eine
/// Region-Karte mit Form `gegend` legte der Altbestand nie an (einen
/// Schreiber fuer `region` gab es dort nicht).
/// Die beiden neuen Kartenspalten (`aufgabe`, `loesung`) sind **Rust-only**:
/// gelesen wird mit `SELECT c.*`, zusaetzliche Spalten stoeren also nicht.
pub const ADD_COLUMNS: &[(&str, &str)] = &[
    ("cards", "ALTER TABLE cards ADD COLUMN stage INTEGER NOT NULL DEFAULT 1"),
    ("cards", "ALTER TABLE cards ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0"),
    ("cards", "ALTER TABLE cards ADD COLUMN frage_text TEXT"),
    ("cards", "ALTER TABLE cards ADD COLUMN aufgabe TEXT"),
    ("cards", "ALTER TABLE cards ADD COLUMN loesung TEXT"),
    ("schedule", "ALTER TABLE schedule ADD COLUMN stability REAL"),
    ("schedule", "ALTER TABLE schedule ADD COLUMN difficulty REAL"),
];

/// Version der Historie-Semantik.
///
/// `history.result` war frueher `bool` (`0` falsch, `1` richtig) und ist jetzt
/// Grade (`1`-`4`). Die Umstellung laeuft **genau einmal** ueber
/// `PRAGMA user_version` — sie ist bewusst **nicht** idempotent, weil danach
/// entstandenes `Again=1` sonst zu `Good=3` verfaelscht wuerde.
pub const HISTORY_GRADE_VERSION: i64 = 1;