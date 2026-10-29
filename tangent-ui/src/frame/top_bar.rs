//! The top bar: frame gutter (loading pill) + page-coloured URL strip.
//! In Peek source the gutter is omitted: the Peek card's top edge IS its nav
//! bar, coloured by the Peek page.
//!
//! The bar is its own child entity ([`TopBar`], E4 of the entity split): it
//! owns the loading-pill clock/fade state that used to live on
//! [`BrowserFrame`] and renders the gutter, nav cluster, stealth URL, zoom
//! chip, reader toggle, and site-menu button. Everything it displays
//! (url_text, can_go_back/forward, zoom, the displayed
//! contents' loading flag, the active tab's reader flag, empty_state) normally
//! comes from host-pushed [`WindowState`] data read through the shared state
//! Rc. While the root-owned space draft is open, one pure projection replaces
//! those page facts with blank/disabled draft chrome. Nav/zoom/reader clicks
//! go straight to the host via the bridge; the palette and the root-owned
//! site-menu overlay are reached through [`TopBarEvent`]s the parent routes.
//! The parent positions the bar (the absolute wrapper in the root render) and
//! mirrors the site menu's open state into [`TopBar::set_site_menu_held`] so
//! the button shows pressed while the overlay is up.

use super::page_identity::{PageIdentity, SiteMarker, project_page_identity};
use super::*;
use crate::host_event::{AnchorRect, HostEvent, PageInfoSubject};

/// Events the bar emits to its parent frame (`cx.subscribe_in` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum TopBarEvent {
    /// The stealth URL was clicked: open the command palette (a sibling
    /// entity only the root can reach) in Navigate mode.
    OpenPalette,
    /// The site-menu button was clicked: toggle the root-owned page-controls
    /// overlay (menus.rs). The parent flips it and mirrors the new state back
    /// via [`TopBar::set_site_menu_held`].
    ToggleSiteMenu,
    /// The inline expand button (shown while the sidebar is collapsed, first
    /// slot of the nav cluster) was clicked: the parent runs the same
    /// animated toggle as the chrome button / Cmd+S.
    ToggleSidebar,
}

impl gpui::EventEmitter<TopBarEvent> for TopBar {}

/// Which page's chrome this bar is.
///
/// A Peek gets this same component, so its URL bar and the window's cannot
/// drift apart.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TopBarSource {
    /// The viewport's ordinary displayed tab.
    Window,
    /// The attached Peek's own page and its own navigation history.
    Peek,
}

/// The top bar: the frame gutter with the floating loading pill, and the URL
/// row that caps the page-coloured content card.
pub(super) struct TopBar {
    /// Shared per-window state — read for the host-pushed URL/nav/zoom/tab
    /// data the bar displays. Never the root entity handle: the root may
    /// update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
    /// Root-owned ephemeral create-space state. It is read only to project a
    /// blank draft top bar; it never enters WindowState or emits to the host.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// Loading pill: stamped while the active tab loads (fade-in + width
    /// oscillation), and briefly after (fade-out).
    pill_clock: AnimClock,
    pill_fade_out: Option<std::time::Instant>,
    /// Display mirror of the root's `site_menu_open` (the overlay itself
    /// stays root-owned in menus.rs). The parent writes it on every
    /// open/close so the button shows held while the menu is up.
    site_menu_held: bool,
    /// Copy-link feedback: stamped when the URL lands on the clipboard.
    /// Drives both the link→check glyph morph and the "Link copied" toast;
    /// cleared by [`TopBar::copy_frame`] once the toast has faded.
    copied_at: Option<std::time::Instant>,
    /// Notify loop behind the copy feedback (morph + toast).
    copy_clock: AnimClock,
    /// Host notice: the latest cancelled profile deletion. The window
    /// bar shows each `BrowserState::profile_deletion_refused` generation
    /// once, as a pill under the copy toast.
    seen_refusal_generation: u64,
    notice: Option<(String, std::time::Instant)>,
    notice_clock: AnimClock,
    /// Last host load-start epoch consumed by the breathing pill.
    seen_loading_generation: u64,
    /// When the current load started. The reload glyph becomes a STOP X only
    /// once a load has outlived the twirl, which makes that swap one-way per
    /// load instead of a race between two independently-timed facts.
    load_started_at: Option<std::time::Instant>,
    /// Last host reload-start epoch consumed by the reload twirl.
    seen_reload_generation: u64,
    /// Button held: when the press started. The glyph winds while held.
    reload_pressed: Option<std::time::Instant>,
    /// Released (or a reload this button did not initiate): when the tail
    /// started, and the angle it started from.
    reload_release: Option<(std::time::Instant, f32)>,
    /// Notify loop and timestamp behind the reload twirl.
    reload_clock: AnimClock,
    /// The window-drag dead-zone probe cell (frame/drag_regions.rs), shared
    /// with the root. This bar's paint probes record the gutter, strip, and
    /// cluster bounds; the strip's dead space between them becomes window
    /// drag handles.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// Whose page this bar shows. Set once at construction; the root builds
    /// one bar per source.
    source: TopBarSource,
}

struct TopBarProjection {
    /// The pill's label and security marker for the page this bar names.
    page: PageIdentity,
    /// Whether clicking the marker opens page info. Only the window bar's:
    /// a Peek's bar offers no verbs on the page behind it, and its page info
    /// would need the Peek's identity on the request.
    marker_interactive: bool,
    /// The whole URL, for assistive technology; the pill shows the trimmed
    /// `page.label`.
    address: String,
    can_go_back: bool,
    can_go_forward: bool,
    zoom: i32,
    active_is_loading: bool,
    loading_generation: u64,
    reload_generation: u64,
    reader_active: bool,
    sidebar_collapsed: bool,
    pinned_actions: Vec<crate::state::ExtensionAction>,
    page_actions_visible: bool,
    url_interactive: bool,
    reload_enabled: bool,
}

/// The URL pill's size caps. Between them it is sized by its content.
const URL_PILL_MIN: gpui::Pixels = px(104.0);
const URL_PILL_MAX: gpui::Pixels = px(520.0);
/// The copy-link glyph, smaller than the nav cluster's 16px: a secondary
/// action attached to the pill, not a peer of back/forward/reload.
const COPY_GLYPH: gpui::Pixels = px(13.0);

/// How long the release tail runs.
const RELOAD_TAIL_S: f32 = 0.56;

/// Whether the reload button is currently the STOP button.
///
/// One fact, and it only moves one way per load: has this load outlived the
/// twirl? A load with no recorded start (already in flight when this bar first
/// rendered) is past it by definition.
fn reload_shows_stop(loading: bool, load_elapsed_s: Option<f32>) -> bool {
    loading && load_elapsed_s.is_none_or(|elapsed| elapsed >= RELOAD_TAIL_S)
}

/// The wind a reload with no press behind it starts from: what ~50ms of hold
/// would have reached, so the keyboard and the button twirl alike.
const UNHELD_WIND_DEG: f32 = 24.0;

/// The release tail: carry ~18° past wherever the wind-up reached (140ms),
/// then settle back to exactly 0 (420ms).
///
/// Ending at 0 is the property that matters. A tail that stops short leaves
/// the glyph standing crooked, which is how a twirl becomes a bug report.
fn reload_tail_angle(from: f32, elapsed_s: f32) -> f32 {
    const OVERSHOOT: f32 = 18.0;
    if elapsed_s < 0.14 {
        from + OVERSHOOT * eased_out_cubic(elapsed_s / 0.14)
    } else {
        (from + OVERSHOOT) * (1.0 - eased_out_cubic((elapsed_s - 0.14) / 0.42))
    }
}

/// Produce only the chrome facts that the currently presented viewport may
/// expose. While a draft is open none of the committed page's URL, history,
/// load/reload, reader, zoom, extension, or collapse state crosses this seam.
fn project_top_bar(
    state: &WindowState,
    draft_open: bool,
    source: TopBarSource,
) -> TopBarProjection {
    if source == TopBarSource::Peek {
        // A Peek's bar shows the Peek's OWN facts (its zoom included) and
        // offers only the verbs that make sense against its own history.
        // Page actions, reader and the extension row belong to the
        // viewport's displayed tab; a
        // Peek is not that tab, and projecting them here would let a click in
        // the preview act on the page behind it.
        let Some(peek) = state.peek.as_ref() else {
            return TopBarProjection {
                page: PageIdentity::EMPTY,
                marker_interactive: false,
                address: String::new(),
                can_go_back: false,
                can_go_forward: false,
                zoom: 100,
                active_is_loading: false,
                loading_generation: 0,
                reload_generation: 0,
                reader_active: false,
                sidebar_collapsed: false,
                pinned_actions: Vec::new(),
                page_actions_visible: false,
                url_interactive: false,
                reload_enabled: false,
            };
        };
        return TopBarProjection {
            page: project_page_identity(&peek.url, peek.security_level),
            marker_interactive: false,
            address: peek.url.clone(),
            can_go_back: peek.can_go_back,
            can_go_forward: peek.can_go_forward,
            // The zoom of the page this viewport shows is the Peek's only
            // while the host says so (the Peek is attached).
            zoom: if state.zoom_on_peek { state.zoom_percent } else { 100 },
            active_is_loading: peek.is_loading,
            loading_generation: 0,
            reload_generation: 0,
            reader_active: false,
            sidebar_collapsed: false,
            pinned_actions: Vec::new(),
            page_actions_visible: false,
            url_interactive: false,
            reload_enabled: true,
        };
    }
    if draft_open {
        return TopBarProjection {
            page: PageIdentity::EMPTY,
            marker_interactive: false,
            address: String::new(),
            can_go_back: false,
            can_go_forward: false,
            zoom: 100,
            active_is_loading: false,
            loading_generation: 0,
            reload_generation: 0,
            reader_active: false,
            sidebar_collapsed: false,
            pinned_actions: Vec::new(),
            page_actions_visible: false,
            url_interactive: false,
            reload_enabled: false,
        };
    }

    let active_tab = state
        .active_tab_id
        .as_ref()
        .and_then(|key| state.tabs.iter().find(|tab| &tab.key == key));
    TopBarProjection {
        page: if state.empty_state {
            PageIdentity::EMPTY
        } else {
            project_page_identity(&state.url_text, state.security_level)
        },
        address: if state.empty_state {
            String::new()
        } else {
            state.url_text.clone()
        },
        marker_interactive: true,
        can_go_back: state.can_go_back,
        can_go_forward: state.can_go_forward,
        // The window's page is behind an attached Peek; the zoom the host
        // pushes is then the Peek's, shown on the Peek bar.
        zoom: if state.zoom_on_peek { 100 } else { state.zoom_percent },
        // The frame-gutter loading pill is the VIEWPORT's "something here is
        // loading": the displayed page, or the attached Peek the user is
        // looking at. The strip below stays
        // the window page's own (URL, nav, colour).
        active_is_loading: state.displayed_is_loading
            || state.peek.as_ref().is_some_and(|peek| peek.is_loading),
        loading_generation: state.displayed_loading_generation,
        reload_generation: state.displayed_reload_generation,
        reader_active: active_tab.map(|tab| tab.is_reader).unwrap_or(false),
        sidebar_collapsed: state.sidebar_collapsed,
        pinned_actions: state
            .extension_actions
            .iter()
            .filter(|action| action.pinned)
            .cloned()
            .collect(),
        page_actions_visible: true,
        url_interactive: true,
        reload_enabled: true,
    }
}

/// The strip surface a bar of `source` may paint.
fn strip_surface_for(
    source: TopBarSource,
    draft_open: bool,
    empty_state: bool,
    url_bar_color: Option<gpui::Hsla>,
    peek_strip_color: Option<gpui::Hsla>,
) -> PageCardSurface {
    match source {
        TopBarSource::Peek => PageCardSurface::Web(peek_strip_color),
        TopBarSource::Window if draft_open || empty_state => PageCardSurface::Glass,
        TopBarSource::Window => PageCardSurface::Web(url_bar_color),
    }
}

/// The host load/reload epochs a bar of `source` may CONSUME into its
/// `seen_*` counters.
///
/// They are the window's page facts, so the Peek bar gets zeros — matching
/// the zeros its projection carries. Reading the window's stream from the
/// Peek bar (the draft branch assigns these wholesale) left its counters
/// ahead of its own projection, and the wrap-around difference on the next
/// frame read as a phantom load.
fn host_epochs_for(source: TopBarSource, loading: u64, reload: u64) -> (u64, u64) {
    match source {
        TopBarSource::Window => (loading, reload),
        TopBarSource::Peek => (0, 0),
    }
}

/// The three verbs the bar's nav cluster can send.
#[derive(Clone, Copy)]
enum NavVerb {
    Back,
    Forward,
    Reload,
}

impl TopBar {
    /// Send a nav verb to the page THIS bar belongs to.
    ///
    /// The window's verbs act on whatever the viewport displays and need no
    /// target. A Peek's do: it is an additional presentation over a favourite,
    /// so an untargeted `NavBack` from a Peek's bar would walk the favourite's
    /// history instead — the preview's back button silently navigating the
    /// page behind it. Each Peek command therefore carries its complete
    /// identity and generation, and a stale one is rejected rather than
    /// applied to whatever is displayed now.
    fn emit_nav(&self, verb: NavVerb) {
        let peek = match self.source {
            TopBarSource::Window => None,
            TopBarSource::Peek => self.state.borrow().peek.clone(),
        };
        let event = match (self.source, peek) {
            (TopBarSource::Window, _) => match verb {
                NavVerb::Back => HostEvent::NavBack,
                NavVerb::Forward => HostEvent::NavForward,
                NavVerb::Reload => HostEvent::NavReload,
            },
            // A Peek bar with no attached Peek has nothing to command. It can
            // render for a frame during teardown; it must not fall back to the
            // window's verbs.
            (TopBarSource::Peek, None) => return,
            (TopBarSource::Peek, Some(peek)) => {
                let generation = peek.generation;
                let profile_key = peek.anchor.profile_key().to_string();
                let anchor_tab_id = peek.anchor.uuid().to_string();
                let peek_tab_id = peek.peek_tab_id.to_string();
                match verb {
                    NavVerb::Back => HostEvent::PeekNavBack {
                        generation,
                        profile_key,
                        anchor_tab_id,
                        peek_tab_id,
                    },
                    NavVerb::Forward => HostEvent::PeekNavForward {
                        generation,
                        profile_key,
                        anchor_tab_id,
                        peek_tab_id,
                    },
                    NavVerb::Reload => HostEvent::PeekNavReload {
                        generation,
                        profile_key,
                        anchor_tab_id,
                        peek_tab_id,
                    },
                }
            }
        };
        self.bridge.emit(event);
    }

    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        source: TopBarSource,
    ) -> Self {
        TopBar {
            source,
            state,
            space_draft,
            theme,
            bridge,
            drag_regions,
            pill_clock: AnimClock::new(),
            pill_fade_out: None,
            site_menu_held: false,
            copied_at: None,
            copy_clock: AnimClock::new(),
            // A window opened after a cancellation does not replay it.
            seen_refusal_generation: crate::state::BROWSER.with(|browser| {
                browser
                    .borrow()
                    .profile_deletion_refused
                    .as_ref()
                    .map_or(0, |refused| refused.generation)
            }),
            notice: None,
            notice_clock: AnimClock::new(),
            seen_loading_generation: 0,
            load_started_at: None,
            seen_reload_generation: 0,
            reload_pressed: None,
            reload_release: None,
            reload_clock: AnimClock::new(),
        }
    }

    /// Parent-written mirror of the site menu's open state (dedups, so every
    /// open/close call path may write unconditionally).
    pub(super) fn set_site_menu_held(&mut self, held: bool, cx: &mut Context<Self>) {
        if self.site_menu_held != held {
            self.site_menu_held = held;
            cx.notify();
        }
    }

    /// Loading-pill state machine: stamp on load-start, arm the fade-out on
    /// load-end, clear after the fade. Returns `(opacity, width_fraction)`
    /// while the pill is visible.
    fn pill_frame(
        &mut self,
        active_is_loading: bool,
        load_started: bool,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32)> {
        if load_started {
            self.pill_clock.stamp(cx);
            self.pill_fade_out = None;
        }
        if active_is_loading {
            self.pill_fade_out = None;
            if self.pill_clock.started().is_none() {
                self.pill_clock.stamp(cx);
            }
        } else if self.pill_clock.started().is_some() && self.pill_fade_out.is_none() {
            self.pill_fade_out = Some(std::time::Instant::now());
        }
        let reduced = self.pill_clock.reduced();
        if let Some(out) = self.pill_fade_out
            && (reduced || out.elapsed().as_millis() > 260)
        {
            self.pill_clock.clear_stamp();
            self.pill_fade_out = None;
        }
        let pill: Option<(f32, f32)> = self.pill_clock.started().map(|started| {
            if reduced {
                // Reduce Motion: a steady bar for as long as the page loads.
                return (1.0, 0.32);
            }
            let t = started.elapsed().as_secs_f32();
            let fade_in = (t * 5.0).min(1.0);
            let fade_out = self
                .pill_fade_out
                .map(|out| 1.0 - (out.elapsed().as_secs_f32() * 4.0).min(1.0))
                .unwrap_or(1.0);
            // Length breathes between ~22% and ~42% of the island width.
            let frac = 0.32 + 0.10 * (t * 2.4).sin();
            (fade_in * fade_out, frac)
        });
        if pill.is_none() {
            self.pill_clock.stop();
        } else if !reduced {
            self.pill_clock
                .ensure_running(cx, |view| view.pill_clock.started().is_some());
        }
        pill
    }

    /// Copy-feedback state machine, driven by `copied_at`. Returns
    /// `(glyph_morph, toast)`: `glyph_morph` is the link→check crossfade
    /// fraction (`None` once the glyph has settled back to the link), `toast`
    /// is `(opacity, rise_px)` for the "Link copied" pill (`None` after it
    /// fades). Clears `copied_at` when both are done.
    fn copy_frame(&mut self, cx: &mut Context<Self>) -> (Option<f32>, Option<(f32, f32)>) {
        // Toast: 150ms in, hold to 1.65s, 250ms out => 1.9s total (the glyph
        // morph — 150ms in, hold to 1.2s, 150ms back — ends earlier).
        const TOTAL_S: f32 = 1.9;
        if let Some(at) = self.copied_at
            && at.elapsed().as_secs_f32() >= TOTAL_S
        {
            self.copied_at = None;
        }
        let Some(at) = self.copied_at else {
            self.copy_clock.stop();
            return (None, None);
        };
        self.copy_clock
            .ensure_running(cx, |view| view.copied_at.is_some());
        let t = at.elapsed().as_secs_f32();
        let glyph = (t < 1.35).then(|| {
            if t < 1.2 {
                eased_out_cubic(t / 0.15)
            } else {
                1.0 - eased_out_cubic((t - 1.2) / 0.15)
            }
        });
        let opacity = if t < 1.65 {
            eased_out_cubic(t / 0.15)
        } else {
            1.0 - eased_out_cubic((t - 1.65) / 0.25)
        };
        // Entry slide: starts 6px high, settles onto its rest position.
        let rise = 6.0 * (1.0 - eased_out_cubic(t / 0.15));
        (glyph, Some((opacity, rise)))
    }

    /// Host-notice state machine: takes a new refusal generation, then
    /// returns `(text, opacity, rise_px)` for the pill until it fades. Long
    /// enough to read a sentence: 150ms in, hold to 5.75s, 250ms out. With no
    /// transient notice, an unreadable catalog holds its standing notice.
    fn notice_frame(&mut self, cx: &mut Context<Self>) -> Option<(String, f32, f32)> {
        const TOTAL_S: f32 = 6.0;
        if self.source == TopBarSource::Window {
            let fresh = crate::state::BROWSER.with(|browser| {
                let browser = browser.borrow();
                browser
                    .profile_deletion_refused
                    .as_ref()
                    .filter(|refused| refused.generation != self.seen_refusal_generation)
                    .map(|refused| {
                        (
                            refused.generation,
                            crate::state::profile_deletion_refused_message(
                                refused,
                                &browser.profiles,
                            ),
                        )
                    })
            });
            if let Some((generation, text)) = fresh {
                self.seen_refusal_generation = generation;
                self.notice = Some((text, std::time::Instant::now()));
            }
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= TOTAL_S)
        {
            self.notice = None;
        }
        let Some((text, at)) = &self.notice else {
            self.notice_clock.stop();
            return None;
        };
        let (text, t) = (text.clone(), at.elapsed().as_secs_f32());
        self.notice_clock
            .ensure_running(cx, |view| view.notice.is_some());
        let opacity = if t < 5.75 {
            eased_out_cubic(t / 0.15)
        } else {
            1.0 - eased_out_cubic((t - 5.75) / 0.25)
        };
        let rise = 6.0 * (1.0 - eased_out_cubic(t / 0.15));
        Some((text, opacity, rise))
    }

    fn held_angle(pressed: std::time::Instant) -> f32 {
        90.0 * eased_out_cubic(pressed.elapsed().as_secs_f32() / 0.5)
    }

    /// Reload twirl, driven by the PRESS.
    ///
    /// This is the original behaviour, restored. It was replaced (7d12552,
    /// "always-complete twirl") by a host-epoch-driven full 360° turn, and two
    /// things went wrong at once: a turn is not a twirl, and the host epoch it
    /// now depended on never arrived, because the reload classification was
    /// being read before it was written (see DisplayedLoadingObserver). The
    /// visible result was no animation at all, then -- once that was fixed --
    /// a full spin. Neither was ever the design.
    ///
    /// A press needs nothing from Chromium, which is the real reason to drive
    /// it this way: the acknowledgement of a click cannot be broken by a
    /// navigation-classification bug. The host epoch still gets a twirl, for
    /// reloads this button did not initiate (Cmd+R, the menu, the page), but
    /// it is no longer the only path to one.
    ///
    /// Completion is time-latched throughout, so releasing early or the load
    /// stopping immediately cannot truncate the tail.
    fn reload_frame(&mut self, new_epochs: u64, cx: &mut Context<Self>) -> Option<f32> {
        fn keep_running(view: &mut TopBar) -> bool {
            view.reload_pressed.is_some() || view.reload_release.is_some()
        }
        if cx.reduce_motion() {
            // Reduce Motion: the glyph stays upright; the press still reloads.
            self.reload_release = None;
            self.reload_clock.stop();
            return None;
        }
        if new_epochs > 0 && !keep_running(self) {
            // A reload this button did not initiate (Cmd+R, the menu, the
            // page). There is no press to wind it, so it starts from the angle
            // a FLICK of the button would have reached -- otherwise the
            // keyboard gets only the bare overshoot and reads as a twitch
            // beside the same command from the mouse.
            self.reload_release = Some((std::time::Instant::now(), UNHELD_WIND_DEG));
        }
        if let Some((released, from)) = self.reload_release {
            let r = released.elapsed().as_secs_f32();
            if r < RELOAD_TAIL_S {
                self.reload_clock.ensure_running(cx, keep_running);
                return Some(reload_tail_angle(from, r));
            }
            self.reload_release = None;
        }
        if let Some(pressed) = self.reload_pressed {
            self.reload_clock.ensure_running(cx, keep_running);
            return Some(Self::held_angle(pressed));
        }
        self.reload_clock.stop();
        None
    }

    /// Shared release path (`on_mouse_up` in the button, `on_mouse_up_out` for
    /// a drag that leaves it): hand the wound angle to the tail.
    /// Copy the whole URL (the same source the palette's "Copy Current URL"
    /// uses), then morph link to check and raise the toast.
    fn copy_url(&mut self, cx: &mut Context<Self>) {
        let url = self.state.borrow().url_text.clone();
        if url.is_empty() {
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.copied_at = Some(std::time::Instant::now());
        cx.notify();
    }

    fn end_reload_press(&mut self, cx: &mut Context<Self>) {
        if let Some(pressed) = self.reload_pressed.take() {
            self.reload_release = Some((std::time::Instant::now(), Self::held_angle(pressed)));
            cx.notify();
        }
    }
}

fn zoom_indicator(
    zoom: i32,
    theme: &Theme,
    ink: crate::theme::StripInk,
    cx: &mut Context<TopBar>,
) -> impl IntoElement {
    div()
        .id("zoom-indicator")
        .role(gpui::Role::Button)
        .aria_label(format!("Zoom {zoom}%, reset"))
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(6.0))
        .rounded(theme.radius.sm)
        .cursor_pointer()
        .text_size(theme.text.section_header)
        .text_color(ink.muted)
        .hover(move |s| s.bg(ink.hover_fill).text_color(ink.text))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, _| {
                this.bridge.emit(HostEvent::ZoomReset);
            }),
        )
        .child(format!("{zoom}%"))
        .map(|button| {
            components::chrome_control(
                button,
                components::activation(cx, |this, _, _| {
                    this.bridge.emit(HostEvent::ZoomReset)
                }),
            )
        })
}

impl Render for TopBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Scoped borrows, cloned out: no RefCell borrow may live across the
        // listeners built below.
        let theme = self.theme.borrow().clone();
        let draft_open = self.space_draft.borrow().is_presented();
        let (projection, strip_surface, host_loading_generation, host_reload_generation) = {
            let state = self.state.borrow();
            let (loading_epoch, reload_epoch) = host_epochs_for(
                self.source,
                state.displayed_loading_generation,
                state.displayed_reload_generation,
            );
            (
                project_top_bar(&state, draft_open, self.source),
                page_card_surface(
                    &theme,
                    strip_surface_for(
                        self.source,
                        draft_open,
                        state.empty_state,
                        state.url_bar_color,
                        state.peek.as_ref().and_then(|peek| peek.strip_color),
                    ),
                ),
                loading_epoch,
                reload_epoch,
            )
        };
        let TopBarProjection {
            page,
            marker_interactive,
            address,
            can_go_back,
            can_go_forward,
            zoom,
            active_is_loading,
            loading_generation,
            reload_generation,
            reader_active,
            sidebar_collapsed,
            pinned_actions,
            page_actions_visible,
            url_interactive,
            reload_enabled,
        } = projection;
        let PageIdentity {
            label: url_text,
            marker,
        } = page;

        // A draft has no page feedback. Drop any in-flight pill/spin/copy
        // animation immediately, while consuming the host epochs privately so
        // discarding the draft does not replay hidden page activity.
        let (pill, copy_glyph, copy_toast, reload_angle) = if draft_open {
            self.pill_clock.stop();
            self.pill_fade_out = None;
            self.copied_at = None;
            self.copy_clock.stop();
            self.reload_pressed = None;
            self.reload_release = None;
            self.reload_clock.stop();
            self.seen_loading_generation = host_loading_generation;
            self.seen_reload_generation = host_reload_generation;
            (None, None, None, None)
        } else {
            // Loading pill: while the ACTIVE tab loads, a thin pill floats in
            // the top frame gutter — fades in, oscillates, then fades out.
            let new_load_cycles = loading_generation.wrapping_sub(self.seen_loading_generation);
            self.seen_loading_generation = loading_generation;
            if new_load_cycles > 0 {
                self.load_started_at = Some(std::time::Instant::now());
            } else if !active_is_loading {
                self.load_started_at = None;
            }
            let new_reload_epochs = reload_generation.wrapping_sub(self.seen_reload_generation);
            self.seen_reload_generation = reload_generation;
            let pill = self.pill_frame(active_is_loading, new_load_cycles > 0, cx);
            let (copy_glyph, copy_toast) = self.copy_frame(cx);
            let reload_angle = self.reload_frame(new_reload_epochs, cx);
            (pill, copy_glyph, copy_toast, reload_angle)
        };
        // An app fact, not page feedback: it shows over a draft too.
        let notice = self.notice_frame(cx);

        // Drag-zone probe hygiene: the copy-link button only exists when
        // there is a URL; clear its probe on the frames that don't build it
        // (a paint probe can never clear itself), so the dead-zone walk
        // doesn't cut around a button that is no longer there.
        {
            let mut regions = self.drag_regions.borrow_mut();
            if url_text.is_empty() {
                regions.copy_button = None;
            }
            if !page_actions_visible {
                regions.right_cluster = None;
            }
        }

        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        // The WINDOW strip rides the island's live Peek recede; the gutter and
        // its loading pill above it stay put. The
        // recede is tick-written into the shared state by the frame's clock;
        // read here, never computed. The Peek bar has no recede (it IS the
        // card's top edge).
        let strip_recede = match self.source {
            TopBarSource::Window => {
                px(crate::state::PEEK_RECEDE_INSET * self.state.borrow().peek_recede)
            }
            TopBarSource::Peek => px(0.0),
        };
        // The gutter remains frame. The strip is the opaque page surface or
        // the exact Landing/draft glass material, and that resolved surface
        // alone selects the ink pole.
        let ink = theme.strip_ink(strip_surface);

        // Top frame gutter above the strip; the loading pill floats inside
        // it. Full width inside the parent's right-frame-edge inset. No fill
        //: the frame material behind the gutter is the
        // underlay's full-window fill for the window bar, and the Peek
        // card's glass bar box for the Peek bar — a translucent band painted
        // here as well would double that material's alpha.
        let mut gutter = div()
            .w_full()
            .h(edge)
            .flex()
            .items_center()
            .justify_center()
            // Drag-zone probe: the gutter's only occupant is the
            // (non-interactive) loading pill, so the whole band is a window
            // drag handle.
            .relative()
            .child(drag_regions::drag_region_probe(
                self.drag_regions.clone(),
                drag_regions::DragProbe::Gutter,
            ));
        if let Some((opacity, frac)) = pill {
            gutter = gutter.child(
                div()
                    .h(px(3.0))
                    .w(gpui::relative(frac))
                    .rounded_full()
                    .bg(theme.text_primary.alpha(0.85 * opacity)),
            );
        }

        // The URL row is the page card's cap. Only its outer top corners round;
        // its bottom edge meets content as one square, gapless seam.
        let strip = div()
            .id("top-bar")
            .role(gpui::Role::Toolbar)
            .aria_label(match self.source {
                TopBarSource::Window => "Navigation",
                TopBarSource::Peek => "Peek navigation",
            })
            .tab_group()
            .mt(strip_recede)
            .h(bar_height)
            .bg(strip_surface)
            .rounded_tl(theme.metrics.island_radius)
            .rounded_tr(theme.metrics.island_radius)
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .px(theme.space.md)
            // Drag-zone probes: the strip's own bounds plus each occupied
            // cluster below; the gaps between clusters become window drag
            // handles (frame/drag_regions.rs).
            .relative()
            .child(drag_regions::drag_region_probe(
                self.drag_regions.clone(),
                drag_regions::DragProbe::Strip,
            ))
            // Nav cluster, built here (not `components::nav_buttons_ink`)
            // because the reload button carries the press-spin transform:
            // same icon_button_ink primitives, same order/gap. While the
            // sidebar is COLLAPSED the traffic lights are hidden (the host
            // hides them for content bounds x <= 8) and the chrome
            // "sidebar-toggle" button is gone too — the expand affordance
            // moves INLINE here as the cluster's first button, so no
            // left-padding clearance is needed anymore.
            .child({
                let expand = sidebar_collapsed.then(|| {
                    components::chrome_control(
                        components::icon_button_ink(
                            "sidebar-expand",
                            "Show sidebar",
                            crate::icons::PANEL_LEFT,
                            &theme,
                            true,
                            ink,
                        ),
                        components::activation(cx, |_, _, cx| cx.emit(TopBarEvent::ToggleSidebar)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.emit(TopBarEvent::ToggleSidebar);
                        }),
                    )
                });
                let mut back = components::icon_button_ink(
                    "nav-back",
                    "Back",
                    crate::icons::CHEVRON_LEFT,
                    &theme,
                    can_go_back,
                    ink,
                );
                if can_go_back {
                    back = components::chrome_control(
                        back,
                        components::activation(cx, |this, _, _| this.emit_nav(NavVerb::Back)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.emit_nav(NavVerb::Back)),
                    );
                }
                let mut forward = components::icon_button_ink(
                    "nav-forward",
                    "Forward",
                    crate::icons::CHEVRON_RIGHT,
                    &theme,
                    can_go_forward,
                    ink,
                );
                if can_go_forward {
                    forward = components::chrome_control(
                        forward,
                        components::activation(cx, |this, _, _| this.emit_nav(NavVerb::Forward)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.emit_nav(NavVerb::Forward)),
                    );
                }
                // Reload: X (stop) while the page loads, except while a
                // host-driven full-turn latch owns the reload glyph. The
                // epoch comes from a primary-main-frame DidStartNavigation
                // reload classification carried through DidStartLoading.
                // Stop-X, decided from ONE fact that only moves one way per
                // load: has this load outlived the twirl?
                //
                // It used to be `loading && !twirl_running`, and those two
                // change several frames apart -- so a Cmd+R (where the host
                // epoch lands after loading goes true) rendered X, then the
                // twirl started and it snapped back to the arrow, then the
                // twirl ended and it snapped to X again. Three glyph changes
                // for one keypress. Gating on elapsed time instead makes the
                // swap monotone: arrow through the whole twirl, then X if the
                // page is still going, and never back until the load ends.
                let show_stop = reload_shows_stop(
                    active_is_loading,
                    self.load_started_at.map(|at| at.elapsed().as_secs_f32()),
                );
                let group = "icon-btn";
                let reload_ink = if reload_enabled {
                    ink.text.alpha(0.78)
                } else {
                    theme.text_disabled
                };
                let mut glyph = crate::icons::icon(
                    if show_stop {
                        crate::icons::X
                    } else {
                        crate::icons::ROTATE_CW
                    },
                    px(16.0),
                    reload_ink,
                );
                if reload_enabled {
                    glyph = glyph.group_hover(group, move |style| style.text_color(ink.text));
                }
                if let Some(reload_angle) = reload_angle.filter(|angle| *angle != 0.0) {
                    glyph = glyph.with_transformation(Transformation::rotate(percentage(
                        reload_angle / 360.0,
                    )));
                }
                let mut reload = div()
                    .id("nav-reload")
                    .role(gpui::Role::Button)
                    .aria_label(if show_stop { "Stop" } else { "Reload" })
                    .aria_disabled(!reload_enabled)
                    .group(group)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme.radius.sm)
                    .child(glyph);
                if reload_enabled {
                    reload = components::chrome_control(
                        reload,
                        components::activation(cx, |this, _, _| this.emit_nav(NavVerb::Reload)),
                    );
                    reload = reload
                        .cursor_pointer()
                        .hover(move |style| style.bg(ink.hover_fill))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.emit_nav(NavVerb::Reload);
                                // The twirl is the GESTURE's, not the
                                // navigation's: it winds while held and
                                // releases on the way up, so the
                                // acknowledgement of a click cannot be lost to
                                // anything happening downstream in Chromium.
                                this.reload_pressed = Some(std::time::Instant::now());
                                cx.notify();
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.end_reload_press(cx)),
                        )
                        // A press that drags off the button still releases:
                        // otherwise the glyph stays wound at its held angle.
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.end_reload_press(cx)),
                        );
                }
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    // Drag-zone probe: the nav cluster's bounds (including
                    // the inline expand button while collapsed) are cut out
                    // of the strip's drag zones.
                    .relative()
                    .child(drag_regions::drag_region_probe(
                        self.drag_regions.clone(),
                        drag_regions::DragProbe::NavCluster,
                    ))
                    .children(expand)
                    .child(back)
                    .child(forward)
                    .child(reload)
            })
            // Stealth URL: quiet text sized to its own content, brightening
            // on hover; clicking opens the palette in Navigate mode.
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child({
                        let mut url_bar = div()
                            .id("url-bar")
                            .min_w(URL_PILL_MIN)
                            .max_w(URL_PILL_MAX)
                            .h(px(26.0))
                            .pl(px(6.0))
                            .pr(px(12.0))
                            // One line always: in a narrow strip (the Peek
                            // card at its 1/3 start size) the host would
                            // otherwise wrap onto a second line inside the
                            // 26px pill; it truncates.
                            .whitespace_nowrap()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .rounded(theme.radius.full)
                            .overflow_hidden()
                            // Drag-zone probe: the pill itself is a click
                            // target (opens the palette); the flex_1 dead
                            // space either side of it drags the window.
                            .relative()
                            .child(drag_regions::drag_region_probe(
                                self.drag_regions.clone(),
                                drag_regions::DragProbe::UrlPill,
                            ))
                            // Copy link lives INSIDE the pill, at its left.
                            // As a sibling it sat a fixed gap from the pill's
                            // EDGE while the text stayed centred in the pill's
                            // minimum width, so the space between icon and
                            // text grew as the URL got shorter. Inside, one
                            // content run is measured and centred together and
                            // the spacing is constant at every length.
                            //
                            // It writes the FULL url (WindowState.url_text —
                            // the same source the palette's "Copy Current URL"
                            // uses; the pill shows page_identity's short
                            // label), then morphs link→check and raises the
                            // toast.
                            .children((!url_text.is_empty()).then(|| {
                                let group = "copy-link";
                                let button = div()
                                    .id("copy-link")
                                    .group(group)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .size(px(18.0))
                                    .rounded(theme.radius.xs)
                                    // Drag-zone probe; the render-side clear
                                    // above handles the empty-URL frames where
                                    // this button is not built.
                                    .relative()
                                    .child(drag_regions::drag_region_probe(
                                        self.drag_regions.clone(),
                                        drag_regions::DragProbe::CopyButton,
                                    ))
                                    .cursor_pointer()
                                    .hover(move |style| style.bg(ink.hover_fill))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            // Nested inside the pill now, so
                                            // stop the click reaching the
                                            // palette-open handler underneath.
                                            cx.stop_propagation();
                                            this.copy_url(cx);
                                        }),
                                    );
                                let button = components::chrome_control(
                                    button.role(gpui::Role::Button).aria_label("Copy link"),
                                    components::activation(cx, |this, _, cx| this.copy_url(cx)),
                                );
                                match copy_glyph {
                                    // At rest: a plain link glyph with the
                                    // standard group-hover brighten.
                                    None => button.child(
                                        crate::icons::icon(
                                            crate::icons::LINK,
                                            COPY_GLYPH,
                                            ink.text.alpha(0.78),
                                        )
                                        .group_hover(group, move |style| {
                                            style.text_color(ink.text)
                                        }),
                                    ),
                                    // Mid-feedback: link and check stacked,
                                    // opacity crossfaded (colors pinned for the
                                    // morph; hover recolor resumes when it
                                    // settles).
                                    Some(f) => button.child(
                                        div()
                                            .relative()
                                            .size(COPY_GLYPH)
                                            .child(div().absolute().inset_0().child(
                                                crate::icons::icon(
                                                    crate::icons::LINK,
                                                    COPY_GLYPH,
                                                    ink.text.alpha(0.78 * (1.0 - f)),
                                                ),
                                            ))
                                            .child(div().absolute().inset_0().child(
                                                crate::icons::icon(
                                                    crate::icons::CHECK,
                                                    COPY_GLYPH,
                                                    ink.text.alpha(0.90 * f),
                                                ),
                                            )),
                                    ),
                                }
                            }))
                            // The security marker sits directly before the
                            // label it qualifies. Words for the two warnings
                            // (a glyph alone is easy to miss and says nothing
                            // about why); the window bar's opens page info for
                            // the page that bar names, hung from the marker.
                            .children(marker.map(|marker| {
                                let (glyph, color) = match marker {
                                    SiteMarker::Secure => (crate::icons::LOCK, ink.muted),
                                    SiteMarker::File => (crate::icons::FILE, ink.muted),
                                    SiteMarker::NotSecure => {
                                        (crate::icons::TRIANGLE_ALERT, ink.muted)
                                    }
                                    SiteMarker::Dangerous => {
                                        (crate::icons::TRIANGLE_ALERT, ink.text)
                                    }
                                };
                                let mut chip = div()
                                    .id("site-marker")
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(4.0))
                                    .h(px(18.0))
                                    .px(px(2.0))
                                    .rounded(theme.radius.xs)
                                    .child(crate::icons::icon(glyph, COPY_GLYPH, color))
                                    .children(marker.label().map(|words| {
                                        div()
                                            .text_size(theme.text.url_text)
                                            .text_color(color)
                                            .child(words)
                                    }));
                                if marker_interactive {
                                    chip = chip
                                        .cursor_pointer()
                                        .hover(move |style| style.bg(ink.hover_fill))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                |this, event: &gpui::MouseDownEvent, _, cx| {
                                                    // Inside the pill: keep the
                                                    // click from opening the
                                                    // palette underneath.
                                                    cx.stop_propagation();
                                                    const SIDE: f32 = 18.0;
                                                    this.bridge.emit(
                                                        HostEvent::SiteSettingsRequested {
                                                            page: Some(PageInfoSubject::Window),
                                                            anchor: Some(AnchorRect {
                                                                x: (f32::from(event.position.x)
                                                                    - SIDE / 2.0)
                                                                    .round(),
                                                                y: (f32::from(event.position.y)
                                                                    - SIDE / 2.0)
                                                                    .round(),
                                                                w: SIDE,
                                                                h: SIDE,
                                                            }),
                                                        },
                                                    );
                                                },
                                            ),
                                        );
                                }
                                chip
                            }))
                            .child({
                                // The address as assistive technology reads
                                // it: the whole URL, not the trimmed host.
                                let mut text = div()
                                    .id("url-text")
                                    .role(gpui::Role::TextInput)
                                    .aria_label("Address")
                                    .aria_placeholder("Search or enter address")
                                    .min_w(px(0.0))
                                    .overflow_hidden()
                                    .text_size(theme.text.url_text)
                                    .text_color(ink.muted)
                                    .child(if url_text.is_empty() {
                                        "Search or enter address".to_string()
                                    } else {
                                        url_text.clone()
                                    });
                                if !address.is_empty() {
                                    text = text.aria_value(address.clone());
                                }
                                if url_interactive {
                                    text = components::chrome_control(
                                        text,
                                        components::activation(cx, |_, _, cx| {
                                            cx.emit(TopBarEvent::OpenPalette)
                                        }),
                                    );
                                }
                                text
                            });
                        if url_interactive {
                            url_bar = url_bar
                                .cursor_pointer()
                                .hover(move |s| s.bg(ink.hover_fill).text_color(ink.text))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(TopBarEvent::OpenPalette);
                                    }),
                                );
                        }
                        url_bar
                    }),
            )
            // With no right cluster (the Peek bar: no page actions), an
            // invisible mirror of the nav cluster keeps the URL centred in
            // the strip — the flex centre is between the clusters, so an
            // empty right side shifted the URL right.
            // The Peek's zoom indicator sits at the mirror's trailing edge,
            // inside its width, so it never moves the URL.
            .children((!page_actions_visible).then(|| {
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.xs)
                            .invisible()
                            .children((0..3).map(|_| div().size(px(28.0)))),
                    )
                    .children((zoom != 100).then(|| {
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .child(zoom_indicator(zoom, &theme, ink, cx))
                    }))
            }))
            // Page controls are absent while the viewport presents a draft:
            // no zoom, reader, extension, or site-menu affordance may imply
            // that the committed page is still live underneath.
            .children(page_actions_visible.then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    // Drag-zone probe: the right control cluster (zoom chip /
                    // reader / site menu) is cut out of the strip's zones.
                    .relative()
                    .child(drag_regions::drag_region_probe(
                        self.drag_regions.clone(),
                        drag_regions::DragProbe::RightCluster,
                    ))
                    .children((zoom != 100).then(|| zoom_indicator(zoom, &theme, ink, cx)))
                    .child({
                        let btn = components::chrome_control(
                            components::icon_button_ink(
                                "reader-toggle",
                                "Reader mode",
                                crate::icons::BOOK_OPEN,
                                &theme,
                                true,
                                ink,
                            )
                            .aria_toggled(if reader_active {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            }),
                            components::activation(cx, |this, _, _| {
                                this.bridge.emit(HostEvent::ReaderToggle)
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, _| {
                                this.bridge.emit(HostEvent::ReaderToggle);
                            }),
                        );
                        if reader_active {
                            // Held fill from strip ink; the glyph's own
                            // group-hover ink stays correct (P0-1: was
                            // white-based space ink on the page strip).
                            btn.bg(ink.active_fill)
                        } else {
                            btn
                        }
                    })
                    // Chromium-pinned extension actions sit immediately left
                    // of the page-controls menu. The click rect uses the same
                    // top-down window coordinates as menu-invoked actions, so
                    // the host's existing movable Views anchor positions both.
                    .children(pinned_actions.into_iter().map(|action| {
                        let id = action.id.clone();
                        let context_id = action.id.clone();
                        let button_size = 28.0;
                        let mut button = div()
                            .id(ElementId::Name(format!("pinned-ext-{}", action.id).into()))
                            .role(gpui::Role::Button)
                            .aria_label(action.title.clone())
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(button_size))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(move |style| style.bg(ink.hover_fill))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::ExtensionActionClicked {
                                        id: id.clone(),
                                        x: (f32::from(event.position.x) - button_size / 2.0)
                                            .round(),
                                        y: (f32::from(event.position.y) - button_size / 2.0)
                                            .round(),
                                        w: button_size,
                                        h: button_size,
                                    });
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::ExtensionContextRequested {
                                        id: context_id.clone(),
                                    });
                                }),
                            );
                        button = if let Some(png) = &action.icon_png {
                            button.child(img(png.clone()).size(px(17.0)).rounded(theme.radius.xs))
                        } else {
                            button.child(crate::icons::icon(
                                crate::icons::PUZZLE,
                                px(15.0),
                                ink.text.alpha(0.78),
                            ))
                        };
                        if !action.badge.is_empty() {
                            button = button.child(
                                div()
                                    .absolute()
                                    .right(px(0.0))
                                    .bottom(px(1.0))
                                    .min_w(px(12.0))
                                    .h(px(12.0))
                                    .px(px(2.0))
                                    .rounded_full()
                                    .bg(theme.badge_bg)
                                    .text_size(px(7.0))
                                    .text_color(theme.badge_text)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(action.badge),
                            );
                        }
                        button
                    }))
                    .child({
                        let mut button = components::chrome_control(
                            components::icon_button_ink(
                                "site-menu",
                                "Site settings",
                                crate::icons::SLIDERS,
                                &theme,
                                true,
                                ink,
                            )
                            .aria_expanded(self.site_menu_held),
                            components::activation(cx, |_, _, cx| {
                                cx.emit(TopBarEvent::ToggleSiteMenu)
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.emit(TopBarEvent::ToggleSiteMenu);
                            }),
                        );
                        if self.site_menu_held {
                            button = button.bg(ink.active_fill);
                        }
                        button
                    })
            }));

        // "Link copied" toast: a rounded pill at the window's top-right, just
        // below the strip. Absolute within the bar's wrapper (which spans to
        // the window's right edge); nothing is clipped since neither wrapper
        // hides overflow, and overlays below the strip are established
        // grammar (the site menu draws there too). Menu-row scale (13px
        // label, MENU_ROW_HEIGHT pill) — the toast is a focal confirmation,
        // not chrome furniture.
        //
        // Glass: the pill sits over the native page layer but is not a
        // registered native overlay-glass surface. A dedicated AppKit panel
        // for a 1.9s toast costs more than it shows, so its GPUI blur samples
        // only GPUI pixels and otherwise lands on the luma-clamped scrim
        // fallback; menu_glass's tint/grade keeps it legible over any page.
        let toast = copy_toast.map(|(opacity, rise)| {
            div()
                .absolute()
                .top(edge + bar_height + px(10.0 - rise))
                .right(px(12.0))
                .opacity(opacity)
                .child(
                    components::menu_surface(&theme)
                        .rounded(theme.radius.full)
                        .h(px(components::MENU_ROW_HEIGHT))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .text_size(px(components::MENU_ROW_TEXT))
                        .text_color(theme.text_primary)
                        .child(crate::icons::icon(
                            crate::icons::CHECK,
                            px(15.0),
                            theme.accent,
                        ))
                        .child("Link copied"),
                )
        });

        // Host notice: the same pill grammar, one row under the copy toast
        // when both are up, with the info glyph instead of the check.
        let notice_top = edge
            + bar_height
            + px(10.0)
            + if toast.is_some() {
                px(components::MENU_ROW_HEIGHT + 8.0)
            } else {
                px(0.0)
            };
        let notice = notice.map(|(text, opacity, rise)| {
            div()
                .absolute()
                .top(notice_top - px(rise))
                .right(px(12.0))
                .opacity(opacity)
                .child(
                    components::menu_surface(&theme)
                        .rounded(theme.radius.full)
                        .h(px(components::MENU_ROW_HEIGHT))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .text_size(px(components::MENU_ROW_TEXT))
                        .text_color(theme.text_primary)
                        .child(crate::icons::icon(
                            crate::icons::INFO,
                            px(15.0),
                            theme.text_secondary,
                        ))
                        .child(text),
                )
        });

        // The Peek bar has NO gutter: the Peek card's top edge IS its nav
        // bar. The window
        // bar keeps the frame gutter (loading pill) above its strip, and
        // that ONE pill is the viewport's loading indicator for the Peek too
        // (`project_top_bar`: the window bar's `active_is_loading` includes
        // an attached Peek's) — same place, same clock, same fade, in the
        // frame above the card, which no scrim dims.
        let has_gutter = self.source == TopBarSource::Window;
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(has_gutter.then_some(gutter))
            .child(strip)
            .children(toast)
            .children(notice)
    }
}

#[cfg(test)]
mod tests {
    use super::{PageIdentity, TopBarSource, project_top_bar};
    use crate::frame::{PageCardSurface, page_card_surface};
    use crate::state::{ExtensionAction, Tab, WindowState};
    use crate::theme::Theme;

    #[test]
    fn draft_projection_exposes_no_committed_page_state() {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        let tab_id = uuid::Uuid::new_v4();
        let key = crate::state::TabKey::new(crate::state::ProfileKey::new("test-profile"), tab_id);
        state.active_tab_id = Some(key.clone());
        state.tabs.push(Tab {
            key,
            title: "Previous page".into(),
            url: "https://tangent.place/private/path".into(),
            favicon_png: None,
            is_pinned: false,
            is_loading: true,
            is_audible: true,
            is_muted: false,
            split_group: 0,
            is_reader: true,
            space_id: uuid::Uuid::new_v4(),
        });
        state.url_text = "https://tangent.place/private/path".into();
        state.can_go_back = true;
        state.can_go_forward = true;
        state.zoom_percent = 175;
        state.displayed_is_loading = true;
        state.displayed_loading_generation = 41;
        state.displayed_reload_generation = 17;
        state.sidebar_collapsed = true;
        state.extension_actions.push(ExtensionAction {
            id: "previous-page-extension".into(),
            title: "Previous page action".into(),
            icon_png: None,
            badge: "1".into(),
            has_popup: true,
            pinned: true,
        });

        let page = project_top_bar(&state, false, TopBarSource::Window);
        assert_eq!(page.page.label, "tangent.place");
        assert!(page.can_go_back && page.can_go_forward);
        assert_eq!(page.zoom, 175);
        assert!(page.active_is_loading);
        assert!(page.reader_active);
        assert_eq!(page.pinned_actions.len(), 1);

        let draft = project_top_bar(&state, true, TopBarSource::Window);
        assert_eq!(draft.page, PageIdentity::EMPTY);
        assert!(!draft.marker_interactive);
        assert!(!draft.can_go_back);
        assert!(!draft.can_go_forward);
        assert_eq!(draft.zoom, 100);
        assert!(!draft.active_is_loading);
        assert_eq!(draft.loading_generation, 0);
        assert_eq!(draft.reload_generation, 0);
        assert!(!draft.reader_active);
        assert!(!draft.sidebar_collapsed);
        assert!(draft.pinned_actions.is_empty());
        assert!(!draft.page_actions_visible);
        assert!(!draft.url_interactive);
        assert!(!draft.reload_enabled);
    }

    /// The zoom the host pushes is the page the viewport shows: the
    /// attached Peek's while the host says so, and then the Peek bar shows
    /// the indicator and the window bar, whose page is behind the Peek,
    /// shows none. Otherwise the window bar shows it and the Peek bar none.
    #[test]
    fn the_zoom_indicator_is_on_the_bar_of_the_page_that_zoomed() {
        let mut state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        state.peek = Some(crate::state::PeekSnapshot {
            generation: 1,
            anchor: crate::state::TabTarget::parse(
                crate::state::ProfileKey::new("profile"),
                uuid::Uuid::new_v4(),
            )
            .unwrap(),
            peek_tab_id: uuid::Uuid::new_v4(),
            title: String::new(),
            url: "https://peek.test/".into(),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            can_go_back: false,
            can_go_forward: false,
            origin: None,
            is_opening: false,
            strip_color: None,
            origin_snapshot: None,
            security_level: crate::state::SecurityLevel::Neutral,
        });
        state.zoom_percent = 150;

        state.zoom_on_peek = true;
        assert_eq!(project_top_bar(&state, false, TopBarSource::Peek).zoom, 150);
        assert_eq!(project_top_bar(&state, false, TopBarSource::Window).zoom, 100);

        state.zoom_on_peek = false;
        assert_eq!(project_top_bar(&state, false, TopBarSource::Peek).zoom, 100);
        assert_eq!(project_top_bar(&state, false, TopBarSource::Window).zoom, 150);
    }

    /// The Peek bar never wears window facts (ledger B): not the displayed
    /// page's strip colour, not the empty-state Glass override, and not the
    /// window's load/reload epoch streams. Each of these is a fact about the
    /// page BEHIND the preview. It wears its OWN page's colour (the Peek
    /// page's strip colour), neutral when unknown — never Glass.
    #[test]
    fn the_peek_bar_paints_its_own_page_colour_and_consumes_no_window_epochs() {
        use super::{TopBarSource, host_epochs_for, strip_surface_for};
        let page_colour = gpui::hsla(0.61, 0.84, 0.42, 1.0);
        let peek_colour = gpui::hsla(0.12, 0.40, 0.70, 1.0);
        let page = Some(page_colour);
        let peek_page = Some(peek_colour);

        // Window bar: page colour when a page shows, Glass on empty/draft;
        // the Peek's colour never reaches it.
        assert!(matches!(
            strip_surface_for(TopBarSource::Window, false, false, page, peek_page),
            PageCardSurface::Web(Some(c)) if c == page_colour
        ));
        assert!(matches!(
            strip_surface_for(TopBarSource::Window, false, true, page, peek_page),
            PageCardSurface::Glass
        ));

        // Peek bar: its own page colour regardless of the window's page or
        // empty state; neutral (Web(None), never Glass) when unknown.
        for empty_state in [false, true] {
            assert!(
                matches!(
                    strip_surface_for(TopBarSource::Peek, false, empty_state, page, peek_page),
                    PageCardSurface::Web(Some(c)) if c == peek_colour
                ),
                "empty_state {empty_state}: the Peek bar wears the Peek page's colour"
            );
            assert!(
                matches!(
                    strip_surface_for(TopBarSource::Peek, false, empty_state, page, None),
                    PageCardSurface::Web(None)
                ),
                "empty_state {empty_state}: unknown Peek colour is neutral, not Glass"
            );
        }

        // Epoch streams: the window bar consumes the host's, the Peek bar
        // consumes zeros — the values its own projection carries, so its
        // counters can never run ahead and wrap into a phantom load.
        assert_eq!(host_epochs_for(TopBarSource::Window, 41, 17), (41, 17));
        assert_eq!(host_epochs_for(TopBarSource::Peek, 41, 17), (0, 0));
    }

    #[test]
    fn real_page_surface_forces_host_colour_opaque() {
        let theme = Theme::default_dark();
        let page = gpui::hsla(0.61, 0.84, 0.42, 0.37);
        let actual_page = page_card_surface(&theme, PageCardSurface::Web(Some(page)));
        assert_eq!(actual_page.h, page.h);
        assert_eq!(actual_page.s, page.s);
        assert_eq!(actual_page.l, page.l);
        assert_eq!(actual_page.a, 1.0, "real-page strip is always opaque");
    }

    /// The reload glyph TWIRLS; it does not spin. A full turn shipped briefly
    /// (7d12552) and reads as a second progress indicator competing with the
    /// loading pill.
    #[test]
    fn the_reload_tail_returns_to_exactly_square() {
        // A tail that stops short leaves the glyph permanently crooked.
        assert!(
            super::reload_tail_angle(0.0, super::RELOAD_TAIL_S).abs() < 1e-4,
            "tail from rest must end at 0"
        );
        assert!(
            super::reload_tail_angle(90.0, super::RELOAD_TAIL_S).abs() < 1e-4,
            "tail from a full wind-up must end at 0 too"
        );
    }

    #[test]
    fn a_reload_this_button_did_not_start_twirls_only_a_little() {
        // Cmd+R / menu / page-driven reloads start the tail from rest, so the
        // whole excursion is the overshoot: a nudge, not a rotation.
        let mut peak: f32 = 0.0;
        for step in 0..=100 {
            let angle = super::reload_tail_angle(0.0, super::RELOAD_TAIL_S * step as f32 / 100.0);
            assert!(angle >= -1e-4, "the twirl never runs backwards: {angle}");
            peak = peak.max(angle);
        }
        assert!(
            (18.0..=19.0).contains(&peak),
            "an un-wound twirl should peak at the overshoot alone, got {peak}"
        );
    }

    #[test]
    fn holding_the_button_winds_further_than_a_flick() {
        // The gesture is what animates: a flick barely turns, a deliberate
        // hold winds toward 90.
        let flick = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(40),
        );
        let held = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(400),
        );
        assert!(flick < 25.0, "a flick must stay tiny, got {flick}");
        assert!(held > flick * 2.0, "holding must wind further, got {held}");
        assert!(held <= 90.0, "the wind-up caps at 90, got {held}");
    }

    #[test]
    fn the_stop_glyph_swaps_once_per_load_and_never_back() {
        // The report: one Cmd+R produced three glyph changes -- X, then the
        // arrow when the twirl finally started, then X again when it ended.
        // The old rule was `loading && !twirl_running`, and those two facts
        // change several frames apart, so every interleaving was reachable.
        assert!(
            !super::reload_shows_stop(false, None),
            "an idle page is never the stop button"
        );
        assert!(
            !super::reload_shows_stop(true, Some(0.0)),
            "the arrow holds through the twirl, whatever the twirl is doing"
        );
        assert!(
            !super::reload_shows_stop(true, Some(super::RELOAD_TAIL_S - 0.01)),
            "still the arrow one frame before the twirl is due to end"
        );
        assert!(
            super::reload_shows_stop(true, Some(super::RELOAD_TAIL_S)),
            "a load that outlives the twirl becomes the stop button"
        );
        assert!(
            super::reload_shows_stop(true, None),
            "a load already in flight when the bar first rendered is past it"
        );

        // Monotone across a whole load: once it flips it stays flipped.
        let mut flips = 0;
        let mut previous = super::reload_shows_stop(true, Some(0.0));
        for step in 0..=200 {
            let current = super::reload_shows_stop(true, Some(step as f32 * 0.02));
            if current != previous {
                flips += 1;
                previous = current;
            }
        }
        assert_eq!(flips, 1, "the glyph must change exactly once during a load");
    }

    #[test]
    fn a_keyboard_reload_twirls_as_far_as_a_click() {
        // Cmd+R has no press to wind it. Starting its tail from rest gave it
        // the bare overshoot, which reads as a twitch beside the same command
        // issued with the mouse.
        let flick = super::TopBar::held_angle(
            std::time::Instant::now() - std::time::Duration::from_millis(50),
        );
        assert!(
            (super::UNHELD_WIND_DEG - flick).abs() < 6.0,
            "the un-pressed wind should match a flick of the button: {} vs {flick}",
            super::UNHELD_WIND_DEG
        );
    }
}
