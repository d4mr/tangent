//! CEF Application handler.
//!
//! The CefApp interface provides callbacks for browser process initialization.

use std::path::PathBuf;

/// CEF application settings
#[derive(Debug, Clone)]
pub struct CefAppSettings {
    /// Path to the CEF framework
    pub framework_path: PathBuf,
    /// Path to the main bundle (for helper processes)
    pub main_bundle_path: Option<PathBuf>,
    /// Cache path for browser data
    pub cache_path: Option<PathBuf>,
    /// User data path
    pub user_data_path: Option<PathBuf>,
    /// Enable multi-threaded message loop
    pub multi_threaded_message_loop: bool,
    /// Enable windowless (off-screen) rendering
    pub windowless_rendering_enabled: bool,
    /// Enable Chrome runtime (for extension support)
    pub chrome_runtime: bool,
    /// Log severity level
    pub log_severity: LogSeverity,
}

impl Default for CefAppSettings {
    fn default() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let app_support = home.join("Library/Application Support/Tangent");

        Self {
            framework_path: PathBuf::from("cef/current/Release/Chromium Embedded Framework.framework"),
            main_bundle_path: None,
            cache_path: Some(app_support.join("Cache")),
            user_data_path: Some(app_support.join("UserData")),
            multi_threaded_message_loop: false, // We use our own message loop
            windowless_rendering_enabled: true, // Required for GPUI integration
            chrome_runtime: true,               // Enable for extension support
            log_severity: LogSeverity::Info,
        }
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

/// CEF application handler
///
/// This is the main entry point for CEF initialization.
/// It handles browser process setup and configuration.
pub struct CefApp {
    settings: CefAppSettings,
    initialized: bool,
}

impl CefApp {
    /// Create a new CEF application with default settings
    pub fn new() -> Self {
        Self {
            settings: CefAppSettings::default(),
            initialized: false,
        }
    }

    /// Create a new CEF application with custom settings
    pub fn with_settings(settings: CefAppSettings) -> Self {
        Self {
            settings,
            initialized: false,
        }
    }

    /// Initialize CEF
    ///
    /// This must be called before creating any browsers.
    pub fn initialize(&mut self) -> Result<(), crate::CefError> {
        if self.initialized {
            return Ok(());
        }

        // Verify framework exists
        if !self.settings.framework_path.exists() {
            return Err(crate::CefError::FrameworkNotFound);
        }

        // TODO: Actual CEF initialization via FFI
        // For now, just mark as initialized
        log::info!(
            "CEF App initialized with framework: {:?}",
            self.settings.framework_path
        );

        self.initialized = true;
        Ok(())
    }

    /// Check if CEF is initialized
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Get the app settings
    pub fn settings(&self) -> &CefAppSettings {
        &self.settings
    }

    /// Shutdown CEF
    pub fn shutdown(&mut self) {
        if !self.initialized {
            return;
        }

        // TODO: Actual CEF shutdown via FFI
        log::info!("CEF App shutdown");

        self.initialized = false;
    }
}

impl Default for CefApp {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CefApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// Use dirs crate for home directory
mod dirs {
    use std::path::PathBuf;

    pub fn home_dir() -> Option<PathBuf> {
        std::env::var("HOME").ok().map(PathBuf::from)
    }
}
