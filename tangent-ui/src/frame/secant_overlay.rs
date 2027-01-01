//! The window's overlay: ONE Secant root per window, which draws every surface
//! in front of the pages and takes all of the window's input, so there is one
//! hit-test tree and one keyboard answer per window.
//!
//! [`super::BrowserFrame`] owns the window's state machinery (it writes the
//! shared theme and runs the clocks); this root draws what that state says. The
//! behavioural gate (`behaviour_gate.rs`) holds each surface to its state
//! transitions, commands, host events, page-versus-chrome hit regions, focus,
//! keys and accessibility names for scripted input.
//!
//! Host callbacks. Every input this root handles is dispatched inside a
//! [`super::DispatchGuard`]: a handler's host event
//! ([`super::HostBridge::emit`]) is queued and sent when the outermost guard
//! drops, after the root's borrow is released, so the host can re-enter any FFI
//! entry point (rule: never hold a borrow across a host callback).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use secant::Rounding;
use secant::prelude::*;

use super::agent_overlay::{AgentOverlayPaint, Mark};
use super::drag_regions::{self, ChromeGeometry, DragRegionUi, probe_keys};
use super::host_now;
use super::palette::PaletteProjection;
use super::secant_command_bar;
use super::secant_host::{HostLayer, Schedule, Tick, host_frame, paint, report};
use super::secant_sidebar::{self, SidebarHost, flyouts};
use super::secant_top_bar::{self, RootFacts, TopBarModel};
use super::sidebar_model::SidebarModel;
use super::{DispatchGuard, HostBridge, StripScrim};
use crate::state::WindowState;
use crate::theme::Theme;

/// Everything the overlay paints, derived from the window's state and the
/// shared theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OverlayPaint {
    /// The sidebar.
    pub sidebar: Option<SidebarModel>,
    /// The active tab's page, when it is one this root draws.
    pub drawn_page: Option<DrawnPage>,
    pub recent: Vec<crate::state::DownloadRow>,
    pub arrival: Option<crate::state::DownloadArrival>,
    pub download_notice: Option<(f32, f32, f32)>,
    pub saved_revision: u64,
    /// The window's top bar.
    pub top_bar: Option<TopBarModel>,
    /// The prompt cards over the page.
    pub prompts: Option<super::secant_surfaces::PromptsModel>,
    /// The command bar, while it is open.
    pub command_bar: Option<PaletteProjection>,
    /// The site menu, while it is open.
    pub back_history: Option<super::secant_back_history::Menu>,
    pub site_menu: Option<super::secant_site_menu::SiteMenuModel>,
    pub(super) translation: Option<super::translation::Model>,
    /// Landing, while the space is empty.
    pub landing: Option<super::secant_landing::LandingModel>,
    /// "Active in another window" overlay, while another viewport holds this tab.
    pub remote_active: Option<super::secant_remote_active::RemoteActiveModel>,
    /// First-run onboarding surface, while active on this window.
    pub onboarding: Option<super::secant_onboarding::OnboardingViewModel>,
    pub checking_mail: bool,
    /// A new space's draft, while it is presented (in the sidebar's sheet).
    pub draft: Option<super::secant_space_draft::DraftModel>,
    /// The Library, while it is open or leaving (in the sidebar's place).
    pub library: Option<super::secant_library::LibraryModel>,
    /// The Reading List section, while it has entries.
    pub reading_list: Option<secant_sidebar::ReadingListModel>,
    /// Library · Spaces, while it is wanted or still leaving.
    pub overview: Option<super::library_overview::OverviewProjection>,
    /// The extension popup's panel, while its page shows.
    pub extension_popup: Option<super::extension_popup::ExtensionPopupProjection>,
    /// The docked extension side panel header + 8pt resize divider.
    pub extension_side_panel: Option<super::secant_extension_side_panel::ExtensionSidePanelModel>,
    /// The docked DevTools dividers, one per pane with a panel.
    pub dividers: Vec<super::secant_devtools_divider::DividerModel>,
    /// The split divider, while the island shows a split.
    pub split_divider: Option<super::secant_devtools_divider::SplitDividerModel>,
    /// The page-edge drop targets a dragged Today tab may land on.
    pub page_drop: Option<super::secant_page_drop::PageDropModel>,
    /// The sidebar's edge: the resize handle and the auto-hide strip.
    pub edge: Option<super::secant_sidebar_edge::EdgeModel>,
    /// The sidebar's parts beyond its model.
    pub sidebar_extras: secant_sidebar::SidebarExtras,
    /// The profile rebind notice, until it is pressed.
    pub rebind: Option<super::secant_rebind_notice::RebindModel>,
    /// The Create a Profile sheet, while it is open.
    pub profile_sheet: Option<super::secant_profile_sheet::ProfileSheetModel>,
    /// The space icon picker, while it is mounted.
    pub icon_picker: Option<super::spaces::IconPickerProjection>,
    /// The space theme picker, while it is mounted.
    pub theme_picker: Option<super::secant_theme_picker::ThemePickerModel>,
    /// The window's width in points (the command bar sizes from it).
    pub width: f32,
    /// The window's height in points (the Spaces stage's).
    pub height: f32,
    /// Live sidebar resize drag: layout boxes snap instead of springing.
    pub sidebar_resizing: bool,
    /// Live split divider drag: the panes' boxes track it, no spring.
    pub split_dragging: bool,
    pub scrim: Option<StripScrim>,
    /// The Peek card, while it shows.
    pub peek: Option<super::secant_peek::PeekModel>,
    /// A Peek is attached: its keys are live, card shown or not.
    pub peek_attached: bool,
    pub agent: AgentOverlayPaint,
    /// The kit theme the chrome wears: the frame's resolved theme (a draft, a
    /// swipe's blend and a slide included).
    pub theme: Option<ThemeSpec>,
    /// The Oklab lightness band the chrome stands on: the frame over the
    /// host's backdrop ([`composite_band`]).
    pub backdrop: Option<(f32, f32)>,
    /// The host's underlying frame color (non-linear sRGB) behind transparent
    /// regions of this overlay layer, so glass panels straddling the sidebar
    /// and captured page blur seamlessly across the seam with zero hard edge.
    pub backdrop_under: Option<[f32; 3]>,
    /// True while a live WebKit tab is shown (no captured page texture can
    /// back glass panels, so they render the frosted acrylic fallback).
    pub webkit_active: bool,
    pub saved_data: Option<([f32; 4], bool, Option<Rc<super::secant_saved_data::Model>>)>,
    /// The floating About Tangent popup, while open.
    pub about: Option<super::secant_about::AboutModel>,
    /// The full-window Tangent Settings modal, while open.
    pub settings: Option<super::secant_settings::SettingsModel>,
    /// Native `tangent://extensions` page, while open.
    pub extensions: Option<super::secant_extensions::ExtensionsModel>,
    /// Native `tangent://history` page, while open.
    pub history: Option<super::secant_history::HistoryModel>,
    /// Counts the times the shown page's search was asked for.
    pub page_search: u64,
    /// Native `tangent://dev` UI Lab page, while open.
    pub dev: Option<super::secant_dev::DevModel>,
    /// Live `tangent://surfaces` preview gallery pane `(rect, has_top_bar)`.
    pub surfaces_gallery: Option<([f32; 4], bool, super::secant_catalog::CatalogFacts)>,
    /// Top-gutter loading indicator in frameless Sidebar URL Bar mode
    /// `(island_left, island_width, loading)` so loading stays at the top of
    /// the frame even when the URL bar lives in the sidebar.
    pub frameless_loading: Option<(f32, f32, bool)>,
    /// True when the open Site Menu was triggered from the Lock icon.
    pub site_menu_from_lock: bool,
}

/// The band of lightness the frame shows: every stop of `theme`'s frame at
/// its glass alpha, composited in linear light over the host's backdrop
/// band at continuous `light_weight` (`0.0` dark clamp, `1.0` light clamp).
/// An opaque flat frame is one point.
pub(crate) fn composite_band_for_lightness(theme: &Theme, light_weight: f32) -> (f32, f32) {
    let t = light_weight.clamp(0.0, 1.0);
    let (dark_lo, dark_hi) = secant_kit::host_band(true);
    let (light_lo, light_hi) = secant_kit::host_band(false);
    let host_lo = dark_lo + (light_lo - dark_lo) * t;
    let host_hi = dark_hi + (light_hi - dark_hi) * t;
    let over =
        |l: f32, alpha: f32, host: f32| (alpha * l.powi(3) + (1.0 - alpha) * host.powi(3)).cbrt();
    std::iter::once(theme.frame_base)
        .chain(theme.frame_stops.iter().copied())
        .fold((1.0_f32, 0.0_f32), |(lo, hi), stop| {
            let l = crate::oklch::Oklch::from_hsla(stop).l;
            (
                lo.min(over(l, stop.a, host_lo)),
                hi.max(over(l, stop.a, host_hi)),
            )
        })
}

/// The band of lightness the frame shows over a settled dark or light host
/// backdrop.
pub(crate) fn composite_band(theme: &Theme, host_dark: bool) -> (f32, f32) {
    composite_band_for_lightness(theme, if host_dark { 0.0 } else { 1.0 })
}

/// The non-linear sRGB base color visually behind transparent chrome regions of
/// this overlay (e.g. the sidebar), composited at `frame_base.a` over the
/// host backdrop midpoint so glass panels straddling the sidebar and captured
/// page blur continuously across the seam without leaking unblurred host edges.
pub(crate) fn backdrop_under_color(theme: &Theme) -> [f32; 3] {
    let (r, g, b) =
        crate::theme::hsl_to_rgb(theme.frame_base.h, theme.frame_base.s, theme.frame_base.l);
    let a = theme.frame_base.a.clamp(0.0, 1.0);
    if a >= 0.999 {
        return [r, g, b];
    }
    let t = theme.backdrop_lightness.clamp(0.0, 1.0);
    let host = 0.06 + (0.85 - 0.06) * t;
    [
        r * a + host * (1.0 - a),
        g * a + host * (1.0 - a),
        b * a + host * (1.0 - a),
    ]
}

/// The kit theme for the frame's resolved theme: its representative frame
/// color projected onto the kit's seed manifold, in the same appearance.
/// Clamps lightness into the appearance's safe band so Secant's polarity
/// (`theme.dark`, glass material, and `Ink` tokens) can never diverge from
/// `theme.appearance`.
pub(crate) fn theme_spec(theme: &Theme) -> ThemeSpec {
    let tone = crate::oklch::Oklch::from_hsla(theme.frame_base);
    let safe_l = match theme.appearance {
        crate::theme::Appearance::Light => tone
            .l
            .clamp(crate::oklch::LIGHT_BAND.0, crate::oklch::LIGHT_BAND.1),
        crate::theme::Appearance::Dark => tone
            .l
            .clamp(crate::oklch::DARK_BAND.0, crate::oklch::DARK_SAFE_MAX),
    };
    let seed = Seed::project(secant::color::Oklch {
        l: safe_l,
        c: tone.c,
        h_deg: tone.h_deg,
    });
    let appearance = match theme.appearance {
        crate::theme::Appearance::Light => Appearance::Light,
        crate::theme::Appearance::Dark => Appearance::Dark,
    };
    ThemeSpec { seed, appearance }
}

/// A page this root draws in a tab, by the name assistive technology reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawnPage(&'static str);

impl DrawnPage {
    const SETTINGS: Self = Self("Settings");
    const EXTENSIONS: Self = Self("Extensions");
    const HISTORY: Self = Self("History");
    const DEVELOPER: Self = Self("Developer");
    const SURFACES: Self = Self("Surfaces");

    /// The active tab's.
    fn active(state: &WindowState) -> Option<Self> {
        let active = state
            .active_tab_id
            .as_ref()
            .filter(|_| !state.empty_state)?;
        Self::at(&state.tabs.iter().find(|tab| &tab.key == active)?.url)
    }

    /// The one at this address.
    pub(super) fn at(url: &str) -> Option<Self> {
        use crate::commands::SavedData;
        Some(match crate::state::saved_data_for_url(url) {
            Some(SavedData::Passwords) => Self("Passwords"),
            Some(SavedData::Addresses) => Self("Addresses"),
            Some(SavedData::Payments) => Self("Payments"),
            None if crate::state::is_tangent_settings_url(url) => Self::SETTINGS,
            None if crate::state::is_tangent_extensions_url(url) => Self::EXTENSIONS,
            None if crate::state::is_tangent_history_url(url) => Self::HISTORY,
            None if crate::state::is_tangent_dev_url(url) => Self::DEVELOPER,
            None if crate::state::is_tangent_surfaces_url(url) => Self::SURFACES,
            None => return None,
        })
    }

    /// Whether Find is for the page that shows and not for Chromium.
    pub(crate) fn finds(state: &WindowState) -> bool {
        state.peek.is_none()
            && Self::active(state).is_some_and(|page| page.search_field().is_some())
    }

    fn is_saved_data(self) -> bool {
        ![
            Self::SETTINGS,
            Self::EXTENSIONS,
            Self::HISTORY,
            Self::DEVELOPER,
            Self::SURFACES,
        ]
        .contains(&self)
    }

    /// The field that searches it, which Find goes to: a page drawn here has
    /// no text Chromium could look through.
    fn search_field(self) -> Option<&'static str> {
        match self {
            Self::EXTENSIONS => Some(super::secant_extensions::SEARCH_FIELD),
            Self::HISTORY => Some(super::secant_history::FIELD),
            _ => None,
        }
    }
}

type AnswersUrl = fn(&str) -> bool;

/// Each page Tangent draws: its element, and the addresses it answers.
const DRAWN_PAGES: [(&str, AnswersUrl); 6] = [
    (
        super::secant_settings::PANEL,
        crate::state::is_tangent_settings_url,
    ),
    (
        super::secant_extensions::PANEL,
        crate::state::is_tangent_extensions_url,
    ),
    (
        super::secant_history::PANEL,
        crate::state::is_tangent_history_url,
    ),
    (super::secant_saved_data::PANEL, |url| {
        crate::state::saved_data_for_url(url).is_some()
    }),
    (super::secant_dev::PANEL, crate::state::is_tangent_dev_url),
    (
        super::secant_surfaces::GALLERY_PANEL,
        crate::state::is_tangent_surfaces_url,
    ),
];

/// The focused control of a drawn page: the page's element and how wide it
/// was, the control's key, and whether its focus showed.
struct HeldPlace {
    panel: &'static str,
    width: f32,
    key: String,
    shown: bool,
}

/// Where the keyboard is when a drawn page takes it: before the page's first
/// control, so Tab goes on into the page. Nothing shows there.
const PAGE_START: &str = "drawn-page-start";

fn page_start(page: DrawnPage, panel: &'static str) -> El {
    el().key(PAGE_START)
        .page_keys(panel)
        .left(0.0)
        .top(0.0)
        .width(0.0)
        .height(0.0)
        .role(Role::Group)
        .label(page.0)
        .focus_on_press()
        .focus_ring(false)
}

impl OverlayPaint {
    fn allows_sidebar_hover(&self) -> bool {
        self.sidebar.is_some()
            && self.can_clear_tab_selection()
            && self.onboarding.is_none()
            && self.overview.is_none()
            && self.rebind.is_none()
            && self.extension_popup.is_none()
            && self.about.is_none()
            && !self.sidebar_resizing
            && !self
                .sidebar_extras
                .sheet
                .as_ref()
                .is_some_and(|sheet| sheet.swiping)
    }

    fn can_clear_tab_selection(&self) -> bool {
        self.command_bar.is_none()
            && self.draft.is_none()
            && self.profile_sheet.is_none()
            && self.sidebar_extras.rename.is_none()
            && self.icon_picker.is_none()
            && self.theme_picker.is_none()
            && self.library.is_none()
            && self
                .prompts
                .as_ref()
                .is_none_or(|prompts| prompts.keys().is_empty())
            && !self.peek_attached
            && self.back_history.is_none()
            && self.site_menu.is_none()
            && self.translation.is_none()
    }

    /// The capture for one tick. HTML5 fullscreen paints no chrome.
    pub(crate) fn capture(state: &WindowState, theme: &Theme, facts: &RootFacts) -> Self {
        let scrim = if state.fullscreen {
            None
        } else {
            super::peek_strip_scrim(
                theme,
                state.effective_sidebar_width(),
                state.width as f32,
                state.peek_recede,
            )
        };
        // Put away, the sidebar is not drawn; a space draft or the Library
        // overrides that.
        let draft = facts
            .draft
            .clone()
            .map(|draft| super::secant_space_draft::DraftModel::capture(draft, theme));
        let library = facts.library.clone().map(|lib| {
            super::secant_library::LibraryModel::capture(
                lib,
                theme,
                state.sidebar_width.into(),
                state.effective_sidebar_width().into(),
                state.height as f32,
            )
        });
        let put_away = draft.is_none()
            && library.is_none()
            && super::sidebar_put_away(
                state.sidebar_collapsed,
                state.sidebar_transition_width.is_some(),
                state.sidebar_autohide,
                state.sidebar_peek,
            );
        let sidebar = (!state.fullscreen && !put_away).then(|| SidebarModel::capture(state));
        let overview = if state.fullscreen {
            None
        } else {
            facts.overview.clone()
        };
        let hide_native_pages = state.fullscreen
            || overview.is_some()
            || state.space_draft_layout_active()
            || facts.onboarding.is_some();
        let drawn_page = (!hide_native_pages)
            .then(|| DrawnPage::active(state))
            .flatten();
        let saved_data = (!hide_native_pages)
            .then(|| state.tangent_saved_data_pane())
            .flatten()
            .map(|(rect, bar)| (rect, bar, state.saved_data.clone()));
        let settings_pane = (!hide_native_pages)
            .then(|| state.tangent_settings_pane())
            .flatten();
        let extensions_pane = (!hide_native_pages)
            .then(|| state.tangent_extensions_pane())
            .flatten();
        let history = (!hide_native_pages)
            .then(|| state.tangent_history_pane())
            .flatten()
            .zip(facts.history.clone())
            .map(
                |((island, has_top_bar), history)| super::secant_history::HistoryModel {
                    history,
                    island,
                    has_top_bar,
                },
            );
        let dev_pane = (!hide_native_pages)
            .then(|| state.tangent_dev_pane())
            .flatten();
        let surfaces_gallery = (!hide_native_pages)
            .then(|| state.tangent_surfaces_pane())
            .flatten()
            .map(|(rect, has_top_bar)| {
                (
                    rect,
                    has_top_bar,
                    super::secant_catalog::CatalogFacts::capture(theme),
                )
            });
        let hide_top_bar_for_native = saved_data.as_ref().is_some_and(|(_, bar, _)| !bar)
            || settings_pane.is_some_and(|(_, has_top_bar)| !has_top_bar)
            || extensions_pane.is_some_and(|(_, has_top_bar)| !has_top_bar)
            || (!hide_native_pages
                && state
                    .tangent_history_pane()
                    .is_some_and(|(_, has_top_bar)| !has_top_bar))
            || dev_pane.is_some_and(|(_, has_top_bar)| !has_top_bar)
            || surfaces_gallery
                .as_ref()
                .is_some_and(|(_, has_top_bar, _)| !has_top_bar);
        let has_top_bar = state.has_top_bar();
        let top_bar = (!state.fullscreen && !hide_top_bar_for_native && has_top_bar)
            .then(|| TopBarModel::capture(state, facts));
        let sidebar_bar =
            (!state.fullscreen && !has_top_bar).then(|| TopBarModel::capture(state, facts));
        let command_bar = if state.fullscreen {
            None
        } else {
            facts.palette.clone()
        };
        let site_menu = if state.fullscreen {
            None
        } else if let Some(bar) = top_bar.as_ref() {
            let (bar_right, bar_top) = bar.active_anchor();
            facts.site_menu.clone().map(|menu| {
                super::secant_site_menu::SiteMenuModel::place(
                    menu,
                    bar_right,
                    bar_top,
                    state.width as f32,
                )
            })
        } else if !has_top_bar {
            let sidebar_w: f32 = state.sidebar_width.into();
            let anchor_right =
                (sidebar_w - crate::state::EDGE_PADDING).max(crate::state::EDGE_PADDING);
            facts.site_menu.clone().map(|menu| {
                super::secant_site_menu::SiteMenuModel::place_below(
                    menu,
                    anchor_right,
                    secant_sidebar::SIDEBAR_URL_BAR_BOTTOM,
                    state.width as f32,
                )
            })
        } else {
            facts.site_menu.clone().map(|menu| {
                super::secant_site_menu::SiteMenuModel::place(
                    menu,
                    state.width as f32 - crate::state::EDGE_PADDING,
                    crate::state::EDGE_PADDING,
                    state.width as f32,
                )
            })
        };
        let landing = facts.landing.clone().map(|landing| {
            super::secant_landing::LandingModel::capture(
                landing,
                theme,
                state.width as f32,
                state.effective_sidebar_width().into(),
                has_top_bar,
            )
        });
        let remote_active = (!state.fullscreen && !facts.draft_open)
            .then_some(state.ghost.as_ref())
            .flatten()
            .map(|ghost| {
                super::secant_remote_active::RemoteActiveModel::capture(
                    ghost,
                    theme,
                    state.effective_sidebar_width().into(),
                    has_top_bar,
                )
            });
        let onboarding = facts.onboarding.clone();
        let reading_list = facts
            .reading_list
            .clone()
            .map(|list| secant_sidebar::ReadingListModel::capture(list, theme));
        let extension_popup = if state.fullscreen {
            None
        } else {
            facts.extension_popup.clone()
        };
        let extension_side_panel = if state.fullscreen || facts.draft_open {
            None
        } else {
            super::secant_extension_side_panel::ExtensionSidePanelModel::capture(state, theme)
        };
        let dividers = if state.fullscreen {
            Vec::new()
        } else {
            super::secant_devtools_divider::capture(state, theme)
        };
        let split_divider = if state.fullscreen {
            None
        } else {
            super::secant_devtools_divider::capture_split(state, theme)
        };
        let page_drop = super::secant_page_drop::capture(state, theme);
        let edge =
            (!state.fullscreen).then(|| super::secant_sidebar_edge::EdgeModel::capture(state));
        let sidebar_extras = secant_sidebar::SidebarExtras {
            update: state
                .update_notice
                .as_ref()
                .filter(|notice| notice.sidebar_visible)
                .cloned(),
            media: state.media.as_ref().map(|media| {
                super::secant_media_chip::MediaChipModel::capture(media, state, theme)
            }),
            split: Some(secant_sidebar::SplitLook::capture(theme)),
            rename: state
                .rename()
                .cloned()
                .map(|rename| super::secant_rename::RenameModel::capture(rename, theme)),
            sheet: facts.sheet.and_then(|motion| {
                secant_sidebar::SheetModel::capture(state, motion, facts.draft_open)
            }),
            scroll_visit: facts.scroll_visit,
            assistive_navigation: super::ASSISTIVE_NAVIGATION.get(),
            hairline: theme.border,
            effective_width: Some(state.effective_sidebar_width().into()),
            saved_collapsed: state.saved_section_collapsed,
            sealed: state.seal.refuses_durable(),
            page_takes: page_drop
                .as_ref()
                .map(|model| model.takes.clone())
                .unwrap_or_default(),
            collapsed_today_splits: state.collapsed_today_splits.clone(),
            today_split_names: state.today_split_names.clone(),
            sidebar_bar,
            window_fullscreen: state.window_fullscreen,
            favorites_hint_dismissed: crate::state::favorites_hint_dismissed(),
        };
        let rebind = if state.fullscreen {
            None
        } else {
            facts
                .rebind_notice
                .clone()
                .map(|message| super::secant_rebind_notice::RebindModel::capture(message, theme))
        };
        let theme_picker = if state.fullscreen {
            None
        } else {
            facts
                .theme_picker
                .clone()
                .map(|picker| super::secant_theme_picker::ThemePickerModel::capture(picker, theme))
        };
        let icon_picker = if state.fullscreen {
            None
        } else {
            facts.icon_picker.clone()
        };
        let profile_sheet = facts
            .profile_sheet
            .clone()
            .map(|sheet| super::secant_profile_sheet::ProfileSheetModel::capture(sheet, theme));
        let agent = AgentOverlayPaint::capture(state, theme);
        let prompts = (!state.fullscreen)
            .then(|| super::secant_surfaces::PromptsModel::capture(state, &facts.prompts));
        let peek = facts
            .peek
            .as_ref()
            .and_then(|frame| super::secant_peek::PeekModel::capture(state, theme, frame));
        let peek_attached = state.peek.is_some();
        let webkit_active =
            state.page_engine == crate::state::PageEngine::WebKit && !state.empty_state;
        let about = (!state.fullscreen && state.about_open)
            .then(|| super::secant_about::AboutModel::capture(state));
        let settings = settings_pane.map(|_| super::secant_settings::SettingsModel::capture(state));
        let extensions =
            extensions_pane.map(|_| super::secant_extensions::ExtensionsModel::capture(state));
        let dev = dev_pane.map(|_| super::secant_dev::DevModel::capture(state));
        let frameless_loading = (!state.fullscreen
            && !has_top_bar
            && !state.empty_state
            && !state.space_draft_layout_active())
        .then(|| {
            let (left, _, right, _) = crate::state::island_edges(
                state.width as f32,
                state.height as f32,
                state.effective_sidebar_width().into(),
                state.peek_recede,
            );
            let loading = sidebar_extras
                .sidebar_bar
                .as_ref()
                .is_some_and(|bar| bar.loading);
            (left, (right - left).max(0.0), loading)
        });
        let site_menu_from_lock = state.site_menu_from_lock;
        let download_notice = state.download_arrival.filter(|a| a.after_hold).map(|_| {
            super::surfaces::card_column(crate::surfaces::Pane::Leading, &state.page_layout())
        });
        Self {
            checking_mail: facts.checking_mail && !state.fullscreen,
            download_notice,
            recent: state.tray_downloads(),
            arrival: state.download_arrival,
            saved_revision: state.saved_revision,
            sidebar,
            drawn_page,
            top_bar,
            prompts,
            command_bar,
            site_menu,
            back_history: state.back_history.menu.clone(),
            translation: state
                .translation_panel
                .as_ref()
                .filter(|p| p.visible)
                .map(|p| p.model.clone()),
            landing,
            remote_active,
            onboarding,
            draft,
            library,
            history,
            reading_list,
            overview,
            extension_popup,
            extension_side_panel,
            dividers,
            split_divider,
            page_drop,
            edge,
            sidebar_extras,
            rebind,
            profile_sheet,
            icon_picker,
            theme_picker,
            width: state.width as f32,
            height: state.height as f32,
            sidebar_resizing: state.sidebar_resizing,
            split_dragging: state.split_drag.is_some(),
            scrim,
            peek,
            peek_attached,
            agent,
            theme: Some(theme_spec(theme)),
            backdrop: Some(composite_band_for_lightness(
                theme,
                theme.backdrop_lightness,
            )),
            backdrop_under: Some(backdrop_under_color(theme)),
            webkit_active,
            about,
            saved_data,
            settings,
            extensions,
            page_search: facts.page_search,
            dev,
            surfaces_gallery,
            frameless_loading,
            site_menu_from_lock,
        }
    }
}

/// The Peek URL-strip scrim: the island's top bar dimmed, top corners
/// rounded with the exact same squircle as `secant_top_bar`'s cap.
pub(crate) fn scrim_element(scrim: &StripScrim) -> El {
    let r = scrim.radius;
    el().left(scrim.left)
        .top(scrim.top)
        .size(scrim.width, scrim.height)
        .radii([r, r, 0.0, 0.0])
        .squircle()
        .fill(paint(scrim.color))
        // Paint only: a click on the dimmed strip is the root's dismiss.
        .pass_through()
}

/// One agent mark: a tinted box with its outline.
fn mark_element(mark: &Mark) -> El {
    let (x, y, w, h) = mark.rect;
    // `rounded_full` is any radius past half the short side; both sides
    // clamp it there.
    let radius = if mark.pill {
        f32::MAX / 4.0
    } else {
        super::agent_overlay::OUTLINE_RADIUS
    };
    el().left(x)
        .top(y)
        .size(w, h)
        .radius(radius)
        .fill(paint(mark.fill))
        .border(mark.width, paint(mark.border))
}

/// The agent overlay: the marks, clipped to the page.
pub(crate) fn agent_element(agent: &AgentOverlayPaint) -> El {
    let layer = stack().fill_width().fill_height();
    let Some((x, y, w, h)) = agent.page else {
        return layer;
    };
    // Paint only: every click still reaches the page.
    layer.child(
        stack()
            .left(x)
            .top(y)
            .size(w, h)
            .clip()
            .pass_through()
            .children(agent.marks.iter().map(mark_element)),
    )
}

/// The captured page and where it lands: `page` is the page view's rect in
/// the window, `buffer` where the whole buffer paints so its content falls
/// exactly on it (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageBackdrop {
    pub texture: ExternalTexture,
    pub page: [f32; 4],
    pub buffer: [f32; 4],
}

/// The page under the glass this frame: `Some` only while a glass panel is
/// on screen. With none, nothing is painted and the real page shows through.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PageUnderGlass(pub Option<PageBackdrop>);

/// One captured frame as [`PageSlot`] reads it: the identities of its buffer
/// and its `IOSurface`, and where it lands.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PageFacts {
    frame: usize,
    surface: usize,
    size: (u32, u32),
    page: [f32; 4],
    buffer: [f32; 4],
}

impl PageFacts {
    fn of(frame: &crate::state::ContentFrame) -> Self {
        let rect = |bounds: crate::ui_types::Bounds<crate::ui_types::Pixels>| {
            [
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ]
        };
        let surface = objc2_core_video::CVPixelBufferGetIOSurface(Some(&frame.buffer))
            .map_or(0, |surface| {
                objc2_core_foundation::CFRetained::as_ptr(&surface).as_ptr() as usize
            });
        Self {
            frame: objc2_core_foundation::CFRetained::as_ptr(&frame.buffer).as_ptr() as usize,
            surface,
            size: (
                objc2_core_video::CVPixelBufferGetWidth(&frame.buffer) as u32,
                objc2_core_video::CVPixelBufferGetHeight(&frame.buffer) as u32,
            ),
            page: rect(frame.bounds),
            buffer: rect(frame.buffer_bounds(frame.bounds)),
        }
    }
}

/// Which captured frame the surface has bound. A new `IOSurface` is bound
/// once; a new frame on the same one needs only a present. A surface the GPU
/// cannot sample (an HDR format) is said once, and the last good frame stays,
/// at the place it was captured for.
#[derive(Default)]
struct PageSlot {
    frame: usize,
    surface: usize,
    refused: usize,
    page: Option<PageBackdrop>,
}

impl PageSlot {
    /// Take this tick's frame. Returns whether what the page shows changed.
    fn sync(
        &mut self,
        next: Option<PageFacts>,
        bind: impl FnOnce(&ExternalTexture, usize) -> Result<ExternalTexture, String>,
        remove: impl FnOnce(&ExternalTexture),
    ) -> bool {
        let Some(next) = next else {
            let Some(page) = self.page.take() else {
                return false;
            };
            remove(&page.texture);
            (self.frame, self.surface) = (0, 0);
            return true;
        };
        if next.frame == self.frame {
            return false;
        }
        self.frame = next.frame;
        let bound = self
            .page
            .as_ref()
            .filter(|_| next.surface == self.surface)
            .map(|page| page.texture);
        let texture = match bound {
            Some(texture) => texture,
            None => {
                let (width, height) = next.size;
                let wanted = self.page.map_or_else(
                    || ExternalTexture::new(width, height).opaque(),
                    |page| page.texture.with_size(width, height),
                );
                match bind(&wanted, next.surface) {
                    Ok(texture) => {
                        self.surface = next.surface;
                        texture
                    }
                    Err(error) => {
                        if std::mem::replace(&mut self.refused, next.surface) != next.surface {
                            log::warn!("the captured page cannot back the glass: {error}");
                        }
                        return false;
                    }
                }
            }
        };
        self.page = Some(PageBackdrop {
            texture,
            page: next.page,
            buffer: next.buffer,
        });
        true
    }
}

/// The captured page under all chrome: painted across the page's own rect,
/// clipped there so letterbox bars stay outside, for the glass to blur. A
/// patch under the panel alone would show its seam against the live page
/// while it scrolls. With no page this is an empty box, so every other
/// surface keeps its place in the tree (and its focus) as a panel comes and
/// goes.
fn page_element(page: Option<PageBackdrop>) -> El {
    let Some(PageBackdrop {
        texture: frame,
        page: [x, y, width, height],
        buffer: [bx, by, bw, bh],
    }) = page
    else {
        return el().pass_through().decorative();
    };
    stack()
        .key("captured-page")
        .left(x)
        .top(y)
        .size(width, height)
        .clip()
        .pass_through()
        .decorative()
        .child(
            texture(&frame)
                .left(bx - x)
                .top(by - y)
                .size(bw, bh)
                .fit(Fit::Stretch)
                .decorative(),
        )
}

/// The host a remembered surface was built to act through. Its handlers
/// hold it, so another host is another build.
pub(super) struct Through(pub(super) Rc<secant_sidebar::Host>);

impl PartialEq for Through {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The symbols of keys in shortcut hints. The text's own font lacks some, and
/// the first use of the system's takes 4 ms: half a frame of the command
/// bar's opening.
const KEY_SYMBOLS: &str = "⌃⌥⇧⌘⇥↵⎋";

/// The remembered surfaces' keys in the root (`cx.memo`).
const TOP_BAR_VIEW: &str = "chrome-top-bar";
const SIDEBAR_VIEW: &str = "chrome-sidebar";
const RESUME_ACCOUNT: &str = "resume-account";
const SETTINGS_VIEW: &str = "chrome-settings";
const EXTENSIONS_VIEW: &str = "chrome-extensions";
const HISTORY_VIEW: &str = "chrome-history";
const DEV_VIEW: &str = "chrome-dev";

/// The root: every surface, in z-order.
///
/// The root is built whenever any fact of the window changes and on every
/// frame something animates. The standing surfaces (the top bar, the
/// sidebar, Settings) are remembered: each is handed its own facts and
/// nothing else, and is built again only when those differ or something it
/// read itself changed (its states, the clock while it animates, a drag).
/// Otherwise its nodes are last build's, kept as they are.
pub(crate) fn element(cx: &mut Cx, overlay: &OverlayPaint) -> El {
    let page = cx.read::<PageUnderGlass>().0;
    let mut root = stack().fill_width().fill_height().child(page_element(page));
    let host = cx.read::<SidebarHost>().0.clone();
    let preview = super::secant_page_drop::preview(cx, overlay);
    if let Some(host) = &host {
        host.split_preview.set(preview);
    }
    if let (Some(onboarding), Some(host)) = (&overlay.onboarding, &host) {
        let host = host.clone();
        let sink: super::secant_onboarding::ActionSink = std::rc::Rc::new(move |action| {
            host.request(secant_sidebar::RootRequest::Onboarding(action));
        });
        return cx.component("onboarding", |cx| {
            super::secant_onboarding::element(cx, onboarding, &sink, overlay.width, overlay.height)
        });
    }
    if let Some(host) = &host {
        // The top bar first: Tab walks it before the sidebar (they do not
        // overlap, so paint order is moot).
        if let Some(model) = &overlay.top_bar {
            let mut bar = model.clone();
            bar.left += preview.max(0) as f32;
            bar.right += preview.min(0) as f32;
            let facts = (Through(host.clone()), bar);
            root = root.child(cx.memo(TOP_BAR_VIEW, facts, |cx, (host, model)| {
                secant_top_bar::element(cx, model, &host.0)
            }));
        } else if let Some((left, width, loading)) = overlay.frameless_loading {
            root = root.child(
                secant_kit::chrome::loading_gutter(cx, loading)
                    .key("frameless-loading-gutter")
                    .left(left)
                    .top(0.0)
                    .width(width),
            );
        }
        if let Some(model) = &overlay.sidebar {
            let facts = (
                Through(host.clone()),
                model.clone(),
                overlay.draft.clone(),
                overlay.library.clone(),
                overlay.reading_list.clone(),
                overlay.sidebar_extras.clone(),
            );
            root = root.child(cx.memo(
                SIDEBAR_VIEW,
                facts,
                |cx, (host, model, draft, library, reading, extras)| {
                    secant_sidebar::element(
                        cx,
                        model,
                        &host.0,
                        draft.as_ref(),
                        library.as_ref(),
                        reading.as_ref(),
                        extras,
                    )
                },
            ));
        }
        // Tangent's own tab pages (`tangent://settings`, `tangent://surfaces`)
        // occupy the page island at page z-order: beside the live sidebar and
        // UNDER the sidebar resize handle, Peek, Spaces Overview, page-drop
        // targets, prompt cards, and every floating chrome overlay.
        // In a split two pages can show; the active one's start stands before it.
        let start = |root: El, is: bool, panel| match overlay.drawn_page {
            Some(page) if is => root.child(page_start(page, panel)),
            _ => root,
        };
        let is = |page: DrawnPage| overlay.drawn_page == Some(page);
        if let Some((rect, bar, model)) = &overlay.saved_data {
            root = start(
                root,
                overlay.drawn_page.is_some_and(DrawnPage::is_saved_data),
                super::secant_saved_data::PANEL,
            );
            root = root.child(super::secant_saved_data::element(
                cx,
                model.as_deref(),
                host,
                *rect,
                *bar,
            ));
        }
        if let Some(settings) = &overlay.settings {
            root = start(root, is(DrawnPage::SETTINGS), super::secant_settings::PANEL);
            let facts = (
                Through(host.clone()),
                settings.clone(),
                overlay.width,
                overlay.height,
            );
            root = root.child(cx.memo(
                SETTINGS_VIEW,
                facts,
                |cx, (host, settings, width, height)| {
                    super::secant_settings::element(cx, settings, &host.0, *width, *height)
                },
            ));
        }
        if let Some(extensions) = &overlay.extensions {
            root = start(
                root,
                is(DrawnPage::EXTENSIONS),
                super::secant_extensions::PANEL,
            );
            let facts = (
                Through(host.clone()),
                extensions.clone(),
                overlay.width,
                overlay.height,
            );
            root = root.child(cx.memo(
                EXTENSIONS_VIEW,
                facts,
                |cx, (host, extensions, width, height)| {
                    super::secant_extensions::element(cx, extensions, &host.0, *width, *height)
                },
            ));
        }
        if let Some(history) = &overlay.history {
            root = start(root, is(DrawnPage::HISTORY), super::secant_history::PANEL);
            let facts = (Through(host.clone()), history.clone());
            root = root.child(cx.memo(HISTORY_VIEW, facts, |cx, (host, history)| {
                super::secant_history::element(cx, history, &host.0)
            }));
        }
        if let Some(dev) = &overlay.dev {
            root = start(root, is(DrawnPage::DEVELOPER), super::secant_dev::PANEL);
            let facts = (Through(host.clone()), dev.clone());
            root = root.child(cx.memo(DEV_VIEW, facts, |cx, (host, dev)| {
                super::secant_dev::element(cx, dev, &host.0)
            }));
        }
        if let Some((rect, has_top_bar, catalog)) = &overlay.surfaces_gallery {
            root = start(
                root,
                is(DrawnPage::SURFACES),
                super::secant_surfaces::GALLERY_PANEL,
            );
            root = root.child(super::secant_surfaces::preview_gallery_in_pane(
                cx,
                host,
                *rect,
                *has_top_bar,
                catalog,
            ));
        }
    }
    if let Some(scrim) = &overlay.scrim {
        root = root.child(scrim_element(scrim));
    }
    // The card over the scrim, under Landing.
    if let (Some(peek), Some(host)) = (&overlay.peek, &host) {
        root = root.child(super::secant_peek::element(cx, peek, host));
    }
    // Landing over the empty island, above the Peek scrim.
    if let (Some(landing), Some(host)) = (&overlay.landing, &host) {
        root = root.child(super::secant_landing::element(cx, landing, host));
    }
    if let (Some(remote_active), Some(host)) = (&overlay.remote_active, &host) {
        root = root.child(super::secant_remote_active::element(
            cx,
            remote_active,
            host,
        ));
    }
    if let Some(host) = &host {
        // After sidebar, top bar, native pages (`settings`, `surfaces`), and
        // Landing so all 12pt of the sidebar resize strip always win hit-test
        // at the island edge (under floating chrome overlays).
        if let Some(edge) = &overlay.edge {
            root = root.child(super::secant_sidebar_edge::element(edge, host));
        }
        // The dividers in the page's gaps, then the cards over the page, under
        // every chrome overlay.
        root = root.child(super::secant_devtools_divider::element(
            &overlay.dividers,
            overlay.split_divider.as_ref(),
            host,
        ));
        if let Some(panel) = &overlay.extension_side_panel {
            root = root.child(super::secant_extension_side_panel::element(panel, host));
        }
        if let Some(model) = &overlay.page_drop {
            root = root.child(super::secant_page_drop::element(cx, model, host, preview));
        }
        if overlay.download_notice.is_some()
            && overlay.can_clear_tab_selection()
            && overlay.onboarding.is_none()
            && overlay.overview.is_none()
            && overlay.rebind.is_none()
        {
            root = root.children(flyouts::approval_notice(cx, overlay));
        }
        if overlay.allows_sidebar_hover() {
            root = root.children(flyouts::layer(cx, host, overlay));
        }
        if overlay.checking_mail && overlay.peek.is_none() {
            use super::secant_about::{Craft, Weight, button_label, push_button};
            use crate::commands::{Command, ServicePage};
            let account = host.clone();
            let label = "Enter sign-in code";
            // Unlike a sheet, the button can sit over arbitrary page colors.
            let mut craft = Craft::of(cx.theme());
            if craft.dark {
                craft.plate = Paint::rgb8(42, 43, 55);
                craft.plate_hover = Paint::rgb8(66, 68, 86);
                craft.plate_press = Paint::rgb8(28, 29, 38);
            } else {
                craft.plate = Paint::rgb8(246, 246, 252);
                craft.plate_hover = Paint::rgb8(223, 225, 246);
                craft.plate_press = Paint::rgb8(204, 208, 236);
            }
            let face = row()
                .gap(7.)
                .align(Align::Center)
                .child(
                    icon(&secant_kit::chrome::glyph(secant_kit::chrome::Glyph::Mail))
                        .size(16., 16.)
                        .ink(Ink::Primary)
                        .decorative(),
                )
                .child(button_label(label).decorative());
            root = root.child(
                push_button(&craft, Weight::Raised, 36., face)
                    .key(RESUME_ACCOUNT)
                    .press_scale(1.)
                    .native_cursor(Cursor::Pointer)
                    .label(label)
                    .right(16.)
                    .bottom(16.)
                    .focusable()
                    .focus_ring(true)
                    .on_press(move |_| {
                        account.request(secant_sidebar::RootRequest::Command(Command::Service(
                            ServicePage::Account,
                        )))
                    }),
            );
        }
        if let Some(model) = &overlay.overview {
            root = root.child(super::secant_library_overview::element(
                cx,
                model,
                host,
                overlay.width,
                overlay.height,
            ));
        }
        if let Some(model) = &overlay.prompts {
            root = root.child(super::secant_surfaces::element(cx, model, host));
        }
    }
    root = root.child(agent_element(&overlay.agent));
    if let (Some(menu), Some(host)) = (&overlay.back_history, &host) {
        root = root.children(super::secant_back_history::element(
            cx,
            menu,
            host,
            overlay.width,
            overlay.height,
        ));
    }
    if let (Some(menu), Some(host)) = (&overlay.site_menu, &host) {
        root = root.child(super::secant_site_menu::element(cx, menu, host));
    }
    if let (Some(model), Some(host)) = (&overlay.translation, &host) {
        root = root.child(super::secant_translation::element(
            cx,
            model,
            host,
            overlay.width,
            overlay.height,
        ));
    }
    if let (Some(popup), Some(host)) = (&overlay.extension_popup, &host) {
        root = root.child(super::secant_extension_popup::element(cx, popup, host));
    }
    if let (Some(draft), Some(host)) = (&overlay.draft, &host)
        && let Some(menu) = super::secant_space_draft::menu_layer(cx, draft, host)
    {
        root = root.child(menu);
    }
    if let (Some(palette), Some(host)) = (&overlay.command_bar, &host) {
        root = root.child(secant_command_bar::element(
            cx,
            palette,
            host,
            overlay.width,
        ));
    }
    if let (Some(picker), Some(host)) = (&overlay.theme_picker, &host) {
        root = root.child(super::secant_theme_picker::element(cx, picker, host));
    }
    if let (Some(picker), Some(host)) = (&overlay.icon_picker, &host) {
        root = root.child(super::secant_icon_picker::element(cx, picker, host));
    }
    if let (Some(sheet), Some(host)) = (&overlay.profile_sheet, &host) {
        root = root.child(super::secant_profile_sheet::element(
            cx,
            sheet,
            host,
            overlay.draft.is_some(),
        ));
    }
    if let (Some(rebind), Some(host)) = (&overlay.rebind, &host) {
        root = root.child(super::secant_rebind_notice::element(cx, rebind, host));
    }
    if let (Some(about), Some(host)) = (&overlay.about, &host) {
        root = root.child(super::secant_about::element(cx, about, host));
    }
    if let (Some(_), Some(host)) = (&overlay.about, &host) {
        let host = host.clone();
        root = root.shortcut_through("escape", move |_| {
            host.request(secant_sidebar::RootRequest::CloseAbout)
        });
    } else if let (Some(draft), Some(host)) = (&overlay.draft, &host)
        && draft.draft.interactive
    {
        let host = host.clone();
        root = root.shortcut_through("escape", move |_| {
            host.request(secant_sidebar::RootRequest::Draft(
                super::space_ftux::DraftPress::Cancel,
            ))
        });
    } else if let (Some(_), Some(host)) = (&overlay.profile_sheet, &host) {
        // With no draft around it, the sheet's own Escape.
        let host = host.clone();
        root = root.shortcut_through("escape", move |act| {
            act.blur();
            host.request(secant_sidebar::RootRequest::Profile(
                super::space_ftux::ProfilePress::Cancel,
            ));
        });
    } else if let (Some(_), Some(host)) = (&overlay.sidebar_extras.rename, &host) {
        // An open rename's Escape, wherever the keyboard is.
        let host = host.clone();
        root = root.shortcut_through("escape", move |_| {
            host.request(secant_sidebar::RootRequest::Rename(
                super::sidebar::RenamePress::Cancel,
            ))
        });
    } else if let (Some(picker), Some(host)) = (&overlay.icon_picker, &host)
        && picker.interactive
    {
        let host = host.clone();
        root = root.shortcut_through("escape", move |act| {
            act.blur();
            host.request(secant_sidebar::RootRequest::IconPicker(
                super::spaces::IconPress::Dismiss,
            ));
        });
    } else if let (Some(library), Some(host)) = (&overlay.library, &host)
        && library.lib.interactive
    {
        // The Library takes Escape and its section keys wherever the keyboard
        // is (not taken).
        for (chord, key, platform) in [
            ("escape", "escape", false),
            ("cmd-1", "1", true),
            ("cmd-2", "2", true),
            ("cmd-3", "3", true),
        ] {
            let host = host.clone();
            root = root.shortcut_through(chord, move |_| {
                host.request(secant_sidebar::RootRequest::Library(
                    super::library::LibraryPress::Key(key.to_string(), platform),
                ))
            });
        }
    } else if let (Some(history), Some(host)) = (&overlay.history, &host)
        && overlay.drawn_page == Some(DrawnPage::HISTORY)
        && (history.history.selecting || history.history.confirm.is_some())
    {
        // The page's Escape while it asks or someone picks, whatever in it
        // has the keyboard.
        let host = host.clone();
        root = root.shortcut("escape", move |_| {
            host.request(secant_sidebar::RootRequest::History(
                super::history::HistoryPress::Escape,
            ))
        });
    }
    // The picker's Tab, under a draft too: only Escape is the draft's.
    if let (Some(picker), Some(host), None) =
        (&overlay.icon_picker, &host, &overlay.sidebar_extras.rename)
        && picker.interactive
    {
        for chord in ["tab", "shift-tab"] {
            let host = host.clone();
            root = root.shortcut(chord, move |_| {
                host.request(secant_sidebar::RootRequest::IconPicker(
                    super::spaces::IconPress::SwitchTab,
                ))
            });
        }
    }
    root
}

pub(crate) fn new_ui(scale: f32) -> Ui {
    let mut ui = super::brand::ui(
        ThemeSpec {
            seed: Seed::new(0.26, 0.7, 265.0),
            appearance: Appearance::Dark,
        },
        |cx| {
            let paint = cx.read::<OverlayPaint>();
            element(cx, &paint)
        },
    );
    ui.set_rounding(Rounding::DevicePixels { scale });
    ui
}

// ---- input -------------------------------------------------------------------

/// The host's modifier bits (the FFI header: 1 control, 2 alt, 4 shift,
/// 8 command).
pub(crate) fn modifiers(bits: u32) -> Modifiers {
    Modifiers {
        ctrl: bits & 1 != 0,
        alt: bits & 2 != 0,
        shift: bits & 4 != 0,
        cmd: bits & 8 != 0,
    }
}

/// How far one tick of a mouse wheel moves a page, points: as far as a web
/// page (Chromium's `kScrollbarPixelsPerCocoaTick`).
const WHEEL_TICK: f32 = 40.0;
/// How far Secant moves by one line, the unit of a wheel without precise
/// deltas. `a_wheel_tick_moves_as_far_as_on_a_web_page` holds the two together.
const SECANT_LINE: f32 = 32.0;

/// One host mouse event (`window_handle_mouse`'s arguments)
/// as Secant input; `None` for a kind the host does not send.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mouse_input(
    kind: u32,
    x: f64,
    y: f64,
    button: u32,
    bits: u32,
    clicks: u32,
    dx: f64,
    dy: f64,
) -> Option<Input> {
    let (x, y) = (x as f32, y as f32);
    let button = match button {
        1 => secant::Button::Secondary,
        2 => secant::Button::Middle,
        _ => secant::Button::Primary,
    };
    let clicks = clicks.clamp(1, u8::MAX as u32) as u8;
    let scroll = |phase| Input::Scroll {
        x,
        y,
        dx: dx as f32,
        dy: dy as f32,
        precise: true,
        phase,
    };
    Some(match kind {
        0 => Input::PointerButton {
            x,
            y,
            button,
            down: true,
            clicks,
            modifiers: modifiers(bits),
        },
        1 => Input::PointerButton {
            x,
            y,
            button,
            down: false,
            clicks,
            modifiers: modifiers(bits),
        },
        2 => Input::PointerMove { x, y },
        3 => scroll(ScrollPhase::Changed),
        5 => scroll(ScrollPhase::Began),
        6 => scroll(ScrollPhase::Ended),
        7 => scroll(ScrollPhase::Momentum),
        8 => {
            let lines = |ticks: f64| ticks as f32 * (WHEEL_TICK / SECANT_LINE);
            Input::Scroll {
                x,
                y,
                dx: lines(dx),
                dy: lines(dy),
                precise: false,
                phase: ScrollPhase::Wheel,
            }
        }
        9 => scroll(ScrollPhase::Wheel),
        4 => Input::PointerLeave,
        _ => return None,
    })
}

/// A host key name (`window_handle_key`) as a Secant key.
pub(crate) fn key(name: &str) -> Option<Key> {
    Some(match name {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "space" => Key::Char(' '),
        _ => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Key::Char(c)
        }
    })
}

/// The root's tree and input routing, without a surface (what the tests drive).
/// One per window.
pub(crate) struct OverlayRoot {
    ui: Ui,
    /// The last laid-out size, points: handlers run on a frame at it.
    size: (f32, f32),
    /// Input arrived since the last present (hover and press looks).
    touched: bool,
    /// Where this root's chrome geometry goes, once it is the shown overlay.
    zones: Option<ChromeZones>,
    /// What the sidebar's presses act through, once it is attached.
    sidebar: Option<Rc<secant_sidebar::Host>>,
    /// The theme last given to the tree.
    theme: Option<ThemeSpec>,
    /// The backdrop band last given to the tree.
    backdrop: Option<(f32, f32)>,
    /// The host underlay sRGB color last given to the tree for glass seam sealing.
    backdrop_under: Option<[f32; 3]>,
    /// The persisted sidebar width last given to the tree: a change snaps
    /// layout springs so tiles never wiggle or fly during resize.
    sidebar_width: Option<f32>,
    /// The command bar's opening on screen, and the one its field was
    /// focused for.
    opening: Option<u64>,
    focused_opening: Option<u64>,
    /// Where the shown panel's glass goes, once this root is the overlay.
    glass: Option<(super::overlay_glass::OverlayGlass, HostBridge)>,
    /// Where the shown prompt cards' input claims go, once this root is
    /// the overlay, and the cards the paint shows.
    claims: Option<(Rc<RefCell<super::surfaces::SurfacesUi>>, HostBridge)>,
    prompt_cards: Vec<String>,
    /// Each find card's focus requests (Chromium's), and the count its
    /// field has taken focus for.
    find_focus: Vec<(crate::surfaces::SurfaceId, u64)>,
    find_focused: Vec<(crate::surfaces::SurfaceId, u64)>,
    /// A card's field held keyboard focus at the last frame.
    card_field_focused: bool,
    /// The sliders/3-dots button's centre in the last layout: where the site
    /// menu's beak points.
    site_button_x: Option<f32>,
    /// The URL bar's lock/marker button centre in the last layout: where the
    /// site menu's beak points when opened from the lock.
    lock_button_x: Option<f32>,
    /// Landing's fresh-field count as the paint shows it, the count the
    /// field took focus for, and whether it held focus at the last frame.
    landing_fresh: Option<u64>,
    /// The [`SettingsModel::visit`](super::secant_settings::SettingsModel) shown.
    settings_visit: Option<u64>,
    /// The row that visit was for, until it has been brought into sight.
    settings_row: Option<String>,
    /// The profile whose filter lists Settings shows, while it does.
    filter_lists: Option<String>,
    /// An import opened from Settings is on screen, and whether it was
    /// opened from the keyboard.
    import_open: Option<bool>,
    landing_focused_for: u64,
    landing_field_focused: bool,
    /// The space draft's opening as the paint shows it, and the opening
    /// its name field took focus for.
    draft_generation: Option<u64>,
    draft_focused_for: u64,
    /// The draft's profile row in the last layout, whether its menu is open,
    /// and its menu's radius.
    draft_profile_row: Option<[f32; 4]>,
    draft_menu_open: bool,
    draft_menu_radius: f32,
    /// The Library's fresh search as the paint shows it (none on Spaces or
    /// leaving), the one its field last took focus for, its open filter menu's
    /// active kind, and its kind menu's radius.
    library_fresh: Option<u64>,
    library_focused_for: u64,
    /// The last time the shown page's search was asked for, and the last
    /// time its field took focus for that.
    page_search: u64,
    page_searched: u64,
    /// The host's keyboard focus is on the chrome (Ctrl-F6 and the like):
    /// Tab walks its controls and Escape gives the keyboard back.
    chrome_keyboard: bool,
    /// The host's keyboard focus is on the page this root draws, not on the
    /// chrome around it. `chrome_keyboard` is set too.
    page_keyboard: bool,
    /// The page the keyboard has been put on, until another shows.
    page_started: Option<DrawnPage>,
    /// The control of that page the keyboard was last seen on, and the one
    /// to give it back to, as a web page keeps its own focus.
    page_place: Option<(DrawnPage, String)>,
    page_resume: Option<(DrawnPage, String)>,
    /// The focused control of a drawn page as of the last layout.
    page_held: Option<HeldPlace>,
    /// A press is making this page's half the active one: what it put the
    /// focus on keeps it when the page gets the keyboard.
    half_pressed: Option<DrawnPage>,
    /// Where the shown extension popup's place goes, once this root is the
    /// overlay; its page's and its panel's corner radius.
    popup: Option<(super::extension_popup::PopupPlaced, HostBridge)>,
    popup_radius: f32,
    popup_panel_radius: f32,
    /// The dividers the paint shows: each claims its gap from the page.
    divider_keys: Vec<String>,
    /// The Spaces stage shows (it claims the page under it), and has the
    /// Library's arrows and Enter.
    overview_shown: bool,
    overview_keys: bool,
    /// A button went down on the stage: only the press is answered, so its
    /// release is not taken.
    overview_pressed: bool,
    /// The sidebar's edge as the paint shows it.
    edge: Option<super::secant_sidebar_edge::EdgeModel>,
    /// The Today rows standing in split pairs, with their groups.
    split_rows: Vec<(String, u32)>,
    /// The rename the paint shows, its opening's count, and the opening
    /// its field took the keyboard for.
    rename: Option<crate::state::Rename>,
    rename_serial: u64,
    rename_focused_for: u64,
    /// The profile sheet's opening as the paint shows it, and the opening
    /// its field took the keyboard for.
    profile_sheet: Option<u64>,
    profile_sheet_focused_for: u64,
    /// The icon picker's search reset as the paint shows it, and the one
    /// its field took the keyboard for.
    icon_picker_reset: Option<u64>,
    icon_picker_focused_for: u64,
    /// The theme picker's corner radius while it is mounted, and whether it
    /// is open, not leaving.
    theme_picker_radius: f32,
    theme_picker_open: bool,
    /// A Peek is attached: Escape, Cmd-W and Cmd-O may be its.
    peek_attached: bool,
    /// A swipe holds the sheet.
    swiping: bool,
    /// The space whose column takes input (`Some(None)`: the draft's).
    live_space: Option<Option<uuid::Uuid>>,
    /// The captured page this root may show behind its glass.
    page: Option<PageBackdrop>,
    /// The page as last given to the tree: on screen only under glass.
    page_shown: Option<PageBackdrop>,
    /// Whether the active page is a live WebKit tab (no IOSurface capture).
    webkit_active: bool,
    /// Last `FrostFallback` state provided to Secant's tree.
    frost_fallback: bool,
    /// The focused control when last laid out: a move shows on the next frame.
    focus_seen: Option<String>,
    /// The fonts for [`KEY_SYMBOLS`] are loaded.
    key_fonts: bool,
    /// The text an input method is composing, as it sent it. The field's own
    /// reads redact a secure field, so this is what confirming commits.
    composing: Option<String>,
}

/// secant-kit's command bar panel: its key and corner radius.
const PALETTE_PANEL: &str = "palette";
const PALETTE_RADIUS: f32 = 16.0;
/// secant-kit's top-bar notice pill, inside the bar: its key and radius.
const NOTICE_PILL: &str = "notice";
const NOTICE_RADIUS: f32 = 17.0;

/// The window's drag-zone cell: this root's layout is what the zones are cut
/// from.
struct ChromeZones {
    cell: Rc<RefCell<DragRegionUi>>,
    bridge: HostBridge,
    /// From the last frame laid out.
    geometry: ChromeGeometry,
}

/// The rect of every element keyed with a [`drag_regions::probe_keys`] key
/// and of the kit parts [`probe_keys::KIT_PARTS`] names (each looked up
/// inside its own probe-keyed element), by probe key; the
/// parts of one probe make their union.
pub(super) fn keyed_geometry(ui: &Ui) -> ChromeGeometry {
    let mut rects: std::collections::HashMap<&str, [f32; 4]> = std::collections::HashMap::new();
    let own = probe_keys::KEYS
        .iter()
        .map(|key| (*key, ui.rect_of_key(key)));
    let parts = probe_keys::KIT_PARTS
        .iter()
        .map(|(parent, part, key)| (*key, ui.rect_of_key_in(parent, part)));
    // The bar's pinned extension actions, as many as it shows: the right
    // cluster with the zoom chip and Site settings.
    let pinned = (0..)
        .map(|i| ui.rect_of_key_in(probe_keys::TOP_BAR, &format!("pinned-{i}")))
        .take_while(Option::is_some)
        .map(|rect| (probe_keys::RIGHT_CLUSTER, rect));
    // When a frameless page of Tangent's own (`tangent://settings`, `tangent://surfaces`)
    // skips the URL bar, its top drag strip becomes the window's top drag band.
    let native_page_drag = ui
        .rect_of_key("settings-drag")
        .or_else(|| ui.rect_of_key(super::secant_saved_data::DRAG))
        .or_else(|| ui.rect_of_key(super::secant_extensions::DRAG_STRIP_KEY))
        .or_else(|| ui.rect_of_key(super::secant_history::DRAG_STRIP_KEY))
        .or_else(|| ui.rect_of_key(super::secant_dev::DRAG_STRIP_KEY))
        .or_else(|| ui.rect_of_key(super::secant_surfaces::GALLERY_DRAG))
        .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0)
        .map(|[x, y, w, h]| (probe_keys::GUTTER, Some([x, 0.0, w, y + h])));
    for (key, rect) in own.chain(parts).chain(pinned).chain(native_page_drag) {
        let Some([x, y, w, h]) = rect else { continue };
        rects
            .entry(key)
            .and_modify(|[ux, uy, uw, uh]| {
                let (x1, y1) = ((*ux + *uw).max(x + w), (*uy + *uh).max(y + h));
                (*ux, *uy) = (ux.min(x), uy.min(y));
                (*uw, *uh) = (x1 - *ux, y1 - *uy);
            })
            .or_insert([x, y, w, h]);
    }
    ChromeGeometry::read(|key| rects.get(key).copied())
}

impl OverlayRoot {
    pub(crate) fn new(scale: f32) -> Self {
        Self::with_ui(new_ui(scale))
    }

    fn with_ui(mut ui: Ui) -> Self {
        ui.set_reduced_motion(super::anim::reduce_motion());
        // Copy and paste in every field are the system's.
        ui.set_clipboard(super::pasteboard::SystemPasteboard);
        Self {
            ui,
            size: (0.0, 0.0),
            touched: false,
            zones: None,
            sidebar: None,
            theme: None,
            backdrop: None,
            backdrop_under: None,
            sidebar_width: None,
            opening: None,
            focused_opening: None,
            glass: None,
            claims: None,
            prompt_cards: Vec::new(),
            find_focus: Vec::new(),
            find_focused: Vec::new(),
            card_field_focused: false,
            site_button_x: None,
            lock_button_x: None,
            landing_fresh: None,
            settings_visit: None,
            settings_row: None,
            filter_lists: None,
            import_open: None,
            landing_focused_for: 0,
            landing_field_focused: false,
            draft_generation: None,
            draft_focused_for: 0,
            draft_profile_row: None,
            draft_menu_open: false,
            draft_menu_radius: 0.0,
            library_fresh: None,
            library_focused_for: 0,
            page_search: 0,
            page_searched: 0,
            chrome_keyboard: false,
            page_keyboard: false,
            page_started: None,
            page_place: None,
            page_resume: None,
            page_held: None,
            half_pressed: None,
            popup: None,
            popup_radius: 0.0,
            popup_panel_radius: 0.0,
            divider_keys: Vec::new(),
            overview_shown: false,
            overview_keys: false,
            overview_pressed: false,
            edge: None,
            split_rows: Vec::new(),
            rename: None,
            rename_serial: 0,
            rename_focused_for: 0,
            profile_sheet: None,
            profile_sheet_focused_for: 0,
            icon_picker_reset: None,
            icon_picker_focused_for: 0,
            theme_picker_radius: 0.0,
            theme_picker_open: false,
            peek_attached: false,
            swiping: false,
            live_space: None,
            page: None,
            page_shown: None,
            webkit_active: false,
            frost_fallback: false,
            focus_seen: None,
            key_fonts: false,
            composing: None,
        }
    }

    /// Follow the one Reduce Motion mirror. Whether it changed: what shows
    /// is then owed a frame.
    fn follow_reduce_motion(&mut self) -> bool {
        let reduced = super::anim::reduce_motion();
        let changed = reduced != self.ui.reduced_motion();
        self.ui.set_reduced_motion(reduced);
        changed
    }

    /// Take the window's drag zones: from now on they are cut from this root's
    /// layout and pushed from here.
    pub(crate) fn take_over_drag_zones(
        &mut self,
        cell: Rc<RefCell<DragRegionUi>>,
        bridge: HostBridge,
    ) {
        // Nothing has been pushed from this layout yet.
        cell.borrow_mut().last_sent = None;
        let geometry = keyed_geometry(&self.ui);
        self.zones = Some(ChromeZones {
            cell,
            bridge,
            geometry,
        });
    }

    /// Take the window's panel glass: from now on its rect is the frontmost
    /// panel this root shows (none while it shows none).
    pub(crate) fn take_over_glass(
        &mut self,
        cell: super::overlay_glass::OverlayGlass,
        bridge: HostBridge,
    ) {
        self.glass = Some((cell, bridge));
        self.publish_glass();
    }

    /// Take the prompt cards' input claims: from now on they are the shown
    /// cards' rects.
    pub(crate) fn take_over_claims(
        &mut self,
        cell: Rc<RefCell<super::surfaces::SurfacesUi>>,
        bridge: HostBridge,
    ) {
        // Published once laid out: before that this root shows no card.
        self.claims = Some((cell, bridge));
    }

    /// Take the extension popup's placement: from now on it is the shown
    /// panel's page.
    pub(crate) fn take_over_popup(
        &mut self,
        cell: super::extension_popup::PopupPlaced,
        bridge: HostBridge,
    ) {
        cell.take_over();
        self.popup = Some((cell, bridge));
    }

    /// Tell the host where the shown popup's page is, as laid out.
    fn publish_popup(&self) {
        if let Some((cell, bridge)) = &self.popup
            && let Some(rect) = self.ui.rect_of_key(super::secant_extension_popup::PAGE)
        {
            cell.report(bridge, rect, self.popup_radius);
        }
    }

    /// Each shown card's and divider's rect, as the window's input claims.
    fn publish_claims(&self) {
        if let Some((cell, bridge)) = &self.claims {
            let stage = self
                .overview_shown
                .then(|| self.ui.rect_of_key(super::secant_library_overview::STAGE))
                .flatten()
                .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0);
            let menus = [
                Some(flyouts::PANEL),
                self.draft_menu_open
                    .then_some(super::secant_space_draft::MENU),
            ]
            .into_iter()
            .flatten()
            .filter_map(|key| self.ui.rect_of_key(key))
            .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0);
            let panels = [
                super::secant_onboarding::STAGE,
                RESUME_ACCOUNT,
                super::secant_back_history::PANEL,
                super::secant_history::PANEL,
                super::secant_rebind_notice::PILL,
                super::secant_translation::PANEL,
                super::secant_saved_data::PANEL,
                super::secant_about::BACKDROP,
                super::secant_about::PANEL,
                super::secant_settings::BACKDROP,
                super::secant_settings::PANEL,
                super::secant_extensions::PANEL,
                super::secant_dev::PANEL,
                super::secant_surfaces::GALLERY_PANEL,
                super::secant_remote_active::PANEL,
                super::secant_extension_side_panel::HEADER,
                super::secant_extension_side_panel::DIVIDER,
            ]
            .into_iter()
            .filter_map(|key| self.ui.rect_of_key(key))
            .filter(|[_, _, w, h]| *w > 0.0 && *h > 0.0);
            let rects = self
                .divider_keys
                .iter()
                .chain(&self.prompt_cards)
                .filter_map(|key| self.ui.rect_of_key(key))
                .chain(stage)
                .chain(menus)
                .chain(panels)
                .collect();
            super::surfaces::publish_claims(cell, bridge, rects);
        }
    }

    /// The frontmost glass shown, and its radius: the command bar over the
    /// bar's notice.
    fn frontmost_glass(&self) -> Option<([f32; 4], f32)> {
        self.ui
            .rect_of_key(super::secant_about::PANEL)
            .map(|rect| (rect, super::secant_about::PANEL_RADIUS))
            .or_else(|| {
                self.ui
                    .rect_of_key(PALETTE_PANEL)
                    .map(|rect| (rect, PALETTE_RADIUS))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_extension_popup::PANEL)
                    .map(|rect| (rect, self.popup_panel_radius))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(secant_kit::chrome::SITE_MENU_GLASS)
                    .map(|rect| (rect, secant_kit::chrome::POINTED_PANEL_RADIUS))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_icon_picker::PANEL)
                    .map(|rect| (rect, secant_kit::chrome::POINTED_PANEL_RADIUS))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_theme_picker::PANEL)
                    .map(|rect| (rect, self.theme_picker_radius))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_space_draft::MENU)
                    .map(|rect| (rect, self.draft_menu_radius))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key_in(probe_keys::TOP_BAR, NOTICE_PILL)
                    .map(|rect| (rect, NOTICE_RADIUS))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_landing::GLASS)
                    .map(|rect| (rect, super::secant_landing::GLASS_RADIUS))
            })
            .or_else(|| {
                self.ui
                    .rect_of_key(super::secant_remote_active::CARD)
                    .map(|rect| (rect, super::secant_remote_active::CARD_RADIUS))
            })
    }

    /// Tell the host where the frontmost glass panel is.
    fn publish_glass(&self) {
        if let Some((cell, bridge)) = &self.glass {
            super::overlay_glass::publish(cell, bridge, self.frontmost_glass());
        }
    }

    /// The captured page this root may show behind its glass.
    fn set_page(&mut self, page: Option<PageBackdrop>) {
        self.page = page;
    }

    /// Whether a new captured frame shows: it is on screen, or a panel is
    /// waiting for it.
    fn page_shows(&self) -> bool {
        self.page_shown.is_some() || self.frontmost_glass().is_some()
    }

    /// Keep Secant's glass frost fallback synced: on WebKit tabs there is no
    /// captured page texture (`page_shown` is `None`), so glass panels switch
    /// to a high-opacity frosted acrylic surface instead of leaking raw text.
    fn sync_frost_fallback(&mut self) {
        let wanted = self.webkit_active && self.page_shown.is_none();
        if wanted != self.frost_fallback {
            self.frost_fallback = wanted;
            self.ui.set_backdrop_opaque_fallback(wanted);
            self.ui.provide(secant_kit::FrostFallback(wanted));
        }
    }

    /// Decide this frame's page from this frame's layout, before it is
    /// presented: the frame that opens the first panel has the page under
    /// it, and the one that closes the last shows the live page again, with
    /// no stale frame over it until the host's clear lands.
    fn gate_page(&mut self, now: f64) {
        if self.page.is_none() && self.page_shown.is_none() {
            self.sync_frost_fallback();
            return;
        }
        let (width, height) = self.size;
        host_frame(&mut self.ui, width as f64, height as f64, now);
        let wanted = self.page.filter(|_| self.frontmost_glass().is_some());
        if wanted != self.page_shown {
            self.page_shown = wanted;
            self.ui.provide(PageUnderGlass(wanted));
        }
        self.sync_frost_fallback();
    }

    /// Give the sidebar the window's state and bridge to act through.
    pub(crate) fn attach_sidebar(&mut self, state: Rc<RefCell<WindowState>>, bridge: HostBridge) {
        let host = secant_sidebar::Host::new(state, bridge);
        self.ui.provide(SidebarHost(Some(host.clone())));
        // The chrome's drags tap once for each new place a drop would land,
        // never on the lift or the drop.
        let feel = host.clone();
        self.ui
            .provide(secant_kit::chrome::DragHaptics::new(move |_, what| {
                let pattern = match what {
                    secant_kit::chrome::DragFeel::Align => {
                        crate::host_event::HapticPattern::Alignment
                    }
                };
                feel.emit(crate::host_event::HostEvent::Haptic { pattern });
            }));
        self.sidebar = Some(host);
    }

    /// What the chrome asked of the frame's root since the last call.
    pub(crate) fn take_requests(&mut self) -> Vec<secant_sidebar::RootRequest> {
        self.sidebar
            .as_ref()
            .map(|host| host.take_requests())
            .unwrap_or_default()
    }

    /// Whether the chrome has asked the root for something not yet run.
    #[cfg(test)]
    pub(crate) fn has_requests(&self) -> bool {
        self.sidebar
            .as_ref()
            .is_some_and(|host| host.has_requests())
    }

    /// Push the zones this root's last layout and the frame's gating flags
    /// make (deduped: only a change reaches the host).
    pub(crate) fn push_drag_zones(&mut self, fullscreen: bool) {
        let Some(zones) = &self.zones else {
            return;
        };
        let computed = {
            let Ok(cell) = zones.cell.try_borrow() else {
                return;
            };
            let mut layout = drag_regions::layout_from(&cell, &zones.geometry, fullscreen);
            // A press held on a drag source may become a drag: no zones until
            // it is up.
            layout.enabled &= !self.ui.press_on_drag_source();
            drag_regions::compute_drag_zones(&layout)
        };
        drag_regions::push_drag_zones(&zones.cell, &zones.bridge, computed);
    }

    /// A frame ran: what it laid out is the geometry from now on.
    fn laid_out(&mut self) {
        self.follow_layout();
        flyouts::follow_layout(&mut self.ui);
        let searching = self.ui.focused_key() == Some(flyouts::FIELD);
        if searching != (self.focus_seen.as_deref() == Some(flyouts::FIELD))
            && let Some(host) = &self.sidebar
        {
            host.request(secant_sidebar::RootRequest::FolderSearchFocused(searching));
        }
        // Focus moved, by this layout or the input before it: a field taking
        // the keyboard shows on the next frame, and VoiceOver hears it there.
        if self.ui.focused_key() != self.focus_seen.as_deref() {
            self.focus_seen = self.ui.focused_key().map(str::to_string);
            self.touched = true;
        }
    }

    /// Settings comes back with the row an import was opened from in sight,
    /// and with the keyboard on it if it was opened with a key.
    fn follow_import(&mut self) {
        if self
            .ui
            .rect_of_key(super::secant_onboarding::STAGE)
            .is_some()
        {
            if self.import_open.is_none()
                && self
                    .ui
                    .rect_of_key(super::secant_onboarding::CLOSE)
                    .is_some()
            {
                let on_row = self
                    .page_place
                    .as_ref()
                    .is_some_and(|(_, key)| key == super::secant_settings::IMPORT_ROW);
                self.import_open = Some(self.chrome_keyboard && (on_row || !self.page_keyboard));
            }
        } else if let Some(by_keyboard) = self.import_open.take()
            && self.ui.focus_key(super::secant_settings::IMPORT_ROW)
        {
            if by_keyboard {
                self.page_started = self.ui.read::<OverlayPaint>().drawn_page;
            } else {
                self.ui.blur();
            }
        }
    }

    /// While the drawn page has the keyboard, some place in it has focus: the
    /// control it was on when the page last had it, or else the page's start.
    fn follow_page_keyboard(&mut self) {
        self.keep_page_place();
        let page = self.ui.read::<OverlayPaint>().drawn_page;
        if self.page_started != page {
            self.page_started = None;
        }
        // A field in the page has it by its own claim, and Tab goes on from
        // there.
        if !self.chrome_keyboard && self.ui.text_input_rect().is_some() {
            self.page_started = page;
        }
        let Some(page) = page.filter(|_| self.page_keyboard) else {
            return;
        };
        if self.half_pressed == Some(page) {
            self.half_pressed = None;
            if self.ui.has_focus() {
                self.page_started = Some(page);
            }
        }
        if self.page_started.is_none() || !self.ui.has_focus() {
            let resume = self.page_resume.take().filter(|(of, _)| *of == page);
            if resume.is_some_and(|(_, key)| self.ui.focus_key(&key))
                || self.ui.focus_key_quietly(PAGE_START)
            {
                self.page_started = Some(page);
            }
        }
        // A field, the command bar's too, has the keyboard by its own claim: the
        // place is where it was before.
        if self.ui.text_input_rect().is_none() {
            let shown = self.ui.focus_visible();
            self.page_place = self
                .ui
                .focused_key()
                .filter(|key| shown && *key != PAGE_START)
                .map(|key| (page, key.to_string()));
            if self.page_place.is_some() {
                self.page_resume = None;
            }
        }
    }

    /// A page lays itself out anew at another width: columns join, headings
    /// go. A control then has another place in the tree, and its focus went
    /// to a neighbor or nowhere. It follows the control.
    fn keep_page_place(&mut self) {
        let panel_of = |ui: &Ui| {
            let path = ui.focused_path()?;
            DRAWN_PAGES
                .into_iter()
                .map(|(panel, _)| panel)
                .find(|panel| path.split('/').any(|part| part == *panel))
        };
        let now = panel_of(&self.ui);
        if let Some(held) = self.page_held.take()
            && self
                .ui
                .rect_of_key(held.panel)
                .is_some_and(|[_, _, width, _]| width != held.width)
            && (now == Some(held.panel) || self.page_keyboard && !self.ui.has_focus())
            && self.ui.focused_key() != Some(&held.key)
        {
            if held.shown {
                self.ui.focus_key(&held.key);
            } else {
                self.ui.focus_key_quietly(&held.key);
            }
        }
        self.page_held = panel_of(&self.ui).and_then(|panel| {
            let [_, _, width, _] = self.ui.rect_of_key(panel)?;
            Some(HeldPlace {
                panel,
                width,
                key: self.ui.focused_key()?.to_string(),
                shown: self.ui.focus_visible(),
            })
        });
    }

    /// uBlock Origin fetches filter lists by itself and tells nobody: the
    /// host asks about them whenever Settings begins to show a profile's.
    fn follow_filter_lists(&mut self) {
        let shown = self
            .ui
            .rect_of_key(super::secant_settings::AD_BLOCKER_PAGE)
            .and_then(|_| {
                self.ui
                    .read::<OverlayPaint>()
                    .settings
                    .as_ref()
                    .map(|settings| settings.active_profile_name.clone())
            });
        if shown != self.filter_lists {
            if shown.is_some()
                && let Some(host) = &self.sidebar
            {
                host.request(secant_sidebar::RootRequest::BrowserSettingAction {
                    key: "adblock_refresh".into(),
                    value: "true".into(),
                });
            }
            self.filter_lists = shown;
        }
    }

    fn follow_layout(&mut self) {
        if let Some(host) = &self.sidebar {
            host.publish_split_preview();
        }
        if let Some(zones) = &mut self.zones {
            zones.geometry = keyed_geometry(&self.ui);
        }
        self.publish_glass();
        self.publish_claims();
        self.publish_popup();
        // A command bar opening takes the keyboard, its text selected.
        if self.opening != self.focused_opening {
            self.focused_opening = match self.opening {
                Some(_) if !self.ui.focus_key(secant_command_bar::FIELD) => None,
                opening => opening,
            };
        }
        self.follow_find_focus();
        self.follow_import();
        self.follow_filter_lists();
        // The setting a command was for comes into sight.
        if let Some(row) = self.settings_row.take() {
            if !self.ui.focus_key(&row) {
                self.settings_row = Some(row);
            } else if !self.chrome_keyboard || self.page_keyboard {
                self.ui.blur();
            }
        }
        // Cmd+T on Landing: the fresh field takes the keyboard.
        if let Some(fresh) = self.landing_fresh
            && fresh > self.landing_focused_for
            && self.ui.focus_key(super::secant_landing::FIELD)
        {
            self.landing_focused_for = fresh;
        }
        // A new draft's name field takes the keyboard.
        if let Some(generation) = self.draft_generation
            && generation != self.draft_focused_for
            && self.ui.focus_key(super::secant_space_draft::FIELD)
        {
            self.draft_focused_for = generation;
        }
        // A fresh Library search takes the keyboard.
        if let Some(fresh) = self.library_fresh
            && fresh != self.library_focused_for
            && self.ui.focus_key(super::secant_library::FIELD)
        {
            self.library_focused_for = fresh;
        }
        // Where History's list is, for when its tab shows again.
        if let Some(model) = &self.ui.read::<OverlayPaint>().history
            && let Some(list) = self
                .ui
                .scroll_state(&super::secant_history::list_key(model.history.generation))
        {
            model.history.scrolled.0.set(list.offset);
        }
        // The shown page's search was asked for: its field takes the keyboard.
        if self.page_search != self.page_searched
            && let page = self.ui.read::<OverlayPaint>().drawn_page
            && let Some(field) = page.and_then(DrawnPage::search_field)
            && self.ui.focus_key(field)
        {
            self.page_searched = self.page_search;
            // The page has the keyboard there, not at its start.
            self.page_started = page;
        }
        // An inline rename's field takes the keyboard, its text selected.
        if self.rename.is_some()
            && self.rename_serial != self.rename_focused_for
            && self.ui.focus_key(super::secant_rename::FIELD)
        {
            self.rename_focused_for = self.rename_serial;
        }
        // The icon picker's search takes the keyboard each time it starts over.
        if let Some(reset) = self.icon_picker_reset
            && reset != self.icon_picker_focused_for
            && self.ui.focus_key(super::secant_icon_picker::FIELD)
        {
            self.icon_picker_focused_for = reset;
        }
        // The profile sheet's name takes the keyboard as it opens.
        if let Some(generation) = self.profile_sheet
            && generation != self.profile_sheet_focused_for
            && self.ui.focus_key(super::secant_profile_sheet::FIELD)
        {
            self.profile_sheet_focused_for = generation;
        }
        // Landing's field focused holds the keyboard: the root's claim.
        let on_landing = self
            .ui
            .focused_key()
            .is_some_and(|key| key == super::secant_landing::FIELD);
        if on_landing != self.landing_field_focused {
            self.landing_field_focused = on_landing;
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::LandingFocused(on_landing));
            }
        }
        // The palette can reveal the button for the first time. Settle its
        // measured position on the next frame, including while bars resize.
        if self
            .ui
            .rect_of_key(super::secant_translation::PANEL)
            .is_some()
            && self
                .ui
                .read::<OverlayPaint>()
                .translation
                .as_ref()
                .is_some_and(|m| {
                    m.anchor
                        != self
                            .ui
                            .rect_of_key(super::secant_top_bar::TRANSLATION_BUTTON)
                })
        {
            self.touched = true;
        }
        self.draft_profile_row = self.ui.rect_of_key(super::secant_space_draft::PROFILE_ROW);
        self.site_button_x = self
            .ui
            .rect_of_key_in(probe_keys::TOP_BAR, "site-settings")
            .or_else(|| self.ui.rect_of_key_in(probe_keys::SIDEBAR, "site-settings"))
            .map(|[x, _, w, _]| x + w / 2.0);
        self.lock_button_x = self
            .ui
            .rect_of_key_in(probe_keys::URL_PILL, "marker")
            .map(|[x, _, w, _]| x + w / 2.0);
        self.follow_page_keyboard();
        // A card's field (or the About sheet)
        // holds the keyboard so Chromium yields focus from the page while open.
        let modal_open = self.ui.rect_of_key(super::secant_about::PANEL).is_some();
        let on_field = self.ui.focused_key().is_some_and(|key| {
            key.starts_with(super::secant_surfaces::FIELD_PREFIX)
                || key.starts_with(super::secant_saved_data::FIELD_PREFIX)
                || key == super::secant_extensions::SEARCH_FIELD
                || key == super::secant_history::FIELD
                || key.starts_with(super::secant_settings::PROFILE_FIELD_PREFIX)
        }) || modal_open;
        if on_field != self.card_field_focused {
            self.card_field_focused = on_field;
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::CardFieldFocused(on_field));
            }
        }
    }

    /// A find card's field takes focus, its text selected, each time Chromium
    /// asks again (Cmd+F on an open bar).
    fn follow_find_focus(&mut self) {
        self.find_focused
            .retain(|(id, _)| self.find_focus.iter().any(|(live, _)| live == id));
        for (id, serial) in self.find_focus.clone() {
            let seen = self
                .find_focused
                .iter()
                .find(|(card, _)| *card == id)
                .map_or(0, |(_, seen)| *seen);
            if serial > seen
                && self
                    .ui
                    .focus_key(&super::secant_surfaces::find_field_key(id))
            {
                self.find_focused.retain(|(card, _)| *card != id);
                self.find_focused.push((id, serial));
            }
        }
    }

    /// A root drawing `tree` instead of the product surfaces (input tests).
    #[cfg(test)]
    pub(crate) fn with_tree(tree: impl Fn() -> El + 'static) -> Self {
        let ui = Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            move |_| tree(),
        );
        Self::with_ui(ui)
    }

    pub(crate) fn ui(&mut self) -> &mut Ui {
        &mut self.ui
    }

    /// The tree, to read: VoiceOver's and the input method's queries.
    pub(crate) fn read_ui(&self) -> &Ui {
        &self.ui
    }

    /// Resolve layout and opening identity before scheduling. Compare,
    /// supply and commit the same snapshot, even on an input-only tick.
    fn resolve(&self, mut paint_spec: OverlayPaint) -> OverlayPaint {
        if let Some(model) = &mut paint_spec.sidebar_extras.rename {
            model.serial =
                self.rename_serial + u64::from(self.rename.as_ref() != Some(&model.rename));
        }
        if let Some(draft) = &mut paint_spec.draft {
            draft.anchor = self.draft_profile_row;
        }
        if let Some(model) = &mut paint_spec.translation {
            model.anchor = self
                .ui
                .rect_of_key(super::secant_top_bar::TRANSLATION_BUTTON);
        }
        // The rail compresses as spaces are added. Follow the actual slot
        // in this window rather than approximating its pitch.
        if let (Some(picker), Some(sidebar)) = (&mut paint_spec.icon_picker, &paint_spec.sidebar)
            && let Some(id) = picker.rail_space
            && let Some(index) = sidebar.spaces.iter().position(|space| space.id == id)
            && let Some([x, _, width, _]) = self
                .ui
                .rect_of_key_in(probe_keys::SIDEBAR_FOOTER, &format!("space-{index}"))
        {
            picker.anchor_x = x + width / 2.0;
        }
        let anchor_x = if paint_spec.site_menu_from_lock {
            self.lock_button_x.or(self.site_button_x)
        } else {
            self.site_button_x
        };
        if let (Some(menu), Some(x)) = (&mut paint_spec.site_menu, anchor_x) {
            if paint_spec.site_menu_from_lock && paint_spec.top_bar.is_some() {
                let edge = crate::state::EDGE_PADDING;
                let max_left =
                    (paint_spec.width - edge - super::secant_site_menu::PANEL_W).max(edge);
                menu.left = (x - super::secant_site_menu::PANEL_W / 2.0).clamp(edge, max_left);
            }
            if x >= menu.left && x <= menu.left + super::secant_site_menu::PANEL_W {
                menu.tip = Some(x - menu.left);
            }
        }
        paint_spec
    }

    /// Give the tree this tick's paint, and its theme when that changed.
    fn provide(&mut self, paint_spec: OverlayPaint) {
        if let Some(theme) = paint_spec.theme.filter(|theme| Some(*theme) != self.theme) {
            self.ui.set_theme(theme);
            self.theme = Some(theme);
        }
        if let Some((lo, hi)) = paint_spec
            .backdrop
            .filter(|band| Some(*band) != self.backdrop)
        {
            self.ui.set_host_backdrop(lo, hi);
            self.backdrop = Some((lo, hi));
        }
        if paint_spec.backdrop_under != self.backdrop_under {
            self.ui.set_backdrop_under(paint_spec.backdrop_under);
            self.backdrop_under = paint_spec.backdrop_under;
        }
        self.webkit_active = paint_spec.webkit_active;
        self.sync_frost_fallback();
        let sidebar_width = paint_spec
            .sidebar
            .as_ref()
            .map(|sidebar| sidebar.presence.width);
        let sidebar_resized = self.sidebar_width.is_some()
            && sidebar_width.is_some()
            && sidebar_width != self.sidebar_width;
        let window_resized =
            self.size != (0.0, 0.0) && (paint_spec.width, paint_spec.height) != self.size;
        let panel_dragging = paint_spec
            .extension_side_panel
            .as_ref()
            .and_then(|panel| panel.divider.as_ref())
            .is_some_and(|divider| divider.dragging);
        if paint_spec.sidebar_resizing
            || paint_spec.split_dragging
            || panel_dragging
            || sidebar_resized
            || window_resized
        {
            self.ui.instantly();
        }
        if let Some(width) = sidebar_width {
            self.sidebar_width = Some(width);
        }
        self.opening = paint_spec
            .command_bar
            .as_ref()
            .map(|palette| palette.opened);
        self.popup_radius = paint_spec
            .extension_popup
            .as_ref()
            .map_or(0.0, |popup| popup.page_radius);
        self.popup_panel_radius = paint_spec
            .extension_popup
            .as_ref()
            .map_or(0.0, |popup| popup.panel_radius);
        self.divider_keys = paint_spec
            .split_divider
            .as_ref()
            .map(|_| super::secant_devtools_divider::SPLIT_DIVIDER.to_string())
            .into_iter()
            .chain(
                paint_spec
                    .dividers
                    .iter()
                    .map(|divider| super::secant_devtools_divider::key(divider.pane)),
            )
            .collect();
        self.edge = paint_spec.edge;
        self.icon_picker_reset = paint_spec
            .icon_picker
            .as_ref()
            .filter(|picker| picker.interactive)
            .map(|picker| picker.reset);
        self.theme_picker_radius = paint_spec
            .theme_picker
            .as_ref()
            .map_or(0.0, |picker| picker.radius);
        self.theme_picker_open = paint_spec
            .theme_picker
            .as_ref()
            .is_some_and(|picker| picker.picker.interactive);
        self.profile_sheet = paint_spec
            .profile_sheet
            .as_ref()
            .map(|sheet| sheet.sheet.generation);
        // A row that joins or leaves a pair is rebuilt where it stands: the
        // keyboard does not stay on it.
        let split_rows = paint_spec
            .sidebar
            .as_ref()
            .map(secant_sidebar::split_rows)
            .unwrap_or_default();
        if let Some(focused) = self.ui.focused_key().map(str::to_string) {
            let group = |rows: &[(String, u32)]| {
                rows.iter()
                    .find(|(key, _)| *key == focused)
                    .map(|(_, group)| *group)
            };
            if group(&self.split_rows) != group(&split_rows) {
                self.ui.blur();
            }
        }
        self.split_rows = split_rows;
        // A row that left the column takes the keyboard with it, to no one (not
        // up to the sidebar).
        if let (Some(model), Some(focused)) = (
            paint_spec.sidebar.as_ref(),
            self.ui.focused_key().map(str::to_string),
        ) && secant_sidebar::row_is_gone(
            &focused,
            model,
            paint_spec.sidebar_extras.sheet.as_ref(),
        ) {
            self.ui.blur();
        }
        // Each column is keyed by its space: when the live column becomes
        // another space's, whatever in it held the keyboard (New Tab too) lets
        // it go.
        let live_space = paint_spec.sidebar.as_ref().map(|model| {
            secant_sidebar::live_space(model, paint_spec.sidebar_extras.sheet.as_ref())
        });
        if live_space != self.live_space || !paint_spec.allows_sidebar_hover() {
            flyouts::reset(&mut self.ui);
        }
        if live_space != self.live_space {
            if let Some(focused) = self.ui.focused_key().map(str::to_string)
                && self.ui.rect_of_key_in("space-column", &focused).is_some()
            {
                self.ui.blur();
            }
            self.live_space = live_space;
        }
        self.overview_shown = paint_spec.overview.is_some();
        self.peek_attached = paint_spec.peek_attached;
        self.swiping = paint_spec
            .sidebar_extras
            .sheet
            .as_ref()
            .is_some_and(|sheet| sheet.swiping);
        self.overview_keys = paint_spec
            .overview
            .as_ref()
            .is_some_and(|overview| overview.takes_keys)
            && paint_spec.command_bar.is_none();
        self.prompt_cards = paint_spec
            .prompts
            .as_ref()
            .map(|prompts| prompts.keys())
            .unwrap_or_default();
        self.find_focus = paint_spec
            .prompts
            .as_ref()
            .map(|prompts| prompts.find_focus())
            .unwrap_or_default();
        if let Some(peek) = &paint_spec.peek {
            self.prompt_cards
                .extend(peek.claim_key().map(str::to_string));
            self.find_focus.extend(peek.find_focus());
        }
        if let Some(settings) = &paint_spec.settings
            && let Some(visit) = settings.visit
            && self.settings_visit.replace(visit.serial) != Some(visit.serial)
        {
            self.ui.provide(visit.section);
            self.settings_row = visit
                .archive_row
                .then(|| super::secant_settings::archive_choice(settings));
        }
        self.landing_fresh = paint_spec
            .landing
            .as_ref()
            .map(|landing| landing.landing.fresh);
        self.draft_menu_open = paint_spec
            .draft
            .as_ref()
            .is_some_and(|draft| draft.draft.menu.is_some_and(|(open, _)| open));
        self.draft_menu_radius = paint_spec
            .draft
            .as_ref()
            .map_or(0.0, |draft| draft.panel_radius);
        self.draft_generation = paint_spec
            .draft
            .as_ref()
            .filter(|draft| draft.draft.interactive)
            .map(|draft| draft.draft.generation);
        self.library_fresh = paint_spec
            .library
            .as_ref()
            .filter(|library| {
                library.lib.interactive
                    && library.lib.section != crate::state::LibrarySection::Spaces
            })
            .map(|library| library.lib.search_fresh);
        self.page_search = paint_spec.page_search;
        self.rename = paint_spec.sidebar_extras.rename.as_ref().map(|model| {
            self.rename_serial = model.serial;
            model.rename.clone()
        });
        self.ui.provide(paint_spec);
    }

    /// Lay the current paint out at `size` (points): input hit-tests against
    /// the last frame.
    #[cfg(test)]
    pub(crate) fn layout(&mut self, paint_spec: OverlayPaint, width: f32, height: f32, now: f64) {
        self.size = (width, height);
        self.provide(self.resolve(paint_spec));
        host_frame(&mut self.ui, width as f64, height as f64, now);
        self.laid_out();
    }

    /// Secant runs the handlers an input queued on the next frame: run it
    /// now, still inside the input's dispatch, so their state changes and
    /// host events belong to this input.
    fn settle(&mut self, handled: bool) -> bool {
        let (width, height) = self.size;
        // On the host clock, as the host's frames: input frames move the
        // clock too, never back.
        super::secant_host::trace::input(|| {
            host_frame(&mut self.ui, width as f64, height as f64, host_now());
        });
        // Only what shows is owed a present: a pointer moving over nothing
        // that reacts costs no frame.
        self.touched |= self.ui.changed() || self.ui.wake_in() == Some(0.0);
        self.laid_out();
        handled
    }

    /// The host's keyboard focus moved onto (`held`) or off the chrome:
    /// onto it, the first control takes the keyboard unless one has it; off
    /// it, a control lets it go. A text field keeps it (an open palette's,
    /// say): that focus was never the chrome keyboard's to drop.
    pub(crate) fn set_chrome_keyboard(&mut self, held: bool) -> bool {
        self.page_keyboard = false;
        self.chrome_keyboard = held;
        if held && !self.ui.has_focus() {
            self.ui.focus_first();
        } else if !held && self.rename.is_some() {
            if self.ui.focused_key() == Some(super::secant_rename::FIELD) {
                self.ui.blur();
            }
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::Rename(
                    super::sidebar::RenamePress::Commit,
                ));
            }
        } else if !held && self.ui.has_focus() && self.ui.text_input_rect().is_none() {
            self.ui.blur();
        }
        self.settle(true)
    }

    /// The host's keyboard focus moved onto (`held`) or off the page this
    /// root draws in the active tab. A text field keeps its focus, as above:
    /// it has the keyboard by its own claim.
    pub(crate) fn set_page_keyboard(&mut self, held: bool) -> bool {
        if held && !self.page_keyboard {
            self.page_resume = self.page_place.take();
        }
        self.page_keyboard = held;
        self.chrome_keyboard = held;
        if !held && self.ui.has_focus() && self.ui.text_input_rect().is_none() {
            self.ui.blur();
        }
        self.settle(true)
    }

    /// The window's size in points, which input frames lay out at.
    pub(crate) fn set_size(&mut self, width: f32, height: f32) {
        self.size = (width, height);
    }

    /// Whether input changed what shows since the last call.
    pub(crate) fn take_touched(&mut self) -> bool {
        std::mem::take(&mut self.touched)
    }

    /// Whether the last input needs the host's clock: it changed what shows,
    /// or started something timed.
    pub(crate) fn owes_frame(&self) -> bool {
        self.touched || self.ui.wake_in().is_some()
    }

    /// An input method's final text, into the focused field.
    pub(crate) fn commit_text(&mut self, text: &str) -> bool {
        if self.ui.text_input_rect().is_none() {
            return false;
        }
        self.composing = None;
        let handled = self
            .ui
            .input(Input::Commit {
                text: text.to_string(),
            })
            .yes();
        self.settle(handled)
    }

    /// An input method's text in progress; `selection` in UTF-16 units of
    /// `text`. Empty text cancels the composition.
    pub(crate) fn compose_text(&mut self, text: &str, selection: Option<(usize, usize)>) -> bool {
        if self.ui.text_input_rect().is_none() {
            return false;
        }
        self.composing = (!text.is_empty()).then(|| text.to_string());
        let selection = selection.and_then(|(location, length)| {
            secant::macos_input::utf16_to_bytes(text, location, length)
        });
        let handled = self
            .ui
            .input(Input::Compose {
                text: text.to_string(),
                selection,
            })
            .yes();
        self.settle(handled)
    }

    /// The input method accepted what it was composing. Returns its length
    /// in UTF-16 units; 0 when nothing was in progress.
    pub(crate) fn confirm_composition(&mut self) -> u32 {
        let composing = self.composing.take();
        let Some(text) = composing.filter(|_| self.ui.focused_field_marked_utf16().is_some())
        else {
            return 0;
        };
        let length = text.encode_utf16().count() as u32;
        let handled = self.ui.input(Input::Commit { text }).yes();
        self.settle(handled);
        length
    }

    /// Select a UTF-16 range of the focused field: the text sent next
    /// replaces it.
    pub(crate) fn select_text(&mut self, location: usize, length: usize) -> bool {
        let selected = self.ui.focused_field_select_utf16(location, length);
        self.settle(selected)
    }

    /// One host mouse event; whether a surface took it. A pointer over no
    /// surface is the page's.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_mouse(
        &mut self,
        kind: u32,
        x: f64,
        y: f64,
        button: u32,
        bits: u32,
        clicks: u32,
        dx: f64,
        dy: f64,
    ) -> bool {
        let Some(input) = mouse_input(kind, x, y, button, bits, clicks, dx, dy) else {
            return false;
        };
        if let Some((request, tracking)) =
            self.sidebar.as_ref().and_then(|host| host.back_request())
        {
            // Offer the release to the row first. A release in the gap, outside
            // the menu or before the projection arrives ends the hold too.
            self.ui.input(input);
            self.settle(true);
            if tracking
                && kind == 1
                && button == 0
                && let Some(host) = &self.sidebar
            {
                host.request(secant_sidebar::RootRequest::FinishBackHistory {
                    request,
                    entry_id: None,
                });
            }
            return true;
        }
        let onboarding = self
            .ui
            .rect_of_key(super::secant_onboarding::STAGE)
            .is_some();
        if let Input::Scroll {
            x,
            y,
            dx,
            dy,
            phase,
            precise,
        } = input
        {
            // Modal surfaces own the wheel. An open picker blocks scrolling
            // behind it. The sidebar also feeds every delta to the swipe
            // machine, which holds the column still during a space swipe.
            if !onboarding && self.outside_picker(x, y) {
                return true;
            }
            let sidebar = !onboarding && self.sidebar_is_at(x, y);
            if sidebar && let Some(host) = &self.sidebar {
                let momentum = phase == ScrollPhase::Momentum;
                let phase = match phase {
                    ScrollPhase::Began => crate::ui_types::TouchPhase::Started,
                    ScrollPhase::Ended => crate::ui_types::TouchPhase::Ended,
                    _ => crate::ui_types::TouchPhase::Moved,
                };
                // The swipe machine counts points.
                let unit = if precise { 1.0 } else { SECANT_LINE };
                let (dx, dy) = (dx * unit, dy * unit);
                host.request(secant_sidebar::RootRequest::SwipeScroll {
                    dx,
                    dy,
                    phase,
                    momentum,
                });
            }
            // Apply deltas now, paint once at vsync. Propagation is separate:
            // onboarding captures even at an edge, the sidebar never captures.
            let handled = !(sidebar && self.swiping) && self.ui.input(input).yes();
            self.touched |= handled;
            return onboarding || (!sidebar && handled);
        }
        if onboarding {
            self.ui.input(input);
            return self.settle(true);
        }
        if kind == 0 {
            self.overview_pressed = self.stage_is_at(x as f32, y as f32);
        }
        let (px, py) = (x as f32, y as f32);
        // Non-modal floating popovers/menus: check outside-bounds before dispatching
        // the pointer event so a press outside any open popover dismisses it cleanly
        // (sidebar, top bar, or web page) without breaking its own trigger toggle.
        let outside_picker = self.outside_picker(px, py);
        let outside_theme =
            self.theme_picker_open && !self.point_in_key(super::secant_theme_picker::PANEL, px, py);
        let outside_draft_menu = self.draft_menu_open
            && !self.point_in_key(super::secant_space_draft::MENU, px, py)
            && !self.point_in_key(super::secant_space_draft::PROFILE_ROW, px, py);
        let outside_rename = self.rename.is_some()
            && self.ui.rect_of_key(super::secant_rename::FIELD).is_some()
            && !self.point_in_key(super::secant_rename::FIELD, px, py);
        let handled = self.ui.input(input).yes();
        if kind == 0 {
            self.press_drawn_page(px, py);
        }
        let handled = handled && !(kind == 1 && std::mem::take(&mut self.overview_pressed));
        // A window-level drag's moves leave the pointer to the host too.
        let handled = handled
            && !(kind == 2
                && self
                    .sidebar
                    .as_ref()
                    .is_some_and(|host| host.chrome_drag_live()));
        // A press on nothing, outside the Peek, dismisses it. `handled` only
        // says whether the host may use the event too: a tab row or favourite
        // tile leaves it to the host and is a control all the same, whose own
        // command may park the Peek.
        if kind == 0
            && button == 0
            && !handled
            && !self.ui.press_on_control()
            && let Some(host) = &self.sidebar
        {
            host.press_outside_peek(x as f32, y as f32);
        }
        if kind == 0 {
            self.dismiss_outside_popovers(
                outside_theme,
                outside_picker,
                outside_draft_menu,
                outside_rename,
                button,
            );
        }
        // The live divider drag is tracked at the window's level, wherever the
        // pointer has gone.
        if let Some(host) = &self.sidebar {
            host.track_divider_drag(kind, px, py, button, clicks, modifiers(bits).cmd);
            host.track_theme_drag(kind, x as f32, y as f32, button);
            // Keep a peeking sidebar up while crossing the resize strip to
            // its folder search. Outside the panel, normal retraction resumes.
            let crossing = kind == 2
                && self
                    .ui
                    .rect_of_key(flyouts::PANEL)
                    .is_some_and(|[x, y, w, h]| {
                        px >= x - 12.0 && px < x + w && py >= y && py < y + h
                    });
            if !crossing {
                host.track_sidebar_edge(self.edge, kind, px, py, button, self.size);
            }
        }
        self.settle(handled)
    }

    /// The button went down here: on a page this root draws, in the inactive
    /// half of a split, it makes that half the active one. The keyboard then
    /// goes to what was pressed, not to where it was before.
    fn press_drawn_page(&mut self, x: f32, y: f32) {
        let pressed = DRAWN_PAGES
            .into_iter()
            .find(|(panel, _)| self.ui.key_is_at(panel, x, y));
        self.half_pressed =
            pressed.and_then(|(_, is_page)| self.sidebar.as_ref()?.press_drawn_half(is_page));
        if self.half_pressed.is_some() {
            self.page_place = None;
            self.page_resume = None;
        }
    }

    fn outside_picker(&self, x: f32, y: f32) -> bool {
        self.icon_picker_reset.is_some()
            && !self.point_in_key(super::secant_icon_picker::PANEL, x, y)
    }

    /// Whether logical point `(x, y)` lies inside the laid-out rect of `key`.
    fn point_in_key(&self, key: &str, x: f32, y: f32) -> bool {
        self.ui
            .rect_of_key(key)
            .is_some_and(|[rx, ry, w, h]| x >= rx && x < rx + w && y >= ry && y < ry + h)
    }

    /// Unified window-level outside-click dismissal for all non-modal popovers,
    /// dropdown menus, pickers, and inline renames.
    fn dismiss_outside_popovers(
        &mut self,
        outside_theme: bool,
        outside_picker: bool,
        outside_draft_menu: bool,
        outside_rename: bool,
        button: u32,
    ) {
        if outside_theme
            && !matches!(button, 1 | 2)
            && let Some(host) = &self.sidebar
        {
            host.request(secant_sidebar::RootRequest::ThemePicker(
                super::theme_picker::ThemePress::Dismiss,
            ));
        }
        if outside_picker && button != 2 {
            if self.ui.focused_key() == Some(super::secant_icon_picker::FIELD) {
                self.ui.blur();
            }
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::IconPicker(
                    super::spaces::IconPress::Dismiss,
                ));
            }
        }
        if outside_draft_menu
            && button != 2
            && let Some(host) = &self.sidebar
        {
            host.request(secant_sidebar::RootRequest::Draft(
                super::space_ftux::DraftPress::ProfileMenu(false),
            ));
        }
        if outside_rename {
            if self.ui.focused_key() == Some(super::secant_rename::FIELD) {
                self.ui.blur();
            }
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::Rename(
                    super::sidebar::RenamePress::Commit,
                ));
            }
        }
    }

    /// A floating surface is drawn over this point.
    fn panel_is_at(&self, x: f32, y: f32) -> bool {
        let within = |rect: Option<[f32; 4]>| {
            rect.is_some_and(|[rx, ry, w, h]| x >= rx && x < rx + w && y >= ry && y < ry + h)
        };
        let above = [
            flyouts::PANEL,
            PALETTE_PANEL,
            super::secant_rebind_notice::PILL,
            super::secant_extension_popup::PANEL,
            secant_kit::chrome::SITE_MENU_GLASS,
            super::secant_icon_picker::PANEL,
            super::secant_theme_picker::PANEL,
            super::secant_space_draft::MENU,
        ];
        above
            .into_iter()
            .chain(self.prompt_cards.iter().map(String::as_str))
            .any(|key| within(self.ui.rect_of_key(key)))
    }

    /// The Spaces stage is what the pointer is on: inside it, under none of
    /// the surfaces drawn above it.
    fn stage_is_at(&self, x: f32, y: f32) -> bool {
        let within = |rect: Option<[f32; 4]>| {
            rect.is_some_and(|[rx, ry, w, h]| x >= rx && x < rx + w && y >= ry && y < ry + h)
        };
        self.overview_shown
            && within(self.ui.rect_of_key(super::secant_library_overview::STAGE))
            && !self.panel_is_at(x, y)
    }

    /// The sidebar is what the pointer is on: inside it, under no surface
    /// or stage drawn above it, and not on a Peek's card.
    fn sidebar_is_at(&self, x: f32, y: f32) -> bool {
        let within = |rect: Option<[f32; 4]>| {
            rect.is_some_and(|[rx, ry, w, h]| x >= rx && x < rx + w && y >= ry && y < ry + h)
        };
        within(self.ui.rect_of_key(probe_keys::SIDEBAR))
            && !self.panel_is_at(x, y)
            && !self.stage_is_at(x, y)
            && !within(self.ui.rect_of_key(super::secant_peek::CARD))
    }

    /// An arrow or Enter for the Spaces overview, wherever the keyboard is (not
    /// taken). The kit's cursor reads keys only through focus, so its stage
    /// holds focus for this one key.
    fn overview_key(&mut self, key: Key, modifiers: Modifiers) {
        let before = self.ui.focused_key().map(str::to_string);
        if self.ui.focus_key(super::secant_library_overview::STAGE) {
            self.ui.input(Input::KeyDown {
                key,
                modifiers,
                repeat: false,
            });
            match before {
                Some(before) if self.ui.focus_key(&before) => {}
                _ => self.ui.blur(),
            }
        }
    }

    /// One host key event; whether a surface took it. An unclaimed printable
    /// key-down is offered as typed text.
    pub(crate) fn handle_key(
        &mut self,
        is_down: bool,
        name: &str,
        key_char: Option<&str>,
        bits: u32,
    ) -> bool {
        if is_down
            && matches!(name, "escape" | "tab-selection-escape")
            && let Some(host) = &self.sidebar
            && let Some((request, _)) = host.back_request()
        {
            host.request(secant_sidebar::RootRequest::FinishBackHistory {
                request,
                entry_id: None,
            });
            return true;
        }
        if self
            .ui
            .rect_of_key(super::secant_onboarding::STAGE)
            .is_some()
        {
            // The native local monitor offers Escape to sidebar selection
            // first. Leave that probe unclaimed so the real key reaches us.
            if name == "tab-selection-escape" {
                return false;
            }
            if let Some(key) = key(name) {
                let modifiers = modifiers(bits);
                if is_down
                    && key == Key::Char('t')
                    && modifiers.cmd
                    && !modifiers.shift
                    && !modifiers.ctrl
                    && !modifiers.alt
                {
                    if let Some(host) = &self.sidebar {
                        host.request(secant_sidebar::RootRequest::Command(
                            crate::commands::Command::NewTab,
                        ));
                    }
                } else if is_down
                    && key == Key::Escape
                    && modifiers == Modifiers::NONE
                    && self.ui.rect_of_key("onboarding-account").is_some()
                {
                    if let Some(host) = &self.sidebar {
                        host.request(secant_sidebar::RootRequest::Onboarding(
                            super::secant_onboarding::OnboardingAction::Later,
                        ));
                    }
                } else if is_down
                    && key == Key::Escape
                    && modifiers == Modifiers::NONE
                    && self
                        .ui
                        .rect_of_key(super::secant_onboarding::CLOSE)
                        .is_some()
                {
                    if let Some(host) = &self.sidebar {
                        host.request(secant_sidebar::RootRequest::Onboarding(
                            super::secant_onboarding::OnboardingAction::Close,
                        ));
                    }
                } else if is_down
                    && key == Key::Enter
                    && !self.ui.has_focus()
                    && modifiers == Modifiers::NONE
                {
                    if let Some(host) = &self.sidebar {
                        host.request(secant_sidebar::RootRequest::Onboarding(
                            super::secant_onboarding::OnboardingAction::Advance,
                        ));
                    }
                } else {
                    self.ui.input(if is_down {
                        Input::KeyDown {
                            key,
                            modifiers,
                            repeat: false,
                        }
                    } else {
                        Input::KeyUp { key, modifiers }
                    });
                }
            }
            return self.settle(true);
        }
        // AppKit offers unmodified Escape even when the web page is focused.
        // Dismiss the non-modal Theme Picker popover first on Escape (whether
        // focus is on the page or in chrome), then fall through to sidebar
        // multi-selection clear.
        let sidebar_escape = name == "tab-selection-escape";
        if is_down
            && modifiers(bits) == Modifiers::NONE
            && self
                .ui
                .rect_of_key(super::secant_translation::PANEL)
                .is_some()
            && let Some(host) = &self.sidebar
        {
            use super::translation::Action;
            if sidebar_escape || name == "escape" {
                host.request(secant_sidebar::RootRequest::Translation(Action::Back));
                return true;
            }
            if name == "enter"
                && self.ui.focused_key().is_none()
                && self
                    .ui
                    .read::<OverlayPaint>()
                    .translation
                    .as_ref()
                    .is_some_and(|m| m.picker.is_none())
            {
                host.request(secant_sidebar::RootRequest::Translation(Action::Submit));
                return true;
            }
        }
        if is_down
            && (sidebar_escape || name == "escape")
            && modifiers(bits) == Modifiers::NONE
            && self.ui.rect_of_key(flyouts::PANEL).is_some()
        {
            flyouts::escape(&mut self.ui);
            if self.ui.focused_key() == Some(flyouts::FIELD) {
                self.ui.blur();
            }
            return self.settle(true);
        }
        if is_down
            && (sidebar_escape || name == "escape")
            && modifiers(bits) == Modifiers::NONE
            && self.theme_picker_open
            && let Some(host) = &self.sidebar
        {
            host.request(secant_sidebar::RootRequest::ThemePicker(
                super::theme_picker::ThemePress::Dismiss,
            ));
            return true;
        }
        if is_down
            && (sidebar_escape || name == "escape")
            && modifiers(bits) == Modifiers::NONE
            && !self.landing_field_focused
            && self.ui.read::<OverlayPaint>().can_clear_tab_selection()
            && self
                .sidebar
                .as_ref()
                .is_some_and(|host| host.clear_tab_selection())
        {
            return true;
        }
        if sidebar_escape {
            return false;
        }
        let Some(key) = key(name) else {
            return false;
        };
        let modifiers = modifiers(bits);
        // Pasting an image into the Command Bar (Cmd+T / Cmd+L) or Landing's
        // inline new-tab field launches a visual search with the configured
        // search engine instead of pasting nothing or a Finder filename.
        if is_down && self.try_paste_image_search(key, modifiers) {
            return self.settle(true);
        }
        // The gallery has real focus stops. Keep the caret and the focused
        // button in charge of arrows and Return. Until its field is
        // laid out the stage borrows focus for a single key.
        let gallery = self.overview_keys
            && self
                .ui
                .rect_of_key_in(super::secant_library_overview::STAGE, "search-field")
                .is_some();
        if is_down
            && gallery
            && !self.ui.focused_path().is_some_and(|path| {
                path.split('/')
                    .any(|part| part == super::secant_library_overview::STAGE)
            })
        {
            self.ui.focus_key(super::secant_library_overview::STAGE);
        }
        let handled = if !is_down {
            self.ui.input(Input::KeyUp { key, modifiers }).yes()
        } else if self.overview_keys
            && !gallery
            && !modifiers.cmd
            && matches!(
                key,
                Key::Left | Key::Right | Key::Up | Key::Down | Key::Enter
            )
        {
            self.overview_key(key, modifiers);
            false
        } else if self
            .ui
            .input(Input::KeyDown {
                key,
                modifiers,
                repeat: false,
            })
            .yes()
        {
            true
        } else if self.chrome_keyboard
            && !self.page_keyboard
            && key == Key::Escape
            && modifiers == Modifiers::NONE
        {
            // The keyboard goes back to the page.
            self.ui.blur();
            if let Some(host) = &self.sidebar {
                host.emit(crate::host_event::HostEvent::ChromeFocusReleased);
            }
            true
        } else {
            match key_char {
                Some(text)
                    if !text.is_empty()
                        && !modifiers.cmd
                        && !modifiers.ctrl
                        && !text.chars().any(char::is_control) =>
                {
                    self.ui
                        .input(Input::Commit {
                            text: text.to_string(),
                        })
                        .yes()
                }
                _ => false,
            }
        };
        if is_down && !handled {
            self.route_peek_key(key, modifiers);
        }
        self.settle(handled)
    }

    /// Intercept Cmd+V in the Command Bar (Cmd+T / Cmd+L) or Landing field when
    /// the pasteboard holds an image: dismiss the palette and ask the host to
    /// launch an image search with the configured search engine.
    fn try_paste_image_search(&mut self, key: Key, modifiers: Modifiers) -> bool {
        let paste_chord = Modifiers {
            cmd: true,
            ..Modifiers::NONE
        };
        if key != Key::Char('v') || modifiers != paste_chord {
            return false;
        }
        let palette_mode = self
            .ui
            .read::<OverlayPaint>()
            .command_bar
            .as_ref()
            .map(|p| p.mode);
        let (target, close_palette, blur_landing) = match palette_mode {
            Some(crate::state::PaletteMode::NewTab) => ("new_tab", true, false),
            Some(crate::state::PaletteMode::Navigate) => ("current", true, false),
            Some(_) => return false,
            None if self.ui.focused_key() == Some(super::secant_landing::FIELD) => {
                ("new_tab", false, true)
            }
            None => return false,
        };
        if !super::pasteboard::has_image() {
            return false;
        }
        if blur_landing {
            self.ui.blur();
        }
        if let Some(host) = &self.sidebar {
            if close_palette {
                host.request(secant_sidebar::RootRequest::ClosePalette);
            }
            host.emit(crate::host_event::HostEvent::SearchClipboardImage { target });
            return true;
        }
        false
    }

    /// A key no surface took, while a Peek is attached and the chrome holds the
    /// keyboard: the root's one key precedence decides whether it is the
    /// Peek's.
    fn route_peek_key(&self, key: Key, modifiers: Modifiers) {
        if !self.peek_attached || !(self.chrome_keyboard || self.ui.focused_key().is_some()) {
            return;
        }
        let command = Modifiers {
            cmd: true,
            ..Modifiers::NONE
        };
        let (name, platform) = match key {
            Key::Escape if modifiers == Modifiers::NONE => ("escape", false),
            Key::Char('w') if modifiers == command => ("w", true),
            Key::Char('o') if modifiers == command => ("o", true),
            _ => return,
        };
        // A surface already acted on this key (the command bar's Escape asked
        // to close): it runs first and would hide who owned the key.
        if let Some(host) = self.sidebar.as_ref().filter(|host| !host.has_requests()) {
            host.request(secant_sidebar::RootRequest::PeekKey {
                key: name,
                platform,
            });
        }
    }
}

/// Route one input to the root in `cell`: the dispatch runs inside a
/// [`DispatchGuard`] that outlives the borrow, so host events its handlers
/// emit are sent after the borrow is released. A re-entrant event (the root
/// already borrowed further up the stack) is not the root's to take.
pub(crate) fn dispatch<T>(cell: &RefCell<T>, input: impl FnOnce(&mut T) -> bool) -> bool {
    let _guard = DispatchGuard::enter();
    let Ok(mut root) = cell.try_borrow_mut() else {
        return false;
    };
    input(&mut root)
}

/// One window's overlay: the root, its `CAMetalLayer` on the chrome view, and
/// the dirty edge.
/// One host tick of `root` at `now` (the host frame's time), with the
/// surface abstracted to `present` (the product's is the Metal layer's
/// [`HostLayer::present`]): draw when the paint changed, a present is owed
/// or the tree asked to wake by now.
pub(super) fn tick_root(
    root: &mut OverlayRoot,
    schedule: &mut Schedule<OverlayPaint>,
    paint_spec: OverlayPaint,
    now: f64,
    present: impl FnOnce(&mut Ui, f64) -> bool,
) -> Tick {
    if root.take_touched() {
        schedule.invalidate();
    }
    // Input frames ran on the surface's clock since the last tick.
    let (clock, wake_in) = (root.ui().now(), root.ui().wake_in());
    schedule.rearm(clock, wake_in);
    let paint_spec = root.resolve(paint_spec);
    if !schedule.wants(&paint_spec, now) {
        // At rest: time for what would hold up a frame of the next motion.
        if !std::mem::replace(&mut root.key_fonts, true) {
            root.ui().load_fonts_for(KEY_SYMBOLS);
        }
        return Tick::Clean;
    }
    // Providing a model dirties Secant's whole view. When only the
    // scroller moved, let the retained tree paint at its new offset.
    if !schedule.matches_shown(&paint_spec) {
        root.provide(paint_spec.clone());
    }
    root.gate_page(now);
    let presented = present(root.ui(), now);
    root.laid_out();
    let wake_in = root.ui().wake_in();
    let tick = schedule.done(paint_spec, presented, now, wake_in);
    // This layout moved the keyboard: the next frame shows it.
    if root.take_touched() {
        schedule.invalidate();
    }
    tick
}

pub(crate) struct SecantOverlay {
    root: OverlayRoot,
    schedule: Schedule<OverlayPaint>,
    layer: HostLayer,
    eclipse: Option<super::secant_onboarding::eclipse::Eclipse>,
    page: PageSlot,
    /// The frame `page` was last given, retained so its identity stays its
    /// own for as long as it is compared against.
    held_frame: Option<crate::state::ContentFrame>,
}

impl SecantOverlay {
    /// Put this root's layer on `view` (the chrome view): the only layer on
    /// it, so the host's pruning of all but the last sublayer, right after
    /// the window is created, leaves it there.
    ///
    /// # Safety
    /// `view` must be the live chrome NSView; it outlives this overlay (the
    /// window's destroy detaches it first).
    pub(crate) unsafe fn attach(
        view: NonNull<c_void>,
        width: f64,
        height: f64,
        scale: f32,
    ) -> Result<Self, String> {
        // Safety: forwarded from the caller.
        let layer = unsafe { HostLayer::attach("over", view, width, height, scale) }?;
        let mut root = OverlayRoot::new(scale);
        root.set_size(width as f32, height as f32);
        Ok(Self {
            root,
            schedule: Schedule::default(),
            layer,
            eclipse: None,
            page: PageSlot::default(),
            held_frame: None,
        })
    }

    pub(crate) fn root(&mut self) -> &mut OverlayRoot {
        &mut self.root
    }

    /// The tree, to read.
    pub(crate) fn read_ui(&self) -> &Ui {
        self.root.read_ui()
    }

    /// Device pixels per point.
    fn scale(&self) -> f64 {
        self.layer.scale() as f64
    }

    pub(crate) fn set_size_and_scale(&mut self, width: f64, height: f64, scale: f32) {
        if self.layer.set_size_and_scale(width, height, scale) {
            self.root.set_size(width as f32, height as f32);
            self.root
                .ui()
                .set_rounding(Rounding::DevicePixels { scale });
            self.schedule.invalidate();
        }
    }

    /// One host tick, after the frame's facts advanced: draw (and so lay out,
    /// which input hit-tests) when the paint changed or a present is owed.
    /// `now` is the host frame's time ([`host_now`]): the Secant clock
    /// runs on it, so every spring, fade and timer moves in the product,
    /// and a frame is drawn whenever the tree asked to wake by then.
    ///
    /// `visible` is the host's occlusion fact: off screen nothing draws.
    pub(crate) fn tick(
        &mut self,
        mut paint_spec: OverlayPaint,
        now: f64,
        visible: bool,
    ) -> super::SurfaceReport {
        if paint_spec.onboarding.is_some()
            && let Some((w, h)) = self.layer.host_bounds()
        {
            paint_spec.width = w as f32;
            paint_spec.height = h as f32;
            self.set_size_and_scale(w, h, self.layer.scale());
        }
        let Self {
            root,
            schedule,
            layer,
            ..
        } = self;
        let visible = visible && !layer.is_occluded();
        schedule.set_visible(visible);
        if !visible {
            layer.trim();
            return super::SurfaceReport::default();
        }
        if root.follow_reduce_motion() {
            schedule.invalidate();
        }
        use super::secant_onboarding::{RELEASE, eclipse::Eclipse, film_time};
        let film = paint_spec.onboarding.as_mut().and_then(|model| {
            let t = film_time(model, now, root.read_ui().reduced_motion());
            (model.beat == crate::onboarding::OnboardingBeat::Arrival && t < RELEASE)
                .then_some((model, t))
        });
        if let Some((model, t)) = film {
            let surface = layer.gpu_surface();
            let (w, h) = (paint_spec.width.max(1.), paint_spec.height.max(1.));
            let film = self.eclipse.get_or_insert_with(|| {
                // Bound fill cost on a zoomed panel. Resizes update projection
                // uniforms without reallocating the target mid-shot.
                let scale = 1.5_f32.min(1920. / w).min(1440. / h);
                let size = [(w * scale).ceil() as u32, (h * scale).ceil() as u32];
                let pass = Eclipse::new(surface.context(), size);
                surface.set_texture(&pass.texture, &pass.view);
                pass
            });
            film.draw(surface.context(), t, w, h);
            model.eclipse = Some(film.texture);
        } else if let Some(film) = self.eclipse.take() {
            layer.remove_texture(&film.texture);
        }
        let visit = paint_spec.sidebar_extras.scroll_visit;
        let tick = tick_root(root, schedule, paint_spec, now, |ui, now| {
            layer.present(ui, now)
        });
        if layer.tracing() && tick == Tick::Presented {
            super::secant_host::trace::sidebar(root.read_ui(), visit);
        }
        report(tick, schedule.demand(now))
    }

    pub(crate) fn set_hidden(&mut self) {
        self.schedule.set_visible(false);
        self.layer.trim();
    }

    /// Give the surface the window's captured page. New pixels in place are
    /// not a scene change, so a frame shown under glass owes a present here.
    pub(crate) fn sync_page(&mut self, frame: Option<&crate::state::ContentFrame>) {
        let Self {
            root,
            schedule,
            layer,
            page,
            held_frame,
            ..
        } = self;
        let mut gone = None;
        let changed = page.sync(
            frame.map(PageFacts::of),
            // Safety: `frame` retains this IOSurface for the whole call.
            |texture, surface| unsafe { layer.set_io_surface(texture, surface as *mut c_void) },
            |texture| gone = Some(*texture),
        );
        if let Some(texture) = gone {
            layer.remove_texture(&texture);
        }
        if changed {
            root.set_page(page.page);
            if root.page_shows() {
                schedule.invalidate();
            }
        }
        *held_frame = frame.cloned();
    }

    /// Take this root's layer off the view (window teardown).
    pub(crate) fn detach(self) {
        self.layer.detach();
    }
}

/// VoiceOver's view of one window's Secant root, on the chrome view. Kept
/// outside the root's cell (see [`secant::a11y::macos`]): AppKit asks from
/// anywhere, and while the root is busy the adapter shows a placeholder and
/// the next frame sends the tree.
pub(crate) struct OverlayAccess {
    access: secant::a11y::macos::MacAccess,
    /// Assistive technology asked for something a frame must carry out.
    asked: Rc<Cell<bool>>,
}

impl OverlayAccess {
    /// Subclass `view` so it answers from `overlay`'s tree, until this is
    /// dropped.
    ///
    /// # Safety
    /// `view` must be the live chrome NSView, holding no other adapter.
    pub(crate) unsafe fn attach(
        view: NonNull<c_void>,
        overlay: &Rc<RefCell<SecantOverlay>>,
        wake: Arc<crate::frame_wake::FrameWake>,
    ) -> Self {
        let root = Rc::downgrade(overlay);
        // Never blocks and never wakes anything: a busy root lends nothing.
        let lend = move |read: &mut dyn FnMut(&Ui, f64)| {
            let Some(root) = root.upgrade() else { return };
            let Ok(root) = root.try_borrow() else { return };
            read(root.read_ui(), root.scale());
        };
        let asked = Rc::new(Cell::new(false));
        let asking = asked.clone();
        // Safety: the caller's contract.
        let access = unsafe {
            secant::a11y::macos::MacAccess::subclassing(view.as_ptr(), lend, move || {
                asking.set(true);
                wake.request();
            })
        };
        Self { access, asked }
    }

    pub(crate) fn set_view_focused(&self, focused: bool) {
        self.access.set_view_focused(focused);
    }

    /// Before a tick: carry out what assistive technology asked, and owe
    /// the frame that shows it (or that sends the tree it is waiting for).
    pub(crate) fn before_frame(&self, overlay: &mut SecantOverlay) {
        self.access.apply_requests(overlay.root.ui());
        if self.asked.take() {
            overlay.schedule.invalidate();
        }
    }

    /// After a drawn tick: send the adapter what changed.
    pub(crate) fn after_frame(&self, overlay: &SecantOverlay) {
        self.access.update(overlay.read_ui(), overlay.scale());
    }

    /// Post the queued notifications, with no borrow of the root held.
    pub(crate) fn raise_events(&self) {
        self.access.raise_events();
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::agent::indicators::{Point, Rect, TabIndicators};

    fn state() -> WindowState {
        WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None)
    }

    fn driven() -> TabIndicators {
        TabIndicators {
            target_id: "T".into(),
            cursor: Some(Point { x: 300.0, y: 200.0 }),
            element: Some(Rect {
                x: 100.0,
                y: 80.0,
                width: 240.0,
                height: 60.0,
            }),
            selection: Some(Rect {
                x: 120.0,
                y: 300.0,
                width: 90.0,
                height: 18.0,
            }),
        }
    }

    /// Opaque, the frame hides the host: one point. Under glass it shows
    /// through, between the frame's lightness and the host's ends.
    #[test]
    fn the_backdrop_band_is_the_frame_over_the_host() {
        let mut opaque = crate::theme::SpaceTheme::default_dark();
        opaque.translucency = 0.0;
        let theme = Theme::resolve(&opaque);
        let l = crate::oklch::Oklch::from_hsla(theme.frame_base).l;
        let (lo, hi) = super::composite_band(&theme, true);
        assert!(
            (lo - l).abs() < 1e-3 && (hi - l).abs() < 1e-3,
            "{lo} {hi} {l}"
        );
        let mut glass = opaque;
        glass.translucency = 1.0;
        let (lo, hi) = super::composite_band(&Theme::resolve(&glass), true);
        assert!(lo < hi && lo >= 0.08 && hi <= 0.50, "{lo} {hi}");
        let (lo, hi) = super::composite_band(&Theme::resolve(&glass), false);
        assert!(lo > 0.4 && hi <= 1.0, "a light host lifts it: {lo} {hi}");

        // Continuous space-swipe travel: interpolating dark -> light moves the
        // backdrop band monotonically to the exact settled light band at 1.0.
        let dark = Theme::resolve(&glass);
        let mut light_space = glass;
        light_space.appearance = crate::theme::Appearance::Light;
        let light = Theme::resolve(&light_space);
        let mid = Theme::lerp(&dark, &light, 0.5);
        let end = Theme::lerp(&dark, &light, 1.0);
        let b0 = super::composite_band_for_lightness(&dark, dark.backdrop_lightness);
        let b_mid = super::composite_band_for_lightness(&mid, mid.backdrop_lightness);
        let b1 = super::composite_band_for_lightness(&end, end.backdrop_lightness);
        let settled = super::composite_band(&light, false);
        assert!(
            b0.0 < b_mid.0 && b_mid.0 < b1.0,
            "{b0:?} -> {b_mid:?} -> {b1:?}"
        );
        assert!(
            (b1.0 - settled.0).abs() < 1e-4 && (b1.1 - settled.1).abs() < 1e-4,
            "{b1:?} vs {settled:?}"
        );
    }

    /// A paint with these surfaces on screen: the scrim at half recede and an
    /// agent's cursor, target and selection.
    fn everything() -> OverlayPaint {
        let mut s = state();
        s.peek_recede = 0.5;
        let theme = Theme::default_dark();
        OverlayPaint {
            checking_mail: false,
            sidebar: None,
            drawn_page: None,
            arrival: None,
            download_notice: None,
            recent: Vec::new(),
            saved_revision: 0,
            top_bar: None,
            prompts: None,
            command_bar: None,
            back_history: None,
            site_menu: None,
            translation: None,
            landing: None,
            remote_active: None,
            onboarding: None,
            draft: None,
            library: None,
            history: None,
            reading_list: None,
            overview: None,
            extension_popup: None,
            extension_side_panel: None,
            dividers: Vec::new(),
            split_divider: None,
            page_drop: None,
            edge: None,
            sidebar_extras: Default::default(),
            rebind: None,
            profile_sheet: None,
            icon_picker: None,
            theme_picker: None,
            width: s.width as f32,
            height: s.height as f32,
            sidebar_resizing: false,
            split_dragging: false,
            scrim: super::super::peek_strip_scrim(
                &theme,
                s.effective_sidebar_width(),
                s.width as f32,
                s.peek_recede,
            ),
            peek: None,
            peek_attached: false,
            agent: AgentOverlayPaint::new(&s, &theme, Some(&driven())),
            theme: None,
            backdrop: None,
            backdrop_under: None,
            webkit_active: false,
            saved_data: None,
            about: None,
            settings: None,
            extensions: None,
            page_search: 0,
            dev: None,
            surfaces_gallery: None,
            frameless_loading: None,
            site_menu_from_lock: false,
        }
    }

    #[test]
    fn overview_keys_reach_the_filter_and_the_focused_control() {
        use secant_kit::chrome::{overview_column, overview_row, spaces_overview};

        let ui = Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            |cx| {
                let col = overview_column(cx, "Work").tab(overview_row("Mail"));
                let gallery = spaces_overview(cx, "spaces-overview")
                    .open(true)
                    .refined(true)
                    .area(600., 400.)
                    .column(col)
                    .on_go(|act, _, _| act.update::<Vec<String>>(|log| log.push("go".into())))
                    .on_back(|act| act.update::<Vec<String>>(|log| log.push("back".into())))
                    .on_close(|act| act.update::<Vec<String>>(|log| log.push("close".into())))
                    .build(cx);
                stack().fill_width().fill_height().child(gallery)
            },
        );
        let mut root = OverlayRoot::with_ui(ui);
        root.ui.set_reduced_motion(true);
        root.layout(OverlayPaint::default(), 600., 400., host_now());
        root.overview_keys = true;
        assert!(root.handle_key(true, "tab", None, 0));
        assert_eq!(root.ui.focused_key(), Some("back"));
        assert!(root.handle_key(true, "enter", None, 0));
        assert_eq!(&**root.ui.read::<Vec<String>>(), &["back"]);
        assert!(root.handle_key(true, "tab", None, 0));
        assert_eq!(root.ui.focused_key(), Some("search-field"));
        for (name, text) in [
            ("m", Some("m")),
            ("i", Some("i")),
            ("left", None),
            ("a", Some("a")),
        ] {
            assert!(root.handle_key(true, name, text, 0), "{name}");
        }
        assert!(
            root.ui.find_label("Mail").is_some(),
            "left moved the caret to type mai"
        );
        assert!(root.handle_key(true, "enter", None, 0));
        assert_eq!(root.ui.focused_key(), Some("header"));
        assert!(root.handle_key(true, "down", None, 0));
        assert!(root.handle_key(true, "enter", None, 0));
        assert!(root.handle_key(true, "escape", None, 0));
        assert_eq!(&**root.ui.read::<Vec<String>>(), &["back", "go", "close"]);
    }

    /// These surfaces are paint only (no ids, listeners or input claims): every
    /// click, move, scroll and key over them is the page's.
    #[test]
    fn the_paint_only_surfaces_take_no_input() {
        let paint_spec = everything();
        assert!(
            paint_spec.scrim.is_some() && paint_spec.agent.marks.len() == 3,
            "{paint_spec:?}"
        );
        let mut root = OverlayRoot::new(2.0);
        root.layout(paint_spec.clone(), 1280.0, 800.0, host_now());
        let page = paint_spec.agent.page.expect("a page");
        let points = [
            // The cursor mark, the target outline, the selection, the scrim,
            // and bare page.
            (page.0 + 300.0, page.1 + 200.0),
            (page.0 + 101.0, page.1 + 81.0),
            (page.0 + 150.0, page.1 + 305.0),
            (
                paint_spec.scrim.map(|s| s.left + 40.0).unwrap(),
                paint_spec.scrim.map(|s| s.top + 10.0).unwrap(),
            ),
            (900.0, 600.0),
        ];
        for (x, y) in points {
            let (x, y) = (x as f64, y as f64);
            for kind in [2, 0, 1, 3, 5, 6, 7, 4] {
                assert!(
                    !root.handle_mouse(kind, x, y, 0, 0, 1, 0.0, -4.0),
                    "kind {kind} at ({x}, {y}) is the page's"
                );
            }
            assert!(
                !root.ui().interactive_at(x as f32, y as f32),
                "nothing interactive at ({x}, {y})"
            );
        }
        for (name, text) in [
            ("a", Some("a")),
            ("enter", None),
            ("escape", None),
            ("tab", None),
            ("space", Some(" ")),
        ] {
            assert!(
                !root.handle_key(true, name, text, 0),
                "{name} is the page's"
            );
            assert!(
                !root.handle_key(false, name, None, 0),
                "{name} up is the page's"
            );
        }
    }

    /// The gate on the test above: a surface that does claim input is seen
    /// as claiming it, through the same routing.
    #[test]
    fn a_surface_that_claims_input_is_routed_to() {
        let pressed = Rc::new(Cell::new(0));
        let count = pressed.clone();
        let mut root = OverlayRoot::with_tree(move || {
            let count = count.clone();
            stack().fill_width().fill_height().child(
                el().left(100.0)
                    .top(100.0)
                    .size(50.0, 30.0)
                    .fill(Paint::white(1.0))
                    .on_press(move |_| count.set(count.get() + 1)),
            )
        });
        root.layout(OverlayPaint::default(), 400.0, 300.0, host_now());
        assert!(
            root.handle_mouse(0, 120.0, 110.0, 0, 0, 1, 0.0, 0.0),
            "the press lands"
        );
        assert!(
            root.handle_mouse(1, 120.0, 110.0, 0, 0, 1, 0.0, 0.0),
            "the release lands"
        );
        assert_eq!(pressed.get(), 1);
        assert!(
            !root.handle_mouse(0, 300.0, 250.0, 0, 0, 1, 0.0, 0.0),
            "outside it is the page's"
        );
    }

    #[test]
    fn host_input_maps_to_secant_input() {
        assert_eq!(
            mouse_input(0, 10.5, 20.0, 1, 4 | 8, 2, 0.0, 0.0),
            Some(Input::PointerButton {
                x: 10.5,
                y: 20.0,
                button: secant::Button::Secondary,
                down: true,
                clicks: 2,
                modifiers: Modifiers {
                    shift: true,
                    cmd: true,
                    ..Modifiers::NONE
                },
            })
        );
        assert_eq!(
            mouse_input(7, 1.0, 2.0, 0, 0, 0, 3.0, -5.0),
            Some(Input::Scroll {
                x: 1.0,
                y: 2.0,
                dx: 3.0,
                dy: -5.0,
                precise: true,
                phase: ScrollPhase::Momentum
            })
        );
        assert_eq!(
            mouse_input(4, 0.0, 0.0, 0, 0, 0, 0.0, 0.0),
            Some(Input::PointerLeave)
        );
        assert_eq!(
            mouse_input(9, 1.0, 2.0, 0, 0, 0, 3.0, -5.0),
            Some(Input::Scroll {
                x: 1.0,
                y: 2.0,
                dx: 3.0,
                dy: -5.0,
                precise: true,
                phase: ScrollPhase::Wheel
            })
        );
        assert_eq!(mouse_input(10, 0.0, 0.0, 0, 0, 0, 0.0, 0.0), None);
        assert_eq!(key("pagedown"), Some(Key::PageDown));
        assert_eq!(key("space"), Some(Key::Char(' ')));
        assert_eq!(key("k"), Some(Key::Char('k')));
        assert_eq!(key("f13"), None);
        assert_eq!(
            modifiers(1 | 2),
            Modifiers {
                ctrl: true,
                alt: true,
                ..Modifiers::NONE
            }
        );
    }

    thread_local! {
        static ROOT: RefCell<Option<Rc<RefCell<OverlayRoot>>>> = const { RefCell::new(None) };
        static SEEN: RefCell<Vec<(String, bool)>> = const { RefCell::new(Vec::new()) };
    }

    /// The host callback rule: a handler's host event is sent after the
    /// root's borrow is released, so a host that re-enters the root from
    /// its callback finds it free. The callback records the event and
    /// whether the root could be borrowed from inside it.
    #[test]
    fn host_events_are_sent_after_the_roots_borrow_is_released() {
        extern "C" fn host(_: *mut c_void, json: *const std::ffi::c_char) {
            let json = unsafe { std::ffi::CStr::from_ptr(json) }
                .to_string_lossy()
                .into_owned();
            let free = ROOT.with(|root| {
                root.borrow()
                    .as_ref()
                    .is_some_and(|root| root.try_borrow_mut().is_ok())
            });
            SEEN.with(|seen| seen.borrow_mut().push((json, free)));
        }
        let state = Rc::new(RefCell::new(WindowState::new(
            400.0,
            300.0,
            std::ptr::null_mut(),
            Some(host),
            None,
        )));
        let bridge = super::super::HostBridge::for_window(state);
        let root = OverlayRoot::with_tree(move || {
            let bridge = bridge.clone();
            stack().fill_width().fill_height().child(
                el().left(10.0)
                    .top(10.0)
                    .size(40.0, 20.0)
                    .fill(Paint::white(1.0))
                    .on_press(move |_| {
                        bridge.emit(crate::host_event::HostEvent::TransientUiOpened)
                    }),
            )
        });
        let overlay = Rc::new(RefCell::new(root));
        ROOT.with(|slot| *slot.borrow_mut() = Some(overlay.clone()));
        overlay
            .borrow_mut()
            .layout(OverlayPaint::default(), 400.0, 300.0, host_now());
        assert!(dispatch(&overlay, |root| root
            .handle_mouse(0, 20.0, 20.0, 0, 0, 1, 0.0, 0.0)));
        assert!(dispatch(&overlay, |root| root
            .handle_mouse(1, 20.0, 20.0, 0, 0, 1, 0.0, 0.0)));
        let seen = SEEN.with(|seen| seen.borrow().clone());
        assert_eq!(seen.len(), 1, "one event: {seen:?}");
        assert!(seen[0].0.contains("transient"), "{seen:?}");
        assert!(seen[0].1, "the root was free when the host was called");
        ROOT.with(|slot| slot.borrow_mut().take());
    }

    /// The product's tick runs the Secant clock on the host frame's time:
    /// each drawn tick hands the tree `host_now()` as `frame_at` sees it,
    /// so the clock follows the host and moves on every frame.
    #[test]
    fn the_overlay_tick_runs_the_secant_clock_on_host_time() {
        let mut root = OverlayRoot::with_tree(|| stack().fill_width().fill_height());
        root.set_size(400.0, 300.0);
        let mut schedule = Schedule::default();
        let mut seen = Vec::new();
        for _ in 0..3 {
            // A host tick, as `fire_window_frame` stamps one.
            let now = host_now();
            schedule.invalidate();
            let tick = tick_root(
                &mut root,
                &mut schedule,
                OverlayPaint::default(),
                now,
                |ui, now| {
                    host_frame(ui, 400.0, 300.0, now);
                    seen.push((now, ui.now()));
                    true
                },
            );
            assert_eq!(tick, Tick::Presented);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(
            seen.iter().all(|(host, secant)| host == secant),
            "the Secant clock is the host's: {seen:?}"
        );
        assert!(
            seen.windows(2).all(|pair| pair[1].1 > pair[0].1),
            "the Secant clock moves every frame: {seen:?}"
        );
    }

    /// Nothing changed and nothing is timed: the tick draws nothing, and
    /// tells the host neither Core Animation nor the next vsync is needed.
    #[test]
    fn an_idle_overlay_lets_the_clock_sleep() {
        let mut root = OverlayRoot::with_tree(|| stack().fill_width().fill_height());
        root.set_size(400.0, 300.0);
        let mut schedule = Schedule::default();
        let mut presents = 0;
        let mut tick = |root: &mut OverlayRoot, schedule: &mut Schedule<OverlayPaint>, now: f64| {
            let tick = tick_root(root, schedule, OverlayPaint::default(), now, |ui, now| {
                host_frame(ui, 400.0, 300.0, now);
                presents += 1;
                true
            });
            report(tick, schedule.demand(now))
        };
        let first = tick(&mut root, &mut schedule, 1.0);
        assert!(
            first.drew && first.next_vsync,
            "the first frame draws, and looks once more"
        );
        for now in [1.01, 1.02, 5.0] {
            let idle = tick(&mut root, &mut schedule, now);
            assert_eq!(
                (idle.drew, idle.next_vsync, idle.wake_in_ms),
                (false, false, 0),
                "idle at {now}"
            );
        }
        assert_eq!(presents, 1);
    }

    /// A pointer moving over nothing that reacts owes no present; a control
    /// that reacts does, and asks the host for the frame.
    #[test]
    fn only_input_that_changes_the_scene_owes_a_frame() {
        let mut root = OverlayRoot::with_tree(|| {
            stack().fill_width().fill_height().child(
                el().key("control")
                    .left(10.0)
                    .top(10.0)
                    .size(40.0, 40.0)
                    .role(Role::Button)
                    .label("control")
                    .on_press(|_| {})
                    .hover(|s| s.fill(Paint::hsla(0.0, 1.0, 0.5, 1.0))),
            )
        });
        root.layout(OverlayPaint::default(), 400.0, 300.0, 1.0);
        root.take_touched();
        root.handle_mouse(2, 300.0, 200.0, 0, 0, 0, 0.0, 0.0);
        assert!(!root.take_touched(), "nothing under the pointer changed");
        root.handle_mouse(2, 20.0, 20.0, 0, 0, 0, 0.0, 0.0);
        assert!(root.owes_frame(), "the hover shows");
    }

    #[test]
    fn layout_alone_can_move_an_anchor_and_unchanged_anchors_reuse_the_tree() {
        let mut root = OverlayRoot::with_tree(|| {
            stack().fill_width().fill_height().child(
                stack()
                    .key(probe_keys::TOP_BAR)
                    .fill_width()
                    .height(40.0)
                    .child(
                        el().key("site-settings")
                            .left(100.0)
                            .top(0.0)
                            .size(24.0, 24.0),
                    ),
            )
        });
        root.set_size(400.0, 300.0);
        let mut schedule = Schedule::default();
        let site_menu = Some(super::super::secant_site_menu::SiteMenuModel {
            menu: super::super::menus::SiteMenuProjection {
                site: None,
                security: None,
                rows: vec![],
                zoom: 100,
                extensions: vec![],
                pending: None,
                arrival: 1.0,
            },
            left: 40.0,
            top: 40.0,
            tip: None,
        });
        let paint = OverlayPaint {
            site_menu,
            ..Default::default()
        };
        let tick = |root: &mut OverlayRoot, schedule: &mut Schedule<_>, now| {
            tick_root(root, schedule, paint.clone(), now, |ui, now| {
                host_frame(ui, 400.0, 300.0, now);
                true
            })
        };
        assert_eq!(tick(&mut root, &mut schedule, 1.0), Tick::Presented);
        assert_eq!(tick(&mut root, &mut schedule, 1.1), Tick::Presented);
        assert_eq!(
            root.ui()
                .read::<OverlayPaint>()
                .site_menu
                .as_ref()
                .unwrap()
                .tip,
            Some(72.0)
        );
        let builds = root.read_ui().stats().builds;
        schedule.invalidate();
        assert_eq!(tick(&mut root, &mut schedule, 1.2), Tick::Presented);
        assert_eq!(root.read_ui().stats().builds, builds);
        assert_eq!(tick(&mut root, &mut schedule, 1.3), Tick::Clean);
    }

    #[test]
    fn wheel_deltas_accumulate_without_intermediate_layout() {
        for (key, capture) in [
            (probe_keys::SIDEBAR, false),
            (super::super::secant_onboarding::STAGE, true),
            ("list", true),
        ] {
            let mut root = OverlayRoot::with_tree(move || {
                stack().fill_width().fill_height().child(
                    column()
                        .key(key)
                        .fill_width()
                        .fill_height()
                        .scroll()
                        .child(el().key("row").height(900.0).fill_width()),
                )
            });
            root.layout(OverlayPaint::default(), 400.0, 300.0, 1.0);
            root.take_touched();
            let y = root.read_ui().rect_of_key("row").unwrap()[1];
            let frames = root.read_ui().stats().frames;
            for dy in [-4.0, -9.0, -3.0] {
                assert_eq!(
                    root.handle_mouse(3, 50.0, 50.0, 0, 0, 0, 0.0, dy),
                    capture,
                    "{key}"
                );
            }
            assert!(root.owes_frame());
            assert_eq!(root.read_ui().stats().frames, frames);
            assert_eq!(root.read_ui().scroll_state(key).unwrap().offset, 16.0);
            root.layout(OverlayPaint::default(), 400.0, 300.0, 1.01);
            assert_eq!(root.read_ui().rect_of_key("row").unwrap()[1], y - 16.0);
        }
    }

    /// A host scroll event: its kind, where across, and its deltas.
    type HostScroll = (u32, f64, f64, f64);

    /// Two lists side by side, 300 points high with 900 points in them, over
    /// a strip that goes sideways; `key-end` marks each one's far end.
    fn wheel_lists() -> impl FnMut(&[HostScroll]) -> [f32; 3] {
        let mut root = OverlayRoot::with_tree(|| {
            let list = |key: &str| {
                column()
                    .key(key)
                    .width(200.0)
                    .height(300.0)
                    .scroll()
                    .child(el().key("top").height(900.0).fill_width().shrink(0.0))
            };
            column()
                .fill_width()
                .fill_height()
                .child(row().child(list("left")).child(list("right")))
                .child(
                    row()
                        .key("strip")
                        .width(400.0)
                        .height(40.0)
                        .scroll()
                        .child(el().key("start").width(1000.0).height(40.0).shrink(0.0)),
                )
        });
        let mut now = 1.0;
        root.layout(OverlayPaint::default(), 400.0, 400.0, now);
        move |events| {
            for &(kind, x, dx, dy) in events {
                // Below the lists is the strip.
                let y = if dx != 0.0 { 320.0 } else { 100.0 };
                root.handle_mouse(kind, x, y, u32::MAX, 0, 0, dx, dy);
            }
            // Long enough for a glide or a bounce to end.
            for _ in 0..180 {
                now += 1.0 / 60.0;
                root.layout(OverlayPaint::default(), 400.0, 400.0, now);
            }
            let ui = root.read_ui();
            [
                ui.rect_of_key_in("left", "top").unwrap()[1],
                ui.rect_of_key_in("right", "top").unwrap()[1],
                ui.rect_of_key_in("strip", "start").unwrap()[0],
            ]
        }
    }

    #[test]
    fn a_wheel_tick_moves_as_far_as_on_a_web_page() {
        let mut scroll = wheel_lists();
        assert_eq!(scroll(&[(8, 100.0, 0.0, -0.1)]), [-4.0, 0.0, 0.0]);
        assert_eq!(scroll(&[(8, 100.0, 0.0, -1.0)]), [-44.0, 0.0, 0.0]);
        assert_eq!(scroll(&[(8, 100.0, 0.0, -3.0)]), [-164.0, 0.0, 0.0]);
        assert_eq!(scroll(&[(8, 100.0, 0.0, -10.0)]), [-564.0, 0.0, 0.0]);
        assert_eq!(
            scroll(&[(9, 100.0, 0.0, 64.0)]),
            [-500.0, 0.0, 0.0],
            "a mouse that reports points"
        );
        assert_eq!(
            scroll(&[(8, 100.0, -3.0, 0.0)]),
            [-500.0, 0.0, -120.0],
            "sideways"
        );
    }

    /// A wheel has no finger to lift: it stops at an end, and the next turn
    /// goes to what is under the pointer then.
    #[test]
    fn a_mouse_wheel_stops_at_both_ends_and_holds_nothing() {
        for kind in [8, 9] {
            let turn = |x: f64, dx: f64, dy: f64| [(kind, x, dx * 40.0, dy * 40.0); 20];
            let mut scroll = wheel_lists();
            assert_eq!(scroll(&turn(100.0, 0.0, -1.0)), [-600.0, 0.0, 0.0]);
            assert_eq!(
                scroll(&turn(300.0, 0.0, -1.0)),
                [-600.0, -600.0, 0.0],
                "the list under the pointer"
            );
            assert_eq!(scroll(&turn(100.0, 0.0, 1.0)), [0.0, -600.0, 0.0]);
            assert_eq!(scroll(&turn(100.0, -1.0, 0.0)), [0.0, -600.0, -600.0]);
            assert_eq!(scroll(&turn(100.0, 1.0, 0.0)), [0.0, -600.0, 0.0]);
        }
    }

    /// Fingers pull past an end, are held there, and the list comes back when
    /// they lift; what the system throws after them bounces once.
    #[test]
    fn a_trackpad_still_pulls_past_an_end_and_bounces_back() {
        let mut scroll = wheel_lists();
        let held = scroll(&[
            (5, 100.0, 0.0, 0.0),
            (3, 100.0, 0.0, 60.0),
            (3, 100.0, 0.0, 60.0),
        ]);
        assert!(
            held[0] > 40.0 && held[0] < 120.0,
            "resisted while held: {held:?}"
        );
        assert_eq!(scroll(&[(6, 100.0, 0.0, 0.0)]), [0.0; 3]);
        assert_eq!(
            scroll(&[
                (5, 100.0, 0.0, 0.0),
                (3, 100.0, 0.0, -50.0),
                (6, 100.0, 0.0, 0.0),
                (7, 100.0, 0.0, -30.0),
                (6, 100.0, 0.0, 0.0)
            ]),
            [-80.0, 0.0, 0.0]
        );
        assert_eq!(
            scroll(&[(7, 100.0, 0.0, -900.0), (6, 100.0, 0.0, 0.0)]),
            [-600.0, 0.0, 0.0]
        );
        // A wheel turned between two gestures doesn't leave one open.
        assert_eq!(scroll(&[(8, 100.0, 0.0, 1.0)]), [-560.0, 0.0, 0.0]);
    }

    fn page_facts(frame: usize, surface: usize, x: f32) -> PageFacts {
        PageFacts {
            frame,
            surface,
            size: (800, 600),
            page: [x, 0.0, 400.0, 300.0],
            buffer: [x, 0.0, 400.0, 300.0],
        }
    }

    /// One bind per `IOSurface`; a new frame on the same one is only a
    /// present; a refused one keeps the last good frame where it was, and
    /// is not retried; no frame lets the texture go.
    #[test]
    fn the_page_binds_each_surface_once_and_survives_a_refusal() {
        let binds = Cell::new(0);
        let bind = |texture: &ExternalTexture, _: usize| {
            binds.set(binds.get() + 1);
            Ok(*texture)
        };
        let mut slot = PageSlot::default();
        assert!(slot.sync(Some(page_facts(1, 10, 0.0)), bind, |_| panic!(
            "nothing to remove"
        )));
        assert_eq!(binds.get(), 1);
        assert!(
            !slot.sync(Some(page_facts(1, 10, 0.0)), bind, |_| {}),
            "the same frame again"
        );
        assert!(
            slot.sync(Some(page_facts(2, 10, 5.0)), bind, |_| {}),
            "new pixels on the same surface"
        );
        assert_eq!(binds.get(), 1, "not bound again");
        assert_eq!(slot.page.unwrap().page[0], 5.0);
        let good = slot.page;
        let refuse = |_: &ExternalTexture, _: usize| Err("an HDR format".to_string());
        assert!(!slot.sync(Some(page_facts(3, 20, 9.0)), refuse, |_| {}));
        assert_eq!(slot.page, good, "the last good frame, at its own place");
        assert!(!slot.sync(
            Some(page_facts(3, 20, 9.0)),
            |_, _| panic!("not retried"),
            |_| {}
        ));
        let removed = Cell::new(false);
        assert!(slot.sync(None, bind, |_| removed.set(true)));
        assert!(removed.get() && slot.page.is_none());
        assert!(!slot.sync(None, bind, |_| panic!("already gone")));
    }

    /// The page shows only while a glass panel does, decided by the frame
    /// that is about to be presented; with no panel the overlay stays
    /// transparent over the live page.
    #[test]
    fn the_captured_page_shows_only_under_glass() {
        let panel = Rc::new(Cell::new(false));
        let open = panel.clone();
        let mut root = OverlayRoot::with_ui(Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            move |cx| {
                let page = cx.read::<PageUnderGlass>().0;
                let mut tree = stack().fill_width().fill_height().child(page_element(page));
                if open.get() {
                    tree = tree.child(
                        el().key(PALETTE_PANEL)
                            .left(50.0)
                            .top(50.0)
                            .size(100.0, 100.0),
                    );
                }
                tree
            },
        ));
        root.layout(OverlayPaint::default(), 400.0, 300.0, 1.0);
        let page = PageBackdrop {
            texture: ExternalTexture::new(800, 600).opaque(),
            page: [10.0, 10.0, 300.0, 200.0],
            buffer: [10.0, 10.0, 300.0, 200.0],
        };
        root.set_page(Some(page));
        let mut schedule = Schedule::default();
        let mut tick = |root: &mut OverlayRoot, now: f64| {
            schedule.invalidate();
            tick_root(
                root,
                &mut schedule,
                OverlayPaint::default(),
                now,
                |ui, now| {
                    host_frame(ui, 400.0, 300.0, now);
                    ui.rect_of_key("captured-page").is_some()
                },
            )
        };
        // `present` reports whether the page is in the frame it presents.
        assert_eq!(
            tick(&mut root, 1.1),
            Tick::Skipped,
            "no glass: nothing over the live page"
        );
        panel.set(true);
        root.ui().update::<PageUnderGlass>(|_| {});
        assert_eq!(
            tick(&mut root, 1.2),
            Tick::Presented,
            "the opening frame has the page under it"
        );
        panel.set(false);
        root.ui().update::<PageUnderGlass>(|_| {});
        assert_eq!(
            tick(&mut root, 1.3),
            Tick::Skipped,
            "the closing frame already shows the live page"
        );
    }

    /// With DevTools docked the page view holds only part of the island: the
    /// capture lands on the rect it was captured from, at its size, never
    /// stretched across the island.
    #[test]
    fn the_captured_page_paints_at_the_rect_it_was_captured_from() {
        let (x, y, w, h) = (312.0, 44.0, 969.0, 848.0);
        for (dock, rect) in [
            ("undocked", (x, y, w, h)),
            ("right", (x, y, w - 420.0, h)),
            ("left", (x + 420.0, y, w - 420.0, h)),
            ("bottom", (x, y, w, h - 300.0)),
        ] {
            let facts = PageFacts::of(&super::super::content_frame_tests::frame(rect));
            let page = PageBackdrop {
                texture: ExternalTexture::new(800, 600).opaque(),
                page: facts.page,
                buffer: facts.buffer,
            };
            let mut ui = Ui::new(
                ThemeSpec {
                    seed: Seed::new(0.26, 0.7, 265.0),
                    appearance: Appearance::Dark,
                },
                move |_| {
                    stack()
                        .fill_width()
                        .fill_height()
                        .child(page_element(Some(page)))
                },
            );
            host_frame(&mut ui, 1400.0, 900.0, 1.0);
            let expected = [rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32];
            assert_eq!(
                ui.rect_of_key("captured-page"),
                Some(expected),
                "DevTools docked {dock}"
            );
        }
    }

    #[test]
    fn the_overlay_paint_follows_the_window() {
        let theme = Theme::default_dark();
        let facts = RootFacts::default();
        let mut s = state();
        let rest = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!(
            (rest.scrim, rest.agent),
            (None, AgentOverlayPaint::default()),
            "nothing receded, no tab driven"
        );
        assert_eq!(
            rest.sidebar,
            Some(SidebarModel::capture(&s)),
            "the sidebar shows the window's facts"
        );
        assert_eq!(
            rest.top_bar,
            Some(TopBarModel::capture(&s, &facts)),
            "the top bar shows the window's facts"
        );
        s.peek_recede = 0.25;
        let receded = OverlayPaint::capture(&s, &theme, &facts);
        assert!(receded.scrim.is_some_and(|scrim| scrim.color.a > 0.0));
        s.sidebar_collapsed = true;
        let collapsed = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!(collapsed.sidebar, None, "a collapsed sidebar is not drawn");
        assert!(
            collapsed.top_bar.is_some_and(|bar| bar.sidebar_collapsed),
            "the bar offers to show it"
        );
        s.fullscreen = true;
        let fullscreen = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!(
            (fullscreen.scrim, fullscreen.sidebar, fullscreen.top_bar),
            (None, None, None),
            "fullscreen paints no chrome"
        );
    }

    thread_local! {
        static ZONES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    extern "C" fn zones_host(_: *mut c_void, json: *const std::ffi::c_char) {
        let json = unsafe { std::ffi::CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned();
        ZONES.with(|zones| zones.borrow_mut().push(json));
    }

    /// The drag zones are cut from the root's own layout.
    #[test]
    fn the_drag_zones_come_from_the_shown_roots_layout() {
        use super::super::drag_regions::{DragZoneLayout, compute_drag_zones, probe_keys};
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            800.0,
            std::ptr::null_mut(),
            Some(zones_host),
            None,
        )));
        let bridge = HostBridge::for_window(state);
        let cell = Rc::new(RefCell::new(DragRegionUi {
            enabled: true,
            window: (1280.0, 800.0),
            sidebar_width: 240.0,
            sidebar_expanded: true,
            ..DragRegionUi::default()
        }));
        let content_top = Rc::new(Cell::new(60.0));
        let top = content_top.clone();
        let mut root = OverlayRoot::with_tree(move || {
            stack().fill_width().fill_height().children([
                el().key(probe_keys::TOGGLE_BUTTON)
                    .left(80.0)
                    .top(6.0)
                    .size(24.0, 24.0),
                el().key(probe_keys::SIDEBAR_CONTENT)
                    .left(8.0)
                    .top(top.get())
                    .size(224.0, 300.0),
            ])
        });
        root.layout(OverlayPaint::default(), 1280.0, 800.0, host_now());
        root.take_over_drag_zones(cell.clone(), bridge.clone());
        ZONES.with(|zones| zones.borrow_mut().clear());

        let expect = |top: f32| {
            let zones = compute_drag_zones(&DragZoneLayout {
                enabled: true,
                window: (1280.0, 800.0),
                sidebar_width: 240.0,
                sidebar_expanded: true,
                edge_strip: false,
                toggle_button: Some([80.0, 6.0, 24.0, 24.0]),
                sidebar_content_top: Some(top),
                scroll_viewport: None,
                today_bottom: None,
                gutter: None,
                strip: None,
                nav_cluster: None,
                url_pill: None,
                copy_button: None,
                right_cluster: None,
                ..DragZoneLayout::default()
            });
            crate::host_event::HostEvent::WindowDragZones { zones }
                .to_json()
                .expect("zones serialise")
        };
        root.push_drag_zones(false);
        root.push_drag_zones(false);
        assert_eq!(
            ZONES.with(|zones| zones.borrow().clone()),
            vec![expect(60.0)],
            "pushed once, from Secant's rects"
        );

        // The layout moves: the zones follow it.
        content_top.set(90.0);
        root.layout(OverlayPaint::default(), 1280.0, 800.0, host_now());
        root.push_drag_zones(false);
        assert_eq!(
            ZONES.with(|zones| zones.borrow().last().cloned()),
            Some(expect(90.0))
        );

        // Fullscreen paints no chrome: no zones.
        root.push_drag_zones(true);
        assert!(ZONES.with(|zones| {
            zones
                .borrow()
                .last()
                .is_some_and(|zone| zone.contains("\"zones\":[]"))
        }));
    }

    thread_local! {
        static IMAGE_SEARCH_EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    extern "C" fn image_search_host(_: *mut c_void, json: *const std::ffi::c_char) {
        let json = unsafe { std::ffi::CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned();
        IMAGE_SEARCH_EVENTS.with(|ev| ev.borrow_mut().push(json));
    }

    #[test]
    fn pasting_image_in_command_bar_launches_image_search() {
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            800.0,
            std::ptr::null_mut(),
            Some(image_search_host),
            None,
        )));
        let bridge = HostBridge::for_window(state.clone());
        let mut root = OverlayRoot::new(2.0);
        let host = secant_sidebar::Host::new(state, bridge);
        root.sidebar = Some(host.clone());

        let paint = OverlayPaint {
            command_bar: Some(super::super::palette::PaletteProjection {
                mode: crate::state::PaletteMode::NewTab,
                input: String::new(),
                rows: Vec::new(),
                armed: 0,
                picked: false,
                opened: 1,
                arrival: 1.0,
            }),
            ..OverlayPaint::default()
        };
        root.layout(paint, 1280.0, 800.0, 1.0);

        // With plain text on the pasteboard, Cmd+V does not trigger image search.
        super::super::pasteboard::write("https://example.com");
        IMAGE_SEARCH_EVENTS.with(|ev| ev.borrow_mut().clear());
        let _ = root.handle_key(true, "v", None, 8);
        assert!(IMAGE_SEARCH_EVENTS.with(|ev| ev.borrow().is_empty()));

        // With an image on the pasteboard, Cmd+V closes the palette and emits
        // search_clipboard_image with target="new_tab".
        super::super::pasteboard::set_test_image(true);
        IMAGE_SEARCH_EVENTS.with(|ev| ev.borrow_mut().clear());
        assert!(root.handle_key(true, "v", None, 8));
        assert!(host.has_requests(), "palette close requested");
        let events = IMAGE_SEARCH_EVENTS.with(|ev| ev.borrow().clone());
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            events[0].contains("\"type\":\"search_clipboard_image\""),
            "{events:?}"
        );
        assert!(events[0].contains("\"target\":\"new_tab\""), "{events:?}");
        super::super::pasteboard::set_test_image(false);
    }
}
