//! Bild-Anzeige: Dekodierung, GPU-Texture und Quads fuer `kind=image`-Zettel.
//!
//! Der Import ([`crate::media`]) legt die Bilddatei unter
//! `.thoughtloom-data/media/<sha256>.<ext>` ab und referenziert sie im Attribut
//! `media` (`Node::media`). Angezeigt wird sie hier: pro Objekt **eine**
//! Textur, kein Atlas — die Bilder einer Sitzung sind wenige, ein Atlas
//! spart also nichts und kostet Kopien.
//!
//! # Aufbau
//!
//! * [`ImageCache`] haelt je Objekt-ID eine [`ImageEntry`] (Textur-View plus
//!   Sampler als Bind-Group der Gruppe 1) und die Pixelgroesse. Beim ersten
//!   Zugriff wird dekodiert und hochgeladen, danach nie wieder; ein Fehler
//!   (Datei weg, kaputt, Format nicht unterstuetzt) wird **einmal** gemeldet
//!   und dann gemerkt, damit er nicht pro Frame erneut auflaeuft.
//! * Kein Eviction: die Texturen einer Sitzung sind wenige und klein
//!   (YAGNI) — der Cache lebt so lange wie der Renderer.
//! * [`ImageItem`] ist die CPU-Seite: welches Bild liegt in welchem Rechteck.
//!   [`crate::scene::Scene::visible_image_items`] baut die Liste aus der
//!   sichtbaren Store-Projektion.
//! * [`ImageInstance`] ist die GPU-Seite: ein Quad in Szenenkoordinaten plus
//!   UV und Deckkraft; der Bildpass in [`crate::gpu`] zeichnet ihn.
//!
//! # Farbraum
//!
//! Die Textur ist `Rgba8UnormSrgb`: der Sampler liefert **lineare** Werte,
//! genau wie die Zettelfarben (siehe [`crate::color::Rgb::to_target`]). Auf
//! einem sRGB-Zielformat kodiert die GPU beim Schreiben zurueck — kein
//! doppeltes sRGB. Ist das Zielformat **nicht** sRGB, kodiert der
//! Fragmentshader selbst (`shader.wgsl::fs_image`), damit die Bildfarben zu
//! den vorgewandelt-kodierten Instanzfarben passen.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use thoughtloom_core::{ObjectId, Rect};

/// Texturformat der Bild-Texturen (siehe Modul-Doku zum Farbraum).
pub const IMAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Sechs Vertices (zwei Dreiecke) je Bild-Quad.
pub const IMAGE_QUADS_PER_INSTANCE: u32 = 6;

/// Ein Bild im Canvas: welches Objekt liegt in welchem Rechteck.
///
/// `rel` ist die Referenz aus dem Attribut `media` (`media/<sha256>.<ext>`),
/// relativ zum Store-Verzeichnis; das Medienverzeichnis selbst kommt aus der
/// Szene (`Scene::media_root`, dieselbe Regel wie
/// [`crate::media::media_root`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ImageItem {
    /// Objekt-ID (`objects.id`) — Schluessel des [`ImageCache`].
    pub oid: ObjectId,
    /// Zettelrechteck in Szenenkoordinaten; das Bild wird darin eingepasst.
    pub rect: Rect,
    /// Relative Medienreferenz (`media/<sha256>.<ext>`).
    pub rel: String,
    /// Deckkraft (Kartei-Fokus: ~25 % wie bei Box und Text).
    pub alpha: f32,
}

/// Eine Bild-Instanz fuer den Bildpass.
///
/// Layout muss zu `shader.wgsl::ImageIn` passen; `repr(C)` plus reine
/// `f32`-Felder heisst 48 Byte ohne implizite Polsterung.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ImageInstance {
    /// Linke obere Ecke des eingepassten Bildrechtecks in Szenenkoordinaten.
    pub min: [f32; 2],
    /// Ausdehnung des eingepassten Bildrechtecks in Szenenkoordinaten.
    pub size: [f32; 2],
    /// Linke obere Ecke im Bild (0..1); immer (0,0) — das ganze Bild.
    pub uv_min: [f32; 2],
    /// Ausdehnung im Bild (0..1); immer (1,1) — das ganze Bild.
    pub uv_size: [f32; 2],
    /// Deckkraft: RGB ungenutzt (1.0), Alpha traegt die Zetteldeckkraft.
    pub tint: [f32; 4],
}

/// Vertexattribute des Bild-Instanzbuffers.
pub static IMAGE_INSTANCE_ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x2, // min
    1 => Float32x2, // size
    2 => Float32x2, // uv_min
    3 => Float32x2, // uv_size
    4 => Float32x4, // tint
];

/// Groesse einer Bildinstanz in Bytes.
pub const IMAGE_INSTANCE_STRIDE: wgpu::BufferAddress =
    std::mem::size_of::<ImageInstance>() as wgpu::BufferAddress;

/// Fertiges Vertexbuffer-Layout (step `Instance`) fuer den Bildpass.
pub const IMAGE_INSTANCE_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: IMAGE_INSTANCE_STRIDE,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &IMAGE_INSTANCE_ATTRS,
};

/// Ein geladenes Bild auf der GPU.
pub struct ImageEntry {
    /// Gruppe 1 des Bildpasses: Textur-View (Binding 0) plus Sampler (1).
    pub bind_group: wgpu::BindGroup,
    /// Pixelgroesse der Textur (`(Breite, Hoehe)`).
    pub size: (u32, u32),
}

/// Texturen je Bild-Objekt, einmal geladen.
///
/// Der Cache lebt so lange wie der Renderer und wird nie geleert: die Bilder
/// einer Sitzung sind wenige. Fehlschlaege stehen in `failed`, damit eine
/// kaputte Datei nicht pro Frame erneut gemeldet wird.
pub struct ImageCache {
    entries: HashMap<ObjectId, ImageEntry>,
    /// Objekte, deren Datei nicht ladbar war — einmal gemeldet, dann still.
    failed: HashSet<ObjectId>,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
}

impl ImageCache {
    /// Legt Sampler und Bind-Group-Layout an; die Pipelines des Bildpasses
    /// nehmen [`ImageCache::layout`] als Gruppe 1.
    pub fn new(device: &wgpu::Device) -> ImageCache {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("thoughtloom-image-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thoughtloom-image-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        ImageCache {
            entries: HashMap::new(),
            failed: HashSet::new(),
            sampler,
            layout,
        }
    }

    /// Bind-Group-Layout der Gruppe 1 (Textur plus Sampler).
    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    /// Ein bereits geladenes Bild (fuer den Draw-Call im Pass).
    pub fn get(&self, oid: &str) -> Option<&ImageEntry> {
        self.entries.get(oid)
    }

    /// Liefert das Bild zu `oid`, laedt es beim ersten Zugriff.
    ///
    /// `abs_path` ist die dekodierbare Datei (Store-Verzeichnis plus
    /// `media/<sha256>.<ext>`). Fehler — Datei weg, kaputt, Format nicht
    /// unterstuetzt — geben `None` und werden **einmal** gemeldet; danach
    /// bleibt das Objekt in `failed`, ohne erneut zu lesen oder zu loggen.
    pub fn get_or_load(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        oid: &str,
        abs_path: &Path,
    ) -> Option<&ImageEntry> {
        // Nur laden, was noch nicht (auch nicht erfolglos) angefasst wurde:
        // danach entscheidet allein `entries` ueber Treffer oder Fehlschlag.
        if !self.entries.contains_key(oid) && !self.failed.contains(oid) {
            match decode_rgba(abs_path) {
                Ok(rgba) => {
                    let (width, height) = rgba.dimensions();
                    let max = device.limits().max_texture_dimension_2d;
                    if width > max || height > max {
                        // Groesser als die GPU erlaubt: nicht hochladen, sonst
                        // gaebe es pro Frame einen Validierungsfehler.
                        eprintln!(
                            "thoughtloom-render: Bild {oid} ist {width}x{height}, die GPU \
                             erlaubt hoechstens {max} px je Kante — der Zettel bleibt \
                             beim Farbblock"
                        );
                        self.failed.insert(oid.to_string());
                    } else {
                        let entry = self.upload(device, queue, rgba);
                        self.entries.insert(oid.to_string(), entry);
                    }
                }
                Err(reason) => {
                    eprintln!(
                        "thoughtloom-render: Bild {oid} nicht ladbar ({}): {reason} — \
                         der Zettel bleibt beim Farbblock",
                        abs_path.display()
                    );
                    self.failed.insert(oid.to_string());
                }
            }
        }
        self.entries.get(oid)
    }

    /// Textur, View und Bind-Group eines dekodierten Bildes anlegen.
    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: image::RgbaImage,
    ) -> ImageEntry {
        let (width, height) = rgba.dimensions();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("thoughtloom-image-texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thoughtloom-image-bindgroup"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        ImageEntry {
            bind_group,
            size: (width, height),
        }
    }
}

/// Dekodiert `abs_path` nach RGBA8 (dicht gepackte Zeilen).
///
/// `image::open` errät das Format aus dem Inhalt (die Datei heisst
/// `<sha256>.<ext>`, der Suffix allein waere kein Beweis). Nicht unterstuetzte
/// Formate — etwa WebP oder SVG — scheitern hier mit einem lesbaren Grund.
fn decode_rgba(abs_path: &Path) -> Result<image::RgbaImage, String> {
    let image = image::open(abs_path).map_err(|err| err.to_string())?;
    Ok(image.to_rgba8())
}

/// Passt ein Bild der Groesse `iw`x`ih` ohne Verzerrung in `rect` ein.
///
/// Skaliert gleichmaessig (kleinster Faktor) und zentriert das Ergebnis im
/// Rechteck — der Rest bleibt Zettelfarbe (letterbox). Nie ueber `rect`
/// hinaus. Groessen `<= 0` geben `rect` unveraendert zurueck.
pub fn fit_inside(rect: Rect, iw: f64, ih: f64) -> Rect {
    if iw <= 0.0 || ih <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
        return rect;
    }
    let scale = (rect.w / iw).min(rect.h / ih);
    let w = iw * scale;
    let h = ih * scale;
    Rect::new(
        rect.x + (rect.w - w) * 0.5,
        rect.y + (rect.h - h) * 0.5,
        w,
        h,
    )
}

/// Baut die Bild-Instanz eines eingepassten Bildes.
pub fn instance(item: &ImageItem, size: (u32, u32)) -> ImageInstance {
    let fitted = fit_inside(item.rect, size.0 as f64, size.1 as f64);
    ImageInstance {
        min: [fitted.x as f32, fitted.y as f32],
        size: [fitted.w as f32, fitted.h as f32],
        uv_min: [0.0, 0.0],
        uv_size: [1.0, 1.0],
        tint: [1.0, 1.0, 1.0, item.alpha],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Schreibt ein `w`x`h`-PNG und gibt den Pfad zurueck.
    fn write_png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 0, 0, 255]));
        let path = dir.join(name);
        img.save_with_format(&path, image::ImageFormat::Png)
            .expect("PNG schreiben");
        path
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("thoughtloom-image-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn zwei_mal_zwei_png_wird_geladen() {
        let dir = temp_dir("ok");
        let path = write_png(&dir, "bild.png", 2, 2);
        let rgba = decode_rgba(&path).expect("2x2-PNG dekodiert");
        assert_eq!(rgba.dimensions(), (2, 2));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fehlende_und_kaputte_datei_geben_fehler() {
        let dir = temp_dir("bad");
        let missing = dir.join("fehlt.png");
        assert!(decode_rgba(&missing).is_err());
        let broken = dir.join("kaputt.png");
        std::fs::write(&broken, b"kein bild").unwrap();
        assert!(decode_rgba(&broken).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Der Cache laedt einmal und meldet einen Fehler genau einmal.
    #[test]
    fn cache_laedt_einmal_und_meldet_fehler_einmal() {
        let dir = temp_dir("cache");
        let good = write_png(&dir, "bild.png", 2, 2);
        let broken = dir.join("kaputt.png");
        std::fs::write(&broken, b"kein bild").unwrap();

        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut cache = ImageCache::new(&device);
        let entry = cache
            .get_or_load(&device, &queue, "gut", &good)
            .expect("Bild geladen");
        assert_eq!(entry.size, (2, 2));
        // Zweiter Zugriff trifft den Cache: die Datei ist weg, das Bild nicht.
        std::fs::remove_file(&good).unwrap();
        assert_eq!(
            cache.get_or_load(&device, &queue, "gut", &good).map(|e| e.size),
            Some((2, 2))
        );
        assert!(cache.get("gut").is_some());
        // Fehlerfaelle: fehlende und kaputte Datei, beide ohne Panic.
        assert!(cache
            .get_or_load(&device, &queue, "weg", &dir.join("weg.png"))
            .is_none());
        assert!(cache
            .get_or_load(&device, &queue, "kaputt", &broken)
            .is_none());
        assert!(cache.get("weg").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn einpassen_verzerrt_nicht_und_bleibt_im_rechteck() {
        let rect = Rect::new(100.0, 200.0, 400.0, 100.0);
        // Breites Bild: volle Breite, Hoehe entsprechend, vertikal zentriert.
        let wide = fit_inside(rect, 4.0, 1.0);
        assert_eq!((wide.w, wide.h), (400.0, 100.0));
        assert_eq!((wide.x, wide.y), (100.0, 200.0));
        // Hohes Bild: volle Hoehe, Breite entsprechend, horizontal zentriert.
        let tall = fit_inside(rect, 1.0, 1.0);
        assert_eq!((tall.w, tall.h), (100.0, 100.0));
        assert_eq!((tall.x, tall.y), (250.0, 200.0));
        for out in [wide, tall] {
            assert!(out.w <= rect.w + f64::EPSILON);
            assert!(out.h <= rect.h + f64::EPSILON);
            assert!(out.x >= rect.x && out.y >= rect.y);
        }
        // Unbrauchbare Groesse: unveraendert, keine Division durch 0.
        assert_eq!(fit_inside(rect, 0.0, 10.0), rect);
    }
}
