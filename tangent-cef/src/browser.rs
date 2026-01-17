//! CEF Browser interface.
//!
//! A CefBrowser represents a browser instance with one or more frames.

use crate::types::{BrowserSettings, KeyEvent, MouseEvent};

/// Unique identifier for a browser instance
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BrowserId(pub u32);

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
}

impl CefBrowser {
    /// Create a new browser with the given settings
    ///
    /// Note: This doesn't actually create a CEF browser yet.
    /// The actual browser creation happens via the CefClient.
    pub(crate) fn new(id: BrowserId, settings: BrowserSettings) -> Self {
        let url = settings.url.clone();
        Self {
            id,
            settings,
            url,
            title: String::new(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
        }
    }

    /// Get the browser ID
    pub fn id(&self) -> BrowserId {
        self.id
    }

    /// Navigate to a URL
    pub fn navigate(&mut self, url: &str) {
        // TODO: Actual navigation via CEF FFI
        log::info!("Browser {} navigating to: {}", self.id.0, url);
        self.url = url.to_string();
        self.loading = true;
    }

    /// Go back in history
    pub fn go_back(&mut self) {
        if self.can_go_back {
            // TODO: Actual back navigation via CEF FFI
            log::info!("Browser {} going back", self.id.0);
        }
    }

    /// Go forward in history
    pub fn go_forward(&mut self) {
        if self.can_go_forward {
            // TODO: Actual forward navigation via CEF FFI
            log::info!("Browser {} going forward", self.id.0);
        }
    }

    /// Reload the current page
    pub fn reload(&mut self) {
        // TODO: Actual reload via CEF FFI
        log::info!("Browser {} reloading", self.id.0);
        self.loading = true;
    }

    /// Stop loading
    pub fn stop(&mut self) {
        // TODO: Actual stop via CEF FFI
        log::info!("Browser {} stopping", self.id.0);
        self.loading = false;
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
        // TODO: Forward to CEF via FFI
        log::trace!(
            "Browser {} mouse event: {:?} at ({}, {})",
            self.id.0,
            event.event_type,
            event.x,
            event.y
        );
    }

    /// Send a key event to the browser
    pub fn send_key_event(&mut self, event: KeyEvent) {
        // TODO: Forward to CEF via FFI
        log::trace!(
            "Browser {} key event: code={}, down={}",
            self.id.0,
            event.key_code,
            event.is_down
        );
    }

    /// Resize the browser view
    pub fn resize(&mut self, width: u32, height: u32) {
        // TODO: Notify CEF of resize via FFI
        log::debug!("Browser {} resized to {}x{}", self.id.0, width, height);
        self.settings.width = width;
        self.settings.height = height;
    }

    /// Execute JavaScript in the main frame
    pub fn execute_javascript(&self, code: &str) {
        // TODO: Execute via CEF FFI
        log::debug!("Browser {} executing JS: {}", self.id.0, code);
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
