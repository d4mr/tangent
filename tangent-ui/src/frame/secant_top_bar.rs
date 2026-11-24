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

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{
    CARD_RADIUS, Glyph, SiteMarker as KitMarker, StripSurface, TOOLBAR_HEIGHT, page_fill, page_plate, pinned_action, toolbar_button,
    top_bar, url_pill,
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
    /// The History browse panel, while it is open or leaving.
    pub history: Option<super::history::HistoryProjection>,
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
    pub pinned: Vec<Pinned>,
    pub surface: StripSurface,
    /// How far a Peek has receded the window, 0..1.
    pub recede: f32,
    pub site_menu_open: bool,
    pub copied_ago: Option<f64>,
    pub notice: Option<(String, f64)>,
    /// What the active tab is capturing.
    pub capture: Capture,
    /// The page plays in WebKit: the bar says so, and the chip opens the menu
    /// that switches it back.
    pub webkit: bool,
    /// The page's own background / theme color (`WindowState::url_bar_color`),
    /// tinting the strip cap and choosing dark vs light strip controls.
    pub page_color: Option<crate::ui_types::Hsla>,
    /// The split button, while a page shows.
    pub split: Option<SplitButton>,
    /// A split's cards: this bar is the shown pane's, over its own
    /// card; the other pane wears a quieter bar of its own.
    pub panes: Option<PaneBars>,
}

/// A split's two bars: each card's edges, the shown one, and what the
/// other pane's bar shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaneBars {
    /// The shown pane (0 leading): the full bar and the ring are its.
    pub active: usize,
    /// The shown tab: its bar's close button closes it.
    pub active_target: crate::state::TabKey,
    /// Each card's left and right edges.
    pub spans: [(f32, f32); 2],
    /// Each card's strip top: both the island's top side by side; stacked,
    /// the lower card's bar stands under the gap below the upper page.
    pub tops: [f32; 2],
    /// Each card's bottom edge (its page's): the ring runs to it.
    pub bottoms: [f32; 2],
    pub inactive: InactiveBar,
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
}

/// The other pane's bar's key (never the drag probe's [`probe_keys::TOP_BAR`]).
pub(crate) const INACTIVE_BAR: &str = "pane-bar-inactive";
/// The shown pane's close button, last in its bar.
pub(crate) const PANE_CLOSE: &str = "pane-close";
/// The ring around the shown pane's card.
pub(crate) const PANE_RING: &str = "pane-ring";
/// The ring's width, outside the card.
const RING: f32 = 1.5;

impl PaneBars {
    fn of(state: &WindowState, top: f32) -> Option<Self> {
        let [first, second] = state.split_panes()?;
        let ratio = state.shown_split_ratio()?;
        let active_target = state.active_tab_id.clone()?;
        let active = if first.key == active_target { 0 } else if second.key == active_target { 1 } else { return None };
        let other = if active == 0 { second } else { first };
        let island = state.page_rect();
        let stacked = state.split_stacked();
        let rects = crate::devtools_dock::split_panes_on(island, ratio, stacked);
        let span = |(x, _, w, _): crate::devtools_dock::Rect| (x as f32, (x + w) as f32);
        let bottom = |(_, y, _, h): crate::devtools_dock::Rect| (y + h) as f32;
        // The upper (or both) strip(s) cap the island at `top`; a stacked
        // lower card's strip stands right above its own page.
        let tops = if stacked { [top, crate::devtools_dock::stacked_bar_top(island, ratio) as f32] } else { [top; 2] };
        let page = super::page_identity::project_page_identity(&other.url, other.security_level);
        Some(Self {
            active,
            active_target,
            spans: [span(rects[0]), span(rects[1])],
            tops,
            bottoms: [bottom(rects[0]), bottom(rects[1])],
            inactive: InactiveBar {
                target: other.key.clone(),
                title: other.title.clone(),
                back: other.can_go_back,
                forward: other.can_go_forward,
                loading: other.is_loading,
                shown: if page.label.is_empty() { super::page_identity::ADDRESS_PLACEHOLDER.to_string() } else { page.label },
                address: other.url.clone(),
                marker: page.marker.map(kit_marker),
                page_color: other.url_bar_color,
            },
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
        if state.split_shown().is_some() { Self::Menu } else { Self::Add { enabled: !state.split_partners().is_empty() } }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Add { .. } => "Split View",
            Self::Menu => "Split View Options",
        }
    }
}

/// What a split button press asks: "Split with…", or the pane's split menu.
fn split_press(host: &Rc<Host>, split: SplitButton, target: Option<crate::state::TabKey>) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| match (split, &target) {
        (SplitButton::Add { .. }, _) => host.request(RootRequest::Command(Command::AddSplitView)),
        (SplitButton::Menu, Some(target)) => host.emit(HostEvent::TabContextRequested { target: target.clone() }),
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
        let (left, top, right, _) = crate::state::island_edges(state.width as f32, state.height as f32, sidebar_width, state.peek_recede);
        // A split shown with no Peek receding the island: each pane wears its
        // own bar, this one over the shown pane's card.
        let panes = (bar.page_shown && !facts.draft_open && state.peek_recede == 0.0 && !state.fullscreen_hides_chrome())
            .then(|| PaneBars::of(state, top))
            .flatten();
        let (left, right) = panes.as_ref().map_or((left, right), |panes| panes.spans[panes.active]);
        Self {
            left,
            top,
            right,
            back: bar.can_go_back,
            forward: bar.can_go_forward,
            loading: bar.active_is_loading,
            page_shown: bar.page_shown,
            reload_enabled: bar.reload_enabled,
            url_interactive: bar.url_interactive,
            page_actions_visible: bar.page_actions_visible,
            sidebar_collapsed: bar.sidebar_collapsed,
            marker: bar.page.marker.map(kit_marker),
            marker_interactive: bar.marker_interactive,
            zoom: bar.zoom,
            pinned: bar
                .pinned_actions
                .into_iter()
                .map(|action| Pinned { id: action.id, title: action.title, badge: action.badge, icon: action.icon_png })
                .collect(),
            // GPUI's `strip_surface_for` (the window's bar): a draft or an
            // empty space wears the frame, not a page.
            surface: if facts.draft_open {
                StripSurface::Draft
            } else if state.empty_state {
                StripSurface::Landing
            } else {
                StripSurface::Page
            },
            recede: state.peek_recede,
            shown: if bar.page.label.is_empty() { super::page_identity::ADDRESS_PLACEHOLDER.to_string() } else { bar.page.label },
            address: bar.address,
            site_menu_open: facts.site_menu_open,
            copied_ago: facts.copied_ago.filter(|ago| *ago < COPIED_FOR),
            notice: facts.notice.clone(),
            capture: state
                .active_tab_id
                .as_ref()
                .and_then(|key| state.tabs.iter().find(|tab| &tab.key == key))
                .map_or_else(Capture::default, |tab| Capture::new(tab.capture_flags)),
            webkit: state.page_engine == crate::state::PageEngine::WebKit && bar.page_shown && bar.page_actions_visible,
            page_color: state.url_bar_color,
            split: (bar.page_shown && bar.page_actions_visible && !facts.draft_open).then(|| SplitButton::of(state)),
            panes,
        }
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
    let appearance = if dark_lc >= light_lc { Appearance::Light } else { Appearance::Dark };
    let seed = Seed::project(secant::color::Oklch { l: tone.l, c: tone.c, h_deg: tone.h_deg });
    (secant::theme::Theme::resolve(ThemeSpec { seed, appearance }), tone.l)
}

/// The bar for `model`, its presses acting through `host`: the gutter and
/// the strip across the island's top, over the page's own fill.
pub(crate) fn element(cx: &mut Cx, model: &TopBarModel, host: &Rc<Host>) -> El {
    let page_strip = (model.surface == StripSurface::Page).then_some(model.page_color).flatten().map(|color| {
        let opaque = color.alpha(1.0);
        let (theme, l) = page_strip_theme(opaque);
        (opaque, theme, l)
    });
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
            El::from(toolbar_button(cx, Glyph::Sidebar, "Show sidebar").on_press(ask(host, RootRequest::Command(Command::ToggleSidebar))))
                .key(probe_keys::NAV_CLUSTER)
        });
        bar = bar.leading(toggle);
    }
    if model.back {
        bar = bar.on_back(nav(host, NavVerb::Back));
    }
    if model.forward {
        bar = bar.on_forward(nav(host, NavVerb::Forward));
    }
    bar = bar.surface(model.surface).recede(model.recede);
    if let Some((text, ago)) = &model.notice {
        bar = bar.notice(text.clone(), Some(cx.now() - ago));
    }
    if model.page_shown && model.reload_enabled {
        bar = bar.on_reload(nav(host, NavVerb::Reload)).on_stop(nav(host, NavVerb::Stop));
    }
    if model.page_shown {
        let pill = with_strip_theme(cx, &|cx| {
            let at = model.copied_ago.map(|ago| cx.now() - ago);
            let mut pill = url_pill(cx, model.shown.clone()).marker(model.marker).copied(cx, at);
            if model.marker_interactive {
                let host = host.clone();
                pill = pill.on_page_info(move |_, [x, y, w, h]| {
                    host.emit(HostEvent::SiteSettingsRequested { page: Some(PageInfoSubject::Window), anchor: Some(AnchorRect { x, y, w, h }) });
                });
            }
            if model.url_interactive {
                pill = pill.on_press(ask(host, RootRequest::OpenPalette));
            }
            if !model.address.is_empty() {
                pill = pill.on_copy(ask(host, RootRequest::Command(Command::CopyCurrentUrl)));
            }
            // The pill shows the short label; VoiceOver reads the whole URL.
            let pill = El::from(pill);
            let pill = if model.address.is_empty() { pill } else { pill.value(model.address.clone()) };
            pill.key(probe_keys::URL_PILL)
        });
        bar = bar.address(pill);
    }
    if model.page_actions_visible {
        if model.zoom != 100 {
            bar = bar.zoom(model.zoom, emit(host, HostEvent::ZoomReset));
        }
        for action in &model.pinned {
            let run = {
                let (host, id) = (host.clone(), action.id.clone());
                move |_: &mut Act, right: f32| host.request(RootRequest::RunExtensionAction { id: id.clone(), right })
            };
            let mut pinned = pinned_action(action.title.clone(), run)
                .badge(action.badge.clone())
                .on_context_menu(emit(host, HostEvent::ExtensionContextRequested { id: action.id.clone() }));
            if let Some(bitmap) = action.icon.as_ref().and_then(super::secant_favicons::bitmap) {
                pinned = pinned.icon(&bitmap);
            }
            bar = bar.pinned(pinned);
        }
        if model.page_shown {
            bar = bar.site_settings(model.site_menu_open, ask(host, RootRequest::ToggleSiteMenu));
        }
    }
    if model.webkit {
        bar = bar.trailing(with_strip_theme(cx, &|_| webkit_chip(host)));
    }
    // Whatever else the bar hides, a page that is capturing says so.
    if model.page_shown {
        let capture_pill = match &page_strip {
            Some((_, strip_theme, _)) => {
                let mut pill = None;
                let _ = cx.themed(strip_theme, |cx| {
                    pill = capture::top_bar_pill(cx, model.capture);
                    el()
                });
                pill
            }
            None => capture::top_bar_pill(cx, model.capture),
        };
        if let Some(pill) = capture_pill {
            bar = bar.trailing(pill);
        }
    }
    // After the page's own chips.
    let active_target = model.panes.as_ref().map(|panes| panes.active_target.clone());
    if let Some(split) = model.split {
        let button = with_strip_theme(cx, &|cx| {
            let enabled = !matches!(split, SplitButton::Add { enabled: false });
            El::from(toolbar_button(cx, Glyph::Split, split.label()).active(split == SplitButton::Menu)
                    .enabled(enabled)
                    // Out of the Tab walk: ⌃⇧= and ⌃⇧− and the palette's
                    // split commands are the keyboard's way.
                    .focus_stop(false)
                    .on_press(split_press(host, split, active_target.clone())))
                .key(SPLIT_BUTTON)
        });
        bar = bar.trailing(button);
    }
    // A split pane's bar closes its own tab.
    if let Some(target) = &active_target {
        let close = with_strip_theme(cx, &|cx| {
            El::from(toolbar_button(cx, Glyph::Close, "Close Tab").focus_stop(false).on_press(emit(host, HostEvent::TabClosed { target: target.clone() })))
                .key(PANE_CLOSE)
        });
        bar = bar.trailing(close);
    }
    // A stacked split's lower card wears its bar under the gap: the whole
    // bar shifts down, and its gutter (the divider's row) takes no input.
    let shift = model.panes.as_ref().map_or(0.0, |panes| panes.tops[panes.active] - model.top);
    let bar = if shift > 0.0 { bar.inert_gutter() } else { bar };
    let bar = bar.motion(cx);
    let width = model.right - model.left;
    let r = CARD_RADIUS;
    // The strip is the page card's cap: the page's own opaque fill (an
    // empty space's is the frame's lightened plate; a draft has none), its
    // top corners rounded like the island's, riding a Peek's recede as the
    // bar's row does.
    let cap_fill = match model.surface {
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
    let mut layer = stack().fill_width().fill_height().children(cap);
    if let Some(panes) = &model.panes {
        let other = 1 - panes.active;
        layer = layer.child(cx.scope(INACTIVE_BAR, |cx| inactive_bar(cx, &panes.inactive, panes.spans[other], panes.tops[other], model.top, host)));
        layer = layer.child(ring(cx, panes));
    }
    layer.child(El::from(bar).key(probe_keys::TOP_BAR).left(model.left).top(shift).width(width))
}

/// The other pane's bar over its own card: back, forward, its quiet
/// address, and close; reload and the split menu show on hover. Its
/// navigation names its own tab, so the shown pane never moves.
fn inactive_bar(cx: &mut Cx, model: &InactiveBar, (left, right): (f32, f32), strip_top: f32, top: f32, host: &Rc<Host>) -> El {
    // Stacked, the other card may be the lower one: its bar stands at its
    // own strip top and its gutter (the divider's row) takes no input.
    let lower = strip_top > top;
    let page_strip = model.page_color.map(|color| {
        let opaque = color.alpha(1.0);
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
        bar = bar.on_back(pane_nav(NavVerb::Back));
    }
    if model.forward {
        bar = bar.on_forward(pane_nav(NavVerb::Forward));
    }
    let pill = with_strip_theme(cx, &|cx| {
        // A press on the quiet address makes this pane the shown one.
        let pill = url_pill(cx, model.shown.clone()).marker(model.marker).on_press(emit(host, HostEvent::TabSelected { target: model.target.clone() }));
        let pill = El::from(pill);
        if model.address.is_empty() { pill } else { pill.value(model.address.clone()) }
    });
    bar = bar.address(pill);
    // Reload and the split menu, revealed while the pointer is on this bar.
    let reveal = |el: El| el.opacity(0.0).group_hover(INACTIVE_BAR, |s| s.opacity(1.0)).animate_look(secant::motion::SNAPPY);
    let reload = with_strip_theme(cx, &|cx| {
        reveal(El::from(toolbar_button(cx, Glyph::Reload, format!("Reload {}", model.title)).focus_stop(false).on_press(pane_nav(NavVerb::Reload))).key("pane-reload"))
    });
    let split = with_strip_theme(cx, &|cx| {
        reveal(
            El::from(
                toolbar_button(cx, Glyph::Split, format!("{} for {}", SplitButton::Menu.label(), model.title))
                    .focus_stop(false)
                    .on_press(split_press(host, SplitButton::Menu, Some(model.target.clone()))),
            )
            .key("pane-split"),
        )
    });
    let close = with_strip_theme(cx, &|cx| {
        El::from(
            toolbar_button(cx, Glyph::Close, format!("Close {}", model.title))
                .focus_stop(false)
                .on_press(emit(host, HostEvent::TabClosed { target: model.target.clone() })),
        )
        .key("pane-close")
    });
    bar = bar.trailing(reload).trailing(split).trailing(close);
    let bar = bar.motion(cx);
    let width = right - left;
    let r = CARD_RADIUS;
    let fill = match &page_strip {
        Some((color, _, _)) => super::secant_host::paint(*color),
        None => page_fill(cx),
    };
    // The bar's own box (the gutter and the strip over this card) is its
    // hover group: reload and the split menu show while the pointer is on it.
    if lower {
        // Only the strip is this bar's box: the gutter above it hangs out
        // over the divider's row, drawn but never hit.
        let cap = el().left(0.0).top(0.0).size(width, TOOLBAR_HEIGHT).radii([r, r, 0.0, 0.0]).squircle().fill(fill).decorative().pass_through();
        return stack()
            .key(INACTIVE_BAR)
            .group(INACTIVE_BAR)
            .left(left)
            .top(strip_top)
            .size(width, TOOLBAR_HEIGHT)
            .child(cap)
            .child(El::from(bar).left(0.0).top(-top).width(width));
    }
    let cap = el().left(0.0).top(top).size(width, TOOLBAR_HEIGHT).radii([r, r, 0.0, 0.0]).squircle().fill(fill).decorative().pass_through();
    stack()
        .key(INACTIVE_BAR)
        .group(INACTIVE_BAR)
        .left(left)
        .top(0.0)
        .size(width, top + TOOLBAR_HEIGHT)
        .child(cap)
        .child(El::from(bar).left(0.0).top(0.0).width(width))
}

/// The ring around the shown pane's card, outside it, in the space's
/// accent: it moves with the shown pane. The other pane is never dimmed.
fn ring(cx: &mut Cx, panes: &PaneBars) -> El {
    let (left, right) = panes.spans[panes.active];
    let (top, bottom) = (panes.tops[panes.active], panes.bottoms[panes.active]);
    let accent = cx.theme().accent;
    el().key(PANE_RING)
        .left(left - RING)
        .top(top - RING)
        .size(right - left + 2.0 * RING, bottom - top + 2.0 * RING)
        .radius(CARD_RADIUS + RING)
        .squircle()
        .border(RING, Paint::Raw(accent, 1.0))
        .border_place(BorderPlace::Inside)
        .decorative()
        .pass_through()
        .animate(secant::motion::SNAPPY)
}
