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
//! refining the svg's own `text_color` (see `components::icon_button`, which
//! drives it via `group_hover`).
//!
//! ## Source
//! Path geometry is from [lucide.dev](https://lucide.dev) icons (MIT licensed):
//! a 24x24 viewBox, 2px stroke, round caps/joins — the canonical lucide line
//! style. Kept as literal strings so the whole set is self-contained.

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
/// `⛨` — site settings.
pub const SLIDERS: &str = "sliders";
/// `+` — new tab, new space.
pub const PLUS: &str = "plus";
/// `✕` — close tab.
pub const X: &str = "x";
/// `✓` — mark reading-list entry read/unread.
pub const CHECK: &str = "check";
/// `🗒` — Notes section rows, capture-panel kicker, palette command.
pub const STICKY_NOTE: &str = "sticky-note";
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
/// Favicon fallback when a tab has no bitmap.
pub const GLOBE: &str = "globe";

/// app-window — "this tab is active in another window" indicator.
pub const EXTERNAL: &str = "app-window";

/// 🔊 — tab is playing audio (click to mute).
pub const VOLUME_2: &str = "volume-2";
/// 🔇 — tab is muted (click to unmute).
pub const VOLUME_X: &str = "volume-x";

/// ⬇ — active download indicator (pill above the spaces rail).
pub const DOWNLOAD: &str = "download";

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
        CHEVRON_RIGHT => lucide!(r#"<path d="m9 18 6-6-6-6"/>"#),
        CHEVRON_DOWN => lucide!(r#"<path d="m6 9 6 6 6-6"/>"#),
        ROTATE_CW => {
            lucide!(r#"<path d="M21 12a9 9 0 1 1-6.219-8.56"/><path d="M21 3v6h-6"/>"#)
        }
        SLIDERS => lucide!(
            r#"<line x1="21" x2="14" y1="4" y2="4"/><line x1="10" x2="3" y1="4" y2="4"/><line x1="21" x2="12" y1="12" y2="12"/><line x1="8" x2="3" y1="12" y2="12"/><line x1="21" x2="16" y1="20" y2="20"/><line x1="12" x2="3" y1="20" y2="20"/><line x1="14" x2="14" y1="2" y2="6"/><line x1="8" x2="8" y1="10" y2="14"/><line x1="16" x2="16" y1="18" y2="22"/>"#
        ),
        PLUS => lucide!(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#),
        BOOK_OPEN => lucide!(
            r#"<path d="M12 7v14"/><path d="M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"/>"#
        ),
        PIP => lucide!(
            r#"<path d="M21 9V6a2 2 0 0 0-2-2H4a2 2 0 0 0-2 2v10c0 1.1.9 2 2 2h4"/><rect width="10" height="7" x="12" y="13" rx="2"/>"#
        ),
        SPLIT => lucide!(
            r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M12 3v18"/>"#
        ),
        PUZZLE => lucide!(
            r#"<path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-.474-1.68 2.5 2.5 0 1 1-3.015 3.014 1 1 0 0 0-1.68-.474l-1.682-1.683a2.414 2.414 0 0 1 0-3.414L3.36 13.68a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.015-3.014 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/>"#
        ),
        X => lucide!(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#),
        CHECK => lucide!(r#"<path d="M20 6 9 17l-5-5"/>"#),
        STICKY_NOTE => lucide!(
            r#"<path d="M16 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h11l5-5V5a2 2 0 0 0-2-2Z"/><path d="M15 21v-5a1 1 0 0 1 1-1h5"/>"#
        ),
        USER_ROUND => lucide!(
            r#"<circle cx="12" cy="8" r="5"/><path d="M20 21a8 8 0 0 0-16 0"/>"#
        ),
        HISTORY => lucide!(
            r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>"#
        ),
        SETTINGS => lucide!(
            r#"<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>"#
        ),
        BOOKMARK_PLUS => lucide!(
            r#"<path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2Z"/><line x1="12" x2="12" y1="7" y2="13"/><line x1="15" x2="9" y1="10" y2="10"/>"#
        ),
        PIN => lucide!(
            r#"<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#
        ),
        PALETTE => lucide!(
            r#"<circle cx="13.5" cy="6.5" r=".5" fill="black"/><circle cx="17.5" cy="10.5" r=".5" fill="black"/><circle cx="8.5" cy="7.5" r=".5" fill="black"/><circle cx="6.5" cy="12.5" r=".5" fill="black"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>"#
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
        MINUS => lucide!(r#"<path d="M5 12h14"/>"#),
        DOWNLOAD => lucide!(
            r#"<path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/>"#
        ),
        PANEL_LEFT => lucide!(
            r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>"#
        ),
        SEARCH => lucide!(
            r#"<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>"#
        ),
        STAR => lucide!(
            r#"<path d="M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z" fill="black"/>"#
        ),
        LINK => lucide!(
            r#"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"#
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
        let name = path
            .strip_prefix("icons/")
            .and_then(|rest| rest.strip_suffix(".svg"));
        Ok(name
            .and_then(markup)
            .map(|svg| Cow::Borrowed(svg.as_bytes())))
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
        assert!(assets.load("icons/unknown.svg").unwrap().is_none());
        assert!(assets.load("noise.png").unwrap().is_none());
    }
}
