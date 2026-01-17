// Browser module - Chromium integration via CDP
pub mod cdp;
mod chromium;
mod tab_manager;
mod window_capture;

#[allow(unused_imports)]
pub use cdp::{CdpClient, TargetInfo};
pub use chromium::{ChromiumBrowser, ChromiumConfig};
#[allow(unused_imports)]
pub use tab_manager::{TabManager, TabManagerEvent, ManagedTab};
pub use window_capture::WindowCapture;
