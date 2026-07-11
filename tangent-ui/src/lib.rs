//! Tangent GPUI Bridge
//!
//! This library provides a C FFI interface for embedding GPUI-rendered browser
//! chrome (sidebar, URL bar, frame edges) inside Chromium's window via NSView embedding.

use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock};

// Re-export for FFI
pub mod embedded_platform;
pub mod embedded_window;
pub mod ffi;
pub mod sidebar;

use sidebar::{SidebarHandle, SidebarState};

/// Global sidebar state - initialized once by tangent_gpui_init
static SIDEBAR_STATE: OnceLock<Arc<Mutex<SidebarState>>> = OnceLock::new();

/// Tab information passed from Chromium
#[repr(C)]
pub struct TabInfo {
    /// Tab ID (UUID as 16 bytes)
    pub id: [u8; 16],
    /// Tab title (null-terminated UTF-8)
    pub title: *const c_char,
    /// Tab URL (null-terminated UTF-8)
    pub url: *const c_char,
    /// Favicon URL (null-terminated UTF-8, may be null)
    pub favicon_url: *const c_char,
    /// Whether the tab is pinned
    pub is_pinned: bool,
    /// Whether the tab is active
    pub is_active: bool,
}

/// Space information passed from Chromium  
#[repr(C)]
pub struct SpaceInfo {
    /// Space ID (UUID as 16 bytes)
    pub id: [u8; 16],
    /// Space name (null-terminated UTF-8)
    pub name: *const c_char,
    /// Space icon/emoji (null-terminated UTF-8)
    pub icon: *const c_char,
    /// Whether this space is active
    pub is_active: bool,
}

/// Event callback type - called when GPUI sidebar generates an event
/// Events are JSON-encoded strings for flexibility
pub type EventCallback = extern "C" fn(event_json: *const c_char);

/// Content bounds callback type - called when GPUI reports where web content should be
/// Parameters: x, y, width, height, corner_radius (all in points/pixels)
pub type ContentBoundsCallback = extern "C" fn(x: i32, y: i32, width: i32, height: i32, corner_radius: i32);

/// Initialize the GPUI bridge
/// Must be called once before any other functions
/// Returns 0 on success, non-zero on failure
#[no_mangle]
pub extern "C" fn tangent_gpui_init() -> i32 {
    // Initialize logging
    if std::env::var("RUST_LOG").is_err() {
        std::env::set_var("RUST_LOG", "info");
    }
    let _ = env_logger::try_init();
    
    log::info!("Tangent GPUI bridge initializing...");
    
    // Initialize sidebar state
    let state = Arc::new(Mutex::new(SidebarState::new()));
    if SIDEBAR_STATE.set(state).is_err() {
        log::error!("GPUI bridge already initialized");
        return -1;
    }
    
    log::info!("Tangent GPUI bridge initialized successfully");
    0
}

/// Create a GPUI sidebar view and attach it to the provided NSView container
/// 
/// # Arguments
/// * `parent_view` - NSView* from Chromium to embed the sidebar into
/// * `width` - Initial width in points
/// * `height` - Initial height in points
/// * `callback` - Function to call when sidebar generates events
///
/// # Returns
/// * Opaque handle to the sidebar, or null on failure
#[no_mangle]
pub extern "C" fn tangent_gpui_create_sidebar(
    parent_view: *mut c_void,
    width: f64,
    height: f64,
    callback: Option<EventCallback>,
) -> *mut c_void {
    if parent_view.is_null() {
        log::error!("tangent_gpui_create_sidebar: parent_view is null");
        return ptr::null_mut();
    }
    
    log::info!("Creating GPUI sidebar: {}x{}", width, height);
    
    let Some(state) = SIDEBAR_STATE.get() else {
        log::error!("GPUI bridge not initialized");
        return ptr::null_mut();
    };
    
    // Set the callback
    if let Some(cb) = callback {
        if let Ok(mut s) = state.lock() {
            s.set_event_callback(cb);
        }
    }
    
    // Create the GPUI sidebar
    // This is the complex part - we need to create a GPUI view hierarchy
    // and embed it into the parent NSView
    match sidebar::create_sidebar_view(parent_view, width, height) {
        Ok(handle) => handle,
        Err(e) => {
            log::error!("Failed to create sidebar: {}", e);
            ptr::null_mut()
        }
    }
}

/// Destroy a sidebar view
#[no_mangle]
pub extern "C" fn tangent_gpui_destroy_sidebar(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    
    log::info!("Destroying GPUI sidebar");
    sidebar::destroy_sidebar_view(handle);
}

/// Update the sidebar size (called when Chromium resizes)
#[no_mangle]
pub extern "C" fn tangent_gpui_resize_sidebar(
    handle: *mut c_void,
    width: f64,
    height: f64,
) {
    if handle.is_null() {
        return;
    }
    
    log::debug!("Resizing sidebar to {}x{}", width, height);
    sidebar::resize_sidebar_view(handle, width, height);
}

/// Update the list of tabs displayed in the sidebar
#[no_mangle]
pub extern "C" fn tangent_gpui_set_tabs(
    handle: *mut c_void,
    tabs: *const TabInfo,
    count: usize,
) {
    if handle.is_null() || (tabs.is_null() && count > 0) {
        return;
    }
    
    let tabs_slice = if count > 0 {
        unsafe { std::slice::from_raw_parts(tabs, count) }
    } else {
        &[]
    };
    
    log::debug!("Setting {} tabs", count);
    sidebar::set_tabs(handle, tabs_slice);
}

/// Update the list of spaces displayed in the sidebar
#[no_mangle]
pub extern "C" fn tangent_gpui_set_spaces(
    handle: *mut c_void,
    spaces: *const SpaceInfo,
    count: usize,
) {
    if handle.is_null() || (spaces.is_null() && count > 0) {
        return;
    }
    
    let spaces_slice = if count > 0 {
        unsafe { std::slice::from_raw_parts(spaces, count) }
    } else {
        &[]
    };
    
    log::debug!("Setting {} spaces", count);
    sidebar::set_spaces(handle, spaces_slice);
}

/// Set the active tab
#[no_mangle]
pub extern "C" fn tangent_gpui_set_active_tab(
    handle: *mut c_void,
    tab_id: *const u8, // 16-byte UUID
) {
    if handle.is_null() || tab_id.is_null() {
        return;
    }
    
    let id_bytes = unsafe { std::slice::from_raw_parts(tab_id, 16) };
    let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
    
    log::debug!("Setting active tab: {:?}", uuid::Uuid::from_bytes(id));
    sidebar::set_active_tab(handle, id);
}

/// Set the active space
#[no_mangle]
pub extern "C" fn tangent_gpui_set_active_space(
    handle: *mut c_void,
    space_id: *const u8, // 16-byte UUID
) {
    if handle.is_null() || space_id.is_null() {
        return;
    }
    
    let id_bytes = unsafe { std::slice::from_raw_parts(space_id, 16) };
    let id: [u8; 16] = id_bytes.try_into().unwrap_or([0; 16]);
    
    log::debug!("Setting active space: {:?}", uuid::Uuid::from_bytes(id));
    sidebar::set_active_space(handle, id);
}

/// Set sidebar collapsed state
#[no_mangle]
pub extern "C" fn tangent_gpui_set_collapsed(
    handle: *mut c_void,
    collapsed: bool,
) {
    if handle.is_null() {
        return;
    }
    
    log::debug!("Setting sidebar collapsed: {}", collapsed);
    sidebar::set_collapsed(handle, collapsed);
}

/// Set the content bounds callback
/// This callback is invoked whenever GPUI's layout changes and the content area
/// (where Chromium renders web pages) needs to be repositioned
#[no_mangle]
pub extern "C" fn tangent_gpui_set_content_bounds_callback(
    handle: *mut c_void,
    callback: Option<ContentBoundsCallback>,
) {
    if handle.is_null() {
        return;
    }
    
    log::info!("Setting content bounds callback");
    sidebar::set_content_bounds_callback(handle, callback);
}

/// Force a layout update and report content bounds
/// Call this after resizing to get the new content bounds
#[no_mangle]
pub extern "C" fn tangent_gpui_update_layout(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    
    sidebar::update_layout(handle);
}

/// Set the event callback (can be called after create_sidebar)
/// This is an alternative to passing the callback to create_sidebar
#[no_mangle]
pub extern "C" fn tangent_gpui_set_event_callback(
    handle: *mut c_void,
    callback: Option<EventCallback>,
) {
    if handle.is_null() {
        return;
    }
    
    log::info!("Setting event callback");
    sidebar::set_event_callback(handle, callback);
}

/// Mouse event kinds accepted by `tangent_gpui_handle_mouse_event`.
/// Values: 0 = down, 1 = up, 2 = move, 3 = scroll, 4 = exited.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum TangentMouseEventKind {
    Down = 0,
    Up = 1,
    Move = 2,
    Scroll = 3,
    Exited = 4,
}

fn modifiers_from_bits(bits: u32) -> gpui::Modifiers {
    gpui::Modifiers {
        control: bits & 1 != 0,
        alt: bits & 2 != 0,
        shift: bits & 4 != 0,
        platform: bits & 8 != 0,
        function: bits & 16 != 0,
    }
}

fn mouse_button_from_index(index: u32) -> gpui::MouseButton {
    match index {
        1 => gpui::MouseButton::Right,
        2 => gpui::MouseButton::Middle,
        _ => gpui::MouseButton::Left,
    }
}

/// Drive one GPUI frame. The host calls this from its vsync/frame timer;
/// GPUI lays out and redraws into the embedded view if needed.
#[no_mangle]
pub extern "C" fn tangent_gpui_on_frame(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let handle = unsafe { &*(handle as *const SidebarHandle) };
    handle.window().fire_frame();
}

/// Forward a host mouse event to GPUI, in view-local logical coordinates
/// (points, origin top-left). Returns true when GPUI consumed the event.
#[no_mangle]
pub extern "C" fn tangent_gpui_handle_mouse_event(
    handle: *mut c_void,
    kind: u32,
    x: f64,
    y: f64,
    button: u32,
    modifiers: u32,
    click_count: u32,
    delta_x: f64,
    delta_y: f64,
) -> bool {
    if handle.is_null() {
        return false;
    }
    let handle = unsafe { &*(handle as *const SidebarHandle) };

    let position = gpui::point(gpui::px(x as f32), gpui::px(y as f32));
    let modifiers = modifiers_from_bits(modifiers);

    let input = match kind {
        0 => gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: mouse_button_from_index(button),
            position,
            modifiers,
            click_count: click_count.max(1) as usize,
            first_mouse: false,
        }),
        1 => gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: mouse_button_from_index(button),
            position,
            modifiers,
            click_count: click_count.max(1) as usize,
        }),
        2 => gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position,
            pressed_button: (button != u32::MAX && click_count > 0)
                .then(|| mouse_button_from_index(button)),
            modifiers,
        }),
        3 => gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(delta_x as f32),
                gpui::px(delta_y as f32),
            )),
            modifiers,
            touch_phase: gpui::TouchPhase::Moved,
        }),
        4 => gpui::PlatformInput::MouseExited(gpui::MouseExitEvent {
            position,
            pressed_button: None,
            modifiers,
        }),
        _ => return false,
    };

    handle.window().dispatch_input(input)
}

/// Update the backing scale factor (e.g. window moved between displays).
#[no_mangle]
pub extern "C" fn tangent_gpui_set_scale_factor(handle: *mut c_void, scale: f64) {
    if handle.is_null() {
        return;
    }
    let handle = unsafe { &*(handle as *const SidebarHandle) };
    let state = handle.state();
    let (width, height) = state
        .lock()
        .map(|s| (s.width, s.height))
        .unwrap_or((0.0, 0.0));
    handle.window().set_size_and_scale(width, height, scale as f32);
}

/// Notify GPUI of host window activation changes.
#[no_mangle]
pub extern "C" fn tangent_gpui_set_window_active(handle: *mut c_void, active: bool) {
    if handle.is_null() {
        return;
    }
    let handle = unsafe { &*(handle as *const SidebarHandle) };
    handle.window().set_active(active);
}

/// Notify GPUI of light/dark appearance changes.
#[no_mangle]
pub extern "C" fn tangent_gpui_set_appearance(handle: *mut c_void, dark: bool) {
    if handle.is_null() {
        return;
    }
    let handle = unsafe { &*(handle as *const SidebarHandle) };
    handle.window().set_appearance(dark);
}

/// Open the command palette. mode: 0 = navigate, 1 = new tab.
#[no_mangle]
pub extern "C" fn tangent_gpui_open_command_palette(handle: *mut c_void, mode: u8) {
    if handle.is_null() {
        return;
    }
    sidebar::open_command_palette(handle, mode);
}

/// Close the command palette.
#[no_mangle]
pub extern "C" fn tangent_gpui_close_command_palette(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    sidebar::close_command_palette(handle);
}

/// Set the URL bar text (null-terminated UTF-8).
#[no_mangle]
pub extern "C" fn tangent_gpui_set_url_bar_text(handle: *mut c_void, url: *const c_char) {
    if handle.is_null() || url.is_null() {
        return;
    }
    let url = ffi::c_str_to_string(url);
    sidebar::set_url_bar_text(handle, &url);
}

/// Get the version of the GPUI bridge
#[no_mangle]
pub extern "C" fn tangent_gpui_version() -> *const c_char {
    static VERSION: &[u8] = b"0.1.0\0";
    VERSION.as_ptr() as *const c_char
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_init() {
        // Note: Can only run once due to OnceLock
        let result = tangent_gpui_init();
        assert_eq!(result, 0);
    }
    
    #[test]
    fn test_version() {
        let version = tangent_gpui_version();
        let version_str = unsafe { CStr::from_ptr(version) }.to_str().unwrap();
        assert_eq!(version_str, "0.1.0");
    }
}
