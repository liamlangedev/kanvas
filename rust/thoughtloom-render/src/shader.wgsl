// Instanzierte Rechtecke fuer thoughtloom-Nodes.
//
// Ein einziger Draw-Call zeichnet alle sichtbaren Nodes. Die normale Node
// zeigt die Rollenfarbe nur als schmalen Balken oben, keine Vollrahmenlinie.
// Auswahl bekommt rote Eckklammern um alle vier Ecken
// (aussen, 0 Gap, Weltgroesse; Scene::highlight_selection); es gibt sonst
// keine Rahmen und keine Ersatz-Marker.

struct Globals {
    center: vec2<f32>,
    zoom: f32,
    framed: f32,
    viewport: vec2<f32>,
    srgb_flag: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

// Bildpass (Gruppe 1): eine Textur je Bild-Objekt plus Sampler. Nur der
// Bild-Einstiegspunkt nutzt diese Bindungen; Node-, Kanten- und Textpass
// bleiben bei ihrer eigenen Gruppe 1 (Glyph-Atlas) bzw. ohne.
@group(1) @binding(0) var image_tex: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct InstanceIn {
    @location(0) min: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) fill: vec4<f32>,
    @location(3) frame: vec4<f32>,
    @location(4) block: vec4<f32>,
    @location(5) role_bar_h: f32,
    @location(6) selected: f32,
    @location(7) hidden_mode: f32,
    @location(8) dim: f32,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local_px: vec2<f32>,
    @location(1) half_px: vec2<f32>,
    @location(2) fill: vec4<f32>,
    @location(3) frame: vec4<f32>,
    @location(4) block: vec4<f32>,
    @location(5) role_bar_h_px: f32,
    @location(6) selected: f32,
    @location(7) hidden_mode: f32,
    @location(8) dim: f32,
}

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstanceIn) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let corner = corners[vid];
    // Eckklammern liegen aussen mit 0 Gap: nur selektierte Quads wachsen um
    // eine Balkenhoehe nach allen Seiten, damit die Klammern nicht an der
    // Kante clippen. `local_px` waechst mit (sonst laege der Klammerbereich
    // in Fill-Koordinaten und es gaebe kein Rot); `half_px` bleibt das
    // Original. Pixel ausserhalb der Klammern werden im Fragment verworfen —
    // optisch waechst dadurch nichts.
    let pad = inst.role_bar_h * inst.selected;
    let grow = (corner - vec2<f32>(0.5, 0.5)) * 2.0 * pad;
    var world = inst.min + corner * inst.size + grow;
    let screen = (world - globals.center) * globals.zoom + globals.viewport * 0.5;
    let ndc = vec2<f32>(
        screen.x / globals.viewport.x * 2.0 - 1.0,
        1.0 - screen.y / globals.viewport.y * 2.0,
    );
    let size_px = inst.size * globals.zoom;

    var out: VsOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.half_px = size_px * 0.5;
    out.local_px = (corner - vec2<f32>(0.5, 0.5)) * size_px + grow * globals.zoom;
    out.fill = inst.fill;
    out.frame = inst.frame;
    out.block = inst.block;
    out.role_bar_h_px = inst.role_bar_h * globals.zoom;
    out.selected = inst.selected;
    out.hidden_mode = inst.hidden_mode;
    out.dim = inst.dim;
    return out;
}

fn srgb_chan_to_linear(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

/// Gruvbox-Rot (0xfb4934) im Zielfarbraum: Instanzfarben kommen aus Rust
/// vorgewandelt an, hartkodierte muessen hier wandeln (linear bei
/// sRGB-Surface, sonst kodiert).
fn selection_red(srgb: f32) -> vec4<f32> {
    let encoded = vec3<f32>(0.9843, 0.2863, 0.2039);
    if (srgb > 0.5) {
        return vec4<f32>(
            srgb_chan_to_linear(encoded.x),
            srgb_chan_to_linear(encoded.y),
            srgb_chan_to_linear(encoded.z),
            1.0,
        );
    }
    return vec4<f32>(encoded, 1.0);
}

/// Rote Eckklammern um alle vier Ecken: kurze Arme (24 Welt) in Balkenstaerke
/// (7.5 Welt) direkt an den Kanten aussen (0 Gap). Weltgroesse — skaliert mit
/// Zoom und Bloecken, keine Screen-Pixel. Nur echte Auswahl (`selected` 1.0);
/// Suchtreffer haben 0.0 und bekommen nur den orangen Rahmen.
fn selection_corners(
    local_px: vec2<f32>,
    half_px: vec2<f32>,
    thick_px: f32,
    arm_px: f32,
    selected: f32,
) -> bool {
    if (selected <= 0.5) {
        return false;
    }
    let ox = abs(local_px.x) - half_px.x;
    let oy = abs(local_px.y) - half_px.y;
    if (ox <= 0.0 && oy <= 0.0) {
        return false;
    }
    if (ox > thick_px || oy > thick_px) {
        return false;
    }
    return abs(local_px.x) >= half_px.x - arm_px
        && abs(local_px.y) >= half_px.y - arm_px;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    // Kartei-Fokus zuerst: `dim` senkt die Deckkraft auf ~25 %, bevor die
    // Verdeckung entscheidet — verdeckt+gedimmt bleibt konsistent gedimmt.
    // 0.25 == crate::scene::DIM_OPACITY (Restdeckkraft, keine zweite Quelle).
    let focus = 1.0 - in.dim * 0.75;
    // Kartei-Block (hidden_mode 2): reine Silhouette, wie der Block-LOD —
    // verdeckt bleibt verdeckt (kein Auswahlmarker).
    if (in.hidden_mode > 1.5) {
        return vec4<f32>(in.block.rgb, in.block.a * focus);
    }
    // Kartei-Huelle (hidden_mode 1): Rahmen + Flaeche, aber ohne Rollenbalken
    // und ohne Text (Text unterdrueckt der Textpass ueber hidden_mode).
    if (in.hidden_mode > 0.5) {
        return vec4<f32>(in.fill.rgb, in.fill.a * focus);
    }
    // Rote Eckklammern um alle vier Ecken (aussen, 0 Gap, Weltgroesse): nur
    // echte Auswahl (`selected` 1.0) — Suchtreffer (oranger Rahmen,
    // `selected` 0.0) bekommen keine. Auch im Block-LOD sichtbar. Pixel
    // ausserhalb der Klammern werden verworfen (kein Heiligenschein).
    // Die Restdeckkraft multipliziert hier mit: ein gedimmter Zettel soll
    // keine voll deckenden Deko-Elemente behalten.
    if (in.selected > 0.5) {
        let ox = abs(in.local_px.x) - in.half_px.x;
        let oy = abs(in.local_px.y) - in.half_px.y;
        if (ox > 0.0 || oy > 0.0) {
            if (selection_corners(
                in.local_px,
                in.half_px,
                in.role_bar_h_px,
                24.0 * globals.zoom,
                in.selected,
            )) {
                let red = selection_red(globals.srgb_flag.x);
                return vec4<f32>(red.rgb, red.a * focus);
            }
            discard;
        }
    }
    // Auch im Block-LOD gibt es keine Auswahl-Klammern.
    if (globals.framed < 0.5) {
        return vec4<f32>(in.block.rgb, in.block.a * focus);
    }

    // Normale Node: farbige Oberkante (Rollenfarbe, auch bei Auswahl),
    // darunter die ruhige Hintergrundflaeche. Auswahl zeigt der rote
    // Streifen oben aussen (siehe oben).
    if (in.local_px.y < -in.half_px.y + in.role_bar_h_px) {
        return vec4<f32>(in.frame.rgb, in.frame.a * focus);
    }

    return vec4<f32>(in.fill.rgb, in.fill.a * focus);
}

// ------------------------------------------------------------------ Bild

/// Bild-Instanz: das eingepasste Bildrechteck (letterbox rechnet die CPU,
/// siehe `image::fit_inside`) plus Deckkraft. Layout muss zu
/// `image.rs::ImageInstance` passen.
struct ImageIn {
    @location(0) min: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_min: vec2<f32>,
    @location(3) uv_size: vec2<f32>,
    @location(4) tint: vec4<f32>,
}

struct ImageOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
}

/// Dieselbe Szenenkoordinaten-Umrechnung wie `vs_main`: Welt -> Bildschirm
/// (`(world - center) * zoom + viewport * 0.5`) -> NDC. Nur so sitzt das Bild
/// deckungsgleich im Zettel.
@vertex
fn vs_image(@builtin(vertex_index) vid: u32, inst: ImageIn) -> ImageOut {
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

    var out: ImageOut;
    out.clip = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = inst.uv_min + corner * inst.uv_size;
    out.tint = inst.tint;
    return out;
}

/// linear -> sRGB-kodiert; nur noetig, wenn das Zielformat **kein** sRGB ist
/// (dann kodiert die GPU nicht selbst).
fn srgb_chan_from_linear(c: f32) -> f32 {
    if (c <= 0.0031308) {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

/// Bildfarbe: die Textur ist `Rgba8UnormSrgb`, der Sampler liefert also
/// lineare Werte — genau wie die Instanzfarben der Zettel. Auf einem
/// sRGB-Ziel kodiert die GPU zurueck; sonst kodiert dieser Shader selbst
/// (kein doppeltes sRGB). Alpha kommt aus dem Bild (Transparenz) mal der
/// Zetteldeckkraft (`tint.a`, Kartei-Fokus).
@fragment
fn fs_image(in: ImageOut) -> @location(0) vec4<f32> {
    let texel = textureSample(image_tex, image_sampler, in.uv);
    var rgb = texel.rgb;
    if (globals.srgb_flag.x < 0.5) {
        rgb = vec3<f32>(
            srgb_chan_from_linear(rgb.r),
            srgb_chan_from_linear(rgb.g),
            srgb_chan_from_linear(rgb.b),
        );
    }
    return vec4<f32>(rgb, texel.a * in.tint.a);
}
