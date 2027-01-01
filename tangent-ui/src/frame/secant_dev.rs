//! Tangent UI Lab (`tangent://dev`): a structured, extensible Secant developer
//! playground and live state inspector rendered in the browser island with the
//! active Space's live frosted glass theme.
//!
//! Designed as a first-class engineering tool rather than ad-hoc switches:
//! - Every UI test action is a typed [`DevAction`] routed cleanly through
//!   [`RootRequest::DevAction`].
//! - Persisted hints and chrome flags (such as `favorites_hint_dismissed`,
//!   `sidebar_autohide`, `sidebar_url_bar`) read live state and toggle/reset
//!   without restarts.
//! - Surface launchers open any Tangent UI surface on demand without needing to
//!   reproduce preconditions.
//! - Live Inspector displays real-time window, sidebar, theme, and tab metrics.

use std::rc::Rc;

use secant::motion;
use secant::prelude::*;
use secant::theme::Theme;
use secant_kit::chrome::{Glyph, glaze, glyph};

use super::secant_sidebar::{Host, RootRequest};
use crate::state::{BROWSER, ISLAND_RADIUS, PageEngine, WindowState};

/// Element key for the UI Lab surface (input claim & hit-testing).
pub(crate) const PANEL: &str = "tangent-dev-panel";

/// Element key for the top drag strip when frameless (`has_top_bar == false`).
pub(crate) const DRAG_STRIP_KEY: &str = "tangent-dev-drag-strip";

/// Scroll container key for the main content pane.
const SCROLL_KEY: &str = "tangent-dev-scroll";

/// Every structured developer action executable from `tangent://dev`.
/// Adding a new UI test capability is one enum variant + one declarative row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DevAction {
    /// Show (`false`) or dismiss (`true`) the "Drag to add Favorites" card.
    SetFavoritesHintDismissed(bool),
    /// Reset persisted UI hints and chrome layout toggles back to defaults.
    ResetAllHintsAndPrefs,
    /// Toggle sidebar auto-hide mode (persisted).
    ToggleSidebarAutoHide,
    /// Toggle Sidebar URL Bar mode (persisted).
    ToggleSidebarUrlBar,
    /// Collapse or expand the sidebar.
    ToggleSidebarCollapsed,
    /// Fold or unfold the active space's Saved section.
    ToggleSavedSectionCollapsed,
    /// Pulse the top-of-frame loading indicator on/off to inspect animations.
    ToggleLoadingPreview,
    /// Launch Tangent's surface gallery (`tangent://surfaces`): prompt cards,
    /// Tangent Account and sync sheets, and window notices, on sample data.
    OpenSurfacesGallery,
    /// Open `tangent://settings`.
    OpenSettings,
    /// Open `tangent://extensions`.
    OpenExtensions,
    /// Open the active space's Theme Picker popover.
    OpenThemePicker,
    /// Open the active space's Icon Picker popover.
    OpenIconPicker,
    /// Open the About Tangent modal.
    OpenAbout,
    /// Open the Library drawer.
    OpenLibrary,
    /// Open History.
    OpenHistory,
    /// Open the New Space creation draft.
    OpenNewSpaceDraft,
    /// Open the Create Profile sheet.
    OpenProfileSheet,
    /// Launch the First-Run Onboarding overlay.
    OpenOnboarding,
    /// Preview a Profile Rebind notice banner.
    ShowSampleRebindNotice,
    /// Open the Command Bar directly.
    OpenCommandBar,
}

/// Left-rail navigation tabs inside `tangent://dev`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DevSection {
    #[default]
    Hints,
    Chrome,
    Surfaces,
    Inspector,
}

impl DevSection {
    const ALL: [Self; 4] = [Self::Hints, Self::Chrome, Self::Surfaces, Self::Inspector];

    fn slug(self) -> &'static str {
        match self {
            Self::Hints => "hints",
            Self::Chrome => "chrome",
            Self::Surfaces => "surfaces",
            Self::Inspector => "inspector",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Hints => "Hints & State",
            Self::Chrome => "Chrome & Layout",
            Self::Surfaces => "Surfaces",
            Self::Inspector => "Inspector",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Hints => "Inspect, toggle, and reset persisted first-run hints and UI flags.",
            Self::Chrome => "Live chrome modes, sidebar geometry, and loading animation probes.",
            Self::Surfaces => "Launch any Tangent overlay, sheet, or gallery page on demand.",
            Self::Inspector => "Live window, theme, sidebar, and workspace telemetry.",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            Self::Hints => Glyph::Bolt,
            Self::Chrome => Glyph::Sidebar,
            Self::Surfaces => Glyph::Grid,
            Self::Inspector => Glyph::Sliders,
        }
    }
}

/// Live snapshot of browser and window state rendered inside `tangent://dev`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DevModel {
    pub island: [f32; 4],
    pub has_top_bar: bool,
    pub favorites_hint_dismissed: bool,
    pub sidebar_autohide: bool,
    pub sidebar_url_bar: bool,
    pub sidebar_collapsed: bool,
    pub saved_section_collapsed: bool,
    pub displayed_is_loading: bool,
    pub window_fullscreen: bool,
    pub window_size: (u32, u32),
    pub sidebar_width: f32,
    pub effective_sidebar_width: f32,
    pub space_name: String,
    pub profile_name: String,
    pub space_count: usize,
    pub tab_count: usize,
    pub saved_count: usize,
    pub favorite_count: usize,
    pub folder_count: usize,
    pub engine_label: &'static str,
    pub theme_summary: String,
    pub appearance_label: &'static str,
}

impl DevModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        let (island, has_top_bar) = state.tangent_dev_pane().unwrap_or_else(|| {
            let sidebar_w: f32 = state.effective_sidebar_width().into();
            let (left, top, right, bottom) =
                crate::state::island_edges(state.width as f32, state.height as f32, sidebar_w, 0.0);
            (
                [left, top, (right - left).max(0.0), (bottom - top).max(0.0)],
                false,
            )
        });
        let active_space_id = state.active_space_id;
        let (space_name, profile_name, space_count, theme_summary, appearance_label) = BROWSER.with(|b| {
            let browser = b.borrow();
            let active = browser.spaces.iter().find(|sp| Some(sp.id) == active_space_id);
            let space_name = active.map(|sp| sp.name.clone()).unwrap_or_else(|| "None".into());
            let profile_name = active
                .map(|sp| super::space_ftux::profile_display_name(&browser.profiles, &sp.profile_id))
                .unwrap_or_else(|| "Profile".into());
            let (theme_summary, appearance_label) = if let Some(sp) = active {
                let th = &sp.theme;
                let app = match th.appearance {
                    crate::theme::Appearance::Dark => "Dark",
                    crate::theme::Appearance::Light => "Light",
                };
                let stop_count = th.seed_colors.len();
                let seed = th
                    .seed_colors
                    .first()
                    .copied()
                    .map(crate::oklch::Oklch::from_hsla)
                    .unwrap_or(crate::oklch::Oklch { l: 0.2, c: 0.0, h_deg: 0.0 });
                (
                    format!(
                        "{stop_count} stop{} · L {:.2} C {:.2} H {:.0}° · glass {:.0}% · grain {:.0}%",
                        if stop_count == 1 { "" } else { "s" },
                        seed.l,
                        seed.c,
                        seed.h_deg,
                        th.translucency * 100.0,
                        th.grain * 100.0,
                    ),
                    app,
                )
            } else {
                ("Default".into(), if state.system_dark { "Dark" } else { "Light" })
            };
            (space_name, profile_name, browser.spaces.len(), theme_summary, appearance_label)
        });

        let saved_in_space: Vec<_> = state
            .saved_tabs
            .iter()
            .filter(|row| active_space_id.is_none_or(|id| row.space_id() == id))
            .collect();
        let favorite_count = saved_in_space.iter().filter(|r| r.is_favorite).count();
        let folder_count = saved_in_space.iter().filter(|r| r.is_folder).count();
        let saved_count = saved_in_space
            .iter()
            .filter(|r| !r.is_favorite && !r.is_folder)
            .count();
        let tab_count = state
            .tabs
            .iter()
            .filter(|t| active_space_id.is_none_or(|id| t.space_id == id))
            .count();

        Self {
            island,
            has_top_bar,
            favorites_hint_dismissed: crate::state::favorites_hint_dismissed(),
            sidebar_autohide: state.sidebar_autohide,
            sidebar_url_bar: state.sidebar_url_bar,
            sidebar_collapsed: state.sidebar_collapsed,
            saved_section_collapsed: state.saved_section_collapsed,
            displayed_is_loading: state.displayed_is_loading,
            window_fullscreen: state.window_fullscreen,
            window_size: (
                state.width.round().max(0.0) as u32,
                state.height.round().max(0.0) as u32,
            ),
            sidebar_width: state.sidebar_width.into(),
            effective_sidebar_width: state.effective_sidebar_width().into(),
            space_name,
            profile_name,
            space_count,
            tab_count,
            saved_count,
            favorite_count,
            folder_count,
            engine_label: match state.page_engine {
                PageEngine::Chromium => "Chromium (Blink)",
                PageEngine::WebKit => "WebKit",
            },
            theme_summary,
            appearance_label,
        }
    }
}

/// Shared surface palette derived from the active Space theme.
#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    card_fill: Paint,
    card_rim: Paint,
    row_hover: Paint,
    row_press: Paint,
    rail_active: Paint,
    btn_fill: Paint,
    btn_hover: Paint,
    btn_press: Paint,
    btn_rim: Paint,
    rule: Paint,
    badge_on: Paint,
    badge_off: Paint,
}

impl Palette {
    fn of(t: &Theme) -> Self {
        let g = glaze(t);
        if t.dark {
            Self {
                dark: true,
                card_fill: Paint::white(0.045),
                card_rim: Paint::white(0.09),
                row_hover: Paint::white(0.05),
                row_press: Paint::white(0.09),
                rail_active: Paint::white(0.11),
                btn_fill: Paint::white(0.08),
                btn_hover: Paint::white(0.14),
                btn_press: Paint::white(0.20),
                btn_rim: Paint::white(0.12),
                rule: g.rule,
                badge_on: Paint::white(0.14),
                badge_off: Paint::white(0.06),
            }
        } else {
            Self {
                dark: false,
                card_fill: Paint::white(0.55),
                card_rim: Paint::black(0.09),
                row_hover: Paint::black(0.04),
                row_press: Paint::black(0.08),
                rail_active: Paint::black(0.08),
                btn_fill: Paint::white(0.70),
                btn_hover: Paint::white(0.90),
                btn_press: Paint::black(0.08),
                btn_rim: Paint::black(0.10),
                rule: g.rule,
                badge_on: Paint::black(0.10),
                badge_off: Paint::black(0.045),
            }
        }
    }
}

fn send(host: &Rc<Host>, action: DevAction) {
    host.request(RootRequest::DevAction(action));
}

fn section_card(p: Palette, title: &str, rows: Vec<El>) -> El {
    let mut inner = column().fill_width();
    for (idx, item) in rows.into_iter().enumerate() {
        if idx > 0 {
            inner = inner.child(
                row()
                    .fill_width()
                    .padding_xy(16.0, 0.0)
                    .child(
                        el().fill_width()
                            .height(1.0)
                            .hairline_sides([true, false, false, false], p.rule),
                    )
                    .decorative(),
            );
        }
        inner = inner.child(item);
    }
    column()
        .fill_width()
        .gap(8.0)
        .child(
            text(title)
                .font_size(11.5)
                .weight(600.0)
                .letter_spacing(0.35)
                .ink(Ink::Faint)
                .padding_sides([4.0, 0.0, 0.0, 0.0]),
        )
        .child(
            column()
                .fill_width()
                .radius(12.0)
                .squircle()
                .clip()
                .fill(p.card_fill)
                .hairline(p.card_rim)
                .border_place(BorderPlace::Inside)
                .child(inner),
        )
}

fn pill_button(
    key: String,
    label: &'static str,
    p: Palette,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    row()
        .key(key)
        .height(28.0)
        .padding_xy(12.0, 0.0)
        .radius(8.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(p.btn_fill)
        .hairline(p.btn_rim)
        .border_place(BorderPlace::Inside)
        .hover(move |s| s.fill(p.btn_hover))
        .pressed(move |s| s.fill(p.btn_press).scale(0.96))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(label)
        .on_press(on_press)
        .child(text(label).font_size(12.0).weight(550.0).ink(Ink::Primary))
}

fn state_badge(label: &str, active: bool, p: Palette) -> El {
    row()
        .height(20.0)
        .padding_xy(8.0, 0.0)
        .radius(6.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(if active { p.badge_on } else { p.badge_off })
        .hairline(p.card_rim)
        .border_place(BorderPlace::Inside)
        .child(text(label).font_size(11.0).weight(550.0).ink(if active {
            Ink::Primary
        } else {
            Ink::Quiet
        }))
        .decorative()
}

#[allow(clippy::too_many_arguments)]
fn toggle_row(
    cx: &Cx,
    p: Palette,
    key: &'static str,
    title: &'static str,
    detail: &'static str,
    on: bool,
    host: &Rc<Host>,
    action: DevAction,
) -> El {
    let t = cx.theme();
    let fire = host.clone();
    let track_fill = if on {
        Paint::Raw(t.accent, 0.92)
    } else if p.dark {
        Paint::white(0.14)
    } else {
        Paint::black(0.14)
    };
    let thumb = el()
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(Paint::white(0.98))
        .translate(if on { 16.0 } else { 0.0 }, 0.0)
        .animate_look(motion::SNAPPY)
        .decorative();
    let switch_el = row()
        .size(36.0, 20.0)
        .padding_xy(2.0, 2.0)
        .radius(10.0)
        .align(Align::Center)
        .fill(track_fill)
        .hairline(p.card_rim)
        .border_place(BorderPlace::Inside)
        .animate_look(motion::SNAPPY)
        .child(thumb)
        .decorative();
    row()
        .key(format!("dev-row-{key}"))
        .fill_width()
        .padding_xy(16.0, 12.0)
        .gap(14.0)
        .align(Align::Center)
        .hover(move |s| s.fill(p.row_hover))
        .pressed(move |s| s.fill(p.row_press))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Switch)
        .label(title)
        .on_press(move |_| send(&fire, action.clone()))
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(2.0)
                .child(text(title).font_size(13.0).weight(550.0).ink(Ink::Primary))
                .child(text(detail).font_size(11.5).ink(Ink::Quiet).wrap()),
        )
        .child(switch_el)
}

fn action_row(
    p: Palette,
    key: &'static str,
    title: &'static str,
    detail: &'static str,
    button_label: &'static str,
    host: &Rc<Host>,
    action: DevAction,
) -> El {
    let fire = host.clone();
    row()
        .key(format!("dev-row-{key}"))
        .fill_width()
        .padding_xy(16.0, 12.0)
        .gap(14.0)
        .align(Align::Center)
        .hover(move |s| s.fill(p.row_hover))
        .animate_look(motion::SNAPPY)
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(2.0)
                .child(text(title).font_size(13.0).weight(550.0).ink(Ink::Primary))
                .child(text(detail).font_size(11.5).ink(Ink::Quiet).wrap()),
        )
        .child(pill_button(
            format!("dev-btn-{key}"),
            button_label,
            p,
            move |_| {
                send(&fire, action.clone());
            },
        ))
}

fn metric_row(label: &'static str, value: impl Into<String>) -> El {
    row()
        .fill_width()
        .padding_xy(16.0, 10.0)
        .gap(12.0)
        .align(Align::Center)
        .child(
            text(label)
                .font_size(12.5)
                .weight(500.0)
                .ink(Ink::Quiet)
                .grow(),
        )
        .child(
            text(value.into())
                .font_size(12.5)
                .weight(550.0)
                .ink(Ink::Primary),
        )
}

fn surface_tile(
    p: Palette,
    key: &'static str,
    title: &'static str,
    detail: &'static str,
    host: &Rc<Host>,
    action: DevAction,
) -> El {
    let fire = host.clone();
    column()
        .key(format!("dev-surface-{key}"))
        .grow()
        .min_width(200.0)
        .padding_xy(14.0, 12.0)
        .gap(4.0)
        .radius(10.0)
        .squircle()
        .fill(p.card_fill)
        .hairline(p.card_rim)
        .border_place(BorderPlace::Inside)
        .hover(move |s| s.fill(p.btn_hover))
        .pressed(move |s| s.fill(p.btn_press).scale(0.98))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(title)
        .on_press(move |_| send(&fire, action.clone()))
        .child(text(title).font_size(13.0).weight(600.0).ink(Ink::Primary))
        .child(text(detail).font_size(11.5).ink(Ink::Quiet).wrap())
}

/// Render Tangent's native `tangent://dev` UI Lab inside the browser island.
pub(crate) fn element(cx: &mut Cx, model: &DevModel, host: &Rc<Host>) -> El {
    let section_state = cx.state("dev-section", || DevSection::Hints);
    let active = section_state.get(cx);
    let t = cx.theme();
    let p = Palette::of(t);

    let [ix, iy, iw, ih] = model.island;
    let compact = iw < 720.0;
    let rail_w = if compact { 56.0 } else { 208.0 };

    // Left rail: steady 500.0 weight across active/inactive tabs (zero layout shift).
    let rail_items: Vec<El> = DevSection::ALL
        .into_iter()
        .map(|sec| {
            let on = sec == active;
            let state = section_state;
            let label = sec.title();
            let mut item = row()
                .key(format!("dev-rail-{}", sec.slug()))
                .fill_width()
                .height(34.0)
                .padding_xy(if compact { 0.0 } else { 10.0 }, 0.0)
                .gap(10.0)
                .radius(8.0)
                .squircle()
                .align(Align::Center)
                .justify(if compact {
                    Justify::Center
                } else {
                    Justify::Start
                })
                .fill(if on { p.rail_active } else { Paint::Clear })
                .cursor(Cursor::Pointer)
                .role(Role::Tab)
                .label(label)
                .selected(on)
                .on_press(move |act| state.set(act, sec))
                .child(icon(&glyph(sec.glyph())).size(15.0, 15.0).ink(if on {
                    Ink::Primary
                } else {
                    Ink::Quiet
                }));
            if !compact {
                item = item.child(
                    text(label)
                        .font_size(13.0)
                        .weight(500.0)
                        .ink(if on { Ink::Primary } else { Ink::Quiet })
                        .grow()
                        .min_width(0.0)
                        .truncate(),
                );
            }
            if !on {
                item = item
                    .hover(move |s| s.fill(p.row_hover))
                    .pressed(move |s| s.fill(p.row_press))
                    .animate_look(motion::SNAPPY);
            }
            item
        })
        .collect();

    let mut rail = column()
        .width(rail_w)
        .fill_height()
        .padding_sides([
            12.0,
            if model.has_top_bar { 18.0 } else { 24.0 },
            12.0,
            16.0,
        ])
        .gap(4.0)
        .hairline_sides([false, true, false, false], p.rule);
    if !compact {
        rail = rail.child(
            column()
                .fill_width()
                .padding_sides([10.0, 0.0, 6.0, 12.0])
                .gap(2.0)
                .child(
                    text("UI Lab")
                        .font_size(16.0)
                        .weight(650.0)
                        .ink(Ink::Primary),
                )
                .child(
                    text("tangent://dev")
                        .font_size(11.0)
                        .weight(500.0)
                        .ink(Ink::Faint),
                ),
        );
    }
    rail = rail.children(rail_items);
    if !compact {
        rail = rail.child(el().grow()).child(
            row()
                .fill_width()
                .padding_sides([10.0, 8.0, 6.0, 2.0])
                .gap(6.0)
                .align(Align::Center)
                .child(state_badge(model.appearance_label, false, p))
                .child(
                    text(format!("{}×{}", model.window_size.0, model.window_size.1))
                        .font_size(11.0)
                        .ink(Ink::Faint),
                ),
        );
    }

    // Main section body
    let body_children: Vec<El> = match active {
        DevSection::Hints => {
            let fav_visible = !model.favorites_hint_dismissed;
            let fav_card = section_card(
                p,
                "FIRST-RUN & EMPTY-STATE HINTS",
                vec![
                    toggle_row(
                        cx,
                        p,
                        "favorites-hint",
                        "Show \"Drag to add Favorites\" card",
                        "Visible in the sidebar when the active space has 0 favorites. Persisted via NSUserDefaults.",
                        fav_visible,
                        host,
                        DevAction::SetFavoritesHintDismissed(fav_visible),
                    ),
                    row()
                        .fill_width()
                        .padding_xy(16.0, 10.0)
                        .gap(10.0)
                        .align(Align::Center)
                        .child(
                            text("Current Favorites in Space")
                                .font_size(12.0)
                                .ink(Ink::Quiet)
                                .grow(),
                        )
                        .child(state_badge(
                            &if model.favorite_count == 0 {
                                "0 favorites — card eligible".to_string()
                            } else {
                                format!(
                                    "{} favorite{} (card hidden while non-empty)",
                                    model.favorite_count,
                                    if model.favorite_count == 1 { "" } else { "s" }
                                )
                            },
                            model.favorite_count == 0 && fav_visible,
                            p,
                        )),
                ],
            );
            let reset_card = section_card(
                p,
                "QUICK RESETS",
                vec![
                    action_row(
                        p,
                        "reset-all-hints",
                        "Reset all UI hints & layout prefs",
                        "Restores the Favorites empty-state card and resets sidebar auto-hide, sidebar URL bar, and collapsed sections.",
                        "Reset All",
                        host,
                        DevAction::ResetAllHintsAndPrefs,
                    ),
                    action_row(
                        p,
                        "launch-onboarding",
                        "Replay First-Run Onboarding",
                        "Opens Tangent's first-run onboarding flow over this window.",
                        "Launch",
                        host,
                        DevAction::OpenOnboarding,
                    ),
                ],
            );
            vec![fav_card, reset_card]
        }
        DevSection::Chrome => {
            let layout_card = section_card(
                p,
                "CHROME MODES",
                vec![
                    toggle_row(
                        cx,
                        p,
                        "sidebar-autohide",
                        "Auto-hide sidebar",
                        "Retracts the sidebar until the pointer touches the left edge (persisted).",
                        model.sidebar_autohide,
                        host,
                        DevAction::ToggleSidebarAutoHide,
                    ),
                    toggle_row(
                        cx,
                        p,
                        "sidebar-url-bar",
                        "Sidebar URL bar mode",
                        "Hosts navigation + address bar in the sidebar and hides the top bar strip (persisted).",
                        model.sidebar_url_bar,
                        host,
                        DevAction::ToggleSidebarUrlBar,
                    ),
                    toggle_row(
                        cx,
                        p,
                        "sidebar-collapsed",
                        "Collapse sidebar",
                        "Hides the sidebar completely (⌘S).",
                        model.sidebar_collapsed,
                        host,
                        DevAction::ToggleSidebarCollapsed,
                    ),
                    toggle_row(
                        cx,
                        p,
                        "saved-collapsed",
                        "Fold Saved section",
                        "Collapses the Saved tabs list under the active Space header.",
                        model.saved_section_collapsed,
                        host,
                        DevAction::ToggleSavedSectionCollapsed,
                    ),
                ],
            );
            let motion_card = section_card(
                p,
                "ANIMATION PROBES",
                vec![toggle_row(
                    cx,
                    p,
                    "loading-preview",
                    "Simulate active page loading",
                    "Drives the 4-stage top-of-frame loading indicator on demand so you can inspect breathing, bloom, rail, and finish states.",
                    model.displayed_is_loading,
                    host,
                    DevAction::ToggleLoadingPreview,
                )],
            );
            vec![layout_card, motion_card]
        }
        DevSection::Surfaces => {
            let pages_grid = row()
                .fill_width()
                .wrap()
                .gap(10.0)
                .child(surface_tile(
                    p,
                    "surfaces",
                    "Surface Gallery",
                    "All 12 prompt cards live at once (tangent://surfaces).",
                    host,
                    DevAction::OpenSurfacesGallery,
                ))
                .child(surface_tile(
                    p,
                    "settings",
                    "Settings Page",
                    "Native Secant settings tab (tangent://settings).",
                    host,
                    DevAction::OpenSettings,
                ))
                .child(surface_tile(
                    p,
                    "extensions",
                    "Extensions Page",
                    "Native Secant extensions tab (tangent://extensions).",
                    host,
                    DevAction::OpenExtensions,
                ));

            let overlays_grid = row()
                .fill_width()
                .wrap()
                .gap(10.0)
                .child(surface_tile(
                    p,
                    "theme-picker",
                    "Theme Picker",
                    "OKLCH color wheel, presets, glass & grain controls.",
                    host,
                    DevAction::OpenThemePicker,
                ))
                .child(surface_tile(
                    p,
                    "icon-picker",
                    "Space Icon Picker",
                    "Phosphor glyphs & emoji picker for the active space.",
                    host,
                    DevAction::OpenIconPicker,
                ))
                .child(surface_tile(
                    p,
                    "about",
                    "About Tangent",
                    "Frosted glass About modal sheet.",
                    host,
                    DevAction::OpenAbout,
                ))
                .child(surface_tile(
                    p,
                    "library",
                    "Library Drawer",
                    "Downloads, Spaces overview, and archived tabs.",
                    host,
                    DevAction::OpenLibrary,
                ))
                .child(surface_tile(
                    p,
                    "history",
                    "History Panel",
                    "Searchable browsing history overlay.",
                    host,
                    DevAction::OpenHistory,
                ))
                .child(surface_tile(
                    p,
                    "new-space",
                    "New Space Draft",
                    "Interactive Space creation slide-over.",
                    host,
                    DevAction::OpenNewSpaceDraft,
                ))
                .child(surface_tile(
                    p,
                    "profile-sheet",
                    "Create Profile Sheet",
                    "Modal sheet for creating a browser profile.",
                    host,
                    DevAction::OpenProfileSheet,
                ))
                .child(surface_tile(
                    p,
                    "rebind-notice",
                    "Rebind Notice Banner",
                    "Preview a sample profile-rebind toast banner.",
                    host,
                    DevAction::ShowSampleRebindNotice,
                ))
                .child(surface_tile(
                    p,
                    "command-bar",
                    "Command Bar",
                    "Open the frosted Command Bar / omnibox overlay.",
                    host,
                    DevAction::OpenCommandBar,
                ));

            vec![
                column()
                    .fill_width()
                    .gap(8.0)
                    .child(
                        text("NATIVE SECANT PAGES")
                            .font_size(11.5)
                            .weight(600.0)
                            .letter_spacing(0.35)
                            .ink(Ink::Faint),
                    )
                    .child(pages_grid),
                column()
                    .fill_width()
                    .gap(8.0)
                    .child(
                        text("POPOVERS, SHEETS & OVERLAYS")
                            .font_size(11.5)
                            .weight(600.0)
                            .letter_spacing(0.35)
                            .ink(Ink::Faint),
                    )
                    .child(overlays_grid),
            ]
        }
        DevSection::Inspector => {
            let window_card = section_card(
                p,
                "WINDOW & GEOMETRY",
                vec![
                    metric_row(
                        "Window size",
                        format!("{} × {} pt", model.window_size.0, model.window_size.1),
                    ),
                    metric_row(
                        "Sidebar width",
                        format!(
                            "{:.0} pt (effective {:.0} pt)",
                            model.sidebar_width, model.effective_sidebar_width
                        ),
                    ),
                    metric_row(
                        "Native fullscreen",
                        if model.window_fullscreen { "Yes" } else { "No" },
                    ),
                    metric_row("Active engine", model.engine_label),
                ],
            );
            let space_card = section_card(
                p,
                "ACTIVE SPACE & THEME",
                vec![
                    metric_row(
                        "Space",
                        format!("{} ({} total)", model.space_name, model.space_count),
                    ),
                    metric_row("Profile", model.profile_name.clone()),
                    metric_row("Appearance", model.appearance_label),
                    metric_row("Theme", model.theme_summary.clone()),
                    metric_row(
                        "Tabs",
                        format!(
                            "{} today · {} saved · {} folders · {} favorites",
                            model.tab_count,
                            model.saved_count,
                            model.folder_count,
                            model.favorite_count
                        ),
                    ),
                ],
            );
            let flags_card = section_card(
                p,
                "PERSISTED UI FLAGS",
                vec![
                    metric_row(
                        "favorites_hint_dismissed",
                        if model.favorites_hint_dismissed {
                            "true"
                        } else {
                            "false"
                        },
                    ),
                    metric_row(
                        "sidebar_autohide",
                        if model.sidebar_autohide {
                            "true"
                        } else {
                            "false"
                        },
                    ),
                    metric_row(
                        "sidebar_url_bar",
                        if model.sidebar_url_bar {
                            "true"
                        } else {
                            "false"
                        },
                    ),
                ],
            );
            vec![window_card, space_card, flags_card]
        }
    };

    let under_header = cx.scroll_edges(SCROLL_KEY).unwrap_or_default().before;
    let header = column()
        .fill_width()
        .padding_sides([
            28.0,
            if model.has_top_bar { 20.0 } else { 26.0 },
            28.0,
            14.0,
        ])
        .gap(4.0)
        .hairline_sides([false, false, under_header, false], p.rule)
        .child(
            text(active.title())
                .font_size(20.0)
                .weight(650.0)
                .ink(Ink::Primary),
        )
        .child(text(active.subtitle()).font_size(12.5).ink(Ink::Quiet));

    let content = column()
        .key(SCROLL_KEY)
        .fill_width()
        .grow()
        .min_height(0.0)
        .padding_sides([28.0, 14.0, 28.0, 32.0])
        .gap(18.0)
        .scroll()
        .children(body_children);

    let main_col = column()
        .grow()
        .min_width(0.0)
        .fill_height()
        .child(header)
        .child(content);

    // Subtle frosted veil matching tangent://settings & tangent://extensions
    // so the active Space's gradient and translucency shine straight through.
    let surface_fill = if p.dark {
        Paint::white(0.025)
    } else {
        Paint::white(0.32)
    };
    let border_rim = if p.dark {
        Paint::white(0.08)
    } else {
        Paint::black(0.08)
    };
    let radii = if model.has_top_bar {
        [0.0, 0.0, ISLAND_RADIUS, ISLAND_RADIUS]
    } else {
        [ISLAND_RADIUS; 4]
    };

    let mut page = stack()
        .key(PANEL)
        .left(ix)
        .top(iy)
        .size(iw, ih)
        .radii(radii)
        .squircle()
        .clip()
        .fill(surface_fill)
        .hairline(border_rim)
        .border_place(BorderPlace::Inside)
        .label("Tangent UI Lab")
        .child(row().fill_width().fill_height().child(rail).child(main_col));

    if !model.has_top_bar {
        page = page.child(
            el().key(DRAG_STRIP_KEY)
                .left(0.0)
                .top(0.0)
                .fill_width()
                .height(22.0)
                .pass_through()
                .decorative(),
        );
    }

    page
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{is_secant_native_page_url, is_tangent_dev_url};

    #[test]
    fn tangent_dev_urls_match_as_native_secant_pages() {
        for url in [
            "tangent://dev",
            "tangent://dev/",
            "TANGENT://DEV",
            "about:blank#tangent-dev",
        ] {
            assert!(is_tangent_dev_url(url), "{url} should match");
            assert!(is_secant_native_page_url(url), "{url} should be native");
        }
        assert!(!is_tangent_dev_url("https://example.com"));
        assert!(!is_tangent_dev_url("tangent://settings"));
    }

    #[test]
    fn dev_lab_renders_cleanly_in_dark_and_light_themes() {
        use std::cell::RefCell;
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            820.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        let host = Host::new(
            state.clone(),
            crate::frame::HostBridge::for_window(state.clone()),
        );
        let model = DevModel::capture(&state.borrow());
        for appearance in [
            crate::theme::Appearance::Dark,
            crate::theme::Appearance::Light,
        ] {
            let space_theme = crate::theme::SpaceTheme {
                appearance,
                ..crate::theme::SpaceTheme::default()
            };
            let spec = crate::frame::secant_overlay::theme_spec(&crate::theme::Theme::resolve(
                &space_theme,
            ));
            let m = model.clone();
            let h = host.clone();
            let mut ui = secant::Ui::new(spec, move |cx| {
                stack()
                    .fill_width()
                    .fill_height()
                    .child(element(cx, &m, &h))
            });
            ui.frame_at(1280.0, 820.0, 0.0);
            assert!(ui.rect_of_key(PANEL).is_some(), "panel should lay out");
            assert!(
                ui.rect_of_key("dev-row-favorites-hint").is_some(),
                "favorites hint control should render"
            );
        }
    }
}
