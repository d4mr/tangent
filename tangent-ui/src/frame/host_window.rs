//! What the host tells Tangent about one window, held for every clone of its
//! [`WindowEntry`](super::WindowEntry): its view, its clock's wake, whether it
//! is on screen and key, its scale, and whether a panic ended it.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use crate::frame_wake::FrameWake;

pub(crate) struct HostWindow {
    /// The host's chrome NSView, live for as long as the window is.
    ns_view: NonNull<c_void>,
    wake: Arc<FrameWake>,
    /// The host's occlusion fact. While false the host sends no ticks.
    visible: Cell<bool>,
    active: Cell<bool>,
    scale_factor: Cell<f32>,
    /// Set once a panic unwound through this window's frame. Its state may be
    /// half-written, so it takes no more frames, input or host pushes, and
    /// the host stops its clock. Every other window carries on.
    poisoned: Cell<bool>,
}

impl HostWindow {
    pub(super) fn new(ns_view: NonNull<c_void>, scale_factor: f32) -> Self {
        Self {
            ns_view,
            wake: FrameWake::register(),
            visible: Cell::new(true),
            active: Cell::new(true),
            scale_factor: Cell::new(scale_factor),
            poisoned: Cell::new(false),
        }
    }

    /// The host NSView the chrome draws into (live while the window is).
    pub(crate) fn ns_view(&self) -> NonNull<c_void> {
        self.ns_view
    }

    /// Whether the host last reported this window active.
    pub(crate) fn is_active(&self) -> bool {
        self.active.get()
    }

    pub(crate) fn set_active(&self, active: bool) {
        self.active.set(active);
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible.get()
    }

    /// Host reports whether the window is on screen. Coming back owes a
    /// frame, which the wake asks for.
    pub(super) fn set_visible(&self, visible: bool) {
        if !self.visible.replace(visible) && visible {
            self.wake.request();
        }
    }

    pub(crate) fn scale_factor(&self) -> f32 {
        self.scale_factor.get()
    }

    pub(super) fn set_scale_factor(&self, scale_factor: f32) {
        self.scale_factor.set(scale_factor);
    }

    /// This window's wake, for the host's callback and for host pushes.
    pub(crate) fn frame_wake(&self) -> &Arc<FrameWake> {
        &self.wake
    }

    /// Mark this window dead. Idempotent; logs once.
    pub(super) fn poison(&self, reason: &str) {
        if !self.poisoned.replace(true) {
            log::error!("{reason}; this window is dead, telling the host to stop its frame clock");
        }
    }

    pub(super) fn is_poisoned(&self) -> bool {
        self.poisoned.get()
    }
}
