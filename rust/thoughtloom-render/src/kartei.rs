//! Kartei-Sitzung des Renderers (Phase 3.1/3.2, erreichbarer Teil).
//!
//! Wrapper um [`thoughtloom_kartei::KarteiStore`]: oeffnet die Lern-DB,
//! laedt die faelligen Karten des aktuellen Workspace, loest die aktuelle
//! Karte ueber [`thoughtloom_kartei::GraphView::from_view`] und
//! [`thoughtloom_kartei::scene_for_card`] gegen die [`thoughtloom_core::Database`]
//! bzw. die aktuelle [`thoughtloom_core::CanvasView`] auf, und haelt den
//! Review-Stand (aufgedeckte OIDs, aktuelle Karte).
//!
//! Die GUI-freie Queue ([`KarteiQueue`]) ist bewusst vom Store getrennt und
//! damit ohne DB unit-testbar. [`KarteiSession`] haelt den Store fuer
//! `review grade`.

use std::collections::{HashMap, HashSet};

use chrono::NaiveDate;
use thoughtloom_core::CanvasView;
use thoughtloom_kartei::{
    hidden_in_order, scene_for_card, today_local, Card, CardScene, CardState, GraphView,
    KarteiStore, NodeMode, Rating, RegionRect, ReviewInfo,
};
use thoughtloom_kartei::fsrs::review_default;

/// Instanzwert des Verdeckungsmodus (Shader-Vertrag mit `shader.wgsl`):
/// `0` = voll, `1` = Huelle, `2` = Block.
pub fn hidden_mode_value(mode: NodeMode) -> f32 {
    mode.shader_value()
}

/// Modus einer OID aus einer aufgeloesten [`CardScene`] als Shader-Wert.
///
/// `None`, wenn die OID nicht in der Szene steht (Luecke: geloeschter oder
/// nicht platzierter Zettel). Nur fuer Tests — der Renderpfad nutzt
/// [`modes_for_scene`].
#[cfg(test)]
pub fn hidden_mode_for_oid(scene: &CardScene, oid: &str) -> Option<f32> {
    scene
        .nodes
        .iter()
        .find(|node| node.oid == oid)
        .map(|node| hidden_mode_value(node.mode))
}

/// OID -> Shader-Wert fuer alle Zettel einer Kartenszene.
pub fn modes_for_scene(scene: &CardScene) -> HashMap<String, f32> {
    scene
        .nodes
        .iter()
        .map(|node| (node.oid.clone(), hidden_mode_value(node.mode)))
        .collect()
}

/// Reine Queue-Logik ohne DB/Store: aktuelle Karte, aufgedeckte OIDs,
/// Reveal-Reihenfolge. Alles andere (laden, reviewen) liegt in
/// [`KarteiSession`].
#[derive(Debug, Default)]
pub struct KarteiQueue {
    cards: Vec<Card>,
    pos: usize,
    revealed: Vec<String>,
}

impl KarteiQueue {
    /// Neue Queue aus bereits gefilterten/faelligen Karten.
    pub fn new(cards: Vec<Card>) -> KarteiQueue {
        KarteiQueue {
            cards,
            pos: 0,
            revealed: Vec::new(),
        }
    }

    /// Anzahl Karten in der Queue.
    pub fn len(&self) -> usize {
        self.cards.len()
    }

    /// Keine Karten geladen? Nur fuer Tests.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// Position der aktuellen Karte (0-basiert).
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Die aktuelle Karte (`None`, wenn die Queue leer oder abgearbeitet ist).
    pub fn current(&self) -> Option<&Card> {
        self.cards.get(self.pos)
    }

    /// Kennung der aktuellen Karte.
    pub fn current_id(&self) -> Option<&str> {
        self.current().map(|card| card.id.as_str())
    }

    /// In dieser Sitzung aufgedeckte OIDs der aktuellen Karte.
    pub fn revealed(&self) -> &[String] {
        &self.revealed
    }

    /// Verbleibende Karten ab der aktuellen Position. Nur fuer Tests.
    #[cfg(test)]
    pub fn remaining(&self) -> usize {
        self.cards.len().saturating_sub(self.pos)
    }

    /// `true`, wenn alle Karten durchgegangen sind (bei nicht-leerer Queue).
    /// Nur fuer Tests.
    #[cfg(test)]
    pub fn done(&self) -> bool {
        !self.cards.is_empty() && self.pos >= self.cards.len()
    }

    /// Deckt die naechste noch verdeckte OID der gegebenen Szene auf.
    ///
    /// Reihenfolge ist die Zeichenreihenfolge der Szene
    /// ([`hidden_in_order`]); bereits aufgedeckte OIDs werden uebersprungen.
    /// `None`, wenn es keine aktuelle Karte gibt oder nichts mehr verdeckt
    /// ist.
    pub fn reveal_next(&mut self, scene: &CardScene) -> Option<String> {
        if self.current().is_none() {
            return None;
        }        let next = hidden_in_order(scene, &self.revealed).into_iter().next()?;
        self.revealed.push(next.clone());
        Some(next)
    }

    /// Deckt alle noch verdeckten OIDs der gegebenen Szene auf einmal auf.
    ///
    /// Reihenfolge wie [`KarteiQueue::reveal_next`] (Zeichenreihenfolge);
    /// zurueck kommen nur die neu aufgedeckten OIDs. Leer, wenn keine
    /// aktuelle Karte existiert oder nichts mehr verdeckt ist.
    pub fn reveal_all(&mut self, scene: &CardScene) -> Vec<String> {
        if self.current().is_none() {
            return Vec::new();
        }
        let next = hidden_in_order(scene, &self.revealed);
        self.revealed.extend(next.iter().cloned());
        next
    }

    /// Deckt **genau die uebergebene OID** der aktuellen Karte auf
    /// (Klick-Reveal, Block B).
    ///
    /// `true`, wenn die OID neu aufgedeckt wurde; `false`, wenn es keine
    /// aktuelle Karte gibt, die OID bereits aufgedeckt oder nicht Teil der
    /// (aufgeloesten) Szene ist — dann aendert sich nichts. Im Gegensatz zu
    /// [`KarteiQueue::reveal_next`] gibt es keine Reihenfolge: der Klick
    /// entscheidet, welcher Zettel gemeint ist.
    pub fn reveal_oid_checking(&mut self, oid: &str, scene: &CardScene) -> bool {
        if self.current().is_none() {
            return false;
        }
        if self.revealed.iter().any(|r| r == oid) {
            return false;
        }
        if !scene.nodes.iter().any(|node| node.oid == oid) {
            return false;
        }
        self.revealed.push(oid.to_string());
        true
    }

    /// Zur naechsten Karte; Aufdeckungen werden zurueckgesetzt.
    /// Dahinterliegende Karten bleiben stehen; `done()` meldet das Ende.
    pub fn advance(&mut self) {
        if self.pos < self.cards.len() {
            self.pos += 1;
        }
        self.revealed.clear();
    }
}

/// Renderer-seitige Kartei-Sitzung: Store-Zugriff plus Queue-Stand.
///
/// Der Store ist `None`, wenn die Lern-DB nicht zu oeffnen war (dann traegt
/// `error` den Grund); die Queue ist dann leer, aber die App bleibt
/// benutzbar und zeigt den Grund an statt abzustuerzen.
pub struct KarteiSession {
    store: Option<KarteiStore>,
    queue: KarteiQueue,
    workspace: String,
    error: Option<String>,
    last_review: Option<String>,
    /// Loesung der aktuellen Karte sichtbar? (`L`, Block B) — reiner
    /// Aufdeck-Zustand, kein Datenzugriff: die Loesung kommt aus
    /// `Card.loesung` (Block A).
    loesung_shown: bool,
}

impl KarteiSession {
    /// Oeffnet die Lern-DB am Standardpfad und laedt die faelligen Karten
    /// des `workspace` (heutiges lokales Datum).
    pub fn open(workspace: &str) -> KarteiSession {
        match KarteiStore::open_default() {
            Ok(store) => KarteiSession::from_store(store, workspace),
            Err(err) => KarteiSession {
                store: None,
                queue: KarteiQueue::new(Vec::new()),
                workspace: workspace.to_string(),
                error: Some(format!("Kartei-DB nicht zu oeffnen: {err}")),
                last_review: None,
                loesung_shown: false,
            },
        }
    }

    /// Sitzung aus einem bereits geoeffneten Store (Tests, explizite Pfade).
    pub fn from_store(store: KarteiStore, workspace: &str) -> KarteiSession {
        let today = today_local();
        match store.due_cards(today) {
            Ok(due) => {
                let mine: Vec<Card> = due
                    .into_iter()
                    .filter(|card| card.workspace == workspace)
                    .collect();
                KarteiSession {
                    store: Some(store),
                    queue: KarteiQueue::new(mine),
                    workspace: workspace.to_string(),
                    error: None,
                    last_review: None,
                    loesung_shown: false,
                }
            }
            Err(err) => KarteiSession {
                store: None,
                queue: KarteiQueue::new(Vec::new()),
                workspace: workspace.to_string(),
                error: Some(format!("due_cards fehlgeschlagen: {err}")),
                last_review: None,
                loesung_shown: false,
            },
        }
    }

    /// Leere Sitzung ohne Store (nur fuer Statusfaelle ohne DB).
    pub fn empty(workspace: &str, error: String) -> KarteiSession {
        KarteiSession {
            store: None,
            queue: KarteiQueue::new(Vec::new()),
            workspace: workspace.to_string(),
            error: Some(error),
            last_review: None,
            loesung_shown: false,
        }
    }

    /// Workspace dieser Sitzung.
    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// Nicht-fatale Oeffnungs-/Ladefehler als Statuszeile.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Letzte Review-Meldung (`review grade`).
    pub fn last_review(&self) -> Option<&str> {
        self.last_review.as_deref()
    }

    /// Anzahl geladener faelliger Karten.
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// Position in der Queue.
    pub fn pos(&self) -> usize {
        self.queue.pos()
    }

    /// `true`, wenn alle Karten durchgegangen sind. Nur fuer Tests.
    #[cfg(test)]
    pub fn done(&self) -> bool {
        self.queue.done()
    }

    /// Ueberspringt Karten ohne lebende Zettel („toter Zettel" — geloescht
    /// oder nicht platziert), statt die Review abzubrechen: eine nicht
    /// aufloesbare Sicht wird uebersprungen.
    ///
    /// Rueckt die Queue vor, bis die aktuelle Karte gegen die View
    /// aufloesbar **und** nicht leer ist, und liefert sie; `None`, wenn
    /// keine Karte uebrig bleibt. Loesung-Anzeige und Aufdeckungen werden
    /// je Sprung verworfen (neue Karte).
    pub fn skip_dead(&mut self, view: &CanvasView) -> Option<Card> {
        let total = self.queue.len();
        for _ in 0..=total {
            let card = self.queue.current()?.clone();
            let revealed = self.queue.revealed().to_vec();
            let graph = GraphView::from_view(view);
            match scene_for_card(&graph, &card, &revealed, None) {
                Ok(scene) if !scene.nodes.is_empty() => return Some(card),
                _ => {
                    self.queue.advance();
                    self.loesung_shown = false;
                }
            }
        }
        None
    }

    /// Die aktuelle Karte.
    pub fn current(&self) -> Option<&Card> {
        self.queue.current()
    }

    /// Aufgedeckte OIDs der aktuellen Karte.
    pub fn revealed(&self) -> &[String] {
        self.queue.revealed()
    }

    /// Deckt die naechste noch verdeckte OID der aktuellen Karte auf.
    ///
    /// Braucht die aktuelle [`CanvasView`] fuer die Live-Aufloesung; `None`,
    /// wenn es keine aktuelle Karte, keine View-Aufloesung oder nichts mehr
    /// Verdecktes gibt.
    pub fn reveal_next(&mut self, view: &CanvasView) -> Option<String> {
        let card = self.queue.current()?.clone();
        let revealed = self.queue.revealed().to_vec();
        let graph = GraphView::from_view(view);
        let scene = scene_for_card(&graph, &card, &revealed, None).ok()?;
        self.queue.reveal_next(&scene)
    }

    /// Deckt **genau die uebergebene OID** der aktuellen Karte auf
    /// (Klick-Reveal, Block B). Validiert die OID gegen die aufgeloeste
    /// Szene: nur Zettel, die in der Karte stehen, lassen sich aufdecken —
    /// der Klick auf einen fremden Zettel aendert nichts.
    ///
    /// `Some(true)` = neu aufgedeckt; `Some(false)` = bereits offen oder
    /// nicht Teil der Karte; `None` = keine aktuelle Karte oder keine
    /// View-Aufloesung.
    pub fn reveal_oid(&mut self, view: &CanvasView, oid: &str) -> Option<bool> {
        let card = self.queue.current()?.clone();
        let revealed = self.queue.revealed().to_vec();
        let graph = GraphView::from_view(view);
        let scene = scene_for_card(&graph, &card, &revealed, None).ok()?;
        Some(self.queue.reveal_oid_checking(oid, &scene))
    }

    /// Deckt alle noch verdeckten OIDs der aktuellen Karte auf einmal auf.
    ///
    /// Wie [`KarteiSession::reveal_next`], nur ohne Obergrenze: ein Fehler
    /// der Live-Aufloesung ergibt `None` (keine erfundenen OIDs), eine leere
    /// Liste heisst „die Karte hat nichts Verdecktes".
    pub fn reveal_all(&mut self, view: &CanvasView) -> Option<Vec<String>> {
        let card = self.queue.current()?.clone();
        let revealed = self.queue.revealed().to_vec();
        let graph = GraphView::from_view(view);
        let scene = scene_for_card(&graph, &card, &revealed, None).ok()?;
        Some(self.queue.reveal_all(&scene))
    }

    /// Bewertet die aktuelle Karte mit `grade` (0-4, wie `Rating::from_grade`)
    /// und rueckt zur naechsten vor.
    ///
    /// Ohne Store ist das ein sichtbarer No-op mit Grund; eine unbekannte
    /// Karte meldet ebenfalls nur den Stand. Die Meldung steht danach in
    /// [`KarteiSession::last_review`].
    pub fn review(&mut self, grade: i64) -> Option<String> {
        let id = self.queue.current_id()?.to_string();
        let today = today_local();
        let store = match self.store.as_mut() {
            Some(store) => store,
            None => {
                let line = format!("Review {id}: kein Kartei-Store — keine Mutation");
                self.last_review = Some(line.clone());
                return Some(line);
            }
        };
        match store.review(&id, grade, today) {
            Ok(Some(info)) => {
                let line = format_review(&id, grade, &info);
                self.queue.advance();
                self.loesung_shown = false;
                self.last_review = Some(line.clone());
                Some(line)
            }
            Ok(None) => {
                let line = format!("Review {id}: unbekannte Karte — nichts geaendert");
                self.last_review = Some(line.clone());
                Some(line)
            }
            Err(err) => {
                let line = format!("Review {id}: fehlgeschlagen: {err}");
                self.last_review = Some(line.clone());
                Some(line)
            }
        }
    }

    /// Zur naechsten Karte ohne Bewertung (Aufdeckungen und Loesung werden
    /// verworfen).
    pub fn skip(&mut self) {
        self.queue.advance();
        self.loesung_shown = false;
    }

    /// Loesung der aktuellen Karte sichtbar? (Taste `L`, Block B.) Reinen
    /// Zustand lesen — der Text selbst steht in `Card::loesung` (Block A);
    /// leer heisst „keine Loesung", dann bleibt `false`.
    pub fn loesung_visible(&self) -> bool {
        self.loesung_shown
            && self
                .queue
                .current()
                .and_then(|card| card.loesung.as_deref())
                .map(|text| !text.trim().is_empty())
                .unwrap_or(false)
    }

    /// Loesung-Anzeige umschalten (`L`): nur mit aktueller Karte und
    /// nicht-leerer Loesung — sonst sichtbarer No-op (der Knopf ist
    /// ausgegraut, die Taste bleibt ohne Wirkung).
    ///
    /// `Some(true/false)` = neuer Zustand, `None` = kein Umschalten
    /// (keine Karte oder leere Loesung).
    pub fn toggle_loesung(&mut self) -> Option<bool> {
        let has_loesung = self
            .queue
            .current()
            .and_then(|card| card.loesung.as_deref())
            .map(|text| !text.trim().is_empty())
            .unwrap_or(false);
        if !has_loesung {
            self.loesung_shown = false;
            return None;
        }
        self.loesung_shown = !self.loesung_shown;
        Some(self.loesung_shown)
    }

    /// Lesezugriff auf den Store fuer den Karten-Browser (Block D): Karten,
    /// Sets und Set-Queues kommen aus derselben Verbindung wie die Review.
    pub fn store(&self) -> Option<&KarteiStore> {
        self.store.as_ref()
    }

    /// Schreibzugriff fuer Browser-Aktionen mit vorhandener Store-API
    /// (z. B. `release` zum Entsperren). Loeschen/Suspendieren gibt es im
    /// Store noch nicht (Block A) — dafuer gibt es hier bewusst keine Methode.
    pub fn store_mut(&mut self) -> Option<&mut KarteiStore> {
        self.store.as_mut()
    }

    /// Queue ersetzen (Block D): „Lernen (diese Karte)" und „Set lernen"
    /// starten die Review nur mit den uebergebenen Karten. Aufdeckungen
    /// werden verworfen, `last_review` bleibt stehen.
    pub fn start_with(&mut self, cards: Vec<Card>) {
        self.queue = KarteiQueue::new(cards);
        self.loesung_shown = false;
    }

    /// Neue Region-Karte anlegen (Block A, `/card create`): Wrapper um
    /// [`KarteiStore::create_region_card`] mit anschliessendem Queue-Reload
    /// — die frische Karte ist sofort faellig und erscheint so ohne
    /// Reoefnnen in der Queue. Rueckgabe: Kennung der neuen Karte.
    ///
    /// Ohne Store ist das ein Fehler (synthetische Szene), keine Karte.
    pub fn create_card(
        &mut self,
        region: RegionRect,
        aufgabe: &str,
        loesung: Option<&str>,
        items: &[(String, bool)],
    ) -> Result<String, String> {
        let today = today_local();
        let workspace = self.workspace.clone();
        let result = self
            .store_mut()
            .ok_or_else(|| "kein Kartei-Store — keine Mutation".to_string())?
            .create_region_card(today, &workspace, region, aufgabe, loesung, items);
        match result {
            Ok(id) => {
                self.reload_due();
                Ok(id)
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// Region-Karte bearbeiten (Block A, `/card edit`): Wrapper um
    /// [`KarteiStore::update_region_card`]; `schedule` bleibt unangetastet
    /// (FSRS ueberlebt den Edit). Danach wird die Queue neu geladen, damit
    /// die Karte mit neuen Zetteln/Verdeckung erscheint.
    pub fn update_card(
        &mut self,
        id: &str,
        region: RegionRect,
        aufgabe: &str,
        loesung: Option<&str>,
        items: &[(String, bool)],
    ) -> Result<(), String> {
        let result = self
            .store_mut()
            .ok_or_else(|| "kein Kartei-Store — keine Mutation".to_string())?
            .update_region_card(id, region, aufgabe, loesung, items);
        match result {
            Ok(()) => {
                self.reload_due();
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// Karte per Kennung lesen (Block A, `/card edit` vorbefuellen): aus
    /// dem Store, **auch wenn sie nicht faellig ist** — der Dialog ist kein
    /// Queue-Element. `None` ohne Store oder bei unbekannter Kennung.
    pub fn card(&self, id: &str) -> Option<Card> {
        let store = self.store.as_ref()?;
        store.card(id).ok().flatten()
    }

    /// Karte loeschen (Block A/Block D): Soft-Delete ueber
    /// [`KarteiStore::delete_card`], danach Queue-Reload — die Karte
    /// verschwindet sofort aus der faelligen Runde.
    pub fn delete_card(&mut self, id: &str) -> Result<(), String> {
        let result = self
            .store_mut()
            .ok_or_else(|| "kein Kartei-Store — keine Mutation".to_string())?
            .delete_card(id);
        match result {
            Ok(()) => {
                self.reload_due();
                Ok(())
            }
            Err(err) => Err(err.to_string()),
        }
    }

    /// `card_items` einer Karte: `(oid, hidden)` je Zettel — der Dialog
    /// braucht die **Mitgliedschaft** (nicht nur die Verdeckten) mit ihrem
    /// Verdeckungswert, um vorzubefuellen. Reihenfolge wie in der DB.
    pub fn card_items(&self, id: &str) -> Result<Vec<(String, bool)>, String> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| "kein Kartei-Store".to_string())?;
        let items = store.card_items(id).map_err(|err| err.to_string())?;
        Ok(items)
    }

    /// Queue aus dem Store neu laden (gleicher Filter wie beim Oeffnen):
    /// faellige Karten dieses Workspace. Aufdeckungen werden verworfen;
    /// ein Fehler steht in `error` und leert die Queue nicht still.
    fn reload_due(&mut self) {
        let today = today_local();
        if let Some(store) = self.store.as_ref() {
            match store.due_cards(today) {
                Ok(due) => {
                    let mine: Vec<Card> = due
                        .into_iter()
                        .filter(|card| card.workspace == self.workspace)
                        .collect();
                    self.queue = KarteiQueue::new(mine);
                    self.loesung_shown = false;
                }
                Err(err) => self.error = Some(format!("due_cards fehlgeschlagen: {err}")),
            }
        }
    }
}

/// Anzeigetitel einer Karte im Browser (Block D): `frage_text` (erste 40
/// Zeichen), sonst Art + Kurz-ID. Eine `aufgabe`-Spalte gibt es im Store
/// noch nicht (Block A) — sobald sie existiert, gehoert sie hierher.
pub fn browser_title(card: &Card) -> String {
    if let Some(frage) = card.frage_text.as_deref() {
        let trimmed = frage.trim();
        if !trimmed.is_empty() {
            let short: String = trimmed.chars().take(40).collect();
            return short;
        }
    }
    let short: String = card.id.chars().take(8).collect();
    format!("{} {short}", card.kind)
}

/// Faelligkeits-Status im Browser: „fällig" oder „in N Tagen".
/// Ein kaputtes Datum gilt als fällig (wie [`Card::is_due`]).
pub fn browser_due_text(card: &Card, today: NaiveDate) -> String {
    if card.is_due(today) {
        return "fällig".to_string();
    }
    match NaiveDate::parse_from_str(&card.due, "%Y-%m-%d") {
        Ok(due) => {
            let days = (due - today).num_days().max(1);
            format!("in {days} Tagen")
        }
        Err(_) => "fällig".to_string(),
    }
}

/// Browser-Filter (Block D): `due_only` schaltet faellig/alle, `members`
/// schraenkt auf ein Set ein (`None` = alle Sets). Suspendierte Karten
/// erscheinen nur in der Alle-Sicht (sie sind nie faellig).
pub fn browser_filter<'a>(
    cards: &'a [Card],
    due_only: bool,
    today: NaiveDate,
    members: Option<&HashSet<String>>,
) -> Vec<&'a Card> {
    cards
        .iter()
        .filter(|card| {
            if let Some(members) = members {
                if !members.contains(&card.id) {
                    return false;
                }
            }
            if due_only {
                !card.suspended && card.is_due(today)
            } else {
                true
            }
        })
        .collect()
}

/// Erwartete Intervalle (Tage) je Grade 1-4 fuer die aktuelle Karte —
/// reine FSRS-Vorschau, ohne Mutation.
pub fn grade_intervals(card: &Card, today: NaiveDate) -> [i64; 4] {
    let state = CardState {
        stability: card.stability,
        difficulty: card.difficulty,
        last_review: card.last_review,
    };
    [1, 2, 3, 4].map(|grade| {
        Rating::from_grade(grade)
            .map(|rating| review_default(state, rating, today).interval_days)
            .unwrap_or(1)
    })
}

fn format_review(id: &str, grade: i64, info: &ReviewInfo) -> String {    let short: String = id.chars().take(8).collect();
    let leech = if info.suspended { " · stillgelegt" } else { "" };
    format!(
        "Review {short}: Grade {grade} → Intervall {} Tag(e), Resets {}{leech}",
        info.interval, info.resets
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use thoughtloom_kartei::{Form, RegionRect, SceneEdge, SceneNode};

    fn scene_node(oid: &str, x: f64, mode: NodeMode) -> SceneNode {
        SceneNode {
            oid: oid.to_string(),
            content: format!("Inhalt {oid}"),
            role: "statement".to_string(),
            x,
            y: 0.0,
            w: 240.0,
            h: 84.0,
            mode,
        }
    }

    fn card_scene() -> CardScene {
        CardScene {
            nodes: vec![
                scene_node("a", 0.0, NodeMode::Voll),
                scene_node("b", 300.0, NodeMode::Huelle),
                scene_node("c", 600.0, NodeMode::Block),
            ],
            edges: vec![SceneEdge {
                id: "e1".to_string(),
                source: "a".to_string(),
                target: "b".to_string(),
                predicate: "sys:relates".to_string(),
            }],
        }
    }

    fn test_card(id: &str) -> Card {
        Card {
            id: id.to_string(),
            workspace: "main".to_string(),
            kind: "region".to_string(),
            question_oid: None,
            answer_oid: None,
            region: Some(RegionRect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            }),
            form: Some(Form::Kontext),
            suspended: false,
            stage: 1,
            deleted: false,
            frage_text: None,
            aufgabe: Some("Testaufgabe".to_string()),
            loesung: None,
            due: "2026-01-01".to_string(),
            interval: 1,
            resets: 0,
            last_review: None,
            stability: None,
            difficulty: None,
            hidden_oids: vec!["b".to_string()],
        }
    }

    #[test]
    fn hidden_mode_mapping_voll_huelle_block() {
        assert_eq!(hidden_mode_value(NodeMode::Voll), 0.0);
        assert_eq!(hidden_mode_value(NodeMode::Huelle), 1.0);
        assert_eq!(hidden_mode_value(NodeMode::Block), 2.0);
    }

    #[test]
    fn modes_for_scene_traegt_alle_oids() {
        let scene = card_scene();
        let modes = modes_for_scene(&scene);
        assert_eq!(modes.get("a"), Some(&0.0));
        assert_eq!(modes.get("b"), Some(&1.0));
        assert_eq!(modes.get("c"), Some(&2.0));
        assert_eq!(hidden_mode_for_oid(&scene, "b"), Some(1.0));
        assert_eq!(hidden_mode_for_oid(&scene, "weg"), None);
    }

    #[test]
    fn queue_reveal_folgt_zeichenreihenfolge() {
        let mut queue = KarteiQueue::new(vec![test_card("c1")]);
        // Szene mit a=Voll, b=Huelle, c=Block: verdeckt sind b, c in Ordnung.
        let scene = card_scene();
        assert_eq!(
            queue.reveal_next(&scene),
            Some("b".to_string()),
            "erste verdeckte OID in Zeichenreihenfolge"
        );
        // Nach dem Aufdecken ist b aus der verdeckten Liste raus.
        let scene2 = CardScene {
            nodes: vec![
                scene_node("a", 0.0, NodeMode::Voll),
                scene_node("b", 300.0, NodeMode::Voll),
                scene_node("c", 600.0, NodeMode::Block),
            ],
            edges: vec![],
        };
        assert_eq!(queue.revealed(), &["b".to_string()]);
        assert_eq!(queue.reveal_next(&scene2), Some("c".to_string()));
        assert_eq!(queue.reveal_next(&scene2), None, "nichts mehr verdeckt");
    }

    #[test]
    fn queue_reveal_all_deckt_alles_auf_einmal_auf() {
        // Akkord-Reveal: alle verdeckten OIDs in einem Zug, in
        // Zeichenreihenfolge; nochmal aufgerufen gibt es nichts mehr.
        let mut queue = KarteiQueue::new(vec![test_card("c1")]);
        let scene = card_scene();
        let alle = queue.reveal_all(&scene);
        assert!(!alle.is_empty(), "Szene hat verdeckte Zettel");
        assert_eq!(queue.revealed().len(), alle.len());
        // Reihenfolge wie reveal_next: erste verdeckte OID zuerst.
        let mut frisch = KarteiQueue::new(vec![test_card("c1")]);
        let erster = frisch.reveal_next(&scene);
        assert_eq!(alle.first().cloned(), erster);
        assert!(queue.reveal_all(&scene).is_empty(), "nichts mehr verdeckt");

        // Leere Queue: kein Panic, leere Liste.
        let mut leer = KarteiQueue::new(Vec::new());
        assert!(leer.reveal_all(&scene).is_empty());
    }

    #[test]
    fn queue_advance_leert_revealed_und_rueckt_vor() {
        let mut queue = KarteiQueue::new(vec![test_card("c1"), test_card("c2")]);
        let scene = card_scene();
        queue.reveal_next(&scene);
        assert!(!queue.revealed().is_empty());
        queue.advance();
        assert!(queue.revealed().is_empty());
        assert_eq!(queue.current_id(), Some("c2"));
        assert_eq!(queue.remaining(), 1);
        queue.advance();
        assert!(queue.done());
        assert_eq!(queue.current(), None);
    }

    #[test]
    fn queue_leer_ohne_panic() {
        let mut queue = KarteiQueue::new(Vec::new());
        assert!(queue.is_empty());
        assert_eq!(queue.current(), None);
        assert_eq!(queue.reveal_next(&card_scene()), None);
        assert_eq!(queue.remaining(), 0);
        queue.advance();
        assert_eq!(queue.current(), None);
    }

    #[test]
    fn start_with_ersetzt_queue_und_verwirft_revealed() {
        let mut session = KarteiSession {
            store: None,
            queue: KarteiQueue::new(vec![test_card("c1"), test_card("c2")]),
            workspace: "main".to_string(),
            error: None,
            last_review: None,
            loesung_shown: false,
        };
        session.queue.reveal_next(&card_scene());
        assert!(!session.revealed().is_empty());
        session.start_with(vec![test_card("c9")]);
        assert_eq!(session.queue_len(), 1);
        assert_eq!(session.pos(), 0);
        assert_eq!(session.current().map(|card| card.id.as_str()), Some("c9"));
        assert!(session.revealed().is_empty(), "Aufdeckungen verworfen");
        assert!(session.store().is_none());
        assert!(session.store_mut().is_none());
    }

    fn tag(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn browser_card(id: &str, due: &str, frage: Option<&str>, suspended: bool) -> Card {
        let mut card = test_card(id);
        card.due = due.to_string();
        card.frage_text = frage.map(str::to_string);
        card.suspended = suspended;
        card
    }

    #[test]
    fn browser_titel_frage_oder_fallback() {
        let today = tag(2026, 10, 10);
        let mit = browser_card("c1", "2026-10-10", Some("  Was ist X?  "), false);
        assert_eq!(browser_title(&mit), "Was ist X?");
        let lang = browser_card("c2", "2026-10-10", Some(&"y".repeat(60)), false);
        assert_eq!(browser_title(&lang).chars().count(), 40);
        let ohne = browser_card("c3", "2026-10-10", None, false);
        assert_eq!(browser_title(&ohne), "region c3");
        let leer = browser_card("c4", "2026-10-10", Some("   "), false);
        assert_eq!(browser_title(&leer), "region c4");
        assert_eq!(browser_due_text(&mit, today), "fällig");
        let spaeter = browser_card("c5", "2026-10-13", None, false);
        assert_eq!(browser_due_text(&spaeter, today), "in 3 Tagen");
        let kaputt = browser_card("c6", "kein-datum", None, false);
        assert_eq!(browser_due_text(&kaputt, today), "fällig");
    }

    #[test]
    fn browser_filter_faellig_alle_set() {
        let today = tag(2026, 10, 10);
        let cards = vec![
            browser_card("due1", "2026-10-10", None, false),
            browser_card("spaeter", "2026-10-20", None, false),
            browser_card("still", "2026-10-10", None, true),
        ];
        let faellig = browser_filter(&cards, true, today, None);
        assert_eq!(faellig.len(), 1);
        assert_eq!(faellig[0].id, "due1");
        let alle = browser_filter(&cards, false, today, None);
        assert_eq!(alle.len(), 3);
        let members: HashSet<String> =
            ["spaeter".to_string(), "still".to_string()].into_iter().collect();
        let im_set = browser_filter(&cards, false, today, Some(&members));
        assert_eq!(im_set.len(), 2);
        let faellig_im_set = browser_filter(&cards, true, today, Some(&members));
        assert!(faellig_im_set.is_empty(), "nichts Faelliges im Set");
    }

    #[test]
    fn grade_intervalle_ohne_mutation() {
        let today = tag(2026, 10, 10);
        let card = browser_card("c1", "2026-10-10", None, false);
        let iv = grade_intervals(&card, today);
        assert_eq!(iv.len(), 4);
        assert!(iv.iter().all(|days| *days >= 1), "mindestens 1 Tag");
        assert!(iv[0] <= iv[3], "Easy faellt nicht frueher als Again");
    }

    /// Klick-Reveal (Block B): genau die genannte OID, Reihenfolge egal;
    /// fremde OIDs und Doppel-Aufdecken aendern nichts.
    #[test]
    fn queue_reveal_oid_deckt_genau_diesen_zettel_auf() {
        let mut queue = KarteiQueue::new(vec![test_card("c1")]);
        let scene = card_scene();
        assert!(queue.reveal_oid_checking("b", &scene));
        assert_eq!(queue.revealed(), &["b".to_string()]);
        // Schon offen: kein zweiter Eintrag.
        assert!(!queue.reveal_oid_checking("b", &scene));
        // OID nicht in der Karte (Klick auf fremden Zettel): No-op.
        assert!(!queue.reveal_oid_checking("nicht-drin", &scene));
        // Reihenfolge bleibt dem Aufrufer ueberlassen: `c` jetzt, obwohl
        // `b` in Zeichenreihenfolge vor `c` lag und schon offen ist.
        assert!(queue.reveal_oid_checking("c", &scene));
        assert_eq!(queue.revealed(), &["b".to_string(), "c".to_string()]);
        // Vorwaerts-Reveal nimmt die verbleibende (keine ist mehr verdeckt).
        assert_eq!(queue.reveal_next(&scene), None);
    }

    /// Loesungs-Aufdeckzustand (Block B): `L` schaltet nur mit Loesung,
    /// Kartenwechsel (review/skip/start_with) verwirft sie.
    #[test]
    fn loesung_zustand_nur_mit_loesung_und_verwirft_bei_kartenwechsel() {
        let mut session = KarteiSession {
            store: None,
            queue: KarteiQueue::new(vec![test_card("c1"), test_card("c2")]),
            workspace: "main".to_string(),
            error: None,
            last_review: None,
            loesung_shown: false,
        };
        // test_card hat keine Loesung: Toggle ist No-op, sichtbar bleibt false.
        assert_eq!(session.toggle_loesung(), None);
        assert!(!session.loesung_visible());
        // Karte mit Loesung: aufdecken/verdecken.
        let mut card = test_card("c1");
        card.loesung = Some("  die Loesung  ".to_string());
        session.queue = KarteiQueue::new(vec![card, test_card("c2")]);
        assert_eq!(session.toggle_loesung(), Some(true));
        assert!(session.loesung_visible());
        assert_eq!(session.toggle_loesung(), Some(false));
        assert!(!session.loesung_visible());
        // Skip verwirft den Loesungs-Stand der aktuellen Karte.
        session.toggle_loesung();
        session.skip();
        assert!(!session.loesung_visible(), "Loesung nach Skip verworfen");
        assert_eq!(session.toggle_loesung(), None, "c2 hat keine Loesung");
    }

    /// Toter Zettel (geloescht/nicht platziert): Karte wird uebersprungen,
    /// nicht abgebrochen.
    #[test]
    fn skip_dead_ueberspringt_karten_ohne_lebende_zettel() {
        // Region, in der kein einziger Zettel der View liegt → leere Szene.
        let mut dead = test_card("toter");
        dead.region = Some(RegionRect {
            x: 900_000.0,
            y: 900_000.0,
            w: 10.0,
            h: 10.0,
        });
        // Region, in der Zettel a steht → lebendige Szene.
        let mut alive = test_card("lebender");
        alive.region = Some(RegionRect {
            x: -10.0,
            y: -10.0,
            w: 400.0,
            h: 200.0,
        });
        let mut session = KarteiSession {
            store: None,
            queue: KarteiQueue::new(vec![dead.clone(), alive]),
            workspace: "main".to_string(),
            error: None,
            last_review: None,
            loesung_shown: false,
        };
        // Eine View, die `a` (0/0, 240x84) enthaelt.
        let view = thoughtloom_core::CanvasView {
            view_id: "v".to_string(),
            workspace: "main".to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: thoughtloom_core::Camera::default(),
            nodes: vec![thoughtloom_core::CanvasNode {
                node: thoughtloom_core::Node::new(
                    "a".to_string(),
                    "main".to_string(),
                    thoughtloom_core::NodeKind::note(),
                    "Inhalt a".to_string(),
                    "2026-01-01T00:00:00".to_string(),
                    "2026-01-01T00:00:00".to_string(),
                    {
                        let mut attrs = std::collections::HashMap::new();
                        attrs.insert("role".to_string(), "statement".to_string());
                        attrs
                    },
                ),
                placement: thoughtloom_core::Placement {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                    z: 0,
                    ord: 0.0,
                    collapsed: false,
                },
                rect: thoughtloom_core::Rect::new(0.0, 0.0, 240.0, 84.0),
            }],
            edges: vec![],
        };
        let skipped_to = session.skip_dead(&view).map(|card| card.id);
        assert_eq!(
            skipped_to.as_deref(),
            Some("lebender"),
            "toter Zettel wird uebersprungen, lebender kommt"
        );
        assert_eq!(
            session.current().map(|card| card.id.as_str()),
            Some("lebender")
        );
        // Alles tot: None, Queue am Ende.
        let mut session2 = KarteiSession {
            store: None,
            queue: KarteiQueue::new(vec![dead]),
            workspace: "main".to_string(),
            error: None,
            last_review: None,
            loesung_shown: false,
        };
        assert!(session2.skip_dead(&view).is_none());
        assert!(session2.done());
    }

    /// Grade 1-4 verschieben `due` — jeder Grade ein eigener Fall.
    ///
    /// Die Intervalle einer **frischen** Karte (1/1/2/8 Tage) sind in
    /// `fsrs::tests::neue_karte_eine_bewertung` gepinnt; hier wird gegen das
    /// reale Review-Datum (`today_local`, wie `KarteiSession::review` es
    /// benutzt) gerechnet.
    #[test]
    fn grade_eins_bis_vier_verschieben_due() {
        for (grade, interval) in [(1, 1), (2, 1), (3, 2), (4, 8)] {
            let today = today_local();
            let mut store = KarteiStore::open(temp_db_path()).unwrap();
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
                    "Aufgabe",
                    None,
                    &[("a".to_string(), true)],
                )
                .unwrap();
            let mut session = KarteiSession::from_store(store, "main");
            assert!(
                session.queue_len() >= 1,
                "Grade {grade}: Karte ist faellig in der Queue"
            );
            session.review(grade).expect("Review lief durch");
            // Der Store muss das verschobene due zeigen.
            let card = session
                .store()
                .and_then(|store| store.card(&id).ok())
                .flatten()
                .expect("Karte nach Review lesbar");
            let expected = (today + chrono::Duration::days(interval)).to_string();
            assert_eq!(card.due, expected, "Grade {grade} verschiebt due");
            // Nach der Review ist die Karte in dieser Sitzung abgearbeitet.
            assert_eq!(session.current().map(|c| c.id.as_str()), None);
        }
    }

    /// Temporaere Kartei-DB (einmalige Datei je Aufruf, vom OS aufgeraeumt).
    fn temp_db_path() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("thoughtloom-kartei-test-{}.sqlite3", uuid::Uuid::new_v4()))
    }
}
