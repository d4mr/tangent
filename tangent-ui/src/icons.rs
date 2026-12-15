//! Coherent vector icon set for the browser chrome.
//!
//! Every chrome control (nav arrows, reload, site controls, tab close/save,
//! new-tab, spaces picker, favicon fallback) renders one of these instead of a
//! unicode glyph, so weights and sizes stay consistent and aligned.
//!
//! ## Source
//! Path geometry is byte-for-byte from [lucide.dev](https://lucide.dev) icons
//! (ISC, see `third_party/lucide/LICENSE`; checked against `lucide-static`
//! v1.24.0): a 24x24 viewBox,
//! 2px stroke, round caps/joins — the canonical lucide line style. Kept as
//! literal strings so the whole set is self-contained. Each entry is
//! keyed by its lucide icon name except where noted (a `// lucide:` comment
//! marks the true source icon when the local asset name differs).



// =============================================================================
// Icon names
// =============================================================================
//
// Use these consts (not bare strings) at call sites so a typo is a compile
// error rather than a silently-blank icon.

/// `‹` — nav back, swatch-page previous.
pub const CHEVRON_LEFT: &str = "chevron-left";
/// `›` — nav forward, swatch-page next.
pub const CHEVRON_RIGHT: &str = "chevron-right";
/// `⟳` — reload.
pub const ROTATE_CW: &str = "rotate-cw";
/// `+` — new tab, new space.
pub const PLUS: &str = "plus";
/// `✕` — close tab.
pub const X: &str = "x";
/// `🕘` — History browse panel: palette command, panel identity, empty state.
pub const HISTORY: &str = "history";
/// `👤` — signed-out account chip + sign-in palette command.
pub const USER_ROUND: &str = "user-round";
/// `⚙` — "Account settings" row.
pub const SETTINGS: &str = "settings";
/// `⊕` — save tab to space.
pub const BOOKMARK_PLUS: &str = "bookmark-plus";
/// `🖌` — theme picker (color swatches).
pub const PALETTE: &str = "palette";
/// `🔗` — the picker's "move together" (link gradient stops) toggle.
pub const LINK: &str = "link";

/// app-window — "this tab is active in another window" indicator.
pub const EXTERNAL: &str = "app-window";

/// 📚 — the Library entry chip on the spaces rail (square-library).
pub const SQUARE_LIBRARY: &str = "square-library";

/// − — unload a loaded saved tab (closes its contents, row stays).
pub const MINUS: &str = "minus";

/// 🔍 — palette input row.
pub const SEARCH: &str = "search";
pub const TRANSLATE: &str = "languages";

/// ⇤ — toggle sidebar auto-hide (panel-left).
pub const PANEL_LEFT: &str = "panel-left";

/// 🧩 — extension action fallback (puzzle).
pub const PUZZLE: &str = "puzzle";

/// ⧉ — Picture-in-Picture (picture-in-picture-2): palette command.
pub const PIP: &str = "picture-in-picture-2";

/// ↵ — the Return key in the palette footer's key hints.
pub const CORNER_DOWN_LEFT: &str = "corner-down-left";

/// Permission card request glyphs (frame/surfaces.rs): camera.
pub const CAMERA: &str = "camera";
/// Permission card: microphone.
pub const MIC: &str = "mic";
/// Permission card: location.
pub const MAP_PIN: &str = "map-pin";
/// Permission card: notifications.
pub const BELL: &str = "bell";
/// Permission card: clipboard.
pub const CLIPBOARD: &str = "clipboard";
/// Permission card: every other permission kind.
pub const SHIELD: &str = "shield";
/// URL pill: a file on this Mac.
pub const FILE: &str = "file";

// =============================================================================
// SVG markup
// =============================================================================

