// Browser module - Chromium integration via CDP
mod cdp;
mod chromium;
mod window_capture;

// CdpClient exported for future input handling
#[allow(unused_imports)]
pub use cdp::CdpClient;
pub use chromium::{ChromiumBrowser, ChromiumConfig};
pub use window_capture::WindowCapture;
