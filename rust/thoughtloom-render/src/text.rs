//! Echte Textpipeline fuer Node-Contents: Systemschrift, CPU-Rasterisierung
//! in einen Glyph-Atlas und zeichengenaues Layout.
//!
//! Es gibt **kein** UI-Widget und keine Fremd-Oberflaeche: Node-Text ist eine
//! Zeichenkette, das Ergebnis sind [`TextInstance`]-Quads in Szenenkoordinaten
//! plus ein einkanaliger Atlas. Die Parameter stehen fest: Zettel 14 pt,
//! Code 13 pt; Label bei `(8, 14)`, Textbreite `node_width - 16`,
//! Zeilenabstand 1.3, Umbruch `WrapAtWordBoundaryOrAnywhere`; unter
//! `render.lod_silhouette` = 0.50 wird kein Text mehr gezeichnet.
//!
//! # Schrift
//!
//! Gesucht wird eine **lokal vorhandene** Systemschrift (XDG-/Distributions-
//! verzeichnisse, siehe [`font_dirs`]); ein nicht existierender Pfad ist nirgends
//! hartcodiert. Reihenfolge: `TextConfig::font_path`, dann `THOUGHTLOOM_FONT`, dann
//! die Kandidatensuche. Jeder Kandidat wird geparst **und** geprueft (ASCII,
//! deutsche Umlaute, echtes Rasterisieren von `Ä`) — eine Schrift, die das nicht
//! kann, wird uebersprungen. Findet sich keine, bricht
//! [`TextRenderer::new`] mit [`TextInitError::NoFont`] ab: lieber ein klarer
//! Init-Fehler als leerer Schein-Text.
//!
//! # Integrations-API (Anschluss an den Renderer)
//!
//! 1. Beim Aufbau (einmal): `let text = TextRenderer::new()?;`
//!    Fehler nicht verschlucken, sondern wie andere Init-Fehler melden.
//! 2. GPU-Atlas: `let texture = text.create_atlas_texture(&device);` Format
//!    [`ATLAS_FORMAT`] (`R8Unorm`). Dazu ein Sampler
//!    (`ClampToEdge`, `Linear`, kein Mipmapping) und ein Bind-Group-Layout mit
//!    `texture_2d<f32>` + `sampler` (siehe [`TEXT_QUAD_WGSL`], Gruppe 1).
//! 3. Pro Frame, **nach** dem Rechteck-Pass: die sichtbaren Nodes als
//!    [`TextItem`] uebergeben (Rects aus `Scene::visible`/`CanvasNode::rect`,
//!    Text aus `Node::content`, Rolle aus `Node::role`; Reihenfolge der
//!    [`cull::visible_ranks`](crate::cull::visible_ranks) beibehalten):
//!    `let quads = text.build(items, scene.camera.zoom, renderer.is_srgb());`
//!    Die Raenge indizieren die Einfuegereihenfolge von `Scene::instances`; beim
//!    Pfad `Scene::from_canvas_view` ist das genau `CanvasView::nodes`, also
//!    `view.nodes.iter().enumerate().filter(|(i, _)| ranks.contains(i))` bzw.
//!    direkt `TextItem::from_canvas_node(node)`.
//! 4. Atlas hochladen: `text.upload_atlas(&queue, &texture);` (nur der
//!    geaenderte Bereich, `None` wenn nichts neu ist).
//! 5. Quads in einen Instanzbuffer schreiben und mit
//!    [`TEXT_INSTANCE_LAYOUT`] als `VertexBufferLayout` (step `Instance`) und
//!    `draw(0..`[`TEXT_QUADS_PER_INSTANCE`]`, 0..quads.len())` zeichnen.
//!    Der Vertexshader wendet **dieselbe** Kamera an wie der Rechteck-Pass
//!    (Uniform `Globals`: `center`, `zoom`, `viewport` — dasselbe 32-Byte-Layout
//!    wie `shader.wgsl`, Gruppe 0/Bindung 0); `TextInstance::min`/`size` sind
//!    bereits Szenenkoordinaten.
//! 6. Fragment: `let cov = textureSample(atlas, samp, uv).r;` und
//!    `vec4(color.rgb, color.a * cov)` zurueckgeben, Blend
//!    `SrcAlpha`/`OneMinusSrcAlpha`. Die Farbe liegt fertig im Zielfarbraum vor
//!    (linear bei sRGB-Surface), weil `build(.., target_is_srgb)` sie wandelt.
//!
//! LOD: unter [`TEXT_MIN_ZOOM`] liefert [`TextRenderer::build`] eine leere
//! Quad-Liste (`TextStats::suppressed`); zusaetzlich begrenzen
//! `max_glyphs_per_frame`, `max_chars_per_node` und `max_lines_per_node` die
//! Arbeit pro Frame.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use ab_glyph::{point, Font, FontVec, GlyphId, PxScale, PxScaleFont, ScaleFont};
use thoughtloom_core::{CanvasNode, Rect, Role};

use crate::color::{self, Rgb};

// --------------------------------------------------------------- Konstanten

/// Unter diesem Zoom wird **kein** Text gezeichnet. Entspricht
/// `render.lod_silhouette` (0.50): darunter bleibt nur Silhouette
/// (Farbe/Rahmen).
pub const TEXT_MIN_ZOOM: f64 = 0.50;

/// Schriftgroesse der Zettel in Punkt.
pub const BASE_PT: f32 = 14.0;
/// Schriftgroesse der Rolle `code` in Punkt.
pub const CODE_PT: f32 = 13.0;
/// Punkte -> Geraetepixel bei 96 dpi.
pub const PT_TO_PX: f32 = 96.0 / 72.0;
/// Zeilenabstand: 1.3.
pub const LINE_SPACING: f32 = 1.3;
/// Linker Textrand im Node (`_StaticLabel.setPos(8.0, 14.0)`).
pub const PAD_X: f32 = 8.0;
/// Oberer Textrand im Node (unter dem Rollen-Balken).
pub const PAD_TOP: f32 = 14.0;
/// Unterer Textrand; die Textbreite ist `rect.w - 2 * PAD_X`.
pub const PAD_BOTTOM: f32 = 8.0;

/// Harte Obergrenze an Zeichen, die pro Node gelayoutet werden. Der Rest wird
/// abgeschnitten (mit Auslassungspunkten markiert).
pub const MAX_TEXT_CHARS_PER_NODE: usize = 1024;
/// Harte Obergrenze an Zeilen pro Node — **und** Zeilenbudget der
/// Hoehenmessung: 50 Zeilen sind bei 14 pt/1.3 genau der Anzeige-Deckel
/// [`NODE_H_MAX`] (verdoppelt von 25 Zeilen ~780px).
/// Der Textpass darf eine Node also bis zu ihrer vollen Hoehe fuellen; die
/// Arbeit pro Frame begrenzt weiterhin `max_glyphs_per_frame`.
pub const MAX_LINES_PER_NODE: usize = 50;
/// Untergrenze der Zettelhoee in Weltpixeln.
pub const NODE_H_MIN: f32 = 84.0;
/// Anzeige-Deckel der Zettelhoee in Weltpixeln: die Hoehe waechst mit dem
/// umbrochenen Text, die Breite bleibt fest.
pub const NODE_H_MAX: f32 = 1560.0;
/// Rundungstoleranz der Zeilenrechnung ([`TextConfig::max_lines_for_height`]):
/// eine Box, die genau aus `n` Zeilen plus Raendern besteht, behaelt auch
/// `n` Zeilen. Ohne die Toleranz unterschlaegt die Fliesskomma-Division
/// gelegentlich die letzte Zeile — Text und Zettelhoehe liefen auseinander.
pub const LINE_FIT_EPS: f32 = 0.5;
/// Obergrenze an Glyph-Quads pro Frame (Notbremse fuer CPU/Akku).
pub const MAX_GLYPHS_PER_FRAME: usize = 24_000;
/// Kantenlaenge des Glyph-Atlas in Texeln (R8 = 4 MiB).
pub const ATLAS_SIZE: u32 = 2048;
/// Transparenter Rand zwischen zwei Atlas-Eintraegen (gegen Filter-Bleeding).
pub const GLYPH_PAD: u32 = 1;
/// Rasterisiert Glyphen mit zweifacher Bildschirmaufloesung und verkleinert
/// sie beim Quad wieder. Das bewahrt Konturen bei kleinen 14-pt-Zetteln.
pub const RASTER_OVERSAMPLE: f32 = 2.0;
/// Kleinste/groesste Rastergroesse eines Glyphen in Pixeln.
pub const MIN_RASTER_PX: f32 = 8.0;
pub const MAX_RASTER_PX: f32 = 96.0;
/// Nodes, die auf dem Schirm schmaler/flacher sind, bekommen keinen Text.
pub const MIN_NODE_PX: f32 = 24.0;
/// Obergrenze der Layout-Caches (wird ueberschritten -> einmal leeren).
pub const MAX_CACHED_LAYOUTS: usize = 4096;

/// Atlasformat: ein Kanal, Deckung 0..255. Kein sRGB (Deckung ist linear).
pub const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Sechs Vertices (zwei Dreiecke) pro Textinstanz.
pub const TEXT_QUADS_PER_INSTANCE: u32 = 6;

/// Umgebungsvariablen fuer eine explizite Schrift.
pub const ENV_FONT: &str = "THOUGHTLOOM_FONT";
pub const ENV_FONT_MONO: &str = "THOUGHTLOOM_FONT_MONO";

/// Kandidatenfamilien fuer Zetteltext (die erste zuerst, dann verbreitete
/// freie Sans-Schriften). Namen werden auf Buchstaben/Ziffern normalisiert.
pub const SANS_FAMILIES: &[&str] = &[
    "Lexend",
    "DejaVu Sans",
    "Noto Sans",
    "Liberation Sans",
    "Cantarell",
    "Adwaita Sans",
    "Open Sans",
    "Ubuntu",
    "FreeSans",
    "Carlito",
    "Droid Sans",
    "Vazirmatn",
    "Comfortaa",
    "Sans",
];

/// Kandidatenfamilien fuer die Rolle `code` (zuerst JetBrains Mono).
pub const MONO_FAMILIES: &[&str] = &[
    "JetBrains Mono",
    "DejaVu Sans Mono",
    "Adwaita Mono",
    "Liberation Mono",
    "Noto Sans Mono",
    "Source Code Pro",
    "FreeMono",
    "Mono",
];

/// Referenz-Shader des separaten Instanz-Quad-Passes (optional).
///
/// Gruppe 0/Bindung 0 ist das **bestehende** `Globals`-Uniform aus
/// `shader.wgsl` (32 Byte); Gruppe 1 ist der Textatlas. Wird der Pass mit
/// [`TEXT_INSTANCE_LAYOUT`] verdrahtet, sind die Attribute deckungsgleich.
pub const TEXT_QUAD_WGSL: &str = r#"
// Instanzierte Text-Quads: ein Draw-Call, sechs Vertices pro Glyphe.
// Benutzt dasselbe Kamera-Uniform wie der Rechteck-Pass (shader.wgsl).

struct Globals {
    center: vec2<f32>,
    zoom: f32,
    framed: f32,
    viewport: vec2<f32>,
    pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var atlas_tex: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct TextIn {
    @location(0) min: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_min: vec2<f32>,
    @location(3) uv_size: vec2<f32>,
    @location(4) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_text(@builtin(vertex_index) vid: u32, inst: TextIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];
    let world = inst.min + corner * inst.size;
    let screen = (world - globals.center) * globals.zoom + globals.viewport * 0.5;
    let ndc = vec2<f32>(
        screen.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - screen.y / globals.viewport.y * 2.0,
    );
    var out: VsOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = inst.uv_min + corner * inst.uv_size;
    out.color = inst.color;
    return out;
}

@fragment
fn fs_text(in: VsOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(atlas_tex, atlas_sampler, in.uv).r;
    return vec4<f32>(in.color.rgb, in.color.a * coverage);
}
"#;

// ------------------------------------------------------------------ Fehler

/// Warum die Textpipeline nicht aufgebaut werden konnte.
#[derive(Debug)]
pub enum TextInitError {
    /// Keine der durchsuchten Systemschriften war verwendbar.
    NoFont {
        /// Durchsuchte Verzeichnisse.
        searched: Vec<PathBuf>,
        /// Gepruefte Kandidaten mit Grund (hoechstens ein paar).
        attempts: Vec<String>,
    },
    /// Datei existiert, ist aber keine verwendbare Schrift.
    FontUnusable { path: PathBuf, detail: String },
    /// Datei nicht lesbar.
    FontUnreadable { path: PathBuf, source: std::io::Error },
}

impl fmt::Display for TextInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextInitError::NoFont { searched, attempts } => {
                write!(
                    f,
                    "keine verwendbare Systemschrift gefunden (durchsucht: ",
                )?;
                if searched.is_empty() {
                    write!(f, "keine Schriftverzeichnisse vorhanden")?;
                } else {
                    for (i, dir) in searched.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{}", dir.display())?;
                    }
                }
                write!(f, ")")?;
                if !attempts.is_empty() {
                    write!(f, "; geprueft: {}", attempts.join(" | "))?;
                }
                write!(f, " — Schrift per {ENV_FONT}=<pfad> vorgeben")
            }
            TextInitError::FontUnusable { path, detail } => write!(
                f,
                "Schrift {} ist nicht verwendbar: {detail}",
                path.display()
            ),
            TextInitError::FontUnreadable { path, source } => {
                write!(f, "Schrift {} nicht lesbar: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for TextInitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TextInitError::FontUnreadable { source, .. } => Some(source),
            _ => None,
        }
    }
}

// --------------------------------------------------------- Schriftauswahl

/// Verzeichnisse mit Systemschriften (XDG zuerst, dann Distributionen).
///
/// Nicht vorhandene Verzeichnisse fallen weg; es wird nichts erfunden.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
        push_dir(&mut dirs, PathBuf::from(data).join("fonts"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        push_dir(&mut dirs, home.join(".local/share/fonts"));
        push_dir(&mut dirs, home.join(".fonts"));
    }
    for dir in [
        "/usr/local/share/fonts",
        "/usr/share/fonts",
        "/usr/share/fonts/truetype",
        "/usr/share/fonts/opentype",
        "/Library/Fonts",
        "/System/Library/Fonts",
        "C:\\Windows\\Fonts",
    ] {
        push_dir(&mut dirs, PathBuf::from(dir));
    }
    dirs
}

fn push_dir(dirs: &mut Vec<PathBuf>, dir: PathBuf) {
    if dir.is_dir() && !dirs.contains(&dir) {
        dirs.push(dir);
    }
}

/// Obergrenzen der Kandidatensuche: die Suche bleibt ein einmaliger,
/// begrenzter Verzeichnislauf.
const MAX_FONT_DIR_DEPTH: usize = 3;
const MAX_FONT_FILES: usize = 8192;
const MAX_PROBE_ATTEMPTS: usize = 32;

/// Eine geladene Schrift samt Herkunft.
pub struct LoadedFace {
    pub path: PathBuf,
    pub font: FontVec,
}

/// Laedt genau diese Datei (explizit vorgegeben: Fehler ist ein Fehler).
pub fn load_face_file(path: &Path) -> Result<LoadedFace, TextInitError> {
    let bytes = fs::read(path).map_err(|source| TextInitError::FontUnreadable {
        path: path.to_path_buf(),
        source,
    })?;
    let font = FontVec::try_from_vec(bytes).map_err(|_| TextInitError::FontUnusable {
        path: path.to_path_buf(),
        detail: "keine gueltige TrueType/OpenType-Datei".to_string(),
    })?;
    probe_font(&font).map_err(|detail| TextInitError::FontUnusable {
        path: path.to_path_buf(),
        detail,
    })?;
    Ok(LoadedFace {
        path: path.to_path_buf(),
        font,
    })
}

/// Sucht die beste lokal vorhandene Schrift aus `families`.
///
/// Sortierschluessel: Familienrang, Stilstrafe, Namenslaenge, Pfad — das
/// Ergebnis ist damit deterministisch. Jeder Kandidat wird geladen und
/// geprueft; unbrauchbare werden uebersprungen.
pub fn discover_face(families: &[&str]) -> Result<LoadedFace, TextInitError> {
    let searched = font_dirs();
    let mut files: Vec<PathBuf> = Vec::new();
    for dir in &searched {
        collect_font_files(dir, &mut files, 0);
    }

    let mut scored: Vec<(usize, u32, usize, PathBuf)> = Vec::new();
    for path in &files {
        if let Some((rank, penalty)) = candidate_score(path, families) {
            let stem_len = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.len())
                .unwrap_or(usize::MAX);
            scored.push((rank, penalty, stem_len, path.clone()));
        }
    }
    scored.sort();

    let mut attempts: Vec<String> = Vec::new();
    for (_, _, _, path) in scored.iter().take(MAX_PROBE_ATTEMPTS) {
        match load_face_file(path) {
            Ok(face) => return Ok(face),
            Err(err) => {
                let reason = match err {
                    TextInitError::FontUnusable { detail, .. } => detail,
                    TextInitError::FontUnreadable { .. } => "nicht lesbar".to_string(),
                    TextInitError::NoFont { .. } => "keine Schrift".to_string(),
                };
                attempts.push(format!("{} ({reason})", path.display()));
            }
        }
    }

    Err(TextInitError::NoFont { searched, attempts })
}

fn collect_font_files(root: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_FONT_DIR_DEPTH || out.len() >= MAX_FONT_FILES {
        return;
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_FONT_FILES {
            return;
        }
        if path.is_dir() {
            collect_font_files(&path, out, depth + 1);
        } else if is_font_file(&path) {
            out.push(path);
        }
    }
}

fn is_font_file(path: &Path) -> bool {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => matches!(
            ext.to_ascii_lowercase().as_str(),
            "ttf" | "otf" | "ttc" | "otc"
        ),
        None => false,
    }
}

/// Familienrang und Stilstrafe einer Datei; `None`, wenn die Familie nicht passt.
fn candidate_score(path: &Path, families: &[&str]) -> Option<(usize, u32)> {
    let stem = path.file_stem()?.to_str()?;
    let normalized = normalize_name(stem);
    let rank = families.iter().position(|family| {
        let want = normalize_name(family);
        !want.is_empty() && normalized.starts_with(&want)
    })?;
    Some((rank, style_penalty(&normalized)))
}

/// Familienname auf Buchstaben/Ziffern reduzieren: "DejaVu Sans" == "DejaVuSans".
fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Stilstrafe: Regular zuerst, dann alles Gemischte/Kursive/Fette/Sonderbare.
fn style_penalty(normalized: &str) -> u32 {
    const BAD: [&str; 12] = [
        "italic",
        "oblique",
        "bold",
        "light",
        "thin",
        "black",
        "medium",
        "condensed",
        "narrow",
        "heavy",
        "variable",
        "wght",
    ];
    let mut penalty = 0u32;
    for bad in BAD {
        if normalized.contains(bad) {
            penalty += 10;
        }
    }
    if normalized.contains("mono") {
        // Ein Mono-Schnitt ist fuer Zetteltext die zweite Wahl.
        penalty += 30;
    }
    for special in ["emoji", "symbol", "math", "cjk", "barcode"] {
        if normalized.contains(special) {
            penalty += 40;
        }
    }
    if normalized.contains("regular") {
        penalty = penalty.saturating_sub(8);
    }
    penalty
}

/// Prueft, ob die Schrift wirklich Text fuer deutsche Inhalte liefert.
///
/// Verlangt wird: Grundalphabet, Ziffern und die deutschen Umlaute/`ß` in der
/// Zeichentabelle **und** ein tatsaechlich rasterisierbarer Umriss fuer `Ä`
/// (reine Bitmap-/Symbolschriften fallen damit heraus).
pub fn probe_font(font: &FontVec) -> Result<(), String> {
    const REQUIRED: [char; 14] = [
        'A', 'a', 'z', '0', '9', '.', ',', '-', 'Ä', 'ä', 'Ö', 'ö', 'Ü', 'ü',
    ];
    for ch in REQUIRED {
        if font.glyph_id(ch).0 == 0 {
            return Err(format!("kein Glyph fuer '{ch}'"));
        }
    }
    if font.glyph_id('ß').0 == 0 {
        return Err("kein Glyph fuer 'ß'".to_string());
    }
    let scaled = font.as_scaled(PxScale::from(24.0));
    let glyph = font.glyph_id('Ä').with_scale(24.0);
    match scaled.outline_glyph(glyph) {
        Some(outlined) => {
            let bounds = outlined.px_bounds();
            if bounds.width() < 1.0 || bounds.height() < 1.0 {
                Err("Glyph 'Ä' hat leere Ausdehnung".to_string())
            } else {
                Ok(())
            }
        }
        None => Err("Glyph 'Ä' laesst sich nicht rasterisieren".to_string()),
    }
}

// ------------------------------------------------------------------- Atlas

/// Rechteck im Atlas (Texelkoordinaten, linke obere Ecke).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl AtlasRect {
    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// Kleinste beide Rechtecke umfassende Huelle.
    pub fn union(self, other: AtlasRect) -> AtlasRect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let max_x = (self.x + self.w).max(other.x + other.w);
        let max_y = (self.y + self.h).max(other.y + other.h);
        AtlasRect {
            x,
            y,
            w: max_x - x,
            h: max_y - y,
        }
    }
}

/// CPU-seitiger Glyph-Atlas: ein Kanal Deckung (0..255).
///
/// Regal-Packer (shelf packing): Glyphen wachsen zeilenweise nach rechts, bei
/// Platzmangel beginnt eine neue Zeile. Zwischen zwei Eintraegen bleibt
/// [`GLYPH_PAD`] Texel frei, damit bilineares Filtern keine Nachbarn zieht.
/// Die Pixel bleiben bis [`GlyphAtlas::take_dirty`] liegen; hochgeladen wird
/// nur der geaenderte Bereich.
pub struct GlyphAtlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    pen_x: u32,
    pen_y: u32,
    row_h: u32,
    dirty: Option<AtlasRect>,
}

impl GlyphAtlas {
    /// Leerer Atlas mit den angegebenen Massen (in Texeln).
    pub fn new(width: u32, height: u32) -> GlyphAtlas {
        let width = width.max(1);
        let height = height.max(1);
        GlyphAtlas {
            width,
            height,
            pixels: vec![0; (width as usize) * (height as usize)],
            pen_x: 0,
            pen_y: 0,
            row_h: 0,
            dirty: None,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Reserviert Platz fuer eine `w x h`-Glyphe. `None` heisst: Atlas voll.
    ///
    /// Der reservierte Bereich **und** sein Rand werden genullt, damit
    /// Filterabtastung am Glyphenrand keine undefinierten Texel erwischt.
    pub fn allocate(&mut self, w: u32, h: u32) -> Option<AtlasRect> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        if self.pen_x + w > self.width {
            self.pen_x = 0;
            self.pen_y += self.row_h + if self.row_h > 0 { GLYPH_PAD } else { 0 };
            self.row_h = 0;
        }
        if self.pen_y + h > self.height {
            return None;
        }
        let rect = AtlasRect {
            x: self.pen_x,
            y: self.pen_y,
            w,
            h,
        };
        self.pen_x += w + GLYPH_PAD;
        self.row_h = self.row_h.max(h);
        self.clear_region(rect);
        Some(rect)
    }

    /// Schreibt `w * h` Deckungswerte in ein reserviertes Rechteck.
    ///
    /// `false`, wenn das Rechteck ausserhalb liegt oder zu wenig Daten kommen.
    pub fn store(&mut self, rect: AtlasRect, coverage: &[u8]) -> bool {
        if rect.is_empty() || rect.x + rect.w > self.width || rect.y + rect.h > self.height {
            return false;
        }
        let needed = (rect.w as usize) * (rect.h as usize);
        if coverage.len() < needed {
            return false;
        }
        for row in 0..rect.h {
            let src = (row as usize) * (rect.w as usize);
            let dst = ((rect.y + row) as usize) * (self.width as usize) + rect.x as usize;
            self.pixels[dst..dst + rect.w as usize]
                .copy_from_slice(&coverage[src..src + rect.w as usize]);
        }
        self.mark_dirty(rect);
        true
    }

    /// Kopiert ein Rechteck in einen dicht gepackten Puffer (fuer `write_texture`).
    pub fn region(&self, rect: AtlasRect) -> Vec<u8> {
        let mut out = Vec::with_capacity((rect.w as usize) * (rect.h as usize));
        if rect.is_empty() || rect.x + rect.w > self.width || rect.y + rect.h > self.height {
            return out;
        }
        for row in 0..rect.h {
            let start = ((rect.y + row) as usize) * (self.width as usize) + rect.x as usize;
            out.extend_from_slice(&self.pixels[start..start + rect.w as usize]);
        }
        out
    }

    /// Bereich seit dem letzten Upload; loescht die Markierung.
    pub fn take_dirty(&mut self) -> Option<AtlasRect> {
        self.dirty.take()
    }

    /// Kompletter Neuanfang (Packer, Pixel, Markierung).
    ///
    /// Der Aufrufer muss danach seinen Glyphen-Cache verwerfen — die alten
    /// UV-Rechtecke zeigen ins Leere.
    pub fn reset(&mut self) {
        self.pixels.fill(0);
        self.pen_x = 0;
        self.pen_y = 0;
        self.row_h = 0;
        self.dirty = Some(AtlasRect {
            x: 0,
            y: 0,
            w: self.width,
            h: self.height,
        });
    }

    fn clear_region(&mut self, rect: AtlasRect) {
        let x0 = rect.x;
        let y0 = rect.y;
        let x1 = (rect.x + rect.w + GLYPH_PAD).min(self.width);
        let y1 = (rect.y + rect.h + GLYPH_PAD).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            let start = (y as usize) * (self.width as usize) + x0 as usize;
            let end = (y as usize) * (self.width as usize) + x1 as usize;
            self.pixels[start..end].fill(0);
        }
        self.mark_dirty(AtlasRect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        });
    }

    fn mark_dirty(&mut self, rect: AtlasRect) {
        self.dirty = Some(match self.dirty {
            Some(current) => current.union(rect),
            None => rect,
        });
    }
}

// ------------------------------------------------------------------ Layout

/// Umbruchverhalten: an Wortgrenzen, ueberlange Woerter auch mitten im Wort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapMode {
    /// Erst an Wortgrenzen, ueberlange Woerter auch mitten im Wort.
    WordBoundaryOrAnywhere,
}

/// Ein platzierter Glyph im Layout (Weltkoordinaten, Ursprung = Textanfang).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaidGlyph {
    /// Zeichen (fuer die spaetere Rasterisierung).
    pub ch: char,
    /// Stiftposition relativ zum Textursprung.
    pub x: f32,
    /// Vorschub in Weltkoordinaten.
    pub advance: f32,
}

/// Eine Zeile des Layouts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLine {
    pub glyphs: Vec<LaidGlyph>,
    /// Breite der Zeile in Weltkoordinaten.
    pub width: f32,
    /// Grundlinie relativ zum Textursprung.
    pub baseline: f32,
}

/// Fertiges Layout eines Node-Texts in Weltkoordinaten.
///
/// Unabhaengig vom Zoom (das Layout liegt in Szenenkoordinaten, nur die
/// Rasterisierung haengt am Zoom) — Pan und Zoom brechen den Text also nicht neu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLayout {
    pub lines: Vec<TextLine>,
    /// Breite der breitesten Zeile.
    pub width: f32,
    /// Gesamthoehe (Zeilen * Zeilenhoehe).
    pub height: f32,
    /// Zahl der einbezogenen Zeichen.
    pub chars: usize,
    /// `true`, wenn Zeichen oder Zeilen abgeschnitten wurden.
    pub truncated: bool,
}

// ---------------------------------------------------------- Textinstanzen

/// Eine sichtbare Node als Textquelle.
///
/// `rect` ist die Box des Nodes in Szenenkoordinaten (z.B.
/// `thoughtloom_core::CanvasNode::rect`), `text` der Inhalt (`Node::content`).
/// `alpha` senkt die Glyphendeckkraft (Kartei-Fokus: gedimmte Zettel
/// zeigen Text mit ~25 %) — `1.0` ist unveraenderter Text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextItem<'a> {
    pub rect: Rect,
    pub text: &'a str,
    pub role: Role,
    /// Glyphendeckkraft 0..1 (`1.0` = voll; Kartei-Dimmen ~0.25).
    pub alpha: f32,
}

impl<'a> TextItem<'a> {
    pub fn new(rect: Rect, text: &'a str, role: Role) -> TextItem<'a> {
        TextItem {
            rect,
            text,
            role,
            alpha: 1.0,
        }
    }

    /// Aus der Store-Projektion: `None` fuer Bilder und leeren Text.
    pub fn from_canvas_node(node: &'a CanvasNode) -> Option<TextItem<'a>> {
        if node.node.kind.is_image() {
            return None;
        }
        if node.node.content.trim().is_empty() {
            return None;
        }
        Some(TextItem {
            rect: node.rect,
            text: node.node.content.as_str(),
            role: node.node.role,
            alpha: 1.0,
        })
    }
}

/// Eine Glyph-Instanz fuer den separaten Text-Quad-Pass.
///
/// Layout muss zu [`TEXT_QUAD_WGSL`] passen; `repr(C)` plus reine `f32`-Felder
/// heisst 48 Byte ohne implizite Polsterung.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TextInstance {
    /// Linke obere Ecke in Szenenkoordinaten.
    pub min: [f32; 2],
    /// Ausdehnung in Szenenkoordinaten.
    pub size: [f32; 2],
    /// Linke obere Ecke im Atlas (0..1).
    pub uv_min: [f32; 2],
    /// Ausdehnung im Atlas (0..1).
    pub uv_size: [f32; 2],
    /// Textfarbe im Zielfarbraum (linear bei sRGB-Ziel).
    pub color: [f32; 4],
}

/// Vertexattribute des Text-Instanzbuffers.
pub static TEXT_INSTANCE_ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x2, // min
    1 => Float32x2, // size
    2 => Float32x2, // uv_min
    3 => Float32x2, // uv_size
    4 => Float32x4, // color
];

/// Groesse einer Textinstanz in Bytes.
pub const TEXT_INSTANCE_STRIDE: wgpu::BufferAddress =
    std::mem::size_of::<TextInstance>() as wgpu::BufferAddress;

/// Fertiges Vertexbuffer-Layout (step `Instance`) fuer den Text-Quad-Pass.
pub const TEXT_INSTANCE_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: TEXT_INSTANCE_STRIDE,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &TEXT_INSTANCE_ATTRS,
};

/// Textfarbe einer Rolle: `code` in Aqua, sonst fg0.
pub fn text_color(role: Role) -> Rgb {
    if role == Role::Code {
        color::AQUA
    } else {
        color::FG0
    }
}

// ------------------------------------------------------------------ Config

/// Alle Stellschrauben der Textpipeline.
#[derive(Clone, Debug)]
pub struct TextConfig {
    /// Explizite Schriftdatei; `None` = Systemschrift suchen.
    pub font_path: Option<PathBuf>,
    /// Explizite Monospace-Datei; `None` = suchen (oder Regel-Schrift nutzen).
    pub mono_font_path: Option<PathBuf>,
    /// Schriftgroesse der Zettel in Punkt.
    pub base_pt: f32,
    /// Schriftgroesse der Rolle `code` in Punkt.
    pub code_pt: f32,
    /// Punkte -> Geraetepixel.
    pub pt_to_px: f32,
    /// Zeilenabstand als Vielfaches der Schrifthoehe.
    pub line_spacing: f32,
    /// Linker/rechter Textrand im Node (Weltkoordinaten).
    pub pad_x: f32,
    /// Oberer Textrand im Node.
    pub pad_top: f32,
    /// Unterer Textrand im Node.
    pub pad_bottom: f32,
    /// Unter diesem Zoom wird kein Text gebaut (LOD).
    pub min_zoom: f64,
    /// Maximale Zeichen pro Node (Rest wird abgeschnitten).
    pub max_chars_per_node: usize,
    /// Maximale Zeilen pro Node.
    pub max_lines_per_node: usize,
    /// Notbremse: hoechstens so viele Glyph-Quads pro Frame.
    pub max_glyphs_per_frame: usize,
    /// Kantenlaenge des Atlas in Texeln.
    pub atlas_size: u32,
    /// Kleinste/groesste Rastergroesse in Pixeln.
    pub min_raster_px: f32,
    pub max_raster_px: f32,
    /// Obergrenzen der Caches.
    pub max_cached_glyphs: usize,
    pub max_cached_layouts: usize,
}

impl Default for TextConfig {
    fn default() -> TextConfig {
        TextConfig {
            font_path: None,
            mono_font_path: None,
            base_pt: BASE_PT,
            code_pt: CODE_PT,
            pt_to_px: PT_TO_PX,
            line_spacing: LINE_SPACING,
            pad_x: PAD_X,
            pad_top: PAD_TOP,
            pad_bottom: PAD_BOTTOM,
            min_zoom: TEXT_MIN_ZOOM,
            max_chars_per_node: MAX_TEXT_CHARS_PER_NODE,
            max_lines_per_node: MAX_LINES_PER_NODE,
            max_glyphs_per_frame: MAX_GLYPHS_PER_FRAME,
            atlas_size: ATLAS_SIZE,
            min_raster_px: MIN_RASTER_PX,
            max_raster_px: MAX_RASTER_PX,
            max_cached_glyphs: 8192,
            max_cached_layouts: MAX_CACHED_LAYOUTS,
        }
    }
}

impl TextConfig {
    /// Schriftgroesse einer Rolle in Pixeln bei Zoom 1.0.
    pub fn nominal_px(&self, role: Role) -> f32 {
        let pt = if role == Role::Code {
            self.code_pt
        } else {
            self.base_pt
        };
        (pt * self.pt_to_px).max(1.0)
    }

    /// Zeilenhoehe einer Rolle in Weltkoordinaten.
    fn line_height(&self, fonts: &FontSet, role: Role) -> f32 {
        let nominal = self.nominal_px(role);
        fonts
            .face(role)
            .as_scaled(PxScale::from(nominal))
            .height()
            * self.line_spacing
    }

    /// Zeilen, die in eine Nodebox passen (mindestens eine).
    ///
    /// Mit einer halben Weltpixel Toleranz: eine Box, die genau
    /// `layout.height + pad_top + pad_bottom` hoch ist, muss **alle** ihre
    /// Zeilen behalten. Ohne die Toleranz unterschlaegt die Fliesskomma-
    /// Division gelegentlich die letzte Zeile (`n * line_h / line_h < n`) und
    /// der Textpass schnitte sie ab — Text und Zettel wuerden auseinander-
    /// laufen. Eine halbe Einheit kann nie eine zusaetzliche Zeile erfinden
    /// (Zeilenhoehe >= ~25 Weltpixel).
    pub fn max_lines_for_height(&self, line_h: f32, height: f32) -> usize {
        let available = height - self.pad_top - self.pad_bottom + LINE_FIT_EPS;
        let lines = (available / line_h.max(1.0)).floor();
        if !lines.is_finite() || lines < 1.0 {
            1
        } else {
            (lines as usize).clamp(1, self.max_lines_per_node.max(1))
        }
    }
}

/// Was der letzte [`TextRenderer::build`]-Lauf getan hat.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextStats {
    /// Betrachtete Nodes (alle uebergebenen Items).
    pub nodes: usize,
    /// Nodes, die tatsaechlich Text beigesteuert haben.
    pub nodes_with_text: usize,
    /// Ausgegebene Glyph-Quads.
    pub quads: usize,
    /// Glyphen im Layout (inkl. derer ohne Umriss).
    pub glyphs_laid_out: usize,
    /// Nodes, deren Text abgeschnitten wurde.
    pub truncated_nodes: usize,
    /// Nodes, die zu klein auf dem Schirm waren.
    pub skipped_small: usize,
    /// Nodes, die das Frame-Budget ueberschritten haben.
    pub skipped_budget: usize,
    /// Zoom lag unter der Textschwelle: es wurde gar nichts gebaut.
    pub suppressed: bool,
    /// Der Atlas war voll (Bau abgebrochen).
    pub atlas_full: bool,
}

// -------------------------------------------------------------- Renderer

/// Die Textpipeline: Schrift, Atlas, Glyph-Cache, Layout-Cache, Quads.
///
/// Sie haelt bewusst keinen GPU-Zustand (Texture, Pipeline, Bind-Group bleiben
/// beim Renderer) — nur CPU-Daten, die der Parent hochlaedt und zeichnet.
pub struct TextRenderer {
    fonts: FontSet,
    atlas: GlyphAtlas,
    glyphs: HashMap<GlyphKey, CachedGlyph>,
    layouts: HashMap<LayoutKey, LayoutEntry>,
    instances: Vec<TextInstance>,
    config: TextConfig,
    stats: TextStats,
}

impl TextRenderer {
    /// Baut die Pipeline mit Systemschrift. Klarer Fehler, wenn keine da ist.
    pub fn new() -> Result<TextRenderer, TextInitError> {
        TextRenderer::from_config(TextConfig::default())
    }

    /// Baut die Pipeline mit expliziter Konfiguration.
    pub fn from_config(config: TextConfig) -> Result<TextRenderer, TextInitError> {
        let fonts = FontSet::load(&config)?;
        let atlas = GlyphAtlas::new(config.atlas_size, config.atlas_size);
        Ok(TextRenderer {
            fonts,
            atlas,
            glyphs: HashMap::new(),
            layouts: HashMap::new(),
            instances: Vec::new(),
            config,
            stats: TextStats::default(),
        })
    }

    pub fn stats(&self) -> TextStats {
        self.stats
    }

    /// Welche Schrift geladen wurde (fuer Startmeldung/Titel).
    pub fn font_label(&self) -> String {
        self.fonts.label()
    }

    /// Erzeugt die Atlas-Textur (`R8Unorm`, `TEXTURE_BINDING | COPY_DST`).
    ///
    /// Danach einmal [`TextRenderer::upload_atlas`] rufen; die Textur ist vorher
    /// undefiniert, wird aber nur in hochgeladenen Bereichen abgetastet.
    pub fn create_atlas_texture(&self, device: &wgpu::Device) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("thoughtloom-text-atlas"),
            size: wgpu::Extent3d {
                width: self.atlas.width(),
                height: self.atlas.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ATLAS_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// Laedt den geaenderten Atlasbereich hoch. `None` = nichts Neues.
    ///
    /// Der Sampler dazu: `ClampToEdge`, `Linear`, ohne Mipmaps.
    pub fn upload_atlas(
        &mut self,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> Option<AtlasRect> {
        let rect = self.atlas.take_dirty()?;
        if rect.is_empty() {
            return None;
        }
        let region = self.atlas.region(rect);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &region,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(rect.w),
                rows_per_image: Some(rect.h),
            },
            wgpu::Extent3d {
                width: rect.w,
                height: rect.h,
                depth_or_array_layers: 1,
            },
        );
        Some(rect)
    }

    /// Baut die Glyph-Quads fuer die sichtbaren Nodes.
    ///
    /// `zoom` ist `scene.camera.zoom`; unter `config.min_zoom` bleibt die Liste
    /// leer (`TextStats::suppressed`). Die Rueckgabe ist in Zeichenreihenfolge
    /// der Items und innerhalb einer Node in Leseordnung — genau so, wie ein
    /// Alpha-Blend sie braucht.
    pub fn build<'a, I>(&mut self, items: I, zoom: f64, target_is_srgb: bool) -> &[TextInstance]
    where
        I: IntoIterator<Item = TextItem<'a>>,
    {
        self.instances.clear();
        self.stats = TextStats::default();

        if !zoom.is_finite() || zoom <= 0.0 || zoom < self.config.min_zoom {
            self.stats.suppressed = true;
            return &self.instances;
        }
        let zoom = zoom as f32;
        let inv_zoom = 1.0 / zoom;

        if self.layouts.len() > self.config.max_cached_layouts {
            self.layouts.clear();
        }

        let config = &self.config;
        let fonts = &self.fonts;

        'nodes: for item in items {
            self.stats.nodes += 1;
            let text = item.text;
            if text.trim().is_empty() {
                continue;
            }
            let screen_w = item.rect.w as f32 * zoom;
            let screen_h = item.rect.h as f32 * zoom;
            if screen_w < MIN_NODE_PX || screen_h < MIN_NODE_PX {
                self.stats.skipped_small += 1;
                continue;
            }
            let width = item.rect.w as f32 - 2.0 * config.pad_x;
            if width <= 1.0 {
                self.stats.skipped_small += 1;
                continue;
            }

            let nominal = config.nominal_px(item.role);
            let line_h = config.line_height(fonts, item.role);
            let max_lines = config.max_lines_for_height(line_h, item.rect.h as f32);

            let (hash, chars, bytes) = fnv1a_prefix(text, config.max_chars_per_node);
            let input_cut = !text[bytes as usize..].is_empty();
            let key = LayoutKey {
                hash,
                chars,
                bytes,
                width_q: quantize_width(width),
                max_lines: max_lines.min(u16::MAX as usize) as u16,
                face: fonts.face_id(item.role),
                px_bits: nominal.to_bits(),
                input_cut,
            };

            let entry = self.layouts.entry(key).or_insert_with(|| {
                let limited = limit_chars(text, config.max_chars_per_node);
                let layout = layout_text(
                    fonts, config, item.role, &limited, width, max_lines, input_cut,
                );
                LayoutEntry {
                    text: limited,
                    layout,
                }
            });
            let layout = &entry.layout;
            debug_assert_eq!(
                entry.text.chars().count() as u32,
                key.chars,
                "Layout-Cache-Schluessel kollidiert"
            );

            let face = fonts.face(item.role);
            let face_id = fonts.face_id(item.role);
            let fallback = fonts.fallback;
            let raster_px = quantize_px(
                nominal * zoom * RASTER_OVERSAMPLE,
                config.min_raster_px,
                config.max_raster_px,
            );
            let origin_x = (item.rect.x as f32 + config.pad_x) * zoom;
            let origin_y = (item.rect.y as f32 + config.pad_top) * zoom;
            let budget = config.max_glyphs_per_frame;
            let max_cached_glyphs = config.max_cached_glyphs;
            let mut color = text_color(item.role).to_target(target_is_srgb);
            // Kartei-Fokus: gedimmte Zettel zeigen Text in derselben
            // Restdeckkraft wie die Box (~25 %).
            color[3] *= item.alpha.clamp(0.0, 1.0);

            for line in &layout.lines {
                let baseline = origin_y + line.baseline * zoom;
                for glyph in &line.glyphs {
                    if self.instances.len() >= budget {
                        self.stats.skipped_budget += 1;
                        break 'nodes;
                    }
                    self.stats.glyphs_laid_out += 1;

                    let glyph_key = GlyphKey {
                        face: face_id,
                        ch: glyph.ch as u32,
                        px_bits: raster_px.to_bits(),
                    };
                    let mut cached = self.glyphs.get(&glyph_key).copied();
                    if cached.is_none() {
                        let mut fresh =
                            rasterize_glyph(face, &mut self.atlas, raster_px, glyph.ch, fallback);
                        if fresh.is_none() {
                            // Atlas voll: einmal leeren und erneut versuchen.
                            self.atlas.reset();
                            self.glyphs.clear();
                            fresh = rasterize_glyph(
                                face,
                                &mut self.atlas,
                                raster_px,
                                glyph.ch,
                                fallback,
                            );
                        }
                        match fresh {
                            Some(glyph_cache) => {
                                if self.glyphs.len() < max_cached_glyphs {
                                    self.glyphs.insert(glyph_key, glyph_cache);
                                }
                                cached = Some(glyph_cache);
                            }
                            None => {
                                self.stats.atlas_full = true;
                                break 'nodes;
                            }
                        }
                    }
                    let Some(cached) = cached else { continue };
                    if !cached.has_quad {
                        continue;
                    }

                    let min_x = origin_x + glyph.x * zoom + cached.offset_px[0];
                    let min_y = baseline + cached.offset_px[1];
                    self.instances.push(TextInstance {
                        min: [min_x * inv_zoom, min_y * inv_zoom],
                        size: [
                            cached.size_px[0] * inv_zoom,
                            cached.size_px[1] * inv_zoom,
                        ],
                        uv_min: cached.uv_min,
                        uv_size: cached.uv_size,
                        color,
                    });
                    self.stats.quads += 1;
                }
            }

            self.stats.nodes_with_text += 1;
            if layout.truncated {
                self.stats.truncated_nodes += 1;
            }
        }

        &self.instances
    }

    /// Layoutdaten ohne GPU: Weltkoordinaten, gecacht wie im Frame-Pfad.
    ///
    /// `max_width` und `max_lines` kommen aus der Nodebox (siehe
    /// [`TextConfig::max_lines_for_height`]). Die LOD-Schwelle wird hier
    /// bewusst **nicht** angewandt — das ist eine reine Layout-Abfrage.
    ///
    /// Nur fuer Tests: der Renderpfad baut Layouts in [`TextRenderer::build`],
    /// Hoehen liefert [`TextRenderer::height_for_content`].
    #[cfg(test)]
    pub fn layout_text(
        &mut self,
        text: &str,
        max_width: f32,
        max_lines: usize,
        role: Role,
    ) -> TextLayout {
        let max_lines = max_lines.max(1);
        if text.is_empty() || !max_width.is_finite() || max_width <= 1.0 {
            return TextLayout::default();
        }
        let config = &self.config;
        let fonts = &self.fonts;
        let nominal = config.nominal_px(role);
        let (hash, chars, bytes) = fnv1a_prefix(text, config.max_chars_per_node);
        let input_cut = !text[bytes as usize..].is_empty();
        let key = LayoutKey {
            hash,
            chars,
            bytes,
            width_q: quantize_width(max_width),
            max_lines: max_lines.min(u16::MAX as usize) as u16,
            face: fonts.face_id(role),
            px_bits: nominal.to_bits(),
            input_cut,
        };
        let entry = self.layouts.entry(key).or_insert_with(|| {
            let limited = limit_chars(text, config.max_chars_per_node);
            let layout = layout_text(
                fonts, config, role, &limited, max_width, max_lines, input_cut,
            );
            LayoutEntry {
                text: limited,
                layout,
            }
        });
        debug_assert_eq!(
            entry.text.chars().count() as u32,
            key.chars,
            "Layout-Cache-Schluessel kollidiert"
        );
        entry.layout.clone()
    }

    /// Content-abgeleitete Zettelhoee in Weltpixeln — die Regel
    /// `min(780, max(84, document_height + 16))`, hier aus dem **echten**
    /// Layout des Textpasses:
    /// `layout.height + pad_top + pad_bottom`, geklemmt auf
    /// [`NODE_H_MIN`]..[`NODE_H_MAX`].
    ///
    /// `node_width` ist die Zettelbreite (`Rect::w`); die Textbreite ist wie
    /// ueberall `node_width - 2 * pad_x`. Gemessen wird mit demselben Umbruch
    /// und demselben Zeilenbudget wie die Anzeige ([`MAX_LINES_PER_NODE`],
    /// also [`layout_text`]) — **kein** zweiter Wrap-Algorithmus. Leerer Text
    /// und unbrauchbare Breiten ergeben [`NODE_H_MIN`].
    ///
    /// Nur lesend (`&self`): die Messung ist eine Abfrage, sie veraendert
    /// weder Layout-Cache noch Atlas und schreibt nichts in den Store. Die
    /// Platzierung (`Placement.h`) bleibt unberuehrt — die Hoehe entsteht bei
    /// jedem Laden neu aus dem Inhalt.
    pub fn height_for_content(&self, text: &str, node_width: f32, role: Role) -> f32 {
        if text.trim().is_empty() {
            return NODE_H_MIN;
        }
        let width = node_width - 2.0 * self.config.pad_x;
        if !width.is_finite() || width <= 1.0 {
            return NODE_H_MIN;
        }
        let config = &self.config;
        let (_, _, bytes) = fnv1a_prefix(text, config.max_chars_per_node);
        let input_cut = !text[bytes as usize..].is_empty();
        let limited = limit_chars(text, config.max_chars_per_node);
        let layout = layout_text(
            &self.fonts,
            config,
            role,
            &limited,
            width,
            config.max_lines_per_node.max(1),
            input_cut,
        );
        (layout.height + config.pad_top + config.pad_bottom).clamp(NODE_H_MIN, NODE_H_MAX)
    }
}

// ------------------------------------------------------- interne Bausteine

/// Regulaere Schrift plus optionale Monospace-Schrift.
struct FontSet {
    regular: LoadedFace,
    mono: Option<LoadedFace>,
    fallback: Option<GlyphId>,
}

impl FontSet {
    fn load(config: &TextConfig) -> Result<FontSet, TextInitError> {
        let regular = load_face(config.font_path.as_deref(), ENV_FONT, SANS_FAMILIES)?;
        let mono = match config.mono_font_path.as_deref() {
            Some(path) => Some(load_face_file(path)?),
            None => match std::env::var_os(ENV_FONT_MONO) {
                Some(path) => Some(load_face_file(Path::new(&path))?),
                None => discover_face(MONO_FAMILIES).ok(),
            },
        };
        // Dieselbe Datei zweimal zu halten bringt nichts.
        let mono = mono.filter(|face| face.path != regular.path);

        let fallback = {
            let question = regular.font.glyph_id('?');
            if question.0 != 0 {
                Some(question)
            } else {
                let replacement = regular.font.glyph_id('\u{FFFD}');
                if replacement.0 != 0 {
                    Some(replacement)
                } else {
                    None
                }
            }
        };

        Ok(FontSet {
            regular,
            mono,
            fallback,
        })
    }

    fn face(&self, role: Role) -> &FontVec {
        match (role, &self.mono) {
            (Role::Code, Some(mono)) => &mono.font,
            _ => &self.regular.font,
        }
    }

    /// Cache-Diskriminator: 1 = Monospace im Einsatz, 0 = Regulaerschrift.
    fn face_id(&self, role: Role) -> u8 {
        if role == Role::Code && self.mono.is_some() {
            1
        } else {
            0
        }
    }

    fn label(&self) -> String {
        match &self.mono {
            Some(mono) => format!(
                "{} (Regulaer) · {} (Code)",
                self.regular.path.display(),
                mono.path.display()
            ),
            None => format!(
                "{} (Regulaer; kein Monospace gefunden, Code nutzt Regulaer)",
                self.regular.path.display()
            ),
        }
    }
}

/// Laedt die Schrift aus explizitem Pfad, Umgebungsvariable oder Suche.
fn load_face(
    explicit: Option<&Path>,
    env: &str,
    families: &[&str],
) -> Result<LoadedFace, TextInitError> {
    if let Some(path) = explicit {
        return load_face_file(path);
    }
    if let Some(path) = std::env::var_os(env) {
        return load_face_file(Path::new(&path));
    }
    discover_face(families)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: u8,
    ch: u32,
    px_bits: u32,
}

/// Ein rasterisierter Glyph: UV-Rechteck plus Pixelmasse relativ zur Grundlinie.
#[derive(Clone, Copy, Debug, Default)]
struct CachedGlyph {
    uv_min: [f32; 2],
    uv_size: [f32; 2],
    size_px: [f32; 2],
    offset_px: [f32; 2],
    has_quad: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct LayoutKey {
    hash: u64,
    chars: u32,
    bytes: u32,
    width_q: u32,
    max_lines: u16,
    face: u8,
    px_bits: u32,
    input_cut: bool,
}

struct LayoutEntry {
    /// Der (ggf. gekuerzte) Text — belegt, dass der Cache-Schluessel passt.
    text: String,
    layout: TextLayout,
}

/// Rastert einen Glyphen in den Atlas. `None` heisst: Atlas voll.
fn rasterize_glyph(
    font: &FontVec,
    atlas: &mut GlyphAtlas,
    px: f32,
    ch: char,
    fallback: Option<GlyphId>,
) -> Option<CachedGlyph> {
    let scaled = font.as_scaled(PxScale::from(px));
    let Some(id) = resolve_glyph(font, ch, fallback) else {
        return Some(CachedGlyph::default());
    };
    let mut cached = CachedGlyph::default();
    let glyph = id.with_scale_and_position(px, point(0.0, 0.0));
    let Some(outlined) = scaled.outline_glyph(glyph) else {
        // Kein Umriss (z.B. Leerzeichen): Vorschub liefert das Layout.
        return Some(cached);
    };
    let bounds = outlined.px_bounds();
    let w = bounds.width().max(0.0).ceil() as u32;
    let h = bounds.height().max(0.0).ceil() as u32;
    if w == 0 || h == 0 {
        return Some(cached);
    }
    let rect = atlas.allocate(w, h)?;

    let mut coverage = vec![0u8; (w as usize) * (h as usize)];
    outlined.draw(|x, y, value| {
        if x < w && y < h {
            let index = (y as usize) * (w as usize) + x as usize;
            coverage[index] = (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    if !atlas.store(rect, &coverage) {
        return Some(cached);
    }

    cached.has_quad = true;
    cached.uv_min = [
        rect.x as f32 / atlas.width() as f32,
        rect.y as f32 / atlas.height() as f32,
    ];
    cached.uv_size = [
        rect.w as f32 / atlas.width() as f32,
        rect.h as f32 / atlas.height() as f32,
    ];
            cached.size_px = [w as f32 / RASTER_OVERSAMPLE, h as f32 / RASTER_OVERSAMPLE];
            cached.offset_px = [
                bounds.min.x / RASTER_OVERSAMPLE,
                bounds.min.y / RASTER_OVERSAMPLE,
            ];
    Some(cached)
}

/// Zeichen -> Glyph: direkter Treffer, sonst Ersatzzeichen.
///
/// Kombinierende Zeichen ohne eigenen Glyphen liefern `None` (sie werden
/// uebersprungen, statt ein `?` in den Text zu setzen) — das ist der Fall bei
/// zerlegten Umlauten (`a` + U+0308), wenn die Schrift sie nicht selbst hat.
fn resolve_glyph(font: &FontVec, ch: char, fallback: Option<GlyphId>) -> Option<GlyphId> {
    let id = font.glyph_id(ch);
    if id.0 != 0 {
        return Some(id);
    }
    if is_combining_mark(ch) {
        return None;
    }
    fallback
}

/// Grobe, aber ausreichende Naeherung fuer kombinierende Zeichen (Mn).
///
/// Fuer deutsche Inhalte zaehlt vor allem U+0300..U+036F (zerlegte Umlaute).
fn is_combining_mark(ch: char) -> bool {
    matches!(ch as u32,
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF
        | 0xFE20..=0xFE2F)
}

/// Rastergroesse auf eine Achtel-Oktave runden.
///
/// Das begrenzt die Zahl der Atlas-Groessen (Zoom 0.5..2.5 ergibt so ~19 statt
/// ~40 Schnitte) und weicht hoechstens ~9 % von der Wunschgroesse ab — sichtbar
/// ist das nicht, gespart wird viel Atlas und Rasterarbeit.
pub fn quantize_px(px: f32, min: f32, max: f32) -> f32 {
    let (min, max) = (min.max(0.5), max.max(min + 0.5));
    let px = px.clamp(min, max);
    let snapped = (px.log2() * 8.0).round() / 8.0;
    (2.0f32).powf(snapped).clamp(min, max)
}

/// Textbreite auf halbe Welteinheiten runden (Cache-Schluessel).
fn quantize_width(width: f32) -> u32 {
    (width.max(0.0) * 2.0).round() as u32
}

/// FNV-1a ueber die ersten `max_chars` Zeichen: `(Hash, Zeichen, Bytes)`.
fn fnv1a_prefix(text: &str, max_chars: usize) -> (u64, u32, u32) {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut chars = 0u32;
    let mut bytes = 0u32;
    let mut buffer = [0u8; 4];
    for (index, ch) in text.char_indices() {
        if chars as usize >= max_chars {
            break;
        }
        for byte in ch.encode_utf8(&mut buffer).as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(PRIME);
        }
        chars += 1;
        bytes = (index + ch.len_utf8()) as u32;
    }
    (hash, chars, bytes)
}

/// Schneidet an einer Zeichengrenze ab (nie mitten in einem UTF-8-Zeichen).
fn limit_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => text[..index].to_string(),
        None => text.to_string(),
    }
}

/// Baut das Layout eines Textes in Weltkoordinaten.
fn layout_text(
    fonts: &FontSet,
    config: &TextConfig,
    role: Role,
    text: &str,
    max_width: f32,
    max_lines: usize,
    input_cut: bool,
) -> TextLayout {
    let font = fonts.face(role);
    let nominal = config.nominal_px(role);
    let wrap = WrapMode::WordBoundaryOrAnywhere;
    let mut builder = LineBuilder::new(
        font,
        fonts.fallback,
        nominal,
        config,
        max_width,
        max_lines.max(1),
        wrap,
    );
    for ch in text.chars() {
        builder.feed(ch);
    }
    builder.finish(input_cut)
}

/// Ein Wortstueck im Umbruchpuffer.
#[derive(Clone, Copy)]
struct Pending {
    id: GlyphId,
    ch: char,
    advance: f32,
}

/// Zeilenbauer: sammelt Woerter, bricht an Wortgrenzen (und notfalls mitten im
/// Wort) um und schneidet nach `max_lines`/`max_chars` mit `…` ab.
struct LineBuilder<'a> {
    font: &'a FontVec,
    scaled: PxScaleFont<&'a FontVec>,
    fallback: Option<GlyphId>,
    wrap: WrapMode,
    max_width: f32,
    max_chars: usize,
    max_lines: usize,
    line_h: f32,
    ascent: f32,
    space_adv: f32,
    lines: Vec<TextLine>,
    glyphs: Vec<LaidGlyph>,
    line_width: f32,
    pen: f32,
    prev: Option<GlyphId>,
    word: Vec<Pending>,
    pending_space: f32,
    chars: usize,
    /// Zeilenobergrenze erreicht: die laufende Zeile wird verworfen.
    overflow: bool,
    /// Zeichenobergrenze erreicht: nichts mehr annehmen, Rest aber behalten.
    done: bool,
    /// `true`, wenn das letzte angenommene Zeichen ein expliziter Umbruch war.
    last_was_newline: bool,
    truncated: bool,
}

impl<'a> LineBuilder<'a> {
    fn new(
        font: &'a FontVec,
        fallback: Option<GlyphId>,
        nominal: f32,
        config: &TextConfig,
        max_width: f32,
        max_lines: usize,
        wrap: WrapMode,
    ) -> LineBuilder<'a> {
        let scaled = font.as_scaled(PxScale::from(nominal));
        let space = scaled.h_advance(scaled.glyph_id(' '));
        let space_adv = if space > 0.0 {
            space
        } else {
            scaled.height() * 0.25
        };
        let line_h = scaled.height() * config.line_spacing;
        let ascent = scaled.ascent();
        LineBuilder {
            font,
            scaled,
            fallback,
            wrap,
            max_width: max_width.max(1.0),
            max_chars: config.max_chars_per_node,
            max_lines,
            line_h,
            ascent,
            space_adv,
            lines: Vec::new(),
            glyphs: Vec::new(),
            line_width: 0.0,
            pen: 0.0,
            prev: None,
            word: Vec::new(),
            pending_space: 0.0,
            chars: 0,
            overflow: false,
            done: false,
            last_was_newline: false,
            truncated: false,
        }
    }

    fn resolve(&self, ch: char) -> Option<GlyphId> {
        resolve_glyph(self.font, ch, self.fallback)
    }

    /// Ein Zeichen einspeisen (Leerraum und Umbrueche inklusive).
    fn feed(&mut self, ch: char) {
        if self.overflow || self.done {
            return;
        }
        if self.chars >= self.max_chars {
            self.truncated = true;
            self.done = true;
            return;
        }
        self.chars += 1;
        self.last_was_newline = false;
        match ch {
            '\n' => {
                self.flush_word();
                self.break_line();
                self.last_was_newline = true;
            }
            '\r' => {}
            '\t' => {
                self.flush_word();
                self.pending_space += 4.0 * self.space_adv;
                self.prev = None;
            }
            c if c.is_whitespace() => {
                self.flush_word();
                self.pending_space += self.space_adv;
                self.prev = None;
            }
            c => {
                let Some(id) = self.resolve(c) else {
                    // Kombinierendes Zeichen ohne Glyph: unsichtbar, ohne Vorschub.
                    return;
                };
                let prev = self.word.last().map(|pending| pending.id).or(self.prev);
                let mut advance = self.scaled.h_advance(id);
                if let Some(prev) = prev {
                    advance += self.scaled.kern(prev, id);
                }
                self.word.push(Pending {
                    id,
                    ch: c,
                    advance,
                });
            }
        }
    }

    /// Das gepufferte Wort setzen — an der Wortgrenze umbrechen, wenn es sonst
    /// nicht mehr passt; ein einzelnes ueberlanges Wort bricht mitten drin.
    /// Der Wortpuffer wird wiederverwendet statt pro Wort neu zu allokieren.
    fn flush_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let word_width: f32 = self.word.iter().map(|pending| pending.advance).sum();
        let mut word = std::mem::take(&mut self.word);

        if self.wrap == WrapMode::WordBoundaryOrAnywhere {
            if self.pen > 0.0 && self.pen + self.pending_space + word_width > self.max_width {
                self.break_line();
            }
            self.pen += self.pending_space;
        } else {
            self.pen += self.pending_space;
        }
        self.pending_space = 0.0;

        for pending in word.drain(..) {
            if self.overflow {
                break;
            }
            if self.wrap == WrapMode::WordBoundaryOrAnywhere
                && self.pen > 0.0
                && self.pen + pending.advance > self.max_width
            {
                self.break_line();
                if self.overflow {
                    break;
                }
            }
            self.place(pending);
        }
        word.clear();
        self.word = word;
    }

    fn place(&mut self, pending: Pending) {
        self.glyphs.push(LaidGlyph {
            ch: pending.ch,
            x: self.pen,
            advance: pending.advance,
        });
        self.pen += pending.advance;
        self.prev = Some(pending.id);
        if self.pen > self.line_width {
            self.line_width = self.pen;
        }
    }

    /// Aktuelle Zeile abschliessen (auch als Leerzeile).
    fn break_line(&mut self) {
        self.word.clear();
        self.pending_space = 0.0;
        if self.lines.len() >= self.max_lines {
            self.truncated = true;
            self.overflow = true;
            return;
        }
        let baseline = self.lines.len() as f32 * self.line_h + self.ascent;
        let glyphs = std::mem::take(&mut self.glyphs);
        self.lines.push(TextLine {
            glyphs,
            width: self.line_width,
            baseline,
        });
        self.line_width = 0.0;
        self.pen = 0.0;
        self.prev = None;
    }

    fn finish(mut self, input_cut: bool) -> TextLayout {
        self.flush_word();
        if !self.overflow && (!self.glyphs.is_empty() || self.lines.is_empty()) {
            self.break_line();
        }
        if !self.overflow && self.last_was_newline {
            self.break_line();
        }
        let truncated = self.truncated || input_cut;
        if truncated && !self.lines.is_empty() {
            self.append_ellipsis();
        }
        let width = self
            .lines
            .iter()
            .fold(0.0f32, |max, line| max.max(line.width));
        let height = self.lines.len() as f32 * self.line_h;
        TextLayout {
            lines: self.lines,
            width,
            height,
            chars: self.chars,
            truncated,
        }
    }

    /// `…` (oder drei Punkte) an die letzte Zeile, notfalls Zeichen dafuer opfern.
    fn append_ellipsis(&mut self) {
        let ellipsis = self.font.glyph_id('…');
        let dot = self.font.glyph_id('.');
        let (ch, count, unit) = if ellipsis.0 != 0 {
            ('…', 1usize, self.scaled.h_advance(ellipsis))
        } else if dot.0 != 0 {
            ('.', 3usize, self.scaled.h_advance(dot))
        } else {
            return;
        };
        let needed = unit * count as f32;
        let max_width = self.max_width;
        let Some(line) = self.lines.last_mut() else {
            return;
        };
        while !line.glyphs.is_empty() && line.width + needed > max_width {
            if let Some(last) = line.glyphs.pop() {
                line.width -= last.advance;
            }
        }
        if line.width + needed > max_width {
            return;
        }
        for _ in 0..count {
            let x = line.width;
            line.glyphs.push(LaidGlyph {
                ch,
                x,
                advance: unit,
            });
            line.width = x + unit;
        }
    }
}

#[cfg(test)]
mod layout_regression {
    use super::*;
    use thoughtloom_core::Role;

    fn test_renderer() -> Option<TextRenderer> {
        match TextRenderer::new() {
            Ok(renderer) => Some(renderer),
            Err(_) => None,
        }
    }

    #[test]
    fn erstes_wort_startet_bei_null() {
        let Some(mut renderer) = test_renderer() else { return; };
        let layout = renderer.layout_text("hello world", 2000.0, 5, Role::Statement);
        assert!(!layout.lines.is_empty());
        let first = &layout.lines[0];
        assert!(!first.glyphs.is_empty());
        assert!(first.glyphs[0].x.abs() < 0.01, "erstes Glyphen bei x=0, war {}", first.glyphs[0].x);
    }

    #[test]
    fn leerzeichen_erzeugen_luecken_statt_woerter_zu_verketten() {
        let Some(mut renderer) = test_renderer() else { return; };
        let layout = renderer.layout_text("a b", 2000.0, 5, Role::Statement);
        assert_eq!(layout.lines.len(), 1);
        let glyphs = &layout.lines[0].glyphs;
        assert_eq!(glyphs.len(), 2, "zwei sichtbare Glyphen, Leerzeichen ist Vorschub");
        let gap = glyphs[1].x - (glyphs[0].x + glyphs[0].advance);
        assert!(gap > 0.5, "zwischen a und b liegt ein Leerzeichen-Vorschub, gap={gap}");
        assert!(glyphs[0].x.abs() < 0.01);
    }

    #[test]
    fn viele_leerzeichen_wandern_nicht_vor_die_erste_zeile() {
        let Some(mut renderer) = test_renderer() else { return; };
        let layout = renderer.layout_text("eins zwei drei vier fuenf sechs", 2000.0, 5, Role::Statement);
        assert!(!layout.lines.is_empty());
        assert!(layout.lines[0].glyphs[0].x.abs() < 0.01);
        // Breite enthaelt alle Woerter plus Luecken, nicht alles vor dem ersten Wort.
        let total_advance: f32 = layout.lines[0].glyphs.iter().map(|g| g.advance).sum();
        assert!(layout.lines[0].width >= total_advance - 0.01);
    }

    #[test]
    fn umbrochene_zeilen_ohne_haengenden_leerraum() {
        let Some(mut renderer) = test_renderer() else { return; };
        let layout = renderer.layout_text("hello world hello world hello world", 60.0, 10, Role::Statement);
        assert!(layout.lines.len() >= 2, "enge Breite bricht um");
        for (i, line) in layout.lines.iter().enumerate() {
            assert!(!line.glyphs.is_empty(), "Zeile {i} nicht leer");
            assert!(line.glyphs[0].x.abs() < 0.01, "Zeile {i} startet bei 0 ohne Leerraum-Erbe, war {}", line.glyphs[0].x);
        }
    }

    #[test]
    fn explizite_einrueckung_bleibt_erhalten() {
        let Some(mut renderer) = test_renderer() else { return; };
        let plain = renderer.layout_text("hi", 2000.0, 5, Role::Statement);
        let indented = renderer.layout_text("  hi", 2000.0, 5, Role::Statement);
        assert!(!plain.lines.is_empty() && !indented.lines.is_empty());
        assert!(indented.lines[0].glyphs[0].x > plain.lines[0].glyphs[0].x + 0.5);
        let tabbed = renderer.layout_text("\thi", 2000.0, 5, Role::Statement);
        assert!(tabbed.lines[0].glyphs[0].x > plain.lines[0].glyphs[0].x + 0.5);
    }
}
