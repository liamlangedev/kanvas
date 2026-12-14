//! Kanten des Canvas: flache, GPU-fertige Instanzen ohne Objekt pro Kante.
//!
//! Wie bei den Nodes gibt es **kein** Objekt pro Kante (kein Widget, kein
//! Scenegraph-Knoten). Eine Kante ist eine Folge von [`EdgeInstance`]-Eintraegen
//! in einem `Vec`; ein einziger instanziierter Draw-Call (`draw(0..6, 0..n)`)
//! zeichnet sie. Der Vertexshader baut je Instanz ein orientiertes Rechteck,
//! der Fragmentshader formt daraus die Silhouette (Linie, Pfeil, Marker).
//!
//! # Aufbau
//!
//! * [`EdgeBatch::rebuild_filtered`] nimmt die `CanvasView` aus
//!   `thoughtloom_core::Database::canvas_view` (Relationen plus aufgeloeste
//!   Node-Boxen) und die Kamera, cullt gegen den sichtbaren Ausschnitt und
//!   fuellt eine flache Instanzliste.
//! * Ein Segment laeuft **Zentrum-zu-Zentrum** mit Rechteckanker an beiden
//!   Enden ([`edge_segment`]): beide Anker liegen auf derselben
//!   Verbindungslinie, damit die Kante unabhaengig von der Zettelgroesse am
//!   Rand endet.
//! * Farbe, Pfeil und Marker kommen aus [`edge_style`] — einer festen
//!   Tabelle (9+1 Keeper-Praedikate). Unbekannte Praedikate fallen auf
//!   `sys:relates` zurueck.
//! * LOD ([`EdgeLod`]): unter [`MARKER_MIN_ZOOM`] nur Linien, darueber
//!   zusaetzlich Pfeil/Marker.
//! * Culling: das AABB des Segments (plus Deko-Rand) muss den sichtbaren
//!   Ausschnitt schneiden.
//!
//! # Anschluss an den Renderer
//!
//! Die Instanzliste ist flach und `bytemuck`-kompatibel: der Renderer laedt
//! [`EdgeBatch::instances`] unveraendert als Vertexbuffer (`step_mode =
//! Instance`) hoch. Layout ([`EdgeInstance`], Stride [`INSTANCE_STRIDE`] = 48
//! Byte):
//!
//! | location | Format    | Feld     | Offset |
//! |----------|-----------|----------|--------|
//! | 0        | Float32x2 | `center` | 0      |
//! | 1        | Float32x2 | `axis`   | 8      |
//! | 2        | Float32x2 | `half`   | 16     |
//! | 3        | Float32x4 | `color`  | 24     |
//! | 4        | Float32   | `shape`  | 40     |
//! | 5        | Float32   | `stroke` | 44     |
//!
//! Der passende Shader liegt als [`SHADER_WGSL`] bereit; er teilt sich den
//! Globals-Uniformblock (`center`/`zoom`/`viewport`) mit dem Node-Shader, kann
//! also dieselbe Bindgroup verwenden. Kanten liegen **unter** den Nodes
//! (Z-Wert unter dem der Nodes), werden also vor ihnen gezeichnet; die Farben
//! tragen Alpha (`sys:relates` = 140/255), der Kantenpass braucht daher
//! Alpha-Blending statt `BlendState::REPLACE`.
//!
//! Kein Objekt pro Kante, keine Platzhalter.

use std::collections::HashMap;

use thoughtloom_core::{Camera, CanvasView, Point, Rect, Viewport};

use crate::color;
use crate::cull;

/// Strichbreite der Kante in Szeneneinheiten (Welt-Einheiten, skaliert mit
/// dem Zoom). Alle Kanten tragen dieselbe Dicke.
pub const LINE_WIDTH: f32 = 4.5;

/// Laenge der Pfeilspitze in Szeneneinheiten (`EdgeItem.ARROW_LEN`).
pub const ARROW_LEN: f32 = 20.0;

/// Halbe Breite der Pfeilspitze (`EdgeItem.ARROW_HALF`).
pub const ARROW_HALF: f32 = 9.0;

/// Strichbreite der Linien-Marker (x/chevron/bars) in Szeneneinheiten
/// (`EdgeItem._marker_pen`, 3.5).
pub const MARKER_STROKE: f32 = 3.5;

/// Ab dieser Pfadlaenge bekommt der Mittel-Pfeil seine volle Groesse; darunter
/// wird er proportional verkleinert (`EdgeItem.MID_MIN_LEN`).
pub const MID_MIN_LEN: f32 = 60.0;

/// Unterhalb dieses Zooms nur Linien, darueber Pfeil und Marker.
///
/// Bei kleinem Zoom ist 20-px-Deko nicht mehr lesbar, die Kante selbst
/// (Farbe/Position) bleibt gleich.
pub const MARKER_MIN_ZOOM: f64 = 0.3;

/// Rand in Szeneneinheiten, um den das Segment-AABB fuer das Culling erweitert
/// wird, damit Pfeil/Marker am Rand nicht abgeschnitten werden.
pub const MAX_DECO_EXTENT: f64 = 64.0;

/// Unter dieser Laenge gilt ein Segment als entartet und wird verworfen.
const MIN_SEGMENT_F: f32 = 1e-3;

/// Toleranz fuer den Anker-Strahl (identisch zu `_node_anchor`, 1e-6).
const ANCHOR_EPS: f64 = 1e-6;

/// Silhouettenform einer Instanz; als `f32` im Vertexbuffer kodiert
/// ([`Shape::code`]) und im Shader ([`SHADER_WGSL`]) ausgewertet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Liniensegment mit runden Kappen (Schaft und Linien-Marker).
    Line,
    /// Ausgefuelltes, achsenparalleles Rechteck.
    Rect,
    /// Ausgefuellte Raute, entlang der Kantenachse ausgerichtet.
    Diamond,
    /// Ausgefuellter Kreis.
    Circle,
    /// Ausgefuelltes, gleichschenkliges Dreieck mit Spitze in `+u`.
    Triangle,
}

impl Shape {
    /// Kodierung im Vertexbuffer (Reihenfolge muss zum Shader passen).
    pub const fn code(self) -> f32 {
        match self {
            Shape::Line => 0.0,
            Shape::Rect => 1.0,
            Shape::Diamond => 2.0,
            Shape::Circle => 3.0,
            Shape::Triangle => 4.0,
        }
    }
}

/// Silhouetten-Marker eines Praedikats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    None,
    /// Zwei gekreuzte Striche (`sys:conflicts`).
    X,
    /// Doppelter Winkel (`sys:pipeline`, `sys:replaces`).
    Chevron,
    /// Raute am Ursprung (`sys:part_of`).
    Diamond,
    /// Quadrat (`sys:example`).
    Square,
    /// Drei Punkte (`sys:because`).
    Dots,
    /// Zwei parallele Striche (`sys:alternative`).
    Bars,
}

/// Kantenstil eines Praedikats: Farbe (Alpha), Pfeil und Marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeStyle {
    /// Gruppenfarbe in sRGB.
    pub color: color::Rgb,
    /// Deckkraft (0..255); `sys:relates` ist dezent (140).
    pub alpha: u8,
    /// Gerichtete Kante mit Pfeilspitze in der Mitte.
    pub arrow: bool,
    /// Silhouetten-Marker.
    pub marker: Marker,
    /// Marker sitzt am Ursprung statt in der Mitte (`sys:part_of`).
    pub marker_at_origin: bool,
}

impl EdgeStyle {
    /// Farbe im Ziel-Farbraum inklusive Alpha (`target_is_srgb` wie bei
    /// [`crate::color::Rgb::to_target`]).
    pub fn to_color(&self, target_is_srgb: bool) -> [f32; 4] {
        let mut rgba = self.color.to_target(target_is_srgb);
        rgba[3] = self.alpha as f32 / 255.0;
        rgba
    }
}

/// Stil fuer ein Praedikat: feste Tabelle plus die `directed`-Semantik der
/// Praedikate.
///
/// Unbekannte Praedikate fallen auf `sys:relates` zurueck.
pub fn edge_style(predicate: &str) -> EdgeStyle {
    match predicate {
        "sys:child" => EdgeStyle {
            color: color::GRAY1,
            alpha: 255,
            arrow: true,
            marker: Marker::None,
            marker_at_origin: false,
        },
        "sys:part_of" => EdgeStyle {
            color: color::GRAY1,
            alpha: 255,
            arrow: true,
            marker: Marker::Diamond,
            marker_at_origin: true,
        },
        "sys:alternative" => EdgeStyle {
            color: color::GRAY1,
            alpha: 255,
            arrow: false,
            marker: Marker::Bars,
            marker_at_origin: false,
        },
        "sys:relates" => EdgeStyle {
            color: color::GRAY1,
            alpha: 140,
            arrow: false,
            marker: Marker::None,
            marker_at_origin: false,
        },
        "sys:causes" => EdgeStyle {
            color: color::YELLOW,
            alpha: 255,
            arrow: true,
            marker: Marker::None,
            marker_at_origin: false,
        },
        "sys:pipeline" => EdgeStyle {
            color: color::BLUE,
            alpha: 255,
            arrow: false,
            marker: Marker::Chevron,
            marker_at_origin: false,
        },
        "sys:because" => EdgeStyle {
            color: color::PURPLE,
            alpha: 255,
            arrow: true,
            marker: Marker::Dots,
            marker_at_origin: false,
        },
        "sys:example" => EdgeStyle {
            color: color::PURPLE,
            alpha: 255,
            arrow: true,
            marker: Marker::Square,
            marker_at_origin: false,
        },
        "sys:conflicts" => EdgeStyle {
            color: color::RED,
            alpha: 255,
            arrow: false,
            marker: Marker::X,
            marker_at_origin: false,
        },
        "sys:replaces" => EdgeStyle {
            color: color::MUTED,
            alpha: 255,
            arrow: true,
            marker: Marker::Chevron,
            marker_at_origin: false,
        },
        // Fallback `sys:relates`.
        _ => EdgeStyle {
            color: color::GRAY1,
            alpha: 140,
            arrow: false,
            marker: Marker::None,
            marker_at_origin: false,
        },
    }
}

/// Eine Kante als orientiertes Rechteck in Szenenkoordinaten.
///
/// `repr(C)` plus reine `f32`-Felder heisst: 48 Byte, keine implizite
/// Polsterung — direkt als Vertexbuffer hochladbar. Der Shader spannt das
/// Rechteck mit `center ± axis*half.x ± normal*half.y` auf (`normal =
/// (-axis.y, axis.x)`); `half` ist die halbe Ausdehnung entlang `axis` (u) und
/// `normal` (v) in Szeneneinheiten.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct EdgeInstance {
    /// Mittelpunkt des Rechtecks in Szenenkoordinaten.
    pub center: [f32; 2],
    /// Einheitsvektor entlang der Kante (u-Achse).
    pub axis: [f32; 2],
    /// Halbe Ausdehnung entlang `axis` und `normal`.
    pub half: [f32; 2],
    /// Farbe im Ziel-Farbraum inklusive Alpha.
    pub color: [f32; 4],
    /// Silhouettenform ([`Shape::code`]).
    pub shape: f32,
    /// Kappen-/Strichradius fuer [`Shape::Line`], sonst 0.
    pub stroke: f32,
}

/// Groesse einer Instanz in Byte (Vertexbuffer-Stride).
pub const INSTANCE_STRIDE: usize = std::mem::size_of::<EdgeInstance>();

impl EdgeInstance {
    /// Liniensegment mit runden Kappen. Das Rechteck wird um `radius` in
    /// `u`-Richtung verlaengert, damit die runden Kappen Platz haben; der
    /// Shader rechnet die Kapsel aus `half.x - stroke` zurueck.
    pub fn segment(a: [f32; 2], b: [f32; 2], radius: f32, color: [f32; 4]) -> Option<EdgeInstance> {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = (dx * dx + dy * dy).sqrt();
        if !(len > MIN_SEGMENT_F) {
            return None;
        }
        let inv = 1.0 / len;
        Some(EdgeInstance {
            center: [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5],
            axis: [dx * inv, dy * inv],
            half: [len * 0.5 + radius, radius],
            color,
            shape: Shape::Line.code(),
            stroke: radius,
        })
    }

    /// Gleichschenklige Pfeilspitze: Spitze auf `tip`, Basis `length` davor,
    /// Gesamtbreite `2 * half_width`. Zeigt entlang `u` (zum Ziel).
    pub fn arrow(
        tip: [f32; 2],
        u: [f32; 2],
        length: f32,
        half_width: f32,
        color: [f32; 4],
    ) -> EdgeInstance {
        let hl = length * 0.5;
        EdgeInstance {
            center: [tip[0] - u[0] * hl, tip[1] - u[1] * hl],
            axis: u,
            half: [hl, half_width],
            color,
            shape: Shape::Triangle.code(),
            stroke: 0.0,
        }
    }

    /// Raute, entlang `u` ausgerichtet: Spitze `half_len` voraus, Breite
    /// `half_w` quer.
    pub fn diamond(
        center: [f32; 2],
        u: [f32; 2],
        half_len: f32,
        half_w: f32,
        color: [f32; 4],
    ) -> EdgeInstance {
        EdgeInstance {
            center,
            axis: u,
            half: [half_len, half_w],
            color,
            shape: Shape::Diamond.code(),
            stroke: 0.0,
        }
    }

    /// Achsenparalleles Quadrat (wird ungedreht gezeichnet).
    pub fn square(center: [f32; 2], half: f32, color: [f32; 4]) -> EdgeInstance {
        EdgeInstance {
            center,
            axis: [1.0, 0.0],
            half: [half, half],
            color,
            shape: Shape::Rect.code(),
            stroke: 0.0,
        }
    }

    /// Kreis (Punkt-Marker).
    pub fn circle(center: [f32; 2], radius: f32, color: [f32; 4]) -> EdgeInstance {
        EdgeInstance {
            center,
            axis: [1.0, 0.0],
            half: [radius, radius],
            color,
            shape: Shape::Circle.code(),
            stroke: 0.0,
        }
    }
}

/// Detailstufe der Kanten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeLod {
    /// Kleiner Zoom: nur Linien (billig und ruhig).
    Lines,
    /// Groesserer Zoom: Linien plus Pfeil und Marker.
    Detailed,
}

impl EdgeLod {
    /// LOD-Stufe fuer einen Zoomwert.
    pub fn for_zoom(zoom: f64) -> EdgeLod {
        if zoom >= MARKER_MIN_ZOOM {
            EdgeLod::Detailed
        } else {
            EdgeLod::Lines
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EdgeLod::Lines => "Linien",
            EdgeLod::Detailed => "Kanten-Deko",
        }
    }
}

/// Flache, GPU-fertige Kantenliste plus Zaehler fuer Statistik/Diagnose.
pub struct EdgeBatch {
    /// Alle sichtbaren Kanteninstanzen in Zeichenreihenfolge (Schaft zuerst,
    /// dann Pfeil/Marker) — ein Draw-Call.
    pub instances: Vec<EdgeInstance>,
    /// LOD der letzten Erzeugung.
    pub lod: EdgeLod,
    /// Anzahl der Schaft-Segmente (Sichtbarkeits-/Kostenzahl).
    pub shafts: usize,
    /// Anzahl der Pfeil-/Marker-Instanzen.
    pub markers: usize,
    /// Verworfene Kanten ausserhalb des sichtbaren Ausschnitts.
    pub culled: usize,
    /// Verworfene Kanten ohne aufloesbares Ende oder entartete Geometrie.
    pub skipped: usize,
}

impl Default for EdgeBatch {
    fn default() -> EdgeBatch {
        EdgeBatch {
            instances: Vec::new(),
            lod: EdgeLod::Detailed,
            shafts: 0,
            markers: 0,
            culled: 0,
            skipped: 0,
        }
    }
}

impl EdgeBatch {
    /// Leere Liste; wiederverwendbar ueber [`EdgeBatch::rebuild_filtered`].
    pub fn new() -> EdgeBatch {
        EdgeBatch::default()
    }

    /// Leert die Liste und setzt die Zaehler zurueck (der LOD bleibt stehen,
    /// bis der Aufbau ihn neu setzt).
    pub fn clear(&mut self) {
        self.instances.clear();
        self.shafts = 0;
        self.markers = 0;
        self.culled = 0;
        self.skipped = 0;
    }

    /// Die flache Instanzliste fuer den Vertexbuffer-Upload.
    pub fn as_slice(&self) -> &[EdgeInstance] {
        &self.instances
    }

    /// Aufbau der Kanten aus einer `CanvasView` mit Phase-5-Filtern: nur Kanten
    /// mit Praedikat in `predicates` (`None` = kein Praedikatfilter) und nur
    /// Kanten, deren beide Enden `node_visible` passieren (Rollenfilter des
    /// Renderers). Gefilterte Kanten zaehlen als `culled`, nicht als
    /// `skipped` — sie sind eine Sichtfrage, kein fehlendes Ende.
    ///
    /// Gecullt wird gegen den sichtbaren Ausschnitt von Kamera und Viewport
    /// (mit `margin_px` Rand, siehe [`crate::cull::visible_rect`]); der LOD
    /// folgt dem Zoom.
    ///
    /// Kartei-Fokus (`focus` = OIDs des Zettelnetzes, `None` = kein Fokus):
    /// Kanten mit **beiden** Enden im Netz bleiben voll, alle anderen
    /// (genau eines oder keines im Netz) werden auf ~25 % Restdeckkraft
    /// gedimmt — dieselbe Regel wie fuer die Node-Boxen
    /// (User-Vorgabe „nur die Kanten, die nach außerhalb des Kartennetzes
    /// zeigen"). Kanten **innerhalb** des Netzes bleiben voll.
    pub fn rebuild_filtered(
        &mut self,
        view: &CanvasView,
        camera: &Camera,
        viewport: Viewport,
        margin_px: f64,
        target_is_srgb: bool,
        predicates: Option<&std::collections::HashSet<String>>,
        node_visible: &dyn Fn(&str) -> bool,
        focus: Option<&std::collections::HashSet<String>>,
    ) {
        let visible = cull::visible_rect(camera, viewport, margin_px);
        self.clear();
        self.lod = EdgeLod::for_zoom(camera.zoom);

        let rects: HashMap<&str, Rect> =
            view.nodes.iter().map(|node| (node.id(), node.rect)).collect();
        let cull_rect = visible.expand(MAX_DECO_EXTENT);

        for edge in &view.edges {
            if let Some(wanted) = predicates {
                if !wanted.is_empty() && !wanted.contains(edge.predicate.as_str()) {
                    self.culled += 1;
                    continue;
                }
            }
            if !node_visible(edge.source.as_str()) || !node_visible(edge.target.as_str()) {
                self.culled += 1;
                continue;
            }
            let (Some(source), Some(target)) = (
                rects.get(edge.source.as_str()),
                rects.get(edge.target.as_str()),
            ) else {
                self.skipped += 1;
                continue;
            };
            let Some((a, b)) = edge_segment(*source, *target) else {
                self.skipped += 1;
                continue;
            };
            let bounds = Rect::from_min_max(
                a.x.min(b.x),
                a.y.min(b.y),
                a.x.max(b.x),
                a.y.max(b.y),
            );
            if !bounds.intersects(cull_rect) {
                self.culled += 1;
                continue;
            }
            let style = edge_style(&edge.predicate);
            let mut rgba = style.to_color(target_is_srgb);
            // Kartei-Fokus: nur Kanten, deren **beide** Enden im Netz stehen,
            // bleiben voll; Kanten nach außen (genau ein Ende oder keines im
            // Netz) bekommen dieselbe Restdeckkraft wie die gedimmten
            // Node-Boxen (~25 %, siehe [`crate::scene::DIM_OPACITY`]).
            if let Some(focus) = focus {
                let both = focus.contains(edge.source.as_str())
                    && focus.contains(edge.target.as_str());
                if !both {
                    rgba[3] *= crate::scene::DIM_OPACITY;
                }
            }
            push_edge(self, a, b, &style, self.lod, rgba);
        }
    }
}

/// Schnittpunkt des Strahls `Zentrum -> towards` mit dem Rechteckrand.
///
/// Der Anker liegt exakt auf dem Rahmen (gap 0), die runde Kappe schliesst
/// die Fuge. Degenerierte Richtung liefert das Zentrum.
pub fn rect_anchor(rect: Rect, towards: Point) -> Point {
    let center = rect.center();
    let dx = towards.x - center.x;
    let dy = towards.y - center.y;
    if dx.abs() < ANCHOR_EPS && dy.abs() < ANCHOR_EPS {
        return center;
    }
    let hw = rect.w * 0.5;
    let hh = rect.h * 0.5;
    let tx = if dx.abs() > ANCHOR_EPS {
        hw / dx.abs()
    } else {
        f64::INFINITY
    };
    let ty = if dy.abs() > ANCHOR_EPS {
        hh / dy.abs()
    } else {
        f64::INFINITY
    };
    let t = tx.min(ty);
    Point::new(center.x + dx * t, center.y + dy * t)
}

/// Kantensegment Zentrum-zu-Zentrum: beide Anker liegen auf der
/// Verbindungslinie der Zentren (Port von `EdgeItem.update_path`).
///
/// `None`, wenn die Anker zusammenfallen (entartete Kante).
pub fn edge_segment(source: Rect, target: Rect) -> Option<(Point, Point)> {
    let source_center = source.center();
    let target_center = target.center();
    let dx = target_center.x - source_center.x;
    let dy = target_center.y - source_center.y;
    // Gleiche Zentren: ein minimaler Versatz haelt den Strahl definiert.
    let target_center = if dx * dx + dy * dy < ANCHOR_EPS * ANCHOR_EPS {
        Point::new(source_center.x + 1.0, source_center.y)
    } else {
        target_center
    };

    let a = rect_anchor(source, target_center);
    let b = rect_anchor(target, source_center);
    let ex = b.x - a.x;
    let ey = b.y - a.y;
    if ex * ex + ey * ey < (MIN_SEGMENT_F as f64) * (MIN_SEGMENT_F as f64) {
        return None;
    }
    Some((a, b))
}

fn v2(p: Point) -> [f32; 2] {
    [p.x as f32, p.y as f32]
}

/// Baut Schaft plus (je nach LOD) Pfeil und Marker fuer eine Kante.
fn push_edge(
    batch: &mut EdgeBatch,
    a: Point,
    b: Point,
    style: &EdgeStyle,
    lod: EdgeLod,
    color: [f32; 4],
) {
    let pa = v2(a);
    let pb = v2(b);
    let dx = pb[0] - pa[0];
    let dy = pb[1] - pa[1];
    let len = (dx * dx + dy * dy).sqrt();
    if !(len > MIN_SEGMENT_F) {
        return;
    }
    let inv = 1.0 / len;
    let u = [dx * inv, dy * inv];

    if let Some(shaft) = EdgeInstance::segment(pa, pb, LINE_WIDTH * 0.5, color) {
        batch.instances.push(shaft);
        batch.shafts += 1;
    }

    if lod == EdgeLod::Lines {
        return;
    }

    // Kurze Kanten: Deko proportional verkleinern, damit nichts in die Nodes
    // ragt (`EdgeItem.update_path`: `sc`).
    let sc = if len >= MID_MIN_LEN {
        1.0
    } else {
        (len / MID_MIN_LEN).max(0.35)
    };
    let mid = [(pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5];
    // Pfeilspitze in der Mitte, Richtung Ziel.
    let tip = [
        mid[0] + u[0] * (ARROW_LEN * sc * 0.5),
        mid[1] + u[1] * (ARROW_LEN * sc * 0.5),
    ];
    if style.arrow {
        batch
            .instances
            .push(EdgeInstance::arrow(tip, u, ARROW_LEN * sc, ARROW_HALF * sc, color));
        batch.markers += 1;
    }
    if style.marker != Marker::None {
        let n = [-u[1], u[0]];
        let center = if style.marker_at_origin {
            // `symbol_pos == "origin"`: 16 * sc vom Quellanker aus.
            [pa[0] + u[0] * 16.0 * sc, pa[1] + u[1] * 16.0 * sc]
        } else {
            // Vor dem Pfeil zurueckweichen, sonst ueberlappen beide.
            let mback = if style.arrow {
                ARROW_LEN * sc + 14.0 * sc
            } else {
                0.0
            };
            [tip[0] - u[0] * mback, tip[1] - u[1] * mback]
        };
        push_marker(batch, style.marker, center, u, n, sc, color);
    }
}

/// Zeichnet die Silhouette eines Markers (Port von `EdgeItem._paint_marker`).
fn push_marker(
    batch: &mut EdgeBatch,
    kind: Marker,
    c: [f32; 2],
    u: [f32; 2],
    n: [f32; 2],
    sc: f32,
    color: [f32; 4],
) {
    // Lokaler Punkt: `c + u*du + n*dn`.
    let pt = |du: f32, dn: f32| -> [f32; 2] {
        [
            c[0] + u[0] * du + n[0] * dn,
            c[1] + u[1] * du + n[1] * dn,
        ]
    };
    let stroke_r = MARKER_STROKE * 0.5;

    match kind {
        Marker::None => {}
        Marker::X => {
            let a = 9.0 * sc;
            push_segment(batch, pt(a, a), pt(-a, -a), stroke_r, color);
            push_segment(batch, pt(a, -a), pt(-a, a), stroke_r, color);
        }
        Marker::Chevron => {
            for off in [10.0 * sc, -2.0 * sc] {
                let tip = pt(off, 0.0);
                let w1 = pt(off - 9.0 * sc, 8.0 * sc);
                let w2 = pt(off - 9.0 * sc, -8.0 * sc);
                push_segment(batch, tip, w1, stroke_r, color);
                push_segment(batch, tip, w2, stroke_r, color);
            }
        }
        Marker::Diamond => {
            batch
                .instances
                .push(EdgeInstance::diamond(c, u, 10.0 * sc, 7.0 * sc, color));
            batch.markers += 1;
        }
        Marker::Square => {
            batch.instances.push(EdgeInstance::square(c, 7.0 * sc, color));
            batch.markers += 1;
        }
        Marker::Dots => {
            let r = 3.0 * sc;
            batch.instances.push(EdgeInstance::circle(pt(8.0 * sc, 0.0), r, color));
            batch
                .instances
                .push(EdgeInstance::circle(pt(-5.0 * sc, 5.5 * sc), r, color));
            batch
                .instances
                .push(EdgeInstance::circle(pt(-5.0 * sc, -5.5 * sc), r, color));
            batch.markers += 3;
        }
        Marker::Bars => {
            for off in [5.0 * sc, -5.0 * sc] {
                push_segment(batch, pt(off, 8.0 * sc), pt(off, -8.0 * sc), stroke_r, color);
            }
        }
    }
}

fn push_segment(batch: &mut EdgeBatch, a: [f32; 2], b: [f32; 2], radius: f32, color: [f32; 4]) {
    if let Some(inst) = EdgeInstance::segment(a, b, radius, color) {
        batch.instances.push(inst);
        batch.markers += 1;
    }
}

/// Der Kanten-Shader: orientierte Rechtecke je Instanz, Silhouette im
/// Fragment. Er teilt den Globals-Block mit dem Node-Shader (`shader.wgsl`),
/// damit beide dieselbe Bindgroup nutzen koennen.
///
/// Der Renderer braucht Alpha-Blending (`color.a` traegt die Deckkraft) und
/// zeichnet die Kanten vor den Nodes.
pub const SHADER_WGSL: &str = r#"
// Kanten-Instanzen: ein orientiertes Rechteck je Instanz, Silhouette im
// Fragment. Gleicher Globals-Block wie der Node-Shader (gleiche Bindgroup).

struct Globals {
    center: vec2<f32>,
    zoom: f32,
    framed: f32,
    viewport: vec2<f32>,
    pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct EdgeIn {
    @location(0) center: vec2<f32>,
    @location(1) axis: vec2<f32>,
    @location(2) half: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) shape: f32,
    @location(5) stroke: f32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    // Lokale Koordinaten in [-1, 1] je Achse.
    @location(0) uv: vec2<f32>,
    @location(1) half: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) shape: f32,
    @location(4) @interpolate(flat) stroke: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: EdgeIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];
    let uv = corner * 2.0 - vec2<f32>(1.0, 1.0);
    let normal = vec2<f32>(-inst.axis.y, inst.axis.x);
    let world = inst.center + inst.axis * (uv.x * inst.half.x)
                              + normal * (uv.y * inst.half.y);
    let screen = (world - globals.center) * globals.zoom + globals.viewport * 0.5;
    let ndc = vec2<f32>(
        screen.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - screen.y / globals.viewport.y * 2.0,
    );

    var out: VsOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    out.half = inst.half;
    out.color = inst.color;
    out.shape = inst.shape;
    out.stroke = inst.stroke;
    return out;
}

// Abstand zum Rand (negativ = innen), in Szeneneinheiten.
fn coverage(uv: vec2<f32>, half: vec2<f32>, stroke: f32, shape: f32) -> f32 {
    if (shape < 0.5) {
        // Linie: Kapsel um das Segment [-hl, hl] mit Radius `stroke`.
        let hl = max(half.x - stroke, 0.0);
        let p = vec2<f32>(uv.x * half.x, uv.y * half.y);
        let cx = clamp(p.x, -hl, hl);
        return length(p - vec2<f32>(cx, 0.0)) - stroke;
    }
    if (shape < 1.5) {
        // Rechteck: das Rechteck ist die Silhouette.
        return -1.0;
    }
    if (shape < 2.5) {
        // Raute: |u| + |v| <= 1.
        return (abs(uv.x) + abs(uv.y) - 1.0) * min(half.x, half.y);
    }
    if (shape < 3.5) {
        // Kreis.
        return (length(uv) - 1.0) * min(half.x, half.y);
    }
    // Dreieck: Spitze in +u, Basis in -u.
    return (abs(uv.y) - (1.0 - uv.x) * 0.5) * half.y;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let d = coverage(in.uv, in.half, in.stroke, in.shape);
    // Kantenglaettung aus der Bildschirmableitung des Abstands.
    let aa = max(fwidth(d), 0.0001);
    let alpha = in.color.a * (1.0 - smoothstep(-aa, aa, d));
    if (alpha <= 0.0) {
        discard;
    }
    return vec4<f32>(in.color.rgb, alpha);
}
"#;
