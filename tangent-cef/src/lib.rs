//! CEF (Chromium Embedded Framework) bindings for Tangent browser.
//!
//! This crate provides safe Rust wrappers around CEF's C API for embedding
//! Chromium-based web content in the Tangent browser.
//!
//! # Architecture
//!
//! CEF uses a multi-process architecture:
//! - Browser process: Main application process, handles UI
//! - Renderer process: Renders web content (one per tab or more)
//! - GPU process: Handles GPU acceleration
//!
//! For off-screen rendering (OSR), CEF renders to a buffer that we then
//! composite into our GPUI views.

pub mod app;
pub mod browser;
pub mod client;
pub mod types;

pub use app::CefApp;
pub use browser::CefBrowser;
pub use client::CefClient;

/// Initialize CEF. Must be called before any other CEF operations.
///
/// # Safety
///
/// This function must be called from the main thread and only once.
pub fn initialize() -> Result<(), CefError> {
    // TODO: Implement CEF initialization
    log::info!("CEF initialization placeholder");
    Ok(())
}

/// Shutdown CEF. Must be called before application exit.
///
/// # Safety
///
/// This function must be called from the main thread.
pub fn shutdown() {
    // TODO: Implement CEF shutdown
    log::info!("CEF shutdown placeholder");
}

/// Run the CEF message loop for a single iteration.
///
/// In a GPUI application, we don't use CEF's own message loop.
/// Instead, we integrate CEF's message processing into GPUI's event loop.
pub fn do_message_loop_work() {
    // TODO: Implement message loop integration
}

/// Error type for CEF operations
#[derive(Debug, Clone)]
pub enum CefError {
    InitializationFailed(String),
    BrowserCreationFailed(String),
    NavigationFailed(String),
    FrameworkNotFound,
}

impl std::fmt::Display for CefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CefError::InitializationFailed(msg) => write!(f, "CEF initialization failed: {}", msg),
            CefError::BrowserCreationFailed(msg) => {
                write!(f, "CEF browser creation failed: {}", msg)
            }
            CefError::NavigationFailed(msg) => write!(f, "CEF navigation failed: {}", msg),
            CefError::FrameworkNotFound => write!(f, "CEF framework not found"),
        }
    }
}

impl std::error::Error for CefError {}
