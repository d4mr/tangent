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
//!
//! # Usage
//!
//! ```no_run
//! use tangent_cef::{Cef, CefSettings};
//!
//! // Initialize CEF with settings
//! let settings = CefSettings::default();
//! let cef = Cef::initialize(settings).expect("Failed to initialize CEF");
//!
//! // In your main loop, pump CEF messages
//! cef.do_message_loop_work();
//!
//! // CEF is automatically shut down when `cef` is dropped
//! ```

pub mod ffi;
pub mod app;
pub mod browser;
pub mod client;
pub mod types;
mod handlers;

pub use app::CefApp;
pub use browser::{CefBrowser, BrowserId};
pub use client::CefClient;
pub use types::{BrowserSettings, FrameBuffer, Rect, KeyModifiers, MouseButton, MouseEvent, MouseEventType, KeyEvent};

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

static CEF_INITIALIZED: AtomicBool = AtomicBool::new(false);
static CEF_INIT: Once = Once::new();

/// CEF settings for initialization
#[derive(Debug, Clone)]
pub struct CefSettings {
    /// Path to the CEF framework directory
    pub framework_dir_path: PathBuf,
    /// Path to the browser subprocess (helper app) executable
    pub browser_subprocess_path: Option<PathBuf>,
    /// Cache path for browser data
    pub cache_path: Option<PathBuf>,
    /// Root cache path
    pub root_cache_path: Option<PathBuf>,
    /// Log severity
    pub log_severity: LogSeverity,
    /// Enable windowless rendering (required for off-screen rendering)
    pub windowless_rendering_enabled: bool,
    /// Use multi-threaded message loop (CEF runs its own message loop thread)
    pub multi_threaded_message_loop: bool,
    /// Use external message pump (integrate with GPUI event loop)
    pub external_message_pump: bool,
    /// Disable sandbox (required on macOS without helper app)
    pub no_sandbox: bool,
    /// Remote debugging port (0 to disable)
    pub remote_debugging_port: u16,
}

impl Default for CefSettings {
    fn default() -> Self {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let app_support = home.join("Library/Application Support/Tangent");

        // Try multiple paths to find the framework:
        // 1. TANGENT_CEF_PATH environment variable
        // 2. App bundle Frameworks directory (relative to executable)
        // 3. Relative to CARGO_MANIFEST_DIR (compile time)
        // 4. Relative to the executable (development symlinks)
        // 5. Relative to current directory
        // 6. Project root (from gpui-shell)
        let framework_dir_path = std::env::var("TANGENT_CEF_PATH")
            .map(PathBuf::from)
            .ok()
            .filter(|p| p.exists())
            .or_else(|| {
                // Try app bundle structure: Contents/MacOS/tangent -> Contents/Frameworks/...
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_owned()))
                    .map(|p| p.join("../Frameworks/Chromium Embedded Framework.framework"))
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                // Try relative to cargo manifest dir (for development)
                std::env::var("CARGO_MANIFEST_DIR")
                    .map(|m| PathBuf::from(m).parent().unwrap().join("cef/current/Release/Chromium Embedded Framework.framework"))
                    .ok()
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                // Try target/Frameworks symlink (development: cargo run)
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_owned()))
                    .map(|p| p.join("../Frameworks/Chromium Embedded Framework.framework"))
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                // Try relative to executable (development)
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|p| p.to_owned()))
                    .map(|p| p.join("../../../cef/current/Release/Chromium Embedded Framework.framework"))
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                // Try current directory
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("cef/current/Release/Chromium Embedded Framework.framework"))
                    .filter(|p| p.exists())
            })
            .or_else(|| {
                // Try parent of current directory (running from gpui-shell)
                std::env::current_dir()
                    .ok()
                    .map(|p| p.join("../cef/current/Release/Chromium Embedded Framework.framework"))
                    .filter(|p| p.exists())
            })
            .unwrap_or_else(|| {
                // Fallback - may not exist
                PathBuf::from("cef/current/Release/Chromium Embedded Framework.framework")
            });

        // Try to find the helper subprocess
        let browser_subprocess_path = Self::find_helper_path();

        Self {
            framework_dir_path,
            browser_subprocess_path,
            cache_path: Some(app_support.join("Cache")),
            root_cache_path: Some(app_support.clone()),
            log_severity: LogSeverity::Info,
            windowless_rendering_enabled: true,
            multi_threaded_message_loop: false, // macOS doesn't support multi-threaded message loop
            external_message_pump: true, // We pump messages manually via cef_do_message_loop_work
            no_sandbox: true,  // Still required - sandbox needs code signing
            remote_debugging_port: 0,
        }
    }
}

impl CefSettings {
    /// Try to find the helper subprocess path
    fn find_helper_path() -> Option<PathBuf> {
        // Check TANGENT_CEF_HELPER_PATH environment variable first
        if let Ok(path) = std::env::var("TANGENT_CEF_HELPER_PATH") {
            let p = PathBuf::from(path);
            if p.exists() {
                return Some(p);
            }
        }

        // Try relative to the executable
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                // Check for app bundle structure first:
                // Contents/MacOS/tangent -> Contents/Frameworks/Tangent Helper.app/Contents/MacOS/Tangent Helper
                let helper = exe_dir.join("../Frameworks/Tangent Helper.app/Contents/MacOS/Tangent Helper");
                if helper.exists() {
                    log::debug!("Found helper in app bundle: {:?}", helper);
                    return Some(helper.canonicalize().ok()?);
                }
                
                // Same directory as executable (development: cargo build copies helper here)
                let helper = exe_dir.join("tangent-cef-helper");
                if helper.exists() {
                    return Some(helper);
                }

                // In target/debug/ relative to project root
                let helper = exe_dir.join("../../tangent-cef-helper/target/debug/tangent-cef-helper");
                if helper.exists() {
                    return Some(helper.canonicalize().ok()?);
                }
            }
        }

        // Try relative to current directory
        if let Ok(cwd) = std::env::current_dir() {
            // tangent-cef-helper in project root target
            let helper = cwd.join("target/debug/tangent-cef-helper");
            if helper.exists() {
                return Some(helper);
            }

            // tangent-cef-helper crate's target
            let helper = cwd.join("../tangent-cef-helper/target/debug/tangent-cef-helper");
            if helper.exists() {
                return Some(helper.canonicalize().ok()?);
            }

            // Direct path from project root
            let helper = cwd.join("tangent-cef-helper/target/debug/tangent-cef-helper");
            if helper.exists() {
                return Some(helper.canonicalize().ok()?);
            }
        }

        None
    }
}

/// Log severity levels
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogSeverity {
    Verbose,
    Debug,
    #[default]
    Info,
    Warning,
    Error,
    Fatal,
    Disable,
}

impl From<LogSeverity> for ffi::cef_log_severity_t {
    fn from(severity: LogSeverity) -> Self {
        match severity {
            LogSeverity::Verbose => ffi::cef_log_severity_t::LOGSEVERITY_VERBOSE,
            LogSeverity::Debug => ffi::cef_log_severity_t::LOGSEVERITY_VERBOSE,
            LogSeverity::Info => ffi::cef_log_severity_t::LOGSEVERITY_INFO,
            LogSeverity::Warning => ffi::cef_log_severity_t::LOGSEVERITY_WARNING,
            LogSeverity::Error => ffi::cef_log_severity_t::LOGSEVERITY_ERROR,
            LogSeverity::Fatal => ffi::cef_log_severity_t::LOGSEVERITY_FATAL,
            LogSeverity::Disable => ffi::cef_log_severity_t::LOGSEVERITY_DISABLE,
        }
    }
}

/// Main CEF handle - manages CEF lifecycle
///
/// CEF is automatically shut down when this is dropped.
pub struct Cef {
    _private: (), // Prevent construction outside this module
}

impl Cef {
    /// Initialize CEF with the given settings.
    ///
    /// This must be called from the main thread before creating any browsers.
    /// CEF can only be initialized once per process.
    pub fn initialize(settings: CefSettings) -> Result<Self, CefError> {
        let mut initialized = false;
        let mut error: Option<CefError> = None;

        CEF_INIT.call_once(|| {
            match Self::do_initialize(&settings) {
                Ok(()) => {
                    CEF_INITIALIZED.store(true, Ordering::SeqCst);
                    initialized = true;
                }
                Err(e) => {
                    error = Some(e);
                }
            }
        });

        if let Some(e) = error {
            return Err(e);
        }

        if !initialized && !CEF_INITIALIZED.load(Ordering::SeqCst) {
            return Err(CefError::InitializationFailed(
                "CEF already initialized".to_string(),
            ));
        }

        Ok(Self { _private: () })
    }

    fn do_initialize(settings: &CefSettings) -> Result<(), CefError> {
        // Verify framework exists
        if !settings.framework_dir_path.exists() {
            return Err(CefError::FrameworkNotFound);
        }

        // Create cache directories
        if let Some(ref cache_path) = settings.cache_path {
            std::fs::create_dir_all(cache_path).ok();
        }
        if let Some(ref root_cache_path) = settings.root_cache_path {
            std::fs::create_dir_all(root_cache_path).ok();
        }

        // Build main args
        let args = std::env::args()
            .map(|s| std::ffi::CString::new(s).unwrap())
            .collect::<Vec<_>>();
        let mut argv: Vec<*mut std::os::raw::c_char> = args
            .iter()
            .map(|s| s.as_ptr() as *mut _)
            .collect();

        let main_args = ffi::cef_main_args_t {
            argc: argv.len() as i32,
            argv: argv.as_mut_ptr(),
        };

        // Build CEF settings
        let mut cef_settings = ffi::cef_settings_t::new();
        cef_settings.no_sandbox = if settings.no_sandbox { 1 } else { 0 };
        cef_settings.windowless_rendering_enabled = if settings.windowless_rendering_enabled { 1 } else { 0 };
        cef_settings.multi_threaded_message_loop = if settings.multi_threaded_message_loop { 1 } else { 0 };
        cef_settings.external_message_pump = if settings.external_message_pump { 1 } else { 0 };
        cef_settings.log_severity = settings.log_severity.into();
        cef_settings.remote_debugging_port = settings.remote_debugging_port as i32;
        
        // Set locale - required by CEF, will be passed to helper processes
        cef_settings.locale = ffi::cef_string_t::from_str("en-US");
        
        // Set the main bundle path (macOS) - this helps CEF find resources
        if let Ok(exe) = std::env::current_exe() {
            // If running from a .app bundle, main_bundle is Contents/
            // Executable is at Contents/MacOS/tangent
            if let Some(bundle_path) = exe.parent().and_then(|p| p.parent()) {
                if bundle_path.join("Info.plist").exists() {
                    let bundle_str = bundle_path.parent().unwrap_or(bundle_path).to_string_lossy();
                    log::info!("Setting main_bundle_path: {}", bundle_str);
                    cef_settings.main_bundle_path = ffi::cef_string_t::from_str(&bundle_str);
                }
            }
        }

        // Set framework path
        let framework_path = settings.framework_dir_path.to_string_lossy();
        cef_settings.framework_dir_path = ffi::cef_string_t::from_str(&framework_path);

        // Set cache paths
        if let Some(ref cache_path) = settings.cache_path {
            cef_settings.cache_path = ffi::cef_string_t::from_str(&cache_path.to_string_lossy());
        }
        if let Some(ref root_cache_path) = settings.root_cache_path {
            cef_settings.root_cache_path = ffi::cef_string_t::from_str(&root_cache_path.to_string_lossy());
        }

        // Set browser subprocess path (helper app)
        if let Some(ref subprocess_path) = settings.browser_subprocess_path {
            log::info!("Using helper subprocess: {:?}", subprocess_path);
            cef_settings.browser_subprocess_path = ffi::cef_string_t::from_str(&subprocess_path.to_string_lossy());
        } else {
            log::warn!("No helper subprocess path configured. CEF may hang on initialization.");
        }

        log::info!("Initializing CEF with framework: {:?}", settings.framework_dir_path);
        log::info!("CEF settings: no_sandbox={}, windowless={}, mt_loop={}, external_pump={}", 
            cef_settings.no_sandbox, 
            cef_settings.windowless_rendering_enabled,
            cef_settings.multi_threaded_message_loop,
            cef_settings.external_message_pump);

        // Initialize CEF
        // NOTE: On macOS, cef_initialize launches helper subprocesses that communicate
        // back via Mach ports. The subprocess IPC requires the run loop to be pumped.
        //
        // The approach of waking the run loop causes reentrancy issues with GPUI.
        // Instead, we'll call cef_initialize directly and rely on external_message_pump
        // mode to handle the IPC asynchronously.
        //
        // If this still blocks, we may need to use a completely separate process
        // for CEF and communicate via IPC from GPUI.
        log::info!("Calling cef_initialize...");
        
        let result = unsafe {
            ffi::cef_initialize(
                &main_args,
                &cef_settings,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        
        log::info!("cef_initialize returned: {}", result);

        if result == 0 {
            return Err(CefError::InitializationFailed(
                "cef_initialize returned 0".to_string(),
            ));
        }

        log::info!("CEF initialized successfully");
        Ok(())
    }

    /// Check if CEF is initialized
    pub fn is_initialized() -> bool {
        CEF_INITIALIZED.load(Ordering::SeqCst)
    }

    /// Run a single iteration of the CEF message loop.
    ///
    /// Call this from your main application loop to process CEF messages.
    /// This is required when using external_message_pump mode.
    pub fn do_message_loop_work(&self) {
        if CEF_INITIALIZED.load(Ordering::SeqCst) {
            unsafe {
                ffi::cef_do_message_loop_work();
            }
        }
    }
    
    /// Create a new browser instance.
    ///
    /// The browser is created asynchronously. The returned CefBrowser will
    /// initially not be ready (`is_ready()` returns false) until CEF finishes
    /// creating it.
    pub fn create_browser(&self, settings: BrowserSettings) -> Result<CefBrowser, CefError> {
        if !CEF_INITIALIZED.load(Ordering::SeqCst) {
            return Err(CefError::NotInitialized);
        }
        CefBrowser::create(settings)
    }
}

impl Drop for Cef {
    fn drop(&mut self) {
        if CEF_INITIALIZED.swap(false, Ordering::SeqCst) {
            log::info!("Shutting down CEF");
            unsafe {
                ffi::cef_shutdown();
            }
        }
    }
}

/// Error type for CEF operations
#[derive(Debug, Clone)]
pub enum CefError {
    InitializationFailed(String),
    BrowserCreationFailed(String),
    NavigationFailed(String),
    FrameworkNotFound,
    HelperNotFound,
    NotInitialized,
}

impl std::fmt::Display for CefError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CefError::InitializationFailed(msg) => write!(f, "CEF initialization failed: {}", msg),
            CefError::BrowserCreationFailed(msg) => write!(f, "CEF browser creation failed: {}", msg),
            CefError::NavigationFailed(msg) => write!(f, "CEF navigation failed: {}", msg),
            CefError::FrameworkNotFound => write!(f, "CEF framework not found"),
            CefError::HelperNotFound => write!(f, "CEF helper subprocess not found. Build tangent-cef-helper first."),
            CefError::NotInitialized => write!(f, "CEF not initialized"),
        }
    }
}

impl std::error::Error for CefError {}

// Re-export for convenience
pub use ffi::{
    cef_paint_element_type_t as PaintElementType,
    cef_rect_t as CefRect,
};
