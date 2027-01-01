use super::*;

thread_local! {
    /// Nonzero while a dispatch (frame tick, input, resize, frame update) is
    /// on the stack: a window's frame may be borrowed. Re-entering it from an
    /// event callback (input -> host event -> host calls FFI) would
    /// double-borrow, so work needing a frame while dispatching is queued and
    /// drained when the outermost dispatch unwinds.
    static DISPATCH_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Which outermost dispatch is on the stack: bumped on every 0 -> 1 entry.
    /// Events carry it, so a panicked dispatch discards exactly its own.
    static DISPATCH_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Set by the panic hook when a panic starts inside a dispatch, whether or
    /// not something inside the dispatch later catches it (the frame tick's
    /// draw firewall does). Consumed when the outermost dispatch exits.
    static DISPATCH_PANICKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// FIFO: deferred work and deferred host events share this queue so their
    /// relative order is exactly the order they were produced in.
    static DEFERRED_HOST_WORK: RefCell<std::collections::VecDeque<Deferred>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}

/// One queued item: an update of a window's frame, or a call into the host.
/// Neither may run while a dispatch is on the stack (see [`frames_are_free`]);
/// both kinds share one FIFO so they run in exactly the order they were
/// produced.
enum Deferred {
    /// A fact or receipt the frame must still observe (a space-selection
    /// outcome, a profile-creation result). It survives a panic and runs at
    /// the next clean dispatch exit — never during unwind, where a second
    /// panic aborts the process.
    Frame(FrameUpdate),
    /// Rust->host call, tagged with the outermost dispatch that produced it.
    Host { epoch: u64, call: HostCall },
}

/// Host->frame work for one window. The window is held weakly: one destroyed
/// meanwhile simply has nothing left to update.
struct FrameUpdate {
    frame: Weak<RefCell<BrowserFrame>>,
    window: Weak<HostWindow>,
    work: Box<dyn FnOnce(&mut BrowserFrame)>,
}

impl FrameUpdate {
    fn new<R>(
        frame: &Rc<RefCell<BrowserFrame>>,
        window: &Rc<HostWindow>,
        work: impl FnOnce(&mut BrowserFrame) -> R + 'static,
    ) -> Self {
        Self {
            frame: Rc::downgrade(frame),
            window: Rc::downgrade(window),
            work: Box::new(move |frame| {
                work(frame);
            }),
        }
    }

    /// Run the update and ask for the frame that shows it; hands it back when
    /// the frame is busy so it can stay queued. A panic poisons this window.
    fn run(self) -> Result<(), Self> {
        let (Some(frame), Some(window)) = (self.frame.upgrade(), self.window.upgrade()) else {
            return Ok(());
        };
        if window.is_poisoned() {
            return Ok(());
        }
        // Held across the update so a host push re-entered from inside it
        // defers. The frame's borrow is released before this guard drains.
        let _guard = DispatchGuard::enter();
        let Ok(mut borrowed) = frame.try_borrow_mut() else {
            return Err(self);
        };
        let _poison = PoisonOnUnwind(&window);
        (self.work)(&mut borrowed);
        window.frame_wake().request();
        Ok(())
    }
}

/// Marks a window dead if a panic unwinds through the scope holding this:
/// what its frame was in the middle of writing cannot be trusted again.
struct PoisonOnUnwind<'a>(&'a HostWindow);

impl Drop for PoisonOnUnwind<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.poison("a frame update panicked");
        }
    }
}

/// Every Rust->host callback, as data. The window is resolved at delivery,
/// never captured: a window destroyed meanwhile has no callbacks and the call
/// is dropped instead of reaching a freed `user_data`.
pub(crate) enum HostCall {
    Translation(super::translation::Effect),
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
        matches!(
            self,
            HostCall::ViewportGeometry { .. }
                | HostCall::Translation(
                    super::translation::Effect::Reply(..)
                        | super::translation::Effect::Job(_, _, _, None)
                )
        )
    }

    fn deliver(self) {
        match self {
            HostCall::Translation(effect) => effect.deliver(),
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

pub(super) fn has_pending_work() -> bool {
    DEFERRED_HOST_WORK.with(|queue| !queue.borrow().is_empty())
}

/// True when no dispatch is on the stack, so no window's frame is borrowed.
/// Host callbacks and frame updates run only then; otherwise they
/// queue.
fn frames_are_free() -> bool {
    DISPATCH_DEPTH.with(|depth| depth.get()) == 0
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

/// Run queued items in order while no dispatch is live. Items may queue more
/// (each frame update runs under its own guard), so loop. Stops at the first
/// item that cannot run yet, leaving it and everything after it for the next
/// dispatch exit: the host frame tick is one every vsync.
fn drain_deferred() {
    loop {
        if !frames_are_free() {
            return;
        }
        let Some(item) = DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().pop_front()) else {
            return;
        };
        match item {
            Deferred::Frame(update) => {
                if let Err(update) = update.run() {
                    DEFERRED_HOST_WORK
                        .with(|queue| queue.borrow_mut().push_front(Deferred::Frame(update)));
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
            Deferred::Frame(_) => true,
        });
        before - queue.len()
    });
    if discarded > 0 {
        log::error!(
            "dispatch panicked: discarded {discarded} undelivered host call(s) it produced"
        );
    }
}

/// Update this window's frame now when no dispatch is live, else queue the
/// update for the next dispatch exit. Every host->frame push goes through
/// here, and the window is woken to show what it changed.
pub(crate) fn update_frame_later<R>(
    entry: &WindowEntry,
    work: impl FnOnce(&mut BrowserFrame) -> R + 'static,
) {
    queue_frame_update(FrameUpdate::new(&entry.frame, &entry.window, work));
}

fn queue_frame_update(update: FrameUpdate) {
    let update = if frames_are_free() && DEFERRED_HOST_WORK.with(|queue| queue.borrow().is_empty())
    {
        match update.run() {
            Ok(()) => return,
            Err(update) => update,
        }
    } else {
        update
    };
    DEFERRED_HOST_WORK.with(|queue| queue.borrow_mut().push_back(Deferred::Frame(update)));
    // The queue drains at a dispatch exit; a sleeping clock has none.
    crate::frame_wake::wake_all();
}

/// The one gateway for every Rust->host callback: delivered now when
/// no dispatch is live and nothing is queued ahead of it, else queued (FIFO
/// with frame updates) until a dispatch exits.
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
    if frames_are_free() && DEFERRED_HOST_WORK.with(|queue| queue.borrow().is_empty()) {
        call.deliver();
    } else {
        let epoch = DISPATCH_EPOCH.with(|epoch| epoch.get());
        DEFERRED_HOST_WORK
            .with(|queue| queue.borrow_mut().push_back(Deferred::Host { epoch, call }));
        // The queue drains at a dispatch exit; a sleeping clock has none.
        crate::frame_wake::wake_all();
    }
}

#[cfg(test)]
mod deferred_queue_tests {
    //! The host-call gateway under panics, window teardown and dispatches.
    //! Calls go through the production entry points (`HostBridge::send_event`,
    //! `WindowState::report_*`) to recording host callbacks.
    use super::{
        DEFERRED_HOST_WORK, DispatchGuard, FrameUpdate, HostBridge, HostWindow, note_panic,
        queue_frame_update, test_frame,
    };
    use crate::state::WindowState;
    use std::cell::{Cell, RefCell};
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
            // The host reacts to this event by driving the chrome again: a second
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
        let (x, y, width, height) = (
            layout.island_x,
            layout.island_y,
            layout.island_w,
            layout.island_h,
        );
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

    fn frame_and_host() -> (Rc<RefCell<super::BrowserFrame>>, Rc<HostWindow>) {
        let (frame, _) = test_frame::mount(|_| {});
        // Never dereferenced: no test here reaches AppKit.
        (
            Rc::new(RefCell::new(frame)),
            Rc::new(HostWindow::new(std::ptr::NonNull::dangling(), 1.0)),
        )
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
        let (frame, host) = frame_and_host();
        let ran = Rc::new(Cell::new(false));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = DispatchGuard::enter();
            send(&state, "unpin");
            let ran = ran.clone();
            queue_frame_update(FrameUpdate::new(&frame, &host, move |_| ran.set(true)));
            panic!("synthetic panic mid-gesture");
        }));
        assert!(caught.is_err());
        // Half the gesture never reached the host, and nothing ran during the
        // unwind: the host fact is still queued.
        assert_eq!(delivered(), Vec::<String>::new());
        assert_eq!(queued(), 1);
        assert!(!ran.get());
        // It runs at the next clean dispatch exit; the event stays discarded.
        drop(DispatchGuard::enter());
        assert_eq!(queued(), 0);
        assert!(ran.get());
        assert_eq!(delivered(), Vec::<String>::new());
    }

    /// A panic in one window's update ends that window, cleanly: its frame
    /// is not left borrowed, its later updates do not run on half-written
    /// state, and another window's update still does.
    #[test]
    fn a_panicking_frame_update_poisons_only_its_own_window() {
        let (frame, host) = frame_and_host();
        let (other_frame, other_host) = frame_and_host();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            queue_frame_update(FrameUpdate::new(&frame, &host, |_| {
                panic!("synthetic update panic")
            }));
        }));
        assert!(caught.is_err());
        assert!(host.is_poisoned());
        assert!(
            frame.try_borrow_mut().is_ok(),
            "the unwind released the frame"
        );
        assert_eq!(
            super::FrameGate::read(host.is_poisoned(), frame.try_borrow_mut().is_err()),
            super::FrameGate::Dead
        );

        let ran = Rc::new(Cell::new(false));
        let late = ran.clone();
        queue_frame_update(FrameUpdate::new(&frame, &host, move |_| late.set(true)));
        assert!(!ran.get(), "a dead window takes no more updates");

        let late = ran.clone();
        queue_frame_update(FrameUpdate::new(&other_frame, &other_host, move |_| {
            late.set(true)
        }));
        assert!(ran.get());
        assert!(!other_host.is_poisoned());
    }

    /// A push from the host while a dispatch holds the frame waits for the
    /// dispatch's exit instead of double-borrowing it.
    #[test]
    fn a_frame_update_during_a_dispatch_waits_for_its_exit() {
        let (frame, host) = frame_and_host();
        let ran = Rc::new(Cell::new(false));
        {
            let _guard = DispatchGuard::enter();
            let _held = frame.borrow_mut();
            let late = ran.clone();
            queue_frame_update(FrameUpdate::new(&frame, &host, move |_| late.set(true)));
            assert!(!ran.get());
        }
        assert!(ran.get());
        assert_eq!(queued(), 0);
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
            // Nothing reaches the host while a dispatch is live.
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
