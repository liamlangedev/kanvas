//! Schreib- und Lesezugriff auf die Lern-DB `.thoughtloom-data/kartei.sqlite3`.
//!
//! Eigene Verbindung, **nicht** `thoughtloom_core::Database`: jene ist hart auf
//! `PRAGMA query_only=1` gesetzt, hier wird geschrieben. Die Datei traegt den
//! Lernstand; Schema, Spaltennamen und Semantik sind Vertragsbestandteil.
//!
//! Die Lernlogik im Ueberblick:
//! - neue Karte anlegen (Faelligkeit sofort)
//! - Karten lesen (Schedule-Join, `region`-JSON, `hidden_oids`)
//! - Heilserie (Successive Relearning)
//! - bewerten (FSRS, Leech, Verjaehrung, Fading)
//! - Leech freigeben
//! - `user_version`-Migration der `history`-Grade (bewusst nicht idempotent)

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, NaiveDate};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::error::{KarteiError, Result};
use crate::fsrs::{self, Rating};
use crate::model::{Card, CardSet, Counts, Form, RegionRect, ReviewInfo};
use crate::schema;

/// Standardpfad relativ zum Arbeitsverzeichnis.
pub const DEFAULT_DB_REL_PATH: &str = ".thoughtloom-data/kartei.sqlite3";

/// Ab so vielen Resets gilt eine Karte als Leech.
pub const LEECH_RESETS: i64 = 3;
/// So viele aufeinanderfolgende Abrufe heilen.
pub const LEECH_RELEARN_N: i64 = 3;
/// Verjaehrung des Reset-Zaehlers in Tagen.
pub const LEECH_VERJAHR: i64 = 30;

/// Heutiges Datum in der lokalen Zeitzone.
///
/// Also **lokal**, nicht UTC.
pub fn today_local() -> NaiveDate {
    Local::now().date_naive()
}

/// Die Lern-DB.
pub struct KarteiStore {
    conn: Connection,
    path: PathBuf,
}

impl KarteiStore {
    /// Oeffnet (oder legt an) die Lern-DB unter `path`.
    ///
    /// Legt fehlende Tabellen an, roestet fehlende Spalten nach und wendet die
    /// einmalige `history`-Migration an.
    pub fn open(path: impl AsRef<Path>) -> Result<KarteiStore> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let conn = Connection::open_with_flags(&path, flags)?;
        // WAL, und ein Wartezeitfenster, damit eine zweite Workbench
        // parallel arbeiten darf.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")?;
        let store = KarteiStore { conn, path };
        store.create_schema()?;
        store.add_missing_columns()?;
        store.migrate_history_grades()?;
        Ok(store)
    }

    /// Oeffnet die Lern-DB am Standardpfad im **aktuellen Arbeitsverzeichnis**.
    pub fn open_default() -> Result<KarteiStore> {
        KarteiStore::open(DEFAULT_DB_REL_PATH)
    }

    /// Der geoeffnete Pfad.
    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    fn create_schema(&self) -> Result<()> {
        self.conn.execute_batch(schema::TABLES)?;
        Ok(())
    }

    /// Spalten nachroesten, die aelteren Dateien fehlen.
    ///
    /// Geprueft wird gegen `PRAGMA table_info`, nicht gegen eine Versionsnummer:
    /// so ist der Aufruf beliebig oft wiederholbar.
    fn add_missing_columns(&self) -> Result<()> {
        let mut done: Vec<&str> = Vec::new();
        for (table, statement) in schema::ADD_COLUMNS {
            let column = statement
                .rsplit(" ADD COLUMN ")
                .next()
                .and_then(|rest| rest.split_whitespace().next())
                .expect("ADD COLUMN ohne Spaltennamen");
            if done.contains(&column) {
                continue;
            }
            if !self.has_column(table, column)? {
                self.conn.execute_batch(statement)?;
            }
            done.push(column);
        }
        self.conn.execute_batch("PRAGMA user_version;")?;
        Ok(())
    }

    fn has_column(&self, table: &str, column: &str) -> Result<bool> {
        let mut statement = self
            .conn
            .prepare(&format!("PRAGMA table_info({table})"))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `history.result` von `bool` auf Grade umstellen — **genau einmal**.
    ///
    /// Bewusst **nicht** idempotent: nach der Umstellung entstandene
    /// `Again=1`-Zeilen wuerden bei einem zweiten Lauf zu `Good=3` verfaelscht.
    fn migrate_history_grades(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version < schema::HISTORY_GRADE_VERSION {
            self.conn
                .execute("UPDATE history SET result=3 WHERE result=1", [])?;
            self.conn
                .execute_batch(&format!("PRAGMA user_version={}", schema::HISTORY_GRADE_VERSION))?;
        }
        Ok(())
    }

    // -- Karten lesen -------------------------------------------------------

    /// Alle lebenden Karten samt Lernstand, in Anlagereihenfolge.
    pub fn cards(&self) -> Result<Vec<Card>> {
        let mut statement = self.conn.prepare(
            "SELECT c.id, c.workspace, c.kind, c.question_oid, c.answer_oid, \
             c.region, c.form, c.suspended, c.stage, c.deleted, c.frage_text, \
             c.aufgabe, c.loesung, \
             s.due, s.interval, s.resets, s.last_review, s.stability, s.difficulty \
             FROM cards c LEFT JOIN schedule s ON s.card_id=c.id \
             WHERE c.deleted=0 ORDER BY c.created",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                Card {
                    id: row.get(0)?,
                    workspace: row.get(1)?,
                    kind: row.get(2)?,
                    question_oid: row.get(3)?,
                    answer_oid: row.get(4)?,
                    region: None,
                    form: None,
                    suspended: row.get::<_, i64>(7)? != 0,
                    stage: row.get(8)?,
                    deleted: row.get::<_, i64>(9)? != 0,
                    frage_text: row.get(10)?,
                    aufgabe: row.get(11)?,
                    loesung: row.get(12)?,
                    due: row.get::<_, Option<String>>(13)?.unwrap_or_default(),
                    interval: row.get::<_, Option<i64>>(14)?.unwrap_or(1),
                    resets: row.get::<_, Option<i64>>(15)?.unwrap_or(0),
                    last_review: None,
                    stability: row.get(17)?,
                    difficulty: row.get(18)?,
                    hidden_oids: Vec::new(),
                },
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(16)?,
            ))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (mut card, region, form, last_review) = row?;
            card.region = match region {
                Some(text) if !text.is_empty() => Some(
                    serde_json::from_str(&text)
                        .map_err(|err| KarteiError::Region(err.to_string()))?,
                ),
                _ => None,
            };
            card.form = match form {
                Some(text) if !text.is_empty() => Some(Form::parse(&text)),
                _ => None,
            };
            card.last_review = match last_review {
                Some(text) if !text.is_empty() => {
                    NaiveDate::parse_from_str(&text, "%Y-%m-%d").ok()
                }
                _ => None,
            };
            card.hidden_oids = self.hidden_oids(&card.id)?;
            out.push(card);
        }
        Ok(out)
    }

    /// Eine Karte per Kennung.
    pub fn card(&self, id: &str) -> Result<Option<Card>> {
        Ok(self.cards()?.into_iter().find(|card| card.id == id))
    }

    /// Die verdeckten Object-IDs einer Karte.
    pub fn hidden_oids(&self, card_id: &str) -> Result<Vec<String>> {
        let mut statement = self
            .conn
            .prepare("SELECT oid FROM card_items WHERE card_id=? AND hidden=1")?;
        let rows = statement.query_map(params![card_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// `card_items` einer Karte: `(oid, hidden)` je Zettel, DB-Reihenfolge.
    ///
    /// Der Anlege-/Bearbeitungs-Dialog braucht die **Mitgliedschaft** samt
    /// Verdeckungswert (nicht nur die Verdeckten wie
    /// [`KarteiStore::hidden_oids`]), um die Liste vorzubefuellen.
    pub fn card_items(&self, card_id: &str) -> Result<Vec<(String, bool)>> {
        let mut statement = self.conn.prepare(
            "SELECT oid, hidden FROM card_items WHERE card_id=? ORDER BY rowid",
        )?;
        let rows = statement.query_map(params![card_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Faellige, nicht stillgelegte Karten.
    pub fn due_cards(&self, today: NaiveDate) -> Result<Vec<Card>> {
        Ok(self
            .cards()?
            .into_iter()
            .filter(|card| !card.suspended && card.is_due(today))
            .collect())
    }

    /// Stillgelegte Karten.
    pub fn leeches(&self) -> Result<Vec<Card>> {
        Ok(self
            .cards()?
            .into_iter()
            .filter(|card| card.suspended)
            .collect())
    }

    /// Kennzahlen.
    pub fn counts(&self, today: NaiveDate) -> Result<Counts> {
        let cards = self.cards()?;
        Ok(Counts {
            total: cards.len(),
            due: cards
                .iter()
                .filter(|c| !c.suspended && c.is_due(today))
                .count(),
            leeches: cards.iter().filter(|c| c.suspended).count(),
        })
    }

    // -- Karten anlegen -----------------------------------------------------

    /// Neue Region-Karte: Ausschnitt, Aufgabe, Loesung, Zettel mit Verdeckung.
    ///
    /// * `kind='region'`, `form='kontext'` — hier entstehen nur
    ///   Zettelnetz-Karten; Frage-Karten werden nur gelesen, nicht angelegt.
    /// * `items` liefert die `card_items`-Zeilen: `(oid, hidden)` je Zettel.
    ///   `hidden=false` ist der Default: die Zeile wird **sichtbar** gelegt
    ///   (`hidden=0`), nur die gewuenschten tragen `1`.
    /// * Faellig sofort: `schedule(card_id, due=today, interval=1)`.
    /// * Eine `history`-Zeile entsteht **nicht** — noch nicht bewertet.
    ///
    /// `aufgabe` ist Pflicht (leer = [`KarteiError::Aufgabe`]); `loesung`
    /// darf leer sein und wird dann als `NULL` abgelegt (dann nur
    /// Aufdecken). Beide Spalten sind Zusatz dieses Crates: Leser, die
    /// `SELECT c.*` benutzen, stoeren sich an ihnen nicht.
    pub fn create_region_card(
        &mut self,
        today: NaiveDate,
        workspace: &str,
        region: RegionRect,
        aufgabe: &str,
        loesung: Option<&str>,
        items: &[(String, bool)],
    ) -> Result<String> {
        let aufgabe = aufgabe.trim();
        if aufgabe.is_empty() {
            return Err(KarteiError::Aufgabe);
        }
        let loesung = loesung.map(str::trim).filter(|text| !text.is_empty());
        let id = uuid::Uuid::new_v4().to_string();
        let now = thoughtloom_core::now_iso();
        let region_json =
            serde_json::to_string(&region).map_err(|err| KarteiError::Region(err.to_string()))?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO cards(id,workspace,kind,created,region,form,aufgabe,loesung) \
             VALUES(?,?,?,?,?,?,?,?)",
            params![id, workspace, "region", now, region_json, "kontext", aufgabe, loesung],
        )?;
        for (oid, hidden) in items {
            tx.execute(
                "INSERT OR REPLACE INTO card_items(card_id,oid,hidden) VALUES(?,?,?)",
                params![id, oid, if *hidden { 1 } else { 0 }],
            )?;
        }
        tx.execute(
            "INSERT INTO schedule(card_id,due,interval) VALUES(?,?,?)",
            params![id, today.format("%Y-%m-%d").to_string(), 1],
        )?;
        tx.execute(
            "INSERT INTO kartei_events(action,payload,created) VALUES(?,?,?)",
            params![
                "card.create",
                serde_json::json!({
                    "id": id,
                    "kind": "region",
                    "items": items.len(),
                })
                .to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Region-Karte bearbeiten: Ausschnitt, Aufgabe, Loesung, Zettel.
    ///
    /// `card_items` wird **vollstaendig ersetzt** (loeschen + neu anlegen),
    /// `region`/`aufgabe`/`loesung` ueberschrieben. **`schedule` bleibt
    /// unangetastet** — der FSRS-Fortschritt (due, interval, stability,
    /// difficulty, resets, last_review) ueberlebt den Edit byteweise. Der
    /// gespeicherte Ausschnitt gehoert zur Karte; beim Bearbeiten bleibt er
    /// erhalten, sonst verschuebe sich die Karte bei jedem Edit.
    ///
    /// Unbekannte Kennung = [`KarteiError::UnknownCard`], leere Aufgabe =
    /// [`KarteiError::Aufgabe`].
    pub fn update_region_card(
        &mut self,
        id: &str,
        region: RegionRect,
        aufgabe: &str,
        loesung: Option<&str>,
        items: &[(String, bool)],
    ) -> Result<()> {
        let aufgabe = aufgabe.trim();
        if aufgabe.is_empty() {
            return Err(KarteiError::Aufgabe);
        }
        let loesung = loesung.map(str::trim).filter(|text| !text.is_empty());
        let region_json =
            serde_json::to_string(&region).map_err(|err| KarteiError::Region(err.to_string()))?;

        let tx = self.conn.transaction()?;
        let rows = tx.execute(
            "UPDATE cards SET region=?, aufgabe=?, loesung=? WHERE id=? AND deleted=0",
            params![region_json, aufgabe, loesung, id],
        )?;
        if rows == 0 {
            return Err(KarteiError::UnknownCard(id.to_string()));
        }
        tx.execute("DELETE FROM card_items WHERE card_id=?", params![id])?;
        for (oid, hidden) in items {
            tx.execute(
                "INSERT OR REPLACE INTO card_items(card_id,oid,hidden) VALUES(?,?,?)",
                params![id, oid, if *hidden { 1 } else { 0 }],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Karte verwerfen — **Soft-Delete**: `deleted=1`, der Graph bleibt
    /// unberuehrt, die `history` bleibt als FSRS-Trainingsdaten erhalten.
    /// `schedule` und `card_items` sterben nur mit, falls die Karte je
    /// physisch entfernt wird (eigener, bewusster Aufruf).
    ///
    /// Unbekannte Kennung = [`KarteiError::UnknownCard`] — kein stiller
    /// No-Op, sonst waere der Loesch-Klick unbemerkt wirkungslos.
    pub fn delete_card(&mut self, card_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let rows = tx.execute(
            "UPDATE cards SET deleted=1 WHERE id=? AND deleted=0",
            params![card_id],
        )?;
        if rows == 0 {
            return Err(KarteiError::UnknownCard(card_id.to_string()));
        }
        tx.execute(
            "INSERT INTO kartei_events(action,payload,created) VALUES(?,?,?)",
            params![
                "card.delete",
                serde_json::json!({ "id": card_id }).to_string(),
                thoughtloom_core::now_iso(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Karte stilllegen (Browser-Aktion, Block D): `suspended=1` — sie
    /// verschwindet aus `due_cards` und bleibt in `leeches` sichtbar.
    /// Von Hand stilllegen kann nur diese Seite: [`KarteiStore::review`]
    /// legt Karten sonst allein ueber die Leech-Regeln still.
    ///
    /// Unbekannte Kennung = [`KarteiError::UnknownCard`], kein stiller No-Op.
    pub fn suspend_card(&mut self, card_id: &str) -> Result<()> {
        let rows = self.conn.execute(
            "UPDATE cards SET suspended=1 WHERE id=? AND deleted=0",
            params![card_id],
        )?;
        if rows == 0 {
            return Err(KarteiError::UnknownCard(card_id.to_string()));
        }
        Ok(())
    }

    /// Stillgelegte Karte freigeben (Browser-Aktion, Block D) — Gegengift zu
    /// [`KarteiStore::suspend_card`]. Die Reset-Zaehler bleiben stehen,
    /// anders bei [`KarteiStore::release`], das an einen erledigten
    /// Graph-Auftrag gekoppelt ist.
    ///
    /// Unbekannte Kennung = [`KarteiError::UnknownCard`], kein stiller No-Op.
    pub fn resume_card(&mut self, card_id: &str) -> Result<()> {
        let rows = self.conn.execute(
            "UPDATE cards SET suspended=0 WHERE id=? AND deleted=0",
            params![card_id],
        )?;
        if rows == 0 {
            return Err(KarteiError::UnknownCard(card_id.to_string()));
        }
        Ok(())
    }

    /// Verdeckung einer Karte setzen (`card_items`).
    ///
    /// Genau die Liste, die uebergeben wird, ist danach verdeckt — alle
    /// anderen Eintraege werden sichtbar geschaltet. Das ist der einzige
    /// Schreiber dieser Tabelle.
    pub fn set_hidden(&mut self, card_id: &str, oids: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM card_items WHERE card_id=?", params![card_id])?;
        for oid in oids {
            tx.execute(
                "INSERT OR REPLACE INTO card_items(card_id,oid,hidden) VALUES(?,?,1)",
                params![card_id, oid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Eine Zettel-Bindung einer Karte loesen (Block E: `/card remove`).
    ///
    /// Loescht **genau** die `card_items`-Zeile `(card_id, oid)` — kein
    /// Ersetzen der ganzen Karte ([`KarteiStore::update_region_card`] will
    /// Ausschnitt + Aufgabe + alle Zettel), kein Set-Weg
    /// ([`KarteiStore::remove_from_set`] arbeitet auf `set_items`).
    /// `schedule`/`history` bleiben unberuehrt: der Lernfortschritt der
    /// Karte gehoert zur Karte, nicht zum Zettel.
    ///
    /// **Grenze (bewusst):** Bei einer Region-Karte loest das die Bindung nur
    /// fuer die Verdeckung, nicht die Mitgliedschaft — der Zettel bleibt im
    /// Ausschnitt und taucht beim Loesch-Guard wieder auf. Die raeumliche
    /// Mitgliedschaft laesst sich nur loesen, indem der Ausschnitt verkleinert
    /// wird (Edit, Block A) — das rate hier niemand. Der Aufrufer
    /// (App::command_card) meldet den Rest, statt still halb zu loesen.
    ///
    /// `true` = die Zeile stand da und ist jetzt weg; `false` = es gab sie
    /// nicht (der Aufrufer meldet das, kein Fehler: Frage-Karten tragen
    /// ihre IDs in `cards`, nicht in `card_items`).
    pub fn remove_card_item(&mut self, card_id: &str, oid: &str) -> Result<bool> {
        let rows = self.conn.execute(
            "DELETE FROM card_items WHERE card_id=? AND oid=?",
            params![card_id, oid],
        )?;
        Ok(rows > 0)
    }

    // -- Sets (Anki-artige Decks) ---------------------------------------------

    /// Neues Set im Workspace anlegen.
    pub fn create_set(&mut self, workspace: &str, name: &str) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = thoughtloom_core::now_iso();
        self.conn.execute(
            "INSERT INTO card_sets(id,workspace,name,created) VALUES(?,?,?,?)",
            params![id, workspace, name, now],
        )?;
        Ok(id)
    }

    /// Set umbenennen (nur lebende Sets).
    pub fn rename_set(&mut self, set_id: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE card_sets SET name=? WHERE id=? AND deleted=0",
            params![name, set_id],
        )?;
        Ok(())
    }

    /// Set loeschen (Soft-Delete wie `cards.deleted`).
    pub fn delete_set(&mut self, set_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE card_sets SET deleted=1 WHERE id=?",
            params![set_id],
        )?;
        Ok(())
    }

    /// Lebende Sets eines Workspace in Anlage-Reihenfolge.
    pub fn sets(&self, workspace: &str) -> Result<Vec<CardSet>> {
        let mut statement = self.conn.prepare(
            "SELECT id, workspace, name, created, deleted FROM card_sets \
             WHERE workspace=? AND deleted=0 ORDER BY created",
        )?;
        let rows = statement.query_map(params![workspace], |row| {
            Ok(CardSet {
                id: row.get(0)?,
                workspace: row.get(1)?,
                name: row.get(2)?,
                created: row.get(3)?,
                deleted: row.get::<_, i64>(4)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Karte in ein Set aufnehmen (idempotent).
    pub fn add_to_set(&mut self, set_id: &str, card_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO set_items(set_id,card_id) VALUES(?,?)",
            params![set_id, card_id],
        )?;
        Ok(())
    }

    /// Karte aus einem Set entfernen.
    pub fn remove_from_set(&mut self, set_id: &str, card_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM set_items WHERE set_id=? AND card_id=?",
            params![set_id, card_id],
        )?;
        Ok(())
    }

    /// Mitglieds-IDs eines Sets.
    fn set_member_ids(&self, set_id: &str) -> Result<Vec<String>> {
        let mut statement = self
            .conn
            .prepare("SELECT card_id FROM set_items WHERE set_id=?")?;
        let rows = statement.query_map(params![set_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Alle lebenden Karten eines Sets in Anlage-Reihenfolge
    /// (faellig oder nicht — Browser-Sicht).
    pub fn set_cards(&self, set_id: &str) -> Result<Vec<Card>> {
        let members = self.set_member_ids(set_id)?;
        Ok(self
            .cards()?
            .into_iter()
            .filter(|card| members.contains(&card.id))
            .collect())
    }

    /// Faellige, nicht stillgelegte Karten **eines Sets**.
    ///
    /// Wie `due_cards`, zusaetzlich auf die Set-Mitgliedschaft eingeschraenkt.
    /// `cards()`/`due_cards()` filtern **nie** nach Workspace — deshalb wird
    /// hier explizit geprueft: unbekanntes oder geloeschtes Set liefert eine
    /// leere Queue, und nur Karten aus dem Workspace des Sets kommen in Frage
    /// (`c.deleted=0` steckt bereits in `cards()`, `!suspended` + Faelligkeit
    /// in `due_cards()`).
    pub fn due_cards_in_set(&self, set_id: &str, today: NaiveDate) -> Result<Vec<Card>> {
        let workspace: Option<String> = self
            .conn
            .query_row(
                "SELECT workspace FROM card_sets WHERE id=? AND deleted=0",
                params![set_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(workspace) = workspace else {
            return Ok(Vec::new());
        };
        let members = self.set_member_ids(set_id)?;
        Ok(self
            .due_cards(today)?
            .into_iter()
            .filter(|card| card.workspace == workspace && members.contains(&card.id))
            .collect())
    }

    // -- Bewertung ----------------------------------------------------------

    /// Eine Bewertung anwenden — der Kern der Lernlogik.
    ///
    /// Reihenfolge: FSRS-Zustand, `resets`, Verjaehrung, Leech-Stilllegung,
    /// Heilserie, Fading, dann die drei Schreibbefehle.
    pub fn review(
        &mut self,
        card_id: &str,
        grade: i64,
        today: NaiveDate,
    ) -> Result<Option<ReviewInfo>> {
        let Some(card) = self.card(card_id)? else {
            return Ok(None);
        };
        let rating = Rating::from_grade(grade)?;
        let ok = rating.ok();

        let state = fsrs::CardState {
            stability: card.stability,
            difficulty: card.difficulty,
            last_review: card.last_review,
        };
        let out = fsrs::review_default(state, rating, today);
        let due = out.due.format("%Y-%m-%d").to_string();
        let interval = out.interval_days;

        let mut resets = card.resets + if ok { 0 } else { 1 };

        // Verjaehrung: ein Erfolg nach >= 30 Tagen Ruhe zieht einen Reset
        // zurueck.
        if ok && resets > 0 {
            if let Some(last) = card.last_review {
                if (today - last).num_days() >= LEECH_VERJAHR {
                    resets -= 1;
                }
            }
        }

        let mut suspended = resets >= LEECH_RESETS || card.suspended;

        // Successive Relearning: der Leech-Status endet nach
        // LEECH_RELEARN_N Erfolgen, verteilt auf >= 2 Tage.
        if suspended && ok {
            let (streak, tage) = self.heil_serie(card_id, today, true)?;
            if streak >= LEECH_RELEARN_N && tage >= 2 {
                suspended = false;
                resets = 0;
            }
        }

        // Fading nur bei Region-Karten: Erfolg senkt die Stufe, Misserfolg
        // hebt sie.
        let stage = if card.is_region() {
            let step = if ok { -1 } else { 1 };
            (card.stage + step).clamp(0, 2)
        } else {
            card.stage
        };

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE schedule SET due=?, interval=?, resets=?, last_review=?, \
             stability=?, difficulty=? WHERE card_id=?",
            params![
                due,
                interval,
                resets,
                today.format("%Y-%m-%d").to_string(),
                out.stability,
                out.difficulty,
                card_id,
            ],
        )?;
        tx.execute(
            "UPDATE cards SET suspended=?, stage=? WHERE id=?",
            params![if suspended { 1 } else { 0 }, stage, card_id],
        )?;
        tx.execute(
            "INSERT INTO history(card_id,reviewed,result) VALUES(?,?,?)",
            params![
                card_id,
                today.format("%Y-%m-%d").to_string(),
                rating.grade()
            ],
        )?;
        tx.commit()?;

        Ok(Some(ReviewInfo {
            interval,
            resets,
            suspended,
            stability: out.stability,
            difficulty: out.difficulty,
            grade: rating,
        }))
    }

    /// Laufende Erfolgs-Serie rueckwaerts.
    ///
    /// `Again` bricht die Serie (`result <= 1`), gezaehlt wird bis
    /// [`LEECH_RELEARN_N`]. `mit_heute` nimmt den heutigen Erfolg mit, der noch
    /// nicht in der `history` steht (Review-Pfad). Rueckgabe: Serienlaenge und
    /// Anzahl **verschiedener** Tage.
    ///
    /// Der `rowid`-Tiebreak ist Vertragsbestandteil: mehrere Bewertungen am
    /// selben Tag haben dasselbe `reviewed`, erst der `rowid` ordnet sie.
    fn heil_serie(&self, card_id: &str, today: NaiveDate, mit_heute: bool) -> Result<(i64, usize)> {
        let mut statement = self.conn.prepare(
            "SELECT reviewed, result FROM history WHERE card_id=? \
             ORDER BY reviewed DESC, rowid DESC",
        )?;
        let rows = statement.query_map(params![card_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;

        let heute = today.format("%Y-%m-%d").to_string();
        let mut streak: i64 = if mit_heute { 1 } else { 0 };
        let mut tage: Vec<String> = if mit_heute {
            vec![heute.clone()]
        } else {
            Vec::new()
        };

        for row in rows {
            let (reviewed, result) = row?;
            if result <= 1 {
                break;
            }
            streak += 1;
            if !tage.contains(&reviewed) {
                tage.push(reviewed);
            }
            if streak >= LEECH_RELEARN_N {
                break;
            }
        }
        Ok((streak, tage.len()))
    }

    /// Leech freigeben, nachdem der Auftrag im Graphen erledigt ist.
    pub fn release(&mut self, card_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE cards SET suspended=0 WHERE id=?",
            params![card_id],
        )?;
        tx.execute(
            "UPDATE schedule SET resets=0 WHERE card_id=?",
            params![card_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Zeilen der `history` zu einer Karte, aelteste zuerst (nur fuer Tests).
    pub fn history(&self, card_id: &str) -> Result<Vec<(String, i64)>> {
        let mut statement = self.conn.prepare(
            "SELECT reviewed, result FROM history WHERE card_id=? ORDER BY id",
        )?;
        let rows = statement.query_map(params![card_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Schliesst die Verbindung (explizit, damit Tests aufraeumen koennen).
    pub fn close(self) {
        drop(self.conn);
    }
}

/// Ein Datum als `YYYY-MM-DD` — so steht es in den Datumsspalten.
pub fn iso_day(day: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", day.year(), day.month(), day.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// Frische DB in einem eigenen Verzeichnis (nie die Live-Datei).
    fn temp_store() -> (tempdir::TempDir, KarteiStore) {
        let dir = tempdir::TempDir::new();
        let store = KarteiStore::open(dir.path().join("kartei.sqlite3")).unwrap();
        (dir, store)
    }

    /// Minimaler Tempdir-Ersatz: kein zusaetzliches Crate, gleiche Wirkung.
    mod tempdir {
        use std::path::{Path, PathBuf};

        pub struct TempDir(PathBuf);

        impl TempDir {
            pub fn new() -> TempDir {
                let mut path = std::env::temp_dir();
                let unique = format!(
                    "thoughtloom-kartei-test-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                );
                path.push(unique);
                std::fs::create_dir_all(&path).unwrap();
                TempDir(path)
            }

            pub fn path(&self) -> &Path {
                self.0.as_path()
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    #[test]
    fn neue_region_karte_ist_sofort_faellig_und_verdeckt() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let region = RegionRect {
            x: 0.0,
            y: 0.0,
            w: 500.0,
            h: 400.0,
        };
        let items = vec![
            ("a".to_string(), false),
            ("b".to_string(), true),
        ];
        let id = store
            .create_region_card(today, "main", region, "Welche Zettel?", None, &items)
            .unwrap();

        let card = store.card(&id).unwrap().unwrap();
        assert_eq!(card.kind, "region");
        assert_eq!(card.form, Some(Form::Kontext));
        assert_eq!(card.stage, 1, "Spaltenvorgabewert des Lern-DB-Schemas");
        assert_eq!(card.aufgabe.as_deref(), Some("Welche Zettel?"));
        assert_eq!(card.loesung, None, "keine Loesung angegeben");
        assert_eq!(card.region, Some(region));
        assert_eq!(
            card.hidden_oids,
            vec!["b".to_string()],
            "nur der verdeckte Zettel steht in hidden_oids"
        );
        assert!(card.is_due(today), "Faelligkeit ist sofort");
        assert_eq!(card.interval, 1);
    }

    /// Block A: Anlegen schreibt `cards` (region/form/created), je Zettel
    /// eine `card_items`-Zeile mit dem Verdeckungswert und `schedule` mit
    /// sofortiger Faelligkeit — aber **keine** `history`-Zeile.
    #[test]
    fn create_region_card_schreibt_items_und_schedule() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let region = RegionRect {
            x: 10.0,
            y: 20.0,
            w: 300.0,
            h: 200.0,
        };
        let items = vec![
            ("a".to_string(), false),
            ("b".to_string(), true),
            ("c".to_string(), false),
        ];
        let id = store
            .create_region_card(today, "main", region, "Aufgabe", Some("Loesung"), &items)
            .unwrap();

        // cards: region (nicht NULL, parst zurueck), form, created, loesung
        let card = store.card(&id).unwrap().unwrap();
        assert!(card.region.is_some(), "region muss gesetzt sein");
        assert_eq!(card.region, Some(region));
        assert_eq!(card.form, Some(Form::Kontext));
        assert_eq!(card.aufgabe.as_deref(), Some("Aufgabe"));
        assert_eq!(card.loesung.as_deref(), Some("Loesung"));
        let created: String = store
            .conn
            .query_row("SELECT created FROM cards WHERE id=?", params![id], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(!created.is_empty(), "created ist ein Zeitstempel, kein Leerstring");

        // card_items: je Zettel eine Zeile, hidden genau wie uebergeben
        let mut statement = store
            .conn
            .prepare("SELECT oid, hidden FROM card_items WHERE card_id=? ORDER BY oid")
            .unwrap();
        let rows: Vec<(String, i64)> = statement
            .query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                ("a".to_string(), 0),
                ("b".to_string(), 1),
                ("c".to_string(), 0),
            ]
        );

        // schedule: heute faellig, Intervall 1
        let card = store.card(&id).unwrap().unwrap();
        assert_eq!(card.due, "2026-09-20");
        assert_eq!(card.interval, 1);
        assert!(
            store.due_cards(today).unwrap().iter().any(|c| c.id == id),
            "Karte erscheint in due_cards(today)"
        );

        // history: noch nicht bewertet — keine Zeile
        assert!(store.history(&id).unwrap().is_empty());
    }

    /// Block A, wichtigster Test: der Edit aendert Aufgabe/Loesung/Zettel,
    /// aber `schedule` (due, interval, stability, difficulty) bleibt
    /// byteweise unveraendert — der FSRS-Fortschritt ueberlebt den Edit.
    #[test]
    fn update_laesst_schedule_unveraendert() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today,
                "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Alte Aufgabe",
                None,
                &[("a".to_string(), true)],
            )
            .unwrap();
        // Ein Review erzeugt einen echten FSRS-Zustand und verschiebt due.
        store.review(&id, 3, today).unwrap().unwrap();
        let before: (String, i64, i64, Option<f64>, Option<f64>, String) = store
            .conn
            .query_row(
                "SELECT s.due, s.interval, s.resets, s.stability, s.difficulty, s.last_review \
                 FROM schedule s WHERE s.card_id=?",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_ne!(before.0, "2026-09-20", "Review muss due verschoben haben");

        store
            .update_region_card(
                &id,
                RegionRect {
                    x: 5.0,
                    y: 5.0,
                    w: 50.0,
                    h: 40.0,
                },
                "Neue Aufgabe",
                Some("Neue Loesung"),
                &[
                    ("a".to_string(), false),
                    ("b".to_string(), true),
                ],
            )
            .unwrap();

        // cards/card_items aktualisiert
        let card = store.card(&id).unwrap().unwrap();
        assert_eq!(card.aufgabe.as_deref(), Some("Neue Aufgabe"));
        assert_eq!(card.loesung.as_deref(), Some("Neue Loesung"));
        assert_eq!(
            card.hidden_oids,
            vec!["b".to_string()],
            "items sind vollstaendig ersetzt"
        );

        // schedule byteweise identisch
        let after: (String, i64, i64, Option<f64>, Option<f64>, String) = store
            .conn
            .query_row(
                "SELECT s.due, s.interval, s.resets, s.stability, s.difficulty, s.last_review \
                 FROM schedule s WHERE s.card_id=?",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(before, after, "schedule bleibt unangetastet");
    }

    /// Leere Aufgabe wird abgelehnt — bei `create` und bei `update`.
    /// Eine leere Loesung ist erlaubt und wird zu NULL.
    #[test]
    fn leere_aufgabe_wird_abgelehnt() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let region = RegionRect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(store
            .create_region_card(today, "main", region, "", None, &[("a".to_string(), false)])
            .is_err());
        assert!(store
            .create_region_card(today, "main", region, "   ", None, &[("a".to_string(), false)])
            .is_err());
        assert!(store.cards().unwrap().is_empty(), "keine Zeile ensteht");

        let id = store
            .create_region_card(
                today, "main", region, "Aufgabe", Some("   "), &[("a".to_string(), false)],
            )
            .unwrap();
        assert_eq!(
            store.card(&id).unwrap().unwrap().loesung,
            None,
            "leere Loesung ist erlaubt und wird NULL"
        );
        assert!(store
            .update_region_card(&id, region, "", None, &[("a".to_string(), false)])
            .is_err());
    }

    /// Soft-Delete: `deleted=1`, Karte verschwindet aus
    /// `cards()`/`due_cards()`, `history` bleibt erhalten.
    #[test]
    fn delete_card_setzt_soft_delete() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe",
                None,
                &[("a".to_string(), false)],
            )
            .unwrap();
        store.review(&id, 3, today).unwrap().unwrap();
        assert!(!store.history(&id).unwrap().is_empty());

        store.delete_card(&id).unwrap();
        assert!(store.card(&id).unwrap().is_none(), "nicht mehr lesbar");
        assert!(store.due_cards(today).unwrap().is_empty());
        assert!(
            !store.history(&id).unwrap().is_empty(),
            "history ueberlebt als Trainingsdaten"
        );
        let deleted: i64 = store
            .conn
            .query_row("SELECT deleted FROM cards WHERE id=?", params![id], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(deleted, 1, "Tombstone, kein hartes DELETE");
        assert!(store.delete_card(&id).is_err(), "Doppel-Loeschen ist UnknownCard");
    }

    /// Der Default ist **sichtbar**: ein Zettel ohne Verdeckungs-Haken
    /// bekommt `hidden=0`, nur die angekreuzten tragen `1`.
    #[test]
    fn hidden_default_ist_sichtbar() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe",
                None,
                &[("sichtbar".to_string(), false), ("verdeckt".to_string(), true)],
            )
            .unwrap();
        let hidden: i64 = store
            .conn
            .query_row(
                "SELECT hidden FROM card_items WHERE card_id=? AND oid='sichtbar'",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hidden, 0, "Default ist sichtbar");
        assert_eq!(
            store.hidden_oids(&id).unwrap(),
            vec!["verdeckt".to_string()],
            "hidden_oids nennt nur die verdeckten"
        );
    }

    /// Block E: `/card remove` loest genau eine Bindung — die anderen Zeilen
    /// und `schedule`/`history` bleiben stehen; fehlende Bindung = `false`.
    #[test]
    fn remove_card_item_loest_genau_eine_bindung() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe",
                None,
                &[
                    ("a".to_string(), true),
                    ("b".to_string(), false),
                    ("c".to_string(), false),
                ],
            )
            .unwrap();
        store.review(&id, 3, today).unwrap().unwrap();

        // Weg ist nicht da: false, kein Fehler, nichts veraendert.
        assert!(!store.remove_card_item(&id, "x").unwrap());
        assert_eq!(store.hidden_oids(&id).unwrap(), vec!["a".to_string()]);

        // Genau die eine Zeile geht; b bleibt sichtbar Mitglied, c bleibt.
        assert!(store.remove_card_item(&id, "a").unwrap());
        assert!(store.hidden_oids(&id).unwrap().is_empty());
        let count: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM card_items WHERE card_id=?",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2, "b und c bleiben");
        // Nochmal dieselbe OID: jetzt false.
        assert!(!store.remove_card_item(&id, "a").unwrap());

        // schedule/history ueberleben die Bindungs-Loesung.
        let schedule_rows: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM schedule WHERE card_id=?",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(schedule_rows, 1);
        assert!(!store.history(&id).unwrap().is_empty());
    }

    /// `suspend_card` nimmt die Karte aus `due_cards` und laesst sie in
    /// `leeches` sichtbar; `resume_card` macht es rueckgaengig.
    #[test]
    fn suspend_und_resume() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe",
                None,
                &[("a".to_string(), false)],
            )
            .unwrap();
        assert!(
            store.due_cards(today).unwrap().iter().any(|c| c.id == id)
        );

        store.suspend_card(&id).unwrap();
        assert!(
            !store.due_cards(today).unwrap().iter().any(|c| c.id == id),
            "stillgelegt = nicht faellig"
        );
        assert!(store.leeches().unwrap().iter().any(|c| c.id == id));

        store.resume_card(&id).unwrap();
        assert!(
            store.due_cards(today).unwrap().iter().any(|c| c.id == id),
            "freigegeben = wieder faellig"
        );
        assert!(store.leeches().unwrap().is_empty());

        // Unbekannte Kennung: Fehler, kein stiller No-Op.
        assert!(store.suspend_card("gibtsnicht").is_err());
        assert!(store.resume_card("gibtsnicht").is_err());
    }

    /// 3x `Again` an drei Tagen legt die Karte still; `release` holt sie zurueck.
    #[test]
    fn dreimal_daneben_legt_still() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();

        for day in [tag(2026, 9, 20), tag(2026, 9, 21), tag(2026, 9, 22)] {
            store.review(&id, 1, day).unwrap().unwrap();
        }
        let card = store.card(&id).unwrap().unwrap();
        assert!(card.suspended, "3 Resets = Leech");
        assert_eq!(card.resets, 3);
        assert_eq!(store.leeches().unwrap().len(), 1);
        assert_eq!(store.counts(tag(2026, 9, 23)).unwrap().leeches, 1);

        store.release(&id).unwrap();
        let card = store.card(&id).unwrap().unwrap();
        assert!(!card.suspended);
        assert_eq!(card.resets, 0);
        assert!(store.leeches().unwrap().is_empty());
    }

    /// Verjaehrung: ein Erfolg nach >= 30 Tagen Ruhe zieht genau EINEN Reset
    /// zurueck.
    #[test]
    fn verjaehrung_zieht_einen_reset_zurueck() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        // Zwei Fehlschlaege: zwei Resets, noch kein Leech.
        store.review(&id, 1, tag(2026, 9, 20)).unwrap();
        store.review(&id, 1, tag(2026, 9, 21)).unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().resets, 2);

        // Erfolg nach 40 Tagen Ruhe.
        let info = store.review(&id, 3, tag(2026, 10, 31)).unwrap().unwrap();
        assert_eq!(info.resets, 1, "genau ein Reset verjaehrt");
        assert!(!info.suspended);
    }

    /// Heilserie: Leech wird durch 3 Erfolge an >= 2 Tagen geheilt.
    #[test]
    fn heilserie_hebt_die_stilllegung_auf() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        for day in [tag(2026, 9, 20), tag(2026, 9, 21), tag(2026, 9, 22)] {
            store.review(&id, 1, day).unwrap();
        }
        assert!(store.card(&id).unwrap().unwrap().suspended);

        // Zwei Erfolge am selben Tag reichen NICHT (Serie 2 < 3).
        store.review(&id, 3, tag(2026, 9, 23)).unwrap();
        store.review(&id, 3, tag(2026, 9, 23)).unwrap();
        assert!(
            store.card(&id).unwrap().unwrap().suspended,
            "zwei Erfolge sind zu wenig"
        );

        // Der dritte Erfolg am naechsten Tag heilt (Serie 3, >= 2 Tage).
        let info = store.review(&id, 3, tag(2026, 9, 24)).unwrap().unwrap();
        assert!(!info.suspended, "3 Erfolge an 2 Tagen heilen");
        assert_eq!(info.resets, 0);
    }

    /// Ein Misserfolg bricht die Serie.
    #[test]
    fn misserfolg_bricht_die_heilserie() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        for day in [tag(2026, 9, 20), tag(2026, 9, 21), tag(2026, 9, 22)] {
            store.review(&id, 1, day).unwrap();
        }
        assert!(store.card(&id).unwrap().unwrap().suspended);

        store.review(&id, 3, tag(2026, 9, 23)).unwrap();
        store.review(&id, 3, tag(2026, 9, 23)).unwrap();
        store.review(&id, 1, tag(2026, 9, 24)).unwrap(); // bricht
        let info = store.review(&id, 3, tag(2026, 9, 25)).unwrap().unwrap();
        assert!(info.suspended, "Serie ist gebrochen, Karte bleibt still");
    }

    /// Fading greift NUR bei Region-Karten.
    #[test]
    fn fading_nur_bei_region_karten() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().stage, 1);

        // Erfolg senkt die Stufe.
        store.review(&id, 3, tag(2026, 9, 20)).unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().stage, 0);
        // Misserfolg hebt sie wieder.
        store.review(&id, 1, tag(2026, 9, 21)).unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().stage, 1);
        // Nicht unter 0 / nicht ueber 2.
        store.review(&id, 3, tag(2026, 9, 22)).unwrap();
        store.review(&id, 3, tag(2026, 9, 23)).unwrap();
        assert_eq!(store.card(&id).unwrap().unwrap().stage, 0);
    }

    /// `history.result` traegt den Grade, nicht bool.
    #[test]
    fn history_traegt_den_grade() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        store.review(&id, 2, tag(2026, 9, 20)).unwrap();
        store.review(&id, 4, tag(2026, 9, 21)).unwrap();
        assert_eq!(
            store.history(&id).unwrap(),
            vec![
                ("2026-09-20".to_string(), 2),
                ("2026-09-21".to_string(), 4)
            ]
        );
    }

    /// Die `user_version`-Migration laeuft **genau einmal**.
    ///
    /// Eine DB auf `user_version=1` mit `result=1` darf NICHT auf `3` gehoben
    /// werden — das waeren frische `Again`-Zeilen.
    #[test]
    fn migration_ist_nicht_idempotent() {
        let dir = tempdir::TempDir::new();
        let path = dir.path().join("kartei.sqlite3");

        // Teil 1: alte DB (user_version=0, bool-Historie) wird umgestellt.
        {
            let store = KarteiStore::open(&path).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO cards(id,workspace,kind,created) VALUES('alt','main','frage','2026-01-01')",
                    [],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO history(card_id,reviewed,result) VALUES('alt','2026-01-01',1)",
                    [],
                )
                .unwrap();
            store.conn.execute_batch("PRAGMA user_version=0").unwrap();
        }
        {
            let store = KarteiStore::open(&path).unwrap();
            let grade: i64 = store
                .conn
                .query_row("SELECT result FROM history", [], |row| row.get(0))
                .unwrap();
            let version: i64 = store
                .conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(grade, 3, "bool-1 wird zu Good");
            assert_eq!(version, 1);

            // Jetzt entsteht eine echte Again-Zeile.
            store
                .conn
                .execute(
                    "INSERT INTO history(card_id,reviewed,result) VALUES('alt','2026-01-02',1)",
                    [],
                )
                .unwrap();
        }
        {
            // Zweites Oeffnen darf die neue Again-Zeile NICHT anfassen.
            let store = KarteiStore::open(&path).unwrap();
            let rows: Vec<i64> = {
                let mut statement = store
                    .conn
                    .prepare("SELECT result FROM history ORDER BY id")
                    .unwrap();
                let mapped = statement.query_map([], |row| row.get::<_, i64>(0)).unwrap();
                mapped.map(|r| r.unwrap()).collect()
            };
            assert_eq!(rows, vec![3, 1], "frisches Again bleibt Again");
        }
    }

    /// `set_hidden` ist der einzige Schreiber von `card_items`.
    #[test]
    fn set_hidden_ersetzt_die_liste() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                    ("b".to_string(), true),
                ],
            )
            .unwrap();
        assert_eq!(store.hidden_oids(&id).unwrap(), vec!["a", "b"]);

        store.set_hidden(&id, &["c".to_string()]).unwrap();
        assert_eq!(
            store.hidden_oids(&id).unwrap(),
            vec!["c"],
            "genau die uebergebene Liste ist verdeckt"
        );

        store.set_hidden(&id, &[]).unwrap();
        assert!(store.hidden_oids(&id).unwrap().is_empty());
    }

    /// Eine kaputte Bewertung ist ein Fehler, kein stiller Default.
    #[test]
    fn unbekannter_grade_ist_ein_fehler() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let id = store
            .create_region_card(
                today, "main",
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[
                    ("a".to_string(), true),
                ],
            )
            .unwrap();
        assert!(store.review(&id, 5, tag(2026, 9, 20)).is_err());
        assert!(store.review(&id, 0, tag(2026, 9, 20)).is_ok(), "0 = Again");
    }

    /// Unbekannte Karte liefert `None`, keinen Fehler.
    #[test]
    fn unbekannte_karte_ist_none() {
        let (_dir, mut store) = temp_store();
        assert!(store.review("gibtsnicht", 3, tag(2026, 9, 20)).unwrap().is_none());
    }

    /// `form` aus der Spalte lesen.
    ///
    /// Nur `"gegend"` ist ein eigener Modus; **alles andere** zaehlt wie
    /// `kontext` (verglichen wird nur auf `== "gegend"`). Insbesondere
    /// traegt eine Frage-Karte `form='frage'` — das darf die Queue **nicht**
    /// abbrechen, sonst ist die ganze Kartei unlesbar.
    #[test]
    fn form_parsen() {
        assert_eq!(Form::parse("kontext"), Form::Kontext);
        assert_eq!(Form::parse("gegend"), Form::Gegend);
        assert_eq!(
            Form::parse("frage"),
            Form::Kontext,
            "Frage-Karten tragen form='frage' und muessen lesbar bleiben"
        );
        assert_eq!(Form::parse("quatsch"), Form::Kontext);
        assert_eq!(Form::Gegend.as_str(), "gegend");
    }

    /// Minimaler Region-Ausschnitt fuer Set-Tests.
    fn neue_karte(store: &mut KarteiStore, workspace: &str, today: NaiveDate) -> String {
        store
            .create_region_card(
                today,
                workspace,
                RegionRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 10.0,
                },
                "Aufgabe A",
                None,
                &[("a".to_string(), false)],
            )
            .unwrap()
    }

    #[test]
    fn set_anlegen_und_karten_hinzufuegen() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let set = store.create_set("main", "Mathe").unwrap();
        assert_eq!(store.sets("main").unwrap().len(), 1);

        let id = neue_karte(&mut store, "main", today);
        store.add_to_set(&set, &id).unwrap();
        // Idempotent: zweites Hinzufuegen dupliziert nichts.
        store.add_to_set(&set, &id).unwrap();
        let ids: Vec<String> = store
            .set_cards(&set)
            .unwrap()
            .into_iter()
            .map(|card| card.id)
            .collect();
        assert_eq!(ids, vec![id.clone()]);

        store.rename_set(&set, "Physik").unwrap();
        assert_eq!(store.sets("main").unwrap()[0].name, "Physik");

        store.remove_from_set(&set, &id).unwrap();
        assert!(store.set_cards(&set).unwrap().is_empty());
    }

    /// Kernbeweis: 3 faellige Karten, nur 1 im Set — nur die kommt in die Queue.
    #[test]
    fn due_cards_in_set_liefert_nur_set_karten() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let set = store.create_set("main", "Mathe").unwrap();
        let drin = neue_karte(&mut store, "main", today);
        let draussen_a = neue_karte(&mut store, "main", today);
        let draussen_b = neue_karte(&mut store, "main", today);
        store.add_to_set(&set, &drin).unwrap();

        assert_eq!(store.due_cards(today).unwrap().len(), 3);
        let queue = store.due_cards_in_set(&set, today).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, drin);
        assert_ne!(queue[0].id, draussen_a);
        assert_ne!(queue[0].id, draussen_b);
    }

    #[test]
    fn karte_in_zwei_sets() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let mathe = store.create_set("main", "Mathe").unwrap();
        let physik = store.create_set("main", "Physik").unwrap();
        let id = neue_karte(&mut store, "main", today);
        store.add_to_set(&mathe, &id).unwrap();
        store.add_to_set(&physik, &id).unwrap();

        assert_eq!(store.due_cards_in_set(&mathe, today).unwrap().len(), 1);
        assert_eq!(store.due_cards_in_set(&physik, today).unwrap().len(), 1);

        // Raus aus einem Set: im anderen bleibt sie drin.
        store.remove_from_set(&mathe, &id).unwrap();
        assert!(store.due_cards_in_set(&mathe, today).unwrap().is_empty());
        assert_eq!(store.due_cards_in_set(&physik, today).unwrap().len(), 1);
    }

    #[test]
    fn geloeschtes_set_liefert_leere_queue() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let set = store.create_set("main", "Mathe").unwrap();
        let id = neue_karte(&mut store, "main", today);
        store.add_to_set(&set, &id).unwrap();
        assert_eq!(store.due_cards_in_set(&set, today).unwrap().len(), 1);

        store.delete_set(&set).unwrap();
        assert!(
            store.due_cards_in_set(&set, today).unwrap().is_empty(),
            "geloeschtes Set = leere Queue"
        );
        assert!(
            store.sets("main").unwrap().is_empty(),
            "geloeschtes Set wird nicht mehr gelistet"
        );
        // Unbekannte Kennung ebenfalls leere Queue, kein Fehler.
        assert!(store.due_cards_in_set("gibtsnicht", today).unwrap().is_empty());
    }

    /// `due_cards` filtert nie nach Workspace — `due_cards_in_set` muss es.
    #[test]
    fn set_mischt_keine_workspaces() {
        let (_dir, mut store) = temp_store();
        let today = tag(2026, 9, 20);
        let set = store.create_set("main", "Mathe").unwrap();
        let eigen = neue_karte(&mut store, "main", today);
        let fremd = neue_karte(&mut store, "other", today);
        store.add_to_set(&set, &eigen).unwrap();
        // Erzwungene Fremd-Mitgliedschaft: darf trotzdem nie auftauchen.
        store.add_to_set(&set, &fremd).unwrap();

        let queue = store.due_cards_in_set(&set, today).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, eigen);

        // Sets sind je Workspace getrennt.
        assert_eq!(store.sets("main").unwrap().len(), 1);
        assert!(store.sets("other").unwrap().is_empty());
    }

    #[test]
    fn set_gibt_suspended_karten_nicht_aus() {
        let (_dir, mut store) = temp_store();
        let set = store.create_set("main", "Mathe").unwrap();
        let id = neue_karte(&mut store, "main", tag(2026, 9, 20));
        store.add_to_set(&set, &id).unwrap();

        // 3x Again = Leech = stillgelegt.
        for day in [tag(2026, 9, 20), tag(2026, 9, 21), tag(2026, 9, 22)] {
            store.review(&id, 1, day).unwrap();
        }
        assert!(store.card(&id).unwrap().unwrap().suspended);
        assert!(
            store
                .due_cards_in_set(&set, tag(2026, 9, 23))
                .unwrap()
                .is_empty(),
            "stillgelegte Karten kommen nicht in die Set-Queue"
        );
        // ... aber sie bleibt Mitglied (Browser-Sicht).
        assert_eq!(store.set_cards(&set).unwrap().len(), 1);
    }

    /// Das Datumsformat der DB ist `YYYY-MM-DD`.
    #[test]
    fn iso_format() {
        assert_eq!(iso_day(tag(2026, 9, 5)), "2026-09-05");
    }
}
