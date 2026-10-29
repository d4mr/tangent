//! Dev-only headless renderer: the production chrome, mounted on fixture
//! state in offscreen Metal windows, read back to PNG (docs/render-surface.md).
//! Compiled only with the `render-harness` feature, driven by
//! `examples/render_surface.rs` through `scripts/render-surface.sh`; never
//! part of the product.
//!
//! A real window is three layers (frame.rs module doc, "sandwich"): the
//! underlay (frame fill + island plate), the pages (native), and the overlay
//! ([`BrowserFrame`]), with the Peek page's native layer above all three.
//! Both GPUI surfaces render here in their own offscreen window over one
//! shared `WindowState`; the native layers are stood in for by flat page
//! mocks placed where the host would put them (the content hole, and the
//! Peek presentation report), so the composite reads like the real window.
//!
//! Time is deterministic: GPUI timers run on the test dispatcher's clock,
//! and `Instant::now()` (every chrome motion's clock) is frozen and stepped
//! by the clock interposer `render_surface_clock.c`, which the script
//! injects. Without it frames fall back to real sleeps and say so.

use super::*;
use crate::state::{
    BROWSER, DownloadRow, LibrarySection, PeekPresentationReport, Png, ProfileKey, Space, Tab, TabKey,
};
use crate::theme::{PRESETS, SpaceTheme};
use gpui::{VisualTestAppContext, WindowBackgroundAppearance};
use image::{Rgba, RgbaImage};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

/// Every named surface: what to open on the mounted frame, and the region
/// worth looking at (`None` = the whole window).
pub const SURFACES: &[&str] = &[
    "whole_window",
    "sidebar",
    "top_bar",
    "site_menu",
    "command_bar",
    "peek",
    "library_media",
    "library_downloads",
    "library_spaces",
    "space_create",
    "theme_picker",
    "landing",
];

/// What the caller asked for (parsed by the example's `main`).
pub struct Request {
    pub surface: String,
    pub fixture: Fixture,
    /// Preset names; one render set per theme.
    pub themes: Vec<String>,
    pub frames: usize,
    pub dt_ms: u64,
    /// Time from the open to the single frame of a still render.
    pub settle_ms: u64,
    pub out: PathBuf,
    /// Crop in window points `(x, y, w, h)`; overrides the surface default.
    pub crop: Option<(f32, f32, f32, f32)>,
    pub full: bool,
}

#[derive(Deserialize)]
#[serde(default)]
pub struct Fixture {
    pub width: f64,
    pub height: f64,
    pub spaces: Vec<FixtureSpace>,
    pub tabs: Vec<FixtureTab>,
    pub active_tab: usize,
    pub sidebar_width: Option<f32>,
    /// No tabs: Landing.
    pub empty: bool,
    /// The flat page mock's colour, `#rrggbb`.
    pub page_color: String,
    /// The desktop seen through translucent glass, `#rrggbb`.
    pub backdrop_color: String,
    /// The Library's downloads, newest first.
    pub downloads: Vec<FixtureDownload>,
}

#[derive(Deserialize, Clone)]
pub struct FixtureDownload {
    pub filename: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub hours_ago: f64,
}

#[derive(Deserialize, Clone)]
pub struct FixtureSpace {
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default = "default_theme")]
    pub theme: String,
}

#[derive(Deserialize, Clone)]
pub struct FixtureTab {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub audible: bool,
    /// Index into `spaces`; the first space is the active one.
    #[serde(default)]
    pub space: usize,
}

fn default_theme() -> String {
    "Midnight".into()
}

impl Default for Fixture {
    fn default() -> Self {
        let tab = |title: &str, url: &str| FixtureTab {
            title: title.into(),
            url: url.into(),
            loading: false,
            audible: false,
            space: 0,
        };
        let download = |filename: &str, host: &str, hours_ago: f64| FixtureDownload {
            filename: filename.into(),
            host: host.into(),
            hours_ago,
        };
        Self {
            width: 1440.0,
            height: 900.0,
            spaces: ["Work", "Personal", "Reading"]
                .iter()
                .zip(["Midnight", "Pine", "Linen"])
                .map(|(name, theme)| FixtureSpace {
                    name: (*name).into(),
                    icon: String::new(),
                    theme: theme.into(),
                })
                .collect(),
            tabs: vec![
                tab("Inbox (3) — Mail", "https://mail.example.com/inbox"),
                tab("Tangent design review — Docs", "https://docs.example.com/d/tangent"),
                tab("The Rust Programming Language", "https://doc.rust-lang.org/book/"),
                tab("Pull request #482 · tangent/browser", "https://github.com/tangent/browser/pull/482"),
                tab("Weekend in Lisbon — Maps", "https://maps.example.com/lisbon"),
                tab("A very long article title that will certainly need to elide in the sidebar", "https://longform.example.org/article"),
                FixtureTab { audible: true, ..tab("Lo-fi beats to build to", "https://music.example.com/live") },
                // Only the Library's Spaces overview shows the other spaces.
                FixtureTab { space: 1, ..tab("Groceries — Notes", "https://notes.example.com/groceries") },
                FixtureTab { space: 1, ..tab("Flights to Lisbon", "https://flights.example.com/lis") },
                FixtureTab { space: 1, ..tab("Apartment listings", "https://homes.example.com/search") },
                FixtureTab { space: 2, ..tab("The Shape of Design", "https://books.example.com/shape") },
                FixtureTab { space: 2, ..tab("On the Design of Tools — Essay", "https://essays.example.org/tools") },
            ],
            active_tab: 1,
            sidebar_width: None,
            empty: false,
            page_color: "#fbfbfa".into(),
            backdrop_color: "#7d8590".into(),
            downloads: vec![
                download("tangent-roadmap-q4.pdf", "docs.example.com", 0.4),
                download("hero-render@2x.png", "cdn.example.com", 2.0),
                download("Screen Recording 2026-10-29.mov", "", 5.0),
                download("invoice-2026-0412.pdf", "billing.example.com", 26.0),
                download("lisbon-tram.jpg", "photos.example.com", 30.0),
                download("Figma-125.3.dmg", "desktop.figma.com", 50.0),
                download("brand-assets.zip", "drive.example.com", 75.0),
                download("interview-notes.docx", "docs.example.com", 120.0),
                download("ambient-loop.mp3", "sounds.example.org", 200.0),
                download("alfama-sunset.heic", "photos.example.com", 230.0),
                download("form.pdf", "irs.gov", 400.0),
                download("q3-metrics.csv", "analytics.example.com", 700.0),
                download("contract-signed.pdf", "sign.example.com", 1100.0),
            ],
        }
    }
}

// ---- deterministic clock -------------------------------------------------

/// The interposer's controls, if the script injected it.
struct VirtualClock {
    advance: extern "C" fn(u64),
}

impl VirtualClock {
    fn install() -> Option<Self> {
        let symbol = |name: &std::ffi::CStr| unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        let freeze = symbol(c"tangent_harness_clock_freeze");
        let advance = symbol(c"tangent_harness_clock_advance");
        if freeze.is_null() || advance.is_null() {
            return None;
        }
        let freeze: extern "C" fn() = unsafe { std::mem::transmute(freeze) };
        freeze();
        Some(Self { advance: unsafe { std::mem::transmute(advance) } })
    }
}

struct Clock {
    cx: VisualTestAppContext,
    virtual_clock: Option<VirtualClock>,
}

impl Clock {
    fn advance(&mut self, ms: u64) {
        // Step in host-tick sized slices so every AnimClock loop wakes the
        // way it would at 60 Hz, never once with a giant jump.
        let mut left = ms;
        while left > 0 {
            let step = left.min(16);
            match &self.virtual_clock {
                Some(clock) => (clock.advance)(step * 1_000_000),
                None => std::thread::sleep(Duration::from_millis(step)),
            }
            self.cx.advance_clock(Duration::from_millis(step));
            self.cx.run_until_parked();
            left -= step;
        }
    }
}

// ---- the host side of the sandwich ----------------------------------------

thread_local! {
    static PEEK_REPORT: Cell<Option<PeekPresentationReport>> = const { Cell::new(None) };
}
use std::cell::Cell;

#[allow(clippy::too_many_arguments)]
extern "C" fn record_peek_presentation(
    _user_data: *mut c_void,
    recede: f32,
    scrim_argb: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    snapshot_alpha: f32,
    plate_argb: u32,
) {
    PEEK_REPORT.with(|report| {
        report.set(Some(PeekPresentationReport {
            recede,
            scrim_argb,
            presented: (width > 0 && height > 0).then_some((x, y, width, height)),
            snapshot_alpha,
            plate_argb,
        }))
    });
}

extern "C" fn ignore_event(_user_data: *mut c_void, _event_json: *const std::ffi::c_char) {}

const SPACE_BASE: u128 = 0x5ace_0000;
const PEEK_TAB: u128 = 0xbeef;

fn space_id(index: usize) -> Uuid {
    Uuid::from_u128(SPACE_BASE + index as u128)
}

fn preset(name: &str) -> anyhow::Result<SpaceTheme> {
    PRESETS
        .iter()
        .find(|preset| preset.name.eq_ignore_ascii_case(name))
        .map(|preset| preset.space_theme())
        .ok_or_else(|| {
            let names: Vec<_> = PRESETS.iter().map(|preset| preset.name).collect();
            anyhow::anyhow!("unknown theme {name:?}; presets: {}", names.join(", "))
        })
}

fn hex(color: &str) -> anyhow::Result<Rgba<u8>> {
    let digits = color.trim_start_matches('#');
    let value = u32::from_str_radix(digits, 16)
        .ok()
        .filter(|_| digits.len() == 6)
        .ok_or_else(|| anyhow::anyhow!("colour {color:?} is not #rrggbb"))?;
    Ok(Rgba([(value >> 16) as u8, (value >> 8) as u8, value as u8, 255]))
}

/// A flat rounded-square favicon in a hue derived from the index, so rows
/// read like a real sidebar without network fixtures.
fn favicon(index: usize) -> Png {
    const SIZE: u32 = 32;
    let hue = (index as f32 * 0.137).fract();
    let color = gpui::Rgba::from(gpui::hsla(hue, 0.62, 0.52, 1.0));
    let mut icon = RgbaImage::new(SIZE, SIZE);
    let radius = 7.0;
    for (x, y, pixel) in icon.enumerate_pixels_mut() {
        let coverage = rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, (0.0, 0.0, SIZE as f32, SIZE as f32), radius);
        *pixel = Rgba([
            (color.r * 255.0) as u8,
            (color.g * 255.0) as u8,
            (color.b * 255.0) as u8,
            (coverage * 255.0) as u8,
        ]);
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(icon)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding an in-memory PNG cannot fail");
    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes))
}

/// A 96px stand-in photo (the host's image thumbnail size): a two-hue sky
/// over a darker ground, varied by index.
fn photo(index: usize) -> Png {
    const SIZE: u32 = 96;
    let hue = (index as f32 * 0.29 + 0.55).fract();
    let sky = gpui::Rgba::from(gpui::hsla(hue, 0.55, 0.62, 1.0));
    let glow = gpui::Rgba::from(gpui::hsla((hue + 0.08).fract(), 0.70, 0.78, 1.0));
    let ground = gpui::Rgba::from(gpui::hsla((hue + 0.45).fract(), 0.35, 0.26, 1.0));
    let mut image = RgbaImage::new(SIZE, SIZE * 3 / 4);
    let height = image.height() as f32;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let t = y as f32 / height;
        let horizon = 0.62 + 0.06 * ((x as f32 / SIZE as f32) * 6.0 + index as f32).sin();
        let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
        let (r, g, b) = if t > horizon {
            (ground.r, ground.g, ground.b)
        } else {
            let k = (t / horizon).powf(1.4);
            (mix(glow.r, sky.r, k), mix(glow.g, sky.g, k), mix(glow.b, sky.b, k))
        };
        *pixel = Rgba([(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]);
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding an in-memory PNG cannot fail");
    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes))
}

fn seed_state(fixture: &Fixture, state: &mut WindowState) {
    let profile = ProfileKey::parse("Default").expect("a non-empty profile key");
    state.tabs = if fixture.empty {
        Vec::new()
    } else {
        fixture
            .tabs
            .iter()
            .enumerate()
            .map(|(n, tab)| Tab {
                key: TabKey::parse(profile.clone(), Uuid::from_u128(n as u128 + 1))
                    .expect("a non-nil tab id"),
                title: tab.title.clone(),
                url: tab.url.clone(),
                favicon_png: Some(favicon(n)),
                is_loading: tab.loading,
                is_audible: tab.audible,
                is_muted: false,
                split_group: 0,
                is_reader: false,
                space_id: space_id(tab.space.min(fixture.spaces.len().saturating_sub(1))),
            })
            .collect()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    state.downloads_list = fixture
        .downloads
        .iter()
        .enumerate()
        .map(|(n, download)| DownloadRow {
            filename: download.filename.clone(),
            kind: String::new(),
            host: download.host.clone(),
            time_unix_sec: now - (download.hours_ago * 3600.0) as i64,
            id: n as u32 + 1,
            // The host sends a real thumbnail only for images.
            icon_png: (crate::state::DownloadKind::of_name(&download.filename)
                == crate::state::DownloadKind::Image)
                .then(|| photo(n)),
        })
        .collect();
    state.empty_state = state.tabs.is_empty();
    if let Some(active) = state.tabs.get(fixture.active_tab.min(state.tabs.len().saturating_sub(1))) {
        state.active_tab_id = Some(active.key.clone());
        state.url_text = active.url.clone();
    }
    state.active_space_id = Some(space_id(0));
    if let Some(width) = fixture.sidebar_width {
        state.sidebar_width = px(width);
    }
}

fn seed_browser(fixture: &Fixture, active_theme: &SpaceTheme) -> anyhow::Result<()> {
    let mut spaces = Vec::new();
    for (index, space) in fixture.spaces.iter().enumerate() {
        spaces.push(Space {
            id: space_id(index),
            name: space.name.clone(),
            icon: space.icon.clone(),
            profile_id: "Default".into(),
            theme: if index == 0 {
                active_theme.clone()
            } else {
                preset(&space.theme)?
            },
        });
    }
    if spaces.is_empty() {
        anyhow::bail!("the fixture needs at least one space");
    }
    BROWSER.with(|browser| browser.borrow_mut().spaces = spaces);
    Ok(())
}

/// Open the named surface on the mounted frame, at the clock's "now".
fn open_surface(
    surface: &str,
    frame: &mut BrowserFrame,
    window: &mut Window,
    cx: &mut Context<BrowserFrame>,
) {
    match surface {
        "site_menu" => frame.toggle_site_menu(cx),
        "command_bar" => frame.open_palette(PaletteMode::Navigate, window, cx),
        "library_media" => frame.open_library(LibrarySection::Media, window, cx),
        "library_downloads" => frame.open_library(LibrarySection::Downloads, window, cx),
        "library_spaces" => frame.open_library(LibrarySection::Spaces, window, cx),
        "space_create" => frame.open_space_draft(window, cx),
        "theme_picker" => frame.open_theme_picker_for_space(space_id(0), cx),
        "peek" => {
            let mut state = frame.state.borrow_mut();
            let anchor = state.active_tab_id.clone();
            if let Some(anchor) = anchor {
                state.peek = Some(PeekSnapshot {
                    generation: 1,
                    anchor,
                    peek_tab_id: Uuid::from_u128(PEEK_TAB),
                    title: "Lisbon trams — a field guide".into(),
                    url: "https://travel.example.com/lisbon/trams".into(),
                    favicon_png: Some(favicon(11)),
                    is_loading: false,
                    is_audible: false,
                    is_muted: false,
                    can_go_back: false,
                    can_go_forward: false,
                    // A link in the middle of the page.
                    origin: Some((620, 380, 180, 20, 0)),
                    is_opening: false,
                    strip_color: None,
                    origin_snapshot: None,
                    security_level: crate::state::SecurityLevel::Secure,
                });
            }
            drop(state);
            cx.notify();
        }
        _ => {}
    }
}

/// The surface's default crop in window points.
fn default_crop(surface: &str, state: &WindowState) -> Option<(f32, f32, f32, f32)> {
    let width = state.width as f32;
    let sidebar: f32 = state.effective_sidebar_width().into();
    match surface {
        "sidebar" | "library_media" | "library_downloads" | "library_spaces" => {
            Some((0.0, 0.0, (sidebar + 80.0).max(380.0), state.height as f32))
        }
        "top_bar" => Some((0.0, 0.0, width, 120.0)),
        _ => None,
    }
}

// ---- compositing ----------------------------------------------------------

fn rounded_rect_coverage(x: f32, y: f32, rect: (f32, f32, f32, f32), radius: f32) -> f32 {
    let (left, top, w, h) = rect;
    let (right, bottom) = (left + w, top + h);
    if x < left || y < top || x > right || y > bottom {
        return 0.0;
    }
    let cx = x.clamp(left + radius, right - radius);
    let cy = y.clamp(top + radius, bottom - radius);
    if cx == x || cy == y {
        return 1.0;
    }
    let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (radius - distance + 0.5).clamp(0.0, 1.0)
}

/// Source-over `color` into `rect` (device px), rounded at `radius`.
fn fill(image: &mut RgbaImage, rect: (f32, f32, f32, f32), radius: f32, color: Rgba<u8>) {
    let (left, top, w, h) = rect;
    let x0 = left.floor().max(0.0) as u32;
    let y0 = top.floor().max(0.0) as u32;
    let x1 = ((left + w).ceil() as u32).min(image.width());
    let y1 = ((top + h).ceil() as u32).min(image.height());
    for y in y0..y1 {
        for x in x0..x1 {
            let coverage = rounded_rect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            if coverage > 0.0 {
                let mut source = color;
                source.0[3] = (source.0[3] as f32 * coverage) as u8;
                blend(image.get_pixel_mut(x, y), source);
            }
        }
    }
}

/// Source-over with straight-alpha pixels.
fn blend(destination: &mut Rgba<u8>, source: Rgba<u8>) {
    let alpha = source.0[3] as f32 / 255.0;
    if alpha <= 0.0 {
        return;
    }
    let destination_alpha = destination.0[3] as f32 / 255.0;
    let out_alpha = alpha + destination_alpha * (1.0 - alpha);
    for channel in 0..3 {
        let mixed = (source.0[channel] as f32 * alpha
            + destination.0[channel] as f32 * destination_alpha * (1.0 - alpha))
            / out_alpha.max(1e-6);
        destination.0[channel] = mixed.round() as u8;
    }
    destination.0[3] = (out_alpha * 255.0).round() as u8;
}

/// GPUI's readback is premultiplied (Metal BGRA8 with premultiplied
/// blending); straighten it so `blend` composites it correctly.
fn unpremultiply(image: &mut RgbaImage) {
    for pixel in image.pixels_mut() {
        let alpha = pixel.0[3] as u32;
        if alpha > 0 && alpha < 255 {
            for channel in 0..3 {
                pixel.0[channel] = ((pixel.0[channel] as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

fn layer(destination: &mut RgbaImage, source: &RgbaImage) {
    for (destination, source) in destination.pixels_mut().zip(source.pixels()) {
        blend(destination, *source);
    }
}

fn argb(packed: u32) -> Rgba<u8> {
    Rgba([(packed >> 16) as u8, (packed >> 8) as u8, packed as u8, (packed >> 24) as u8])
}

/// A page mock: the page colour with a few grey text bars, so scrims,
/// recedes and glass read against something.
fn page(image: &mut RgbaImage, rect: (f32, f32, f32, f32), radius: f32, scale: f32, color: Rgba<u8>) {
    fill(image, rect, radius, color);
    let (left, top, w, _) = rect;
    let ink = Rgba([40, 40, 46, 40]);
    let mut y = top + 48.0 * scale;
    fill(image, (left + 64.0 * scale, y, (w * 0.42).min(520.0 * scale), 22.0 * scale), 4.0 * scale, Rgba([40, 40, 46, 90]));
    y += 56.0 * scale;
    for line in 0..9 {
        let fraction = [0.86, 0.9, 0.78, 0.88, 0.6, 0.0, 0.84, 0.9, 0.7][line];
        if fraction > 0.0 {
            fill(image, (left + 64.0 * scale, y, (w - 128.0 * scale) * fraction, 10.0 * scale), 3.0 * scale, ink);
        }
        y += 24.0 * scale;
    }
}

struct Mounted {
    frame: WindowHandle<BrowserFrame>,
    underlay: WindowHandle<underlay::UnderlayFrame>,
    state: Rc<RefCell<WindowState>>,
    /// The overlay's resolved theme, rewritten by each of its renders.
    theme: Rc<RefCell<Theme>>,
}

fn window_options(width: f64, height: f64) -> WindowOptions {
    // Off every display: rendered by Metal, never shown to the person.
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            gpui::point(px(-20000.0), px(-20000.0)),
            gpui::size(px(width as f32), px(height as f32)),
        ))),
        titlebar: None,
        focus: false,
        show: true,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

fn mount(cx: &mut VisualTestAppContext, fixture: &Fixture, theme: &SpaceTheme) -> anyhow::Result<Mounted> {
    seed_browser(fixture, theme)?;
    let state = Rc::new(RefCell::new(WindowState::new(
        fixture.width,
        fixture.height,
        std::ptr::null_mut(),
        Some(ignore_event),
        None,
    )));
    {
        let mut state = state.borrow_mut();
        seed_state(fixture, &mut state);
        state.peek_presentation_callback = Some(record_peek_presentation);
    }
    let resolved = Theme::resolve(theme);
    let theme_shared = Rc::new(RefCell::new(resolved.clone()));
    cx.update(|cx| {
        gpui_component::init(cx);
        bind_host_translated_input_keys(cx);
        bind_chrome_focus_keys(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    });
    let underlay = {
        let (state, theme_shared) = (state.clone(), theme_shared.clone());
        cx.update(|cx| {
            cx.open_window(window_options(fixture.width, fixture.height), move |_, cx| {
                cx.new(|_| underlay::UnderlayFrame::new(state, theme_shared))
            })
        })?
    };
    let frame = {
        let (state, theme_shared) = (state.clone(), theme_shared.clone());
        cx.update(|cx| {
            cx.open_window(window_options(fixture.width, fixture.height), move |window, cx| {
                BrowserFrame::build(state, theme_shared, resolved, window, cx)
            })
        })?
    };
    cx.update_window(frame.into(), |_, window, _| window.activate_window())?;
    Ok(Mounted { frame, underlay, state, theme: theme_shared })
}

/// One host tick: overlay first (it writes the shared theme the underlay
/// reads), then the underlay, as `fire_window_frame` orders them.
fn tick(cx: &mut VisualTestAppContext, mounted: &Mounted) -> anyhow::Result<()> {
    cx.update_window(mounted.frame.into(), |_, window, cx| {
        if let Some(root) = window.root::<BrowserFrame>().flatten() {
            root.update(cx, |_, cx| cx.notify());
        }
        window.draw(cx).clear(cx);
    })?;
    cx.run_until_parked();
    cx.update_window(mounted.underlay.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })?;
    cx.run_until_parked();
    Ok(())
}

fn capture(cx: &mut VisualTestAppContext, mounted: &Mounted, fixture: &Fixture) -> anyhow::Result<RgbaImage> {
    let mut overlay = cx.update_window(mounted.frame.into(), |_, window, _| window.render_to_image())??;
    let mut underlay = cx.update_window(mounted.underlay.into(), |_, window, _| window.render_to_image())??;
    unpremultiply(&mut overlay);
    unpremultiply(&mut underlay);
    let scale = overlay.width() as f32 / fixture.width as f32;
    let scaled = |(x, y, w, h): (f32, f32, f32, f32)| (x * scale, y * scale, w * scale, h * scale);

    let mut image = RgbaImage::from_pixel(overlay.width(), overlay.height(), hex(&fixture.backdrop_color)?);
    layer(&mut image, &underlay);

    let state = mounted.state.borrow();
    let theme = mounted.theme.borrow().clone();
    let facts = UnderlayFacts::capture(&state, &theme);
    let radius = f32::from(theme.metrics.island_radius) * scale;
    let page_color = hex(&fixture.page_color)?;
    // The active page sits in the island below the strip, transformed by the
    // live recede exactly like the plate (underlay.rs).
    if let Some((x, y, w, h)) = facts.plate_rect() {
        let strip = crate::state::TOP_BAR_HEIGHT;
        page(&mut image, scaled((x, y + strip, w, h - strip)), radius, scale, page_color);
    }
    let report = PEEK_REPORT.with(Cell::get).filter(|_| state.peek.is_some());
    if let Some(report) = report
        && let Some((x, y, w, h)) = facts.plate_rect()
    {
        fill(&mut image, scaled((x, y, w, h)), radius, argb(report.scrim_argb));
    }
    drop(state);
    layer(&mut image, &overlay);
    if let Some(report) = report
        && let Some((x, y, w, h)) = report.presented
    {
        let rect = scaled((x as f32, y as f32, w as f32, h as f32));
        fill(&mut image, rect, 0.0, argb(report.plate_argb));
        page(&mut image, rect, 0.0, scale, page_color);
    }
    Ok(image)
}

fn crop(image: RgbaImage, region: Option<(f32, f32, f32, f32)>, scale: f32) -> RgbaImage {
    let Some((x, y, w, h)) = region else {
        return image;
    };
    let x0 = ((x * scale) as u32).min(image.width().saturating_sub(1));
    let y0 = ((y * scale) as u32).min(image.height().saturating_sub(1));
    let w = ((w * scale) as u32).min(image.width() - x0).max(1);
    let h = ((h * scale) as u32).min(image.height() - y0).max(1);
    image::imageops::crop_imm(&image, x0, y0, w, h).to_image()
}

/// Render every requested theme of one surface. Returns the written paths.
pub fn run(request: Request) -> anyhow::Result<Vec<PathBuf>> {
    if !SURFACES.contains(&request.surface.as_str()) {
        anyhow::bail!("unknown surface {:?}; one of: {}", request.surface, SURFACES.join(", "));
    }
    std::fs::create_dir_all(&request.out)?;
    let platform = Rc::new(gpui_macos::MacPlatform::new(false));
    let cx = VisualTestAppContext::with_asset_source(platform, Arc::new(crate::icons::IconAssets));
    let virtual_clock = VirtualClock::install();
    if virtual_clock.is_none() {
        eprintln!("render-surface: clock interposer not loaded; frames use real time (not deterministic)");
    }
    let mut clock = Clock { cx, virtual_clock };
    let mut written = Vec::new();
    for theme_name in &request.themes {
        let theme = preset(theme_name)?;
        let fixture = &request.fixture;
        let mounted = mount(&mut clock.cx, fixture, &theme)?;
        PEEK_REPORT.with(|report| report.set(None));
        // Let first-mount work (focus, measured geometry) settle before the
        // surface opens, as a window that has been up for a while has.
        tick(&mut clock.cx, &mounted)?;
        clock.advance(500);
        tick(&mut clock.cx, &mounted)?;
        if request.surface == "landing" {
            mounted.state.borrow_mut().empty_state = true;
        }
        let surface = request.surface.clone();
        clock.cx.update_window(mounted.frame.into(), |_, window, cx| {
            if let Some(root) = window.root::<BrowserFrame>().flatten() {
                root.update(cx, |frame, cx| open_surface(&surface, frame, window, cx));
            }
        })?;
        clock.cx.run_until_parked();
        let region = if request.full {
            None
        } else {
            request
                .crop
                .or_else(|| default_crop(&request.surface, &mounted.state.borrow()))
        };
        let slug = theme_name.to_lowercase().replace(' ', "-");
        let frames = request.frames.max(1);
        if request.frames <= 1 {
            clock.advance(request.settle_ms);
        }
        for index in 0..frames {
            if index > 0 {
                clock.advance(request.dt_ms);
            }
            // Two ticks: a render can arm work (a measured geometry, a
            // focus edge) that the next render paints.
            tick(&mut clock.cx, &mounted)?;
            tick(&mut clock.cx, &mounted)?;
            let image = capture(&mut clock.cx, &mounted, fixture)?;
            let scale = image.width() as f32 / fixture.width as f32;
            let image = crop(image, region, scale);
            let name = if request.frames <= 1 {
                format!("{}_{slug}.png", request.surface)
            } else {
                format!("{}_{slug}_{:03}_{}ms.png", request.surface, index, index as u64 * request.dt_ms)
            };
            let path = request.out.join(name);
            image.save(&path)?;
            written.push(path);
        }
        clock.cx.update_window(mounted.frame.into(), |_, window, _| window.remove_window())?;
        clock.cx.update_window(mounted.underlay.into(), |_, window, _| window.remove_window())?;
        clock.cx.run_until_parked();
    }
    Ok(written)
}

/// Read a fixture file (missing fields take the default fixture's values).
pub fn load_fixture(path: Option<&Path>) -> anyhow::Result<Fixture> {
    match path {
        None => Ok(Fixture::default()),
        Some(path) => Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?),
    }
}
