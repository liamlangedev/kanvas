//! Gleichmaessiger Spatial-Grid-Index ueber platzierte Nodes.
//!
//! Ziel ist der heisse Kamera-Pfad: statt pro Frame alle Nodes zu pruefen,
//! werden nur die Zellen besucht, die der sichtbare Ausschnitt schneidet.
//! Die Zellgroesse ist uniform (kein Quadtree, keine Rebalancierung) —
//! dieselbe Konvention wie das Frustum-Gitter des Canvas: Zellkante
//! 2000.0 ([`DEFAULT_CELL_SIZE`]).
//!
//! Der Index haelt **Indizes** auf die Node-Liste, keine eigenen Node-
//! Kopien; die Zelleintraege sind aufsteigend sortiert, damit die
//! Sichtbarkeitsliste in Zeichenreihenfolge entsteht.

use std::collections::HashMap;

use crate::model::{CanvasNode, Point, Rect};

/// Zellkante des Gitternetzes in Szenenkoordinaten.
pub const DEFAULT_CELL_SIZE: f64 = 2000.0;

/// Obergrenze der Zellen, die eine einzelne Box belegen darf. Groessere
/// Boxen landen in einer "large"-Liste, die immer geprueft wird — damit
/// bleibt der Index auch bei pathologischen Massen korrekt.
const MAX_CELLS_PER_ENTRY: usize = 256;

type CellKey = (i32, i32);

/// Ein Eintrag des Index: Objekt-ID plus Box in Szenenkoordinaten.
#[derive(Clone, Debug)]
pub struct GridEntry {
    pub id: String,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub struct SpatialGrid {
    inv_cell: f64,
    cells: HashMap<CellKey, Vec<u32>>,
    /// Eintraege, deren Box zu viele Zellen belegt (immer mitgeprueft).
    large: Vec<u32>,
    entries: Vec<GridEntry>,
    bounds: Option<Rect>,
}

impl Default for SpatialGrid {
    /// Leerer Index mit [`DEFAULT_CELL_SIZE`].
    fn default() -> SpatialGrid {
        SpatialGrid::new(DEFAULT_CELL_SIZE)
    }
}

impl SpatialGrid {
    /// Leerer Index; `cell_size` <= 0 faellt auf [`DEFAULT_CELL_SIZE`] zurueck.
    pub fn new(cell_size: f64) -> SpatialGrid {
        let cell = if cell_size.is_finite() && cell_size > 0.0 {
            cell_size
        } else {
            DEFAULT_CELL_SIZE
        };
        SpatialGrid {
            inv_cell: 1.0 / cell,
            cells: HashMap::new(),
            large: Vec::new(),
            entries: Vec::new(),
            bounds: None,
        }
    }

    /// Index ueber eine fertige Canvas-Projektion. Die Reihenfolge der
    /// Nodes bestimmt die Zeichenreihenfolge (Index = Zeichenrang).
    pub fn from_canvas_nodes(nodes: &[CanvasNode], cell_size: f64) -> SpatialGrid {
        let mut grid = SpatialGrid::new(cell_size);
        grid.extend_canvas_nodes(nodes);
        grid
    }

    /// Haengt Nodes in der gegebenen Reihenfolge an (Rang setzt fort).
    pub fn extend_canvas_nodes(&mut self, nodes: &[CanvasNode]) {
        for node in nodes {
            self.insert(node.node.id.clone(), node.rect);
        }
    }

    /// Fuegt eine Box ein und liefert ihren Rang (= Zeichenrang).
    pub fn insert(&mut self, id: String, rect: Rect) -> usize {
        let rank = self.entries.len() as u32;
        self.entries.push(GridEntry { id, rect });
        self.bucket(rank, rect);
        self.bounds = Some(match self.bounds {
            Some(b) => b.union(rect),
            None => rect,
        });
        rank as usize
    }

    /// Verschiebt/vergroessert eine Box (Rang bleibt erhalten).
    ///
    /// `false`, wenn `rank` nicht existiert.
    pub fn set_rect(&mut self, rank: usize, rect: Rect) -> bool {
        let old = match self.entries.get(rank) {
            Some(entry) => entry.rect,
            None => return false,
        };
        if old == rect {
            return true;
        }
        self.unbucket(rank as u32, old);
        self.entries[rank].rect = rect;
        self.bucket(rank as u32, rect);
        // Grenzen sind konservativ (nur wachsend); exakte Grenzen liefert
        // `exact_bounds`.
        self.bounds = Some(match self.bounds {
            Some(b) => b.union(rect),
            None => rect,
        });
        true
    }

    /// Anzahl der Eintraege.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Zellkante in Szenenkoordinaten.
    pub fn cell_size(&self) -> f64 {
        1.0 / self.inv_cell
    }

    pub fn entry(&self, rank: usize) -> Option<&GridEntry> {
        self.entries.get(rank)
    }

    pub fn entries(&self) -> &[GridEntry] {
        &self.entries
    }

    /// Grob umschliessende Box (waechst mit Verschiebungen, schrumpft nicht).
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }

    /// Exakte Box ueber alle Eintraege (O(n) — fuer "alles einpassen").
    pub fn exact_bounds(&self) -> Option<Rect> {
        let mut iter = self.entries.iter();
        let first = iter.next()?;
        let mut rect = first.rect;
        for entry in iter {
            rect = rect.union(entry.rect);
        }
        Some(rect)
    }

    /// Alle Eintraege, deren Box `rect` schneidet — in Zeichenreihenfolge
    /// (Rang aufsteigend).
    pub fn visible(&self, rect: Rect) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let (x0, y0, x1, y1) = self.cell_range(rect);
        for gx in x0..=x1 {
            for gy in y0..=y1 {
                if let Some(ranks) = self.cells.get(&(gx, gy)) {
                    for rank in ranks {
                        let idx = *rank as usize;
                        if let Some(entry) = self.entries.get(idx) {
                            if entry.rect.intersects(rect) {
                                out.push(idx);
                            }
                        }
                    }
                }
            }
        }
        for rank in &self.large {
            let idx = *rank as usize;
            if let Some(entry) = self.entries.get(idx) {
                if entry.rect.intersects(rect) {
                    out.push(idx);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Alle Eintraege, die den Punkt enthalten (in Zeichenreihenfolge).
    pub fn point(&self, p: Point) -> Vec<usize> {
        let mut out = Vec::new();
        if let Some(ranks) = self.cells.get(&self.cell_of(p)) {
            for rank in ranks {
                let idx = *rank as usize;
                if let Some(entry) = self.entries.get(idx) {
                    if entry.rect.contains(p) {
                        out.push(idx);
                    }
                }
            }
        }
        for rank in &self.large {
            let idx = *rank as usize;
            if let Some(entry) = self.entries.get(idx) {
                if entry.rect.contains(p) {
                    out.push(idx);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// Oberster Eintrag unter dem Punkt (hoechster Rang = zuoberst).
    pub fn hit_test(&self, p: Point) -> Option<usize> {
        self.point(p).into_iter().max()
    }

    /// Naechster Eintrag im Umkreis `max_distance` (Kantenabstand; Punkte
    /// innerhalb einer Box haben Abstand 0). Gleichstand entscheidet der
    /// Zeichenrang.
    pub fn nearest(&self, p: Point, max_distance: f64) -> Option<usize> {
        if self.entries.is_empty() || !(max_distance > 0.0) || !max_distance.is_finite() {
            return None;
        }
        let base = self.cell_of(p);
        let rings = (max_distance * self.inv_cell).ceil() as i64 + 1;
        let rings = rings.min(i32::MAX as i64) as i32;
        let mut best: Option<(f64, usize)> = None;
        for gx in base.0.saturating_sub(rings)..=base.0.saturating_add(rings) {
            for gy in base.1.saturating_sub(rings)..=base.1.saturating_add(rings) {
                let Some(ranks) = self.cells.get(&(gx, gy)) else {
                    continue;
                };
                for rank in ranks {
                    let idx = *rank as usize;
                    let Some(entry) = self.entries.get(idx) else {
                        continue;
                    };
                    let d = nearest_distance(p, entry.rect);
                    if d > max_distance {
                        continue;
                    }
                    let better = match best {
                        None => true,
                        Some((best_d, best_idx)) => d < best_d || (d == best_d && idx > best_idx),
                    };
                    if better {
                        best = Some((d, idx));
                    }
                }
            }
        }
        for rank in &self.large {
            let idx = *rank as usize;
            let Some(entry) = self.entries.get(idx) else {
                continue;
            };
            let d = nearest_distance(p, entry.rect);
            if d > max_distance {
                continue;
            }
            let better = match best {
                None => true,
                Some((best_d, best_idx)) => d < best_d || (d == best_d && idx > best_idx),
            };
            if better {
                best = Some((d, idx));
            }
        }
        best.map(|(_, idx)| idx)
    }

    // ------------------------------------------------------------ intern

    fn cell_of(&self, p: Point) -> CellKey {
        (
            (p.x * self.inv_cell).floor() as i32,
            (p.y * self.inv_cell).floor() as i32,
        )
    }

    fn cell_range(&self, rect: Rect) -> (i32, i32, i32, i32) {
        let min = self.cell_of(Point::new(rect.min_x(), rect.min_y()));
        let max = self.cell_of(Point::new(rect.max_x(), rect.max_y()));
        (min.0, min.1, max.0, max.1)
    }

    fn bucket(&mut self, rank: u32, rect: Rect) {
        let (x0, y0, x1, y1) = self.cell_range(rect);
        let count = (x1 as i64 - x0 as i64 + 1) * (y1 as i64 - y0 as i64 + 1);
        if count > MAX_CELLS_PER_ENTRY as i64 {
            self.large.push(rank);
            return;
        }
        for gx in x0..=x1 {
            for gy in y0..=y1 {
                let bucket = self.cells.entry((gx, gy)).or_default();
                match bucket.binary_search(&rank) {
                    Ok(_) => {}
                    Err(pos) => bucket.insert(pos, rank),
                }
            }
        }
    }

    fn unbucket(&mut self, rank: u32, rect: Rect) {
        if let Some(pos) = self.large.iter().position(|r| *r == rank) {
            self.large.swap_remove(pos);
            return;
        }
        let (x0, y0, x1, y1) = self.cell_range(rect);
        for gx in x0..=x1 {
            for gy in y0..=y1 {
                let key = (gx, gy);
                let mut empty = false;
                if let Some(bucket) = self.cells.get_mut(&key) {
                    if let Ok(pos) = bucket.binary_search(&rank) {
                        bucket.remove(pos);
                    }
                    empty = bucket.is_empty();
                }
                if empty {
                    self.cells.remove(&key);
                }
            }
        }
    }
}

/// Abstand des Punktes zur naechsten Kante/Flaeche der Box (0, wenn innen).
fn nearest_distance(p: Point, rect: Rect) -> f64 {
    let dx = (rect.min_x() - p.x).max(0.0).max(p.x - rect.max_x());
    let dy = (rect.min_y() - p.y).max(0.0).max(p.y - rect.max_y());
    (dx * dx + dy * dy).sqrt()
}
