//! Browser frame UI implementation using GPUI embedded rendering
//!
//!
//! Architecture:
//! 1. Chromium provides a parent NSView for GPUI to render into
//! 2. GPUI creates its rendering surface as a subview
//! 3. Events flow bidirectionally via FFI callbacks

use std::cell::RefCell;
use std::ffi::{c_void, CString};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext, Application, ApplicationHandle, Bounds, Context, ElementId,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render,
    Styled, Window, WindowBounds, WindowOptions, div, px,
};

use crate::embedded_platform::TangentPlatform;
use crate::embedded_window::EmbeddedWindowInner;
use crate::ffi::{bytes_to_uuid, c_str_to_string};
use crate::{ContentBoundsCallback, EventCallback, SpaceInfo, TabInfo};

thread_local! {
    /// One GPUI application per process, created lazily on the host's UI
    /// thread and kept alive for the process lifetime.
    static GPUI_APP: RefCell<Option<(ApplicationHandle, Rc<TangentPlatform>)>> =
        const { RefCell::new(None) };
}

/// Internal tab representation
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: uuid::Uuid,
    pub title: String,
    pub url: String,
    pub favicon_url: Option<String>,
    pub is_pinned: bool,
    pub is_active: bool,
}

/// Internal space representation
#[derive(Clone, Debug)]
pub struct Space {
    pub id: uuid::Uuid,
    pub name: String,
    pub icon: String,
    pub is_active: bool,
}

/// Command palette mode
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommandPaletteMode {
    Navigate,
    NewTab,
    Closed,
}

/// Sidebar state shared between FFI and GPUI
pub struct SidebarState {
    pub tabs: Vec<Tab>,
    pub spaces: Vec<Space>,
    pub active_tab_id: Option<uuid::Uuid>,
    pub active_space_id: Option<uuid::Uuid>,
    pub collapsed: bool,
    pub event_callback: Option<EventCallback>,
    pub content_bounds_callback: Option<ContentBoundsCallback>,
    pub url_bar_text: String,
    pub command_palette_mode: CommandPaletteMode,
    pub command_input: String,
    pub sidebar_width: Pixels,
    pub width: f64,
    pub height: f64,
}

impl SidebarState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            spaces: Vec::new(),
            active_tab_id: None,
            active_space_id: None,
            collapsed: false,
            event_callback: None,
            content_bounds_callback: None,
            url_bar_text: String::new(),
            command_palette_mode: CommandPaletteMode::Closed,
            command_input: String::new(),
            sidebar_width: px(200.0),
            width: 0.0,
            height: 0.0,
        }
    }

    pub fn set_event_callback(&mut self, callback: EventCallback) {
        self.event_callback = Some(callback);
    }

    pub fn set_content_bounds_callback(&mut self, callback: ContentBoundsCallback) {
        self.content_bounds_callback = Some(callback);
    }

    pub fn send_event(&self, event_json: &str) {
        if let Some(callback) = self.event_callback {
            if let Ok(c_str) = CString::new(event_json) {
                callback(c_str.as_ptr());
            }
        }
    }

    pub fn report_content_bounds(&self) {
        if let Some(callback) = self.content_bounds_callback {
            let sidebar_width: f32 = self.sidebar_width.into();
            let url_bar_height = 28.0_f32;
            let edge_padding = 6.0_f32; // Frame edge around content
            let corner_radius = 8;

            let x = sidebar_width as i32;
            let y = url_bar_height as i32;
            // Content area with edge padding on right and bottom for frame effect
            let width = (self.width as f32 - sidebar_width - edge_padding).max(0.0) as i32;
            let height = (self.height as f32 - url_bar_height - edge_padding).max(0.0) as i32;

            callback(x, y, width, height, corner_radius);
        }
    }
}

/// Colors - DEBUG: Using PURE RED to clearly distinguish GPUI from Chrome
mod theme {
    use gpui::{Hsla, hsla, rgb};

    pub fn bg() -> Hsla {
        // PURE RED - unmistakable
        hsla(0.0, 1.0, 0.5, 1.0)
    }

    pub fn surface_hover() -> Hsla {
        hsla(0.0, 1.0, 0.6, 1.0)
    }

    pub fn surface_active() -> Hsla {
        hsla(0.0, 1.0, 0.7, 1.0)
    }

    pub fn content_background() -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.0) // Transparent - web content shows through
    }

    pub fn top_bar_bg() -> Hsla {
        // PURE BLUE for URL bar area
        hsla(0.666, 1.0, 0.5, 1.0)
    }

    pub fn text_primary() -> Hsla {
        hsla(0.0, 0.0, 1.0, 1.0) // White text for contrast
    }

    pub fn text_secondary() -> Hsla {
        hsla(0.0, 0.0, 0.9, 1.0)
    }

    pub fn text_muted() -> Hsla {
        hsla(0.0, 0.0, 0.8, 1.0)
    }

    pub fn overlay() -> Hsla {
        hsla(0.0, 1.0, 0.3, 0.8)
    }

    pub fn input_bg() -> Hsla {
        // PURE GREEN for input fields
        hsla(0.333, 1.0, 0.5, 1.0)
    }

    pub fn border() -> Hsla {
        hsla(0.166, 1.0, 0.5, 1.0) // Yellow border
    }
}

/// The root GPUI view for the browser frame
struct BrowserFrame {
    state: Arc<Mutex<SidebarState>>,
}

impl BrowserFrame {
    fn new(state: Arc<Mutex<SidebarState>>) -> Self {
        Self { state }
    }

    fn send_event(&self, event: &str) {
        if let Ok(state) = self.state.lock() {
            state.send_event(event);
        }
    }
}

impl Render for BrowserFrame {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        log::info!("BrowserFrame::render() called - bg color is hsla(320, 0.9, 0.45) = HOT PINK");
        log::info!("  Window bounds: {:?}", window.bounds());
        let state = self.state.lock().unwrap();
        log::info!("  State: width={}, height={}", state.width, state.height);
        let tabs = state.tabs.clone();
        let active_tab_id = state.active_tab_id;
        let url_text = format_url(&state.url_bar_text);
        let sidebar_width = state.sidebar_width;
        let palette_mode = state.command_palette_mode;
        let command_input = state.command_input.clone();
        drop(state);

        let url_bar_height = 28.0_f32;
        let edge_padding = 6.0_f32;

        // Build UI using absolute positioning for precise control
        // This avoids flex layout issues in embedded mode
        // DEBUG: Using bright colors to see exactly where GPUI renders
        let mut root = div()
            .id("browser-frame")
            .size_full()
            .font_family(".SystemUIFont")
            .text_xs()
            .text_color(theme::text_primary())
            .relative() // Enable absolute positioning for children
            .bg(gpui::hsla(0.0, 1.0, 0.5, 1.0)) // PURE RED - full GPUI area
            // Sidebar background - full height on left - HOT PINK
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(sidebar_width)
                    .h_full()
                    .bg(theme::bg()) // Hot pink from theme
            )
            // URL bar background strip at top (over content area only) - MAGENTA
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right_0()
                    .h(px(url_bar_height))
                    .bg(theme::top_bar_bg()) // Magenta from theme
            )
            // URL bar (centered in top area, right of sidebar) - CYAN input
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .top_0()
                    .right_0()
                    .h(px(url_bar_height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("url-bar")
                            .min_w(px(200.0))
                            .max_w(px(400.0))
                            .h(px(18.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .bg(theme::input_bg()) // Cyan from theme
                            .hover(|s| s.bg(theme::surface_hover()))
                            .cursor_pointer()
                            .text_color(theme::text_primary())
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _cx| {
                                this.send_event(r#"{"type":"open_command_palette","mode":"navigate"}"#);
                            }))
                            .child(url_text)
                    )
            )
            // Sidebar content (below traffic lights area)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(url_bar_height)) // Start below URL bar height (same as traffic lights area)
                    .w(sidebar_width)
                    .bottom_0()
                    .flex()
                    .flex_col()
                    .px(px(8.0))
                    .pt(px(4.0))
                    .gap(px(1.0))
                    // New Tab button
                    .child(self.render_new_tab_button(palette_mode, cx))
                    // Tabs list
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .pt(px(8.0))
                            .gap(px(1.0))
                            .overflow_hidden()
                            .children(tabs.iter().map(|tab| {
                                self.render_tab(tab, active_tab_id, cx)
                            }))
                    )
            )
            // Right edge padding background - ORANGE
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top(px(url_bar_height))
                    .w(px(edge_padding))
                    .bottom_0()
                    .bg(gpui::hsla(30.0 / 360.0, 1.0, 0.5, 1.0)) // ORANGE for right edge
            )
            // Bottom edge padding background - YELLOW
            .child(
                div()
                    .absolute()
                    .left(sidebar_width)
                    .bottom_0()
                    .right_0()
                    .h(px(edge_padding))
                    .bg(gpui::hsla(60.0 / 360.0, 1.0, 0.5, 1.0)) // YELLOW for bottom edge
            );

        // Command palette overlay
        if palette_mode != CommandPaletteMode::Closed {
            root = root.child(self.render_command_palette(palette_mode, &command_input, cx));
        }

        root
    }
}

impl BrowserFrame {
    fn render_new_tab_button(&self, palette_mode: CommandPaletteMode, cx: &mut Context<Self>) -> impl IntoElement {
        let is_active = palette_mode == CommandPaletteMode::NewTab;

        let mut btn = div()
            .id("new-tab")
            .flex()
            .items_center()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_color(theme::text_secondary())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _cx| {
                this.send_event(r#"{"type":"open_command_palette","mode":"new_tab"}"#);
            }));

        if is_active {
            btn = btn.bg(theme::surface_active()).text_color(theme::text_primary());
        } else {
            btn = btn.hover(|s| s.bg(theme::surface_hover()));
        }

        btn.child("+ New Tab")
    }

    fn render_tab(&self, tab: &Tab, active_tab_id: Option<uuid::Uuid>, cx: &mut Context<Self>) -> impl IntoElement {
        let is_active = Some(tab.id) == active_tab_id;
        let tab_id_str = tab.id.to_string();
        let title = tab.title.clone();

        let mut tab_el = div()
            .id(ElementId::Name(format!("tab-{}", tab.id).into()))
            .flex()
            .items_center()
            .w_full()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, _cx| {
                let event = format!(r#"{{"type":"tab_click","tab_id":"{}"}}"#, tab_id_str);
                this.send_event(&event);
            }));

        if is_active {
            tab_el = tab_el.bg(theme::surface_active());
        } else {
            tab_el = tab_el.hover(|s| s.bg(theme::surface_hover()));
        }

        tab_el.child(title)
    }

    fn render_command_palette(&self, mode: CommandPaletteMode, input: &str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("overlay")
            .absolute()
            .inset_0()
            .bg(theme::overlay())
            .flex()
            .flex_col()
            .items_center()
            .pt(px(80.0))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _cx| {
                this.send_event(r#"{"type":"close_command_palette"}"#);
            }))
            .child(
                div()
                    .id("palette")
                    .w(px(480.0))
                    .bg(theme::bg())
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(theme::border())
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, _| {})
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(44.0))
                            .px(px(14.0))
                            .text_sm()
                            .text_color(if input.is_empty() { theme::text_muted() } else { theme::text_primary() })
                            .child(if input.is_empty() {
                                match mode {
                                    CommandPaletteMode::Navigate => "Enter URL or search...".to_string(),
                                    CommandPaletteMode::NewTab => "New tab URL...".to_string(),
                                    CommandPaletteMode::Closed => String::new(),
                                }
                            } else {
                                input.to_string()
                            })
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(14.0))
                            .border_t_1()
                            .border_color(theme::border())
                            .text_color(theme::text_muted())
                            .child(match mode {
                                CommandPaletteMode::Navigate => "Navigate",
                                CommandPaletteMode::NewTab => "New Tab",
                                CommandPaletteMode::Closed => "",
                            })
                            .child("↵ Go  ⎋ Close")
                    )
            )
    }
}

fn format_url(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    url::Url::parse(url)
        .ok()
        .map(|u| {
            let host = u.host_str().unwrap_or("");
            host.strip_prefix("www.").unwrap_or(host).to_string()
        })
        .unwrap_or_else(|| url.to_string())
}

/// Handle to an embedded browser frame
pub struct SidebarHandle {
    state: Arc<Mutex<SidebarState>>,
    /// FFI-side handle to the platform window, used to feed frame ticks,
    /// input events, and resizes from the host.
    window: Rc<EmbeddedWindowInner>,
}

impl SidebarHandle {
    pub fn window(&self) -> &EmbeddedWindowInner {
        &self.window
    }

    pub fn state(&self) -> &Arc<Mutex<SidebarState>> {
        &self.state
    }
}

/// Create a GPUI browser frame view embedded in the given parent NSView
pub fn create_sidebar_view(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
) -> Result<*mut c_void, String> {
    log::info!("Creating GPUI embedded browser frame: {}x{}", width, height);

    if parent_view.is_null() {
        return Err("Parent view is null".to_string());
    }

    let parent_view_ptr = match NonNull::new(parent_view) {
        Some(ptr) => ptr,
        None => return Err("Invalid parent view pointer".to_string()),
    };

    let state = Arc::new(Mutex::new(SidebarState::new()));

    {
        let mut s = state.lock().unwrap();
        s.width = width;
        s.height = height;
    }

    let state_for_view = state.clone();

    // Chromium owns the NSApp run loop: TangentPlatform's `run` fires the
    // callback and returns immediately, and the thread-local handle keeps the
    // app alive for the process lifetime.
    let window = GPUI_APP.with(|app_slot| -> Result<Rc<EmbeddedWindowInner>, String> {
        let mut app_slot = app_slot.borrow_mut();
        if app_slot.is_none() {
            let platform = TangentPlatform::new();
            let app = Application::with_platform(platform.clone()).run_embedded(|_cx| {});
            *app_slot = Some((app, platform));
        }
        let (app, platform) = app_slot.as_ref().expect("initialized above");

        // TODO(scale): have Chromium pass the real backingScaleFactor over FFI.
        platform.set_next_parent_view(parent_view_ptr, 2.0);

        app.update(|cx: &mut App| {
            let options = WindowOptions {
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
            };

            let state_clone = state_for_view.clone();
            cx.open_window(options, move |_window, cx| {
                cx.new(|_cx| BrowserFrame::new(state_clone.clone()))
            })
            .map_err(|e| format!("Failed to open embedded window: {e:?}"))
        })?;

        platform
            .take_last_window()
            .ok_or_else(|| "platform did not record the opened window".to_string())
    })?;

    let sidebar_handle = Box::new(SidebarHandle { state, window });

    log::info!("GPUI embedded browser frame created successfully");
    Ok(Box::into_raw(sidebar_handle) as *mut c_void)
}

/// Destroy a sidebar view
pub fn destroy_sidebar_view(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }

    unsafe {
        let handle = Box::from_raw(handle as *mut SidebarHandle);

        // Clear callbacks BEFORE dropping to prevent any callbacks during destruction
        if let Ok(mut state) = handle.state.lock() {
            state.event_callback = None;
            state.content_bounds_callback = None;
        }
        handle.window.clear_callbacks();

        log::info!("Browser frame view destroyed");
    }
}

/// Resize a sidebar view
pub fn resize_sidebar_view(handle: *mut c_void, width: f64, height: f64) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(mut state) = handle.state.lock() {
        state.width = width;
        state.height = height;
        state.report_content_bounds();
    }

    // TODO(scale): use the real backingScaleFactor from the host.
    handle.window.set_size_and_scale(width, height, 2.0);
}

/// Set the content bounds callback
pub fn set_content_bounds_callback(handle: *mut c_void, callback: Option<ContentBoundsCallback>) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Some(cb) = callback {
        if let Ok(mut state) = handle.state.lock() {
            state.set_content_bounds_callback(cb);
            if state.width > 0.0 && state.height > 0.0 {
                state.report_content_bounds();
            }
        }
    }
}

/// Force a layout update
pub fn update_layout(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(state) = handle.state.lock() {
        state.report_content_bounds();
    }
}

/// Update tabs
pub fn set_tabs(handle: *mut c_void, tabs: &[TabInfo]) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    let tabs: Vec<Tab> = tabs
        .iter()
        .map(|t| Tab {
            id: bytes_to_uuid(t.id),
            title: c_str_to_string(t.title),
            url: c_str_to_string(t.url),
            favicon_url: if t.favicon_url.is_null() {
                None
            } else {
                Some(c_str_to_string(t.favicon_url))
            },
            is_pinned: t.is_pinned,
            is_active: t.is_active,
        })
        .collect();

    if let Ok(mut state) = handle.state.lock() {
        state.tabs = tabs;
    }
}

/// Update spaces
pub fn set_spaces(handle: *mut c_void, spaces: &[SpaceInfo]) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    let spaces: Vec<Space> = spaces
        .iter()
        .map(|s| Space {
            id: bytes_to_uuid(s.id),
            name: c_str_to_string(s.name),
            icon: c_str_to_string(s.icon),
            is_active: s.is_active,
        })
        .collect();

    if let Ok(mut state) = handle.state.lock() {
        state.spaces = spaces;
    }
}

/// Set active tab
pub fn set_active_tab(handle: *mut c_void, tab_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    let uuid = bytes_to_uuid(tab_id);

    if let Ok(mut state) = handle.state.lock() {
        state.active_tab_id = Some(uuid);
    }
}

/// Set active space
pub fn set_active_space(handle: *mut c_void, space_id: [u8; 16]) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };
    let uuid = bytes_to_uuid(space_id);

    if let Ok(mut state) = handle.state.lock() {
        state.active_space_id = Some(uuid);
    }
}

/// Set collapsed state
pub fn set_collapsed(handle: *mut c_void, collapsed: bool) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(mut state) = handle.state.lock() {
        state.collapsed = collapsed;
        state.report_content_bounds();
    }
}

/// Open command palette
pub fn open_command_palette(handle: *mut c_void, mode: u8) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(mut state) = handle.state.lock() {
        state.command_palette_mode = match mode {
            0 => CommandPaletteMode::Navigate,
            1 => CommandPaletteMode::NewTab,
            _ => CommandPaletteMode::Closed,
        };
        state.command_input.clear();
    }
}

/// Close command palette
pub fn close_command_palette(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(mut state) = handle.state.lock() {
        state.command_palette_mode = CommandPaletteMode::Closed;
    }
}

/// Set URL bar text
pub fn set_url_bar_text(handle: *mut c_void, text: &str) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Ok(mut state) = handle.state.lock() {
        state.url_bar_text = text.to_string();
    }
}

/// Set event callback
pub fn set_event_callback(handle: *mut c_void, callback: Option<crate::EventCallback>) {
    if handle.is_null() {
        return;
    }

    let handle = unsafe { &mut *(handle as *mut SidebarHandle) };

    if let Some(cb) = callback {
        if let Ok(mut state) = handle.state.lock() {
            state.set_event_callback(cb);
        }
    }
}
