//! The per-window GPUI view (sidebar, URL bar, command palette) and the
//! window registry.
//!
//! Rendering reads the global [`BrowserState`] plus this window's
//! [`WindowState`]; any FFI mutation calls [`notify_window`]/[`notify_all_windows`]
//! so GPUI redraws on the next host frame tick.
//!
//! Compositing model: a window has TWO GPUI
//! surfaces around Chromium's one views compositor. This module's
//! [`BrowserFrame`] is the OVERLAY — the frontmost layer, the only input
//! target — and paints what sits in front of pages: sidebar, top bar, Peek
//! card, palette, menus, pickers, drag ghost. [`underlay::UnderlayFrame`] is
//! the UNDERLAY — behind every page — and paints what sits behind them: the
//! full-window frame fill and the island's plate + shadow. Effects BETWEEN
//! two pages (the Peek scrim, the original page's recede) and the Peek
//! page's own motion
//! are native
//! layer effects the host applies from the per-tick
//! [`WindowState::report_peek_presentation`]
//! report; GPUI stays the animation authority (it owns the clocks), the
//! host applies and never interprets. Nothing in either surface is tiled
//! around a page any more: a page is not a hole in the chrome, it is a layer
//! between two chrome surfaces.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

use crate::embedded_platform::TangentPlatform;
use crate::embedded_window::EmbeddedWindowInner;
use crate::host_event::HostEvent;
use crate::state::{
    BROWSER, PageLayoutCallback, EventCallback, PaletteMode, PeekSnapshot, PickerDrag,
    WindowState,
};
use crate::theme::{Appearance, SpaceTheme, Theme};
use crate::ui_types::{Bounds, Pixels, Size, px};

mod agent_pairing;
pub(crate) mod agent_overlay;
pub(crate) mod anim;
pub(crate) mod capture;
mod devtools_divider;
mod drag;
mod drag_regions;
pub(crate) mod extension_popup;
mod history;
mod landing;
mod library;
mod library_overview;
mod menus;
pub(crate) mod overlay_glass;
mod page_identity;
mod pasteboard;
mod palette;
#[cfg(test)]
mod a11y_tests;
#[cfg(test)]
mod anim_tests;
#[cfg(test)]
mod clock_report_tests;
#[cfg(test)]
mod content_frame_tests;
mod sections;
mod sidebar;
mod space_ftux;
mod spaces;
#[cfg(test)]
mod spring_tests;
#[cfg(test)]
mod test_frame;
mod surfaces;
mod swipe;
mod theme_picker;
mod top_bar;
mod underlay;
mod secant_host;
mod secant_underlay;
pub(crate) mod secant_overlay;
pub(crate) mod secant_text_input;
pub(crate) mod sidebar_model;
pub(crate) mod secant_sidebar;
pub(crate) mod secant_top_bar;
pub(crate) mod secant_command_bar;
pub(crate) mod secant_surfaces;
pub(crate) mod secant_site_menu;
pub(crate) mod secant_landing;
pub(crate) mod secant_space_draft;
pub(crate) mod secant_library;
mod secant_library_overview;
pub(crate) mod secant_history;
pub(crate) mod secant_extension_popup;
mod secant_favicons;
pub(crate) mod secant_devtools_divider;
pub(crate) mod secant_sidebar_edge;
pub(crate) mod secant_rebind_notice;
pub(crate) mod secant_media_chip;
pub(crate) mod secant_rename;
pub(crate) mod secant_profile_sheet;
pub(crate) mod secant_icon_picker;
pub(crate) mod secant_theme_picker;
pub(crate) mod secant_peek;
#[cfg(test)]
mod behaviour_gate;

pub(crate) use anim::{
    AnimClock, SPRING_OUT_MS, eased_out_cubic,
    eased_out_quad, eased_spring_out, motion_progress,
};
pub(crate) use space_ftux::ProfileCreationTarget;
pub(crate) use underlay::UnderlayFacts;

use sidebar::SidebarState;

thread_local! {
    /// One GPUI application per process, created lazily on the host's UI
    /// thread and kept alive for the process lifetime.
    static GPUI_APP: RefCell<Option<(gpui::ApplicationHandle, Rc<TangentPlatform>)>> =
        const { RefCell::new(None) };

    /// Live windows, keyed by generational handle (fan-out + FFI lookup).
    static WINDOWS: RefCell<WindowRegistry> = const { RefCell::new(WindowRegistry::new()) };

    /// Nonzero while a host->GPUI dispatch (frame tick, input, resize) is on
    /// the stack. GPUI's app state is a RefCell; re-entering `app.update`
    /// from an event callback (GPUI input -> host event -> host calls FFI)
    /// double-borrows and panics. Work needing the app while dispatching is
    /// queued and drained when the outermost dispatch unwinds.
    static DISPATCH_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Which outermost dispatch is on the stack: bumped on every 0 -> 1 entry.
    /// Events carry it, so a panicked dispatch discards exactly its own.
    static DISPATCH_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Set by the panic hook when a panic starts inside a dispatch, whether or
    /// not something inside the dispatch later catches it (the frame tick's
    /// draw firewall does). Consumed when the outermost dispatch exits.
    static DISPATCH_PANICKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// FIFO: deferred work and deferred host events share this queue so their
    /// relative order is exactly the order they were produced in. (An earlier
    /// Vec + pop() drain was LIFO, which reversed event order.)
    static DEFERRED_HOST_WORK: RefCell<std::collections::VecDeque<Deferred>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}

/// One queued item: work that needs GPUI's app, or a call into the host.
/// Neither may run while any borrow of GPUI's AppCell is live (see
/// [`app_is_free`]); both kinds share one FIFO so they run in exactly the
/// order they were produced.
/// Queued host->GPUI work (see [`Deferred::App`]).
type AppWork = Box<dyn FnOnce(&mut gpui::App)>;

enum Deferred {
    /// Host->GPUI work: a fact or receipt the projection must still observe
    /// (a space-selection outcome, a profile-creation result, a window
    /// removal). It survives a panic and runs at the next clean dispatch exit
    /// — never during unwind, where a second panic aborts the process.
    App(AppWork),
    /// Rust->host call, tagged with the outermost dispatch that produced it.
    Host { epoch: u64, call: HostCall },
}

/// Every Rust->host callback, as data. The window is resolved at delivery,
/// never captured: a window destroyed meanwhile has no callbacks and the call
/// is dropped instead of reaching a freed `user_data`.
pub(crate) enum HostCall {
    /// Chrome->host intent (a [`HostEvent`] as JSON).
    Event {
        state: std::rc::Weak<RefCell<WindowState>>,
        json: std::ffi::CString,
    },
    /// The viewport's content and Peek rects, computed from the window's state
    /// at delivery. Coalesced: at most one is queued per window.
    ViewportGeometry {
        state: std::rc::Weak<RefCell<WindowState>>,
    },
    /// The Peek's live presentation, as one render computed it.
    PeekPresentation {
        state: std::rc::Weak<RefCell<WindowState>>,
        report: crate::state::PeekPresentationReport,
    },
}

impl HostCall {
    /// A dispatch that panicked may have produced half of a gesture's events
    /// (unpin, then the activate that never came) and a render's half-made
    /// presentation; those are discarded, never delivered. Geometry is
    /// read from state at delivery, so it is still a fact.
    fn survives_panic(&self) -> bool {
        matches!(self, HostCall::ViewportGeometry { .. })
    }

    fn deliver(self) {
        match self {
            HostCall::Event { state, json } => {
                let Some(state) = state.upgrade() else {
                    return;
                };
                let (callback, user_data) = {
                    let state = state.borrow();
                    (state.event_callback, state.user_data)
                };
                if let Some(callback) = callback {
                    callback(user_data, json.as_ptr());
                }
            }
            HostCall::ViewportGeometry { state } => {
                if let Some(state) = state.upgrade() {
                    state.borrow_mut().viewport_geometry_queued = false;
                    WindowState::deliver_viewport_geometry(&state);
                }
            }
            HostCall::PeekPresentation { state, report } => {
                if let Some(state) = state.upgrade() {
                    WindowState::deliver_peek_presentation(&state, report);
                }
            }
        }
    }
}

/// True when nothing on this thread holds GPUI's AppCell: no tangent dispatch
/// is on the stack and GPUI's own foreground work (a task's update that
/// pumped a nested native run loop) is not mid-update either. Host callbacks
/// and app work run only then; otherwise they queue.
fn app_is_free() -> bool {
    if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
        return false;
    }
    GPUI_APP.with(|slot| match slot.try_borrow() {
        Ok(slot) => slot
            .as_ref()
            .is_none_or(|(app, _)| app.try_update(|_| ()).is_ok()),
        // create_window holds the slot while it opens the first window.
        Err(_) => false,
    })
}

/// Called from the panic hook: taint the dispatch on the stack, if any, so its
/// queued host calls are discarded when it exits (even if the panic is caught
/// inside it).
pub(crate) fn note_panic() {
    if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
        DISPATCH_PANICKED.with(|panicked| panicked.set(true));
    }
}

pub(crate) struct DispatchGuard;

impl DispatchGuard {
    pub(crate) fn enter() -> DispatchGuard {
        DISPATCH_DEPTH.with(|depth| {
            if depth.get() == 0 {
                DISPATCH_EPOCH.with(|epoch| epoch.set(epoch.get() + 1));
            }
            depth.set(depth.get() + 1)
        });
        DispatchGuard
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        let depth = DISPATCH_DEPTH.with(|depth| {
            let value = depth.get() - 1;
            depth.set(value);
            value
        });
        if depth != 0 {
            return;
        }
        let unwinding = std::thread::panicking();
        let panicked = DISPATCH_PANICKED.with(|panicked| panicked.replace(false)) || unwinding;
        if panicked {
            discard_host_calls_of_current_dispatch();
        }
        if unwinding {
            // Running anything now risks a second panic, which aborts. The
            // surviving items run at the next clean dispatch exit.
            return;
        }
        drain_deferred();
    }
}

/// Run queued items in order while the app is free. Items may queue more
/// (each app item runs under its own guard), so loop. Stops at the first item
/// that cannot run yet — GPUI's own work holds the app — leaving it and
/// everything after it for the next dispatch exit: the host frame tick is
/// one every vsync.
fn drain_deferred() {
    loop {
        if !app_is_free() {
            return;
        }
        let Some(item) = DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().pop_front()) else {
            return;
        };
        match item {
            Deferred::App(work) => {
                if let Err(work) = try_with_app(work) {
                    DEFERRED_HOST_WORK
                        .with(|queue| queue.borrow_mut().push_front(Deferred::App(work)));
                    return;
                }
            }
            Deferred::Host { call, .. } => call.deliver(),
        }
    }
}

fn discard_host_calls_of_current_dispatch() {
    let current = DISPATCH_EPOCH.with(|epoch| epoch.get());
    let discarded = DEFERRED_HOST_WORK.with(|queue| {
        let mut queue = queue.borrow_mut();
        let before = queue.len();
        queue.retain(|item| match item {
            Deferred::Host { epoch, call } => *epoch != current || call.survives_panic(),
            Deferred::App(_) => true,
        });
        before - queue.len()
    });
    if discarded > 0 {
        log::error!(
            "dispatch panicked: discarded {discarded} undelivered host call(s) it produced"
        );
    }
}

/// Update GPUI's app now when it is free, else queue the update until the
/// app is free at a dispatch exit. Every host->GPUI push that needs the app
/// goes through here (or [`with_app`] when it needs an answer now).
pub(crate) fn update_app_later(work: impl FnOnce(&mut gpui::App) + 'static) {
    let work: AppWork = Box::new(work);
    if app_is_free() && DEFERRED_HOST_WORK.with(|queue| queue.borrow().is_empty()) {
        if let Err(work) = try_with_app(work) {
            DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push_back(Deferred::App(work)));
            crate::frame_wake::wake_all();
        }
    } else {
        DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push_back(Deferred::App(work)));
        crate::frame_wake::wake_all();
    }
}

/// The one gateway for every Rust->host callback: delivered now when
/// nothing holds GPUI's app and nothing is queued ahead of it, else queued
/// (FIFO with app work) until a dispatch exits with the app free.
pub(crate) fn call_host(call: HostCall) {
    if let HostCall::ViewportGeometry { state } = &call {
        let Some(state) = state.upgrade() else {
            return;
        };
        let mut state = state.borrow_mut();
        if state.viewport_geometry_queued {
            return;
        }
        state.viewport_geometry_queued = true;
    }
    if app_is_free() && DEFERRED_HOST_WORK.with(|queue| queue.borrow().is_empty()) {
        call.deliver();
    } else {
        let epoch = DISPATCH_EPOCH.with(|epoch| epoch.get());
        DEFERRED_HOST_WORK
            .with(|queue| queue.borrow_mut().push_back(Deferred::Host { epoch, call }));
        // The queue drains at a dispatch exit; a sleeping clock has none.
        crate::frame_wake::wake_all();
    }
}

#[derive(Clone)]
pub struct WindowEntry {
    /// The OVERLAY's embedded window: the frontmost surface and the only
    /// input target (every `dispatch_input` lands here).
    pub window: Rc<EmbeddedWindowInner>,
    pub gpui_window: gpui::WindowHandle<BrowserFrame>,
    pub state: Rc<RefCell<WindowState>>,
    /// The resolved theme the overlay root writes at the top of every render
    /// and every child entity — and the underlay — reads. Held here so
    /// [`attach_underlay`] can hand it to the underlay root.
    theme_shared: Rc<RefCell<Theme>>,
    /// The paint-only UNDERLAY, attached by the host after
    /// creation; `None` until then and `None` again after destroy. Shared
    /// across the entry's clones (the registry hands out clones).
    underlay: Rc<RefCell<Option<UnderlaySurface>>>,
    pending_repaint: PendingRepaint,
    /// The Secant overlay root (P2): waiting to attach, live or failed;
    /// `None` once the window is destroyed.
    secant_overlay: Rc<RefCell<Option<SecantOverlaySlot>>>,
}

/// A window's Secant overlay: waiting out the host's one-time layer pruning
/// after creation, live, or failed to attach (logged once, not retried).
enum SecantOverlaySlot {
    Waiting { view: NonNull<c_void>, ticks: u32, size: (f64, f64, f32) },
    /// The root, and VoiceOver's view of it. The access lives outside the
    /// root's cell: VoiceOver asks from inside AppKit, even mid-frame.
    Live(Rc<RefCell<secant_overlay::SecantOverlay>>, Rc<secant_overlay::OverlayAccess>),
    Failed,
}

/// Host ticks before the Secant overlay attaches: the host prunes all but
/// the last sublayer of the chrome view once, right after creation, and a
/// layer added before that would displace GPUI's.
const SECANT_OVERLAY_ATTACH_AFTER_TICKS: u32 = 30;

impl WindowEntry {
    /// The live Secant overlay root, when this window has one: the host's
    /// input goes to it alone.
    pub(crate) fn secant_overlay(&self) -> Option<Rc<RefCell<secant_overlay::SecantOverlay>>> {
        match self.secant_overlay.borrow().as_ref() {
            Some(SecantOverlaySlot::Live(overlay, _)) => Some(overlay.clone()),
            _ => None,
        }
    }

    /// VoiceOver's view of the live Secant overlay.
    fn secant_access(&self) -> Option<Rc<secant_overlay::OverlayAccess>> {
        match self.secant_overlay.borrow().as_ref() {
            Some(SecantOverlaySlot::Live(_, access)) => Some(access.clone()),
            _ => None,
        }
    }

    /// Whether this window's chrome is, or is about to be, the Secant root:
    /// the host's text-input client is for those windows only.
    pub(crate) fn secant_overlay_wanted(&self) -> bool {
        matches!(self.secant_overlay.borrow().as_ref(), Some(SecantOverlaySlot::Waiting { .. } | SecantOverlaySlot::Live(..)))
    }
}

/// One window's underlay surface, drawn by Secant from one
/// [`UnderlayFacts`] capture per tick.
type UnderlaySurface = Rc<RefCell<secant_underlay::SecantUnderlay>>;

/// A coalescing, lossless repaint request shared by every clone of a window
/// entry. Host state setters can run while GPUI foreground work already owns
/// the app's `RefCell`; recording intent here avoids re-entering that borrow.
///
/// A host push costs ONE render: it used to arm a 64-frame tail, so
/// every push during a page load re-rendered the whole chrome for half a
/// second. Animations keep themselves alive (their `AnimClock` timers notify
/// per tick). The tail survives only at window creation, the case it was
/// added for: render-time animations reaching their stable frame when the
/// embedded executor misses its first cold-start timer wakeup.
#[derive(Clone)]
struct PendingRepaint(Rc<std::cell::Cell<u8>>);

impl PendingRepaint {
    // The host ticks at 120 Hz. 64 accepted frames cover 533 ms, longer than
    // the chrome's longest startup animation (400 ms).
    const COLD_START_FRAMES: u8 = 64;

    fn for_new_window() -> Self {
        Self(Rc::new(std::cell::Cell::new(Self::COLD_START_FRAMES)))
    }

    fn request(&self) {
        self.0.set(self.0.get().max(1));
    }

    fn is_pending(&self) -> bool {
        self.0.get() != 0
    }

    fn finish_attempt(&self, accepted: bool) {
        if accepted {
            self.0.set(self.0.get().saturating_sub(1));
        }
    }
}

/// Registry of live windows behind generational handles. The opaque value the
/// host holds is `(generation << 32) | (slot + 1)`; destroying a window bumps
/// its slot's generation, so a host call arriving after destroy fails the
/// lookup and becomes a clean no-op instead of dereferencing freed memory
/// (the old scheme handed the host a `Box::into_raw` pointer — UB to use
/// after destroy, and the 120Hz frame timer made that reachable).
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
            .filter_map(|(index, (generation, entry))| Some((Self::encode(index, *generation), entry.as_ref()?)))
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
        let active = windows.handles().find(|(_, entry)| entry.window.is_active());
        active.or_else(|| windows.handles().next()).map(|(handle, entry)| (handle, entry.clone()))
    })
}

/// Synchronously dispatch a host key-down as a full keystroke. This MUST go
/// through gpui's `Window::dispatch_keystroke` (not a raw `KeyDown` platform
/// event): the embedded window has no AppKit IME, and `dispatch_keystroke`'s
/// simulated-IME fallback is the only path that turns unbound printable keys
/// into text insertion. Returns whether GPUI consumed the key; `None` when a
/// dispatch is already on the stack (a key arriving while a nested run loop
/// pumps falls through to host-default handling — correct for a modal).
pub(crate) fn dispatch_keystroke(entry: &WindowEntry, keystroke: gpui::Keystroke) -> Option<bool> {
    if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
        return None;
    }
    // AnyWindowHandle::update, NOT WindowHandle::<BrowserFrame>::update: the
    // typed update leases the root view entity, and any key listener that
    // then updates BrowserFrame (all of them do, via cx.listener) would
    // double-lease and panic mid-dispatch.
    let gpui_window: gpui::AnyWindowHandle = entry.gpui_window.into();
    with_app(|cx| {
        gpui_window
            .update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))
            .ok()
    })
    .flatten()
}

/// Re-read the system's Reduce Motion setting into the app. gpui-base reads
/// it once at init and macOS posts it nowhere a windowless reader can hear,
/// but the switch lives in System Settings, which takes focus from Tangent:
/// a window coming back to the front is when a change can have happened.
/// An app-owned override (`set_reduce_motion`) is left alone by gpui-base.
pub(crate) fn reread_reduce_motion() {
    update_app_later(gpui_base::apply_system_reduce_motion);
}

/// Update GPUI's app now and return the answer, or `None` when there is no
/// app or something on this thread already holds it (a nested native run
/// loop inside GPUI work): never a re-entrant borrow. Callers that need no
/// answer use [`update_app_later`], which queues instead of dropping.
pub(crate) fn with_app<R>(f: impl FnOnce(&mut gpui::App) -> R) -> Option<R> {
    // Hold a DispatchGuard across the update so DISPATCH_DEPTH > 0 for its
    // whole duration: a host push re-entered from inside it (a send that
    // made the host call another push FFI) defers and drains after this
    // update unwinds. The GPUI_APP borrow is released before the guard
    // drops, so the drain re-borrows GPUI_APP cleanly.
    let _guard = DispatchGuard::enter();
    GPUI_APP.with(|slot| {
        let slot = slot.try_borrow().ok()?;
        let (app, _) = slot.as_ref()?;
        app.try_update(f).ok()
    })
}

/// `with_app` for queued work: hands the work back when the app is busy so it
/// can stay queued.
fn try_with_app(work: AppWork) -> Result<(), AppWork> {
    let _guard = DispatchGuard::enter();
    GPUI_APP.with(|slot| {
        let Ok(slot) = slot.try_borrow() else {
            return Err(work);
        };
        // No app: nothing to update, and nothing ever will be.
        let Some((app, _)) = slot.as_ref() else {
            return Ok(());
        };
        let mut work = Some(work);
        match app.try_update(|cx| {
            if let Some(work) = work.take() {
                work(cx);
            }
        }) {
            Ok(()) => Ok(()),
            Err(_) => Err(work.take().expect("try_update did not run the work")),
        }
    })
}

/// The options both embedded windows (chrome and underlay) open with: a
/// hidden-titlebar child of the host's view that never takes focus itself.
fn embedded_window_options(width: f64, height: f64) -> gpui::WindowOptions {
    gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
            gpui::Point::default(),
            gpui::Size {
                width: gpui::px(width as f32),
                height: gpui::px(height as f32),
            },
        ))),
        titlebar: None,
        focus: false,
        show: true,
        ..Default::default()
    }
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
    match unsafe { secant_underlay::SecantUnderlay::attach(parent_view, width, height, entry.window.scale_factor()) } {
        Ok(underlay) => {
            *entry.underlay.borrow_mut() = Some(Rc::new(RefCell::new(underlay)));
            log::info!("attach_underlay: Secant underlay attached ({width}x{height})");
        }
        // Not a silent fallback to a second renderer: the window simply has
        // no underlay, which the log and the missing frame show.
        Err(problem) => log::error!("attach_underlay: the Secant underlay could not attach: {problem}"),
    }
}

/// The host clock, in seconds: the time a host frame is stamped with, read
/// from the same monotonic clock GPUI's animation clocks read
/// (`Instant::now`). Secant is embed-first: its springs, fades and timers
/// run on this, never on a clock of their own.
pub(crate) fn host_now() -> f64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

/// Drive one host frame for BOTH of a window's surfaces: the overlay first
/// (GPUI's draw, or under the Secant overlay the same frame facts advanced
/// with no draw: [`BrowserFrame::advance_unseen`]), then the underlay — drawn only when a fact it paints
/// changed since its last draw ([`UnderlayFacts`], the same capture its
/// render reads) or its renderer still owes a presentation. Returns the
/// OVERLAY's liveness: a poisoned underlay logs and is simply not drawn
/// again, it must not stop the host's frame timer for the window that
/// still carries the chrome.
/// What one host tick did and what it still needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowTick {
    pub alive: bool,
    pub mutated_ca: bool,
    pub wants_next_vsync: bool,
    /// Milliseconds until timed work needs a frame; 0 for none. GPUI's own
    /// timers run on its executor and wake through the frame waker; a Secant
    /// surface's (a caret, a tooltip's delay) are reported here.
    pub wake_in_ms: u32,
}

/// What a Secant surface's tick did and needs, for the host's clock. GPUI
/// surfaces report through their own draw and wake instead.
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
    fn join(self, other: Self) -> Self {
        let wake_in_ms = match (self.wake_in_ms, other.wake_in_ms) {
            (0, ms) | (ms, 0) => ms,
            (a, b) => a.min(b),
        };
        Self { drew: self.drew || other.drew, next_vsync: self.next_vsync || other.next_vsync, wake_in_ms }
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
        // GPUI holds the app, so the demand behind this tick is still unmet.
        FrameGate::Skip => WindowTick {
            alive: true,
            mutated_ca: false,
            wants_next_vsync: true,
            wake_in_ms: 0,
        },
        FrameGate::Draw => {
            let (alive, surfaces) = fire_window_frame(entry);
            if !alive {
                return WindowTick::DEAD;
            }
            let mutated_ca = entry.window.take_drew_this_tick() || surfaces.drew;
            let demand = entry.window.frame_wake().is_pending()
                || entry.window.present_pending()
                || surfaces.next_vsync;
            let wants_next_vsync = demand
                || entry.pending_repaint.is_pending()
                || DEFERRED_HOST_WORK.with(|queue| !queue.borrow().is_empty())
                || agent_pairing::is_waiting();
            WindowTick {
                alive: true,
                mutated_ca,
                wants_next_vsync,
                wake_in_ms: if wants_next_vsync { 0 } else { surfaces.wake_in_ms },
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

/// The host's occlusion fact. GPUI hears it now when its app is free, else on
/// the next frame; the Secant surfaces read it on each tick.
pub fn set_window_visible(entry: &WindowEntry, visible: bool) {
    entry.window.set_visible(visible);
    if app_is_free() {
        entry.window.deliver_visibility();
    }
}

pub(crate) fn fire_window_frame(entry: &WindowEntry) -> (bool, SurfaceReport) {
    crate::embedded_window::frame_stats::observe_host_tick();
    // The frame's time, on the one monotonic clock: the Secant surfaces run
    // their own clocks on it (embed-first: the host owns the clock).
    let now = host_now();
    // The root's facts advance on every tick, attached or not. GPUI's window
    // draws nothing; until the overlay is live it still takes its frame, so
    // its presentation contract with the host is unchanged until P3B-3.
    let (alive, root) = if entry.secant_overlay().is_some() || entry.window.fire_frame() {
        advance_unseen_frame(entry)
    } else {
        (false, SurfaceReport::default())
    };
    let report = tick_underlay(entry, now).join(tick_secant_overlay(entry, now)).join(root);
    (alive, report)
}

/// One host frame of the root's facts: every motion advances and no GPUI
/// frame is drawn. A tick that re-enters a live dispatch skips, as
/// `fire_frame` does; a panic poisons the window, as a draw's does. Returns
/// whether it is alive, and what the root's motion still needs of the clock.
fn advance_unseen_frame(entry: &WindowEntry) -> (bool, SurfaceReport) {
    let gpui_window = entry.gpui_window;
    let mut report = SurfaceReport::default();
    let alive = entry.window.run_unseen_frame(|| {
        report = with_app(|cx| {
            // GPUI still reads the system setting until P3B-3; every motion
            // reads this one mirror of it.
            anim::set_reduce_motion(cx.reduce_motion());
            gpui_window.update(cx, |frame, _, _| frame.advance_unseen()).ok()
        })
        .flatten()
        .unwrap_or_default();
    });
    (alive, report)
}

/// The Secant overlay's tick, after the root advanced this frame's facts
/// (the shared theme, the clocks, the zones' gate): attach once the wait is over, then
/// draw what the window's state and theme say the ported surfaces paint.
fn tick_secant_overlay(entry: &WindowEntry, now: f64) -> SurfaceReport {
    let visible = entry.window.is_visible();
    let attach = {
        let mut slot = entry.secant_overlay.borrow_mut();
        match slot.as_mut() {
            Some(SecantOverlaySlot::Waiting { view, ticks, size }) => {
                *ticks += 1;
                (*ticks >= SECANT_OVERLAY_ATTACH_AFTER_TICKS).then_some((*view, *size))
            }
            _ => None,
        }
    };
    if let Some((view, (width, height, scale))) = attach {
        // Safety: the chrome view outlives its window entry; destroy
        // detaches the overlay before the host releases the view.
        let next = match unsafe { secant_overlay::SecantOverlay::attach(view, width, height, scale) } {
            Ok(mut overlay) => {
                // GPUI's layers are hidden: it keeps drawing frames for what
                // they report, but renders none.
                entry.window.set_unseen(true);
                // The drag zones are cut from what is shown: this root's
                // layout, no longer GPUI's.
                let gpui_window = entry.gpui_window;
                match with_app(|cx| gpui_window.read(cx).map(|frame| frame.drag_regions.clone()).ok()).flatten() {
                    Some(cell) => overlay.root().take_over_drag_zones(cell, HostBridge::for_window(entry.state.clone())),
                    None => log::error!("the Secant overlay could not take the drag zones over; GPUI keeps them"),
                }
                // So is the panel glass: the shown panel's rect, not GPUI's.
                match with_app(|cx| gpui_window.read(cx).map(|frame| frame.overlay_glass.clone()).ok()).flatten() {
                    Some(cell) => overlay.root().take_over_glass(cell, HostBridge::for_window(entry.state.clone())),
                    None => log::error!("the Secant overlay could not take the panel glass over; GPUI keeps it"),
                }
                // And the prompt cards' input claims: the shown cards'.
                match with_app(|cx| gpui_window.read(cx).map(|frame| frame.surfaces_ui.clone()).ok()).flatten() {
                    Some(cell) => overlay.root().take_over_claims(cell, HostBridge::for_window(entry.state.clone())),
                    None => log::error!("the Secant overlay could not take the input claims over; GPUI keeps them"),
                }
                // And the extension popup's placement: the shown panel's.
                match with_app(|cx| gpui_window.read(cx).map(|frame| frame.extension_popup_placed.clone()).ok()).flatten() {
                    Some(cell) => overlay.root().take_over_popup(cell, HostBridge::for_window(entry.state.clone())),
                    None => log::error!("the Secant overlay could not take the popup's placement over; GPUI keeps it"),
                }
                overlay.root().attach_sidebar(entry.state.clone(), HostBridge::for_window(entry.state.clone()));
                let overlay = Rc::new(RefCell::new(overlay));
                // VoiceOver reads the shown tree now: GPUI's adapter gives
                // the view back first (a view holds one).
                entry.window.release_a11y();
                // Safety: the chrome view is live, as for the attach above,
                // and destroy drops this access before the host releases it.
                let access = unsafe { secant_overlay::OverlayAccess::attach(view, &overlay, entry.window.frame_wake().clone()) };
                access.set_view_focused(entry.window.is_active());
                SecantOverlaySlot::Live(overlay, Rc::new(access))
            }
            Err(error) => {
                log::error!("the Secant overlay did not attach: {error}");
                SecantOverlaySlot::Failed
            }
        };
        *entry.secant_overlay.borrow_mut() = Some(next);
    }
    let Some(overlay) = entry.secant_overlay() else {
        // Still waiting to attach, it counts ticks: the clock must not sleep.
        let waiting = matches!(entry.secant_overlay.borrow().as_ref(), Some(SecantOverlaySlot::Waiting { .. }));
        return SurfaceReport { next_vsync: waiting && visible, ..SurfaceReport::default() };
    };
    // What only the GPUI root holds, read before any borrow of the state.
    let gpui_window = entry.gpui_window;
    let facts = with_app(|cx| gpui_window.read(cx).map(|frame| frame.root_facts()).ok()).flatten().unwrap_or_default();
    let (paint_spec, content_frame) = {
        let state = entry.state.borrow();
        let theme = entry.theme_shared.borrow();
        (secant_overlay::OverlayPaint::capture(&state, &theme, &facts), state.content_frame.clone())
    };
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
            overlay.sync_page(content_frame.as_ref());
            let report = overlay.tick(paint_spec, now, visible);
            if let Some(access) = &access
                && (report.drew || report.next_vsync)
            {
                access.after_frame(&overlay);
            }
            // Every tick: the frame's gating flags change without this root
            // laying out (a palette opening). Deduped, so only changes leave.
            overlay.root().push_drag_zones(fullscreen);
            // A layout can ask too (a field that took focus reports it).
            (report, overlay.root().take_requests())
        }
        Err(_) => (SurfaceReport { next_vsync: true, ..SurfaceReport::default() }, Vec::new()),
    };
    // With no borrow held: VoiceOver may ask for the tree while they post.
    if let Some(access) = &access {
        access.raise_events();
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

/// After one input to the Secant overlay: run what it asked of the GPUI
/// root, and wake the clock if it changed what is shown or started
/// something timed (a tooltip's delay, a caret).
pub(crate) fn run_overlay_requests(entry: &WindowEntry, overlay: &RefCell<secant_overlay::SecantOverlay>) {
    let (requests, owes_frame) = match overlay.try_borrow_mut() {
        Ok(mut overlay) => (overlay.root().take_requests(), overlay.root().owes_frame()),
        Err(_) => return,
    };
    if owes_frame {
        entry.window.frame_wake().request();
    }
    run_root_requests(entry, requests);
}

/// Run requests on the GPUI root, as the run-command FFI does. What they
/// change is shown on a frame the clock is asked for after they ran.
fn run_root_requests(entry: &WindowEntry, requests: Vec<secant_sidebar::RootRequest>) {
    if requests.is_empty() {
        return;
    }
    let gpui_window = entry.gpui_window;
    let window = entry.window.clone();
    let wake = entry.window.frame_wake().clone();
    // One input's requests are one dispatch: no frame can be drawn between
    // them.
    update_app_later(move |cx| {
        gpui_window
            .update(cx, |frame, _, _| {
                frame.window_active = window.is_active();
                frame.run_root_requests(requests);
            })
            .ok();
        wake.request();
    });
}

/// The Secant underlay's tick, on facts captured after the overlay's frame
/// wrote this tick's theme.
fn tick_underlay(entry: &WindowEntry, now: f64) -> SurfaceReport {
    let Some(underlay) = entry.underlay.borrow().clone() else {
        return SurfaceReport::default();
    };
    // A re-entrant tick (nested run loop) skips rather than double-borrows;
    // the facts are still dirty on the next one.
    let Ok(mut underlay) = underlay.try_borrow_mut() else {
        return SurfaceReport { next_vsync: true, ..SurfaceReport::default() };
    };
    let (facts, paint) = {
        let state = entry.state.borrow();
        let theme = entry.theme_shared.borrow();
        let facts = UnderlayFacts::capture(&state, &theme);
        let paint = underlay::UnderlayPaint::new(&facts, &theme);
        (facts, paint)
    };
    underlay.tick(facts, paint, now, entry.window.is_visible())
}

/// Host size/scale push, fanned out to both surfaces: the underlay's Metal
/// layer must track the window exactly or its frame fill tears at the edge.
pub fn set_window_size_and_scale(entry: &WindowEntry, width: f64, height: f64, scale_factor: f32) {
    entry.window.set_size_and_scale(width, height, scale_factor);
    let underlay = entry.underlay.borrow().clone();
    if let Some(underlay) = underlay {
        // Nothing the underlay runs calls back into the host, so the borrow
        // is free; if that ever broke, say so rather than show a stale size.
        match underlay.try_borrow_mut() {
            Ok(mut underlay) => underlay.set_size_and_scale(width, height, scale_factor),
            Err(_) => log::error!("set_window_size_and_scale: the Secant underlay is busy; resize dropped"),
        }
    }
    {
        if let Some(SecantOverlaySlot::Waiting { size, .. }) = entry.secant_overlay.borrow_mut().as_mut() {
            *size = (width, height, scale_factor);
        }
        if let Some(overlay) = entry.secant_overlay() {
            match overlay.try_borrow_mut() {
                Ok(mut overlay) => overlay.set_size_and_scale(width, height, scale_factor),
                Err(_) => log::error!("set_window_size_and_scale: the Secant overlay is busy; resize dropped"),
            }
        }
    }
}

/// Host light/dark appearance push. The Secant underlay paints no
/// appearance-dependent colour of its own: its colours are the resolved theme's.
pub fn set_window_appearance(entry: &WindowEntry, dark: bool) {
    entry.window.set_appearance(dark);
}

/// Redraw one window on its next frame tick.
pub fn notify_window(entry: &WindowEntry) {
    // Do not call ApplicationHandle::update here. Host setters can be reached
    // from a nested native run loop while GPUI's foreground executor already
    // holds the AppCell borrow. The old immediate update panicked, the FFI
    // firewall swallowed it, and the dirty state was then never painted.
    // The host's next frame tick consumes this latch once the app is free.
    entry.pending_repaint.request();
    entry.window.frame_wake().request();
}

/// The pointer left the chrome for web content: a peeked auto-hidden
/// sidebar retracts. Whether that changed anything (the window repaints).
pub(crate) fn pointer_left_chrome(state: &RefCell<WindowState>) -> bool {
    std::mem::take(&mut state.borrow_mut().sidebar_peek)
}

/// The host's keyboard focus moved onto or off a window's chrome
/// ([`BrowserFrame::set_chrome_keyboard`]).
pub fn set_chrome_keyboard(entry: &WindowEntry, held: bool) {
    if let Some(overlay) = entry.secant_overlay() {
        secant_overlay::dispatch(&overlay, |overlay| overlay.root().set_chrome_keyboard(held));
        run_overlay_requests(entry, &overlay);
    }
}

/// Redraw every window (global state changed).
/// Install the host's space catalog: settle each window's picker preview
/// against it, then repaint every window.
pub fn publish_spaces(spaces: Vec<crate::state::Space>) {
    WINDOWS.with(|windows| {
        for entry in windows.borrow().entries() {
            match entry.state.try_borrow_mut() {
                Ok(mut state) => state.settle_space_theme_preview(&spaces),
                // The preview stays until the picker closes; nothing
                // presents it in another window either way.
                Err(_) => log::warn!("publish_spaces: window state busy; preview not settled"),
            }
        }
    });
    BROWSER.with(|browser| browser.borrow_mut().spaces = spaces);
    notify_all_windows();
}

pub fn notify_all_windows() {
    WINDOWS.with(|windows| {
        for entry in windows.borrow().entries() {
            entry.pending_repaint.request();
            entry.window.frame_wake().request();
        }
    });
}

/// Whether the host routes this window's keys to GPUI: one per-window fact
///. Surfaces used to grab and release the host's keyboard one by
/// one, so Landing losing focus released keys while the palette it handed
/// off to was still open.
#[derive(Debug, Default)]
struct KeyboardClaim {
    claimed: bool,
}

impl KeyboardClaim {
    /// The event that tells the host about a changed claim, if it changed.
    fn update(&mut self, claimed: bool) -> Option<HostEvent> {
        (claimed != self.claimed).then(|| {
            self.claimed = claimed;
            HostEvent::KeyboardClaimChanged { claimed }
        })
    }
}

#[cfg(test)]
mod keyboard_claim_tests {
    use super::*;

    /// Landing (focused) then Cmd+L. The palette opens, Landing blurs,
    /// and Landing's blur used to send `palette_closed`, which released the
    /// host's keyboard: typing went to the page under the open palette.
    #[test]
    fn one_surface_closing_does_not_release_keys_another_holds() {
        let mut claim = KeyboardClaim::default();
        let landing_focused = claim.update(true);
        let palette_opened = claim.update(true);
        let landing_blurred = claim.update(true);
        let palette_closed = claim.update(false);
        assert!(matches!(
            landing_focused,
            Some(HostEvent::KeyboardClaimChanged { claimed: true })
        ));
        assert!(palette_opened.is_none());
        assert!(landing_blurred.is_none());
        assert!(matches!(
            palette_closed,
            Some(HostEvent::KeyboardClaimChanged { claimed: false })
        ));
    }

    /// RS-11 on the mounted chrome: Landing's field has the keys, then Cmd+L
    /// opens the palette, which takes focus and blurs Landing. The host must
    /// keep routing keys to the chrome the whole time and release them only
    /// when the palette closes.
    #[test]
    fn landing_then_cmd_l_never_releases_the_keys() {
        let (mut frame, _state) = test_frame::mount(|state| state.empty_state = true);
        frame.advance_unseen();
        let claims_sent = || -> Vec<bool> {
            test_frame::take_events()
                .iter()
                .filter_map(|json| {
                    let event: serde_json::Value = serde_json::from_str(json).ok()?;
                    (event["type"] == "keyboard_claim_changed").then(|| event["claimed"].as_bool())?
                })
                .collect()
        };
        claims_sent();

        // Cmd+T on Landing focuses its inline field (the Secant field reports it).
        frame.open_palette(PaletteMode::NewTab);
        frame.landing_focused_in_chrome(true);
        frame.advance_unseen();
        assert_eq!(claims_sent(), [true]);

        // Cmd+L: the palette opens and the field blurs, in one dispatch.
        frame.open_palette(PaletteMode::Navigate);
        frame.landing_focused_in_chrome(false);
        frame.advance_unseen();
        assert!(frame.palette.is_open());
        assert_eq!(claims_sent(), Vec::<bool>::new());

        frame.close_palette();
        frame.advance_unseen();
        assert_eq!(claims_sent(), [false]);
    }
}

/// The surfaces that can own this window's keys, read once from the root's
/// children. Key routing ([`Self::owner`]) and the keyboard claim
/// are both projections of it, so a
/// surface that routes every key always claims the keyboard too.
#[derive(Clone, Copy, Debug, Default)]
struct KeySurfaces {
    space_draft: bool,
    profile_creation: bool,
    rename: bool,
    icon_picker: bool,
    /// An auth or find card's field, or the cards' keyboard cursor, holds
    /// the keyboard (SF).
    surface_cards: bool,
    history: bool,
    downloads: bool,
    palette: bool,
    peek: bool,
    landing_focused: bool,
}

/// Which surface a key goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyOwner {
    DiscardSpaceDraft,
    CloseProfileCreation,
    Rename,
    IconPicker,
    SurfaceCards,
    History,
    Downloads,
    Palette,
    ClosePeek { promote: bool },
    BlurLanding,
    Unrouted,
}

impl KeySurfaces {
    fn read(frame: &BrowserFrame) -> Self {
        let (rename, icon_picker, peek) = {
            let state = frame.state.borrow();
            (
                state.rename().is_some(),
                state.icon_picker_target().is_some(),
                state.peek.is_some(),
            )
        };
        KeySurfaces {
            space_draft: frame.space_draft.borrow().is_open(),
            profile_creation: frame.profile_creation.borrow().is_open(),
            rename,
            icon_picker,
            surface_cards: frame.surface_keyboard_claimed(),
            history: frame.history_panel.is_open(),
            downloads: frame.sidebar.downloads_panel_open(),
            palette: frame.palette.is_open(),
            peek,
            landing_focused: frame.landing_input.is_focused(),
        }
    }

    /// The precedence is the stacking order. Escape discards a space draft
    /// or the profile sheet first, as one lifecycle. Rename, the icon picker, the surface cards,
    /// history, the downloads library and the palette each own every key
    /// while open, in that order. A Peek's Escape / Cmd-W / Cmd-O sit below
    /// all of them: an attached Peek must not swallow the Escape that
    /// cancels a rename or closes the palette.
    fn owner(&self, key: &str, platform: bool) -> KeyOwner {
        let escape = key == "escape";
        if escape && self.space_draft {
            KeyOwner::DiscardSpaceDraft
        } else if escape && self.profile_creation {
            KeyOwner::CloseProfileCreation
        } else if self.rename {
            KeyOwner::Rename
        } else if self.icon_picker {
            KeyOwner::IconPicker
        } else if self.surface_cards {
            KeyOwner::SurfaceCards
        } else if self.history {
            KeyOwner::History
        } else if self.downloads {
            KeyOwner::Downloads
        } else if self.palette {
            KeyOwner::Palette
        } else if self.peek && (escape || (platform && (key == "w" || key == "o"))) {
            KeyOwner::ClosePeek {
                promote: platform && key == "o",
            }
        } else if escape && self.landing_focused {
            KeyOwner::BlurLanding
        } else {
            KeyOwner::Unrouted
        }
    }

    /// Whether the host must route this window's keys to GPUI: every surface
    /// that takes typing.
    fn claims_keyboard(&self) -> bool {
        self.palette
            || self.landing_focused
            || self.history
            || self.downloads
            || self.space_draft
            || self.profile_creation
            || self.rename
            || self.icon_picker
            || self.surface_cards
    }
}

#[cfg(test)]
mod key_routing_tests {
    use super::*;

    fn route(surfaces: KeySurfaces, key: &str) -> KeyOwner {
        surfaces.owner(key, false)
    }

    /// history, the downloads library and the palette stack in that
    /// order, and each takes every key, not only Escape.
    #[test]
    fn history_then_library_then_palette_own_the_keys() {
        let all = KeySurfaces {
            history: true,
            downloads: true,
            palette: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(all, "a"), KeyOwner::History);
        assert_eq!(route(all, "escape"), KeyOwner::History);
        let library_and_palette = KeySurfaces {
            history: false,
            ..all
        };
        assert_eq!(route(library_and_palette, "a"), KeyOwner::Downloads);
        let palette = KeySurfaces {
            downloads: false,
            ..library_and_palette
        };
        assert_eq!(route(palette, "down"), KeyOwner::Palette);
    }

    #[test]
    fn rename_and_the_icon_picker_sit_above_every_panel() {
        let panels = KeySurfaces {
            history: true,
            downloads: true,
            palette: true,
            ..KeySurfaces::default()
        };
        let renaming = KeySurfaces {
            rename: true,
            icon_picker: true,
            ..panels
        };
        assert_eq!(route(renaming, "a"), KeyOwner::Rename);
        assert_eq!(
            route(
                KeySurfaces {
                    rename: false,
                    ..renaming
                },
                "a"
            ),
            KeyOwner::IconPicker
        );
    }

    /// An auth or find card holding the keyboard sits under the icon picker
    /// and over every panel, where SF placed it in the old key chain.
    #[test]
    fn surface_cards_sit_between_the_icon_picker_and_the_panels() {
        let cards = KeySurfaces {
            surface_cards: true,
            history: true,
            downloads: true,
            palette: true,
            peek: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(cards, "a"), KeyOwner::SurfaceCards);
        assert_eq!(route(cards, "escape"), KeyOwner::SurfaceCards);
        let picking = KeySurfaces {
            icon_picker: true,
            ..cards
        };
        assert_eq!(route(picking, "a"), KeyOwner::IconPicker);
    }

    /// Escape-only owners take Escape and let every other key through to
    /// the surface below.
    #[test]
    fn a_draft_takes_escape_and_passes_typing_down() {
        let surfaces = KeySurfaces {
            space_draft: true,
            profile_creation: true,
            rename: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(surfaces, "escape"), KeyOwner::DiscardSpaceDraft);
        assert_eq!(route(surfaces, "a"), KeyOwner::Rename);
        let surfaces = KeySurfaces {
            space_draft: false,
            ..surfaces
        };
        assert_eq!(route(surfaces, "escape"), KeyOwner::CloseProfileCreation);
    }

    #[test]
    fn a_peek_closes_only_under_no_key_owning_surface() {
        let peek = KeySurfaces {
            peek: true,
            ..KeySurfaces::default()
        };
        assert_eq!(
            route(peek, "escape"),
            KeyOwner::ClosePeek { promote: false }
        );
        assert_eq!(
            peek.owner("w", true),
            KeyOwner::ClosePeek { promote: false }
        );
        assert_eq!(peek.owner("o", true), KeyOwner::ClosePeek { promote: true });
        assert_eq!(route(peek, "w"), KeyOwner::Unrouted);
        let under_palette = KeySurfaces {
            palette: true,
            ..peek
        };
        assert_eq!(route(under_palette, "escape"), KeyOwner::Palette);
    }

    #[test]
    fn escape_blurs_a_focused_landing_and_nothing_else_routes() {
        let landing = KeySurfaces {
            landing_focused: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(landing, "escape"), KeyOwner::BlurLanding);
        assert_eq!(route(landing, "a"), KeyOwner::Unrouted);
        assert_eq!(route(KeySurfaces::default(), "escape"), KeyOwner::Unrouted);
    }

    /// RS-11 and routing agree: a surface that takes every key also claims
    /// the host's keyboard, or its keys would go to the page.
    #[test]
    fn every_surface_that_takes_typing_claims_the_keyboard() {
        let typing = [
            KeySurfaces {
                rename: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                icon_picker: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                surface_cards: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                history: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                downloads: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                palette: true,
                ..KeySurfaces::default()
            },
        ];
        for surfaces in typing {
            assert_ne!(route(surfaces, "a"), KeyOwner::Unrouted, "{surfaces:?}");
            assert!(
                surfaces.claims_keyboard(),
                "{surfaces:?} routes keys without claiming them"
            );
        }
        assert!(!KeySurfaces::default().claims_keyboard());
    }
}

/// What one host tick may do with a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameGate {
    /// GPUI foreground work owns the app: skip this tick, the window is alive.
    Skip,
    /// The window answered: fire its frame.
    Draw,
    /// The window is dead; the host must stop its frame clock.
    Dead,
}

impl FrameGate {
    /// `probe` is `None` when the app was borrowed, else whether the gpui
    /// window answered an update.
    fn from_probe(probe: Option<bool>) -> Self {
        match probe {
            None => FrameGate::Skip,
            Some(true) => FrameGate::Draw,
            Some(false) => FrameGate::Dead,
        }
    }
}

/// Probe one gpui window while the app is free: `Some(answered)`, or `None`
/// when GPUI foreground work owns the app. With the app free no update is in
/// progress, so no window is legitimately out of its slot: a window that
/// cannot be updated now is gone for good — removed, or taken by an update a
/// panic unwound through (gpui puts it back only on the normal return path).
fn probe_window(window: gpui::WindowHandle<BrowserFrame>) -> Option<bool> {
    GPUI_APP.with(|slot| {
        let slot = slot.borrow();
        let (app, _) = slot.as_ref()?;
        app.try_update(|cx| window.update(cx, |_, _, _| ()).is_ok()).ok()
    })
}

/// Prepare one host-driven frame without ever re-entering GPUI's AppCell, and
/// decide from the window's observable liveness what the tick does.
///
/// The liveness is probed every tick, not inferred from where a panic was
/// caught: a panic in an input handler, a resize, or a host push kills the
/// gpui window exactly like a panicking draw, and none of those paths can
/// tell which window an unwind went through. A dead window is poisoned here,
/// once, and the host stops its frame clock instead of ticking a corpse.
///
/// A pending repaint is cleared only once the window answered, so contention
/// cannot lose the dirty edge.
pub fn prepare_window_frame(entry: &WindowEntry) -> FrameGate {
    if entry.window.is_poisoned() {
        return FrameGate::Dead;
    }
    let pending_repaint = entry.pending_repaint.clone();
    // Cover the app update with the same dispatch guard as every other
    // host->GPUI entry. The AppCell borrow made by try_update is released
    // before this guard drops and drains any re-entrant host work.
    let gate = {
        let _guard = DispatchGuard::enter();
        FrameGate::from_probe(probe_window(entry.gpui_window))
    };
    match gate {
        FrameGate::Draw => pending_repaint.finish_attempt(true),
        FrameGate::Dead => entry
            .window
            .poison("prepare_window_frame: overlay gpui window gone"),
        FrameGate::Skip => {}
    }
    gate
}

impl BrowserFrame {
    /// The root and every child controller, sharing the window's state, the
    /// theme cell and a bridge clone, never the root itself (root->child
    /// calls only).
    pub(crate) fn new(
        state: Rc<RefCell<WindowState>>,
        theme_shared: Rc<RefCell<Theme>>,
        initial_theme: Theme,
    ) -> Self {
        let bridge = HostBridge {
            state: state.clone(),
        };
        let overlay_glass = Rc::new(RefCell::new(overlay_glass::OverlayGlassUi::default()));
        // The ephemeral create-space command. It never enters
        // WindowState/BROWSER.
        let space_draft = Rc::new(RefCell::new(space_ftux::SpaceDraftController::default()));
        let profile_creation = Rc::new(RefCell::new(space_ftux::ProfileSheetState::default()));
        let theme_picker = theme_picker::ThemePickerState::new(
            state.clone(),
            bridge.clone(),
            space_draft.clone(),
        );
        let history_panel = history::HistoryPanelState::new(state.clone(), bridge.clone());
        let palette = palette::PaletteState::new(state.clone(), bridge.clone());
        // Landing is a real page, so its new-tab field is separate from the
        // modal palette. It shares only the host event contract.
        let landing_input = landing::LandingState::new(bridge.clone());
        // The window-drag zones (frame/drag_regions.rs): the Secant root
        // measures them, this root writes the gate.
        let drag_regions: Rc<RefCell<drag_regions::DragRegionUi>> =
            Rc::new(RefCell::new(drag_regions::DragRegionUi::default()));
        let top_bar = top_bar::TopBarState::new(
            state.clone(),
            space_draft.clone(),
            top_bar::TopBarSource::Window,
        );
        // The Peek's chrome is the same component pointed at the Peek's own
        // facts, never a lookalike.
        let peek_bar = top_bar::TopBarState::new(
            state.clone(),
            space_draft.clone(),
            top_bar::TopBarSource::Peek,
        );
        let swipe_ui: swipe::SwipeUi = Rc::new(RefCell::new(None));
        let sidebar = SidebarState::new(state.clone(), bridge.clone(), swipe_ui.clone());
        // Library · Spaces: the full-window overview. It shares the
        // owned-surface claim cell to claim the page it covers.
        let surfaces_ui = Rc::new(RefCell::new(surfaces::SurfacesUi::default()));
        let spaces_overview = library_overview::SpacesOverviewState::new(state.clone());
        BrowserFrame {
            state,
            drag_regions,
            overlay_glass,
            surfaces_ui,
            spaces_overview,
            bridge,
            window_active: false,
            theme: initial_theme,
            theme_shared,
            theme_picker,
            history_panel,
            palette,
            landing_input,
            top_bar,
            peek_bar,
            sidebar,
            space_draft,
            profile_creation,
            rebind_notice: None,
            slide_clock: AnimClock::new(),
            sidebar_clock: AnimClock::new(),
            sidebar_width_ease: None,
            theme_travel: None,
            keyboard_claim: KeyboardClaim::default(),
            swipe_ui,
            swipe_clock: AnimClock::new(),
            swipe_scroll_last: None,
            swipe_armed: None,
            landing_clock: AnimClock::new(),
            peek_clock: AnimClock::new(),
            peek_recede_from: 0.0,
            peek_recede_to: 0.0,
            peek_recede_ms: BrowserFrame::PEEK_RECEDE_MS,
            peek_recede_closing: false,
            peek_close: None,
            peek_open_clock: AnimClock::new(),
            peek_open_generation: 0,
            peek_origin: None,
            peek_first_frame_logged: 0,
            last_presentation: None,
            peek_frame: None,
            prev_empty_state: false,
            site_menu: menus::SiteMenu::new(),
            icon_picker: spaces::IconPickerState::default(),
            extension_pending_id: None,
            extension_popup: None,
            extension_popup_right: None,
            extension_popup_placed: Default::default(),
        }
    }

    /// The one gateway for what the overview asks, from either chrome.
    fn run_overview_event(
        &mut self,
        event: &library_overview::OverviewEvent,
    ) {
        use library_overview::{OverviewEvent, OverviewItem};
        match event {
            OverviewEvent::Go { space, item } => {
                // The switch is the ordinary one (its slide and theme flow
                // untouched); the coordinator serializes the selection after
                // it, so the row opens in the space it belongs to.
                if self.state.borrow().active_space_id != Some(*space) {
                    self.request_space_switch(*space);
                }
                match item {
                    Some(OverviewItem::Tab(target)) => self.emit(HostEvent::TabSelected {
                        target: target.clone(),
                    }),
                    Some(OverviewItem::Saved(target)) => {
                        self.emit(HostEvent::SavedTabActivated {
                            target: target.clone(),
                        })
                    }
                    None => {}
                }
                self.sidebar.close_downloads_panel();
            }
            OverviewEvent::MoveTab { target, space } => {
                self.emit(HostEvent::TabMovedToSpace {
                    target: target.clone(),
                    space_id: space.to_string(),
                });
            }
            OverviewEvent::NewSpace => self.open_space_draft(),
        }
    }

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
    // The shared theme cell outlives the root's closure: the entry keeps a
    // clone so the underlay (attached later) reads the same resolved tokens.
    let theme_shared = Rc::new(RefCell::new(initial_theme.clone()));
    let theme_shared_for_entry = theme_shared.clone();

    // The window's first render runs inside `open_window`, under the AppCell
    // borrow and the GPUI_APP slot's borrow: any host call it makes (an
    // event, a geometry report) must queue. The guard spans the whole
    // function and drops after both borrows are released, delivering them.
    let _guard = DispatchGuard::enter();
    let entry = GPUI_APP.with(|app_slot| -> Result<WindowEntry, String> {
        let mut app_slot = app_slot.borrow_mut();
        if app_slot.is_none() {
            let platform = TangentPlatform::new();
            let app = gpui::Application::with_platform(platform.clone())
                .run_embedded(gpui_base::apply_system_reduce_motion);
            *app_slot = Some((app, platform));
        }
        let (app, platform) = app_slot.as_ref().expect("initialized above");

        platform.set_next_parent_view(parent_view, scale_factor);

        let state_for_view = state.clone();
        let opened = app.try_update(|cx: &mut gpui::App| {
            use gpui::AppContext as _;
            cx.open_window(embedded_window_options(width, height), move |_, cx| {
                cx.new(|_| BrowserFrame::new(state_for_view, theme_shared, initial_theme))
            })
            .map_err(|e| format!("failed to open embedded window: {e:?}"))
        });
        // A host that creates a window from inside GPUI's own work (a nested
        // native run loop) gets a recoverable error, not a re-entrant borrow.
        let gpui_window =
            opened.map_err(|_| "GPUI app is busy; window not created".to_string())??;

        let window = platform
            .take_last_window()
            .ok_or_else(|| "platform did not record the opened window".to_string())?;

        Ok(WindowEntry {
            window,
            gpui_window,
            state,
            theme_shared: theme_shared_for_entry,
            underlay: Rc::new(RefCell::new(None)),
            pending_repaint: PendingRepaint::for_new_window(),
            secant_overlay: Rc::new(RefCell::new(Some(SecantOverlaySlot::Waiting {
                view: parent_view,
                ticks: 0,
                size: (width, height, scale_factor),
            }))),
        })
    })?;

    let handle = WINDOWS.with(|windows| windows.borrow_mut().insert(entry.clone()));

    WindowState::report_viewport_geometry(&entry.state);
    Ok(handle)
}

/// Tear down a window. A stale or already-destroyed handle is a no-op — the
/// registry's generation check makes late host calls harmless by
/// construction.
pub fn destroy_window(handle: u64) {
    let Some(entry) = WINDOWS.with(|windows| windows.borrow_mut().remove(handle)) else {
        return;
    };
    entry.state.borrow_mut().clear_callbacks();
    entry.window.clear_callbacks();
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
    // The Secant overlay goes first, while the chrome view is alive: its
    // layer comes off and GPUI's layers show again.
    if let Some(SecantOverlaySlot::Live(overlay, access)) = entry.secant_overlay.borrow_mut().take() {
        // Gives the view its own class back while it is alive.
        drop(access);
        match Rc::try_unwrap(overlay) {
            Ok(overlay) => overlay.into_inner().detach(),
            Err(_) => log::error!("destroy_window: the Secant overlay is still borrowed; its layer stays"),
        }
    }
    // The underlay dies with its window: take it out of the shared slot
    // (clones of the entry see `None` from here on), and take its layer off
    // the host view while the view is still alive.
    if let Some(underlay) = entry.underlay.borrow_mut().take() {
        match Rc::try_unwrap(underlay) {
            Ok(underlay) => underlay.into_inner().detach(),
            Err(_) => log::error!("destroy_window: the Secant underlay is still borrowed; its layer stays"),
        }
    }

    // Removal needs the app; when the host destroys a window from inside a
    // GPUI dispatch or GPUI's own work, it queues instead of being dropped
    // (a dropped removal leaked the gpui window and its renderer).
    let target = entry.gpui_window;
    update_app_later(move |cx| {
        target
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    });
}

/// The chrome→host event pipe, cloneable so child entities can emit without
/// holding a `BrowserFrame` reference. Wraps the window state solely to reach
/// the host callback; delivery is deferred to dispatch exit exactly like
/// [`BrowserFrame::emit`] always was.
#[derive(Clone)]
pub(crate) struct HostBridge {
    state: Rc<RefCell<WindowState>>,
}

impl HostBridge {
    /// The bridge of the window that owns `state`, for an answer that
    /// arrives outside every view (a native alert's completion).
    pub(crate) fn for_window(state: Rc<RefCell<WindowState>>) -> Self {
        Self { state }
    }

    /// Typed event in, JSON on the wire, delivery deferred to dispatch exit.
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        if let Some(json) = event.to_json() {
            self.send_event(&json);
        }
    }

    fn send_event(&self, event_json: &str) {
        // Never invoke the host synchronously from inside a GPUI dispatch:
        // the host may react by re-entering FFI setters (tab_selected ->
        // ActivateTabAt -> observer -> set_active_tab) or by pumping a NESTED
        // run loop (native menus), which drains GPUI's executor queue while
        // the AppCell borrow is still held — an abort. Deferring to the
        // outermost DispatchGuard drop (FIFO, so event order is preserved)
        // makes host re-entry structurally impossible mid-borrow; outside a
        // dispatch the event still fires immediately.
        let Ok(c_str) = std::ffi::CString::new(event_json) else {
            // Length only: payloads can carry what a user typed (HTTP auth).
            log::warn!(
                "send_event: payload contains NUL, dropped ({} bytes)",
                event_json.len()
            );
            return;
        };
        call_host(HostCall::Event {
            state: Rc::downgrade(&self.state),
            json: c_str,
        });
    }
}

/// One window's browser chrome: the plain state behind the Secant overlay.
/// The GPUI window hosts it, empty, until P3B-3 removes that window.
pub struct BrowserFrame {
    state: Rc<RefCell<WindowState>>,
    /// The tab-drag machine (drag.rs), shared with the sidebar's drop zones.
    /// The window-drag zones (frame/drag_regions.rs): the Secant root
    /// measures them, this root writes the gate each frame, and the host
    /// NSView claims the rects and starts the native drag.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// The frontmost floating surface's native backdrop.
    overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
    /// Owned-surface presentation (frame/surfaces.rs): activation-guard
    /// clocks, expanded quiet cards, and the card rects claimed from the host.
    surfaces_ui: Rc<RefCell<surfaces::SurfacesUi>>,
    /// Cloneable chrome→host event pipe; [`BrowserFrame::emit`] delegates
    /// here.
    bridge: HostBridge,
    /// The host's key-window fact as of the last input. Prompts answer only
    /// in an active window, so it starts false.
    window_active: bool,
    /// Resolved design tokens for this window's chrome.
    theme: Theme,
    /// The same resolved tokens behind a shared cell, written once per frame
    /// right after `self.theme` is resolved.
    theme_shared: Rc<RefCell<Theme>>,
    /// The space theme picker.
    theme_picker: theme_picker::ThemePickerState,
    /// The History browse panel. Its entries are `WindowState`'s.
    history_panel: history::HistoryPanelState,
    /// Library · Spaces, the full-window overview: it follows
    /// `WindowState::library` itself, and the frame routes the Library's keys
    /// to it while Spaces shows.
    spaces_overview: library_overview::SpacesOverviewState,
    /// The command palette: its mode, query, selection and presence.
    palette: palette::PaletteState,
    /// Landing's inline new-tab field. It is page content, not a palette
    /// mode, so focusing it never participates in `zones_enabled`.
    landing_input: landing::LandingState,
    /// The top bar's transient state (copy confirmation, host notice).
    top_bar: top_bar::TopBarState,
    /// The same bar state, projecting the attached Peek's own page.
    peek_bar: top_bar::TopBarState,
    /// The sidebar's state: sections, library, rename, sheet motion.
    sidebar: SidebarState,
    /// Ephemeral command-construction state; never a host projection.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Per-window profile creation sheet state. Chromium creation authority
    /// remains host-side; this holds only the submitted command generation.
    profile_creation: Rc<RefCell<space_ftux::ProfileSheetState>>,
    /// Dismissible, non-modal receipt for a committed profile rebind whose
    /// affected viewports degraded to Landing.
    rebind_notice: Option<String>,
    /// Tracks the space-switch slide; its own clock is in
    /// `WindowState::space_slide`.
    slide_clock: AnimClock,
    /// The sidebar width ease used by both Cmd+S and the chrome button.
    sidebar_clock: AnimClock,
    /// That ease's endpoints, while it runs.
    sidebar_width_ease: Option<(f32, f32)>,
    /// Space-switch color travel: the theme displayed *before* the
    /// current slide began, keyed by the slide's start Instant so the from-
    /// theme is captured exactly once when a new slide arms.
    theme_travel: Option<(std::time::Instant, Theme)>,
    /// The keyboard claim last sent to the host.
    keyboard_claim: KeyboardClaim,
    /// The continuous space-swipe gesture (frame/swipe.rs): this root owns
    /// the state machine and the sidebar shows the neighbor column from a
    /// clone of this cell. `None` = idle.
    swipe_ui: swipe::SwipeUi,
    /// Drives the swipe's release spring and the mouse-wheel silence release
    /// ([`BrowserFrame::swipe_tick`]).
    swipe_clock: AnimClock,
    /// Last scroll-wheel event seen, ignored ones included: wheels emit no
    /// Started/Ended, so a gesture begins on the first strong-horizontal
    /// move after >350ms of scroll silence (frame/swipe.rs).
    swipe_scroll_last: Option<std::time::Instant>,
    // Fingers-down arm: TouchPhase::Started only ARMS a swipe; the first
    // strong-horizontal Moved begins it. MayBegin (folded into the Began kind)
    // fires on every finger REST, and a gesture born there with no movement
    // would thrash the drag-zone gate.
    swipe_armed: Option<std::time::Instant>,
    /// Empty-state "Landing" arrival: stamped on the
    /// empty_state false→true edge. Stopped when it completes so a bounce
    /// back replays it.
    landing_clock: AnimClock,
    /// The Peek recede transition. `peek_recede_from` is where the recede was
    /// when this transition was stamped and `peek_recede_to` is where it is
    /// heading (1.0 while a Peek is attached, 0.0 once it is gone); the clock
    /// supplies the progress between them. Storing the START rather than
    /// assuming 0.0 is what lets a Peek dismissed mid-open reverse from
    /// wherever it actually got to instead of snapping out to full recede
    /// first.
    peek_clock: AnimClock,
    peek_recede_from: f32,
    peek_recede_to: f32,
    /// The duration and curve of the CURRENT recede transition: the open's
    /// 190ms cubic ease-out, or, while a close melt runs, the melt's own
    /// duration on its quadratic ease-out, so the island comes back in sync
    /// with the card (one clock shape).
    peek_recede_ms: f32,
    peek_recede_closing: bool,
    /// A Peek close in flight: the card
    /// melts back into its link over [`Self::PEEK_CLOSE_MS`] WITH its page
    /// (the host keeps the page attached because the dismiss event is held
    /// here until the melt ends), then the stored event is emitted once and
    /// the host retires the record. Cleared when the snapshot goes away or
    /// changes generation.
    peek_close: Option<PeekClose>,
    /// The Peek's growth out of the link that opened it. Keyed by generation
    /// so a second Peek replaces the first's animation instead of inheriting
    /// its finished clock and appearing fully grown. The growth runs at most
    /// once per generation: a park stops (and un-stamps) the clock, and an
    /// unstamped clock reads progress 1.0, so a reattach under the SAME
    /// generation is settled by rule.
    peek_open_clock: AnimClock,
    peek_open_generation: u64,
    /// The current Peek's link background, keyed by the PNG bytes it was
    /// sampled from, so the growth does not re-decode a PNG every tick.
    peek_origin: Option<PeekOrigin>,
    /// Generation whose first card frame has been logged (one `info` line per
    /// open: whether the link snapshot was there for it).
    peek_first_frame_logged: u64,
    /// The last Peek presentation DELIVERED to the host
    /// ([`WindowState::report_peek_presentation`]) — the
    /// change detector for the per-tick report. `None` until the first
    /// delivery, and only ever written on delivery, so a callback installed
    /// late still receives the current facts on the next frame.
    last_presentation: Option<crate::state::PeekPresentationReport>,
    /// This frame's Peek motion, for the chrome that paints the card.
    peek_frame: Option<PeekMotion>,
    /// Tracks the previous frame's empty_state to detect the arrival edge.
    prev_empty_state: bool,
    /// The site menu behind the top bar's sliders button (menus.rs).
    site_menu: menus::SiteMenu,
    /// The icon picker's motion, shown target and result cache.
    icon_picker: spaces::IconPickerState,
    /// Extension whose popup is still loading. Keeping the source menu
    /// visible during this phase preserves a stable visual anchor.
    extension_pending_id: Option<String>,
    /// The open extension popup's page size (host fact; extension_popup.rs),
    /// the right edge of the top-bar button it was opened from (None: the
    /// site menu's slot), and the page rect last reported to the host.
    extension_popup: Option<Size<Pixels>>,
    extension_popup_right: Option<Pixels>,
    extension_popup_placed: extension_popup::PopupPlaced,
}

impl BrowserFrame {
    /// The one way chrome talks to the host: typed event in, JSON on the
    /// wire, delivery deferred to dispatch exit. Delegates to [`HostBridge`].
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        self.bridge.emit(event);
    }

    /// One input's requests from the Secant chrome, as one dispatch. What the
    /// palette asks of the root runs once they all have.
    pub(crate) fn run_root_requests(&mut self, requests: Vec<secant_sidebar::RootRequest>) {
        for request in requests {
            self.run_root_request(request);
        }
        self.run_palette_events();
    }

    /// One thing the Secant chrome asked of this root.
    fn run_root_request(&mut self, request: secant_sidebar::RootRequest) {
        match request {
            secant_sidebar::RootRequest::Command(command) => self.run_command(command),
            secant_sidebar::RootRequest::SwitchSpace(space) => self.request_space_switch(space),
            secant_sidebar::RootRequest::OpenPalette => self.open_palette(PaletteMode::Navigate),
            secant_sidebar::RootRequest::ToggleSiteMenu => self.toggle_site_menu_held(),
            secant_sidebar::RootRequest::PaletteInput(value) => self.palette.input_from_chrome(value),
            secant_sidebar::RootRequest::PaletteArm(arm) => self.palette.arm_from_chrome(arm),
            secant_sidebar::RootRequest::PaletteSubmit => self.palette.submit_from_chrome(),
            secant_sidebar::RootRequest::PaletteActivate(arm) => self.palette.activate_from_chrome(arm),
            secant_sidebar::RootRequest::ClosePalette => self.close_palette(),
            secant_sidebar::RootRequest::RunExtensionAction { id, right } => self.run_extension_action(id, Some(crate::ui_types::px(right))),
            secant_sidebar::RootRequest::AnswerSurface { id, action, choices } => self.answer_surface(id, action, choices),
            secant_sidebar::RootRequest::ExpandSurface(id) => {
                self.surfaces_ui.borrow_mut().expand_from_chrome(id);
            }
            secant_sidebar::RootRequest::ToggleSurfaceOption { id, key, multiple } => {
                self.surfaces_ui.borrow_mut().toggle_from_chrome(id, key, multiple);
            }
            secant_sidebar::RootRequest::SignIn { id, credentials } => {
                self.sign_in_from_chrome(id, credentials);
            }
            secant_sidebar::RootRequest::Find { id, action, query } => {
                self.find_from_chrome(id, action, query);
            }
            secant_sidebar::RootRequest::AnswerFeedback { alert, answer, answers } => {
                self.settle_feedback(alert, answer, answers);
            }
            secant_sidebar::RootRequest::SiteMenu(press) => self.site_menu_from_chrome(press),
            secant_sidebar::RootRequest::CardFieldFocused(focused) => {
                self.card_field_focused_in_chrome(focused);
            }
            secant_sidebar::RootRequest::LandingFocused(focused) => self.landing_focused_in_chrome(focused),
            secant_sidebar::RootRequest::ClosePeek { peek, promote } => self.begin_peek_close(&peek, promote),
            secant_sidebar::RootRequest::PeekKey { key, platform } => {
                if let KeyOwner::ClosePeek { promote } = KeySurfaces::read(self).owner(key, platform) {
                    let peek = self.state.borrow().peek.clone();
                    if let Some(peek) = peek {
                        self.begin_peek_close(&peek, promote);
                    }
                }
            }
            secant_sidebar::RootRequest::CopyPeekUrl => self.peek_bar.copy_url(),
            secant_sidebar::RootRequest::SwipeScroll { dx, dy, phase, momentum } => self.apply_swipe_scroll(dx, dy, phase, momentum),
            secant_sidebar::RootRequest::LandingSubmit(input) => self.landing_submit_from_chrome(input),
            secant_sidebar::RootRequest::Draft(press) => self.space_draft_from_chrome(press),
            secant_sidebar::RootRequest::OpenLibrary(section) => self.open_library(section),
            secant_sidebar::RootRequest::Library(press) => self.sidebar.library_from_chrome(press),
            secant_sidebar::RootRequest::History(press) => self.history_panel.history_from_chrome(press),
            secant_sidebar::RootRequest::CloseTransientUi => self.close_transient_ui(),
            secant_sidebar::RootRequest::Overview(event) => self.run_overview_event(&event),
            secant_sidebar::RootRequest::ReadingList(press) => self.sidebar.reading_list_from_chrome(press),
            secant_sidebar::RootRequest::SidebarResize(step) => match step {
                secant_sidebar_edge::SidebarResize::Begin => self.begin_sidebar_resize(),
                secant_sidebar_edge::SidebarResize::Move(x) => self.update_sidebar_resize(px(x)),
                secant_sidebar_edge::SidebarResize::End => self.end_sidebar_resize(),
            },
            secant_sidebar::RootRequest::SidebarPeek(peek) => self.set_sidebar_peek(peek),
            secant_sidebar::RootRequest::DismissRebindNotice => self.dismiss_rebind_notice(),
            secant_sidebar::RootRequest::IconPicker(press) => self.icon_picker_from_chrome(press),
            secant_sidebar::RootRequest::ThemePicker(press) => self.theme_picker.from_chrome(press),
            secant_sidebar::RootRequest::Profile(press) => self.profile_sheet_from_chrome(press),
            secant_sidebar::RootRequest::Rename(press) => self.sidebar.rename_from_chrome(press),
        }
    }

    /// The auto-hidden sidebar's peek: the one write, from the edge's reveal
    /// and retract in either chrome.
    fn set_sidebar_peek(&mut self, peek: bool) {
        let mut state = self.state.borrow_mut();
        if state.sidebar_peek != peek {
            state.sidebar_peek = peek;
            drop(state);
        }
    }

    /// A press on the rebind notice clears it.
    fn dismiss_rebind_notice(&mut self) {
        self.rebind_notice = None;
    }

    /// The site-menu button: flip the root-owned overlay and mirror the new
    /// state back so the button renders held.
    fn toggle_site_menu_held(&mut self) {
        self.toggle_site_menu();
        let held = self.site_menu.is_open();
        self.top_bar.set_site_menu_held(held);
    }

    /// The Spaces overview for the Secant root; it has the arrows and Enter
    /// exactly while the key router gives them to the Library.
    fn overview_projection(&self) -> Option<library_overview::OverviewProjection> {
        let keys = KeySurfaces::read(self).owner("down", false) == KeyOwner::Downloads;
        self.spaces_overview.projection(keys)
    }

    /// The frame facts the root publishes, for the behavioural gate.
    #[cfg(test)]
    pub(super) fn frame_fact_lines(&self) -> Vec<String> {
        let base = self.theme_shared.borrow().frame_base;
        let zones = self.drag_regions.borrow().enabled;
        let mut lines = vec![
            format!("theme {:.3} {:.3} {:.3} {:.3}", base.h, base.s, base.l, base.a),
            format!("drag zones {}", if zones { "enabled" } else { "gated" }),
        ];
        lines.push(match &self.last_presentation {
            Some(report) => format!(
                "peek report recede {:.2} presented {:?} snapshot {:.2} plate {:08x} scrim {:08x}",
                report.recede, report.presented, report.snapshot_alpha, report.plate_argb, report.scrim_argb
            ),
            None => "peek report none".into(),
        });
        // Only while a swipe is up. A settling swipe's progress runs on real
        // time, so it reads as where it is going.
        if let Some(swipe) = self.swipe_ui.borrow().as_ref() {
            lines.push(match swipe.phase {
                swipe::SwipePhase::Dragging => format!("swipe from {} dragging at {:.3}", swipe.anchor, swipe.display_progress()),
                swipe::SwipePhase::Settling { target } => format!("swipe from {} settling to {target:.0}", swipe.anchor),
            });
        }
        lines
    }

    /// One host frame of the root's facts: every motion steps, the frame's
    /// facts are worked out from where they landed, and the report says what
    /// the clock must do next: the next vsync while anything moves, a timed
    /// wake while only a hold is running, nothing once all of it has settled.
    pub(crate) fn advance_unseen(&mut self) -> SurfaceReport {
        self.step_motion();
        self.sync_site_menu();
        let frame = self.advance_frame();
        let transients = self.top_bar.advance_transients().join(self.peek_bar.advance_transients());
        if !frame.fullscreen {
            if !frame.layout.hidden {
                self.sidebar.advance_unseen();
            }
            self.sync_landing_arrival(frame.empty_state, frame.draft_open);
            self.spaces_overview.follow();
            self.sync_surfaces();
            self.theme_picker.advance();
            self.sync_icon_picker();
        }
        transients.join(SurfaceReport { next_vsync: self.motion_is_live(), ..SurfaceReport::default() })
    }

    /// Step every clock-driven motion, before the frame reads them. A motion
    /// that lands here stops its clock.
    fn step_motion(&mut self) {
        #[cfg(test)]
        if anim::frames_held() {
            return;
        }
        self.advance_sidebar_width();
        if self.peek_clock.is_running() && !self.advance_peek_recede() {
            self.peek_clock.finish();
        }
        if self.peek_open_clock.is_running()
            && self.peek_open_clock.progress(Self::PEEK_CARD_LEAD_MS + Self::PEEK_OPEN_MS) >= 1.0
        {
            self.peek_open_clock.finish();
        }
        let melted = self
            .peek_close
            .as_ref()
            .is_some_and(|close| close.clock.is_running() && close.clock.progress(Self::PEEK_CLOSE_MS) >= 1.0);
        if melted {
            self.finish_peek_close();
            if let Some(close) = self.peek_close.as_mut() {
                close.clock.finish();
            }
        }
        if self.landing_clock.is_running() && self.landing_clock.progress(LANDING_ARRIVAL_MS) >= 1.0 {
            self.landing_clock.finish();
        }
        if self.swipe_clock.is_running() && !self.swipe_tick() {
            self.swipe_clock.finish();
        }
        self.spaces_overview.advance();
    }

    /// Whether anything on screen still moves with time, after this frame
    /// armed what it needed. Each term ends by itself.
    fn motion_is_live(&self) -> bool {
        let library_sliding = self
            .state
            .borrow()
            .library
            .as_ref()
            .is_some_and(|library| library.leg_progress(anim::PANEL_ENTER_MS) < 1.0);
        library_sliding
            || self.sidebar_width_ease.is_some()
            || self.slide_clock.is_running()
            || self.peek_clock.is_running()
            || self.peek_open_clock.is_running()
            || self.peek_close.as_ref().is_some_and(|close| close.clock.is_running())
            || self.landing_clock.is_running()
            || self.swipe_clock.is_running()
            || self.sidebar.is_moving()
            || self.spaces_overview.is_moving()
            || self.site_menu.is_moving()
            || self.palette.is_moving()
            || self.history_panel.is_moving()
            || self.icon_picker.presence.is_moving()
            || self.theme_picker.is_moving()
    }

    /// The facts the Secant chrome shows that only this root holds.
    pub(crate) fn root_facts(&self) -> secant_top_bar::RootFacts {
        secant_top_bar::RootFacts {
            site_menu_open: self.site_menu.is_open(),
            site_menu: self.site_menu_projection(),
            draft_open: self.space_draft.borrow().is_presented(),
            copied_ago: self.top_bar.copied_ago(),
            notice: self.top_bar.notice_ago(),
            prompts: self.surfaces_ui.borrow().prompt_facts(),
            palette: self.palette.projection(),
            landing: self.landing_projection(),
            draft: self.space_draft_projection(),
            library: self.sidebar.library_projection(),
            history: self.history_panel.projection(),
            reading_list: self.sidebar.reading_list_projection(),
            overview: self.overview_projection(),
            extension_popup: self.extension_popup_projection(),
            rebind_notice: self.rebind_notice.clone(),
            profile_sheet: self.profile_sheet_projection(),
            icon_picker: self.icon_picker_projection(),
            theme_picker: self.theme_picker.chrome_projection(),
            peek: self.peek_frame.as_ref().filter(|_| self.state.borrow().peek.is_some()).map(|motion| secant_peek::PeekFrame {
                progress: motion.progress,
                card_visible: motion.card_visible,
                opening: motion.opening,
                plate: motion.plate,
                closing: self.peek_close.is_some(),
                copied_ago: self.peek_bar.copied_ago(),
            }),
            sheet: self.sidebar.sheet_motion(),
            scroll_visit: self.sidebar.scroll_visit(),
        }
    }

    /// Run one command from the command table, the one executor the
    /// palette, the menu bar and every accelerator reach. The table says
    /// where a command runs; this only carries it out.

    pub fn run_command(
        &mut self,
        command: crate::commands::Command,
    ) {
        use crate::commands::{Ordinal, Route, WindowCommand};
        if crate::commands::row(command).writes_durable
            && self.state.borrow().seal.refuses_durable()
        {
            // A sealed window has no durable surface to write; the palette
            // never offers these there, and a key reaching here is refused.
            log::info!("run_command: {command:?} refused in a sealed window");
            return;
        }
        let command = match command.route() {
            Route::Host(event) => return self.emit(event),
            Route::Browser(command) => {
                return self.emit(HostEvent::BrowserCommand { command });
            }
            Route::Window(command) => command,
        };
        // Every window command, no catch-all: a command routed to the window
        // without an arm here fails to compile.
        match command {
            WindowCommand::NewTab => self.open_palette(PaletteMode::NewTab),
            WindowCommand::OpenLocation => self.open_palette(PaletteMode::Navigate),
            WindowCommand::FocusPrompts => self.focus_surfaces(),
            WindowCommand::SelectTab(ordinal) => {
                let index = match ordinal {
                    Ordinal::Nth(n) => i32::from(n),
                    Ordinal::Last => -1,
                };
                let event = self.state.borrow().visible_tab_selection(index);
                if let Some(event) = event {
                    self.emit(event);
                }
            }
            WindowCommand::CycleTab { forward } => {
                let event = self.state.borrow().tab_cycle_selection(forward);
                if let Some(event) = event {
                    self.emit(event);
                }
            }
            WindowCommand::SelectSpace(ordinal) => {
                let target = self.state.borrow().space_at(ordinal);
                if let Some(target) = target {
                    self.request_space_switch(target);
                }
            }
            WindowCommand::ToggleSidebar => self.toggle_sidebar_animated(),
            WindowCommand::NewSpace => self.open_space_draft(),
            // The bar owns the one copy path, so the keyboard's copy is
            // confirmed exactly where the pill's own button confirms it.
            WindowCommand::CopyCurrentUrl => {
                self.top_bar.copy_url();
            }
            WindowCommand::History => self.open_history_panel(),
            WindowCommand::Downloads => {
                self.open_library(crate::state::LibrarySection::Downloads)
            }
        }
    }

    pub fn close_transient_ui(&mut self) {
        // A popup the host shows or is loading closes with the rest.
        if self.extension_popup.is_some() || self.extension_pending_id.is_some() {
            self.emit(HostEvent::ExtensionPopupDismissed);
        }
        self.end_transient_ui();
    }

    /// Closes the transient UI without a word to the host about the popup.
    fn end_transient_ui(&mut self) {
        let was_open = self.site_menu.close() || self.extension_popup.is_some();
        self.extension_pending_id = None;
        self.extension_popup = None;
        self.extension_popup_placed.close();
        if was_open {
            // It folds back into its button; the facts stay for that motion.
            // Every close path funnels through here, so this is the one place
            // the top bar's site-menu held mirror needs a `false` write.
            self.top_bar.set_site_menu_held(false);
            self.emit(HostEvent::TransientUiClosed);
        }
    }

    /// How long the island takes to recede behind an opening Peek, and to come
    /// back, on [`eased_out_cubic`].
    const PEEK_RECEDE_MS: f32 = 190.0;

    /// How long the Peek's growth out of the link that opened it runs: the
    /// spring ([`eased_spring_out`]) covers 99% of the travel in ~180ms,
    /// alongside the recede, and then settles its 0.4% overshoot.
    const PEEK_OPEN_MS: f32 = SPRING_OUT_MS;

    /// The recede LEADS the card by about one frame. The card is not painted
    /// during the lead; its growth clock starts after it.
    const PEEK_CARD_LEAD_MS: f32 = 16.0;

    /// How long the Peek takes to melt back into the link that opened it,
    /// carrying its page the whole way. It decelerates from its first frame, so
    /// it runs on [`eased_out_quad`], not an ease-in.
    const PEEK_CLOSE_MS: f32 = 180.0;

    /// Advance the Peek recede one tick. The value is a PRESENTATION fact,
    /// never geometry: the reported content rect stays the flush island
    /// (`content_hole_rect`), and the host shrinks the page by a native layer
    /// transform driven by the per-tick presentation report, which the render
    /// that follows this tick delivers. Pushing geometry here instead would
    /// resize the native page view every tick of the animation and, with the
    /// sidebar collapsed, walk it across the host's traffic-light threshold.
    ///
    /// The clock's last tick lands EXACTLY on the target: the report's
    /// recede edges (0.0 and 1.0) are contractual — the host takes its
    /// lifecycle receipts there — and `from + (to - from) * 1.0` is not
    /// guaranteed to round back to `to` in f32.
    fn advance_peek_recede(&mut self) -> bool {
        let progress = self.peek_clock.progress(self.peek_recede_ms);
        let value = if progress >= 1.0 {
            self.peek_recede_to
        } else {
            let eased = if self.peek_recede_closing {
                eased_out_quad(progress)
            } else {
                eased_out_cubic(progress)
            };
            self.peek_recede_from + (self.peek_recede_to - self.peek_recede_from) * eased
        };
        self.state.borrow_mut().peek_recede = value;
        progress < 1.0
    }

    /// Close (or promote) a Peek from a gesture in the chrome. Promotion emits
    /// at once: the Peek becomes a tab, there is nothing to melt. A dismissal
    /// starts the close melt: the card
    /// shrinks back into its link over [`Self::PEEK_CLOSE_MS`] with its page,
    /// the island un-recedes in sync, and ONLY THEN is the dismiss event
    /// emitted — holding it is what keeps the host's page attached to melt
    /// with. A Peek with no click origin has nothing to melt into and
    /// dismisses at once. Repeated dismiss gestures DURING the melt are
    /// absorbed (the close is already in flight for this generation); a
    /// repeated gesture AFTER the held event went out re-emits it. The host
    /// is the authority on whether a dismiss applies and may reject one
    /// (loudly, on its side); the frame never swallows the user's gesture on
    /// the strength of its own bookkeeping, so a rejected dismiss can never
    /// leave the window unreachable behind the scrim.
    fn begin_peek_close(&mut self, peek: &PeekSnapshot, promote: bool) {
        if promote {
            self.emit(Self::peek_event(peek, true));
            return;
        }
        if let Some(close) = self
            .peek_close
            .as_ref()
            .filter(|close| close.generation == peek.generation)
        {
            if close.emitted {
                let event = close.event.clone();
                self.emit(event);
            }
            return;
        }
        let event = Self::peek_event(peek, false);
        if peek.origin.is_none() {
            self.emit(event);
            return;
        }
        let mut clock = AnimClock::new();
        clock.start();
        self.peek_close = Some(PeekClose {
            generation: peek.generation,
            event,
            clock,
            emitted: false,
        });
    }

    /// The link's background colour for this Peek's growth, sampled once per
    /// PNG. Same CONTENT, not same allocation: every host push that changes
    /// any other Peek fact (the strip colour landing, Opening -> Live)
    /// rebuilds the snapshot with a fresh `Png` (lib.rs `copy_png`), and an
    /// address-keyed cache would decode again on each of those pushes
    /// mid-growth. `Arc`'s equality checks the pointer first, then the bytes.
    fn peek_origin_background(&mut self, peek: &PeekSnapshot) -> Option<crate::ui_types::Hsla> {
        let png = peek.origin_snapshot.as_ref()?;
        if let Some(origin) = &self.peek_origin
            && origin.source == *png
        {
            return Some(origin.background);
        }
        let decode_started = std::time::Instant::now();
        let bitmap = match secant::Bitmap::from_png(png.bytes()) {
            Ok(bitmap) => bitmap,
            Err(problem) => {
                log::warn!("peek link snapshot PNG did not decode: {problem}");
                return None;
            }
        };
        let background = snapshot_background(bitmap.width() as usize, bitmap.height() as usize, bitmap.pixels())
            .unwrap_or(crate::ui_types::black());
        if crate::embedded_window::frame_stats::enabled() {
            log::info!(
                "peek link snapshot decoded: {}x{} px from {} PNG bytes in {:.2}ms",
                bitmap.width(),
                bitmap.height(),
                png.bytes().len(),
                decode_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        self.peek_origin = Some(PeekOrigin { source: png.clone(), background });
        Some(background)
    }

    /// The close melt reached its end: emit the held dismiss event exactly
    /// once. The closing state stays (card parked at its link rect) until the
    /// host retires the record and the snapshot disappears.
    fn finish_peek_close(&mut self) {
        let event = match self.peek_close.as_mut() {
            Some(close) if !close.emitted => {
                close.emitted = true;
                Some(close.event.clone())
            }
            _ => None,
        };
        if let Some(event) = event {
            self.emit(event);
        }
    }

    fn peek_event(peek: &PeekSnapshot, promote: bool) -> HostEvent {
        let fields = (
            peek.generation,
            peek.anchor.profile_key().to_string(),
            peek.anchor.uuid().to_string(),
            peek.peek_tab_id.to_string(),
        );
        if promote {
            HostEvent::PeekPromoted {
                generation: fields.0,
                profile_key: fields.1,
                anchor_tab_id: fields.2,
                peek_tab_id: fields.3,
            }
        } else {
            HostEvent::PeekDismissed {
                generation: fields.0,
                profile_key: fields.1,
                anchor_tab_id: fields.2,
                peek_tab_id: fields.3,
            }
        }
    }

}

/// Where the Peek's card is at a given point in its growth.
///
/// `origin` is the clicked link's rect. With none reported the card sits at
/// its settled rect for the whole animation — it appears rather than guessing
/// an origin the user was not looking at.
///
/// Progress is clamped below at 0 and above at [`PEEK_GROWTH_OVERSHOOT_CAP`]:
/// the spring ([`eased_spring_out`]) carries the card a little PAST settled
/// mid-open and back — the host's presentation transform scales the page
/// with it — but the curve ends at exactly 1, so at rest the card and the
/// native web view reported at the settled rect agree exactly.
pub(crate) fn peek_growth_rect(
    origin: Option<crate::state::ViewportRect>,
    settled: crate::state::ViewportRect,
    progress: f32,
) -> crate::state::ViewportRect {
    let Some(origin) = origin else {
        return settled;
    };
    let start = peek_start_rect(origin, settled);
    let t = progress.clamp(0.0, PEEK_GROWTH_OVERSHOOT_CAP);
    let lerp = |from: f32, to: f32| from + (to - from) * t;
    let aspect = |rect: crate::state::ViewportRect| rect.3 as f32 / rect.2.max(1) as f32;
    let width = lerp(start.2 as f32, settled.2 as f32);
    let height = width * lerp(aspect(start), aspect(settled));
    let centre_y = lerp(
        start.1 as f32 + start.3 as f32 / 2.0,
        settled.1 as f32 + settled.3 as f32 / 2.0,
    );
    (
        lerp(start.0 as f32, settled.0 as f32).round() as i32,
        (centre_y - height / 2.0).round() as i32,
        width.round() as i32,
        height.round() as i32,
        lerp(start.4 as f32, settled.4 as f32).round() as i32,
    )
}

/// The card's START rect for a growth (and END rect for the close melt),
/// top-left on the clicked link's top-left.
pub(crate) fn peek_start_rect(
    origin: crate::state::ViewportRect,
    settled: crate::state::ViewportRect,
) -> crate::state::ViewportRect {
    let min_width = (settled.2 as f32 * PEEK_START_FRACTION).round();
    let has_element = origin.2 > 0 && origin.3 > 0;
    let width = if has_element {
        (origin.2 as f32).clamp(min_width, settled.2.max(1) as f32)
    } else {
        min_width
    };
    let scale = if settled.2 > 0 {
        width / settled.2 as f32
    } else {
        1.0
    };
    let height = if has_element {
        let bar = peek_bar_height(width.round() as i32, settled.2) as f32;
        let snapshot_h =
            origin.3 as f32 * peek_snapshot_width(width, origin.2 as f32) / origin.2 as f32;
        bar + (snapshot_h * PEEK_START_PAGE_FACTOR).min((settled.3 as f32 - bar).max(0.0))
    } else {
        settled.3 as f32 * scale
    };
    (
        origin.0,
        origin.1,
        width.round() as i32,
        height.round() as i32,
        (settled.4 as f32 * scale).round() as i32,
    )
}

pub(crate) fn peek_bar_height(card_width: i32, settled_width: i32) -> i32 {
    peek_chrome_box(card_width, settled_width, crate::state::PEEK_BAR_HEIGHT as i32)
}

/// The card's chrome above its page while the card is `card_width` wide:
/// the settled chrome ([`WindowState::peek_chrome_height`] — the bar, and a
/// find row while the Peek has one) scaled like the bar
/// ([`peek_bar_height`]). Settled it is exactly `settled_chrome`, so the
/// settled page rect stays [`WindowState::peek_overlay_rect`].
pub(crate) fn peek_chrome_box(card_width: i32, settled_width: i32, settled_chrome: i32) -> i32 {
    if settled_width <= 0 || card_width == settled_width {
        return settled_chrome;
    }
    (settled_chrome as f32 * card_width.max(0) as f32 / settled_width as f32).round() as i32
}

pub(crate) const PEEK_START_FRACTION: f32 = 1.0 / 3.0;

pub(crate) const PEEK_START_PAGE_FACTOR: f32 = 2.25;

/// How far past settled the spring may carry the growth rect (the
/// [`eased_spring_out`] overshoot is ~0.4%; this is the safety cap on the
/// lerp, not a target).
pub(crate) const PEEK_GROWTH_OVERSHOOT_CAP: f32 = 1.02;

/// The Peek's margin controls: 32pt buttons in one pill, 2pt inside its
/// edge, so the pill is 36pt wide.
const PEEK_CONTROL_SIZE: f32 = 32.0;
const PEEK_PILL_INSET: f32 = 2.0;
/// The margin controls' accessible names.
const PEEK_CLOSE_LABEL: &str = "Close Peek";
const PEEK_PROMOTE_LABEL: &str = "Open Peek as Tab";

/// The Peek PAGE's currently PRESENTED rect `(x, y, width, height)`: the page
/// part — below the card's scaled bar ([`peek_bar_height`]) — of the growing
/// (or melting) card ([`peek_growth_rect`]), clamped to non-negative size.
/// The host presents the full settled page scaled-to-fill into it, anchored
/// top-left, over a black plate, which
/// is how the page grows out of the link with its content and melts back
/// into it with its content. Because the bar scales with the card, this rect
/// keeps the settled page's aspect, so the fill scale is uniform with no
/// overflow and the page's rounded corners survive the whole motion. Once
/// settled it equals [`WindowState::peek_overlay_rect`] by construction: the
/// settled card is [`WindowState::peek_card_rect`] and the page rect is that
/// card minus the same bar box.
pub(crate) fn peek_presented_rect(
    origin: Option<crate::state::ViewportRect>,
    settled: crate::state::ViewportRect,
    settled_chrome: i32,
    progress: f32,
) -> (i32, i32, i32, i32) {
    let (x, y, width, height, _) = peek_growth_rect(origin, settled, progress);
    let chrome = peek_chrome_box(width, settled.2, settled_chrome);
    (x, y + chrome, width.max(0), (height - chrome).max(0))
}

/// A Peek close melt in flight (see `BrowserFrame::peek_close`).
struct PeekClose {
    generation: u64,
    event: HostEvent,
    clock: AnimClock,
    emitted: bool,
}

/// The open/close motion's per-frame inputs to `render_peek_overlay`: computed
/// ONCE per frame beside the presentation report so the painted card and the
/// reported presented rect agree.
#[derive(Clone)]
struct PeekMotion {
    /// Eased growth 0..=1 (spring: may exceed 1 mid-open) from the start rect
    /// at the link to settled; the close melt runs it backwards.
    progress: f32,
    /// False only during the recede's lead, before the card's first frame.
    card_visible: bool,
    /// `Some(t)` while the OPEN growth runs (raw 0..1 time), driving the link
    /// snapshot's fade ([`peek_snapshot_alpha`]); `None` settled or closing.
    opening: Option<f32>,
    /// The page area's PLATE colour this frame ([`peek_plate_color`]): what
    /// shows under an unpainted page and under the fading snapshot — ONE
    /// value for this overlay's own placeholder paint and the presentation
    /// report the host's page layer applies.
    plate: crate::ui_types::Hsla,
}

/// The link's BACKGROUND colour for the current Peek's open
/// ([`snapshot_background`]), keyed by the PNG bytes it was sampled from: the
/// colour the plate starts from.
struct PeekOrigin {
    source: crate::state::Png,
    background: crate::ui_types::Hsla,
}

pub(crate) fn peek_snapshot_alpha(opening: Option<f32>) -> f32 {
    match opening {
        Some(t) => {
            let progress = eased_spring_out(t);
            let span = PEEK_SNAPSHOT_FADE_PROGRESS - PEEK_SNAPSHOT_HOLD_PROGRESS;
            (1.0 - (progress - PEEK_SNAPSHOT_HOLD_PROGRESS) / span).clamp(0.0, 1.0)
        }
        None => 0.0,
    }
}

/// The growth progress (0..1 of the distance from the start rect to settled)
/// up to which the link snapshot is fully opaque — the scaling is SEEN
/// — and the progress at which it has
/// fully faded.
pub(crate) const PEEK_SNAPSHOT_HOLD_PROGRESS: f32 = 0.3;
pub(crate) const PEEK_SNAPSHOT_FADE_PROGRESS: f32 = 0.9;

/// The most the link snapshot is ever magnified over the link's own size on
/// screen. A tiny link scaled to fill the card's minimum width would be a
/// distorted zoom; capped, the
/// snapshot sits top-left at up to this scale and the rest of the card is
/// the plate — the link's own dimmed background ([`peek_plate_color`]) — so
/// the card reads as a natural extension of the page around the link.
pub(crate) const PEEK_SNAPSHOT_MAX_SCALE: f32 = 3.0;

/// The link snapshot's painted width inside a card `card_width` wide, for a
/// link `link_width` wide on screen: the card's width, capped at
/// [`PEEK_SNAPSHOT_MAX_SCALE`] times the link. ONE function for the overlay's
/// paint, the start rect's height, and (by the same arithmetic on the PNG's
/// pixel width over the backing scale) the host layer's snapshot layout.
pub(crate) fn peek_snapshot_width(card_width: f32, link_width: f32) -> f32 {
    if link_width <= 0.0 {
        return card_width.max(0.0);
    }
    card_width
        .max(0.0)
        .min(link_width * PEEK_SNAPSHOT_MAX_SCALE)
}

/// How much the link snapshot is darkened (black at this alpha over it) —
/// the overlay's paint, the host layer's dim sublayer, and the plate's start
/// colour ([`peek_plate_color`]) all use this one number so the band under
/// the snapshot continues the snapshot's own darkened background seamlessly.
pub(crate) const PEEK_SNAPSHOT_DIM: f32 = 0.35;

/// The Peek page area's PLATE colour: what shows
/// under an unpainted page and under the fading link snapshot.
///
/// The plate's resting value is the PAGE COLOUR when the host knows it, else
/// BLACK. During the open growth it STARTS from the clicked link's own
/// background (`snapshot_bg`, sampled from the snapshot), darkened exactly
/// like the snapshot, and blends to the resting value on the same curve the
/// snapshot fades on — so the card's first frame is the link extended (a link
/// on a black page opens black; one on a light page opens as that light grey,
/// darkened), and by the time the snapshot is gone the plate is the fallback
///. Settled, closing, or with no
/// snapshot it is the resting value outright.
pub(crate) fn peek_plate_color(
    snapshot_bg: Option<crate::ui_types::Hsla>,
    page_color: Option<crate::ui_types::Hsla>,
    opening: Option<f32>,
) -> crate::ui_types::Hsla {
    let rest = page_color.unwrap_or(crate::ui_types::black());
    let (Some(bg), Some(t)) = (snapshot_bg, opening) else {
        return rest;
    };
    let keep = peek_snapshot_alpha(Some(t));
    let start = crate::ui_types::Rgba::from(bg);
    let rest_rgb = crate::ui_types::Rgba::from(rest);
    let dim = 1.0 - PEEK_SNAPSHOT_DIM;
    let mix = |a: f32, b: f32| (a * dim) * keep + b * (1.0 - keep);
    crate::ui_types::Hsla::from(crate::ui_types::Rgba {
        r: mix(start.r, rest_rgb.r),
        g: mix(start.g, rest_rgb.g),
        b: mix(start.b, rest_rgb.b),
        a: 1.0,
    })
}

/// The link snapshot's BACKGROUND colour: the most common colour (quantised
/// to 5 bits per channel, then averaged exactly) along the image's border —
/// a text link's snapshot is its page background with a run of glyphs in the
/// middle, an image link's is the image's own edge. `None` for an empty
/// image. Reads RGBA rows; alpha is ignored (the PNG was encoded without
/// transparency).
pub(crate) fn snapshot_background(w: usize, h: usize, bytes: &[u8]) -> Option<crate::ui_types::Hsla> {
    if w == 0 || h == 0 || bytes.len() < w * h * 4 {
        return None;
    }
    let mut bins: std::collections::HashMap<u16, (u64, u64, u64, u64)> =
        std::collections::HashMap::new();
    let mut visit = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        let (r, g, b) = (bytes[i] as u64, bytes[i + 1] as u64, bytes[i + 2] as u64);
        let key = (((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)) as u16;
        let e = bins.entry(key).or_insert((0, 0, 0, 0));
        e.0 += 1;
        e.1 += r;
        e.2 += g;
        e.3 += b;
    };
    for x in 0..w {
        visit(x, 0);
        if h > 1 {
            visit(x, h - 1);
        }
    }
    for y in 1..h.saturating_sub(1) {
        visit(0, y);
        if w > 1 {
            visit(w - 1, y);
        }
    }
    let (n, r, g, b) = bins.values().copied().max_by_key(|e| e.0)?;
    if n == 0 {
        return None;
    }
    Some(crate::ui_types::Hsla::from(crate::ui_types::Rgba {
        r: r as f32 / n as f32 / 255.0,
        g: g as f32 / n as f32 / 255.0,
        b: b as f32 / n as f32 / 255.0,
        a: 1.0,
    }))
}

pub(crate) fn peek_scrim_color(theme: &Theme, recede: f32) -> crate::ui_types::Hsla {
    theme.scrim_base().alpha(0.72 * recede.clamp(0.0, 1.0))
}

/// The Peek URL-strip scrim (see the overlay root's render): ONE piece
/// across the receded island's top bar, from the island's left edge to its
/// right, rounded at the top like the island. One derivation for the GPUI
/// root and the Secant overlay root (`secant_overlay.rs`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StripScrim {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub color: crate::ui_types::Hsla,
}

/// The strip scrim at `peek_recede`, `None` when nothing recedes or the
/// strip has no width.
pub(crate) fn peek_strip_scrim(
    theme: &Theme,
    sidebar_width: Pixels,
    viewport_width: f32,
    peek_recede: f32,
) -> Option<StripScrim> {
    if peek_recede <= 0.0 {
        return None;
    }
    let edge = theme.metrics.edge_padding;
    let recede = px(crate::state::PEEK_RECEDE_INSET * peek_recede);
    let strip_left = f32::from(sidebar_width + recede);
    let strip_right = viewport_width - f32::from(edge + recede);
    (strip_right > strip_left).then(|| StripScrim {
        left: strip_left,
        top: f32::from(recede + edge),
        width: strip_right - strip_left,
        height: f32::from(theme.metrics.top_bar_height),
        radius: f32::from(theme.metrics.island_radius),
        color: peek_scrim_color(theme, peek_recede),
    })
}

/// Pack an Hsla as `0xAARRGGBB` (the `scrim_argb` field of
/// `TangentPeekPresentationCallback`): straight (non-premultiplied) 8-bit
/// channels, rounded, through gpui's own HSL→RGB so the host's scrim matches
/// the overlay's strip scrim byte for byte.
pub(crate) fn hsla_to_argb(color: crate::ui_types::Hsla) -> u32 {
    let rgba: crate::ui_types::Rgba = color.into();
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(rgba.a) << 24) | (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

/// The host-side scrim colour for a recede: [`peek_scrim_color`] packed by
/// [`hsla_to_argb`].
pub(crate) fn scrim_argb(theme: &Theme, recede: f32) -> u32 {
    hsla_to_argb(peek_scrim_color(theme, recede))
}

/// Discrete space-switch slide: one duration paces BOTH consumers of
/// `WindowState::space_slide` — the root's color travel below and the sidebar
/// sheet's positional two-column slide (frame/sidebar.rs), so motion and color
/// arrive together. Short, on a cubic ease-out; the root render drains the
/// state at t>=1.
pub(super) const SPACE_SLIDE_MS: f32 = 200.0;

/// The sidebar facts one frame works out, for the drag-zone gate.
#[derive(Clone, Copy)]
struct SidebarLayout {
    /// The width the content reserves (`effective_sidebar_width`).
    width: Pixels,
    autohide: bool,
    peek: bool,
    /// The Cmd+S flag, not a zero width: a collapsed sidebar still
    /// reserves the 8px frame edge (`WindowState::effective_sidebar_width`).
    collapsed: bool,
    animating: bool,
    library_open: bool,
    hidden: bool,
}

/// What [`BrowserFrame::advance_frame`] worked out.
struct FrameAdvance {
    empty_state: bool,
    fullscreen: bool,
    draft_open: bool,
    layout: SidebarLayout,
}

/// How long Landing's arrival runs.
const LANDING_ARRIVAL_MS: f32 = 400.0;

/// A frame's stages, in the order they run.
impl BrowserFrame {
    /// What a frame works out before Secant paints it: the slides' drains,
    /// the Peek clocks, the resolved theme, the presentation report, the
    /// keyboard claim and the drag-zone gate ([`Self::advance_unseen`]).
    fn advance_frame(&mut self) -> FrameAdvance {
        // Window size in logical px: the drag-zone assembler reads it.
        let viewport = {
            let state = self.state.borrow();
            (state.width as f32, state.height as f32)
        };
        // Library exit-slide drain FIRST, before any other state borrow this
        // frame: at t>=1 the library is gone and this very frame shows the
        // plain sidebar at the snapped-back width. It stays root-side so a
        // hidden sidebar can never strand `WindowState::library` (and the
        // widened content reflow).
        let library_open = self.drain_library_slide();

        // Space-switch/draft slide clock + drain. The positional sheet lives
        // in the sidebar view; this root owns the one shared clock and the
        // matching color travel. A Draft→Space drain also retires the inert
        // draft snapshot and releases its exact layout lease on this frame.
        let slide_live = self.drain_space_slide();

        let (sidebar_width, peeks, peek_recede, empty_state, fullscreen) = {
            let state = self.state.borrow();
            (
                state.effective_sidebar_width(),
                state.peek.clone(),
                state.peek_recede,
                state.empty_state,
                state.fullscreen_hides_chrome(),
            )
        };
        // Peek recede clock. The target is a pure function of whether a Peek
        // is attached, so opening, dismissing, and dismissing an open that is
        // still in flight are all one transition — no state machine, and no
        // path that leaves the island parked halfway.
        //
        // Render only ARMS the clock; the tick owns the write. The recede is
        // a PRESENTATION fact: the reported content rect
        // never moves with it — the host shrinks the page by a native layer
        // transform from the presentation report below — so nothing is
        // republished here at either edge.
        //
        // A close melt in flight (`peek_close`) belongs to exactly one
        // snapshot generation: if the snapshot is gone or a different Peek is
        // showing, the melt is over. While it runs, the recede target is 0
        // on the MELT's clock shape (220ms ease-in), so the island comes
        // back in sync with the card.
        let peek_motion = self.advance_peek_motion(peeks.as_ref(), peek_recede);
        let closing = self.peek_close.is_some();

        // One scoped snapshot drives every draft projection in this frame.
        // The draft is root-owned ephemeral state, never a host/workspace fact.
        let draft_presentation = self.space_draft.borrow().presentation();
        let draft_open = draft_presentation.is_some();
        // Auto-hide: the sidebar is a floating overlay, shown only while the
        // left edge is peeked. Real flags read directly (effective width is 0
        // in autohide, which would otherwise look "collapsed").
        let (sidebar_autohide, sidebar_peek, collapsed_flag, sidebar_animating) = {
            let s = self.state.borrow();
            (
                s.sidebar_autohide && !draft_open,
                s.sidebar_peek && !draft_open,
                s.sidebar_collapsed && !draft_open,
                s.sidebar_transition_width.is_some() && !draft_open,
            )
        };

        // The active space is PER-WINDOW (windows can host different
        // profiles); only the space list is global.
        let (active_space_id, spaces) = {
            let state = self.state.borrow();
            (state.active_space_id, state.presented_spaces())
        };

        self.resolve_frame_theme(
            &spaces,
            active_space_id,
            draft_presentation.as_ref(),
            crate::frame::anim::reduce_motion(),
        );
        // Mirror root-read display inputs into the sidebar: the active
        // space's brightened seed accent (split-pair rail; the accent math
        // stays root-side — `active_space_accent`, theme_picker.rs) and the
        // palette's mode (New Tab button active state; the palette is a
        // sibling entity). The setter dedups.
        let space_accent = self.active_space_accent();
        let palette_mode = self.palette.mode();
        {
            self.sidebar.set_root_mirrors(space_accent, palette_mode)
        };

        // THE Peek presentation report: the one site that hands the host the
        // live recede, the scrim colour, and the Peek page's presented rect
        // (scale-to-fill transform + clip). It sits here, after the theme is
        // resolved (the scrim samples it) and BEFORE the fullscreen
        // early-return (a Peek is projected in fullscreen too: `peek_card_rect`
        // has a fullscreen branch, and its page must be placed and clipped
        // there as well). Delivered only when a fact changed since the last
        // DELIVERY: the recede clock's last tick lands exactly on 0.0 / 1.0
        // (`advance_peek_recede`), so each edge is reported exactly once; a
        // late-installed callback receives the current facts on the next
        // render because the memo is written only on delivery. No borrow is
        // held across the callback — the gateway releases its own before
        // calling, and `settled` below is a scoped read.
        self.report_peek_presentation_frame(peeks.as_ref(), peek_recede, &peek_motion, closing);

        // The sidebar is hidden when Cmd+S-collapsed, fullscreen, or
        // auto-hidden and not currently peeked. An OPEN LIBRARY overrides
        // collapse/auto-hide: the panel column it renders inside must exist
        // at the eased library width even though the sidebar is put away.
        let sidebar_hidden = fullscreen
            || (!library_open
                && sidebar_put_away(collapsed_flag, sidebar_animating, sidebar_autohide, sidebar_peek));

        let layout = SidebarLayout {
            width: sidebar_width.into(),
            autohide: sidebar_autohide,
            peek: sidebar_peek,
            collapsed: collapsed_flag,
            animating: sidebar_animating,
            library_open,
            hidden: sidebar_hidden,
        };

        // Fullscreen paints no chrome: no claim to derive, no zones to gate.
        if !fullscreen {
            // Keyboard claim: derived every render from every surface
            // that takes typing, sent only when it changes. One fact, one owner:
            // a surface closing cannot release keys another open surface uses.
            self.update_keyboard_claim();

            // Window-drag dead zones (frame/drag_regions.rs): write this frame's
            // enable/geometry flags into the probe cell; the assembler (the LAST
            // child below) reads it at paint time. `enabled` goes false in every
            // state where an overlay, a live gesture, or an animation could make
            // the probed bounds lie about what is on screen — the zones push
            // empty then, so interactive surfaces always win.
            //
            // INVARIANT: every term of the `zones_enabled` expression must be
            // either derived from live layout/state-machine facts each frame
            // (modal Options with explicit dismiss paths, gesture machines with
            // always-registered window listeners, entity `is_open()`s) or a
            // `Transient` read through `is_live()`. A bare stored
            // `bool`/`Option` whose clear rides a skippable event could latch
            // every window-drag zone empty for a whole session.
            // A Peek makes the probed strip geometry a lie twice over: the
            // recede slides the very chrome the probes measured (in-flight
            // both ways), and while attached/scrimmed a press there must
            // dismiss the Peek, not drag the window. Both terms are live
            // per-frame facts (host-pushed snapshot; tick-written recede).
            let peek_inert = peeks.is_none() && peek_recede == 0.0;
            self.write_drag_zone_gate(
                layout,
                slide_live,
                draft_open,
                peek_inert,
                viewport);
        }
        self.peek_frame = Some(peek_motion);
        FrameAdvance { empty_state, fullscreen, draft_open, layout }
    }

    /// Drain the library's exit slide. Returns whether the library is open.
    fn drain_library_slide(&self) -> bool {
        let (done, animating, open) = {
            let mut s = self.state.borrow_mut();
            let (done, animating) = match s.library.as_ref() {
                Some(lib) => {
                    let landed = lib.leg_progress(anim::PANEL_ENTER_MS) >= 1.0;
                    match lib.closing {
                        Some(_) => (landed, !landed),
                        None => (false, !landed),
                    }
                }
                None => (false, false),
            };
            if done {
                s.library = None;
            }
            (done, animating, s.library.is_some())
        };
        if done || animating {
            // Borrow released above: the bounds callback re-enters the
            // host (relayout). While the open/close slide runs, the
            // library WIDTH eases every frame (`effective_sidebar_width`
            // is time-derived) — re-report per frame so the island
            // reflow rides the animation, exactly as the collapse
            // ease's clock ticks do. The drain's final report lands on
            // the plain sidebar width.
            WindowState::report_viewport_geometry(&self.state);
        }
        open
    }

    /// Drain the space-switch/draft slide. Returns whether it is still live.
    fn drain_space_slide(&mut self) -> bool {
        let (slide_live, draft_exit_drained): (bool, bool) = {
            let mut state = self.state.borrow_mut();
            match state.space_slide {
                Some(slide) => {
                    let t = motion_progress(slide.started, SPACE_SLIDE_MS, crate::frame::anim::reduce_motion());
                    if t >= 1.0 {
                        state.space_slide = None;
                        (
                            false,
                            slide.from == crate::state::SpaceSlideSurface::Draft
                                && slide.to == crate::state::SpaceSlideSurface::Space,
                        )
                    } else {
                        (true, false)
                    }
                }
                None => (false, false),
            }
        };
        if draft_exit_drained {
            self.space_draft.borrow_mut().finish_presentation_exit();
            self.state.borrow_mut().end_space_draft_layout();
            WindowState::report_viewport_geometry(&self.state);
        }
        if slide_live {
            self.slide_clock
                .ensure_running();
        } else {
            self.slide_clock.stop();
        }
        slide_live
    }

    /// Arm the Peek recede and growth clocks and read this frame's motion.
    fn advance_peek_motion(
        &mut self,
        peeks: Option<&PeekSnapshot>,
        peek_recede: f32,
    ) -> PeekMotion {
        if let Some(close) = &self.peek_close
            && peeks.map(|peek| peek.generation) != Some(close.generation)
        {
            self.peek_close = None;
        }
        let closing = self.peek_close.is_some();
        let peek_target = if peeks.is_some() && !closing {
            1.0
        } else {
            0.0
        };
        if self.peek_recede_to != peek_target {
            self.peek_recede_from = peek_recede;
            self.peek_recede_to = peek_target;
            self.peek_recede_ms = if closing {
                Self::PEEK_CLOSE_MS
            } else {
                Self::PEEK_RECEDE_MS
            };
            self.peek_recede_closing = closing;
            self.peek_clock
                .start();
        }
        // Peek growth clock: armed on the generation edge, alive only while
        // it is still moving. A frame with no snapshot (park, dismissal in
        // decay) ends this generation's growth outright: `stop` clears the
        // stamp, and an unstamped clock reads progress 1.0, so a later
        // reattach under the SAME generation renders settled BY RULE — not
        // because the old stamp happens to be older than the open.
        match peeks {
            // A close melt runs the growth backwards on its own clock: the
            // card (and the presented page with it) travels from settled back
            // to its start rect at the link, decelerating onto it.
            Some(peek) if closing => {
                let close_strip_color = peek.strip_color;
                let close = self
                    .peek_close
                    .as_ref()
                    .expect("closing implies peek_close");
                let progress = 1.0 - eased_out_quad(close.clock.progress(Self::PEEK_CLOSE_MS));
                PeekMotion {
                    progress,
                    card_visible: true,
                    opening: None,
                    plate: peek_plate_color(None, close_strip_color, None),
                }
            }
            Some(peek) => {
                if self.peek_open_generation != peek.generation {
                    self.peek_open_generation = peek.generation;
                    self.peek_open_clock.start();
                }
                // The open timeline: the recede starts at
                // once (its clock is armed above); the card appears after
                // the lead and grows on the spring from there. With no
                // reported origin there is no growth: the card appears
                // settled, at once.
                let total = Self::PEEK_CARD_LEAD_MS + Self::PEEK_OPEN_MS;
                let elapsed_ms = self.peek_open_clock.progress(total) * total;
                let has_origin = peek.origin.is_some();
                let growth_t = if has_origin {
                    ((elapsed_ms - Self::PEEK_CARD_LEAD_MS) / Self::PEEK_OPEN_MS).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let growing =
                    has_origin && self.peek_open_clock.started().is_some() && growth_t < 1.0;
                // The link's background colour drives the plate for the
                // whole growth; the host's layer carries the snapshot.
                let background = if growing { self.peek_origin_background(peek) } else { None };
                let plate = peek_plate_color(background, peek.strip_color, growing.then_some(growth_t));
                let card_visible = !has_origin || elapsed_ms >= Self::PEEK_CARD_LEAD_MS;
                if card_visible && self.peek_first_frame_logged != peek.generation {
                    self.peek_first_frame_logged = peek.generation;
                    log::info!(
                        "peek first card frame: generation {} at {elapsed_ms:.1}ms, origin {:?}, \
                         link snapshot {}, opening {}",
                        peek.generation,
                        peek.origin,
                        if peek.origin_snapshot.is_some() {
                            "PRESENT"
                        } else {
                            "ABSENT"
                        },
                        peek.is_opening
                    );
                }
                PeekMotion {
                    progress: eased_spring_out(growth_t),
                    card_visible,
                    opening: growing.then_some(growth_t),
                    plate,
                }
            }
            None => {
                self.peek_open_clock.stop();
                PeekMotion {
                    progress: 1.0,
                    card_visible: true,
                    opening: None,
                    plate: crate::ui_types::black(),
                }
            }
        }
    }

    /// Resolve `self.theme` for this frame and mirror it to child entities.
    fn resolve_frame_theme(
        &mut self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        draft_presentation: Option<&space_ftux::SpaceDraftPresentation>,
        reduce_motion: bool,
    ) {
        // The slide destination chooses the target theme. At rest an inert
        // exit snapshot still presents the draft while a requested space is
        // loading; Draft→Space starts blending only when the authoritative
        // active-space push arrives. Assigning
        // `self.theme` keeps every `&self.theme` render helper — including the
        // sidebar and rail through `theme_shared` — on the same resolved
        // tokens.
        let slide_now = self.state.borrow().space_slide;
        let target_draft = match slide_now {
            Some(slide) if slide.to == crate::state::SpaceSlideSurface::Space => None,
            _ => draft_presentation.map(|presentation| &presentation.draft),
        };
        let target_theme = resolved_frame_target_theme(spaces, active_space_id, target_draft);
        // Theme resolution priority is deliberate:
        //   1. LIVE SWIPE — finger-linear color travel.
        //   2. DISCRETE space_slide — eased Space↔Space or Space↔Draft travel.
        //   3. TARGET — presented draft, committed space, then dark fallback.
        // A draft presentation makes the swipe path inert, and opening one
        // tears down any live swipe through its one suppression gateway.
        let swipe_theme = self.swipe_theme_override();
        self.theme = if let Some(swiped) = swipe_theme {
            debug_assert!(
                draft_presentation.is_none(),
                "a presented draft must keep the continuous swipe path inert"
            );
            self.theme_travel = None;
            swiped
        } else {
            // Color that travels: while the sidebar slide is live, blend
            // the whole frame from the space we're leaving to the one we're
            // entering on the *same* eased clock the slide rides, so motion and
            // color arrive together. The from-theme is whatever was on screen
            // last frame, captured once per slide by its start Instant.
            match slide_now {
                Some(slide) => {
                    let started = slide.started;
                    let from = match &self.theme_travel {
                        Some((s, from)) if *s == started => from.clone(),
                        _ => {
                            // First frame of this slide: self.theme still holds
                            // the outgoing space's tokens — that's our "from".
                            let from = self.theme.clone();
                            self.theme_travel = Some((started, from.clone()));
                            from
                        }
                    };
                    let t = motion_progress(started, SPACE_SLIDE_MS, reduce_motion);
                    let eased = eased_out_cubic(t);
                    Theme::lerp(&from, &target_theme, eased)
                }
                None => {
                    self.theme_travel = None;
                    target_theme
                }
            }
        };
        // Mirror the resolved tokens into the shared cell for child entities
        // (borrow scoped to this statement — nothing may dispatch under it).
        *self.theme_shared.borrow_mut() = self.theme.clone();
    }

    /// Deliver the Peek presentation report when a fact changed.
    fn report_peek_presentation_frame(
        &mut self,
        peeks: Option<&PeekSnapshot>,
        peek_recede: f32,
        peek_motion: &PeekMotion,
        closing: bool,
    ) {
        let peek_progress = peek_motion.progress;
        let presentation = crate::state::PeekPresentationReport {
            recede: peek_recede,
            scrim_argb: scrim_argb(&self.theme, peek_recede),
            presented: peeks.map(|peek| {
                let (settled, chrome) = {
                    let state = self.state.borrow();
                    (state.peek_card_rect(), state.peek_chrome_height())
                };
                peek_presented_rect(peek.origin, settled, chrome, peek_progress)
            }),
            // Reported whether or not a snapshot exists: the host's layer
            // has its own copy (or none) and applies the alpha to it.
            snapshot_alpha: peek_snapshot_alpha(peek_motion.opening),
            // The plate under the page / the fading snapshot, this frame's
            // value of the one function the overlay paints from too.
            plate_argb: hsla_to_argb(peek_motion.plate),
        };
        if closing
            && let Some(presented) = presentation.presented
            && crate::embedded_window::frame_stats::enabled()
        {
            let settled = self.state.borrow().peek_card_rect();
            let card = peeks.map(|peek| peek_growth_rect(peek.origin, settled, peek_progress));
            log::info!(
                "peek melt frame: progress {peek_progress:.3} card {card:?} presented {presented:?}"
            );
        }
        if self.last_presentation != Some(presentation)
            && WindowState::report_peek_presentation(&self.state, presentation)
        {
            self.last_presentation = Some(presentation);
        }
    }

    /// Send the keyboard claim when it changed.
    fn update_keyboard_claim(&mut self) {
        let claimed = KeySurfaces::read(self).claims_keyboard();
        if let Some(event) = self.keyboard_claim.update(claimed) {
            self.emit(event);
        }
    }

    /// Write this frame's window-drag zone gate and geometry.
    fn write_drag_zone_gate(
        &self,
        layout: SidebarLayout,
        slide_live: bool,
        draft_open: bool,
        peek_inert: bool,
        viewport: (f32, f32),
    ) {
        let (state_terms_ok, resizing) = {
            let s = self.state.borrow();
            (
                s.editor.is_none(),
                s.sidebar_resizing,
            )
        };
        let palette_open = self.palette.is_open();
        let history_open = self.history_panel.is_open();
        let theme_open = self.theme_picker.is_open();
        let profile_creation_open = self.profile_creation.borrow().is_open();
        let swipe_none = self.swipe_ui.borrow().is_none();
        let sidebar_sup = self.sidebar.drag_zone_suppressed();
        let overview_visible = self.spaces_overview.is_visible();
        let zones_enabled = state_terms_ok
            && !resizing
            && !layout.library_open
            && !overview_visible
            && !slide_live
            && !self.site_menu.is_open()
            && !palette_open
            && !history_open
            && !theme_open
            && space_ftux::ftux_allows_drag_zones(draft_open, profile_creation_open)
            && swipe_none
            && !sidebar_sup
            && peek_inert;
        let mut dz = self.drag_regions.borrow_mut();
        if dz.enabled != zones_enabled {
            // Names the term holding the gate. RUST_LOG=debug.
            log::debug!(
                "drag zones gate -> {}: state_ok={} resize={} lib={} \
                 slide={} site={} palette={} history={} \
                 theme={} draft={} profile={} swipeNone={} \
                 sidebarSup={} peekInert={}",
                zones_enabled,
                state_terms_ok,
                resizing,
                layout.library_open,
                slide_live,
                self.site_menu.is_open(),
                palette_open,
                history_open,
                theme_open,
                draft_open,
                profile_creation_open,
                swipe_none,
                sidebar_sup,
                peek_inert,
            );
        }
        dz.enabled = zones_enabled;
        dz.window = viewport;
        dz.sidebar_width = f32::from(layout.width);
        dz.sidebar_expanded = !layout.hidden && !layout.collapsed && !layout.animating;
        dz.edge_strip = !layout.library_open
            && ((layout.collapsed && !layout.animating)
                || (layout.autohide && !layout.peek && !layout.collapsed));
        if layout.collapsed {
            // The toggle button is not built while collapsed; a paint
            // probe cannot clear itself.
            dz.toggle_button = None;
        }
    }

    /// Landing's arrival clock: stamped on the edge into the empty state,
    /// running until the field settles.
    fn sync_landing_arrival(&mut self, empty_state: bool, draft_open: bool) {
        if empty_state && !self.prev_empty_state {
            self.landing_clock.stamp();
        }
        self.prev_empty_state = empty_state;
        if empty_state && !draft_open && self.landing_clock.progress(LANDING_ARRIVAL_MS) < 1.0 {
            self.landing_clock.ensure_running();
        } else {
            self.landing_clock.stop();
        }
    }

    /// The icon picker's target is WindowState's; its motion follows it,
    /// and it leaves showing the target it had.
    fn sync_icon_picker(&mut self) {
        let icon_target = self.state.borrow().icon_picker_target().cloned();
        let picker = &mut self.icon_picker;
        picker.presence.set(icon_target.is_some());
        if icon_target.is_some() {
            picker.shown = icon_target;
        }
        if !picker.presence.is_mounted() {
            picker.shown = None;
        }
    }

}

/// Resolve the steady presentation target for the frame. Draft state is a
/// per-window projection and therefore wins without touching the active space's
/// stored theme or involving the host.
fn resolved_frame_target_theme(
    spaces: &[crate::state::Space],
    active_space_id: Option<uuid::Uuid>,
    draft: Option<&space_ftux::SpaceDraft>,
) -> Theme {
    draft
        .map(|draft| Theme::resolve(&draft.theme))
        .or_else(|| {
            spaces
                .iter()
                .find(|space| Some(space.id) == active_space_id)
                .map(|space| Theme::resolve(&space.theme))
        })
        .unwrap_or_else(Theme::default_dark)
}

/// The one paint authority for the complete [URL strip][content] page card.
/// Real pages are opaque; Landing and the new-space draft use the resolved
/// space material byte-for-byte, including its glass alpha. Both the top-bar
/// cap and the painted island call this function, so their material cannot
/// drift.
#[derive(Clone, Copy, Debug)]
pub(super) enum PageCardSurface {
    Web(Option<crate::ui_types::Hsla>),
    Glass,
}

pub(super) fn page_card_surface(theme: &Theme, surface: PageCardSurface) -> crate::ui_types::Hsla {
    match surface {
        PageCardSurface::Web(page_color) => page_color.unwrap_or(theme.viewport_top_bg).alpha(1.0),
        // The page card is a PLATE lighter than the sidebar (theme * 0.90 +
        // white * 0.10), and the separation falls out of that difference. With
        // the sidebar's own colour an empty page would have no visible
        // boundary.
        PageCardSurface::Glass => theme.page_plate(),
    }
}

/// Whether the sidebar is put away: collapsed once its width ease is done, or
/// auto-hidden and not peeked.
pub(crate) fn sidebar_put_away(collapsed: bool, animating: bool, autohide: bool, peek: bool) -> bool {
    (collapsed && !animating) || (autohide && !peek)
}

fn format_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    url::Url::parse(url)
        .ok()
        .map(|parsed| {
            let host = parsed.host_str().unwrap_or("");
            host.strip_prefix("www.").unwrap_or(host).to_string()
        })
        .unwrap_or_else(|| url.to_string())
}

/// The GPUI window still hosts this root until P3B-3 removes it; nothing
/// is drawn through it. The Secant overlay is the chrome.
impl gpui::Render for BrowserFrame {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        gpui::div()
    }
}

#[cfg(test)]
mod draft_presentation_tests {
    use super::{
        PageCardSurface, page_card_surface, resolved_frame_target_theme,
        space_ftux::SpaceDraftController,
    };
    use crate::state::{ProfileOption, Space};
    use crate::theme::{Appearance, SpaceTheme, Theme};

    fn active_space(theme: SpaceTheme) -> Space {
        Space {
            id: uuid::Uuid::new_v4(),
            name: "Committed".into(),
            icon: "phosphor:house".into(),
            profile_id: "Default".into(),
            theme,
        }
    }

    fn profile() -> ProfileOption {
        ProfileOption {
            key: "Default".into(),
            name: "Default".into(),
        }
    }

    #[test]
    fn open_edit_and_discard_project_draft_then_exact_active_theme() {
        let active_theme = SpaceTheme {
            seed_colors: vec![crate::theme::hsla_from_rgba_u32(0x17345fff).unwrap()],
            grain: 0.25,
            ..SpaceTheme::default()
        };
        let space = active_space(active_theme);
        let spaces = vec![space.clone()];
        let active_resolved = Theme::resolve(&space.theme);

        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:briefcase".into());
        controller.edit(|draft| {
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0xd9822bff).unwrap()];
            draft.theme.appearance = Appearance::Light;
            draft.theme.translucency = 0.15;
        });
        let first_draft = Theme::resolve(&controller.draft().unwrap().theme);
        let first_presented =
            resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_eq!(first_presented.frame_stops, first_draft.frame_stops);
        assert_eq!(first_presented.text_primary, first_draft.text_primary);
        assert_ne!(first_presented.frame_base, active_resolved.frame_base);

        controller.edit(|draft| {
            draft.theme.seed_colors = vec![crate::theme::hsla_from_rgba_u32(0x4e2b8fff).unwrap()];
            draft.theme.appearance = Appearance::Dark;
            draft.theme.translucency = 0.82;
        });
        let edited = resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_ne!(edited.frame_base, first_presented.frame_base);
        assert_ne!(edited.text_primary, first_presented.text_primary);
        assert_ne!(edited.translucency, first_presented.translucency);

        controller.discard();
        let restored = resolved_frame_target_theme(&spaces, Some(space.id), controller.draft());
        assert_eq!(restored.frame_stops, active_resolved.frame_stops);
        assert_eq!(restored.frame_base, active_resolved.frame_base);
        assert_eq!(restored.text_primary, active_resolved.text_primary);
        assert_eq!(restored.text_secondary, active_resolved.text_secondary);
        assert_eq!(restored.accent, active_resolved.accent);
        assert_eq!(restored.translucency, active_resolved.translucency);
    }

    #[test]
    fn landing_wears_the_resolved_space_glass_plate_at_ruled_levels() {
        let mut controller = SpaceDraftController::default();
        controller.open(profile(), "phosphor:books".into());
        for appearance in [Appearance::Dark, Appearance::Light] {
            for glass in [0.0, 0.37, 1.0] {
                controller.edit(|draft| {
                    draft.theme.seed_colors =
                        vec![crate::theme::hsla_from_rgba_u32(0x287a65ff).unwrap()];
                    draft.theme.appearance = appearance;
                    draft.theme.translucency = glass;
                });
                let resolved = Theme::resolve(&controller.draft().unwrap().theme);
                let island = page_card_surface(&resolved, PageCardSurface::Glass);
                // The card is the PLATE, deliberately not frame_base: with the
                // same colour an empty page would have no visible boundary
                // against the sidebar.
                assert_ne!(island, resolved.frame_base);
                assert_eq!(island, resolved.page_plate());
                assert!(
                    crate::oklch::Oklch::from_hsla(island).l
                        > crate::oklch::Oklch::from_hsla(resolved.frame_base).l,
                    "{appearance:?} at glass {glass}: plate must be lighter than the frame"
                );
                // The card still lets the desktop through.
                assert!(
                    (island.a - (1.0 - 0.82 * glass)).abs() < 1e-6,
                    "{appearance:?} at glass {glass}: plate must keep the Glass alpha"
                );
            }
        }
    }
}

#[cfg(test)]
mod peek_growth_tests {
    use super::{
        PEEK_START_FRACTION, PEEK_START_PAGE_FACTOR, peek_bar_height, peek_growth_rect,
        peek_start_rect,
    };

    const ORIGIN: (i32, i32, i32, i32, i32) = (900, 600, 40, 20, 0);
    const SETTLED: (i32, i32, i32, i32, i32) = (272, 53, 548, 630, 10);

    /// The Peek starts AT the clicked link — a third-size copy of its settled
    /// card with its top-left on the link's top-left
    /// — and ends at its settled rect.
    ///
    /// Both ends matter. Starting anywhere else loses the connection to what
    /// was clicked — the whole point of the gesture — and ending anywhere else
    /// leaves the card misaligned with the native web view underneath, which
    /// is reported at the settled rect and never moves.
    #[test]
    fn growth_runs_from_the_clicked_link_to_the_settled_rect() {
        let at = |t| peek_growth_rect(Some(ORIGIN), SETTLED, t);
        let start = peek_start_rect(ORIGIN, SETTLED);
        assert_eq!(
            (start.0, start.1),
            (ORIGIN.0, ORIGIN.1),
            "starts on the link"
        );
        assert_eq!(
            (start.2, start.4),
            (
                (SETTLED.2 as f32 * PEEK_START_FRACTION).round() as i32,
                (SETTLED.4 as f32 * PEEK_START_FRACTION).round() as i32
            ),
            "a third of the settled width, a third of its radius"
        );
        assert!(
            start.3 < SETTLED.3 / 2,
            "a link starts link-shaped, not as a tall copy of the card: {}",
            start.3
        );
        assert!(start.2 > 0 && start.3 > 0, "never a zero-size sliver");
        assert_eq!(at(0.0), start);
        assert_eq!(at(1.0), SETTLED);

        // Halfway is genuinely between, on every edge and on the radius.
        let mid = peek_growth_rect(Some(ORIGIN), SETTLED, 0.5);
        for (from, at, to) in [
            (start.0, mid.0, SETTLED.0),
            (start.1, mid.1, SETTLED.1),
            (start.2, mid.2, SETTLED.2),
            (start.3, mid.3, SETTLED.3),
            (start.4, mid.4, SETTLED.4),
        ] {
            assert!(
                (at - from).abs() > 0 && (at - to).abs() > 0,
                "edge {from}->{to} did not move through {at}"
            );
            assert!(at > from.min(to) && at < from.max(to));
        }
    }

    /// A Peek with no reported click grows from its settled rect: it simply
    /// appears. Guessing an origin would put the animation somewhere the user
    /// was not looking, which is worse than no animation.
    #[test]
    fn a_peek_with_no_click_origin_never_moves() {
        for progress in [0.0_f32, 0.3, 0.75, 1.0] {
            assert_eq!(peek_growth_rect(None, SETTLED, progress), SETTLED);
        }
    }

    /// Progress is clamped at 0 below and at the overshoot cap above: the
    /// spring may carry the card a little past settled mid-open, but nothing
    /// can fling it further, and the curve's own end is exactly 1.
    #[test]
    fn out_of_range_progress_clamps_to_the_start_rect_and_the_overshoot_cap() {
        assert_eq!(
            peek_growth_rect(Some(ORIGIN), SETTLED, 1.4),
            peek_growth_rect(Some(ORIGIN), SETTLED, super::PEEK_GROWTH_OVERSHOOT_CAP)
        );
        assert_eq!(
            peek_growth_rect(Some(ORIGIN), SETTLED, -0.3),
            peek_start_rect(ORIGIN, SETTLED)
        );
        assert_eq!(peek_growth_rect(Some(ORIGIN), SETTLED, 1.0), SETTLED);
        assert_eq!(super::eased_spring_out(1.0), 1.0);
        assert_eq!(super::eased_spring_out(0.0), 0.0);
        // The spring overshoots a little and comes back: somewhere mid-way
        // the curve is above 1, never by more than the cap.
        let peak = (1..100)
            .map(|i| super::eased_spring_out(i as f32 / 100.0))
            .fold(0.0_f32, f32::max);
        assert!(
            peak > 1.001 && peak < super::PEEK_GROWTH_OVERSHOOT_CAP,
            "peak {peak}"
        );
    }

    /// The first frame is the LINK fitted into the minimum width
    /// and LINK-SHAPED: a narrow text
    /// link scales up to a third of the card's width and is as tall as its
    /// scaled bar plus `PEEK_START_PAGE_FACTOR` snapshot heights; a wide
    /// image link starts at its own width (never wider than settled); nothing
    /// starts taller than the settled card; a point-only origin (no element
    /// aspect) starts as a minimum-width copy of the card's aspect — all with
    /// a proportionally scaled radius, top-left on the link.
    #[test]
    fn the_start_rect_is_the_link_fitted_into_the_minimum_width() {
        let min_w = (SETTLED.2 as f32 * PEEK_START_FRACTION).round() as i32;
        let card_aspect = |w: i32| (SETTLED.3 as f32 * w as f32 / SETTLED.2 as f32).round() as i32;
        let link_shaped = |w: i32, ow: i32, oh: i32| {
            let snap_h = oh as f32 * w as f32 / ow as f32;
            (peek_bar_height(w, SETTLED.2) as f32 + snap_h * PEEK_START_PAGE_FACTOR).round() as i32
        };
        let narrow = peek_start_rect((40, 50, 120, 18, 0), SETTLED);
        assert_eq!(
            (narrow.0, narrow.1, narrow.2, narrow.3),
            (40, 50, min_w, link_shaped(min_w, 120, 18))
        );
        assert!(
            narrow.3 < card_aspect(min_w),
            "a text link is not a tall card"
        );
        let wide_w = min_w + 200;
        let wide = peek_start_rect((40, 50, wide_w, 60, 0), SETTLED);
        assert_eq!((wide.2, wide.3), (wide_w, link_shaped(wide_w, wide_w, 60)));
        let tall = peek_start_rect((40, 50, wide_w, 900, 0), SETTLED);
        assert_eq!(
            (tall.2, tall.3),
            (wide_w, SETTLED.3),
            "never taller than settled"
        );
        let huge = peek_start_rect((0, 0, SETTLED.2 * 3, 900, 0), SETTLED);
        assert_eq!((huge.2, huge.3, huge.4), (SETTLED.2, SETTLED.3, SETTLED.4));
        let point = peek_start_rect((40, 50, 0, 0, 0), SETTLED);
        assert_eq!((point.2, point.3), (min_w, card_aspect(min_w)));
        assert!(
            narrow.4 < SETTLED.4 && narrow.4 > 0,
            "radius scales with the card"
        );
    }

    /// The plate: at rest the page colour, else
    /// black; during the growth it starts as the link's own background
    /// darkened like the snapshot and blends to the resting value on the
    /// snapshot's fade — a link on a black page opens black, a link on a
    /// light page opens as that grey, and with no snapshot there is nothing
    /// to blend from.
    #[test]
    fn the_plate_starts_as_the_links_background_and_blends_to_the_fallback() {
        use super::{PEEK_SNAPSHOT_DIM, peek_plate_color, peek_snapshot_alpha};
        let white = crate::ui_types::white();
        let black = crate::ui_types::black();
        let page = crate::ui_types::hsla(0.6, 0.5, 0.5, 1.0);
        assert_eq!(peek_plate_color(None, None, None), black);
        assert_eq!(peek_plate_color(None, Some(page), None), page);
        assert_eq!(
            peek_plate_color(Some(white), Some(page), None),
            page,
            "settled: page colour"
        );
        assert_eq!(
            peek_plate_color(None, None, Some(0.0)),
            black,
            "no snapshot: nothing to blend"
        );
        let first = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.0)));
        let dimmed = 1.0 - PEEK_SNAPSHOT_DIM;
        assert!((first.r - dimmed).abs() < 0.01 && (first.g - dimmed).abs() < 0.01);
        let on_black = crate::ui_types::Rgba::from(peek_plate_color(Some(black), None, Some(0.0)));
        assert!(on_black.r < 0.01 && on_black.g < 0.01 && on_black.b < 0.01);
        // The fade is keyed to GROWTH PROGRESS: over once the card is 90% of
        // the way to settled, which the spring reaches by ~130ms — the
        // snapshot sells the initial scaling and is gone.
        assert_eq!(peek_snapshot_alpha(Some(0.0)), 1.0);
        assert_eq!(
            peek_snapshot_alpha(Some(0.04)),
            1.0,
            "held while the scaling is seen"
        );
        assert!(super::eased_spring_out(0.45) > super::PEEK_SNAPSHOT_FADE_PROGRESS);
        assert_eq!(peek_snapshot_alpha(Some(0.45)), 0.0, "gone by ~145ms");
        let done = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.45)));
        assert!(done.r < 0.01 && done.g < 0.01, "faded: black");
        let mid = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.2)));
        assert!(
            mid.r < dimmed && mid.r > 0.0,
            "mid-fade is between: {}",
            mid.r
        );
    }
}

#[cfg(test)]
mod peek_presentation_tests {
    use super::{hsla_to_argb, peek_presented_rect, peek_scrim_color, scrim_argb};
    use crate::state::WindowState;
    use crate::theme::Theme;

    const ORIGIN: (i32, i32, i32, i32, i32) = (900, 600, 40, 20, 0);

    /// `0xAARRGGBB`, straight alpha, rounded 8-bit channels — the packing
    /// `TangentPeekPresentationCallback` documents. Pinned on the primaries
    /// and on a translucent grey so a channel-order or premultiply slip
    /// cannot pass.
    #[test]
    fn argb_packs_channels_in_aarrggbb_order() {
        assert_eq!(hsla_to_argb(crate::ui_types::white()), 0xFFFF_FFFF);
        assert_eq!(hsla_to_argb(crate::ui_types::black()), 0xFF00_0000);
        assert_eq!(hsla_to_argb(crate::ui_types::black().alpha(0.0)), 0x0000_0000);
        assert_eq!(hsla_to_argb(crate::ui_types::hsla(0.0, 1.0, 0.5, 1.0)), 0xFFFF_0000);
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(1.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_FF00
        );
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(2.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_00FF
        );
        // Mid grey at half alpha: every channel rounds, none truncates
        // (0.5 * 255 = 127.5 -> 128), and the alpha is NOT multiplied in.
        assert_eq!(hsla_to_argb(crate::ui_types::hsla(0.0, 0.0, 0.5, 0.5)), 0x8080_8080);
    }

    /// The native scrim and the overlay's strip scrim are ONE colour: the
    /// packed report is exactly the painted Hsla, and its alpha follows the
    /// recede (0 at rest, 0.72 fully receded).
    #[test]
    fn the_scrim_report_is_the_painted_scrim_colour() {
        let theme = Theme::default_dark();
        for recede in [0.0_f32, 0.25, 0.5, 1.0] {
            let painted = peek_scrim_color(&theme, recede);
            assert!((painted.a - 0.72 * recede).abs() < 1e-6, "recede {recede}");
            assert_eq!(scrim_argb(&theme, recede), hsla_to_argb(painted));
        }
        assert_eq!(scrim_argb(&theme, 0.0) >> 24, 0, "no scrim at rest");
        assert_eq!(
            scrim_argb(&theme, 1.0) >> 24,
            (0.72_f32 * 255.0).round() as u32
        );
        // Out-of-range recedes clamp like every other consumer of the value.
        assert_eq!(scrim_argb(&theme, 1.6), scrim_argb(&theme, 1.0));
        assert_eq!(scrim_argb(&theme, -0.3), scrim_argb(&theme, 0.0));
    }

    /// Settled, the presented rect IS the Peek page rect the host attached at
    /// (`peek_overlay_rect`): the same card minus the same bar box, so the
    /// presentation (identity) and the placement cannot disagree by
    /// construction — with or without a click origin, and in fullscreen too.
    #[test]
    fn the_settled_presented_rect_is_the_peek_page_rect() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        for (fullscreen, peek_find) in [(false, false), (true, false), (false, true), (true, true)] {
            state.fullscreen = fullscreen;
            state.surfaces = if peek_find {
                vec![crate::state::peek_geometry_tests::peek_find_surface()]
            } else {
                Vec::new()
            };
            let settled = state.peek_card_rect();
            let (px_, py, pw, ph, _) = state.peek_overlay_rect();
            assert_eq!(
                peek_presented_rect(Some(ORIGIN), settled, state.peek_chrome_height(), 1.0),
                (px_, py, pw, ph)
            );
            assert_eq!(
                peek_presented_rect(None, settled, state.peek_chrome_height(), 0.3),
                (px_, py, pw, ph)
            );
            assert!(pw > 0 && ph > 0, "fixture must have a real page");
        }
    }

    /// Mid-growth the presented rect is the page part of the GROWING card:
    /// never negative, growing monotonically, and from the very first frame a
    /// real page area (the card starts at a third of its width, link-shaped,
    /// so there is a page to present under the bar at once — never a sliver,
    /// never a transparent beat) — the page appears where the card has reached and
    /// melts back the same way.
    #[test]
    fn mid_growth_presented_rect_is_the_growing_cards_page_part() {
        let state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let settled = state.peek_card_rect();
        let (sx, sy, sw, sh, _) = state.peek_overlay_rect();
        let mut last_area = -1;
        for progress in [0.0_f32, 0.1, 0.4, 0.7, 0.95, 1.0] {
            let (x, y, w, h) =
                peek_presented_rect(Some(ORIGIN), settled, state.peek_chrome_height(), progress);
            assert!(w > 0 && h > 0, "progress {progress}: no page area");
            if progress == 0.0 {
                assert_eq!(
                    w,
                    (sw as f32 / 3.0).round() as i32,
                    "a third of the page width"
                );
                // The page part is LINK-SHAPED at the start (the start rect
                // follows the link's aspect, `peek_start_rect`): the host
                // scale-to-fills the settled page into it by width and clips
                // the overflow at the presented rect.
                assert!(h < sh / 2, "link-shaped start, not a tall page (got {h})");
            }
            let area = w * h;
            assert!(
                area >= last_area,
                "progress {progress}: presented rect shrank"
            );
            last_area = area;
            if progress == 1.0 {
                assert_eq!((x, y, w, h), (sx, sy, sw, sh));
            }
        }
    }
}

#[cfg(test)]
mod repaint_tests {
    use super::PendingRepaint;

    fn settled() -> PendingRepaint {
        let repaint = PendingRepaint::for_new_window();
        for _ in 0..PendingRepaint::COLD_START_FRAMES {
            repaint.finish_attempt(true);
        }
        assert!(!repaint.is_pending());
        repaint
    }

    #[test]
    fn repaint_request_is_shared_coalesced_and_retained_until_accepted() {
        let producer = settled();
        let frame_tick = producer.clone();

        producer.request();
        producer.request();
        assert!(frame_tick.is_pending());

        // A busy AppCell leaves the request untouched; one accepted frame
        // consumes both coalesced requests.
        frame_tick.finish_attempt(false);
        assert!(frame_tick.is_pending());
        frame_tick.finish_attempt(true);
        assert!(!producer.is_pending());
    }

    /// a host push used to arm 64 full re-renders.
    #[test]
    fn a_host_push_costs_one_render() {
        let repaint = settled();
        repaint.request();
        repaint.finish_attempt(true);
        assert!(!repaint.is_pending());
    }

    #[test]
    fn a_new_window_settles_its_startup_animations() {
        let repaint = PendingRepaint::for_new_window();
        repaint.request();
        for _ in 1..PendingRepaint::COLD_START_FRAMES {
            repaint.finish_attempt(true);
            assert!(repaint.is_pending());
        }
        repaint.finish_attempt(true);
        assert!(!repaint.is_pending());
    }
}

#[cfg(test)]
mod deferred_queue_tests {
    //! the host-call gateway under panics, window teardown and
    //! dispatches. Calls go through the production entry points
    //! (`HostBridge::send_event`, `WindowState::report_*`) to recording host
    //! callbacks. No GPUI app exists in unit tests, so "the app is free"
    //! reduces to "no dispatch is on the stack".
    use super::{DEFERRED_HOST_WORK, DispatchGuard, HostBridge, note_panic, update_app_later};
    use crate::state::WindowState;
    use std::cell::RefCell;
    use std::ffi::{CStr, c_char, c_void};
    use std::rc::Rc;

    thread_local! {
        static DELIVERED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        /// The window a "nest" event re-enters through, as a host would.
        static NEST_TARGET: RefCell<Option<Rc<RefCell<WindowState>>>> = const { RefCell::new(None) };
    }

    extern "C" fn record(_user_data: *mut c_void, json: *const c_char) {
        let json = unsafe { CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned();
        DELIVERED.with(|delivered| delivered.borrow_mut().push(json.clone()));
        if json == "nest" {
            // The host reacts to this event by driving GPUI again: a second
            // dispatch, which panics after emitting (a host callback cannot
            // unwind, so the hook's taint stands in for the caught panic).
            let target = NEST_TARGET.with(|target| target.borrow().clone()).unwrap();
            let _guard = DispatchGuard::enter();
            send(&target, "nested");
            note_panic();
        }
    }

    extern "C" fn record_bounds(_user_data: *mut c_void, layout: *const crate::PageLayoutInfo) {
        // SAFETY: the reporter passes a pointer to a live local for the call.
        let layout = unsafe { &*layout };
        let (x, y, width, height) =
            (layout.island_x, layout.island_y, layout.island_w, layout.island_h);
        DELIVERED.with(|delivered| {
            delivered
                .borrow_mut()
                .push(format!("bounds {x},{y} {width}x{height}"))
        });
    }

    fn delivered() -> Vec<String> {
        DELIVERED.with(|delivered| delivered.borrow_mut().drain(..).collect())
    }

    fn queued() -> usize {
        DEFERRED_HOST_WORK.with(|queue| queue.borrow().len())
    }

    fn window() -> Rc<RefCell<WindowState>> {
        delivered();
        Rc::new(RefCell::new(WindowState::new(
            900.0,
            700.0,
            std::ptr::null_mut(),
            Some(record),
            Some(record_bounds),
        )))
    }

    fn send(state: &Rc<RefCell<WindowState>>, json: &str) {
        HostBridge {
            state: state.clone(),
        }
        .send_event(json);
    }

    #[test]
    fn a_panic_unwinding_through_a_dispatch_runs_nothing_and_drops_its_events() {
        let state = window();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = DispatchGuard::enter();
            send(&state, "unpin");
            update_app_later(|_| {});
            panic!("synthetic panic mid-gesture");
        }));
        assert!(caught.is_err());
        // Half the gesture never reached the host, and nothing ran during the
        // unwind: the host fact is still queued.
        assert_eq!(delivered(), Vec::<String>::new());
        assert_eq!(queued(), 1);
        // It runs at the next clean dispatch exit; the event stays discarded.
        drop(DispatchGuard::enter());
        assert_eq!(queued(), 0);
        assert_eq!(delivered(), Vec::<String>::new());
    }

    #[test]
    fn a_panic_caught_inside_a_dispatch_still_drops_its_events() {
        let state = window();
        {
            let _guard = DispatchGuard::enter();
            send(&state, "unpin");
            // The frame tick's draw firewall catches inside the guard.
            let caught = std::panic::catch_unwind(|| {
                // What the installed panic hook does first.
                note_panic();
                panic!("synthetic draw panic");
            });
            assert!(caught.is_err());
        }
        assert_eq!(delivered(), Vec::<String>::new());
        // The taint is consumed: the next dispatch delivers normally.
        {
            let _guard = DispatchGuard::enter();
            send(&state, "next");
        }
        assert_eq!(delivered(), vec!["next"]);
    }

    #[test]
    fn a_nested_panicking_dispatch_drops_only_its_own_events() {
        let state = window();
        NEST_TARGET.with(|target| *target.borrow_mut() = Some(state.clone()));
        {
            let _guard = DispatchGuard::enter();
            send(&state, "nest");
            send(&state, "outer");
        }
        NEST_TARGET.with(|target| *target.borrow_mut() = None);
        // "nest" ran the nested dispatch, whose event died with it; the outer
        // dispatch's later event was not its to discard.
        assert_eq!(delivered(), vec!["nest", "outer"]);
    }

    #[test]
    fn a_panicked_dispatch_keeps_its_geometry_report() {
        let state = window();
        {
            let _guard = DispatchGuard::enter();
            WindowState::report_viewport_geometry(&state);
            note_panic();
        }
        assert_eq!(
            delivered().len(),
            1,
            "geometry is read at delivery: still a fact"
        );
    }

    #[test]
    fn a_call_queued_for_a_window_destroyed_before_delivery_is_dropped() {
        let state = window();
        {
            let _guard = DispatchGuard::enter();
            send(&state, "late");
            WindowState::report_viewport_geometry(&state);
            // destroy_window, re-entered from the host mid-dispatch.
            state.borrow_mut().clear_callbacks();
        }
        assert_eq!(delivered(), Vec::<String>::new());
    }

    #[test]
    fn host_calls_inside_a_dispatch_wait_for_its_exit_in_order() {
        let state = window();
        {
            let _guard = DispatchGuard::enter();
            send(&state, "first");
            WindowState::report_viewport_geometry(&state);
            send(&state, "last");
            // nothing reaches the host while the dispatch holds GPUI.
            assert_eq!(delivered(), Vec::<String>::new());
        }
        let delivered = delivered();
        assert_eq!(delivered.len(), 3);
        assert_eq!(delivered[0], "first");
        assert!(delivered[1].starts_with("bounds "));
        assert_eq!(delivered[2], "last");
    }

    #[test]
    fn geometry_reports_in_one_dispatch_coalesce_into_the_final_geometry() {
        let state = window();
        {
            let _guard = DispatchGuard::enter();
            WindowState::report_viewport_geometry(&state);
            state.borrow_mut().width = 1200.0;
            WindowState::report_viewport_geometry(&state);
        }
        let reports = delivered();
        assert_eq!(reports.len(), 1, "{reports:?}");
        let final_report = {
            WindowState::report_viewport_geometry(&state);
            delivered()
        };
        assert_eq!(
            reports, final_report,
            "the queued report carried stale geometry"
        );
    }

    #[test]
    fn outside_a_dispatch_host_calls_are_immediate() {
        let state = window();
        send(&state, "now");
        assert_eq!(delivered(), vec!["now"]);
    }
}

#[cfg(test)]
mod frame_gate_tests {
    use super::FrameGate;

    /// a window that does not answer while the app is free is dead —
    /// not "alive, notify not accepted, retry forever" — while a borrowed app
    /// is only a skipped tick.
    #[test]
    fn an_unanswering_window_with_a_free_app_is_dead_and_contention_is_a_skip() {
        assert_eq!(FrameGate::from_probe(None), FrameGate::Skip);
        assert_eq!(FrameGate::from_probe(Some(true)), FrameGate::Draw);
        assert_eq!(FrameGate::from_probe(Some(false)), FrameGate::Dead);
    }
}
