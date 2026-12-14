//! CPU-seitiges Culling: sichtbares Rechteck plus Rand gegen den
//! gleichmaessigen Spatial-Grid-Index.
//!
//! Der heisse Kamera-Pfad laeuft so: [`visible_rect`] schneidet den
//! Weltausschnitt aus der Kamera, [`visible_ranks`] holt daraus ueber den
//! Index nur die Kandidaten (Zellen statt aller Nodes) und gibt sie in
//! Zeichenreihenfolge zurueck.
//!
//! Der Index selbst liegt in `thoughtloom-core` ([`SpatialGrid`], Zelle
//! [`thoughtloom_core::DEFAULT_CELL_SIZE`] = 2000.0 wie im Vorbild-Canvas) — es gibt
//! bewusst kein zweites Gitter im Renderer.

use thoughtloom_core::{Camera, Rect, SpatialGrid, Viewport};

/// Rand in Geraetepixeln, um den der sichtbare Ausschnitt fuer das Culling
/// erweitert wird. Ein Node, der knapp ausserhalb liegt, wird also schon
/// hochgeladen und beim Pan nicht eine Frame lang vermisst.
pub const CULL_MARGIN_PX: f64 = 96.0;

/// Ab diesem Zoom wird der Rahmen gezeichnet; darunter nur der farbige Block.
///
/// Bei Zoom 0.22 ist ein Standardzettel (380x84) noch 84x18 Pixel gross — ein
/// 5-Pixel-Rahmen laesst dort gerade genug Innenflaeche. Darunter verschwindet
/// die Innenflaeche, und der Block-LOD ist sowohl billiger als auch ruhiger.
pub const FRAME_MIN_ZOOM: f64 = 0.22;

/// Detailstufe des Frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lod {
    /// Kleiner Zoom: ein farbiger Block je Node, kein Rahmen.
    Block,
    /// Grosser Zoom: Innenflaeche plus Rahmen in Rollenfarbe.
    Framed,
}

impl Lod {
    pub fn label(self) -> &'static str {
        match self {
            Lod::Block => "Block",
            Lod::Framed => "Rahmen",
        }
    }
}

/// LOD-Stufe fuer einen Zoomwert (gilt fuer den ganzen Frame).
pub fn lod_for_zoom(zoom: f64) -> Lod {
    if zoom >= FRAME_MIN_ZOOM {
        Lod::Framed
    } else {
        Lod::Block
    }
}

/// Sichtbarer Weltausschnitt inklusive Rand (`margin_px` in Geraetepixeln).
pub fn visible_rect(camera: &Camera, viewport: Viewport, margin_px: f64) -> Rect {
    let margin_world = margin_px.max(0.0) / camera.zoom;
    camera.visible_rect(viewport).expand(margin_world)
}

/// Raenge der sichtbaren Nodes, aufsteigend = Zeichenreihenfolge.
///
/// [`SpatialGrid::visible`] legt jede Box in jede ueberdeckte Zelle ab; eine
/// Box, die zwei Zellen schneidet, wird deshalb aus beiden Zellen gemeldet.
/// Die Liste ist bereits sortiert, also genuegt `dedup`, um Doppelte zu
/// entfernen — und die Zeichenreihenfolge bleibt erhalten.
pub fn visible_ranks(
    grid: &SpatialGrid,
    camera: &Camera,
    viewport: Viewport,
    margin_px: f64,
) -> Vec<usize> {
    let rect = visible_rect(camera, viewport, margin_px);
    let mut ranks = grid.visible(rect);
    ranks.dedup();
    ranks
}
