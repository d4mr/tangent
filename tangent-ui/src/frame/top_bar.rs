//! The top bar: frame gutter (loading pill) + page-coloured URL strip.
//! In Peek source the gutter is omitted: the Peek card's top edge IS its nav
//! bar, coloured by the Peek page.
//!
//! The bar is its own child entity ([`TopBar`], E4 of the entity split): it
//! owns the loading-pill clock/fade state that used to live on
//! [`BrowserFrame`] and renders the gutter, nav cluster, stealth URL, zoom
//! chip, and site-menu button. Everything it displays
//! (url_text, can_go_back/forward, zoom, the displayed
//! contents' loading flag, empty_state) normally
//! comes from host-pushed [`WindowState`] data read through the shared state
//! Rc. While the root-owned space draft is open, one pure projection replaces
//! those page facts with blank/disabled draft chrome. Nav/zoom clicks
//! go straight to the host via the bridge; the palette and the root-owned
//! site-menu overlay are reached through [`TopBarEvent`]s the parent routes.
//! The parent positions the bar (the absolute wrapper in the root render) and
//! mirrors the site menu's open state into [`TopBar::set_site_menu_held`] so
//! the button shows pressed while the overlay is up.

use super::page_identity::{ADDRESS_PLACEHOLDER, PageIdentity, SiteMarker, project_page_identity};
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
    /// A pinned extension action was clicked: the root runs it, and its
    /// popup hangs under the button, whose right edge is `right`.
    RunExtensionAction { id: String, right: gpui::Pixels },
}

impl gpui::EventEmitter<TopBarEvent> for TopBar {}

/// How a bar's controls show this frame. The window bar's fade out as a Peek
/// recedes the window (their opacity); the Peek bar's fade in over
/// [`anim::FADE_MS`] from the frame its card settles and the live bar first
/// renders, keyed by the Peek's generation so every Peek replays it. The URL
/// label never fades: the in-motion facsimile already shows it in place.
#[derive(Clone, Copy)]
enum Reveal {
    Window(f32),
    Peek(u64),
}

impl Reveal {
    fn apply<E: IntoElement + Styled + 'static>(self, element: E, name: &'static str) -> gpui::AnyElement {
        match self {
            Reveal::Window(opacity) => element.opacity(opacity).into_any_element(),
            Reveal::Peek(_) => self.glyph(element, name, 1.0),
        }
    }

    /// A glyph inside the URL pill at `base` opacity: still in the window
    /// bar (the Peek card covers it), arriving with the controls in the Peek
    /// bar.
    fn glyph<E: IntoElement + Styled + 'static>(
        self,
        element: E,
        name: &'static str,
        base: f32,
    ) -> gpui::AnyElement {
        match self {
            Reveal::Window(_) => element.opacity(base).into_any_element(),
            Reveal::Peek(generation) => element
                .with_animation(
                    ElementId::Name(format!("peek-bar-{name}-{generation}").into()),
                    Animation::new(Duration::from_millis(anim::FADE_MS as u64))
                        .with_easing(anim::eased_out_cubic),
                    move |element, t| element.opacity(base * t),
                )
                .into_any_element(),
        }
    }
}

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
    /// Display mirror of the root's `site_menu.is_open()` (the overlay itself
    /// stays root-owned in menus.rs). The parent writes it on every
    /// open/close so the button shows held while the menu is up.
    site_menu_held: bool,
    /// Copy-link feedback: stamped when the URL lands on the clipboard. The
    /// pill itself says "Copied" (the confirmation appears where the click
    /// was, not in a toast across the window); cleared by
    /// [`TopBar::copy_frame`] once the pill has turned back.
    copied_at: Option<std::time::Instant>,
    /// Notify loop behind the copy feedback.
    copy_clock: AnimClock,
    /// Back/forward glyphs lean the way they go while pressed and settle on
    /// release. Retargetable, so a quick double press never snaps.
    back_nudge: Nudge,
    forward_nudge: Nudge,
    nudge_clock: AnimClock,
    /// Host notice: the latest cancelled profile deletion. The window
    /// bar shows each `BrowserState::profile_deletion_refused` generation
    /// once, as a pill below the strip.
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
    overlay_glass: super::overlay_glass::OverlayGlass,
    /// Whose page this bar shows. Set once at construction; the root builds
    /// one bar per source.
    source: TopBarSource,
}

pub(super) struct TopBarProjection {
    /// The pill's label and security marker for the page this bar names.
    pub(super) page: PageIdentity,
    /// Whether clicking the marker opens page info. Only the window bar's:
    /// a Peek's bar offers no verbs on the page behind it, and its page info
    /// would need the Peek's identity on the request.
    pub(super) marker_interactive: bool,
    /// The whole URL, for assistive technology; the pill shows the trimmed
    /// `page.label`.
    pub(super) address: String,
    pub(super) can_go_back: bool,
    pub(super) can_go_forward: bool,
    pub(super) zoom: i32,
    pub(super) active_is_loading: bool,
    pub(super) loading_generation: u64,
    pub(super) reload_generation: u64,
    pub(super) sidebar_collapsed: bool,
    pub(super) pinned_actions: Vec<crate::state::ExtensionAction>,
    pub(super) page_actions_visible: bool,
    /// Whether there is a page to name and act on. Not on an empty space:
    /// Landing's own field is the one place to type there (the bar saying
    /// "Search or enter address" above it said it twice), and reload and the
    /// site menu would act on nothing.
    pub(super) page_shown: bool,
    pub(super) url_interactive: bool,
    pub(super) reload_enabled: bool,
}

impl TopBarProjection {
    /// A bar with no page: nothing to name and no verbs.
    fn blank() -> Self {
        Self {
            page: PageIdentity::EMPTY,
            marker_interactive: false,
            address: String::new(),
            can_go_back: false,
            can_go_forward: false,
            zoom: 100,
            active_is_loading: false,
            loading_generation: 0,
            reload_generation: 0,
            sidebar_collapsed: false,
            pinned_actions: Vec::new(),
            page_actions_visible: false,
            page_shown: false,
            url_interactive: false,
            reload_enabled: false,
        }
    }
}

/// The URL pill's size caps. Between them it is sized by its content.
const URL_PILL_MIN: gpui::Pixels = px(104.0);
const URL_PILL_MAX: gpui::Pixels = px(520.0);
/// The copy-link glyph, smaller than the nav cluster's 16px: a secondary
/// action attached to the pill, not a peer of back/forward/reload.
const COPY_GLYPH: gpui::Pixels = px(13.0);

/// The URL pill's content run: its padding, the gap between items, the copy
/// button and the marker chip's horizontal padding around its glyph.
const URL_PILL_PAD_L: f32 = 6.0;
const URL_PILL_PAD_R: f32 = 12.0;
const URL_RUN_GAP: f32 = 6.0;
const COPY_BUTTON: f32 = 18.0;
const MARKER_PAD: f32 = 2.0;

/// The room the URL pill's centred run takes before and after its label:
/// what the Peek's in-motion facsimile reserves so its label lands where the
/// live bar's does. A marker's warning words are not counted.
pub(super) fn url_run_padding(has_url: bool, has_marker: bool) -> (f32, f32) {
    let copy = if has_url { COPY_BUTTON + URL_RUN_GAP } else { 0.0 };
    let marker = if has_marker {
        MARKER_PAD * 2.0 + f32::from(COPY_GLYPH) + URL_RUN_GAP
    } else {
        0.0
    };
    (URL_PILL_PAD_L + copy + marker, URL_PILL_PAD_R)
}

/// How far (px) a pressed back/forward chevron leans toward where it goes.
const NUDGE_PX: f32 = 1.5;

/// A one-axis motion that can be retargeted mid-flight: it always departs
/// from wherever it currently is, so a press that lands during the previous
/// release continues smoothly instead of jumping.
#[derive(Clone, Copy)]
struct Nudge {
    from: f32,
    to: f32,
    at: std::time::Instant,
    ms: f32,
}

impl Nudge {
    fn rest() -> Self {
        Self {
            from: 0.0,
            to: 0.0,
            at: std::time::Instant::now(),
            ms: 1.0,
        }
    }

    fn value(&self) -> f32 {
        let t = (self.at.elapsed().as_secs_f32() * 1000.0 / self.ms).min(1.0);
        self.from + (self.to - self.from) * eased_out_cubic(t)
    }

    fn settled(&self) -> bool {
        self.at.elapsed().as_secs_f32() * 1000.0 >= self.ms
    }

    fn retarget(&mut self, to: f32, ms: f32) {
        *self = Self {
            from: self.value(),
            to,
            at: std::time::Instant::now(),
            ms,
        };
    }
}

/// The loading glint's timing. A load that finishes inside the delay shows
/// nothing at all: an indicator that blinks for a fast page is noise.
const GLINT_DELAY_S: f32 = 0.15;
const GLINT_FADE_IN_S: f32 = 0.2;
/// The page is done: the light goes faster than it came.
const GLINT_FADE_OUT_S: f32 = anim::FADE_MS / 1000.0;
/// One pass of the glint across its track.
const GLINT_PASS_S: f32 = 1.25;
/// The glint's length, as a fraction of its track.
const GLINT_LEN: f32 = 0.38;

/// Where the loading glint is: `opacity`, and the head's progress across
/// the track (`None` under Reduce Motion, which shows a still line).
///
/// It is honest about what it knows. The host reports THAT a page is
/// loading, not how far along it is, so nothing here fills up or pretends
/// to advance: a soft light passes over the frame, fading in at one end and
/// out at the other, for as long as the page is loading.
fn glint_frame(since_start_s: f32, since_end_s: Option<f32>, reduced: bool) -> (f32, Option<f32>) {
    if reduced {
        // Reduce Motion: no fades and no travel. The line is there or not.
        let shown = since_start_s >= GLINT_DELAY_S && since_end_s.is_none();
        return (if shown { 1.0 } else { 0.0 }, None);
    }
    let appear = ((since_start_s - GLINT_DELAY_S) / GLINT_FADE_IN_S).clamp(0.0, 1.0);
    let leave = since_end_s.map_or(1.0, |end| 1.0 - (end / GLINT_FADE_OUT_S).min(1.0));
    let opacity = eased_out_cubic(appear) * leave;
    if reduced {
        return (opacity, None);
    }
    let phase = ((since_start_s - GLINT_DELAY_S).max(0.0) / GLINT_PASS_S).fract();
    // Ease in and out of each pass, so the light gathers speed across the
    // middle and never visibly turns around at an edge.
    let head = 0.5 - 0.5 * (std::f32::consts::PI * phase).cos();
    (opacity, Some(head))
}

/// A transient's enter and exit: the "Copied" turn and the host notice.
const TRANSIENT_IN_S: f32 = anim::PANEL_ENTER_MS / 1000.0;
const TRANSIENT_OUT_S: f32 = anim::PANEL_EXIT_MS / 1000.0;
/// The "Copied" turn holds long enough to read; the notice, a sentence.
const COPIED_HOLD_S: f32 = 1.1;
const NOTICE_HOLD_S: f32 = 5.9;

/// How far a transient has arrived `t` seconds in, leaving after `hold_s`.
fn transient_turn(t: f32, hold_s: f32) -> f32 {
    if t < hold_s {
        eased_out_cubic(t / TRANSIENT_IN_S)
    } else {
        1.0 - eased_out_cubic((t - hold_s) / TRANSIENT_OUT_S)
    }
}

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
/// load/reload, zoom, extension, or collapse state crosses this seam.
pub(super) fn project_top_bar(
    state: &WindowState,
    draft_open: bool,
    source: TopBarSource,
) -> TopBarProjection {
    if source == TopBarSource::Peek {
        // A Peek's bar shows the Peek's OWN facts (its zoom included) and
        // offers only the verbs that make sense against its own history.
        // Page actions and the extension row belong to the
        // viewport's displayed tab; a
        // Peek is not that tab, and projecting them here would let a click in
        // the preview act on the page behind it.
        let Some(peek) = state.peek.as_ref() else {
            return TopBarProjection::blank();
        };
        return TopBarProjection {
            page: project_page_identity(&peek.url, peek.security_level),
            address: peek.url.clone(),
            can_go_back: peek.can_go_back,
            can_go_forward: peek.can_go_forward,
            // The zoom of the page this viewport shows is the Peek's only
            // while the host says so (the Peek is attached).
            zoom: if state.zoom_on_peek { state.zoom_percent } else { 100 },
            active_is_loading: peek.is_loading,
            page_shown: true,
            reload_enabled: true,
            ..TopBarProjection::blank()
        };
    }
    if draft_open {
        return TopBarProjection::blank();
    }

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
        sidebar_collapsed: state.sidebar_collapsed,
        pinned_actions: state
            .extension_actions
            .iter()
            .filter(|action| action.pinned)
            .cloned()
            .collect(),
        page_actions_visible: true,
        page_shown: !state.empty_state,
        url_interactive: true,
        reload_enabled: true,
    }
}

/// The strip surface a bar of `source` may paint.
fn strip_surface_for(
    source: TopBarSource,
    draft_open: bool,
    empty_state: bool,
    url_bar_color: Option<crate::ui_types::Hsla>,
    peek_strip_color: Option<crate::ui_types::Hsla>,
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

/// The verbs the bar's nav cluster can send. Stop is its own verb: the
/// button sends what it shows, and the host never re-decides between
/// reloading and stopping from a loading state the button did not see.
#[derive(Clone, Copy)]
pub(super) enum NavVerb {
    Back,
    Forward,
    Reload,
    Stop,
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
        if let Some(event) = nav_event(self.source, peek.as_ref(), verb) {
            self.bridge.emit(event);
        }
    }

    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        overlay_glass: super::overlay_glass::OverlayGlass,
        source: TopBarSource,
    ) -> Self {
        TopBar {
            source,
            state,
            space_draft,
            theme,
            bridge,
            drag_regions,
            overlay_glass,
            pill_clock: AnimClock::new(),
            pill_fade_out: None,
            site_menu_held: false,
            copied_at: None,
            copy_clock: AnimClock::new(),
            back_nudge: Nudge::rest(),
            forward_nudge: Nudge::rest(),
            nudge_clock: AnimClock::new(),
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

    /// Loading-glint state machine: stamp on load-start, arm the fade-out on
    /// load-end, clear after the fade. Returns [`glint_frame`]'s
    /// `(opacity, head)` while the glint is up.
    fn pill_frame(
        &mut self,
        active_is_loading: bool,
        load_started: bool,
        cx: &mut Context<Self>,
    ) -> Option<(f32, Option<f32>)> {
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
            && (reduced || out.elapsed().as_secs_f32() > GLINT_FADE_OUT_S)
        {
            self.pill_clock.clear_stamp();
            self.pill_fade_out = None;
        }
        let pill = self.pill_clock.started().map(|started| {
            glint_frame(
                started.elapsed().as_secs_f32(),
                self.pill_fade_out.map(|out| out.elapsed().as_secs_f32()),
                reduced,
            )
        });
        if pill.is_none() {
            self.pill_clock.stop();
        } else {
            // Reduce Motion needs ticks only to cross the appearance delay;
            // after that the line is still, and the load's end arrives as a
            // host push of its own.
            self.pill_clock.ensure_running(cx, |view| {
                view.pill_clock.started().is_some_and(|started| {
                    !view.pill_clock.reduced() || started.elapsed().as_secs_f32() <= GLINT_DELAY_S
                })
            });
        }
        pill
    }

    /// Lean a chevron toward where it goes while the pointer holds it.
    /// Pointer only: Cmd+[ is a high-frequency key and must not animate.
    fn press_nudge(&mut self, verb: NavVerb, held: bool, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            return;
        }
        let (nudge, toward) = match verb {
            NavVerb::Back => (&mut self.back_nudge, -NUDGE_PX),
            NavVerb::Forward => (&mut self.forward_nudge, NUDGE_PX),
            NavVerb::Reload | NavVerb::Stop => return,
        };
        // In fast, out with a little more time: the press lands, the
        // release settles.
        if held {
            nudge.retarget(toward, 90.0);
        } else if nudge.to != 0.0 {
            nudge.retarget(0.0, 240.0);
        } else {
            return;
        }
        self.nudge_clock.ensure_running(cx, |view| {
            !(view.back_nudge.settled() && view.forward_nudge.settled())
        });
        cx.notify();
    }

    /// Copy-feedback state machine, driven by `copied_at`: how far the pill
    /// has turned from the address to "Copied" (`0..=1`), or `None` once it
    /// has turned back. Clears `copied_at` when done.
    fn copy_frame(&mut self, cx: &mut Context<Self>) -> Option<f32> {
        if let Some(at) = self.copied_at
            && at.elapsed().as_secs_f32() >= COPIED_HOLD_S + TRANSIENT_OUT_S
        {
            self.copied_at = None;
        }
        let Some(at) = self.copied_at else {
            self.copy_clock.stop();
            return None;
        };
        self.copy_clock
            .ensure_running(cx, |view| view.copied_at.is_some());
        // Reduce Motion: the words change, nothing moves or fades.
        Some(if cx.reduce_motion() {
            1.0
        } else {
            transient_turn(at.elapsed().as_secs_f32(), COPIED_HOLD_S)
        })
    }

    /// Host-notice state machine: takes a new refusal generation, then
    /// returns `(text, opacity, rise_px)` for the pill until it fades. With
    /// no transient notice, an unreadable catalog holds its standing notice.
    fn notice_frame(&mut self, cx: &mut Context<Self>) -> Option<(String, f32, f32)> {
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
            .is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= NOTICE_HOLD_S + TRANSIENT_OUT_S)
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
        // Reduce Motion: the notice appears where it rests, without rising
        // (its fade is not motion).
        let rise = if cx.reduce_motion() { 0.0 } else { anim::PANEL_RISE * (1.0 - eased_out_cubic(t / TRANSIENT_IN_S)) };
        Some((text, transient_turn(t, NOTICE_HOLD_S), rise))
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

    /// Copy the whole URL and turn the pill to "Copied". The one copy path:
    /// the pill's link button and Copy Current URL (palette, menu, ⇧⌘C) both
    /// land here, so every copy is confirmed in the same place.
    pub(super) fn copy_url(&mut self, cx: &mut Context<Self>) {
        // The bar's own address: a Peek's is the Peek's page, never the
        // page receded behind it.
        let url = {
            let state = self.state.borrow();
            match self.source {
                TopBarSource::Window => state.url_text.clone(),
                TopBarSource::Peek => state.peek.as_ref().map_or_else(String::new, |peek| peek.url.clone()),
            }
        };
        if url.is_empty() {
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
        self.copied_at = Some(std::time::Instant::now());
        cx.notify();
    }

    /// The copy confirmation and the host notice, advanced as this bar's
    /// render does, for a chrome drawing them with no GPUI frame.
    pub(super) fn advance_transients(&mut self, cx: &mut Context<Self>) {
        if self.space_draft.borrow().is_presented() {
            self.copied_at = None;
            self.copy_clock.stop();
        } else {
            self.copy_frame(cx);
        }
        self.notice_frame(cx);
    }

    /// Seconds since the address was last copied, for a chrome drawing the
    /// pill's "Copied" from this bar's one copy path.
    pub(super) fn copied_ago(&self) -> Option<f64> {
        self.copied_at.map(|at| at.elapsed().as_secs_f64())
    }

    /// The host notice this bar shows, and seconds since it was posted, for
    /// a chrome drawing it from this bar's one notice state machine.
    pub(super) fn notice_ago(&self) -> Option<(String, f64)> {
        self.notice.as_ref().map(|(text, at)| (text.clone(), at.elapsed().as_secs_f64()))
    }

    /// Shared release path (`on_mouse_up` in the button, `on_mouse_up_out` for
    /// a drag that leaves it): hand the wound angle to the tail.
    fn end_reload_press(&mut self, cx: &mut Context<Self>) {
        if let Some(pressed) = self.reload_pressed.take() {
            self.reload_release = Some((std::time::Instant::now(), Self::held_angle(pressed)));
            cx.notify();
        }
    }
}

/// What a nav verb from `source`'s bar tells the host; `None` for a Peek bar
/// with no attached Peek. The window's verbs act on whatever the viewport
/// displays and need no target; a Peek's carry its complete identity and
/// generation, so a stale one is rejected rather than applied to whatever is
/// displayed now.
pub(super) fn nav_event(source: TopBarSource, peek: Option<&crate::state::PeekSnapshot>, verb: NavVerb) -> Option<HostEvent> {
    Some(match (source, peek) {
        (TopBarSource::Window, _) => match verb {
            NavVerb::Back => HostEvent::NavBack,
            NavVerb::Forward => HostEvent::NavForward,
            NavVerb::Reload => HostEvent::NavReload,
            NavVerb::Stop => HostEvent::NavStop,
        },
        // A Peek bar with no attached Peek has nothing to command. It can
        // render for a frame during teardown; it must not fall back to the
        // window's verbs.
        (TopBarSource::Peek, None) => return None,
        (TopBarSource::Peek, Some(peek)) => {
            let generation = peek.generation;
            let profile_key = peek.anchor.profile_key().to_string();
            let anchor_tab_id = peek.anchor.uuid().to_string();
            let peek_tab_id = peek.peek_tab_id.to_string();
            match verb {
                NavVerb::Back => HostEvent::PeekNavBack { generation, profile_key, anchor_tab_id, peek_tab_id },
                NavVerb::Forward => HostEvent::PeekNavForward { generation, profile_key, anchor_tab_id, peek_tab_id },
                NavVerb::Reload => HostEvent::PeekNavReload { generation, profile_key, anchor_tab_id, peek_tab_id },
                NavVerb::Stop => HostEvent::PeekNavStop { generation, profile_key, anchor_tab_id, peek_tab_id },
            }
        }
    })
}

/// A strip control's hover plate. A press on it is an impulse that springs
/// back by itself, so a mouse-up the host never forwards cannot leave a fill
/// stuck on, as `.active()` did.
fn strip_plate(
    group: &'static str,
    radius: gpui::Pixels,
    ink: crate::theme::StripInk,
) -> crate::squircle::StatePlate {
    crate::squircle::hover_plate(group, radius, Some(ink.hover_fill), None)
}

fn zoom_indicator(
    zoom: i32,
    theme: &Theme,
    ink: crate::theme::StripInk,
    cx: &mut Context<TopBar>,
) -> impl IntoElement {
    div()
        .id("zoom-indicator")
        .group("zoom-indicator")
        .relative()
        .role(gpui::Role::Button)
        .aria_label(format!("Zoom {zoom}%, reset"))
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(6.0))
        .rounded(theme.radius.sm)
        .cursor_pointer()
        .text_size(theme.text.caption)
        .text_color(ink.muted)
        .hover(move |s| s.text_color(ink.text))
        .child(strip_plate("zoom-indicator", theme.radius.sm.into(), ink))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, _| {
                this.bridge.emit(HostEvent::ZoomReset);
            }),
        )
        .child(format!("{zoom}%"))
        .map(|button| {
            components::chrome_control(
                theme,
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
        let (projection, strip_surface, host_loading_generation, host_reload_generation, controls) = {
            let state = self.state.borrow();
            // The window bar's controls leave as a Peek recedes the window:
            // the Peek's own margin controls stand right over them. The Peek
            // bar's arrive once its card settles (`Reveal::Peek`).
            let controls = match self.source {
                TopBarSource::Window => {
                    Reveal::Window(1.0 - state.peek_recede.clamp(0.0, 1.0))
                }
                TopBarSource::Peek => {
                    Reveal::Peek(state.peek.as_ref().map_or(0, |peek| peek.generation))
                }
            };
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
                controls,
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
            sidebar_collapsed,
            pinned_actions,
            page_actions_visible,
            page_shown,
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
        let (pill, copied, reload_angle) = if draft_open {
            self.pill_clock.stop();
            self.pill_fade_out = None;
            self.copied_at = None;
            self.copy_clock.stop();
            self.reload_pressed = None;
            self.reload_release = None;
            self.reload_clock.stop();
            self.seen_loading_generation = host_loading_generation;
            self.seen_reload_generation = host_reload_generation;
            (None, None, None)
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
            let copied = self.copy_frame(cx);
            let reload_angle = self.reload_frame(new_reload_epochs, cx);
            (pill, copied, reload_angle)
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
        // The pill's own content, faded while it says "Copied".
        let content_opacity = copied.map_or(1.0, |turn| 1.0 - turn);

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
        // The loading glint: a soft light passing along a short track in the
        // gutter's centre. Its ends fade with the pass, so it never appears
        // to hit a wall.
        if let Some((opacity, head)) = pill.filter(|(opacity, _)| *opacity > 0.0) {
            let ink = theme.text_primary;
            let light = match head {
                Some(head) => {
                    let left = head * (1.0 + GLINT_LEN) - GLINT_LEN;
                    let envelope = (std::f32::consts::PI * head).sin();
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(gpui::relative(left))
                        .w(gpui::relative(GLINT_LEN))
                        .rounded_full()
                        .bg(gpui::linear_gradient(
                            90.0,
                            gpui::linear_color_stop(ink.alpha(0.0), 0.0),
                            gpui::linear_color_stop(ink.alpha(0.7 * opacity * envelope), 1.0),
                        ))
                }
                // Reduce Motion: a still, quiet line for as long as it loads.
                None => div()
                    .size_full()
                    .rounded_full()
                    .bg(ink.alpha(0.4 * opacity)),
            };
            gutter = gutter.child(
                div()
                    .relative()
                    .w(gpui::relative(0.36))
                    .h(px(2.0))
                    .overflow_hidden()
                    .child(light),
            );
        }

        // The URL row is the page card's cap. Only its outer top corners round;
        // its bottom edge meets content as one square, gapless seam.
        let strip = div()
            .id("top-bar")
            .debug_selector(|| "top-bar".into())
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
                        &theme,
                        components::icon_button_ink(
                            "sidebar-expand",
                            "Show sidebar",
                            crate::icons::PANEL_LEFT,
                            &theme,
                            true,
                            ink,
                            None,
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
                // Back and forward act on the press (a browser's history
                // buttons must never wait for the release) and lean the way
                // they go while held.
                let history_button = |verb: NavVerb,
                                      id: &'static str,
                                      label: &'static str,
                                      glyph: &'static str,
                                      enabled: bool,
                                      lean: f32,
                                      cx: &mut Context<Self>| {
                    let button = components::icon_button_ink(
                        id,
                        label,
                        glyph,
                        &theme,
                        enabled,
                        ink,
                        (enabled && lean != 0.0).then(|| {
                            Transformation::translate(gpui::point(px(lean), px(0.0)))
                        }),
                    );
                    if !enabled {
                        return button;
                    }
                    components::chrome_control(
                        &theme,
                        button,
                        components::activation(cx, move |this, _, _| this.emit_nav(verb)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.emit_nav(verb);
                            this.press_nudge(verb, true, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.press_nudge(verb, false, cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.press_nudge(verb, false, cx)),
                    )
                };
                let back = history_button(
                    NavVerb::Back,
                    "nav-back",
                    "Back",
                    crate::icons::CHEVRON_LEFT,
                    can_go_back,
                    self.back_nudge.value(),
                    cx,
                );
                let forward = history_button(
                    NavVerb::Forward,
                    "nav-forward",
                    "Forward",
                    crate::icons::CHEVRON_RIGHT,
                    can_go_forward,
                    self.forward_nudge.value(),
                    cx,
                );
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
                let mut reload = components::icon_button_ink(
                    "nav-reload",
                    if show_stop { "Stop" } else { "Reload" },
                    if show_stop {
                        crate::icons::X
                    } else {
                        crate::icons::ROTATE_CW
                    },
                    &theme,
                    reload_enabled,
                    ink,
                    reload_angle
                        .filter(|angle| *angle != 0.0)
                        .map(|angle| Transformation::rotate(percentage(angle / 360.0))),
                );
                if reload_enabled {
                    let verb = if show_stop {
                        NavVerb::Stop
                    } else {
                        NavVerb::Reload
                    };
                    reload = components::chrome_control(
                        &theme,
                        reload,
                        components::activation(cx, move |this, _, _| this.emit_nav(verb)),
                    );
                    reload = reload
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if show_stop {
                                    // The X stops, and a stop does not twirl:
                                    // the plate's press acknowledges it.
                                    this.emit_nav(NavVerb::Stop);
                                    return;
                                }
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
                let cluster = div()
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
                    .children(page_shown.then_some(reload));
                controls.apply(cluster, "nav")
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
                    .children(page_shown.then(|| {
                        let mut url_bar = div()
                            .id("url-bar")
                            .group("url-pill")
                            .min_w(URL_PILL_MIN)
                            .max_w(URL_PILL_MAX)
                            .h(px(26.0))
                            .pl(px(URL_PILL_PAD_L))
                            .pr(px(URL_PILL_PAD_R))
                            // One line always: in a narrow strip (the Peek
                            // card at its 1/3 start size) the host would
                            // otherwise wrap onto a second line inside the
                            // 26px pill; it truncates.
                            .whitespace_nowrap()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(URL_RUN_GAP))
                            .rounded(theme.radius.full)
                            .overflow_hidden()
                            // Drag-zone probe: the pill itself is a click
                            // target (opens the palette); the flex_1 dead
                            // space either side of it drags the window.
                            .relative()
                            .children(
                                url_interactive
                                    .then(|| strip_plate("url-pill", theme.radius.full.into(), ink)),
                            )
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
                            // It writes the FULL url (WindowState.url_text;
                            // the pill shows page_identity's short label),
                            // then the pill turns to "Copied".
                            .children((!url_text.is_empty()).then(|| {
                                let group = "copy-link";
                                let button = div()
                                    .id("copy-link")
                                    .group(group)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .size(px(COPY_BUTTON))
                                    .rounded(theme.radius.xs)
                                    // Drag-zone probe; the render-side clear
                                    // above handles the empty-URL frames where
                                    // this button is not built.
                                    .relative()
                                    .child(strip_plate(group, theme.radius.xs.into(), ink))
                                    .child(drag_regions::drag_region_probe(
                                        self.drag_regions.clone(),
                                        drag_regions::DragProbe::CopyButton,
                                    ))
                                    .cursor_pointer()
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
                                    &theme,
                                    button.role(gpui::Role::Button).aria_label("Copy link"),
                                    components::activation(cx, |this, _, cx| this.copy_url(cx)),
                                );
                                let button = button.child(
                                    crate::icons::icon(
                                        crate::icons::LINK,
                                        COPY_GLYPH,
                                        ink.text.alpha(0.78),
                                    )
                                    .group_hover(group, move |style| style.text_color(ink.text)),
                                );
                                controls.glyph(button, "copy", content_opacity)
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
                                    .group("site-marker")
                                    .relative()
                                    .opacity(content_opacity)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(4.0))
                                    .h(px(18.0))
                                    .px(px(MARKER_PAD))
                                    .rounded(theme.radius.xs)
                                    .children(marker_interactive.then(|| {
                                        strip_plate("site-marker", theme.radius.xs.into(), ink)
                                    }))
                                    .child(crate::icons::icon(glyph, COPY_GLYPH, color))
                                    .children(marker.label().map(|words| {
                                        div()
                                            .text_size(theme.text.url_text)
                                            .text_color(color)
                                            .child(words)
                                    }));
                                if marker_interactive {
                                    chip = chip
                                        // A press opens page info: say so to
                                        // assistive technology too.
                                        .role(gpui::Role::Button)
                                        .aria_label("Site information")
                                        .cursor_pointer()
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
                                controls.glyph(chip, "marker", content_opacity)
                            }))
                            .child({
                                // The address as assistive technology reads
                                // it: the whole URL, not the trimmed host.
                                let mut text = div()
                                    .id("url-text")
                                    .role(gpui::Role::TextInput)
                                    .aria_label("Address")
                                    .aria_placeholder(ADDRESS_PLACEHOLDER)
                                    .min_w(px(0.0))
                                    .truncate()
                                    .opacity(content_opacity)
                                    .text_size(theme.text.url_text)
                                    .text_color(ink.muted)
                                    // The address wakes with the pill: hovering
                                    // anywhere on it brightens the words, which
                                    // set their own ink and so would not inherit
                                    // the pill's hover colour.
                                    .when(url_interactive, |text| {
                                        text.group_hover("url-pill", move |s| {
                                            s.text_color(ink.text)
                                        })
                                    })
                                    .child(if url_text.is_empty() {
                                        ADDRESS_PLACEHOLDER.to_string()
                                    } else {
                                        url_text.clone()
                                    });
                                if !address.is_empty() {
                                    text = text.aria_value(address.clone());
                                }
                                if url_interactive {
                                    text = components::chrome_control(
                                        &theme,
                                        text,
                                        components::activation(cx, |_, _, cx| {
                                            cx.emit(TopBarEvent::OpenPalette)
                                        }),
                                    );
                                }
                                text
                            })
                            // "Copied": the pill says it, in its own place and
                            // at its own size. The address fades under it
                            // (keeping the pill's width, so nothing beside it
                            // moves) and the words rise in over it.
                            .children(copied.map(|turn| {
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top(px(3.0 * (1.0 - turn)))
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(5.0))
                                    .opacity(turn)
                                    .text_size(theme.text.url_text)
                                    .text_color(ink.text)
                                    .child(crate::icons::icon(
                                        crate::icons::CHECK,
                                        COPY_GLYPH,
                                        ink.text,
                                    ))
                                    .child("Copied")
                            }));
                        if url_interactive {
                            url_bar = url_bar
                                .cursor_pointer()
                                .hover(move |s| s.text_color(ink.text))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(TopBarEvent::OpenPalette);
                                    }),
                                );
                        }
                        url_bar
                    })),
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
            // no zoom, extension, or site-menu affordance may imply
            // that the committed page is still live underneath.
            .children(page_actions_visible.then(|| {
                let cluster = div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    // Drag-zone probe: the right control cluster (zoom chip /
                    // site menu) is cut out of the strip's zones.
                    .relative()
                    .child(drag_regions::drag_region_probe(
                        self.drag_regions.clone(),
                        drag_regions::DragProbe::RightCluster,
                    ))
                    .children((zoom != 100).then(|| zoom_indicator(zoom, &theme, ink, cx)))
                    // Chromium-pinned extension actions sit immediately left
                    // of the page-controls menu; a popup hangs under the
                    // button (frame/extension_popup.rs).
                    .children(pinned_actions.into_iter().map(|action| {
                        let id = action.id.clone();
                        let context_id = action.id.clone();
                        let button_size = 28.0;
                        let mut button = div()
                            .id(ElementId::Name(format!("pinned-ext-{}", action.id).into()))
                            .role(gpui::Role::Button)
                            .aria_label(action.title.clone())
                            .group("pinned-ext")
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(button_size))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .child(strip_plate("pinned-ext", theme.radius.sm.into(), ink))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(TopBarEvent::RunExtensionAction {
                                        id: id.clone(),
                                        right: (event.position.x + px(button_size / 2.0))
                                            .round(),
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
                            button.child(img(crate::ui_types::gpui_image(&png)).size(px(17.0)).rounded(theme.radius.xs))
                        } else {
                            button.child(crate::icons::icon(
                                crate::icons::PUZZLE,
                                px(15.0),
                                ink.text.alpha(0.78),
                            ))
                        };
                        if !action.badge.is_empty() {
                            button = button.child(
                                components::badge(&theme, action.badge).right(px(-2.0)).bottom(px(-1.0)),
                            );
                        }
                        button
                    }))
                    .children(page_shown.then(|| {
                        let mut button = components::chrome_control(
                            &theme,
                            components::icon_button_ink(
                                "site-menu",
                                "Site settings",
                                crate::icons::SLIDERS,
                                &theme,
                                true,
                                ink,
                                None,
                            )
                            .aria_expanded(self.site_menu_held)
                            .child(drag_regions::drag_region_probe(
                                self.drag_regions.clone(),
                                drag_regions::DragProbe::SiteMenuButton,
                            )),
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
                    }));
                controls.apply(cluster, "page-actions")
            }));

        // Host notice: a glass pill at the window's top-right, just below the
        // strip, over the page. Nothing is clipped since neither wrapper hides
        // overflow, and overlays below the strip are established grammar (the
        // site menu draws there too). Menu-row scale: a focal message, not
        // chrome furniture.
        //
        // Glass: the pill sits over the native page layer but is not a
        // registered native overlay-glass surface, so its GPUI blur samples
        // only GPUI pixels and otherwise lands on the luma-clamped scrim
        // fallback; menu_glass's tint/grade keeps it legible over any page.
        let notice = notice.map(|(text, opacity, rise)| {
            div()
                .absolute()
                .top(edge + bar_height + px(10.0 - rise).into())
                .right(px(12.0))
                .opacity(opacity)
                .child(components::notice_pill(&theme, &self.overlay_glass, text))
        });

        // The Peek bar has NO gutter: the Peek card's top edge IS its nav
        // bar. The window
        // bar keeps the frame gutter (loading pill) above its strip, and
        // that ONE pill is the viewport's loading indicator for the Peek too
        // (`project_top_bar`: the window bar's `active_is_loading` includes
        // an attached Peek's) — same place, same clock, same fade, in the
        // frame above the card, which no scrim dims.
        let has_gutter = self.source == TopBarSource::Window;
        // A draft has no page, so the window paints no page strip over it:
        // the draft space's own frame shows from the gutter down (the root
        // keeps the draft's click-blocker over this whole bar).
        let has_strip = !(draft_open && self.source == TopBarSource::Window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(has_gutter.then_some(gutter))
            .children(has_strip.then_some(strip))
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
            is_loading: true,
            is_audible: true,
            is_muted: false,
            split_group: 0,
            space_id: uuid::Uuid::new_v4(),
            capture_flags: 0,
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
            pinned: true,
        });

        let page = project_top_bar(&state, false, TopBarSource::Window);
        assert_eq!(page.page.label, "tangent.place");
        assert!(page.can_go_back && page.can_go_forward);
        assert_eq!(page.zoom, 175);
        assert!(page.active_is_loading);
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
        assert!(!draft.sidebar_collapsed);
        assert!(draft.pinned_actions.is_empty());
        assert!(!draft.page_actions_visible);
        assert!(!draft.url_interactive);
        assert!(!draft.reload_enabled);
        assert!(!draft.page_shown, "the draft has no page to name, reload or set up");
    }

    /// On an empty space the centre is blank (Landing's field below is the
    /// one place to type) and reload and the site menu are gone: no page.
    #[test]
    fn an_empty_space_leaves_the_centre_blank() {
        let mut state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        state.url_text = "https://tangent.place/".into();
        assert!(project_top_bar(&state, false, TopBarSource::Window).page_shown);
        state.empty_state = true;
        assert!(!project_top_bar(&state, false, TopBarSource::Window).page_shown);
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
        let page_colour = crate::ui_types::hsla(0.61, 0.84, 0.42, 1.0);
        let peek_colour = crate::ui_types::hsla(0.12, 0.40, 0.70, 1.0);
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
        let page = crate::ui_types::hsla(0.61, 0.84, 0.42, 0.37);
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

    /// A page that loads faster than the delay shows no glint at all; a slow
    /// one fades it in, and the light only ever travels one way.
    #[test]
    fn the_glint_skips_fast_loads_and_travels_one_way() {
        use super::{GLINT_DELAY_S, GLINT_FADE_OUT_S, GLINT_PASS_S, glint_frame};
        let (opacity, _) = glint_frame(GLINT_DELAY_S * 0.9, None, false);
        assert_eq!(opacity, 0.0, "a load inside the delay must not blink");
        let (opacity, _) = glint_frame(GLINT_DELAY_S * 0.9, Some(0.01), false);
        assert_eq!(opacity, 0.0, "nor flash on its way out");

        let (opacity, _) = glint_frame(GLINT_DELAY_S + 1.0, None, false);
        assert!((opacity - 1.0).abs() < 1e-4, "a slow load shows it fully");
        let (opacity, _) = glint_frame(GLINT_DELAY_S + 1.0, Some(GLINT_FADE_OUT_S), false);
        assert!(opacity.abs() < 1e-4, "it is gone when the fade ends");

        let mut previous = -1.0;
        for step in 0..100 {
            let t = GLINT_DELAY_S + GLINT_PASS_S * step as f32 / 100.0;
            let head = glint_frame(t, None, false)
                .1
                .expect("travels without Reduce Motion");
            assert!(head >= previous, "the light never turns back mid-pass");
            assert!((0.0..=1.0).contains(&head));
            previous = head;
        }
        assert_eq!(
            glint_frame(GLINT_DELAY_S + 1.0, None, true),
            (1.0, None),
            "Reduce Motion holds it still, at full strength"
        );
        assert_eq!(
            glint_frame(GLINT_DELAY_S * 0.5, None, true).0,
            0.0,
            "and still skips fast loads"
        );
    }

    #[test]
    fn the_pill_turns_to_copied_and_back_to_exactly_the_address() {
        use super::{COPIED_HOLD_S, TRANSIENT_IN_S, TRANSIENT_OUT_S, transient_turn};
        let turn = |t| transient_turn(t, COPIED_HOLD_S);
        assert!(turn(0.0).abs() < 1e-4);
        assert!((turn(TRANSIENT_IN_S) - 1.0).abs() < 1e-4);
        assert!((turn(COPIED_HOLD_S - 0.01) - 1.0).abs() < 1e-4);
        assert!(
            turn(COPIED_HOLD_S + TRANSIENT_OUT_S).abs() < 1e-4,
            "a turn that stops short leaves the address half-faded"
        );
    }

    /// A press during the previous release departs from where the glyph IS,
    /// not from rest or from the full lean: no jump either way.
    #[test]
    fn a_nudge_retargeted_mid_flight_departs_from_where_it_is() {
        let mut nudge = super::Nudge {
            from: -1.5,
            to: 0.0,
            at: std::time::Instant::now() - std::time::Duration::from_millis(60),
            ms: 240.0,
        };
        let midway = nudge.value();
        assert!(midway > -1.5 && midway < 0.0, "{midway}");
        nudge.retarget(-1.5, 90.0);
        assert!((nudge.value() - midway).abs() < 0.05);
        assert!(!nudge.settled());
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
