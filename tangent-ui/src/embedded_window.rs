//! A `PlatformWindow` that renders GPUI into an NSView owned by a host
//! application (Chromium), built entirely on gpui's public platform traits and
//! the `gpui_wgpu` renderer — no gpui fork required.
//!
//! The host drives everything through FFI: frame ticks, input events, and
//! resize/scale updates. Modeled on `gpui_web`'s `WebWindow`, which is the
//! reference embedded backend upstream.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Bounds, Capslock, DevicePixels, DispatchEventResult, GpuSpecs, Modifiers,
    Pixels, PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow,
    Point, PromptButton, PromptLevel, RequestFrameOptions, Scene, Size, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowParams, WindowVisibility,
    point, px, size,
};
use gpui_wgpu::{GpuContext, WgpuContext, WgpuRenderer, WgpuSurfaceConfig, wgpu};
use raw_window_handle as rwh;
use raw_window_handle::HasWindowHandle;

use crate::frame_wake::FrameWake;

/// Which of a browser window's two GPUI surfaces an embedded window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The overlay in front of the web contents: every control a person or a
    /// screen reader can reach.
    Chrome,
    /// The frame fill behind the web contents. It paints nothing a screen
    /// reader could use, so it never exposes an accessibility tree.
    Underlay,
}

/// The host-provided NSView, wrapped as a wgpu surface target.
///
/// Send/Sync are required by wgpu's surface-target bounds. The pointer is only
/// dereferenced by wgpu's Metal backend on the main thread, and the host
/// guarantees the view outlives this window.
#[derive(Clone, Debug)]
pub struct NsViewHandle(pub(crate) NonNull<c_void>);

unsafe impl Send for NsViewHandle {}
unsafe impl Sync for NsViewHandle {}

impl rwh::HasWindowHandle for NsViewHandle {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let handle = rwh::AppKitWindowHandle::new(self.0);
        Ok(unsafe { rwh::WindowHandle::borrow_raw(rwh::RawWindowHandle::AppKit(handle)) })
    }
}

impl rwh::HasDisplayHandle for NsViewHandle {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        let handle = rwh::AppKitDisplayHandle::new();
        Ok(unsafe { rwh::DisplayHandle::borrow_raw(rwh::RawDisplayHandle::AppKit(handle)) })
    }
}

thread_local! {
    static FRAME_TICKS: Cell<u64> = const { Cell::new(0) };
    static DRAW_COUNT: Cell<u64> = const { Cell::new(0) };
}

type ResizeCallback = Box<dyn FnMut(Size<Pixels>, f32)>;
type InputCallback = Box<dyn FnMut(PlatformInput) -> DispatchEventResult>;
type ActiveStatusCallback = Box<dyn FnMut(bool)>;
type AppearanceCallback = Box<dyn FnMut()>;

#[derive(Default)]
struct Callbacks {
    request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    input: Option<InputCallback>,
    active_status_change: Option<ActiveStatusCallback>,
    hover_status_change: Option<Box<dyn FnMut(bool)>>,
    resize: Option<ResizeCallback>,
    moved: Option<Box<dyn FnMut()>>,
    should_close: Option<Box<dyn FnMut() -> bool>>,
    close: Option<Box<dyn FnOnce()>>,
    appearance_changed: Option<AppearanceCallback>,
    hit_test_window_control: Option<Box<dyn FnMut() -> Option<WindowControlArea>>>,
    visibility_change: Option<Box<dyn FnMut(WindowVisibility)>>,
}

/// Restores any taken callback during both normal return and panic unwind.
/// The FFI firewall catches the panic outside these dispatch methods; this
/// guard ensures that catch cannot permanently drop a live callback slot.
struct CallbackRestore<'a, Callback> {
    callbacks: &'a RefCell<Callbacks>,
    callback: Option<Callback>,
    slot: fn(&mut Callbacks) -> &mut Option<Callback>,
}

impl<Callback> Drop for CallbackRestore<'_, Callback> {
    fn drop(&mut self) {
        if let Some(callback) = self.callback.take() {
            *(self.slot)(&mut self.callbacks.borrow_mut()) = Some(callback);
        }
    }
}

struct State {
    renderer: WgpuRenderer,
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    appearance: WindowAppearance,
    input_handler: Option<PlatformInputHandler>,
    is_active: bool,
    is_hovered: bool,
    mouse_position: Point<Pixels>,
    modifiers: Modifiers,
    capslock: Capslock,
}

/// Shared core of an embedded window. The FFI layer holds one `Rc` to feed in
/// events and frame ticks; the `TangentEmbeddedWindow` given to GPUI holds the
/// other.
pub struct EmbeddedWindowInner {
    ns_view: NsViewHandle,
    display: Option<Rc<dyn PlatformDisplay>>,
    state: RefCell<State>,
    callbacks: RefCell<Callbacks>,
    pending_physical_size: Cell<Option<Size<DevicePixels>>>,
    /// The renderer can silently skip presentation (surface outdated /
    /// occluded / suboptimal on the first frames); GPUI only redraws when
    /// dirty, so a skipped present would blank the window forever. Force
    /// render+present on subsequent ticks until one sticks.
    present_failed: Cell<bool>,
    /// Another root is shown in this surface's place (the Secant overlay,
    /// P2): GPUI still lays out and paints a frame — its paint probes report
    /// geometry to the host and its render writes the shared theme — but
    /// the scene is not handed to the GPU, and nothing is owed.
    unseen: Cell<bool>,
    /// The host's occlusion fact. While false the host sends no ticks.
    visible: Cell<bool>,
    /// A present is owed but the window is not on screen: held here rather
    /// than in `present_failed`, whose retry would spin at the tick rate
    /// against a surface that cannot present.
    needs_present_on_show: Cell<bool>,
    /// A visibility change GPUI has not heard yet (its app was busy).
    visibility_undelivered: Cell<bool>,
    /// Whether this tick's frame reached the renderer, and so wrote into Core
    /// Animation's transaction.
    drew_this_tick: Cell<bool>,
    wake: Arc<FrameWake>,
    /// Set once this surface's gpui window is dead. gpui's `update_window`
    /// takes the window out of its slot and only puts it back on the normal
    /// return path, so a panic inside ANY update of it (a draw, an input
    /// handler, a host push) permanently kills the gpui window — there is
    /// nothing useful left for this surface to do. Set by [`Self::poison`]
    /// from the draw firewall and from the per-tick liveness probe
    /// (`frame::prepare_window_frame`); `fire_frame` reports it so the host
    /// stops its frame clock.
    poisoned: Cell<bool>,
    surface: Surface,
    /// VoiceOver's view of the chrome: AccessKit dynamically subclasses the
    /// host NSView so its `accessibilityChildren`, hit test and focused
    /// element answer from GPUI's tree. Only the chrome surface has one. It
    /// retains the view, so teardown drops it (`clear_callbacks`) to give the
    /// host its view back.
    a11y: RefCell<Option<accesskit_macos::SubclassingAdapter>>,
}

impl EmbeddedWindowInner {
    /// The host NSView this window draws into (live while the window is).
    pub(crate) fn ns_view(&self) -> NonNull<c_void> {
        self.ns_view.0
    }

    /// Whether the host last reported this window active.
    pub(crate) fn is_active(&self) -> bool {
        self.state.borrow().is_active
    }

    /// Drive one frame: the host calls this on its vsync/timer. GPUI responds
    /// by laying out and calling `PlatformWindow::draw`.
    ///
    /// INVARIANT: never hold the `callbacks`
    /// borrow across the callback invocation. Host-side UI shown from a GPUI
    /// event (e.g. ExtensionPopup) pumps a NESTED run loop, and the frame
    /// timer keeps firing inside it — a borrow held across the callback made
    /// every one of those ticks a `RefCell already borrowed` panic. Take the
    /// callback out, drop the borrow, call, put it back; a contended tick
    /// just skips (one missed frame is invisible).
    /// Returns false once the window is poisoned (a draw panicked and gpui
    /// dropped the window); the host should stop its frame timer.
    pub fn fire_frame(&self) -> bool {
        if self.poisoned.get() {
            return false;
        }
        let _guard = crate::frame::DispatchGuard::enter();
        let taken = match self.callbacks.try_borrow_mut() {
            Ok(mut callbacks) => callbacks.request_frame.take(),
            // Re-entrant tick while another dispatch is live: skip the frame.
            Err(_) => return true,
        };
        let tick = FRAME_TICKS.with(|t| {
            t.set(t.get() + 1);
            t.get()
        });
        // Whatever is requested from here on is demand for a later frame.
        self.wake.take_pending();
        if let Some(mut callback) = taken {
            self.deliver_visibility();
            let retry = self.present_failed.get();
            if retry && tick % 60 == 1 {
                log::debug!("fire_frame #{tick} retrying present");
            }
            // Second firewall inside the FFI guard: a panic that unwinds
            // through gpui's draw leaves the gpui window slot empty (see
            // `poisoned`). Catch here so the blast radius is one window, mark
            // it dead, and keep the callback un-restored — no further frames.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                callback(RequestFrameOptions {
                    require_presentation: retry,
                    force_render: retry,
                    signal_at: None,
                    signal_source: gpui::FrameRequestSource::NativeCallback,
                });
            }));
            match result {
                Ok(()) => {
                    self.callbacks.borrow_mut().request_frame = Some(callback);
                }
                Err(_) => {
                    self.poison(&format!("fire_frame #{tick}: draw panicked"));
                    return false;
                }
            }
        } else if tick % 120 == 1 {
            log::warn!("fire_frame #{tick}: NO request_frame callback registered");
        }
        true
    }

    /// A frame of work in place of a draw, behind `fire_frame`'s firewall:
    /// a panic marks this window dead. Returns false once it is.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn run_unseen_frame(&self, work: impl FnOnce()) -> bool {
        if self.poisoned.get() {
            return false;
        }
        let _guard = crate::frame::DispatchGuard::enter();
        // As `fire_frame`: what is requested from here on is demand for a
        // later frame. Left pending, the wake read as demand on every tick
        // and the clock could never sleep.
        self.wake.take_pending();
        self.deliver_visibility();
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
            self.poison("unseen frame panicked");
            return false;
        }
        true
    }

    /// Dispatch a host-translated input event into GPUI. Returns true when
    /// GPUI handled it (i.e. the default host processing should be skipped).
    pub fn dispatch_input(&self, input: PlatformInput) -> bool {
        match &input {
            PlatformInput::MouseMove(event) => {
                let mut state = self.state.borrow_mut();
                state.mouse_position = event.position;
                state.modifiers = event.modifiers;
            }
            PlatformInput::MouseDown(event) => {
                self.state.borrow_mut().mouse_position = event.position;
            }
            PlatformInput::MouseUp(event) => {
                self.state.borrow_mut().mouse_position = event.position;
            }
            _ => {}
        }

        let _guard = crate::frame::DispatchGuard::enter();
        // Same take-call-putback as `fire_frame`: a click handler can make the
        // host open a popup that nests a run loop; holding this borrow across
        // the callback would poison every frame tick inside that loop. With
        // the borrow released, chrome keeps animating while the popup is up.
        // (A re-entrant input during the nested loop sees `input` taken and
        // falls through to host-default processing — correct for a modal.)
        let taken = match self.callbacks.try_borrow_mut() {
            Ok(mut callbacks) => callbacks.input.take(),
            Err(_) => None,
        };
        if let Some(callback) = taken {
            let mut restore = CallbackRestore {
                callbacks: &self.callbacks,
                callback: Some(callback),
                slot: |callbacks| &mut callbacks.input,
            };
            let result = restore
                .callback
                .as_mut()
                .expect("input callback is held until guard drop")(input);
            !result.propagate
        } else {
            false
        }
    }

    /// Mark this surface dead (see `poisoned`). Idempotent; logs once.
    pub fn poison(&self, reason: &str) {
        if !self.poisoned.replace(true) {
            log::error!("{reason}; gpui window is dead, telling host to stop its frame clock");
        }
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned.get()
    }

    pub fn scale_factor(&self) -> f32 {
        self.state.borrow().scale_factor
    }

    /// True while the renderer still owes a presentation (the last draw did
    /// not present, or nothing has presented yet). The underlay tick uses it
    /// to keep firing a not-otherwise-dirty surface until one sticks — the
    /// same retry `fire_frame` forces, made visible to a caller that skips
    /// clean ticks.
    pub fn present_pending(&self) -> bool {
        self.present_failed.get()
    }

    /// Whether another root is shown in this surface's place: frames are
    /// still drawn (for what they report) but not rendered.
    pub fn set_unseen(&self, unseen: bool) {
        if !self.unseen.replace(unseen) && unseen {
            self.present_failed.set(false);
            log::info!("gpui surface unseen: frames are laid out and painted, not rendered");
        }
    }

    /// This surface's wake, for the host's callback and for host pushes.
    pub(crate) fn frame_wake(&self) -> &Arc<FrameWake> {
        &self.wake
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible.get()
    }

    /// Consumes "this tick reached the renderer".
    pub(crate) fn take_drew_this_tick(&self) -> bool {
        self.drew_this_tick.replace(false)
    }

    /// Host reports whether the window is on screen. An owed present moves
    /// aside while hidden and comes back on show, with a wake to serve it.
    pub fn set_visible(&self, visible: bool) {
        if self.visible.replace(visible) == visible {
            return;
        }
        if visible {
            if self.needs_present_on_show.take() {
                self.present_failed.set(true);
            }
            self.wake.request();
        } else if self.present_failed.replace(false) {
            self.needs_present_on_show.set(true);
        }
        self.visibility_undelivered.set(true);
    }

    /// Tells GPUI about a visibility change. Callers hold no GPUI borrow; if
    /// the callback slot is busy, the next frame delivers it.
    pub(crate) fn deliver_visibility(&self) {
        if !self.visibility_undelivered.get() {
            return;
        }
        let _guard = crate::frame::DispatchGuard::enter();
        let Ok(mut callbacks) = self.callbacks.try_borrow_mut() else {
            return;
        };
        let taken = callbacks.visibility_change.take();
        drop(callbacks);
        self.visibility_undelivered.set(false);
        if let Some(callback) = taken {
            let visibility = self.current_visibility();
            let mut restore = CallbackRestore {
                callbacks: &self.callbacks,
                callback: Some(callback),
                slot: |callbacks| &mut callbacks.visibility_change,
            };
            restore
                .callback
                .as_mut()
                .expect("visibility callback is held until guard drop")(visibility);
        }
    }

    fn current_visibility(&self) -> WindowVisibility {
        if self.visible.get() {
            WindowVisibility::Visible
        } else {
            WindowVisibility::Hidden
        }
    }

    /// Host reports a new logical size and/or scale factor.
    pub fn set_size_and_scale(&self, width: f64, height: f64, scale_factor: f32) {
        let new_size = size(px(width as f32), px(height as f32));
        {
            let mut state = self.state.borrow_mut();
            state.bounds.size = new_size;
            state.scale_factor = scale_factor;
        }
        self.pending_physical_size.set(Some(Size {
            width: DevicePixels((width as f32 * scale_factor) as i32),
            height: DevicePixels((height as f32 * scale_factor) as i32),
        }));

        let _guard = crate::frame::DispatchGuard::enter();
        let taken = self.callbacks.borrow_mut().resize.take();
        if let Some(callback) = taken {
            let mut restore = CallbackRestore {
                callbacks: &self.callbacks,
                callback: Some(callback),
                slot: |callbacks| &mut callbacks.resize,
            };
            restore
                .callback
                .as_mut()
                .expect("resize callback is held until guard drop")(
                new_size, scale_factor
            );
        }
    }

    /// Host reports light/dark appearance changes.
    pub fn set_appearance(&self, dark: bool) {
        self.state.borrow_mut().appearance = if dark {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        };
        let _guard = crate::frame::DispatchGuard::enter();
        let taken = self.callbacks.borrow_mut().appearance_changed.take();
        if let Some(callback) = taken {
            let mut restore = CallbackRestore {
                callbacks: &self.callbacks,
                callback: Some(callback),
                slot: |callbacks| &mut callbacks.appearance_changed,
            };
            restore
                .callback
                .as_mut()
                .expect("appearance callback is held until guard drop")();
        }
    }

    /// Host reports focus/active changes.
    pub fn set_active(&self, active: bool) {
        self.state.borrow_mut().is_active = active;
        // Release the borrow before raising: an assistive client may query
        // the tree back through the adapter.
        let a11y_events = self
            .a11y
            .borrow_mut()
            .as_mut()
            .and_then(|adapter| adapter.update_view_focus_state(active));
        if let Some(events) = a11y_events {
            events.raise();
        }
        let _guard = crate::frame::DispatchGuard::enter();
        let taken = self.callbacks.borrow_mut().active_status_change.take();
        if let Some(callback) = taken {
            let mut restore = CallbackRestore {
                callbacks: &self.callbacks,
                callback: Some(callback),
                slot: |callbacks| &mut callbacks.active_status_change,
            };
            restore
                .callback
                .as_mut()
                .expect("active callback is held until guard drop")(active);
        }
    }

    /// Drop registered callbacks before teardown so no re-entrant calls hit a
    /// half-destroyed window.
    pub fn clear_callbacks(&self) {
        self.wake.set_target(None);
        *self.callbacks.borrow_mut() = Callbacks::default();
        // Restores the view's own class and releases it.
        drop(self.a11y.borrow_mut().take());
    }

    /// Another root's tree serves VoiceOver from now on: give the view its
    /// own class back (AccessKit allows one adapter per view).
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn release_a11y(&self) {
        drop(self.a11y.borrow_mut().take());
    }

    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        if self.surface != Surface::Chrome {
            return;
        }
        // SAFETY: `ns_view` is the live host NSView (the host guarantees it
        // outlives this window), and this runs on the main thread while the
        // window opens, before any assistive client has asked for it.
        let adapter = unsafe {
            accesskit_macos::SubclassingAdapter::new(
                self.ns_view.0.as_ptr(),
                A11yActivation(callbacks.activation),
                A11yAction(callbacks.action),
            )
        };
        *self.a11y.borrow_mut() = Some(adapter);
    }

    fn a11y_tree_update(&self, tree_update: gpui::accesskit::TreeUpdate) {
        let a11y_events = self
            .a11y
            .borrow_mut()
            .as_mut()
            .and_then(|adapter| adapter.update_if_active(|| tree_update));
        if let Some(events) = a11y_events {
            events.raise();
        }
    }
}

/// GPUI's activation callback as AccessKit's handler: it answers with a bare
/// root and asks GPUI for a frame, whose full tree follows.
struct A11yActivation(Box<dyn Fn() -> Option<gpui::accesskit::TreeUpdate> + Send>);

impl gpui::accesskit::ActivationHandler for A11yActivation {
    fn request_initial_tree(&mut self) -> Option<gpui::accesskit::TreeUpdate> {
        (self.0)()
    }
}

/// GPUI's action callback as AccessKit's handler: it queues the request for
/// GPUI's next turn rather than dispatching inside the AppKit call.
struct A11yAction(Box<dyn Fn(gpui::accesskit::ActionRequest) + Send>);

impl gpui::accesskit::ActionHandler for A11yAction {
    fn do_action(&mut self, request: gpui::accesskit::ActionRequest) {
        (self.0)(request);
    }
}

/// The `PlatformWindow` handed to GPUI.
pub struct TangentEmbeddedWindow {
    inner: Rc<EmbeddedWindowInner>,
}

/// Populate the shared GpuContext with a Metal-backed instance. Upstream's
/// `WgpuContext::instance` requests only VULKAN|GL because gpui_wgpu backs
/// the Linux/web platforms there; on macOS that yields zero usable backends,
/// so the first window bootstraps the context itself.
fn ensure_metal_context(gpu_context: &GpuContext, ns_view: &NsViewHandle) -> anyhow::Result<()> {
    if gpu_context.borrow().is_some() {
        return Ok(());
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        flags: wgpu::InstanceFlags::default(),
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: Some(Box::new(ns_view.clone())),
    });
    let window_handle = ns_view
        .window_handle()
        .map_err(|e| anyhow::anyhow!("no window handle: {e}"))?;
    // Safety: the host guarantees the NSView outlives this bootstrap surface,
    // which is dropped at the end of this function.
    let surface = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: None,
            raw_window_handle: window_handle.as_raw(),
        })?
    };
    let context = WgpuContext::new(instance, &surface, None)?;
    *gpu_context.borrow_mut() = Some(context);
    Ok(())
}

impl TangentEmbeddedWindow {
    pub(crate) fn open(
        params: WindowParams,
        gpu_context: &GpuContext,
        ns_view: NonNull<c_void>,
        scale_factor: f32,
        surface: Surface,
        display: Option<Rc<dyn PlatformDisplay>>,
    ) -> anyhow::Result<(Self, Rc<EmbeddedWindowInner>)> {
        let ns_view = NsViewHandle(ns_view);
        ensure_metal_context(gpu_context, &ns_view)?;
        let logical_size = params.bounds.size;
        let physical_size = Size {
            width: DevicePixels((f32::from(logical_size.width) * scale_factor) as i32),
            height: DevicePixels((f32::from(logical_size.height) * scale_factor) as i32),
        };

        let renderer = WgpuRenderer::new(
            gpu_context.clone(),
            &ns_view,
            WgpuSurfaceConfig {
                size: physical_size,
                // Both GPUI surfaces are transparent:
                // the overlay in front of Chrome's compositor paints chrome
                // and lets the pages show through everywhere else; the
                // underlay behind it paints the frame fill and lets the
                // window backdrop show through the fill's own alpha.
                transparent: true,
                preferred_present_mode: None,
            },
            None,
        )?;

        let inner = Rc::new(EmbeddedWindowInner {
            ns_view,
            display,
            state: RefCell::new(State {
                renderer,
                bounds: Bounds {
                    origin: point(px(0.), px(0.)),
                    size: logical_size,
                },
                scale_factor,
                appearance: WindowAppearance::Dark,
                input_handler: None,
                is_active: true,
                is_hovered: false,
                mouse_position: point(px(0.), px(0.)),
                modifiers: Modifiers::default(),
                capslock: Capslock::default(),
            }),
            callbacks: RefCell::new(Callbacks::default()),
            pending_physical_size: Cell::new(None),
            // Force the very first tick to render+present.
            present_failed: Cell::new(true),
            unseen: Cell::new(false),
            visible: Cell::new(true),
            needs_present_on_show: Cell::new(false),
            visibility_undelivered: Cell::new(false),
            drew_this_tick: Cell::new(false),
            wake: FrameWake::register(),
            poisoned: Cell::new(false),
            surface,
            a11y: RefCell::new(None),
        });

        Ok((
            Self {
                inner: inner.clone(),
            },
            inner,
        ))
    }
}

impl rwh::HasWindowHandle for TangentEmbeddedWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        self.inner.ns_view.window_handle()
    }
}

impl rwh::HasDisplayHandle for TangentEmbeddedWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        self.inner.ns_view.display_handle()
    }
}

impl PlatformWindow for TangentEmbeddedWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.inner.state.borrow().bounds
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.inner.state.borrow().bounds.size
    }

    fn resize(&mut self, size: Size<Pixels>) {
        // The host owns the view's frame; programmatic resize requests from
        // GPUI are not meaningful in embedded mode.
        let scale_factor = self.inner.state.borrow().scale_factor;
        self.inner
            .set_size_and_scale(size.width.into(), size.height.into(), scale_factor);
    }

    fn scale_factor(&self) -> f32 {
        self.inner.state.borrow().scale_factor
    }

    fn appearance(&self) -> WindowAppearance {
        self.inner.state.borrow().appearance
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.display.clone()
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.state.borrow().mouse_position
    }

    fn modifiers(&self) -> Modifiers {
        self.inner.state.borrow().modifiers
    }

    fn capslock(&self) -> Capslock {
        self.inner.state.borrow().capslock
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.inner.state.borrow_mut().input_handler = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.state.borrow_mut().input_handler.take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        // Chromium owns dialogs.
        None
    }

    fn activate(&self) {
        self.inner.set_active(true);
    }

    fn is_active(&self) -> bool {
        self.inner.state.borrow().is_active
    }

    fn visibility(&self) -> WindowVisibility {
        self.inner.current_visibility()
    }

    fn is_hovered(&self) -> bool {
        self.inner.state.borrow().is_hovered
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Transparent
    }

    fn set_title(&mut self, _title: &str) {
        // Chromium owns the native window title.
    }

    fn set_background_appearance(&self, _background: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {}

    fn is_fullscreen(&self) -> bool {
        false
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        let wake = self.inner.wake.clone();
        Some(Rc::new(move || wake.request()))
    }

    fn schedule_frame(&self) {
        // Under an unseen GPUI surface (Secant owns the frame), GPUI's draw
        // never runs to clear its invalidator's dirty flag, so every
        // `App::flush_effects` calls `schedule_frame()`. Waking here would
        // keep the host frame clock pinned in `kActive` forever; host pushes,
        // Secant input, and unseen clocks wake `self.inner.wake` directly.
        if !self.inner.unseen.get() {
            self.inner.wake.request();
        }
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.callbacks.borrow_mut().request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.inner.callbacks.borrow_mut().input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.callbacks.borrow_mut().active_status_change = Some(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.inner.callbacks.borrow_mut().visibility_change = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.callbacks.borrow_mut().hover_status_change = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.inner.callbacks.borrow_mut().resize = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.callbacks.borrow_mut().moved = Some(callback);
    }

    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {
        // `display` is fixed when the window opens; it never changes.
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.callbacks.borrow_mut().should_close = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner.callbacks.borrow_mut().close = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.inner.callbacks.borrow_mut().hit_test_window_control = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.callbacks.borrow_mut().appearance_changed = Some(callback);
    }

    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        self.inner.a11y_init(callbacks);
    }

    fn a11y_tree_update(&self, tree_update: gpui::accesskit::TreeUpdate) {
        self.inner.a11y_tree_update(tree_update);
    }

    fn a11y_update_window_bounds(&self) {
        // AppKit asks the view for its frame; nothing to push.
    }

    fn draw(&self, scene: &Scene) {
        let draws = DRAW_COUNT.with(|d| {
            d.set(d.get() + 1);
            d.get()
        });
        if draws <= 3 {
            let state = self.inner.state.borrow();
            log::info!(
                "draw #{draws}: bounds={:?} scale={} pending_resize={}",
                state.bounds,
                state.scale_factor,
                self.inner.pending_physical_size.get().is_some()
            );
        }
        if let Some(physical_size) = self.inner.pending_physical_size.take() {
            self.inner
                .state
                .borrow_mut()
                .renderer
                .update_drawable_size(physical_size);
        }
        if self.inner.unseen.get() {
            return;
        }
        let presented = self.inner.state.borrow_mut().renderer.draw(scene);
        let was_failed = self.inner.present_failed.replace(!presented);
        self.inner.drew_this_tick.set(true);
        if !presented && !self.inner.visible.get() {
            self.inner.present_failed.set(false);
            self.inner.needs_present_on_show.set(true);
        }
        // Present failures are normal while the window is occluded; log only
        // streak edges.
        if draws <= 3 || presented == was_failed {
            log::info!("draw #{draws}: renderer.draw presented={presented}");
        }
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.state.borrow().renderer.sprite_atlas().clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        self.inner
            .state
            .borrow()
            .renderer
            .supports_dual_source_blending()
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.inner.state.borrow().renderer.gpu_specs()
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_callback_is_restored_during_panic_unwind() {
        let callbacks = RefCell::new(Callbacks::default());
        callbacks.borrow_mut().input = Some(Box::new(|_| panic!("callback should not be invoked")));
        let taken = callbacks.borrow_mut().input.take();

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _restore = CallbackRestore {
                callbacks: &callbacks,
                callback: taken,
                slot: |callbacks| &mut callbacks.input,
            };
            panic!("synthetic input callback panic");
        }));

        assert!(panicked.is_err());
        assert!(callbacks.borrow().input.is_some());
    }

    #[test]
    fn host_state_callbacks_are_restored_during_panic_unwind() {
        let callbacks = RefCell::new(Callbacks::default());
        callbacks.borrow_mut().resize =
            Some(Box::new(|_, _| panic!("synthetic resize callback panic")));
        let resize = callbacks.borrow_mut().resize.take().unwrap();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut restore = CallbackRestore {
                callbacks: &callbacks,
                callback: Some(resize),
                slot: |callbacks| &mut callbacks.resize,
            };
            restore.callback.as_mut().unwrap()(size(px(10.0), px(20.0)), 2.0);
        }));
        assert!(panicked.is_err());
        assert!(callbacks.borrow().resize.is_some());

        callbacks.borrow_mut().appearance_changed =
            Some(Box::new(|| panic!("synthetic appearance callback panic")));
        let appearance = callbacks.borrow_mut().appearance_changed.take().unwrap();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut restore = CallbackRestore {
                callbacks: &callbacks,
                callback: Some(appearance),
                slot: |callbacks| &mut callbacks.appearance_changed,
            };
            restore.callback.as_mut().unwrap()();
        }));
        assert!(panicked.is_err());
        assert!(callbacks.borrow().appearance_changed.is_some());

        callbacks.borrow_mut().active_status_change =
            Some(Box::new(|_| panic!("synthetic active callback panic")));
        let active = callbacks.borrow_mut().active_status_change.take().unwrap();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut restore = CallbackRestore {
                callbacks: &callbacks,
                callback: Some(active),
                slot: |callbacks| &mut callbacks.active_status_change,
            };
            restore.callback.as_mut().unwrap()(true);
        }));
        assert!(panicked.is_err());
        assert!(callbacks.borrow().active_status_change.is_some());
    }
}

/// Frame-cadence instrumentation, on only with `TANGENT_FRAME_STATS=1` in
/// the environment (read once). The host drives one frame per vsync
/// through `frame::fire_window_frame`,
/// which observes the HOST tick here before firing the overlay (the
/// underlay's own `fire_frame` in the same host tick is not a tick). Two
/// outputs, both at `info`:
/// every gap longer than 1.75 refresh intervals is a dropped frame and is
/// logged as it happens (tick number, gap, the interval it was measured
/// against), and every 600 ticks a summary: ticks, dropped, p50/p99 gap.
/// The refresh interval is the previous batch's median gap (8ms until the
/// first batch), so the same build reads a 60Hz and a 120Hz panel correctly
/// and a coalesced backlog tick never poisons it.
pub(crate) mod frame_stats {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    struct Stats {
        enabled: bool,
        ticks: u64,
        last: Option<Instant>,
        interval: Duration,
        gaps_ms: Vec<f32>,
        dropped: u32,
    }

    thread_local! {
        static STATS: RefCell<Stats> = RefCell::new(Stats {
            enabled: std::env::var_os("TANGENT_FRAME_STATS").is_some(),
            ticks: 0,
            last: None,
            interval: Duration::from_millis(8),
            gaps_ms: Vec::new(),
            dropped: 0,
        });
    }

    /// Whether `TANGENT_FRAME_STATS` is set (per-frame receipts elsewhere
    /// gate on it too, so they cost nothing in a normal run).
    pub(crate) fn enabled() -> bool {
        STATS.with(|stats| stats.borrow().enabled)
    }

    /// One HOST frame tick (overlay + underlay together).
    pub(crate) fn observe_host_tick() {
        STATS.with(|stats| {
            let mut s = stats.borrow_mut();
            if !s.enabled {
                return;
            }
            s.ticks += 1;
            let tick = s.ticks;
            let now = Instant::now();
            let Some(last) = s.last.replace(now) else {
                return;
            };
            let gap = now - last;
            // A gap well beyond any refresh interval is an idle stretch (no
            // dirty state, GPUI skipped) — ignore so the summary reflects
            // animation, not idle.
            if gap > Duration::from_millis(250) {
                return;
            }
            let gap_ms = gap.as_secs_f32() * 1000.0;
            s.gaps_ms.push(gap_ms);
            let interval_ms = s.interval.as_secs_f32() * 1000.0;
            if gap_ms > 1.75 * interval_ms {
                s.dropped += 1;
                log::info!(
                    "frame-stats: dropped at tick {tick}: gap {gap_ms:.1}ms \
                     (interval {interval_ms:.1}ms)"
                );
            }
            if s.gaps_ms.len() >= 600 {
                let mut sorted = std::mem::take(&mut s.gaps_ms);
                sorted.sort_by(|a, b| a.total_cmp(b));
                let p = |q: f32| sorted[((sorted.len() - 1) as f32 * q) as usize];
                s.interval = Duration::from_secs_f32((p(0.5) / 1000.0).max(0.004));
                log::info!(
                    "frame-stats: {} ticks, {} dropped, gap p50 {:.1}ms p99 {:.1}ms \
                     (interval {interval_ms:.1}ms)",
                    sorted.len(),
                    s.dropped,
                    p(0.5),
                    p(0.99)
                );
                s.dropped = 0;
            }
        });
    }
}
