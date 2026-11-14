//! The window's overlay drawn by Secant: ONE Secant root per window, built surface by
//! surface in inventory order. Compiled only with the `secant-overlay`
//! feature and used only for a window created while
//! `TANGENT_SECANT_OVERLAY=1` is set; every other window keeps the GPUI
//! overlay exactly as before. Not shippable until every surface is ported
//! (the switch then flips and P3 deletes GPUI).
//!
//! Under the switch the GPUI root still runs as the owner of the window's
//! state machinery (its render writes the shared theme and runs the clocks,
//! as for the P1 underlay), but it is not seen and takes no input: its layer
//! is hidden, and the host's mouse and key events go to this root alone, so
//! there is one hit-test tree and one keyboard answer per window. The root
//! shows only the surfaces ported so far; the rest of the chrome is absent
//! under the switch until it is ported.
//!
//! [`super::BrowserFrame`] owns the window's state machinery (it writes the
//! shared theme and runs the clocks); this root draws what that state says. The
//! behavioural gate (`behaviour_gate.rs`) holds each surface to its state
//! transitions, commands, host events, page-versus-chrome hit regions, focus,
//! keys and accessibility names for scripted input.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::ptr::NonNull;

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSArray;
use secant::prelude::*;
use secant::Rounding;

use super::agent_overlay::{AgentOverlayPaint, Mark};
use super::host_now;
use super::secant_host::{HostLayer, Schedule, Tick, host_frame, paint};
use super::drag_regions::{self, ChromeGeometry, DragRegionUi, probe_keys};
use super::secant_sidebar::{self, SidebarHost};
use super::palette::PaletteProjection;
use super::secant_command_bar;
use super::secant_top_bar::{self, RootFacts, TopBarModel};
use super::sidebar_model::SidebarModel;
use super::{DispatchGuard, HostBridge, StripScrim};
use crate::state::WindowState;
use crate::theme::Theme;

/// Whether this launch asked for the Secant overlay.
pub(crate) fn requested() -> bool {
    std::env::var("TANGENT_SECANT_OVERLAY").is_ok_and(|value| value == "1")
}

/// Everything the overlay paints, derived from the window's state and the
/// shared theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OverlayPaint {
    /// The sidebar.
    pub sidebar: Option<SidebarModel>,
    /// The window's top bar.
    pub top_bar: Option<TopBarModel>,
    /// The prompt cards over the page.
    pub prompts: Option<super::secant_surfaces::PromptsModel>,
    /// The command bar, while it is open.
    pub command_bar: Option<PaletteProjection>,
    /// The site menu, while it is open.
    pub site_menu: Option<super::secant_site_menu::SiteMenuModel>,
    /// Landing, while the space is empty.
    pub landing: Option<super::secant_landing::LandingModel>,
    /// A new space's draft, while it is presented (in the sidebar's sheet).
    pub draft: Option<super::secant_space_draft::DraftModel>,
    /// The window's width in points (the command bar sizes from it).
    pub width: f32,
    pub scrim: Option<StripScrim>,
    pub agent: AgentOverlayPaint,
    /// The kit theme the chrome wears: the frame's resolved theme (a draft, a
    /// swipe's blend and a slide included).
    pub theme: Option<ThemeSpec>,
}

/// The kit theme for the frame's resolved theme: its representative frame
/// color projected onto the kit's seed manifold, in the same appearance.
pub(crate) fn theme_spec(theme: &Theme) -> ThemeSpec {
    let tone = crate::oklch::Oklch::from_hsla(theme.frame_base);
    let seed = Seed::project(secant::color::Oklch { l: tone.l, c: tone.c, h_deg: tone.h_deg });
    let appearance = match theme.appearance {
        crate::theme::Appearance::Light => Appearance::Light,
        crate::theme::Appearance::Dark => Appearance::Dark,
    };
    ThemeSpec { seed, appearance }
}

impl OverlayPaint {
    /// The capture for one tick. HTML5 fullscreen paints no chrome.
    pub(crate) fn capture(state: &WindowState, theme: &Theme, facts: &RootFacts) -> Self {
        let scrim = if state.fullscreen {
            None
        } else {
            super::peek_strip_scrim(theme, state.effective_sidebar_width(), state.width as f32, state.peek_recede)
        };
        // The drag in progress is the GPUI root's (its DragUi); the Secant
        // sidebar's own drags are Secant's, so none comes from there.
        // Put away, the sidebar is not drawn, as GPUI's is not; a space
        // draft overrides that, as there (the Library, which does too, is
        // not ported yet).
        let draft = facts.draft.clone().map(|draft| super::secant_space_draft::DraftModel::capture(draft, theme));
        let put_away = draft.is_none() && super::sidebar_put_away(
            state.sidebar_collapsed,
            state.sidebar_transition_width.is_some(),
            state.sidebar_autohide,
            state.sidebar_peek,
        );
        let sidebar = (!state.fullscreen && !put_away).then(|| SidebarModel::capture(state, None));
        let top_bar = (!state.fullscreen).then(|| TopBarModel::capture(state, facts));
        let command_bar = if state.fullscreen { None } else { facts.palette.clone() };
        let site_menu = if state.fullscreen {
            None
        } else {
            facts.site_menu.clone().map(|menu| super::secant_site_menu::SiteMenuModel::place(menu, state.width as f32))
        };
        let landing = facts
            .landing
            .clone()
            .map(|landing| super::secant_landing::LandingModel::capture(landing, theme, state.effective_sidebar_width().into()));
        let agent = AgentOverlayPaint::capture(state, theme);
        let prompts = (!state.fullscreen).then(|| super::secant_surfaces::PromptsModel::capture(state, &facts.prompts));
        Self { sidebar, top_bar, prompts, command_bar, site_menu, landing, draft, width: state.width as f32, scrim, agent, theme: Some(theme_spec(theme)) }
    }
}

/// The Peek URL-strip scrim: the island's top bar dimmed, top corners
/// rounded like the island.
pub(crate) fn scrim_element(scrim: &StripScrim) -> El {
    let r = scrim.radius;
    el().left(scrim.left)
        .top(scrim.top)
        .size(scrim.width, scrim.height)
        .radii([r, r, 0.0, 0.0])
        .fill(paint(scrim.color))
        // Paint only: a click on the dimmed strip is the root's dismiss.
        .pass_through()
}

/// One agent mark: a tinted box with its outline.
fn mark_element(mark: &Mark) -> El {
    let (x, y, w, h) = mark.rect;
    // `rounded_full` is any radius past half the short side; both sides
    // clamp it there.
    let radius = if mark.pill { f32::MAX / 4.0 } else { super::agent_overlay::OUTLINE_RADIUS };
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
    layer.child(stack().left(x).top(y).size(w, h).clip().pass_through().children(agent.marks.iter().map(mark_element)))
}

/// The root: every surface, in z-order.
pub(crate) fn element(cx: &mut Cx, overlay: &OverlayPaint) -> El {
    let mut root = stack().fill_width().fill_height();
    let host = cx.read::<SidebarHost>().0.clone();
    if let Some(host) = &host {
        // The top bar first: Tab walks it before the sidebar (they do not
        // overlap, so paint order is moot).
        if let Some(model) = &overlay.top_bar {
            root = root.child(secant_top_bar::element(cx, model, host));
        }
        if let Some(model) = &overlay.sidebar {
            root = root.child(secant_sidebar::element(cx, model, host, overlay.draft.as_ref()));
        }
        // The cards over the page, under the Peek scrim and the command
        // bar, as GPUI's layer sits.
        if let Some(model) = &overlay.prompts {
            root = root.child(super::secant_surfaces::element(cx, model, host));
        }
    }
    if let Some(scrim) = &overlay.scrim {
        root = root.child(scrim_element(scrim));
    }
    // Landing over the empty island, above the Peek scrim.
    if let (Some(landing), Some(host)) = (&overlay.landing, &host) {
        root = root.child(super::secant_landing::element(cx, landing, host));
    }
    root = root.child(agent_element(&overlay.agent));
    if let (Some(menu), Some(host)) = (&overlay.site_menu, &host) {
        root = root.child(super::secant_site_menu::element(cx, menu, host));
    }
    if let (Some(draft), Some(host)) = (&overlay.draft, &host)
        && let Some(menu) = super::secant_space_draft::menu_layer(cx, draft, host)
    {
        root = root.child(menu);
    }
    if let (Some(palette), Some(host)) = (&overlay.command_bar, &host) {
        root = root.child(secant_command_bar::element(cx, palette, host, overlay.width));
    }
    // Escape discards an open draft wherever the keyboard is, as the GPUI
    // root's key routing puts it first.
    if let (Some(draft), Some(host)) = (&overlay.draft, &host)
        && draft.draft.interactive
    {
        let host = host.clone();
        root = root.shortcut_through("escape", move |_| host.request(secant_sidebar::RootRequest::Draft(super::space_ftux::DraftPress::Cancel)));
    }
    root
}

pub(crate) fn new_ui(scale: f32) -> Ui {
    let mut ui = Ui::new(ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark }, |cx| {
        let paint = cx.read::<OverlayPaint>();
        element(cx, &paint)
    });
    ui.set_rounding(Rounding::DevicePixels { scale });
    ui
}

// ---- input -------------------------------------------------------------------

/// The host's modifier bits (`tangent_gpui.h`: 1 control, 2 alt, 4 shift,
/// 8 command).
pub(crate) fn modifiers(bits: u32) -> Modifiers {
    Modifiers { ctrl: bits & 1 != 0, alt: bits & 2 != 0, shift: bits & 4 != 0, cmd: bits & 8 != 0 }
}

/// One host mouse event (`tangent_gpui_window_handle_mouse`'s arguments)
/// as Secant input; `None` for a kind the host does not send.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mouse_input(kind: u32, x: f64, y: f64, button: u32, bits: u32, clicks: u32, dx: f64, dy: f64) -> Option<Input> {
    let (x, y) = (x as f32, y as f32);
    let button = match button {
        1 => secant::Button::Secondary,
        2 => secant::Button::Middle,
        _ => secant::Button::Primary,
    };
    let clicks = clicks.clamp(1, u8::MAX as u32) as u8;
    let scroll = |phase| Input::Scroll { x, y, dx: dx as f32, dy: dy as f32, precise: true, phase };
    Some(match kind {
        0 => Input::PointerButton { x, y, button, down: true, clicks, modifiers: modifiers(bits) },
        1 => Input::PointerButton { x, y, button, down: false, clicks, modifiers: modifiers(bits) },
        2 => Input::PointerMove { x, y },
        3 => scroll(ScrollPhase::Changed),
        5 => scroll(ScrollPhase::Began),
        6 => scroll(ScrollPhase::Ended),
        7 => scroll(ScrollPhase::Momentum),
        4 => Input::PointerLeave,
        _ => return None,
    })
}

/// A GPUI key name (`tangent_gpui_window_handle_key`) as a Secant key.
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
    /// The sliders button's centre in the last layout: where the site
    /// menu's beak points.
    site_button_x: Option<f32>,
    /// Landing's fresh-field count as the paint shows it, the count the
    /// field took focus for, and whether it held focus at the last frame.
    landing_fresh: Option<u64>,
    landing_focused_for: u64,
    landing_field_focused: bool,
    /// The space draft's opening as the paint shows it, and the opening
    /// its name field took focus for.
    draft_generation: Option<u64>,
    draft_focused_for: u64,
    /// The draft's profile row in the last layout, and its menu's radius.
    draft_profile_row: Option<[f32; 4]>,
    draft_menu_radius: f32,
    /// The host's keyboard focus is on the chrome (Ctrl-F6 and the like):
    /// Tab walks its controls and Escape gives the keyboard back.
    chrome_keyboard: bool,
}

/// secant-kit's command bar panel: its key and corner radius.
const PALETTE_PANEL: &str = "palette";
const PALETTE_RADIUS: f32 = 10.0;
/// secant-kit's top-bar notice pill, inside the bar: its key and radius.
const NOTICE_PILL: &str = "notice";
const NOTICE_RADIUS: f32 = 17.0;
/// secant-kit's site menu panel radius.
const SITE_MENU_RADIUS: f32 = 10.0;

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
fn keyed_geometry(ui: &Ui) -> ChromeGeometry {
    let mut rects: std::collections::HashMap<&str, [f32; 4]> = std::collections::HashMap::new();
    let own = probe_keys::KEYS.iter().map(|key| (*key, ui.rect_of_key(key)));
    let parts = probe_keys::KIT_PARTS.iter().map(|(parent, part, key)| (*key, ui.rect_of_key_in(parent, part)));
    // The bar's pinned extension actions, as many as it shows: the right
    // cluster with the zoom chip and Site settings.
    let pinned = (0..)
        .map(|i| ui.rect_of_key_in(probe_keys::TOP_BAR, &format!("pinned-{i}")))
        .take_while(Option::is_some)
        .map(|rect| (probe_keys::RIGHT_CLUSTER, rect));
    for (key, rect) in own.chain(parts).chain(pinned) {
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
        Self { ui: new_ui(scale), size: (0.0, 0.0), touched: false, zones: None, sidebar: None, theme: None, opening: None, focused_opening: None, glass: None, claims: None, prompt_cards: Vec::new(), find_focus: Vec::new(), find_focused: Vec::new(), card_field_focused: false, site_button_x: None, landing_fresh: None, landing_focused_for: 0, landing_field_focused: false, draft_generation: None, draft_focused_for: 0, draft_profile_row: None, draft_menu_radius: 0.0, chrome_keyboard: false }
    }

    /// Take the window's drag zones: from now on they are cut from this root's
    /// layout and pushed from here.
    pub(crate) fn take_over_drag_zones(&mut self, cell: Rc<RefCell<DragRegionUi>>, bridge: HostBridge) {
        // Nothing has been pushed from this layout yet.
        cell.borrow_mut().last_sent = None;
        let geometry = keyed_geometry(&self.ui);
        self.zones = Some(ChromeZones { cell, bridge, geometry });
    }

    /// Take the window's panel glass: from now on its rect is the frontmost
    /// panel this root shows (none while it shows none).
    pub(crate) fn take_over_glass(&mut self, cell: super::overlay_glass::OverlayGlass, bridge: HostBridge) {
        self.glass = Some((cell, bridge));
        self.publish_glass();
    }

    /// Take the prompt cards' input claims: from now on they are the shown
    /// cards' rects.
    pub(crate) fn take_over_claims(&mut self, cell: Rc<RefCell<super::surfaces::SurfacesUi>>, bridge: HostBridge) {
        // Published once laid out: before that this root shows no card.
        self.claims = Some((cell, bridge));
    }

    /// Each shown card's rect, as the window's input claims.
    fn publish_claims(&self) {
        if let Some((cell, bridge)) = &self.claims {
            let rects = self.prompt_cards.iter().filter_map(|key| self.ui.rect_of_key(key)).collect();
            super::surfaces::publish_claims(cell, bridge, rects);
        }
    }

    /// The frontmost glass panel shown: the command bar's. (The site menu
    /// and the other panels are not ported yet; GPUI's unseen ones are
    /// never published.)
    fn publish_glass(&self) {
        if let Some((cell, bridge)) = &self.glass {
            // The frontmost glass shown: the command bar over the bar's
            // notice, as GPUI's last-recorded probe is.
            let panel = self
                .ui
                .rect_of_key(PALETTE_PANEL)
                .map(|rect| (rect, PALETTE_RADIUS))
                .or_else(|| self.ui.rect_of_key(secant_kit::chrome::SITE_MENU_GLASS).map(|rect| (rect, SITE_MENU_RADIUS)))
                .or_else(|| self.ui.rect_of_key(super::secant_space_draft::MENU).map(|rect| (rect, self.draft_menu_radius)))
                .or_else(|| self.ui.rect_of_key_in(probe_keys::TOP_BAR, NOTICE_PILL).map(|rect| (rect, NOTICE_RADIUS)))
                .or_else(|| self.ui.rect_of_key(super::secant_landing::GLASS).map(|rect| (rect, crate::state::ISLAND_RADIUS)));
            super::overlay_glass::publish(cell, bridge, panel);
        }
    }

    /// Give the sidebar the window's state and bridge to act through.
    pub(crate) fn attach_sidebar(&mut self, state: Rc<RefCell<WindowState>>, bridge: HostBridge) {
        let host = secant_sidebar::Host::new(state, bridge);
        self.ui.provide(SidebarHost(Some(host.clone())));
        // The chrome's drags tap as GPUI's do: a lift, and each new place
        // a drop would land (the drop's own tap is the handler's).
        let feel = host.clone();
        self.ui.provide(secant_kit::chrome::DragHaptics::new(move |_, what| {
            let pattern = match what {
                secant_kit::chrome::DragFeel::Lift => crate::host_event::HapticPattern::Generic,
                secant_kit::chrome::DragFeel::Align => crate::host_event::HapticPattern::Alignment,
            };
            feel.emit(crate::host_event::HostEvent::Haptic { pattern });
        }));
        self.sidebar = Some(host);
    }

    /// What the chrome asked of the frame's root since the last call.
    pub(crate) fn take_requests(&mut self) -> Vec<secant_sidebar::RootRequest> {
        self.sidebar.as_ref().map(|host| host.take_requests()).unwrap_or_default()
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
        if let Some(zones) = &mut self.zones {
            zones.geometry = keyed_geometry(&self.ui);
        }
        self.publish_glass();
        self.publish_claims();
        // A command bar opening takes the keyboard, its text selected.
        if self.opening != self.focused_opening {
            self.focused_opening = match self.opening {
                Some(_) if !self.ui.focus_key(secant_command_bar::FIELD) => None,
                opening => opening,
            };
        }
        self.follow_find_focus();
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
        // Landing's field focused holds the keyboard: the root's claim.
        let on_landing = self.ui.focused_key().is_some_and(|key| key == super::secant_landing::FIELD);
        if on_landing != self.landing_field_focused {
            self.landing_field_focused = on_landing;
            if let Some(host) = &self.sidebar {
                host.request(secant_sidebar::RootRequest::LandingFocused(on_landing));
            }
        }
        self.draft_profile_row = self.ui.rect_of_key(super::secant_space_draft::PROFILE_ROW);
        self.site_button_x = self.ui.rect_of_key_in(probe_keys::TOP_BAR, "site-settings").map(|[x, _, w, _]| x + w / 2.0);
        // A card's field focused holds the keyboard, as GPUI's cards'
        // fields' focus makes their claim.
        let on_field = self.ui.focused_key().is_some_and(|key| key.starts_with(super::secant_surfaces::FIELD_PREFIX));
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
        self.find_focused.retain(|(id, _)| self.find_focus.iter().any(|(live, _)| live == id));
        for (id, serial) in self.find_focus.clone() {
            let seen = self.find_focused.iter().find(|(card, _)| *card == id).map_or(0, |(_, seen)| *seen);
            if serial > seen && self.ui.focus_key(&super::secant_surfaces::find_field_key(id)) {
                self.find_focused.retain(|(card, _)| *card != id);
                self.find_focused.push((id, serial));
            }
        }
    }

    /// A root drawing `tree` instead of the product surfaces (input tests).
    #[cfg(test)]
    pub(crate) fn with_tree(tree: impl Fn() -> El + 'static) -> Self {
        let ui = Ui::new(ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark }, move |_| tree());
        Self { ui, size: (0.0, 0.0), touched: false, zones: None, sidebar: None, theme: None, opening: None, focused_opening: None, glass: None, claims: None, prompt_cards: Vec::new(), find_focus: Vec::new(), find_focused: Vec::new(), card_field_focused: false, site_button_x: None, landing_fresh: None, landing_focused_for: 0, landing_field_focused: false, draft_generation: None, draft_focused_for: 0, draft_profile_row: None, draft_menu_radius: 0.0, chrome_keyboard: false }
    }

    pub(crate) fn ui(&mut self) -> &mut Ui {
        &mut self.ui
    }

    /// Give the tree this tick's paint, and its theme when that changed.
    pub(crate) fn provide(&mut self, paint_spec: OverlayPaint) {
        if let Some(theme) = paint_spec.theme.filter(|theme| Some(*theme) != self.theme) {
            self.ui.set_theme(theme);
            self.theme = Some(theme);
        }
        self.opening = paint_spec.command_bar.as_ref().map(|palette| palette.opened);
        self.prompt_cards = paint_spec.prompts.as_ref().map(|prompts| prompts.keys()).unwrap_or_default();
        self.find_focus = paint_spec.prompts.as_ref().map(|prompts| prompts.find_focus()).unwrap_or_default();
        self.landing_fresh = paint_spec.landing.as_ref().map(|landing| landing.landing.fresh);
        self.draft_menu_radius = paint_spec.draft.as_ref().map_or(0.0, |draft| draft.panel_radius);
        self.draft_generation = paint_spec.draft.as_ref().filter(|draft| draft.draft.interactive).map(|draft| draft.draft.generation);
        let mut paint_spec = paint_spec;
        if let Some(draft) = &mut paint_spec.draft {
            draft.anchor = self.draft_profile_row;
        }
        if let (Some(menu), Some(x)) = (&mut paint_spec.site_menu, self.site_button_x) {
            menu.tip = Some(x - menu.left);
        }
        self.ui.provide(paint_spec);
    }

    /// Lay the current paint out at `size` (points): input hit-tests against
    /// the last frame.
    #[cfg(test)]
    pub(crate) fn layout(&mut self, paint_spec: OverlayPaint, width: f32, height: f32, now: f64) {
        self.size = (width, height);
        self.provide(paint_spec);
        host_frame(&mut self.ui, width as f64, height as f64, now);
        self.laid_out();
    }

    /// Secant runs the handlers an input queued on the next frame: run it
    /// now, still inside the input's dispatch, so their state changes and
    /// host events belong to this input.
    fn settle(&mut self, handled: bool) -> bool {
        self.touched = true;
        let (width, height) = self.size;
        // On the host clock, as the host's frames: input frames move the
        // clock too, never back.
        host_frame(&mut self.ui, width as f64, height as f64, host_now());
        self.laid_out();
        handled
    }

    /// The host's keyboard focus moved onto (`held`) or off the chrome, as
    /// GPUI's root takes it: onto it, the first control takes the keyboard
    /// unless one has it; off it, the control lets it go.
    pub(crate) fn set_chrome_keyboard(&mut self, held: bool) -> bool {
        self.chrome_keyboard = held;
        if held && !self.ui.has_focus() {
            self.ui.focus_first();
        } else if !held && self.ui.has_focus() {
            self.ui.blur();
        }
        self.settle(true)
    }

    /// The window's size in points, which input frames lay out at.
    pub(crate) fn set_size(&mut self, width: f32, height: f32) {
        self.size = (width, height);
    }

    /// Whether input arrived since the last call.
    pub(crate) fn take_touched(&mut self) -> bool {
        std::mem::take(&mut self.touched)
    }

    /// One host mouse event; whether a surface took it. A pointer over no
    /// surface is the page's.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_mouse(&mut self, kind: u32, x: f64, y: f64, button: u32, bits: u32, clicks: u32, dx: f64, dy: f64) -> bool {
        let handled = mouse_input(kind, x, y, button, bits, clicks, dx, dy).is_some_and(|input| self.ui.input(input).yes());
        self.settle(handled)
    }

    /// One host key event; whether a surface took it. An unclaimed printable
    /// key-down is offered as typed text.
    pub(crate) fn handle_key(&mut self, is_down: bool, name: &str, key_char: Option<&str>, bits: u32) -> bool {
        let Some(key) = key(name) else {
            return false;
        };
        let modifiers = modifiers(bits);
        let handled = if !is_down {
            self.ui.input(Input::KeyUp { key, modifiers }).yes()
        } else if self.ui.input(Input::KeyDown { key, modifiers, repeat: false }).yes() {
            true
        } else if self.chrome_keyboard && key == Key::Escape && modifiers == Modifiers::NONE {
            // The keyboard goes back to the page.
            self.ui.blur();
            if let Some(host) = &self.sidebar {
                host.emit(crate::host_event::HostEvent::ChromeFocusReleased);
            }
            true
        } else {
            match key_char {
                Some(text) if !text.is_empty() && !modifiers.cmd && !modifiers.ctrl && !text.chars().any(char::is_control) => {
                    self.ui.input(Input::Commit { text: text.to_string() }).yes()
                }
                _ => false,
            }
        };
        self.settle(handled)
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
fn tick_root(
    root: &mut OverlayRoot,
    schedule: &mut Schedule<OverlayPaint>,
    paint_spec: OverlayPaint,
    now: f64,
    present: impl FnOnce(&mut Ui, f64) -> bool,
) -> Tick {
    if root.take_touched() {
        schedule.invalidate();
    }
    if !schedule.wants(&paint_spec, now) {
        return Tick::Clean;
    }
    root.provide(paint_spec.clone());
    let presented = present(root.ui(), now);
    root.laid_out();
    let wake_in = root.ui().wake_in();
    schedule.done(paint_spec, presented, now, wake_in)
}

pub(crate) struct SecantOverlay {
    root: OverlayRoot,
    schedule: Schedule<OverlayPaint>,
    layer: HostLayer,
    /// The view's other sublayers (GPUI's), hidden while this root shows.
    hidden: Vec<Retained<AnyObject>>,
}

impl SecantOverlay {
    /// Put this root's layer on `view` (the chrome view) above GPUI's, and
    /// hide GPUI's. The host prunes all but the last sublayer of the view
    /// once, right after the window is created, so this is called on a
    /// later tick (see `attach_after_ticks`).
    ///
    /// # Safety
    /// `view` must be the live chrome NSView; it outlives this overlay (the
    /// window's destroy detaches it first).
    pub(crate) unsafe fn attach(view: NonNull<c_void>, width: f64, height: f64, scale: f32) -> Result<Self, String> {
        // Safety: forwarded from the caller.
        let layer = unsafe { HostLayer::attach(view, width, height, scale) }?;
        let mut hidden = Vec::new();
        // Safety: the view is live; its layer and sublayers are CALayers,
        // and hiding one is a plain property write.
        unsafe {
            let view = view.as_ptr().cast::<AnyObject>();
            let host_layer: *mut AnyObject = msg_send![view, layer];
            if !host_layer.is_null() {
                let sublayers: Option<Retained<NSArray<AnyObject>>> = msg_send![host_layer, sublayers];
                for sublayer in sublayers.iter().flat_map(|layers| layers.to_vec()) {
                    if !std::ptr::eq(&*sublayer, layer.layer()) {
                        let _: () = msg_send![&*sublayer, setHidden: true];
                        hidden.push(sublayer);
                    }
                }
            }
        }
        let mut root = OverlayRoot::new(scale);
        root.set_size(width as f32, height as f32);
        Ok(Self { root, schedule: Schedule::default(), layer, hidden })
    }

    pub(crate) fn root(&mut self) -> &mut OverlayRoot {
        &mut self.root
    }

    pub(crate) fn set_size_and_scale(&mut self, width: f64, height: f64, scale: f32) {
        if self.layer.set_size_and_scale(width, height, scale) {
            self.root.set_size(width as f32, height as f32);
            self.root.ui().set_rounding(Rounding::DevicePixels { scale });
            self.schedule.invalidate();
        }
    }

    /// One host tick, after the frame's facts advanced: draw (and so lay out,
    /// which input hit-tests) when the paint changed or a present is owed.
    /// `now` is the host frame's time ([`host_now`]): the Secant clock
    /// runs on it, so every spring, fade and timer moves in the product,
    /// and a frame is drawn whenever the tree asked to wake by then.
    pub(crate) fn tick(&mut self, paint_spec: OverlayPaint, now: f64) -> Tick {
        let Self { root, schedule, layer, .. } = self;
        tick_root(root, schedule, paint_spec, now, |ui, now| layer.present(ui, now))
    }

    /// Show GPUI's layers again and take this one off (window teardown).
    pub(crate) fn detach(self) {
        for layer in &self.hidden {
            // Safety: retained CALayers; a property write.
            unsafe {
                let _: () = msg_send![&**layer, setHidden: false];
            }
        }
        self.layer.detach();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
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
            element: Some(Rect { x: 100.0, y: 80.0, width: 240.0, height: 60.0 }),
            selection: Some(Rect { x: 120.0, y: 300.0, width: 90.0, height: 18.0 }),
        }
    }

    /// A paint with these surfaces on screen: the scrim at half recede and an
    /// agent's cursor, target and selection.
    fn everything() -> OverlayPaint {
        let mut s = state();
        s.peek_recede = 0.5;
        let theme = Theme::default_dark();
        OverlayPaint {
            sidebar: None,
            top_bar: None,
            prompts: None,
            command_bar: None,
            site_menu: None,
            landing: None,
            draft: None,
            width: s.width as f32,
            scrim: super::super::peek_strip_scrim(&theme, s.effective_sidebar_width(), s.width as f32, s.peek_recede),
            agent: AgentOverlayPaint::new(&s, &theme, Some(&driven())),
            theme: None,
        }
    }

    /// These surfaces are paint only (no ids, listeners or input claims): every
    /// click, move, scroll and key over them is the page's.
    #[test]
    fn the_paint_only_surfaces_take_no_input() {
        let paint_spec = everything();
        assert!(paint_spec.scrim.is_some() && paint_spec.agent.marks.len() == 3, "{paint_spec:?}");
        let mut root = OverlayRoot::new(2.0);
        root.layout(paint_spec.clone(), 1280.0, 800.0, host_now());
        let page = paint_spec.agent.page.expect("a page");
        let points = [
            // The cursor mark, the target outline, the selection, the scrim,
            // and bare page.
            (page.0 + 300.0, page.1 + 200.0),
            (page.0 + 101.0, page.1 + 81.0),
            (page.0 + 150.0, page.1 + 305.0),
            (paint_spec.scrim.map(|s| s.left + 40.0).unwrap(), paint_spec.scrim.map(|s| s.top + 10.0).unwrap()),
            (900.0, 600.0),
        ];
        for (x, y) in points {
            let (x, y) = (x as f64, y as f64);
            for kind in [2, 0, 1, 3, 5, 6, 7, 4] {
                assert!(!root.handle_mouse(kind, x, y, 0, 0, 1, 0.0, -4.0), "kind {kind} at ({x}, {y}) is the page's");
            }
            assert!(!root.ui().interactive_at(x as f32, y as f32), "nothing interactive at ({x}, {y})");
        }
        for (name, text) in [("a", Some("a")), ("enter", None), ("escape", None), ("tab", None), ("space", Some(" "))] {
            assert!(!root.handle_key(true, name, text, 0), "{name} is the page's");
            assert!(!root.handle_key(false, name, None, 0), "{name} up is the page's");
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
                el().left(100.0).top(100.0).size(50.0, 30.0).fill(Paint::white(1.0)).on_press(move |_| count.set(count.get() + 1)),
            )
        });
        root.layout(OverlayPaint::default(), 400.0, 300.0, host_now());
        assert!(root.handle_mouse(0, 120.0, 110.0, 0, 0, 1, 0.0, 0.0), "the press lands");
        assert!(root.handle_mouse(1, 120.0, 110.0, 0, 0, 1, 0.0, 0.0), "the release lands");
        assert_eq!(pressed.get(), 1);
        assert!(!root.handle_mouse(0, 300.0, 250.0, 0, 0, 1, 0.0, 0.0), "outside it is the page's");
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
                modifiers: Modifiers { shift: true, cmd: true, ..Modifiers::NONE },
            })
        );
        assert_eq!(
            mouse_input(7, 1.0, 2.0, 0, 0, 0, 3.0, -5.0),
            Some(Input::Scroll { x: 1.0, y: 2.0, dx: 3.0, dy: -5.0, precise: true, phase: ScrollPhase::Momentum })
        );
        assert_eq!(mouse_input(4, 0.0, 0.0, 0, 0, 0, 0.0, 0.0), Some(Input::PointerLeave));
        assert_eq!(mouse_input(9, 0.0, 0.0, 0, 0, 0, 0.0, 0.0), None);
        assert_eq!(key("pagedown"), Some(Key::PageDown));
        assert_eq!(key("space"), Some(Key::Char(' ')));
        assert_eq!(key("k"), Some(Key::Char('k')));
        assert_eq!(key("f13"), None);
        assert_eq!(modifiers(1 | 2), Modifiers { ctrl: true, alt: true, ..Modifiers::NONE });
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
            let json = unsafe { std::ffi::CStr::from_ptr(json) }.to_string_lossy().into_owned();
            let free = ROOT.with(|root| root.borrow().as_ref().is_some_and(|root| root.try_borrow_mut().is_ok()));
            SEEN.with(|seen| seen.borrow_mut().push((json, free)));
        }
        let state = Rc::new(RefCell::new(WindowState::new(400.0, 300.0, std::ptr::null_mut(), Some(host), None)));
        let bridge = super::super::HostBridge::for_window(state);
        let root = OverlayRoot::with_tree(move || {
            let bridge = bridge.clone();
            stack().fill_width().fill_height().child(el().left(10.0).top(10.0).size(40.0, 20.0).fill(Paint::white(1.0)).on_press(
                move |_| bridge.emit(crate::host_event::HostEvent::TransientUiOpened),
            ))
        });
        let overlay = Rc::new(RefCell::new(root));
        ROOT.with(|slot| *slot.borrow_mut() = Some(overlay.clone()));
        overlay.borrow_mut().layout(OverlayPaint::default(), 400.0, 300.0, host_now());
        assert!(dispatch(&overlay, |root| root.handle_mouse(0, 20.0, 20.0, 0, 0, 1, 0.0, 0.0)));
        assert!(dispatch(&overlay, |root| root.handle_mouse(1, 20.0, 20.0, 0, 0, 1, 0.0, 0.0)));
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
            let tick = tick_root(&mut root, &mut schedule, OverlayPaint::default(), now, |ui, now| {
                host_frame(ui, 400.0, 300.0, now);
                seen.push((now, ui.now()));
                true
            });
            assert_eq!(tick, Tick::Presented);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(seen.iter().all(|(host, secant)| host == secant), "the Secant clock is the host's: {seen:?}");
        assert!(seen.windows(2).all(|pair| pair[1].1 > pair[0].1), "the Secant clock moves every frame: {seen:?}");
    }

    #[test]
    fn the_overlay_paint_follows_the_window() {
        let theme = Theme::default_dark();
        let facts = RootFacts::default();
        let mut s = state();
        let rest = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!((rest.scrim, rest.agent), (None, AgentOverlayPaint::default()), "nothing receded, no tab driven");
        assert_eq!(rest.sidebar, Some(SidebarModel::capture(&s, None)), "the sidebar shows the window's facts");
        assert_eq!(rest.top_bar, Some(TopBarModel::capture(&s, &facts)), "the top bar shows the window's facts");
        s.peek_recede = 0.25;
        let receded = OverlayPaint::capture(&s, &theme, &facts);
        assert!(receded.scrim.is_some_and(|scrim| scrim.color.a > 0.0));
        s.sidebar_collapsed = true;
        let collapsed = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!(collapsed.sidebar, None, "a collapsed sidebar is not drawn");
        assert!(collapsed.top_bar.is_some_and(|bar| bar.sidebar_collapsed), "the bar offers to show it");
        s.fullscreen = true;
        let fullscreen = OverlayPaint::capture(&s, &theme, &facts);
        assert_eq!((fullscreen.scrim, fullscreen.sidebar, fullscreen.top_bar), (None, None, None), "fullscreen paints no chrome");
    }

    thread_local! {
        static ZONES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    extern "C" fn zones_host(_: *mut c_void, json: *const std::ffi::c_char) {
        let json = unsafe { std::ffi::CStr::from_ptr(json) }.to_string_lossy().into_owned();
        ZONES.with(|zones| zones.borrow_mut().push(json));
    }

    /// The drag zones are cut from the root's own layout.
    #[test]
    fn the_drag_zones_come_from_the_shown_roots_layout() {
        use super::super::drag_regions::{DragZoneLayout, compute_drag_zones, probe_keys};
        let state = Rc::new(RefCell::new(WindowState::new(1280.0, 800.0, std::ptr::null_mut(), Some(zones_host), None)));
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
                el().key(probe_keys::TOGGLE_BUTTON).left(80.0).top(6.0).size(24.0, 24.0),
                el().key(probe_keys::SIDEBAR_CONTENT).left(8.0).top(top.get()).size(224.0, 300.0),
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
            });
            crate::host_event::HostEvent::WindowDragZones { zones }.to_json().expect("zones serialise")
        };
        root.push_drag_zones(false);
        root.push_drag_zones(false);
        assert_eq!(ZONES.with(|zones| zones.borrow().clone()), vec![expect(60.0)], "pushed once, from Secant's rects");

        // The layout moves: the zones follow it.
        content_top.set(90.0);
        root.layout(OverlayPaint::default(), 1280.0, 800.0, host_now());
        root.push_drag_zones(false);
        assert_eq!(ZONES.with(|zones| zones.borrow().last().cloned()), Some(expect(90.0)));

        // Fullscreen paints no chrome: no zones.
        root.push_drag_zones(true);
        assert!(ZONES.with(|zones| zones.borrow().last().is_some_and(|zone| zone.contains("\"zones\":[]"))));
    }
}
