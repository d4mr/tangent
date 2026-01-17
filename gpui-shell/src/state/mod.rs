pub mod browser;
pub mod space;
pub mod tab;

pub use browser::BrowserState;
pub use space::{Space, SpaceId, SpaceIcon};
// Tab exported for future multi-tab support
#[allow(unused_imports)]
pub use tab::Tab;
