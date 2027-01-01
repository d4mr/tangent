//! The window's top bar: secant-kit's `top_bar` over the facts of
//! [`project_top_bar`]. The look is the kit's; what a press does is held by the
//! behavioural gate (`behaviour_gate.rs`).
//!
//! Back, forward, reload and stop tell the host through one nav mapping
//! ([`nav_event`]). What only the frame's root can do (open the command bar,
//! the site menu, the animated sidebar toggle, the copy path that confirms in
//! the pill) is asked of it as a [`RootRequest`], as the sidebar asks.
//!
//! This is the window's bar (a Peek's is `secant_peek`'s): its navigation, the
//! address and copy link, the site marker and its page-info press, the zoom
//! chip, pinned extension actions, the site-settings button, the inline "Show
//! sidebar", the Landing/draft strip surfaces, a Peek's recede and the host
//! notice.

use std::cell::RefCell;
use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{
    Audio, CARD_RADIUS, Glyph, SiteMarker as KitMarker, StripSurface, TOOLBAR_HEIGHT, page_fill,
    page_plate, pinned_action, toolbar_button, top_bar, url_pill,
};

use super::capture::{self, Capture};
use super::drag_regions::probe_keys;
use super::page_identity::SiteMarker;
use super::secant_sidebar::{Host, RootRequest};
use super::top_bar::{NavVerb, TopBarSource, nav_event, project_top_bar};
use crate::commands::Command;
use crate::host_event::HostEvent;
use crate::state::{Png, WindowState};

/// What the frame's root alone holds that the chrome shows, read from it each
/// tick ([`super::BrowserFrame::root_facts`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RootFacts {
    pub site_menu_open: bool,
    /// The site menu while it is open: what it shows.
    pub site_menu: Option<super::menus::SiteMenuProjection>,
    /// A new space's draft is presented: the bar shows no page.
    pub draft_open: bool,
    /// Seconds since the address was copied.
    pub copied_ago: Option<f64>,
    /// The host notice, and seconds since it was posted.
    pub notice: Option<(String, f64)>,
    /// The prompt cards' presentation (opened quiet cards, chooser picks).
    pub prompts: super::surfaces::PromptFacts,
    /// The command bar, while it is open.
    pub palette: Option<super::palette::PaletteProjection>,
    /// Landing, while it shows.
    pub landing: Option<super::landing::LandingProjection>,
    /// A new space's draft, while it is presented.
    pub draft: Option<super::space_ftux::DraftProjection>,
    /// The Library, while it is open or leaving.
    pub library: Option<super::library::LibraryProjection>,
    /// The History page, while a tab of this window shows it.
    pub history: Option<super::history::HistoryProjection>,
    /// Counts the times the shown page's search was asked for.
    pub page_search: u64,
    /// The Reading List section, while it has entries to show.
    pub reading_list: Option<super::sections::ReadingListProjection>,
    /// The Spaces overview, while it is wanted or still leaving.
    pub overview: Option<super::library_overview::OverviewProjection>,
    /// The extension popup, while its page shows.
    pub extension_popup: Option<super::extension_popup::ExtensionPopupProjection>,
    /// The profile rebind notice, until it is pressed.
    pub rebind_notice: Option<String>,
    /// The Create a Profile sheet, while it is open.
    pub profile_sheet: Option<super::space_ftux::ProfileSheetProjection>,
    /// The icon picker, while it is mounted.
    pub icon_picker: Option<super::spaces::IconPickerProjection>,
    /// The theme picker, while it is mounted.
    pub theme_picker: Option<super::theme_picker::ThemePickerProjection>,
    /// The Peek's motion this frame, while one is attached.
    pub peek: Option<super::secant_peek::PeekFrame>,
    /// How the sheet of space columns stands, while it is moving.
    pub sheet: Option<super::secant_sidebar::SheetMotion>,
    /// Counts the switches of active space.
    pub scroll_visit: u64,
    /// First-run onboarding view model, while onboarding is active on this window.
    pub onboarding: Option<super::secant_onboarding::OnboardingViewModel>,
    pub checking_mail: bool,
}

/// How long the pill says "Copied" (the kit's turn in, hold and out).
pub(super) const COPIED_FOR: f64 = 1.2;

/// Everything the bar shows for one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TopBarModel {
    /// The island's left, top and right edges: the strip spans them.
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
    /// Host-classified reload generation (`WindowState::displayed_reload_generation`),
    /// driving the reload glyph's flick on `⌘R` / `⌘⇧R` / View -> Reload.
    pub reload_pulse: u64,
    pub page_shown: bool,
    pub reload_enabled: bool,
    pub url_interactive: bool,
    pub page_actions_visible: bool,
    pub sidebar_collapsed: bool,
    /// The pill's short label, and the whole URL (what copy writes).
    pub shown: String,
    pub address: String,
    pub marker: Option<KitMarker>,
    pub marker_interactive: bool,
    /// The page's zoom in percent; the chip shows when it is not 100.
    pub zoom: i32,
    pub translation: Option<super::translation::ButtonState>,
    pub pinned: Vec<Pinned>,
    pub surface: StripSurface,
    /// True when the strip caps the empty-space Landing card (as opposed to
    /// Settings/Extensions), so its fill matches `Theme::landing_plate` with no
    /// horizontal seam and without double-stacking opacity over the underlay.
    pub is_landing: bool,
    /// How far a Peek has receded the window, 0..1.
    pub recede: f32,
    pub site_menu_open: bool,
    pub copied_ago: Option<f64>,
    pub notice: Option<(String, f64)>,
    /// What the active tab is capturing.
    pub capture: Capture,
    /// Active tab audio state (`Some(Audio::Playing)` or `Some(Audio::Muted)`),
    /// exposing a direct browser mute/unmute button right in the top bar.
    pub audio: Option<Audio>,
    /// The page plays in WebKit: the bar says so, and the chip opens the menu
    /// that switches it back.
    pub webkit: bool,
    /// The page's own background / theme color (`WindowState::url_bar_color`),
    /// tinting the strip cap and choosing dark vs light strip controls.
    pub page_color: Option<crate::ui_types::Hsla>,
    /// The tab this bar currently represents, so color transitions animate
    /// smoothly on same-tab navigation/changes but cut immediately on tab switch.
    pub active_tab: Option<crate::state::TabKey>,
    /// The split button, while a page shows.
    pub split: Option<SplitButton>,
    /// A split's cards: this bar is the shown pane's, over its own
    /// card; the other pane wears a quieter bar of its own.
    pub panes: Option<PaneBars>,
}

/// A split's bars: each card's edges, the shown one, and what the
/// other pane's bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaneBars {
    /// The shown pane (0 leading): the full bar and the ring are its.
    pub active: usize,
    /// The shown tab: its bar's close button closes it.
    pub active_target: crate::state::TabKey,
    /// Each card's left and right edges.
    pub spans: Vec<(f32, f32)>,
    /// Each card's strip top: both the island's top side by side; stacked,
    /// the lower card's bar stands under the gap below the upper page.
    pub tops: Vec<f32>,
    /// Each card's bottom edge (its page's): the ring runs to it.
    pub bottoms: Vec<f32>,
    pub inactive: Vec<(usize, InactiveBar)>,
}

/// The other pane's bar: its own tab's history, address and colour. Never
/// dimmed; quieter only in what it offers (reload and the split button
/// show on hover).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InactiveBar {
    pub target: crate::state::TabKey,
    pub title: String,
    pub back: bool,
    pub forward: bool,
    pub loading: bool,
    pub shown: String,
    pub address: String,
    pub marker: Option<KitMarker>,
    pub page_color: Option<crate::ui_types::Hsla>,
    pub audio: Option<Audio>,
}

/// The other pane's bar's hover group (never the drag probe's
/// [`probe_keys::TOP_BAR`]).
pub(crate) const INACTIVE_BAR: &str = "pane-bar-inactive";
/// The shown pane's close button, last in its bar.
pub(crate) const PANE_CLOSE: &str = "pane-close";
/// The ring around the shown pane's card.
pub(crate) const PANE_RING: &str = "pane-ring";
/// Each card's own ring, by place (leading first): fixed to its card, it
/// fades in as the card is shown and out as it stops being so.
const PANE_RINGS: [&str; 4] = ["pane-ring-0", "pane-ring-1", "pane-ring-2", "pane-ring-3"];

/// A pane's bar's key: its tab's, never its role's. A pane shown in turn
/// keeps its bar where it is (only what the bar offers changes), so no
/// control of it springs across the gap from the other card.
fn pane_bar_key(target: &crate::state::TabKey) -> String {
    format!("pane-bar-{}", target.uuid())
}
/// The ring's width, outside the card.
const RING: f32 = 1.5;

impl PaneBars {
    fn of(state: &WindowState, top: f32) -> Option<Self> {
        let panes = state.split_panes()?;
        let facts = state.shown_pane_facts();
        facts.split_ratio?;
        let active_target = state.active_tab_id.clone()?;
        let active = panes.iter().position(|tab| tab.key == active_target)?;
        let rects = facts.rects(state.page_rect());
        let rects = &rects[..panes.len()];
        let inactive = panes
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != active)
            .map(|(i, other)| {
                let page =
                    super::page_identity::project_page_identity(&other.url, other.security_level);
                (
                    i,
                    InactiveBar {
                        target: other.key.clone(),
                        title: other.title.clone(),
                        back: other.can_go_back,
                        forward: other.can_go_forward,
                        loading: other.is_loading,
                        shown: if page.label.is_empty() {
                            super::page_identity::ADDRESS_PLACEHOLDER.to_string()
                        } else {
                            page.label
                        },
                        address: other.url.clone(),
                        marker: page.marker.map(kit_marker),
                        page_color: other.url_bar_color,
                        audio: if other.is_muted {
                            Some(Audio::Muted)
                        } else if other.is_audible {
                            Some(Audio::Playing)
                        } else {
                            None
                        },
                    },
                )
            })
            .collect();
        Some(Self {
            active,
            active_target,
            spans: rects
                .iter()
                .map(|&(x, _, w, _)| (x as f32, (x + w) as f32))
                .collect(),
            tops: rects
                .iter()
                .enumerate()
                .map(|(i, rect)| {
                    if facts.stacked && i > 0 {
                        rect.1 as f32 - crate::state::TOP_BAR_HEIGHT
                    } else {
                        top
                    }
                })
                .collect(),
            bottoms: rects.iter().map(|&(_, y, _, h)| (y + h) as f32).collect(),
            inactive,
        })
    }
}

/// The split button's key: the drag zones are cut around it.
pub(crate) const SPLIT_BUTTON: &str = "split-button";

/// What the top bar's split button does for the shown tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitButton {
    /// A single tab: "Split with…" opens; disabled with no tab to pair with.
    Add { enabled: bool },
    /// A pane of a split: the split's own menu opens, the host's
    /// native one for that pane's tab.
    Menu,
}

impl SplitButton {
    fn of(state: &WindowState) -> Self {
        if state.split_shown().is_some() {
            Self::Menu
        } else {
            Self::Add {
                enabled: state.can_add_split(),
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Add { .. } => "Split View",
            Self::Menu => "Split View Options",
        }
    }
}

/// What a split button press asks: "Split with…", or the pane's split menu.
fn split_press(
    host: &Rc<Host>,
    split: SplitButton,
    target: Option<crate::state::TabKey>,
) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| match (split, &target) {
        (SplitButton::Add { .. }, _) => host.request(RootRequest::Command(Command::AddSplitView)),
        (SplitButton::Menu, Some(target)) => host.emit(HostEvent::TabContextRequested {
            target: target.clone(),
        }),
        (SplitButton::Menu, None) => {}
    }
}

/// One pinned extension action as the bar shows it.
#[derive(Clone, Debug)]
pub(crate) struct Pinned {
    pub id: String,
    pub title: String,
    pub badge: String,
    pub icon: Option<Png>,
}

impl Pinned {
    /// Both URL bar placements use the displayed profile's action and menu.
    pub(super) fn button(&self, host: &Rc<Host>) -> secant_kit::chrome::PinnedAction {
        let run = {
            let (host, id) = (host.clone(), self.id.clone());
            move |_: &mut Act, right: f32| {
                host.request(RootRequest::RunExtensionAction {
                    id: id.clone(),
                    right,
                })
            }
        };
        let title = if self.title.is_empty() {
            "Extension"
        } else {
            &self.title
        };
        let mut button = pinned_action(title, run)
            .badge(self.badge.clone())
            .on_context_menu(emit(
                host,
                HostEvent::ExtensionContextRequested {
                    id: self.id.clone(),
                },
            ));
        if let Some(bitmap) = self.icon.as_ref().and_then(super::secant_favicons::bitmap) {
            button = button.icon(&bitmap);
        }
        button
    }
}

impl PartialEq for Pinned {
    fn eq(&self, other: &Self) -> bool {
        let icon = match (&self.icon, &other.icon) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        icon && self.id == other.id && self.title == other.title && self.badge == other.badge
    }
}

impl TopBarModel {
    pub(crate) fn capture(state: &WindowState, facts: &RootFacts) -> Self {
        let bar = project_top_bar(state, facts.draft_open, TopBarSource::Window);
        let sidebar_width: f32 = state.effective_sidebar_width().into();
        let (left, top, mut right, _) = crate::state::island_edges(
            state.width as f32,
            state.height as f32,
            sidebar_width,
            state.peek_recede,
        );
        if state.peek_recede == 0.0
            && let Some((shown_w, gap, _)) = state.extension_side_panel_metrics()
        {
            right = (right - (shown_w + gap) as f32).max(left);
        }
        // A split shown with no Peek receding the island: each pane wears its
        // own bar, this one over the shown pane's card.
        let panes = (bar.page_shown
            && !facts.draft_open
            && state.peek_recede == 0.0
            && !state.fullscreen_hides_chrome())
        .then(|| PaneBars::of(state, top))
        .flatten();
        let (left, right) = panes
            .as_ref()
            .map_or((left, right), |panes| panes.spans[panes.active]);
        Self {
            left,
            top,
            right,
            back: bar.can_go_back,
            forward: bar.can_go_forward,
            loading: bar.active_is_loading,
            reload_pulse: state.displayed_reload_generation,
            page_shown: bar.page_shown,
            reload_enabled: bar.reload_enabled,
            url_interactive: bar.url_interactive,
            page_actions_visible: bar.page_actions_visible,
            sidebar_collapsed: bar.sidebar_collapsed,
            marker: bar.page.marker.map(kit_marker),
            marker_interactive: bar.marker_interactive,
            zoom: bar.zoom,
            translation: state.translation_button(false).filter(|_| bar.page_shown),
            pinned: bar
                .pinned_actions
                .into_iter()
                .map(|action| Pinned {
                    id: action.id,
                    title: action.title,
                    badge: action.badge,
                    icon: action.icon_png,
                })
                .collect(),
            // The window's bar's surface: a draft, an empty space, or Tangent's
            // translucent Settings tab wears the frame glass.
            surface: if facts.draft_open {
                StripSurface::Draft
            } else if state.empty_state || crate::state::is_secant_native_page_url(&bar.address) {
                StripSurface::Landing
            } else {
                StripSurface::Page
            },
            is_landing: !facts.draft_open && state.empty_state,
            recede: state.peek_recede,
            shown: if bar.page.label.is_empty() {
                super::page_identity::ADDRESS_PLACEHOLDER.to_string()
            } else {
                bar.page.label
            },
            address: bar.address,
            site_menu_open: facts.site_menu_open,
            copied_ago: facts.copied_ago.filter(|ago| *ago < COPIED_FOR),
            notice: facts.notice.clone(),
            capture: state
                .active_tab_id
                .as_ref()
                .and_then(|key| state.tabs.iter().find(|tab| &tab.key == key))
                .map_or_else(Capture::default, |tab| Capture::new(tab.capture_flags)),
            audio: state
                .active_tab_id
                .as_ref()
                .and_then(|key| state.tabs.iter().find(|tab| &tab.key == key))
                .and_then(|tab| {
                    if tab.is_muted {
                        Some(Audio::Muted)
                    } else if tab.is_audible {
                        Some(Audio::Playing)
                    } else {
                        None
                    }
                }),
            webkit: state.page_engine == crate::state::PageEngine::WebKit
                && bar.page_shown
                && bar.page_actions_visible,
            page_color: state.url_bar_color,
            active_tab: state.active_tab_id.clone(),
            split: (bar.page_shown && bar.page_actions_visible && !facts.draft_open)
                .then(|| SplitButton::of(state)),
            panes,
        }
    }

    /// Active bar's `(right, strip_top)` in window points — the active pane's
    /// card right edge and bar top in a split, or the island's otherwise.
    pub(crate) fn active_anchor(&self) -> (f32, f32) {
        let strip_top = self
            .panes
            .as_ref()
            .map_or(self.top, |panes| panes.tops[panes.active]);
        (self.right, strip_top)
    }
}

/// The quiet chip naming a WebKit page's engine; a press opens the site menu.
fn webkit_chip(host: &Rc<Host>) -> El {
    row()
        .key("webkit-chip")
        .height(24.0)
        .padding_xy(8.0, 0.0)
        .radius(12.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .hairline(Ink::Faint)
        .border_place(BorderPlace::Inside)
        .role(Role::Button)
        .label("Playing with WebKit. Open the site menu.")
        .on_press(ask(host, RootRequest::ToggleSiteMenu))
        .child(text("WebKit").font_size(11.0).weight(500.0).ink(Ink::Quiet))
}

/// One nav verb.
fn nav(host: &Rc<Host>, verb: NavVerb) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| {
        if let Some(event) = nav_event(TopBarSource::Window, None, verb) {
            host.emit(event);
        }
    }
}

fn ask(host: &Rc<Host>, request: RootRequest) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(request.clone())
}

fn emit(host: &Rc<Host>, event: HostEvent) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.emit(event.clone())
}

pub(super) fn kit_marker(marker: SiteMarker) -> KitMarker {
    match marker {
        SiteMarker::Secure => KitMarker::Secure,
        SiteMarker::File => KitMarker::File,
        SiteMarker::NotSecure => KitMarker::NotSecure,
        SiteMarker::Dangerous => KitMarker::Dangerous,
    }
}

/// The theme and Oklab lightness a page-colored strip paints against: dark
/// ink on light pages, light ink on dark pages (matching `Theme::strip_ink`).
fn page_strip_theme(color: crate::ui_types::Hsla) -> (secant::theme::Theme, f32) {
    let tone = crate::oklch::Oklch::from_hsla(color.alpha(1.0));
    let light_lc = crate::oklch::worst_case_lc(tone.l, 1.0, crate::oklch::l_of_srgb_grey(0.95));
    let dark_lc = crate::oklch::worst_case_lc(tone.l, 1.0, crate::oklch::l_of_srgb_grey(0.10));
    let appearance = if dark_lc >= light_lc {
        Appearance::Light
    } else {
        Appearance::Dark
    };
    let seed = Seed::project(secant::color::Oklch {
        l: tone.l,
        c: tone.c,
        h_deg: tone.h_deg,
    });
    (
        secant::theme::Theme::resolve(ThemeSpec { seed, appearance }),
        tone.l,
    )
}

/// How long a same-tab URL bar color transition takes (seconds).
const STRIP_COLOR_DURATION: f64 = 0.24;

#[derive(Clone, Debug, Default)]
struct StripColorAnim {
    tab: Option<crate::state::TabKey>,
    from: Option<crate::ui_types::Hsla>,
    target: Option<crate::ui_types::Hsla>,
    current: Option<crate::ui_types::Hsla>,
    started_at: f64,
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn lerp_hsla_srgb(
    a: crate::ui_types::Hsla,
    b: crate::ui_types::Hsla,
    t: f32,
) -> crate::ui_types::Hsla {
    let t = t.clamp(0.0, 1.0);
    let ra = crate::ui_types::Rgba::from(a.alpha(1.0));
    let rb = crate::ui_types::Rgba::from(b.alpha(1.0));
    crate::ui_types::Hsla::from(crate::ui_types::Rgba {
        r: ra.r + (rb.r - ra.r) * t,
        g: ra.g + (rb.g - ra.g) * t,
        b: ra.b + (rb.b - ra.b) * t,
        a: 1.0,
    })
}

/// Resolve the displayed page strip color for `tab`:
/// - Switching to a different tab cuts immediately with zero animation.
/// - On the same tab, a transient `None` never flashes to default/black; the
///   previous color holds until the new page's color arrives.
/// - On the same tab, a real color change smoothly animates directly from the
///   previous color to the new page color (clock-anchored so idle wakeups never
///   snap on frame 1).
fn resolve_strip_color(
    cx: &mut Cx,
    key: &'static str,
    surface: StripSurface,
    tab: Option<&crate::state::TabKey>,
    incoming: Option<crate::ui_types::Hsla>,
) -> Option<crate::ui_types::Hsla> {
    let now = cx.now();
    let still = cx.reduced_motion() || cx.instant();
    let cell: Rc<RefCell<StripColorAnim>> = cx
        .state(key, || Rc::new(RefCell::new(StripColorAnim::default())))
        .get(cx);
    let mut anim = cell.borrow_mut();

    if surface != StripSurface::Page {
        *anim = StripColorAnim::default();
        return None;
    }

    let incoming = incoming.map(|c| c.alpha(1.0));
    let tab_owned = tab.cloned();
    let same_tab = tab_owned.is_some() && anim.tab == tab_owned;

    if !same_tab {
        // Different tab (or first tab shown): instant cut, no animation.
        *anim = StripColorAnim {
            tab: tab_owned,
            from: incoming,
            target: incoming,
            current: incoming,
            started_at: now,
        };
        return incoming;
    }

    // Same tab: never flash to black/default when incoming transiently drops to None.
    let effective = match incoming {
        Some(color) => Some(color),
        None if anim.target.is_some() => anim.target,
        None => None,
    };

    if effective != anim.target {
        if still || anim.current.is_none() || effective.is_none() {
            anim.from = effective;
            anim.target = effective;
            anim.current = effective;
            anim.started_at = now;
        } else {
            anim.from = anim.current;
            anim.target = effective;
            anim.started_at = now;
        }
    }

    if let (Some(from), Some(target)) = (anim.from, anim.target)
        && from != target
        && !still
    {
        let t = ((now - anim.started_at) / STRIP_COLOR_DURATION).clamp(0.0, 1.0) as f32;
        let shown = lerp_hsla_srgb(from, target, ease_out_cubic(t));
        anim.current = Some(shown);
        if t >= 1.0 {
            anim.from = Some(target);
            anim.current = Some(target);
        } else {
            cx.animate_while(true);
        }
        anim.current
    } else {
        anim.current = anim.target;
        anim.current
    }
}

/// Responsive chrome budget for a top bar of `width` points.
///
/// As a split pane or window narrows, lower-priority controls yield before the
/// address pill is crushed or essential controls (`Site settings`, `Close Tab`)
/// ever clip or overflow the card:
/// 1. Pinned extensions yield first (every extension remains one click away in
///    Site settings).
/// 2. The inline Copy-link button inside the URL pill yields next (still ⇧⌘C
///    and Site settings).
/// 3. The zoom chip yields if still ultra-narrow (still ⌘0 and Site settings).
/// 4. The Split button yields only on extreme widths so Back/Forward/Reload,
///    Site settings, and Close Tab (`×`) always fit cleanly inside the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BarBudget {
    max_pinned: usize,
    show_copy: bool,
    show_zoom: bool,
    show_split: bool,
}

fn bar_budget(model: &TopBarModel, has_capture_pill: bool) -> BarBudget {
    const BTN: f32 = 28.0;
    const BTN_GAP: f32 = 2.0;
    const BTN_STEP: f32 = BTN + BTN_GAP;
    const ZOOM_W: f32 = 44.0;
    const WEBKIT_W: f32 = 54.0;
    const CAPTURE_W: f32 = 32.0;
    const OVERHEAD: f32 = 24.0; // 2 * TOOLBAR_PAD(8) + 2 * TOOLBAR_GAP(4)
    const MIN_ADDRESS_WITH_PINNED: f32 = 120.0;
    const MIN_ADDRESS_WITH_COPY: f32 = 104.0;
    const MIN_ADDRESS_FLOOR: f32 = 52.0;

    let width = (model.right - model.left).max(0.0);
    let start_count = 2usize + usize::from(model.sidebar_collapsed) + usize::from(model.page_shown);
    let start_w = if start_count > 0 {
        start_count as f32 * BTN_STEP - BTN_GAP
    } else {
        0.0
    };

    let has_zoom = model.page_actions_visible && model.zoom != 100;
    let has_site = model.page_actions_visible && model.page_shown;
    let has_audio = model.page_shown && model.audio.is_some() && model.active_tab.is_some();
    let has_split = model.split.is_some();
    let has_close = model.panes.is_some();

    let cluster_width = |pinned: usize, show_zoom: bool, show_split: bool| -> f32 {
        let mut total = 0.0;
        let mut count = 0usize;
        let mut add = |w: f32| {
            if count > 0 {
                total += BTN_GAP;
            }
            total += w;
            count += 1;
        };
        if has_zoom && show_zoom {
            add(ZOOM_W);
        }
        for _ in 0..pinned {
            add(BTN);
        }
        if has_site {
            add(BTN);
        }
        if model.translation.is_some() {
            add(BTN);
        }
        if model.webkit {
            add(WEBKIT_W);
        }
        if has_audio {
            add(BTN);
        }
        if has_capture_pill {
            add(CAPTURE_W);
        }
        if has_split && show_split {
            add(BTN);
        }
        if has_close {
            add(BTN);
        }
        total
    };

    let mut show_zoom = has_zoom;
    let mut show_split = has_split;

    // 1. Fit as many pinned extensions as leave comfortable room for the address.
    let mut max_pinned = 0usize;
    if model.page_actions_visible {
        for candidate in 1..=model.pinned.len() {
            let needed = OVERHEAD
                + start_w
                + cluster_width(candidate, show_zoom, show_split)
                + MIN_ADDRESS_WITH_PINNED;
            if needed <= width + 0.5 {
                max_pinned = candidate;
            } else {
                break;
            }
        }
    }

    // 2. If even with 0 pinned extensions the bar is ultra-cramped, drop zoom
    //    then Split so Close (`×`) and Site settings never clip or overflow.
    if max_pinned == 0
        && show_zoom
        && OVERHEAD + start_w + cluster_width(0, true, show_split) + MIN_ADDRESS_FLOOR > width + 0.5
    {
        show_zoom = false;
    }
    if max_pinned == 0
        && show_split
        && OVERHEAD + start_w + cluster_width(0, show_zoom, true) + MIN_ADDRESS_FLOOR > width + 0.5
    {
        show_split = false;
    }

    // 3. Drop the inline Copy-link button inside the URL pill when the remaining
    //    address space is tight so the hostname stays readable.
    let address_room =
        width - OVERHEAD - start_w - cluster_width(max_pinned, show_zoom, show_split);
    let show_copy = address_room >= MIN_ADDRESS_WITH_COPY - 0.5;

    BarBudget {
        max_pinned,
        show_copy,
        show_zoom,
        show_split,
    }
}

pub(crate) const TRANSLATION_BUTTON: &str = "page-translation";

pub(super) fn translation_button(
    cx: &mut Cx,
    host: &Rc<Host>,
    status: &super::translation::ButtonState,
    compact: bool,
) -> El {
    use super::secant_about::{Mark, mark};
    use secant::motion;
    let host = host.clone();
    let receipt = status.receipt.clone();
    let label = if status.working {
        "Translation in progress"
    } else if status.failed {
        "Translation failed • Try again"
    } else if receipt.is_some() {
        "Page translated • Change language or show original"
    } else {
        "Translate page"
    };
    let button = toolbar_button(cx, Glyph::Translate, label)
        .key(TRANSLATION_BUTTON)
        .active(true)
        .compact(compact)
        .on_press(move |_| {
            host.request(RootRequest::Translation(
                super::translation::Action::Toggle(receipt.clone()),
            ));
        });
    // The check belongs to the renderer receipt, never the last progress event.
    let until = status
        .completed_at
        .map(|at| at + 1.15)
        .filter(|end| *end > cx.now());
    cx.rebuild_at("translation-check", until);
    let badge = if status.working {
        Some(secant_kit::chrome::loader(12.).key("translation-busy"))
    } else if status.failed {
        Some(text("!").font_size(11.).weight(700.).ink(Ink::Primary))
    } else if until.is_some() {
        Some(
            mark(Mark::Check, 12., Ink::Accent)
                .key("translation-check")
                .enter(|s| s.scale(0.45).opacity(0.))
                .animate_look(motion::BOUNCY),
        )
    } else {
        None
    };
    El::from(button).children(badge.map(|symbol| {
        row()
            .key("translation-status")
            .size(14., 14.)
            .right(-1.)
            .bottom(-1.)
            .radius(7.)
            .fill(Paint::Raw(cx.theme().surface, 1.))
            .pass_through()
            .align(Align::Center)
            .justify(Justify::Center)
            .exit(|s| s.opacity(0.))
            .animate_look(motion::SNAPPY)
            .child(symbol)
    }))
}

/// The bar for `model`, its presses acting through `host`: the gutter and
/// the strip across the island's top, over the page's own fill.
pub(crate) fn element(cx: &mut Cx, model: &TopBarModel, host: &Rc<Host>) -> El {
    let resolved_color = resolve_strip_color(
        cx,
        "top-bar-strip-color",
        model.surface,
        model.active_tab.as_ref(),
        model.page_color,
    );
    let page_strip = resolved_color.map(|opaque| {
        let (theme, l) = page_strip_theme(opaque);
        (opaque, theme, l)
    });
    let capture_pill = if model.page_shown {
        match &page_strip {
            Some((_, strip_theme, _)) => {
                let mut pill = None;
                let _ = cx.themed(strip_theme, |cx| {
                    pill = capture::top_bar_pill(cx, model.capture);
                    el()
                });
                pill
            }
            None => capture::top_bar_pill(cx, model.capture),
        }
    } else {
        None
    };
    let budget = bar_budget(model, capture_pill.is_some());
    let mut bar = top_bar(cx).loading(model.loading);
    if let Some((_, ref strip_theme, strip_l)) = page_strip {
        bar = bar.strip_theme(strip_theme, strip_l);
    }
    let with_strip_theme = |cx: &mut Cx, build: &dyn Fn(&mut Cx) -> El| -> El {
        match &page_strip {
            Some((_, strip_theme, _)) => cx.themed(strip_theme, build),
            None => build(cx),
        }
    };
    if model.sidebar_collapsed {
        let toggle = with_strip_theme(cx, &|cx| {
            El::from(
                toolbar_button(cx, Glyph::Sidebar, "Show sidebar")
                    .shortcut(&["⌘", "S"])
                    .on_press(ask(host, RootRequest::Command(Command::ToggleSidebar))),
            )
            .key(probe_keys::NAV_CLUSTER)
        });
        bar = bar.leading(toggle);
    }
    if model.back {
        bar = bar.on_back(nav(host, NavVerb::Back));
        if let Some(target) = model.active_tab.clone().filter(|_| !model.webkit) {
            bar = bar.on_back_hold(super::secant_back_history::hold(
                host,
                target,
                false,
                cx.theme().dark,
            ));
        }
    }
    if model.forward {
        bar = bar.on_forward(nav(host, NavVerb::Forward));
        if let Some(target) = model.active_tab.clone().filter(|_| !model.webkit) {
            bar = bar.on_forward_hold(super::secant_back_history::hold(
                host,
                target,
                true,
                cx.theme().dark,
            ));
        }
    }
    bar = bar.surface(model.surface).recede(model.recede);
    if let Some((text, ago)) = &model.notice {
        bar = bar.notice(text.clone(), Some(cx.now() - ago));
    }
    if model.page_shown && model.reload_enabled {
        bar = bar
            .reload_pulse(model.reload_pulse)
            .on_reload(nav(host, NavVerb::Reload))
            .on_stop(nav(host, NavVerb::Stop));
    }
    if model.page_shown {
        let pill = with_strip_theme(cx, &|cx| {
            let at = model.copied_ago.map(|ago| cx.now() - ago);
            let mut pill = url_pill(cx, model.shown.clone())
                .marker(model.marker)
                .copied(cx, at);
            if model.marker_interactive {
                let host = host.clone();
                pill = pill
                    .on_page_info(move |_, _| host.request(RootRequest::ToggleSiteMenuFromLock));
            }
            if model.url_interactive {
                pill = pill.on_press(ask(host, RootRequest::OpenPalette));
            }
            if budget.show_copy && !model.address.is_empty() {
                pill = pill.on_copy(ask(host, RootRequest::Command(Command::CopyCurrentUrl)));
            }
            // The pill shows the short label; VoiceOver reads the whole URL.
            let pill = El::from(pill);
            let pill = if model.address.is_empty() {
                pill
            } else {
                pill.value(model.address.clone())
            };
            pill.key(probe_keys::URL_PILL)
        });
        bar = bar.address(pill);
    }
    if model.page_actions_visible {
        if budget.show_zoom && model.zoom != 100 {
            bar = bar.zoom(model.zoom, emit(host, HostEvent::ZoomReset));
        }
        for action in model.pinned.iter().take(budget.max_pinned) {
            bar = bar.pinned(action.button(host));
        }
        if model.page_shown {
            bar = bar.site_settings(model.site_menu_open, ask(host, RootRequest::ToggleSiteMenu));
        }
    }
    if let Some(receipt) = &model.translation {
        bar = bar.trailing(with_strip_theme(cx, &|cx| {
            translation_button(cx, host, receipt, false)
        }));
    }
    if model.webkit {
        bar = bar.trailing(with_strip_theme(cx, &|_| webkit_chip(host)));
    }
    // Browser-level audio control: whenever the active tab is playing audio or
    // muted, expose a direct Mute/Unmute button in the top bar (works even when
    // the sidebar is hidden or the tab is a saved/favorite tab).
    if model.page_shown
        && let (Some(audio), Some(target)) = (model.audio, model.active_tab.clone())
    {
        let muted = audio == Audio::Muted;
        let glyph = if muted {
            Glyph::SpeakerMuted
        } else {
            Glyph::Speaker
        };
        let label = if muted { "Unmute tab" } else { "Mute tab" };
        let mute_btn = with_strip_theme(cx, &|cx| {
            El::from(
                toolbar_button(cx, glyph, label)
                    .active(muted)
                    .focus_stop(false)
                    .on_press(emit(
                        host,
                        HostEvent::TabMuteToggled {
                            target: target.clone(),
                        },
                    )),
            )
            .key("top-bar-audio")
        });
        bar = bar.trailing(mute_btn);
    }
    // Whatever else the bar hides, a page that is capturing says so.
    if let Some(pill) = capture_pill {
        bar = bar.trailing(pill);
    }
    // After the page's own chips.
    let active_target = model
        .panes
        .as_ref()
        .map(|panes| panes.active_target.clone());
    if budget.show_split
        && let Some(split) = model.split
    {
        let button = with_strip_theme(cx, &|cx| {
            let enabled = !matches!(split, SplitButton::Add { enabled: false });
            El::from(
                toolbar_button(cx, Glyph::Split, split.label())
                    .active(split == SplitButton::Menu)
                    .enabled(enabled)
                    // Out of the Tab walk: ⌃⇧= and ⌃⇧− and the palette's
                    // split commands are the keyboard's way.
                    .focus_stop(false)
                    .on_press(split_press(host, split, active_target.clone())),
            )
            .key(SPLIT_BUTTON)
        });
        bar = bar.trailing(button);
    }
    // A split pane's bar closes its own tab.
    if let Some(target) = &active_target {
        let close = with_strip_theme(cx, &|cx| {
            El::from(
                toolbar_button(cx, Glyph::Close, "Close Tab")
                    .focus_stop(false)
                    .on_press(emit(
                        host,
                        HostEvent::TabClosed {
                            target: target.clone(),
                        },
                    )),
            )
            .key(PANE_CLOSE)
        });
        bar = bar.trailing(close);
    }
    // A stacked split's lower card wears its bar under the gap: the whole
    // bar shifts down, and its gutter (the divider's row) takes no input.
    let shift = model
        .panes
        .as_ref()
        .map_or(0.0, |panes| panes.tops[panes.active] - model.top);
    let bar = if shift > 0.0 { bar.inert_gutter() } else { bar };
    let bar = bar.motion(cx);
    let width = model.right - model.left;
    let r = CARD_RADIUS;
    // The strip is the page card's cap: the page's own opaque fill (an
    // empty space's is the frame's lightened plate; a draft has none), its
    // top corners rounded like the island's, riding a Peek's recede as the
    // bar's row does.
    let cap_fill = match model.surface {
        StripSurface::Landing if model.is_landing => {
            Some(Paint::white(if cx.theme().dark { 0.05 } else { 0.10 }))
        }
        StripSurface::Landing => Some(page_plate(cx)),
        StripSurface::Page => Some(match &page_strip {
            Some((color, _, _)) => super::secant_host::paint(*color),
            None => page_fill(cx),
        }),
        StripSurface::Draft => None,
    };
    let cap = cap_fill.map(|fill| {
        // `model.top` is already the receded island's top from `island_edges`
        // (`EDGE_PADDING + PEEK_RECEDE_INSET * recede`), matching `peek_strip_scrim`.
        el().left(model.left)
            .top(model.top + shift)
            .size(width, TOOLBAR_HEIGHT)
            .radii([r, r, 0.0, 0.0])
            .squircle()
            .fill(fill)
            .decorative()
            .pass_through()
    });
    let shown = El::from(bar)
        .key(probe_keys::TOP_BAR)
        .left(model.left)
        .top(shift)
        .width(width);
    let Some(panes) = &model.panes else {
        return stack()
            .fill_width()
            .fill_height()
            .children(cap)
            .child(shown);
    };
    // A split: each card's bar under its own tab's key, in card order, so a
    // pane shown in turn keeps its bar's place; then each card's ring.
    let mut bars: Vec<Option<El>> = (0..panes.spans.len()).map(|_| None).collect();
    bars[panes.active] = Some(
        stack()
            .key(pane_bar_key(&panes.active_target))
            .inset(0.0)
            .children(cap)
            .child(shown),
    );
    for (index, bar) in &panes.inactive {
        let key = pane_bar_key(&bar.target);
        bars[*index] = Some(
            cx.scope(key.clone(), |cx| {
                inactive_bar(
                    cx,
                    bar,
                    panes.spans[*index],
                    panes.tops[*index],
                    model.top,
                    host,
                )
            })
            .key(key),
        );
    }
    let rings = (0..panes.spans.len())
        .map(|i| ring(cx, panes, i))
        .collect::<Vec<_>>();
    stack()
        .fill_width()
        .fill_height()
        .children(bars.into_iter().flatten())
        .children(rings)
}

/// The other pane's bar over its own card: back, forward, reload, its quiet
/// address, and close; the split menu shows on hover. Its navigation names
/// its own tab, so the shown pane never moves.
fn inactive_bar(
    cx: &mut Cx,
    model: &InactiveBar,
    (left, right): (f32, f32),
    strip_top: f32,
    top: f32,
    host: &Rc<Host>,
) -> El {
    // Stacked, the other card may be the lower one: its bar stands at its
    // own strip top and its gutter (the divider's row) takes no input.
    let lower = strip_top > top;
    let resolved_color = resolve_strip_color(
        cx,
        "inactive-bar-strip-color",
        StripSurface::Page,
        Some(&model.target),
        model.page_color,
    );
    let page_strip = resolved_color.map(|opaque| {
        let (theme, l) = page_strip_theme(opaque);
        (opaque, theme, l)
    });
    let with_strip_theme = |cx: &mut Cx, build: &dyn Fn(&mut Cx) -> El| -> El {
        match &page_strip {
            Some((_, strip_theme, _)) => cx.themed(strip_theme, build),
            None => build(cx),
        }
    };
    let pane_nav = |verb: NavVerb| {
        let (host, target) = (host.clone(), model.target.clone());
        move |_: &mut Act| host.emit(super::top_bar::pane_nav_event(Some(target.clone()), verb))
    };
    let mut bar = top_bar(cx).loading(model.loading);
    if lower {
        bar = bar.inert_gutter();
    }
    if let Some((_, ref strip_theme, strip_l)) = page_strip {
        bar = bar.strip_theme(strip_theme, strip_l);
    }
    if model.back {
        bar = bar
            .on_back(pane_nav(NavVerb::Back))
            .on_back_hold(super::secant_back_history::hold(
                host,
                model.target.clone(),
                false,
                cx.theme().dark,
            ));
    }
    if model.forward {
        bar = bar.on_forward(pane_nav(NavVerb::Forward)).on_forward_hold(
            super::secant_back_history::hold(host, model.target.clone(), true, cx.theme().dark),
        );
    }
    // Reload (Stop while it loads) where the shown bar has it: one button,
    // live, never a dead one beside a second on hover.
    bar = bar
        .on_reload(pane_nav(NavVerb::Reload))
        .on_stop(pane_nav(NavVerb::Stop));
    let pill = with_strip_theme(cx, &|cx| {
        // A press on the quiet address makes this pane the shown one.
        let pill = url_pill(cx, model.shown.clone())
            .marker(model.marker)
            .on_press(emit(
                host,
                HostEvent::TabSelected {
                    target: model.target.clone(),
                },
            ));
        let pill = El::from(pill);
        if model.address.is_empty() {
            pill
        } else {
            pill.value(model.address.clone())
        }
    });
    bar = bar.address(pill);
    // The split menu, revealed while the pointer is on this bar.
    let reveal = |el: El| {
        el.opacity(0.0)
            .group_hover(INACTIVE_BAR, |s| s.opacity(1.0))
            .animate_look(secant::motion::SNAPPY)
    };
    let split = with_strip_theme(cx, &|cx| {
        reveal(
            El::from(
                toolbar_button(
                    cx,
                    Glyph::Split,
                    format!("{} for {}", SplitButton::Menu.label(), model.title),
                )
                .focus_stop(false)
                .on_press(split_press(
                    host,
                    SplitButton::Menu,
                    Some(model.target.clone()),
                )),
            )
            .key("pane-split"),
        )
    });
    let close = with_strip_theme(cx, &|cx| {
        El::from(
            toolbar_button(cx, Glyph::Close, format!("Close {}", model.title))
                .focus_stop(false)
                .on_press(emit(
                    host,
                    HostEvent::TabClosed {
                        target: model.target.clone(),
                    },
                )),
        )
        .key("pane-close")
    });
    if let Some(audio) = model.audio {
        let muted = audio == Audio::Muted;
        let glyph = if muted {
            Glyph::SpeakerMuted
        } else {
            Glyph::Speaker
        };
        let label = if muted {
            format!("Unmute {}", model.title)
        } else {
            format!("Mute {}", model.title)
        };
        let mute_btn = with_strip_theme(cx, &|cx| {
            El::from(
                toolbar_button(cx, glyph, label.clone())
                    .active(muted)
                    .focus_stop(false)
                    .on_press(emit(
                        host,
                        HostEvent::TabMuteToggled {
                            target: model.target.clone(),
                        },
                    )),
            )
            .key("pane-audio")
        });
        bar = bar.trailing(mute_btn);
    }
    let width = right - left;
    if width >= 220.0 {
        bar = bar.trailing(split);
    }
    bar = bar.trailing(close);
    let bar = bar.motion(cx);
    let r = CARD_RADIUS;
    let fill = match &page_strip {
        Some((color, _, _)) => super::secant_host::paint(*color),
        None => page_fill(cx),
    };
    // The bar's own box (the gutter and the strip over this card) is its
    // hover group: the split menu shows while the pointer is on it.
    if lower {
        // Only the strip is this bar's box: the gutter above it hangs out
        // over the divider's row, drawn but never hit.
        let cap = el()
            .left(0.0)
            .top(0.0)
            .size(width, TOOLBAR_HEIGHT)
            .radii([r, r, 0.0, 0.0])
            .squircle()
            .fill(fill)
            .decorative()
            .pass_through();
        return stack()
            .key(INACTIVE_BAR)
            .group(INACTIVE_BAR)
            .left(left)
            .top(strip_top)
            .size(width, TOOLBAR_HEIGHT)
            .child(cap)
            .child(El::from(bar).left(0.0).top(-top).width(width));
    }
    let cap = el()
        .left(0.0)
        .top(top)
        .size(width, TOOLBAR_HEIGHT)
        .radii([r, r, 0.0, 0.0])
        .squircle()
        .fill(fill)
        .decorative()
        .pass_through();
    stack()
        .key(INACTIVE_BAR)
        .group(INACTIVE_BAR)
        .left(left)
        .top(0.0)
        .size(width, top + TOOLBAR_HEIGHT)
        .child(cap)
        .child(El::from(bar).left(0.0).top(0.0).width(width))
}

/// Card `pane`'s ring, outside it, in the space's accent: fixed to that
/// card, shown while it is the shown pane. When the other pane is shown the
/// two rings cross-fade in place; neither ever slides across the gap or the
/// pages. The other pane is never dimmed. The shown one's line answers to
/// [`PANE_RING`].
fn ring(cx: &mut Cx, panes: &PaneBars, pane: usize) -> El {
    let (left, right) = panes.spans[pane];
    let (top, bottom) = (panes.tops[pane], panes.bottoms[pane]);
    let shown = pane == panes.active;
    let accent = cx.theme().accent;
    let line = el()
        .key(if shown { PANE_RING } else { "pane-ring-line" })
        .inset(0.0)
        .radius(CARD_RADIUS + RING)
        .squircle()
        .border(RING, Paint::Raw(accent, 1.0))
        .border_place(BorderPlace::Inside);
    stack()
        .key(PANE_RINGS[pane])
        .left(left - RING)
        .top(top - RING)
        .size(right - left + 2.0 * RING, bottom - top + 2.0 * RING)
        .opacity(if shown { 1.0 } else { 0.0 })
        .animate_look(secant::motion::SNAPPY)
        .decorative()
        .pass_through()
        .child(line)
}

#[cfg(test)]
mod tests {
    use super::super::behaviour_gate::{Keystroke, SecantDriver};
    use super::super::test_frame::{tab, take_events};
    use crate::state::{TabKey, WindowState};
    use secant::a11y::accesskit::Role;

    fn key(n: usize) -> TabKey {
        tab(n).key
    }

    /// Tab 2 shown on the left, Tab 3 (with history of its own) on the right.
    fn split(state: &mut WindowState) {
        state.tabs = (0..5).map(tab).collect();
        state.tabs[2].split_group = 5;
        state.tabs[3].split_group = 5;
        state.tabs[3].can_go_back = true;
        state.tabs[3].url = "https://example.org/page".into();
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.5);
    }

    /// The nodes `role` and `label` name, left to right: `[x0, y0, x1, y1]`.
    fn all_bounds(cx: &mut SecantDriver, role: Role, label: &str) -> Vec<[f32; 4]> {
        let tree = cx.tree();
        let mut found: Vec<[f32; 4]> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label() == Some(label))
            .filter_map(|(_, node)| node.bounds())
            .map(|r| [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32])
            .collect();
        found.sort_by(|a, b| a[0].total_cmp(&b[0]));
        found
    }

    /// Showing the other pane changes what each card's bar offers, never
    /// where its controls are, and the shown ring is the one fixed to the
    /// newly shown card. (This driver runs under Reduce Motion, so it sees
    /// places, not springs: that the bar's controls never spring across the
    /// gap is the kit's `a_moved_bar_lands_at_once`.)
    #[test]
    fn showing_the_other_pane_moves_no_bar_control() {
        // Unequal cards, so the two bars' addresses differ in width.
        let mut cx = SecantDriver::mount_product(|state| {
            split(state);
            state.page_panes.split_ratio = Some(0.65);
        });
        let place = |cx: &mut SecantDriver| {
            (
                all_bounds(cx, Role::Button, "Back"),
                all_bounds(cx, Role::TextInput, "Address"),
                cx.rect_of_key(super::PANE_RING),
            )
        };
        let before = place(&mut cx);
        assert_eq!(before.0.len(), 2, "{before:?}");
        cx.host(|state| state.active_tab_id = Some(key(3)));
        cx.dwell(16);
        let mid = place(&mut cx);
        cx.dwell(600);
        let settled = place(&mut cx);
        assert_eq!(mid, settled, "at once, everything is where it lands");
        assert_eq!(settled.0, before.0, "each card's Back stays where it was");
        let divider = cx.read(|state| state.split_divider()).expect("split");
        let ring = settled.2.expect("the shown pane's ring");
        assert!(
            ring[0] >= (divider.0 + divider.2) as f32 - 2.0,
            "the trailing card's ring is the shown one: {ring:?}"
        );
    }

    /// The other pane's bar has one reload, live, naming its own tab: not a
    /// dead one beside a second that shows on hover.
    #[test]
    fn the_other_panes_reload_is_one_live_button() {
        let mut cx = SecantDriver::mount_product(split);
        let divider = cx.read(|state| state.split_divider()).expect("split");
        let tree = cx.tree();
        let reloads: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == Role::Button && node.label().is_some_and(|l| l.starts_with("Reload"))
            })
            .filter_map(|(_, node)| node.bounds())
            .filter(|r| r.x0 as f32 >= (divider.0 + divider.2) as f32)
            .collect();
        assert_eq!(
            reloads.len(),
            1,
            "one reload on the other pane's bar: {reloads:?}"
        );
        let r = reloads[0];
        let (x, y) = (((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32);
        take_events();
        cx.mouse(2, x, y, u32::MAX, 0, 0);
        cx.mouse(0, x, y, 0, 0, 1);
        cx.mouse(1, x, y, 0, 0, 1);
        let events = take_events();
        let reload = events
            .iter()
            .find(|json| json.contains(r#""type":"nav_reload""#))
            .unwrap_or_else(|| panic!("{events:#?}"));
        assert!(
            reload.contains(&key(3).uuid().to_string()),
            "it names its own tab: {reload}"
        );
    }

    /// URL bar color transitions:
    /// 1. Same-tab color changes animate smoothly directly from old -> new color
    ///    (never snapping on frame 1 even after sitting idle).
    /// 2. A transient `None` (black/default) mid-navigation on the same tab holds
    ///    the previous color instead of flashing to default, then animates straight
    ///    to the new page color.
    /// 3. Switching to a different tab cuts instantaneously with zero animation.
    #[test]
    fn url_bar_color_animates_on_same_tab_never_flashes_default_and_cuts_on_tab_switch() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use secant::prelude::*;
        use secant_kit::chrome::StripSurface;

        let white = crate::ui_types::Hsla::from(crate::ui_types::rgb(0xFFFFFF));
        let navy = crate::ui_types::Hsla::from(crate::ui_types::rgb(0x102040));
        let crimson = crate::ui_types::Hsla::from(crate::ui_types::rgb(0xB02030));

        #[derive(Clone, Default, PartialEq)]
        struct StripInput(Option<TabKey>, Option<crate::ui_types::Hsla>);

        let observed: Rc<RefCell<Option<crate::ui_types::Hsla>>> = Rc::new(RefCell::new(None));
        let obs = observed.clone();
        let mut ui = Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            move |cx| {
                let StripInput(tab, color) = (*cx.read::<StripInput>()).clone();
                let shown = super::resolve_strip_color(
                    cx,
                    "test-strip-color",
                    StripSurface::Page,
                    tab.as_ref(),
                    color,
                );
                *obs.borrow_mut() = shown;
                el().size(100.0, 32.0)
            },
        );

        // Settle on Tab 1 with white, then sit idle for 5 seconds.
        ui.provide(StripInput(Some(key(1)), Some(white)));
        ui.frame_at(100.0, 32.0, 0.0);
        ui.frame_at(100.0, 32.0, 0.016);
        assert_eq!(*observed.borrow(), Some(white));
        assert!(!ui.animating());

        // Same-tab link click: transient None must HOLD white (never flash to default/black).
        ui.provide(StripInput(Some(key(1)), None));
        ui.frame_at(100.0, 32.0, 5.0);
        assert_eq!(
            *observed.borrow(),
            Some(white),
            "transient None must hold previous color"
        );
        assert!(!ui.animating(), "holding steady color should not animate");

        // New page paints navy on Tab 1: starts at white on frame 0 and animates smoothly -> navy.
        ui.provide(StripInput(Some(key(1)), Some(navy)));
        ui.frame_at(100.0, 32.0, 5.05);
        assert_eq!(
            *observed.borrow(),
            Some(white),
            "frame 0 of same-tab transition starts at old color"
        );
        assert!(ui.animating(), "same-tab color change must animate");

        // Mid-transition (+80ms): blended cleanly between white and navy (strictly between in RGB).
        ui.frame_at(100.0, 32.0, 5.13);
        let mid_rgb = crate::ui_types::Rgba::from(observed.borrow().expect("mid color"));
        let navy_rgb = crate::ui_types::Rgba::from(navy);
        assert!(
            mid_rgb.r < 0.95 && mid_rgb.r > navy_rgb.r + 0.05,
            "mid red channel blended: {mid_rgb:?}"
        );
        assert!(ui.animating());

        // Settled (+280ms): lands on navy.
        ui.frame_at(100.0, 32.0, 5.33);
        assert_eq!(*observed.borrow(), Some(navy), "settled on new page color");
        assert!(!ui.animating());

        // Switch to Tab 2 (crimson): cuts IMMEDIATELY on frame 0 with zero animation!
        ui.provide(StripInput(Some(key(2)), Some(crimson)));
        ui.frame_at(100.0, 32.0, 6.0);
        assert_eq!(
            *observed.borrow(),
            Some(crimson),
            "tab switch must cut immediately"
        );
        assert!(!ui.animating(), "tab switch must NOT animate");
    }

    #[test]
    fn back_hold_suppresses_the_click_in_both_layouts() {
        fn page(state: &mut WindowState) {
            let mut active = tab(1);
            state.can_go_back = true;
            state.url_text = active.url.clone();
            active.can_go_back = true;
            state.tabs = vec![active];
            state.active_tab_id = Some(key(1));
        }
        fn sidebar(state: &mut WindowState) {
            page(state);
            state.sidebar_url_bar = true;
            state.sidebar_width = 320.0.into();
        }
        for (seed, name) in [
            (page as fn(&mut WindowState), "back"),
            (sidebar, "sidebar-back"),
        ] {
            let mut cx = SecantDriver::mount_product(seed);
            let [x, y, w, h] = cx.rect_of_key(name).unwrap();
            let (x, y) = (x + w / 2., y + h / 2.);
            cx.mouse(2, x, y, u32::MAX, 0, 0);
            take_events();
            cx.mouse(0, x, y, 0, 0, 1);
            assert!(take_events().iter().all(|e| !e.contains("nav_")));
            cx.mouse(1, x, y, 0, 0, 1);
            assert_eq!(
                take_events()
                    .iter()
                    .filter(|e| e.contains("nav_back"))
                    .count(),
                1
            );
            cx.mouse(0, x, y, 0, 0, 1);
            cx.dwell(400);
            let events = take_events();
            assert!(!events.iter().any(|e| e.contains("nav_back")), "{events:?}");
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.contains("nav_history") && e.contains(&key(1).uuid().to_string()))
                    .count(),
                1,
                "{name}: {events:?}"
            );
            cx.host(|state| {
                assert!(!state.back_history.receive(99, "[]"));
                assert!(
                    state
                        .back_history
                        .receive(1, r#"[{"id":100,"title":"Same"},{"id":50,"title":"Same"}]"#)
                );
            });
            let [left, top, width, height] = cx.rect_of_key("back-history-menu-item-1").unwrap();
            assert!(top > y && left >= 0.);
            let [mx, my, mw, _] = cx.rect_of_key("back-history-menu").unwrap();
            assert!(mx < x && x < mx + mw && (my - y - h / 2. - 1.).abs() < 1.);
            assert!((mx + 92. - x).abs() < 1., "{name}: {mx} {x}");
            let (px, py) = (left + width / 2., top + height / 2.);
            cx.mouse(2, px, py, 0, 0, 1);
            cx.mouse(1, px, py, 0, 0, 1);
            let events = take_events();
            assert_eq!(
                events.iter().filter(|e| e.contains("nav_")).count(),
                1,
                "{events:?}"
            );
            assert!(
                events.iter().any(|e| e.contains(r#""entry_id":50"#)),
                "{events:?}"
            );
            assert!(cx.rect_of_key("back-history-menu").is_none());

            // Release before the host replies. The late response must not reopen it.
            cx.mouse(2, x, y, u32::MAX, 0, 0);
            cx.mouse(0, x, y, 0, 0, 1);
            cx.dwell(400);
            assert!(take_events().iter().any(|e| e.contains("nav_history")));
            cx.mouse(1, x, y, 0, 0, 1);
            cx.host(|state| assert!(!state.back_history.receive(2, "[]")));
            assert!(!take_events().iter().any(|e| e.contains("nav_")));

            for escape in [false, true] {
                cx.mouse(0, x, y, 0, 0, 1);
                cx.dwell(400);
                cx.host(|state| {
                    let request = state.back_history.menu.as_ref().unwrap().request;
                    assert!(
                        state
                            .back_history
                            .receive(request, r#"[{"id":50,"title":"Earlier"}]"#)
                    );
                });
                take_events();
                if escape {
                    assert!(cx.key(&Keystroke::parse("escape")));
                }
                cx.mouse(1, x, y, 0, 0, 1);
                assert!(cx.rect_of_key("back-history-menu").is_none());
                assert!(!take_events().iter().any(|e| e.contains("nav_")));
            }
        }
    }

    #[test]
    fn history_opens_on_pull_and_context_click_in_both_directions() {
        fn seed(state: &mut WindowState) {
            let mut active = tab(1);
            state.can_go_back = true;
            state.can_go_forward = true;
            state.url_text = active.url.clone();
            active.can_go_back = true;
            active.can_go_forward = true;
            state.tabs = vec![active];
            state.active_tab_id = Some(key(1));
        }
        fn sidebar(state: &mut WindowState) {
            seed(state);
            state.sidebar_url_bar = true;
            state.sidebar_width = 420.0.into();
        }
        for (layout, prefix) in [(seed as fn(&mut WindowState), ""), (sidebar, "sidebar-")] {
            for direction in ["back", "forward"] {
                let mut cx = SecantDriver::mount_product(layout);
                let [x, y, w, h] = cx.rect_of_key(&format!("{prefix}{direction}")).unwrap();
                let (px, py) = (x + 6., y + h - 2.);
                for button in [0, 1] {
                    take_events();
                    cx.mouse(0, px, py, button, 0, 1);
                    if button == 0 {
                        cx.mouse(2, px, py + 9., 0, 0, 1);
                    } else {
                        cx.mouse(1, px, py, 1, 0, 1);
                    }
                    let events = take_events();
                    let nav: Vec<_> = events.iter().filter(|s| s.contains("nav_")).collect();
                    assert_eq!(nav.len(), 1, "{prefix}{direction} {button}: {events:?}");
                    assert!(
                        nav[0].contains("nav_history")
                            && nav[0].contains(&format!(r#""forward":{}"#, direction == "forward"))
                    );
                    cx.host(|state| {
                        let history = &mut state.back_history;
                        let request = history.menu.as_ref().unwrap().request;
                        assert!(history.receive(request, r#"[{"id":11,"title":"Destination"}]"#));
                    });
                    let [mx, my, _, _] = cx.rect_of_key("back-history-menu").unwrap();
                    assert!((mx + 92. - x - w / 2.).abs() < 1. && (my - y - h - 1.).abs() < 1.);
                    let [l, t, _, _] = cx.rect_of_key("back-history-menu-item-0").unwrap();
                    cx.mouse(2, l + 26., t + 12., 0, 0, 1);
                    if button == 1 {
                        cx.mouse(0, l + 26., t + 12., 0, 0, 1);
                    }
                    cx.mouse(1, l + 26., t + 12., 0, 0, 1);
                    let events = take_events();
                    assert_eq!(
                        events
                            .iter()
                            .filter(|s| s.contains(r#""entry_id":11"#))
                            .count(),
                        1,
                        "{prefix}{direction} {button}: {events:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn translation_button_follows_the_document_in_both_bar_layouts() {
        use super::TRANSLATION_BUTTON;
        fn translated(state: &mut WindowState) {
            state.translation = Some(("document-a".into(), false));
        }
        fn sidebar(state: &mut WindowState) {
            translated(state);
            state.sidebar_url_bar = true;
        }
        for seed in [translated as fn(&mut WindowState), sidebar] {
            let mut cx = SecantDriver::mount_product(seed);
            let [x, y, w, h] = cx
                .rect_of_key(TRANSLATION_BUTTON)
                .expect("translated page action");
            let (x, y) = (x + w / 2., y + h / 2.);
            take_events();
            cx.mouse(2, x, y, u32::MAX, 0, 0);
            cx.mouse(0, x, y, 0, 0, 1);
            cx.mouse(1, x, y, 0, 0, 1);
            let events = take_events();
            assert!(
                events
                    .iter()
                    .any(|e| e.contains("translate_page") && e.contains("document-a")),
                "{events:?}"
            );
        }
        let mut cx = SecantDriver::mount_product(|state: &mut WindowState| {
            state.translation = Some(("peek".into(), true));
        });
        assert!(cx.rect_of_key(TRANSLATION_BUTTON).is_none());
    }

    /// Top bar exposes a direct Mute/Unmute browser control whenever the active
    /// tab is playing audio or muted, emitting `tab_mute_toggled` on press.
    #[test]
    fn top_bar_shows_audio_toggle_for_muted_active_tab() {
        let mut cx = SecantDriver::mount_product(|state: &mut WindowState| {
            let mut active = tab(1);
            active.is_muted = true;
            state.tabs = vec![active];
            state.active_tab_id = Some(key(1));
        });
        let btn = cx
            .rect_of_key("top-bar-audio")
            .expect("top bar must render Unmute button when active tab is muted");
        let (x, y) = (btn[0] + btn[2] * 0.5, btn[1] + btn[3] * 0.5);
        take_events();
        cx.mouse(2, x, y, u32::MAX, 0, 0);
        cx.mouse(0, x, y, 0, 0, 1);
        cx.mouse(1, x, y, 0, 0, 1);
        let events = take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains(r#""type":"tab_mute_toggled""#)
                    && e.contains(&key(1).uuid().to_string())),
            "clicking top bar Unmute must emit tab_mute_toggled: {events:#?}"
        );
    }

    /// Squeezing a split pane down to its minimum width (or shrinking the whole
    /// window) must never push the Close (`×`) button or other controls outside
    /// the pane card, even with pinned extensions, long domains, zoom, audio,
    /// and a collapsed sidebar.
    #[test]
    fn squeezed_split_pane_keeps_close_and_controls_inside_card() {
        let mut cx = SecantDriver::mount_product(|state: &mut WindowState| {
            split(state);
            state.tabs[2].url = "https://www.reddit.com/r/MacOS/comments/very-long-url".into();
            state.tabs[2].is_audible = true;
            state.zoom_percent = 125;
            state.extension_actions = vec![
                crate::state::ExtensionAction {
                    id: "metamask".into(),
                    title: "MetaMask".into(),
                    badge: String::new(),
                    pinned: true,
                    icon_png: None,
                },
                crate::state::ExtensionAction {
                    id: "ublock".into(),
                    title: "uBlock Origin".into(),
                    badge: "12".into(),
                    pinned: true,
                    icon_png: None,
                },
            ];
            // Squeeze the active left pane all the way to MIN_SPLIT_PANE (320px).
            state.page_panes.split_ratio = Some(0.05);
        });
        let assert_close_inside = |cx: &mut SecantDriver, case: &str| {
            let island = cx.read(|state| state.page_rect());
            let ratio = cx.read(|state| state.shown_split_ratio()).expect("split");
            let rects = crate::devtools_dock::split_panes_on(island, ratio, false);
            let pane_left = rects[0].0 as f32;
            let pane_right = (rects[0].0 + rects[0].2) as f32;
            let close = cx
                .rect_of_key(super::PANE_CLOSE)
                .unwrap_or_else(|| panic!("{case}: close button missing"));
            assert!(
                close[0] >= pane_left && close[0] + close[2] <= pane_right - 7.5,
                "{case}: close button overflowed pane [{pane_left}, {pane_right}]: {close:?}"
            );
            let bar = cx
                .rect_of_key(super::probe_keys::TOP_BAR)
                .unwrap_or_else(|| panic!("{case}: top bar missing"));
            assert!(
                (bar[0] - pane_left).abs() <= 1.0 && (bar[0] + bar[2] - pane_right).abs() <= 1.0,
                "{case}: top bar box mismatch [{pane_left}, {pane_right}]: {bar:?}"
            );
        };
        assert_close_inside(
            &mut cx,
            "320px split with 2 pinned extensions + zoom + audio",
        );

        // Collapse sidebar too (adds the Show Sidebar button to the left cluster).
        cx.host(|state| state.sidebar_collapsed = true);
        cx.dwell(32);
        assert_close_inside(&mut cx, "320px split with collapsed sidebar");

        // Shrink the entire window so even 50/50 split panes drop below 260px.
        cx.resize(520.0, 720.0);
        cx.dwell(32);
        assert_close_inside(&mut cx, "ultra-narrow 520px window split");
    }
}
