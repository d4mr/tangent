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
use std::time::Duration;

use crate::components;
use crate::embedded_platform::TangentPlatform;
use crate::embedded_window::EmbeddedWindowInner;
use crate::host_event::HostEvent;
use crate::state::{
    BROWSER, PageLayoutCallback, EventCallback, PaletteMode, PeekSnapshot, PickerDrag,
    WindowState,
};
use crate::theme::{Appearance, SpaceTheme, Theme};
use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, AnimationExt, App, AppContext, Application, ApplicationHandle, Bounds, Context,
    ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, StatefulInteractiveElement, Styled, Transformation, Window,
    WindowBounds, WindowHandle, WindowOptions, div, img, percentage, px,
};
use gpui_component::input::{InputEvent, InputState};

#[cfg(test)]
mod a11y_tests;
mod agent_pairing;
pub(crate) mod agent_overlay;
pub(crate) mod anim;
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
mod palette;
#[cfg(test)]
mod anim_tests;
#[cfg(test)]
mod content_frame_tests;
#[cfg(test)]
mod render_cost_tests;
#[cfg(feature = "render-harness")]
pub mod render_test_harness;
mod sections;
mod sidebar;
mod space_ftux;
mod spaces;
#[cfg(test)]
mod spring_tests;
mod surfaces;
mod swipe;
#[cfg(test)]
mod test_window;
mod theme_picker;
mod top_bar;
mod underlay;
#[cfg(any(feature = "secant-underlay", feature = "secant-overlay"))]
mod secant_host;
#[cfg(feature = "secant-underlay")]
mod secant_underlay;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_overlay;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_text_input;
#[cfg(any(test, feature = "secant-overlay"))]
pub(crate) mod sidebar_model;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_sidebar;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_top_bar;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_command_bar;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_surfaces;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_site_menu;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_landing;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_space_draft;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_library;
#[cfg(feature = "secant-overlay")]
mod secant_library_overview;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_history;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_extension_popup;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_devtools_divider;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_sidebar_edge;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_rebind_notice;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_media_chip;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_rename;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_profile_sheet;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_icon_picker;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_theme_picker;
#[cfg(feature = "secant-overlay")]
pub(crate) mod secant_peek;
#[cfg(all(test, feature = "secant-overlay"))]
mod behaviour_gate;
#[cfg(all(test, feature = "underlay-parity"))]
mod parity_harness;
#[cfg(all(test, feature = "underlay-parity"))]
mod underlay_parity_tests;

pub(crate) use anim::{
    AnimClock, LAYOUT_SPRING, SPRING_OUT_MS, Spring, eased_out_cubic,
    eased_out_quad, eased_spring_out, motion_progress,
};
pub(crate) use space_ftux::ProfileCreationTarget;
pub(crate) use underlay::UnderlayFacts;

use drag::DragUi;
use sidebar::{SidebarEvent, SidebarView};

thread_local! {
    /// One GPUI application per process, created lazily on the host's UI
    /// thread and kept alive for the process lifetime.
    static GPUI_APP: RefCell<Option<(ApplicationHandle, Rc<TangentPlatform>)>> =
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
type AppWork = Box<dyn FnOnce(&mut App)>;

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
pub(crate) fn update_app_later(work: impl FnOnce(&mut App) + 'static) {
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
    pub gpui_window: WindowHandle<BrowserFrame>,
    pub state: Rc<RefCell<WindowState>>,
    /// The resolved theme the overlay root writes at the top of every render
    /// and every child entity — and the underlay — reads. Held here so
    /// [`attach_underlay`] can hand it to the underlay root.
    theme_shared: Rc<RefCell<Theme>>,
    /// The paint-only UNDERLAY, attached by the host after
    /// creation; `None` until then and `None` again after destroy. Shared
    /// across the entry's clones (the registry hands out clones).
    underlay: Rc<RefCell<Option<Underlay>>>,
    pending_repaint: PendingRepaint,
    /// The Secant overlay root (P2), for a window created under the
    /// `secant-overlay` switch; `None` for every other window.
    #[cfg(feature = "secant-overlay")]
    secant_overlay: Rc<RefCell<Option<SecantOverlaySlot>>>,
}

/// A window's Secant overlay: waiting out the host's one-time layer pruning
/// after creation, live, or failed to attach (logged once, not retried).
#[cfg(feature = "secant-overlay")]
enum SecantOverlaySlot {
    Waiting { view: NonNull<c_void>, ticks: u32, size: (f64, f64, f32) },
    /// The root, and VoiceOver's view of it. The access lives outside the
    /// root's cell: VoiceOver asks from inside AppKit, even mid-frame.
    Live(Rc<RefCell<secant_overlay::SecantOverlay>>, Rc<secant_overlay::OverlayAccess>),
    Failed,
}

/// Host ticks before the Secant overlay attaches: the host prunes all but
/// the last sublayer of the chrome view once, right after creation, and a
/// layer added before that would displace GPUI's (`secant_probe.rs`).
#[cfg(feature = "secant-overlay")]
const SECANT_OVERLAY_ATTACH_AFTER_TICKS: u32 = 30;

impl WindowEntry {
    /// The live Secant overlay root, when this window has one: the host's
    /// input goes to it alone.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn secant_overlay(&self) -> Option<Rc<RefCell<secant_overlay::SecantOverlay>>> {
        match self.secant_overlay.borrow().as_ref() {
            Some(SecantOverlaySlot::Live(overlay, _)) => Some(overlay.clone()),
            _ => None,
        }
    }

    /// VoiceOver's view of the live Secant overlay.
    #[cfg(feature = "secant-overlay")]
    fn secant_access(&self) -> Option<Rc<secant_overlay::OverlayAccess>> {
        match self.secant_overlay.borrow().as_ref() {
            Some(SecantOverlaySlot::Live(_, access)) => Some(access.clone()),
            _ => None,
        }
    }

    /// Whether this window's chrome is, or is about to be, the Secant root:
    /// the host's text-input client is for those windows only.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn secant_overlay_wanted(&self) -> bool {
        matches!(self.secant_overlay.borrow().as_ref(), Some(SecantOverlaySlot::Waiting { .. } | SecantOverlaySlot::Live(..)))
    }
}

/// One window's underlay surface: GPUI's (the product default) or, with the
/// `secant-underlay` feature and `TANGENT_SECANT_UNDERLAY=1`, Secant's.
/// Exactly one per window; both paint from the same [`UnderlayFacts`].
enum Underlay {
    Gpui(GpuiUnderlay),
    #[cfg(feature = "secant-underlay")]
    Secant(Rc<RefCell<secant_underlay::SecantUnderlay>>),
}

/// The GPUI underlay: its embedded window, its gpui window, and the facts it
/// last painted (the dirty edge for [`fire_window_frame`]).
struct GpuiUnderlay {
    window: Rc<EmbeddedWindowInner>,
    gpui_window: WindowHandle<underlay::UnderlayFrame>,
    last_facts: Rc<RefCell<Option<UnderlayFacts>>>,
}

impl Underlay {
    /// The GPUI underlay's embedded window, for the size/appearance fan-out.
    fn gpui_window(&self) -> Option<Rc<EmbeddedWindowInner>> {
        match self {
            Underlay::Gpui(underlay) => Some(underlay.window.clone()),
            #[cfg(feature = "secant-underlay")]
            Underlay::Secant(_) => None,
        }
    }
}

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

/// What the app needs before its first window: components, key bindings,
/// the component theme. One function, so a test app (the behavioural gate)
/// is set up exactly as the product's.
pub(crate) fn init_chrome_app(cx: &mut App) {
    gpui_component::init(cx);
    bind_host_translated_input_keys(cx);
    bind_chrome_focus_keys(cx);
    // init defaults the component theme to LIGHT; our chrome is dark —
    // without this the Input caret/selection render near-black on the dark
    // palette.
    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
}

/// Chrome keyboard focus: Tab and Shift-Tab walk the chrome's tab
/// stops; Escape hands keyboard focus back to the page.
pub(crate) fn bind_chrome_focus_keys(cx: &mut App) {
    use crate::components::{
        Activate, CHROME_CONTROL, CHROME_KEYBOARD, FocusNextControl, FocusPreviousControl,
        ReleaseChromeFocus,
    };
    use gpui::KeyBinding;

    const CONTROL: Option<&str> = Some(CHROME_CONTROL);
    const KEYBOARD: Option<&str> = Some(CHROME_KEYBOARD);
    cx.bind_keys([
        KeyBinding::new("enter", Activate, CONTROL),
        KeyBinding::new("space", Activate, CONTROL),
        KeyBinding::new("tab", FocusNextControl, KEYBOARD),
        KeyBinding::new("shift-tab", FocusPreviousControl, KEYBOARD),
        KeyBinding::new("escape", ReleaseChromeFocus, KEYBOARD),
    ]);
}

/// The ONE shared keymap fixup for every tangent text field ("Input" keymap
/// context: palette, Landing inline new-tab, space create/rename, icon-picker
/// search — anything built on gpui-component's `InputState`).
///
/// Why this exists: keystrokes reach GPUI via Chromium's views tree
/// (`OnKeyEvent` -> `ForwardKeyEventGpuiMac`), and on macOS Chromium's
/// `BridgedContentView` runs every keyDown through AppKit's
/// `interpretKeyEvents:` first. Standard editing chords come out the other
/// side as SYNTHESIZED key events carrying toolkit-views (Windows/Linux)
/// conventions, not the physical modifiers
/// (chromium/src/components/remote_cocoa/app_shim/bridged_content_view.mm):
///
///   physical chord        selector                        arrives in GPUI as
///   Opt+Left/Right        moveWordLeft:/Right:            ctrl-left/right
///   Opt+Shift+Left/Right  moveWord*AndModifySelection:    ctrl-shift-left/right
///   Opt+Backspace         deleteWordBackward:             ctrl-backspace
///   Opt+Fn+Delete         deleteWordForward:              ctrl-delete
///   Cmd+Backspace         deleteToBeginningOfLine:        ctrl-shift-backspace
///   Cmd+Fn+Delete         deleteToEndOfLine:              ctrl-shift-delete
///   Cmd+A (Edit menu)     selectAll:                      ctrl-a
///   Cmd+C/X/V (Edit menu) copy:/cut:/paste:               ctrl-c/x/v
///   Cmd+Shift+V           pasteAndMatchStyle:             ctrl-shift-v
///   Cmd+Z / Cmd+Shift+Z   undo:/redo:                     ctrl-z / ctrl-shift-z
///
/// (Cmd+Left/Right and Shift+arrows survive because their selectors happen to
/// re-synthesize the same chord gpui-component already binds on mac:
/// moveToBeginningOfLine: emits cmd-left, move*AndModifySelection: emits
/// shift-<arrow>/shift-home/shift-end.)
///
/// gpui-component's mac keymap binds the PHYSICAL chords (alt-left,
/// cmd-backspace, ...) which never arrive here, so those keys did nothing.
/// This binds the translated chords to the same actions. Registered AFTER
/// `gpui_component::init` so these win on the two collisions (its mac
/// ctrl-backspace -> Backspace and emacs ctrl-a -> MoveHome; both physical
/// chords are unreachable through the views translation anyway — physical
/// ctrl-a becomes moveToBeginningOfParagraph:/VKEY_UNKNOWN, which
/// GpuiKeyName drops).
///
/// Keep this table in sync with bridged_content_view.mm if Chromium changes
/// the selector flags. Embedding-specific by design: do NOT move it into the
/// gpui-component fork, where native (untranslated) key events would make
/// ctrl-chords mean something else.
fn bind_host_translated_input_keys(cx: &mut App) {
    use gpui::KeyBinding;
    use gpui_component::input::{
        Copy, Cut, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
        DeleteToPreviousWordStart, MoveToNextWord, MoveToPreviousWord, Paste, Redo, SelectAll,
        SelectToNextWordEnd, SelectToPreviousWordStart, Undo,
    };

    const CONTEXT: Option<&str> = Some("Input");
    cx.bind_keys([
        KeyBinding::new("ctrl-left", MoveToPreviousWord, CONTEXT),
        KeyBinding::new("ctrl-right", MoveToNextWord, CONTEXT),
        KeyBinding::new("ctrl-shift-left", SelectToPreviousWordStart, CONTEXT),
        KeyBinding::new("ctrl-shift-right", SelectToNextWordEnd, CONTEXT),
        KeyBinding::new("ctrl-backspace", DeleteToPreviousWordStart, CONTEXT),
        KeyBinding::new("ctrl-delete", DeleteToNextWordEnd, CONTEXT),
        KeyBinding::new("ctrl-shift-backspace", DeleteToBeginningOfLine, CONTEXT),
        KeyBinding::new("ctrl-shift-delete", DeleteToEndOfLine, CONTEXT),
        KeyBinding::new("ctrl-a", SelectAll, CONTEXT),
        KeyBinding::new("ctrl-c", Copy, CONTEXT),
        KeyBinding::new("ctrl-x", Cut, CONTEXT),
        KeyBinding::new("ctrl-v", Paste, CONTEXT),
        KeyBinding::new("ctrl-shift-v", Paste, CONTEXT),
        KeyBinding::new("ctrl-z", Undo, CONTEXT),
        KeyBinding::new("ctrl-shift-z", Redo, CONTEXT),
    ]);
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
pub(crate) fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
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
fn embedded_window_options(width: f64, height: f64) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            gpui::Point::default(),
            gpui::Size {
                width: px(width as f32),
                height: px(height as f32),
            },
        ))),
        titlebar: None,
        focus: false,
        show: true,
        ..Default::default()
    }
}

/// Attach the window's paint-only UNDERLAY: a second gpui
/// window on `parent_view` — the host's NSView sorted BELOW the views
/// compositor — sharing this window's `WindowState` and resolved theme, whose
/// root ([`underlay::UnderlayFrame`]) paints only what sits behind web
/// content and claims no input. Opened through the same embedded-platform
/// handoff `create_window` uses (`set_next_parent_view` / `take_last_window`).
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
    #[cfg(feature = "secant-underlay")]
    if secant_underlay::requested() {
        let (width, height) = {
            let state = entry.state.borrow();
            (state.width, state.height)
        };
        // Safety: the host passes its live underlay NSView, which outlives
        // the window entry (destroy takes the underlay out first).
        match unsafe {
            secant_underlay::SecantUnderlay::attach(parent_view, width, height, entry.window.scale_factor())
        } {
            Ok(underlay) => {
                *entry.underlay.borrow_mut() = Some(Underlay::Secant(Rc::new(RefCell::new(underlay))));
                log::info!("attach_underlay: Secant underlay attached ({width}x{height})");
            }
            // Not a silent fallback to a second renderer: the window simply
            // has no underlay, which the log and the missing frame show.
            Err(problem) => log::error!("attach_underlay: the Secant underlay could not attach: {problem}"),
        }
        return;
    }
    let platform =
        GPUI_APP.with(|slot| slot.borrow().as_ref().map(|(_, platform)| platform.clone()));
    let Some(platform) = platform else {
        log::error!("attach_underlay: no GPUI application (create_window never ran)");
        return;
    };
    let (width, height) = {
        let state = entry.state.borrow();
        (state.width, state.height)
    };
    platform.set_next_parent_view(
        parent_view,
        entry.window.scale_factor(),
        crate::embedded_window::Surface::Underlay,
    );
    let state = entry.state.clone();
    let theme = entry.theme_shared.clone();
    // Same one-time raw open as `create_window`: the host attaches at window
    // setup, outside any GPUI dispatch. `with_app` holds the dispatch guard
    // so a host push re-entered from inside the open defers.
    let opened = with_app(|cx| {
        cx.open_window(embedded_window_options(width, height), move |_, cx| {
            cx.new(|_| underlay::UnderlayFrame::new(state, theme))
        })
    });
    let gpui_window = match opened {
        Some(Ok(window)) => window,
        Some(Err(error)) => {
            log::error!("attach_underlay: failed to open the underlay window: {error:?}");
            return;
        }
        None => {
            log::error!("attach_underlay: GPUI application unavailable");
            return;
        }
    };
    let Some(window) = platform.take_last_window() else {
        log::error!("attach_underlay: platform did not record the opened underlay window");
        return;
    };
    // A host that installed its wake before this attach must hear this
    // surface too, and the surface must match an already-hidden window.
    window.frame_wake().share_target_of(entry.window.frame_wake());
    window.set_visible(entry.window.is_visible());
    *entry.underlay.borrow_mut() = Some(Underlay::Gpui(GpuiUnderlay {
        window,
        gpui_window,
        last_facts: Rc::new(RefCell::new(None)),
    }));
    log::info!("attach_underlay: underlay root attached ({width}x{height})");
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
    #[cfg(feature = "secant-overlay")]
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
            let underlay = entry.underlay.borrow().as_ref().and_then(|u| match u {
                Underlay::Gpui(g) => Some(g.window.clone()),
                #[cfg(feature = "secant-underlay")]
                Underlay::Secant(_) => None,
            });
            let mut mutated_ca = entry.window.take_drew_this_tick() || surfaces.drew;
            let mut demand = entry.window.frame_wake().is_pending()
                || entry.window.present_pending()
                || surfaces.next_vsync;
            if let Some(underlay) = underlay {
                mutated_ca |= underlay.take_drew_this_tick();
                demand |= underlay.frame_wake().is_pending() || underlay.present_pending();
            }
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

/// The host's wake target. The overlay's wake is the window's: the underlay
/// forwards its demand there, so the host holds one callback per window.
pub fn set_window_wake(
    entry: &WindowEntry,
    target: Option<(crate::frame_wake::FrameWakeCallback, *mut std::ffi::c_void)>,
) {
    if let Some(Underlay::Gpui(underlay)) = entry.underlay.borrow().as_ref() {
        underlay.window.frame_wake().set_target(target);
    }
    entry.window.frame_wake().set_target(target);
}

/// The host's occlusion fact, for both of the window's surfaces. GPUI hears
/// it now when its app is free, else on the next frame.
pub fn set_window_visible(entry: &WindowEntry, visible: bool) {
    let underlay = entry.underlay.borrow().as_ref().and_then(|u| match u {
        Underlay::Gpui(g) => Some(g.window.clone()),
        #[cfg(feature = "secant-underlay")]
        Underlay::Secant(_) => None,
    });
    entry.window.set_visible(visible);
    if let Some(underlay) = &underlay {
        underlay.set_visible(visible);
    }
    if app_is_free() {
        entry.window.deliver_visibility();
        if let Some(underlay) = &underlay {
            underlay.deliver_visibility();
        }
    }
}

pub(crate) fn fire_window_frame(entry: &WindowEntry) -> (bool, SurfaceReport) {
    crate::embedded_window::frame_stats::observe_host_tick();
    // The frame's time, on the clock GPUI's animation clocks read: the
    // Secant surfaces run their own clocks on it (embed-first: the host
    // owns the clock).
    let now = host_now();
    #[cfg(feature = "secant-overlay")]
    let (alive, root_motion) = if entry.secant_overlay().is_some() { advance_unseen_frame(entry) } else { (entry.window.fire_frame(), false) };
    #[cfg(not(feature = "secant-overlay"))]
    let alive = entry.window.fire_frame();
    let report = tick_underlay(entry, now);
    #[cfg(feature = "secant-overlay")]
    let report = report.join(tick_secant_overlay(entry, now)).join(SurfaceReport { next_vsync: root_motion, ..SurfaceReport::default() });
    (alive, report)
}

/// A GPUI clock moved a fact the Secant chrome shows. Its frames no longer
/// reach GPUI's invalidator (no GPUI draw clears the dirty flag it wakes
/// on), so the clock says so itself.
#[cfg(feature = "secant-overlay")]
pub(crate) fn wake_unseen_windows() {
    WINDOWS.with(|windows| {
        let Ok(windows) = windows.try_borrow() else {
            return;
        };
        for entry in windows.entries() {
            if entry.secant_overlay().is_some() {
                entry.window.frame_wake().request();
            }
        }
    });
}

/// A host frame with the Secant overlay live: the root's frame facts advance
/// and no GPUI frame is drawn. A tick that re-enters a live dispatch skips,
/// as `fire_frame` does; a panic poisons the window, as a draw's does.
/// Returns whether it is alive, and whether the root still has motion only
/// a next frame can move.
#[cfg(feature = "secant-overlay")]
fn advance_unseen_frame(entry: &WindowEntry) -> (bool, bool) {
    let gpui_window = entry.gpui_window;
    let mut motion = false;
    let alive = entry.window.run_unseen_frame(|| {
        motion = with_app(|cx| gpui_window.update(cx, |frame, window, cx| frame.advance_unseen(window, cx)).ok()).flatten().unwrap_or(false);
    });
    (alive, motion)
}

/// The Secant overlay's tick, after the root advanced this frame's facts
/// (the shared theme, the clocks, the zones' gate): attach once the wait is over, then
/// draw what the window's state and theme say the ported surfaces paint.
#[cfg(feature = "secant-overlay")]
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
    let facts = with_app(|cx| gpui_window.read(cx).map(|frame| frame.root_facts(cx)).ok()).flatten().unwrap_or_default();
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
#[cfg(feature = "secant-overlay")]
pub(crate) fn overlay_view_focused(entry: &WindowEntry, focused: bool) {
    if let Some(access) = entry.secant_access() {
        access.set_view_focused(focused);
        access.raise_events();
    }
}

/// After one input to the Secant overlay: run what it asked of the GPUI
/// root, and wake the clock if it changed what is shown or started
/// something timed (a tooltip's delay, a caret).
#[cfg(feature = "secant-overlay")]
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
#[cfg(feature = "secant-overlay")]
fn run_root_requests(entry: &WindowEntry, requests: Vec<secant_sidebar::RootRequest>) {
    if requests.is_empty() {
        return;
    }
    let gpui_window = entry.gpui_window;
    let wake = entry.window.frame_wake().clone();
    // One input's requests are one dispatch, as GPUI's listeners for one
    // event are: no frame can be drawn between them.
    update_app_later(move |cx| {
        gpui_window
            .update(cx, |frame, window, cx| {
                for request in requests {
                    frame.run_root_request(request, window, cx);
                }
            })
            .ok();
        wake.request();
    });
}

#[cfg_attr(not(feature = "secant-underlay"), allow(unused_variables))]
fn tick_underlay(entry: &WindowEntry, now: f64) -> SurfaceReport {
    #[cfg(feature = "secant-underlay")]
    {
        let secant = match entry.underlay.borrow().as_ref() {
            Some(Underlay::Secant(underlay)) => Some(underlay.clone()),
            _ => None,
        };
        if let Some(underlay) = secant {
            // A re-entrant tick (nested run loop) skips rather than
            // double-borrows; the facts are still dirty on the next one.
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
            return underlay.tick(facts, paint, now, entry.window.is_visible());
        }
    }
    // Clone the pieces out and release the cell: the underlay's draw must
    // not run under a borrow of the slot an attach/destroy would write.
    let parts = entry.underlay.borrow().as_ref().and_then(|u| match u {
        Underlay::Gpui(u) => Some((u.window.clone(), u.gpui_window, u.last_facts.clone())),
        #[cfg(feature = "secant-underlay")]
        Underlay::Secant(_) => None,
    });
    let Some((window, gpui_window, last_facts)) = parts else {
        return SurfaceReport::default();
    };
    let facts = {
        let state = entry.state.borrow();
        let theme = entry.theme_shared.borrow();
        UnderlayFacts::capture(&state, &theme)
    };
    let dirty = last_facts.borrow().as_ref() != Some(&facts);
    // A pending wake is the underlay's own GPUI demand: serve it, or it would
    // read as demand on every tick and keep the clock from ever sleeping.
    if !dirty && !window.present_pending() && !window.frame_wake().is_pending() {
        return SurfaceReport::default();
    }
    if window.is_poisoned() {
        return SurfaceReport::default();
    }
    if dirty {
        // Same shape as `prepare_window_frame`: a dispatch guard around the
        // app update, the facts committed only once the notify was accepted
        // (a contended tick retries on the next one).
        let gate = {
            let _guard = DispatchGuard::enter();
            FrameGate::from_probe(probe_window(gpui_window, true))
        };
        match gate {
            FrameGate::Skip => return SurfaceReport::default(),
            FrameGate::Dead => {
                window.poison("tick_underlay: underlay gpui window gone");
                return SurfaceReport::default();
            }
            FrameGate::Draw => *last_facts.borrow_mut() = Some(facts),
        }
    }
    window.fire_frame();
    SurfaceReport::default()
}

/// Host size/scale push, fanned out to both surfaces: the underlay's Metal
/// layer must track the window exactly or its frame fill tears at the edge.
pub fn set_window_size_and_scale(entry: &WindowEntry, width: f64, height: f64, scale_factor: f32) {
    entry.window.set_size_and_scale(width, height, scale_factor);
    #[cfg(feature = "secant-underlay")]
    {
        let secant = match entry.underlay.borrow().as_ref() {
            Some(Underlay::Secant(underlay)) => Some(underlay.clone()),
            _ => None,
        };
        if let Some(underlay) = secant {
            // Nothing the underlay runs calls back into the host, so the
            // borrow is free; if that ever broke, say so rather than show a
            // stale size.
            match underlay.try_borrow_mut() {
                Ok(mut underlay) => underlay.set_size_and_scale(width, height, scale_factor),
                Err(_) => log::error!("set_window_size_and_scale: the Secant underlay is busy; resize dropped"),
            }
        }
    }
    let underlay = entry.underlay.borrow().as_ref().and_then(Underlay::gpui_window);
    if let Some(underlay) = underlay {
        underlay.set_size_and_scale(width, height, scale_factor);
    }
    #[cfg(feature = "secant-overlay")]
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

/// Host light/dark appearance push, fanned out to both surfaces.
pub fn set_window_appearance(entry: &WindowEntry, dark: bool) {
    entry.window.set_appearance(dark);
    // The Secant underlay paints no appearance-dependent colour of its own:
    // its colours are the resolved theme's.
    let underlay = entry.underlay.borrow().as_ref().and_then(Underlay::gpui_window);
    if let Some(underlay) = underlay {
        underlay.set_appearance(dark);
    }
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
    // The Secant overlay's controls are the ones shown: they take it too.
    #[cfg(feature = "secant-overlay")]
    if let Some(overlay) = entry.secant_overlay() {
        secant_overlay::dispatch(&overlay, |overlay| overlay.root().set_chrome_keyboard(held));
        run_overlay_requests(entry, &overlay);
    }
    let handle = entry.gpui_window;
    update_app_later(move |cx| {
        handle
            .update(cx, |frame, window, cx| {
                frame.set_chrome_keyboard(held, window, cx)
            })
            .ok();
    });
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

    /// The claims the host was sent, in order.
    fn claims_sent() -> Vec<bool> {
        test_window::take_events()
            .iter()
            .filter_map(|json| {
                let event: serde_json::Value = serde_json::from_str(json).ok()?;
                (event["type"] == "keyboard_claim_changed").then(|| event["claimed"].as_bool())?
            })
            .collect()
    }

    /// RS-11 on the mounted chrome: Landing's field has the keys, then Cmd+L
    /// opens the palette, which takes focus and blurs Landing. The host must
    /// keep routing keys to GPUI the whole time and release them only when
    /// the palette closes.
    #[gpui::test]
    fn landing_then_cmd_l_never_releases_the_keys(cx: &mut gpui::TestAppContext) {
        let (cx, _state) = test_window::mount(cx, |state| state.empty_state = true);
        claims_sent();

        // Cmd+T on Landing focuses its inline field.
        test_window::with_frame(cx, |frame, window, cx| {
            frame.open_palette(PaletteMode::NewTab, window, cx)
        });
        test_window::with_frame(cx, |frame, _, cx| {
            assert!(frame.landing_input.read(cx).is_focused());
        });
        assert_eq!(claims_sent(), [true]);

        // Cmd+L.
        test_window::with_frame(cx, |frame, window, cx| {
            frame.open_palette(PaletteMode::Navigate, window, cx)
        });
        test_window::with_frame(cx, |frame, _, cx| {
            assert!(frame.palette.read(cx).is_open());
            assert!(!frame.landing_input.read(cx).is_focused());
        });
        assert_eq!(claims_sent(), Vec::<bool>::new());

        test_window::with_frame(cx, |frame, _, cx| frame.close_palette(cx));
        assert_eq!(claims_sent(), [false]);
    }
}

/// The surfaces that can own this window's keys, read once from the root's
/// children. Key routing ([`Self::owner`]) and the keyboard claim
/// are both projections of it, so a
/// surface that routes every key always claims the keyboard too.
#[derive(Clone, Copy, Debug, Default)]
struct KeySurfaces {
    tab_drag: bool,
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
    CancelTabDrag,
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
    fn read(frame: &BrowserFrame, cx: &App) -> Self {
        let (rename, icon_picker, peek) = {
            let state = frame.state.borrow();
            (
                state.rename().is_some(),
                state.icon_picker_target().is_some(),
                state.peek.is_some(),
            )
        };
        KeySurfaces {
            tab_drag: frame
                .drag_ui
                .borrow()
                .tab_drag
                .as_ref()
                .is_some_and(|drag| drag.active),
            space_draft: frame.space_draft.borrow().is_open(),
            profile_creation: frame.profile_creation.borrow().is_open(),
            rename,
            icon_picker,
            surface_cards: frame.surface_keyboard_claimed(),
            history: frame.history_panel.read(cx).is_open(),
            downloads: frame.sidebar.read(cx).downloads_panel_open(),
            palette: frame.palette.read(cx).is_open(),
            peek,
            landing_focused: frame.landing_input.read(cx).is_focused(),
        }
    }

    /// The precedence is the stacking order. Escape cancels a live tab
    /// drag first, then discards a space draft or the profile sheet
    /// as one lifecycle. Rename, the icon picker, the surface cards,
    /// history, the downloads library and the palette each own every key
    /// while open, in that order. A Peek's Escape / Cmd-W / Cmd-O sit below
    /// all of them: an attached Peek must not swallow the Escape that
    /// cancels a rename or closes the palette.
    fn owner(&self, key: &str, platform: bool) -> KeyOwner {
        let escape = key == "escape";
        if escape && self.tab_drag {
            KeyOwner::CancelTabDrag
        } else if escape && self.space_draft {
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
            tab_drag: true,
            space_draft: true,
            profile_creation: true,
            rename: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(surfaces, "escape"), KeyOwner::CancelTabDrag);
        let surfaces = KeySurfaces {
            tab_drag: false,
            ..surfaces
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
fn probe_window<V: Render>(window: WindowHandle<V>, notify: bool) -> Option<bool> {
    GPUI_APP.with(|slot| {
        let slot = slot.borrow();
        let (app, _) = slot.as_ref()?;
        app.try_update(|cx| {
            window
                .update(cx, |_, _, cx: &mut Context<V>| {
                    if notify {
                        cx.notify();
                    }
                })
                .is_ok()
        })
        .ok()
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
/// A pending repaint is cleared only after `cx.notify()` was accepted, so
/// contention cannot lose the dirty edge.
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
        FrameGate::from_probe(probe_window(
            entry.gpui_window,
            pending_repaint.is_pending(),
        ))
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
    /// The root entity: every child view, sharing the window's state, the
    /// theme cell and a bridge clone, never the root's own handle
    /// (root->child updates only).
    fn new(
        state: Rc<RefCell<WindowState>>,
        theme_shared: Rc<RefCell<Theme>>,
        initial_theme: Theme,
        focus_handle: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge = HostBridge {
            state: state.clone(),
        };
        let overlay_glass = Rc::new(RefCell::new(overlay_glass::OverlayGlassUi::default()));
        // BrowserFrame owns the ephemeral create-space command
        // controller. Children receive only a shared view/edit
        // reference; it never enters WindowState/BROWSER.
        let space_draft = Rc::new(RefCell::new(space_ftux::SpaceDraftController::default()));
        let profile_creation = Rc::new(RefCell::new(
            space_ftux::ProfileCreationController::default(),
        ));
        // Child entities get the shared window state, the
        // shared theme cell, and a bridge clone — never the
        // root entity handle (root→child updates only).
        let theme_picker = cx.new(|_| {
            theme_picker::ThemePickerView::new(
                state.clone(),
                theme_shared.clone(),
                bridge.clone(),
                overlay_glass.clone(),
                space_draft.clone(),
            )
        });
        let history_panel = cx.new(|cx| {
            history::HistoryPanelView::new(
                state.clone(),
                theme_shared.clone(),
                bridge.clone(),
                overlay_glass.clone(),
                window,
                cx,
            )
        });
        // The command palette owns the production text input
        // (and its InputEvent subscription) plus the palette's
        // mode/query/selection state and bloom clock.
        let palette = cx.new(|cx| {
            palette::PaletteView::new(
                state.clone(),
                theme_shared.clone(),
                bridge.clone(),
                overlay_glass.clone(),
                window,
                cx,
            )
        });
        // Landing is a real page, so its production new-tab
        // input is a separate child entity from the modal
        // palette. It shares only the host event contract.
        let landing_input = cx.new(|cx| {
            landing::LandingInputView::new(
                theme_shared.clone(),
                bridge.clone(),
                overlay_glass.clone(),
                focus_handle.clone(),
                window,
                cx,
            )
        });
        // Space identity search uses the same production input
        // component as the command palette: native caret,
        // selection, clipboard, cursor movement, and IME.
        let icon_picker_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search 1,500+ icons…"));
        let space_name_input = cx.new(|cx| InputState::new(window, cx).placeholder(space_ftux::DRAFT_NAME_PLACEHOLDER));
        let profile_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Profile name…"));
        // The window-drag dead-zone probe cell (frame/
        // drag_regions.rs): the top bar writes its cluster
        // bounds, the sidebar its first-content top, the
        // root the toggle-button bounds + per-frame flags;
        // the root's last paint probe assembles and pushes.
        let drag_regions: Rc<RefCell<drag_regions::DragRegionUi>> =
            Rc::new(RefCell::new(drag_regions::DragRegionUi::default()));
        // The top bar owns the loading-pill clock and renders
        // the gutter + URL strip; the root keeps only the
        // positioned wrapper.
        let top_bar = cx.new(|_| {
            top_bar::TopBar::new(
                state.clone(),
                space_draft.clone(),
                theme_shared.clone(),
                bridge.clone(),
                drag_regions.clone(),
                overlay_glass.clone(),
                top_bar::TopBarSource::Window,
            )
        });
        // Its probe cell is NOT the window bar's. Both bars
        // write the same probe slots, so sharing one cell let
        // whichever painted last clobber the other: the Peek
        // bar's strip/cluster bounds published WINDOW-drag
        // zones over Peek chrome and stripped the window
        // bar's own exclusions. The assembler reads only
        // `drag_regions`; this cell is a write-only sink that
        // exists so the shared component keeps its probes.
        let peek_drag_regions: Rc<RefCell<drag_regions::DragRegionUi>> =
            Rc::new(RefCell::new(drag_regions::DragRegionUi::default()));
        let peek_bar = cx.new(|_| {
            top_bar::TopBar::new(
                state.clone(),
                space_draft.clone(),
                theme_shared.clone(),
                bridge.clone(),
                peek_drag_regions,
                overlay_glass.clone(),
                top_bar::TopBarSource::Peek,
            )
        });
        // The sidebar (E5a): rail + tab strip + sections +
        // library + account.
        // The tab-drag machine's shared cell (E5b): the root
        // owns the state machine (drag.rs) and the always-on
        // window-level listeners; the sidebar's drop-zone
        // probes and insert-line rendering share the cell.
        let drag_ui: Rc<RefCell<DragUi>> = Rc::new(RefCell::new(DragUi::default()));
        // The continuous space-swipe cell (T3/T4): the root
        // owns the gesture machine (frame/swipe.rs); the
        // sidebar view holds a clone to render the live
        // two-column sheet. Created before the sidebar entity
        // so both ends share one cell.
        let swipe_ui: swipe::SwipeUi = Rc::new(RefCell::new(None));
        let sidebar = cx.new(|cx| {
            SidebarView::new(
                state.clone(),
                theme_shared.clone(),
                bridge.clone(),
                drag_ui.clone(),
                swipe_ui.clone(),
                drag_regions.clone(),
                space_draft.clone(),
                space_name_input.clone(),
                overlay_glass.clone(),
                window,
                cx,
            )
        });
        // Library · Spaces: the full-window overview, a root-level layer.
        // It shares the owned-surface claim cell to claim the page it covers.
        let surfaces_ui = Rc::new(RefCell::new(surfaces::SurfacesUi::default()));
        let spaces_overview = cx.new(|_| {
            library_overview::SpacesOverview::new(
                state.clone(),
                theme_shared.clone(),
                surfaces_ui.clone(),
            )
        });
        let mut frame = BrowserFrame {
            state,
            drag_ui,
            drag_regions,
            overlay_glass,
            surfaces_ui,
            spaces_overview,
            bridge,
            focus_handle,
            chrome_keyboard: false,
            theme: initial_theme,
            theme_shared,
            theme_picker,
            history_panel,
            palette,
            landing_input,
            icon_picker_input,
            space_name_input,
            profile_name_input,
            top_bar,
            peek_bar,
            sidebar,
            space_draft,
            profile_creation,
            rebind_notice: None,
            _subscriptions: Vec::new(),
            slide_clock: AnimClock::new(),
            sidebar_clock: AnimClock::new(),
            theme_travel: None,
            keyboard_claim: KeyboardClaim::default(),
            // The swipe cell, shared with the sidebar view
            // above (root = machine, view = sheet rendering).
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
            peek_origin_image: None,
            peek_first_frame_logged: 0,
            last_presentation: None,
            #[cfg(feature = "secant-overlay")]
            peek_frame: None,
            #[cfg(all(test, feature = "secant-overlay"))]
            render_nothing: false,
            prev_empty_state: false,
            ghost_morph: None,
            prev_as_tile: false,
            landing_patience: None,
            site_menu: menus::SiteMenu::new(),
            icon_picker_presence: anim::Presence::default(),
            icon_picker_shown: None,
            #[cfg(feature = "secant-overlay")]
            icon_picker_reset: 0,
            #[cfg(feature = "secant-overlay")]
            icon_picker_cells: RefCell::new(None),
            extension_pending_id: None,
            extension_popup: None,
            extension_popup_right: None,
            extension_popup_placed: Default::default(),
        };
        frame._subscriptions = frame.subscribe_to_children(window, cx);
        // A control can leave the tree while it holds the keyboard (Back at
        // the start of history, a closed tab's row). As the DOM hands focus to
        // the body, the root takes it: Escape and Tab still reach the chrome,
        // and Tab resumes at the first stop.
        frame
            ._subscriptions
            .push(cx.on_focus_lost(window, |this, window, cx| {
                if this.chrome_keyboard {
                    log::info!("chrome focus lost under the keyboard; the root takes it");
                    window.focus(&this.focus_handle, cx);
                }
            }));
        frame
    }

    /// A child notify alone does not dirty the root: every child event the
    /// root paints or routes arrives here.
    fn subscribe_to_children(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Subscription> {
        vec![
            // Live picker edits mutate the active space's theme
            // directly; the frame re-resolves its chrome tokens on
            // render, so it must repaint on the picker's Edited
            // events (a child notify alone doesn't dirty the root).
            cx.subscribe(
                &self.theme_picker,
                |_this, _picker, _event: &theme_picker::ThemePickerEvent, cx| cx.notify(),
            ),
            cx.subscribe(
                &self.history_panel,
                |_this, _panel, _event: &history::HistoryPanelEvent, cx| cx.notify(),
            ),
            cx.subscribe_in(&self.spaces_overview, window, Self::on_overview_event),
            cx.subscribe_in(&self.palette, window, Self::on_palette_event),
            // Landing's launcher/result projection follows
            // the child-owned input query.
            cx.subscribe(
                &self.landing_input,
                |_this, _input, _event: &landing::LandingInputEvent, cx| cx.notify(),
            ),
            cx.subscribe(&self.icon_picker_input, Self::on_icon_picker_input),
            cx.subscribe(&self.space_name_input, Self::on_space_name_input),
            cx.subscribe(&self.profile_name_input, Self::on_profile_name_input),
            // Window-aware: opening the palette moves focus into its input.
            cx.subscribe_in(&self.top_bar, window, Self::on_top_bar_event),
            cx.subscribe_in(&self.sidebar, window, Self::on_sidebar_event),
        ]
    }

    fn on_palette_event(
        &mut self,
        _palette: &Entity<palette::PaletteView>,
        event: &palette::PaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // The palette, the menu bar and the keyboard share one executor.
            palette::PaletteEvent::RunCommand(command) => self.run_command(*command, window, cx),
            palette::PaletteEvent::SwitchToTab { space, target } => {
                self.request_space_switch(*space, Some(cx));
                self.emit(HostEvent::TabSelected {
                    target: target.clone(),
                });
            }
            // The root paints the New Tab button's active
            // state — a child notify alone doesn't dirty it.
            palette::PaletteEvent::Changed => cx.notify(),
            palette::PaletteEvent::Closed => cx.notify(),
        }
    }

    fn on_top_bar_event(
        &mut self,
        _bar: &Entity<top_bar::TopBar>,
        event: &top_bar::TopBarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            top_bar::TopBarEvent::OpenPalette => {
                self.open_palette(PaletteMode::Navigate, window, cx)
            }
            // The site-menu overlay stays root-owned
            // (menus.rs); flip it here and mirror the new
            // state back so the button renders held.
            top_bar::TopBarEvent::ToggleSiteMenu => self.toggle_site_menu_held(cx),
            // The collapsed strip's inline expand button:
            // same animated path as the chrome button.
            top_bar::TopBarEvent::ToggleSidebar => self.toggle_sidebar_animated(cx),
            top_bar::TopBarEvent::RunExtensionAction { id, right } => {
                self.run_extension_action(id.clone(), Some(*right), cx)
            }
        }
    }

    /// The Spaces overview picked a destination, dropped a tab or asked for
    /// a new space.
    fn on_overview_event(
        &mut self,
        _overview: &Entity<library_overview::SpacesOverview>,
        event: &library_overview::OverviewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_overview_event(event, window, cx);
    }

    /// The one gateway for what the overview asks, from either chrome.
    fn run_overview_event(
        &mut self,
        event: &library_overview::OverviewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use library_overview::{OverviewEvent, OverviewItem};
        match event {
            OverviewEvent::Go { space, item } => {
                // The switch is the ordinary one (its slide and theme flow
                // untouched); the coordinator serializes the selection after
                // it, so the row opens in the space it belongs to.
                if self.state.borrow().active_space_id != Some(*space) {
                    self.request_space_switch(*space, Some(cx));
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
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.close_downloads_panel(cx));
            }
            OverviewEvent::MoveTab { target, space } => {
                self.emit(HostEvent::TabMovedToSpace {
                    target: target.clone(),
                    space_id: space.to_string(),
                });
            }
            OverviewEvent::NewSpace => self.open_space_draft(window, cx),
        }
        cx.notify();
    }

    fn on_sidebar_event(
        &mut self,
        _sidebar: &Entity<SidebarView>,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SidebarEvent::OpenPalette(mode) => self.open_palette(*mode, window, cx),
            // The library displaces the history panel (a
            // sibling entity) — the root delegate closes
            // it first, then opens the library in the view.
            SidebarEvent::OpenLibrary(section) => self.open_library(*section, window, cx),
            // Root-owned menus close BEFORE the host event
            // is queued — same relative order as when the
            // row lived on the root.
            SidebarEvent::TabContextRequested { target } => {
                self.close_transient_ui(cx);
                self.emit(HostEvent::TabContextRequested {
                    target: target.clone(),
                });
            }
            // The tab-drag state machine is root-owned
            // (drag.rs, over the shared DragUi cell);
            // rows hand the payload up.
            SidebarEvent::BeginTabDrag {
                identity,
                title,
                favicon_png,
                source,
                position,
            } => {
                self.begin_tab_drag(
                    identity.clone(),
                    title,
                    favicon_png.clone(),
                    *source,
                    *position,
                );
                cx.notify();
            }
            SidebarEvent::FocusRoot => window.focus(&self.focus_handle, cx),
            SidebarEvent::OpenSpaceDraft => self.open_space_draft(window, cx),
            SidebarEvent::CancelSpaceDraft => {
                self.discard_space_draft(cx);
            }
            SidebarEvent::SubmitSpaceDraft => self.submit_space_draft(cx),
            SidebarEvent::OpenDraftIconPicker => {
                self.open_icon_picker(crate::state::IconPickerTarget::Draft, window, cx)
            }
            SidebarEvent::OpenDraftThemePicker => self.open_theme_picker_for_draft(cx),
            SidebarEvent::OpenNewProfile => {
                let draft_generation = self.space_draft.borrow().generation();
                if let Some(draft_generation) = draft_generation {
                    self.open_profile_creation(
                        space_ftux::ProfileCreationTarget::Draft { draft_generation },
                        window,
                        cx,
                    );
                }
            }
            SidebarEvent::RequestSpaceSwitch { space_id } => {
                self.request_space_switch(*space_id, Some(cx))
            }
        }
    }

    fn on_profile_name_input(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                self.submit_profile_creation(cx);
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn on_space_name_input(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let value = input.read(cx).value().to_string();
                self.space_draft
                    .borrow_mut()
                    .edit(|draft| draft.name = value);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                self.submit_space_draft(cx);
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn on_icon_picker_input(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let value = input.read(cx).value().to_string();
                self.state.borrow_mut().icon_picker_query = value;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(value) = self.first_filtered_space_icon() {
                    self.choose_icon(&value, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => {}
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
            let app = Application::with_platform(platform.clone())
                .with_assets(crate::icons::IconAssets)
                .run_embedded(init_chrome_app);
            *app_slot = Some((app, platform));
        }
        let (app, platform) = app_slot.as_ref().expect("initialized above");

        platform.set_next_parent_view(
            parent_view,
            scale_factor,
            crate::embedded_window::Surface::Chrome,
        );

        let state_for_view = state.clone();
        let opened = app.try_update(|cx: &mut App| {
            cx.open_window(embedded_window_options(width, height), move |window, cx| {
                BrowserFrame::build(state_for_view, theme_shared, initial_theme, window, cx)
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
            #[cfg(feature = "secant-overlay")]
            secant_overlay: Rc::new(RefCell::new(secant_overlay::requested().then_some(SecantOverlaySlot::Waiting {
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
    #[cfg(feature = "secant-overlay")]
    if let Some(SecantOverlaySlot::Live(overlay, access)) = entry.secant_overlay.borrow_mut().take() {
        // Gives the view its own class back while it is alive.
        drop(access);
        match Rc::try_unwrap(overlay) {
            Ok(overlay) => overlay.into_inner().detach(),
            Err(_) => log::error!("destroy_window: the Secant overlay is still borrowed; its layer stays"),
        }
    }
    // The underlay dies with its window: take it out of the shared slot
    // (clones of the entry see `None` from here on), silence its callbacks,
    // and remove both gpui windows under one app update.
    let underlay = match entry.underlay.borrow_mut().take() {
        Some(Underlay::Gpui(underlay)) => Some(underlay),
        #[cfg(feature = "secant-underlay")]
        Some(Underlay::Secant(underlay)) => {
            // No GPUI window to remove: drop the surface and take its layer
            // off the host view while the view is still alive.
            match Rc::try_unwrap(underlay) {
                Ok(underlay) => underlay.into_inner().detach(),
                Err(_) => log::error!("destroy_window: the Secant underlay is still borrowed; its layer stays"),
            }
            None
        }
        None => None,
    };
    if let Some(underlay) = &underlay {
        underlay.window.clear_callbacks();
    }

    // Removal needs the app; when the host destroys a window from inside a
    // GPUI dispatch or GPUI's own work, it queues instead of being dropped
    // (a dropped removal leaked the gpui window and its renderer).
    let target = entry.gpui_window;
    update_app_later(move |cx| {
        target
            .update(cx, |_, window, _| window.remove_window())
            .ok();
        if let Some(underlay) = underlay {
            underlay
                .gpui_window
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        }
    });
}

impl BrowserFrame {
    /// The host's keyboard focus moved onto (`held`) or off the chrome (its
    /// pane cycling, a click on the page, a window coming back to the
    /// front). Entering keeps a control that already has focus, so the
    /// keyboard resumes where it left; otherwise it starts on the first tab
    /// stop. Leaving takes focus off a chrome control, so no focus ring stays
    /// where the keys no longer go; any other focus (the palette's field, a
    /// card's) is not the chrome's to drop.
    pub(crate) fn set_chrome_keyboard(
        &mut self,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.chrome_keyboard != held {
            self.chrome_keyboard = held;
            cx.notify();
        }
        let on_control = window
            .context_stack()
            .iter()
            .any(|context| context.contains(components::CHROME_CONTROL));
        log::info!("chrome keyboard: held={held} on_control={on_control}");
        if held && !on_control {
            window.blur(cx);
            window.focus_next(cx);
        } else if !held && on_control {
            window.focus(&self.focus_handle, cx);
        }
    }

    /// The root's handlers for keyboard focus moving between chrome controls
    /// and back to the page (the bindings are [`bind_chrome_focus_keys`]).
    fn chrome_focus_actions(
        &self,
        root: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use crate::components::{FocusNextControl, FocusPreviousControl, ReleaseChromeFocus};
        root.when(self.chrome_keyboard, |root| {
            root.key_context(components::CHROME_KEYBOARD)
        })
        .on_action(|_: &FocusNextControl, window, cx| window.focus_next(cx))
        .on_action(|_: &FocusPreviousControl, window, cx| window.focus_prev(cx))
        .on_action(cx.listener(|this, _: &ReleaseChromeFocus, window, cx| {
            log::info!("chrome focus released");
            window.focus(&this.focus_handle, cx);
            this.bridge.emit(HostEvent::ChromeFocusReleased);
        }))
    }

    /// Build the root view and its child entities. `create_window` calls this
    /// inside `open_window`; tests mount the real chrome with it in a GPUI
    /// test window.
    pub(crate) fn build(
        state: Rc<RefCell<WindowState>>,
        theme_shared: Rc<RefCell<Theme>>,
        initial_theme: Theme,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<BrowserFrame> {
        let focus_handle = cx.focus_handle();
        cx.new(|cx| BrowserFrame::new(state, theme_shared, initial_theme, focus_handle, window, cx))
    }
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

/// The root GPUI view for one window's browser chrome.
pub struct BrowserFrame {
    state: Rc<RefCell<WindowState>>,
    /// The tab-drag machine's shared state (E5b, [`DragUi`]): this root owns
    /// the state machine (drag.rs), the always-registered window-level
    /// move/up listeners, and the ghost; the sidebar view holds a clone for
    /// its drop-zone canvas probes and insert-line/zone-hover rendering.
    drag_ui: Rc<RefCell<DragUi>>,
    /// The window-drag dead-zone probe cell (frame/drag_regions.rs): probes
    /// on the top bar, the sidebar, and this root record real chrome bounds
    /// each paint; the root render writes the enable/geometry flags; the
    /// frame's LAST paint probe assembles the zones and pushes them to the
    /// host on change (`HostEvent::WindowDragZones`). The host NSView claims
    /// the rects in hitTest and starts the native window drag on mouse-down.
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// Paint-probed geometry of the frontmost supported floating surface.
    /// The root's last child emits the native backdrop event only on change.
    overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
    /// Owned-surface presentation (frame/surfaces.rs): activation-guard
    /// clocks, expanded quiet cards, and the card rects claimed from the host.
    surfaces_ui: Rc<RefCell<surfaces::SurfacesUi>>,
    /// Cloneable chrome→host event pipe; [`BrowserFrame::emit`] delegates
    /// here, and child entities split out of this view get their own clone.
    bridge: HostBridge,
    focus_handle: FocusHandle,
    /// The host's keyboard focus is on the chrome's stop
    /// ([`BrowserFrame::set_chrome_keyboard`]). While it is, Tab and Escape
    /// are the chrome's wherever GPUI focus sits, including nowhere: the
    /// focused control can go away under the keyboard (Back at the start of
    /// history).
    chrome_keyboard: bool,
    /// Resolved design tokens for this window's chrome. Currently
    /// [`Theme::default_dark`]; per-space `SpaceTheme` plumbing over FFI will
    /// later re-resolve this on space switches. Cheap to clone per render.
    theme: Theme,
    /// The same resolved tokens, behind a shared cell so child entities split
    /// out of this view read the identical per-frame theme. Written once at
    /// the top of `render`, right after `self.theme` is resolved.
    theme_shared: Rc<RefCell<Theme>>,
    /// The space theme picker, a child entity (E1 of the view decomposition):
    /// owns its open/drag/selection state and renders itself (Empty while
    /// closed). The native space menu opens it through the frame, which re-renders
    /// on its `Edited` events via `_subscriptions`.
    theme_picker: Entity<theme_picker::ThemePickerView>,
    /// The History browse panel, a child entity (E2 of the view
    /// decomposition): owns its open/search/selection state and its own
    /// open-bloom clock, and renders itself (Empty while closed). The frame
    /// delegates `open_history_panel` / key handling to it and re-renders on
    /// its `Closed` events via `_subscriptions`.
    history_panel: Entity<history::HistoryPanelView>,
    /// Library · Spaces, the full-window overview (frame/library_overview.rs):
    /// a child entity mounted over the page, under the surface cards. It
    /// follows `WindowState::library` itself; the frame routes the Library's
    /// keys to it while Spaces shows and acts on its events.
    spaces_overview: Entity<library_overview::SpacesOverview>,
    /// The command palette, a child entity (E3 of the view decomposition):
    /// owns its mode/query/selection state, the production text input, and
    /// its own bloom clock, and renders itself (Empty while closed). The
    /// frame delegates `open_palette`/`close_palette`/key handling to it,
    /// repaints on its `Closed`/`Changed` events, and executes its
    /// cross-region `RunCommand` events via `_subscriptions`.
    palette: Entity<palette::PaletteView>,
    /// Landing's inline new-tab field. It is page content, not a palette
    /// mode, so focusing it never participates in `zones_enabled`.
    landing_input: Entity<landing::LandingInputView>,
    /// Production search input for the root-owned space identity picker.
    /// Query text is mirrored into `WindowState` by its subscription so the
    /// existing filter/render code never borrows the input entity at render.
    icon_picker_input: Entity<InputState>,
    /// Production name field for the BrowserFrame-owned create-space draft.
    space_name_input: Entity<InputState>,
    /// Name-only input for the one profile-creation sheet.
    profile_name_input: Entity<InputState>,
    /// The top bar (gutter + URL strip), a child entity (E4 of the view
    /// decomposition): owns the loading-pill clock and a display mirror of
    /// the site menu's held state, and renders the nav cluster / stealth URL
    /// / zoom chip / site-menu button. The root keeps the
    /// positioned wrapper, routes its `OpenPalette` event to the palette
    /// sibling, and toggles the root-owned site-menu overlay on
    /// `ToggleSiteMenu` via `_subscriptions`.
    top_bar: Entity<top_bar::TopBar>,
    /// The same bar component, projecting the attached Peek's own page. Built
    /// once and rendered only while a Peek is attached.
    peek_bar: Entity<top_bar::TopBar>,
    /// The sidebar (rail + tab strip + sections + library + account), a child
    /// entity (E5a of the view decomposition): owns the row-animation state,
    /// section collapse flags, Downloads panel search state, the downloads
    /// hover sheet, the account popover latch, and its own caret-blink clock.
    /// The root keeps the positioned wrapper (width math, the swipe
    /// listener), the resize machine, and the tab-drag machine (drag.rs) —
    /// rows reach the latter through `SidebarEvent::BeginTabDrag` via
    /// `_subscriptions`.
    sidebar: Entity<SidebarView>,
    /// Ephemeral command-construction state; never a host projection.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Per-window profile creation sheet state. Chromium creation authority
    /// remains host-side; this holds only the submitted command generation.
    profile_creation: Rc<RefCell<space_ftux::ProfileCreationController>>,
    /// Dismissible, non-modal receipt for a committed profile rebind whose
    /// affected viewports degraded to Landing.
    rebind_notice: Option<String>,
    /// Child-entity event subscriptions (`cx.subscribe`), kept alive for the
    /// view's lifetime. Empty until the entity split populates it.
    _subscriptions: Vec<gpui::Subscription>,
    /// Drives ~60Hz notifies while the space-switch slide animation runs; the
    /// slide's own clock lives in `WindowState::space_slide`.
    slide_clock: AnimClock,
    /// Drives the sidebar width/content reflow ease used by both Cmd+S and the
    /// top-left chrome button.
    sidebar_clock: AnimClock,
    /// Space-switch color travel: the theme displayed *before* the
    /// current slide began, keyed by the slide's start Instant so the from-
    /// theme is captured exactly once when a new slide arms. Rides `slide_clock`.
    theme_travel: Option<(std::time::Instant, Theme)>,
    /// The keyboard claim last sent to the host.
    keyboard_claim: KeyboardClaim,
    /// The continuous space-swipe gesture (T3, frame/swipe.rs): the root owns
    /// the state machine (the sidebar wrapper's scroll listener, release
    /// physics, commit flow, theme morph); the sidebar view holds a clone of
    /// this cell to render the live neighbor-column sheet (T4). `None` = idle.
    swipe_ui: swipe::SwipeUi,
    /// Drives the swipe's release spring (settle ticks) and the mouse-wheel
    /// silence release — see [`BrowserFrame::swipe_tick`].
    swipe_clock: AnimClock,
    /// Last scroll-wheel event seen by the sidebar listener (ignored events
    /// included): the mouse-wheel fallback's quiet tracker — wheels emit no
    /// Started/Ended, so a gesture begins on the first strong-horizontal
    /// move after >350ms of scroll silence (frame/swipe.rs).
    swipe_scroll_last: Option<std::time::Instant>,
    // Fingers-down arm: TouchPhase::Started only ARMS a swipe; the first
    // strong-horizontal Moved begins it. MayBegin (folded into the Began kind)
    // fires on every finger REST, and a gesture born there with no movement
    // would thrash the drag-zone gate.
    swipe_armed: Option<std::time::Instant>,
    /// Empty-state "Landing" arrival: stamped on the
    /// empty_state false→true edge; drives the frost/greeting/tile-stagger
    /// arrival. Stopped when it completes so a bounce back replays it.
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
    /// A GPUI-initiated Peek close in flight: the card melts back into its link over [`Self::PEEK_CLOSE_MS`]
    /// WITH its page (the host keeps the page attached because the dismiss
    /// event is held here until the melt ends), then the stored event is
    /// emitted once and the host retires the record. Cleared when the
    /// snapshot goes away or changes generation.
    peek_close: Option<PeekClose>,
    /// The Peek's growth out of the link that opened it. Keyed by generation
    /// so a second Peek replaces the first's animation instead of inheriting
    /// its finished clock and appearing fully grown. The growth runs at most
    /// once per generation: a park stops (and un-stamps) the clock, and an
    /// unstamped clock reads progress 1.0, so a reattach under the SAME
    /// generation renders settled by rule (render's else-branch below).
    peek_open_clock: AnimClock,
    peek_open_generation: u64,
    /// Decoded link snapshot for the current Peek's first frame, keyed by the
    /// PNG bytes it was built from, so the growth does not re-decode a PNG
    /// every tick.
    peek_origin_image: Option<PeekOriginImage>,
    /// Generation whose first painted card frame has been logged.
    peek_first_frame_logged: u64,
    /// The last Peek presentation DELIVERED to the host
    /// ([`WindowState::report_peek_presentation`]) — the
    /// change detector for the per-tick report. Presentation state, so it
    /// lives here, not in the FFI-shared `WindowState` (ffi-and-state).
    /// `None` until the first delivery, and only ever written on delivery, so
    /// a callback installed late still receives the current facts on the
    /// next render.
    last_presentation: Option<crate::state::PeekPresentationReport>,
    /// This frame's Peek motion, for the chrome that paints the card.
    #[cfg(feature = "secant-overlay")]
    peek_frame: Option<PeekMotion>,
    /// The gate's Secant driver: this root renders nothing at all.
    #[cfg(all(test, feature = "secant-overlay"))]
    render_nothing: bool,
    /// Tracks the previous frame's empty_state to detect the arrival edge.
    prev_empty_state: bool,
    /// Favorite drag morph: the flip Instant + target form (true = tile)
    /// when the drag ghost crosses into/out of the favorites zone. The drag's
    /// own per-frame notifies drive it — no task.
    ghost_morph: Option<(std::time::Instant, bool)>,
    /// The ghost's tile-ness last frame, to detect the favorites-zone flip.
    prev_as_tile: bool,
    /// Ends a dropped reorder's hold if the host never applies it
    /// ([`drag::LANDING_PATIENCE`]).
    landing_patience: Option<gpui::Task<()>>,
    /// The site menu behind the top bar's sliders button (menus.rs).
    site_menu: menus::SiteMenu,
    /// The icon picker's entry and exit, and the target it shows (kept
    /// through the exit, after WindowState's target is gone).
    icon_picker_presence: anim::Presence,
    icon_picker_shown: Option<crate::state::IconPickerTarget>,
    /// Counts each time the picker's search starts over.
    #[cfg(feature = "secant-overlay")]
    icon_picker_reset: u64,
    /// The Secant grid's results, for this tab, query and group.
    #[cfg(feature = "secant-overlay")]
    icon_picker_cells: RefCell<Option<(crate::state::IconPickerTab, String, u8, Rc<[spaces::IconCell]>)>>,
    /// Extension whose popup is still loading. Keeping the source menu
    /// visible during this phase preserves a stable visual anchor.
    extension_pending_id: Option<String>,
    /// The open extension popup's page size (host fact; extension_popup.rs),
    /// the right edge of the top-bar button it was opened from (None: the
    /// site menu's slot), and the page rect last reported to the host.
    extension_popup: Option<gpui::Size<gpui::Pixels>>,
    extension_popup_right: Option<gpui::Pixels>,
    extension_popup_placed: extension_popup::PopupPlaced,
}

impl BrowserFrame {
    /// The one way chrome talks to the host: typed event in, JSON on the
    /// wire, delivery deferred to dispatch exit. Delegates to [`HostBridge`].
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        self.bridge.emit(event);
    }

    /// One thing the Secant chrome asked of this root: the same paths the
    /// GPUI chrome's events take ([`Self::on_top_bar_event`]).
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn run_root_request(&mut self, request: secant_sidebar::RootRequest, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            secant_sidebar::RootRequest::Command(command) => self.run_command(command, window, cx),
            secant_sidebar::RootRequest::SwitchSpace(space) => self.request_space_switch(space, Some(cx)),
            secant_sidebar::RootRequest::OpenPalette => self.open_palette(PaletteMode::Navigate, window, cx),
            secant_sidebar::RootRequest::ToggleSiteMenu => self.toggle_site_menu_held(cx),
            secant_sidebar::RootRequest::PaletteInput(value) => self.palette.update(cx, |palette, cx| palette.input_from_chrome(value, cx)),
            secant_sidebar::RootRequest::PaletteArm(arm) => self.palette.update(cx, |palette, cx| palette.arm_from_chrome(arm, cx)),
            secant_sidebar::RootRequest::PaletteSubmit => self.palette.update(cx, |palette, cx| palette.submit_from_chrome(cx)),
            secant_sidebar::RootRequest::PaletteActivate(arm) => self.palette.update(cx, |palette, cx| palette.activate_from_chrome(arm, cx)),
            secant_sidebar::RootRequest::ClosePalette => self.close_palette(cx),
            secant_sidebar::RootRequest::RunExtensionAction { id, right } => self.run_extension_action(id, Some(px(right)), cx),
            secant_sidebar::RootRequest::AnswerSurface { id, action, choices } => self.answer_surface(id, action, choices, window),
            secant_sidebar::RootRequest::ExpandSurface(id) => {
                self.surfaces_ui.borrow_mut().expand_from_chrome(id);
                cx.notify();
            }
            secant_sidebar::RootRequest::ToggleSurfaceOption { id, key, multiple } => {
                self.surfaces_ui.borrow_mut().toggle_from_chrome(id, key, multiple);
                cx.notify();
            }
            secant_sidebar::RootRequest::SignIn { id, credentials } => {
                self.sign_in_from_chrome(id, credentials, window);
            }
            secant_sidebar::RootRequest::Find { id, action, query } => {
                self.find_from_chrome(id, action, query, window);
            }
            secant_sidebar::RootRequest::AnswerFeedback { alert, answer, answers } => {
                self.settle_feedback(alert, answer, answers, window, cx);
            }
            secant_sidebar::RootRequest::SiteMenu(press) => self.site_menu_from_chrome(press, window, cx),
            secant_sidebar::RootRequest::CardFieldFocused(focused) => {
                self.card_field_focused_in_chrome(focused, cx);
            }
            secant_sidebar::RootRequest::LandingFocused(focused) => self.landing_focused_in_chrome(focused, cx),
            secant_sidebar::RootRequest::ClosePeek { peek, promote } => self.begin_peek_close(&peek, promote, cx),
            secant_sidebar::RootRequest::PeekKey { key, platform } => {
                if let KeyOwner::ClosePeek { promote } = KeySurfaces::read(self, cx).owner(key, platform) {
                    let peek = self.state.borrow().peek.clone();
                    if let Some(peek) = peek {
                        self.begin_peek_close(&peek, promote, cx);
                    }
                }
            }
            secant_sidebar::RootRequest::CopyPeekUrl => self.peek_bar.update(cx, |bar, cx| bar.copy_url(cx)),
            secant_sidebar::RootRequest::SwipeScroll { dx, dy, phase, momentum } => self.apply_swipe_scroll(dx, dy, phase, momentum, cx),
            secant_sidebar::RootRequest::LandingSubmit(input) => self.landing_submit_from_chrome(input, window, cx),
            secant_sidebar::RootRequest::Draft(press) => self.space_draft_from_chrome(press, window, cx),
            secant_sidebar::RootRequest::OpenLibrary(section) => self.open_library(section, window, cx),
            secant_sidebar::RootRequest::Library(press) => self.sidebar.update(cx, |sidebar, cx| sidebar.library_from_chrome(press, window, cx)),
            secant_sidebar::RootRequest::History(press) => self.history_panel.update(cx, |panel, cx| panel.history_from_chrome(press, cx)),
            secant_sidebar::RootRequest::CloseTransientUi => self.close_transient_ui(cx),
            secant_sidebar::RootRequest::Overview(event) => self.run_overview_event(&event, window, cx),
            secant_sidebar::RootRequest::ReadingList(press) => self.sidebar.update(cx, |sidebar, cx| sidebar.reading_list_from_chrome(press, cx)),
            secant_sidebar::RootRequest::SidebarResize(step) => match step {
                secant_sidebar_edge::SidebarResize::Begin => self.begin_sidebar_resize(cx),
                secant_sidebar_edge::SidebarResize::Move(x) => self.update_sidebar_resize(px(x), cx),
                secant_sidebar_edge::SidebarResize::End => self.end_sidebar_resize(cx),
            },
            secant_sidebar::RootRequest::SidebarPeek(peek) => self.set_sidebar_peek(peek, cx),
            secant_sidebar::RootRequest::DismissRebindNotice => self.dismiss_rebind_notice(cx),
            secant_sidebar::RootRequest::IconPicker(press) => self.icon_picker_from_chrome(press, window, cx),
            secant_sidebar::RootRequest::ThemePicker(press) => self.theme_picker.update(cx, |picker, cx| picker.from_chrome(press, cx)),
            secant_sidebar::RootRequest::Profile(press) => self.profile_sheet_from_chrome(press, window, cx),
            secant_sidebar::RootRequest::Rename(press) => self.sidebar.update(cx, |sidebar, cx| sidebar.rename_from_chrome(press, window, cx)),
        }
    }

    /// The auto-hidden sidebar's peek: the one write, from the edge's reveal
    /// and retract in either chrome.
    fn set_sidebar_peek(&mut self, peek: bool, cx: &mut Context<Self>) {
        let mut state = self.state.borrow_mut();
        if state.sidebar_peek != peek {
            state.sidebar_peek = peek;
            drop(state);
            cx.notify();
        }
    }

    /// A press on the rebind notice clears it.
    fn dismiss_rebind_notice(&mut self, cx: &mut Context<Self>) {
        self.rebind_notice = None;
        cx.notify();
    }

    /// The site-menu button: flip the root-owned overlay and mirror the new
    /// state back so the button renders held.
    fn toggle_site_menu_held(&mut self, cx: &mut Context<Self>) {
        self.toggle_site_menu(cx);
        let held = self.site_menu.is_open();
        self.top_bar.update(cx, |bar, cx| bar.set_site_menu_held(held, cx));
    }

    /// The Spaces overview for the Secant root; it has the arrows and Enter
    /// exactly while the key router gives them to the Library.
    #[cfg(feature = "secant-overlay")]
    fn overview_projection(&self, cx: &App) -> Option<library_overview::OverviewProjection> {
        let keys = KeySurfaces::read(self, cx).owner("down", false) == KeyOwner::Downloads;
        self.spaces_overview.read(cx).projection(keys)
    }

    /// The frame facts the root publishes, for the behavioural gate.
    #[cfg(all(test, feature = "secant-overlay"))]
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

    /// One host frame of everything the GPUI tree's render used to work out,
    /// with no GPUI draw: the Secant overlay's frame facts. Each stage is the
    /// one GPUI's render runs, so the two chromes cannot drift.
    ///
    /// Returns whether a fact moves with time and has no clock of its own to
    /// ask for the next frame: the Library's slide, whose width is read from
    /// its elapsed time and which only a frame can drain.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn advance_unseen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_site_menu(cx);
        let frame = self.advance_frame(window, cx);
        let library_sliding =
            self.state.borrow().library.as_ref().is_some_and(|library| library.leg_progress(anim::PANEL_ENTER_MS) < 1.0);
        if frame.fullscreen {
            return library_sliding;
        }
        self.top_bar.update(cx, |bar, cx| bar.advance_transients(cx));
        self.peek_bar.update(cx, |bar, cx| bar.advance_transients(cx));
        if !frame.layout.hidden {
            self.sidebar.update(cx, |sidebar, cx| sidebar.advance_unseen(window, cx));
        }
        self.sync_landing_arrival(frame.empty_state, frame.draft_open, cx);
        self.spaces_overview.update(cx, |overview, cx| overview.follow(cx));
        self.sync_surfaces(window, cx);
        self.theme_picker.update(cx, |picker, cx| {
            picker.advance(cx);
        });
        self.sync_icon_picker(cx);
        library_sliding
    }

    /// The facts the Secant chrome shows that only this root holds.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn root_facts(&self, cx: &App) -> secant_top_bar::RootFacts {
        secant_top_bar::RootFacts {
            site_menu_open: self.site_menu.is_open(),
            site_menu: self.site_menu_projection(),
            draft_open: self.space_draft.borrow().is_presented(),
            copied_ago: self.top_bar.read(cx).copied_ago(),
            notice: self.top_bar.read(cx).notice_ago(),
            prompts: self.surfaces_ui.borrow().prompt_facts(),
            palette: self.palette.read(cx).projection(),
            landing: self.landing_projection(cx),
            draft: self.space_draft_projection(cx),
            library: self.sidebar.read(cx).library_projection(),
            history: self.history_panel.read(cx).projection(),
            reading_list: self.sidebar.read(cx).reading_list_projection(),
            overview: self.overview_projection(cx),
            extension_popup: self.extension_popup_projection(),
            rebind_notice: self.rebind_notice.clone(),
            profile_sheet: self.profile_sheet_projection(cx),
            icon_picker: self.icon_picker_projection(),
            theme_picker: self.theme_picker.read(cx).chrome_projection(),
            peek: self.peek_frame.as_ref().filter(|_| self.state.borrow().peek.is_some()).map(|motion| secant_peek::PeekFrame {
                progress: motion.progress,
                card_visible: motion.card_visible,
                opening: motion.opening,
                plate: motion.plate,
                closing: self.peek_close.is_some(),
                copied_ago: self.peek_bar.read(cx).copied_ago(),
            }),
            sheet: self.sidebar.read(cx).sheet_motion(cx),
            scroll_visit: self.sidebar.read(cx).scroll_visit(),
        }
    }

    /// Run one command from the command table, the one executor the
    /// palette, the menu bar and every accelerator reach. The table says
    /// where a command runs; this only carries it out.

    pub fn run_command(
        &mut self,
        command: crate::commands::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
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
            WindowCommand::NewTab => self.open_palette(PaletteMode::NewTab, window, cx),
            WindowCommand::OpenLocation => self.open_palette(PaletteMode::Navigate, window, cx),
            WindowCommand::FocusPrompts => self.focus_surfaces(window, cx),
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
                    self.request_space_switch(target, Some(cx));
                }
            }
            WindowCommand::ToggleSidebar => self.toggle_sidebar_animated(cx),
            WindowCommand::NewSpace => self.open_space_draft(window, cx),
            // The bar owns the one copy path, so the keyboard's copy is
            // confirmed exactly where the pill's own button confirms it.
            WindowCommand::CopyCurrentUrl => {
                self.top_bar.update(cx, |bar, cx| bar.copy_url(cx));
            }
            WindowCommand::History => self.open_history_panel(window, cx),
            WindowCommand::Downloads => {
                self.open_library(crate::state::LibrarySection::Downloads, window, cx)
            }
        }
    }

    pub fn close_transient_ui(&mut self, cx: &mut Context<Self>) {
        // A popup the host shows or is loading closes with the rest.
        if self.extension_popup.is_some() || self.extension_pending_id.is_some() {
            self.emit(HostEvent::ExtensionPopupDismissed);
        }
        self.end_transient_ui(cx);
    }

    /// Closes the transient UI without a word to the host about the popup.
    fn end_transient_ui(&mut self, cx: &mut Context<Self>) {
        let was_open = self.site_menu.close(cx) || self.extension_popup.is_some();
        self.extension_pending_id = None;
        self.extension_popup = None;
        self.extension_popup_placed.close();
        if was_open {
            // It folds back into its button; the facts stay for that motion.
            // Every close path funnels through here, so this is the one place
            // the top bar's site-menu held mirror needs a `false` write.
            self.top_bar
                .update(cx, |bar, cx| bar.set_site_menu_held(false, cx));
            self.emit(HostEvent::TransientUiClosed);
            cx.notify();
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
    fn begin_peek_close(&mut self, peek: &PeekSnapshot, promote: bool, cx: &mut Context<Self>) {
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
        clock.start(cx, |frame| {
            let done = frame
                .peek_close
                .as_ref()
                .is_none_or(|close| close.clock.progress(Self::PEEK_CLOSE_MS) >= 1.0);
            if done {
                frame.finish_peek_close();
            }
            !done
        });
        self.peek_close = Some(PeekClose {
            generation: peek.generation,
            event,
            clock,
            emitted: false,
        });
        cx.notify();
    }

    /// The decoded link snapshot for this Peek's first frame, built once per
    /// PNG and reused across the growth's ticks.
    /// Decoded SYNCHRONOUSLY into a [`gpui::RenderImage`] the moment it is
    /// first needed: an `img()` over
    /// PNG bytes decodes on a background task and paints nothing for its
    /// first frame or two, which is exactly the card's first frames — the
    /// snapshot then arrived mid-fade and the first frame was the black
    /// placeholder. A link rect is a few KB; the decode is well under a
    /// millisecond. The previous image's GPU texture is released when a new
    /// generation replaces it.
    fn peek_origin_image_for(
        &mut self,
        peek: &PeekSnapshot,
        window: &mut Window,
        cx: &App,
    ) -> Option<(std::sync::Arc<gpui::RenderImage>, gpui::Hsla)> {
        let png = peek.origin_snapshot.as_ref()?;
        if let Some(decoded) = &self.peek_origin_image
            && decoded.source == *png
        {
            return Some((decoded.image.clone(), decoded.background));
        }
        let decode_started = std::time::Instant::now();
        let decoded = png.to_image_data(cx.svg_renderer());
        let image = match decoded {
            Ok(image) => image,
            Err(err) => {
                log::warn!("peek link snapshot PNG did not decode: {err}");
                return None;
            }
        };
        let background = snapshot_background(&image).unwrap_or(gpui::black());
        if crate::embedded_window::frame_stats::enabled() {
            let size = image.size(0);
            log::info!(
                "peek link snapshot decoded: {}x{} px from {} PNG bytes in {:.2}ms",
                size.width.0,
                size.height.0,
                png.bytes.len(),
                decode_started.elapsed().as_secs_f64() * 1000.0
            );
        }
        if let Some(old) = self.peek_origin_image.take() {
            let _ = window.drop_image(old.image);
        }
        self.peek_origin_image = Some(PeekOriginImage {
            source: png.clone(),
            image: image.clone(),
            background,
        });
        Some((image, background))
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

    /// One of the Peek's three controls, stacked on the frame margin to the
    /// RIGHT of the card rather than inside its chrome strip.
    ///
    /// Outside is deliberate: the Peek's bar is the same
    /// URL bar the frame uses everywhere else, and hanging Peek-only verbs off
    /// it would make that bar mean something different here than it does two
    /// inches away.
    fn peek_margin_control(
        &self,
        peek: &PeekSnapshot,
        name: &'static str,
        label: &'static str,
        glyph: &'static str,
        promote: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (_, disc_hover, ink) = self.theme.peek_control();
        let target = peek.clone();
        let from_reader = peek.clone();
        div()
            .id(ElementId::Name(
                format!("peek-{name}-{}", peek.generation).into(),
            ))
            .role(gpui::Role::Button)
            .aria_label(label)
            .on_a11y_action(
                gpui::AccessibleAction::Click,
                components::a11y_press(cx, move |this, _, cx| this.begin_peek_close(&from_reader, promote, cx)),
            )
            .size(px(PEEK_CONTROL_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(move |style| style.bg(disc_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.begin_peek_close(&target, promote, cx);
                }),
            )
            .child(crate::icons::icon(glyph, px(14.0), ink))
    }

    /// The Peek card and its margin controls.
    ///
    /// `settled` is the CARD at rest ([`WindowState::peek_card_rect`]): the
    /// top-bar box plus the page. Once the Peek is attached its page is a
    /// native layer ABOVE this overlay at [`WindowState::peek_overlay_rect`]
    /// and covers the card's page area; only while the Peek
    /// is still OPENING (nothing native exists yet) does this card paint the
    /// page area itself — the opaque placeholder and the link snapshot. The
    /// page's motion (scale-to-fill into the presented rect, the snapshot's
    /// fade) is the host's layer effect from the per-tick presentation
    /// report; the card's shadow is this surface's (the page layer covers
    /// its body over the page, the opaque bar covers the rest).
    ///
    /// `motion.progress` is the eased growth from the clicked link's rect to
    /// `settled`; the card's rect follows it ([`peek_growth_rect`]) and the
    /// reported presented rect is that rect's page part
    /// ([`peek_presented_rect`]), so the native page appears exactly where
    /// the card has grown to. With no reported origin there is nothing to
    /// animate. The rest of `motion` drives the open's content system
    ///: the link snapshot as the first frame, fading into
    /// black / the page colour / the page itself.
    fn render_peek_overlay(
        &self,
        peek: PeekSnapshot,
        settled: (i32, i32, i32, i32, i32),
        motion: PeekMotion,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let progress = motion.progress;
        let theme = self.theme.clone();
        let (_, _, settled_w, settled_h, _) = settled;
        // No reported origin (a Peek opened by something other than a click)
        // grows from its own settled rect, which is a no-op rather than a
        // guess about where the user was looking.
        let (x, y, width, height, radius) = peek_growth_rect(peek.origin, settled, progress);
        // The bar box is the bare strip ([`crate::state::PEEK_BAR_HEIGHT`])
        // scaled with the card ([`peek_bar_height`]): the card's top edge IS
        // its nav bar and the card grows/melts as one
        // uniformly scaled thing, bar included. No frame gutter and NO
        // material of its own behind the bar — the bar component paints the
        // Peek page's opaque strip surface (its page colour, neutral when
        // unknown), exactly as the window bar caps the window's page; a
        // translucent frame-glass box here read as a purple band over a
        // rounded strip. While the card is in motion
        // the bar is that strip surface alone (its nav cluster and URL would
        // be unreadable at a third scale and GPUI does not scale components);
        // the live bar component takes over the moment the card is settled.
        let card_settled = (width, height) == (settled_w, settled_h);
        // The Peek page's find bar is a row of the card's chrome under the
        // bar ([`WindowState::peek_chrome_height`]). Settled, the live bar and
        // the find row stack in the chrome; in motion the facsimile strip
        // fills the whole scaled chrome, so the page edge and the paint agree
        // on every frame.
        let (settled_chrome, peek_find) = {
            let state = self.state.borrow();
            (
                state.peek_chrome_height(),
                state.peek_find().map(|(id, find)| (id, find.clone())),
            )
        };
        let chrome_height = peek_chrome_box(width, settled_w, settled_chrome);
        let chrome_box = px(chrome_height as f32);
        let bar_box = if card_settled {
            px(crate::state::PEEK_BAR_HEIGHT)
        } else {
            chrome_box
        };
        let strip_surface = page_card_surface(&theme, PageCardSurface::Web(peek.strip_color));
        let placeholder_visible = peek.is_opening;
        let placeholder = motion.plate;
        // The link snapshot (item 3): the clicked element's own pixels, darkened,
        // scaled to the card's width, shown from the card's first frame and
        // faded out over the first ~60% of the growth ([`peek_snapshot_alpha`])
        // — into the placeholder (black / page colour) or, for a page that has
        // painted, into the page itself. Painted HERE only while Opening; from
        // the attach on the page layer carries its own copy at the alpha this
        // frame reports, so the hand-over frame is indistinguishable. Only
        // while the open growth runs; the close melts the page, never the
        // snapshot.
        let snapshot = motion.opening.filter(|_| peek.is_opening).and_then(|t| {
            let image = motion.origin_image.clone()?;
            let (_, _, ow, oh, _) = peek.origin?;
            if ow <= 0 || oh <= 0 {
                return None;
            }
            let alpha = peek_snapshot_alpha(Some(t));
            (alpha > 0.0).then_some((image, alpha, oh as f32 / ow as f32, ow as f32))
        });
        // The bar while the card is in motion: the strip surface with the
        // Peek's URL at the card's scale. GPUI does not scale
        // components, so this is the bar's facsimile — its surface and its
        // one readable fact, the host, at a font size scaled with the card
        // — and the live bar component takes over the moment the card is
        // settled.
        let motion_scale = if settled_w > 0 {
            (width.max(0) as f32 / settled_w as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        // The same label the settled Peek bar shows, so a file Peek is not
        // blank in motion.
        let motion_identity = page_identity::project_page_identity(&peek.url, peek.security_level);
        // The live bar centres its URL pill's whole run: padding, the copy
        // button, the security marker, then the label. The facsimile holds
        // the same run with the glyphs' room left empty, so the label is
        // where the live bar puts it on the frame that swaps them.
        let (motion_lead, motion_trail) = top_bar::url_run_padding(
            !peek.url.is_empty(),
            motion_identity.marker.is_some(),
        );
        let motion_url = motion_identity.label;
        let motion_ink = theme.strip_ink(strip_surface);
        let motion_text = px((f32::from(theme.text.url_text) * motion_scale).max(1.0));
        div()
            .child(
                div()
                    .id(ElementId::Name(
                        format!("peek-overlay-{}", peek.generation).into(),
                    ))
                    .absolute()
                    .left(px(x as f32))
                    .top(px(y as f32))
                    .w(px(width.max(0) as f32))
                    .h(px(height.max(0) as f32))
                    .rounded(px(radius as f32))
                    // The card's elevation: the island's own shadow. A gpui
                    // shadow paints its blurred body across the whole rect
                    // too — harmless now: the Peek page layer sits ABOVE this
                    // overlay and covers the body over the page, the opaque bar and the Opening placeholder
                    // cover the rest. No `.border_1()`: a border's
                    // translucent ink composited the window background as a
                    // bright line along the card's top.
                    .shadow(theme.peek_card_shadow())
                    .overflow_hidden()
                    .child(
                        div()
                            .h(bar_box)
                            .w_full()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(card_settled, |bar| bar.child(self.peek_bar.clone()))
                            .when(!card_settled, |bar| {
                                // The card's `overflow_hidden` mask is
                                // rectangular (GPUI content masks are), so
                                // the bar rounds its own top corners at the
                                // card's CURRENT radius — R1, peek.md §13.16:
                                // the live bar rounds itself, and a square
                                // facsimile lost the corners the instant the
                                // melt began.
                                bar.bg(strip_surface)
                                    .rounded_tl(px(radius as f32))
                                    .rounded_tr(px(radius as f32))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .text_size(motion_text)
                                    .line_height(motion_text)
                                    .text_color(motion_ink.muted)
                                    .child(div().flex_none().w(px(motion_lead * motion_scale)))
                                    .child(div().whitespace_nowrap().child(motion_url))
                                    .child(div().flex_none().w(px(motion_trail * motion_scale)))
                            }),
                    )
                    .when_some(peek_find.filter(|_| card_settled), |card, (id, find)| {
                        card.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(bar_box)
                                .h(px(crate::state::PEEK_FIND_ROW_HEIGHT))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(self.render_peek_find_row(id, &find, cx)),
                        )
                    })
                    // Placeholder: opaque over the
                    // card's page area while the Peek is Opening — black, or
                    // the page colour when known. The favicon marks it only
                    // when there is no link snapshot to show instead.
                    .when(placeholder_visible, |card| {
                        let show_favicon = motion.origin_image.is_none();
                        card.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(chrome_box)
                                .bottom_0()
                                .bg(placeholder)
                                // Same rectangular-mask reason: the plate
                                // rounds the card's bottom corners itself.
                                .rounded_bl(px(radius as f32))
                                .rounded_br(px(radius as f32))
                                .flex()
                                .items_center()
                                .justify_center()
                                .children(peek.favicon_png.as_ref().filter(|_| show_favicon).map(
                                    |png| {
                                        let image = png.clone();
                                        gpui::img(image).size(px(28.0)).rounded(theme.radius.xs)
                                    },
                                )),
                        )
                    })
                    // The link snapshot, darkened, fading out as the card grows.
                    .when_some(snapshot, |card, (image, alpha, aspect, link_w)| {
                        let page_h = (height.max(0) as f32 - chrome_height as f32).max(0.0);
                        let snap_w = peek_snapshot_width(width.max(0) as f32, link_w);
                        let snap_h = (snap_w * aspect).min(page_h);
                        card.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(chrome_box)
                                .w(px(snap_w))
                                .h(px(snap_h))
                                .overflow_hidden()
                                .opacity(alpha)
                                .child(gpui::img(image).w_full().h_full())
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .bg(gpui::black().alpha(PEEK_SNAPSHOT_DIM)),
                                ),
                        )
                    }),
            )
            // The controls ride the card's top-right corner through the open
            //, one
            // pill top-aligned 8pt below the card's top, and leave the moment
            // a close begins. The window bar's own controls under it have
            // faded with the recede (`TopBar`).
            .when(self.peek_close.is_none(), |overlay| {
                let (pill, _, _) = theme.peek_control();
                overlay.child(
                    div()
                        .absolute()
                        .left(px(x as f32 + width.max(0) as f32 + 13.0))
                        .top(px(y as f32 + 8.0))
                        .flex()
                        .flex_col()
                        .p(px(PEEK_PILL_INSET))
                        .rounded_full()
                        .bg(pill)
                        .border_1()
                        .border_color(gpui::white().alpha(0.08))
                        .shadow(theme.panel_shadow())
                        .child(self.peek_margin_control(
                            &peek,
                            "dismiss",
                            PEEK_CLOSE_LABEL,
                            crate::icons::X,
                            false,
                            cx,
                        ))
                        .child(self.peek_margin_control(
                            &peek,
                            "promote",
                            PEEK_PROMOTE_LABEL,
                            crate::icons::EXTERNAL,
                            true,
                            cx,
                        )),
                )
            })
    }

    /// Route a key to the surface that owns it ([`KeySurfaces::owner`]).
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let platform = event.keystroke.modifiers.platform;
        match KeySurfaces::read(self, cx).owner(key, platform) {
            KeyOwner::CancelTabDrag => {
                self.cancel_tab_drag(cx);
            }
            KeyOwner::DiscardSpaceDraft => {
                self.discard_space_draft(cx);
            }
            // Chromium profile creation is not cancellable. Closing only
            // abandons this rebind-sheet generation; any late profile stays
            // created and its callback cannot target this window command.
            KeyOwner::CloseProfileCreation => {
                self.close_profile_creation(cx);
            }
            // The rename editors render inside the sidebar view; the buffers
            // stay host-seeded WindowState, so the root decides and the view
            // edits.
            KeyOwner::Rename => {
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.handle_rename_key(event, cx));
            }
            KeyOwner::IconPicker => {
                self.handle_icon_picker_key(event, window, cx);
            }
            // An auth or find card's field owns keys while focused (text
            // editing is the input's); Escape gives the keyboard back to the
            // page, and ends a find. The keyboard cursor (Cmd+Opt+Shift+A)
            // moves between card controls.
            KeyOwner::SurfaceCards => {
                if self.surface_cursor_active(window, cx) {
                    self.surface_cursor_key(event, window, cx);
                } else if key == "escape" {
                    self.surface_escape(window, cx);
                }
            }
            KeyOwner::History => {
                self.history_panel
                    .update(cx, |panel, cx| panel.handle_key(event, cx));
            }
            // The downloads library's search state lives on the sidebar view.
            // Spaces is the root's overview layer; ⎋ and the section keys
            // stay the Library's.
            KeyOwner::Downloads => {
                let spaces = self.state.borrow().library.as_ref().is_some_and(|lib| {
                    lib.section == crate::state::LibrarySection::Spaces
                });
                if spaces && key != "escape" && !event.keystroke.modifiers.platform {
                    self.spaces_overview
                        .update(cx, |overview, cx| overview.handle_key(event, cx));
                } else {
                    self.sidebar.update(cx, |sidebar, cx| {
                        sidebar.handle_downloads_key(event, window, cx)
                    });
                }
            }
            // Text editing is the gpui-component input's, reached through
            // dispatch_keystroke; the palette handles Escape and arrows.
            KeyOwner::Palette => {
                self.palette
                    .update(cx, |palette, cx| palette.handle_key(event, cx));
            }
            KeyOwner::ClosePeek { promote } => {
                let peek = self.state.borrow().peek.clone();
                if let Some(peek) = peek {
                    self.begin_peek_close(&peek, promote, cx);
                }
            }
            KeyOwner::BlurLanding => {
                self.landing_input
                    .update(cx, |input, cx| input.release_focus(window, cx));
            }
            KeyOwner::Unrouted => {}
        }
    }
}

/// Stacked children painting one region's slice of the window-space frame
/// gradient ([`Theme::frame_fill_stack`] for `[y0, y1]`): fill a `flex_col`
/// container with these (each child grows by its slice weight from a zero
/// basis). The UNDERLAY paints the whole window through this
///; the only overlay consumer left is the
/// sidebar's library-slide card (frame/sidebar.rs), a COVER over the
/// library that must match the frame colour at its window-y exactly.
pub(crate) fn frame_fill_children(
    theme: &Theme,
    y0: gpui::Pixels,
    y1: gpui::Pixels,
    window_height: gpui::Pixels,
) -> impl Iterator<Item = gpui::Div> + use<> {
    theme
        .frame_fill_stack(y0, y1, window_height)
        .into_iter()
        .map(|(fill, weight)| {
            div()
                .w_full()
                .flex_grow(weight)
                .flex_shrink(1.0)
                .flex_basis(px(0.0))
                .bg(fill)
        })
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
    /// Decoded link snapshot for the first frame, while it is in use.
    origin_image: Option<std::sync::Arc<gpui::RenderImage>>,
    /// The page area's PLATE colour this frame ([`peek_plate_color`]): what
    /// shows under an unpainted page and under the fading snapshot — ONE
    /// value for this overlay's own placeholder paint and the presentation
    /// report the host's page layer applies.
    plate: gpui::Hsla,
}

/// The decoded link snapshot of the current Peek's open, keyed by the PNG
/// bytes it was built from (the growth never re-decodes a PNG per tick), with
/// the link's BACKGROUND colour sampled from it ([`snapshot_background`]) —
/// the colour the plate starts from.
struct PeekOriginImage {
    source: crate::state::Png,
    image: std::sync::Arc<gpui::RenderImage>,
    background: gpui::Hsla,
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
    snapshot_bg: Option<gpui::Hsla>,
    page_color: Option<gpui::Hsla>,
    opening: Option<f32>,
) -> gpui::Hsla {
    let rest = page_color.unwrap_or(gpui::black());
    let (Some(bg), Some(t)) = (snapshot_bg, opening) else {
        return rest;
    };
    let keep = peek_snapshot_alpha(Some(t));
    let start = gpui::Rgba::from(bg);
    let rest_rgb = gpui::Rgba::from(rest);
    let dim = 1.0 - PEEK_SNAPSHOT_DIM;
    let mix = |a: f32, b: f32| (a * dim) * keep + b * (1.0 - keep);
    gpui::Hsla::from(gpui::Rgba {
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
/// image. Reads the decoded BGRA bytes; alpha is ignored (the PNG was
/// encoded without transparency).
pub(crate) fn snapshot_background(image: &gpui::RenderImage) -> Option<gpui::Hsla> {
    let size = image.size(0);
    let (w, h) = (size.width.0.max(0) as usize, size.height.0.max(0) as usize);
    let bytes = image.as_bytes(0)?;
    if w == 0 || h == 0 || bytes.len() < w * h * 4 {
        return None;
    }
    let mut bins: std::collections::HashMap<u16, (u64, u64, u64, u64)> =
        std::collections::HashMap::new();
    let mut visit = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        let (b, g, r) = (bytes[i] as u64, bytes[i + 1] as u64, bytes[i + 2] as u64);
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
    Some(gpui::Hsla::from(gpui::Rgba {
        r: r as f32 / n as f32 / 255.0,
        g: g as f32 / n as f32 / 255.0,
        b: b as f32 / n as f32 / 255.0,
        a: 1.0,
    }))
}

pub(crate) fn peek_scrim_color(theme: &Theme, recede: f32) -> gpui::Hsla {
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
    pub color: gpui::Hsla,
}

/// The strip scrim at `peek_recede`, `None` when nothing recedes or the
/// strip has no width.
pub(crate) fn peek_strip_scrim(
    theme: &Theme,
    sidebar_width: gpui::Pixels,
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

impl StripScrim {
    /// The GPUI element.
    pub(crate) fn gpui(&self) -> gpui::Div {
        div()
            .absolute()
            .left(px(self.left))
            .w(px(self.width))
            .top(px(self.top))
            .h(px(self.height))
            .bg(self.color)
            .rounded_tl(px(self.radius))
            .rounded_tr(px(self.radius))
    }
}

/// Pack an Hsla as `0xAARRGGBB` (the `scrim_argb` field of
/// `TangentPeekPresentationCallback`): straight (non-premultiplied) 8-bit
/// channels, rounded, through gpui's own HSL→RGB so the host's scrim matches
/// the overlay's strip scrim byte for byte.
pub(crate) fn hsla_to_argb(color: gpui::Hsla) -> u32 {
    let rgba: gpui::Rgba = color.into();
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

/// The sidebar facts one frame lays out by, read once in `render` and
/// shared by the drag-zone gate, the sidebar column and the chrome.
#[derive(Clone, Copy)]
struct SidebarLayout {
    /// The width the content reserves (`effective_sidebar_width`).
    width: gpui::Pixels,
    /// The persisted width the sidebar's content lays out at.
    real_width: gpui::Pixels,
    autohide: bool,
    peek: bool,
    /// The Cmd+S flag, not a zero width: a collapsed sidebar still
    /// reserves the 8px frame edge (`WindowState::effective_sidebar_width`).
    collapsed: bool,
    animating: bool,
    library_open: bool,
    hidden: bool,
}

/// The content island's edges this frame, with the Peek recede applied.
#[derive(Clone, Copy)]
struct IslandFrame {
    left: gpui::Pixels,
    edge: gpui::Pixels,
    /// The frame edge without the recede.
    frame_edge: gpui::Pixels,
    recede: gpui::Pixels,
    bar_height: gpui::Pixels,
}

/// What [`BrowserFrame::advance_frame`] worked out, for the frame's paint.
struct FrameAdvance {
    viewport_size: gpui::Size<gpui::Pixels>,
    sidebar_width: gpui::Pixels,
    ghost: Option<crate::state::RemoteActiveOverlay>,
    peeks: Option<PeekSnapshot>,
    peek_recede: f32,
    empty_state: bool,
    fullscreen: bool,
    content_frame: Option<crate::state::ContentFrame>,
    peek_motion: PeekMotion,
    draft_open: bool,
    tab_drag: Option<crate::state::TabDrag>,
    drag_over_favorites: bool,
    theme: Theme,
    layout: SidebarLayout,
    island: IslandFrame,
}

/// `render`'s stages, in the order it runs them.
impl BrowserFrame {
    /// What a frame works out before it paints, in `render`'s order: the
    /// slides' drains, the Peek clocks, the resolved theme, the presentation
    /// report, the keyboard claim and the drag-zone gate. GPUI's render runs
    /// it first; under the Secant overlay the host tick runs it with no GPUI
    /// draw at all ([`Self::advance_unseen`]).
    fn advance_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) -> FrameAdvance {
        // Window size in logical px: the Peek card's margin geometry and the
        // drag-zone assembler read it. (The frame fill itself is the
        // underlay's, one full-window stack — this root slices nothing.)
        let viewport_size = window.viewport_size();
        // Library exit-slide drain FIRST, before any other state borrow this
        // frame: at t>=1 the library is gone and this very frame paints the
        // plain sidebar at the snapped-back width. This stays ROOT-side even
        // though the library renders inside the sidebar view: the root
        // renders on every window redraw, while the view unmounts whenever
        // the sidebar hides (Cmd+S / auto-hide) — a view-side drain could
        // strand `WindowState::library` (and the widened content reflow)
        // behind a hidden sidebar.
        let library_open = self.drain_library_slide();

        // Space-switch/draft slide clock + drain. The positional sheet lives
        // in the sidebar view; this root owns the one shared clock and the
        // matching color travel. A Draft→Space drain also retires the inert
        // draft snapshot and releases its exact layout lease on this frame.
        let slide_live = self.drain_space_slide(cx);

        let (sidebar_width, ghost, peeks, peek_recede, empty_state, fullscreen, content_frame) = {
            let state = self.state.borrow();
            (
                state.effective_sidebar_width(),
                state.ghost.clone(),
                state.peek.clone(),
                state.peek_recede,
                state.empty_state,
                state.fullscreen_hides_chrome(),
                state.content_frame.clone(),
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
        let peek_motion = self.advance_peek_motion(peeks.as_ref(), peek_recede, window, cx);
        let closing = self.peek_close.is_some();

        // One scoped snapshot drives every draft projection in this frame.
        // The draft is root-owned ephemeral state, never a host/workspace fact.
        let draft_presentation = self.space_draft.borrow().presentation();
        let draft_open = draft_presentation.is_some();
        // Auto-hide: the sidebar is a floating overlay, shown only while the
        // left edge is peeked. Real width + flags read directly (effective
        // width is 0 in autohide, which would otherwise look "collapsed").
        let (sidebar_autohide, sidebar_peek, real_sidebar_width, collapsed_flag, sidebar_animating) = {
            let s = self.state.borrow();
            (
                s.sidebar_autohide && !draft_open,
                s.sidebar_peek && !draft_open,
                s.sidebar_width,
                s.sidebar_collapsed && !draft_open,
                s.sidebar_transition_width.is_some() && !draft_open,
            )
        };

        let tab_drag = self.drag_ui.borrow().tab_drag.clone();
        // Favorites-zone hover for the live drag: the root still renders the
        // drag GHOST (drag.rs), whose row→tile morph flips on this flag. The
        // rest of the zone-hover state is consumed inside the sidebar view.
        let drag_over_favorites = tab_drag.as_ref().is_some_and(|drag| drag.active)
            && self.drag_ui.borrow().drag_hover_zone == drag::DropZone::Favorites;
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
            cx.reduce_motion(),
        );
        let theme = self.theme.clone();
        // Mirror root-read display inputs into the sidebar view: the active
        // space's brightened seed accent (split-pair rail; the accent math
        // stays root-side — `active_space_accent`, theme_picker.rs) and the
        // palette's mode (New Tab button active state; the palette is a
        // sibling entity). The setter dedups.
        let space_accent = self.active_space_accent();
        let palette_mode = self.palette.read(cx).mode();
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_root_mirrors(space_accent, palette_mode, cx)
        });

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

        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        // Peek recede: the island CHROME (this root's URL strip, the
        // underlay's plate) draws inset while a Peek sits above it, and the
        // host transforms the page by the same live value from the
        // presentation report — so strip, plate, and page recede as one
        //. The
        // reported content rect stays flush.
        //
        // The SIDEBAR is deliberately untouched. Receding it too would read as
        // the whole browser stepping back, and the point of a Peek is that the
        // rest of the session is still right there.
        let recede = px(crate::state::PEEK_RECEDE_INSET * peek_recede);
        let island_left = sidebar_width + recede;
        let island_edge = edge + recede;

        // Sidebar: the child entity (E5a) wrapped in the root's positioned
        // container. The root keeps the width math and the two-finger swipe
        // listener (it drives root-owned space switching); everything inside
        // — backdrop, library, chrome column, downloads sheet — is the
        // view's. The sidebar is hidden when: Cmd+S-collapsed, fullscreen, or
        // auto-hidden and not currently peeked. When auto-hidden it renders
        // at its REAL width (effective is 0 so content fills) as a floating
        // overlay. An OPEN LIBRARY overrides collapse/auto-hide: the panel
        // column (which the library renders inside) must exist at the eased
        // library width even though the sidebar proper is put away.
        let sidebar_hidden = fullscreen
            || (!library_open
                && sidebar_put_away(collapsed_flag, sidebar_animating, sidebar_autohide, sidebar_peek));

        let layout = SidebarLayout {
            width: sidebar_width,
            real_width: real_sidebar_width,
            autohide: sidebar_autohide,
            peek: sidebar_peek,
            collapsed: collapsed_flag,
            animating: sidebar_animating,
            library_open,
            hidden: sidebar_hidden,
        };
        let island = IslandFrame {
            left: island_left,
            edge: island_edge,
            frame_edge: edge,
            recede,
            bar_height,
        };

        // Fullscreen paints no chrome: no claim to derive, no zones to gate.
        if !fullscreen {
            // Keyboard claim: derived every render from every surface
            // that takes typing, sent only when it changes. One fact, one owner:
            // a surface closing cannot release keys another open surface uses.
            self.update_keyboard_claim(cx);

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
                viewport_size,
                cx,
            );
        }
        #[cfg(feature = "secant-overlay")]
        {
            self.peek_frame = Some(peek_motion.clone());
        }
        FrameAdvance {
            viewport_size,
            sidebar_width,
            ghost,
            peeks,
            peek_recede,
            empty_state,
            fullscreen,
            content_frame,
            peek_motion,
            draft_open,
            tab_drag,
            drag_over_favorites,
            theme,
            layout,
            island,
        }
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
    fn drain_space_slide(&mut self, cx: &mut Context<Self>) -> bool {
        let (slide_live, draft_exit_drained): (bool, bool) = {
            let mut state = self.state.borrow_mut();
            match state.space_slide {
                Some(slide) => {
                    let t = motion_progress(slide.started, SPACE_SLIDE_MS, cx.reduce_motion());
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
                .ensure_running(cx, |frame| frame.state.borrow().space_slide.is_some());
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
        window: &mut Window,
        cx: &mut Context<Self>,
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
                .start(cx, |frame| frame.advance_peek_recede());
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
                    origin_image: None,
                    plate: peek_plate_color(None, close_strip_color, None),
                }
            }
            Some(peek) => {
                if self.peek_open_generation != peek.generation {
                    self.peek_open_generation = peek.generation;
                    self.peek_open_clock.start(cx, |frame| {
                        frame
                            .peek_open_clock
                            .progress(BrowserFrame::PEEK_CARD_LEAD_MS + BrowserFrame::PEEK_OPEN_MS)
                            < 1.0
                    });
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
                // Decoded for the growth: the image is painted by this
                // overlay only while the Peek is Opening,
                // but the link's background colour drives the plate for the
                // whole growth, whoever paints it.
                let decoded = if growing {
                    self.peek_origin_image_for(peek, window, cx)
                } else {
                    None
                };
                let origin_image = decoded
                    .as_ref()
                    .filter(|_| peek.is_opening)
                    .map(|(image, _)| image.clone());
                let plate = peek_plate_color(
                    decoded.map(|(_, background)| background),
                    peek.strip_color,
                    growing.then_some(growth_t),
                );
                let card_visible = !has_origin || elapsed_ms >= Self::PEEK_CARD_LEAD_MS;
                if card_visible && self.peek_first_frame_logged != peek.generation {
                    self.peek_first_frame_logged = peek.generation;
                    log::info!(
                        "peek first card frame: generation {} at {elapsed_ms:.1}ms, origin {:?}, \
                         link snapshot {}, opening {}",
                        peek.generation,
                        peek.origin,
                        if origin_image.is_some() {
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
                    origin_image,
                    plate,
                }
            }
            None => {
                self.peek_open_clock.stop();
                PeekMotion {
                    progress: 1.0,
                    card_visible: true,
                    opening: None,
                    origin_image: None,
                    plate: gpui::black(),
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
    fn update_keyboard_claim(&mut self, cx: &App) {
        let claimed = KeySurfaces::read(self, cx).claims_keyboard();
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
        viewport_size: gpui::Size<gpui::Pixels>,
        cx: &App,
    ) {
        let (state_terms_ok, resizing) = {
            let s = self.state.borrow();
            (
                s.editor.is_none(),
                s.sidebar_resizing,
            )
        };
        let palette_open = self.palette.read(cx).is_open();
        let history_open = self.history_panel.read(cx).is_open();
        let theme_open = self.theme_picker.read(cx).is_open();
        let profile_creation_open = self.profile_creation.borrow().is_open();
        let swipe_none = self.swipe_ui.borrow().is_none();
        let tab_drag_none = self.drag_ui.borrow().tab_drag.is_none();
        let sidebar_sup = self.sidebar.read(cx).drag_zone_suppressed();
        let overview_visible = self.spaces_overview.read(cx).is_visible();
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
            && tab_drag_none
            && !sidebar_sup
            && peek_inert;
        let mut dz = self.drag_regions.borrow_mut();
        if dz.enabled != zones_enabled {
            // Names the term holding the gate. RUST_LOG=debug.
            log::debug!(
                "drag zones gate -> {}: state_ok={} resize={} lib={} \
                 slide={} site={} palette={} history={} \
                 theme={} draft={} profile={} swipeNone={} tabDragNone={} \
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
                tab_drag_none,
                sidebar_sup,
                peek_inert,
            );
        }
        dz.enabled = zones_enabled;
        dz.window = (
            f32::from(viewport_size.width),
            f32::from(viewport_size.height),
        );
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

    /// The sidebar's positioned clip, or `None` while it is hidden.
    fn render_sidebar_column(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if layout.hidden {
            return None;
        }
        Some(
            div()
                .absolute()
                .left_0()
                .top_0()
                .w(layout.width)
                .h_full()
                .overflow_hidden()
                // Peeked (auto-hide) sidebar gets a right-edge hairline so
                // it reads as slid-in over the reflowed content.
                .when(layout.autohide, |el| {
                    el.border_r_1().border_color(self.theme.border)
                })
                .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                    this.handle_space_swipe_scroll(event, cx);
                }))
                // Slide, never squish: the outer div above
                // is only the animated CLIP — the content lays out in
                // this inner wrapper at the sidebar's FULL persisted
                // width, anchored to the clip's right edge. Collapsing
                // narrows the clip while the content translates out to
                // the left, so rows/grid/header stay pixel-identical and
                // are progressively revealed/hidden instead of reflowing
                // to impossible widths mid-animation. (The view's own
                // layout reads `sidebar_width`, not the effective width,
                // for the same reason — frame/sidebar.rs.)
                //
                // LIBRARY open: the wrapper instead lays out at the
                // library's panel width (max(sidebar, LIBRARY_MIN_WIDTH))
                // and anchors LEFT, so wrapper coordinates equal clip
                // coordinates while the clip's width eases — the library
                // fills its final geometry from frame one and is
                // progressively revealed left-to-right as the strip
                // slides out by the same panel width (sidebar.rs
                // lib_shift). At both endpoints of the open/close slide
                // the wrapper and clip widths coincide, so the
                // anchor flip is invisible.
                .child({
                    let inner = div().absolute().top_0().h_full();
                    let inner = if layout.library_open {
                        inner.left_0().w(px(
                            f32::from(layout.real_width).max(crate::state::LIBRARY_MIN_WIDTH)
                        ))
                    } else {
                        inner.right_0().w(layout.real_width)
                    };
                    inner.child(self.sidebar.clone())
                }),
        )
    }

    /// The root element with its window-level listeners.
    fn frame_root(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = &self.theme;
        div()
            .id("browser-frame")
            .size_full()
            .font_family(".SystemUIFont")
            .text_xs()
            .text_color(theme.text_primary)
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            // Any click outside the inline Landing field blurs it and releases
            // the host keyboard claim. The field surface stops propagation.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    // An inert click OUTSIDE the Peek dismisses it
                    //. The Peek's own surface must not.
                    let dismiss = {
                        let state = this.state.borrow();
                        state
                            .peek
                            .as_ref()
                            .filter(|_| {
                                !state.point_is_inside_peek_overlay(
                                    event.position.x.into(),
                                    event.position.y.into(),
                                )
                            })
                            .cloned()
                    };
                    if let Some(peek) = dismiss {
                        this.begin_peek_close(&peek, false, cx);
                    }
                    if this.landing_input.read(cx).is_focused() {
                        this.landing_input
                            .update(cx, |input, cx| input.release_focus(window, cx));
                    }
                    if this.surface_keyboard_claimed() {
                        this.release_surface_keyboard(window, cx);
                    }
                }),
            )
            // While the sidebar resize handle is dragged, track the pointer
            // at the window level: the root's hitbox spans the window, so
            // these fire for moves anywhere in it. up_out catches releases
            // outside the window (position beyond the root's bounds).
            // ALWAYS registered (guarded inside on `sidebar_resizing`), never
            // `.when(resizing)` — same law as the tab-drag listeners below: a
            // conditional listener only exists after the re-render that
            // follows the press, so the first moves (and a quick release)
            // land in a listener-less window and the drag goes dead or sticks.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.state.borrow().sidebar_resizing {
                    this.update_sidebar_resize(event.position.x, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.state.borrow().sidebar_resizing {
                        this.end_sidebar_resize(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.state.borrow().sidebar_resizing {
                        this.end_sidebar_resize(cx);
                    }
                }),
            )
            // The docked DevTools divider drag: the same window-level,
            // always-registered law as the sidebar resize above. A move with
            // the button up means the release was missed: it ends the drag
            // rather than resizing on hover.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.state.borrow().divider_drag.is_none() {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    this.update_divider_drag(event.position, cx);
                } else {
                    this.end_divider_drag(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.state.borrow().divider_drag.is_some() {
                        this.end_divider_drag(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.state.borrow().divider_drag.is_some() {
                        this.end_divider_drag(cx);
                    }
                }),
            )
            // Tab drags (drag-to-pin / drag-to-save) track the pointer at the
            // window level for the same reason: the gesture may cross the
            // web-content island (the host forwards the full stream while a
            // GPUI press is captured). These listeners are ALWAYS registered
            // (guarded inside on `tab_drag`), never `.when(dragging)`: a
            // quick click's mouse-up can arrive before the re-render that
            // would have added conditional listeners, leaving a zombie drag
            // candidate that later cursor movement "activates" buttonless.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.drag_ui.borrow().tab_drag.is_none() {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    this.update_tab_drag(event.position, cx);
                } else {
                    // The button is no longer down — the release was missed
                    // (e.g. consumed elsewhere). Kill the candidate.
                    this.cancel_tab_drag(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                    if this.drag_ui.borrow().tab_drag.is_some() {
                        this.end_tab_drag(event.position, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag_ui.borrow().tab_drag.is_some() {
                        this.cancel_tab_drag(cx);
                    }
                }),
            )
    }

    /// The chrome around the island: captured frame, sidebar, top bar and
    /// the sidebar's toggle and resize controls.
    fn frame_chrome(
        &self,
        root: gpui::Stateful<gpui::Div>,
        layout: SidebarLayout,
        island: IslandFrame,
        content_frame: Option<crate::state::ContentFrame>,
        draft_open: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = &self.theme;
        let overview_cover = self.spaces_overview.read(cx).stage_opacity();
        root
            // Theme-picker puck / grain drags track the pointer through the
            // picker entity's own full-window capture layer (see
            // `ThemePickerView::render_drag_capture`) — no root-level
            // listeners needed here anymore.
            //
            // No root background: this overlay is transparent wherever it
            // paints no chrome — the pages (native layers BELOW it) and the
            // underlay's frame fill (below them) show through.
            //
            // Captured web-content frame, streamed by the host while a glass
            // overlay is open: painted into GPUI's own framebuffer at the
            // rect the host captured it from, so backdrop blur has real page
            // pixels to sample (a native layer below this surface is
            // invisible to the renderer). That rect is the page view's, not
            // the island's: with DevTools docked or a split, the page holds
            // only part of the island, and the island rect stretched it
            //. Painted below all chrome, and only while a glass
            // panel is on screen in THIS frame: the probes record during
            // prepaint, which finishes before any paint, so the frame that
            // closes the last panel also stops painting the page instead of
            // a stale page covering the island until the host's clear lands.
            .when_some(content_frame, |root, frame| {
                let glass = self.overlay_glass.clone();
                let page = frame.bounds;
                root.child(
                    div()
                        .debug_selector(|| "captured-page".into())
                        .absolute()
                        .left(page.origin.x)
                        .top(page.origin.y)
                        .w(page.size.width)
                        .h(page.size.height)
                        .child(
                            gpui::canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| {
                                    if glass.try_borrow().is_ok_and(|ui| ui.panel_on_screen()) {
                                        let mask = gpui::ContentMask { bounds };
                                        window.with_content_mask(Some(mask), |window| {
                                            window.paint_surface(frame.buffer_bounds(bounds), frame.buffer.clone());
                                        });
                                    }
                                },
                            )
                            .size_full(),
                        ),
                )
            })
            .children(self.render_sidebar_column(layout, cx))
            // Auto-hide peek hot-zone: a thin strip down the left edge that,
            // while the sidebar is hidden, reveals it on hover. Painted AFTER
            // the sidebar so it wins the hit-test only when the sidebar is
            // absent.
            .when(layout.autohide && !layout.peek, |root| {
                // Thin frame-colored grabber at the very left (the 8px the
                // content reserves in auto-hide); hovering it reflows the
                // full sidebar in. It sits in the frame region so its
                // mouse-moves reach GPUI.
                root.child(
                    div()
                        .id("sidebar-peek-zone")
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(8.0))
                        // No fill: the underlay's frame fill is behind it
                        //; this is a hit zone only.
                        .on_mouse_move(cx.listener(|this, _, _, cx| this.set_sidebar_peek(true, cx))),
                )
            })
            // While peeked, hide again once the pointer moves clear of the
            // reflowed sidebar (window-level tracking, like sidebar-resize).
            .when(layout.autohide && layout.peek, |root| {
                // Retract as the pointer nears the sidebar's right edge —
                // still inside the frame region (x < width), so this fires
                // reliably (moves past the edge into content aren't forwarded
                // to GPUI). A MouseExited (pointer into content) also retracts.
                root.on_mouse_move(
                    cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.position.x >= layout.real_width - px(6.0) {
                            this.set_sidebar_peek(false, cx);
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.set_sidebar_peek(false, cx)),
                )
            })
            // Top bar: frame gutter (loading pill) + URL strip, a child
            // entity (E4). The root keeps only the positioned wrapper — the
            // bar spans from the sidebar's right edge to the right frame
            // gutter, one gutter plus the recede plus one strip tall. The
            // wrapper's TOP is fixed at the frame's top: the gutter and its
            // loading pill never move,
            // and the STRIP alone rides the recede with the island (the
            // TopBar offsets it by `WindowState::peek_recede`). The wrapper
            // and the gutter have no fill and the strip rounds its own top
            // corners: the underlay's frame fill is behind all of it, so the
            // two corner notches simply show the frame.
            .child(
                div()
                    .absolute()
                    .left(island.left)
                    .top(px(0.0))
                    .right(island.edge)
                    .h(island.frame_edge + island.recede + island.bar_height)
                    .child(self.top_bar.clone())
                    .children(draft_open.then(|| {
                        div()
                            .absolute()
                            .inset_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    })),
            )
            // Sidebar control lives beside the traffic lights, not inside the
            // active space header. The lights and this button form ONE fixed
            // cluster on a shared horizontal axis: the host pins the lights
            // at left inset 16 / y-center 18 (PositionTrafficLights in
            // tangent_browser_view_mac.mm — the 16px puts the close button's
            // left edge on the sidebar's CONTENT axis, not the 8px frame
            // edge; the 18 is this box's center: 26px at top 5). The button
            // sits just right of the zoom button (cluster right edge ≤ 78
            // across macOS versions at the 16px inset) with the lights' own
            // inter-button gap. While the sidebar is COLLAPSED both the
            // lights (host-hidden for content bounds x <= 8 — the same
            // report that covers the x==0 fullscreen case) and this button
            // disappear; the expand affordance moves inline into the top
            // bar's nav cluster (top_bar.rs "sidebar-expand").
            // The Spaces stage starts at the Library rail's edge, which this
            // button straddles: it fades out as the stage fades in, so no
            // sliver of it shows at the stage's edge.
            .when(!layout.collapsed && overview_cover < 1.0, |root| {
                root.child(
                    div()
                        .id("sidebar-toggle")
                        .opacity(1.0 - overview_cover)
                        // Pressable by a screen reader. Not a Tab stop: ⌘S is
                        // its keyboard, and a stop here would sit at the END
                        // of the chrome's walk, after the last tab.
                        .role(gpui::Role::Button)
                        .aria_label("Hide sidebar")
                        .on_a11y_action(
                            gpui::AccessibleAction::Click,
                            components::a11y_press(cx, |this, _, cx| {
                                this.toggle_sidebar_animated(cx)
                            }),
                        )
                        .group("sidebar-toggle")
                        .absolute()
                        .left(px(84.0))
                        .top(px(5.0))
                        .size(px(26.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme.radius.sm)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.surface_hover))
                        // Held in the same frame as the press, like the
                        // traffic lights beside it.
                        .active(|s| s.bg(theme.surface_active))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.toggle_sidebar_animated(cx)),
                        )
                        .child(
                            crate::icons::icon(
                                crate::icons::PANEL_LEFT,
                                px(15.0),
                                theme.text_muted,
                            )
                            .group_hover("sidebar-toggle", |s| s.text_color(theme.text_secondary)),
                        )
                        // Drag-zone probe: the control cluster's right/bottom
                        // edges (traffic lights + this button share the row)
                        // bound the sidebar-top drag zone; cleared by the
                        // render-side flag write while collapsed.
                        .child(drag_regions::drag_region_probe(
                            self.drag_regions.clone(),
                            drag_regions::DragProbe::ToggleButton,
                        )),
                )
            })
            // Sidebar resize handle: a 12px strip straddling the island's
            // left edge (6px each side), painted after the sidebar children
            // so it wins the hit test at the edge. Hidden while collapsed.
            // The width MUST match the host's SetSidebarResizeZoneGpuiMac
            // zone: the island half is only reachable because the host
            // NSView claims that zone in hitTest and forwards the raw press
            // here — without the claim, island-side presses die in the web
            // view (the old 1-in-5 dead-drag bug).
            .when(!layout.collapsed && !layout.animating, |root| {
                root.child(
                    div()
                        .id("sidebar-resize-handle")
                        .absolute()
                        .left(layout.width - px(6.0))
                        .top_0()
                        .bottom_0()
                        .w(px(12.0))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.begin_sidebar_resize(cx);
                            }),
                        ),
                )
            })
    }

    /// Landing, with its arrival clock, while the space is empty.
    fn landing_layer(
        &mut self,
        empty_state: bool,
        draft_open: bool,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.sync_landing_arrival(empty_state, draft_open, cx);
        (empty_state && !draft_open).then(|| self.render_landing(sidebar_width).into_any_element())
    }

    /// Landing's arrival clock: stamped on the edge into the empty state,
    /// kept running until the field settles.
    fn sync_landing_arrival(&mut self, empty_state: bool, draft_open: bool, cx: &mut Context<Self>) {
        if empty_state && !self.prev_empty_state {
            self.landing_clock.stamp(cx);
        }
        self.prev_empty_state = empty_state;
        if empty_state && !draft_open {
            // 16ms arrival clock, alive until the field settles (<400ms).
            let arriving = self.landing_clock.progress(400.0) < 1.0;
            if arriving {
                self.landing_clock
                    .ensure_running(cx, |frame| frame.landing_clock.progress(400.0) < 1.0);
                // The embedded host owns frame delivery. During cold startup
                // GPUI's timer task may not receive its first poll until a
                // dirty frame already exists; if the arrival begins at zero
                // opacity, relying only on that task can strand Landing on a
                // transparent first frame. Keep the entity dirty directly
                // while the bounded arrival is live. The host tick advances
                // it and this stops after 400 ms.
                cx.notify();
            } else {
                self.landing_clock.stop();
            }
        } else {
            self.landing_clock.stop();
        }
    }

    /// The icon picker's target is WindowState's; its motion follows it,
    /// and it leaves showing the target it had.
    fn sync_icon_picker(&mut self, cx: &mut Context<Self>) {
        let icon_target = self.state.borrow().icon_picker_target().cloned();
        self.icon_picker_presence.set(icon_target.is_some(), cx, |frame: &Self| &frame.icon_picker_presence);
        if icon_target.is_some() {
            self.icon_picker_shown = icon_target;
        }
        if !self.icon_picker_presence.is_mounted() {
            self.icon_picker_shown = None;
        }
    }

    /// Every chrome overlay above the page and its owned surfaces, ending
    /// with the two assemblers that must paint last.
    fn overlay_layers(
        &mut self,
        mut root: gpui::Stateful<gpui::Div>,
        draft_open: bool,
        tab_drag: Option<&crate::state::TabDrag>,
        drag_over_favorites: bool,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        // Command palette: a child entity that renders Empty while closed,
        // unconditionally mounted at the palette's z-position (over the
        // landing page, under the theme picker).
        if !draft_open {
            root = root.child(self.palette.clone());
        }

        // Space theme picker: a child entity that renders Empty while closed,
        // so it is unconditionally mounted at the picker's z-position.
        root = root.child(self.theme_picker.clone());

        self.sync_icon_picker(cx);
        if self.icon_picker_presence.is_mounted() {
            root = root.child(self.render_space_icon_picker(cx));
        }

        if self.site_menu.is_visible() {
            root = root.child(self.render_site_menu(cx));
        }
        if let Some(page) = self.extension_popup {
            root = root.child(self.render_extension_popup(page, cx));
        }

        if self.profile_creation.borrow().is_open() {
            root = root.child(self.render_profile_creation_sheet(cx));
        }
        if self.rebind_notice.is_some() {
            root = root.child(self.render_rebind_notice(cx));
        }

        // History browse panel (palette's bigger sibling): a child entity
        // that renders Empty while closed, mounted unconditionally at the
        // panel's z-position; its open bloom rides the entity's own clock.
        root = root.child(self.history_panel.clone());

        // Drag ghost: a floating favicon+title pill trailing the pointer while
        // a tab drag is past the threshold. Offset from the cursor so it never
        // sits under it (the pointer must keep hitting rows and drop zones).
        if let Some(drag) = tab_drag.filter(|drag| drag.active) {
            // Tile form over the favorites zone for every source that can
            // live there: a Today row previews the tile it would pin into,
            // and a favorite dragged OUT morphs to the row (tab) ghost —
            // dragging back over the zone morphs it back. Saved rows keep the row form even over the zone (the
            // promote-to-favorite drop reads fine as a row).
            let as_tile = drag_over_favorites
                && matches!(
                    drag.source,
                    crate::state::DragSource::List
                        | crate::state::DragSource::Favorites
                        | crate::state::DragSource::SavedFavorite
                );
            // §3.3: morph between row and tile over 120ms when the zone flips
            // (the drag already repaints every frame — this is the clock).
            if as_tile != self.prev_as_tile {
                self.ghost_morph = Some((std::time::Instant::now(), as_tile));
                self.prev_as_tile = as_tile;
            }
            let tile_ness = match self.ghost_morph {
                Some((started, target)) => {
                    let t = motion_progress(started, 120.0, cx.reduce_motion());
                    let eased = eased_out_cubic(t);
                    if target { eased } else { 1.0 - eased }
                }
                None => {
                    if as_tile {
                        1.0
                    } else {
                        0.0
                    }
                }
            };
            root = root.child(self.render_drag_ghost(
                drag,
                sidebar_width,
                tile_ness,
                cx.reduce_motion(),
            ));
        } else {
            self.ghost_morph = None;
            self.prev_as_tile = false;
            // A dropped reorder waiting on the host: its ghost stays where it
            // was let go until the pushed order shows the move, and then
            // hands over to the row (the sidebar settles it) in this frame.
            let waiting = {
                let mut ui = self.drag_ui.borrow_mut();
                let state = self.state.borrow();
                let now_at = ui.landing.as_ref().map(|landing| {
                    state.active_space_id.and_then(|id| {
                        state.today_tabs(id).position(|tab| tab.key == landing.key)
                    })
                });
                match now_at {
                    // The row is gone (closed meanwhile): nothing to land.
                    Some(None) => ui.landing = None,
                    Some(Some(ix)) => {
                        if let Some(landing) = ui.landing.as_mut()
                            && ix != landing.from
                        {
                            landing.applied = true;
                        }
                    }
                    None => {}
                }
                ui.landing
                    .as_ref()
                    .filter(|landing| !landing.applied)
                    .map(|landing| landing.drag.clone())
            };
            if let Some(drag) = waiting {
                root = root.child(self.render_drag_ghost(
                    &drag,
                    sidebar_width,
                    0.0,
                    cx.reduce_motion(),
                ));
            }
        }

        // Window-drag dead zones: keep the assembler after every drag probe so
        // it sees this frame's bounds. It computes the zones, dedups, and pushes
        // `HostEvent::WindowDragZones` (deferred-FIFO) on change.
        root = root.child(drag_regions::drag_zone_assembler(
            self.drag_regions.clone(),
            self.drag_ui.clone(),
            self.bridge.clone(),
        ));
        // Must remain the last child, after every supported panel's probe.
        root = root.child(overlay_glass::assembler(
            self.overlay_glass.clone(),
            self.bridge.clone(),
        ));
        root
    }
}

impl Render for BrowserFrame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI's test mode draws every dirty window on each effect flush,
        // which a host with the overlay live never does. The gate's Secant
        // driver takes the whole tree away so no fact can come from a render.
        #[cfg(all(test, feature = "secant-overlay"))]
        if self.render_nothing {
            return div().id("browser-frame");
        }
        // Record the backing scale before anything builds a backdrop: the
        // grain tile must land one texel per DEVICE pixel, and the
        // renderers that draw it hold no Window.
        crate::components::set_scale_factor(window.scale_factor());
        // Render-time motion state goes first, before any other borrow.
        self.sync_site_menu(cx);
        // Native overlay glass follows the frontmost glass panel: reset the
        // probe slot once per render; paint repopulates it, last panel wins.
        self.overlay_glass.borrow_mut().begin_frame();
        // Drop zones are facts of the frame that paints them: forget the last
        // frame's, this paint's probes record what is on screen.
        let refuses_durable = self.state.borrow().seal.refuses_durable();
        self.drag_ui.borrow_mut().zones.begin_frame(refuses_durable);
        let FrameAdvance {
            viewport_size,
            sidebar_width,
            ghost,
            peeks,
            peek_recede,
            empty_state,
            fullscreen,
            content_frame,
            peek_motion,
            draft_open,
            tab_drag,
            drag_over_favorites,
            theme,
            layout,
            island,
        } = self.advance_frame(window, cx);
        let (island_left, island_edge, bar_height) = (island.left, island.edge, island.bar_height);

        // HTML5 fullscreen: paint NOTHING — no sidebar, strip, or Peek card.
        // The reported content rect is the whole window
        // (report_page_layout returns full-window while fullscreen), so
        // the web content fills the screen; the underlay paints nothing
        // either. Keep focus + key routing so Escape/F exit fullscreen reach
        // the page.
        if fullscreen {
            // Fullscreen paints no chrome and skips the drag-zone assembler
            // below — push the zones empty (deduped) so no host-claimed rect
            // can steal clicks over the fullscreen content.
            drag_regions::push_drag_zones(&self.drag_regions, &self.bridge, Vec::new(), drag_regions::GeometrySource::Gpui);
            return self.chrome_focus_actions(
                div()
                    .id("browser-frame")
                    .size_full()
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(Self::on_key_down)),
                cx,
            );
        }

        let root = self.chrome_focus_actions(self.frame_root(cx), cx);
        let mut root = self.frame_chrome(root, layout, island, content_frame, draft_open, cx);

        if draft_open {
            // The viewport previews the draft space itself: no page card at
            // all, only the draft theme's own frame, full-bleed and at its
            // resolved glass strength. The underlay paints that frame and no
            // island plate while the draft's layout lease is held
            // (frame/underlay.rs), the top bar paints no strip (top_bar.rs),
            // and the host-side draft visibility effect suppresses the
            // committed WebContents, so nothing of the previous page shows.
            // This layer only keeps clicks off the page underneath.
            root = root.child(
                div()
                    .absolute()
                    .left(island_left)
                    .right(island_edge)
                    .top(island_edge + bar_height)
                    .bottom(island_edge)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
            );
        } else if let Some(ghost) = ghost {
            root = root.child(self.render_ghost(
                ghost.target,
                &ghost.title,
                ghost.favicon_png.as_ref(),
                sidebar_width,
                bar_height,
                cx,
            ));
        }
        // ONE full piece across the strip, every frame.
        // It used to be cut out over the card's x-span whenever the card's
        // rect touched the strip row, from the era when the Peek page sat
        // BELOW this overlay and the scrim landed on it; the page layer is
        // above the overlay now and the card's bar and plate are
        // opaque, so nothing painted under the card is visible — while the
        // cut-out left the original URL bar bare ABOVE a card whose top was
        // inside the row.
        if let Some(scrim) = peek_strip_scrim(&theme, sidebar_width, f32::from(viewport_size.width), peek_recede) {
            root = root.child(scrim.gpui());
        }
        if let Some(peek) = peeks
            && peek_motion.card_visible
        {
            // The growth clock was armed (and `peek_motion` read) above,
            // beside the presentation report, so the card and the reported
            // presented rect are the same frame's value. During the recede's
            // lead the card is not painted at all.
            let settled = self.state.borrow().peek_card_rect();
            root = root.child(self.render_peek_overlay(peek, settled, peek_motion, cx));
        }
        if let Some(landing) = self.landing_layer(
            empty_state,
            draft_open,
            sidebar_width,
            cx,
        ) {
            root = root.child(landing);
        }

        // The docked DevTools dividers sit in the gaps between pages and
        // their DevTools: over the island, under everything that covers it.
        root = root.child(self.render_devtools_dividers(cx));
        // Library · Spaces covers the page; mounted before the surface layer
        // so its claim probe paints ahead of that layer's claim assembler.
        root = root.child(self.spaces_overview.clone());
        // Owned surfaces (permission prompts and the like) belong to the
        // page: over it, under every chrome overlay.
        let root = root.child(self.render_surfaces(window, cx));
        // An agent's cursor, target and caret on this window's tab: paint
        // only, over the page and its surfaces, under every chrome overlay.
        let root = root.child(agent_overlay::layer(&self.state.borrow(), &self.theme));
        self.overlay_layers(
            root,
            draft_open,
            tab_drag.as_ref(),
            drag_over_favorites,
            sidebar_width,
            cx,
        )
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
    Web(Option<gpui::Hsla>),
    Glass,
}

pub(super) fn page_card_surface(theme: &Theme, surface: PageCardSurface) -> gpui::Hsla {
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
        let white = gpui::white();
        let black = gpui::black();
        let page = gpui::hsla(0.6, 0.5, 0.5, 1.0);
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
        let first = gpui::Rgba::from(peek_plate_color(Some(white), None, Some(0.0)));
        let dimmed = 1.0 - PEEK_SNAPSHOT_DIM;
        assert!((first.r - dimmed).abs() < 0.01 && (first.g - dimmed).abs() < 0.01);
        let on_black = gpui::Rgba::from(peek_plate_color(Some(black), None, Some(0.0)));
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
        let done = gpui::Rgba::from(peek_plate_color(Some(white), None, Some(0.45)));
        assert!(done.r < 0.01 && done.g < 0.01, "faded: black");
        let mid = gpui::Rgba::from(peek_plate_color(Some(white), None, Some(0.2)));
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
        assert_eq!(hsla_to_argb(gpui::white()), 0xFFFF_FFFF);
        assert_eq!(hsla_to_argb(gpui::black()), 0xFF00_0000);
        assert_eq!(hsla_to_argb(gpui::black().alpha(0.0)), 0x0000_0000);
        assert_eq!(hsla_to_argb(gpui::hsla(0.0, 1.0, 0.5, 1.0)), 0xFFFF_0000);
        assert_eq!(
            hsla_to_argb(gpui::hsla(1.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_FF00
        );
        assert_eq!(
            hsla_to_argb(gpui::hsla(2.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_00FF
        );
        // Mid grey at half alpha: every channel rounds, none truncates
        // (0.5 * 255 = 127.5 -> 128), and the alpha is NOT multiplied in.
        assert_eq!(hsla_to_argb(gpui::hsla(0.0, 0.0, 0.5, 0.5)), 0x8080_8080);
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
