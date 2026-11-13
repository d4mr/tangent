//! The parity harness of the Secant pixel gates (`underlay_parity_tests.rs`;
//! the space-switch motion and gradients will use it too): GPUI's real scene drawn by gpui_wgpu's own
//! shaders, Secant's drawn by Secant, both into a transparent `Bgra8Unorm`
//! target read back premultiplied, and a zero-tolerance comparison.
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
//! Set `TANGENT_PARITY_OUT=<dir>` to also write each pair and its
//! difference as PNGs.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AppContext as _, Bounds, DevicePixels, HeadlessAppContext, PlatformAtlas, PlatformHeadlessRenderer, PrimitiveBatch,
    Render, Scene, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions, px,
};
use gpui_wgpu::wgpu;
use image::RgbaImage;

const GPUI_SHADERS: &str = concat!(
    include_str!("../../../gpui-fork/crates/gpui_wgpu/src/shaders.wgsl"),
    include_str!("../../../gpui-fork/crates/gpui_wgpu/src/shaders_storage.wgsl"),
);

pub(crate) const WIDTH: f32 = 1280.0;
pub(crate) const HEIGHT: f32 = 800.0;

// ---- the wgpu reference ----------------------------------------------------

/// The gated surfaces draw no glyphs or images; an atlas that holds nothing.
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
pub(crate) struct WgpuReference {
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
        anyhow::ensure!(unsupported == 0, "the reference draws quads and shadows only");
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
                    _ => anyhow::bail!("the reference draws quads and shadows only"),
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
pub(crate) struct SecantTarget {
    context: secant::gpu::GpuContext,
    renderer: secant::gpu::Renderer,
}

impl SecantTarget {
    pub(crate) fn new() -> anyhow::Result<Self> {
        use secant::gpu::wgpu;
        let context = secant::gpu::GpuContext::new().map_err(anyhow::Error::msg)?;
        let renderer = secant::gpu::Renderer::new(&context.device, wgpu::TextureFormat::Bgra8Unorm);
        Ok(Self { context, renderer })
    }

    /// One frame of `ui`, laid out as the product lays it out: on GPUI's
    /// device pixels at `scale`.
    pub(crate) fn draw(&mut self, ui: &mut secant::Ui, width: f32, height: f32, scale: f32) -> RgbaImage {
        use secant::gpu::wgpu;
        let device = &self.context.device;
        let queue = &self.context.queue;
        ui.set_rounding(secant::Rounding::DevicePixels { scale });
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

/// A Secant `Ui` drawing one tree, rebuilt from `tree` each frame.
pub(crate) fn tree_ui(tree: impl Fn() -> secant::El + 'static) -> secant::Ui {
    secant::Ui::new(
        secant::prelude::ThemeSpec {
            seed: secant::prelude::Seed::new(0.26, 0.7, 265.0),
            appearance: secant::prelude::Appearance::Dark,
        },
        move |_| tree(),
    )
}

// ---- the GPUI side ---------------------------------------------------------

/// A headless GPUI app whose one window, `WIDTH` x `HEIGHT`, shows a `V` and
/// is drawn by the [`WgpuReference`].
pub(crate) struct Gpui<V: 'static> {
    cx: HeadlessAppContext,
    window: WindowHandle<V>,
}

impl<V: Render + 'static> Gpui<V> {
    pub(crate) fn new(view: impl FnOnce() -> V + 'static) -> anyhow::Result<Self> {
        let reference = Rc::new(RefCell::new(WgpuReference::new()?));
        // The gated surfaces draw no text; a test thread cannot make
        // MacPlatform.
        let text_system = Arc::new(gpui::NoopTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(crate::icons::IconAssets), move || {
            Ok(Some(Box::new(Reference(reference.clone())) as Box<dyn PlatformHeadlessRenderer>))
        });
        let window = cx.update(|cx| {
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
                move |_, cx| cx.new(|_| view()),
            )
        })?;
        Ok(Self { cx, window })
    }

    /// The real GPUI render at `scale`, cropped to the drawn area (the test
    /// window's target is always 2x).
    pub(crate) fn draw(&mut self, scale: f32) -> anyhow::Result<RgbaImage> {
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
pub(crate) struct Difference {
    pub pixels: usize,
    pub worst: u8,
    pub first: Option<(u32, u32, [u8; 4], [u8; 4])>,
}

pub(crate) fn compare(gpui: &RgbaImage, secant: &RgbaImage) -> Difference {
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
    let dir = PathBuf::from(std::env::var_os("TANGENT_PARITY_OUT")?);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub(crate) fn write(name: &str, gpui: &RgbaImage, secant: &RgbaImage) {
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

/// A gate's running report: one line per comparison, failing at the end
/// if any differed.
#[derive(Default)]
pub(crate) struct Report {
    lines: Vec<String>,
    failed: usize,
}

impl Report {
    pub(crate) fn record(&mut self, name: &str, scale: f32, gpui: &RgbaImage, secant: &RgbaImage) -> Difference {
        let difference = compare(gpui, secant);
        write(name, gpui, secant);
        let painted = gpui.pixels().filter(|p| p.0[3] > 0).count();
        if difference.pixels > 0 {
            self.failed += 1;
        }
        self.lines.push(format!(
            "{name:<40} {scale}x  {:>8} of {:>8} painted pixels differ, worst {} levels{}",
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

    pub(crate) fn finish(self, what: &str) {
        eprintln!("{what}:\n  {}", self.lines.join("\n  "));
        assert_eq!(self.failed, 0, "{} of {} {what} differ (report above)", self.failed, self.lines.len());
    }
}
