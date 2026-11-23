//! Dev-only headless renderer: the production chrome, mounted on fixture
//! state in headless gpui windows, read back to PNG (docs/render-surface.md).
//! Compiled only with the `render-harness` feature, driven by
//! `examples/render_surface.rs` through `scripts/render-surface.sh`; never
//! part of the product.
//!
//! A real window is three layers (frame.rs module doc, "sandwich"): the
//! underlay (frame fill + island plate), the pages (native), and the overlay
//! ([`BrowserFrame`]), with the Peek page's native layer above all three.
//! Both GPUI surfaces render here in their own window over one shared
//! `WindowState`, drawn by [`GlassRenderer`] (Metal, plus the product's wgpu
//! backdrop blur run on the CPU). The native layers are stood in for: pages
//! are a GPUI-set article placed where the host would put them (the content
//! hole, and the Peek presentation report), and the host's panel glass
//! frosts them only at the geometry the overlay emits.
//!
//! Time is deterministic: GPUI timers run on the test dispatcher's clock,
//! and `Instant::now()` (every chrome motion's clock) is frozen and stepped
//! by the clock interposer `render_surface_clock.c`, which the script
//! injects. Without it frames fall back to real sleeps and say so.

use super::*;
use crate::state::{BROWSER, LibrarySection, PeekPresentationReport, Png, ProfileKey, Space, Tab, TabKey};
use crate::theme::{PRESETS, SpaceTheme};
use gpui::{
    BackdropBlur, DevicePixels, HeadlessAppContext, Pixels, Platform, PlatformAtlas, PlatformHeadlessRenderer, Scene,
    SharedString, VisualTestAppContext, WindowBackgroundAppearance,
};
use gpui_apple::metal_renderer::MetalRenderer;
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
    "extension_popup",
    "command_bar",
    "command_bar_typed",
    "command_bar_new_tab",
    "peek",
    "library_media",
    "library_downloads",
    "library_spaces",
    "space_create",
    "theme_picker",
    "landing",
    "profile_menu",
    "toast",
    "history",
    "library_filter",
    "icon_picker",
    "cards",
    "cards_more",
    "drag_ghost",
    "history_close",
    "row_press",
    "row_hover_out",
    "site_menu_press",
];

/// The surfaces that draw GPUI glass (`components::menu_surface`), for
/// `--surface glass`: one render of each.
pub const GLASS_SURFACES: &[&str] = &[
    "site_menu",
    "extension_popup",
    "command_bar",
    "theme_picker",
    "profile_menu",
    "toast",
    "history",
    "library_filter",
    "icon_picker",
    "peek",
    "landing",
    "cards",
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
    /// The active space's favorites, in order (the sidebar grid). None by
    /// default: a first run has none.
    pub favorites: Vec<FixtureTab>,
    /// The host-pushed local hour Landing's greeting reads (255 = unset).
    pub local_hour: u8,
    /// Downloads Library rows, newest first.
    pub downloads: Vec<FixtureDownload>,
    /// Now playing (the Media Library and the sidebar media card): the tab
    /// index it plays in.
    pub media_tab: Option<usize>,
    /// The flat page mock's colour, `#rrggbb`.
    pub page_color: String,
    /// The desktop seen through translucent glass, `#rrggbb`.
    pub backdrop_color: String,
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
    /// The fixture space it lives in (an index into `spaces`); 0 by default.
    #[serde(default)]
    pub space: usize,
}

#[derive(Deserialize, Clone)]
pub struct FixtureDownload {
    pub filename: String,
    pub kind: String,
    pub host: String,
    #[serde(default)]
    pub minutes_ago: i64,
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
            downloads: [
                // Kinds in the host's vocabulary, which the Library's
                // section and filter matching read.
                ("Q3 roadmap.pdf", "PDF", "docs.example.com", 4),
                ("lisbon-trams.jpg", "Image", "travel.example.com", 12),
                ("alfama-at-dusk.png", "Image", "photos.example.com", 26),
                ("tangent-build-0412.zip", "Zip Archive", "github.com", 38),
                ("tram-28-ride.mov", "Video", "video.example.com", 95),
                ("belem-tower.heic", "Image", "photos.example.com", 190),
                ("Invoice 2026-10.pdf", "PDF", "billing.example.com", 1500),
                ("miradouro.webp", "Image", "travel.example.com", 1520),
            ]
            .iter()
            .map(|(filename, kind, host, minutes_ago)| FixtureDownload {
                filename: (*filename).into(),
                kind: (*kind).into(),
                host: (*host).into(),
                minutes_ago: *minutes_ago,
            })
            .collect(),
            media_tab: Some(6),
            favorites: Vec::new(),
            local_hour: 19,
            sidebar_width: None,
            empty: false,
            page_color: "#fbfbfa".into(),
            backdrop_color: "#7d8590".into(),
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
    cx: HeadlessAppContext,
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
    /// The floating-panel glass rect `(x, y, w, h, radius)` from the last
    /// `site_menu_glass` event, where the host puts its blur view.
    static GLASS: Cell<Option<(f32, f32, f32, f32, f32)>> = const { Cell::new(None) };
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

extern "C" fn record_event(_user_data: *mut c_void, event_json: *const std::ffi::c_char) {
    let json = unsafe { std::ffi::CStr::from_ptr(event_json) }.to_string_lossy();
    let Ok(event) = serde_json::from_str::<serde_json::Value>(&json) else {
        return;
    };
    if event["type"] == "site_menu_glass" {
        let number = |key: &str| event[key].as_f64().unwrap_or(0.0) as f32;
        let glass = (event["visible"] == true).then(|| {
            (number("x"), number("y"), number("w"), number("h"), number("corner_radius"))
        });
        GLASS.with(|cell| cell.set(glass));
    }
}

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
    let color = crate::ui_types::Rgba::from(crate::ui_types::hsla(hue, 0.62, 0.52, 1.0));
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
    png(icon)
}

/// A 96px stand-in for the host's real image/video thumbnail.
fn thumbnail(index: usize) -> Png {
    png(landscape(96, 96, index))
}

/// A generated photo: a dusk sky, a sun and two hills, its hues derived
/// from the index.
fn landscape(width: u32, height: u32, index: usize) -> RgbaImage {
    let hue = (index as f32 * 0.29).fract();
    let to_rgba = |color: crate::ui_types::Hsla| {
        let color = crate::ui_types::Rgba::from(color);
        Rgba([(color.r * 255.0) as u8, (color.g * 255.0) as u8, (color.b * 255.0) as u8, 255])
    };
    let mut photo = RgbaImage::new(width, height);
    let aspect = width as f32 / height as f32;
    for (x, y, pixel) in photo.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
        let far = 0.62 + 0.08 * (fx * 7.0 + index as f32).sin();
        let near = 0.78 + 0.06 * (fx * 4.0 + 1.3 * index as f32).cos();
        let sun = (((fx - 0.68) * aspect).powi(2) + (fy - 0.42).powi(2)).sqrt() < 0.09;
        *pixel = to_rgba(if fy > near {
            crate::ui_types::hsla((hue + 0.33).fract(), 0.35, 0.22, 1.0)
        } else if fy > far {
            crate::ui_types::hsla((hue + 0.5).fract(), 0.3, 0.38, 1.0)
        } else if sun {
            crate::ui_types::hsla((hue + 0.1).fract(), 0.9, 0.82, 1.0)
        } else {
            crate::ui_types::hsla(hue, 0.55, 0.42 + 0.3 * fy, 1.0)
        });
    }
    photo
}

fn png(image: RgbaImage) -> Png {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding an in-memory PNG cannot fail");
    Arc::new(crate::ui_types::PngImage::from_bytes(bytes))
}

fn seed_state(fixture: &Fixture, empty: bool, state: &mut WindowState) {
    let profile = ProfileKey::parse("Default").expect("a non-empty profile key");
    state.tabs = if empty {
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
                space_id: space_id(tab.space.min(fixture.spaces.len().saturating_sub(1))),
                capture_flags: 0,
            })
            .collect()
    };
    state.empty_state = state.tabs.is_empty();
    if let Some(active) = state.tabs.get(fixture.active_tab.min(state.tabs.len().saturating_sub(1))) {
        state.active_tab_id = Some(active.key.clone());
        state.url_text = active.url.clone();
        // The host paints the strip in the page's own document background
        // (TangentBrowserView::ResolveStripColor), so strip and page read as
        // one card. Unset, every render showed the unknown-colour fallback,
        // which a painted page never wears.
        state.url_bar_color = hex(&fixture.page_color)
            .ok()
            .map(|Rgba([r, g, b, _])| crate::ui_types::rgb(u32::from_be_bytes([0, r, g, b])).into());
        // The top bar reads the displayed page's load, not the tab row's: a
        // loading fixture tab starts one load cycle there.
        state.displayed_is_loading = active.is_loading;
        state.displayed_loading_generation = u64::from(active.is_loading);
    }
    state.active_space_id = Some(space_id(0));
    state.local_hour = fixture.local_hour;
    state.saved_tabs = fixture
        .favorites
        .iter()
        .enumerate()
        .map(|(n, favorite)| crate::state::SavedTab {
            target: crate::state::SavedTarget::parse(profile.clone(), space_id(0), Uuid::from_u128(n as u128 + 100))
                .expect("non-nil saved ids"),
            title: favorite.title.clone(),
            url: favorite.url.clone(),
            favicon_png: Some(favicon(n + 40)),
            tab_key: None,
            is_favorite: true,
            favorite_index: n as u32,
            icon: String::new(),
            is_folder: false,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
        })
        .collect();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    state.downloads_list = fixture
        .downloads
        .iter()
        .enumerate()
        .map(|(n, download)| crate::state::DownloadRow {
            filename: download.filename.clone(),
            kind: download.kind.clone(),
            host: download.host.clone(),
            time_unix_sec: now - download.minutes_ago * 60,
            id: n as u32 + 1,
            icon_png: Some(match download.kind.as_str() {
                "Image" | "Video" => thumbnail(n),
                _ => favicon(n + 20),
            }),
            received_bytes: 0,
            total_bytes: None,
            state: crate::state::DownloadState::Complete,
            actions: crate::state::DownloadActions::default(),
        })
        .collect();
    state.downloads_total = state.downloads_list.len();
    state.media = fixture
        .media_tab
        .and_then(|index| state.tabs.get(index))
        .map(|tab| crate::state::MediaStatus {
            key: tab.key.clone(),
            title: tab.title.clone(),
            playing: true,
            can_previous: true,
            can_next: true,
            artwork_png: Some(favicon(5)),
        });
    if let Some(width) = fixture.sidebar_width {
        state.sidebar_width = px(width).into();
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
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        browser.spaces = spaces;
        browser.profiles = vec![crate::state::ProfileOption {
            key: "Default".into(),
            name: "Personal".into(),
        }];
        browser.default_profile_key = "Default".into();
    });
    Ok(())
}

/// What the host would push for the menu's first opening (generation 1): a
/// secure site with a few PageInfo rows (one in use, one Chromium-managed),
/// third-party cookies, and four extensions (one pinned, one badged).
fn seed_site_controls(state: &mut WindowState) {
    use crate::state::{ExtensionAction, SecurityLevel, SiteControls, SiteCookies, SitePermission};
    use crate::surfaces::PermissionKind;
    let row = |kind, title: &str, state: &str, on, settable, in_use| SitePermission {
        kind,
        title: title.into(),
        state: state.into(),
        on,
        settable,
        in_use,
    };
    state.site_controls = Some(SiteControls {
        generation: 1,
        site: "docs.example.com".into(),
        security_level: SecurityLevel::Secure,
        cookies: SiteCookies::Blocked,
        cookies_enforced: false,
        cookie_sites_allowed: Some(2),
        permissions: vec![
            row(PermissionKind::Camera, "Camera", "Allowed", true, true, true),
            row(PermissionKind::Notifications, "Notifications", "Blocked", false, true, false),
            row(PermissionKind::Geolocation, "Location", "Blocked by your organization", false, false, false),
        ],
    });
    state.extension_actions = ["uBlock Origin", "1Password", "Raindrop", "Grammarly"]
        .iter()
        .enumerate()
        .map(|(n, title)| ExtensionAction {
            id: format!("ext{n}"),
            title: (*title).into(),
            icon_png: Some(favicon(n + 3)),
            badge: if n == 0 { "12".into() } else { String::new() },
            pinned: n == 1,
        })
        .collect();
}

/// Open the named surface on the mounted frame, at the clock's "now".
fn open_surface(
    surface: &str,
    frame: &mut BrowserFrame,
    window: &mut Window,
    cx: &mut Context<BrowserFrame>,
) {
    match surface {
        "site_menu" => {
            frame.toggle_site_menu(cx);
            seed_site_controls(&mut frame.state.borrow_mut());
        }
        "extension_popup" => {
            frame.set_extension_popup(Some((gpui::size(gpui::px(320.0), gpui::px(240.0))).into()), cx)
        }
        "command_bar" | "command_bar_typed" => frame.open_palette(PaletteMode::Navigate, window, cx),
        // ⌘T with nothing typed: the whole command table, held to the
        // results list's max height.
        "command_bar_new_tab" => frame.open_palette(PaletteMode::NewTab, window, cx),
        "library_media" => frame.open_library(LibrarySection::Media, window, cx),
        "library_downloads" => frame.open_library(LibrarySection::Downloads, window, cx),
        "library_spaces" => frame.open_library(LibrarySection::Spaces, window, cx),
        "space_create" => frame.open_space_draft(window, cx),
        "theme_picker" => frame.open_theme_picker_for_space(space_id(0), cx),
        "profile_menu" => {
            // A second profile, so the menu has a choice to offer.
            BROWSER.with(|browser| {
                browser.borrow_mut().profiles.push(crate::state::ProfileOption {
                    key: "Work".into(),
                    name: "Work".into(),
                })
            });
            frame.open_space_draft(window, cx);
            frame.sidebar.update(cx, |sidebar, cx| {
                sidebar.set_draft_profile_menu(true, cx);
            });
        }
        "toast" => {
            // The host notice pill (the "Link copied" toast's own grammar),
            // raised the way the host raises it: a refused profile deletion.
            BROWSER.with(|browser| {
                browser.borrow_mut().profile_deletion_refused = Some(crate::state::ProfileDeletionRefused {
                    profile_key: "Default".into(),
                    reason: crate::state::ProfileDeletionRefusal::NoProfileForSpaces,
                    generation: 1,
                })
            });
            frame.top_bar.update(cx, |_, cx| cx.notify());
        }
        "library_filter" => {
            frame.open_library(LibrarySection::Downloads, window, cx);
            frame.sidebar.update(cx, |sidebar, cx| {
                let kind = sidebar.downloads_panel.as_ref().and_then(|panel| panel.kind);
                sidebar.set_filter(kind, true, cx);
            });
        }
        "icon_picker" => frame.open_icon_picker(crate::state::IconPickerTarget::Space(space_id(0)), window, cx),
        "cards" | "cards_more" => {
            frame.state.borrow_mut().surfaces = fixture_cards(surface == "cards_more");
            cx.notify();
        }
        "drag_ghost" => {
            let state = frame.state.borrow();
            let tab = &state.tabs[3];
            let mut drag = frame.drag_ui.borrow_mut();
            drag.tab_drag = Some(crate::state::TabDrag {
                identity: crate::state::DragIdentity::Live(tab.key.clone()),
                title: tab.title.clone(),
                favicon_png: tab.favicon_png.clone(),
                source: crate::state::DragSource::List,
                started_at: (gpui::point(px(120.0), px(400.0))).into(),
                position: (gpui::point(px(150.0), px(330.0))).into(),
                active: true,
            });
            drag.drag_insert_slot = Some(1);
            drop((drag, state));
            cx.notify();
        }
        "history" => {
            frame.open_history_panel(window, cx);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs() as i64);
            let mut state = frame.state.borrow_mut();
            state.history_midnight_unix_sec = now - 3600 * 5;
            state.history = state
                .tabs
                .iter()
                .enumerate()
                .map(|(n, tab)| crate::state::HistoryEntry {
                    url: tab.url.clone(),
                    title: tab.title.clone(),
                    host: tab.url.split('/').nth(2).unwrap_or_default().into(),
                    visit_time_unix_sec: now - n as i64 * 3 * 3600,
                })
                .collect();
            drop(state);
            cx.notify();
        }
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
        // Opened before the clock starts (see `run`); t=0 is the close.
        "history_close" => frame.history_panel.update(cx, |panel, cx| panel.force_close(cx)),
        _ => {}
    }
}

/// Where the pointer scripts of `row_press` / `row_hover_out` aim: the
/// fourth tab row of the default fixture ("Pull request #482"), and a spot
/// of empty sidebar below the list.
const ROW_POINT: (f32, f32) = (100.0, 344.0);
const EMPTY_SIDEBAR_POINT: (f32, f32) = (100.0, 700.0);

fn pointer(cx: &mut HeadlessAppContext, mounted: &Mounted, (x, y): (f32, f32), down: bool) {
    let position = gpui::point(px(x), px(y));
    let modifiers = gpui::Modifiers::default();
    let event = if down {
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            modifiers,
            button: MouseButton::Left,
            click_count: 1,
            first_mouse: false,
        })
    } else {
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position, modifiers, pressed_button: None })
    };
    cx.update_window(mounted.frame.into(), |_, window, cx| {
        window.dispatch_event(event, cx);
    })
    .ok();
    cx.run_until_parked();
}

/// The page cards (`frame::surfaces`): every kind, in both panes' columns.
fn fixture_cards(more: bool) -> Vec<crate::surfaces::Surface> {
    use crate::surfaces::*;
    let button = |key, label: &str, prominent| SurfaceButton { key, label: label.into(), prominent };
    let permission = |quiet| {
        SurfaceFacts::Permission(PermissionPrompt {
            origin: "meet.example.com".into(),
            embedding_origin: None,
            requests: [PermissionKind::Camera, PermissionKind::Microphone]
                .map(|kind| PermissionRequest { kind, chromium_name: String::new() })
                .to_vec(),
            allow_once_available: true,
            quiet,
        })
    };
    let leading: Vec<SurfaceFacts>;
    let trailing: Vec<SurfaceFacts>;
    if more {
        leading = vec![
            permission(true),
            SurfaceFacts::PasswordSave(PasswordSave {
                title: "Save password?".into(),
                origin: "accounts.example.com".into(),
                username: Some("ada@example.com".into()),
                federation: None,
                actions: vec![button(1, "Save", true), button(2, "Never", false)],
            }),
            SurfaceFacts::ContentChip(ContentChip {
                tooltip: "Pop-ups blocked".into(),
                bubble: Some(ChipBubble {
                    title: "Pop-ups blocked:".into(),
                    message: None,
                    entries: vec![ChipEntry { key: 1, title: "https://ads.example.com/promo".into() }],
                    choice: Some(ChipChoice {
                        allow_label: "Always allow pop-ups from news.example.com".into(),
                        block_label: "Continue blocking".into(),
                        allow_selected: false,
                        modifiable: true,
                    }),
                    manage: Some("Manage".into()),
                    done: Some("Done".into()),
                }),
            }),
        ];
        trailing = vec![
            SurfaceFacts::DeviceChooser(DeviceChooser {
                title: "studio.example.com wants to pair".into(),
                options: ["Slim Keyboard", "Desk Mouse", "Studio Display"]
                    .iter()
                    .enumerate()
                    .map(|(n, label)| ChooserOption {
                        key: n as u64 + 1,
                        label: (*label).into(),
                        connected: n == 0,
                        paired: n == 1,
                        signal: Some(4 - n as u8),
                    })
                    .collect(),
                empty_text: "No compatible devices found".into(),
                ok_label: "Pair".into(),
                cancel_label: "Cancel".into(),
                multiple: false,
                choosable: true,
                ok_without_choice: false,
                rescan: true,
                searching: true,
                adapter: ChooserAdapter::Ready,
            }),
            SurfaceFacts::DownloadWarning(DownloadWarning {
                file_name: "installer.dmg".into(),
                summary: "This file may be dangerous".into(),
                detail: Some("Tangent blocked it because it is rarely downloaded.".into()),
                actions: vec![button(1, "Delete", true), button(2, "Keep", false)],
            }),
            SurfaceFacts::ExtensionInstall(ExtensionInstall {
                name: "Readwise".into(),
                title: "Add \"Readwise Highlighter\"?".into(),
                permissions: vec![ExtensionPermission {
                    message: "Read and change your data on all websites".into(),
                    details: Vec::new(),
                }],
                accept_label: Some("Add extension".into()),
                abort_label: "Cancel".into(),
                icon_png: Some(favicon(8)),
            }),
        ];
    } else {
        leading = vec![
            SurfaceFacts::Find(Find {
                text: "tangent".into(),
                text_serial: 1,
                focus_serial: 0,
                result: Some(FindResult { matches: 12, active: 3 }),
                final_update: true,
            }),
            permission(false),
            SurfaceFacts::InfoBar(InfoBar {
                title: None,
                message: "Tangent isn't your default browser".into(),
                link: None,
                ok_label: Some("Set as default".into()),
                cancel_label: None,
                closeable: true,
            }),
        ];
        trailing = vec![
            SurfaceFacts::SadTab(SadTab {
                title: "Aw, Snap!".into(),
                message: "Something went wrong while displaying this webpage.".into(),
                advice: Vec::new(),
                error_code: "Error code: SIGKILL".into(),
                button_label: "Reload".into(),
                link: "Learn more".into(),
            }),
            SurfaceFacts::HttpAuth(HttpAuth {
                origin: "https://intranet.example.com".into(),
                proxy: false,
                not_private: true,
                saved: None,
            }),
        ];
    }
    let pane = |pane| move |(n, facts)| (pane, n, facts);
    leading
        .into_iter()
        .enumerate()
        .map(pane(Pane::Leading))
        .chain(trailing.into_iter().enumerate().map(pane(Pane::Trailing)))
        .map(|(pane, n, facts)| Surface {
            id: SurfaceId(if pane == Pane::Leading { 1 } else { 11 } + n as u64),
            pane,
            facts,
        })
        .collect()
}

/// The surface's default crop in window points.
fn default_crop(surface: &str, state: &WindowState) -> Option<(f32, f32, f32, f32)> {
    let width = state.width as f32;
    let sidebar: f32 = state.effective_sidebar_width().into();
    match surface {
        // library_spaces is the full-window overview: no crop.
        "sidebar" | "library_media" | "library_downloads" | "library_filter" => {
            Some((0.0, 0.0, (sidebar + 80.0).max(380.0), state.height as f32))
        }
        "top_bar" => Some((0.0, 0.0, width, 120.0)),
        "row_press" | "row_hover_out" => Some((0.0, 236.0, sidebar.min(200.0), 220.0)),
        "site_menu_press" => Some((width - 310.0, 40.0, 310.0, 80.0)),
        _ => None,
    }
}

// ---- GPUI glass: the product's backdrop blur, on the CPU -------------------

/// One `BackdropBlur` as the last render drew it, with the premultiplied
/// pixels that lay under it (cropped to its device-px bounds at `origin`),
/// so `capture` can tell glass over the page from glass over chrome.
struct DrawnBlur {
    blur: BackdropBlur,
    origin: (u32, u32),
    below: RgbaImage,
}

thread_local! {
    /// The blurs of the scene `GlassRenderer` rendered last.
    static DRAWN_BLURS: RefCell<Vec<DrawnBlur>> = const { RefCell::new(Vec::new()) };
}

/// The renderer every harness window draws with. gpui's Metal renderer skips
/// `BackdropBlur`, while the product draws its overlay with wgpu, which
/// copies the framebuffer under each blur batch, runs a dual-kawase pyramid
/// over it and replaces the pixels under it with the graded result
/// (gpui_wgpu `blur_backdrop`, shaders.wgsl `fs_backdrop_cut` then
/// `fs_backdrop_blur`). This renders the scene in slices cut at
/// each blur's draw order and runs the same pyramid and grade on the CPU
/// between slices, so every glass surface blurs exactly the GPUI pixels
/// beneath it, whichever code drew it.
struct GlassRenderer {
    metal: MetalRenderer,
}

impl GlassRenderer {
    fn new() -> anyhow::Result<Self> {
        let mut metal = MetalRenderer::new_headless(Default::default())?;
        // Transparent like the product's overlay, so the pages show through.
        metal.update_transparency(true);
        Ok(Self { metal })
    }

    /// Render the primitives `keep` selects, or `None` when there are none.
    fn slice(
        &mut self,
        scene: &Scene,
        size: gpui::Size<DevicePixels>,
        keep: impl Fn(u32, bool) -> bool,
    ) -> anyhow::Result<Option<RgbaImage>> {
        let mut part = Scene::default();
        part.shadows = scene.shadows.iter().filter(|p| keep(p.order, true)).cloned().collect();
        part.quads = scene.quads.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.paths = scene.paths.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.underlines = scene.underlines.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.monochrome_sprites =
            scene.monochrome_sprites.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.subpixel_sprites = scene.subpixel_sprites.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.polychrome_sprites =
            scene.polychrome_sprites.iter().filter(|p| keep(p.order, false)).cloned().collect();
        part.surfaces = scene.surfaces.iter().filter(|p| keep(p.order, false)).cloned().collect();
        let count = part.shadows.len()
            + part.quads.len()
            + part.paths.len()
            + part.underlines.len()
            + part.monochrome_sprites.len()
            + part.subpixel_sprites.len()
            + part.polychrome_sprites.len()
            + part.surfaces.len();
        if count == 0 {
            return Ok(None);
        }
        Ok(Some(self.metal.render_scene_to_image(&part, size)?))
    }
}

impl PlatformHeadlessRenderer for GlassRenderer {
    fn render_scene_to_image(&mut self, scene: &Scene, size: gpui::Size<DevicePixels>) -> anyhow::Result<RgbaImage> {
        // Each distinct blur order is a cut. At a cut's own order a shadow
        // draws before the blur and every other kind after it, as the
        // batch iterator orders by (order, PrimitiveKind).
        let mut cuts: Vec<u32> = scene.backdrop_blurs.iter().map(|blur| blur.order).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let segment = |order: u32, shadow: bool| cuts.partition_point(|&cut| cut < order || (cut == order && !shadow));
        let mut canvas = RgbaImage::new(size.width.0.max(1) as u32, size.height.0.max(1) as u32);
        let mut drawn = Vec::new();
        for index in 0..=cuts.len() {
            if index > 0 {
                let batch: Vec<BackdropBlur> =
                    scene.backdrop_blurs.iter().filter(|blur| blur.order == cuts[index - 1]).copied().collect();
                drawn.extend(blur_backdrop(&mut canvas, &batch));
            }
            if let Some(layer) = self.slice(scene, size, |order, shadow| segment(order, shadow) == index)? {
                over_premultiplied(&mut canvas, &layer);
            }
        }
        DRAWN_BLURS.with(|cell| *cell.borrow_mut() = drawn);
        Ok(canvas)
    }

    fn render_scene(&mut self, _scene: &Scene, _size: gpui::Size<DevicePixels>) -> anyhow::Result<()> {
        // Frames are only read back by `capture`; a per-draw GPU pass would
        // be wasted work.
        Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.metal.sprite_atlas().clone()
    }
}

/// Premultiplied source-over, the blend every GPUI pipeline uses.
fn over_premultiplied(destination: &mut RgbaImage, source: &RgbaImage) {
    for (destination, source) in destination.pixels_mut().zip(source.pixels()) {
        let keep = 255 - source.0[3] as u32;
        for channel in 0..4 {
            let mixed = source.0[channel] as u32 + (destination.0[channel] as u32 * keep + 127) / 255;
            destination.0[channel] = mixed.min(255) as u8;
        }
    }
}

/// A float RGBA texture (premultiplied), sampled like a wgpu texture with
/// a linear, clamp-to-edge sampler.
struct Texture {
    width: usize,
    height: usize,
    texels: Vec<[f32; 4]>,
}

fn srgb_to_linear(value: f32) -> f32 {
    if value < 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(value: f32) -> f32 {
    if value < 0.0031308 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

impl Texture {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, texels: vec![[0.0; 4]; width * height] }
    }

    fn texel(&self, x: isize, y: isize) -> [f32; 4] {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        self.texels[y * self.width + x]
    }

    /// `blur_sample`: bilinear in the stored encoding, then (for the sRGB
    /// framebuffer copy) straightened, linearised and premultiplied again.
    fn sample(&self, u: f32, v: f32, srgb: bool) -> [f32; 4] {
        let x = u * self.width as f32 - 0.5;
        let y = v * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let mut out = [0.0; 4];
        for (dx, dy, weight) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let texel = self.texel(x0 + dx, y0 + dy);
            for channel in 0..4 {
                out[channel] += texel[channel] * weight;
            }
        }
        if srgb && out[3] > 0.0 {
            for channel in 0..3 {
                out[channel] = srgb_to_linear(out[channel] / out[3]) * out[3];
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
enum KawasePass {
    Down,
    Up,
}

/// One `fs_blur_down` / `fs_blur_up` pass into a `width` x `height` target.
fn kawase_pass(source: &Texture, width: usize, height: usize, offset: f32, pass: KawasePass, srgb: bool) -> Texture {
    let mut target = Texture::new(width, height);
    let step = (0.5 / width as f32 * offset, 0.5 / height as f32 * offset);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = ((x as f32 + 0.5) / width as f32, (y as f32 + 0.5) / height as f32);
            let taps: &[(f32, f32, f32)] = match pass {
                KawasePass::Down => &[(0.0, 0.0, 4.0), (-1.0, -1.0, 1.0), (1.0, 1.0, 1.0), (1.0, -1.0, 1.0), (-1.0, 1.0, 1.0)],
                KawasePass::Up => &[
                    (-2.0, 0.0, 1.0),
                    (-1.0, 1.0, 2.0),
                    (0.0, 2.0, 1.0),
                    (1.0, 1.0, 2.0),
                    (2.0, 0.0, 1.0),
                    (1.0, -1.0, 2.0),
                    (0.0, -2.0, 1.0),
                    (-1.0, -1.0, 2.0),
                ],
            };
            let total = match pass {
                KawasePass::Down => 8.0,
                KawasePass::Up => 12.0,
            };
            let mut sum = [0.0; 4];
            for (dx, dy, weight) in taps {
                let sample = source.sample(u + dx * step.0, v + dy * step.1, srgb);
                for channel in 0..4 {
                    sum[channel] += sample[channel] * weight;
                }
            }
            target.texels[y * width + x] = sum.map(|value| value / total);
        }
    }
    target
}

/// `quad_sdf` from shaders.wgsl: signed distance to the rounded rect.
fn quad_sdf(x: f32, y: f32, blur: &BackdropBlur) -> f32 {
    let bounds = blur.bounds;
    let half = (bounds.size.width.0 / 2.0, bounds.size.height.0 / 2.0);
    let center_to_point = (x - (bounds.origin.x.0 + half.0), y - (bounds.origin.y.0 + half.1));
    let radii = blur.corner_radii;
    let radius = match (center_to_point.0 < 0.0, center_to_point.1 < 0.0) {
        (true, true) => radii.top_left.0,
        (true, false) => radii.bottom_left.0,
        (false, true) => radii.top_right.0,
        (false, false) => radii.bottom_right.0,
    };
    let corner = (center_to_point.0.abs() - half.0 + radius, center_to_point.1.abs() - half.1 + radius);
    if radius == 0.0 {
        return corner.0.max(corner.1);
    }
    (corner.0.max(0.0).powi(2) + corner.1.max(0.0).powi(2)).sqrt() + corner.0.max(corner.1).min(0.0) - radius
}

/// One blur batch over `canvas`: the scratch copy, the pyramid, then each
/// blur's graded composite (gpui_wgpu `backdrop_scratch`, `blur_backdrop`,
/// `fs_backdrop_cut`, `fs_backdrop_blur`).
fn blur_backdrop(canvas: &mut RgbaImage, batch: &[BackdropBlur]) -> Vec<DrawnBlur> {
    let (canvas_width, canvas_height) = (canvas.width() as f32, canvas.height() as f32);
    let padded = |blur: &BackdropBlur| {
        let pad = (blur.blur_radius.0 + 12.0).ceil();
        let bounds = blur.bounds;
        (
            bounds.origin.x.0 - pad,
            bounds.origin.y.0 - pad,
            bounds.origin.x.0 + bounds.size.width.0 + pad,
            bounds.origin.y.0 + bounds.size.height.0 + pad,
        )
    };
    let Some(region) = batch.iter().map(padded).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    else {
        return Vec::new();
    };
    let left = region.0.max(0.0).floor() as i64;
    let top = region.1.max(0.0).floor() as i64;
    let right = region.2.min(canvas_width).ceil() as i64;
    let bottom = region.3.min(canvas_height).ceil() as i64;
    if right <= left || bottom <= top {
        return Vec::new();
    }
    let (scratch_width, scratch_height) = ((right - left) as usize, (bottom - top) as usize);
    let mut scratch = Texture::new(scratch_width, scratch_height);
    for y in 0..scratch_height {
        for x in 0..scratch_width {
            let pixel = canvas.get_pixel(left as u32 + x as u32, top as u32 + y as u32);
            scratch.texels[y * scratch_width + x] = pixel.0.map(|value| value as f32 / 255.0);
        }
    }
    let level_size = |level: usize| {
        let divisor = 1usize << (level + 1);
        (scratch_width.div_ceil(divisor).max(1), scratch_height.div_ceil(divisor).max(1))
    };
    let radius = batch.iter().map(|blur| blur.blur_radius.0).fold(1.0_f32, f32::max);
    let mut iterations: usize = match radius {
        radius if radius <= 12.0 => 1,
        radius if radius <= 28.0 => 2,
        radius if radius <= 56.0 => 3,
        _ => 4,
    };
    while iterations > 1 {
        let (width, height) = level_size(iterations - 1);
        if width >= 4 && height >= 4 {
            break;
        }
        iterations -= 1;
    }
    let offset = (radius / (6.0 * (1 << (iterations - 1)) as f32)).clamp(1.0, 3.0);
    let mut down = Vec::with_capacity(iterations);
    for level in 0..iterations {
        let (width, height) = level_size(level);
        let source = down.last().unwrap_or(&scratch);
        let next = kawase_pass(source, width, height, offset, KawasePass::Down, level == 0);
        down.push(next);
    }
    let mut blurred: Option<Texture> = None;
    for level in (0..iterations).rev() {
        let (width, height) = level_size(level);
        let source = blurred.as_ref().unwrap_or(&down[level]);
        let next = kawase_pass(source, width, height, offset, KawasePass::Up, false);
        blurred = Some(next);
    }
    let Some(blurred) = blurred else {
        return Vec::new();
    };

    // Every blur in a batch reads the same framebuffer copy.
    let snapshot = canvas.clone();
    let mut drawn = Vec::new();
    for blur in batch {
        let bounds = blur.bounds;
        let mask = blur.content_mask.bounds;
        let x0 = bounds.origin.x.0.max(mask.origin.x.0).max(0.0).floor() as u32;
        let y0 = bounds.origin.y.0.max(mask.origin.y.0).max(0.0).floor() as u32;
        let x1 = (bounds.origin.x.0 + bounds.size.width.0)
            .min(mask.origin.x.0 + mask.size.width.0)
            .min(canvas_width)
            .ceil()
            .max(0.0) as u32;
        let y1 = (bounds.origin.y.0 + bounds.size.height.0)
            .min(mask.origin.y.0 + mask.size.height.0)
            .min(canvas_height)
            .ceil()
            .max(0.0) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let (px_, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let sample = blurred.sample(
                    (px_ - left as f32) / scratch_width as f32,
                    (py - top as f32) / scratch_height as f32,
                    false,
                );
                let alpha_safe = sample[3].max(0.0001);
                let mut rgb = [sample[0] / alpha_safe, sample[1] / alpha_safe, sample[2] / alpha_safe];
                let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                rgb = rgb.map(|value| luma + (value - luma) * blur.saturation);
                let target = blur.luma_min + (blur.luma_max - blur.luma_min) * luma;
                rgb = if target < luma {
                    rgb.map(|value| value * (target / luma.max(1e-4)))
                } else {
                    rgb.map(|value| value + (target - luma))
                };
                let rgb = rgb.map(|value| linear_to_srgb((value * blur.brightness).clamp(0.0, 1.0)));
                let mask = (0.5 - quad_sdf(px_, py, blur)).clamp(0.0, 1.0);
                if mask <= 0.0 {
                    continue;
                }
                // `fs_backdrop_cut` scales the frame by `1 - mask`, then the
                // composite goes over it: the blur replaces its backdrop.
                let alpha = sample[3] * mask;
                let keep = (1.0 - mask) * (1.0 - alpha);
                let pixel = canvas.get_pixel_mut(x, y);
                for channel in 0..3 {
                    let mixed = rgb[channel] * alpha * 255.0 + pixel.0[channel] as f32 * keep;
                    pixel.0[channel] = mixed.round().clamp(0.0, 255.0) as u8;
                }
                pixel.0[3] = (alpha * 255.0 + pixel.0[3] as f32 * keep).round().clamp(0.0, 255.0) as u8;
            }
        }
        if x1 > x0 && y1 > y0 {
            drawn.push(DrawnBlur {
                blur: *blur,
                origin: (x0, y0),
                below: image::imageops::crop_imm(&snapshot, x0, y0, x1 - x0, y1 - y0).to_image(),
            });
        }
    }
    drawn
}

// ---- the page: a busy article, laid out by GPUI ---------------------------

/// What the host's page layer shows: a dense article with a photo, set by
/// GPUI's real text system, so text behind glass is real glyphs at real
/// sizes and legibility-through-glass can be judged.
struct PageMock {
    photo: Png,
    background: crate::ui_types::Hsla,
    ink: crate::ui_types::Hsla,
    variant: usize,
}

const PAGE_PARAGRAPHS: [&str; 6] = [
    "The last car up the hill leaves the square at twenty past midnight, and on most nights it is full. Nurses finishing a late shift share the wooden benches with bakers on their way in, students who missed the earlier run, and a handful of visitors who came for the view and stayed for the ride.",
    "The line was nearly closed twice in the past decade. Each time the vote was close, and each time the neighbourhood turned out to argue for it, not for nostalgia but for the plain fact that nothing else climbs these streets. A bus cannot make the turn at the chapel; a car cannot park anywhere near it.",
    "Maintenance happens in a depot at the bottom of the valley, where a crew of eleven keeps fourteen cars running on parts that have not been manufactured since the 1960s. When a brake shoe wears out, someone machines a new one by hand. The drawings are kept in a filing cabinet that nobody is allowed to move.",
    "Ridership has climbed every year since the timetable was extended past midnight. The operator credits the change to word of mouth; the riders credit the drivers, several of whom have driven the same route for more than twenty years and greet regulars by name as they board.",
    "Not everyone is convinced. A local business group argues that the money would be better spent on a cable car, which could carry more people with fewer staff. Engineers who have studied the proposal point out that a cable car would need towers in three private gardens and a station where the market now stands.",
    "For now the old cars keep running. On the steepest stretch, just past the bakery, the driver leans on the brake and the whole car hums. Passengers who ride it every night still look out of the window at that point, down over the rooftops to the river, as if they were seeing it for the first time.",
];

const PAGE_HEADLINES: [&str; 2] = [
    "The night tram that keeps a hillside neighbourhood moving",
    "Twelve stops, one hill: a rider's guide to the upper line",
];

const PAGE_RAIL: [&str; 6] = [
    "Harbour ferry adds a dawn crossing for market traders",
    "Why the river path floods every spring, and what might fix it",
    "A bakery that has not changed its recipe in ninety years",
    "Cycle lanes on the avenue: the first month in numbers",
    "The library's new reading room opens to the public",
    "Night markets return to the old customs house",
];

impl Render for PageMock {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let (ink, background) = (self.ink, self.background);
        let muted = ink.opacity(0.62);
        let rule = ink.opacity(0.12);
        let link = crate::ui_types::hsla(0.6, 0.72, 0.42, 1.0);
        let accent = crate::ui_types::hsla(0.02, 0.78, 0.48, 1.0);
        let paragraphs = PAGE_PARAGRAPHS.iter().cycle().skip(self.variant * 2).take(6);
        div()
            .size_full()
            .overflow_hidden()
            .bg(background)
            .text_color(ink)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(52.0))
                    .px(px(40.0))
                    .flex()
                    .items_center()
                    .gap(px(22.0))
                    .border_b_1()
                    .border_color(rule)
                    .child(div().text_size(px(19.0)).font_weight(gpui::FontWeight::BOLD).child("The Hillside Courier"))
                    .children(["News", "Cities", "Transit", "Culture", "Opinion", "Weather", "Puzzles"].map(|item| {
                        div().text_size(px(14.0)).text_color(muted).child(item)
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(px(180.0))
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(15.0))
                            .border_1()
                            .border_color(rule)
                            .flex()
                            .items_center()
                            .text_size(px(13.0))
                            .text_color(muted)
                            .child("Search the archive"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(40.0))
                    .px(px(40.0))
                    .pt(px(26.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(div().text_size(px(12.0)).text_color(accent).font_weight(gpui::FontWeight::BOLD).child("TRANSIT · LONG READ"))
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(34.0))
                                    .line_height(px(40.0))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(PAGE_HEADLINES[self.variant % 2]),
                            )
                            .child(div().w_full().text_size(px(18.0)).line_height(px(26.0)).text_color(muted).child(
                                "Fourteen cars, a crew of eleven and a timetable that now runs past midnight. How an old line became the busiest night route in the city.",
                            ))
                            .child(div().text_size(px(13.0)).text_color(muted).child("By Marta Okafor · 12 min read · Updated 08:40"))
                            .child(gpui::img(crate::ui_types::gpui_image(&self.photo)).w_full().h(px(300.0)).rounded(px(6.0)))
                            .child(div().text_size(px(12.0)).text_color(muted).child(
                                "The upper line at dusk, seen from the chapel steps. Photograph: courier staff.",
                            ))
                            .children(paragraphs.map(|text| {
                                div().w_full().text_size(px(16.0)).line_height(px(26.0)).child(*text)
                            })),
                    )
                    .child(
                        div()
                            .w(px(280.0))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(div().text_size(px(13.0)).font_weight(gpui::FontWeight::BOLD).text_color(muted).child("MOST READ"))
                            .children(PAGE_RAIL.iter().enumerate().map(|(index, title)| {
                                div()
                                    .flex()
                                    .gap(px(12.0))
                                    .pb(px(12.0))
                                    .border_b_1()
                                    .border_color(rule)
                                    .child(div().text_size(px(26.0)).text_color(accent).child(format!("{}", index + 1)))
                                    .child(div().text_size(px(15.0)).line_height(px(21.0)).text_color(link).child(*title))
                            }))
                            .child(
                                div()
                                    .h(px(150.0))
                                    .p(px(18.0))
                                    .rounded(px(6.0))
                                    .bg(crate::ui_types::hsla(0.55, 0.65, 0.36, 1.0))
                                    .text_color(crate::ui_types::white())
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(div().text_size(px(20.0)).font_weight(gpui::FontWeight::BOLD).child("Ride the whole line"))
                                    .child(div().text_size(px(14.0)).line_height(px(20.0)).child(
                                        "A day pass covers every tram, ferry and funicular. Buy it on board.",
                                    )),
                            ),
                    ),
            )
    }
}

// ---- compositing ----------------------------------------------------------

fn rounded_rect_coverage(x: f32, y: f32, rect: (f32, f32, f32, f32), radius: f32) -> f32 {
    let (left, top, w, h) = rect;
    let (right, bottom) = (left + w, top + h);
    // A pill's "full" radius (the toast's) exceeds its half-height.
    let radius = radius.min(w / 2.0).min(h / 2.0);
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

/// The host's floating-panel backdrop (`TangentOverlayBlurredView`): a
/// within-window gaussian with its tint stripped, so only the blur shows.
const GLASS_BLUR: f32 = 20.0;

fn frost(image: &mut RgbaImage, rect: (f32, f32, f32, f32), radius: f32, sigma: f32) {
    let (left, top, w, h) = rect;
    // Sample beyond the panel so its edge blurs what is around it.
    let pad = sigma * 2.0;
    let x0 = (left - pad).max(0.0) as u32;
    let y0 = (top - pad).max(0.0) as u32;
    let x1 = ((left + w + pad) as u32).min(image.width());
    let y1 = ((top + h + pad) as u32).min(image.height());
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let region = image::imageops::crop_imm(image, x0, y0, x1 - x0, y1 - y0).to_image();
    let blurred = image::imageops::fast_blur(&region, sigma);
    for (x, y, pixel) in blurred.enumerate_pixels() {
        let (px_, py) = (x + x0, y + y0);
        let coverage = rounded_rect_coverage(px_ as f32 + 0.5, py as f32 + 0.5, rect, radius);
        if coverage > 0.0 {
            let mut source = *pixel;
            source.0[3] = (source.0[3] as f32 * coverage) as u8;
            blend(image.get_pixel_mut(px_, py), source);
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

fn mount(
    cx: &mut HeadlessAppContext,
    fixture: &Fixture,
    empty: bool,
    theme: &SpaceTheme,
) -> anyhow::Result<Mounted> {
    seed_browser(fixture, theme)?;
    let state = Rc::new(RefCell::new(WindowState::new(
        fixture.width,
        fixture.height,
        std::ptr::null_mut(),
        Some(record_event),
        None,
    )));
    {
        let mut state = state.borrow_mut();
        seed_state(fixture, empty, &mut state);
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
fn tick(cx: &mut HeadlessAppContext, mounted: &Mounted) -> anyhow::Result<()> {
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

/// Pages laid out for one run, keyed by layout size in points and variant
/// (0: the active tab, 1: the Peek page).
struct Pages {
    photo: Png,
    background: crate::ui_types::Hsla,
    ink: crate::ui_types::Hsla,
    laid_out: Vec<((u32, u32, usize), RgbaImage)>,
}

impl Pages {
    fn new(fixture: &Fixture) -> anyhow::Result<Self> {
        let color = hex(&fixture.page_color)?;
        let rgba = crate::ui_types::Rgba {
            r: color.0[0] as f32 / 255.0,
            g: color.0[1] as f32 / 255.0,
            b: color.0[2] as f32 / 255.0,
            a: 1.0,
        };
        let light = 0.2126 * rgba.r + 0.7152 * rgba.g + 0.0722 * rgba.b > 0.5;
        Ok(Self {
            photo: png(landscape(1200, 600, 3)),
            background: rgba.into(),
            ink: if light { crate::ui_types::hsla(0.66, 0.08, 0.13, 1.0) } else { crate::ui_types::hsla(0.0, 0.0, 0.92, 1.0) },
            laid_out: Vec::new(),
        })
    }

    /// The page laid out at `width` x `height` points.
    fn get(&mut self, cx: &mut HeadlessAppContext, width: f32, height: f32, variant: usize) -> anyhow::Result<&RgbaImage> {
        let key = (width.round().max(1.0) as u32, height.round().max(1.0) as u32, variant);
        if let Some(index) = self.laid_out.iter().position(|(laid, _)| *laid == key) {
            return Ok(&self.laid_out[index].1);
        }
        let page = PageMock { photo: self.photo.clone(), background: self.background, ink: self.ink, variant };
        let window = cx.update(|cx| {
            cx.open_window(window_options(key.0 as f64, key.1 as f64), |_, cx| cx.new(|_| page))
        })?;
        // The photo decodes on the executor: draw, let it decode, draw again.
        for _ in 0..3 {
            cx.update_window(window.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })?;
            cx.run_until_parked();
        }
        let image = cx.update_window(window.into(), |_, window, _| window.render_to_image())??;
        cx.update_window(window.into(), |_, window, _| window.remove_window())?;
        cx.run_until_parked();
        self.laid_out.push((key, image));
        Ok(&self.laid_out[self.laid_out.len() - 1].1)
    }
}

/// Put a laid-out page into `rect` (device px), scaled to fit as the host's
/// layer transform scales a receded page.
/// `square_top`: only the bottom corners are rounded.
fn place(image: &mut RgbaImage, page: &RgbaImage, rect: (f32, f32, f32, f32), radius: f32, square_top: bool) {
    let (left, top, w, h) = rect;
    let (width, height) = (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
    let scaled;
    let page = if (page.width(), page.height()) == (width, height) {
        page
    } else {
        scaled = image::imageops::resize(page, width, height, image::imageops::FilterType::Triangle);
        &scaled
    };
    let (x0, y0) = (left.round() as i64, top.round() as i64);
    for (x, y, pixel) in page.enumerate_pixels() {
        let (target_x, target_y) = (x0 + x as i64, y0 + y as i64);
        if target_x < 0 || target_y < 0 || target_x >= image.width() as i64 || target_y >= image.height() as i64 {
            continue;
        }
        let top_half = (target_y as f32) < top + h / 2.0;
        let corner = if square_top && top_half { 0.0 } else { radius };
        let coverage = rounded_rect_coverage(target_x as f32 + 0.5, target_y as f32 + 0.5, rect, corner);
        if coverage > 0.0 {
            let mut source = *pixel;
            source.0[3] = (source.0[3] as f32 * coverage) as u8;
            blend(image.get_pixel_mut(target_x as u32, target_y as u32), source);
        }
    }
}

/// Which surface is being rendered, for the glass-geometry warnings, and
/// the rects already warned about in this run.
struct GlassCheck {
    surface: String,
    theme: String,
    warned: Vec<(i32, i32, i32, i32)>,
}

impl GlassCheck {
    /// Warn about every overlay blur that sits over the page without native
    /// backdrop geometry under it. The overlay's blur samples only GPUI
    /// pixels, so over the page it frosts nothing: unless the host puts its
    /// glass view there (which it does only at the `site_menu_glass` rect),
    /// the page behind shows through sharp. The harness shows it that way.
    fn check(
        &mut self,
        blurs: &[DrawnBlur],
        overlay: &RgbaImage,
        pages: &[((f32, f32, f32, f32), f32)],
        glass: Option<(f32, f32, f32, f32)>,
        scale: f32,
    ) {
        for drawn in blurs {
            let bounds = drawn.blur.bounds;
            let mut over_page = 0usize;
            let mut inside = 0usize;
            for (x, y, pixel) in drawn.below.enumerate_pixels() {
                let (px_, py) = ((drawn.origin.0 + x) as f32 + 0.5, (drawn.origin.1 + y) as f32 + 0.5);
                if quad_sdf(px_, py, &drawn.blur) > 0.0 {
                    continue;
                }
                inside += 1;
                // Under the blur nothing hides the page, and the finished
                // panel is translucent there (an opaque card hides it anyway).
                let (canvas_x, canvas_y) = (drawn.origin.0 + x, drawn.origin.1 + y);
                let translucent = canvas_x < overlay.width()
                    && canvas_y < overlay.height()
                    && overlay.get_pixel(canvas_x, canvas_y).0[3] < 250;
                let see_through = pixel.0[3] < 250 && translucent;
                if see_through && pages.iter().any(|(rect, radius)| rounded_rect_coverage(px_, py, *rect, *radius) > 0.5) {
                    over_page += 1;
                }
            }
            if inside == 0 || over_page < 64 || (over_page as f32) < inside as f32 * 0.02 {
                continue;
            }
            let area = bounds.size.width.0 * bounds.size.height.0;
            let covered = glass.is_some_and(|(x, y, w, h)| {
                let overlap_w = (bounds.origin.x.0 + bounds.size.width.0).min(x + w) - bounds.origin.x.0.max(x);
                let overlap_h = (bounds.origin.y.0 + bounds.size.height.0).min(y + h) - bounds.origin.y.0.max(y);
                overlap_w > 0.0 && overlap_h > 0.0 && overlap_w * overlap_h >= area * 0.9
            });
            if covered {
                continue;
            }
            let rect = (
                (bounds.origin.x.0 / scale).round() as i32,
                (bounds.origin.y.0 / scale).round() as i32,
                (bounds.size.width.0 / scale).round() as i32,
                (bounds.size.height.0 / scale).round() as i32,
            );
            if self.warned.contains(&rect) {
                continue;
            }
            self.warned.push(rect);
            eprintln!(
                "render-surface: WARNING: MISSING GLASS GEOMETRY on `{}` ({}): glass at x={} y={} {}x{} pt sits over the page, \
                 but no native backdrop geometry (site_menu_glass) covers it. The page behind it is rendered UNBLURRED, \
                 as the product shows it. Give this surface an overlay_glass panel_probe.",
                self.surface, self.theme, rect.0, rect.1, rect.2, rect.3,
            );
        }
    }
}

fn capture(
    cx: &mut HeadlessAppContext,
    mounted: &Mounted,
    fixture: &Fixture,
    pages: &mut Pages,
    check: &mut GlassCheck,
) -> anyhow::Result<RgbaImage> {
    let mut overlay = cx.update_window(mounted.frame.into(), |_, window, _| window.render_to_image())??;
    let overlay_blurs = DRAWN_BLURS.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    let mut underlay = cx.update_window(mounted.underlay.into(), |_, window, _| window.render_to_image())??;
    unpremultiply(&mut overlay);
    unpremultiply(&mut underlay);
    let scale = overlay.width() as f32 / fixture.width as f32;
    let scaled = |(x, y, w, h): (f32, f32, f32, f32)| (x * scale, y * scale, w * scale, h * scale);

    let mut image = RgbaImage::from_pixel(overlay.width(), overlay.height(), hex(&fixture.backdrop_color)?);
    layer(&mut image, &underlay);

    let (facts, flush, radius, peek) = {
        let state = mounted.state.borrow();
        let theme = mounted.theme.borrow();
        let flush = crate::state::island_edges(
            state.width as f32,
            state.height as f32,
            state.effective_sidebar_width().into(),
            0.0,
        );
        let peek = PEEK_REPORT.with(Cell::get).filter(|_| state.peek.is_some());
        (UnderlayFacts::capture(&state, &theme), flush, f32::from(theme.metrics.island_radius) * scale, peek)
    };
    let strip = crate::state::TOP_BAR_HEIGHT;
    let mut page_rects = Vec::new();
    // The active page sits in the island below the strip, laid out at the
    // flush size and scaled by the live recede exactly like the plate.
    if let Some((x, y, w, h)) = facts.plate_rect() {
        let (left, top, right, bottom) = flush;
        let page = pages.get(cx, right - left, bottom - top - strip, 0)?;
        let rect = scaled((x, y + strip, w, h - strip));
        // The host rounds only the page's bottom corners
        // (tangent_browser_view_layout.cc `both_bottom`); the strip owns the
        // top ones, so the page's top meets the strip square.
        place(&mut image, page, rect, radius, true);
        page_rects.push((rect, radius));
    }
    if let Some(report) = peek
        && let Some((x, y, w, h)) = facts.plate_rect()
    {
        fill(&mut image, scaled((x, y, w, h)), radius, argb(report.scrim_argb));
    }
    let glass = GLASS.with(Cell::get);
    if let Some((x, y, w, h, corner)) = glass {
        frost(&mut image, scaled((x, y, w, h)), corner * scale, GLASS_BLUR * scale);
    }
    check.check(&overlay_blurs, &overlay, &page_rects, glass.map(|(x, y, w, h, _)| scaled((x, y, w, h))), scale);
    layer(&mut image, &overlay);
    if let Some(report) = peek
        && let Some((x, y, w, h)) = report.presented
    {
        let rect = scaled((x as f32, y as f32, w as f32, h as f32));
        fill(&mut image, rect, 0.0, argb(report.plate_argb));
        // Laid out at its presented size, rounded so a growth sequence
        // reuses layouts instead of setting a page per frame.
        let layout = |value: i32| ((value as f32 / 16.0).round() * 16.0).max(16.0);
        let page = pages.get(cx, layout(w), layout(h), 1)?;
        place(&mut image, page, rect, 0.0, false);
    }
    Ok(image)
}

/// Type `query` into the open palette key by key through the real input
/// path and arm the first row, then stand in for the host's omnibox answer
/// (absent here) with one row of each kind, so the rendered rows carry every
/// treatment at once.
fn type_query(cx: &mut HeadlessAppContext, mounted: &Mounted, query: &'static str) -> anyhow::Result<()> {
    // ⌘A first: the offscreen window never becomes key, so the select-all
    // that Cmd-L opens with does not hold and typing would append. No ↓:
    // the first row is armed untouched, and the shot shows that.
    let typed = (0..query.len()).map(|at| &query[at..at + 1]);
    let keys = std::iter::once("cmd-a").chain(typed);
    for key in keys {
        let key = gpui::Keystroke::parse(key)?;
        cx.update_window(mounted.frame.into(), |_, window, cx| {
            window.dispatch_keystroke(key, cx);
        })?;
        cx.run_until_parked();
    }
    let row = |title: &str, url: &str, kind| crate::state::PaletteSuggestion {
        title: title.into(),
        url: url.into(),
        kind,
    };
    mounted.state.borrow_mut().palette_suggestions = vec![
        row("tangent browser", "https://search.example.com/?q=tangent+browser", crate::state::PaletteSuggestionKind::Search),
        row("Tangent — a browser that keeps your place", "https://tangent.place/", crate::state::PaletteSuggestionKind::History),
        row("tangent.place/changelog", "https://tangent.place/changelog", crate::state::PaletteSuggestionKind::Url),
    ];
    Ok(())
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

/// Render every requested theme of one surface (or, for `glass`, of every
/// glass surface). Returns the written paths.
pub fn run(request: Request) -> anyhow::Result<Vec<PathBuf>> {
    let surfaces: Vec<&str> = match request.surface.as_str() {
        "glass" => GLASS_SURFACES.to_vec(),
        surface if SURFACES.contains(&surface) => vec![surface],
        surface => anyhow::bail!("unknown surface {surface:?}; one of: glass, {}", SURFACES.join(", ")),
    };
    std::fs::create_dir_all(&request.out)?;
    // MacPlatform only lends its text system: windows are TestPlatform's,
    // drawn by `GlassRenderer`, so no window ever reaches the screen.
    let text_system = gpui_macos::MacPlatform::new(false).text_system();
    let cx = HeadlessAppContext::with_platform(text_system, Arc::new(crate::icons::IconAssets), || {
        Ok(Some(Box::new(GlassRenderer::new()?) as Box<dyn PlatformHeadlessRenderer>))
    });
    let virtual_clock = VirtualClock::install();
    if virtual_clock.is_none() {
        eprintln!("render-surface: clock interposer not loaded; frames use real time (not deterministic)");
    }
    let mut clock = Clock { cx, virtual_clock };
    let mut pages = Pages::new(&request.fixture)?;
    let mut written = Vec::new();
    for surface in surfaces {
        for theme_name in &request.themes {
            written.extend(run_one(&mut clock, &mut pages, &request, surface, theme_name)?);
        }
    }
    Ok(written)
}

fn run_one(
    clock: &mut Clock,
    pages: &mut Pages,
    request: &Request,
    surface: &str,
    theme_name: &str,
) -> anyhow::Result<Vec<PathBuf>> {
    let theme = preset(theme_name)?;
    let fixture = &request.fixture;
    let empty = fixture.empty || surface == "landing";
    let mounted = mount(&mut clock.cx, fixture, empty, &theme)?;
    PEEK_REPORT.with(|report| report.set(None));
    GLASS.with(|glass| glass.set(None));
    // Let first-mount work (focus, measured geometry) settle before the
    // surface opens, as a window that has been up for a while has.
    tick(&mut clock.cx, &mounted)?;
    clock.advance(500);
    tick(&mut clock.cx, &mounted)?;
    if matches!(surface, "history_close" | "site_menu_press") {
        let opened = if surface == "history_close" { "history" } else { "site_menu" };
        clock.cx.update_window(mounted.frame.into(), |_, window, cx| {
            if let Some(root) = window.root::<BrowserFrame>().flatten() {
                root.update(cx, |frame, cx| open_surface(opened, frame, window, cx));
            }
        })?;
        tick(&mut clock.cx, &mounted)?;
        clock.advance(400);
        tick(&mut clock.cx, &mounted)?;
    }
    // Pointer scripts rest the pointer on the row first, so the open
    // instant is the press (or the leave), not the hover.
    if matches!(surface, "row_press" | "row_hover_out" | "site_menu_press") {
        // The site menu's first key, on the default 1440pt window.
        let point = if surface == "site_menu_press" { (1185.0, 84.0) } else { ROW_POINT };
        pointer(&mut clock.cx, &mounted, point, false);
        tick(&mut clock.cx, &mounted)?;
        clock.advance(300);
        tick(&mut clock.cx, &mounted)?;
        match surface {
            "row_press" | "site_menu_press" => pointer(&mut clock.cx, &mounted, point, true),
            _ => pointer(&mut clock.cx, &mounted, EMPTY_SIDEBAR_POINT, false),
        }
    }
    clock.cx.update_window(mounted.frame.into(), |_, window, cx| {
        if let Some(root) = window.root::<BrowserFrame>().flatten() {
            root.update(cx, |frame, cx| open_surface(surface, frame, window, cx));
        }
    })?;
    clock.cx.run_until_parked();
    if surface == "command_bar_typed" {
        type_query(&mut clock.cx, &mounted, "tang")?;
    }
    let region = if request.full {
        None
    } else {
        request.crop.or_else(|| default_crop(surface, &mounted.state.borrow()))
    };
    let slug = theme_name.to_lowercase().replace(' ', "-");
    let mut check = GlassCheck { surface: surface.to_string(), theme: theme_name.to_string(), warned: Vec::new() };
    let frames = request.frames.max(1);
    if request.frames <= 1 {
        clock.advance(request.settle_ms);
    }
    let mut written = Vec::new();
    for index in 0..frames {
        if index > 0 {
            clock.advance(request.dt_ms);
        }
        // Two ticks: a render can arm work (a measured geometry, a focus
        // edge) that the next render paints.
        tick(&mut clock.cx, &mounted)?;
        tick(&mut clock.cx, &mounted)?;
        let image = capture(&mut clock.cx, &mounted, fixture, pages, &mut check)?;
        let scale = image.width() as f32 / fixture.width as f32;
        let image = crop(image, region, scale);
        let name = if request.frames <= 1 {
            format!("{surface}_{slug}.png")
        } else {
            format!("{surface}_{slug}_{:03}_{}ms.png", index, index as u64 * request.dt_ms)
        };
        let path = request.out.join(name);
        image.save(&path)?;
        written.push(path);
    }
    clock.cx.update_window(mounted.frame.into(), |_, window, _| window.remove_window())?;
    clock.cx.update_window(mounted.underlay.into(), |_, window, _| window.remove_window())?;
    clock.cx.run_until_parked();
    // The next mount reseeds the catalog; drop what a surface added to it.
    BROWSER.with(|browser| browser.borrow_mut().profile_deletion_refused = None);
    Ok(written)
}

/// Read a fixture file (missing fields take the default fixture's values).
pub fn load_fixture(path: Option<&Path>) -> anyhow::Result<Fixture> {
    match path {
        None => Ok(Fixture::default()),
        Some(path) => Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?),
    }
}

// ---- before | after sheets (scripts/compare-surface.sh) --------------------

struct Sheet {
    title: SharedString,
    tiles: Vec<(SharedString, Arc<gpui::Image>)>,
    columns: usize,
    /// One tile's image size in logical px.
    size: gpui::Size<Pixels>,
}

const SHEET_GAP: f32 = 24.0;
const SHEET_HEADER: f32 = 56.0;
const SHEET_LABEL: f32 = 28.0;

impl Sheet {
    fn window_size(&self) -> (f32, f32) {
        let columns = self.columns.max(1);
        let rows = self.tiles.len().div_ceil(columns).max(1);
        (
            f32::from(self.size.width) * columns as f32 + SHEET_GAP * (columns + 1) as f32,
            SHEET_HEADER + SHEET_GAP * 2.0 + (f32::from(self.size.height) + SHEET_LABEL) * rows as f32 + 12.0 * (rows - 1) as f32,
        )
    }
}

impl Render for Sheet {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size;
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(SHEET_GAP))
            .gap(px(12.0))
            .bg(crate::ui_types::rgb(0x16161a))
            .text_color(crate::ui_types::rgb(0xececf1))
            .child(div().h(px(SHEET_HEADER - 12.0)).text_size(px(20.0)).child(self.title.clone()))
            .children(self.tiles.chunks(self.columns.max(1)).map(|row| {
                div().flex().gap(px(SHEET_GAP)).children(row.iter().map(|(label, image)| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(SHEET_LABEL))
                                .text_size(px(15.0))
                                .text_color(crate::ui_types::rgb(0xa1a1aa))
                                .child(label.clone()),
                        )
                        .child(gpui::img(image.clone()).w(size.width).h(size.height))
                }))
            }))
    }
}

/// Draw `sheet` and read it back.
fn render_sheet(cx: &mut VisualTestAppContext, sheet: Sheet) -> anyhow::Result<RgbaImage> {
    let (width, height) = sheet.window_size();
    let window = cx.update(|cx| cx.open_window(window_options(width as f64, height as f64), |_, cx| cx.new(|_| sheet)))?;
    // Images decode on the executor: draw, let it decode, draw again.
    for _ in 0..3 {
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })?;
        cx.run_until_parked();
    }
    let image = cx.update_window(window.into(), |_, window, _| window.render_to_image())??;
    cx.update_window(window.into(), |_, window, _| window.remove_window())?;
    cx.run_until_parked();
    Ok(image)
}

/// Renders are TestPlatform windows, which are always 2x.
const RENDER_SCALE: f32 = 2.0;

fn read_png(path: &Path) -> anyhow::Result<(Arc<gpui::Image>, RgbaImage)> {
    let bytes = std::fs::read(path)?;
    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)?.to_rgba8();
    Ok((Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)), decoded))
}

/// Pair every PNG in `before` with the same name in `after` and write a
/// labelled before | after sheet for each into `out`.
pub fn compose(before: &Path, after: &Path, labels: [String; 2], out: &Path) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(out)?;
    let mut names: Vec<_> = std::fs::read_dir(before)?
        .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
        .filter(|name| name.to_string_lossy().ends_with(".png") && after.join(name).is_file())
        .collect();
    names.sort();
    if names.is_empty() {
        anyhow::bail!("no PNG name is in both {} and {}", before.display(), after.display());
    }
    let platform = Rc::new(gpui_macos::MacPlatform::new(false));
    let mut cx = VisualTestAppContext::new(platform);
    let scale = RENDER_SCALE;
    let mut written = Vec::new();
    for name in names {
        let (before_image, before_pixels) = read_png(&before.join(&name))?;
        let (after_image, after_pixels) = read_png(&after.join(&name))?;
        let same = before_pixels == after_pixels;
        let width = before_pixels.width().max(after_pixels.width()) as f32 / scale;
        let height = before_pixels.height().max(after_pixels.height()) as f32 / scale;
        let stem = name.to_string_lossy().trim_end_matches(".png").to_string();
        let title = if same { format!("{stem} \u{2014} no pixel change") } else { stem.clone() };
        let sheet = Sheet {
            title: title.into(),
            tiles: vec![
                (labels[0].clone().into(), before_image),
                (labels[1].clone().into(), after_image),
            ],
            columns: 2,
            size: gpui::size(px(width), px(height)),
        };
        let image = render_sheet(&mut cx, sheet)?;
        let path = out.join(format!("{stem}.png"));
        image.save(&path)?;
        written.push(path);
    }
    Ok(written)
}

/// One labelled grid of `files` (each labelled by its file stem), `columns`
/// across, every tile scaled to `tile_width` points.
pub fn contact_sheet(files: &[PathBuf], columns: usize, tile_width: f32, title: &str, out: &Path) -> anyhow::Result<()> {
    let Some(first) = files.first() else {
        anyhow::bail!("--sheet needs at least one PNG");
    };
    let (_, first_pixels) = read_png(first)?;
    let aspect = first_pixels.height() as f32 / first_pixels.width() as f32;
    let mut tiles = Vec::new();
    for file in files {
        let label = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        tiles.push((label.into(), read_png(file)?.0));
    }
    let platform = Rc::new(gpui_macos::MacPlatform::new(false));
    let mut cx = VisualTestAppContext::new(platform);
    let sheet = Sheet {
        title: title.to_string().into(),
        tiles,
        columns,
        size: gpui::size(px(tile_width), px(tile_width * aspect)),
    };
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    render_sheet(&mut cx, sheet)?.save(out)?;
    Ok(())
}
