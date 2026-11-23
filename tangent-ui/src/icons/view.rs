//! The icon set as GPUI elements and a GPUI asset source.

use std::borrow::Cow;

use gpui::{AssetSource, Pixels, Result, SharedString, Styled, Svg, svg};

use super::markup;
use crate::ui_types::Hsla;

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
    use super::super::CHEVRON_LEFT;
    use super::*;

    #[test]
    fn call_site_chain_compiles() {
        // Mirrors the exact composition the frame.rs/components.rs patches use:
        // a themed icon inside a grouped button, brightening via group_hover.
        use gpui::{InteractiveElement, ParentElement, Styled, div, px};
        let color = crate::ui_types::hsla(0.0, 0.0, 0.5, 1.0);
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
