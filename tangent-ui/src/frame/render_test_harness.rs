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
use crate::state::{BROWSER, LibrarySection, PeekPresentationReport, Png, ProfileKey, Space, Tab, TabKey};
use crate::theme::{PRESETS, SpaceTheme};
use gpui::{Pixels, SharedString, VisualTestAppContext, WindowBackgroundAppearance};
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
    "command_bar_typed",
    "peek",
    "library_media",
    "library_downloads",
    "library_spaces",
    "space_create",
    "theme_picker",
    "landing",
    "cards",
    "cards_more",
    "drag_ghost",
    "history",
    "history_close",
    "row_press",
    "row_hover_out",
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
    png(icon)
}

/// A 96px stand-in for the host's real image/video thumbnail: a dusk sky,
/// a sun and two hills, its hues derived from the index.
fn thumbnail(index: usize) -> Png {
    const SIZE: u32 = 96;
    let hue = (index as f32 * 0.29).fract();
    let to_rgba = |color: gpui::Hsla| {
        let color = gpui::Rgba::from(color);
        Rgba([(color.r * 255.0) as u8, (color.g * 255.0) as u8, (color.b * 255.0) as u8, 255])
    };
    let mut photo = RgbaImage::new(SIZE, SIZE);
    for (x, y, pixel) in photo.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 / SIZE as f32, y as f32 / SIZE as f32);
        let far = 0.62 + 0.08 * (fx * 7.0 + index as f32).sin();
        let near = 0.78 + 0.06 * (fx * 4.0 + 1.3 * index as f32).cos();
        let sun = ((fx - 0.68).powi(2) + (fy - 0.42).powi(2)).sqrt() < 0.09;
        *pixel = to_rgba(if fy > near {
            gpui::hsla((hue + 0.33).fract(), 0.35, 0.22, 1.0)
        } else if fy > far {
            gpui::hsla((hue + 0.5).fract(), 0.3, 0.38, 1.0)
        } else if sun {
            gpui::hsla((hue + 0.1).fract(), 0.9, 0.82, 1.0)
        } else {
            gpui::hsla(hue, 0.55, 0.42 + 0.3 * fy, 1.0)
        });
    }
    png(photo)
}

fn png(image: RgbaImage) -> Png {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("encoding an in-memory PNG cannot fail");
    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes))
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
                is_reader: false,
                space_id: space_id(0),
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
            .map(|Rgba([r, g, b, _])| gpui::rgb(u32::from_be_bytes([0, r, g, b])).into());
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
        })
        .collect();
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
        "command_bar" | "command_bar_typed" => frame.open_palette(PaletteMode::Navigate, window, cx),
        "library_media" => frame.open_library(LibrarySection::Media, window, cx),
        "library_downloads" => frame.open_library(LibrarySection::Downloads, window, cx),
        "library_spaces" => frame.open_library(LibrarySection::Spaces, window, cx),
        "space_create" => frame.open_space_draft(window, cx),
        "theme_picker" => frame.open_theme_picker_for_space(space_id(0), cx),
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
                started_at: gpui::point(px(120.0), px(400.0)),
                position: gpui::point(px(150.0), px(330.0)),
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

fn pointer(cx: &mut VisualTestAppContext, mounted: &Mounted, (x, y): (f32, f32), down: bool) {
    let position = gpui::point(px(x), px(y));
    let window: gpui::AnyWindowHandle = mounted.frame.into();
    if down {
        cx.simulate_mouse_down(window, position, MouseButton::Left, gpui::Modifiers::default());
    } else {
        cx.simulate_mouse_move(window, position, None, gpui::Modifiers::default());
    }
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
        "sidebar" | "library_media" | "library_downloads" | "library_spaces" => {
            Some((0.0, 0.0, (sidebar + 80.0).max(380.0), state.height as f32))
        }
        "top_bar" => Some((0.0, 0.0, width, 120.0)),
        "row_press" | "row_hover_out" => Some((0.0, 236.0, sidebar.min(200.0), 220.0)),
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

fn mount(
    cx: &mut VisualTestAppContext,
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
        let rect = scaled((x, y + strip, w, h - strip));
        page(&mut image, rect, radius, scale, page_color);
        // The host rounds only the page's bottom corners
        // (tangent_browser_view_layout.cc `both_bottom`); the strip owns the
        // top ones, so square the page's top where it meets the strip.
        fill(&mut image, (rect.0, rect.1, rect.2, radius), 0.0, page_color);
    }
    let report = PEEK_REPORT.with(Cell::get).filter(|_| state.peek.is_some());
    if let Some(report) = report
        && let Some((x, y, w, h)) = facts.plate_rect()
    {
        fill(&mut image, scaled((x, y, w, h)), radius, argb(report.scrim_argb));
    }
    drop(state);
    if let Some((x, y, w, h, corner)) = GLASS.with(Cell::get) {
        frost(&mut image, scaled((x, y, w, h)), corner * scale, GLASS_BLUR * scale);
    }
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

/// Type `query` into the open palette key by key through the real input
/// path and arm the first row, then stand in for the host's omnibox answer
/// (absent here) with one row of each kind, so the rendered rows carry every
/// treatment at once.
fn type_query(cx: &mut VisualTestAppContext, mounted: &Mounted, query: &'static str) -> anyhow::Result<()> {
    // ⌘A first: the offscreen window never becomes key, so the select-all
    // that Cmd-L opens with does not hold and typing would append. ↓ last
    // arms the first row, so the shot carries the armed treatment too.
    let typed = (0..query.len()).map(|at| &query[at..at + 1]);
    let keys = std::iter::once("cmd-a").chain(typed).chain(std::iter::once("down"));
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
        let empty = fixture.empty || request.surface == "landing";
        let mounted = mount(&mut clock.cx, fixture, empty, &theme)?;
        PEEK_REPORT.with(|report| report.set(None));
        GLASS.with(|glass| glass.set(None));
        // Let first-mount work (focus, measured geometry) settle before the
        // surface opens, as a window that has been up for a while has.
        tick(&mut clock.cx, &mounted)?;
        clock.advance(500);
        tick(&mut clock.cx, &mounted)?;
        let surface = request.surface.clone();
        if surface == "history_close" {
            clock.cx.update_window(mounted.frame.into(), |_, window, cx| {
                if let Some(root) = window.root::<BrowserFrame>().flatten() {
                    root.update(cx, |frame, cx| open_surface("history", frame, window, cx));
                }
            })?;
            tick(&mut clock.cx, &mounted)?;
            clock.advance(400);
            tick(&mut clock.cx, &mounted)?;
        }
        // Pointer scripts rest the pointer on the row first, so the open
        // instant is the press (or the leave), not the hover.
        if matches!(surface.as_str(), "row_press" | "row_hover_out") {
            pointer(&mut clock.cx, &mounted, ROW_POINT, false);
            tick(&mut clock.cx, &mounted)?;
            clock.advance(300);
            tick(&mut clock.cx, &mounted)?;
            match surface.as_str() {
                "row_press" => pointer(&mut clock.cx, &mounted, ROW_POINT, true),
                _ => pointer(&mut clock.cx, &mounted, EMPTY_SIDEBAR_POINT, false),
            }
        }
        clock.cx.update_window(mounted.frame.into(), |_, window, cx| {
            if let Some(root) = window.root::<BrowserFrame>().flatten() {
                root.update(cx, |frame, cx| open_surface(&surface, frame, window, cx));
            }
        })?;
        clock.cx.run_until_parked();
        if request.surface == "command_bar_typed" {
            type_query(&mut clock.cx, &mounted, "tang")?;
        }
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

// ---- before | after sheets (scripts/compare-surface.sh) --------------------

struct Sheet {
    title: SharedString,
    sides: [(SharedString, Arc<gpui::Image>); 2],
    /// One image's size in logical px.
    size: gpui::Size<Pixels>,
}

const SHEET_GAP: f32 = 24.0;
const SHEET_HEADER: f32 = 56.0;
const SHEET_LABEL: f32 = 28.0;

impl Render for Sheet {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let size = self.size;
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(SHEET_GAP))
            .gap(px(12.0))
            .bg(gpui::rgb(0x16161a))
            .text_color(gpui::rgb(0xececf1))
            .child(div().h(px(SHEET_HEADER - 12.0)).text_size(px(20.0)).child(self.title.clone()))
            .child(div().flex().gap(px(SHEET_GAP)).children(self.sides.iter().map(|(label, image)| {
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(SHEET_LABEL))
                            .text_size(px(15.0))
                            .text_color(gpui::rgb(0xa1a1aa))
                            .child(label.clone()),
                    )
                    .child(gpui::img(image.clone()).w(size.width).h(size.height))
            })))
    }
}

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
    let mut written = Vec::new();
    for name in names {
        let (before_image, before_pixels) = read_png(&before.join(&name))?;
        let (after_image, after_pixels) = read_png(&after.join(&name))?;
        let same = before_pixels == after_pixels;
        // The renders came from this machine's display, so its backing
        // scale maps their pixels back to points.
        let probe = cx.update(|cx| cx.open_window(window_options(100.0, 100.0), |_, cx| cx.new(|_| gpui::Empty)))?;
        let scale = cx.update_window(probe.into(), |_, window, _| {
            let scale = window.scale_factor();
            window.remove_window();
            scale
        })?;
        let width = before_pixels.width().max(after_pixels.width()) as f32 / scale;
        let height = before_pixels.height().max(after_pixels.height()) as f32 / scale;
        let stem = name.to_string_lossy().trim_end_matches(".png").to_string();
        let title = if same { format!("{stem} \u{2014} no pixel change") } else { stem.clone() };
        let sheet_width = width * 2.0 + SHEET_GAP * 3.0;
        let sheet_height = height + SHEET_HEADER + SHEET_LABEL + SHEET_GAP * 2.0;
        let sheet = Sheet {
            title: title.into(),
            sides: [
                (labels[0].clone().into(), before_image),
                (labels[1].clone().into(), after_image),
            ],
            size: gpui::size(px(width), px(height)),
        };
        let window = cx.update(|cx| {
            cx.open_window(window_options(sheet_width as f64, sheet_height as f64), |_, cx| cx.new(|_| sheet))
        })?;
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
        let path = out.join(format!("{stem}.png"));
        image.save(&path)?;
        written.push(path);
    }
    Ok(written)
}
