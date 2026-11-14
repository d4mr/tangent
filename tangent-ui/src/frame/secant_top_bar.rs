//! The window's top bar: secant-kit's `top_bar` over the facts of
//! [`project_top_bar`]. The look is the kit's; what a press does is held by the
//! behavioural gate (`behaviour_gate.rs`).
//!
//! Back, forward, reload and stop tell the host through one nav mapping
//! ([`nav_event`]). What only the frame's root can do (open the command bar,
//! the site menu, the animated sidebar toggle, the copy path that confirms in
//! the pill) is asked of it as a [`RootRequest`], as the sidebar asks.
//!
//! Ported so far: the window's bar (not a Peek's), its navigation, the
//! address and copy link, the site-settings button and the inline "Show
//! sidebar". Not yet: zoom, pinned extension actions, the site marker's
//! page-info press, the Landing/draft strip surfaces, the host notice.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{CARD_RADIUS, Glyph, TOOLBAR_HEIGHT, page_fill, toolbar_button, top_bar, url_pill};

use super::drag_regions::probe_keys;
use super::page_identity::SiteMarker;
use super::secant_sidebar::{Host, RootRequest};
use super::top_bar::{NavVerb, TopBarSource, nav_event, project_top_bar};
use crate::commands::Command;
use crate::state::WindowState;

/// What the frame's root alone holds that the chrome shows, read from it each
/// tick ([`super::BrowserFrame::root_facts`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RootFacts {
    pub site_menu_open: bool,
    /// A new space's draft is presented: the bar shows no page.
    pub draft_open: bool,
    /// Seconds since the address was copied.
    pub copied_ago: Option<f64>,
    /// The command bar, while it is open.
    pub palette: Option<super::palette::PaletteProjection>,
}

/// How long the pill says "Copied" (the kit's turn in, hold and out).
const COPIED_FOR: f64 = 1.2;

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
    pub secure: bool,
    pub site_menu_open: bool,
    pub copied_ago: Option<f64>,
}

impl TopBarModel {
    pub(crate) fn capture(state: &WindowState, facts: &RootFacts) -> Self {
        let bar = project_top_bar(state, facts.draft_open, TopBarSource::Window);
        let sidebar_width: f32 = state.effective_sidebar_width().into();
        let (left, top, right, _) = crate::state::island_edges(state.width as f32, state.height as f32, sidebar_width, state.peek_recede);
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
            secure: bar.page.marker == Some(SiteMarker::Secure),
            shown: if bar.page.label.is_empty() { super::page_identity::ADDRESS_PLACEHOLDER.to_string() } else { bar.page.label },
            address: bar.address,
            site_menu_open: facts.site_menu_open,
            copied_ago: facts.copied_ago.filter(|ago| *ago < COPIED_FOR),
        }
    }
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

/// The bar for `model`, its presses acting through `host`: the gutter and
/// the strip across the island's top, over the page's own fill.
pub(crate) fn element(cx: &mut Cx, model: &TopBarModel, host: &Rc<Host>) -> El {
    let mut bar = top_bar(cx).loading(model.loading);
    if model.sidebar_collapsed {
        bar = bar.leading(
            El::from(toolbar_button(cx, Glyph::Sidebar, "Show sidebar").on_press(ask(host, RootRequest::Command(Command::ToggleSidebar))))
                .key(probe_keys::NAV_CLUSTER),
        );
    }
    if model.back {
        bar = bar.on_back(nav(host, NavVerb::Back));
    }
    if model.forward {
        bar = bar.on_forward(nav(host, NavVerb::Forward));
    }
    if model.page_shown && model.reload_enabled {
        bar = bar.on_reload(nav(host, NavVerb::Reload)).on_stop(nav(host, NavVerb::Stop));
    }
    if model.page_shown {
        let at = model.copied_ago.map(|ago| cx.now() - ago);
        let mut pill = url_pill(cx, model.shown.clone()).secure(model.secure).copied(cx, at);
        if model.url_interactive {
            pill = pill.on_press(ask(host, RootRequest::OpenPalette));
        }
        if !model.address.is_empty() {
            pill = pill.on_copy(ask(host, RootRequest::Command(Command::CopyCurrentUrl)));
        }
        bar = bar.address(El::from(pill).key(probe_keys::URL_PILL));
    }
    if model.page_actions_visible && model.page_shown {
        bar = bar.site_settings(model.site_menu_open, ask(host, RootRequest::ToggleSiteMenu));
    }
    let bar = bar.motion(cx);
    let width = model.right - model.left;
    let r = CARD_RADIUS;
    // The strip is the page card's cap: the page's own opaque fill, its top
    // corners rounded like the island's.
    let cap = el()
        .left(model.left)
        .top(model.top)
        .size(width, TOOLBAR_HEIGHT)
        .radii([r, r, 0.0, 0.0])
        .squircle()
        .fill(page_fill(cx))
        .decorative()
        .pass_through();
    stack().fill_width().fill_height().child(cap).child(El::from(bar).key(probe_keys::TOP_BAR).left(model.left).top(0.0).width(width))
}
