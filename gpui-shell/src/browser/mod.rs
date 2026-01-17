// Browser module - Chromium integration via CDP
mod cdp;
mod chromium;
mod tab_manager;
mod window_capture;

pub use cdp::{CdpClient, TargetInfo};
pub use chromium::{ChromiumBrowser, ChromiumConfig};
pub use tab_manager::{TabManager, TabManagerEvent, ManagedTab};
pub use window_capture::WindowCapture;
