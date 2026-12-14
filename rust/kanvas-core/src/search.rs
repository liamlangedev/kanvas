//! Reine Such-Helfer der Phase 5: Abbildung von FTS-Treffern auf
//! Zeichenraenge einer Canvas-Projektion.
//!
//! Die Suche selbst bleibt [`crate::Database::search_fts`] (FTS5, dieselbe
//! Praefix-Semantik wie `Store.search_notes`); dieses Modul enthaelt nur die
//! deterministische Nachbereitung, die der Renderer fuer `/find` und `Ctrl+F`
//! braucht: leere Anfragen liefern keine Treffer, Limits schneiden ab, Treffer
//! ohne platzierte Node fallen weg, und die Reihenfolge der Treffer bleibt die
//! der FTS-Abfrage (`rank`/bm25). Keine DB-, keine UI-Abhaengigkeit.

use std::collections::HashSet;

use crate::model::{CanvasView, SearchHit};

/// Trefferlimit der interaktiven Suche (wie `Store.search_notes(..., limit=50)`).
pub const DEFAULT_SEARCH_LIMIT: usize = 50;

/// `true`, wenn die Anfrage nach Trimmen leer ist — dann liefert
/// [`crate::Database::search_fts`] ohnehin keine Treffer, und der Renderer
/// zeigt keinen Highlight an.
pub fn is_empty_query(query: &str) -> bool {
    query.split_whitespace().next().is_none()
}

/// Schneidet Treffer auf `limit` ab (reine Grenze, keine neue Suche).
/// `limit = 0` liefert keine Treffer.
pub fn bound_hits(hits: Vec<SearchHit>, limit: usize) -> Vec<SearchHit> {
    let mut hits = hits;
    hits.truncate(limit);
    hits
}

/// Bildet FTS-Treffer auf Zeichenraenge der Canvas-Projektion ab: Trefferreihe
/// bleibt Trefferreihe, fehlende Objekt-IDs (nicht auf dieser View platziert)
/// fallen weg, Dubletten kommen nur einmal vor (erster Treffer gewinnt).
pub fn ranks_for_hits(view: &CanvasView, hits: &[SearchHit]) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut ranks = Vec::with_capacity(hits.len());
    for hit in hits {
        if !seen.insert(hit.object_id.as_str()) {
            continue;
        }
        if let Some(rank) = view.nodes.iter().position(|n| n.node.id == hit.object_id) {
            ranks.push(rank);
        }
    }
    ranks
}

/// Erster Treffer auf dieser View (`None`, wenn keiner platziert ist).
pub fn first_rank_for_hits(view: &CanvasView, hits: &[SearchHit]) -> Option<usize> {
    ranks_for_hits(view, hits).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Camera, CanvasNode, Node, NodeKind, Placement, Rect};
    use std::collections::HashMap;

    const WS: &str = "ws";

    fn node(id: &str, content: &str) -> Node {
        Node::new(
            id.to_string(),
            WS.to_string(),
            NodeKind::note(),
            content.to_string(),
            "2026-01-01T00:00:00".to_string(),
            "2026-01-01T00:00:00".to_string(),
            HashMap::new(),
        )
    }

    fn canvas_node(id: &str, x: f64) -> CanvasNode {
        let placement = Placement {
            x,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            z: 0,
            ord: x,
            collapsed: false,
        };
        let n = node(id, id);
        let rect = Rect::new(x, 0.0, 380.0, 84.0);
        CanvasNode {
            node: n,
            placement,
            rect,
        }
    }

    fn view(ids: &[&str]) -> CanvasView {
        CanvasView {
            view_id: "v".to_string(),
            workspace: WS.to_string(),
            name: "canvas".to_string(),
            config: serde_json::json!({}),
            camera: Camera::default(),
            nodes: ids
                .iter()
                .enumerate()
                .map(|(i, id)| canvas_node(id, i as f64 * 500.0))
                .collect(),
            edges: Vec::new(),
        }
    }

    fn hit(id: &str) -> SearchHit {
        SearchHit {
            object_id: id.to_string(),
            workspace: WS.to_string(),
            kind: "note".to_string(),
            content: id.to_string(),
            created: "2026-01-01T00:00:00".to_string(),
            updated: "2026-01-01T00:00:00".to_string(),
        }
    }

    #[test]
    fn leere_anfrage_ist_leer() {
        assert!(is_empty_query(""));
        assert!(is_empty_query("   \t\n "));
        assert!(!is_empty_query("alpha"));
        assert!(!is_empty_query("  alpha beta "));
    }

    #[test]
    fn limit_schneidet_ab_und_null_leert() {
        let hits: Vec<SearchHit> = ["a", "b", "c"].iter().map(|id| hit(id)).collect();
        assert_eq!(bound_hits(hits.clone(), 2).len(), 2);
        assert_eq!(bound_hits(hits.clone(), 2)[1].object_id, "b");
        assert!(bound_hits(hits.clone(), 0).is_empty());
        assert_eq!(bound_hits(hits.clone(), 99).len(), 3);
    }

    #[test]
    fn treffer_ohne_platzierung_fallen_weg_reihenfolge_bleibt() {
        let v = view(&["a", "b", "c"]);
        let hits = [hit("c"), hit("weg"), hit("a")];
        assert_eq!(ranks_for_hits(&v, &hits), vec![2, 0]);
        assert_eq!(first_rank_for_hits(&v, &hits), Some(2));
    }

    #[test]
    fn dubletten_kommen_nur_einmal_vor_kein_treffer_kein_rang() {
        let v = view(&["a", "b"]);
        let hits = [hit("b"), hit("b"), hit("a")];
        assert_eq!(ranks_for_hits(&v, &hits), vec![1, 0]);
        let leer = view(&[]);
        assert_eq!(ranks_for_hits(&leer, &hits), Vec::<usize>::new());
        assert_eq!(first_rank_for_hits(&leer, &hits), None);
    }
}
