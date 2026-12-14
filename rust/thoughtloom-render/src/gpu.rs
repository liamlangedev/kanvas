//! GPU-Teil: Instanz, Adapter, Device, Surface, Pipelines und der eine
//! Renderpass pro Frame.
//!
//! Der Renderer zeichnet in **einem** Pass vier instanzierte Draw-Calls in
//! dieser Reihenfolge (Kanten liegen unter den Nodes);
//! optional folgt das egui-Overlay als letzter Schritt:
//!
//! 1. **Kanten** ([`crate::edges`]) — orientierte Rechtecke aus
//!    [`EdgeInstance`]-Eintraegen, Alpha-Blending, LOD-abhaengig mit
//!    Pfeil/Marker.
//! 2. **Nodes** — sechs Vertices (zwei Dreiecke) pro [`Instance`] aus einem
//!    Instanzbuffer; es gibt keinen Vertexbuffer fuer das Rechteck selbst.
//! 3. **Bilder** ([`crate::image`]) — ein Quad je `kind=image`-Zettel, nur im
//!    vollen LOD ([`Lod::Framed`]), Alpha-Blending.
//! 4. **Text** ([`crate::text`]) — Glyph-Quads aus dem Atlas, Alpha-Blending.
//! 5. **egui-Overlay** (optional) — die Draw-Daten aus
//!    [`Renderer::set_overlay`] zuletzt ueber dem Canvas.
//!
//! Die vier Canvas-Draw-Calls teilen sich das Globals-Uniform (Gruppe 0) aus
//! `shader.wgsl`; Bilder haengen ihre eigene Textur an Gruppe 1, der Textpass
//! den Glyph-Atlas. Der egui-Overlay-Pass bringt seine Puffer und
//! Bind-Groups selbst mit.

use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use egui_wgpu::Renderer as EguiRenderer;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use thoughtloom_core::Viewport;

use crate::color;
use crate::cull::{Lod, CULL_MARGIN_PX};
use crate::edges::{self, EdgeLod};
use crate::image::{self, ImageCache};
use crate::scene::{Instance, Scene};
use crate::text::{self, TextRenderer};

const INSTANCE_ATTRS: [wgpu::VertexAttribute; 9] = wgpu::vertex_attr_array![
    0 => Float32x2, // min
    1 => Float32x2, // size
    2 => Float32x4, // fill
    3 => Float32x4, // frame
    4 => Float32x4, // block
    5 => Float32,   // role_bar_h
    6 => Float32,   // selected
    7 => Float32,   // hidden_mode (Kartei: 0 voll, 1 Huelle, 2 Block)
    8 => Float32,   // dim (Kartei-Fokus: 0 voll, 1 ~25 % Restdeckkraft)
];

const INSTANCE_STRIDE: wgpu::BufferAddress = std::mem::size_of::<Instance>() as wgpu::BufferAddress;

/// Vertexattribute des Kanten-Instanzbuffers; Reihenfolge und Offsets muessen
/// zur Tabelle in [`crate::edges`] und zu `edges::SHADER_WGSL::EdgeIn` passen.
const EDGE_INSTANCE_ATTRS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    0 => Float32x2, // center
    1 => Float32x2, // axis
    2 => Float32x2, // half
    3 => Float32x4, // color
    4 => Float32,   // shape
    5 => Float32,   // stroke
];

const EDGE_INSTANCE_STRIDE: wgpu::BufferAddress = edges::INSTANCE_STRIDE as wgpu::BufferAddress;

/// Fertiges Vertexbuffer-Layout (step `Instance`) des Kantenpasses.
const EDGE_INSTANCE_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: EDGE_INSTANCE_STRIDE,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &EDGE_INSTANCE_ATTRS,
};

/// Uniform-Block; Layout muss `shader.wgsl::Globals` entsprechen (32 Byte).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    center: [f32; 2],
    zoom: f32,
    framed: f32,
    viewport: [f32; 2],
    /// `[sRGB-Ziel (1/0), 0]`: der Node-Shader braucht die Farbraum-Info fuer
    /// hartkodierte Farben (roter Auswahlpunkt); Instanzfarben sind vorgewandelt.
    srgb_flag: [f32; 2],
}

/// Der Frame wurde nicht gezeichnet — der Aufrufer soll reagieren.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceIssue {
    /// Kein Bild erhaeltlich (Fenster verdeckt oder Surface-Timeout):
    /// Frame ueberspringen, nicht drehen.
    Skipped,
    /// `queue.present` verbraucht das Bild: naechster Frame ok, aber die
    /// Surface-Config ist veraltet und wird neu gesetzt.
    Outdated,
    /// Surface verloren: neu erzeugen.
    Lost,
    /// Validierungsfehler beim Bildabholen: nur melden.
    Failed,
}

/// Ergebnis eines gezeichneten Frames.
pub struct FrameStats {
    /// Sichtbare Nodes (Culling).
    pub visible: usize,
    /// Sichtbare Kanteninstanzen (Schaefte plus Deko).
    pub edges: usize,
    /// LOD des Kantenpasses.
    pub edge_lod: EdgeLod,
    /// Gezeichnete Textquads (Glyphen).
    pub text_quads: usize,
    /// Gezeichnete Bilder (je Bild ein Draw-Call). `0` im Block-LOD.
    pub image_quads: usize,
    /// Der Zoom lag unter der Textschwelle: der Textpass blieb leer.
    pub text_suppressed: bool,
    /// CPU-Zeit fuer Culling-Upload, Kodieren und Submit (ohne VSync-Warten).
    pub cpu_ms: f64,
}

pub struct Renderer {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    instances: wgpu::Buffer,
    instance_capacity: usize,
    /// Kantenpass: Pipeline (Alpha-Blending) und Instanzbuffer.
    edge_pipeline: wgpu::RenderPipeline,
    edge_instances: wgpu::Buffer,
    edge_capacity: usize,
    /// Textpass: CPU-Pipeline, Atlas, Bind-Group (Gruppe 1) und Instanzbuffer.
    text: TextRenderer,
    atlas_texture: wgpu::Texture,
    text_pipeline: wgpu::RenderPipeline,
    text_bind_group: wgpu::BindGroup,
    text_instances: wgpu::Buffer,
    text_capacity: usize,
    /// Bildpass: Texturen je Bild-Objekt (Gruppe 1), Pipeline und
    /// Instanzbuffer. Gezeichnet wird zwischen Node- und Textpass, damit der
    /// Text oben auf dem Bild liegt.
    images: ImageCache,
    image_pipeline: wgpu::RenderPipeline,
    image_instances: wgpu::Buffer,
    image_capacity: usize,
    /// Medienverzeichnis des Stores, uebernommen aus der Szene
    /// ([`Scene::media_root`]). Bleibt stehen, wenn ein spaeterer
    /// Szenenaufbau keines mitgibt (Raumwechsel im selben Store) — dann
    /// bleibt der Pfad richtig.
    media_root: Option<PathBuf>,
    /// Zuletzt gemeldete Bildzahl: die Meldung laeuft nur bei Aenderung, nicht
    /// pro Frame.
    logged_images: usize,
    /// egui-Overlay: die Draw-Daten des naechsten Frames — Primitive,
    /// Bildbeschreibung und Textur-Deltas. `render` wendet die Deltas an und
    /// konsumiert die Draw-Daten mit `take`, danach sind sie verbraucht.
    overlay: Option<(
        Vec<egui::ClippedPrimitive>,
        egui_wgpu::ScreenDescriptor,
        egui::TexturesDelta,
    )>,
    /// egui-wgpu-Renderer; `None`, solange das Overlay aus ist.
    egui: Option<EguiRenderer>,
    clear: wgpu::Color,
    srgb: bool,
    info: wgpu::AdapterInfo,
}

impl Renderer {
    /// Baut Instanz, Surface, Adapter, Device und Pipeline.
    ///
    /// `display` ist der Display-Handle des Eventloops; ihn an die Instanz zu
    /// geben ist auf Wayland/GLES noetig, damit die Surface erzeugt werden
    /// kann.
    pub fn new(window: Arc<Window>, display: OwnedDisplayHandle) -> Result<Renderer, InitError> {
        let descriptor =
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display)).with_env();
        let instance = wgpu::Instance::new(descriptor);

        let surface = instance
            .create_surface(window.clone())
            .map_err(InitError::Surface)?;

        // Standard ist die sparsame GPU (Akku); WGPU_POWER_PREF uebersteuert.
        let power_preference =
            wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(InitError::Adapter)?;

        let info = adapter.get_info();
        // Nur die garantierten Limits anfordern, aber die Aufloesung des
        // Adapters uebernehmen (Swapchain kann groesser sein als 8192).
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("thoughtloom-render-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            }))
            .map_err(InitError::Device)?;

        // Validierungsfehler nicht verschlucken, sondern lesbar melden.
        device.on_uncaptured_error(Arc::new(|error: wgpu::Error| {
            eprintln!("thoughtloom-render: GPU-Fehler: {error}");
        }));

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|format| format.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or(InitError::NoSurfaceFormat)?;
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            *caps.present_modes.first().ok_or(InitError::NoPresentMode)?
        };
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto)
        };

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let srgb = format.is_srgb();
        let clear = {
            let c = color::BG0.to_target(srgb);
            wgpu::Color {
                r: c[0] as f64,
                g: c[1] as f64,
                b: c[2] as f64,
                a: 1.0,
            }
        };

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("thoughtloom-globals"),
            size: std::mem::size_of::<Globals>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("thoughtloom-globals-layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thoughtloom-globals-bindgroup"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("thoughtloom-rect-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("shader.wgsl"))),
        });

        let pipeline = build_pipeline(&device, &bind_group_layout, &shader, format);

        // Kantenpass: eigener Shader, aber dieselbe Globals-Bindgroup.
        let edge_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("thoughtloom-edge-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(edges::SHADER_WGSL)),
        });
        let edge_pipeline = build_edge_pipeline(&device, &bind_group_layout, &edge_shader, format);

        // Textpass: Systemschrift + Glyph-Atlas. Fehlt eine brauchbare
        // Schrift, ist das ein klarer Init-Fehler (siehe `text`-Modul), kein
        // stiller Verzicht auf Text.
        let text = TextRenderer::new().map_err(InitError::Text)?;
        let atlas_texture = text.create_atlas_texture(&device);
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("thoughtloom-text-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let text_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("thoughtloom-text-atlas-layout"),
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
        let text_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("thoughtloom-text-atlas-bindgroup"),
            layout: &text_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&atlas_sampler),
                },
            ],
        });
        let text_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("thoughtloom-text-shader"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(text::TEXT_QUAD_WGSL)),
        });
        let text_pipeline = build_text_pipeline(
            &device,
            &bind_group_layout,
            &text_bind_group_layout,
            &text_shader,
            format,
        );

        // Bildpass: dieselbe Globals-Bindgroup (Gruppe 0), je Bild eine eigene
        // Textur an Gruppe 1 (Layout aus dem Cache).
        let images = ImageCache::new(&device);
        let image_pipeline = build_image_pipeline(
            &device,
            &bind_group_layout,
            images.layout(),
            &shader,
            format,
        );

        // Wird beim ersten Frame auf die Groesse der Szene gebracht.
        let instances = create_instance_buffer(&device, 1);
        let edge_instances = create_edge_instance_buffer(&device, 1);
        let text_instances = create_text_instance_buffer(&device, 1);
        let image_instances = create_image_instance_buffer(&device, 1);

        Ok(Renderer {
            instance,
            surface,
            adapter,
            device,
            queue,
            config,
            pipeline,
            bind_group,
            globals,
            instances,
            instance_capacity: 1,
            edge_pipeline,
            edge_instances,
            edge_capacity: 1,
            text,
            atlas_texture,
            text_pipeline,
            text_bind_group,
            text_instances,
            text_capacity: 1,
            images,
            image_pipeline,
            image_instances,
            image_capacity: 1,
            media_root: None,
            logged_images: 0,
            overlay: None,
            egui: None,
            clear,
            srgb,
            info,
        })
    }

    /// Welche Schrift der Textpass geladen hat (fuer Startmeldung/Titel).
    pub fn font_label(&self) -> String {
        self.text.font_label()
    }

    /// Textpipeline (Schrift, Atlas, Layout-Cache) — nur lesend.
    ///
    /// Der Aufrufer misst damit die content-abgeleitete Zettelhoee
    /// ([`crate::text::TextRenderer::height_for_content`]), ohne dem Textpass
    /// den Atlas oder den Layout-Cache wegzunehmen.
    pub fn text(&self) -> &TextRenderer {
        &self.text
    }

    /// Adapter-/Treiberangaben fuer die Startmeldung.
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.info
    }

    /// `true`, wenn das Zielformat sRGB ist — dann muessen die Instanzfarben
    /// linear sein (siehe [`color::Rgb::to_target`]).
    pub fn is_srgb(&self) -> bool {
        self.srgb
    }

    /// Zielformat der Swapchain.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// wgpu-Device für egui-Renderer-Initialisierung.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Aktuelle Zeichenflaeche in logischen Renderereinheiten (Geraetepixel).
    pub fn viewport(&self) -> Viewport {
        Viewport::new(self.config.width as f64, self.config.height as f64)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Surface auf die neue Fenstergroesse setzen. `0` heisst minimiert und
    /// wird ignoriert (eine Swapchain der Breite 0 ist ungueltig).
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if width == self.config.width && height == self.config.height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    /// Surface-Config neu setzen (nach veralteter Konfiguration).
    pub fn reconfigure(&mut self) {
        self.surface.configure(&self.device, &self.config);
    }

    /// Verlorene Surface neu erzeugen.
    ///
    /// Das Format bleibt **klebrig**: die Instanzfarben sind einmal fuer den
    /// Farbraum des Zielformats gebacken (siehe [`color::Rgb::to_target`]).
    /// Ein stiller Formatwechsel wuerde sie falsch darstellen, deshalb wird
    /// ein nicht mehr unterstuetztes Format gemeldet statt uebernommen.
    pub fn recreate_surface(&mut self, window: Arc<Window>) -> Result<(), InitError> {
        let surface = self
            .instance
            .create_surface(window)
            .map_err(InitError::Surface)?;

        let caps = surface.get_capabilities(&self.adapter);
        if !caps.formats.contains(&self.config.format) {
            return Err(InitError::SurfaceFormatChanged {
                expected: self.config.format,
                available: caps.formats,
            });
        }

        self.surface = surface;
        self.surface.configure(&self.device, &self.config);
        Ok(())
    }

    /// egui-Overlay einschalten: erzeugt den egui-wgpu-Renderer mit Device und
    /// Zielformat dieses Renderers.
    pub fn enable_overlay(&mut self) {
        self.egui = Some(EguiRenderer::new(
            &self.device,
            self.config.format,
            egui_wgpu::RendererOptions::default(),
        ));
    }

    /// Die fertigen egui-Draw-Daten plus Textur-Deltas fuer den naechsten
    /// Frame setzen. Sie werden im naechsten `render` als letzter Pass-Schritt
    /// ueber den Canvas gezeichnet; die Deltas legt `render` selbst am
    /// egui-Renderer an, damit der Aufrufer keine egui-wgpu-Interna kennen
    /// muss.
    pub fn set_overlay(
        &mut self,
        primitives: Vec<egui::ClippedPrimitive>,
        descriptor: egui_wgpu::ScreenDescriptor,
        textures_delta: egui::TexturesDelta,
    ) {
        self.overlay = Some((primitives, descriptor, textures_delta));
    }

    /// Ein Renderpass: Kanten-, Node- und Textinstanzen aktualisieren,
    /// zeichnen, praesentieren.
    ///
    /// Die Sichtbarkeit (Culling) der Nodes liegt beim Aufrufer; hier kommen
    /// die bereits kompaktierten Node-Instanzen an. Die Kanten werden mit
    /// demselben Rand und LOD neu gebaut, der Text aus den sichtbaren Nodes
    /// und dem Glyph-Atlas. Die CPU-Zeit wird ab dem Vorliegen des
    /// Swapchain-Bildes gemessen, enthaelt also kein VSync-Warten.
    /// Liegt ein Overlay aus [`Renderer::set_overlay`] vor, werden seine
    /// Textur-Deltas vor dem Pass angelegt und die Draw-Daten zuletzt im
    /// **selben** Pass ueber den Canvas gezeichnet — kein zweiter Frame und
    /// kein zweiter Swapchain-Durchlauf.
    pub fn render(&mut self, scene: &mut Scene) -> Result<FrameStats, SurfaceIssue> {
        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Err(SurfaceIssue::Skipped)
            }
            wgpu::CurrentSurfaceTexture::Outdated => return Err(SurfaceIssue::Outdated),
            wgpu::CurrentSurfaceTexture::Lost => return Err(SurfaceIssue::Lost),
            wgpu::CurrentSurfaceTexture::Validation => return Err(SurfaceIssue::Failed),
        };

        let started = Instant::now();
        let visible = scene.visible.len();
        let target_is_srgb = self.srgb;
        // Erst im Zeichenblock gesetzt (jeder Pfad dort laeuft durch) und
        // danach fuer die Statistik gelesen — daher ohne Vorbelegung.
        let edge_count;
        let edge_lod;
        let quad_count;
        let text_suppressed;
        // Bildpass: Quads des Frames plus die Indizes ihrer Bild-Items (fuer
        // die Textur an Gruppe 1 im Draw-Call).
        let mut image_batch: Vec<image::ImageInstance> = Vec::new();
        let mut image_slots: Vec<usize> = Vec::new();
        // Nur im vollen LOD: im Block-LOD bleibt der Rollenblock — es wird
        // keine Textur angelegt und nichts dekodiert.
        let image_items = if scene.lod() == Lod::Framed {
            scene.visible_image_items()
        } else {
            Vec::new()
        };
        {
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            self.write_globals(scene);

            // 1. Kanten: sichtbarer Bereich plus LOD, in den vorhandenen
            //    Puffer. Ohne Store-Projektion bleibt die Liste leer.
            scene.rebuild_edges(self.viewport(), CULL_MARGIN_PX, target_is_srgb);
            let edge_slice = scene.edges.as_slice();
            edge_count = edge_slice.len();
            if edge_count > 0 {
                if edge_count > self.edge_capacity {
                    let capacity = edge_count.next_power_of_two().max(1024);
                    self.edge_instances = create_edge_instance_buffer(&self.device, capacity);
                    self.edge_capacity = capacity;
                }
                self.queue.write_buffer(
                    &self.edge_instances,
                    0,
                    bytemuck::cast_slice(edge_slice),
                );
            }
            edge_lod = scene.edges.lod;

            // 2. Nodes: die kompaktierte Sichtliste des Aufrufers.
            self.write_instances(&scene.visible);

            // 3. Bilder: Quads bauen (Textur je Bild aus dem Cache). Das
            //    Medienverzeichnis kommt aus der Szene und bleibt stehen
            //    (Raumwechsel im selben Store).
            if let Some(root) = scene.media_root() {
                if self.media_root.as_deref() != Some(root) {
                    self.media_root = Some(root.to_path_buf());
                }
            }
            if let Some(root) = self.media_root.as_deref() {
                for (index, item) in image_items.iter().enumerate() {
                    let abs = root.join(&item.rel);
                    let Some(entry) = self
                        .images
                        .get_or_load(&self.device, &self.queue, &item.oid, &abs)
                    else {
                        continue;
                    };
                    image_batch.push(image::instance(item, entry.size));
                    image_slots.push(index);
                }
            }
            if !image_batch.is_empty() {
                if image_batch.len() > self.image_capacity {
                    let capacity = image_batch.len().next_power_of_two().max(1024);
                    self.image_instances = create_image_instance_buffer(&self.device, capacity);
                    self.image_capacity = capacity;
                }
                self.queue
                    .write_buffer(&self.image_instances, 0, bytemuck::cast_slice(&image_batch));
            }

            // 4. Text: sichtbare Nodes -> Glyph-Quads -> Atlas.
            let zoom = scene.camera.zoom;
            let quads = self
                .text
                .build(scene.visible_text_items(), zoom, target_is_srgb);
            quad_count = quads.len();
            if quad_count > 0 {
                if quad_count > self.text_capacity {
                    let capacity = quad_count.next_power_of_two().max(1024);
                    self.text_instances = create_text_instance_buffer(&self.device, capacity);
                    self.text_capacity = capacity;
                }
                self.queue.write_buffer(
                    &self.text_instances,
                    0,
                    bytemuck::cast_slice(quads),
                );
            }
            text_suppressed = self.text.stats().suppressed;
            // Erst nach dem Bau hochladen: die in diesem Frame gerasterten
            // Glyphen sind genau der schmutzige Atlasbereich.
            self.text.upload_atlas(&self.queue, &self.atlas_texture);

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("thoughtloom-frame"),
                });
            // egui-Overlay versorgen, aber noch vor dem Renderpass: erst die
            // Textur-Deltas anlegen, dann die Puffer hochladen. `egui.render`
            // weiter unten zeichnet danach nur noch.
            let mut egui_cmd_bufs = Vec::new();
            let mut delta_free: Vec<egui::TextureId> = Vec::new();
            if let (Some(egui), Some((primitives, descriptor, delta))) =
                (self.egui.as_mut(), self.overlay.as_ref())
            {
                // Texturen zuerst anlegen; freigegeben wird erst nach dem
                // Submit (siehe unten) — eine hier noch benutzte Textur darf
                // nicht schon zerstoert sein.
                for (id, image_deltas) in &delta.set {
                    for image_delta in image_deltas {
                        egui.update_texture(&self.device, &self.queue, *id, image_delta);
                    }
                }
                delta_free.extend(delta.free.iter().copied());
                // Puffer egui-eigener Paint-Callbacks — sie gehoeren mit in
                // den Submit unter dem Pass.
                egui_cmd_bufs = egui.update_buffers(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    primitives,
                    descriptor,
                );
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("thoughtloom-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(self.clear),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                // `forget_lifetime` gibt den Pass als `RenderPass<'static>` aus
                // — nur den nimmt egui-wgpu an. Der Encoder wird erst nach dem
                // Block wieder angefasst (`finish`), also nach dem Drop des
                // Passes; die Laufzeitregel dahinter bleibt damit eingehalten.
                .forget_lifetime();
                // Kanten liegen unter den Nodes, ihre
                // Farben tragen Alpha — daher Alpha-Blending und zuerst.
                if edge_count > 0 {
                    pass.set_pipeline(&self.edge_pipeline);
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_vertex_buffer(0, self.edge_instances.slice(..));
                    // Sechs Vertices (zwei Dreiecke) je Kante.
                    pass.draw(0..6, 0..edge_count as u32);
                }
                if visible > 0 {
                    pass.set_pipeline(&self.pipeline);
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_vertex_buffer(0, self.instances.slice(..));
                    // Sechs Vertices (zwei Dreiecke) je Node.
                    pass.draw(0..6, 0..visible as u32);
                }
                // Bilder liegen ueber den Nodes und unter dem Text. Je Bild
                // ein Draw-Call: jedes haengt seine eigene Textur an Gruppe 1.
                if !image_slots.is_empty() {
                    pass.set_pipeline(&self.image_pipeline);
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_vertex_buffer(0, self.image_instances.slice(..));
                    for (slot, &index) in image_slots.iter().enumerate() {
                        let Some(entry) = self.images.get(image_items[index].oid.as_str()) else {
                            continue;
                        };
                        pass.set_bind_group(1, &entry.bind_group, &[]);
                        pass.draw(
                            0..image::IMAGE_QUADS_PER_INSTANCE,
                            slot as u32..slot as u32 + 1,
                        );
                    }
                }
                if quad_count > 0 {
                    pass.set_pipeline(&self.text_pipeline);
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_bind_group(1, &self.text_bind_group, &[]);
                    pass.set_vertex_buffer(0, self.text_instances.slice(..));
                    // Sechs Vertices je Glyph-Quad, Deckung aus dem Atlas.
                    pass.draw(0..text::TEXT_QUADS_PER_INSTANCE, 0..quad_count as u32);
                }
                // egui-Overlay als letzter Schritt: es malt ueber den Canvas
                // (`LoadOp::Clear` bleibt der erste Schritt). `take` verbraucht
                // die Draw-Daten; das Delta ist hier vollstaendig angewandt und
                // wird geleert, sonst bricht epaints Drop-Wache ab.
                if let (Some(egui), Some((primitives, descriptor, delta))) =
                    (self.egui.as_mut(), self.overlay.take())
                {
                    egui.render(&mut pass, &primitives, &descriptor);
                    let mut delta = delta;
                    delta.clear();
                }
            }
            // egui-Callback-Puffer (falls welche anfielen) vor den Frame.
            self.queue
                .submit(egui_cmd_bufs.into_iter().chain([encoder.finish()]));
            // Freigaben erst nach dem Submit: wgpu zerstoert eine Textur
            // aufgeschoben und submit-gebunden, aber eine Textur, die dieser
            // Pass noch benutzt, darf hier nicht wegfallen.
            if let Some(egui) = self.egui.as_mut() {
                for id in &delta_free {
                    egui.free_texture(id);
                }
            }
        }

        let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.queue.present(frame);
        if suboptimal {
            self.surface.configure(&self.device, &self.config);
        }

        let stats = FrameStats {
            visible,
            edges: edge_count,
            edge_lod,
            text_quads: quad_count,
            image_quads: image_slots.len(),
            text_suppressed,
            cpu_ms,
        };
        // Nur bei Aenderung melden (nicht pro Frame): so steht im Log, ob und
        // wie viele Bilder tatsaechlich gezeichnet wurden.
        if stats.image_quads != self.logged_images {
            eprintln!(
                "thoughtloom-render: {} Bild(er) gezeichnet",
                stats.image_quads
            );
            self.logged_images = stats.image_quads;
        }
        Ok(stats)
    }

    fn write_globals(&self, scene: &Scene) {
        let globals = Globals {
            center: [
                scene.camera.center.x as f32,
                scene.camera.center.y as f32,
            ],
            zoom: scene.camera.zoom as f32,
            framed: match scene.lod() {
                Lod::Framed => 1.0,
                Lod::Block => 0.0,
            },
            viewport: [self.config.width as f32, self.config.height as f32],
            srgb_flag: [if self.srgb { 1.0 } else { 0.0 }, 0.0],
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
    }

    fn write_instances(&mut self, visible: &[Instance]) {
        self.ensure_instance_capacity(visible.len());
        if visible.is_empty() {
            return;
        }
        self.queue
            .write_buffer(&self.instances, 0, bytemuck::cast_slice(visible));
    }

    /// Der Instanzbuffer fasst immer die zuletzt gebrauchte Anzahl; waechst
    /// die Szene, wird er einmal neu angelegt (kein Wachstum im Leerlauf).
    fn ensure_instance_capacity(&mut self, needed: usize) {
        if needed <= self.instance_capacity {
            return;
        }
        let capacity = needed.next_power_of_two().max(1024);
        self.instances = create_instance_buffer(&self.device, capacity);
        self.instance_capacity = capacity;
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    let capacity = capacity.max(1);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thoughtloom-instances"),
        size: capacity as wgpu::BufferAddress * INSTANCE_STRIDE,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_edge_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    let capacity = capacity.max(1);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thoughtloom-edge-instances"),
        size: capacity as wgpu::BufferAddress * EDGE_INSTANCE_STRIDE,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_text_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    let capacity = capacity.max(1);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thoughtloom-text-instances"),
        size: capacity as wgpu::BufferAddress * text::TEXT_INSTANCE_STRIDE,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_image_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    let capacity = capacity.max(1);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thoughtloom-image-instances"),
        size: capacity as wgpu::BufferAddress * image::IMAGE_INSTANCE_STRIDE,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn build_pipeline(
    device: &wgpu::Device,
    bind_group_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("thoughtloom-pipeline-layout"),
        bind_group_layouts: &[Some(bind_group_layout)],
        // Keine Immediates im Shader.
        immediate_size: 0,
    });

    let buffers = [Some(wgpu::VertexBufferLayout {
        array_stride: INSTANCE_STRIDE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_ATTRS,
    })];

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("thoughtloom-rect-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                // Kartei-Fokus (`dim`): der Fragmentshader senkt die Deckkraft
                // auf ~25 % — Replace wuerde das Alpha verwerfen, also
                // Alpha-Blending wie im Kanten- und Textpass.
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Kantenpipeline: derselbe Globals-Block (Gruppe 0), eigene Instanzattribute
/// und Alpha-Blending, weil die Kantenfarben Deckkraft tragen.
fn build_edge_pipeline(
    device: &wgpu::Device,
    globals_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("thoughtloom-edge-pipeline-layout"),
        bind_group_layouts: &[Some(globals_layout)],
        // Keine Immediates im Shader.
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("thoughtloom-edge-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(EDGE_INSTANCE_LAYOUT)],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Textpipeline: Globals (Gruppe 0) plus Glyph-Atlas (Gruppe 1), Quads aus
/// [`crate::text::TEXT_INSTANCE_LAYOUT`], Deckung als Alpha.
fn build_text_pipeline(
    device: &wgpu::Device,
    globals_layout: &wgpu::BindGroupLayout,
    atlas_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("thoughtloom-text-pipeline-layout"),
        bind_group_layouts: &[Some(globals_layout), Some(atlas_layout)],
        // Keine Immediates im Shader.
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("thoughtloom-text-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_text"),
            compilation_options: Default::default(),
            buffers: &[Some(text::TEXT_INSTANCE_LAYOUT)],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_text"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Bildpipeline: Globals (Gruppe 0) plus die Textur des Bildes (Gruppe 1),
/// Quads aus [`crate::image::IMAGE_INSTANCE_LAYOUT`], Alpha-Blending fuer die
/// Transparenz der Bilder (und die Kartei-Deckkraft).
fn build_image_pipeline(
    device: &wgpu::Device,
    globals_layout: &wgpu::BindGroupLayout,
    image_layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("thoughtloom-image-pipeline-layout"),
        bind_group_layouts: &[Some(globals_layout), Some(image_layout)],
        // Keine Immediates im Shader.
        immediate_size: 0,
    });

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("thoughtloom-image-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_image"),
            compilation_options: Default::default(),
            buffers: &[Some(image::IMAGE_INSTANCE_LAYOUT)],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_image"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Fehler beim Aufbau der GPU-Seite — jeder Fall nennt einen naechsten Schritt.
#[derive(Debug)]
pub enum InitError {
    Surface(wgpu::CreateSurfaceError),
    Adapter(wgpu::RequestAdapterError),
    Device(wgpu::RequestDeviceError),
    /// Keine brauchbare Systemschrift fuer den Textpass (siehe
    /// [`crate::text::TextInitError`]).
    Text(crate::text::TextInitError),
    NoSurfaceFormat,
    NoPresentMode,
    /// Nach einer verlorenen Surface kann der Adapter das eingebrannte
    /// Zielformat nicht mehr praesentieren.
    SurfaceFormatChanged {
        expected: wgpu::TextureFormat,
        available: Vec<wgpu::TextureFormat>,
    },
}

impl fmt::Display for InitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InitError::Surface(err) => write!(
                f,
                "Fenster-Surface liess sich nicht erzeugen: {err}\n\
                 \x20 Tipp: laeuft der Prozess auf einem Display (X11/Wayland)?"
            ),
            InitError::Adapter(err) => write!(
                f,
                "kein passender GPU-Adapter gefunden: {err}\n\
                 \x20 Tipp: Vulkan/GLES-Treiber pruefen; Backend mit WGPU_BACKEND \
                 (vulkan|gl|gles) festlegen"
            ),
            InitError::Device(err) => write!(
                f,
                "logisches GPU-Geraet liess sich nicht anlegen: {err}\n\
                 \x20 Tipp: Treiber aktualisieren oder WGPU_BACKEND wechseln"
            ),
            InitError::Text(err) => write!(
                f,
                "Textpipeline konnte nicht aufgebaut werden: {err}\n\
                 \x20 Tipp: Schriftart installieren (DejaVu/Noto) oder THOUGHTLOOM_FONT setzen"
            ),
            InitError::NoSurfaceFormat => write!(
                f,
                "der GPU-Adapter kann kein Format fuer dieses Fenster praesentieren\n\
                 \x20 Tipp: anderen Adapter erzwingen (WGPU_BACKEND, WGPU_POWER_PREF)"
            ),
            InitError::NoPresentMode => write!(
                f,
                "der GPU-Adapter meldet keinen Present-Modus fuer dieses Fenster"
            ),
            InitError::SurfaceFormatChanged {
                expected,
                available,
            } => write!(
                f,
                "der Adapter kann das eingebrannte Zielformat {expected:?} nach dem \
                 Surface-Verlust nicht mehr praesentieren (verfuegbar: {available:?})\n\
                 \x20 Tipp: Neustart; die Instanzfarben sind auf dieses Format gebacken"
            ),
        }
    }
}

impl std::error::Error for InitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            InitError::Surface(err) => Some(err),
            InitError::Adapter(err) => Some(err),
            InitError::Device(err) => Some(err),
            InitError::Text(err) => Some(err),
            InitError::NoSurfaceFormat
            | InitError::NoPresentMode
            | InitError::SurfaceFormatChanged { .. } => None,
        }
    }
}

#[cfg(test)]
mod shader_tests {
    /// Alle WGSL-Quellen muessen parsen und validieren — Shader-Fehler kaemen
    /// sonst erst zur Laufzeit auf der GPU beim Nutzer (Build prueft sie nicht).
    #[test]
    fn alle_wgsl_quellen_parsen_und_validieren() {
        let sources = [
            ("node", include_str!("shader.wgsl")),
            ("edge", crate::edges::SHADER_WGSL),
            ("text", crate::text::TEXT_QUAD_WGSL),
        ];
        for (name, source) in sources {
            let module = naga::front::wgsl::parse_str(source)
                .unwrap_or_else(|err| panic!("{name}-Shader parst nicht: {err:?}"));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|err| panic!("{name}-Shader validiert nicht: {err:?}"));
        }
    }
}
