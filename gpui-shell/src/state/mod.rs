pub mod browser;
pub mod persistence;
pub mod space;
pub mod split;
pub mod tab;

pub use browser::BrowserState;
pub use persistence::{save_state, load_state, load_state_or_default};
pub use space::{Space, SpaceId, SpaceIcon};
pub use split::{SplitLayout, SplitDirection, Pane, PaneId};
// Tab exported for future multi-tab support
#[allow(unused_imports)]
pub use tab::Tab;
