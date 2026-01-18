//! Browser frame UI implementation using GPUI embedded rendering
//!
//!
//! Architecture:
//! 1. Chromium provides a parent NSView for GPUI to render into
//! 2. GPUI creates its rendering surface as a subview (no window creation)
//! 3. The BrowserFrame view manages the complete chrome layout
//! 4. Events flow bidirectionally via FFI callbacks

use std::ffi::{c_void, CString};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext as GpuiAppContext, Application, Bounds, Context, ElementId,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowBounds, WindowOptions, div, px,
};

use crate::ffi::{bytes_to_uuid, c_str_to_string};
use crate::{EventCallback, SpaceInfo, TabInfo};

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

/// Sidebar state shared between FFI and GPUI
pub struct SidebarState {
    pub tabs: Vec<Tab>,
    pub spaces: Vec<Space>,
    pub active_tab_id: Option<uuid::Uuid>,
    pub active_space_id: Option<uuid::Uuid>,
    pub collapsed: bool,
    pub event_callback: Option<EventCallback>,
    pub url_bar_text: String,
    pub url_bar_focused: bool,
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
            url_bar_text: String::new(),
            url_bar_focused: false,
        }
    }

    pub fn set_event_callback(&mut self, callback: EventCallback) {
        self.event_callback = Some(callback);
    }

    pub fn send_event(&self, event_json: &str) {
        if let Some(callback) = self.event_callback {
            if let Ok(c_str) = CString::new(event_json) {
                callback(c_str.as_ptr());
            }
        }
    }
}

mod theme {
    use gpui::{Hsla, hsla};

    pub fn background() -> Hsla {
        hsla(0.0, 0.0, 0.1, 1.0)
    }

    pub fn surface() -> Hsla {
        hsla(0.0, 0.0, 0.13, 1.0)
    }

    pub fn surface_hover() -> Hsla {
        hsla(0.0, 0.0, 0.16, 1.0)
    }

    pub fn surface_active() -> Hsla {
        hsla(0.0, 0.0, 0.24, 1.0)
    }

    pub fn border() -> Hsla {
        hsla(0.0, 0.0, 0.16, 1.0)
    }

    pub fn text_primary() -> Hsla {
        hsla(0.0, 0.0, 1.0, 1.0)
    }

    pub fn text_secondary() -> Hsla {
        hsla(0.0, 0.0, 0.7, 1.0)
    }

    pub fn text_muted() -> Hsla {
        hsla(0.0, 0.0, 0.5, 1.0)
    }

    pub fn transparent() -> Hsla {
        hsla(0.0, 0.0, 0.0, 0.0)
    }

    pub fn content_bg() -> Hsla {
        hsla(0.0, 0.0, 0.1, 1.0)
    }
}

/// The root GPUI view for the browser frame chrome
struct BrowserFrame {
    state: Arc<Mutex<SidebarState>>,
}

impl BrowserFrame {
    fn new(state: Arc<Mutex<SidebarState>>) -> Self {
        Self { state }
    }
}

impl Render for BrowserFrame {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.lock().unwrap();

        // Main layout: vertical stack
        // - URL bar (top)
        // - Content area (sidebar + web content placeholder + right edge)
        // - Bottom edge
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .text_color(theme::text_primary())
            // URL Bar (top)
            .child(self.render_url_bar(&state))
            // Main content row
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    // Sidebar (left)
                    .child(self.render_sidebar(&state))
                    // Web content area with rounded corners (placeholder - Chromium renders here)
                    .child(self.render_content_frame())
                    // Right edge
                    .child(self.render_right_edge()),
            )
            // Bottom edge
            .child(self.render_bottom_edge())
    }
}

impl BrowserFrame {
    fn render_url_bar(&self, state: &SidebarState) -> impl IntoElement {
        let url_text = if state.url_bar_text.is_empty() {
            "Search or enter URL...".to_string()
        } else {
            state.url_bar_text.clone()
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(40.0))
            .px(px(12.0))
            .bg(theme::background())
            .border_b_1()
            .border_color(theme::border())
            // Traffic light spacer (macOS window controls)
            .child(div().w(px(70.0)))
            // URL bar input area
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(px(28.0))
                    .px(px(12.0))
                    .mx(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme::surface())
                    .text_sm()
                    .text_color(if state.url_bar_text.is_empty() {
                        theme::text_muted()
                    } else {
                        theme::text_secondary()
                    })
                    .child(SharedString::from(url_text)),
            )
            // Right side spacer (for symmetry)
            .child(div().w(px(70.0)))
    }

    fn render_sidebar(&self, state: &SidebarState) -> impl IntoElement {
        let sidebar_width = if state.collapsed { 48.0 } else { 240.0 };

        div()
            .flex()
            .flex_col()
            .w(px(sidebar_width as f32))
            .h_full()
            .bg(theme::background())
            // Spaces section at top
            .child(self.render_spaces_section(state))
            // Tabs section (scrollable)
            .child(self.render_tabs_section(state))
            // New tab button at bottom
            .child(self.render_new_tab_button())
    }

    fn render_spaces_section(&self, state: &SidebarState) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .p(px(8.0))
            .gap(px(4.0))
            .border_b_1()
            .border_color(theme::border())
            .children(state.spaces.iter().map(|space| {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(8.0))
                    .bg(if space.is_active {
                        theme::surface_active()
                    } else {
                        theme::surface()
                    })
                    .hover(|s| s.bg(theme::surface_hover()))
                    .child(space.icon.clone())
            }))
    }

    fn render_tabs_section(&self, state: &SidebarState) -> impl IntoElement {
        div()
            .id("tabs-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll()
            .p(px(8.0))
            .gap(px(2.0))
            .children(state.tabs.iter().enumerate().map(|(i, tab)| {
                let tab_id = ElementId::Name(format!("tab-{}", i).into());
                div()
                    .id(tab_id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .h(px(32.0))
                    .px(px(12.0))
                    .rounded(px(6.0))
                    .bg(if tab.is_active {
                        theme::surface_active()
                    } else {
                        theme::transparent()
                    })
                    .hover(|s| s.bg(theme::surface_hover()))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_sm()
                            .child(SharedString::from(tab.title.clone())),
                    )
            }))
    }

    fn render_new_tab_button(&self) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(40.0))
            .border_t_1()
            .border_color(theme::border())
            .hover(|s| s.bg(theme::surface_hover()))
            .child("+ New Tab")
    }

    fn render_content_frame(&self) -> impl IntoElement {
        // This is where the web content would appear
        // In the actual integration, Chromium's web view occupies this space
        // We just render the rounded corner frame around it
        div()
            .flex_1()
            .h_full()
            .m(px(4.0))
            .rounded(px(12.0))
            .overflow_hidden()
            .bg(theme::content_bg())
            .border_1()
            .border_color(theme::border())
            // Placeholder text for development
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .text_color(theme::text_muted())
                    .child("Web Content Area"),
            )
    }

    fn render_right_edge(&self) -> impl IntoElement {
        div().w(px(4.0)).h_full().bg(theme::background())
    }

    fn render_bottom_edge(&self) -> impl IntoElement {
        div().w_full().h(px(4.0)).bg(theme::background())
    }
}

/// Handle to an embedded browser frame
pub struct SidebarHandle {
    state: Arc<Mutex<SidebarState>>,
    // Keep the GPUI Application alive for the duration of embedding
    _app: Option<Application>,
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
    let state_for_view = state.clone();

    // Initialize GPUI in embedded mode (doesn't take over run loop)
    let app = Application::embedded().embedded_run(move |cx: &mut App| {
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
            #[cfg(target_os = "macos")]
            embedded_in: Some(parent_view_ptr),
            ..Default::default()
        };

        let state_clone = state_for_view.clone();
        if let Err(e) = cx.open_window(options, move |_window, cx| {
            cx.new(|_cx| BrowserFrame::new(state_clone.clone()))
        }) {
            log::error!("Failed to open embedded window: {:?}", e);
        }
    });

    let sidebar_handle = Box::new(SidebarHandle {
        state,
        _app: Some(app),
    });

    log::info!("GPUI embedded browser frame created successfully");
    Ok(Box::into_raw(sidebar_handle) as *mut c_void)
}

/// Destroy a sidebar view
pub fn destroy_sidebar_view(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }

    unsafe {
        let _handle = Box::from_raw(handle as *mut SidebarHandle);
        log::info!("Browser frame view destroyed");
    }
}

/// Resize a sidebar view
pub fn resize_sidebar_view(handle: *mut c_void, width: f64, height: f64) {
    if handle.is_null() {
        return;
    }

    log::info!("resize_sidebar_view: {}x{}", width, height);
    // GPUI handles resize automatically through the view hierarchy
}

/// Update tabs in the sidebar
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

/// Update spaces in the sidebar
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

/// Set the active tab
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

/// Set the active space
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
    }
}
