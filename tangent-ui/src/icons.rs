//! Coherent vector icon set for the browser chrome.
//!
//! Every chrome control (nav arrows, reload, site controls, tab close/save,
//! new-tab, spaces picker, favicon fallback) renders one of these instead of a
//! unicode glyph, so weights and sizes stay consistent and aligned.
//!
//! ## Mechanism
//! GPUI's [`svg()`](gpui::svg) element resolves `svg().path("icons/foo.svg")`
//! through the [`App`](gpui::App)'s registered [`AssetSource`]. The embedded
//! Tangent app registers [`IconAssets`] (see `frame.rs`,
//! `Application::with_platform(..).with_assets(IconAssets)`), which serves these
//! SVGs straight from the binary — no filesystem, no asset directory.
//!
//! GPUI renders each SVG to an alpha mask and tints it with the element's
//! `text_color`, so the artwork colors are irrelevant: paths use solid black
//! (`black`) purely to produce full coverage, and the real color comes from the
//! theme token passed to [`icon`]. That also means hover recolor works by
//! refining the svg's own `text_color` (see `components::icon_button_ink`, which
//! drives it via `group_hover`).
//!
//! ## Source
//! Path geometry is byte-for-byte from [lucide.dev](https://lucide.dev) icons
//! (ISC, see `third_party/lucide/LICENSE`; checked against `lucide-static`
//! v1.24.0): a 24x24 viewBox,
//! 2px stroke, round caps/joins — the canonical lucide line style. Kept as
//! literal strings so the whole set is self-contained. Each [`markup`] arm is
//! keyed by its lucide icon name except where noted (a `// lucide:` comment
//! marks the true source icon when the local asset name differs).

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Pixels, Result, SharedString, Styled, Svg, svg};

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
/// `⌄` — site menu disclosure.
pub const CHEVRON_DOWN: &str = "chevron-down";
/// `⟳` — reload.
pub const ROTATE_CW: &str = "rotate-cw";
/// iOS-style partial ring — animated while a tab is loading.
pub const LOADER: &str = "loader";
/// `⛨` — site settings.
pub const SLIDERS: &str = "sliders";
/// `+` — new tab, new space.
pub const PLUS: &str = "plus";
/// `✕` — close tab.
pub const X: &str = "x";
/// `✓` — mark reading-list entry read/unread.
pub const CHECK: &str = "check";
/// `🕘` — History browse panel: palette command, panel identity, empty state.
pub const HISTORY: &str = "history";
/// `👤` — signed-out account chip + sign-in palette command.
pub const USER_ROUND: &str = "user-round";
/// `⚙` — "Account settings" row.
pub const SETTINGS: &str = "settings";
/// `⊕` — save tab to space.
pub const BOOKMARK_PLUS: &str = "bookmark-plus";
/// `📌` — pinned tab affordance.
pub const PIN: &str = "pin";
/// `🖌` — theme picker (color swatches).
pub const PALETTE: &str = "palette";
/// `🔗` — the picker's "move together" (link gradient stops) toggle.
pub const LINK: &str = "link";
/// Share / export the current page.
pub const SHARE: &str = "share";
/// Security / page-information affordance.
pub const LOCK: &str = "lock";
/// Duplicate/copy page link.
pub const COPY: &str = "copy";
/// Page information.
pub const INFO: &str = "info";
/// Native menu disclosure.
pub const MORE_HORIZONTAL: &str = "more-horizontal";
/// Site menu: print the page.
pub const PRINTER: &str = "printer";
/// Site menu: inspect (developer tools); JavaScript permission rows.
pub const CODE_XML: &str = "code-xml";
/// Site menu: third-party cookie controls.
pub const COOKIE: &str = "cookie";
/// Site menu: the page is in the reading list.
pub const BOOK_CHECK: &str = "book-check";
/// Site menu: page zoom.
pub const ZOOM_IN: &str = "zoom-in";
/// Site menu: a connection shown as not secure.
pub const SHIELD_ALERT: &str = "shield-alert";
/// Favicon fallback when a tab has no bitmap.
pub const GLOBE: &str = "globe";

/// app-window — "this tab is active in another window" indicator.
pub const EXTERNAL: &str = "app-window";

/// bot — "an agent is driving this tab" mark.
pub const AGENT: &str = "bot";

/// 🔊 — tab is playing audio (click to mute).
pub const VOLUME_2: &str = "volume-2";
/// 🔇 — tab is muted (click to unmute).
pub const VOLUME_X: &str = "volume-x";
/// Media mini-player play.
pub const PLAY: &str = "play";
/// Media mini-player pause.
pub const PAUSE: &str = "pause";
/// Media mini-player previous track.
pub const SKIP_BACK: &str = "skip-back";
/// Media mini-player next track.
pub const SKIP_FORWARD: &str = "skip-forward";

/// ⬇ — active download indicator (pill above the spaces rail).
pub const DOWNLOAD: &str = "download";

/// 📚 — the Library entry chip on the spaces rail (square-library).
pub const SQUARE_LIBRARY: &str = "square-library";

/// − — unload a loaded saved tab (closes its contents, row stays).
pub const MINUS: &str = "minus";

/// ★ — Favorites empty-state card.
pub const STAR: &str = "star";

/// 🔍 — palette input row.
pub const SEARCH: &str = "search";

/// ⇤ — toggle sidebar auto-hide (panel-left).
pub const PANEL_LEFT: &str = "panel-left";

/// 📖 — reader mode toggle (book-open).
pub const BOOK_OPEN: &str = "book-open";

/// 🧩 — extension action fallback (puzzle).
pub const PUZZLE: &str = "puzzle";

/// ⫿⫿ — split view (columns-2): context menu, palette rows, split-arm scent.
pub const SPLIT: &str = "columns-2";

/// ⧉ — Picture-in-Picture (picture-in-picture-2): palette command.
pub const PIP: &str = "picture-in-picture-2";
/// Downward pointer joining a floating picker to its rail anchor.
pub const POPOVER_CARET: &str = "popover-caret";
/// Outline trash can — destructive/clear controls use chrome line weight,
/// never the filled space-identity treatment.
pub const TRASH: &str = "trash-2";

/// 📁 — saved-section folder rows (folder).
pub const FOLDER: &str = "folder";

/// ↵ — the Return key in the palette footer's key hints.
pub const CORNER_DOWN_LEFT: &str = "corner-down-left";
/// ↑ — palette footer "select" key hint (paired with [`ARROW_DOWN`]).
pub const ARROW_UP: &str = "arrow-up";
/// ↓ — palette footer "select" key hint (paired with [`ARROW_UP`]).
pub const ARROW_DOWN: &str = "arrow-down";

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
/// URL pill: a page Chromium reports as not secure or dangerous.
pub const TRIANGLE_ALERT: &str = "triangle-alert";
/// URL pill: a file on this Mac.
pub const FILE: &str = "file";

// =============================================================================
// SVG markup
// =============================================================================

/// Wraps lucide path fragments in the shared svg envelope at compile time.
/// Black stroke/fill only supplies alpha coverage; [`icon`] applies the color.
macro_rules! lucide {
    ($paths:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
            $paths,
            "</svg>"
        )
    };
}

/// Full SVG document for an icon name, or `None` if unknown.
fn markup(name: &str) -> Option<&'static str> {
    Some(match name {
        CHEVRON_LEFT => lucide!(r#"<path d="m15 18-6-6 6-6"/>"#),
        AGENT => lucide!(
            r#"<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>"#
        ),
        CHEVRON_RIGHT => lucide!(r#"<path d="m9 18 6-6-6-6"/>"#),
        CHEVRON_DOWN => lucide!(r#"<path d="m6 9 6 6 6-6"/>"#),
        // lucide: rotate-cw
        ROTATE_CW => lucide!(
            r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#
        ),
        // lucide: loader-circle (partial ring; lucide `loader` is the 8-spoke variant)
        LOADER => lucide!(r#"<path d="M21 12a9 9 0 1 1-6.219-8.56"/>"#),
        // lucide: sliders-vertical
        SLIDERS => lucide!(
            r#"<path d="M10 8h4"/><path d="M12 21v-9"/><path d="M12 8V3"/><path d="M17 16h4"/><path d="M19 12V3"/><path d="M19 21v-5"/><path d="M3 14h4"/><path d="M5 10V3"/><path d="M5 21v-7"/>"#
        ),
        PLUS => lucide!(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
        BOOK_OPEN => lucide!(
            r#"<path d="M12 7v14"/><path d="M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"/>"#
        ),
        PIP => lucide!(
            r#"<path d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4"/><rect width="10" height="7" x="12" y="13" rx="2"/>"#
        ),
        POPOVER_CARET => {
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 8"><path fill="black" d="M0 0h16l-5.9 6.4a2.84 2.84 0 0 1-4.2 0Z"/></svg>"#
        }
        // lucide: trash-2
        TRASH => lucide!(
            r#"<path d="M3 6h18"/><path d="M8 6V4c0-1 .9-2 2-2h4c1.1 0 2 1 2 2v2"/><path d="m19 6-1 14c-.1 1.1-1 2-2 2H8c-1 0-1.9-.9-2-2L5 6"/><path d="M10 11v6"/><path d="M14 11v6"/>"#
        ),
        SPLIT => {
            lucide!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/>"#)
        }
        // lucide: puzzle
        PUZZLE => lucide!(
            r#"<path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/>"#
        ),
        FOLDER => lucide!(
            r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
        ),
        X => lucide!(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
        CHECK => lucide!(r#"<path d="M20 6 9 17l-5-5"/>"#),
        USER_ROUND => lucide!(r#"<circle cx="12" cy="8" r="5"/><path d="M20 21a8 8 0 0 0-16 0"/>"#),
        HISTORY => lucide!(
            r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"#
        ),
        // lucide: settings
        SETTINGS => lucide!(
            r#"<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/>"#
        ),
        // lucide: bookmark-plus
        BOOKMARK_PLUS => lucide!(
            r#"<path d="M12 7v6"/><path d="M15 10H9"/><path d="M17 3a2 2 0 0 1 2 2v15a1 1 0 0 1-1.496.868l-4.512-2.578a2 2 0 0 0-1.984 0l-4.512 2.578A1 1 0 0 1 5 20V5a2 2 0 0 1 2-2z"/>"#
        ),
        PIN => lucide!(
            r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
        ),
        // lucide: palette (dot fills use `black` instead of `currentColor`; GPUI only
        // reads the alpha mask, so the paint keyword is irrelevant — kept consistent
        // with the file's black-for-coverage convention)
        PALETTE => lucide!(
            r#"<path d="M12 22a1 1 0 0 1 0-20 10 9 0 0 1 10 9 5 5 0 0 1-5 5h-2.25a1.75 1.75 0 0 0-1.4 2.8l.3.4a1.75 1.75 0 0 1-1.4 2.8z"/><circle cx="13.5" cy="6.5" r=".5" fill="black"/><circle cx="17.5" cy="10.5" r=".5" fill="black"/><circle cx="6.5" cy="12.5" r=".5" fill="black"/><circle cx="8.5" cy="7.5" r=".5" fill="black"/>"#
        ),
        GLOBE => lucide!(
            r#"<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>"#
        ),
        EXTERNAL => lucide!(
            r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M10 4v4"/><path d="M2 8h20"/><path d="M6 4v4"/>"#
        ),
        VOLUME_2 => lucide!(
            r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>"#
        ),
        VOLUME_X => lucide!(
            r#"<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><line x1="22" x2="16" y1="9" y2="15"/><line x1="16" x2="22" y1="9" y2="15"/>"#
        ),
        PLAY => lucide!(r#"<polygon points="6 3 20 12 6 21 6 3"/>"#),
        PAUSE => lucide!(
            r#"<rect width="4" height="16" x="6" y="4"/><rect width="4" height="16" x="14" y="4"/>"#
        ),
        SKIP_BACK => lucide!(
            r#"<polygon points="19 20 9 12 19 4 19 20"/><line x1="5" x2="5" y1="19" y2="5"/>"#
        ),
        SKIP_FORWARD => lucide!(
            r#"<polygon points="5 4 15 12 5 20 5 4"/><line x1="19" x2="19" y1="5" y2="19"/>"#
        ),
        MINUS => lucide!(r#"<path d="M5 12h14"/>"#),
        DOWNLOAD => lucide!(
            r#"<path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/>"#
        ),
        SQUARE_LIBRARY => lucide!(
            r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 7v10"/><path d="M11 7v10"/><path d="m15 7 2 10"/>"#
        ),
        PANEL_LEFT => {
            lucide!(r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>"#)
        }
        SEARCH => lucide!(r#"<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>"#),
        // lucide: star (geometry exact; local `fill` renders it solid for the
        // Favorites empty state instead of lucide's outline style)
        CAMERA => lucide!(
            r#"<path d="M13.997 4a2 2 0 0 1 1.76 1.05l.486.9A2 2 0 0 0 18.003 7H20a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2h1.997a2 2 0 0 0 1.759-1.048l.489-.904A2 2 0 0 1 10.004 4z"/><circle cx="12" cy="13" r="3"/>"#
        ),
        MIC => lucide!(
            r#"<path d="M12 19v3"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><rect x="9" y="2" width="6" height="13" rx="3"/>"#
        ),
        MAP_PIN => lucide!(
            r#"<path d="M20 10c0 4.993-5.539 10.193-7.399 11.799a1 1 0 0 1-1.202 0C9.539 20.193 4 14.993 4 10a8 8 0 0 1 16 0"/><circle cx="12" cy="10" r="3"/>"#
        ),
        BELL => lucide!(
            r#"<path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"/>"#
        ),
        CLIPBOARD => lucide!(
            r#"<rect width="8" height="4" x="8" y="2" rx="1" ry="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/>"#
        ),
        SHIELD => lucide!(
            r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#
        ),
        STAR => lucide!(
            r#"<path d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z" fill="black"/>"#
        ),
        LINK => lucide!(
            r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
        ),
        // lucide: share
        SHARE => lucide!(
            r#"<path d="M12 2v13"/><path d="m16 6-4-4-4 4"/><path d="M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8"/>"#
        ),
        // lucide: lock
        TRIANGLE_ALERT => lucide!(
            r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#
        ),
        FILE => lucide!(
            r#"<path d="M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z"/><path d="M14 2v5a1 1 0 0 0 1 1h5"/>"#
        ),
        LOCK => lucide!(
            r#"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#
        ),
        COPY => lucide!(
            r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
        ),
        INFO => {
            lucide!(r#"<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#)
        }
        // lucide: corner-down-left
        CORNER_DOWN_LEFT => {
            lucide!(r#"<path d="M20 4v7a4 4 0 0 1-4 4H4"/><path d="m9 10-5 5 5 5"/>"#)
        }
        ARROW_UP => lucide!(r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#),
        ARROW_DOWN => lucide!(r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#),
        // lucide: ellipsis (published as `more-horizontal` in older lucide releases)
        MORE_HORIZONTAL => lucide!(
            r#"<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>"#
        ),
        PRINTER => lucide!(
            r#"<path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2"/><path d="M6 9V3a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v6"/><rect x="6" y="14" width="12" height="8" rx="1"/>"#
        ),
        CODE_XML => lucide!(
            r#"<path d="m18 16 4-4-4-4"/><path d="m6 8-4 4 4 4"/><path d="m14.5 4-5 16"/>"#
        ),
        COOKIE => lucide!(
            r#"<path d="M12 2a10 10 0 1 0 10 10 4 4 0 0 1-5-5 4 4 0 0 1-5-5"/><path d="M8.5 8.5v.01"/><path d="M16 15.5v.01"/><path d="M12 12v.01"/><path d="M11 17v.01"/><path d="M7 14v.01"/>"#
        ),
        BOOK_CHECK => lucide!(
            r#"<path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H19a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H6.5a1 1 0 0 1 0-5H20"/><path d="m9 9.5 2 2 4-4"/>"#
        ),
        ZOOM_IN => lucide!(
            r#"<circle cx="11" cy="11" r="8"/><line x1="21" x2="16.65" y1="21" y2="16.65"/><line x1="11" x2="11" y1="8" y2="14"/><line x1="8" x2="14" y1="11" y2="11"/>"#
        ),
        SHIELD_ALERT => lucide!(
            r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="M12 8v4"/><path d="M12 16h.01"/>"#
        ),
        _ => return None,
    })
}

// =============================================================================
// Asset source
// =============================================================================

/// Serves the chrome icon set to GPUI's SVG renderer from in-binary strings.
/// Register once at app construction: `.with_assets(IconAssets)`.
///
/// Resolves paths shaped `icons/<name>.svg` (the form [`icon`] emits); anything
/// else returns `Ok(None)` so an unregistered path just renders blank rather
/// than erroring.
pub struct IconAssets;

impl AssetSource for IconAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let svg = if let Some(name) = path
            .strip_prefix("icons/")
            .and_then(|rest| rest.strip_suffix(".svg"))
        {
            markup(name)
        } else if let Some(name) = path
            .strip_prefix("phosphor/")
            .and_then(|rest| rest.strip_suffix(".svg"))
        {
            crate::generated::space_icons::svg(name)
        } else {
            None
        };
        Ok(svg.map(|svg| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

// =============================================================================
// Element helper
// =============================================================================

/// A themed line icon. Pass a name const (e.g. [`CHEVRON_LEFT`]), a square
/// `size` (16px is the chrome default), and a theme color token.
///
/// Returns the concrete [`Svg`] so callers can keep chaining — notably
/// `.group_hover(group, |s| s.text_color(hover))` to brighten with a parent
/// button's hover state (the svg does not inherit cascaded text color, so the
/// recolor must refine the svg's own style).
pub fn icon(name: &str, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(size)
        .flex_none()
        .text_color(color)
}

pub fn space_icon(name: &str, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(format!("phosphor/{name}.svg"))
        .size(size)
        .flex_none()
        .text_color(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_icon_has_markup() {
        for name in [
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
            CHEVRON_DOWN,
            ROTATE_CW,
            SLIDERS,
            PLUS,
            X,
            BOOKMARK_PLUS,
            PIN,
            PALETTE,
            LINK,
            GLOBE,
            VOLUME_2,
            VOLUME_X,
            DOWNLOAD,
            SQUARE_LIBRARY,
            FOLDER,
            CAMERA,
            MIC,
            MAP_PIN,
            BELL,
            CLIPBOARD,
            SHIELD,
            LOCK,
            TRIANGLE_ALERT,
            FILE,
            PRINTER,
            CODE_XML,
            COOKIE,
            BOOK_CHECK,
            ZOOM_IN,
            SHIELD_ALERT,
        ] {
            let svg = markup(name).unwrap_or_else(|| panic!("missing markup for {name}"));
            assert!(svg.starts_with("<svg"), "{name} is not an svg document");
            assert!(svg.ends_with("</svg>"), "{name} svg is not closed");
        }
    }

    #[test]
    fn call_site_chain_compiles() {
        // Mirrors the exact composition the frame.rs/components.rs patches use:
        // a themed icon inside a grouped button, brightening via group_hover.
        use gpui::{InteractiveElement, ParentElement, Styled, div, px};
        let color = gpui::hsla(0.0, 0.0, 0.5, 1.0);
        let _button = div().group("icon-btn").size(px(28.0)).child(
            icon(CHEVRON_LEFT, px(16.0), color)
                .group_hover("icon-btn", move |s| s.text_color(color)),
        );
    }

    #[test]
    fn asset_source_resolves_icon_paths() {
        let assets = IconAssets;
        assert!(assets.load("icons/plus.svg").unwrap().is_some());
        assert!(assets.load("phosphor/house.svg").unwrap().is_some());
        assert!(assets.load("icons/unknown.svg").unwrap().is_none());
        assert!(assets.load("phosphor/unknown.svg").unwrap().is_none());
        assert!(assets.load("noise.png").unwrap().is_none());
    }
}
