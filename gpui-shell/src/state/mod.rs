pub mod browser;
pub mod tab;

pub use browser::BrowserState;
// Tab exported for future multi-tab support
#[allow(unused_imports)]
pub use tab::Tab;
