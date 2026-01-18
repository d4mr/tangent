pub mod colors;
pub mod command_bar;
pub mod url_bar;
pub mod webview;

// UrlBar not used in main due to cx.new pattern
#[allow(unused_imports)]
pub use url_bar::UrlBar;
// WebView will be used when frame capture works
#[allow(unused_imports)]
pub use webview::WebView;
// Input events for forwarding to browser
pub use webview::InputEvent;
#[allow(unused_imports)]
pub use command_bar::{CommandBar, CommandBarMode, Suggestion};
