// Browser module - Chromium integration via CDP
mod cdp;
mod chromium;

// CdpClient exported for future input handling
#[allow(unused_imports)]
pub use cdp::CdpClient;
pub use chromium::{ChromiumBrowser, ChromiumConfig};
