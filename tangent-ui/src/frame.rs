//! The per-window GPUI view (sidebar, URL bar, command palette) and the
//! window registry.
//!
//! Rendering reads the global [`BrowserState`] plus this window's
//! [`WindowState`]; any FFI mutation calls [`notify_window`]/[`notify_all_windows`]
//! so GPUI redraws on the next host frame tick.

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
    BROWSER, ContentBoundsCallback, EventCallback, PaletteMode, PeekSnapshot, PickerDrag,
    WindowState,
};
use crate::theme::{Appearance, SpaceTheme, Theme};
use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, AnimationExt, App, AppContext, Application, ApplicationHandle, Bounds, Context,
    ElementId, Entity, FocusHandle, Image, ImageFormat, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled,
    Transformation, Window, WindowBounds, WindowHandle, WindowOptions, div, img, percentage, px,
};
use gpui_component::input::{InputEvent, InputState};

mod anim;
mod drag;
mod drag_regions;
mod history;
mod landing;
mod library;
mod menus;
mod overlay_glass;
mod palette;
mod sections;
mod sidebar;
mod space_ftux;
mod spaces;
mod swipe;
mod theme_picker;
mod top_bar;

pub(crate) use anim::{AnimClock, eased_out_cubic};
pub(crate) use space_ftux::ProfileCreationTarget;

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
    /// FIFO: deferred work and deferred host events share this queue so their
    /// relative order is exactly the order they were produced in. (An earlier
    /// Vec + pop() drain was LIFO, which reversed event order.)
    static DEFERRED_HOST_WORK: RefCell<std::collections::VecDeque<Box<dyn FnOnce()>>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}

pub(crate) struct DispatchGuard;

impl DispatchGuard {
    pub(crate) fn enter() -> DispatchGuard {
        DISPATCH_DEPTH.with(|depth| depth.set(depth.get() + 1));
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
        if depth == 0 {
            // Drain queued work now that GPUI's borrow is released. Work may
            // queue more work (guarded again inside), so loop.
            loop {
                let next = DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().pop_front());
                match next {
                    Some(work) => work(),
                    None => break,
                }
            }
        }
    }
}

/// Run now when safe, or queue until the current GPUI dispatch unwinds.
pub(crate) fn run_or_defer(work: impl FnOnce() + 'static) {
    if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
        DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push_back(Box::new(work)));
    } else {
        work();
    }
}

#[derive(Clone)]
pub struct WindowEntry {
    pub window: Rc<EmbeddedWindowInner>,
    pub gpui_window: WindowHandle<BrowserFrame>,
    pub state: Rc<RefCell<WindowState>>,
    pending_repaint: PendingRepaint,
}

/// A coalescing, lossless repaint settle budget shared by every clone of a
/// window entry. Host state setters can run while GPUI foreground work already
/// owns the app's `RefCell`; recording intent here avoids re-entering that
/// borrow. A short tail also guarantees that render-time animations reach
/// their stable frame when the embedded executor misses its first cold-start
/// timer wakeup.
#[derive(Clone, Default)]
struct PendingRepaint(Rc<std::cell::Cell<u8>>);

impl PendingRepaint {
    // The host ticks at 120 Hz. 64 accepted frames cover 533 ms, longer than
    // the chrome's longest startup/transition animation (400 ms).
    const SETTLE_FRAMES: u8 = 64;

    fn request(&self) {
        self.0.set(self.0.get().max(Self::SETTLE_FRAMES));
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

pub(crate) fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    // Hold a DispatchGuard across the app.update so DISPATCH_DEPTH > 0 for its
    // whole duration. Without this, a host-initiated push that runs OUTSIDE a
    // GPUI dispatch (e.g. TabStripModel/session-restore calling
    // window_close_palette) enters app.update at depth 0; if that update's
    // send_event makes the host synchronously call another push FFI
    // (palette_closed -> StopPaletteAutocomplete -> set_palette_suggestions),
    // run_or_defer would see depth 0 and re-enter app.update -> the AppCell is
    // already borrowed -> abort. With the guard, the re-entrant push defers and
    // drains after this update unwinds. The GPUI_APP borrow is released before
    // the guard drops, so the drain re-borrows GPUI_APP cleanly.
    let _guard = DispatchGuard::enter();
    GPUI_APP.with(|slot| {
        let slot = slot.borrow();
        slot.as_ref().map(|(app, _)| app.update(f))
    })
}

/// Redraw one window on its next frame tick.
pub fn notify_window(entry: &WindowEntry) {
    // Do not call ApplicationHandle::update here. Host setters can be reached
    // from a nested native run loop while GPUI's foreground executor already
    // holds the AppCell borrow. The old immediate update panicked, the FFI
    // firewall swallowed it, and the dirty state was then never painted.
    // The 120 Hz host frame tick consumes this latch once the app is free.
    entry.pending_repaint.request();
}

/// Toggle a window's sidebar through its BrowserFrame so keyboard/host toggles
/// use the same animated path as the visible chrome control.
pub fn toggle_sidebar(entry: &WindowEntry) {
    let handle = entry.gpui_window;
    run_or_defer(move || {
        with_app(|cx| {
            handle
                .update(cx, |frame, _, cx| frame.toggle_sidebar_animated(cx))
                .ok();
        });
    });
}

/// Redraw every window (global state changed).
pub fn notify_all_windows() {
    WINDOWS.with(|windows| {
        for entry in windows.borrow().entries() {
            entry.pending_repaint.request();
        }
    });
}

/// Prepare one host-driven frame without ever re-entering GPUI's AppCell.
///
/// Returns `false` only when GPUI foreground work currently owns the app. The
/// host should treat that as a skipped tick (the window is still alive) and
/// retry normally. A pending repaint is cleared only after `cx.notify()` was
/// accepted, so contention cannot lose the dirty edge.
pub fn prepare_window_frame(entry: &WindowEntry) -> bool {
    let gpui_window = entry.gpui_window;
    let pending_repaint = entry.pending_repaint.clone();
    let should_notify = pending_repaint.is_pending();

    // Cover the successful app update with the same dispatch guard as every
    // other host->GPUI entry. The AppCell borrow made by try_update is released
    // before this guard drops and drains any re-entrant host work.
    let _guard = DispatchGuard::enter();
    GPUI_APP.with(|slot| {
        let slot = slot.borrow();
        let Some((app, _)) = slot.as_ref() else {
            return false;
        };
        app.try_update(|cx| {
            let accepted = !should_notify || gpui_window.update(cx, |_, _, cx| cx.notify()).is_ok();
            pending_repaint.finish_attempt(accepted);
        })
        .is_ok()
    })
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
    content_bounds_callback: Option<ContentBoundsCallback>,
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
        content_bounds_callback,
    )));
    if sealed_ephemeral {
        state.borrow_mut().prepare_incognito_boundary();
    }

    let entry = GPUI_APP.with(|app_slot| -> Result<WindowEntry, String> {
        let mut app_slot = app_slot.borrow_mut();
        if app_slot.is_none() {
            let platform = TangentPlatform::new();
            let app = Application::with_platform(platform.clone())
                .with_assets(crate::icons::IconAssets)
                .run_embedded(|cx| {
                    gpui_component::init(cx);
                    bind_host_translated_input_keys(cx);
                    // init defaults the component theme to LIGHT; our chrome
                    // is dark — without this the Input caret/selection render
                    // near-black on the dark palette.
                    gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
                });
            *app_slot = Some((app, platform));
        }
        let (app, platform) = app_slot.as_ref().expect("initialized above");

        platform.set_next_parent_view(parent_view, scale_factor);

        let state_for_view = state.clone();
        let gpui_window = app.update(|cx: &mut App| {
            cx.open_window(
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
                },
                move |window, cx| {
                    let focus_handle = cx.focus_handle();
                    cx.new(|cx| {
                        let bridge = HostBridge {
                            state: state_for_view.clone(),
                        };
                        let initial_theme = if sealed_ephemeral {
                            Theme::resolve(&crate::theme::INCOGNITO_PRESET.space_theme())
                        } else {
                            Theme::default_dark()
                        };
                        let theme_shared = Rc::new(RefCell::new(initial_theme.clone()));
                        let overlay_glass =
                            Rc::new(RefCell::new(overlay_glass::OverlayGlassUi::default()));
                        // BrowserFrame owns the ephemeral create-space command
                        // controller. Children receive only a shared view/edit
                        // reference; it never enters WindowState/BROWSER.
                        let space_draft =
                            Rc::new(RefCell::new(space_ftux::SpaceDraftController::default()));
                        let profile_creation = Rc::new(RefCell::new(
                            space_ftux::ProfileCreationController::default(),
                        ));
                        // Child entities get the shared window state, the
                        // shared theme cell, and a bridge clone — never the
                        // root entity handle (root→child updates only).
                        let theme_picker = cx.new(|_| {
                            theme_picker::ThemePickerView::new(
                                state_for_view.clone(),
                                theme_shared.clone(),
                                bridge.clone(),
                                overlay_glass.clone(),
                                space_draft.clone(),
                            )
                        });
                        // Live picker edits mutate the active space's theme
                        // directly; the frame re-resolves its chrome tokens on
                        // render, so it must repaint on the picker's Edited
                        // events (a child notify alone doesn't dirty the root).
                        let theme_picker_subscription = cx.subscribe(
                            &theme_picker,
                            |_this: &mut BrowserFrame,
                             _picker,
                             _event: &theme_picker::ThemePickerEvent,
                             cx| {
                                cx.notify();
                            },
                        );
                        let history_panel = cx.new(|_| {
                            history::HistoryPanelView::new(
                                state_for_view.clone(),
                                theme_shared.clone(),
                                bridge.clone(),
                            )
                        });
                        let history_panel_subscription = cx.subscribe(
                            &history_panel,
                            |_this: &mut BrowserFrame,
                             _panel,
                             _event: &history::HistoryPanelEvent,
                             cx| {
                                cx.notify();
                            },
                        );
                        // The command palette owns the production text input
                        // (and its InputEvent subscription) plus the palette's
                        // mode/query/selection state and bloom clock.
                        let palette = cx.new(|cx| {
                            palette::PaletteView::new(
                                state_for_view.clone(),
                                theme_shared.clone(),
                                bridge.clone(),
                                overlay_glass.clone(),
                                window,
                                cx,
                            )
                        });
                        let palette_subscription = cx.subscribe_in(
                            &palette,
                            window,
                            |this: &mut BrowserFrame,
                             _palette,
                             event: &palette::PaletteEvent,
                             window,
                             cx| match event {
                                // Cross-region commands execute on the root
                                // (sidebar, history panel, library, clipboard).
                                palette::PaletteEvent::RunCommand(label) => {
                                    this.run_palette_command(label, window, cx)
                                }
                                // The root paints the New Tab button's active
                                // state — a child notify alone doesn't dirty it.
                                palette::PaletteEvent::Changed => cx.notify(),
                                palette::PaletteEvent::Closed => cx.notify(),
                            },
                        );
                        // Landing is a real page, so its production new-tab
                        // input is a separate child entity from the modal
                        // palette. It shares only the host event contract.
                        let landing_input = cx.new(|cx| {
                            landing::LandingInputView::new(
                                theme_shared.clone(),
                                bridge.clone(),
                                focus_handle.clone(),
                                window,
                                cx,
                            )
                        });
                        // Space identity search uses the same production input
                        // component as the command palette: native caret,
                        // selection, clipboard, cursor movement, and IME.
                        let icon_picker_input = cx.new(|cx| {
                            InputState::new(window, cx).placeholder("Search 1,500+ icons…")
                        });
                        let space_name_input =
                            cx.new(|cx| InputState::new(window, cx).placeholder("Space name…"));
                        let profile_name_input =
                            cx.new(|cx| InputState::new(window, cx).placeholder("Profile name…"));
                        let profile_name_input_subscription = cx.subscribe(
                            &profile_name_input,
                            |this: &mut BrowserFrame, _input, event, cx| match event {
                                InputEvent::Change => cx.notify(),
                                InputEvent::PressEnter { .. } => {
                                    this.submit_profile_creation(cx);
                                }
                                InputEvent::Focus | InputEvent::Blur => {}
                            },
                        );
                        let space_name_input_subscription = cx.subscribe(&space_name_input, {
                            let space_draft = space_draft.clone();
                            move |_this: &mut BrowserFrame, input, event, cx| match event {
                                InputEvent::Change => {
                                    let value = input.read(cx).value().to_string();
                                    space_draft.borrow_mut().edit(|draft| draft.name = value);
                                    cx.notify();
                                }
                                InputEvent::PressEnter { .. } => {
                                    _this.submit_space_draft(cx);
                                }
                                InputEvent::Focus | InputEvent::Blur => {}
                            }
                        });
                        let icon_picker_input_subscription = cx.subscribe(
                            &icon_picker_input,
                            |this: &mut BrowserFrame, input, event, cx| match event {
                                InputEvent::Change => {
                                    let value = input.read(cx).value().to_string();
                                    this.state.borrow_mut().icon_picker_query = value;
                                    cx.notify();
                                }
                                InputEvent::PressEnter { .. } => {
                                    if let Some(value) = this.first_filtered_space_icon() {
                                        this.choose_icon(&value, cx);
                                    }
                                }
                                InputEvent::Focus | InputEvent::Blur => {}
                            },
                        );
                        // The window-drag dead-zone probe cell (frame/
                        // drag_regions.rs): the top bar writes its cluster
                        // bounds, the sidebar its first-content top, the
                        // root the toggle-button bounds + per-frame flags;
                        // the root's last paint probe assembles and pushes.
                        let drag_regions: Rc<RefCell<drag_regions::DragRegionUi>> =
                            Rc::new(RefCell::new(drag_regions::DragRegionUi::default()));
                        let favicon_cache =
                            FaviconCache(Rc::new(RefCell::new(std::collections::HashMap::new())));
                        // The top bar owns the loading-pill clock and renders
                        // the gutter + URL strip; the root keeps only the
                        // positioned wrapper.
                        let top_bar = cx.new(|_| {
                            top_bar::TopBar::new(
                                state_for_view.clone(),
                                space_draft.clone(),
                                theme_shared.clone(),
                                bridge.clone(),
                                drag_regions.clone(),
                                favicon_cache.clone(),
                            )
                        });
                        let landing_input_subscription = cx.subscribe(
                            &landing_input,
                            |_this: &mut BrowserFrame,
                             _input,
                             _event: &landing::LandingInputEvent,
                             cx| {
                                // Landing's launcher/result projection follows
                                // the child-owned input query.
                                cx.notify();
                            },
                        );
                        // Window-aware subscription: opening the palette moves
                        // focus into its input, which needs `&mut Window`.
                        let top_bar_subscription = cx.subscribe_in(
                            &top_bar,
                            window,
                            |this: &mut BrowserFrame,
                             _bar,
                             event: &top_bar::TopBarEvent,
                             window,
                             cx| match event {
                                top_bar::TopBarEvent::OpenPalette => {
                                    this.open_palette(PaletteMode::Navigate, window, cx)
                                }
                                // The site-menu overlay stays root-owned
                                // (menus.rs); flip it here and mirror the new
                                // state back so the button renders held.
                                top_bar::TopBarEvent::ToggleSiteMenu => {
                                    this.toggle_site_menu(cx);
                                    let held = this.site_menu_open;
                                    this.top_bar
                                        .update(cx, |bar, cx| bar.set_site_menu_held(held, cx));
                                }
                                // The collapsed strip's inline expand button:
                                // same animated path as the chrome button.
                                top_bar::TopBarEvent::ToggleSidebar => {
                                    this.toggle_sidebar_animated(cx)
                                }
                            },
                        );
                        // The sidebar (E5a): rail + tab strip + sections +
                        // library + account. It shares the favicon decode
                        // cache with the root (menus.rs renders extension
                        // icons through `cached_image`) and reads the root's
                        // window-wide pointer tap through a shared cell (its
                        // own hitbox only covers the sidebar).
                        let last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>> =
                            Rc::new(std::cell::Cell::new(None));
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
                        let sidebar = cx.new(|_| {
                            SidebarView::new(
                                state_for_view.clone(),
                                theme_shared.clone(),
                                bridge.clone(),
                                favicon_cache.clone(),
                                last_mouse.clone(),
                                drag_ui.clone(),
                                swipe_ui.clone(),
                                drag_regions.clone(),
                                space_draft.clone(),
                                space_name_input.clone(),
                            )
                        });
                        // Window-aware subscription: opening the palette moves
                        // focus into its input, which needs `&mut Window`.
                        let sidebar_subscription = cx.subscribe_in(
                            &sidebar,
                            window,
                            |this: &mut BrowserFrame,
                             _sidebar,
                             event: &SidebarEvent,
                             window,
                             cx| match event {
                                SidebarEvent::OpenPalette(mode) => {
                                    this.open_palette(*mode, window, cx)
                                }
                                // The library displaces the history panel (a
                                // sibling entity) — the root delegate closes
                                // it first, then opens the library in the view.
                                SidebarEvent::OpenLibrary(section) => {
                                    this.open_library(*section, cx)
                                }
                                // Root-owned menus close BEFORE the host event
                                // is queued — same relative order as when the
                                // row lived on the root.
                                SidebarEvent::TabContextRequested { target } => {
                                    this.close_transient_ui(cx);
                                    this.emit(HostEvent::TabContextRequested {
                                        target: target.clone(),
                                    });
                                }
                                // The tab-drag state machine is root-owned
                                // (drag.rs, over the shared DragUi cell);
                                // rows hand the payload up.
                                SidebarEvent::BeginTabDrag {
                                    identity,
                                    title,
                                    url,
                                    favicon_png,
                                    source,
                                    position,
                                } => {
                                    this.begin_tab_drag(
                                        identity.clone(),
                                        title,
                                        url,
                                        favicon_png.clone(),
                                        *source,
                                        *position,
                                    );
                                    cx.notify();
                                }
                                SidebarEvent::OpenSpaceDraft => this.open_space_draft(window, cx),
                                SidebarEvent::CancelSpaceDraft => {
                                    this.discard_space_draft(cx);
                                }
                                SidebarEvent::SubmitSpaceDraft => this.submit_space_draft(cx),
                                SidebarEvent::OpenDraftIconPicker => this.open_icon_picker(
                                    crate::state::IconPickerTarget::Draft,
                                    window,
                                    cx,
                                ),
                                SidebarEvent::OpenDraftThemePicker => {
                                    this.open_theme_picker_for_draft(cx)
                                }
                                SidebarEvent::OpenNewProfile => {
                                    let draft_generation = this.space_draft.borrow().generation();
                                    if let Some(draft_generation) = draft_generation {
                                        this.open_profile_creation(
                                            space_ftux::ProfileCreationTarget::Draft {
                                                draft_generation,
                                            },
                                            window,
                                            cx,
                                        );
                                    }
                                }
                                SidebarEvent::RequestSpaceSwitch { space_id, source } => {
                                    this.request_space_switch(*space_id, *source, Some(cx))
                                }
                            },
                        );
                        BrowserFrame {
                            state: state_for_view.clone(),
                            drag_ui,
                            drag_regions,
                            overlay_glass,
                            bridge,
                            focus_handle,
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
                            sidebar,
                            space_draft,
                            profile_creation,
                            rebind_notice: None,
                            _subscriptions: vec![
                                theme_picker_subscription,
                                history_panel_subscription,
                                palette_subscription,
                                landing_input_subscription,
                                icon_picker_input_subscription,
                                space_name_input_subscription,
                                profile_name_input_subscription,
                                top_bar_subscription,
                                sidebar_subscription,
                            ],
                            slide_clock: AnimClock::new(),
                            sidebar_clock: AnimClock::new(),
                            theme_travel: None,
                            last_mouse,
                            favicon_cache,
                            // The swipe cell, shared with the sidebar view
                            // above (root = machine, view = sheet rendering).
                            swipe_ui,
                            swipe_clock: AnimClock::new(),
                            swipe_scroll_last: None,
                            swipe_armed: None,
                            landing_clock: AnimClock::new(),
                            prev_empty_state: false,
                            ghost_morph: None,
                            prev_as_tile: false,
                            site_menu_open: false,
                            extension_pending_id: None,
                            space_menu_pos: None,
                        }
                    })
                },
            )
            .map_err(|e| format!("failed to open embedded window: {e:?}"))
        })?;

        let window = platform
            .take_last_window()
            .ok_or_else(|| "platform did not record the opened window".to_string())?;

        Ok(WindowEntry {
            window,
            gpui_window,
            state,
            pending_repaint: PendingRepaint::default(),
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

    let target = entry.gpui_window;
    with_app(|cx| {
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
        let (callback, user_data) = {
            let state = self.state.borrow();
            (state.event_callback, state.user_data)
        };
        let Some(callback) = callback else {
            return;
        };
        let Ok(c_str) = std::ffi::CString::new(event_json) else {
            log::warn!("send_event: payload contains NUL, dropped: {event_json:?}");
            return;
        };
        // The deferred user_data pointer stays valid: the drain runs on this
        // same thread before control returns to the host, and the host only
        // invalidates it via destroy_window — which itself runs at depth 0,
        // after any pending drain.
        run_or_defer(move || {
            callback(user_data, c_str.as_ptr());
        });
    }
}

/// Content-keyed favicon/thumbnail Image cache for child entities (see
/// `BrowserFrame::image_cache` for the keying rationale). The palette view
/// owns one; root-rendered rows still go through `cached_image`.
#[derive(Clone)]
pub(crate) struct FaviconCache(
    pub(crate) Rc<RefCell<std::collections::HashMap<u64, std::sync::Arc<gpui::Image>>>>,
);

impl FaviconCache {
    /// A cached gpui Image for host-pushed PNG bytes, keyed by CONTENT hash.
    pub(crate) fn get_or_insert(&self, png: &std::sync::Arc<Vec<u8>>) -> std::sync::Arc<Image> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        png.as_slice().hash(&mut hasher);
        let key = hasher.finish();
        let mut cache = self.0.borrow_mut();
        if cache.len() > 512 {
            cache.clear();
        }
        cache
            .entry(key)
            .or_insert_with(|| {
                std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()))
            })
            .clone()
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
    /// Cloneable chrome→host event pipe; [`BrowserFrame::emit`] delegates
    /// here, and child entities split out of this view get their own clone.
    bridge: HostBridge,
    focus_handle: FocusHandle,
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
    /// closed). The frame delegates `toggle_theme_picker` to it and re-renders
    /// on its `Edited` events via `_subscriptions`.
    theme_picker: Entity<theme_picker::ThemePickerView>,
    /// The History browse panel, a child entity (E2 of the view
    /// decomposition): owns its open/search/selection state and its own
    /// open-bloom clock, and renders itself (Empty while closed). The frame
    /// delegates `open_history_panel` / key handling to it and re-renders on
    /// its `Closed` events via `_subscriptions`.
    history_panel: Entity<history::HistoryPanelView>,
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
    /// / zoom chip / reader toggle / site-menu button. The root keeps the
    /// positioned wrapper, routes its `OpenPalette` event to the palette
    /// sibling, and toggles the root-owned site-menu overlay on
    /// `ToggleSiteMenu` via `_subscriptions`.
    top_bar: Entity<top_bar::TopBar>,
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
    /// Last window-local pointer position, written (no notify) by the root's
    /// mouse-move tap — the root hitbox spans the window. Shared with the
    /// sidebar view, whose downloads hover pump uses it to EVICT the sheet
    /// when hover-false never fires (fast exits / teleporting synthetic
    /// pointers). A plain Cell, not entity state: position taps must not
    /// dirty anything.
    last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    /// Content-keyed Image decode cache, shared with the sidebar view (see
    /// [`FaviconCache`]). The root's remaining consumer is menus.rs
    /// (extension icons) via [`BrowserFrame::cached_image`].
    favicon_cache: FaviconCache,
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
    /// Tracks the previous frame's empty_state to detect the arrival edge.
    prev_empty_state: bool,
    /// Favorite drag morph: the flip Instant + target form (true = tile)
    /// when the drag ghost crosses into/out of the favorites zone. The drag's
    /// own per-frame notifies drive it — no task.
    ghost_morph: Option<(std::time::Instant, bool)>,
    /// The ghost's tile-ness last frame, to detect the favorites-zone flip.
    prev_as_tile: bool,
    site_menu_open: bool,
    /// Extension whose native popup is still loading. Keeping the source menu
    /// visible during this phase preserves a stable visual anchor.
    extension_pending_id: Option<String>,
    /// Space ellipsis popover anchor in window coordinates. Currently never
    /// set to `Some`: the space context menu is native (the host's
    /// ShowSpaceContextMenu, reached via `HostEvent::SpaceMenuRequested`), so
    /// the GPUI `render_space_menu` path is parked until an in-chrome menu
    /// replaces it.
    space_menu_pos: Option<gpui::Point<gpui::Pixels>>,
}

impl BrowserFrame {
    /// The one way chrome talks to the host: typed event in, JSON on the
    /// wire, delivery deferred to dispatch exit. Delegates to [`HostBridge`].
    pub(crate) fn emit(&self, event: crate::host_event::HostEvent) {
        self.bridge.emit(event);
    }

    #[allow(dead_code)]
    fn send_event(&self, event_json: &str) {
        self.bridge.send_event(event_json);
    }

    /// A cached gpui Image for host-pushed PNG bytes — the [`FaviconCache`]
    /// shared with the sidebar view. Root-side consumer: menus.rs
    /// (extension icons).
    pub(super) fn cached_image(&self, png: &std::sync::Arc<Vec<u8>>) -> std::sync::Arc<Image> {
        self.favicon_cache.get_or_insert(png)
    }

    pub fn close_transient_ui(&mut self, cx: &mut Context<Self>) {
        let tab_open = self.state.borrow_mut().tab_menu.take().is_some();
        let was_open = tab_open || self.site_menu_open || self.space_menu_pos.is_some();
        self.site_menu_open = false;
        self.extension_pending_id = None;
        self.space_menu_pos = None;
        if was_open {
            // Every close path funnels through here, so this is the one place
            // the top bar's site-menu held mirror needs a `false` write.
            self.top_bar
                .update(cx, |bar, cx| bar.set_site_menu_held(false, cx));
            self.emit(HostEvent::TransientUiClosed);
            cx.notify();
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

    fn render_peek_overlay(
        &self,
        peek: PeekSnapshot,
        bounds: (i32, i32, i32, i32, i32),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme.clone();
        let (x, y, width, height, radius) = bounds;
        let title = if peek.title.is_empty() {
            peek.url.clone()
        } else {
            peek.title.clone()
        };
        let close_target = peek.clone();
        let promote_target = peek.clone();
        let favicon = peek.favicon_png.as_ref().map(|png| self.cached_image(png));
        div()
            .id(ElementId::Name(
                format!("peek-overlay-{}", peek.generation).into(),
            ))
            .absolute()
            .left(px(x as f32))
            .top(px(y as f32))
            .w(px(width as f32))
            .h(px(height as f32))
            .rounded(px(radius as f32))
            .border_1()
            .border_color(theme.border)
            .shadow(theme.panel_shadow())
            .overflow_hidden()
            .child(
                div()
                    .h(px(42.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .px(theme.space.md)
                    .bg(theme.palette_bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        components::FaviconSlot::new(
                            &theme,
                            ElementId::Name(
                                format!("peek-overlay-loader-{}", peek.generation).into(),
                            ),
                        )
                        .image(favicon)
                        .loading(peek.is_loading)
                        .gutter(false),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(div().truncate().text_color(theme.text_primary).child(title))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme.text.url_text)
                                    .text_color(theme.text_muted)
                                    .child(peek.url.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("peek-promote-{}", peek.generation).into(),
                            ))
                            .size(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.emit(Self::peek_event(&promote_target, true));
                                }),
                            )
                            .child(crate::icons::icon(
                                crate::icons::EXTERNAL,
                                px(14.0),
                                theme.text_secondary,
                            )),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(
                                format!("peek-dismiss-{}", peek.generation).into(),
                            ))
                            .size(px(28.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.emit(Self::peek_event(&close_target, false));
                                }),
                            )
                            .child(crate::icons::icon(
                                crate::icons::X,
                                px(14.0),
                                theme.text_secondary,
                            )),
                    ),
            )
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A create-space draft owns Escape before every child interception:
        // discard the command plus its icon/theme/profile overlays as one
        // lifecycle.
        if event.keystroke.key.as_str() == "escape" && self.space_draft.borrow().is_open() {
            self.discard_space_draft(cx);
            return;
        }
        if event.keystroke.key.as_str() == "escape" && self.profile_creation.borrow().is_open() {
            // Chromium profile creation is not cancellable. Closing only
            // abandons this rebind-sheet generation; any late profile stays
            // created and its callback cannot target this window command.
            self.close_profile_creation(cx);
            return;
        }
        // Inline rename (space OR tab) intercepts keys while active (the palette
        // is Closed then, so this must precede the palette early-return). The
        // host routes keys to GPUI for the duration (gpui_wants_keys_).
        let renaming = {
            let s = self.state.borrow();
            s.rename_space.is_some() || s.rename_tab.is_some() || s.rename_saved.is_some()
        };
        if renaming {
            // The rename editors render inside the sidebar view; the buffers
            // stay host-seeded WindowState, so the root decides (above) and
            // the view edits.
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.handle_rename_key(event, cx));
            return;
        }
        if self.state.borrow().icon_picker_target.is_some() {
            self.handle_icon_picker_key(event, window, cx);
            return;
        }
        // History browse panel owns keys while open.
        if self.history_panel.read(cx).is_open() {
            self.history_panel
                .update(cx, |panel, cx| panel.handle_key(event, cx));
            return;
        }
        // Downloads library panel owns keys while open (its search state
        // lives on the sidebar view).
        if self.sidebar.read(cx).downloads_panel_open() {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.handle_downloads_key(event, cx));
            return;
        }
        // Command palette owns keys while open (⎋ / ↑↓ arming; text editing
        // is the gpui-component input's, reached via dispatch_keystroke).
        if self.palette.read(cx).is_open() {
            self.palette
                .update(cx, |palette, cx| palette.handle_key(event, cx));
            return;
        }
        // Peek's Escape / Cmd-W / Cmd-O sit BELOW every
        // surface above that already owns keys. An attached Peek must not
        // swallow the Escape that cancels a rename, discards a space draft,
        // or closes the palette -- those own the keyboard while open, and a
        // Peek can be attached under any of them.
        let peek = {
            let state = self.state.borrow();
            state.peek.clone()
        };
        if let Some(peek) = peek {
            let key = event.keystroke.key.as_str();
            let platform = event.keystroke.modifiers.platform;
            if key == "escape" || (platform && (key == "w" || key == "o")) {
                self.emit(Self::peek_event(&peek, platform && key == "o"));
                return;
            }
        }
        if self.landing_input.read(cx).is_focused() && event.keystroke.key.as_str() == "escape" {
            self.landing_input
                .update(cx, |input, cx| input.release_focus(window, cx));
        }
    }
}

/// Stacked children painting one region's slice of the window-space frame
/// gradient ([`Theme::frame_fill_stack`] for `[y0, y1]`): fill a `flex_col`
/// container with these (each child grows by its slice weight from a zero
/// basis). Shared by every full-height frame region outside the sidebar's
/// own backdrop — the right edge strip, the auto-hide peek strip, and the
/// sidebar's library-slide card — so they all resolve the exact colors the
/// sidebar column paints at the same window-y.
pub(crate) fn frame_fill_children(
    theme: &Theme,
    y0: gpui::Pixels,
    y1: gpui::Pixels,
    window_height: gpui::Pixels,
) -> impl Iterator<Item = impl IntoElement + use<>> + use<> {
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

/// The page-card shadow's clip-band geometry: four window-space rects
/// tiling the frame region around the island EXACTLY, in the order above /
/// below / left of / right of the island. Pure math, factored out of `render`
/// so the invariants are unit-tested (`island_shadow_band_tests`):
///
/// - no gap — a gap is a side with missing falloff (the "no shadow on the
///   left" QA bug was the renderer dropping band carriers, but a band-math
///   gap would present identically);
/// - no overlap — an overlapped region would paint the falloff twice and
///   read as a darker seam;
/// - never inside the island rect — its interior is the transparent content
///   hole, and shadow painted there tints the page.
///
/// The above/below bands span the full frame width so each corner's falloff
/// belongs to exactly one band; the left/right bands hand over to them
/// precisely at the island's top/bottom edges.
///
/// The `island` rect the renderer passes is [`island_shadow_surface`] — the
/// complete page card, from the top of its URL strip through content.
pub(crate) fn island_shadow_bands(
    viewport: gpui::Size<gpui::Pixels>,
    island: gpui::Bounds<gpui::Pixels>,
) -> [gpui::Bounds<gpui::Pixels>; 4] {
    let clamp = |v: gpui::Pixels| px(f32::from(v).max(0.0));
    let zero = px(0.0);
    [
        // Above the island (top bar region), full width.
        gpui::Bounds::new(
            gpui::point(zero, zero),
            gpui::size(viewport.width, clamp(island.top())),
        ),
        // Below the island (bottom strip), full width.
        gpui::Bounds::new(
            gpui::point(zero, island.bottom()),
            gpui::size(viewport.width, clamp(viewport.height - island.bottom())),
        ),
        // Left of the island (sidebar column).
        gpui::Bounds::new(
            gpui::point(zero, island.top()),
            gpui::size(clamp(island.left()), island.size.height),
        ),
        // Right of the island (right edge strip).
        gpui::Bounds::new(
            gpui::point(island.right(), island.top()),
            gpui::size(clamp(viewport.width - island.right()), island.size.height),
        ),
    ]
}

/// The rect the island shadow wraps: the complete page card — x from the
/// sidebar's right edge to the right frame gutter, y from the top of the
/// page-coloured URL strip through the content's bottom edge.
pub(crate) fn island_shadow_surface(
    viewport: gpui::Size<gpui::Pixels>,
    sidebar_width: gpui::Pixels,
    edge: gpui::Pixels,
) -> gpui::Bounds<gpui::Pixels> {
    gpui::Bounds::new(
        gpui::point(sidebar_width, edge),
        gpui::size(
            px(f32::from(viewport.width - sidebar_width - edge).max(0.0)),
            px(f32::from(viewport.height - edge - edge).max(0.0)),
        ),
    )
}

/// Paints the square-minus-quarter-circle a rounded rect leaves uncovered in
/// each of its corners — and nothing else.
///
/// A rect inflated by `radius` on every side, given outer corner radius
/// `2 * radius` and a `radius`-thick border, has its inner edge exactly on the
/// original rounded rect: both arcs are concentric, so the border annulus is
/// precisely the four uncovered corner regions.
///
/// It must be a BORDER and not a fill. A `radius` square dropped in the corner
/// covers the notch too, but it also covers the quarter-circle the rounded
/// rect already paints. Against an opaque surface that is invisible; the
/// moment the surface is translucent that region composites its alpha twice
/// and reads as a dark chip — which is exactly how it was reported. Covering a
/// hole and double-covering a filled area are the same code, and the only
/// difference is whether anything is behind.
///
/// Clip the result to the rect's top- or bottom-`radius` slice to take one
/// pair of corners; the middle of that slice falls inside the inner rect,
/// where a border paints nothing.
fn corner_notch_ring(radius: gpui::Pixels, color: gpui::Hsla) -> gpui::Div {
    let r: f32 = radius.into();
    let mut ring = div()
        .absolute()
        .left(-radius)
        .right(-radius)
        .top(-radius)
        .bottom(-radius)
        .rounded(px(r * 2.0))
        .border_color(color);
    let border_width: gpui::AbsoluteLength = radius.into();
    let style = ring.style();
    style.border_widths.top = Some(border_width);
    style.border_widths.bottom = Some(border_width);
    style.border_widths.left = Some(border_width);
    style.border_widths.right = Some(border_width);
    ring
}

/// Discrete space-switch slide: one duration paces BOTH consumers of
/// `WindowState::space_slide` — the root's color travel below and the sidebar
/// sheet's positional two-column slide (frame/sidebar.rs), so motion and color
/// arrive together. Short, on a cubic ease-out; the root render drains the
/// state at t>=1.
pub(super) const SPACE_SLIDE_MS: f32 = 200.0;

impl Render for BrowserFrame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Record the backing scale before anything builds a backdrop: the
        // grain tile must land one texel per DEVICE pixel, and the
        // renderers that draw it hold no Window.
        crate::components::set_scale_factor(window.scale_factor());
        // Window height in logical px: every frame region slices the
        // window-space theme gradient against it (see frame_fill_children /
        // Theme::frame_fill_band), so regions painted as separate elements
        // resolve identical colors at shared boundaries. The full size feeds
        // the island-shadow surface/band geometry below.
        let viewport_size = window.viewport_size();
        let viewport_height = viewport_size.height;
        // Native overlay glass follows the topmost supported surface in the
        // same order those children are appended below. Reset the probe slot
        // once per render; paint repopulates it with real laid-out bounds.
        let frontmost_glass = if self.space_menu_pos.is_some() {
            Some(overlay_glass::OverlayGlassSurface::SpaceMenu)
        } else if self.site_menu_open {
            Some(overlay_glass::OverlayGlassSurface::SiteMenu)
        } else if self.theme_picker.read(cx).is_open() {
            Some(overlay_glass::OverlayGlassSurface::ThemePicker)
        } else if self.palette.read(cx).is_open() {
            Some(overlay_glass::OverlayGlassSurface::Palette)
        } else {
            None
        };
        self.overlay_glass.borrow_mut().begin_frame(frontmost_glass);
        // Library exit-slide drain FIRST, before any other state borrow this
        // frame: at t>=1 the library is gone and this very frame paints the
        // plain sidebar at the snapped-back width. This stays ROOT-side even
        // though the library renders inside the sidebar view: the root
        // renders on every window redraw, while the view unmounts whenever
        // the sidebar hides (Cmd+S / auto-hide) — a view-side drain could
        // strand `WindowState::library` (and the widened content reflow)
        // behind a hidden sidebar.
        let library_open = {
            let (done, animating, open) = {
                let mut s = self.state.borrow_mut();
                let slide_ms = crate::state::LIBRARY_SLIDE_MS as u128;
                let (done, animating) = match s.library.as_ref() {
                    Some(lib) => match lib.closing {
                        Some(closing) => {
                            let done = closing.elapsed().as_millis() >= slide_ms;
                            (done, !done)
                        }
                        None => (false, lib.opened_at.elapsed().as_millis() < slide_ms),
                    },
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
        };

        // Space-switch/draft slide clock + drain. The positional sheet lives
        // in the sidebar view; this root owns the one shared clock and the
        // matching color travel. A Draft→Space drain also retires the inert
        // draft snapshot and releases its exact layout lease on this frame.
        let (slide_live, draft_exit_drained): (bool, bool) = {
            let mut state = self.state.borrow_mut();
            match state.space_slide {
                Some(slide) => {
                    let t =
                        (slide.started.elapsed().as_secs_f32() * 1000.0 / SPACE_SLIDE_MS).min(1.0);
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

        let (sidebar_width, ghost, peeks, empty_state, fullscreen, content_frame) = {
            let state = self.state.borrow();
            (
                state.effective_sidebar_width(),
                state.ghost.clone(),
                state.peek.clone(),
                state.empty_state,
                state.fullscreen_hides_chrome(),
                state.content_frame.clone(),
            )
        };
        // One scoped snapshot drives every draft projection in this frame.
        // The draft is root-owned ephemeral state, never a host/workspace fact.
        let draft_presentation = self.space_draft.borrow().presentation();
        let draft_open = draft_presentation.is_some();
        // Inline Landing query text drives its frost depth/tile recession.
        // The modal palette is deliberately independent from the page.
        let landing_input = self.landing_input.read(cx).input_text().to_string();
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

        // Collapsed is the FLAG, not a zero width: a collapsed sidebar now
        // reserves the 8px frame edge (symmetric island insets — see
        // `WindowState::effective_sidebar_width`), so width alone no longer
        // identifies the state.
        let sidebar_collapsed = collapsed_flag;
        let tab_drag = self.drag_ui.borrow().tab_drag.clone();
        // Favorites-zone hover for the live drag: the root still renders the
        // drag GHOST (drag.rs), whose row→tile morph flips on this flag. The
        // rest of the zone-hover state is consumed inside the sidebar view.
        let drag_over_favorites = {
            let ui = self.drag_ui.borrow();
            match tab_drag.as_ref().filter(|drag| drag.active) {
                Some(drag) => ui
                    .favorites_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&drag.position)),
                None => false,
            }
        };
        // The active space is PER-WINDOW (windows can host different
        // profiles); only the space list is global.
        let (active_space_id, sealed_space, durable_surfaces_refused) = {
            let state = self.state.borrow();
            (
                state.active_space_id,
                state.sealed_space.clone(),
                state.durable_surfaces_refused,
            )
        };
        let spaces = if durable_surfaces_refused {
            sealed_space.into_iter().collect()
        } else {
            BROWSER.with(|browser| browser.borrow().spaces.clone())
        };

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
            _ => draft_presentation
                .as_ref()
                .map(|presentation| &presentation.draft),
        };
        let target_theme = resolved_frame_target_theme(&spaces, active_space_id, target_draft);
        // Theme resolution priority is deliberate:
        //   1. LIVE SWIPE — finger-linear color travel.
        //   2. DISCRETE space_slide — eased Space↔Space or Space↔Draft travel.
        //   3. TARGET — presented draft, committed space, then dark fallback.
        // A draft presentation makes the swipe path inert, and opening one
        // tears down any live swipe through its one suppression gateway.
        let swipe_theme = self.swipe_theme_override();
        self.theme = if let Some(swiped) = swipe_theme {
            debug_assert!(
                !draft_open,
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
                    let t = (started.elapsed().as_secs_f32() * 1000.0 / SPACE_SLIDE_MS).min(1.0);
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

        // HTML5 fullscreen: paint NOTHING — no sidebar, strip, edges, or ring.
        // The content hole is the whole window (report_content_bounds returns
        // full-window while fullscreen), so the web content fills the screen.
        // Keep focus + key routing so Escape/F exit fullscreen reach the page.
        if fullscreen {
            // Fullscreen paints no chrome and skips the drag-zone assembler
            // below — push the zones empty (deduped) so no host-claimed rect
            // can steal clicks over the fullscreen content.
            drag_regions::push_drag_zones(&self.drag_regions, &self.bridge, Vec::new());
            return div()
                .id("browser-frame")
                .size_full()
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key_down));
        }

        let edge = theme.metrics.edge_padding;
        let radius = theme.metrics.island_radius;
        let bar_height = theme.metrics.top_bar_height;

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
                && ((collapsed_flag && !sidebar_animating) || (sidebar_autohide && !sidebar_peek)));

        // Window-drag dead zones (frame/drag_regions.rs): write this frame's
        // enable/geometry flags into the probe cell; the assembler (the LAST
        // child below) reads it at paint time. `enabled` goes false in every
        // state where an overlay, a live gesture, or an animation could make
        // the probed bounds lie about what is on screen — the zones push
        // empty then, so interactive surfaces always win.
        //
        // INVARIANT (idioms.md "Transient UI state"): every term of the
        // `zones_enabled` expression must be either derived from live
        // layout/state-machine facts each frame (modal Options with explicit
        // dismiss paths, gesture machines with always-registered window
        // listeners, entity `is_open()`s) or a `crate::transient::Transient`
        // read through `is_live()`. A bare stored `bool`/`Option` whose
        // clear rides a skippable event is a review rejection — one such
        // flag (`dl_hover_gone`, behind `drag_zone_suppressed`) latched
        // every window-drag zone empty for a whole session.
        {
            let (state_terms_ok, resizing) = {
                let s = self.state.borrow();
                (
                    s.tab_menu.is_none()
                        && s.icon_picker_target.is_none()
                        && s.rename_space.is_none()
                        && s.rename_tab.is_none()
                        && s.rename_saved.is_none(),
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
            let zones_enabled = state_terms_ok
                && !resizing
                && !library_open
                && !slide_live
                && !self.site_menu_open
                && self.space_menu_pos.is_none()
                && !palette_open
                && !history_open
                && !theme_open
                && space_ftux::ftux_allows_drag_zones(draft_open, profile_creation_open)
                && swipe_none
                && tab_drag_none
                && !sidebar_sup;
            let mut dz = self.drag_regions.borrow_mut();
            if dz.enabled != zones_enabled {
                // Gate-flip diagnostic: names the term holding the gate. RUST_LOG=debug.
                log::debug!(
                    "drag zones gate -> {}: state_ok={} resize={} lib={} \
                     slide={} site={} spaceMenu={} palette={} history={} \
                     theme={} draft={} profile={} swipeNone={} tabDragNone={} sidebarSup={}",
                    zones_enabled,
                    state_terms_ok,
                    resizing,
                    library_open,
                    slide_live,
                    self.site_menu_open,
                    self.space_menu_pos.is_some(),
                    palette_open,
                    history_open,
                    theme_open,
                    draft_open,
                    profile_creation_open,
                    swipe_none,
                    tab_drag_none,
                    sidebar_sup,
                );
            }
            dz.enabled = zones_enabled;
            dz.window = (
                f32::from(viewport_size.width),
                f32::from(viewport_size.height),
            );
            dz.sidebar_width = f32::from(sidebar_width);
            dz.sidebar_expanded = !sidebar_hidden && !collapsed_flag && !sidebar_animating;
            dz.edge_strip = !library_open
                && ((collapsed_flag && !sidebar_animating)
                    || (sidebar_autohide && !sidebar_peek && !collapsed_flag));
            if collapsed_flag {
                // The toggle button is not built while collapsed; a paint
                // probe cannot clear itself.
                dz.toggle_button = None;
            }
        }
        let sidebar = if sidebar_hidden {
            None
        } else {
            Some(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(sidebar_width)
                    .h_full()
                    .overflow_hidden()
                    // Peeked (auto-hide) sidebar gets a right-edge hairline so
                    // it reads as slid-in over the reflowed content.
                    .when(sidebar_autohide, |el| {
                        el.border_r_1().border_color(theme.border)
                    })
                    .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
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
                        let inner =
                            if library_open {
                                inner.left_0().w(px(f32::from(real_sidebar_width)
                                    .max(crate::state::LIBRARY_MIN_WIDTH)))
                            } else {
                                inner.right_0().w(real_sidebar_width)
                            };
                        inner.child(self.sidebar.clone())
                    }),
            )
        };

        let mut root = div()
            .id("browser-frame")
            .size_full()
            // Position tap only — no notify; the sidebar view's downloads
            // hover eviction reads it through the shared cell.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, _| {
                this.last_mouse.set(Some(event.position));
            }))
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
                        this.emit(Self::peek_event(&peek, false));
                    }
                    if this.landing_input.read(cx).is_focused() {
                        this.landing_input
                            .update(cx, |input, cx| input.release_focus(window, cx));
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
            // Theme-picker puck / grain drags track the pointer through the
            // picker entity's own full-window capture layer (see
            // `ThemePickerView::render_drag_capture`) — no root-level
            // listeners needed here anymore.
            //
            // No root background: the content region stays transparent — web
            // content (a native view BEHIND the GPUI layer) shows through it.
            //
            // Captured web-content frame, streamed by the host while a glass
            // overlay is open: painted into GPUI's own framebuffer at the
            // exact content-hole rect so backdrop blur has real page pixels
            // to sample (the native web view behind the Metal layer is
            // invisible to the renderer). Painted BELOW the corner ring and
            // all chrome so the island's rounded corners keep masking it.
            .when_some(content_frame, |root, buffer| {
                root.child(
                    gpui::surface(buffer)
                        .object_fit(gpui::ObjectFit::Fill)
                        .absolute()
                        .left(sidebar_width)
                        .top(edge + bar_height)
                        .right(edge)
                        .bottom(edge),
                )
            })
            // Bottom-corner mask around the content hole, painted FIRST. The
            // card's top corners belong to the page-coloured URL strip (they
            // get the same treatment on the strip's own rect, below); the
            // content seam is square, so only the two bottom notches exist
            // here. [`corner_notch_ring`] has its inner edge exactly on the
            // native circular clip and paints those notches frame-color.
            //
            // The ring geometry uses the SAME integer rect sent to native
            // layout (floor origin / ceil far edges), while an outer clip uses
            // the real fractional content rect so the mask never double-paints
            // translucent frame gutters. This removes the stale-rect wedge at
            // the bottom-right on fractional window/sidebar geometry.
            .child({
                let content_top = edge + bar_height;
                let (native_x, native_y, native_w, native_h) = crate::state::content_hole_rect(
                    f32::from(viewport_size.width),
                    f32::from(viewport_size.height),
                    f32::from(sidebar_width),
                );
                let native_x = px(native_x as f32);
                let native_y = px(native_y as f32);
                let native_w = px(native_w as f32);
                let native_h = px(native_h as f32);
                let native_bottom_slice_top = native_h - radius;
                let h = f32::from(viewport_height).max(1.0);
                let bottom_color = theme.frame_color_at((h - f32::from(edge)) / h);

                // Outer: real content rect, excluding every frame pixel.
                // Inner: native integer rect, then only its bottom-radius slice.
                div()
                    .absolute()
                    .left(sidebar_width)
                    .right(edge)
                    .top(content_top)
                    .bottom(edge)
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(native_x - sidebar_width)
                            .top(native_y - content_top + native_bottom_slice_top)
                            .w(native_w)
                            .h(radius)
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(-native_bottom_slice_top)
                                    .w(native_w)
                                    .h(native_h)
                                    .child(corner_notch_ring(radius, bottom_color)),
                            ),
                    )
                    .into_any_element()
            })
            // Collapsed left frame edge: with symmetric island insets the
            // collapsed state reserves the same 8px on the left as the right
            // frame edge, so that band needs the frame gradient painted
            // (there is no sidebar to cover it). Painted BEFORE the sidebar:
            // during the collapse/expand transition the (wider) sliding
            // sidebar covers it, and it only shows once the sidebar hides.
            .when(collapsed_flag, |root| {
                root.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(edge)
                        .flex()
                        .flex_col()
                        .children(frame_fill_children(
                            &theme,
                            px(0.0),
                            viewport_height,
                            viewport_height,
                        )),
                )
            })
            .children(sidebar)
            // Auto-hide peek hot-zone: a thin strip down the left edge that,
            // while the sidebar is hidden, reveals it on hover. Painted AFTER
            // the sidebar so it wins the hit-test only when the sidebar is
            // absent.
            .when(sidebar_autohide && !sidebar_peek && !fullscreen, |root| {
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
                        // Full-height slice of the window-space gradient —
                        // the strip stands in for the hidden sidebar, so it
                        // paints the same column of colors.
                        .flex()
                        .flex_col()
                        .children(frame_fill_children(
                            &theme,
                            px(0.0),
                            viewport_height,
                            viewport_height,
                        ))
                        .on_mouse_move(cx.listener(|this, _, _, cx| {
                            let mut s = this.state.borrow_mut();
                            if !s.sidebar_peek {
                                s.sidebar_peek = true;
                                drop(s);
                                cx.notify();
                            }
                        })),
                )
            })
            // While peeked, hide again once the pointer moves clear of the
            // reflowed sidebar (window-level tracking, like sidebar-resize).
            .when(sidebar_autohide && sidebar_peek && !fullscreen, |root| {
                // Retract as the pointer nears the sidebar's right edge —
                // still inside the frame region (x < width), so this fires
                // reliably (moves past the edge into content aren't forwarded
                // to GPUI). A MouseExited (pointer into content) also retracts.
                root.on_mouse_move(
                    cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.position.x >= real_sidebar_width - px(6.0) {
                            let mut s = this.state.borrow_mut();
                            if s.sidebar_peek {
                                s.sidebar_peek = false;
                                drop(s);
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        let mut s = this.state.borrow_mut();
                        if s.sidebar_peek {
                            s.sidebar_peek = false;
                            drop(s);
                            cx.notify();
                        }
                    }),
                )
            })
            // Top bar: frame gutter (loading pill) + URL strip, a child
            // entity (E4). The root keeps only the positioned wrapper — the
            // bar spans from the sidebar's right edge to the right frame
            // gutter, one gutter plus one strip tall; the separate right-edge
            // region owns its pixels, so translucent material never overlaps.
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right(edge)
                    .h(edge + bar_height)
                    // Top-corner mask, the mirror of the content hole's bottom
                    // one. The URL strip rounds its own top corners, and this
                    // wrapper has no fill, so each corner leaves a
                    // square-minus-quarter-circle with NOTHING behind it: on a
                    // translucent frame it reads as a see-through hole.
                    //
                    // The earlier patch here was a `radius` square of frame
                    // colour, which fills the notch but also lays a second
                    // translucent layer over the quarter-circle the strip
                    // already paints — the doubled alpha is the dark corner
                    // chip. [`corner_notch_ring`] paints the notch and only
                    // the notch; clipped to the strip's top-`radius` slice it
                    // covers exactly this pair of corners.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(edge)
                            .h(radius)
                            .overflow_hidden()
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top_0()
                                    .h(bar_height)
                                    .child(corner_notch_ring(radius, {
                                        // A border takes one solid colour, so
                                        // sample the window gradient at the
                                        // notch band's midpoint — the same
                                        // single-sample approach the bottom
                                        // ring takes, and over `radius` the
                                        // gradient moves imperceptibly.
                                        let h = f32::from(viewport_height).max(1.0);
                                        let mid = f32::from(edge) + f32::from(radius) * 0.5;
                                        theme.frame_color_at(mid / h)
                                    })),
                            ),
                    )
                    .child(self.top_bar.clone())
                    .children(draft_open.then(|| {
                        div()
                            .absolute()
                            .inset_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    })),
            )
            // Right frame edge (full height): the exact window-space
            // gradient slice — the same stacked segments the sidebar
            // backdrop paints, so the two columns match at every y.
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .w(edge)
                    .bottom_0()
                    .flex()
                    .flex_col()
                    .children(frame_fill_children(
                        &theme,
                        px(0.0),
                        viewport_height,
                        viewport_height,
                    )),
            )
            // Bottom frame edge: the gradient's bottom band, sliced so its
            // top edge meets the sidebar/right strip at the identical color.
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .bottom_0()
                    .right(edge)
                    .h(edge)
                    .bg(theme.frame_fill_band(
                        viewport_height - edge,
                        viewport_height,
                        viewport_height,
                    )),
            )
            .when(!draft_open, |root| {
                root.child({
                    // Elevation wraps the whole [URL strip][content] page card.
                    let island = island_shadow_surface(viewport_size, sidebar_width, edge);
                    let bands = island_shadow_bands(viewport_size, island);
                    let shadows = theme.island_shadow();
                    div().absolute().inset_0().children(
                        bands
                            .into_iter()
                            .filter(|band| !band.is_empty())
                            .map(|band| {
                                // The carrier in band-local space: identical
                                // island geometry in every band, so the four
                                // clipped falloff fields meet seamlessly.
                                let local = island.origin - band.origin;
                                div()
                                    .absolute()
                                    .left(band.origin.x)
                                    .top(band.origin.y)
                                    .w(band.size.width)
                                    .h(band.size.height)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .absolute()
                                            .left(local.x)
                                            .top(local.y)
                                            .w(island.size.width)
                                            .h(island.size.height)
                                            .rounded(radius)
                                            .shadow(shadows.clone()),
                                    )
                            }),
                    )
                })
            })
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
            .when(!collapsed_flag, |root| {
                root.child(
                    div()
                        .id("sidebar-toggle")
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
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.toggle_sidebar_animated(cx)),
                        )
                        .child(crate::icons::icon(
                            crate::icons::PANEL_LEFT,
                            px(15.0),
                            theme.text_muted,
                        ))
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
            .when(!sidebar_collapsed && !sidebar_animating, |root| {
                root.child(
                    div()
                        .id("sidebar-resize-handle")
                        .absolute()
                        .left(sidebar_width - px(6.0))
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
            });

        if draft_open {
            // The viewport presents the draft theme's Landing material at its
            // resolved glass strength. The host-side draft visibility effect
            // suppresses the committed WebContents independently, so desktop
            // blur can show through without leaking the previous page. The
            // ordinary island shadow is suppressed above.
            root = root.child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .right(edge)
                    .top(edge + bar_height)
                    .bottom(edge)
                    .bg(page_card_surface(&theme, PageCardSurface::Glass))
                    .rounded_bl(radius)
                    .rounded_br(radius)
                    .overflow_hidden()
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
        if let Some(peek) = peeks {
            let bounds = self.state.borrow().peek_overlay_rect();
            root = root.child(self.render_peek_overlay(peek, bounds, cx));
        }
        // Landing arrival edge: when the empty state first appears, arm the
        // arrival clock (greeting settle + tile stagger).
        if empty_state && !self.prev_empty_state {
            self.landing_clock.stamp();
        }
        self.prev_empty_state = empty_state;
        if empty_state && !draft_open {
            let space_name = spaces
                .iter()
                .find(|s| Some(s.id) == active_space_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            let (tabs, saved_tabs) = {
                let state = self.state.borrow();
                // Landing "recent tabs" show the ACTIVE space only —
                // `state.tabs` is the whole profile's union, space-tagged.
                let tabs: Vec<crate::state::Tab> = state
                    .active_space_id
                    .map(|id| state.today_tabs(id).cloned().collect())
                    .unwrap_or_default();
                (tabs, state.saved_tabs.clone())
            };
            // The active space's saved tabs (the landing page's Saved tiles).
            let active_saved: Vec<crate::state::SavedTab> = saved_tabs
                .into_iter()
                .filter(|saved| Some(saved.space_id) == active_space_id)
                .collect();
            root = root.child(self.render_landing(
                &tabs,
                &active_saved,
                &space_name,
                &landing_input,
                sidebar_width,
                cx,
            ));
            // 16ms arrival clock, alive until the last tile settles (~400ms).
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

        // Command palette: a child entity that renders Empty while closed,
        // unconditionally mounted at the palette's z-position (over the
        // landing page, under the theme picker).
        if !draft_open {
            root = root.child(self.palette.clone());
        }

        // Space theme picker: a child entity that renders Empty while closed,
        // so it is unconditionally mounted at the picker's z-position.
        root = root.child(self.theme_picker.clone());

        if self.state.borrow().icon_picker_target.is_some() {
            root = root.child(self.render_space_icon_picker(cx));
        }

        if self.site_menu_open {
            root = root.child(self.render_site_menu(cx));
        }

        if let Some(pos) = self.space_menu_pos {
            root = root.child(self.render_space_menu(pos, active_space_id, cx));
        }

        if self.profile_creation.borrow().is_open() {
            root = root.child(self.render_profile_creation_sheet(cx));
        }
        if self.rebind_notice.is_some() {
            root = root.child(self.render_rebind_notice(cx));
        }

        // Tab context menu: a small popover (Split / Rename / Copy / Close)
        // anchored at the right-click, over a transparent full-window backdrop
        // that dismisses it on an outside click.
        let tab_menu = self.state.borrow().tab_menu.clone();
        if let Some((menu_tab_id, pos)) = tab_menu {
            root = root.child(self.render_tab_context_menu(menu_tab_id, pos, cx));
        }

        // History browse panel (palette's bigger sibling): a child entity
        // that renders Empty while closed, mounted unconditionally at the
        // panel's z-position; its open bloom rides the entity's own clock.
        // (The old render-side reconcile for `open_library`'s silent mirror
        // clear is gone: the `open_library` delegate force-closes the panel
        // through the entity directly — library.rs.)
        root = root.child(self.history_panel.clone());

        // (The library slide clock and the account popover moved into the
        // sidebar view — both are sidebar-scoped surfaces now.)

        // Drag ghost: a floating favicon+title pill trailing the pointer while
        // a tab drag is past the threshold. Offset from the cursor so it never
        // sits under it (the pointer must keep hitting rows and drop zones).
        if let Some(drag) = tab_drag.as_ref().filter(|drag| drag.active) {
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
                    let t = (started.elapsed().as_secs_f32() * 1000.0 / 120.0).min(1.0);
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
            root = root.child(self.render_drag_ghost(drag, sidebar_width, tile_ness));
        } else {
            self.ghost_morph = None;
            self.prev_as_tile = false;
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
    fn landing_and_draft_share_the_resolved_space_glass_at_ruled_levels() {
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
                // An `assert_eq!` between two identical calls to this same
                // pure function used to stand here. It could only have failed
                // if `page_card_surface` were non-deterministic, and it proved
                // nothing about landing and draft agreeing -- that they agree
                // is structural (both call sites pass `Glass`), not something
                // a second call can witness. The assertions below are what
                // actually constrain the resolved value.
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
mod island_shadow_band_tests {
    use super::{island_shadow_bands, island_shadow_surface};
    use crate::theme::Theme;
    use gpui::{Bounds, Pixels, px};

    const W: f32 = 1440.0;
    const H: f32 = 900.0;

    /// Representative window geometry: 240px sidebar, 8px edge padding and a
    /// 36px URL row (the `FrameMetrics` defaults). The shadowed rect is the
    /// complete page card, so it starts at the strip's y = 8.
    fn island() -> Bounds<Pixels> {
        island_shadow_surface(gpui::size(px(W), px(H)), px(240.0), px(8.0))
    }

    /// The page-coloured URL row is the card's top, so the shadow begins above
    /// it and wraps one continuous [strip][content] surface.
    #[test]
    fn shadow_surface_wraps_the_complete_page_card() {
        let surface = island();
        assert_eq!(
            f32::from(surface.top()),
            8.0,
            "surface starts at the page-coloured URL row"
        );
        assert_eq!(f32::from(surface.left()), 240.0);
        assert_eq!(f32::from(surface.right()), W - 8.0);
        assert_eq!(f32::from(surface.bottom()), H - 8.0);
        // The band above the card contains only the 8px outer gutter.
        let [above, ..] = island_shadow_bands(gpui::size(px(W), px(H)), surface);
        assert_eq!(f32::from(above.size.height), 8.0);
    }

    fn bands_for(island: Bounds<Pixels>) -> [Bounds<Pixels>; 4] {
        island_shadow_bands(gpui::size(px(W), px(H)), island)
    }

    /// Half-open containment so tiling is assertable exactly: a point on a
    /// shared edge belongs to exactly one rect.
    fn contains(bounds: &Bounds<Pixels>, x: f32, y: f32) -> bool {
        let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        x >= bx && x < bx + bw && y >= by && y < by + bh
    }

    /// The falloff reach implied by the theme's island shadow: the renderer
    /// draws the gaussian tail out to 3x the blur radius from the casting
    /// rect (`vs_shadow`'s margin), shifted by the layer's offset.
    fn falloff_reach() -> f32 {
        Theme::default_dark()
            .island_shadow()
            .iter()
            .map(|shadow| 3.0 * f32::from(shadow.blur_radius) + f32::from(shadow.offset.y).abs())
            .fold(0.0, f32::max)
    }

    /// Union == frame minus island, and pairwise non-overlapping: every frame
    /// point is covered by exactly one band iff it lies outside the island.
    /// No gap (a missing-falloff side), no overlap (a double-painted seam),
    /// and nothing over the transparent content hole.
    #[test]
    fn bands_tile_frame_minus_island_exactly() {
        let island = island();
        let bands = bands_for(island);
        // Off-grid sample stride so points never land exactly on edges;
        // fine enough to catch any misalignment wider than 2px, with the
        // exact edge seams pinned by `band_edges_are_flush_and_uncut`.
        let mut x = 0.25_f32;
        while x < W {
            let mut y = 0.25_f32;
            while y < H {
                let in_island = contains(&island, x, y);
                let covering = bands.iter().filter(|band| contains(band, x, y)).count();
                assert_eq!(
                    covering,
                    usize::from(!in_island),
                    "({x}, {y}): covered by {covering} bands, in_island {in_island}"
                );
                y += 1.75;
            }
            x += 1.75;
        }
    }

    /// Each band's clip fully contains its side's shadow falloff: flush
    /// against the island edge (zero gap — the field starts exactly at the
    /// outline) and extending to the frame boundary, so no clip edge lands
    /// inside the falloff reach. Where a frame margin is narrower than the
    /// reach (the 8px bottom/right strips vs a 120px tail) the only cut is
    /// the window edge itself.
    #[test]
    fn band_edges_are_flush_and_uncut() {
        let island = island();
        let [above, below, left, right] = bands_for(island);
        let reach = falloff_reach();
        assert!(reach > 0.0);

        // Perpendicular extent: island edge on one side, frame edge on the
        // other (or at least the full reach, were the margin ever wider).
        let spans = [
            (f32::from(above.origin.y), 0.0),
            (f32::from(above.bottom()), f32::from(island.top())),
            (f32::from(below.origin.y), f32::from(island.bottom())),
            (f32::from(below.bottom()), H),
            (f32::from(left.origin.x), 0.0),
            (f32::from(left.right()), f32::from(island.left())),
            (f32::from(right.origin.x), f32::from(island.right())),
            (f32::from(right.right()), W),
        ];
        for (actual, expected) in spans {
            assert!(
                (actual - expected).abs() < 1e-3,
                "band edge {actual} != {expected}"
            );
        }

        // Along the island edge, the full-width above/below bands own the
        // corner falloff; the left/right bands hand over to them exactly at
        // the island's top/bottom edges — so together each side's clip
        // contains the whole reach that fits inside the frame.
        assert_eq!(f32::from(above.size.width), W);
        assert_eq!(f32::from(below.size.width), W);
        assert!((f32::from(left.size.height) - f32::from(island.size.height)).abs() < 1e-3);
        assert!((f32::from(right.size.height) - f32::from(island.size.height)).abs() < 1e-3);

        // This window's left margin (the sidebar) is wider than the reach:
        // the falloff must die out inside the band, never at a clip edge.
        assert!(f32::from(left.size.width) >= reach);
    }

    /// Degenerate geometry (collapsed sidebar: the island starts at x = 0)
    /// keeps the tiling exact — the left band is empty, not negative, and
    /// nothing overlaps.
    #[test]
    fn collapsed_sidebar_yields_empty_left_band() {
        let island = Bounds::new(
            gpui::point(px(0.0), px(44.0)),
            gpui::size(px(W - 8.0), px(H - 44.0 - 8.0)),
        );
        let bands = bands_for(island);
        assert!(bands[2].is_empty());
        let mut x = 0.25_f32;
        while x < W {
            let mut y = 0.25_f32;
            while y < H {
                let in_island = contains(&island, x, y);
                let covering = bands.iter().filter(|band| contains(band, x, y)).count();
                assert_eq!(covering, usize::from(!in_island), "({x}, {y})");
                y += 3.75;
            }
            x += 3.75;
        }
    }
}

#[cfg(test)]
mod repaint_tests {
    use super::PendingRepaint;

    #[test]
    fn repaint_request_is_shared_coalesced_and_retained_until_settled() {
        let producer = PendingRepaint::default();
        let frame_tick = producer.clone();

        producer.request();
        producer.request();
        assert!(frame_tick.is_pending());

        // A busy AppCell leaves the budget untouched. Accepted frames consume
        // it, while another request coalesces back to one bounded settle tail.
        frame_tick.finish_attempt(false);
        assert!(frame_tick.is_pending());
        frame_tick.finish_attempt(true);
        assert!(frame_tick.is_pending());
        for _ in 1..PendingRepaint::SETTLE_FRAMES {
            frame_tick.finish_attempt(true);
        }
        assert!(!producer.is_pending());
    }
}
