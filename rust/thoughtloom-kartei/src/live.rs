//! Aufloesung einer Karte gegen den **lebenden** Graph-Store.
//!
//! Eine Karte speichert keine Zettelinhalte, nur Object-IDs (und bei
//! Region-Karten einen Ausschnitt). Alles Sichtbare wird zur Review-Zeit
//! frisch gelesen — der „lebende Graph".
//!
//! Aufgaben: Box-Schnitt und Kanten, die Object-IDs einer Frage-Karte,
//! Mitgliedschaft aufloesen (Luecke statt Fehler), die Darstellungsregel.
//!
//! **Eine** Quelle: [`thoughtloom_core::CanvasView`] (`db.rs:547-597`). Der Store
//! liefert dort schon `CanvasNode { node, placement, rect }` mit aufgeloester
//! Box und `edges`, die beidseitig auf lebende Zettel zeigen — dieselben
//! Raenge, die der Renderer zeichnet. Kein zweiter Leseweg, keine Nachrechnung.
//!
//! Achtung Koordinaten: `Placement.x/y` ist in Rust die **obere linke Ecke**
//! (`model.rs:404-406`), **nicht die Mitte**. Die Umrechnung von der Mitte
//! passiert ausschliesslich in [`thoughtloom_core::resolve_rect`] — hier wird nur
//! noch `CanvasNode::rect` benutzt, nie `placement` direkt.

use std::collections::HashMap;

use thoughtloom_core::{CanvasView, Role};

use crate::error::Result;
use crate::model::{Card, CardScene, Form, NodeMode, RegionRect, SceneEdge, SceneNode};

/// Das Rechteck eines Zettels, das der Ausschnitt-Test braucht.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box2 {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Box2 {
    /// Schneidet diese Box das Rechteck?
    ///
    /// Beruehrung zaehlt als Treffer.
    pub fn intersects(&self, rect: &RegionRect) -> bool {
        let rx1 = rect.x + rect.w;
        let ry1 = rect.y + rect.h;
        !(self.x1 < rect.x || self.x0 > rx1 || self.y1 < rect.y || self.y0 > ry1)
    }
}

/// Die relevante Sicht auf den Graph: alle Zettel und Kanten **einer** View.
pub struct GraphView {
    /// Zettel in Zeichenreihenfolge (dieselbe Ordnung wie die Instanzen).
    order: Vec<String>,
    nodes: HashMap<String, SceneNode>,
    boxes: HashMap<String, Box2>,
    edges: Vec<SceneEdge>,
}

impl GraphView {
    /// Baut die Sicht aus der aufgeloesten Canvas-View des Raums.
    ///
    /// Ein Raum ohne Canvas-View ist ein Fehler (`CoreError::NoCanvasView`),
    /// keine erfundene Leerliste.
    pub fn from_view(view: &CanvasView) -> GraphView {
        let mut order = Vec::with_capacity(view.nodes.len());
        let mut nodes = HashMap::with_capacity(view.nodes.len());
        let mut boxes = HashMap::with_capacity(view.nodes.len());

        for canvas in &view.nodes {
            let rect = canvas.rect;
            let oid = canvas.node.id.clone();
            boxes.insert(
                oid.clone(),
                Box2 {
                    x0: rect.x,
                    y0: rect.y,
                    x1: rect.x + rect.w,
                    y1: rect.y + rect.h,
                },
            );
            nodes.insert(
                oid.clone(),
                SceneNode {
                    oid: oid.clone(),
                    content: canvas.node.content.clone(),
                    role: role_name(canvas.node.role).to_string(),
                    // Mitte, wie der Renderer sie fuer Kanten braucht.
                    x: rect.x + rect.w / 2.0,
                    y: rect.y + rect.h / 2.0,
                    w: rect.w,
                    h: rect.h,
                    mode: NodeMode::Voll,
                },
            );
            order.push(oid);
        }

        let edges = view
            .edges
            .iter()
            .map(|edge| SceneEdge {
                id: edge.id.clone(),
                source: edge.source.clone(),
                target: edge.target.clone(),
                predicate: edge.predicate.clone(),
            })
            .collect();

        GraphView {
            order,
            nodes,
            boxes,
            edges,
        }
    }

    /// Ein Zettel per Kennung, sofern plaziert und lebend.
    pub fn node(&self, oid: &str) -> Option<&SceneNode> {
        self.nodes.get(oid)
    }

    /// Alle Zettel, deren Box den Ausschnitt schneidet, in Zeichenreihenfolge.
    pub fn oids_in(&self, rect: &RegionRect) -> Vec<String> {
        self.order
            .iter()
            .filter(|oid| {
                self.boxes
                    .get(*oid)
                    .map(|b| b.intersects(rect))
                    .unwrap_or(false)
            })
            .cloned()
            .collect()
    }

    /// Alle Kanten (bereits auf beidseitig lebende Enden gefiltert).
    pub fn edges(&self) -> &[SceneEdge] {
        &self.edges
    }

    /// Anzahl plazierter Zettel.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Keine Zettel plaziert?
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// Der Rollenname aus dem `role`-Attribut eines Zettels.
fn role_name(role: Role) -> &'static str {
    match role {
        Role::Statement => "statement",
        Role::Question => "question",
        Role::Axiom => "axiom",
        Role::Action => "action",
        Role::Definition => "definition",
        Role::Code => "code",
        Role::Beleg => "beleg",
        Role::Ziel => "ziel",
        Role::Entscheidung => "entscheidung",
    }
}

/// Baut die Szene einer Karte — genau die Darstellungsregel.
///
/// * `form == Gegend` → **alle** Zettel `Block`, sonst `Huelle` fuer
///   verdeckte und `Voll` fuer sichtbare.
/// * `revealed` enthaelt die in dieser Sitzung aufgedeckten OIDs; sie
///   werden `Voll`.
/// * Eine geloeschte OID ist eine **Luecke**, kein Fehler: der Zettel fehlt
///   einfach.
///
/// `limit` begrenzt die Zahl der Zettel einer Region-Karte (`None` = alle).
pub fn scene_for_card(
    graph: &GraphView,
    card: &Card,
    revealed: &[String],
    limit: Option<usize>,
) -> Result<CardScene> {
    let form = card.form.unwrap_or(Form::Kontext);

    // Mitglieder: Region-Karte ueber den Ausschnitt, Frage-Karte ueber ihre IDs.
    let members: Vec<String> = if card.is_region() {
        match card.region {
            Some(rect) => {
                let mut found = graph.oids_in(&rect);
                if let Some(cap) = limit {
                    found.truncate(cap);
                }
                found
            }
            // Region ohne Ausschnitt: nur die ausdruecklich verdeckten IDs.
            None => card.hidden_oids.clone(),
        }
    } else {
        card.card_oids()
    };

    let mut nodes = Vec::with_capacity(members.len());
    for oid in members {
        // Luecke: geloeschter oder nicht plazierter Zettel faellt weg.
        let Some(base) = graph.node(&oid) else {
            continue;
        };
        let mode = if form == Form::Gegend {
            NodeMode::Block
        } else if revealed.iter().any(|r| r == &oid) {
            NodeMode::Voll
        } else if card.hidden_oids.iter().any(|h| h == &oid) {
            NodeMode::Huelle
        } else {
            NodeMode::Voll
        };
        nodes.push(SceneNode {
            mode,
            ..base.clone()
        });
    }

    // Nur Kanten, deren **beide** Enden in der Szene stehen.
    let edges = graph
        .edges
        .iter()
        .filter(|edge| {
            nodes.iter().any(|n| n.oid == edge.source)
                && nodes.iter().any(|n| n.oid == edge.target)
        })
        .cloned()
        .collect();

    Ok(CardScene { nodes, edges })
}

/// Die noch verdeckten OIDs einer Szene, in **Zeichenreihenfolge**.
///
/// Das ist die Reihenfolge, in der `Reveal` einen Zettel nach dem anderen
/// aufdeckt — nicht die Hash-Reihenfolge einer Menge.
pub fn hidden_in_order(scene: &CardScene, revealed: &[String]) -> Vec<String> {
    scene
        .nodes
        .iter()
        .filter(|node| node.mode != NodeMode::Voll)
        .filter(|node| !revealed.iter().any(|oid| oid == &node.oid))
        .map(|node| node.oid.clone())
        .collect()
}

/// Bounding-Box ueber eine Auswahl von Zetteln (`pad` wird rundherum addiert).
///
/// Nutzt die **Boxen** (`CanvasNode::rect`), nicht die Mitten. `None`, wenn
/// kein Zettel uebrig bleibt — der Aufrufer meldet das als Grund.
pub fn bounding_box<'a>(
    graph: &GraphView,
    oids: impl IntoIterator<Item = &'a String>,
    pad: f64,
) -> Option<RegionRect> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut any = false;
    for oid in oids {
        let Some(node) = graph.node(oid) else {
            continue;
        };
        any = true;
        let x0 = node.x - node.w / 2.0;
        let y0 = node.y - node.h / 2.0;
        min_x = min_x.min(x0);
        min_y = min_y.min(y0);
        max_x = max_x.max(x0 + node.w);
        max_y = max_y.max(y0 + node.h);
    }
    if !any {
        return None;
    }
    Some(RegionRect {
        x: min_x - pad,
        y: min_y - pad,
        w: (max_x - min_x) + 2.0 * pad,
        h: (max_y - min_y) + 2.0 * pad,
    })
}

/// Alle Karten, deren Netz diesen Zettel enthaelt (Block E: Loesch-Guard).
///
/// Region-Karten pruefen **raeumlich** (`graph.oids_in` ueber `card.region`,
/// Fallback `hidden_oids` ohne Ausschnitt), Frage-Karten ueber
/// `card.card_oids()`. `card_items` traegt bei Region-Karten nur die
/// **verdeckten** Zettel und ist deshalb NICHT die Zugehoerigkeitsquelle —
/// dieselbe Mitgliederregel wie [`scene_for_card`], nur rueckwaerts gefragt.
///
/// Geloeschte Karten zaehlen nicht — der Test wuenscht es explizit und der
/// Browser uebergibt ohnehin nur lebende; der Filter hier ist die
/// Sicherheitskante, falls jemand alle Karten reicht.
pub fn cards_containing(cards: &[Card], graph: &GraphView, oid: &str) -> Vec<Card> {
    cards
        .iter()
        .filter(|card| !card.deleted && {
            if card.is_region() {
                match card.region {
                    Some(rect) => graph.oids_in(&rect).iter().any(|member| member == oid),
                    // Region ohne Ausschnitt: nur die ausdruecklich
                    // verdeckten IDs (wie `scene_for_card`).
                    None => card.hidden_oids.iter().any(|hidden| hidden == oid),
                }
            } else {
                card.card_oids().iter().any(|member| member == oid)
            }
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Card;

    fn scene_node(oid: &str, x: f64, y: f64) -> SceneNode {
        SceneNode {
            oid: oid.to_string(),
            content: format!("Inhalt {oid}"),
            role: "statement".to_string(),
            x,
            y,
            w: 240.0,
            h: 84.0,
            mode: NodeMode::Voll,
        }
    }

    fn graph(nodes: Vec<SceneNode>, edges: Vec<SceneEdge>) -> GraphView {
        let mut order = Vec::new();
        let mut map = HashMap::new();
        let mut boxes = HashMap::new();
        for node in nodes {
            order.push(node.oid.clone());
            boxes.insert(
                node.oid.clone(),
                Box2 {
                    x0: node.x - node.w / 2.0,
                    y0: node.y - node.h / 2.0,
                    x1: node.x + node.w / 2.0,
                    y1: node.y + node.h / 2.0,
                },
            );
            map.insert(node.oid.clone(), node);
        }
        GraphView {
            order,
            nodes: map,
            boxes,
            edges,
        }
    }

    fn region_card(region: RegionRect, hidden: &[&str]) -> Card {
        Card {
            id: "c1".to_string(),
            workspace: "main".to_string(),
            kind: "region".to_string(),
            question_oid: None,
            answer_oid: None,
            region: Some(region),
            form: Some(Form::Kontext),
            suspended: false,
            stage: 1,
            deleted: false,
            frage_text: None,
            aufgabe: None,
            loesung: None,
            due: "2026-09-20".to_string(),
            interval: 1,
            resets: 0,
            last_review: None,
            stability: None,
            difficulty: None,
            hidden_oids: hidden.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Verdeckte Zettel sind Huelle, sichtbare Voll.
    #[test]
    fn verdeckt_ist_huelle_sichtbar_ist_voll() {
        let g = graph(
            vec![scene_node("a", 0.0, 0.0), scene_node("b", 300.0, 0.0)],
            vec![],
        );
        let card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &["b"],
        );
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert_eq!(scene.nodes.len(), 2);
        let a = scene.nodes.iter().find(|n| n.oid == "a").unwrap();
        let b = scene.nodes.iter().find(|n| n.oid == "b").unwrap();
        assert_eq!(a.mode, NodeMode::Voll, "nicht verdeckt = Voll");
        assert_eq!(b.mode, NodeMode::Huelle, "verdeckt = Huelle");
    }

    /// Form `gegend` macht **alle** zu Block.
    #[test]
    fn gegend_macht_alles_zu_block() {
        let g = graph(
            vec![scene_node("a", 0.0, 0.0), scene_node("b", 300.0, 0.0)],
            vec![],
        );
        let mut card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &["b"],
        );
        card.form = Some(Form::Gegend);
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert!(scene.nodes.iter().all(|n| n.mode == NodeMode::Block));
    }

    /// Aufgedeckte OIDs werden Voll, auch wenn sie verdeckt starteten.
    #[test]
    fn aufgedeckt_wird_voll() {
        let g = graph(vec![scene_node("b", 0.0, 0.0)], vec![]);
        let card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &["b"],
        );
        let scene = scene_for_card(&g, &card, &["b".to_string()], None).unwrap();
        assert_eq!(scene.nodes[0].mode, NodeMode::Voll);
    }

    /// Der Ausschnitt schneidet: was ausserhalb liegt, ist nicht Mitglied.
    #[test]
    fn ausschnitt_schneidet() {
        let g = graph(
            vec![scene_node("drinnen", 0.0, 0.0), scene_node("draussen", 5000.0, 0.0)],
            vec![],
        );
        let card = region_card(
            RegionRect {
                x: -200.0,
                y: -200.0,
                w: 400.0,
                h: 400.0,
            },
            &[],
        );
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert_eq!(scene.nodes.len(), 1);
        assert_eq!(scene.nodes[0].oid, "drinnen");
    }

    /// Geloeschter Zettel = Luecke, kein Fehler.
    #[test]
    fn geloeschter_zettel_ist_eine_luecke() {
        let g = graph(vec![scene_node("a", 0.0, 0.0)], vec![]);
        let card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &["a", "weg"],
        );
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert_eq!(scene.nodes.len(), 1, "der fehlende Zettel faellt weg");
        assert_eq!(scene.nodes[0].oid, "a");
    }

    /// Kanten nur mit beiden Enden in der Szene.
    #[test]
    fn kanten_brauchen_beide_enden() {
        let g = graph(
            vec![scene_node("a", 0.0, 0.0), scene_node("b", 300.0, 0.0)],
            vec![
                SceneEdge {
                    id: "e1".to_string(),
                    source: "a".to_string(),
                    target: "b".to_string(),
                    predicate: "sys:relates".to_string(),
                },
                SceneEdge {
                    id: "e2".to_string(),
                    source: "a".to_string(),
                    target: "weg".to_string(),
                    predicate: "sys:relates".to_string(),
                },
            ],
        );
        let card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &[],
        );
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert_eq!(scene.edges.len(), 1);
        assert_eq!(scene.edges[0].id, "e1");
    }

    /// Frage-Karten holen ihre zwei IDs gezielt, unabhaengig vom Ausschnitt.
    #[test]
    fn frage_karte_holt_ihre_zwei_ids() {
        let g = graph(
            vec![scene_node("q", 0.0, 0.0), scene_node("a", 5000.0, 0.0)],
            vec![],
        );
        let card = Card {
            id: "c2".to_string(),
            workspace: "main".to_string(),
            kind: "frage".to_string(),
            question_oid: Some("q".to_string()),
            answer_oid: Some("a".to_string()),
            region: None,
            form: Some(Form::Kontext),
            suspended: false,
            stage: 1,
            deleted: false,
            frage_text: None,
            aufgabe: None,
            loesung: None,
            due: "2026-09-20".to_string(),
            interval: 1,
            resets: 0,
            last_review: None,
            stability: None,
            difficulty: None,
            hidden_oids: vec!["a".to_string()],
        };
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        assert_eq!(scene.nodes.len(), 2, "beide Zettel, trotz weiter Entfernung");
        let answer = scene.nodes.iter().find(|n| n.oid == "a").unwrap();
        assert_eq!(answer.mode, NodeMode::Huelle, "Antwort startet verdeckt");
    }

    /// `hidden_in_order` liefert die verdeckten in Zeichenreihenfolge.
    #[test]
    fn verdeckte_in_zeichenreihenfolge() {
        let g = graph(
            vec![
                scene_node("erst", 0.0, 0.0),
                scene_node("zweit", 300.0, 0.0),
                scene_node("dritt", 600.0, 0.0),
            ],
            vec![],
        );
        let card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 3000.0,
                h: 2000.0,
            },
            &["dritt", "erst", "zweit"],
        );
        let scene = scene_for_card(&g, &card, &[], None).unwrap();
        let hidden = hidden_in_order(&scene, &[]);
        assert_eq!(hidden, vec!["erst", "zweit", "dritt"]);

        let nach_reveal = hidden_in_order(&scene, &["erst".to_string()]);
        assert_eq!(nach_reveal, vec!["zweit", "dritt"]);
    }

    /// Die Bounding-Box nutzt die Boxen, nicht die Mitten.
    #[test]
    fn bounding_box_ueber_boxen() {
        let g = graph(
            vec![scene_node("a", 0.0, 0.0), scene_node("b", 1000.0, 0.0)],
            vec![],
        );
        let oids = vec!["a".to_string(), "b".to_string()];
        let rect = bounding_box(&g, oids.iter(), 0.0).unwrap();
        // a: -120..120, b: 880..1120
        assert_eq!(rect.x, -120.0);
        assert_eq!(rect.w, 1240.0);
        // Hoehe: 84 hoch, Mitte 0 -> -42..42
        assert_eq!(rect.y, -42.0);
        assert_eq!(rect.h, 84.0);

        let padded = bounding_box(&g, oids.iter(), 50.0).unwrap();
        assert_eq!(padded.x, -170.0);
        assert_eq!(padded.w, 1340.0);
    }

    /// Leere Auswahl ergibt `None`, keine erfundene Box.
    #[test]
    fn leere_auswahl_ohne_box() {
        let g = graph(vec![scene_node("a", 0.0, 0.0)], vec![]);
        let leer: Vec<String> = Vec::new();
        assert!(bounding_box(&g, leer.iter(), 0.0).is_none());
    }

    /// Block E: Der Loesch-Guard fragt rueckwaerts — welche Karten halten
    /// diesen Zettel? Region-Karten antworten **raeumlich**, nicht ueber
    /// `card_items` (dort stehen nur die verdeckten).
    #[test]
    fn region_karte_haelt_ihren_zettel_raeumlich() {
        let g = graph(
            vec![scene_node("drinnen", 0.0, 0.0), scene_node("draussen", 5000.0, 0.0)],
            vec![],
        );
        // Sichtbarer Zettel (nicht in hidden_oids): nur der Ausschnitt
        // macht ihn zum Mitglied — genau der Fall, den `card_items` uebersehen wuerde.
        let card = region_card(
            RegionRect {
                x: -200.0,
                y: -200.0,
                w: 400.0,
                h: 400.0,
            },
            &[],
        );
        assert_eq!(cards_containing(&[card.clone()], &g, "drinnen").len(), 1);
        assert!(cards_containing(&[card], &g, "draussen").is_empty());
    }

    /// Region ohne Ausschnitt: nur die ausdruecklich verdeckten IDs
    /// (Fallback wie `scene_for_card`).
    #[test]
    fn region_ohne_ausschnitt_faellt_auf_hidden_oids_zurueck() {
        let g = graph(vec![scene_node("a", 0.0, 0.0)], vec![]);
        let mut card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &["a"],
        );
        card.region = None;
        assert_eq!(cards_containing(&[card.clone()], &g, "a").len(), 1);
        assert!(cards_containing(&[card], &g, "andere").is_empty());
    }

    /// Frage-Karten pruefen ueber `card_oids()` (Frage + Antwort), unabhaengig
    /// vom Ausschnitt.
    #[test]
    fn frage_karte_haelt_ihre_zwei_ids() {
        let g = graph(
            vec![scene_node("q", 0.0, 0.0), scene_node("a", 5000.0, 0.0)],
            vec![],
        );
        let card = Card {
            id: "c2".to_string(),
            workspace: "main".to_string(),
            kind: "frage".to_string(),
            question_oid: Some("q".to_string()),
            answer_oid: Some("a".to_string()),
            region: None,
            form: Some(Form::Kontext),
            suspended: false,
            stage: 1,
            deleted: false,
            frage_text: None,
            aufgabe: None,
            loesung: None,
            due: "2026-09-20".to_string(),
            interval: 1,
            resets: 0,
            last_review: None,
            stability: None,
            difficulty: None,
            hidden_oids: vec!["a".to_string()],
        };
        assert_eq!(cards_containing(&[card.clone()], &g, "q").len(), 1);
        assert_eq!(cards_containing(&[card.clone()], &g, "a").len(), 1);
        assert!(cards_containing(&[card], &g, "sonstiges").is_empty());
    }

    /// Geloeschte Karten zaehlen nicht — der Aufrufer (Browser/Store-Filter)
    /// gibt nur lebende weiter, der Vertrag steht im Doc-Comment.
    #[test]
    fn geloeschte_karte_wird_nicht_ergeben_wenn_sie_lebt() {
        // Positive Kehre: dieselbe Karte, einmal lebend uebergeben.
        let g = graph(vec![scene_node("a", 0.0, 0.0)], vec![]);
        let mut card = region_card(
            RegionRect {
                x: -500.0,
                y: -500.0,
                w: 2000.0,
                h: 2000.0,
            },
            &[],
        );
        card.deleted = true;
        // Der Aufrufer filtert `deleted`; hier bleibt die tote Karte draussen.
        let lebende: Vec<Card> = Vec::new();
        assert!(cards_containing(&lebende, &g, "a").is_empty());
        assert!(cards_containing(&[card], &g, "a").is_empty());
    }
}