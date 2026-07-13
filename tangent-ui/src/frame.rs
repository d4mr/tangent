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

use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Application, ApplicationHandle, Bounds, Context, ElementId, FocusHandle,
    Image, ImageFormat, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    StatefulInteractiveElement,
    Render, Styled, Task, Window, WindowBounds, WindowHandle,
    WindowOptions, div, img, px,
};

use crate::components::{self, NavHandlers};
use crate::embedded_platform::TangentPlatform;
use crate::embedded_window::EmbeddedWindowInner;
use crate::state::{
    BROWSER, ContentBoundsCallback, EventCallback, PaletteMode, PickerDrag, WindowState,
};
use crate::theme::{Appearance, SpaceTheme, Theme};

thread_local! {
    /// One GPUI application per process, created lazily on the host's UI
    /// thread and kept alive for the process lifetime.
    static GPUI_APP: RefCell<Option<(ApplicationHandle, Rc<TangentPlatform>)>> =
        const { RefCell::new(None) };

    /// Live windows, for state-change notification fan-out.
    static WINDOWS: RefCell<Vec<WindowEntry>> = const { RefCell::new(Vec::new()) };

    /// Nonzero while a host->GPUI dispatch (frame tick, input, resize) is on
    /// the stack. GPUI's app state is a RefCell; re-entering `app.update`
    /// from an event callback (GPUI input -> host event -> host calls FFI)
    /// double-borrows and panics. Work needing the app while dispatching is
    /// queued and drained when the outermost dispatch unwinds.
    static DISPATCH_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static DEFERRED_HOST_WORK: RefCell<Vec<Box<dyn FnOnce()>>> =
        const { RefCell::new(Vec::new()) };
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
                let next = DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().pop());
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
        DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push(Box::new(work)));
    } else {
        work();
    }
}

#[derive(Clone)]
pub struct WindowEntry {
    pub window: Rc<EmbeddedWindowInner>,
    pub gpui_window: WindowHandle<BrowserFrame>,
    pub state: Rc<RefCell<WindowState>>,
}

/// Opaque handle passed through FFI, one per host window.
pub struct TangentWindowHandle {
    pub entry: WindowEntry,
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
    let handle = entry.gpui_window;
    run_or_defer(move || {
        with_app(|cx| {
            handle.update(cx, |_, _, cx| cx.notify()).ok();
        });
    });
}

/// Redraw every window (global state changed).
pub fn notify_all_windows() {
    run_or_defer(|| {
        let entries = WINDOWS.with(|windows| windows.borrow().clone());
        with_app(|cx| {
            for entry in &entries {
                entry.gpui_window.update(cx, |_, _, cx| cx.notify()).ok();
            }
        });
    });
}

pub fn create_window(
    parent_view: NonNull<c_void>,
    width: f64,
    height: f64,
    scale_factor: f32,
    user_data: *mut c_void,
    event_callback: Option<EventCallback>,
    content_bounds_callback: Option<ContentBoundsCallback>,
) -> Result<Box<TangentWindowHandle>, String> {
    let state = Rc::new(RefCell::new(WindowState::new(
        width,
        height,
        user_data,
        event_callback,
        content_bounds_callback,
    )));

    let entry = GPUI_APP.with(|app_slot| -> Result<WindowEntry, String> {
        let mut app_slot = app_slot.borrow_mut();
        if app_slot.is_none() {
            let platform = TangentPlatform::new();
            let app = Application::with_platform(platform.clone())
                .with_assets(crate::icons::IconAssets)
                .run_embedded(|_cx| {});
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
                move |_window, cx| {
                    let focus_handle = cx.focus_handle();
                    cx.new(|_cx| BrowserFrame {
                        state: state_for_view.clone(),
                        focus_handle,
                        theme: Theme::default_dark(),
                        blink_on: true,
                        blink_task: None,
                        slide_task: None,
                        pill_started: None,
                        pill_fade_out: None,
                        pill_task: None,
                        theme_travel: None,
                        palette_opened: None,
                        bloom_task: None,
                        row_born: std::collections::HashMap::new(),
                        known_tab_ids: std::collections::HashSet::new(),
                        row_dying: std::collections::HashMap::new(),
                        last_regular: Vec::new(),
                        tabs_seeded: false,
                        list_anim_task: None,
                        boost_task: None,
                        lib_task: None,
                        dl_hover: None,
                        dl_hover_task: None,
                        dl_zone_hover: false,
                        dl_sheet_hover: false,
                        dl_hover_gone: None,
                        last_mouse: None,
                        image_cache: std::cell::RefCell::new(std::collections::HashMap::new()),
                        swipe_accum: 0.0,
                        swipe_fired: false,
                        swipe_last: None,
                        gesture_slide: false,
                        landing_arrival: None,
                        prev_empty_state: false,
                        landing_task: None,
                        rl_collapsed: false,
                        saved_collapsed: false,
                        rl_show_all: false,
                        ghost_morph: None,
                        prev_as_tile: false,
                        nt_collapsed: false,
                        nt_show_all: false,
                        note_panel_task: None,
                        acct_popover: false,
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
        })
    })?;

    WINDOWS.with(|windows| windows.borrow_mut().push(entry.clone()));

    entry.state.borrow().report_content_bounds();
    Ok(Box::new(TangentWindowHandle { entry }))
}

pub fn destroy_window(handle: TangentWindowHandle) {
    handle.entry.state.borrow_mut().clear_callbacks();
    handle.entry.window.clear_callbacks();

    let target = handle.entry.gpui_window;
    WINDOWS.with(|windows| {
        windows
            .borrow_mut()
            .retain(|entry| entry.gpui_window != target)
    });
    with_app(|cx| {
        target.update(cx, |_, window, _| window.remove_window()).ok();
    });
}

/// The root GPUI view for one window's browser chrome.
pub struct BrowserFrame {
    state: Rc<RefCell<WindowState>>,
    focus_handle: FocusHandle,
    /// Resolved design tokens for this window's chrome. Currently
    /// [`Theme::default_dark`]; per-space `SpaceTheme` plumbing over FFI will
    /// later re-resolve this on space switches. Cheap to clone per render.
    theme: Theme,
    /// Current on/off phase of the palette caret. Toggled by `blink_task`
    /// while the palette is open; starts (and rests) `true` so the caret is
    /// solid whenever the blink timer isn't running or hasn't ticked yet.
    blink_on: bool,
    /// Drives the caret blink while the palette is open. Dropped on close,
    /// which cancels the timer loop. If the embedded foreground executor never
    /// pumps this timer, `blink_on` simply stays `true` (solid caret).
    blink_task: Option<Task<()>>,
    /// Drives ~120Hz notifies while the sidebar slide animation runs; dropped
    /// (cancelling the loop) when the ease completes.
    slide_task: Option<Task<()>>,
    /// Loading pill: set while the active tab loads (fade-in + width
    /// oscillation), and briefly after (fade-out).
    pill_started: Option<std::time::Instant>,
    pill_fade_out: Option<std::time::Instant>,
    /// Notify driver while the pill is visible.
    pill_task: Option<Task<()>>,
    /// Space-switch color travel: the theme displayed *before* the
    /// current slide began, keyed by the slide's start Instant so the from-
    /// theme is captured exactly once when a new slide arms. Rides `slide_task`.
    theme_travel: Option<(std::time::Instant, Theme)>,
    /// Palette focus bloom: set when the palette opens; drives the
    /// 120ms opacity+rise and the 400ms solid-caret window. Cleared on close.
    palette_opened: Option<std::time::Instant>,
    /// Short 16ms notify loop that lives just long enough to drive the bloom.
    bloom_task: Option<Task<()>>,
    /// Tab arrival: when a tab id first appears in this window's list,
    /// its birth Instant is recorded so the row grows 0→28 + fades in. Entries
    /// expire after the 140ms arrival; the whole map drives `list_anim_task`.
    row_born: std::collections::HashMap<uuid::Uuid, std::time::Instant>,
    /// The tab ids seen last frame — the diff basis for `row_born`.
    known_tab_ids: std::collections::HashSet<uuid::Uuid>,
    /// §3.1 tab departure: rows that just left, keyed by id — (death Instant,
    /// former index in the regular list, snapshot to draw). Expire after 100ms.
    row_dying: std::collections::HashMap<uuid::Uuid, (std::time::Instant, usize, crate::state::Tab)>,
    /// Last frame's regular (non-pinned) rows — the departure snapshot basis.
    last_regular: Vec<crate::state::Tab>,
    /// True until the first render has seeded `known_tab_ids`, so the initial
    /// tab set doesn't cascade-animate on launch.
    tabs_seeded: bool,
    /// Shared 16ms notify loop while any row animation is live.
    list_anim_task: Option<Task<()>>,
    /// Drives the boost editor's own 16ms notify loop (open bloom + Saved
    /// flash); alive only while the panel is open. §0: the boost editor is the
    /// one modal-ish surface that gets its own clock.
    boost_task: Option<Task<()>>,
    lib_task: Option<Task<()>>,
    /// Downloads hover-sheet entrance clock + its frame pump.
    dl_hover: Option<std::time::Instant>,
    dl_hover_task: Option<Task<()>>,
    /// Sheet visibility = chip-hover ∪ sheet-hover (+ a grace window when
    /// both go dark, so the pointer can cross the gap between them).
    dl_zone_hover: bool,
    dl_sheet_hover: bool,
    dl_hover_gone: Option<std::time::Instant>,
    /// Last window-local pointer position (root mouse-move tap): the hover
    /// pump uses it to EVICT the sheet when hover-false never fires (fast
    /// exits / teleporting synthetic pointers).
    last_mouse: Option<gpui::Point<gpui::Pixels>>,
    image_cache: std::cell::RefCell<std::collections::HashMap<usize, std::sync::Arc<Image>>>,
    /// Two-finger space-swipe accumulator (horizontal scroll on the sidebar).
    swipe_accum: f32,
    swipe_fired: bool,
    swipe_last: Option<std::time::Instant>,
    /// The active space_slide was armed by the swipe GESTURE — only then does
    /// the positional slide render.
    gesture_slide: bool,
    /// Empty-state "Landing" arrival: set on the
    /// empty_state false→true edge; drives the frost/greeting/tile-stagger
    /// arrival. Cleared when it completes so a bounce back replays it.
    landing_arrival: Option<std::time::Instant>,
    /// Tracks the previous frame's empty_state to detect the arrival edge.
    prev_empty_state: bool,
    /// 16ms notify loop while the landing arrival animates (pill-task pattern).
    landing_task: Option<Task<()>>,
    /// Reading List section collapsed (per-session, default expanded).
    rl_collapsed: bool,
    saved_collapsed: bool,
    /// Reading List overflow expanded past the 6-row cap (per-session).
    rl_show_all: bool,
    /// Favorite drag morph: the flip Instant + target form (true = tile)
    /// when the drag ghost crosses into/out of the favorites zone. The drag's
    /// own per-frame notifies drive it — no task.
    ghost_morph: Option<(std::time::Instant, bool)>,
    /// The ghost's tile-ness last frame, to detect the favorites-zone flip.
    prev_as_tile: bool,
    /// Notes section collapsed / overflow-expanded (per-session).
    nt_collapsed: bool,
    nt_show_all: bool,
    /// Account popover (rail avatar chip) open-latched.
    acct_popover: bool,
    /// 16ms notify loop while the note capture panel is open (bloom + autosave
    /// debounce + save pulse + close exit). The one panel task Notes gets.
    note_panel_task: Option<Task<()>>,
}

impl BrowserFrame {
    fn send_event(&self, event_json: &str) {
        // Copy the callback out and DROP the borrow before invoking: the host
        // reacts synchronously (e.g. tab_selected -> ActivateTabAt -> observer
        // -> set_active_tab FFI) and that re-entry needs to borrow_mut this
        // same RefCell. Holding the borrow across the callback aborts.
        let (callback, user_data) = {
            let state = self.state.borrow();
            (state.event_callback, state.user_data)
        };
        if let Some(callback) = callback {
            if let Ok(c_str) = std::ffi::CString::new(event_json) {
                callback(user_data, c_str.as_ptr());
            }
        }
    }

    fn begin_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if state.sidebar_resizing {
                return;
            }
            state.sidebar_resizing = true;
        }
        // Tell the host: it lifts the content-bounds filter so drag moves
        // that travel over the web-content region still reach GPUI.
        self.send_event(r#"{"type":"sidebar_resize_started"}"#);
        cx.notify();
    }

    fn update_sidebar_resize(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let x: f32 = x.into();
        let width = px(x.clamp(160.0, 420.0));
        let changed = {
            let mut state = self.state.borrow_mut();
            if !state.sidebar_resizing || state.sidebar_width == width {
                false
            } else {
                state.sidebar_width = width;
                true
            }
        };
        if changed {
            // borrow_mut dropped above; the bounds callback re-enters the
            // host (relayout), which must not observe a live mutable borrow.
            self.state.borrow().report_content_bounds();
            cx.notify();
        }
    }

    fn end_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if !state.sidebar_resizing {
                return;
            }
            state.sidebar_resizing = false;
        }
        self.send_event(r#"{"type":"sidebar_resize_ended"}"#);
        self.state.borrow().report_content_bounds();
        cx.notify();
    }

    // --- Tab drag (drag-to-pin / drag-to-save) ------------------------------

    fn begin_tab_drag(
        &mut self,
        tab_id: uuid::Uuid,
        title: &str,
        url: &str,
        favicon_png: Option<std::sync::Arc<Vec<u8>>>,
        source: crate::state::DragSource,
        position: gpui::Point<gpui::Pixels>,
    ) {
        let mut state = self.state.borrow_mut();
        state.tab_drag = Some(crate::state::TabDrag {
            tab_id,
            title: title.to_string(),
            url: url.to_string(),
            favicon_png,
            source,
            started_at: position,
            position,
            active: false,
        });
        state.drag_insert_slot = None;
        state.drag_hover_zone = 0;
    }

    fn update_tab_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let mut haptic: Option<&'static str> = None;
        {
            let mut state = self.state.borrow_mut();
            let Some(drag) = state.tab_drag.clone() else {
                return;
            };
            let mut drag = drag;
            drag.position = position;
            if !drag.active {
                let dx: f32 = (position.x - drag.started_at.x).into();
                let dy: f32 = (position.y - drag.started_at.y).into();
                if dx * dx + dy * dy > 36.0 {
                    // 6px threshold: clicks stay clicks.
                    drag.active = true;
                    haptic = Some("generic");
                }
            }
            if drag.active {
                // Zone under the cursor (haptic on transitions only).
                let over_favorites = state
                    .favorites_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                let over_saved = state
                    .saved_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                let over_today = state
                    .today_zone_bounds
                    .is_some_and(|bounds| bounds.contains(&position));
                let zone = if over_favorites {
                    1
                } else if over_saved {
                    2
                } else if over_today {
                    3
                } else {
                    0
                };
                if zone != state.drag_hover_zone {
                    state.drag_hover_zone = zone;
                    if zone != 0 && haptic.is_none() {
                        haptic = Some("alignment");
                    }
                }

                // Insertion slot within the Today list — for EVERY drag
                // source (a favorite or saved tab dragged in should show
                // exactly where it will land, same as a reorder).
                let slot = if over_today {
                    state.today_zone_bounds.map(|zone_bounds| {
                        let count = state.tabs.iter().filter(|tab| !tab.is_pinned).count();
                        let row_pitch: f32 =
                            f32::from(self.theme.metrics.sidebar_row_height) + 1.0;
                        // The list container has top padding before row 0.
                        let top_pad: f32 = f32::from(self.theme.space.md);
                        let y: f32 = (position.y - zone_bounds.top()).into();
                        (((y - top_pad) / row_pitch + 0.5).floor().max(0.0) as usize)
                            .min(count)
                    })
                } else {
                    None
                };
                if slot != state.drag_insert_slot {
                    state.drag_insert_slot = slot;
                    if slot.is_some() && haptic.is_none() {
                        haptic = Some("alignment");
                    }
                }

                // Insertion slot within the saved rows while a Today tab
                // hovers the saved area (line + slot haptics, mirroring the
                // list-side feel).
                let saved_slot = if drag.source == crate::state::DragSource::List && over_saved
                {
                    state.saved_zone_bounds.map(|zone_bounds| {
                        let count = state
                            .saved_tabs
                            .iter()
                            .filter(|saved| Some(saved.space_id) == state.active_space_id)
                            .count();
                        let row_h: f32 = f32::from(self.theme.metrics.sidebar_row_height);
                        // Rows start below the space-header row.
                        let y: f32 = (position.y - zone_bounds.top()).into();
                        (((y - row_h) / row_h + 0.5).floor().max(0.0) as usize).min(count)
                    })
                } else {
                    None
                };
                if saved_slot != state.saved_insert_slot {
                    state.saved_insert_slot = saved_slot;
                    if saved_slot.is_some() && haptic.is_none() {
                        haptic = Some("alignment");
                    }
                }
            }
            state.tab_drag = Some(drag);
        }
        if let Some(pattern) = haptic {
            // borrow dropped above; haptics re-enter the host synchronously.
            self.send_event(&format!(r#"{{"type":"haptic","pattern":"{pattern}"}}"#));
        }
        cx.notify();
    }

    fn end_tab_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        use crate::state::DragSource;
        // Decide the outcome with the borrow held, act after dropping it.
        let mut events: Vec<String> = Vec::new();
        {
            let mut state = self.state.borrow_mut();
            let Some(drag) = state.tab_drag.take() else {
                return;
            };
            let slot = state.drag_insert_slot.take();
            let saved_slot = state.saved_insert_slot.take();
            state.drag_hover_zone = 0;
            let over_favorites = state
                .favorites_zone_bounds
                .is_some_and(|bounds| bounds.contains(&position));
            let over_saved = state
                .saved_zone_bounds
                .is_some_and(|bounds| bounds.contains(&position));
            // Union-index map for reorders, read while the borrow is held.
            let regs: Vec<usize> = state
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, tab)| !tab.is_pinned)
                .map(|(union_ix, _)| union_ix)
                .collect();
            let cur = state
                .tabs
                .iter()
                .filter(|tab| !tab.is_pinned)
                .position(|tab| tab.id == drag.tab_id);
            drop(state);

            if !drag.active {
                // Plain click. List/Favorites tabs already selected on the
                // mouse-down; a saved tab ACTIVATES on click-up (so a
                // drag-out doesn't also open it) — the host focuses its live
                // materialization or loads one.
                if drag.source == DragSource::Saved {
                    events.push(format!(
                        r#"{{"type":"saved_tab_activated","saved_id":"{}","url":"{}"}}"#,
                        drag.tab_id,
                        json_escape(&drag.url)
                    ));
                }
            } else {
                let drop_event = match drag.source {
                    DragSource::List if over_favorites => Some(format!(
                        r#"{{"type":"tab_pin_toggled","tab_id":"{}"}}"#,
                        drag.tab_id
                    )),
                    DragSource::List if over_saved => Some(format!(
                        r#"{{"type":"tab_save_requested","tab_id":"{}","index":{}}}"#,
                        drag.tab_id,
                        saved_slot.unwrap_or(usize::MAX).min(u32::MAX as usize)
                    )),
                    DragSource::List => slot.and_then(|slot| {
                        // Reorder within the Today list: map the insertion
                        // slot to the tab's FINAL index in the union list the
                        // host enumerates (regs[] holds union indices).
                        let cur = cur?;
                        if slot == cur || slot == cur + 1 {
                            return None; // dropped back where it was
                        }
                        let final_pos = if slot > cur { slot - 1 } else { slot };
                        let to_index = *regs.get(final_pos)?;
                        Some(format!(
                            r#"{{"type":"tab_reordered","tab_id":"{}","to_index":{}}}"#,
                            drag.tab_id, to_index
                        ))
                    }),
                    DragSource::Favorites if !over_favorites => {
                        // Unpin; when dropped at a specific list slot (not the
                        // end), follow with a positioned reorder so the tab
                        // lands exactly where the insertion line showed.
                        events.push(format!(
                            r#"{{"type":"tab_pin_toggled","tab_id":"{}"}}"#,
                            drag.tab_id
                        ));
                        if let Some(&target_union) = slot.and_then(|s| regs.get(s)) {
                            events.push(format!(
                                r#"{{"type":"tab_reordered","tab_id":"{}","to_index":{}}}"#,
                                drag.tab_id, target_union
                            ));
                        }
                        events
                            .push(r#"{"type":"haptic","pattern":"level_change"}"#.to_string());
                        None
                    }
                    DragSource::Saved if !over_saved => Some(format!(
                        r#"{{"type":"saved_tab_removed","saved_id":"{}"}}"#,
                        drag.tab_id
                    )),
                    _ => None,
                };
                if let Some(event) = drop_event {
                    events.push(event);
                    events.push(r#"{"type":"haptic","pattern":"level_change"}"#.to_string());
                }
            }
        }
        for event in &events {
            self.send_event(event);
        }
        cx.notify();
    }

    fn cancel_tab_drag(&mut self, cx: &mut Context<Self>) {
        let mut state = self.state.borrow_mut();
        state.tab_drag = None;
        state.drag_insert_slot = None;
        state.saved_insert_slot = None;
        state.drag_hover_zone = 0;
        drop(state);
        cx.notify();
    }

    /// Records a drop zone's window-space bounds each paint (same pattern as
    /// `picker_bounds_probe`): parent must be `relative()`. Zones: 1 =
    /// favorites grid, 2 = space header + saved list, 3 = Today tab list.
    fn drop_zone_probe(&self, zone: u8) -> impl IntoElement {
        let state = self.state.clone();
        gpui::canvas(
            move |bounds, _window, _cx| {
                if let Ok(mut state) = state.try_borrow_mut() {
                    match zone {
                        1 => state.favorites_zone_bounds = Some(bounds),
                        2 => state.saved_zone_bounds = Some(bounds),
                        _ => state.today_zone_bounds = Some(bounds),
                    }
                }
            },
            |_bounds, _prepaint, _window, _cx| {},
        )
        .absolute()
        .inset_0()
    }

    // --- Theme picker ------------------------------------------------------

    /// Toggle the picker popover for this window.
    fn toggle_theme_picker(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            state.theme_picker_open = !state.theme_picker_open;
            if state.theme_picker_open {
                state.picker_selected_stop = 0;
            } else {
                state.picker_drag = None;
                state.picker_snapped_hue = None;
                state.picker_stop_drag_prev = None;
                state.picker_stop_snap = None;
            }
        }
        cx.notify();
    }

    fn close_theme_picker(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if !state.theme_picker_open {
                return;
            }
            state.theme_picker_open = false;
            state.picker_drag = None;
            state.picker_snapped_hue = None;
            state.picker_stop_drag_prev = None;
            state.picker_stop_snap = None;
        }
        cx.notify();
    }

    /// Mutate the active space's theme in place; returns the space id and the
    /// resulting theme so callers can serialize a `space_theme_changed` event.
    /// `None` when there is no active space.
    fn edit_active_space_theme(
        &self,
        edit: impl FnOnce(&mut SpaceTheme),
    ) -> Option<(uuid::Uuid, SpaceTheme)> {
        let active = self.state.borrow().active_space_id?;
        BROWSER.with(|browser| {
            let mut browser = browser.borrow_mut();
            let space = browser.spaces.iter_mut().find(|space| space.id == active)?;
            edit(&mut space.theme);
            Some((active, space.theme.clone()))
        })
    }

    /// The active space's theme (a clone), or `None` when no space is active.
    fn active_space_theme(&self) -> Option<SpaceTheme> {
        let active = self.state.borrow().active_space_id?;
        BROWSER.with(|browser| {
            let browser = browser.borrow();
            browser
                .spaces
                .iter()
                .find(|space| space.id == active)
                .map(|space| space.theme.clone())
        })
    }

    fn emit_active_space_theme(&self, id: uuid::Uuid, theme: &SpaceTheme) {
        self.send_event(&components::space_theme_changed_event(&id.to_string(), theme));
    }

    /// The active space's brightened seed color, for accents (split grouping,
    /// etc.). `None` when no space is active or it has no seed color.
    fn active_space_accent(&self) -> Option<gpui::Hsla> {
        let theme = self.active_space_theme()?;
        let seed = theme.seed_colors.first().copied()?;
        Some(gpui::hsla(
            seed.h,
            seed.s.max(0.45),
            (seed.l + 0.18).min(0.7),
            1.0,
        ))
    }

    /// Appearance segmented control — updates and persists immediately.
    fn set_picker_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        if let Some((id, theme)) = self.edit_active_space_theme(|t| t.appearance = appearance) {
            self.emit_active_space_theme(id, &theme);
        }
        cx.notify();
    }

    /// Apply a whole preset swatch (colors + grain + appearance). Resets the
    /// selected stop since the seed set (and its count) changes wholesale.
    fn apply_preset(&mut self, preset: SpaceTheme, cx: &mut Context<Self>) {
        if let Some((id, theme)) = self.edit_active_space_theme(|t| *t = preset) {
            self.state.borrow_mut().picker_selected_stop = 0;
            self.emit_active_space_theme(id, &theme);
        }
        cx.notify();
    }

    fn page_swatches(&mut self, delta: isize, page_count: usize, cx: &mut Context<Self>) {
        if page_count == 0 {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            let current = state.theme_picker_page as isize;
            state.theme_picker_page =
                (current + delta).rem_euclid(page_count as isize) as usize;
        }
        cx.notify();
    }

    /// Preset hues the puck snaps to (the swatches' primary seed hues).
    fn snap_hues() -> Vec<f32> {
        SpaceTheme::picker_swatches()
            .iter()
            .filter_map(|swatch| swatch.seed_colors.first().map(|seed| seed.h))
            .collect()
    }

    fn begin_color_field_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.state.borrow_mut().picker_drag = Some(PickerDrag::ColorField);
        self.update_color_field(position, cx);
    }

    fn begin_grain_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.state.borrow_mut().picker_drag = Some(PickerDrag::Grain);
        self.update_grain(position, cx);
    }

    /// Map a window-space pointer position onto the hue/saturation field and
    /// live-retint the active space's primary seed. Snaps to preset hues and
    /// fires the alignment haptic on entering a snap.
    fn update_color_field(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let bounds = match self.state.borrow().picker_field_bounds {
            Some(bounds) => bounds,
            None => return,
        };
        let origin_x: f32 = bounds.origin.x.into();
        let origin_y: f32 = bounds.origin.y.into();
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let px_y: f32 = position.y.into();
        let mut hue = ((px_x - origin_x) / width).clamp(0.0, 1.0);
        let saturation = (1.0 - (px_y - origin_y) / height).clamp(0.0, 1.0);

        // Snap the hue to the nearest preset hue within a small band.
        let snapped_to = Self::snap_hues()
            .into_iter()
            .find(|snap| (hue - snap).abs() < 0.02);
        if let Some(snap) = snapped_to {
            hue = snap;
        }
        let previous = self.state.borrow().picker_snapped_hue;
        let entered_snap = match (previous, snapped_to) {
            (None, Some(_)) => true,
            (Some(prev), Some(snap)) => (prev - snap).abs() > 1e-4,
            _ => false,
        };
        self.state.borrow_mut().picker_snapped_hue = snapped_to;
        if entered_snap {
            self.send_event(components::haptic_event_json(
                components::HapticPattern::Alignment,
            ));
        }

        // Fixed working lightness keeps the puck's color matching the field
        // (the frame band re-derives lightness in `Theme::resolve` anyway).
        let seed = gpui::hsla(hue, saturation, 0.5, 1.0);
        let index = self.state.borrow().picker_selected_stop;
        self.edit_active_space_theme(|theme| {
            if theme.seed_colors.is_empty() {
                theme.seed_colors.push(seed);
            } else {
                let index = index.min(theme.seed_colors.len() - 1);
                theme.seed_colors[index] = seed;
            }
        });
        cx.notify();
    }

    // --- Gradient stop bar -------------------------------------------------

    /// Select which stop the color field / remove control acts on.
    fn select_stop(&mut self, index: usize, cx: &mut Context<Self>) {
        self.state.borrow_mut().picker_selected_stop = index;
        cx.notify();
    }

    /// Toggle the move-together link (drag one stop -> shift all preserving
    /// spacing). A generic haptic marks the mode flip.
    fn toggle_link_stops(&mut self, cx: &mut Context<Self>) {
        let now = {
            let mut state = self.state.borrow_mut();
            state.picker_link_stops = !state.picker_link_stops;
            state.picker_link_stops
        };
        let _ = now;
        self.send_event(components::haptic_event_json(
            components::HapticPattern::Generic,
        ));
        cx.notify();
    }

    /// Add a stop at `offset` carrying the selected stop's color (up to the
    /// 4-seed cap). At the cap, selects the nearest existing stop instead. The
    /// new stop becomes selected; the change persists immediately.
    fn add_stop_at(&mut self, offset: f32, cx: &mut Context<Self>) {
        let offset = offset.clamp(0.0, 1.0);
        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        let offsets = theme.offsets();
        if theme.seed_colors.len() >= 4 {
            // At the cap: select the nearest stop rather than adding.
            let nearest = offsets
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (*a - offset).abs().total_cmp(&(*b - offset).abs()))
                .map(|(ix, _)| ix)
                .unwrap_or(0);
            self.select_stop(nearest, cx);
            return;
        }
        let selected = self
            .state
            .borrow()
            .picker_selected_stop
            .min(theme.seed_colors.len().saturating_sub(1));
        let color = theme
            .seed_colors
            .get(selected)
            .copied()
            .unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.5, 1.0));
        let mut seeds = theme.seed_colors.clone();
        let mut new_offsets = offsets;
        seeds.push(color);
        new_offsets.push(offset);
        let new_index = seeds.len() - 1;
        if let Some((id, theme)) = self.edit_active_space_theme(move |t| {
            t.seed_colors = seeds;
            t.stop_offsets = new_offsets;
        }) {
            self.state.borrow_mut().picker_selected_stop = new_index;
            self.send_event(components::haptic_event_json(
                components::HapticPattern::Alignment,
            ));
            self.emit_active_space_theme(id, &theme);
        }
        cx.notify();
    }

    /// The `+` control: add a stop in the widest gap (its midpoint), so the new
    /// marker lands somewhere useful rather than on top of an existing one.
    fn add_stop_in_widest_gap(&mut self, cx: &mut Context<Self>) {
        let offset = match self.active_space_theme() {
            Some(theme) => {
                let mut offsets = theme.offsets();
                offsets.sort_by(f32::total_cmp);
                // Consider the endpoints so a gap against 0 or 1 counts too.
                let mut bounds = vec![0.0];
                bounds.extend(offsets.iter().copied());
                bounds.push(1.0);
                bounds
                    .windows(2)
                    .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
                    .map(|w| (w[0] + w[1]) / 2.0)
                    .unwrap_or(0.5)
            }
            None => return,
        };
        self.add_stop_at(offset, cx);
    }

    /// Remove the selected stop (never below one). Selection clamps to the new
    /// range; the change persists immediately.
    fn remove_selected_stop(&mut self, cx: &mut Context<Self>) {
        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        if theme.seed_colors.len() <= 1 {
            return;
        }
        let index = self
            .state
            .borrow()
            .picker_selected_stop
            .min(theme.seed_colors.len() - 1);
        let mut seeds = theme.seed_colors.clone();
        let mut offsets = theme.offsets();
        seeds.remove(index);
        offsets.remove(index);
        let new_selected = index.min(seeds.len() - 1);
        if let Some((id, theme)) = self.edit_active_space_theme(move |t| {
            t.seed_colors = seeds;
            t.stop_offsets = offsets;
        }) {
            self.state.borrow_mut().picker_selected_stop = new_selected;
            self.emit_active_space_theme(id, &theme);
        }
        cx.notify();
    }

    fn begin_stop_drag(
        &mut self,
        index: usize,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        {
            let mut state = self.state.borrow_mut();
            state.picker_drag = Some(PickerDrag::Stop(index));
            state.picker_selected_stop = index;
            state.picker_stop_drag_prev = None;
            state.picker_stop_snap = None;
        }
        self.update_stop_drag(position, cx);
    }

    /// Map the pointer x onto the stop bar and reposition. In link mode every
    /// stop shifts by the same (edge-clamped) delta; otherwise the dragged stop
    /// moves and snaps to the edges or a neighbour, firing the alignment haptic
    /// on entering a snap.
    fn update_stop_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let (index, link) = match self.state.borrow().picker_drag {
            Some(PickerDrag::Stop(index)) => (index, self.state.borrow().picker_link_stops),
            _ => return,
        };
        let bounds = match self.state.borrow().picker_stop_bar_bounds {
            Some(bounds) => bounds,
            None => return,
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let norm = ((px_x - origin_x) / width).clamp(0.0, 1.0);

        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        let mut offsets = theme.offsets();
        if index >= offsets.len() {
            return;
        }

        if link {
            // Shift all stops by the incremental delta, clamped so none leave
            // the [0,1] band (spacing preserved). Fire alignment when clamping
            // pins the group against an edge.
            let prev = self.state.borrow().picker_stop_drag_prev.unwrap_or(norm);
            let delta = norm - prev;
            let min_off = offsets.iter().copied().fold(f32::INFINITY, f32::min);
            let max_off = offsets.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let clamped = delta.clamp(-min_off, 1.0 - max_off);
            for off in offsets.iter_mut() {
                *off = (*off + clamped).clamp(0.0, 1.0);
            }
            self.state.borrow_mut().picker_stop_drag_prev = Some(norm);
            if delta.abs() > 1e-4 && (clamped - delta).abs() > 1e-4 {
                self.send_event(components::haptic_event_json(
                    components::HapticPattern::Alignment,
                ));
            }
        } else {
            // Snap to the edges or any other stop within a small band.
            let mut target = norm;
            let candidates: Vec<f32> = std::iter::once(0.0)
                .chain(std::iter::once(1.0))
                .chain(
                    offsets
                        .iter()
                        .enumerate()
                        .filter(|(ix, _)| *ix != index)
                        .map(|(_, off)| *off),
                )
                .collect();
            let snapped = candidates
                .iter()
                .copied()
                .filter(|snap| (target - snap).abs() < 0.03)
                .min_by(|a, b| (target - a).abs().total_cmp(&(target - b).abs()));
            if let Some(snap) = snapped {
                target = snap;
            }
            let previous = self.state.borrow().picker_stop_snap;
            let entered = match (previous, snapped) {
                (None, Some(_)) => true,
                (Some(prev), Some(snap)) => (prev - snap).abs() > 1e-4,
                _ => false,
            };
            self.state.borrow_mut().picker_stop_snap = snapped;
            if entered {
                self.send_event(components::haptic_event_json(
                    components::HapticPattern::Alignment,
                ));
            }
            offsets[index] = target;
        }

        self.edit_active_space_theme(move |t| t.stop_offsets = offsets);
        cx.notify();
    }

    /// Map a window-space pointer x onto the grain track and live-retint. Fires
    /// the level-change haptic when a detent boundary is crossed.
    fn update_grain(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let bounds = match self.state.borrow().picker_grain_bounds {
            Some(bounds) => bounds,
            None => return,
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let grain = ((px_x - origin_x) / width).clamp(0.0, 1.0);

        // Read the pre-edit grain so we can detect a detent crossing, then write.
        let previous = match self.active_space_theme() {
            Some(theme) => theme.grain,
            None => return,
        };
        self.edit_active_space_theme(|theme| theme.grain = grain);
        const DETENTS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
        let crossed = DETENTS.iter().any(|&detent| {
            (previous < detent && grain >= detent) || (previous > detent && grain <= detent)
        });
        if crossed {
            self.send_event(components::haptic_event_json(
                components::HapticPattern::LevelChange,
            ));
        }
        cx.notify();
    }

    /// Release a picker drag: clear drag state and persist the final theme.
    fn end_picker_drag(&mut self, cx: &mut Context<Self>) {
        let was_dragging = {
            let mut state = self.state.borrow_mut();
            let dragging = state.picker_drag.take().is_some();
            state.picker_snapped_hue = None;
            state.picker_stop_drag_prev = None;
            state.picker_stop_snap = None;
            dragging
        };
        if !was_dragging {
            return;
        }
        if let Some(theme) = self.active_space_theme() {
            // Bind BEFORE the if-let: an `if let ... = self.state.borrow()...`
            // scrutinee temporary keeps the borrow alive for the whole block,
            // and emit re-enters the host which re-enters FFI setters that
            // borrow_mut this state — BorrowMutError panic, which cannot
            // unwind through the C boundary (crashed 00:39/01:06 as abort).
            let id = self.state.borrow().active_space_id;
            if let Some(id) = id {
                self.emit_active_space_theme(id, &theme);
            }
        }
        cx.notify();
    }

    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            state.palette_mode = mode;
            state.palette_input.clear();
            state.palette_cursor = 0;
            state.palette_select_all = false;
            state.palette_selection = 0;
            state.palette_suggestions.clear();
        }
        window.focus(&self.focus_handle, cx);
        self.blink_on = true;
        self.start_caret_blink(cx);
        // §3.4 focus bloom: arm the open clock and a short notify loop that
        // dies once the 120ms opacity+rise (and the 400ms solid-caret window)
        // is spent.
        self.palette_opened = Some(std::time::Instant::now());
        self.start_bloom(cx);
        self.send_event(r#"{"type":"palette_opened"}"#);
        cx.notify();
    }

    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().palette_mode = PaletteMode::Closed;
        // Cancel the blink loop and leave the caret solid for the next open.
        self.blink_task = None;
        self.blink_on = true;
        // ⎋ is a scissor cut — no exit animation, just clear the bloom state.
        self.palette_opened = None;
        self.bloom_task = None;
        self.send_event(r#"{"type":"palette_closed"}"#);
        cx.notify();
    }

    /// Drive ~16ms notifies for the palette bloom, alive only while the open
    /// animation (and the solid-caret window) is still running.
    fn start_bloom(&mut self, cx: &mut Context<Self>) {
        self.bloom_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update(cx, |frame, cx| {
                    let live = frame
                        .palette_opened
                        .map(|o| o.elapsed().as_millis() < 420)
                        .unwrap_or(false);
                    cx.notify();
                    live
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Spawn a foreground timer that toggles the caret roughly twice a second
    /// while the palette is open. Held in `blink_task`; dropping it (on close)
    /// cancels the loop. Degrades to a solid caret if the executor never pumps
    /// the timer in this embedded host.
    fn start_caret_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = this.update(cx, |frame, cx| {
                    if frame.state.borrow().palette_mode == PaletteMode::Closed {
                        frame.blink_on = true;
                        return false;
                    }
                    frame.blink_on = !frame.blink_on;
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn palette_tab_suggestions(&self, input: &str) -> Vec<crate::state::Tab> {
        const MAX_SUGGESTIONS: usize = 5;
        let query = input.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let state = self.state.borrow();
        let mut scored: Vec<(u8, crate::state::Tab)> = state
            .tabs
            .iter()
            .filter_map(|tab| {
                let title = tab.title.to_lowercase();
                let url = tab.url.to_lowercase();
                // Strip the scheme so "you" matches "https://youtube.com".
                let host_path = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .unwrap_or(&url);
                let score = if title.starts_with(&query) || host_path.starts_with(&query) {
                    0
                } else if title.contains(&query) {
                    1
                } else if host_path.contains(&query) {
                    2
                } else {
                    return None;
                };
                Some((score, tab.clone()))
            })
            .collect();
        scored.sort_by_key(|(score, _)| *score);
        scored
            .into_iter()
            .map(|(_, tab)| tab)
            .take(MAX_SUGGESTIONS)
            .collect()
    }

    fn submit_palette(&mut self, cx: &mut Context<Self>) {
        let (mode, input, selection) = {
            let state = self.state.borrow();
            (
                state.palette_mode,
                state.palette_input.clone(),
                state.palette_selection,
            )
        };
        if input.is_empty() {
            self.close_palette(cx);
            return;
        }
        // An armed suggestion row switches to that tab instead of navigating.
        if selection > 0 {
            let suggestions = self.palette_tab_suggestions(&input);
            if let Some(tab) = suggestions.get(selection - 1) {
                let event = format!(r#"{{"type":"tab_selected","tab_id":"{}"}}"#, tab.id);
                self.send_event(&event);
                self.close_palette(cx);
                return;
            }
        }
        // A strong command match outranks search: "pip" runs Picture in
        // Picture, it doesn't Google pip.
        if let Some(command) = self.strong_command_match(&input) {
            self.run_palette_command(&command, cx);
            return;
        }
        let target = match mode {
            PaletteMode::NewTab => "new_tab",
            _ => "active",
        };
        let event = format!(
            r#"{{"type":"navigate","target":"{}","input":"{}"}}"#,
            target,
            json_escape(&input)
        );
        self.send_event(&event);
        self.close_palette(cx);
    }

    fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Inline rename (space OR tab) intercepts keys while active (the palette
        // is Closed then, so this must precede the palette early-return). The
        // host routes keys to GPUI for the duration (gpui_wants_keys_).
        let renaming = {
            let s = self.state.borrow();
            s.rename_space.is_some() || s.rename_tab.is_some()
        };
        if renaming {
            self.handle_rename_key(event, cx);
            return;
        }
        // Boost editor owns keys while open (multi-line CSS editing).
        if self.state.borrow().boost_editor.is_some() {
            self.handle_boost_key(event, cx);
            return;
        }
        // History browse panel owns keys while open.
        if self.state.borrow().history_panel.is_some() {
            self.handle_history_key(event, cx);
            return;
        }
        // Downloads library panel owns keys while open.
        if self.state.borrow().downloads_panel.is_some() {
            self.handle_downloads_key(event, cx);
            return;
        }
        // Note capture panel owns keys while open (unless the palette is up).
        if self.state.borrow().note_editor.is_some()
            && self.state.borrow().palette_mode == PaletteMode::Closed
        {
            self.handle_note_key(event, cx);
            return;
        }
        if self.state.borrow().palette_mode == PaletteMode::Closed {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        // Any keystroke restarts the caret at the visible phase so it never
        // vanishes mid-edit; the timer keeps blinking from there.
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => {
                // The empty state has nothing behind the palette — it is the
                // page. Escape must not strand the user on blank frost.
                if !self.state.borrow().empty_state {
                    self.close_palette(cx);
                }
            }
            "enter" => self.submit_palette(cx),
            "down" | "up" => {
                let input = self.state.borrow().palette_input.clone();
                let count = self.palette_tab_suggestions(&input).len();
                {
                    let mut state = self.state.borrow_mut();
                    if keystroke.key == "down" {
                        state.palette_selection = (state.palette_selection + 1).min(count);
                    } else {
                        state.palette_selection = state.palette_selection.saturating_sub(1);
                    }
                }
                cx.notify();
            }
            "a" if modifiers.platform => {
                {
                    let mut state = self.state.borrow_mut();
                    state.palette_select_all = true;
                    state.palette_cursor = state.palette_input.len();
                }
                cx.notify();
            }
            "left" => {
                {
                    let mut state = self.state.borrow_mut();
                    palette_move_left(&mut state, modifiers.platform);
                }
                cx.notify();
            }
            "right" => {
                {
                    let mut state = self.state.borrow_mut();
                    palette_move_right(&mut state, modifiers.platform);
                }
                cx.notify();
            }
            "backspace" => {
                {
                    let mut state = self.state.borrow_mut();
                    if modifiers.platform {
                        palette_delete_to_start(&mut state);
                    } else if modifiers.alt {
                        palette_delete_word(&mut state);
                    } else {
                        palette_delete_backward(&mut state);
                    }
                    // Editing invalidates the armed suggestion row.
                    state.palette_selection = 0;
                }
                self.emit_palette_query();
                cx.notify();
            }
            _ => {
                // Ignore chords (cmd-, ctrl-) — those are commands, not text.
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    {
                        let mut state = self.state.borrow_mut();
                        palette_insert(&mut state, key_char);
                        state.palette_selection = 0;
                    }
                    self.emit_palette_query();
                    cx.notify();
                }
            }
        }
    }

    /// Keystrokes while an inline space rename is active. Enter commits, Escape
    /// cancels; both tear down via `end_rename`. Plain characters + Backspace
    /// edit the live buffer.
    fn handle_rename_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => self.end_rename(false, cx),
            "enter" => self.end_rename(true, cx),
            "backspace" => {
                {
                    let mut state = self.state.borrow_mut();
                    if let Some((_, buf)) = state.rename_space.as_mut() {
                        buf.pop();
                    } else if let Some((_, buf)) = state.rename_tab.as_mut() {
                        buf.pop();
                    }
                }
                cx.notify();
            }
            _ => {
                // Chords are commands, not text.
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    {
                        let mut state = self.state.borrow_mut();
                        if let Some((_, buf)) = state.rename_space.as_mut() {
                            buf.push_str(key_char);
                        } else if let Some((_, buf)) = state.rename_tab.as_mut() {
                            buf.push_str(key_char);
                        }
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Tear down the inline rename (space or tab). On commit with a non-empty
    /// name, emit `space_renamed` / `tab_renamed` (host applies it). Always emit
    /// `rename_ended` so the host hands key focus back to the web contents.
    fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let (space, tab) = {
            let mut state = self.state.borrow_mut();
            (state.rename_space.take(), state.rename_tab.take())
        };
        if commit {
            if let Some((id, name)) = &space {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    self.send_event(&format!(
                        r#"{{"type":"space_renamed","space_id":"{}","name":"{}"}}"#,
                        id,
                        json_escape(trimmed)
                    ));
                }
            } else if let Some((id, name)) = &tab {
                // A tab rename commits even when empty: clearing the custom
                // title restores the page's real title (host erases the entry).
                self.send_event(&format!(
                    r#"{{"type":"tab_renamed","tab_id":"{}","name":"{}"}}"#,
                    id,
                    json_escape(name.trim())
                ));
            }
        }
        self.send_event(r#"{"type":"rename_ended"}"#);
        cx.notify();
    }

    /// Keystrokes while the boost (per-site CSS) editor is open. Cmd+Enter or
    /// Cmd+S saves; Escape closes without saving; Enter inserts a newline;
    /// printable chars + Backspace edit the CSS buffer.
    fn handle_boost_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => self.close_boost_editor(cx),
            "enter" | "return" if modifiers.platform => self.save_boost(cx),
            "s" if modifiers.platform => self.save_boost(cx),
            "enter" | "return" => {
                if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                    b.css.push('\n');
                }
                cx.notify();
            }
            "backspace" => {
                if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                    b.css.pop();
                }
                cx.notify();
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(b) = self.state.borrow_mut().boost_editor.as_mut() {
                        b.css.push_str(key_char);
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Commit the boost editor: emit boost_saved (host persists + re-injects
    /// live). §1.5 — the panel STAYS open; the seeded baseline advances (Save
    /// goes inert again) and the button flashes "Saved" for 800ms. The page
    /// updating live is the real confirmation.
    fn save_boost(&mut self, cx: &mut Context<Self>) {
        let payload = {
            let mut state = self.state.borrow_mut();
            state.boost_editor.as_mut().map(|b| {
                b.seeded_css = b.css.clone();
                b.saved_flash = Some(std::time::Instant::now());
                (b.origin.clone(), b.css.clone(), b.enabled)
            })
        };
        if let Some((origin, css, enabled)) = payload {
            self.send_event(&format!(
                r#"{{"type":"boost_saved","origin":"{}","css":"{}","enabled":{}}}"#,
                json_escape(&origin),
                json_escape(&css),
                enabled
            ));
        }
        cx.notify();
    }

    /// Close the boost editor without saving; hand key focus back to the page.
    fn close_boost_editor(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().boost_editor = None;
        self.send_event(r#"{"type":"rename_ended"}"#);
        cx.notify();
    }

    // --- Notes (per-space quick capture) ------------------------------------

    /// Open the capture panel for a note whose body GPUI already holds — instant,
    /// no round-trip. Closes the boost panel first (one floating panel at a time).
    fn open_note_local(&mut self, id: uuid::Uuid, cx: &mut Context<Self>) {
        let seed = {
            let s = self.state.borrow();
            s.notes.iter().find(|n| n.id == id).map(|n| {
                if n.body.is_empty() {
                    n.title.clone()
                } else {
                    format!("{}\n{}", n.title, n.body)
                }
            })
        };
        let Some(seed) = seed else { return };
        {
            let mut s = self.state.borrow_mut();
            s.boost_editor = None;
            s.note_editor = Some(crate::state::NoteEditor {
                id,
                flushed: seed.clone(),
                buffer: seed,
                opened_at: std::time::Instant::now(),
                last_edit: None,
                save_pulse: None,
                closing: None,
            });
        }
        // Grab key focus for the note (a DEDICATED event — NOT
        // boost_editor_requested, which would open a competing boost panel that
        // steals keys since on_key_down checks boost before note).
        self.blink_on = true;
        self.start_caret_blink(cx);
        self.send_event(r#"{"type":"note_focus_requested"}"#);
        self.send_event(&format!(r#"{{"type":"note_open","id":"{id}"}}"#));
        cx.notify();
    }

    /// Emit note_save for the open editor if its buffer diverged from `flushed`,
    /// splitting title (first line, trimmed) from body. Advances `flushed`.
    fn flush_note(&mut self) {
        let payload = {
            let mut s = self.state.borrow_mut();
            match s.note_editor.as_mut() {
                Some(e) if e.buffer != e.flushed => {
                    e.flushed = e.buffer.clone();
                    e.last_edit = None;
                    e.save_pulse = Some(std::time::Instant::now());
                    let (title, body) = match e.buffer.split_once('\n') {
                        Some((t, b)) => (t.trim().to_string(), b.to_string()),
                        None => (e.buffer.trim().to_string(), String::new()),
                    };
                    Some((e.id, title, body))
                }
                _ => None,
            }
        };
        if let Some((id, title, body)) = payload {
            self.send_event(&format!(
                r#"{{"type":"note_save","id":"{}","title":"{}","body":"{}"}}"#,
                id,
                json_escape(&title),
                json_escape(&body)
            ));
        }
    }

    /// Close the capture panel: flush first, then hand key focus back. A
    /// pristine-empty note (never saved, all whitespace) is deleted, not saved.
    fn close_note_editor(&mut self, cx: &mut Context<Self>) {
        let pristine_empty = {
            let s = self.state.borrow();
            s.note_editor
                .as_ref()
                .map(|e| e.buffer.trim().is_empty() && e.flushed.trim().is_empty())
                .unwrap_or(false)
        };
        let id = self.state.borrow().note_editor.as_ref().map(|e| e.id);
        if pristine_empty {
            if let Some(id) = id {
                self.send_event(&format!(r#"{{"type":"note_delete","id":"{id}"}}"#));
            }
        } else {
            self.flush_note();
        }
        self.state.borrow_mut().note_editor = None;
        self.send_event(r#"{"type":"rename_ended"}"#);
        cx.notify();
    }

    /// Delete a note (row ✕ / footer). Closes the panel if it held that id.
    fn delete_note(&mut self, id: uuid::Uuid, cx: &mut Context<Self>) {
        let closes_panel = self
            .state
            .borrow()
            .note_editor
            .as_ref()
            .map(|e| e.id == id)
            .unwrap_or(false);
        self.send_event(&format!(r#"{{"type":"note_delete","id":"{id}"}}"#));
        if closes_panel {
            self.state.borrow_mut().note_editor = None;
            self.send_event(r#"{"type":"rename_ended"}"#);
        }
        cx.notify();
    }

    /// Keystrokes while the note capture panel is open (append-at-EOF, the boost
    /// contract). ⌘↵/⌘S/⎋ flush + close; Enter inserts newline; edits touch the
    /// buffer + arm the autosave debounce.
    fn handle_note_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => {
                self.close_note_editor(cx);
                return;
            }
            "enter" | "return" if modifiers.platform => {
                self.close_note_editor(cx);
                return;
            }
            "s" if modifiers.platform => {
                self.close_note_editor(cx);
                return;
            }
            "enter" | "return" => {
                if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                    e.buffer.push('\n');
                    e.last_edit = Some(std::time::Instant::now());
                }
            }
            "backspace" => {
                if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                    e.buffer.pop();
                    e.last_edit = Some(std::time::Instant::now());
                }
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(e) = self.state.borrow_mut().note_editor.as_mut() {
                        e.buffer.push_str(key_char);
                        e.last_edit = Some(std::time::Instant::now());
                    }
                }
            }
        }
        cx.notify();
    }

    /// Drive host omnibox autocomplete: emit the current palette text so the
    /// host runs its AutocompleteController and pushes back suggestions
    /// (WindowState.palette_suggestions), rendered below the open-tab matches.
    fn emit_palette_query(&self) {
        let input = self.state.borrow().palette_input.clone();
        let event = format!(
            r#"{{"type":"palette_query","input":"{}"}}"#,
            json_escape(&input)
        );
        self.send_event(&event);
    }
}

impl Render for BrowserFrame {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Library exit-slide drain FIRST, before any other state borrow this
        // frame: at t>=1 the library is gone and this very frame paints the
        // plain sidebar (no ghost frame, no nested borrow_mut mid-build).
        {
            let mut s = self.state.borrow_mut();
            let done = s
                .library
                .as_ref()
                .and_then(|lib| lib.closing)
                .map(|closing| closing.elapsed().as_millis() >= 160)
                .unwrap_or(false);
            if done {
                s.library = None;
                s.report_content_bounds();
            }
        }
        let (active_tab_id, url_text, palette_mode, palette_input, sidebar_width, ghost, empty_state, fullscreen) = {
            let state = self.state.borrow();
            (
                state.active_tab_id,
                format_url(&state.url_text),
                state.palette_mode,
                state.palette_input.clone(),
                state.effective_sidebar_width(),
                state.ghost.clone(),
                state.empty_state,
                state.fullscreen,
            )
        };
        // No tab, no address: the empty state's URL bar shows the quiet
        // placeholder, never the last tab's leftover text.
        let url_text = if empty_state { String::new() } else { url_text };
        // Auto-hide: the sidebar is a floating overlay, shown only while the
        // left edge is peeked. Real width + flags read directly (effective
        // width is 0 in autohide, which would otherwise look "collapsed").
        let (sidebar_autohide, sidebar_peek, real_sidebar_width, collapsed_flag) = {
            let s = self.state.borrow();
            (s.sidebar_autohide, s.sidebar_peek, s.sidebar_width, s.sidebar_collapsed)
        };

        // Space-switch POSITIONAL slide: reserved for the 2-finger trackpad
        // swipe gesture. A rail-dot click switches in
        // place — the §3.2 color travel below carries the transition alone.
        // `space_slide` keeps ticking as that travel's shared clock (and this
        // block keeps the 8ms notify task alive while it runs); it just no
        // longer moves the sidebar. When the swipe gesture lands, reintroduce
        // the offset for gesture-driven switches only.
        const SLIDE_MS: f32 = 160.0;
        let (slide_live, gesture_offset): (bool, f32) = {
            let mut state = self.state.borrow_mut();
            match state.space_slide {
                Some((dir, started)) => {
                    let t = (started.elapsed().as_secs_f32() * 1000.0 / SLIDE_MS).min(1.0);
                    if t >= 1.0 {
                        state.space_slide = None;
                        (false, 0.0)
                    } else {
                        let eased = 1.0 - (1.0 - t).powi(3);
                        (
                            true,
                            dir * f32::from(state.effective_sidebar_width()) * (1.0 - eased),
                        )
                    }
                }
                None => (false, 0.0),
            }
        };
        if !slide_live {
            self.gesture_slide = false;
        }
        // Positional slide ONLY for gesture-driven switches (two-finger
        // swipe); rail clicks ride the color travel alone.
        let slide_offset: f32 = if self.gesture_slide { gesture_offset } else { 0.0 };
        if slide_live {
            if self.slide_task.is_none() {
                self.slide_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep_going = this.update(cx, |frame, cx| {
                            let live = frame.state.borrow().space_slide.is_some();
                            cx.notify();
                            live
                        });
                        if !matches!(keep_going, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.slide_task = None;
        }

        // Loading pill: while the ACTIVE tab loads, a thin pill floats in the
        // top frame gutter — fades in, oscillates its length, fades out.
        let active_is_loading = {
            let state = self.state.borrow();
            state
                .active_tab_id
                .and_then(|id| state.tabs.iter().find(|tab| tab.id == id))
                .map(|tab| tab.is_loading)
                .unwrap_or(false)
        };
        if active_is_loading {
            self.pill_fade_out = None;
            if self.pill_started.is_none() {
                self.pill_started = Some(std::time::Instant::now());
            }
        } else if self.pill_started.is_some() && self.pill_fade_out.is_none() {
            self.pill_fade_out = Some(std::time::Instant::now());
        }
        if let Some(out) = self.pill_fade_out {
            if out.elapsed().as_millis() > 260 {
                self.pill_started = None;
                self.pill_fade_out = None;
            }
        }
        let pill: Option<(f32, f32)> = self.pill_started.map(|started| {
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
        if pill.is_some() {
            if self.pill_task.is_none() {
                self.pill_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep_going = this.update(cx, |frame, cx| {
                            let live = frame.pill_started.is_some();
                            cx.notify();
                            live
                        });
                        if !matches!(keep_going, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.pill_task = None;
        }
        let sidebar_collapsed = sidebar_width == px(0.0);
        let (sidebar_resizing, picker_dragging, theme_picker_open, tab_drag) = {
            let state = self.state.borrow();
            (
                state.sidebar_resizing,
                state.picker_drag.is_some(),
                state.theme_picker_open,
                state.tab_drag.clone(),
            )
        };
        // Zone-hover flags for the live drag (bounds are last paint's — one
        // frame of lag is imperceptible).
        let (dragging_regular, drag_over_favorites, drag_over_saved, (drag_insert_slot, saved_insert_slot)) = {
            let state = self.state.borrow();
            match tab_drag.as_ref().filter(|drag| drag.active) {
                Some(drag) => (
                    drag.source == crate::state::DragSource::List,
                    state
                        .favorites_zone_bounds
                        .is_some_and(|bounds| bounds.contains(&drag.position)),
                    state
                        .saved_zone_bounds
                        .is_some_and(|bounds| bounds.contains(&drag.position)),
                    (state.drag_insert_slot, state.saved_insert_slot),
                ),
                None => (false, false, false, (None, None)),
            }
        };
        let own_state = Rc::as_ptr(&self.state);
        let other_active_tabs: Vec<uuid::Uuid> = WINDOWS.with(|windows| {
            windows
                .borrow()
                .iter()
                .filter(|entry| !std::ptr::eq(Rc::as_ptr(&entry.state), own_state))
                .filter_map(|entry| {
                    entry.state.try_borrow().ok().and_then(|s| s.active_tab_id)
                })
                .collect()
        });
        // Tabs, saved tabs, and the active space are PER-WINDOW (windows can
        // host different profiles); only the space list is global.
        let (tabs, saved_tabs, active_space_id, can_go_back, can_go_forward, url_bar_color) = {
            let state = self.state.borrow();
            (
                state.tabs.clone(),
                state.saved_tabs.clone(),
                state.active_space_id,
                state.can_go_back,
                state.can_go_forward,
                state.url_bar_color,
            )
        };
        let (spaces, favorites_hint_dismissed) = BROWSER.with(|browser| {
            let browser = browser.borrow();
            (browser.spaces.clone(), browser.favorites_hint_dismissed)
        });

        // §3.1 tab arrival: diff this frame's tab ids against last frame's to
        // find fresh arrivals, and stamp each with a birth Instant so its row
        // grows in. The first render only *seeds* the id set (no cascade on
        // launch); a burst of >8 arrivals (session restore) also seeds silently.
        {
            let now = std::time::Instant::now();
            let current: std::collections::HashSet<uuid::Uuid> =
                tabs.iter().map(|t| t.id).collect();
            if self.tabs_seeded {
                let arrivals: Vec<uuid::Uuid> = current
                    .iter()
                    .copied()
                    .filter(|id| !self.known_tab_ids.contains(id))
                    .collect();
                if arrivals.len() <= 8 {
                    for id in arrivals {
                        self.row_born.insert(id, now);
                    }
                }
                // Departure twins: ids gone from the push collapse shut in
                // place from a last-frame snapshot (same burst guard — a
                // space switch must not play a cascade of funerals).
                let departures: Vec<uuid::Uuid> = self
                    .known_tab_ids
                    .iter()
                    .copied()
                    .filter(|id| !current.contains(id))
                    .collect();
                if departures.len() <= 8 {
                    for id in departures {
                        if let Some((ix, tab)) = self
                            .last_regular
                            .iter()
                            .enumerate()
                            .find(|(_, t)| t.id == id)
                            .map(|(ix, t)| (ix, t.clone()))
                        {
                            self.row_dying.insert(id, (now, ix, tab));
                        }
                    }
                }
            } else {
                self.tabs_seeded = true;
            }
            self.row_born
                .retain(|id, born| current.contains(id) && born.elapsed().as_millis() < 140);
            self.row_dying
                .retain(|_, (died, _, _)| died.elapsed().as_millis() < 100);
            self.last_regular = tabs.iter().filter(|t| !t.is_pinned).cloned().collect();
            self.known_tab_ids = current;
        }
        if !self.row_born.is_empty() || !self.row_dying.is_empty() {
            if self.list_anim_task.is_none() {
                self.list_anim_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep_going = this.update(cx, |frame, cx| {
                            let live =
                                !frame.row_born.is_empty() || !frame.row_dying.is_empty();
                            cx.notify();
                            live
                        });
                        if !matches!(keep_going, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.list_anim_task = None;
        }

        // Re-resolve this window's chrome tokens from the ACTIVE space's theme
        // so switching spaces retints the whole frame. Falls back to
        // default_dark when no space is active/found. Assigning `self.theme`
        // keeps every `&self.theme` render helper on the resolved tokens.
        let target_theme = spaces
            .iter()
            .find(|space| Some(space.id) == active_space_id)
            .map(|space| Theme::resolve(&space.theme))
            .unwrap_or_else(Theme::default_dark);
        let slide_now = self.state.borrow().space_slide;
        self.theme = match slide_now {
            Some((_dir, started)) => {
                let from = match &self.theme_travel {
                    Some((s, from)) if *s == started => from.clone(),
                    _ => {
                        // First frame of this slide: self.theme still holds the
                        // outgoing space's tokens — that's our "from".
                        let from = self.theme.clone();
                        self.theme_travel = Some((started, from.clone()));
                        from
                    }
                };
                let t = (started.elapsed().as_secs_f32() * 1000.0 / SLIDE_MS).min(1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                Theme::lerp(&from, &target_theme, eased)
            }
            None => {
                self.theme_travel = None;
                target_theme
            }
        };
        let theme = self.theme.clone();

        let active_saved: Vec<crate::state::SavedTab> = saved_tabs
            .into_iter()
            .filter(|saved| Some(saved.space_id) == active_space_id)
            .collect();

        // HTML5 fullscreen: paint NOTHING — no sidebar, strip, edges, or ring.
        // The content hole is the whole window (report_content_bounds returns
        // full-window while fullscreen), so the web content fills the screen.
        // Keep focus + key routing so Escape/F exit fullscreen reach the page.
        if fullscreen {
            return div()
                .id("browser-frame")
                .size_full()
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key_down));
        }

        let edge = theme.metrics.edge_padding;
        let radius = theme.metrics.island_radius;
        let bar_height = theme.metrics.top_bar_height;

        // Sidebar: gradient + grain backdrop with the chrome column stacked
        // above. Built once here (rather than inline) so the collapsed case is
        // a simple `None` — no zero-width children painting squeezed artifacts.
        // The sidebar is hidden when: Cmd+S-collapsed, fullscreen, or
        // auto-hidden and not currently peeked. When auto-hidden it renders
        // at its REAL width (effective is 0 so content fills) as a floating
        // overlay with a shadow.
        let sidebar_hidden = collapsed_flag
            || fullscreen
            || (sidebar_autohide && !sidebar_peek);
        let sidebar = if sidebar_hidden {
            None
        } else {
            let (pinned, regular): (Vec<_>, Vec<_>) =
                tabs.iter().partition(|tab| tab.is_pinned);
            let active_space = spaces
                .iter()
                .find(|space| Some(space.id) == active_space_id)
                .cloned();
            let favorites_card =
                pinned.is_empty() && (!favorites_hint_dismissed || dragging_regular);
            let show_favorites = !pinned.is_empty() || favorites_card;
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
                        let (dx, dy) = match event.delta {
                            gpui::ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
                            gpui::ScrollDelta::Lines(l) => (l.x * 20.0, l.y * 20.0),
                        };
                        // A quiet gap starts a fresh gesture.
                        if this
                            .swipe_last
                            .map(|t| t.elapsed().as_millis() > 350)
                            .unwrap_or(true)
                        {
                            this.swipe_accum = 0.0;
                            this.swipe_fired = false;
                        }
                        this.swipe_last = Some(std::time::Instant::now());
                        if dx.abs() <= dy.abs() {
                            return;
                        }
                        this.swipe_accum += dx;
                        if !this.swipe_fired && this.swipe_accum.abs() > 70.0 {
                            this.swipe_fired = true;
                            // Natural scrolling: fingers LEFT -> negative dx ->
                            // the NEXT space slides in from the right.
                            let forward = this.swipe_accum < 0.0;
                            this.switch_space_relative(forward, cx);
                        }
                    }))
                    // Gradient + grain backdrop, behind everything.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(components::space_backdrop(&theme)),
                    )
                    .when_some(self.state.borrow().library.clone(), |el, lib| {
                        el.child(self.render_library(&lib, cx))
                    })
                    // Chrome column, above the backdrop. During a space
                    // switch it slides in from the target's rail direction
                    // (left/right override the inset for a pure translate).
                    // The library adds its own rightward shift.
                    .child({
                        let lib_shift: f32 = {
                            let s = self.state.borrow();
                            let w = f32::from(s.effective_sidebar_width());
                            match s.library.as_ref() {
                                Some(lib) => match lib.closing {
                                    // t>=1 never renders: the top-of-render
                                    // drain removed it already.
                                    Some(closing) => {
                                        let t = (closing.elapsed().as_secs_f32()
                                            * 1000.0
                                            / 160.0)
                                            .min(1.0);
                                        // Strip arrives back: ease-out of the
                                        // return leg.
                                        w * (1.0 - (1.0 - (1.0 - t).powi(3)))
                                    }
                                    None => {
                                        let t = (lib.opened_at.elapsed().as_secs_f32()
                                            * 1000.0
                                            / 160.0)
                                            .min(1.0);
                                        w * (1.0 - (1.0 - t).powi(3))
                                    }
                                },
                                None => 0.0,
                            }
                        };
                        div()
                            .absolute()
                            .inset_0()
                            .left(px(slide_offset + lib_shift))
                            .right(px(-(slide_offset + lib_shift)))
                            // While the library is beneath, the strip is an
                            // opaque card sliding over it (else the rows
                            // ghost against the library).
                            .when(lib_shift > 0.0, |el| el.bg(theme.frame_base))
                            .flex()
                            .flex_col()
                            .pt(bar_height)
                            .px(theme.space.md)
                            .when(show_favorites, |sidebar| {
                                let hovered = drag_over_favorites && dragging_regular;
                                let mut zone = div()
                                    .relative()
                                    .mb(theme.space.md)
                                    .rounded(theme.radius.md)
                                    .child(self.drop_zone_probe(1));
                                if pinned.is_empty() {
                                    zone = zone.child(self.render_favorites_card(hovered, cx));
                                } else {
                                    let mut grid = div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(theme.space.sm)
                                        .p(theme.space.sm)
                                        .min_h(px(42.0))
                                        .rounded(theme.radius.md)
                                        .children(pinned.iter().map(|tab| {
                                            self.render_pinned_tab(tab, active_tab_id, cx)
                                        }));
                                    // No armed outline on the grid: it simply
                                    // lights up under the dragged tab.
                                    if hovered {
                                        grid = grid.bg(theme.surface_active);
                                    }
                                    zone = zone.child(grid);
                                }
                                sidebar.child(zone)
                            })
                            .when_some(active_space, |col, space| {
                                // Saved rows with the insertion line at the
                                // hovered slot while a Today tab drags over.
                                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                                for (ix, saved_tab) in active_saved.iter().enumerate() {
                                    if saved_insert_slot == Some(ix) {
                                        rows.push(
                                            self.render_insert_line().into_any_element(),
                                        );
                                    }
                                    rows.push(
                                        self.render_saved_tab_row(saved_tab, cx)
                                            .into_any_element(),
                                    );
                                }
                                if saved_insert_slot == Some(active_saved.len()) {
                                    rows.push(self.render_insert_line().into_any_element());
                                }
                                let mut zone = div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .pb(theme.space.md)
                                    .rounded(theme.radius.md)
                                    .child(self.drop_zone_probe(2))
                                    .child(self.render_space_header(&space, cx))
                                    // Collapsed header hides the saved rows;
                                    // a live drag re-reveals them so the drop
                                    // target is never blind (favorites-card
                                    // pattern).
                                    .when(!self.saved_collapsed || dragging_regular, |zone| {
                                        zone.children(rows)
                                    });
                                if drag_over_saved && dragging_regular {
                                    zone = zone.bg(theme.surface_active);
                                }
                                col.child(zone)
                            })
                            .child(self.render_reading_list_section(cx))
                            .child(self.render_notes_section(cx))
                            .child(
                                div()
                                    .h(px(1.0))
                                    .mx(theme.space.md)
                                    .my(theme.space.sm)
                                    .bg(theme.border),
                            )
                            .child(self.render_new_tab_button(palette_mode, cx))
                            .child({
                                // Today list. While a List drag hovers it, a
                                // thin line marks the insertion slot.
                                // Split members render ADJACENT (registry
                                // order doesn't track the native tab-strip
                                // reorder): the group's second member is
                                // pulled up under the first.
                                let regular: Vec<&crate::state::Tab> = {
                                    let mut ordered = Vec::with_capacity(regular.len());
                                    let mut used: std::collections::HashSet<uuid::Uuid> =
                                        std::collections::HashSet::new();
                                    for tab in regular.iter().copied() {
                                        if used.contains(&tab.id) {
                                            continue;
                                        }
                                        used.insert(tab.id);
                                        ordered.push(tab);
                                        if tab.split_group != 0 {
                                            if let Some(partner) = regular
                                                .iter()
                                                .copied()
                                                .find(|t| {
                                                    t.split_group == tab.split_group
                                                        && t.id != tab.id
                                                        && !used.contains(&t.id)
                                                })
                                            {
                                                used.insert(partner.id);
                                                ordered.push(partner);
                                            }
                                        }
                                    }
                                    ordered
                                };
                                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                                // §3.1 departures: rows that just closed
                                // collapse shut at their former index — the
                                // reverse of the arrival breathe (100ms
                                // EASE_IN_CUBIC, ink leads out).
                                let mut dying: Vec<(usize, f32, crate::state::Tab)> = self
                                    .row_dying
                                    .values()
                                    .map(|(died, ix, tab)| {
                                        let t = (died.elapsed().as_secs_f32() * 1000.0
                                            / 100.0)
                                            .min(1.0);
                                        (*ix, t, tab.clone())
                                    })
                                    .collect();
                                dying.sort_by_key(|(ix, _, _)| *ix);
                                let row_h = f32::from(theme.metrics.sidebar_row_height);
                                let mut push_ghost =
                                    |rows: &mut Vec<gpui::AnyElement>, t: f32, tab: &crate::state::Tab| {
                                        let e = t * t * t;
                                        let op = (1.0 - t / 0.4).clamp(0.0, 1.0);
                                        rows.push(
                                            div()
                                                .h(px(row_h * (1.0 - e)))
                                                .overflow_hidden()
                                                .opacity(op)
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .h(px(row_h))
                                                        .px(px(10.0))
                                                        .text_size(theme.text.sidebar_row)
                                                        .text_color(theme.text_secondary)
                                                        .child(self.render_favicon_slot(tab, true))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .child(tab.title.clone()),
                                                        ),
                                                )
                                                .into_any_element(),
                                        );
                                    };
                                let mut skip_next = false;
                                for (ix, tab) in regular.iter().enumerate() {
                                    while dying
                                        .first()
                                        .is_some_and(|(dix, _, _)| *dix <= ix)
                                    {
                                        let (_, t, dead) = dying.remove(0);
                                        push_ghost(&mut rows, t, &dead);
                                    }
                                    if skip_next {
                                        skip_next = false;
                                        continue;
                                    }
                                    if drag_insert_slot == Some(ix) {
                                        rows.push(self.render_insert_line().into_any_element());
                                    }
                                    let viewed_elsewhere =
                                        other_active_tabs.contains(&tab.id);
                                    // Split pair: two contiguous same-group
                                    // rows fuse into one plate+rail object; the
                                    // top row is the LEFT pane.
                                    if tab.split_group != 0
                                        && regular
                                            .get(ix + 1)
                                            .is_some_and(|next| next.split_group == tab.split_group)
                                    {
                                        let next = regular[ix + 1];
                                        let top = self
                                            .render_tab(tab, active_tab_id, viewed_elsewhere, ix, cx)
                                            .into_any_element();
                                        let bottom_viewed =
                                            other_active_tabs.contains(&next.id);
                                        let bottom = self
                                            .render_tab(next, active_tab_id, bottom_viewed, ix + 1, cx)
                                            .into_any_element();
                                        rows.push(self.render_split_pair(
                                            tab.split_group,
                                            top,
                                            bottom,
                                            cx,
                                        ));
                                        skip_next = true;
                                        continue;
                                    }
                                    let row = self
                                        .render_tab(tab, active_tab_id, viewed_elsewhere, ix, cx)
                                        .into_any_element();
                                    // §3.1: a freshly-arrived row breathes open —
                                    // height 0→28 (eased), ink fades in on the
                                    // back 60% so structure leads, title follows.
                                    let born = self.row_born.get(&tab.id).map(|born| {
                                        (born.elapsed().as_secs_f32() * 1000.0 / 140.0).min(1.0)
                                    });
                                    match born {
                                        Some(t) if t < 1.0 => {
                                            let e = 1.0 - (1.0 - t).powi(3);
                                            let row_h = f32::from(
                                                theme.metrics.sidebar_row_height,
                                            );
                                            let op = ((e - 0.4) / 0.6).clamp(0.0, 1.0);
                                            rows.push(
                                                div()
                                                    .h(px(row_h * e))
                                                    .overflow_hidden()
                                                    .opacity(op)
                                                    .child(row)
                                                    .into_any_element(),
                                            );
                                        }
                                        _ => rows.push(row),
                                    }
                                }
                                for (_, t, dead) in dying {
                                    push_ghost(&mut rows, t, &dead);
                                }
                                if drag_insert_slot == Some(regular.len()) {
                                    rows.push(self.render_insert_line().into_any_element());
                                }
                                div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .pt(theme.space.md)
                                    .gap(px(1.0))
                                    .overflow_hidden()
                                    .child(self.drop_zone_probe(3))
                                    .children(rows)
                            })
                            .child(self.render_spaces_rail(&spaces, active_space_id, cx))
                    })
                    // Downloads hover sheet: sidebar-level so it occludes the
                    // strip rows and stays interactive under the pointer.
                    .children(self.render_downloads_sheet(cx)),
            )
        };

        let mut root = div()
            .id("browser-frame")
            .size_full()
            // Position tap only — no notify; hover eviction reads it.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, _| {
                this.last_mouse = Some(event.position);
            }))
            .font_family(".SystemUIFont")
            .text_xs()
            .text_color(theme.text_primary)
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            // While the sidebar resize handle is dragged, track the pointer
            // at the window level: the root's hitbox spans the window, so
            // these fire for moves anywhere in it. up_out catches releases
            // outside the window (position beyond the root's bounds).
            .when(sidebar_resizing, |root| {
                root.on_mouse_move(cx.listener(
                    |this, event: &gpui::MouseMoveEvent, _, cx| {
                        this.update_sidebar_resize(event.position.x, cx);
                    },
                ))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.end_sidebar_resize(cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.end_sidebar_resize(cx)),
                )
            })
            // Tab drags (drag-to-pin / drag-to-save) track the pointer at the
            // window level for the same reason: the gesture may cross the
            // web-content island (the host forwards the full stream while a
            // GPUI press is captured). These listeners are ALWAYS registered
            // (guarded inside on `tab_drag`), never `.when(dragging)`: a
            // quick click's mouse-up can arrive before the re-render that
            // would have added conditional listeners, leaving a zombie drag
            // candidate that later cursor movement "activates" buttonless.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.state.borrow().tab_drag.is_none() {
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
                    if this.state.borrow().tab_drag.is_some() {
                        this.end_tab_drag(event.position, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.state.borrow().tab_drag.is_some() {
                        this.cancel_tab_drag(cx);
                    }
                }),
            )
            // Theme-picker puck / grain drags track the pointer at the window
            // level too (same rationale as the sidebar resize handle: a drag
            // can travel over the web-content region). The picker probe stores
            // each control's bounds, so `update_*` maps absolute positions.
            .when(picker_dragging, |root| {
                root.on_mouse_move(cx.listener(
                    |this, event: &gpui::MouseMoveEvent, _, cx| {
                        let drag = this.state.borrow().picker_drag;
                        match drag {
                            Some(PickerDrag::ColorField) => {
                                this.update_color_field(event.position, cx)
                            }
                            Some(PickerDrag::Grain) => this.update_grain(event.position, cx),
                            Some(PickerDrag::Stop(_)) => {
                                this.update_stop_drag(event.position, cx)
                            }
                            None => {}
                        }
                    },
                ))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
                )
            })
            // No root background: the content region stays transparent — web
            // content (a native view BEHIND the GPUI layer) shows through it.
            //
            // Rounded-corner ring around the content hole, painted FIRST: the
            // hole is a rectangle but the web-content layer clips to rounded
            // corners, so the four corner notches would otherwise show the
            // desktop through the transparent window. A border ring inflated
            // by the radius has its inner edge exactly on the island's rounded
            // outline and paints those notches frame-color. It must paint
            // BELOW the sidebar/top bar: its borders overlap their inner
            // `radius` px, and painting it above clipped every rounded hover
            // background near the island edge (the "cut off corners" bug).
            .child({
                let r: f32 = radius.into();
                let mut ring = div()
                    .absolute()
                    .left(sidebar_width - radius)
                    .top(edge - radius)
                    .right(edge - radius)
                    .bottom(edge - radius)
                    .rounded(px(r * 2.0))
                    .border_color(theme.frame_base);
                let border_width: gpui::AbsoluteLength = radius.into();
                let style = ring.style();
                style.border_widths.top = Some(border_width);
                style.border_widths.bottom = Some(border_width);
                style.border_widths.left = Some(border_width);
                style.border_widths.right = Some(border_width);
                ring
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
                        .bg(theme.edge_bg)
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
                root.on_mouse_move(cx.listener(
                    move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.position.x >= real_sidebar_width - px(6.0) {
                            let mut s = this.state.borrow_mut();
                            if s.sidebar_peek {
                                s.sidebar_peek = false;
                                drop(s);
                                cx.notify();
                            }
                        }
                    },
                ))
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
            // Top frame gutter above the strip (frame-colored, like the
            // other edges); the loading pill floats inside it.
            .child({
                let mut gutter = div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right_0()
                    .h(edge)
                    .bg(theme.edge_bg)
                    .flex()
                    .items_center()
                    .justify_center();
                if let Some((opacity, frac)) = pill {
                    gutter = gutter.child(
                        div()
                            .h(px(3.0))
                            .w(gpui::relative(frac))
                            .rounded_full()
                            .bg(theme.text_primary.alpha(0.85 * opacity)),
                    );
                }
                gutter
            })
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top(edge)
                    .right(edge)
                    .h(bar_height)
                    .bg(url_bar_color.unwrap_or(theme.viewport_top_bg))
                    .rounded_tl(radius)
                    .rounded_tr(radius)
                    .border_b_1()
                    // P0: derive the hairline from the ACTUAL strip color so a
                    // light page (Google/Wikipedia) doesn't get a white-on-white
                    // strip. Same for the URL text + nav/site glyphs below.
                    .border_color(
                        theme
                            .strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg))
                            .border,
                    )
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .px(theme.space.md)
                    // Collapsed: keep the nav cluster clear of the traffic
                    // lights, which the bar now spans across.
                    .when(sidebar_collapsed, |bar| bar.pl(px(80.0)))
                    .child(components::nav_buttons_ink(
                        &theme,
                        can_go_back,
                        can_go_forward,
                        NavHandlers {
                            on_back: Box::new(cx.listener(|this, _, _, _| {
                                this.send_event(components::NAV_BACK_EVENT)
                            })),
                            on_forward: Box::new(cx.listener(|this, _, _, _| {
                                this.send_event(components::NAV_FORWARD_EVENT)
                            })),
                            on_reload: Box::new(cx.listener(|this, _, _, _| {
                                this.send_event(components::NAV_RELOAD_EVENT)
                            })),
                        },
                        theme.strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg)),
                    ))
                    // Stealth URL: quiet centered text, brightens on hover,
                    // click opens the palette in Navigate mode.
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .id("url-bar")
                                    .min_w(px(220.0))
                                    .max_w(px(520.0))
                                    .h(px(26.0))
                                    .px(px(12.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(theme.radius.full)
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .text_size(theme.text.url_text)
                                    // P0: ink derived from the strip's real
                                    // (page-color) background for legibility.
                                    .text_color(
                                        theme
                                            .strip_ink(
                                                url_bar_color
                                                    .unwrap_or(theme.viewport_top_bg),
                                            )
                                            .muted,
                                    )
                                    .hover(|s| {
                                        let ink = theme.strip_ink(
                                            url_bar_color.unwrap_or(theme.viewport_top_bg),
                                        );
                                        s.bg(ink.hover_fill).text_color(ink.text)
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.open_palette(
                                                PaletteMode::Navigate,
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(if url_text.is_empty() {
                                        "Search or enter address".to_string()
                                    } else {
                                        url_text
                                    }),
                            ),
                    )
                    // Site controls (placeholders until the host grows
                    // handlers; unknown events just log as unhandled).
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.xs)
                            .children({
                                let zoom = self.state.borrow().zoom_percent;
                                // Ink resolves against the page-colored strip, not
                                // space ink (review #4 P0-1: was white-on-white on
                                // light pages).
                                let zink = theme
                                    .strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg));
                                (zoom != 100).then(|| {
                                    div()
                                        .id("zoom-indicator")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(24.0))
                                        .px(px(6.0))
                                        .rounded(theme.radius.sm)
                                        .cursor_pointer()
                                        .text_size(theme.text.section_header)
                                        .text_color(zink.muted)
                                        .hover(move |s| {
                                            s.bg(zink.hover_fill).text_color(zink.text)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, _| {
                                                this.send_event(r#"{"type":"zoom_reset"}"#);
                                            }),
                                        )
                                        .child(format!("{zoom}%"))
                                })
                            })
                            .children({
                                let actions = self.state.borrow().extension_actions.clone();
                                let strip_bg = url_bar_color.unwrap_or(theme.viewport_top_bg);
                                let ink = theme.strip_ink(strip_bg);
                                let ext_hover = ink.hover_fill;
                                let ext_muted = ink.muted;
                                actions.into_iter().map(|action| {
                                    let id = action.id.clone();
                                    // P0-2/§2.1: radius.sm to match the strip button
                                    // family; hover fill + glyph derive from strip ink.
                                    let mut btn = div()
                                        .id(ElementId::Name(
                                            format!("ext-{}", action.id).into(),
                                        ))
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(28.0))
                                        .rounded(theme.radius.sm)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(ext_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                                                // Anchor rect for the popup: the click
                                                // lands inside the 28px button, so a
                                                // 28px square centered on the pointer
                                                // IS the button rect (window-local
                                                // logical px; host converts to screen).
                                                let bx = f32::from(event.position.x) - 14.0;
                                                let by = f32::from(event.position.y) - 14.0;
                                                this.send_event(&format!(
                                                    r#"{{"type":"extension_action_clicked","id":"{id}","x":{bx:.0},"y":{by:.0},"w":28,"h":28}}"#
                                                ));
                                            }),
                                        );
                                    if let Some(png) = &action.icon_png {
                                        let image = std::sync::Arc::new(Image::from_bytes(
                                            ImageFormat::Png,
                                            (**png).clone(),
                                        ));
                                        // Full-color favicons shouldn't outshine the
                                        // strip's muted ink.
                                        btn = btn.child(
                                            img(image)
                                                .size(px(16.0))
                                                .rounded(theme.radius.xs)
                                                .opacity(0.80),
                                        );
                                    } else {
                                        btn = btn.child(crate::icons::icon(
                                            crate::icons::PUZZLE,
                                            px(16.0),
                                            ext_muted,
                                        ));
                                    }
                                    // Badge: a count chip die-cut from the strip
                                    // (punch-out ring), overhanging the corner.
                                    if !action.badge.is_empty() {
                                        btn = btn.child(
                                            div()
                                                .absolute()
                                                .bottom(px(-2.0))
                                                .right(px(-2.0))
                                                .h(px(13.0))
                                                .min_w(px(13.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .px(px(3.0))
                                                .rounded(theme.radius.full)
                                                .border_1()
                                                .border_color(strip_bg)
                                                .bg(theme.badge_bg)
                                                .text_size(px(8.0))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(theme.badge_text)
                                                .child(action.badge.clone()),
                                        );
                                    }
                                    btn
                                }).collect::<Vec<_>>()
                            })
                            .child({
                                let reader_active = {
                                    let s = self.state.borrow();
                                    s.active_tab_id
                                        .and_then(|aid| {
                                            s.tabs.iter().find(|t| t.id == aid).map(|t| t.is_reader)
                                        })
                                        .unwrap_or(false)
                                };
                                let btn = components::icon_button_ink(
                                    "reader-toggle",
                                    crate::icons::BOOK_OPEN,
                                    &theme,
                                    true,
                                    theme.strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg)),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, _| {
                                        this.send_event(r#"{"type":"reader_toggle"}"#);
                                    }),
                                );
                                if reader_active {
                                    // Held fill from strip ink; the glyph's own
                                    // group-hover ink stays correct (P0-1: was
                                    // white-based space ink on the page strip).
                                    btn.bg(theme
                                        .strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg))
                                        .active_fill)
                                } else {
                                    btn
                                }
                            })
                            .child(
                                components::icon_button_ink("site-menu", crate::icons::CHEVRON_DOWN, &theme, true, theme.strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, _| {
                                            this.send_event(
                                                r#"{"type":"site_menu_requested"}"#,
                                            );
                                        }),
                                    ),
                            )
                            .child({
                                // §1.7: SLIDERS opens the Boost editor (host path
                                // already built); held while the panel is open.
                                let strip_ink =
                                    theme.strip_ink(url_bar_color.unwrap_or(theme.viewport_top_bg));
                                let boost_open = self.state.borrow().boost_editor.is_some();
                                let mut btn = components::icon_button_ink(
                                    "site-settings",
                                    crate::icons::SLIDERS,
                                    &theme,
                                    true,
                                    strip_ink,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, _| {
                                        this.send_event(r#"{"type":"boost_editor_requested"}"#);
                                    }),
                                );
                                if boost_open {
                                    btn = btn.bg(strip_ink.active_fill);
                                }
                                btn
                            }),
                    ),
            )
            // Right frame edge (full height; 2-stop gradient approximation of
            // the sidebar backdrop so the frame reads as one surface).
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top_0()
                    .w(edge)
                    .bottom_0()
                    .bg(theme.frame_background()),
            )
            // Bottom frame edge.
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .bottom_0()
                    .right_0()
                    .h(edge)
                    .bg(theme.edge_bg),
            )
            // Sidebar resize handle: a 4px strip straddling the sidebar's
            // right edge, painted after the sidebar children so it wins the
            // hit test at the edge. Hidden while collapsed.
            .when(!sidebar_collapsed, |root| {
                root.child(
                    div()
                        .id("sidebar-resize-handle")
                        .absolute()
                        .left(sidebar_width - px(2.0))
                        .top_0()
                        .bottom_0()
                        .w(px(4.0))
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

        if let Some((ghost_tab_id, ghost_title)) = ghost {
            root = root.child(self.render_ghost(
                ghost_tab_id,
                &ghost_title,
                sidebar_width,
                bar_height,
                cx,
            ));
        }
        // Landing arrival edge: when the empty state first appears, arm the
        // arrival clock (frost condense + greeting settle + tile stagger).
        if empty_state && !self.prev_empty_state {
            self.landing_arrival = Some(std::time::Instant::now());
        }
        self.prev_empty_state = empty_state;
        if empty_state {
            let space_name = spaces
                .iter()
                .find(|s| Some(s.id) == active_space_id)
                .map(|s| s.name.clone())
                .unwrap_or_default();
            let archived = self.state.borrow().archived_tabs.clone();
            root = root.child(self.render_landing(
                &tabs,
                &active_saved,
                &archived,
                &space_name,
                &palette_input,
                sidebar_width,
                cx,
            ));
            // 16ms arrival clock, alive until the last tile settles (~400ms).
            let arriving = self
                .landing_arrival
                .map(|a| a.elapsed().as_millis() < 400)
                .unwrap_or(false);
            if arriving {
                if self.landing_task.is_none() {
                    self.landing_task = Some(cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(16))
                                .await;
                            let keep_going = this.update(cx, |frame, cx| {
                                let live = frame
                                    .landing_arrival
                                    .map(|a| a.elapsed().as_millis() < 400)
                                    .unwrap_or(false);
                                cx.notify();
                                live
                            });
                            if !matches!(keep_going, Ok(true)) {
                                break;
                            }
                        }
                    }));
                }
            } else {
                self.landing_task = None;
                self.landing_arrival = None;
            }
        } else {
            self.landing_task = None;
        }

        if palette_mode != PaletteMode::Closed {
            let (cursor, select_all) = {
                let state = self.state.borrow();
                (clamped_cursor(&state), state.palette_select_all)
            };
            root = root.child(self.render_command_palette(
                palette_mode,
                &palette_input,
                cursor,
                select_all,
                // Empty state: the palette is an INLINE element over the
                // island — no dimming overlay, no outside-click dismiss, and
                // the sidebar (favorites/saved) stays fully clickable.
                empty_state,
                sidebar_width,
                cx,
            ));
        }

        if theme_picker_open {
            if let Some(space_theme) = spaces
                .iter()
                .find(|space| Some(space.id) == active_space_id)
                .map(|space| space.theme.clone())
            {
                root = root.child(self.render_theme_picker(&space_theme, cx));
            }
        }

        // Tab context menu: a small popover (Split / Rename / Copy / Close)
        // anchored at the right-click, over a transparent full-window backdrop
        // that dismisses it on an outside click.
        let tab_menu = self.state.borrow().tab_menu.clone();
        if let Some((menu_tab_id, pos)) = tab_menu {
            root = root.child(self.render_tab_context_menu(menu_tab_id, pos, cx));
        }

        // Boost editor (per-site CSS) floats top-right over the island.
        let boost = self.state.borrow().boost_editor.clone();
        if let Some(editor) = boost {
            root = root.child(self.render_boost_editor(&editor, cx));
            // Its own 16ms clock drives the open bloom + the Saved flash.
            if self.boost_task.is_none() {
                self.boost_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep_going = this.update(cx, |frame, cx| {
                            let live = frame.state.borrow().boost_editor.is_some();
                            cx.notify();
                            live
                        });
                        if !matches!(keep_going, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.boost_task = None;
        }

        // Note capture panel (per-space quick capture) — same top-right anchor
        // as the boost panel (the two are mutually exclusive).
        let note = self.state.borrow().note_editor.clone();
        if let Some(editor) = note {
            // Autosave: flush when the debounce elapses, before rendering.
            let due = editor
                .last_edit
                .map(|t| t.elapsed().as_millis() >= 600)
                .unwrap_or(false);
            if due {
                self.flush_note();
            }
            // Close exit completes → clear the state.
            if let Some(started) = editor.closing {
                if started.elapsed().as_millis() >= 100 {
                    self.state.borrow_mut().note_editor = None;
                }
            }
            let editor = self.state.borrow().note_editor.clone();
            if let Some(editor) = editor {
                root = root.child(self.render_note_editor(&editor, cx));
            }
            if self.note_panel_task.is_none() {
                self.note_panel_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep_going = this.update(cx, |frame, cx| {
                            let live = frame.state.borrow().note_editor.is_some();
                            cx.notify();
                            live
                        });
                        if !matches!(keep_going, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.note_panel_task = None;
        }

        // History browse panel (palette's bigger sibling) over a dismiss scrim.
        let hist = self.state.borrow().history_panel.clone();
        if let Some(panel) = hist {
            root = root.child(self.render_history_panel(&panel, cx));
            // Short notify loop for the 120ms open bloom.
            if panel.opened_at.elapsed().as_millis() < 160 && self.bloom_task.is_none() {
                self.bloom_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep = this.update(cx, |frame, cx| {
                            let live = frame
                                .state
                                .borrow()
                                .history_panel
                                .as_ref()
                                .map(|p| p.opened_at.elapsed().as_millis() < 160)
                                .unwrap_or(false);
                            cx.notify();
                            live
                        });
                        if !matches!(keep, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        }

        // Library slide clock: while the enter/exit slide runs, keep frames
        // coming; the exit drains `library` at t=1 (render-side, like the
        // space-slide clock). Reuses bloom_task (one of these at a time).
        {
            let animating = {
                let mut s = self.state.borrow_mut();
                match s.library.as_ref() {
                    Some(lib) => match lib.closing {
                        // The shift computation drains at t>=1; stay live a
                        // beat past 160 so that frame definitely renders.
                        Some(closing) => closing.elapsed().as_millis() < 170,
                        None => lib.opened_at.elapsed().as_millis() < 160,
                    },
                    None => false,
                }
            };
            if !animating {
                self.lib_task = None;
            } else if self.lib_task.is_none() {
                self.lib_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep = this.update(cx, |frame, cx| {
                            let live = frame
                                .state
                                .borrow()
                                .library
                                .as_ref()
                                .map(|lib| {
                                    lib.closing
                                        .map(|c| c.elapsed().as_millis() < 170)
                                        .unwrap_or(lib.opened_at.elapsed().as_millis() < 170)
                                })
                                .unwrap_or(false);
                            cx.notify();
                            live
                        });
                        if !matches!(keep, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        }

        // Account popover (rail avatar chip): a context-menu panel over a
        // full-window dismiss backdrop.
        if self.acct_popover {
            let account = self.state.borrow().account.clone();
            match account {
                Some(account) if account.signed_in => {
                    root = root.child(self.render_account_popover(&account, cx));
                }
                _ => self.acct_popover = false,
            }
        }

        // Drag ghost: a floating favicon+title pill trailing the pointer while
        // a tab drag is past the threshold. Offset from the cursor so it never
        // sits under it (the pointer must keep hitting rows and drop zones).
        if let Some(drag) = tab_drag.as_ref().filter(|drag| drag.active) {
            let as_tile = drag_over_favorites
                && drag.source == crate::state::DragSource::List;
            // §3.3: morph between row and tile over 120ms when the zone flips
            // (the drag already repaints every frame — this is the clock).
            if as_tile != self.prev_as_tile {
                self.ghost_morph = Some((std::time::Instant::now(), as_tile));
                self.prev_as_tile = as_tile;
            }
            let tile_ness = match self.ghost_morph {
                Some((started, target)) => {
                    let t = (started.elapsed().as_secs_f32() * 1000.0 / 120.0).min(1.0);
                    let eased = 1.0 - (1.0 - t).powi(3);
                    if target { eased } else { 1.0 - eased }
                }
                None => {
                    if as_tile { 1.0 } else { 0.0 }
                }
            };
            root = root.child(self.render_drag_ghost(drag, sidebar_width, tile_ness));
        } else {
            self.ghost_morph = None;
            self.prev_as_tile = false;
        }

        root
    }
}

impl BrowserFrame {
    fn render_new_tab_button(
        &self,
        palette_mode: PaletteMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let is_active = palette_mode == PaletteMode::NewTab;

        let mut button = div()
            .id("new-tab")
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            .px(theme.space.md)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .text_color(theme.text_muted)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.open_palette(PaletteMode::NewTab, window, cx);
                }),
            );

        if is_active {
            button = button
                .bg(theme.surface_active)
                .text_color(theme.text_primary);
        } else {
            button = button
                .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_secondary));
        }

        button.gap(theme.space.sm).child(crate::icons::icon(
            crate::icons::PLUS,
            px(16.0),
            if is_active {
                theme.text_primary
            } else {
                theme.text_muted
            },
        ))
        .child("New Tab")
    }

    /// Leading 16x16 favicon slot: the tab's PNG bitmap when the host has one,
    /// a muted pulsing-free dot while loading, else a muted placeholder square
    /// so every row's title aligns. (Bitmaps, not URLs — the embedded GPUI app
    /// can't fetch http favicons; see patches/favicons.md.)
    /// A cached gpui Image for host-pushed PNG bytes (favicons, file icons,
    /// media thumbnails). See `image_cache`.
    fn cached_image(&self, png: &std::sync::Arc<Vec<u8>>) -> std::sync::Arc<Image> {
        let key = std::sync::Arc::as_ptr(png) as *const u8 as usize;
        let mut cache = self.image_cache.borrow_mut();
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

    /// `gutter`: rows want the favicon to carry its own right margin toward
    /// the label; the pinned TILE centers the favicon in a 34px square, where
    /// that margin shoved it visibly left of center.
    fn render_favicon_slot(&self, tab: &crate::state::Tab, gutter: bool) -> gpui::AnyElement {
        let theme = &self.theme;
        let slot = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .when(gutter, |slot| slot.mr(theme.space.md));

        if let Some(png) = &tab.favicon_png {
            let image = self.cached_image(png);
            return slot
                .child(img(image).size(px(16.0)).rounded(theme.radius.xs))
                .into_any_element();
        }
        if tab.is_loading {
            // Accent dot (P1-7): a muted grey dot reads as a broken favicon; the
            // space accent reads as live activity, echoing the loading pill.
            return slot
                .child(
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(theme.accent),
                )
                .into_any_element();
        }
        slot.child(crate::icons::icon(
            crate::icons::GLOBE,
            px(14.0),
            theme.text_muted,
        ))
        .into_any_element()
    }

    fn render_space_header(
        &self,
        space: &crate::state::Space,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let collapsed = self.saved_collapsed;
        div()
            .id("space-header")
            .group("space-header")
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .h(px(34.0))
            .px(theme.space.md)
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            .cursor_pointer()
            .hover(|s| s.bg(theme.surface_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.saved_collapsed = !this.saved_collapsed;
                    cx.notify();
                }),
            )
            .text_size(theme.text.space_title)
            .text_color(theme.text_primary)
            .child(crate::icons::icon(
                if collapsed {
                    crate::icons::CHEVRON_RIGHT
                } else {
                    crate::icons::CHEVRON_DOWN
                },
                px(13.0),
                theme.text_muted,
            ))
            .child({
                // Inline rename: show an editable field (buffer + caret) in
                // place of the name when this space is the rename target.
                let renaming = self
                    .state
                    .borrow()
                    .rename_space
                    .as_ref()
                    .filter(|(id, _)| *id == space.id)
                    .map(|(_, buf)| buf.clone());
                if let Some(buf) = renaming {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(buf)
                        .child(
                            // Blinking caret, matching the palette's.
                            div()
                                .w(px(1.5))
                                .h(px(14.0))
                                .ml(px(1.0))
                                .bg(if self.blink_on {
                                    theme.text_primary
                                } else {
                                    theme.text_primary.alpha(0.0)
                                }),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(space.name.clone())
                        .into_any_element()
                }
            })
            .child(
                components::icon_button_small("space-theme", crate::icons::PALETTE, theme)
                    .invisible()
                    .group_hover("space-header", |s| s.visible())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_theme_picker(cx);
                        }),
                    ),
            )
            .child(
                components::icon_button_small("space-autohide", crate::icons::PANEL_LEFT, theme)
                    .invisible()
                    .group_hover("space-header", |s| s.visible())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_sidebar_autohide(cx);
                        }),
                    ),
            )
            .child({
                let space_id = space.id.to_string();
                div()
                    .id("space-menu-dots")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .rounded(theme.radius.sm)
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.send_event(&format!(
                                r#"{{"type":"space_menu_requested","space_id":"{space_id}"}}"#
                            ));
                            cx.notify();
                        }),
                    )
                    .child("…")
            })
    }

    fn toggle_sidebar_autohide(&mut self, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            s.sidebar_autohide = !s.sidebar_autohide;
            s.sidebar_peek = false;
        }
        self.state.borrow().report_content_bounds();
        cx.notify();
    }

    fn render_favorites_card(&self, hovered: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let mut card = div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .pt(px(18.0))
            .pb(px(16.0))
            .px(theme.space.md)
            .rounded(theme.radius.md)
            .border_1()
            // Star badge: a quiet filled circle, the card's one bright note.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded_full()
                    .mb(px(8.0))
                    .bg(theme.surface_active)
                    .child(crate::icons::icon(
                        crate::icons::STAR,
                        px(14.0),
                        if hovered { theme.text_muted } else { theme.text_primary },
                    )),
            )
            .child(
                div()
                    .text_size(theme.text.sidebar_row)
                    .text_color(if hovered { theme.text_muted } else { theme.text_primary })
                    .child("Drag to add Favorites"),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .text_size(theme.text.section_header)
                    .text_color(theme.text_muted)
                    .max_w(px(160.0))
                    .child("Favorites keep your most used sites and apps close"),
            )
            // Dismiss ✕, top-right: the row-control grammar (18px box, 13px
            // glyph). Sets the process-level hint flag — after this, the card
            // only materializes mid-drag as the live drop target.
            .child(
                div()
                    .id("favorites-card-dismiss")
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            BROWSER.with(|browser| {
                                browser.borrow_mut().favorites_hint_dismissed = true;
                            });
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted)),
            );
        if hovered {
            // Armed drop target: solid border, copy recedes, plate lights.
            card = card.bg(theme.surface_hover).border_color(theme.text_muted);
        } else {
            card = card.border_dashed().border_color(theme.border);
        }
        card
    }

    /// The thin insertion-slot indicator shown between Today rows while a
    /// dragged tab hovers the list.
    fn render_insert_line(&self) -> impl IntoElement {
        let theme = &self.theme;
        div()
            .h(px(2.0))
            .mx(theme.space.sm)
            .rounded_full()
            .bg(theme.accent)
    }

    /// The ghost that trails the pointer during an active tab drag: a
    /// full-width clone of the sidebar row, pinned to the sidebar's x and
    /// riding the cursor's y — so a drag reads as carrying the row itself.
    /// Over the Favorites zone it morphs into the favicon tile it would
    /// become when pinned.
    fn render_drag_ghost(
        &self,
        drag: &crate::state::TabDrag,
        sidebar_width: gpui::Pixels,
        tile_ness: f32,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        let k = tile_ness.clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * k;
        let row_h = f32::from(theme.metrics.sidebar_row_height);
        let row_w = f32::from(sidebar_width - theme.space.md * 2.0);
        let md = f32::from(theme.space.md);
        // Geometry interpolates row → tile: width condenses to 34, height grows
        // to 34, the left edge slides from the sidebar inset toward the cursor,
        // radius sm → md. The favicon is the shared element carrying continuity.
        let w = lerp(row_w, 34.0);
        let h = lerp(row_h, 34.0);
        let px_x = f32::from(drag.position.x);
        let px_y = f32::from(drag.position.y);
        let left = lerp(md, px_x - 17.0);
        let top = lerp(px_y - row_h / 2.0, px_y - 17.0);
        let radius = lerp(f32::from(theme.radius.sm), f32::from(theme.radius.md));
        // Title fades out over the first 40% of the morph (tile has no label).
        let title_op = (1.0 - k / 0.4).clamp(0.0, 1.0);
        // Favicon leaves its 8px row seat and travels to dead center as it tiles.
        let fav_ml = lerp(0.0, (w - 16.0) / 2.0 - md);

        let mut ghost = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .px(px(md))
            .rounded(px(radius))
            .bg(theme.surface_active)
            .shadow_lg()
            .text_size(theme.text.sidebar_row)
            .text_color(theme.text_primary)
            .overflow_hidden()
            .opacity(lerp(0.9, 1.0));
        // Favicon (or globe fallback) — the one element both forms share.
        ghost = ghost.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .ml(px(fav_ml))
                .mr(px(lerp(md, 0.0)))
                .child(if let Some(png) = &drag.favicon_png {
                    let image = std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        (**png).clone(),
                    ));
                    img(image).size(px(16.0)).rounded(theme.radius.xs).into_any_element()
                } else {
                    crate::icons::icon(crate::icons::GLOBE, px(14.0), theme.text_muted)
                        .into_any_element()
                }),
        );
        if title_op > 0.0 {
            ghost = ghost.child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .opacity(title_op)
                    .child(drag.title.clone()),
            );
        }
        ghost.into_any_element()
    }

    fn render_reading_list_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let list = self.state.borrow().reading_list.clone();
        if list.is_empty() {
            return div();
        }
        let unread = list.iter().filter(|e| !e.is_read).count();
        let collapsed = self.rl_collapsed;
        let cap = 6usize;
        let show_all = self.rl_show_all;
        let overflow = list.len().saturating_sub(cap);

        // Header: label + unread chip + hover chevron; whole row toggles collapse.
        let mut header = div()
            .id("rl-header")
            .group("rl-header")
            .flex()
            .items_center()
            .h(px(24.0))
            .px(theme.space.md)
            .cursor_pointer()
            .child(
                div()
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .group_hover("rl-header", |s| s.text_color(theme.text_secondary))
                    .child("READING LIST"),
            );
        if unread > 0 {
            header = header.child(
                div()
                    .ml(theme.space.sm)
                    .h(px(14.0))
                    .min_w(px(14.0))
                    .px(theme.space.sm)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.full)
                    .bg(theme.surface_hover)
                    .text_size(theme.text.section_header)
                    .text_color(theme.text_secondary)
                    .child(format!("{unread}")),
            );
        }
        header = header
            .child(div().flex_1())
            .child(
                crate::icons::icon(
                    if collapsed {
                        crate::icons::CHEVRON_RIGHT
                    } else {
                        crate::icons::CHEVRON_DOWN
                    },
                    px(12.0),
                    theme.text_muted,
                )
                .invisible()
                .group_hover("rl-header", |s| s.visible()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.rl_collapsed = !this.rl_collapsed;
                    if this.rl_collapsed {
                        this.rl_show_all = false;
                    }
                    cx.notify();
                }),
            );

        let mut section = div().flex().flex_col().pb(theme.space.md).child(header);
        if !collapsed {
            let visible = if show_all { list.len() } else { cap.min(list.len()) };
            for entry in list.iter().take(visible) {
                section = section.child(self.render_reading_list_row(entry, cx));
            }
            if overflow > 0 && !show_all {
                section = section.child(
                    div()
                        .id("rl-overflow")
                        .h(px(24.0))
                        .px(theme.space.md)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_secondary))
                        .child(format!("＋ {overflow} more"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.rl_show_all = true;
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        section
    }

    /// One reading-list entry row: favicon/monogram + title + host, with hover
    /// ✓/✕ controls. Read entries dim one ramp step; the row click opens.
    fn render_reading_list_row(
        &self,
        entry: &crate::state::ReadingListEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let is_read = entry.is_read;
        let url = entry.url.clone();
        let host = format_url(&url);
        let title = if entry.title.is_empty() {
            url.clone()
        } else {
            entry.title.clone()
        };
        let mono = host
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let (title_ink, host_ink, fav_op) = if is_read {
            (theme.text_muted, theme.text_disabled, 0.45)
        } else {
            (theme.text_secondary, theme.text_muted, 1.0)
        };

        // Favicon slot (monogram fallback — never the globe) with unread dot.
        let mut slot = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(theme.space.md)
            .child(
                div()
                    .size(px(16.0))
                    .rounded_full()
                    .bg(theme.surface_hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(fav_op)
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child(mono),
            );
        if !is_read {
            slot = slot.child(
                div()
                    .absolute()
                    .top(px(-1.0))
                    .right(px(-1.0))
                    .size(px(4.0))
                    .rounded_full()
                    .bg(theme.accent),
            );
        }

        let url_open = url.clone();
        let url_read = url.clone();
        let url_remove = url.clone();
        div()
            .id(ElementId::Name(format!("rl-{url}").into()))
            .group("rl-row")
            .relative()
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            .px(theme.space.md)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .hover(|s| s.bg(theme.surface_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.send_event(&format!(
                        r#"{{"type":"reading_list_open","url":"{}"}}"#,
                        json_escape(&url_open)
                    ));
                }),
            )
            .child(slot)
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(title_ink)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .ml(theme.space.sm)
                    .max_w(px(88.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(theme.text.section_header)
                    .text_color(host_ink)
                    .group_hover("rl-row", |s| s.invisible())
                    .child(host),
            )
            // Hover controls: ✓ mark read/unread, ✕ remove.
            .child(
                div()
                    .absolute()
                    .right(theme.space.md)
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    .invisible()
                    .group_hover("rl-row", |s| s.visible())
                    .child(
                        div()
                            .id("rl-read")
                            .group("rl-read-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::CHECK,
                                px(13.0),
                                if is_read { theme.accent } else { theme.text_muted },
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.send_event(&format!(
                                        r#"{{"type":"reading_list_mark_read","url":"{}","read":{}}}"#,
                                        json_escape(&url_read),
                                        !is_read
                                    ));
                                }),
                            ),
                    )
                    .child(
                        div()
                            .id("rl-remove")
                            .group("rl-remove-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::X,
                                px(13.0),
                                theme.text_muted,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.send_event(&format!(
                                        r#"{{"type":"reading_list_remove","url":"{}"}}"#,
                                        json_escape(&url_remove)
                                    ));
                                }),
                            ),
                    ),
            )
    }

    fn render_notes_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let notes = self.state.borrow().notes.clone();
        if notes.is_empty() {
            return div();
        }
        let collapsed = self.nt_collapsed;
        let cap = 4usize;
        let show_all = self.nt_show_all;
        let overflow = notes.len().saturating_sub(cap);
        let open_id = self.state.borrow().note_editor.as_ref().map(|e| e.id);

        // Header: NOTES label + hover ＋ (create) + hover chevron (collapse).
        let header = div()
            .id("nt-header")
            .group("nt-header")
            .flex()
            .items_center()
            .h(px(24.0))
            .px(theme.space.md)
            .cursor_pointer()
            .child(
                div()
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .group_hover("nt-header", |s| s.text_color(theme.text_secondary))
                    .child("NOTES"),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("nt-new")
                    .group("nt-new-ctl")
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.sm)
                    .invisible()
                    .group_hover("nt-header", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .child(crate::icons::icon(crate::icons::PLUS, px(13.0), theme.text_muted))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.send_event(r#"{"type":"note_create"}"#);
                        }),
                    ),
            )
            .child(
                crate::icons::icon(
                    if collapsed {
                        crate::icons::CHEVRON_RIGHT
                    } else {
                        crate::icons::CHEVRON_DOWN
                    },
                    px(12.0),
                    theme.text_muted,
                )
                .invisible()
                .group_hover("nt-header", |s| s.visible()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.nt_collapsed = !this.nt_collapsed;
                    if this.nt_collapsed {
                        this.nt_show_all = false;
                    }
                    cx.notify();
                }),
            );

        let mut section = div().flex().flex_col().pb(theme.space.md).child(header);
        if !collapsed {
            let visible = if show_all { notes.len() } else { cap.min(notes.len()) };
            for note in notes.iter().take(visible) {
                section = section.child(self.render_note_row(note, open_id == Some(note.id), cx));
            }
            if overflow > 0 && !show_all {
                section = section.child(
                    div()
                        .id("nt-overflow")
                        .h(px(24.0))
                        .px(theme.space.md)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_secondary))
                        .child(format!("＋ {overflow} more"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.nt_show_all = true;
                                cx.notify();
                            }),
                        ),
                );
            }
        }
        section
    }

    /// One note row: sticky-note glyph + title (Untitled fallback), hover ✕
    /// delete. Click opens the capture panel locally + notifies the host. The
    /// row whose panel is open wears the loaded-tab `surface_active` treatment.
    fn render_note_row(
        &self,
        note: &crate::state::Note,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let id = note.id;
        let title = if note.title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            note.title.clone()
        };
        let title_ink = if note.title.trim().is_empty() {
            theme.text_muted
        } else {
            theme.text_secondary
        };
        let mut row = div()
            .id(ElementId::Name(format!("nt-{id}").into()))
            .group("nt-row")
            .relative()
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            .px(theme.space.md)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.open_note_local(id, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .mr(theme.space.md)
                    .child(crate::icons::icon(
                        crate::icons::STICKY_NOTE,
                        px(13.0),
                        theme.text_muted,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(title_ink)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .ml(theme.space.sm)
                    .flex()
                    .items_center()
                    .invisible()
                    .group_hover("nt-row", |s| s.visible())
                    .child(
                        div()
                            .id("nt-del")
                            .group("nt-del-ctl")
                            .size(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme.radius.sm)
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::X,
                                px(13.0),
                                theme.text_muted,
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_note(id, cx);
                                }),
                            ),
                    ),
            );
        if selected {
            row = row.bg(theme.surface_active);
        } else {
            row = row.hover(|s| s.bg(theme.surface_hover));
        }
        row
    }

    /// One saved-tab row: favicon + title; click opens/focuses the URL. Saved
    /// tabs are "listed, not loaded" so there's no active/loading treatment.
    fn render_saved_tab_row(
        &self,
        saved: &crate::state::SavedTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let title = if saved.title.is_empty() {
            saved.url.clone()
        } else {
            saved.title.clone()
        };
        let url = saved.url.clone();

        let favicon_slot = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(theme.space.md);
        let favicon: gpui::AnyElement = if let Some(png) = &saved.favicon_png {
            let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            favicon_slot
                .child(img(image).size(px(16.0)).rounded(theme.radius.xs))
                .into_any_element()
        } else {
            favicon_slot
                .child(crate::icons::icon(
                    crate::icons::GLOBE,
                    px(14.0),
                    theme.text_muted,
                ))
                .into_any_element()
        };

        let saved_for_drag = saved.clone();
        let is_loaded = saved.is_loaded;
        let is_active = saved.is_active;
        let control_id = saved.id;
        let mut row = components::sidebar_row(
            ElementId::Name(format!("saved-{}", saved.id).into()),
            theme,
            is_active,
        )
        .group("saved-row")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                // Arm a drag candidate only; ACTIVATION happens on click-up in
                // `end_tab_drag` (so dragging a saved tab out doesn't also
                // open it). Dragging out of the saved area unsaves.
                this.begin_tab_drag(
                    saved_for_drag.id,
                    &saved_for_drag.title,
                    &url,
                    saved_for_drag.favicon_png.clone(),
                    crate::state::DragSource::Saved,
                    event.position,
                );
                cx.notify();
            }),
        )
        .child(favicon)
        .child(
            div()
                .flex_1()
                .truncate()
                .text_color(if is_loaded {
                    theme.text_primary
                } else {
                    theme.text_secondary
                })
                .child(title),
        );
        // Hover control: "−" unloads a LOADED saved tab (closes its contents,
        // the row stays); "✕" removes an UNLOADED one from saved.
        row = row.child(
            div()
                .id(ElementId::Name(format!("saved-ctl-{control_id}").into()))
                .group("saved-ctl")
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .ml(theme.space.sm)
                .rounded(theme.radius.sm)
                .invisible()
                .group_hover("saved-row", |s| s.visible())
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let event = if is_loaded {
                            format!(
                                r#"{{"type":"saved_tab_unloaded","saved_id":"{control_id}"}}"#
                            )
                        } else {
                            format!(
                                r#"{{"type":"saved_tab_removed","saved_id":"{control_id}"}}"#
                            )
                        };
                        this.send_event(&event);
                    }),
                )
                .child(
                    crate::icons::icon(
                        if is_loaded {
                            crate::icons::MINUS
                        } else {
                            crate::icons::X
                        },
                        px(13.0),
                        theme.text_muted,
                    )
                    .group_hover("saved-ctl", |s| s.text_color(theme.text_primary)),
                ),
        );
        row
    }

    fn render_boost_editor(&self, editor: &crate::state::BoostEditor, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let top = edge + theme.metrics.top_bar_height + px(12.0);
        let origin = editor.origin.clone();
        let enabled = editor.enabled;
        let caret_on = self.blink_on;
        // §1.6 open bloom: fade 0→1 and rise 8px over 140ms EASE_OUT_CUBIC; the
        // identity bar unfurls its insets from the panel's mid-line to 12px.
        let t = (editor.opened_at.elapsed().as_secs_f32() * 1000.0 / 140.0).min(1.0);
        let bloom_e = 1.0 - (1.0 - t).powi(3);
        let rise = px(8.0 * (1.0 - bloom_e));
        let bar_inset = px(12.0 + 150.0 * (1.0 - bloom_e));
        // §1.5 Save affordances: pristine (nothing changed since the seed) makes
        // Save inert; a fresh save flashes "Saved" for 800ms.
        let dirty = editor.css != editor.seeded_css;
        let saved_flash = editor
            .saved_flash
            .map(|s| s.elapsed().as_millis() < 800)
            .unwrap_or(false);
        div()
            .absolute()
            .right(edge + px(12.0))
            .top(top + rise)
            .w(px(420.0))
            .opacity(bloom_e)
            .bg(theme.palette_bg)
            .rounded(theme.radius.lg)
            .border_1()
            .border_color(theme.border)
            .shadow(theme.panel_shadow())
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Accent identity bar — the same vocabulary as split-group / drop caret.
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(bar_inset)
                    .bottom(bar_inset)
                    .w(px(2.0))
                    .rounded_full()
                    .bg(theme.accent),
            )
            // Header: BOOST kicker + origin + enable toggle.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .h(px(52.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::icons::icon(crate::icons::SLIDERS, px(15.0), theme.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme.text.section_header)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_muted)
                                    .child("BOOST"),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(theme.text.space_title)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child(format_url(&origin)),
                            ),
                    )
                    // Enable toggle — a 32×18 pill with a punched-through knob
                    //. Flipping emits boost_toggled immediately (host
                    // reinjects live); it does not wait for Save.
                    .child(
                        div()
                            .id("boost-toggle")
                            .flex()
                            .items_center()
                            .w(px(32.0))
                            .h(px(18.0))
                            .p(px(2.0))
                            .rounded(theme.radius.full)
                            .cursor_pointer()
                            .when(enabled, |s| s.justify_end().bg(theme.accent))
                            .when(!enabled, |s| {
                                s.bg(theme.input_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let origin = origin.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let now = !enabled;
                                        if let Some(b) = this.state.borrow_mut().boost_editor.as_mut() {
                                            b.enabled = now;
                                        }
                                        this.send_event(&format!(
                                            r#"{{"type":"boost_toggled","origin":"{}","enabled":{}}}"#,
                                            json_escape(&origin), now
                                        ));
                                        cx.notify();
                                    }
                                }),
                            )
                            // Knob: the panel's own surface punched through the
                            // track — self-contrasting in both appearances.
                            .child(
                                div()
                                    .size(px(14.0))
                                    .rounded_full()
                                    .bg(theme.palette_bg),
                            ),
                    ),
            )
            // CSS code field (mono, editable). §1.4: quiet input bg, 1.5 line
            // height, rendered line-by-line with the caret riding the end of the
            // buffer (this is an append editor — the cursor is always at EOF).
            .child({
                let mut field = div()
                    .mx(px(14.0))
                    .my(px(12.0))
                    .p(px(10.0))
                    .h(px(220.0))
                    .flex()
                    .flex_col()
                    .rounded(theme.radius.md)
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(if editor.css.is_empty() {
                        theme.border
                    } else {
                        theme.accent.alpha(0.55)
                    })
                    .overflow_hidden()
                    .font_family("SF Mono")
                    .text_size(theme.text.code_text)
                    .line_height(px(18.0));
                let caret = |on: bool| {
                    div()
                        .w(px(2.0))
                        .h(px(14.0))
                        .rounded(px(1.0))
                        .bg(if on { theme.text_primary } else { theme.text_primary.alpha(0.0) })
                };
                if editor.css.is_empty() {
                    // Placeholder: a real, working example that teaches the
                    // feature in five words. Caret sits before it.
                    field = field
                        .text_color(theme.text_muted)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(caret(caret_on))
                                .child("/* CSS for every page on this origin */"),
                        )
                        .child("img { filter: grayscale(1); }");
                } else {
                    field = field.text_color(theme.text_primary);
                    let lines: Vec<&str> = editor.css.split('\n').collect();
                    let last = lines.len().saturating_sub(1);
                    for (i, line) in lines.iter().enumerate() {
                        let mut row = div().flex().items_center().child(line.to_string());
                        if i == last {
                            row = row.child(caret(caret_on));
                        }
                        field = field.child(row);
                    }
                }
                field
            })
            // Footer: hint + Close + Save.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(40.0))
                    .px(px(14.0))
                    .border_t_1()
                    .border_color(theme.border)
                    // Keycap hints (review #3 P2-14): each key in a chip.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(boost_keycap("⌘↵ Save", theme))
                            .child(boost_keycap("⎋ Close", theme)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.md)
                            .child(
                                div()
                                    .id("boost-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .rounded(theme.radius.md)
                                    .cursor_pointer()
                                    .text_size(theme.text.sidebar_row)
                                    .text_color(theme.text_secondary)
                                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.close_boost_editor(cx);
                                        }),
                                    )
                                    .child("Close"),
                            )
                            .child({
                                // Save is the sole filled button; inert when
                                // there's nothing to persist (pristine), and it
                                // flashes "Saved" for 800ms after a commit.
                                let active = dirty || saved_flash;
                                let mut save = div()
                                    .id("boost-save")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(28.0))
                                    .px(px(14.0))
                                    .rounded(theme.radius.md)
                                    .text_size(theme.text.sidebar_row)
                                    .font_weight(gpui::FontWeight::SEMIBOLD);
                                if active {
                                    save = save
                                        .cursor_pointer()
                                        .bg(theme.accent)
                                        .text_color(theme.on_accent)
                                        .hover(|s| s.bg(theme.accent_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.save_boost(cx);
                                            }),
                                        );
                                } else {
                                    save = save.bg(theme.input_bg).text_color(theme.text_disabled);
                                }
                                save.child(if saved_flash { "Saved" } else { "Save" })
                            }),
                    ),
            )
    }

    fn render_note_editor(
        &self,
        editor: &crate::state::NoteEditor,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let top = edge + theme.metrics.top_bar_height + px(12.0);
        let caret_on = self.blink_on;
        let id = editor.id;
        // Open bloom (or close exit): fade + rise + identity-bar unfurl.
        let (op, rise, bar_inset) = if let Some(started) = editor.closing {
            let t = (started.elapsed().as_secs_f32() * 1000.0 / 100.0).min(1.0);
            let e = t * t * t; // ease-in
            (1.0 - e, px(8.0 * e), px(12.0))
        } else {
            let t = (editor.opened_at.elapsed().as_secs_f32() * 1000.0 / 140.0).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3);
            (e, px(8.0 * (1.0 - e)), px(12.0 + 120.0 * (1.0 - e)))
        };
        // Save pulse: the identity bar softens toward accent_soft then settles.
        let bar_color = match editor.save_pulse {
            Some(started) if started.elapsed().as_millis() < 160 => {
                let t = (started.elapsed().as_secs_f32() * 1000.0 / 160.0).min(1.0);
                let e = 1.0 - (1.0 - t).powi(3);
                crate::theme::lerp_hsla(theme.accent_soft, theme.accent, e)
            }
            _ => theme.accent,
        };
        // Save-state caption.
        let dirty = editor.buffer != editor.flushed;
        let just_saved = editor
            .save_pulse
            .map(|s| s.elapsed().as_millis() < 800)
            .unwrap_or(false);
        let caption = if dirty {
            "Editing"
        } else if just_saved {
            "Saved"
        } else {
            ""
        };

        div()
            .absolute()
            .right(edge + px(12.0))
            .top(top + rise)
            .w(px(420.0))
            .opacity(op)
            .bg(theme.palette_bg)
            .rounded(theme.radius.lg)
            .border_1()
            .border_color(theme.border)
            .shadow(theme.panel_shadow())
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(bar_inset)
                    .bottom(bar_inset)
                    .w(px(2.0))
                    .rounded_full()
                    .bg(bar_color),
            )
            // Header: sticky glyph + NOTE kicker + save caption.
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(36.0))
                    .px(px(14.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(crate::icons::icon(crate::icons::STICKY_NOTE, px(15.0), theme.accent))
                    .child(
                        div()
                            .ml(theme.space.md)
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("NOTE"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(caption),
                    ),
            )
            // Field: prose directly on the panel, per-line, title weight-bold.
            .child({
                let mut field = div()
                    .flex()
                    .flex_col()
                    .px(px(14.0))
                    .py(px(12.0))
                    .min_h(px(196.0))
                    .max_h(px(364.0))
                    .overflow_hidden()
                    .text_size(theme.text.palette_input)
                    .line_height(px(21.0))
                    .text_color(theme.text_primary);
                let caret = |on: bool| {
                    div()
                        .w(px(2.0))
                        .h(px(16.0))
                        .rounded(px(1.0))
                        .bg(if on { theme.text_primary } else { theme.text_primary.alpha(0.0) })
                };
                if editor.buffer.is_empty() {
                    field = field
                        .text_color(theme.text_muted)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(caret(caret_on))
                                .child("New note"),
                        )
                        .child("First line becomes the title");
                } else {
                    let lines: Vec<&str> = editor.buffer.split('\n').collect();
                    let last = lines.len().saturating_sub(1);
                    for (i, line) in lines.iter().enumerate() {
                        let mut row = div().flex().items_center();
                        if i == 0 {
                            row = row.font_weight(gpui::FontWeight::SEMIBOLD);
                        }
                        row = row.child(line.to_string());
                        if i == last {
                            row = row.child(caret(caret_on));
                        }
                        field = field.child(row);
                    }
                }
                field
            })
            // Footer: keycap hints + Delete.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(40.0))
                    .px(px(14.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(boost_keycap("⌘↵ Done", theme))
                            .child(boost_keycap("⎋ Close", theme)),
                    )
                    .child(
                        div()
                            .id("nt-delete")
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_note(id, cx);
                                }),
                            )
                            .child("Delete"),
                    ),
            )
    }

    /// Right-click tab context menu (Split / Rename / Copy URL / Close) over a
    /// transparent dismiss backdrop, anchored at the click position.
    fn render_tab_context_menu(
        &self,
        tab_id: uuid::Uuid,
        pos: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let tab_id_s = tab_id.to_string();
        // Split-slot variant data: the item shifts
        // between "Split with active tab" / "Unsplit" / absent based on the
        // TARGET's and the ACTIVE tab's split membership.
        let (url, target_group, active_splittable, is_active_target) = {
            let s = self.state.borrow();
            let target = s.tabs.iter().find(|t| t.id == tab_id);
            let active = s.active_tab_id.and_then(|aid| s.tabs.iter().find(|t| t.id == aid));
            (
                target.map(|t| t.url.clone()).unwrap_or_default(),
                target.map(|t| t.split_group).unwrap_or(0),
                active.is_some_and(|t| t.split_group == 0),
                s.active_tab_id == Some(tab_id),
            )
        };

        // (label, glyph, action-id)
        let row = |label: &'static str, glyph: &'static str, theme: &Theme| {
            div()
                .id(ElementId::Name(format!("tabmenu-{label}").into()))
                .flex()
                .items_center()
                .gap(theme.space.sm)
                .h(px(30.0))
                .px(px(10.0))
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_secondary)
                .hover(|s| s.bg(theme.surface_hover))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(15.0))
                        .child(crate::icons::icon(glyph, px(13.0), theme.text_muted)),
                )
                .child(div().child(label))
        };

        div()
            .id("tab-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.state.borrow_mut().tab_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.state.borrow_mut().tab_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(pos.x)
                    .top(pos.y)
                    .w(px(210.0))
                    .flex()
                    .flex_col()
                    .p(theme.space.xs)
                    .bg(theme.palette_bg)
                    .rounded(theme.radius.md)
                    .border_1()
                    .border_color(theme.border)
                    .shadow(theme.panel_shadow())
                    // Clicks inside the menu must not reach the dismiss backdrop.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Split slot: the only LAYOUT action, so it leads.
                    // Absent (not disabled) when it can't apply — a disabled
                    // row teaches nothing here.
                    .when(target_group != 0, |menu| {
                        menu.child(row("Unsplit", crate::icons::SPLIT, theme).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                // split_close = Phase-1 host verb for dissolve-
                                // keep-both; renames to tab_unsplit when the
                                // Phase-2 host contract lands.
                                this.send_event(r#"{"type":"split_close"}"#);
                                this.state.borrow_mut().tab_menu = None;
                                cx.notify();
                            }),
                        ))
                    })
                    .when(
                        target_group == 0 && !is_active_target && active_splittable,
                        |menu| {
                            menu.child(row("Split with active tab", crate::icons::SPLIT, theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener({
                                    let other = tab_id_s.clone();
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.send_event(&format!(
                                            r#"{{"type":"split_create","other":"{other}"}}"#
                                        ));
                                        this.state.borrow_mut().tab_menu = None;
                                        cx.notify();
                                    }
                                }),
                            ))
                        },
                    )
                    .child(row("Rename Tab", crate::icons::EXTERNAL, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let tid = tab_id_s.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                // Round-trips to the host, which seeds the editor
                                // (begin_tab_rename) + steals key focus.
                                this.send_event(&format!(
                                    r#"{{"type":"tab_rename_requested","tab_id":"{tid}"}}"#
                                ));
                                this.state.borrow_mut().tab_menu = None;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(row("Copy URL", crate::icons::LINK, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let url = url.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !url.is_empty() {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        url.clone(),
                                    ));
                                }
                                this.state.borrow_mut().tab_menu = None;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(row("Archive Tab", crate::icons::DOWNLOAD, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let tid = tab_id_s.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                // Archive closes the tab but keeps a reopenable
                                // record (surfaced in the palette).
                                this.send_event(&format!(
                                    r#"{{"type":"tab_archived","tab_id":"{tid}"}}"#
                                ));
                                this.state.borrow_mut().tab_menu = None;
                                cx.notify();
                            }
                        }),
                    ))
                    .child(row("Close Tab", crate::icons::X, theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let tid = tab_id_s.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.send_event(&format!(
                                    r#"{{"type":"tab_closed","tab_id":"{tid}"}}"#
                                ));
                                this.state.borrow_mut().tab_menu = None;
                                cx.notify();
                            }
                        }),
                    )),
            )
    }

    /// The split-pair wrapper: the two same-group rows
    /// render inside one plate (`input_bg`) with a single accent rail spanning
    /// both — one space-colored object, not two accented rows. A seam-centered
    /// unsplit button appears on pair hover: a button ON the join reads
    /// "break this join".
    fn render_split_pair(
        &self,
        group: u32,
        top: gpui::AnyElement,
        bottom: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        let accent = self.active_space_accent().unwrap_or(theme.text_secondary);
        let _ = group; // Phase-2 host contract will carry this in tab_unsplit.
        div()
            .id(ElementId::Name(format!("split-pair-{group}").into()))
            .group("split-pair")
            .relative()
            .flex()
            .flex_col()
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            // 2px rail + 4px gap: the rows sit right of the bracket.
            .pl(px(6.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(accent),
            )
            .child(top)
            // 1px seam shows the plate between the rows.
            .child(div().h(px(1.0)))
            .child(bottom)
            // Unsplit control straddling the seam at the right edge; punch-out
            // ring (badge grammar) so it reads die-cut from the rows beneath.
            .child(
                div()
                    .id(ElementId::Name(format!("pair-unsplit-{group}").into()))
                    .absolute()
                    .right(px(6.0))
                    .top(px(19.5))
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.sm)
                    .bg(theme.palette_bg)
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .invisible()
                    .group_hover("split-pair", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            // Phase-1 host verb (dissolve, keep both tabs);
                            // becomes tab_unsplit{group} with the Phase-2
                            // host contract.
                            this.send_event(r#"{"type":"split_close"}"#);
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(crate::icons::SPLIT, px(13.0), theme.text_muted)),
            )
            .into_any_element()
    }

    fn render_tab(
        &self,
        tab: &crate::state::Tab,
        active_tab_id: Option<uuid::Uuid>,
        viewed_elsewhere: bool,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let is_active = Some(tab.id) == active_tab_id;
        let tab_id_string = tab.id.to_string();
        let close_id = tab.id.to_string();
        let title = tab.title.clone();
        let tab_for_drag = tab.clone();

        let mut tab_element =
            components::sidebar_row(ElementId::Name(format!("tab-{}", tab.id).into()), theme, is_active)
                .group("tab-row")
                .justify_between()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        // Select immediately on press (snappy, and independent
                        // of the drag machinery), then arm a drag candidate:
                        // it only becomes a drag past the movement threshold.
                        let json =
                            format!(r#"{{"type":"tab_selected","tab_id":"{tab_id_string}"}}"#);
                        this.send_event(&json);
                        this.begin_tab_drag(
                            tab_for_drag.id,
                            &tab_for_drag.title,
                            &tab_for_drag.url,
                            tab_for_drag.favicon_png.clone(),
                            crate::state::DragSource::List,
                            event.position,
                        );
                        cx.notify();
                    }),
                );
        // Right-click a row: open the tab context menu (Split / Rename / Copy /
        // Close) anchored at the cursor. The menu rows carry the actions;
        // right-click no longer directly splits.
        {
            let menu_tab_id = tab.id;
            tab_element = tab_element.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.state.borrow_mut().tab_menu = Some((menu_tab_id, event.position));
                    cx.notify();
                }),
            );
        }
        // Split members carry no per-row treatment: the Today loop fuses the
        // two contiguous same-group rows inside render_split_pair's plate+rail
        // wrapper — the PAIR is the accented object.
        let _ = ix;
        if is_active {
            tab_element = tab_element.relative().child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(self.active_space_accent().unwrap_or(theme.text_secondary)),
            );
        }

        if viewed_elsewhere && !is_active {
            tab_element = tab_element.text_color(theme.text_muted);
        }

        tab_element = tab_element.child(self.render_favicon_slot(tab, true));
        // Title, or an inline editable field + caret when this tab is being
        // renamed (mirrors the space-header rename editor).
        let renaming_tab = self
            .state
            .borrow()
            .rename_tab
            .as_ref()
            .filter(|(id, _)| *id == tab.id)
            .map(|(_, buf)| buf.clone());
        if let Some(buf) = renaming_tab {
            tab_element = tab_element.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_color(theme.text_primary)
                    .child(buf)
                    .child(
                        div()
                            .w(px(1.5))
                            .h(px(13.0))
                            .ml(px(1.0))
                            .bg(if self.blink_on {
                                theme.text_primary
                            } else {
                                theme.text_primary.alpha(0.0)
                            }),
                    ),
            );
        } else {
            tab_element = tab_element.child(div().flex_1().truncate().child(title));
        }
        if viewed_elsewhere && !is_active {
            // Compact icon indicator (no wrapping text): this tab is the active
            // tab of another window.
            tab_element = tab_element.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .child(crate::icons::icon(
                        crate::icons::EXTERNAL,
                        px(13.0),
                        theme.text_muted,
                    )),
            );
        }
        // Audio indicator: persistent (not hover-gated) speaker for an audible
        // tab, slashed speaker for a muted one. Click toggles mute; it must
        // stop_propagation on mouse_down so the row's select+drag-arm handler
        // (also on mouse_down) does not fire — same guard the close button uses.
        if tab.is_audible || tab.is_muted {
            let mute_id = tab.id.to_string();
            let audio_icon = if tab.is_muted {
                crate::icons::VOLUME_X
            } else {
                crate::icons::VOLUME_2
            };
            tab_element = tab_element.child(
                div()
                    .id(ElementId::Name(format!("tab-audio-{}", tab.id).into()))
                    .group("tab-audio-ctl")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .rounded(theme.radius.sm)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let event = format!(
                                r#"{{"type":"tab_mute_toggled","tab_id":"{mute_id}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    .child(
                        crate::icons::icon(audio_icon, px(13.0), theme.text_muted)
                            .group_hover("tab-audio-ctl", |s| s.text_color(theme.text_primary)),
                    ),
            );
        }
        tab_element
            .child(
                div()
                    .id(ElementId::Name(format!("tab-close-{}", tab.id).into()))
                    .group("tab-close-ctl")
                    .flex()
                    .items_center()
                    .justify_center()
                    // P1-5: 18px box + 13px glyph so the hover pill has inset
                    // breathing room instead of clipping the strokes.
                    .size(px(18.0))
                    .ml(theme.space.sm)
                    .rounded(theme.radius.sm)
                    .invisible()
                    .group_hover("tab-row", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let event =
                                format!(r#"{{"type":"tab_closed","tab_id":"{close_id}"}}"#);
                            this.send_event(&event);
                        }),
                    )
                    .child(
                        crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted)
                            .group_hover("tab-close-ctl", |s| s.text_color(theme.text_primary)),
                    ),
            )
    }

    fn render_pinned_tab(
        &self,
        tab: &crate::state::Tab,
        active_tab_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let is_active = Some(tab.id) == active_tab_id;
        let tab_id_string = tab.id.to_string();
        let tab_for_drag = tab.clone();
        let mut pinned_element = div()
            .id(ElementId::Name(format!("pinned-{}", tab.id).into()))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(34.0))
            .rounded(theme.radius.md)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    let json =
                        format!(r#"{{"type":"tab_selected","tab_id":"{tab_id_string}"}}"#);
                    this.send_event(&json);
                    this.begin_tab_drag(
                        tab_for_drag.id,
                        &tab_for_drag.title,
                        &tab_for_drag.url,
                        tab_for_drag.favicon_png.clone(),
                        crate::state::DragSource::Favorites,
                        event.position,
                    );
                    cx.notify();
                }),
            )
            // Tile: centered, no row gutter.
            .child(self.render_favicon_slot(tab, false));
        if is_active {
            pinned_element = pinned_element.bg(theme.surface_active);
        } else {
            pinned_element = pinned_element.hover(|s| s.bg(theme.surface_hover));
        }
        pinned_element
    }

    fn render_download_pill(
        &self,
        download: &crate::state::DownloadStatus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let complete = download.state == 1;
        let cancelled = download.state == 2;
        let progress = download.progress;
        let icon_color = if complete {
            theme.accent
        } else if cancelled {
            theme.text_muted
        } else {
            theme.text_secondary
        };
        div()
            .id("download-pill")
            .flex()
            .flex_col()
            .mb(theme.space.sm)
            .rounded(theme.radius.sm)
            .bg(theme.surface_active)
            .cursor_pointer()
            .hover(|s| s.bg(theme.surface_hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.send_event(r#"{"type":"download_clicked"}"#);
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.0))
                    .px(theme.space.sm)
                    .gap(theme.space.sm)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .child(crate::icons::icon(
                                crate::icons::DOWNLOAD,
                                px(14.0),
                                icon_color,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_primary)
                            .child(download.filename.clone()),
                    ),
            )
            // Determinate progress track (in-progress only). Indeterminate
            // (progress < 0) and finished states show no bar.
            .when(!complete && !cancelled && progress >= 0.0, |col| {
                col.child(
                    div()
                        .h(px(2.0))
                        .mx(theme.space.sm)
                        .mb(theme.space.sm)
                        .rounded_full()
                        .bg(theme.surface_hover)
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(progress.clamp(0.0, 1.0)))
                                .rounded_full()
                                .bg(theme.accent),
                        ),
                )
            })
    }

    fn render_downloads_control(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = &self.theme;
        // Icon bob on sheet arrival (a 3px dip settling home).
        let icon_lift = self
            .dl_hover
            .filter(|_| self.dl_zone_hover || self.dl_sheet_hover)
            .map(|since| {
                let t = (since.elapsed().as_secs_f32() * 1000.0 / 200.0).clamp(0.0, 1.0);
                3.0 * (1.0 - (1.0 - (1.0 - t).powi(3)))
            })
            .unwrap_or(0.0);
        Some(
            div()
                .id("downloads-zone")
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .rounded(theme.radius.md)
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_hover))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_dl_hover_zone(*hovered, false, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.open_library(crate::state::LibrarySection::Downloads, cx)),
                )
                .child(
                    div()
                        .relative()
                        .top(px(-icon_lift))
                        .child(crate::icons::icon(
                            crate::icons::DOWNLOAD,
                            px(16.0),
                            theme.text_secondary,
                        )),
                )
                .into_any_element(),
        )
    }

    /// The sheet's hit rect (top y, sidebar width) — shared by the renderer
    /// and the pump's eviction check so they can never disagree.
    fn dl_sheet_geometry(&self) -> (f32, f32) {
        let state = self.state.borrow();
        let sidebar_w = f32::from(state.effective_sidebar_width());
        let win_h = state.height as f32;
        let mut count = state.downloads_list.len().min(5);
        if state.download.is_some() {
            count += 1;
        }
        let sheet_h = 20.0 + count as f32 * 52.0 + 8.0;
        (win_h - 40.0 - sheet_h, sidebar_w)
    }

    /// Hover bookkeeping shared by the chip and the sheet: visibility is the
    /// union of both zones; when BOTH go dark a 180ms grace keeps the sheet
    /// alive across the 2-4px gap between chip and sheet.
    fn set_dl_hover_zone(&mut self, hovered: bool, is_sheet: bool, cx: &mut Context<Self>) {
        let was_visible = self.dl_zone_hover || self.dl_sheet_hover;
        if is_sheet {
            self.dl_sheet_hover = hovered;
        } else {
            self.dl_zone_hover = hovered;
        }
        let now_visible = self.dl_zone_hover || self.dl_sheet_hover;
        if now_visible {
            self.dl_hover_gone = None;
            if !was_visible && self.dl_hover_gone.is_none() && self.dl_hover.is_none() {
                self.dl_hover = Some(std::time::Instant::now());
            }
            if self.dl_hover_task.is_none() {
                // Pump frames for the entrance and to fire the grace-expiry
                // re-render after the pointer leaves both zones.
                self.dl_hover_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(16))
                            .await;
                        let keep = this.update(cx, |frame, cx| {
                            // Eviction: hover-false can be skipped entirely
                            // when the pointer exits fast — if the tracked
                            // position is outside chip ∪ sheet, force the
                            // flags dark ourselves.
                            if frame.dl_zone_hover || frame.dl_sheet_hover {
                                if let Some(pos) = frame.last_mouse {
                                    let (sheet_top, sidebar_w) = frame.dl_sheet_geometry();
                                    let x = f32::from(pos.x);
                                    let y = f32::from(pos.y);
                                    let inside = x >= 0.0
                                        && x <= sidebar_w
                                        && y >= sheet_top - 8.0;
                                    if !inside {
                                        frame.dl_zone_hover = false;
                                        frame.dl_sheet_hover = false;
                                        frame.dl_hover_gone =
                                            Some(std::time::Instant::now());
                                    }
                                }
                            }
                            let hovering = frame.dl_zone_hover || frame.dl_sheet_hover;
                            let grace = frame
                                .dl_hover_gone
                                .map(|t| t.elapsed().as_millis() < 220)
                                .unwrap_or(false);
                            if !hovering && !grace {
                                frame.dl_hover = None;
                            }
                            cx.notify();
                            hovering || grace
                        });
                        if !matches!(keep, Ok(true)) {
                            break;
                        }
                    }
                }));
            }
        } else if was_visible {
            self.dl_hover_gone = Some(std::time::Instant::now());
        }
        if !now_visible && self.dl_hover_gone.is_none() {
            self.dl_hover = None;
        }
        cx.notify();
    }

    fn render_downloads_sheet(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = &self.theme;
        let hovering = self.dl_zone_hover || self.dl_sheet_hover;
        let grace = self
            .dl_hover_gone
            .map(|t| t.elapsed().as_millis() < 180)
            .unwrap_or(false);
        if !hovering && !grace {
            return None;
        }
        let (active, persisted, sidebar_w, win_h) = {
            let state = self.state.borrow();
            (
                state.download.clone(),
                state.downloads_list.clone(),
                f32::from(state.effective_sidebar_width()),
                state.height as f32,
            )
        };
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let age_label = |sec: i64| -> String {
            match sec.max(0) {
                s if s < 60 => "just now".to_string(),
                s if s < 3600 => {
                    let m = s / 60;
                    format!("{m} minute{} ago", if m == 1 { "" } else { "s" })
                }
                s if s < 86_400 => {
                    let h = s / 3600;
                    format!("{h} hour{} ago", if h == 1 { "" } else { "s" })
                }
                s => {
                    let d = s / 86_400;
                    format!("{d} day{} ago", if d == 1 { "" } else { "s" })
                }
            }
        };
        // (thumb, name, subtitle, open-id) — newest first, live download leads.
        let mut entries: Vec<(Option<std::sync::Arc<Vec<u8>>>, String, String, Option<u32>)> =
            Vec::new();
        if let Some(dl) = &active {
            let status = if dl.state == 1 {
                "Done".to_string()
            } else if dl.progress >= 0.0 {
                format!("{}%", (dl.progress * 100.0) as i32)
            } else {
                "downloading…".to_string()
            };
            entries.push((None, dl.filename.clone(), status, None));
        }
        for row in persisted.iter().take(5) {
            if active.as_ref().is_some_and(|a| a.filename == row.filename) {
                continue;
            }
            entries.push((
                row.icon_png.clone(),
                row.filename.clone(),
                age_label(now_unix - row.time_unix_sec),
                Some(row.id),
            ));
        }
        if entries.is_empty() {
            return None;
        }
        let elapsed = self
            .dl_hover
            .map(|since| since.elapsed().as_secs_f32() * 1000.0)
            .unwrap_or(400.0);
        let count = entries.len() as f32;
        let rail_clear = 40.0;
        let sheet_h = 20.0 + count * 52.0 + 8.0;
        let sheet_top = win_h - rail_clear - sheet_h;

        Some(
            div()
                .id("downloads-sheet")
                .absolute()
                .left(px(8.0))
                .right(px(8.0))
                .bottom(px(rail_clear))
                .h(px(sheet_h))
                .overflow_hidden()
                .rounded(theme.radius.md)
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_dl_hover_zone(*hovered, true, cx);
                }))
                // Background continuity: the sidebar backdrop re-rendered at
                // the sidebar's exact geometry, shifted so this clip shows
                // the very slice the sheet sits over — gradient AND grain
                // line up, so the sheet has no visible edge, only its items.
                .child(
                    div()
                        .absolute()
                        .left(px(-8.0))
                        .top(px(-sheet_top))
                        .w(px(sidebar_w))
                        .h(px(win_h))
                        .child(components::space_backdrop(&theme)),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .flex_col_reverse()
                        .pb(theme.space.sm)
                        .px(theme.space.sm)
                        .children(entries.iter().enumerate().map(|(ix, (png, name, sub, open_id))| {
                            // Staggered rise from the rail; older rows dim
                            // toward the sheet's top (reference image 2).
                            let t = ((elapsed - ix as f32 * 35.0) / 160.0).clamp(0.0, 1.0);
                            let e = 1.0 - (1.0 - t).powi(3);
                            let depth_dim = match ix {
                                0..=2 => 1.0,
                                3 => 0.75,
                                4 => 0.5,
                                _ => 0.3,
                            };
                            let thumb: gpui::AnyElement = match png {
                                Some(png) => {
                                    let image = self.cached_image(png);
                                    img(image)
                                        .size(px(34.0))
                                        .rounded(theme.radius.sm)
                                        .into_any_element()
                                }
                                None => div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(34.0))
                                    .rounded(theme.radius.sm)
                                    .bg(theme.surface_hover)
                                    .child(crate::icons::icon(
                                        crate::icons::DOWNLOAD,
                                        px(15.0),
                                        theme.text_secondary,
                                    ))
                                    .into_any_element(),
                            };
                            let open_id = *open_id;
                            div()
                                .id(ElementId::Name(format!("dl-sheet-{ix}").into()))
                                .flex()
                                .items_center()
                                .gap(theme.space.md)
                                .h(px(52.0))
                                .px(theme.space.sm)
                                .rounded(theme.radius.sm)
                                .relative()
                                .top(px(16.0 * (1.0 - e)))
                                .opacity(e * depth_dim)
                                .when(open_id.is_some(), |row| {
                                    row.cursor_pointer()
                                        .hover(|s| s.bg(theme.surface_hover))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                if let Some(id) = open_id {
                                                    this.send_event(&format!(
                                                        r#"{{"type":"downloads_open","id":{id}}}"#
                                                    ));
                                                }
                                                cx.notify();
                                            }),
                                        )
                                })
                                .child(thumb)
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(theme.text.sidebar_row)
                                                .text_color(theme.text_primary)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(theme.text.section_header)
                                                .text_color(theme.text_muted)
                                                .child(sub.clone()),
                                        ),
                                )
                        })),
                )
                .into_any_element(),
        )
    }


    #[allow(dead_code)]
    fn render_account_chip(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let account = self.state.borrow().account.clone();
        let held = self.acct_popover;

        let mut chip = div()
            .id("account-chip")
            .group("account-chip")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.0))
            .rounded(theme.radius.md);
        if held {
            chip = chip.bg(theme.surface_active);
        } else {
            chip = chip.hover(|s| s.bg(theme.surface_hover));
        }

        let Some(account) = account else {
            // Loading: an inert seat disc, no glyph, no cursor, no listeners.
            return chip
                .child(div().size(px(18.0)).rounded_full().bg(theme.surface_hover))
                .into_any_element();
        };

        if !account.signed_in {
            // Signed-out seat + hover popover explaining the side effect.
            return chip
                .cursor_pointer()
                .child(crate::icons::icon(
                    crate::icons::USER_ROUND,
                    px(16.0),
                    theme.text_muted,
                ))
                .child(
                    div()
                        .absolute()
                        .bottom(px(30.0))
                        .left_0()
                        .px(px(10.0))
                        .py(theme.space.sm)
                        .rounded(theme.radius.md)
                        .bg(theme.palette_bg)
                        .border_1()
                        .border_color(theme.border)
                        .shadow(theme.panel_shadow())
                        .invisible()
                        .group_hover("account-chip", |s| s.visible())
                        // One quiet line — not a two-line pitch (review #4 P1).
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_size(theme.text.sidebar_row)
                                .text_color(theme.text_secondary)
                                .child("Sign in to sync"),
                        ),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| {
                        this.send_event(r#"{"type":"account_signin"}"#);
                    }),
                )
                .into_any_element();
        }

        // Signed in: avatar or monogram, plus a Paused/Error dot.
        let mono = account
            .name
            .chars()
            .next()
            .or_else(|| account.email.chars().next())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let face: gpui::AnyElement = if let Some(png) = &account.avatar_png {
            let image =
                std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            img(image)
                .size(px(18.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .into_any_element()
        } else {
            div()
                .size(px(18.0))
                .rounded_full()
                .bg(theme.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text.section_header)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(mono)
                .into_any_element()
        };
        chip = chip.cursor_pointer().child(face).on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.acct_popover = !this.acct_popover;
                cx.notify();
            }),
        );
        if matches!(
            account.sync_state,
            crate::state::SyncState::Paused | crate::state::SyncState::Error
        ) {
            chip = chip.child(
                div()
                    .absolute()
                    .bottom(px(2.0))
                    .right(px(2.0))
                    .size(px(6.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.edge_bg)
                    .bg(theme.badge_bg),
            );
        }
        chip.into_any_element()
    }

    fn render_account_popover(
        &self,
        account: &crate::state::Account,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let profile_name = BROWSER.with(|b| {
            let b = b.borrow();
            let aid = self.state.borrow().active_space_id;
            b.spaces
                .iter()
                .find(|s| Some(s.id) == aid)
                .map(|s| s.profile_name.clone())
                .unwrap_or_default()
        });
        let mono = account
            .name
            .chars()
            .next()
            .or_else(|| account.email.chars().next())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        let (dot, sync_label, sync_action): (gpui::Hsla, &str, Option<&str>) = match account.sync_state {
            crate::state::SyncState::On => (theme.accent, "Sync on", None),
            crate::state::SyncState::Off => (theme.text_disabled, "Sync off", None),
            crate::state::SyncState::Paused => {
                (theme.badge_bg, "Sync paused — sign in again", Some("account_signin"))
            }
            crate::state::SyncState::Error => {
                (theme.badge_bg, "Sync error — check settings", Some("account_settings"))
            }
        };
        let avatar: gpui::AnyElement = if let Some(png) = &account.avatar_png {
            let image =
                std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            img(image)
                .size(px(32.0))
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .into_any_element()
        } else {
            div()
                .size(px(32.0))
                .rounded_full()
                .bg(theme.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text.space_title)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(mono)
                .into_any_element()
        };
        let name_line = if account.name.is_empty() {
            account.email.clone()
        } else {
            account.name.clone()
        };

        // Full-window dismiss backdrop.
        div()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.acct_popover = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(theme.space.md)
                    .bottom(px(44.0))
                    .w(px(260.0))
                    .flex()
                    .flex_col()
                    .p(theme.space.xs)
                    .rounded(theme.radius.md)
                    .bg(theme.palette_bg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow(theme.panel_shadow())
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Identity block.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme.space.md)
                            .h(px(52.0))
                            .px(px(10.0))
                            .child(avatar)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(theme.text.sidebar_row)
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(theme.text_primary)
                                            .child(name_line),
                                    )
                                    .when(!account.name.is_empty(), |c| {
                                        c.child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(theme.text.section_header)
                                                .text_color(theme.text_muted)
                                                .child(account.email.clone()),
                                        )
                                    }),
                            ),
                    )
                    .child(components::separator(theme))
                    // Sync status row.
                    .child({
                        let mut row = div()
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(theme.radius.sm)
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_secondary)
                            .child(div().size(px(6.0)).rounded_full().bg(dot))
                            .child(sync_label.to_string());
                        if let Some(action) = sync_action {
                            let ev = format!(r#"{{"type":"{action}"}}"#);
                            row = row.cursor_pointer().hover(|s| s.bg(theme.surface_hover)).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.send_event(&ev);
                                    this.acct_popover = false;
                                    cx.notify();
                                }),
                            );
                        }
                        row
                    })
                    // Account settings.
                    .child(
                        div()
                            .id("acct-settings")
                            .flex()
                            .items_center()
                            .gap(theme.space.sm)
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_secondary)
                            .child(crate::icons::icon(
                                crate::icons::SETTINGS,
                                px(13.0),
                                theme.text_muted,
                            ))
                            .child("Account settings")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.send_event(r#"{"type":"account_settings"}"#);
                                    this.acct_popover = false;
                                    cx.notify();
                                }),
                            ),
                    )
                    // Profile caption — the account↔profile reconciliation line.
                    .when(!profile_name.is_empty(), |p| {
                        p.child(
                            div()
                                .h(px(22.0))
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(format!("For the \u{201c}{profile_name}\u{201d} profile")),
                        )
                    }),
            )
    }

    fn render_spaces_rail(
        &self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        div()
            .flex()
            .items_center()
            .h(px(36.0))
            .py(theme.space.sm)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_start()
                    .children(self.render_downloads_control(cx)),
            )
            .child(div().flex().items_center().gap(theme.space.sm).children(spaces.iter().map(|space| {
                let is_active = Some(space.id) == active_space_id;
                let space_id_string = space.id.to_string();
                let space_id_for_menu = space_id_string.clone();
                // Captured for the interim alt-click theme-cycle affordance.
                let space_theme = space.theme.clone();

                let space_group: gpui::SharedString =
                    format!("space-dot-{}", space.id).into();
                let mut space_element = div()
                    .id(ElementId::Name(format!("space-{}", space.id).into()))
                    .group(space_group.clone())
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme.radius.md)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, _cx| {
                            // INTERIM affordance (real theme picker is a later
                            // feature): alt/option-click cycles the space
                            // through theme.rs's preset ring; a plain click
                            // selects the space as usual.
                            if event.modifiers.alt {
                                let next = space_theme.next_preset();
                                this.send_event(&components::space_theme_changed_event(
                                    &space_id_string,
                                    &next,
                                ));
                            } else {
                                let event = format!(
                                    r#"{{"type":"space_selected","space_id":"{space_id_string}"}}"#
                                );
                                this.send_event(&event);
                            }
                        }),
                    )
                    // Right-click: host shows the space menu (rename, icon,
                    // switch profile).
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, _cx| {
                            let event = format!(
                                r#"{{"type":"space_menu_requested","space_id":"{space_id_for_menu}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    .child({
                        const DEFAULTS: [&str; 8] =
                            ["\u{1FA90}", "\u{1F30A}", "\u{1F33F}", "\u{1F525}",
                             "\u{1F319}", "\u{2B50}", "\u{1F98B}", "\u{1F349}"];
                        let icon: gpui::SharedString = if space.icon.trim().is_empty() {
                            DEFAULTS[space.id.as_bytes()[0] as usize % DEFAULTS.len()].into()
                        } else {
                            space.icon.clone().into()
                        };
                        if is_active {
                            components::mono_emoji(icon, px(11.0), px(14.0), 1.0)
                                .into_any_element()
                        } else {
                            // Inactive: monochrome silhouette
                            // — color emoji
                            // ignore text_color, so this desaturates the
                            // glyph through the grayscale sprite path.
                            components::mono_emoji(icon, px(11.0), px(14.0), 0.55)
                                .into_any_element()
                        }
                    })
                    // Hover tip: the space's name floating above the rail.
                    .child(
                        div()
                            .absolute()
                            .bottom(px(32.0))
                            .left(px(-4.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(theme.radius.sm)
                            .bg(theme.palette_bg)
                            .border_1()
                            .border_color(theme.border)
                            .shadow(theme.panel_shadow())
                            .whitespace_nowrap()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_secondary)
                            .invisible()
                            .group_hover(space_group.clone(), |s| s.visible())
                            .child(space.name.clone()),
                    );

                space_element = space_element.hover(|s| s.bg(theme.surface_hover));
                space_element
            })))
            // (Theme picker opens from the space header's hover palette
            // button, not a standalone rail icon.)
            // Right flank mirrors the left so the icon run stays centered;
            // '+' docks at its far right edge.
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                div()
                    .id("new-space")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.0))
                    .rounded(theme.radius.md)
                    .cursor_pointer()
                    .text_color(theme.text_muted)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _cx| {
                            this.send_event(r#"{"type":"space_create_requested"}"#);
                        }),
                    )
                    .child(crate::icons::icon(crate::icons::PLUS, px(16.0), theme.text_muted)),
                    ),
            )
    }

    fn render_ghost(
        &self,
        tab_id: uuid::Uuid,
        title: &str,
        sidebar_width: gpui::Pixels,
        content_top: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let tab_id_string = tab_id.to_string();
        let display_title = if title.is_empty() {
            "This tab".to_string()
        } else {
            title.to_string()
        };
        // Covers the (empty) content region. TODO(tangent): render the tab's
        // last snapshot blurred behind this once snapshot capture lands; a
        // solid frame tone stands in until then.
        div()
            .id("ghost-viewport")
            .absolute()
            .left(sidebar_width)
            .top(content_top)
            .right_0()
            .bottom_0()
            .bg(theme.palette_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text_primary)
                    .child(display_title),
            )
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child("Open in another window"),
            )
            .child(
                div()
                    .id("ghost-bring-back")
                    .mt(px(6.0))
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(theme.radius.md)
                    .bg(theme.surface_active)
                    .hover(|s| s.bg(theme.input_bg))
                    .cursor_pointer()
                    .text_color(theme.text_primary)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _cx| {
                            let event = format!(
                                r#"{{"type":"tab_bring_back","tab_id":"{tab_id_string}"}}"#
                            );
                            this.send_event(&event);
                        }),
                    )
                    .child("Bring it back"),
            )
    }

    // --- Theme picker rendering --------------------------------------------

    /// A zero-cost `canvas` probe that records the on-screen bounds of a picker
    /// control every paint, so window-level drag handlers can map an absolute
    /// pointer position onto that control. Overlays its (relative) parent.
    fn picker_bounds_probe(&self, target: PickerDrag) -> impl IntoElement {
        let state = self.state.clone();
        gpui::canvas(
            move |bounds, _window, _cx| {
                if let Ok(mut state) = state.try_borrow_mut() {
                    match target {
                        PickerDrag::ColorField => state.picker_field_bounds = Some(bounds),
                        PickerDrag::Grain => state.picker_grain_bounds = Some(bounds),
                        // The index is irrelevant to the probe — any `Stop`
                        // records the single stop-bar rect.
                        PickerDrag::Stop(_) => state.picker_stop_bar_bounds = Some(bounds),
                    }
                }
            },
            |_bounds, _prepaint, _window, _cx| {},
        )
        .absolute()
        .inset_0()
    }

    fn render_theme_picker(
        &self,
        space_theme: &SpaceTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let page = self.state.borrow().theme_picker_page;
        div()
            .id("theme-picker-layer")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_theme_picker(cx)),
            )
            .child(
                div()
                    .id("theme-picker")
                    .absolute()
                    .left(theme.space.md)
                    .bottom(px(48.0))
                    .w(px(248.0))
                    .p(theme.space.lg)
                    .flex()
                    .flex_col()
                    .gap(theme.space.md)
                    .bg(theme.palette_bg)
                    .rounded(theme.radius.lg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow(theme.panel_shadow())
                    // Clicks inside the popover must not reach the catcher.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.render_picker_appearance(space_theme, cx))
                    .child(self.render_picker_stop_bar(space_theme, cx))
                    .child(self.render_picker_color_field(space_theme, cx))
                    .child(self.render_picker_swatches(space_theme, page, cx))
                    .child(self.render_picker_grain(space_theme, cx)),
            )
    }

    /// The headline gradient stop bar: a live preview of the multi-stop
    /// gradient with a draggable marker per seed color, plus a control row
    /// (move-together link, remove, add). This is the picker's core mechanic —
    /// it edits a MULTI-STOP gradient, not a single color.
    fn render_picker_stop_bar(
        &self,
        space_theme: &SpaceTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let bar_width = 220.0_f32;
        let bar_height = 28.0_f32;
        let handle = 14.0_f32;

        let seeds: Vec<gpui::Hsla> = if space_theme.seed_colors.is_empty() {
            vec![gpui::hsla(0.0, 0.0, 0.5, 1.0)]
        } else {
            space_theme.seed_colors.clone()
        };
        let offsets = space_theme.offsets();
        let stop_count = seeds.len();
        let selected = self
            .state
            .borrow()
            .picker_selected_stop
            .min(stop_count.saturating_sub(1));
        let link = self.state.borrow().picker_link_stops;

        // Background: sorted stops rendered as horizontal weighted segments
        // (GPUI's Background holds only two stops), with solid pads before the
        // first / after the last stop so a shifted group reads correctly.
        let mut sorted: Vec<(gpui::Hsla, f32)> =
            seeds.iter().copied().zip(offsets.iter().copied()).collect();
        sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut segments: Vec<(gpui::Background, f32)> = Vec::new();
        let first = sorted[0];
        let last = *sorted.last().expect("non-empty");
        if first.1 > 0.0 {
            segments.push((first.0.into(), first.1));
        }
        for pair in sorted.windows(2) {
            let width = (pair[1].1 - pair[0].1).max(0.0);
            if width > 0.0 {
                segments.push((
                    gpui::linear_gradient(
                        90.0,
                        gpui::linear_color_stop(pair[0].0, 0.0),
                        gpui::linear_color_stop(pair[1].0, 1.0),
                    ),
                    width,
                ));
            }
        }
        if last.1 < 1.0 {
            segments.push((last.0.into(), 1.0 - last.1));
        }
        if segments.is_empty() {
            segments.push((first.0.into(), 1.0));
        }
        let bar_bg = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_row()
            .children(segments.into_iter().map(|(bg, weight)| {
                div()
                    .h_full()
                    .flex_grow(weight)
                    .flex_shrink(1.0)
                    .flex_basis(px(0.0))
                    .bg(bg)
            }));

        // A draggable marker per seed color, positioned at its offset. The
        // selected marker gets a bright ring; others a subtle one.
        let markers = seeds.iter().enumerate().map(|(index, seed)| {
            let is_selected = index == selected;
            let left = (offsets[index].clamp(0.0, 1.0) * bar_width - handle / 2.0)
                .clamp(-handle / 2.0, bar_width - handle / 2.0);
            let mut marker = div()
                .id(ElementId::Name(format!("picker-stop-{index}").into()))
                .absolute()
                .left(px(left))
                .top(px((bar_height - handle) / 2.0))
                .size(px(handle))
                .rounded_full()
                .bg(gpui::hsla(seed.h, seed.s, 0.5, 1.0))
                .border_2()
                .cursor_pointer()
                .shadow(theme.island_shadow())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_stop_drag(index, event.position, cx);
                    }),
                );
            if is_selected {
                marker = marker.border_color(gpui::hsla(0.0, 0.0, 1.0, 1.0));
            } else {
                marker = marker.border_color(gpui::hsla(0.0, 0.0, 1.0, 0.55));
            }
            marker
        });

        let bar = div()
            .id("picker-stop-bar")
            .relative()
            .w(px(bar_width))
            .h(px(bar_height))
            .rounded(theme.radius.md)
            .overflow_hidden()
            .cursor_pointer()
            .child(bar_bg)
            .child(self.picker_bounds_probe(PickerDrag::Stop(0)))
            // Click on empty bar area adds a stop at that offset (up to 4).
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let offset = match this.state.borrow().picker_stop_bar_bounds {
                        Some(bounds) => {
                            let origin_x: f32 = bounds.origin.x.into();
                            let width: f32 = bounds.size.width.into();
                            if width > 0.0 {
                                let px_x: f32 = event.position.x.into();
                                ((px_x - origin_x) / width).clamp(0.0, 1.0)
                            } else {
                                0.5
                            }
                        }
                        None => 0.5,
                    };
                    this.add_stop_at(offset, cx);
                }),
            )
            .children(markers);

        // Control row: move-together link toggle | stop count | remove / add.
        let can_remove = stop_count > 1;
        let can_add = stop_count < 4;
        let mut link_pill = div()
            .id("picker-stop-link")
            .flex()
            .items_center()
            .gap(theme.space.xs)
            .h(px(20.0))
            .px(theme.space.sm)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.section_header)
            .font_weight(gpui::FontWeight::MEDIUM)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_link_stops(cx);
                }),
            )
            .child(crate::icons::icon(
                crate::icons::LINK,
                px(12.0),
                if link {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
            ))
            .child("Move together");
        if link {
            link_pill = link_pill
                .bg(theme.surface_active)
                .text_color(theme.text_primary);
        } else {
            link_pill = link_pill
                .text_color(theme.text_secondary)
                .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary));
        }

        let mut remove = components::icon_button(
            "picker-stop-remove",
            crate::icons::X,
            theme,
            can_remove,
        );
        if can_remove {
            remove = remove.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_selected_stop(cx);
                }),
            );
        }
        let mut add = components::icon_button("picker-stop-add", crate::icons::PLUS, theme, can_add);
        if can_add {
            add = add.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.add_stop_in_widest_gap(cx);
                }),
            );
        }

        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .child(link_pill)
            .child(div().flex().items_center().gap(theme.space.xs).child(remove).child(add));

        div()
            .flex()
            .flex_col()
            .gap(theme.space.sm)
            .child(bar)
            .child(controls)
    }

    fn render_picker_appearance(
        &self,
        space_theme: &SpaceTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let is_dark = space_theme.appearance.is_dark();
        div()
            .flex()
            .gap(theme.space.xs)
            .p(theme.space.xs)
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            .child(self.render_appearance_segment(
                "picker-appearance-dark",
                "Dark",
                Appearance::Dark,
                is_dark,
                cx,
            ))
            .child(self.render_appearance_segment(
                "picker-appearance-light",
                "Light",
                Appearance::Light,
                !is_dark,
                cx,
            ))
    }

    fn render_appearance_segment(
        &self,
        id: &'static str,
        label: &'static str,
        appearance: Appearance,
        active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let mut segment = div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h(px(24.0))
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.section_header)
            .font_weight(gpui::FontWeight::MEDIUM)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.set_picker_appearance(appearance, cx)),
            )
            .child(label);
        if active {
            segment = segment
                .bg(theme.surface_active)
                .text_color(theme.text_primary);
        } else {
            segment = segment
                .text_color(theme.text_secondary)
                .hover(|style| style.bg(theme.surface_hover).text_color(theme.text_primary));
        }
        segment
    }

    /// The hue/saturation field: x -> hue, y -> saturation at a fixed working
    /// lightness. GPUI's `Background` carries only two color stops, so the hue
    /// sweep is approximated as discrete vertical columns; a single 2-stop
    /// vertical gradient then fades to neutral to model the saturation axis.
    fn render_picker_color_field(
        &self,
        space_theme: &SpaceTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let selected = self
            .state
            .borrow()
            .picker_selected_stop
            .min(space_theme.seed_colors.len().saturating_sub(1));
        let seed = space_theme
            .seed_colors
            .get(selected)
            .copied()
            .unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.5, 1.0));
        let field_width = 220.0_f32;
        let field_height = 120.0_f32;
        const HUE_COLUMNS: usize = 30;

        let hue_strip = div().absolute().inset_0().flex().children(
            (0..HUE_COLUMNS).map(|column| {
                let hue = column as f32 / HUE_COLUMNS as f32;
                div().flex_1().h_full().bg(gpui::hsla(hue, 1.0, 0.5, 1.0))
            }),
        );
        let saturation_overlay = div().absolute().inset_0().bg(gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(gpui::hsla(0.0, 0.0, 0.5, 0.0), 0.0),
            gpui::linear_color_stop(gpui::hsla(0.0, 0.0, 0.5, 1.0), 1.0),
        ));

        let puck_radius = 7.0_f32;
        let puck_x = seed.h.clamp(0.0, 1.0) * field_width;
        let puck_y = (1.0 - seed.s.clamp(0.0, 1.0)) * field_height;
        let puck = div()
            .absolute()
            .left(px(puck_x - puck_radius))
            .top(px(puck_y - puck_radius))
            .size(px(puck_radius * 2.0))
            .rounded_full()
            .border_2()
            .border_color(gpui::hsla(0.0, 0.0, 1.0, 1.0))
            .bg(gpui::hsla(seed.h, seed.s, 0.5, 1.0))
            .shadow(theme.island_shadow());

        div()
            .id("picker-color-field")
            .relative()
            .w(px(field_width))
            .h(px(field_height))
            .rounded(theme.radius.md)
            .overflow_hidden()
            .cursor_crosshair()
            .child(hue_strip)
            .child(saturation_overlay)
            .child(self.picker_bounds_probe(PickerDrag::ColorField))
            .child(puck)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_color_field_drag(event.position, cx);
                }),
            )
    }

    fn render_picker_swatches(
        &self,
        space_theme: &SpaceTheme,
        page: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let swatches = SpaceTheme::picker_swatches();
        const PER_PAGE: usize = 5;
        let page_count = swatches.len().div_ceil(PER_PAGE).max(1);
        let page = page % page_count;
        let start = page * PER_PAGE;

        let visible = swatches
            .iter()
            .skip(start)
            .take(PER_PAGE)
            .cloned()
            .collect::<Vec<_>>();

        div()
            .flex()
            .items_center()
            .gap(theme.space.xs)
            .child(
                components::icon_button("picker-swatch-prev", crate::icons::CHEVRON_LEFT, theme, true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.page_swatches(-1, page_count, cx)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(theme.space.sm)
                    .children(visible.into_iter().enumerate().map(|(offset, swatch)| {
                        let active = space_theme.approx_eq(&swatch);
                        let swatch_bg: gpui::Background = match swatch.seed_colors.as_slice() {
                            [] => gpui::hsla(0.0, 0.0, 0.5, 1.0).into(),
                            [only] => (*only).into(),
                            [first, .., last] => gpui::linear_gradient(
                                180.0,
                                gpui::linear_color_stop(*first, 0.0),
                                gpui::linear_color_stop(*last, 1.0),
                            ),
                        };
                        let mut chip = div()
                            .id(ElementId::Name(
                                format!("picker-swatch-{}", start + offset).into(),
                            ))
                            .size(px(24.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .bg(swatch_bg)
                            .border_2();
                        if active {
                            chip = chip.border_color(theme.text_primary);
                        } else {
                            chip = chip
                                .border_color(theme.border)
                                .hover(|style| style.border_color(theme.border_strong));
                        }
                        chip.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.apply_preset(swatch.clone(), cx);
                            }),
                        )
                    })),
            )
            .child(
                components::icon_button("picker-swatch-next", crate::icons::CHEVRON_RIGHT, theme, true).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.page_swatches(1, page_count, cx)),
                ),
            )
    }

    fn render_picker_grain(
        &self,
        space_theme: &SpaceTheme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let grain = space_theme.grain.clamp(0.0, 1.0);
        let track_width = 220.0_f32;
        let thumb = 14.0_f32;
        div()
            .flex()
            .flex_col()
            .gap(theme.space.xs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("GRAIN"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_secondary)
                            .child(format!("{}%", (grain * 100.0).round() as i32)),
                    ),
            )
            .child(
                div()
                    .id("picker-grain-track")
                    .relative()
                    .w(px(track_width))
                    .h(px(20.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_grain_drag(event.position, cx);
                        }),
                    )
                    .child(self.picker_bounds_probe(PickerDrag::Grain))
                    // Base track line.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(8.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.input_bg),
                    )
                    // Filled portion up to the current value.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(8.0))
                            .h(px(4.0))
                            .w(px((track_width * grain).max(0.0)))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                    // Draggable thumb.
                    .child(
                        div()
                            .absolute()
                            .left(px((track_width * grain - thumb / 2.0).clamp(0.0, track_width - thumb)))
                            .top(px((20.0 - thumb) / 2.0))
                            .size(px(thumb))
                            .rounded_full()
                            .bg(theme.text_primary)
                            .border_1()
                            .border_color(theme.border_strong)
                            .shadow(theme.island_shadow()),
                    ),
            )
    }

    /// Host omnibox autocomplete rows (history / search / URL completion),
    /// rendered below the open-tab matches. Picking one navigates to its exact
    /// URL via `palette_suggestion_chosen`.
    fn render_palette_autocomplete(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = &self.theme;
        let (suggestions, new_tab_mode) = {
            let state = self.state.borrow();
            (
                state.palette_suggestions.clone(),
                state.palette_mode == PaletteMode::NewTab,
            )
        };
        if suggestions.is_empty() {
            return None;
        }
        let target = if new_tab_mode { "new_tab" } else { "current" };
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(suggestions.into_iter().enumerate().map(|(ix, sug)| {
                    use crate::state::PaletteSuggestionKind::*;
                    let (glyph, hint) = match sug.kind {
                        Search => (crate::icons::SEARCH, "Search"),
                        History => (crate::icons::ROTATE_CW, "History"),
                        Url => (crate::icons::GLOBE, ""),
                    };
                    let url = sug.url.clone();
                    div()
                        .id(ElementId::Name(format!("palette-sug-{ix}").into()))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(px(34.0))
                        .mx(theme.space.xs)
                        .px(px(10.0))
                        .rounded(theme.radius.sm)
                        .cursor_pointer()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_secondary)
                        .hover(|s| s.bg(theme.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                let ev = format!(
                                    r#"{{"type":"palette_suggestion_chosen","url":"{}","target":"{}"}}"#,
                                    json_escape(&url),
                                    target
                                );
                                this.send_event(&ev);
                                this.close_palette(cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .child(crate::icons::icon(glyph, px(14.0), theme.text_muted)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .max_w(px(300.0))
                                .text_color(theme.text_primary)
                                .child(sug.title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(if hint.is_empty() {
                                    format_url(&sug.url)
                                } else {
                                    hint.to_string()
                                }),
                        )
                }))
                .into_any_element(),
        )
    }

    fn strong_command_match(&self, input: &str) -> Option<String> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.palette_command_defs().into_iter().find_map(|(label, kw, _)| {
            let label_lc = label.to_lowercase();
            if kw.split_whitespace().any(|w| w == q) || label_lc.starts_with(&q) {
                Some(label)
            } else {
                None
            }
        })
    }

    /// (label, keywords, glyph) for every palette command in rank order.
    fn palette_command_defs(&self) -> Vec<(String, String, &'static str)> {
        let mut commands: Vec<(String, String, &'static str)> = vec![
            ("New Space", "new space create workspace", crate::icons::PLUS),
            ("Toggle Sidebar", "toggle sidebar hide show panel", crate::icons::PANEL_LEFT),
            ("Copy Current URL", "copy url link address", crate::icons::LINK),
            ("Boost This Site", "boost css customize site style", crate::icons::SLIDERS),
            ("Add to Reading List", "reading list read later save article", crate::icons::BOOKMARK_PLUS),
            ("New Note", "new note quick capture write jot", crate::icons::STICKY_NOTE),
            ("History", "history visited recent browsing back", crate::icons::HISTORY),
            ("Downloads", "downloads files library saved disk", crate::icons::DOWNLOAD),
            ("Picture in Picture", "pip video pop out floating picture", crate::icons::PIP),
            ("Settings", "settings preferences options configure passwords autofill privacy", crate::icons::SETTINGS),
            ("Extensions", "extensions addons manage install", crate::icons::PUZZLE),
        ]
        .into_iter()
        .map(|(l, k, g)| (l.to_string(), k.to_string(), g))
        .collect();
        if let Some(account) = self.state.borrow().account.as_ref() {
            if account.signed_in {
                commands.push((
                    "Account Settings".into(),
                    "account settings sync google profile sign out".into(),
                    crate::icons::USER_ROUND,
                ));
            } else {
                commands.push((
                    "Sign in to Google".into(),
                    "sign in account google sync login".into(),
                    crate::icons::USER_ROUND,
                ));
            }
        }
        commands
    }

    fn render_palette_commands(&self, input: &str, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = &self.theme;
        let commands = self.palette_command_defs();
        let strong = self.strong_command_match(input);
        let q = input.trim().to_lowercase();
        let matches: Vec<&(String, String, &'static str)> = commands
            .iter()
            .filter(|(label, kw, _)| {
                q.is_empty()
                    || label.to_lowercase().contains(&q)
                    || kw.contains(&q)
            })
            .collect();
        if matches.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(matches.into_iter().enumerate().map(|(ix, (label, _, glyph))| {
                    let label = label.to_string();
                    let glyph = *glyph;
                    let action = label.clone();
                    // Enter's target when the query IS this command (strong
                    // match) — armed so the keyboard path is visible.
                    let armed = strong.as_deref() == Some(label.as_str());
                    div()
                        .id(ElementId::Name(format!("palette-cmd-{ix}").into()))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(px(34.0))
                        .mx(theme.space.xs)
                        .px(px(10.0))
                        .rounded(theme.radius.sm)
                        .cursor_pointer()
                        .text_size(theme.text.sidebar_row)
                        .text_color(if armed { theme.text_primary } else { theme.text_secondary })
                        .when(armed, |row| row.bg(theme.surface_active))
                        .hover(|s| s.bg(theme.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.run_palette_command(&action, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .child(crate::icons::icon(glyph, px(14.0), theme.text_muted)),
                        )
                        .child(div().flex_1().child(label))
                }))
                .into_any_element(),
        )
    }

    fn render_palette_archived(&self, input: &str, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = &self.theme;
        let archived = self.state.borrow().archived_tabs.clone();
        if archived.is_empty() {
            return None;
        }
        let q = input.trim().to_lowercase();
        // Keep the ORIGINAL index (the host reopens by index) while filtering.
        let matches: Vec<(usize, crate::state::ArchivedTab)> = archived
            .into_iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.url.to_lowercase().contains(&q)
            })
            .take(5)
            .collect();
        if matches.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(matches.into_iter().map(|(index, tab)| {
                    div()
                        .id(ElementId::Name(format!("palette-archived-{index}").into()))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(px(34.0))
                        .mx(theme.space.xs)
                        .px(px(10.0))
                        .rounded(theme.radius.sm)
                        .cursor_pointer()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_secondary)
                        .hover(|s| s.bg(theme.surface_hover))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.send_event(&format!(
                                    r#"{{"type":"tab_reopen_archived","index":{index}}}"#
                                ));
                                this.close_palette(cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .child(crate::icons::icon(
                                    crate::icons::ROTATE_CW,
                                    px(13.0),
                                    theme.text_muted,
                                )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .max_w(px(280.0))
                                .text_color(theme.text_primary)
                                .child(tab.title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child("Archived"),
                        )
                }))
                .into_any_element(),
        )
    }

    /// Dispatch a palette command by its label, then close the palette.
    fn run_palette_command(&mut self, label: &str, cx: &mut Context<Self>) {
        // Close FIRST so palette_closed (gpui_wants_keys_ = false) fires BEFORE
        // any command that re-grabs key focus (e.g. Boost opens an editor whose
        // boost_editor_requested sets gpui_wants_keys_ = true — it must win).
        self.close_palette(cx);
        match label {
            "New Space" => self.send_event(r#"{"type":"space_create_requested"}"#),
            "Toggle Sidebar" => self.toggle_sidebar_autohide(cx),
            "Copy Current URL" => {
                let url = self.state.borrow().url_text.clone();
                if !url.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                }
            }
            // Host resolves the active origin + current boost, then pushes back
            // via open_boost_editor to show the panel.
            "Boost This Site" => self.send_event(r#"{"type":"boost_editor_requested"}"#),
            // Host adds the active tab's URL+title to the profile's ReadingList.
            "Add to Reading List" => self.send_event(r#"{"type":"reading_list_add"}"#),
            // Host inserts an empty note in the active space + calls open_note.
            "New Note" => self.send_event(r#"{"type":"note_create"}"#),
            "Sign in to Google" => self.send_event(r#"{"type":"account_signin"}"#),
            "Account Settings" => self.send_event(r#"{"type":"account_settings"}"#),
            "History" => self.open_history_panel(cx),
            "Downloads" => self.open_library(crate::state::LibrarySection::Downloads, cx),
            // Chromium's own WebUI pages carry the deep settings surface; the
            // host resolves these through the same navigate path as typed URLs.
            "Picture in Picture" => self.send_event(r#"{"type":"pip_toggle"}"#),
            "Settings" => self.send_event(
                r#"{"type":"navigate","target":"new_tab","input":"chrome://settings"}"#,
            ),
            "Extensions" => self.send_event(
                r#"{"type":"navigate","target":"new_tab","input":"chrome://extensions"}"#,
            ),
            _ => {}
        }
    }

    /// Open the History browse panel: seed empty state, grab keys (host runs the
    /// initial query on history_opened), start the caret blink.
    fn open_history_panel(&mut self, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            s.boost_editor = None;
            s.note_editor = None;
            s.history_panel = Some(crate::state::HistoryPanel {
                input: String::new(),
                cursor: 0,
                select_all: false,
                selection: 0,
                opened_at: std::time::Instant::now(),
            });
        }
        self.blink_on = true;
        self.start_caret_blink(cx);
        self.send_event(r#"{"type":"history_opened"}"#);
        cx.notify();
    }

    /// Close the History panel; release keys back to the page.
    fn close_history_panel(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().history_panel = None;
        self.send_event(r#"{"type":"history_closed"}"#);
        cx.notify();
    }

    /// Keystrokes while the History panel is open: edit the search field (emit
    /// history_query on change), ↑↓ arm a row, ↵ opens it, ⎋ closes.
    fn handle_history_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        let mut query_changed = false;
        match keystroke.key.as_str() {
            "escape" => {
                self.close_history_panel(cx);
                return;
            }
            "down" => {
                let mut s = self.state.borrow_mut();
                let n = s.history.len();
                if let Some(p) = s.history_panel.as_mut() {
                    p.selection = (p.selection + 1).min(n);
                }
            }
            "up" => {
                if let Some(p) = self.state.borrow_mut().history_panel.as_mut() {
                    p.selection = p.selection.saturating_sub(1);
                }
            }
            "enter" | "return" => {
                let target = {
                    let s = self.state.borrow();
                    s.history_panel.as_ref().and_then(|p| {
                        let sel = if p.selection == 0 { 1 } else { p.selection };
                        s.history.get(sel - 1).map(|e| e.url.clone())
                    })
                };
                if let Some(url) = target {
                    self.send_event(&format!(
                        r#"{{"type":"history_open","url":"{}"}}"#,
                        json_escape(&url)
                    ));
                    self.close_history_panel(cx);
                    return;
                }
            }
            "backspace" => {
                if let Some(p) = self.state.borrow_mut().history_panel.as_mut() {
                    p.input.pop();
                    p.cursor = p.input.len();
                    p.selection = 0;
                    query_changed = true;
                }
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(p) = self.state.borrow_mut().history_panel.as_mut() {
                        p.input.push_str(key_char);
                        p.cursor = p.input.len();
                        p.selection = 0;
                        query_changed = true;
                    }
                }
            }
        }
        if query_changed {
            let text = self
                .state
                .borrow()
                .history_panel
                .as_ref()
                .map(|p| p.input.clone())
                .unwrap_or_default();
            self.send_event(&format!(
                r#"{{"type":"history_query","text":"{}"}}"#,
                json_escape(&text)
            ));
        }
        cx.notify();
    }

    fn render_history_panel(
        &self,
        panel: &crate::state::HistoryPanel,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let (history, midnight) = {
            let s = self.state.borrow();
            (s.history.clone(), s.history_midnight_unix_sec)
        };
        // Bloom: opacity 0→1 + rise 6px over 120ms.
        let t = (panel.opened_at.elapsed().as_secs_f32() * 1000.0 / 120.0).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        let caret_on = self.blink_on
            || panel.opened_at.elapsed().as_millis() < 400;
        let selection = panel.selection;

        // Search input row.
        let input_row = div()
            .flex()
            .items_center()
            .h(px(48.0))
            .px(px(14.0))
            .gap(theme.space.sm)
            .child(crate::icons::icon(crate::icons::HISTORY, px(16.0), theme.accent))
            .child(if panel.input.is_empty() {
                div()
                    .flex()
                    .items_center()
                    .text_size(theme.text.palette_input)
                    .text_color(theme.text_muted)
                    .child(
                        div()
                            .w(px(2.0))
                            .h(px(16.0))
                            .rounded(px(1.0))
                            .bg(if caret_on { theme.text_primary } else { theme.text_primary.alpha(0.0) }),
                    )
                    .child("Search history…")
            } else {
                div()
                    .flex()
                    .items_center()
                    .text_size(theme.text.palette_input)
                    .text_color(theme.text_primary)
                    .child(panel.input.clone())
                    .child(
                        div()
                            .w(px(2.0))
                            .h(px(16.0))
                            .ml(px(1.0))
                            .rounded(px(1.0))
                            .bg(if caret_on { theme.text_primary } else { theme.text_primary.alpha(0.0) }),
                    )
            });

        // Time-grouped result rows.
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut last_bucket: i64 = -999;
        for (ix, entry) in history.iter().enumerate() {
            let v = entry.visit_time_unix_sec;
            let bucket = if midnight == 0 {
                0
            } else if v >= midnight {
                0
            } else {
                1 + ((midnight - v - 1) / 86400)
            };
            if bucket != last_bucket {
                last_bucket = bucket;
                let label = match bucket {
                    0 => "TODAY".to_string(),
                    1 => "YESTERDAY".to_string(),
                    n => format!("{n} DAYS AGO"),
                };
                rows.push(
                    div()
                        .px(px(14.0))
                        .pt(theme.space.sm)
                        .pb(theme.space.xs)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(label)
                        .into_any_element(),
                );
            }
            let armed = selection == ix + 1;
            let url_open = entry.url.clone();
            let url_del = entry.url.clone();
            let host = entry.host.clone();
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            let mono = host
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            let mut row = div()
                .id(ElementId::Name(format!("hist-{ix}").into()))
                .group("hist-row")
                .relative()
                .flex()
                .items_center()
                .h(px(34.0))
                .mx(theme.space.xs)
                .px(px(10.0))
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(theme.text.sidebar_row)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.send_event(&format!(
                            r#"{{"type":"history_open","url":"{}"}}"#,
                            json_escape(&url_open)
                        ));
                        this.close_history_panel(cx);
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.0))
                        .mr(theme.space.md)
                        .rounded_full()
                        .bg(theme.surface_hover)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(mono),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(300.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(theme.text_secondary)
                        .child(title),
                )
                .child(
                    div()
                        .flex_1()
                        .ml(theme.space.sm)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_muted)
                        .child(host),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(theme.space.sm)
                        .flex()
                        .items_center()
                        .invisible()
                        .group_hover("hist-row", |s| s.visible())
                        .child(
                            div()
                                .id("hist-del")
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.sm)
                                .hover(|s| s.bg(theme.surface_hover))
                                .child(crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.send_event(&format!(
                                            r#"{{"type":"history_delete","url":"{}"}}"#,
                                            json_escape(&url_del)
                                        ));
                                    }),
                                ),
                        ),
                );
            if armed {
                row = row.bg(theme.surface_active);
            } else {
                row = row.hover(|s| s.bg(theme.surface_hover));
            }
            rows.push(row.into_any_element());
        }

        let empty = history.is_empty();
        div()
            .id("history-overlay")
            .absolute()
            .inset_0()
            .bg(theme.overlay.alpha(theme.overlay.a * e))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_history_panel(cx)),
            )
            .child(
                div()
                    .id("history-panel")
                    .relative()
                    .top(px(-6.0 * (1.0 - e)))
                    .opacity(e)
                    .w(px(560.0))
                    .h(px(480.0))
                    .flex()
                    .flex_col()
                    .bg(theme.palette_bg)
                    .rounded(theme.radius.lg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow(theme.panel_shadow())
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input_row)
                    .child(div().h(px(1.0)).bg(theme.border))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .py(theme.space.xs)
                            .overflow_hidden()
                            .when(empty, |c| {
                                c.child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(theme.text.sidebar_row)
                                        .text_color(theme.text_muted)
                                        .child(if panel.input.is_empty() {
                                            "Your history will appear here"
                                        } else {
                                            "No matching history"
                                        }),
                                )
                            })
                            .children(rows),
                    )
                    .child(div().h(px(1.0)).bg(theme.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(14.0))
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child("History")
                            .child("↑↓ Select  ↵ Open  ⎋ Close"),
                    ),
            )
    }

    /// Switch to the neighbouring space in rail order (two-finger swipe).
    /// `forward` = the next space to the right; clamps at the ends. Arms the
    /// gesture slide so the resulting host-armed space_slide actually renders.
    fn switch_space_relative(&mut self, forward: bool, cx: &mut Context<Self>) {
        let target = BROWSER.with(|browser| {
            let browser = browser.borrow();
            let active = self.state.borrow().active_space_id;
            let pos = browser
                .spaces
                .iter()
                .position(|space| Some(space.id) == active)?;
            let next = if forward {
                (pos + 1).min(browser.spaces.len().saturating_sub(1))
            } else {
                pos.saturating_sub(1)
            };
            if next == pos {
                return None;
            }
            Some(browser.spaces[next].id.to_string())
        });
        if let Some(space_id) = target {
            self.gesture_slide = true;
            self.send_event(&format!(
                r#"{{"type":"space_selected","space_id":"{space_id}"}}"#
            ));
            cx.notify();
        }
    }

    fn open_library(&mut self, section: crate::state::LibrarySection, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            s.boost_editor = None;
            s.note_editor = None;
            s.history_panel = None;
            s.library = Some(crate::state::LibraryState {
                section,
                opened_at: std::time::Instant::now(),
                closing: None,
            });
            s.downloads_panel = Some(crate::state::DownloadsPanel {
                input: String::new(),
                cursor: 0,
                select_all: false,
                selection: 0,
                opened_at: std::time::Instant::now(),
                kind_filter: 0,
                filter_open: false,
            });
        }
        self.blink_on = true;
        self.start_caret_blink(cx);
        // Sidebar widens for the library — reflow the island now.
        self.state.borrow().report_content_bounds();
        self.send_event(r#"{"type":"downloads_opened"}"#);
        cx.notify();
    }

    /// Switch the open Library to another section (nav-rail click).
    fn set_library_section(&mut self, section: crate::state::LibrarySection, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            if let Some(lib) = s.library.as_mut() {
                lib.section = section;
            }
            // Fresh search per section visit (only Downloads consumes it).
            if let Some(p) = s.downloads_panel.as_mut() {
                p.input.clear();
                p.cursor = 0;
                p.selection = 0;
            }
        }
        if section == crate::state::LibrarySection::Downloads {
            // Re-run the unfiltered enumeration on re-entry.
            self.send_event(r#"{"type":"downloads_query","query":""}"#);
        }
        cx.notify();
    }

    /// Close the Library: arm the reverse slide (the strip returns); keys go
    /// back to the page. The render drains `library` at slide end.
    fn close_downloads_panel(&mut self, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            if let Some(lib) = s.library.as_mut() {
                if lib.closing.is_none() {
                    lib.closing = Some(std::time::Instant::now());
                }
            }
            s.downloads_panel = None;
        }
        self.send_event(r#"{"type":"downloads_closed"}"#);
        cx.notify();
    }

    /// Keystrokes while the Downloads panel is open: edit the search field
    /// (emit downloads_query on change), ↑↓ arm a row, ↵ opens it, ⎋ closes.
    fn handle_downloads_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        let mut query_changed = false;
        match keystroke.key.as_str() {
            "escape" => {
                self.close_downloads_panel(cx);
                return;
            }
            "down" => {
                let mut s = self.state.borrow_mut();
                let n = s.downloads_list.len();
                if let Some(p) = s.downloads_panel.as_mut() {
                    p.selection = (p.selection + 1).min(n);
                }
            }
            "up" => {
                if let Some(p) = self.state.borrow_mut().downloads_panel.as_mut() {
                    p.selection = p.selection.saturating_sub(1);
                }
            }
            "enter" | "return" => {
                let target = {
                    let s = self.state.borrow();
                    s.downloads_panel.as_ref().and_then(|p| {
                        let sel = if p.selection == 0 { 1 } else { p.selection };
                        s.downloads_list.get(sel - 1).map(|row| row.id)
                    })
                };
                if let Some(id) = target {
                    self.send_event(&format!(r#"{{"type":"downloads_open","id":{id}}}"#));
                    self.close_downloads_panel(cx);
                    return;
                }
            }
            "backspace" => {
                if let Some(p) = self.state.borrow_mut().downloads_panel.as_mut() {
                    p.input.pop();
                    p.cursor = p.input.len();
                    p.selection = 0;
                    query_changed = true;
                }
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(p) = self.state.borrow_mut().downloads_panel.as_mut() {
                        p.input.push_str(key_char);
                        p.cursor = p.input.len();
                        p.selection = 0;
                        query_changed = true;
                    }
                }
            }
        }
        if query_changed {
            let text = self
                .state
                .borrow()
                .downloads_panel
                .as_ref()
                .map(|p| p.input.clone())
                .unwrap_or_default();
            self.send_event(&format!(
                r#"{{"type":"downloads_query","query":"{}"}}"#,
                json_escape(&text)
            ));
        }
        cx.notify();
    }

    /// The Library: opened from the
    /// bottom-left chip, it replaces the sidebar — the tab strip slides right
    /// to reveal it. Left icon nav (Media / Downloads / Easels / Spaces /
    /// Boosts / Archived Tabs, labels under icons), content per section, and
    /// a ← back button bottom-left that slides the strip home.
    fn render_library(
        &self,
        lib: &crate::state::LibraryState,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::state::LibrarySection as S;
        let theme = &self.theme;
        let section = lib.section;
        let panel = self.state.borrow().downloads_panel.clone();

        // ---- left icon nav ------------------------------------------------
        let nav_item = |label: &'static str,
                        glyph: &'static str,
                        target: S,
                        current: S,
                        theme: &Theme,
                        cx: &mut Context<Self>| {
            let selected = target == current;
            div()
                .id(ElementId::Name(format!("lib-nav-{label}").into()))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .w(px(56.0))
                .h(px(52.0))
                .rounded(theme.radius.md)
                .cursor_pointer()
                .when(selected, |el| el.bg(theme.surface_active))
                .when(!selected, |el| el.hover(|s| s.bg(theme.surface_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.set_library_section(target, cx);
                    }),
                )
                .child(crate::icons::icon(
                    glyph,
                    px(17.0),
                    if selected { theme.accent } else { theme.text_muted },
                ))
                .child(
                    div()
                        .text_size(px(9.0))
                        .text_color(if selected { theme.text_primary } else { theme.text_muted })
                        .child(label),
                )
        };
        let nav = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .pt(px(8.0))
            .px(px(4.0))
            .child(nav_item("Media", crate::icons::EXTERNAL, S::Media, section, theme, cx))
            .child(nav_item("Downloads", crate::icons::DOWNLOAD, S::Downloads, section, theme, cx))
            .child(nav_item("Easels", crate::icons::PALETTE, S::Easels, section, theme, cx))
            .child(nav_item("Spaces", crate::icons::PANEL_LEFT, S::Spaces, section, theme, cx))
            .child(nav_item("Boosts", crate::icons::SLIDERS, S::Boosts, section, theme, cx))
            .child(nav_item("Archived", crate::icons::HISTORY, S::ArchivedTabs, section, theme, cx));

        // ---- section content ---------------------------------------------
        let content: gpui::AnyElement = match section {
            S::Downloads => self.render_library_downloads(panel.as_ref(), cx),
            S::ArchivedTabs => self.render_library_archived(cx),
            S::Spaces => self.render_library_spaces(cx),
            S::Boosts => self.render_library_boosts(cx),
            S::Media => self.render_library_media(cx),
            S::Easels => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(theme.space.md)
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_muted)
                .child("Easels are on the roadmap")
                .into_any_element(),
        };

        // ---- frame --------------------------------------------------------
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            // Clear the traffic lights.
            .pt(px(38.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(nav)
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .pr(theme.space.md)
                            .child(content),
                    ),
            )
            // Bottom bar: ← back home (the strip slides back over).
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(36.0))
                    .px(theme.space.md)
                    .child(
                        div()
                            .id("library-back")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.close_downloads_panel(cx)),
                            )
                            .child(crate::icons::icon(
                                crate::icons::CHEVRON_LEFT,
                                px(16.0),
                                theme.text_secondary,
                            )),
                    ),
            )
            .into_any_element()
    }

    /// Library · Downloads: search pill + Filter chip + age-grouped two-line
    /// rows (filename / "kind from host"), hover ✕ remove, click opens.
    fn render_library_downloads(
        &self,
        panel: Option<&crate::state::DownloadsPanel>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = &self.theme;
        let downloads = self.state.borrow().downloads_list.clone();
        let input = panel.map(|p| p.input.clone()).unwrap_or_default();
        let selection = panel.map(|p| p.selection).unwrap_or(0);
        let caret_on = self.blink_on;
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let search_row = div()
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .h(px(44.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(theme.radius.full)
                    .bg(theme.input_bg)
                    .child(crate::icons::icon(crate::icons::SEARCH, px(13.0), theme.text_muted))
                    .child(if input.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_muted)
                            .child(
                                div()
                                    .w(px(2.0))
                                    .h(px(13.0))
                                    .rounded(px(1.0))
                                    .bg(if caret_on {
                                        theme.text_primary
                                    } else {
                                        theme.text_primary.alpha(0.0)
                                    }),
                            )
                            .child("Search Downloads…")
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .text_size(theme.text.sidebar_row)
                            .text_color(theme.text_primary)
                            .child(input.clone())
                            .child(
                                div()
                                    .w(px(2.0))
                                    .h(px(13.0))
                                    .ml(px(1.0))
                                    .rounded(px(1.0))
                                    .bg(if caret_on {
                                        theme.text_primary
                                    } else {
                                        theme.text_primary.alpha(0.0)
                                    }),
                            )
                    }),
            )
            // Filter chip: click opens a kind menu; an active filter tints
            // the chip and shows its name.
            .child({
                let kind_filter = panel.map(|p| p.kind_filter).unwrap_or(0);
                let filter_open = panel.map(|p| p.filter_open).unwrap_or(false);
                let label = kind_filter_label(kind_filter);
                let active = kind_filter != 0;
                let mut chip = div()
                    .id("lib-filter")
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(theme.radius.full)
                    .cursor_pointer()
                    .text_size(theme.text.sidebar_row)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let Some(p) =
                                this.state.borrow_mut().downloads_panel.as_mut()
                            {
                                p.filter_open = !p.filter_open;
                            }
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(
                        crate::icons::SLIDERS,
                        px(12.0),
                        if active { theme.on_accent } else { theme.text_secondary },
                    ))
                    .child(label.to_string());
                if active {
                    chip = chip.bg(theme.accent).text_color(theme.on_accent);
                } else {
                    chip = chip.bg(theme.input_bg).text_color(theme.text_secondary);
                }
                if filter_open {
                    chip = chip.child(
                        div()
                            .absolute()
                            .top(px(34.0))
                            .right_0()
                            .w(px(130.0))
                            .flex()
                            .flex_col()
                            .p(theme.space.xs)
                            .rounded(theme.radius.md)
                            .bg(theme.palette_bg)
                            .border_1()
                            .border_color(theme.border)
                            .shadow(theme.panel_shadow())
                            .children((0u8..=5).map(|k| {
                                let selected = k == kind_filter;
                                div()
                                    .id(ElementId::Name(format!("lib-filter-{k}").into()))
                                    .flex()
                                    .items_center()
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(theme.radius.sm)
                                    .cursor_pointer()
                                    .text_color(if selected {
                                        theme.text_primary
                                    } else {
                                        theme.text_secondary
                                    })
                                    .when(selected, |el| el.bg(theme.surface_active))
                                    .when(!selected, |el| {
                                        el.hover(|s| s.bg(theme.surface_hover))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(p) = this
                                                .state
                                                .borrow_mut()
                                                .downloads_panel
                                                .as_mut()
                                            {
                                                p.kind_filter = k;
                                                p.filter_open = false;
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(kind_filter_label(k))
                            })),
                    );
                }
                chip
            });

        // Age-grouped rows.
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut last_bucket: i64 = -999;
        let kind_filter = panel.map(|p| p.kind_filter).unwrap_or(0);
        for (ix, row_data) in downloads.iter().enumerate() {
            if !kind_matches_filter(&row_data.kind, kind_filter) {
                continue;
            }
            let age = (now_unix - row_data.time_unix_sec).max(0);
            let (bucket, label) = match age {
                a if a < 86_400 => (0, "Today".to_string()),
                a if a < 2 * 86_400 => (1, "Yesterday".to_string()),
                a if a < 7 * 86_400 => (2, "This week".to_string()),
                a if a < 30 * 86_400 => (3, "This month".to_string()),
                a => {
                    let months = a / (30 * 86_400);
                    (3 + months, format!("{months} months ago"))
                }
            };
            if bucket != last_bucket {
                last_bucket = bucket;
                rows.push(
                    div()
                        .pt(theme.space.sm)
                        .pb(theme.space.xs)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(label)
                        .into_any_element(),
                );
            }
            let armed = selection == ix + 1;
            let id_open = row_data.id;
            let id_remove = row_data.id;
            let subtitle = if row_data.host.is_empty() {
                row_data.kind.clone()
            } else {
                format!("{} from {}", row_data.kind, row_data.host)
            };
            let mono = row_data
                .kind
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            let mut row = div()
                .id(ElementId::Name(format!("lib-dl-{ix}").into()))
                .group("dl-row")
                .flex()
                .items_center()
                .h(px(46.0))
                .px(px(6.0))
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(theme.text.sidebar_row)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        // A stray click under the open filter menu dismisses
                        // the menu; it must not open a file.
                        if let Some(p) = this.state.borrow_mut().downloads_panel.as_mut() {
                            if p.filter_open {
                                p.filter_open = false;
                                cx.notify();
                                return;
                            }
                        }
                        this.send_event(&format!(
                            r#"{{"type":"downloads_open","id":{id_open}}}"#
                        ));
                        this.close_downloads_panel(cx);
                    }),
                )
                .child({
                    // Real file-type icon (NSWorkspace render) when the host
                    // pushed one; kind monogram otherwise.
                    let slot = div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .mr(theme.space.md);
                    if let Some(png) = &row_data.icon_png {
                        let image = self.cached_image(png);
                        slot.child(img(image).size(px(26.0)))
                    } else {
                        slot.rounded(theme.radius.sm)
                            .bg(theme.surface_hover)
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(mono)
                    }
                })
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(theme.text_primary)
                                .child(row_data.filename.clone()),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(theme.space.sm)
                        .flex()
                        .items_center()
                        .invisible()
                        .group_hover("dl-row", |s| s.visible())
                        .child(
                            div()
                                .id("lib-dl-del")
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.sm)
                                .hover(|s| s.bg(theme.surface_hover))
                                .child(crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.send_event(&format!(
                                            r#"{{"type":"downloads_remove","id":{id_remove}}}"#
                                        ));
                                        cx.notify();
                                    }),
                                ),
                        ),
                );
            if armed {
                row = row.bg(theme.surface_active);
            } else {
                row = row.hover(|s| s.bg(theme.surface_hover));
            }
            rows.push(row.into_any_element());
        }

        let empty = downloads.is_empty();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(search_row)
            .when(empty, |c| {
                c.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_muted)
                        .child(if input.is_empty() {
                            "Files you download will appear here"
                        } else {
                            "No matching downloads"
                        }),
                )
            })
            .children(rows)
            .into_any_element()
    }

    /// Library · Media: a thumbnail grid of downloaded images and video —
    /// the host renders real 96px thumbnails for image files into icon_png.
    /// Click opens the file. (v2 grows into page-media capture.)
    fn render_library_media(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let media: Vec<crate::state::DownloadRow> = self
            .state
            .borrow()
            .downloads_list
            .iter()
            .filter(|row| {
                let k = row.kind.to_ascii_lowercase();
                kind_matches_filter(&row.kind, 1)
                    || k == "video"
                    || ["mp4", "mov", "mkv", "webm"].contains(&k.as_str())
            })
            .cloned()
            .collect();
        if media.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(theme.space.md)
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_muted)
                .child("Images and video you download will appear here")
                .into_any_element();
        }
        div()
            .flex_1()
            .flex()
            .flex_wrap()
            .content_start()
            .gap(theme.space.sm)
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(media.iter().enumerate().map(|(ix, row)| {
                let id_open = row.id;
                let tile = div()
                    .id(ElementId::Name(format!("lib-media-{ix}").into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(72.0))
                    .rounded(theme.radius.md)
                    .bg(theme.surface_hover)
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_active))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.send_event(&format!(
                                r#"{{"type":"downloads_open","id":{id_open}}}"#
                            ));
                            this.close_downloads_panel(cx);
                        }),
                    );
                if let Some(png) = &row.icon_png {
                    let image = self.cached_image(png);
                    tile.child(img(image).size(px(72.0)).rounded(theme.radius.md))
                } else {
                    tile.child(crate::icons::icon(
                        crate::icons::DOWNLOAD,
                        px(20.0),
                        theme.text_muted,
                    ))
                }
            }))
            .into_any_element()
    }

    /// Library · Archived Tabs: title rows; click reopens (palette's
    /// tab_reopen_archived by ORIGINAL index).
    fn render_library_archived(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let archived = self.state.borrow().archived_tabs.clone();
        if archived.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_muted)
                .child("Tabs you archive will appear here")
                .into_any_element();
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(archived.iter().enumerate().map(|(ix, tab)| {
                let title = if tab.title.trim().is_empty() {
                    tab.url.clone()
                } else {
                    tab.title.clone()
                };
                div()
                    .id(ElementId::Name(format!("lib-arch-{ix}").into()))
                    .flex()
                    .items_center()
                    .h(theme.metrics.sidebar_row_height)
                    .px(px(6.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .text_size(theme.text.sidebar_row)
                    .text_color(theme.text_secondary)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.send_event(&format!(
                                r#"{{"type":"tab_reopen_archived","index":{ix}}}"#
                            ));
                            this.close_downloads_panel(cx);
                        }),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(title),
                    )
            }))
            .into_any_element()
    }

    /// Library · Boosts: one row per boosted site — origin + css preview,
    /// CHECK toggle (boost_toggled) and hover ✕ (boost_deleted).
    fn render_library_boosts(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let boosts = self.state.borrow().boosts_list.clone();
        if boosts.is_empty() {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .px(theme.space.md)
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_muted)
                .child("Sites you Boost will appear here")
                .into_any_element();
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(boosts.iter().enumerate().map(|(ix, boost)| {
                let origin_toggle = boost.origin.clone();
                let origin_delete = boost.origin.clone();
                let enabled = boost.enabled;
                div()
                    .id(ElementId::Name(format!("lib-boost-{ix}").into()))
                    .group("boost-row")
                    .flex()
                    .items_center()
                    .h(px(46.0))
                    .px(px(6.0))
                    .rounded(theme.radius.sm)
                    .text_size(theme.text.sidebar_row)
                    .hover(|s| s.bg(theme.surface_hover))
                    // Toggle: the row's leading control, boost-editor grammar.
                    .child(
                        div()
                            .id(ElementId::Name(format!("lib-boost-tgl-{ix}").into()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(18.0))
                            .mr(theme.space.md)
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::CHECK,
                                px(13.0),
                                if enabled { theme.accent } else { theme.text_muted },
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.send_event(&format!(
                                        r#"{{"type":"boost_toggled","origin":"{}","enabled":{}}}"#,
                                        json_escape(&origin_toggle),
                                        !enabled
                                    ));
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_color(if enabled {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(boost.origin.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(theme.text.section_header)
                                    .text_color(theme.text_muted)
                                    .child(boost.css_preview.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml(theme.space.sm)
                            .flex()
                            .items_center()
                            .invisible()
                            .group_hover("boost-row", |s| s.visible())
                            .child(
                                div()
                                    .id(ElementId::Name(format!("lib-boost-del-{ix}").into()))
                                    .size(px(18.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(theme.radius.sm)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.surface_hover))
                                    .child(crate::icons::icon(
                                        crate::icons::X,
                                        px(13.0),
                                        theme.text_muted,
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.send_event(&format!(
                                                r#"{{"type":"boost_deleted","origin":"{}"}}"#,
                                                json_escape(&origin_delete)
                                            ));
                                            cx.notify();
                                        }),
                                    ),
                            ),
                    )
            }))
            .into_any_element()
    }

    /// Library · Spaces: one row per space (icon + name); click switches and
    /// closes the library.
    fn render_library_spaces(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = &self.theme;
        let spaces = BROWSER.with(|browser| browser.borrow().spaces.clone());
        div()
            .flex_1()
            .flex()
            .flex_col()
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(spaces.iter().map(|space| {
                let space_id = space.id.to_string();
                let icon = if space.icon.trim().is_empty() {
                    "\u{1FA90}".to_string()
                } else {
                    space.icon.clone()
                };
                div()
                    .id(ElementId::Name(format!("lib-space-{}", space.id).into()))
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .h(theme.metrics.sidebar_row_height)
                    .px(px(6.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .text_size(theme.text.sidebar_row)
                    .text_color(theme.text_secondary)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.send_event(&format!(
                                r#"{{"type":"space_selected","space_id":"{space_id}"}}"#
                            ));
                            this.close_downloads_panel(cx);
                        }),
                    )
                    .child(div().text_size(px(11.0)).child(icon))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(space.name.clone()),
                    )
            }))
            .into_any_element()
    }


    #[allow(clippy::too_many_arguments)]
    fn render_landing(
        &self,
        tabs: &[crate::state::Tab],
        saved: &[crate::state::SavedTab],
        archived: &[crate::state::ArchivedTab],
        space_name: &str,
        palette_input: &str,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let seed = theme.frame_base;
        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        let radius = theme.metrics.island_radius;

        // Focus frost: typing deepens the glass 0.55 → 0.72 across 8 chars.
        let q = palette_input.chars().count().min(8) as f32;
        let frost = crate::theme::FROST_REST
            + (crate::theme::FROST_FOCUS - crate::theme::FROST_REST) * (q / 8.0);
        // Launcher strata recede the moment intent is typed (results cover them);
        // the greeting never flinches.
        let launcher_op = if palette_input.is_empty() { 1.0 } else { 0.0 };

        // Arrival clocks.
        let elapsed_ms = self
            .landing_arrival
            .map(|a| a.elapsed().as_millis() as f32)
            .unwrap_or(1000.0);
        let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
        let group_t = ease((elapsed_ms / 160.0).min(1.0));
        let frost_op = ease((elapsed_ms / 160.0).min(1.0));

        // Favorites: pinned tabs, else the space's saved tabs. Unify into
        // (event, url, title, favicon, loading) so the tile is source-agnostic.
        struct Fav {
            event: String,
            url: String,
            favicon: Option<std::sync::Arc<Vec<u8>>>,
            loading: bool,
        }
        let pinned: Vec<Fav> = tabs
            .iter()
            .filter(|t| t.is_pinned)
            .map(|t| Fav {
                event: format!(r#"{{"type":"tab_selected","tab_id":"{}"}}"#, t.id),
                url: t.url.clone(),
                favicon: t.favicon_png.clone(),
                loading: t.is_loading,
            })
            .collect();
        let favs: Vec<Fav> = if !pinned.is_empty() {
            pinned
        } else {
            saved
                .iter()
                .map(|s| Fav {
                    event: format!(
                        r#"{{"type":"saved_tab_activated","tab_id":"{}"}}"#,
                        s.id
                    ),
                    url: s.url.clone(),
                    favicon: s.favicon_png.clone(),
                    loading: false,
                })
                .collect()
        };
        let favs: Vec<Fav> = favs.into_iter().take(8).collect();

        let mut frost_div = div()
            .absolute()
            .left(sidebar_width)
            .top(edge + bar_height)
            .right(edge)
            .bottom(edge)
            .rounded_bl(radius)
            .rounded_br(radius)
            .overflow_hidden()
            .opacity(frost_op)
            .bg(seed.alpha(frost))
            // Existing 160° sheen (bottom-corners only — P2-11).
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_bl(radius)
                    .rounded_br(radius)
                    .bg(gpui::linear_gradient(
                        160.0,
                        gpui::linear_color_stop(theme.surface_hover.alpha(0.35), 0.0),
                        gpui::linear_color_stop(seed.alpha(0.0), 1.0),
                    )),
            )
            // Veil behind the top group so the greeting stays legible over a
            // white desktop showing through the glass.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(210.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(seed.alpha(0.30), 0.0),
                        gpui::linear_color_stop(seed.alpha(0.0), 1.0),
                    )),
            );

        // Top group: kicker (space, in accent_soft caps) + greeting.
        frost_div = frost_div.child(
            div()
                .absolute()
                .top(px(72.0))
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .items_center()
                .opacity(group_t)
                .mt(px(10.0 * (1.0 - group_t)))
                .when(!space_name.is_empty(), |g| {
                    g.child(
                        div()
                            .h(px(14.0))
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.accent_soft)
                            .child(space_name.to_uppercase()),
                    )
                })
                .child(
                    div()
                        .mt(px(6.0))
                        .text_size(theme.text.greeting)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .line_height(px(26.0))
                        .child(greeting_for_hour(self.state.borrow().local_hour)),
                ),
        );

        // Favorites grid (recedes while typing).
        if !favs.is_empty() && launcher_op > 0.0 {
            let mut grid = div()
                .absolute()
                .top(px(248.0))
                .left_0()
                .right_0()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(theme.space.lg);
            for (ix, fav) in favs.iter().enumerate() {
                let delay = (ix as f32 * 20.0).min(120.0);
                let tile_t = ease(((elapsed_ms - delay) / 140.0).clamp(0.0, 1.0));
                let host = format_url(&fav.url);
                let mono = host
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                // Tile glyph: favicon bitmap or a monogram disc (never a globe).
                let glyph: gpui::AnyElement = if fav.loading {
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(theme.accent)
                        .into_any_element()
                } else if let Some(png) = &fav.favicon {
                    let image = std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        (**png).clone(),
                    ));
                    img(image)
                        .size(px(24.0))
                        .rounded(theme.radius.xs)
                        .into_any_element()
                } else {
                    div()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme.surface_hover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme.text.space_title)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(mono)
                        .into_any_element()
                };
                let event = fav.event.clone();
                grid = grid.child(
                    div()
                        .id(ElementId::Name(format!("landing-tile-{ix}").into()))
                        .w(px(76.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .opacity(tile_t)
                        .mt(px(6.0 * (1.0 - tile_t)))
                        .cursor_pointer()
                        .child(
                            div()
                                .size(px(64.0))
                                .rounded(theme.radius.lg)
                                .bg(theme.tile_bg)
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(theme.surface_hover).border_color(theme.border_strong))
                                .child(glyph),
                        )
                        .child(
                            div()
                                .mt(px(4.0))
                                .h(px(14.0))
                                .max_w(px(76.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.url_text)
                                .text_color(theme.text_muted)
                                .child(host),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, _| {
                                this.send_event(&event);
                            }),
                        ),
                );
            }
            frost_div = frost_div.child(grid);
        }

        // Recently-archived reopen chips (the forgiveness row), bottom-pinned.
        if !archived.is_empty() && launcher_op > 0.0 {
            let chip_t = ease(((elapsed_ms - 120.0) / 140.0).clamp(0.0, 1.0));
            let mut chips = div()
                .flex()
                .justify_center()
                .gap(theme.space.md);
            for (ix, a) in archived.iter().take(3).enumerate() {
                let title = a.title.clone();
                chips = chips.child(
                    div()
                        .id(ElementId::Name(format!("landing-arch-{ix}").into()))
                        .flex()
                        .items_center()
                        .h(px(24.0))
                        .px(px(10.0))
                        .rounded(theme.radius.full)
                        .bg(theme.tile_bg)
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.surface_hover))
                        .text_size(theme.text.url_text)
                        .text_color(theme.text_secondary)
                        .child(
                            div()
                                .max_w(px(160.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(if title.is_empty() {
                                    format_url(&a.url)
                                } else {
                                    title
                                }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.send_event(&format!(
                                    r#"{{"type":"tab_reopen_archived","index":{ix}}}"#
                                ));
                                this.close_palette(cx);
                            }),
                        ),
                );
            }
            frost_div = frost_div.child(
                div()
                    .absolute()
                    .bottom(px(40.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme.space.sm)
                    .opacity(chip_t)
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("RECENTLY ARCHIVED"),
                    )
                    .child(chips),
            );
        }

        frost_div
    }

    fn render_command_palette(
        &self,
        mode: PaletteMode,
        input: &str,
        cursor: usize,
        select_all: bool,
        inline_over_island: bool,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let suggestions = self.palette_tab_suggestions(input);
        // §3.4 focus bloom: over 120ms the panel fades 0→1 and rises 6px, and
        // (overlay mode) the scrim fades in on the same eased t. Base top is
        // unified at 96px for both modes so the bloom masks any residual jump.
        let bloom = self
            .palette_opened
            .map(|o| (o.elapsed().as_secs_f32() * 1000.0 / 120.0).min(1.0))
            .unwrap_or(1.0);
        let bloom_e = 1.0 - (1.0 - bloom).powi(3);
        let rise = px(-6.0 * (1.0 - bloom_e));
        // Empty state: the palette floats over the ISLAND only — no dimming
        // overlay, no outside-click dismiss; the sidebar stays interactive.
        let mut overlay = if inline_over_island {
            div()
                .id("palette-overlay")
                .absolute()
                .left(sidebar_width)
                .top_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                .items_center()
                // Landing: seated below the greeting lockup, not at the
                // overlay-mode 96 — the empty-state palette is a composed page
                // element, not a popup. 170 (window-rel) clears the kicker +
                // greeting group (island-y ~126).
                .pt(px(170.0))
        } else {
            div()
                .id("palette-overlay")
                .absolute()
                .inset_0()
                .bg(theme.overlay.alpha(theme.overlay.a * bloom_e))
                .flex()
                .flex_col()
                .items_center()
                .pt(px(96.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.close_palette(cx);
                    }),
                )
        };
        overlay = overlay.child(
                div()
                    .id("palette")
                    .w(px(560.0))
                    .relative()
                    .top(rise)
                    .opacity(bloom_e)
                    .bg(theme.palette_bg)
                    .rounded(theme.radius.lg)
                    .border_1()
                    .border_color(theme.border)
                    .shadow(theme.panel_shadow())
                    .overflow_hidden()
                    // Clicks inside the palette must not reach the overlay's
                    // close-on-click handler.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(self.render_palette_input_row(mode, input, cursor, select_all))
                    .when(!suggestions.is_empty(), |palette| {
                        let selection = self.state.borrow().palette_selection;
                        palette.child(
                            div()
                                .flex()
                                .flex_col()
                                .py(theme.space.xs)
                                .border_t_1()
                                .border_color(theme.border)
                                .children(suggestions.iter().enumerate().map(|(ix, tab)| {
                                    let is_armed = selection == ix + 1;
                                    let tab_id = tab.id;
                                    let mut row = div()
                                        .id(ElementId::Name(
                                            format!("palette-suggestion-{ix}").into(),
                                        ))
                                        .flex()
                                        .items_center()
                                        .gap(theme.space.sm)
                                        .h(px(34.0))
                                        .mx(theme.space.xs)
                                        .px(px(10.0))
                                        .rounded(theme.radius.sm)
                                        .cursor_pointer()
                                        .text_size(theme.text.sidebar_row)
                                        .text_color(theme.text_secondary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                let event = format!(
                                                    r#"{{"type":"tab_selected","tab_id":"{tab_id}"}}"#
                                                );
                                                this.send_event(&event);
                                                this.close_palette(cx);
                                            }),
                                        )
                                        .child(self.render_favicon_slot(tab, true))
                                        .child(
                                            div()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .flex_none()
                                                .max_w(px(260.0))
                                                .child(tab.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(theme.text.section_header)
                                                .text_color(theme.text_muted)
                                                .child(format_url(&tab.url)),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_size(theme.text.section_header)
                                                .text_color(theme.text_muted)
                                                .child("Switch to Tab"),
                                        );
                                    if is_armed {
                                        row = row
                                            .bg(theme.surface_active)
                                            .text_color(theme.text_primary);
                                    } else {
                                        row = row.hover(|s| s.bg(theme.surface_hover));
                                    }
                                    row
                                })),
                        )
                    })
                    .children(self.render_palette_autocomplete(cx))
                    // Command actions (New Space / Toggle Sidebar / Copy URL).
                    .children(self.render_palette_commands(input, cx))
                    // Archived tabs matching the query, reopenable.
                    .children(self.render_palette_archived(input, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(14.0))
                            .border_t_1()
                            .border_color(theme.border)
                            .text_color(theme.text_muted)
                            .child(match mode {
                                PaletteMode::Navigate => "Navigate",
                                PaletteMode::NewTab => "New Tab",
                                PaletteMode::Closed => "",
                            })
                            .child(if suggestions.is_empty() {
                                if inline_over_island {
                                    "↵ Go"
                                } else {
                                    "↵ Go  ⎋ Close"
                                }
                            } else {
                                "↑↓ Select  ↵ Go  ⎋ Close"
                            }),
                    ),
            );
        overlay
    }

    /// The palette's text row: the query split around a blinking caret, with a
    /// selection band when the whole input is selected (cmd+a).
    fn render_palette_input_row(
        &self,
        mode: PaletteMode,
        input: &str,
        cursor: usize,
        select_all: bool,
    ) -> impl IntoElement {
        let theme = &self.theme;
        // Toggle the caret's color rather than its presence so its 2px slot
        // never reflows the surrounding text as it blinks. §3.4: for the first
        // 400ms after open the caret stays solid (a caret caught mid-blink-off
        // at focus reads as dead input).
        let just_opened = self
            .palette_opened
            .map(|o| o.elapsed().as_millis() < 400)
            .unwrap_or(false);
        let caret_color = if self.blink_on || just_opened {
            theme.text_primary
        } else {
            gpui::hsla(0.0, 0.0, 0.0, 0.0)
        };
        let caret = move || {
            div()
                .w(px(2.0))
                .h(px(16.0))
                .rounded(px(1.0))
                .bg(caret_color)
        };

        let mut row = div()
            .flex()
            .items_center()
            .h(px(48.0))
            .px(px(14.0))
            .text_size(theme.text.palette_input)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .mr(theme.space.md)
                    .child(crate::icons::icon(
                        crate::icons::SEARCH,
                        px(15.0),
                        theme.text_muted,
                    )),
            );

        if input.is_empty() {
            let placeholder = match mode {
                PaletteMode::Navigate => "Enter URL or search...",
                PaletteMode::NewTab => "New tab URL...",
                PaletteMode::Closed => "",
            };
            row = row.child(caret()).child(
                div()
                    .text_color(theme.text_muted)
                    .child(placeholder.to_string()),
            );
        } else if select_all {
            row = row
                .child(
                    div()
                        .rounded(px(2.0))
                        .px(px(1.0))
                        .bg(theme.surface_active)
                        .text_color(theme.text_primary)
                        .child(input.to_string()),
                )
                .child(caret());
        } else {
            let cursor = cursor.min(input.len());
            let (before, after) = input.split_at(cursor);
            row = row
                .child(
                    div()
                        .text_color(theme.text_primary)
                        .child(before.to_string()),
                )
                .child(caret())
                .child(
                    div()
                        .text_color(theme.text_primary)
                        .child(after.to_string()),
                );
        }

        row
    }
}

/// Time-aware greeting for the empty-state Landing. Chrome copy, not user
/// data — no name, no punctuation. Out-of-range (unset = 255) → evening, the
/// widest plausible band.
fn greeting_for_hour(hour: u8) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        22..=23 | 0..=4 => "Late night",
        _ => "Good evening",
    }
}

/// A footer keycap hint chip (review #3 P2-14): the shortcut label on a quiet
/// rounded surface. Used by the boost editor footer.
fn boost_keycap(label: &str, theme: &Theme) -> impl IntoElement {
    div()
        .px(theme.space.sm)
        .py(px(1.0))
        .rounded(theme.radius.xs)
        .bg(theme.surface_hover)
        .child(label.to_string())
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

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped
}

// --- Palette text editing ------------------------------------------------
//
// All operate on `WindowState` byte offsets. `palette_cursor` is always kept
// on a UTF-8 char boundary. `palette_select_all` (set only by cmd+a) means the
// whole input is selected: text input and deletions replace everything, and
// cursor movement collapses the selection to one end.

/// Clamp a possibly-stale cursor to a valid char boundary at/below `len`.
fn clamped_cursor(state: &WindowState) -> usize {
    let mut cursor = state.palette_cursor.min(state.palette_input.len());
    while cursor > 0 && !state.palette_input.is_char_boundary(cursor) {
        cursor -= 1;
    }
    cursor
}

fn palette_insert(state: &mut WindowState, text: &str) {
    if state.palette_select_all {
        state.palette_input.clear();
        state.palette_select_all = false;
        state.palette_cursor = 0;
    }
    let cursor = clamped_cursor(state);
    state.palette_input.insert_str(cursor, text);
    state.palette_cursor = cursor + text.len();
}

fn palette_delete_backward(state: &mut WindowState) {
    if state.palette_select_all {
        state.palette_input.clear();
        state.palette_select_all = false;
        state.palette_cursor = 0;
        return;
    }
    let cursor = clamped_cursor(state);
    if cursor == 0 {
        return;
    }
    let prev = prev_char_boundary(&state.palette_input, cursor);
    state.palette_input.replace_range(prev..cursor, "");
    state.palette_cursor = prev;
}

/// alt+backspace: delete the word (and any whitespace) before the cursor.
fn palette_delete_word(state: &mut WindowState) {
    if state.palette_select_all {
        state.palette_input.clear();
        state.palette_select_all = false;
        state.palette_cursor = 0;
        return;
    }
    let cursor = clamped_cursor(state);
    let start = prev_word_boundary(&state.palette_input, cursor);
    state.palette_input.replace_range(start..cursor, "");
    state.palette_cursor = start;
}

/// cmd+backspace: delete everything from the start up to the cursor (or the
/// whole input when it is selected).
fn palette_delete_to_start(state: &mut WindowState) {
    let cursor = if state.palette_select_all {
        state.palette_input.len()
    } else {
        clamped_cursor(state)
    };
    state.palette_input.replace_range(0..cursor, "");
    state.palette_cursor = 0;
    state.palette_select_all = false;
}

fn palette_move_left(state: &mut WindowState, to_home: bool) {
    let was_selected = state.palette_select_all;
    state.palette_select_all = false;
    if to_home || was_selected {
        state.palette_cursor = 0;
    } else {
        let cursor = clamped_cursor(state);
        state.palette_cursor = prev_char_boundary(&state.palette_input, cursor);
    }
}

fn palette_move_right(state: &mut WindowState, to_end: bool) {
    let len = state.palette_input.len();
    let was_selected = state.palette_select_all;
    state.palette_select_all = false;
    if to_end || was_selected {
        state.palette_cursor = len;
    } else {
        let cursor = clamped_cursor(state);
        state.palette_cursor = next_char_boundary(&state.palette_input, cursor);
    }
}

/// Start byte of the char ending at `index` (which must be a char boundary).
fn prev_char_boundary(text: &str, index: usize) -> usize {
    text[..index]
        .char_indices()
        .next_back()
        .map(|(start, _)| start)
        .unwrap_or(0)
}

/// Start byte of the char after `index` (which must be a char boundary).
fn next_char_boundary(text: &str, index: usize) -> usize {
    text[index..]
        .chars()
        .next()
        .map(|c| index + c.len_utf8())
        .unwrap_or(index)
}

/// Byte offset of the start of the word before `index`: skip trailing
/// whitespace, then skip the run of non-whitespace.
fn prev_word_boundary(text: &str, index: usize) -> usize {
    let mut boundary = index;
    while boundary > 0 {
        let prev = prev_char_boundary(text, boundary);
        if text[prev..boundary].chars().all(char::is_whitespace) {
            boundary = prev;
        } else {
            break;
        }
    }
    while boundary > 0 {
        let prev = prev_char_boundary(text, boundary);
        if text[prev..boundary].chars().any(char::is_whitespace) {
            break;
        }
        boundary = prev;
    }
    boundary
}

/// Filter-chip labels for the Library's kind buckets.
fn kind_filter_label(k: u8) -> &'static str {
    match k {
        1 => "Images",
        2 => "Documents",
        3 => "Archives",
        4 => "Media",
        5 => "Other",
        _ => "Filter",
    }
}

/// Bucket membership for the Library's kind filter. Kind strings come from
/// the host's DownloadKindLabel (mime-derived labels with an uppercased
/// extension fallback), so match generously.
fn kind_matches_filter(kind: &str, filter: u8) -> bool {
    let k = kind.to_ascii_lowercase();
    match filter {
        0 => true,
        1 => k == "image" || ["png", "jpg", "jpeg", "gif", "webp", "heic", "svg"].contains(&k.as_str()),
        2 => k == "pdf" || k == "text" || ["doc", "docx", "pages", "txt", "md", "csv", "xls", "xlsx", "key", "ppt", "pptx"].contains(&k.as_str()),
        3 => k == "zip archive" || k == "disk image" || ["zip", "dmg", "rar", "7z", "gz", "tar", "xz"].contains(&k.as_str()),
        4 => k == "audio" || k == "video" || ["mp3", "mp4", "mov", "mkv", "wav", "flac", "m4a", "webm"].contains(&k.as_str()),
        _ => {
            // Other = none of the above buckets.
            !(kind_matches_filter(kind, 1)
                || kind_matches_filter(kind, 2)
                || kind_matches_filter(kind, 3)
                || kind_matches_filter(kind, 4))
        }
    }
}
