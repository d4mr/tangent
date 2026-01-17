//! CEF Client interface.
//!
//! The CefClient is a high-level manager for browser instances and callbacks.
//! For low-level CEF client handlers (FFI), see handlers.rs.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::browser::{BrowserId, CefBrowser};
use crate::types::{BrowserSettings, FrameBuffer, PaintElementType, Rect};
use crate::CefError;

/// Callback for paint events (off-screen rendering)
pub type PaintCallback = Box<dyn Fn(BrowserId, PaintElementType, &[Rect], &[u8], u32, u32) + Send>;

/// Callback for title changes
pub type TitleChangeCallback = Box<dyn Fn(BrowserId, &str) + Send>;

/// Callback for URL changes
pub type UrlChangeCallback = Box<dyn Fn(BrowserId, &str) + Send>;

/// Callback for load start
pub type LoadStartCallback = Box<dyn Fn(BrowserId) + Send>;

/// Callback for load end
pub type LoadEndCallback = Box<dyn Fn(BrowserId, i32) + Send>; // status code

/// High-level CEF client that manages browser instances
///
/// The client is responsible for:
/// - Creating and managing browser instances
/// - Handling callbacks from CEF (paint, navigation, etc.)
/// - Forwarding events to the application
///
/// Note: This is different from the low-level `ClientHandler` in handlers.rs
/// which implements the CEF callback interface.
pub struct CefClient {
    browsers: HashMap<BrowserId, CefBrowser>,
    next_browser_id: i32,

    // Callbacks
    on_paint: Option<PaintCallback>,
    on_title_change: Option<TitleChangeCallback>,
    on_url_change: Option<UrlChangeCallback>,
    on_load_start: Option<LoadStartCallback>,
    on_load_end: Option<LoadEndCallback>,
}

impl CefClient {
    /// Create a new CEF client
    pub fn new() -> Self {
        Self {
            browsers: HashMap::new(),
            next_browser_id: 1,
            on_paint: None,
            on_title_change: None,
            on_url_change: None,
            on_load_start: None,
            on_load_end: None,
        }
    }

    /// Set the paint callback for off-screen rendering
    pub fn set_paint_callback(&mut self, callback: PaintCallback) {
        self.on_paint = Some(callback);
    }

    /// Set the title change callback
    pub fn set_title_change_callback(&mut self, callback: TitleChangeCallback) {
        self.on_title_change = Some(callback);
    }

    /// Set the URL change callback
    pub fn set_url_change_callback(&mut self, callback: UrlChangeCallback) {
        self.on_url_change = Some(callback);
    }

    /// Set the load start callback
    pub fn set_load_start_callback(&mut self, callback: LoadStartCallback) {
        self.on_load_start = Some(callback);
    }

    /// Set the load end callback
    pub fn set_load_end_callback(&mut self, callback: LoadEndCallback) {
        self.on_load_end = Some(callback);
    }

    /// Create a new browser instance via CEF
    pub fn create_browser(&mut self, settings: BrowserSettings) -> Result<BrowserId, CefError> {
        let browser = CefBrowser::create(settings)?;
        let id = browser.id();
        
        log::info!("Created browser with ID {}", id.0);
        self.browsers.insert(id, browser);
        
        Ok(id)
    }
    
    /// Add an externally created browser to this client
    pub fn add_browser(&mut self, browser: CefBrowser) -> BrowserId {
        let id = browser.id();
        self.browsers.insert(id, browser);
        id
    }

    /// Close a browser instance
    pub fn close_browser(&mut self, id: BrowserId) {
        if self.browsers.remove(&id).is_some() {
            log::info!("Closing browser {}", id.0);
            // The browser's Drop impl will handle CEF cleanup
        }
    }

    /// Get a browser by ID
    pub fn get_browser(&self, id: BrowserId) -> Option<&CefBrowser> {
        self.browsers.get(&id)
    }

    /// Get a mutable browser by ID
    pub fn get_browser_mut(&mut self, id: BrowserId) -> Option<&mut CefBrowser> {
        self.browsers.get_mut(&id)
    }

    /// Get the frame buffer for a browser
    pub fn get_frame_buffer(&self, id: BrowserId) -> Option<Arc<Mutex<FrameBuffer>>> {
        self.browsers.get(&id).map(|b| b.frame_buffer())
    }

    /// Get all browser IDs
    pub fn browser_ids(&self) -> Vec<BrowserId> {
        self.browsers.keys().copied().collect()
    }

    // Internal callback handlers (called from CEF via FFI)

    #[allow(dead_code)]
    pub(crate) fn handle_paint(
        &self,
        browser_id: BrowserId,
        element_type: PaintElementType,
        dirty_rects: &[Rect],
        buffer: &[u8],
        width: u32,
        height: u32,
    ) {
        // Call user callback
        if let Some(callback) = &self.on_paint {
            callback(browser_id, element_type, dirty_rects, buffer, width, height);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn handle_title_change(&mut self, browser_id: BrowserId, title: &str) {
        if let Some(browser) = self.browsers.get_mut(&browser_id) {
            browser.set_title(title.to_string());
        }
        if let Some(callback) = &self.on_title_change {
            callback(browser_id, title);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn handle_url_change(&mut self, browser_id: BrowserId, url: &str) {
        if let Some(browser) = self.browsers.get_mut(&browser_id) {
            browser.set_url(url.to_string());
        }
        if let Some(callback) = &self.on_url_change {
            callback(browser_id, url);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn handle_load_start(&mut self, browser_id: BrowserId) {
        if let Some(browser) = self.browsers.get_mut(&browser_id) {
            browser.set_loading(true);
        }
        if let Some(callback) = &self.on_load_start {
            callback(browser_id);
        }
    }

    #[allow(dead_code)]
    pub(crate) fn handle_load_end(&mut self, browser_id: BrowserId, status_code: i32) {
        if let Some(browser) = self.browsers.get_mut(&browser_id) {
            browser.set_loading(false);
        }
        if let Some(callback) = &self.on_load_end {
            callback(browser_id, status_code);
        }
    }
}

impl Default for CefClient {
    fn default() -> Self {
        Self::new()
    }
}
