use super::*;

thread_local! {
    /// Read with Reduce Motion at launch and activation, outside the scroll path.
    pub(super) static ASSISTIVE_NAVIGATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Live windows, keyed by generational handle (fan-out + FFI lookup).
    pub(super) static WINDOWS: RefCell<WindowRegistry> = const { RefCell::new(WindowRegistry::new()) };

}

#[derive(Clone)]
pub struct WindowEntry {
    /// What the host has told us about this window.
    pub(crate) window: Rc<HostWindow>,
    /// The chrome's state and motion. Every borrow of it is under a
    /// [`DispatchGuard`], so nothing it does reaches the host mid-borrow.
    pub(super) frame: Rc<RefCell<BrowserFrame>>,
    pub state: Rc<RefCell<WindowState>>,
    /// The resolved theme the frame writes every tick and the overlay and
    /// underlay read. Held here so [`attach_underlay`] can hand it over.
    pub(super) theme_shared: Rc<RefCell<Theme>>,
    /// The paint-only UNDERLAY, attached by the host after creation; `None`
    /// until then and `None` again after destroy. Shared across the entry's
    /// clones (the registry hands out clones).
    pub(super) underlay: Rc<RefCell<Option<UnderlaySurface>>>,
    /// The overlay, attached with the window; `None` once it is destroyed.
    pub(super) secant_overlay: Rc<RefCell<Option<LiveOverlay>>>,
}

/// The overlay root, and VoiceOver's view of it. The access lives outside
/// the root's cell: VoiceOver asks from inside AppKit, even mid-frame.
type LiveOverlay = (
    Rc<RefCell<secant_overlay::SecantOverlay>>,
    Rc<secant_overlay::OverlayAccess>,
);

impl WindowEntry {
    /// The Secant overlay root: the host's input goes to it alone. `None`
    /// once the window is destroyed or a panic ended it.
    pub(crate) fn secant_overlay(&self) -> Option<Rc<RefCell<secant_overlay::SecantOverlay>>> {
        if self.window.is_poisoned() {
            return None;
        }
        self.secant_overlay
            .borrow()
            .as_ref()
            .map(|(overlay, _)| overlay.clone())
    }

    /// VoiceOver's view of the live Secant overlay.
    pub(super) fn secant_access(&self) -> Option<Rc<secant_overlay::OverlayAccess>> {
        self.secant_overlay
            .borrow()
            .as_ref()
            .map(|(_, access)| access.clone())
    }
}

/// One window's underlay surface, drawn by Secant from one
/// [`UnderlayFacts`] capture per tick.
type UnderlaySurface = Rc<RefCell<secant_underlay::SecantUnderlay>>;

/// Registry of live windows behind generational handles. The opaque value the
/// host holds is `(generation << 32) | (slot + 1)`; destroying a window bumps
/// its slot's generation, so a host call arriving after destroy fails the
/// lookup and becomes a clean no-op instead of dereferencing freed memory.
pub(crate) struct WindowRegistry {
    slots: Vec<(u32, Option<WindowEntry>)>,
}

impl WindowRegistry {
    pub(crate) const fn new() -> Self {
        WindowRegistry { slots: Vec::new() }
    }

    fn insert(&mut self, entry: WindowEntry) -> u64 {
        let slot = self.slots.iter().position(|(_, e)| e.is_none());
        let index = match slot {
            Some(index) => {
                self.slots[index].1 = Some(entry);
                index
            }
            None => {
                self.slots.push((0, Some(entry)));
                self.slots.len() - 1
            }
        };
        Self::encode(index, self.slots[index].0)
    }

    fn remove(&mut self, handle: u64) -> Option<WindowEntry> {
        let (index, generation) = Self::decode(handle)?;
        let slot = self.slots.get_mut(index)?;
        if slot.0 != generation {
            return None;
        }
        // Invalidate every extant copy of this handle.
        slot.0 = slot.0.wrapping_add(1);
        slot.1.take()
    }

    fn get(&self, handle: u64) -> Option<WindowEntry> {
        let (index, generation) = Self::decode(handle)?;
        let slot = self.slots.get(index)?;
        if slot.0 != generation {
            return None;
        }
        slot.1.clone()
    }

    fn entries(&self) -> impl Iterator<Item = &WindowEntry> {
        self.slots.iter().filter_map(|(_, entry)| entry.as_ref())
    }

    fn handles(&self) -> impl Iterator<Item = (u64, &WindowEntry)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, (generation, entry))| {
                Some((Self::encode(index, *generation), entry.as_ref()?))
            })
    }

    fn encode(index: usize, generation: u32) -> u64 {
        ((generation as u64) << 32) | (index as u64 + 1)
    }

    fn decode(handle: u64) -> Option<(usize, u32)> {
        let index_part = (handle & 0xffff_ffff) as usize;
        if index_part == 0 {
            return None;
        }
        Some((index_part - 1, (handle >> 32) as u32))
    }
}

/// Validated lookup for an FFI-supplied handle; `None` for null, stale, or
/// destroyed handles.
pub fn window_entry(handle: u64) -> Option<WindowEntry> {
    WINDOWS.with(|windows| windows.borrow().get(handle))
}

/// The window an alert Tangent raises by itself attaches to, and its handle:
/// the active window, else the first live one (Tangent is in the
/// background, and the sheet waits there). `None` with no window.
pub(crate) fn alert_window() -> Option<(u64, WindowEntry)> {
    WINDOWS.with(|windows| {
        let windows = windows.borrow();
        let active = windows
            .handles()
            .find(|(_, entry)| entry.window.is_active());
        active
            .or_else(|| windows.handles().next())
            .map(|(handle, entry)| (handle, entry.clone()))
    })
}

/// Re-read the system accessibility settings. macOS posts it nowhere a
/// windowless reader can hear, but the switch lives in System Settings, which
/// takes focus from Tangent: a window coming back to the front is when a
/// change can have happened. Every motion reads the one mirror in [`anim`];
/// each Secant surface follows it on its next tick.
pub(crate) fn reread_accessibility() {
    let Some((reduced, assistive, solid)) = system_accessibility() else {
        return;
    };
    let previous = ASSISTIVE_NAVIGATION.replace(assistive);
    if previous != assistive || reduced != anim::reduce_motion() || solid != overlay_glass::solid() {
        anim::set_reduce_motion(reduced);
        overlay_glass::set_solid(solid);
        notify_all_windows();
    }
}

/// Read AppKit accessibility flags together, once per window activation.
#[cfg(not(test))]
fn system_accessibility() -> Option<(bool, bool, bool)> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    let Some(class) = AnyClass::get(c"NSWorkspace") else {
        log::error!("reduce motion: AppKit is not loaded; the setting was not read");
        return None;
    };
    // Safety: these are AppKit's documented signatures, called on the UI
    // thread; the shared workspace is checked before it is messaged.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
        if workspace.is_null() {
            return None;
        }
        let reduced: Bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
        let voice: Bool = msg_send![workspace, isVoiceOverEnabled];
        let switch: Bool = msg_send![workspace, isSwitchControlEnabled];
        let plain: Bool = msg_send![workspace, accessibilityDisplayShouldReduceTransparency];
        let contrast: Bool = msg_send![workspace, accessibilityDisplayShouldIncreaseContrast];
        Some((reduced.as_bool(), voice.as_bool() || switch.as_bool(), plain.as_bool() || contrast.as_bool()))
    }
}

/// Tests set the mirror themselves and never read the machine's setting.
#[cfg(test)]
fn system_accessibility() -> Option<(bool, bool, bool)> {
    None
}

/// Attach the window's paint-only UNDERLAY: a Secant surface
/// on `parent_view` — the host's NSView sorted BELOW the views compositor —
/// painting from this window's `WindowState` and resolved theme only what
/// sits behind web content, and claiming no input. Its `CAMetalLayer` is the
/// last one added to the view, which is the one the host keeps after this
/// returns and marks `presentsWithTransaction`.
/// At most one per window: a second attach is a logged no-op. The FFI entry
/// (`tangent_gpui_window_attach_underlay`) is the only caller.
pub fn attach_underlay(entry: &WindowEntry, parent_view: *mut c_void) {
    let Some(parent_view) = NonNull::new(parent_view) else {
        return;
    };
    if entry.underlay.borrow().is_some() {
        log::warn!("attach_underlay: this window already has an underlay; ignoring");
        return;
    }
    let (width, height) = {
        let state = entry.state.borrow();
        (state.width, state.height)
    };
    // Safety: the host passes its live underlay NSView, which outlives the
    // window entry (destroy takes the underlay out first).
    match unsafe {
        secant_underlay::SecantUnderlay::attach(
            parent_view,
            width,
            height,
            entry.window.scale_factor(),
        )
    } {
        Ok(underlay) => {
            *entry.underlay.borrow_mut() = Some(Rc::new(RefCell::new(underlay)));
            log::info!("attach_underlay: Secant underlay attached ({width}x{height})");
        }
        // Not a silent fallback to a second renderer: the window simply has
        // no underlay, which the log and the missing frame show.
        Err(problem) => {
            log::error!("attach_underlay: the Secant underlay could not attach: {problem}")
        }
    }
}

/// The host clock, in seconds: the time a host frame is stamped with, read
/// from the same monotonic clock the frame's animation clocks read
/// (`Instant::now`). Secant is embed-first: its springs, fades and timers
/// run on this, never on a clock of their own.
pub(crate) fn host_now() -> f64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// What one host tick did and what it still needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowTick {
    pub alive: bool,
    pub mutated_ca: bool,
    pub wants_next_vsync: bool,
    /// Milliseconds until timed work needs a frame; 0 for none. A Secant
    /// surface's timers (a caret, a tooltip's delay) are reported here.
    pub wake_in_ms: u32,
}

/// What a Secant surface's tick did and needs, for the host's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SurfaceReport {
    /// It reached Core Animation this tick.
    pub drew: bool,
    /// It needs the next vsync.
    pub next_vsync: bool,
    /// Milliseconds until its own clock moves something; 0 for never.
    pub wake_in_ms: u32,
}

impl SurfaceReport {
    /// Both of a window's surfaces, as one demand.
    pub(super) fn join(self, other: Self) -> Self {
        let wake_in_ms = match (self.wake_in_ms, other.wake_in_ms) {
            (0, ms) | (ms, 0) => ms,
            (a, b) => a.min(b),
        };
        Self {
            drew: self.drew || other.drew,
            next_vsync: self.next_vsync || other.next_vsync,
            wake_in_ms,
        }
    }
}

impl WindowTick {
    const DEAD: Self = Self {
        alive: false,
        mutated_ca: false,
        wants_next_vsync: false,
        wake_in_ms: 0,
    };
}

/// One host frame tick for a window.
pub fn tick_window(entry: &WindowEntry) -> WindowTick {
    match prepare_window_frame(entry) {
        FrameGate::Dead => WindowTick::DEAD,
        // A dispatch holds the frame, so the demand behind this tick is
        // still unmet.
        FrameGate::Skip => WindowTick {
            alive: true,
            mutated_ca: false,
            wants_next_vsync: true,
            wake_in_ms: 0,
        },
        FrameGate::Draw => {
            let Some(surfaces) = fire_window_frame(entry) else {
                return WindowTick::DEAD;
            };
            let wants_next_vsync = entry.window.frame_wake().is_pending()
                || surfaces.next_vsync
                || dispatch::has_pending_work()
                || agent_pairing::is_waiting();
            WindowTick {
                alive: true,
                mutated_ca: surfaces.drew,
                wants_next_vsync,
                wake_in_ms: if wants_next_vsync {
                    0
                } else {
                    surfaces.wake_in_ms
                },
            }
        }
    }
}

/// The host's wake target: one callback per window. The Secant surfaces
/// report their demand through the tick instead.
pub fn set_window_wake(
    entry: &WindowEntry,
    target: Option<(crate::frame_wake::FrameWakeCallback, *mut std::ffi::c_void)>,
) {
    entry.window.frame_wake().set_target(target);
}

/// The host's occlusion fact; the Secant surfaces read it on each tick and
/// drop cached GPU textures immediately when hidden.
pub fn set_window_visible(entry: &WindowEntry, visible: bool) {
    entry.window.set_visible(visible);
    if !visible {
        if let Some(overlay) = entry.secant_overlay()
            && let Ok(mut overlay) = overlay.try_borrow_mut()
        {
            overlay.set_hidden();
        }
        if let Some(underlay) = entry.underlay.borrow().clone()
            && let Ok(mut underlay) = underlay.try_borrow_mut()
        {
            underlay.set_hidden();
        }
    }
}

/// Drive one host frame: the root's facts advance, then the underlay and the
/// overlay draw what those facts say. This is the window's panic firewall:
/// an unwind from any of it poisons this window alone and returns `None`, so
/// the host stops this window's clock and every other window carries on.
pub(crate) fn fire_window_frame(entry: &WindowEntry) -> Option<SurfaceReport> {
    frame_stats::observe_host_tick();
    // The frame's time, on the one monotonic clock: the Secant surfaces run
    // their own clocks on it (embed-first: the host owns the clock).
    let now = host_now();
    let _guard = DispatchGuard::enter();
    // Whatever is requested from here on is demand for a later frame. Left
    // pending, the wake would read as demand on every tick and the clock
    // could never sleep.
    entry.window.frame_wake().take_pending();
    use super::secant_host::trace;
    let fired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        trace::tick(Rc::as_ptr(&entry.frame) as usize, || {
            let root = trace::part("root", || entry.frame.borrow_mut().advance_unseen());
            tick_underlay(entry, now)
                .join(tick_secant_overlay(entry, now))
                .join(root)
        })
    }));
    match fired {
        Ok(report) => Some(report),
        Err(_) => {
            entry.window.poison("a frame panicked");
            None
        }
    }
}

/// The Secant overlay's tick, after the root advanced this frame's facts
/// (the shared theme, the clocks, the zones' gate): draw what the window's
/// state and theme say the chrome paints.
fn tick_secant_overlay(entry: &WindowEntry, now: f64) -> SurfaceReport {
    let visible = entry.window.is_visible();
    let Some(overlay) = entry.secant_overlay() else {
        return SurfaceReport::default();
    };
    if !visible {
        if let Ok(mut overlay) = overlay.try_borrow_mut() {
            overlay.set_hidden();
        }
        return SurfaceReport::default();
    }
    // What only the root holds, read before any borrow of the state.
    let facts = entry.frame.borrow().root_facts();
    let (paint_spec, content_frame) = secant_host::trace::part("capture", || {
        let state = entry.state.borrow();
        let theme = entry.theme_shared.borrow();
        (
            secant_overlay::OverlayPaint::capture(&state, &theme, &facts),
            state.content_frame.clone(),
        )
    });
    let presenting_storage = paint_spec.onboarding.as_ref().is_some_and(|model| {
        matches!(model.beat, crate::onboarding::OnboardingBeat::OpeningStorage { .. })
    });
    let fullscreen = entry.state.borrow().fullscreen;
    // Zones the push sends leave after the overlay's borrow is released.
    let _guard = DispatchGuard::enter();
    // A re-entrant tick (nested run loop) skips rather than double-borrows;
    // the paint is still dirty on the next one, which it asks for.
    let access = entry.secant_access();
    let (report, requests) = match overlay.try_borrow_mut() {
        Ok(mut overlay) => {
            if let Some(access) = &access {
                access.before_frame(&mut overlay);
            }
            secant_host::trace::part("page", || overlay.sync_page(content_frame.as_ref()));
            let report = overlay.tick(paint_spec, now, visible);
            if let Some(access) = &access
                && (report.drew || report.next_vsync)
            {
                secant_host::trace::part("access", || access.after_frame(&overlay));
            }
            // Every tick: the frame's gating flags change without this root
            // laying out (a palette opening). Deduped, so only changes leave.
            overlay.root().push_drag_zones(fullscreen);
            // A layout can ask too (a field that took focus reports it).
            (report, overlay.root().take_requests())
        }
        Err(_) => (
            SurfaceReport {
                next_vsync: true,
                ..SurfaceReport::default()
            },
            Vec::new(),
        ),
    };
    // With no borrow held: VoiceOver may ask for the tree while they post.
    if let Some(access) = &access {
        access.raise_events();
    }
    // Only a submitted companion frame can release the system prompt.
    if presenting_storage && report.drew {
        entry.frame.borrow_mut().handle_onboarding_action(
            super::secant_onboarding::OnboardingAction::StorageShown,
        );
    }
    run_root_requests(entry, requests);
    report
}

/// The host's window took or lost key status: VoiceOver's view follows.
pub(crate) fn overlay_view_focused(entry: &WindowEntry, focused: bool) {
    if let Some(access) = entry.secant_access() {
        access.set_view_focused(focused);
        access.raise_events();
    }
}

/// After one input to the Secant overlay: run what it asked of the
/// root, and wake the clock if it changed what is shown or started
/// something timed (a tooltip's delay, a caret).
pub(crate) fn run_overlay_requests(
    entry: &WindowEntry,
    overlay: &RefCell<secant_overlay::SecantOverlay>,
) {
    let (requests, owes_frame) = match overlay.try_borrow_mut() {
        Ok(mut overlay) => (overlay.root().take_requests(), overlay.root().owes_frame()),
        Err(_) => return,
    };
    if owes_frame {
        entry.window.frame_wake().request();
    }
    run_root_requests(entry, requests);
}

/// Run requests on the root, as the run-command FFI does. What they change
/// is shown on a frame the clock is asked for after they ran.
fn run_root_requests(entry: &WindowEntry, requests: Vec<secant_sidebar::RootRequest>) {
    if requests.is_empty() {
        return;
    }
    let window = entry.window.clone();
    // One input's requests are one dispatch: no frame can be drawn between
    // them.
    update_frame_later(entry, move |frame| {
        frame.window_active = window.is_active();
        frame.run_root_requests(requests);
    });
}

/// The Secant underlay's tick, on facts captured after the overlay's frame
/// wrote this tick's theme.
fn tick_underlay(entry: &WindowEntry, now: f64) -> SurfaceReport {
    let visible = entry.window.is_visible();
    let Some(underlay) = entry.underlay.borrow().clone() else {
        return SurfaceReport::default();
    };
    // A re-entrant tick (nested run loop) skips rather than double-borrows;
    // the facts are still dirty on the next one.
    let Ok(mut underlay) = underlay.try_borrow_mut() else {
        return SurfaceReport {
            next_vsync: visible,
            ..SurfaceReport::default()
        };
    };
    if !visible {
        underlay.set_hidden();
        return SurfaceReport::default();
    }
    let (facts, paint) = {
        let state = entry.state.borrow();
        let theme = entry.theme_shared.borrow();
        let facts = UnderlayFacts::capture(&state, &theme);
        let paint = underlay::UnderlayPaint::new(&facts, &theme);
        (facts, paint)
    };
    underlay.tick(facts, paint, now, true)
}

/// Host size/scale push, fanned out to both surfaces: the underlay's Metal
/// layer must track the window exactly or its frame fill tears at the edge.
pub fn set_window_size_and_scale(entry: &WindowEntry, width: f64, height: f64, scale_factor: f32) {
    entry.window.set_scale_factor(scale_factor);
    let underlay = entry.underlay.borrow().clone();
    if let Some(underlay) = underlay {
        // Nothing the underlay runs calls back into the host, so the borrow
        // is free; if that ever broke, say so rather than show a stale size.
        match underlay.try_borrow_mut() {
            Ok(mut underlay) => underlay.set_size_and_scale(width, height, scale_factor),
            Err(_) => log::error!(
                "set_window_size_and_scale: the Secant underlay is busy; resize dropped"
            ),
        }
    }
    if let Some(overlay) = entry.secant_overlay() {
        match overlay.try_borrow_mut() {
            Ok(mut overlay) => overlay.set_size_and_scale(width, height, scale_factor),
            Err(_) => {
                log::error!("set_window_size_and_scale: the Secant overlay is busy; resize dropped")
            }
        }
    }
}

/// Redraw one window on its next frame tick. Only records the demand: host
/// setters can be reached from a nested native run loop, with a dispatch
/// holding the frame.
pub fn notify_window(entry: &WindowEntry) {
    entry.window.frame_wake().request();
}

/// The pointer left the chrome for web content: a peeked auto-hidden
/// sidebar retracts. Whether that changed anything (the window repaints).
#[cfg(test)]
pub(crate) fn pointer_left_chrome(state: &RefCell<WindowState>) -> bool {
    std::mem::take(&mut state.borrow_mut().sidebar_peek)
}

/// Host mouse-exit at logical `x`: retracts a peeked auto-hidden sidebar
/// through the animated width ease, EXCEPT when the pointer moved into the
/// opening sidebar's target lane while it is still sliding out (otherwise
/// `TangentBrowserView`'s synthesized `kMouseExited` at `x >= 8` kills the
/// peek before the sidebar reaches the cursor).
pub(crate) fn pointer_left_chrome_at(entry: &WindowEntry, x: f64) {
    let should_retract = {
        let state = entry.state.borrow();
        if !state.sidebar_peek {
            false
        } else {
            let opening_under_pointer = state.sidebar_transition_width.is_some()
                && x >= 0.0
                && (x as f32) < f32::from(state.sidebar_width) - 6.0;
            !opening_under_pointer
        }
    };
    if should_retract {
        update_frame_later(entry, |frame| frame.set_sidebar_peek(false));
    }
}

/// The host's keyboard focus moved onto or off a window's chrome
/// ([`BrowserFrame::set_chrome_keyboard`]).
pub fn set_chrome_keyboard(entry: &WindowEntry, held: bool) {
    if let Some(overlay) = entry.secant_overlay() {
        secant_overlay::dispatch(&overlay, |overlay| overlay.root().set_chrome_keyboard(held));
        run_overlay_requests(entry, &overlay);
    }
}

/// The same for the page the chrome draws in the active tab.
pub fn set_page_keyboard(entry: &WindowEntry, held: bool) {
    if let Some(overlay) = entry.secant_overlay() {
        secant_overlay::dispatch(&overlay, |overlay| overlay.root().set_page_keyboard(held));
        run_overlay_requests(entry, &overlay);
    }
}

/// Install the host's space catalog: settle each window's picker preview
/// against it, then repaint every window.
pub fn publish_spaces(spaces: Vec<crate::state::Space>) {
    let changed = BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        if browser.spaces == spaces {
            return false;
        }
        browser.spaces = spaces;
        true
    });
    WINDOWS.with(|windows| {
        BROWSER.with(|browser| {
            let spaces = &browser.borrow().spaces;
            for entry in windows.borrow().entries() {
                match entry.state.try_borrow_mut() {
                    Ok(mut state) => state.settle_space_theme_preview(spaces),
                    // The preview stays until the picker closes; nothing
                    // presents it in another window either way.
                    Err(_) => log::warn!("publish_spaces: window state busy; preview not settled"),
                }
            }
        });
    });
    if changed {
        notify_all_windows();
    }
}

pub fn notify_all_windows() {
    WINDOWS.with(|windows| {
        for entry in windows.borrow().entries() {
            entry.window.frame_wake().request();
        }
    });
}

/// What one host tick may do with a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameGate {
    /// A dispatch holds the frame (a nested run loop): skip this tick, the
    /// window is alive.
    Skip,
    /// Fire its frame.
    Draw,
    /// The window is dead; the host must stop its frame clock.
    Dead,
}

impl FrameGate {
    pub(super) fn read(poisoned: bool, frame_busy: bool) -> Self {
        match (poisoned, frame_busy) {
            (true, _) => FrameGate::Dead,
            (false, true) => FrameGate::Skip,
            (false, false) => FrameGate::Draw,
        }
    }
}

/// Decide what this host tick does, without ever re-entering a live borrow of
/// the frame. A skipped tick keeps its wake pending, so contention cannot
/// lose the demand behind it.
pub fn prepare_window_frame(entry: &WindowEntry) -> FrameGate {
    FrameGate::read(
        entry.window.is_poisoned(),
        entry.frame.try_borrow_mut().is_err(),
    )
}

pub struct CreateWindowOptions {
    pub width: f64,
    pub height: f64,
    pub scale_factor: f32,
    pub sealed_ephemeral: bool,
}

pub fn create_window(
    parent_view: NonNull<c_void>,
    options: CreateWindowOptions,
    user_data: *mut c_void,
    event_callback: Option<EventCallback>,
    page_layout_callback: Option<PageLayoutCallback>,
) -> Result<u64, String> {
    let CreateWindowOptions {
        width,
        height,
        scale_factor,
        sealed_ephemeral,
    } = options;
    let state = Rc::new(RefCell::new(WindowState::new(
        width,
        height,
        user_data,
        event_callback,
        page_layout_callback,
    )));
    if sealed_ephemeral {
        state.borrow_mut().prepare_incognito_boundary();
    }
    let initial_theme = if sealed_ephemeral {
        Theme::resolve(&crate::theme::INCOGNITO_PRESET.space_theme())
    } else {
        Theme::default_dark()
    };
    // The theme cell is shared with both surfaces.
    let theme_shared = Rc::new(RefCell::new(initial_theme.clone()));
    // Any host call made while the window is built (a geometry report) must
    // queue: the guard spans the whole function and drops once the window is
    // registered, delivering them.
    let _guard = DispatchGuard::enter();
    // The setting may have changed since the last window opened, and the
    // first one has not read it yet.
    reread_accessibility();
    let frame = Rc::new(RefCell::new(BrowserFrame::new(
        state.clone(),
        theme_shared.clone(),
        initial_theme,
    )));
    let window = Rc::new(HostWindow::new(parent_view, scale_factor));
    // The chrome's one CAMetalLayer goes on the view now, so the window's
    // first tick already draws it. The host's sublayer pruning right after
    // this returns keeps the last sublayer, which is this one.
    let overlay = attach_overlay(&window, &frame, &state, width, height, scale_factor)?;
    let entry = WindowEntry {
        window,
        frame,
        state,
        theme_shared,
        underlay: Rc::new(RefCell::new(None)),
        secant_overlay: Rc::new(RefCell::new(Some(overlay))),
    };

    let handle = WINDOWS.with(|windows| windows.borrow_mut().insert(entry.clone()));

    WindowState::report_viewport_geometry(&entry.state);
    Ok(handle)
}

/// The window's overlay on its chrome view, holding the frame's shared cells:
/// the drag zones, the panel glass, the input claims and the popup's place
/// are cut from what this root shows.
fn attach_overlay(
    window: &Rc<HostWindow>,
    frame: &Rc<RefCell<BrowserFrame>>,
    state: &Rc<RefCell<WindowState>>,
    width: f64,
    height: f64,
    scale_factor: f32,
) -> Result<LiveOverlay, String> {
    let view = window.ns_view();
    // Safety: the chrome view outlives its window entry; destroy detaches
    // the overlay before the host releases the view.
    let mut overlay =
        unsafe { secant_overlay::SecantOverlay::attach(view, width, height, scale_factor) }
            .map_err(|error| format!("the Secant overlay did not attach: {error}"))?;
    let bridge = || HostBridge::for_window(state.clone());
    {
        let frame = frame.borrow();
        let root = overlay.root();
        root.take_over_drag_zones(frame.drag_regions.clone(), bridge());
        root.take_over_glass(frame.overlay_glass.clone(), bridge());
        root.take_over_claims(frame.surfaces_ui.clone(), bridge());
        root.take_over_popup(frame.extension_popup_placed.clone(), bridge());
        root.attach_sidebar(state.clone(), bridge());
    }
    let overlay = Rc::new(RefCell::new(overlay));
    // Safety: the chrome view is live, as for the attach above, and destroy
    // drops this access before the host releases it.
    let access = unsafe {
        secant_overlay::OverlayAccess::attach(view, &overlay, window.frame_wake().clone())
    };
    access.set_view_focused(window.is_active());
    Ok((overlay, Rc::new(access)))
}

/// Tear down a window. A stale or already-destroyed handle is a no-op — the
/// registry's generation check makes late host calls harmless by
/// construction.
pub fn destroy_window(handle: u64) {
    let Some(entry) = WINDOWS.with(|windows| windows.borrow_mut().remove(handle)) else {
        return;
    };
    entry.state.borrow_mut().clear_callbacks();
    entry.window.frame_wake().set_target(None);
    // The window's refusal alerts go with it: the user saw each notice, so
    // each settles, and its call stays quiet for the session.
    let held = entry.state.borrow().extension_alerts().to_vec();
    for id in held {
        entry.state.borrow_mut().settle_extension_alert(id);
    }
    // The survivors' "viewed elsewhere" rows read this window's active tab,
    // which no longer exists.
    notify_all_windows();
    // A pairing sheet on this window is asked again in another.
    agent_pairing::window_destroyed(handle);
    // The Secant overlay goes first, while the chrome view is alive.
    if let Some((overlay, access)) = entry.secant_overlay.borrow_mut().take() {
        // Gives the view its own class back while it is alive.
        drop(access);
        match Rc::try_unwrap(overlay) {
            Ok(overlay) => overlay.into_inner().detach(),
            Err(_) => {
                log::error!("destroy_window: the Secant overlay is still borrowed; its layer stays")
            }
        }
    }
    // The underlay dies with its window: take it out of the shared slot
    // (clones of the entry see `None` from here on), and take its layer off
    // the host view while the view is still alive.
    if let Some(underlay) = entry.underlay.borrow_mut().take() {
        match Rc::try_unwrap(underlay) {
            Ok(underlay) => underlay.into_inner().detach(),
            Err(_) => log::error!(
                "destroy_window: the Secant underlay is still borrowed; its layer stays"
            ),
        }
    }
    if WINDOWS.with(|windows| windows.borrow().entries().next().is_none()) {
        secant_host::release_idle_context();
    }
}
#[cfg(test)]
mod frame_gate_tests {
    use super::FrameGate;

    /// A poisoned window is dead — not "alive, retry forever" — while a
    /// frame held by a live dispatch is only a skipped tick.
    #[test]
    fn a_poisoned_window_is_dead_and_contention_is_a_skip() {
        assert_eq!(FrameGate::read(false, true), FrameGate::Skip);
        assert_eq!(FrameGate::read(false, false), FrameGate::Draw);
        assert_eq!(FrameGate::read(true, false), FrameGate::Dead);
        assert_eq!(FrameGate::read(true, true), FrameGate::Dead);
    }
}
