// Browser module - Chromium integration via CDP
mod cdp;
mod chromium;

pub use cdp::CdpClient;
pub use chromium::{ChromiumBrowser, ChromiumConfig};
