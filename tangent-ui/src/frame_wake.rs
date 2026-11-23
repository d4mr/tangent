//! Wakes a host frame clock that went to sleep because nothing needed a frame.
//!
//! The host stops ticking an idle window, so every source of frame demand has
//! to say so: a surface's own redraw, a host push, queued host work, and the
//! agent endpoint's core thread. One [`FrameWake`] per embedded surface
//! coalesces those into at most one host callback until the next tick consumes
//! it.
//!
//! The host callback may run on any thread and must only post to its UI
//! thread. Clearing the target takes the same lock a delivery holds, so once
//! `set_target(None)` returns no callback is running and the host may free its
//! context.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

/// `TangentFrameWakeCallback`.
pub type FrameWakeCallback = unsafe extern "C" fn(*mut c_void);

struct Target {
    callback: FrameWakeCallback,
    context: *mut c_void,
}

// SAFETY: the context is opaque here and only handed back to the host's
// callback, which the FFI contract requires to be callable from any thread.
unsafe impl Send for Target {}

pub struct FrameWake {
    pending: AtomicBool,
    target: Mutex<Option<Target>>,
}

static LIVE: Mutex<Vec<Weak<FrameWake>>> = Mutex::new(Vec::new());

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic elsewhere must not silence every later wake.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FrameWake {
    /// A new wake, reachable from [`wake_all`] for as long as it lives. It
    /// starts pending: a new surface owes its first frame.
    pub fn register() -> Arc<Self> {
        let wake = Arc::new(Self {
            pending: AtomicBool::new(true),
            target: Mutex::new(None),
        });
        let mut live = locked(&LIVE);
        live.retain(|entry| entry.strong_count() > 0);
        live.push(Arc::downgrade(&wake));
        wake
    }

    /// Records demand, and tells the host unless it was already told.
    pub fn request(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            self.deliver();
        }
    }

    /// Installs or (with `None`) clears the host's callback. Demand recorded
    /// before a target existed is delivered now, so it cannot be lost.
    pub fn set_target(&self, target: Option<(FrameWakeCallback, *mut c_void)>) {
        let installed = target.is_some();
        *locked(&self.target) = target.map(|(callback, context)| Target { callback, context });
        if installed && self.pending.load(Ordering::Acquire) {
            self.deliver();
        }
    }

    /// Points this wake at `other`'s host target, for a surface attached after
    /// the host installed its callback.
    pub fn share_target_of(&self, other: &FrameWake) {
        let target = locked(&other.target)
            .as_ref()
            .map(|target| (target.callback, target.context));
        if target.is_some() {
            self.set_target(target);
        }
    }

    /// Consumes the demand a frame is about to serve. Anything requested
    /// after this is demand for a later frame.
    pub fn take_pending(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }

    pub fn is_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    fn deliver(&self) {
        if let Some(target) = locked(&self.target).as_ref() {
            // SAFETY: the host keeps `context` valid until it clears the
            // target, which waits on this lock.
            unsafe { (target.callback)(target.context) };
        }
    }
}

/// Wakes every surface, from any thread. For demand that belongs to no one
/// window: queued host work and agent state.
pub fn wake_all() {
    let wakes: Vec<Arc<FrameWake>> = {
        let mut live = locked(&LIVE);
        live.retain(|entry| entry.strong_count() > 0);
        live.iter().filter_map(Weak::upgrade).collect()
    };
    for wake in wakes {
        wake.request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    unsafe extern "C" fn count(context: *mut c_void) {
        // SAFETY: every test passes a live `AtomicUsize`.
        unsafe { &*(context as *const AtomicUsize) }.fetch_add(1, Ordering::SeqCst);
    }

    fn target(calls: &AtomicUsize) -> Option<(FrameWakeCallback, *mut c_void)> {
        Some((count as FrameWakeCallback, calls as *const _ as *mut c_void))
    }

    #[test]
    fn requests_coalesce_until_a_tick_consumes_them() {
        let calls = AtomicUsize::new(0);
        let wake = FrameWake::register();
        wake.take_pending();
        wake.set_target(target(&calls));
        wake.request();
        wake.request();
        wake.request();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(wake.take_pending());
        assert!(!wake.is_pending());
        wake.request();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        wake.set_target(None);
    }

    #[test]
    fn demand_before_the_host_installed_a_target_is_not_lost() {
        let calls = AtomicUsize::new(0);
        let wake = FrameWake::register();
        wake.request();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        wake.set_target(target(&calls));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        wake.set_target(None);
    }

    #[test]
    fn a_cleared_target_is_never_called() {
        let calls = AtomicUsize::new(0);
        let wake = FrameWake::register();
        wake.take_pending();
        wake.set_target(target(&calls));
        wake.set_target(None);
        wake.request();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(wake.is_pending());
    }

    #[test]
    fn a_background_thread_wakes_exactly_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let wake = FrameWake::register();
        wake.take_pending();
        wake.set_target(target(&calls));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| wake.request());
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        wake.set_target(None);
    }

    #[test]
    fn a_surface_attached_later_reaches_the_same_host_target() {
        let calls = AtomicUsize::new(0);
        let overlay = FrameWake::register();
        overlay.take_pending();
        overlay.set_target(target(&calls));
        let underlay = FrameWake::register();
        underlay.share_target_of(&overlay);
        // Its first frame was owed, so sharing the target delivers it.
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        underlay.take_pending();
        underlay.request();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        underlay.set_target(None);
        overlay.set_target(None);
    }

    #[test]
    fn wake_all_reaches_live_surfaces_and_forgets_dropped_ones() {
        let calls = AtomicUsize::new(0);
        let wake = FrameWake::register();
        wake.take_pending();
        wake.set_target(target(&calls));
        drop(FrameWake::register());
        wake_all();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        wake.set_target(None);
    }
}
