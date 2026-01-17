//! Common types used across CEF bindings.

/// Browser settings for creating new browser instances.
#[derive(Debug, Clone, Default)]
pub struct BrowserSettings {
    /// Initial URL to load
    pub url: String,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Enable JavaScript
    pub javascript_enabled: bool,
    /// Enable local storage
    pub local_storage_enabled: bool,
    /// Enable plugins
    pub plugins_enabled: bool,
}

impl BrowserSettings {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            width: 800,
            height: 600,
            javascript_enabled: true,
            local_storage_enabled: true,
            plugins_enabled: false,
        }
    }

    pub fn with_size(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }
}

/// A rectangle for dirty region tracking
#[derive(Debug, Clone, Copy, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Mouse button types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// Mouse event types
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventType {
    Move,
    Down,
    Up,
    Enter,
    Leave,
}

/// Mouse event for forwarding to CEF
#[derive(Debug, Clone)]
pub struct MouseEvent {
    pub x: i32,
    pub y: i32,
    pub event_type: MouseEventType,
    pub button: Option<MouseButton>,
    pub modifiers: KeyModifiers,
}

/// Key modifiers
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub command: bool, // Mac-specific (Meta on other platforms)
}

/// Key event for forwarding to CEF
#[derive(Debug, Clone)]
pub struct KeyEvent {
    pub key_code: u32,
    pub character: Option<char>,
    pub is_down: bool,
    pub modifiers: KeyModifiers,
}

/// Paint element type for off-screen rendering
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintElementType {
    View,
    Popup,
}

/// Frame buffer info for off-screen rendering
#[derive(Debug)]
pub struct FrameBuffer {
    /// Raw BGRA pixel data
    pub data: Vec<u8>,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
    /// Dirty rectangles that were updated
    pub dirty_rects: Vec<Rect>,
}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Self {
        let size = (width * height * 4) as usize; // BGRA = 4 bytes per pixel
        Self {
            data: vec![0; size],
            width,
            height,
            dirty_rects: Vec::new(),
        }
    }
}
