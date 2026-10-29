//! A gpui `Platform` for running GPUI inside a host application (Chromium)
//! that owns the NSApp run loop.
//!
//! Delegates OS services (text system, executors, displays, clipboard,
//! keyboard) to the stock `MacPlatform`, and overrides only what embedding
//! changes: `run` returns immediately, app-lifecycle actions are no-ops the
//! host owns, and `open_window` renders into a host-provided NSView instead of
//! creating an NSWindow.

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui::{
    Action, ActivityGuard, AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle,
    ForegroundExecutor, Keymap, Menu, MenuItem, PathPromptOptions, Platform, PlatformDisplay,
    PlatformInfo, PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTextSystem,
    PlatformWindow, Result, Task, ThermalState, WindowAppearance, WindowParams,
};
use gpui_macos::MacPlatform;
use gpui_wgpu::GpuContext;

use crate::embedded_window::{EmbeddedWindowInner, Surface, TangentEmbeddedWindow};

pub struct TangentPlatform {
    mac: Rc<MacPlatform>,
    gpu_context: GpuContext,
    /// Handoff slot: the FFI layer stores the host NSView (+ scale factor)
    /// here immediately before calling `open_window`, since gpui's
    /// `WindowParams` has no channel for host-provided views.
    next_parent_view: Cell<Option<(NonNull<c_void>, f32, Surface)>>,
    /// The inner handle of the most recently opened window, for the FFI layer
    /// to pick up and drive.
    last_window: RefCell<Option<Rc<EmbeddedWindowInner>>>,
}

impl TangentPlatform {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            mac: Rc::new(MacPlatform::new(false)),
            gpu_context: GpuContext::default(),
            next_parent_view: Cell::new(None),
            last_window: RefCell::new(None),
        })
    }

    pub fn set_next_parent_view(&self, view: NonNull<c_void>, scale_factor: f32, surface: Surface) {
        self.next_parent_view
            .set(Some((view, scale_factor, surface)));
    }

    pub fn take_last_window(&self) -> Option<Rc<EmbeddedWindowInner>> {
        self.last_window.borrow_mut().take()
    }
}

impl Platform for TangentPlatform {
    fn platform_info(&self) -> PlatformInfo {
        self.mac.platform_info()
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.mac.background_executor()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.mac.foreground_executor()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.mac.text_system()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        // The host owns the run loop and NSApp; never block or install an app
        // delegate here.
        on_finish_launching();
    }

    fn quit(&self) {
        log::warn!("TangentPlatform::quit ignored; the host application owns process lifetime");
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<OsString>) {
        log::warn!("TangentPlatform::restart ignored; the host application owns process lifetime");
    }

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.mac.displays()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.mac.primary_display()
    }

    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_displays_changed(callback)
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        params: WindowParams,
    ) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let (ns_view, scale_factor, surface) = self.next_parent_view.take().ok_or_else(|| {
            anyhow::anyhow!(
                "TangentPlatform::open_window called without a pending parent NSView; \
                 set one via set_next_parent_view first"
            )
        })?;

        let (window, inner) = TangentEmbeddedWindow::open(
            handle,
            params,
            &self.gpu_context,
            ns_view,
            scale_factor,
            surface,
            self.mac.primary_display(),
        )?;
        *self.last_window.borrow_mut() = Some(inner);
        Ok(Box::new(window))
    }

    fn window_appearance(&self) -> WindowAppearance {
        self.mac.window_appearance()
    }

    fn open_url(&self, url: &str) {
        self.mac.open_url(url)
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.mac.on_open_urls(callback)
    }

    fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
        self.mac.register_url_scheme(url)
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        self.mac.prompt_for_paths(options)
    }

    fn prompt_for_new_path(
        &self,
        directory: &Path,
        suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        self.mac.prompt_for_new_path(directory, suggested_name)
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.mac.can_select_mixed_files_and_dirs()
    }

    fn reveal_path(&self, path: &Path) {
        self.mac.reveal_path(path)
    }

    fn open_with_system(&self, path: &Path) {
        self.mac.open_with_system(path)
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.mac.on_quit(callback)
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_reopen(callback)
    }

    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_system_sleep(callback)
    }

    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_system_wake(callback)
    }

    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.mac.prevent_idle_sleep(reason)
    }

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {
        // Chromium owns the menu bar.
    }

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {
        // Chromium owns the dock menu.
    }

    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.mac.on_app_menu_action(callback)
    }

    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_will_open_app_menu(callback)
    }

    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.mac.on_validate_app_menu_command(callback)
    }

    fn thermal_state(&self) -> ThermalState {
        self.mac.thermal_state()
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_thermal_state_change(callback)
    }

    fn app_path(&self) -> Result<PathBuf> {
        self.mac.app_path()
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.mac.path_for_auxiliary_executable(name)
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        self.mac.set_cursor_style(style)
    }

    fn hide_cursor_until_mouse_moves(&self) {
        self.mac.hide_cursor_until_mouse_moves()
    }

    fn is_cursor_visible(&self) -> bool {
        self.mac.is_cursor_visible()
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        self.mac.should_auto_hide_scrollbars()
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.mac.read_from_clipboard()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.mac.write_to_clipboard(item)
    }

    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        self.mac.read_from_find_pasteboard()
    }

    fn write_to_find_pasteboard(&self, item: ClipboardItem) {
        self.mac.write_to_find_pasteboard(item)
    }

    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.mac.write_credentials(url, username, password)
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.mac.read_credentials(url)
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.mac.delete_credentials(url)
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.mac.keyboard_layout()
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.mac.keyboard_mapper()
    }

    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.mac.on_keyboard_layout_change(callback)
    }
}
