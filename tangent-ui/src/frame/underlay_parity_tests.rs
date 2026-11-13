//! The underlay parity gate (P1, `docs/secant-migration-plan.md`).
//!
//! The product's GPUI underlay ([`UnderlayFrame`], its real render) is drawn
//! with gpui_wgpu's own shader, and the Secant underlay
//! (`secant_underlay.rs`) is drawn by Secant, from the same facts and theme;
//! every pixel of every fixture and of every frame of two motion sequences
//! must match exactly, alpha included. Zero tolerance: this is the frame
//! fill and the island elevation, the protected gradient (`docs/motion.md`).
//!
//! The wgpu reference. The render harness draws through gpui_apple's Metal
//! renderer, not what ships, and gpui_wgpu's `WgpuHeadlessRenderer` cannot
//! run on macOS (its instance asks for Vulkan or GL only, so it finds no
//! adapter). [`WgpuReference`] therefore draws GPUI's scene with the
//! product's pieces directly: the shader text is `gpui_wgpu/src/shaders.wgsl`
//! plus `shaders_storage.wgsl` (included from the fork, not copied), on
//! Metal through the same wgpu version, with the product's pipeline state
//! for a transparent macOS surface (`ALPHA_BLENDING`, non-premultiplied
//! globals, `Bgra8Unorm`, triangle strips) and the product's frame
//! (`scene.batches()` in order, cleared to transparent). Because the clear is
//! the product's own, alpha is read directly; no recovery pass is needed.
//!
//! Run with `cargo test --features underlay-parity underlay_parity`. Set
//! `TANGENT_UNDERLAY_PARITY_OUT=<dir>` to also write each pair and its
//! difference as PNGs.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AppContext as _, Bounds, DevicePixels, HeadlessAppContext, PlatformAtlas, PlatformHeadlessRenderer, PrimitiveBatch,
    Scene, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, px,
};
use gpui_wgpu::wgpu;
use image::RgbaImage;

use super::secant_underlay;
use super::underlay::{UnderlayFacts, UnderlayFrame, UnderlayPaint};
use crate::state::WindowState;
use crate::theme::{Appearance, PRESETS, SpaceTheme, Theme};

const GPUI_SHADERS: &str = concat!(
    include_str!("../../../gpui-fork/crates/gpui_wgpu/src/shaders.wgsl"),
    include_str!("../../../gpui-fork/crates/gpui_wgpu/src/shaders_storage.wgsl"),
);

const WIDTH: f32 = 1280.0;
const HEIGHT: f32 = 800.0;

// ---- the wgpu reference ----------------------------------------------------

/// The underlay draws no glyphs or images; an atlas that holds nothing.
struct NoAtlas;

impl PlatformAtlas for NoAtlas {
    fn get_or_insert_with<'a>(
        &self,
        _key: gpui::AtlasKey,
        _build: &mut dyn FnMut() -> anyhow::Result<Option<(gpui::Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<gpui::AtlasTile>> {
        Ok(None)
    }

    fn remove(&self, _key: &gpui::AtlasKey) {}
}

/// GPUI's quads and shadows exactly as the product's `WgpuRendererCore`
/// draws them into a transparent surface on macOS (see the module doc).
struct WgpuReference {
    device: wgpu::Device,
    queue: wgpu::Queue,
    quads: wgpu::RenderPipeline,
    shadows: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
}

/// `GlobalParams` in shaders.wgsl.
#[repr(C)]
#[derive(Clone, Copy)]
struct Globals {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    pad: u32,
}

fn bytes_of<T: Copy>(items: &[T]) -> &[u8] {
    // Safety: the scene's primitives are `#[repr(C)]` plain data, uploaded
    // to the GPU as bytes exactly like this by gpui_wgpu.
    unsafe { std::slice::from_raw_parts(items.as_ptr().cast::<u8>(), std::mem::size_of_val(items)) }
}

impl WgpuReference {
    fn new() -> anyhow::Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
        });
        let adapter = gpui::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
        let (device, queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpui_shaders"),
            source: wgpu::ShaderSource::Wgsl(GPUI_SHADERS.into()),
        });
        // macOS: the transparent mode is PostMultiplied, so the product
        // blends straight alpha (wgpu_renderer.rs `blend_mode`).
        let target = wgpu::ColorTargetState {
            format: wgpu::TextureFormat::Bgra8Unorm,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let pipeline = |name: &str, vs: &str, fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    targets: &[Some(target.clone())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
                multiview_mask: None,
                cache: None,
            })
        };
        let quads = pipeline("quads", "vs_quad", "fs_quad");
        let shadows = pipeline("shadows", "vs_shadow", "fs_shadow");
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self { device, queue, quads, shadows, globals })
    }

    fn instances<T: Copy>(&self, pipeline: &wgpu::RenderPipeline, items: &[T]) -> Option<(wgpu::BindGroup, wgpu::BindGroup)> {
        if items.is_empty() {
            return None;
        }
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("instances"),
            size: std::mem::size_of_val(items) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buffer, 0, bytes_of(items));
        let globals = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: self.globals.as_entire_binding() }],
        });
        let data = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("instances"),
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        Some((globals, data))
    }

    /// Premultiplied RGBA, as the product's surface holds it.
    fn draw(&mut self, scene: &Scene, size: gpui::Size<DevicePixels>) -> anyhow::Result<RgbaImage> {
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        let unsupported = scene.paths.len()
            + scene.underlines.len()
            + scene.monochrome_sprites.len()
            + scene.subpixel_sprites.len()
            + scene.polychrome_sprites.len()
            + scene.surfaces.len()
            + scene.backdrop_blurs.len();
        anyhow::ensure!(unsupported == 0, "the underlay reference draws quads and shadows only");
        let globals = Globals { viewport_size: [width as f32, height as f32], premultiplied_alpha: 0, pad: 0 };
        self.queue.write_buffer(&self.globals, 0, bytes_of(&[globals]));
        let quads = self.instances(&self.quads, &scene.quads);
        let shadows = self.instances(&self.shadows, &scene.shadows);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reference target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            for batch in scene.batches() {
                let (pipeline, groups, range) = match batch {
                    PrimitiveBatch::Quads(range) => (&self.quads, &quads, range),
                    PrimitiveBatch::Shadows(range) => (&self.shadows, &shadows, range),
                    _ => anyhow::bail!("the underlay reference draws quads and shadows only"),
                };
                let Some((globals, data)) = groups else { continue };
                if range.is_empty() {
                    continue;
                }
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, globals, &[]);
                pass.set_bind_group(1, data, &[]);
                pass.draw(0..4, range.start as u32..range.end as u32);
            }
        }
        let row = width * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let submission = self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: None })
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        receiver.recv()??;
        let mapped = buffer.slice(..).get_mapped_range()?;
        let mut rgba = Vec::with_capacity((row * height) as usize);
        for line in mapped.chunks_exact(padded as usize) {
            for bgra in line[..row as usize].chunks_exact(4) {
                rgba.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
            }
        }
        drop(mapped);
        RgbaImage::from_raw(width, height, rgba).ok_or_else(|| anyhow::anyhow!("readback size"))
    }
}

/// The reference as the headless app's renderer, so `render_to_image` hands
/// it the window's real scene.
struct Reference(Rc<RefCell<WgpuReference>>);

impl PlatformHeadlessRenderer for Reference {
    fn render_scene_to_image(&mut self, scene: &Scene, size: gpui::Size<DevicePixels>) -> anyhow::Result<RgbaImage> {
        self.0.borrow_mut().draw(scene, size)
    }

    fn render_scene(&mut self, _scene: &Scene, _size: gpui::Size<DevicePixels>) -> anyhow::Result<()> {
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        Arc::new(NoAtlas)
    }
}

// ---- the Secant side -------------------------------------------------------

/// Secant's renderer into the same kind of target (`Bgra8Unorm`, cleared to
/// transparent), read back premultiplied as the surface holds it.
struct SecantTarget {
    context: secant::gpu::GpuContext,
    renderer: secant::gpu::Renderer,
    ui: secant::Ui,
}

impl SecantTarget {
    fn new() -> anyhow::Result<Self> {
        use secant::gpu::wgpu;
        let context = secant::gpu::GpuContext::new().map_err(anyhow::Error::msg)?;
        let renderer = secant::gpu::Renderer::new(&context.device, wgpu::TextureFormat::Bgra8Unorm);
        Ok(Self { context, renderer, ui: secant_underlay::new_ui(2.0) })
    }

    fn draw(&mut self, paint: UnderlayPaint, width: f32, height: f32, scale: f32) -> RgbaImage {
        self.draw_tree(paint, width, height, scale, None)
    }

    /// With `tree`, draw that element instead of the underlay's own (the
    /// gate's self-test).
    fn draw_tree(
        &mut self,
        paint: UnderlayPaint,
        width: f32,
        height: f32,
        scale: f32,
        tree: Option<secant::El>,
    ) -> RgbaImage {
        use secant::gpu::wgpu;
        let device = &self.context.device;
        let queue = &self.context.queue;
        let mut alternative;
        let ui = match tree {
            Some(tree) => {
                let tree = RefCell::new(Some(tree));
                alternative = secant::Ui::new(
                    secant::prelude::ThemeSpec {
                        seed: secant::prelude::Seed::new(0.26, 0.7, 265.0),
                        appearance: secant::prelude::Appearance::Dark,
                    },
                    move |_| tree.borrow_mut().take().unwrap_or_else(secant::prelude::el),
                );
                &mut alternative
            }
            None => &mut self.ui,
        };
        // Every tree here, the underlay's own or a self-test variant, lays
        // out as the product's does: on GPUI's device pixels at this scale.
        ui.set_rounding(secant::Rounding::DevicePixels { scale });
        ui.provide(paint);
        let scene = ui.frame(width, height, 0.0);
        let (px_width, px_height) = ((width * scale).round() as u32, (height * scale).round() as u32);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("secant target"),
            size: wgpu::Extent3d { width: px_width, height: px_height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.renderer.render(device, queue, &mut encoder, &view, (width, height), scale, scene, Some([0.0; 4]));
        let row = px_width * 4;
        let padded = row.div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("secant readback"),
            size: (padded * px_height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(px_height) },
            },
            wgpu::Extent3d { width: px_width, height: px_height, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device.poll(wgpu::PollType::wait_indefinitely()).expect("the Secant device answers");
        receiver.recv().expect("a map result").expect("the readback maps");
        let mapped = buffer.slice(..).get_mapped_range();
        let mut rgba = Vec::with_capacity((row * px_height) as usize);
        for line in mapped.chunks_exact(padded as usize) {
            for bgra in line[..row as usize].chunks_exact(4) {
                rgba.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
            }
        }
        drop(mapped);
        RgbaImage::from_raw(px_width, px_height, rgba).expect("readback size")
    }
}

// ---- the GPUI side ---------------------------------------------------------

struct Gpui {
    cx: HeadlessAppContext,
    window: WindowHandle<UnderlayFrame>,
    state: Rc<RefCell<WindowState>>,
    theme: Rc<RefCell<Theme>>,
}

impl Gpui {
    fn new() -> anyhow::Result<Self> {
        let reference = Rc::new(RefCell::new(WgpuReference::new()?));
        // The underlay draws no text; a test thread cannot make MacPlatform.
        let text_system = Arc::new(gpui::NoopTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(crate::icons::IconAssets), move || {
            Ok(Some(Box::new(Reference(reference.clone())) as Box<dyn PlatformHeadlessRenderer>))
        });
        let state = Rc::new(RefCell::new(WindowState::new(WIDTH as f64, HEIGHT as f64, std::ptr::null_mut(), None, None)));
        let theme = Rc::new(RefCell::new(Theme::default_dark()));
        let window = {
            let (state, theme) = (state.clone(), theme.clone());
            cx.update(|cx| {
                cx.open_window(
                    WindowOptions {
                        // Off every display: drawn by the reference, never shown.
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(-20000.0), px(-20000.0)),
                            gpui::size(px(WIDTH), px(HEIGHT)),
                        ))),
                        titlebar: None,
                        focus: false,
                        show: true,
                        window_background: WindowBackgroundAppearance::Transparent,
                        ..Default::default()
                    },
                    move |_, cx| cx.new(|_| UnderlayFrame::new(state, theme)),
                )
            })?
        };
        Ok(Self { cx, window, state, theme })
    }

    /// The real GPUI render of `state` and `theme` at `scale`, cropped to the
    /// drawn area (the test window's target is always 2x).
    fn draw(&mut self, scale: f32) -> anyhow::Result<RgbaImage> {
        self.cx.update_window(self.window.into(), |_, window, cx| {
            window.set_scale_factor(scale);
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        self.cx.run_until_parked();
        let image = self.cx.update_window(self.window.into(), |_, window, _| window.render_to_image())??;
        let (width, height) = ((WIDTH * scale).round() as u32, (HEIGHT * scale).round() as u32);
        Ok(image::imageops::crop_imm(&image, 0, 0, width, height).to_image())
    }
}

// ---- the comparison --------------------------------------------------------

#[derive(Debug, Default)]
struct Difference {
    pixels: usize,
    worst: u8,
    first: Option<(u32, u32, [u8; 4], [u8; 4])>,
}

fn compare(gpui: &RgbaImage, secant: &RgbaImage) -> Difference {
    assert_eq!(gpui.dimensions(), secant.dimensions(), "the two targets are the same size");
    let mut difference = Difference::default();
    for (x, y, want) in gpui.enumerate_pixels() {
        let got = secant.get_pixel(x, y);
        if want != got {
            difference.pixels += 1;
            let worst = (0..4).map(|c| want.0[c].abs_diff(got.0[c])).max().unwrap_or(0);
            difference.worst = difference.worst.max(worst);
            difference.first.get_or_insert((x, y, want.0, got.0));
        }
    }
    difference
}

fn out_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("TANGENT_UNDERLAY_PARITY_OUT")?);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn write(name: &str, gpui: &RgbaImage, secant: &RgbaImage) {
    let Some(dir) = out_dir() else { return };
    let _ = gpui.save(dir.join(format!("{name}_gpui.png")));
    let _ = secant.save(dir.join(format!("{name}_secant.png")));
    let diff = RgbaImage::from_fn(gpui.width(), gpui.height(), |x, y| {
        let (a, b) = (gpui.get_pixel(x, y), secant.get_pixel(x, y));
        let d = (0..4).map(|c| a.0[c].abs_diff(b.0[c])).max().unwrap_or(0);
        if d == 0 { image::Rgba([0, 0, 0, 255]) } else { image::Rgba([255, 255u8.saturating_sub(d.saturating_mul(32)), 0, 255]) }
    });
    let _ = diff.save(dir.join(format!("{name}_diff.png")));
}

struct Gate {
    gpui: Gpui,
    secant: SecantTarget,
    report: Vec<String>,
    failed: usize,
}

impl Gate {
    fn new() -> Self {
        Self {
            gpui: Gpui::new().expect("the GPUI reference starts"),
            secant: SecantTarget::new().expect("a Secant device"),
            report: Vec::new(),
            failed: 0,
        }
    }

    fn set(&mut self, state: WindowState, theme: Theme) {
        *self.gpui.state.borrow_mut() = state;
        *self.gpui.theme.borrow_mut() = theme;
    }

    fn paint(&self) -> UnderlayPaint {
        let state = self.gpui.state.borrow();
        let theme = self.gpui.theme.borrow();
        UnderlayPaint::new(&UnderlayFacts::capture(&state, &theme), &theme)
    }

    /// Draw the current state both ways and record the comparison.
    fn check(&mut self, name: &str, scale: f32) -> Difference {
        let gpui = self.gpui.draw(scale).expect("GPUI draws");
        let secant = self.secant.draw(self.paint(), WIDTH, HEIGHT, scale);
        let difference = compare(&gpui, &secant);
        write(name, &gpui, &secant);
        let painted = gpui.pixels().filter(|p| p.0[3] > 0).count();
        if difference.pixels > 0 {
            self.failed += 1;
        }
        self.report.push(format!(
            "{name:<34} {scale}x  {:>8} of {:>8} painted pixels differ, worst {} levels{}",
            difference.pixels,
            painted,
            difference.worst,
            difference
                .first
                .map(|(x, y, want, got)| format!(", first at ({x}, {y}): gpui {want:?} secant {got:?}"))
                .unwrap_or_default()
        ));
        difference
    }

    fn finish(self, what: &str) {
        eprintln!("{what}:\n  {}", self.report.join("\n  "));
        assert_eq!(self.failed, 0, "{} of {} {what} differ (report above)", self.failed, self.report.len());
    }
}

fn state() -> WindowState {
    WindowState::new(WIDTH as f64, HEIGHT as f64, std::ptr::null_mut(), None, None)
}

fn preset(name: &str) -> SpaceTheme {
    PRESETS.iter().find(|preset| preset.name == name).expect("a preset").space_theme()
}

/// A three-seed dark gradient and a two-seed light one: the frame fill is a
/// sliced Oklab gradient only for multi-seed themes.
fn gradient_dark() -> SpaceTheme {
    SpaceTheme {
        seed_colors: vec![
            crate::oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
            crate::oklch::constrain(0.28, 0.85, 152.0).to_hsla(),
            crate::oklch::constrain(0.26, 0.85, 15.0).to_hsla(),
        ],
        grain: 0.0,
        appearance: Appearance::Dark,
        translucency: 0.0,
    }
}

fn gradient_light(translucency: f32) -> SpaceTheme {
    SpaceTheme {
        seed_colors: vec![
            crate::oklch::constrain(0.90, 0.40, 75.0).to_hsla(),
            crate::oklch::constrain(0.86, 0.55, 205.0).to_hsla(),
        ],
        grain: 0.0,
        appearance: Appearance::Light,
        translucency,
    }
}

#[test]
fn underlay_parity_fixtures_match_pixel_for_pixel() {
    let mut gate = Gate::new();
    let themes: Vec<(&str, SpaceTheme)> = vec![
        ("midnight", preset("Midnight")),
        ("linen", preset("Linen")),
        ("gradient_dark", gradient_dark()),
        ("gradient_light", gradient_light(0.0)),
        ("gradient_translucent", gradient_light(0.6)),
    ];
    for (theme_name, space_theme) in &themes {
        let theme = Theme::resolve(space_theme);
        let cases: Vec<(&str, Box<dyn Fn(&mut WindowState)>)> = vec![
            ("flush", Box::new(|_| {})),
            ("receded", Box::new(|s: &mut WindowState| s.peek_recede = 0.37)),
            ("wide_sidebar", Box::new(|s: &mut WindowState| s.sidebar_width = px(263.5))),
            ("landing", Box::new(|s: &mut WindowState| s.empty_state = true)),
            ("fullscreen", Box::new(|s: &mut WindowState| s.fullscreen = true)),
        ];
        for (case, apply) in &cases {
            for scale in [2.0, 1.0, 1.5] {
                let mut s = state();
                apply(&mut s);
                gate.set(s, theme.clone());
                gate.check(&format!("{theme_name}_{case}_{scale}x"), scale);
            }
        }
    }
    gate.finish("underlay fixtures");
}

/// Frame for frame through the two motions the underlay carries: the Peek
/// recede (the plate follows the live `peek_recede`) and theme travel (the
/// overlay writes `Theme::lerp(from, to, t)` into the shared theme each
/// frame; the underlay paints whatever is there).
#[test]
fn underlay_parity_sequences_match_frame_for_frame() {
    let mut gate = Gate::new();
    let theme = Theme::resolve(&gradient_dark());
    for frame in 0..=24 {
        let mut s = state();
        s.peek_recede = frame as f32 / 24.0;
        gate.set(s, theme.clone());
        gate.check(&format!("recede_{frame:02}"), 2.0);
    }
    let (from, to) = (Theme::resolve(&gradient_dark()), Theme::resolve(&gradient_light(0.3)));
    for frame in 0..=20 {
        let t = super::anim::eased_out_cubic(frame as f32 / 20.0);
        gate.set(state(), Theme::lerp(&from, &to, t));
        gate.check(&format!("travel_{frame:02}"), 2.0);
    }
    gate.finish("underlay sequence frames");
}

/// The gate is trusted only after it fails on purpose: a one-step change to
/// the plate's lightness, the default (perceptual) gradient mix, and the
/// exact shadow falloff are each caught; and the reference keeps real alpha
/// (a translucent frame reads back translucent, not opaque over black).
#[test]
fn underlay_parity_gate_fails_on_purpose() {
    use secant::prelude::*;
    let mut gate = Gate::new();
    let theme = Theme::resolve(&gradient_light(0.6));
    gate.set(state(), theme.clone());
    let gpui = gate.gpui.draw(2.0).expect("GPUI draws");
    let paint = gate.paint();
    assert!(gpui.get_pixel(4, 4).0[3] < 250, "the reference reads the frame's real alpha: {:?}", gpui.get_pixel(4, 4));
    assert_eq!(compare(&gpui, &gate.secant.draw(paint.clone(), WIDTH, HEIGHT, 2.0)).pixels, 0, "the baseline matches");

    let mut lighter = paint.clone();
    if let Some(plate) = &mut lighter.plate {
        plate.color.l += 1.0 / 255.0;
    }
    assert!(compare(&gpui, &gate.secant.draw(lighter, WIDTH, HEIGHT, 2.0)).pixels > 0, "a one-step plate change is caught");

    // The same tree with one thing changed each: the frame's gradients in
    // Secant's own (perceptual) mix, then the plate's shadow with Secant's
    // exact falloff. Everything else is the underlay's own element.
    let frame_only = UnderlayPaint { plate: None, ..paint.clone() };
    let plate_only = UnderlayPaint { frame: Vec::new(), ..paint.clone() };
    let perceptual = stack().fill_width().fill_height().child(column().inset(0.0).children(paint.frame.iter().map(
        |(slice, weight)| {
            let fill: Fill = match *slice {
                crate::theme::FrameSlice::Solid(c) => Paint::hsla(c.h, c.s, c.l, c.a).into(),
                crate::theme::FrameSlice::Gradient([(c0, p0), (c1, p1)]) => Gradient::linear(180.0)
                    .undithered()
                    .stop(p0, Paint::hsla(c0.h, c0.s, c0.l, c0.a))
                    .stop(p1, Paint::hsla(c1.h, c1.s, c1.l, c1.a))
                    .into(),
            };
            el().fill_width().grow_by(*weight).shrink(1.0).basis(0.0).fill(fill)
        },
    )));
    let perceptual = stack().fill_width().fill_height().child(perceptual).child(secant_underlay::element(&plate_only));
    assert!(
        compare(&gpui, &gate.secant.draw_tree(paint.clone(), WIDTH, HEIGHT, 2.0, Some(perceptual))).pixels > 0,
        "the perceptual gradient mix is caught"
    );
    let plate = paint.plate.clone().expect("a plate in the flush layout");
    let (x, y, w, h) = plate.rect;
    let exact = stack().fill_width().fill_height().child(secant_underlay::element(&frame_only)).child(
        el().left(x)
            .top(y)
            .size(w, h)
            .radius(plate.radius)
            .fill(Paint::hsla(plate.color.h, plate.color.s, plate.color.l, 1.0))
            .shadow(Shadow::drop(1.0, 6.0).paint(Paint::black(0.25)).show_under()),
    );
    assert!(
        compare(&gpui, &gate.secant.draw_tree(paint, WIDTH, HEIGHT, 2.0, Some(exact))).pixels > 0,
        "the exact shadow falloff is caught"
    );
}
