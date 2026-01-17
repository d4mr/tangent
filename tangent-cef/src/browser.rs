//! CEF Browser interface.
//!
//! A CefBrowser represents a browser instance with one or more frames.

use std::sync::{Arc, Mutex};

use crate::ffi::{
    self, cef_browser_host_create_browser, cef_browser_settings_t, cef_browser_t,
    cef_browser_host_t, cef_client_t, cef_mouse_button_type_t, cef_mouse_event_t,
    cef_key_event_t, cef_key_event_type_t, cef_string_t, cef_window_info_t,
    cef_runtime_style_t, EVENTFLAG_NONE,
};
use crate::handlers::{ClientHandler, RenderHandler};
use crate::types::{BrowserSettings, FrameBuffer, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventType};
use crate::CefError;

/// Unique identifier for a browser instance
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BrowserId(pub i32);

/// A CEF browser instance
///
/// This represents a single browser view that can navigate to URLs
/// and render web content.
pub struct CefBrowser {
    id: BrowserId,
    settings: BrowserSettings,
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    /// Raw pointer to the CEF browser (nullable until browser is created)
    browser_ptr: *mut cef_browser_t,
    /// The client handler (owns the render handler)
    client_handler: *mut ClientHandler,
    /// Shared frame buffer for rendering
    frame_buffer: Arc<Mutex<FrameBuffer>>,
}

// CefBrowser is Send because the raw pointers are only accessed on the main thread
// and CEF is designed for single-threaded access to browser objects
unsafe impl Send for CefBrowser {}

impl CefBrowser {
    /// Create a new browser with the given settings.
    /// 
    /// This creates the CEF browser instance asynchronously. The browser will be
    /// available once CEF calls back with it.
    pub fn create(settings: BrowserSettings) -> Result<Self, CefError> {
        // Create render handler with the requested dimensions
        let render_handler = RenderHandler::new(settings.width, settings.height);
        let frame_buffer = render_handler.frame_buffer();
        
        // Create client handler (takes ownership of render handler)
        let client_handler = Box::into_raw(ClientHandler::new(render_handler));
        
        // Set up window info for off-screen rendering
        let mut window_info = cef_window_info_t::new();
        window_info.windowless_rendering_enabled = 1;
        window_info.shared_texture_enabled = 0;
        window_info.external_begin_frame_enabled = 0;
        window_info.parent_view = std::ptr::null_mut();
        window_info.view = std::ptr::null_mut();
        window_info.runtime_style = cef_runtime_style_t::CEF_RUNTIME_STYLE_ALLOY;
        window_info.bounds.width = settings.width as i32;
        window_info.bounds.height = settings.height as i32;
        
        // Set up browser settings
        let mut browser_settings = cef_browser_settings_t::new();
        browser_settings.windowless_frame_rate = 60;
        
        // Create the URL string
        let url_string = cef_string_t::from_str(&settings.url);
        
        log::info!("Creating browser for URL: {}", settings.url);
        
        // Create browser asynchronously
        let result = unsafe {
            cef_browser_host_create_browser(
                &window_info,
                client_handler as *mut cef_client_t,
                &url_string,
                &browser_settings,
                std::ptr::null_mut(), // extra_info
                std::ptr::null_mut(), // request_context
            )
        };
        
        if result == 0 {
            // Clean up the client handler on failure
            unsafe {
                let _ = Box::from_raw(client_handler);
            }
            return Err(CefError::BrowserCreationFailed(
                "cef_browser_host_create_browser returned 0".to_string()
            ));
        }
        
        log::info!("Browser creation initiated successfully");
        
        let url = settings.url.clone();
        Ok(Self {
            id: BrowserId(0), // Will be updated when browser is created
            settings,
            url,
            title: String::new(),
            loading: true,
            can_go_back: false,
            can_go_forward: false,
            browser_ptr: std::ptr::null_mut(),
            client_handler,
            frame_buffer,
        })
    }

    /// Get the browser ID
    pub fn id(&self) -> BrowserId {
        self.id
    }
    
    /// Get the frame buffer for this browser
    pub fn frame_buffer(&self) -> Arc<Mutex<FrameBuffer>> {
        self.frame_buffer.clone()
    }
    
    /// Set the CEF browser pointer (called from callbacks)
    pub(crate) fn set_browser_ptr(&mut self, ptr: *mut cef_browser_t) {
        self.browser_ptr = ptr;
        if !ptr.is_null() {
            unsafe {
                if let Some(get_identifier) = (*ptr).get_identifier {
                    self.id = BrowserId(get_identifier(ptr));
                    log::info!("Browser ID set to: {}", self.id.0);
                }
            }
        }
    }
    
    /// Check if the browser is ready (CEF has created it)
    pub fn is_ready(&self) -> bool {
        !self.browser_ptr.is_null()
    }
    
    /// Get the browser host (if available)
    fn get_host(&self) -> Option<*mut cef_browser_host_t> {
        if self.browser_ptr.is_null() {
            return None;
        }
        unsafe {
            if let Some(get_host) = (*self.browser_ptr).get_host {
                let host = get_host(self.browser_ptr);
                if !host.is_null() {
                    return Some(host);
                }
            }
        }
        None
    }

    /// Navigate to a URL
    pub fn navigate(&mut self, url: &str) {
        self.url = url.to_string();
        self.loading = true;
        
        if self.browser_ptr.is_null() {
            log::warn!("Browser not ready, cannot navigate");
            return;
        }
        
        unsafe {
            if let Some(get_main_frame) = (*self.browser_ptr).get_main_frame {
                let frame = get_main_frame(self.browser_ptr);
                if !frame.is_null() {
                    // Note: We'd need to add load_url to cef_frame_t
                    // For now, log the intention
                    log::info!("Would navigate to: {}", url);
                }
            }
        }
    }

    /// Go back in history
    pub fn go_back(&mut self) {
        if !self.can_go_back || self.browser_ptr.is_null() {
            return;
        }
        unsafe {
            if let Some(go_back) = (*self.browser_ptr).go_back {
                go_back(self.browser_ptr);
            }
        }
    }

    /// Go forward in history
    pub fn go_forward(&mut self) {
        if !self.can_go_forward || self.browser_ptr.is_null() {
            return;
        }
        unsafe {
            if let Some(go_forward) = (*self.browser_ptr).go_forward {
                go_forward(self.browser_ptr);
            }
        }
    }

    /// Reload the current page
    pub fn reload(&mut self) {
        if self.browser_ptr.is_null() {
            return;
        }
        self.loading = true;
        unsafe {
            if let Some(reload) = (*self.browser_ptr).reload {
                reload(self.browser_ptr);
            }
        }
    }

    /// Stop loading
    pub fn stop(&mut self) {
        if self.browser_ptr.is_null() {
            return;
        }
        self.loading = false;
        unsafe {
            if let Some(stop_load) = (*self.browser_ptr).stop_load {
                stop_load(self.browser_ptr);
            }
        }
    }

    /// Get the current URL
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Get the current title
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Check if the browser is loading
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    /// Check if can go back
    pub fn can_go_back(&self) -> bool {
        self.can_go_back
    }

    /// Check if can go forward
    pub fn can_go_forward(&self) -> bool {
        self.can_go_forward
    }

    /// Send a mouse event to the browser
    pub fn send_mouse_event(&mut self, event: MouseEvent) {
        let Some(host) = self.get_host() else {
            return;
        };
        
        let cef_event = cef_mouse_event_t {
            x: event.x,
            y: event.y,
            modifiers: modifiers_to_cef(&event.modifiers),
        };
        
        unsafe {
            match event.event_type {
                MouseEventType::Move => {
                    if let Some(send_mouse_move_event) = (*host).send_mouse_move_event {
                        send_mouse_move_event(host, &cef_event, 0);
                    }
                }
                MouseEventType::Down => {
                    if let Some(send_mouse_click_event) = (*host).send_mouse_click_event {
                        let button = event.button.map(button_to_cef).unwrap_or(cef_mouse_button_type_t::MBT_LEFT);
                        send_mouse_click_event(host, &cef_event, button, 0, 1);
                    }
                }
                MouseEventType::Up => {
                    if let Some(send_mouse_click_event) = (*host).send_mouse_click_event {
                        let button = event.button.map(button_to_cef).unwrap_or(cef_mouse_button_type_t::MBT_LEFT);
                        send_mouse_click_event(host, &cef_event, button, 1, 1);
                    }
                }
                MouseEventType::Enter | MouseEventType::Leave => {
                    if let Some(send_mouse_move_event) = (*host).send_mouse_move_event {
                        let leave = if matches!(event.event_type, MouseEventType::Leave) { 1 } else { 0 };
                        send_mouse_move_event(host, &cef_event, leave);
                    }
                }
            }
        }
    }
    
    /// Send a mouse wheel event to the browser
    pub fn send_mouse_wheel(&mut self, x: i32, y: i32, delta_x: i32, delta_y: i32, modifiers: KeyModifiers) {
        let Some(host) = self.get_host() else {
            return;
        };
        
        let cef_event = cef_mouse_event_t {
            x,
            y,
            modifiers: modifiers_to_cef(&modifiers),
        };
        
        unsafe {
            if let Some(send_mouse_wheel_event) = (*host).send_mouse_wheel_event {
                send_mouse_wheel_event(host, &cef_event, delta_x, delta_y);
            }
        }
    }

    /// Send a key event to the browser
    pub fn send_key_event(&mut self, event: KeyEvent) {
        let Some(host) = self.get_host() else {
            return;
        };
        
        let event_type = if event.is_down {
            cef_key_event_type_t::KEYEVENT_KEYDOWN
        } else {
            cef_key_event_type_t::KEYEVENT_KEYUP
        };
        
        let cef_event = cef_key_event_t {
            type_: event_type,
            modifiers: modifiers_to_cef(&event.modifiers),
            windows_key_code: event.key_code as i32,
            native_key_code: 0,
            is_system_key: 0,
            character: event.character.map(|c| c as u16).unwrap_or(0),
            unmodified_character: event.character.map(|c| c as u16).unwrap_or(0),
            focus_on_editable_field: 0,
        };
        
        unsafe {
            if let Some(send_key_event) = (*host).send_key_event {
                send_key_event(host, &cef_event);
            }
        }
    }

    /// Resize the browser view
    pub fn resize(&mut self, width: u32, height: u32) {
        self.settings.width = width;
        self.settings.height = height;
        
        // Resize the frame buffer
        if let Ok(mut fb) = self.frame_buffer.lock() {
            *fb = FrameBuffer::new(width, height);
        }
        
        // Update the render handler size
        if !self.client_handler.is_null() {
            unsafe {
                (*self.client_handler).render_handler_mut().resize(width, height);
            }
        }
        
        // Notify CEF of the resize
        if let Some(host) = self.get_host() {
            unsafe {
                if let Some(was_resized) = (*host).was_resized {
                    was_resized(host);
                }
            }
        }
    }

    /// Set focus on the browser
    pub fn set_focus(&mut self, focus: bool) {
        if let Some(host) = self.get_host() {
            unsafe {
                if let Some(set_focus) = (*host).set_focus {
                    set_focus(host, if focus { 1 } else { 0 });
                }
            }
        }
    }

    /// Execute JavaScript in the main frame
    pub fn execute_javascript(&self, code: &str) {
        if self.browser_ptr.is_null() {
            return;
        }
        // TODO: Implement via cef_frame_t::execute_java_script
        log::debug!("Would execute JS: {}", code);
    }

    // Internal methods for updating state from CEF callbacks

    pub(crate) fn set_title(&mut self, title: String) {
        self.title = title;
    }

    pub(crate) fn set_url(&mut self, url: String) {
        self.url = url;
    }

    pub(crate) fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
    }

    pub(crate) fn set_can_go_back(&mut self, can: bool) {
        self.can_go_back = can;
    }

    pub(crate) fn set_can_go_forward(&mut self, can: bool) {
        self.can_go_forward = can;
    }
}

impl Drop for CefBrowser {
    fn drop(&mut self) {
        // Close the browser if it exists
        if let Some(host) = self.get_host() {
            unsafe {
                if let Some(close_browser) = (*host).close_browser {
                    close_browser(host, 1); // force_close = true
                }
            }
        }
        
        // Note: client_handler will be cleaned up by CEF's ref counting
    }
}

/// Convert our MouseButton to CEF's type
fn button_to_cef(button: MouseButton) -> cef_mouse_button_type_t {
    match button {
        MouseButton::Left => cef_mouse_button_type_t::MBT_LEFT,
        MouseButton::Middle => cef_mouse_button_type_t::MBT_MIDDLE,
        MouseButton::Right => cef_mouse_button_type_t::MBT_RIGHT,
    }
}

/// Convert our KeyModifiers to CEF event flags
fn modifiers_to_cef(modifiers: &KeyModifiers) -> ffi::cef_event_flags_t {
    let mut flags = EVENTFLAG_NONE;
    if modifiers.shift {
        flags |= ffi::EVENTFLAG_SHIFT_DOWN;
    }
    if modifiers.control {
        flags |= ffi::EVENTFLAG_CONTROL_DOWN;
    }
    if modifiers.alt {
        flags |= ffi::EVENTFLAG_ALT_DOWN;
    }
    if modifiers.command {
        flags |= ffi::EVENTFLAG_COMMAND_DOWN;
    }
    flags
}
