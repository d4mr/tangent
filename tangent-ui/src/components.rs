//! Stateless UI primitives for the browser chrome.
//!
//! Every builder takes a [`&Theme`](crate::theme::Theme) and styles itself
//! ONLY from tokens — no literal colors here (that discipline is the design
//! system). Builders return `Div`/`Stateful<Div>` so callers can keep
//! composing: add children, chain listeners (`cx.listener(...)`), position.
//! Interaction events the host consumes are typed
//! [`crate::host_event::HostEvent`] values (see include/tangent_gpui.h),
//! emitted by the frame modules via `BrowserFrame::emit`.

use crate::ui_types::{Hsla, Pixels};

use crate::theme::Theme;

// =============================================================================
// Overlay / menu primitives
// =============================================================================

/// The glass recipe [`menu_surface`] paints, factored out so the worst-case
/// contrast test composites EXACTLY what the surface renders.
pub(crate) struct MenuGlass {
    /// Surface tint (source-over, on top of the graded blur).
    pub tint: Hsla,
    /// Saturation multiplier for the blurred backdrop.
    pub saturation: f32,
    /// Linear-space luminance range the blurred backdrop is compressed into.
    pub luma_min: f32,
    pub luma_max: f32,
}

impl MenuGlass {
    /// The material over a flat `backdrop`, which blurs to itself: the
    /// shader's grade (`fs_backdrop_blur`: saturation, then the luma range,
    /// in linear light) under the tint. Glass drawn as a plain fill (the site
    /// menu's beak over the top bar) reads as the panel beside it.
    pub(crate) fn over(&self, backdrop: Hsla) -> Hsla {
        use crate::oklch::{linear_to_srgb, srgb_to_linear};
        let bg = crate::ui_types::Rgba::from(backdrop);
        let lin = [bg.r, bg.g, bg.b].map(srgb_to_linear);
        let luma = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        let target = self.luma_min + (self.luma_max - self.luma_min) * luma;
        let [r, g, b] = lin.map(|c| {
            let c = luma + (c - luma) * self.saturation;
            linear_to_srgb((if target < luma { c * target / luma.max(1e-4) } else { c + target - luma }).clamp(0.0, 1.0))
        });
        Hsla::from(crate::ui_types::Rgba { r, g, b, a: 1.0 }).blend(self.tint)
    }
}

/// Linear-luminance clamp ranges used by the dark and light menu materials.
/// Theme resolution uses the dangerous pole of the matching range to derive
/// the single-knob palette curve's endpoint minimum.
pub(crate) const MENU_GLASS_LUMA_DARK: (f32, f32) = (0.015, 0.14);
pub(crate) const MENU_GLASS_LUMA_LIGHT: (f32, f32) = (0.50, 0.88);

/// How much of the backdrop the one glass material lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlassWeight {
    /// Menus, pickers and popovers.
    Regular,
    /// The command bar: a large panel over arbitrary page content, darker
    /// (or milkier) so nothing behind it resolves even at a glance.
    Dense,
}

/// Resolve the glass recipe for the theme's appearance (keyed off the
/// palette tint's luminance, as the old recipe was). Values are documented
/// on [`menu_surface`].
pub(crate) fn menu_glass(theme: &Theme, weight: GlassWeight) -> MenuGlass {
    // The tint alpha is theme-resolved (`Theme::palette_tint_alpha`): the
    // baseline recipe values (0.62 dark / 0.55 light) eased toward the fixed
    // endpoint derived from the one Glass knob. That endpoint incorporates
    // the contrast minimum at this shader's luma-clamped pole; there is no
    // live per-theme alpha clamp.
    let light = crate::theme::relative_luminance(theme.palette_bg) >= 0.5;
    let dense = weight == GlassWeight::Dense;
    let tint_alpha = if dense {
        (theme.palette_tint_alpha + 0.14).min(0.9)
    } else {
        theme.palette_tint_alpha
    };
    if light {
        MenuGlass {
            tint: theme.palette_bg.alpha(tint_alpha),
            saturation: 1.6,
            luma_min: if dense { 0.62 } else { MENU_GLASS_LUMA_LIGHT.0 },
            luma_max: MENU_GLASS_LUMA_LIGHT.1,
        }
    } else {
        MenuGlass {
            tint: theme.palette_bg.alpha(tint_alpha),
            saturation: 1.8,
            luma_min: MENU_GLASS_LUMA_DARK.0,
            luma_max: if dense { 0.08 } else { MENU_GLASS_LUMA_DARK.1 },
        }
    }
}

/// The hero field's height: the command bar's, History's and Landing's.
pub const FIELD_HEIGHT: f32 = 50.0;

/// What you type where you go: Landing's field, the command bar, History.
pub fn field_text(theme: &Theme) -> Pixels {
    (theme.text.palette_input * 1.25).into()
}

/// The ONE row height every menu and result list uses (the command bar,
/// History, the profile and filter menus): one step up from a sidebar row
/// (28pt, 12pt), comfortable but tight. Buttons and fields in a panel stand at
/// the same height ([`BUTTON_HEIGHT`]).
pub const MENU_ROW_HEIGHT: f32 = 34.0;

/// Every button and compact field: a row's height, so a form's fields, its
/// buttons and the menus around them share one measure.
pub const BUTTON_HEIGHT: f32 = MENU_ROW_HEIGHT;

/// Menu row label size, a step up from `text.sidebar_row` (12px): the menu is a
/// focal surface, not chrome furniture, and 13px reads confident at this row
/// height.
pub const MENU_ROW_TEXT: f32 = 13.0;

// =============================================================================
// Rows, buttons, headers
// =============================================================================

/// A [`row_control`]'s square: a sidebar row's trailing slot holds one.
pub const ROW_CONTROL_SIZE: f32 = 18.0;

// =============================================================================
// Tab drag-reorder
// =============================================================================

// =============================================================================
// Favorites tiles
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // --- menu_surface worst-case composite contrast -------------------------
    //
    // Mirrors the render pipeline for a UNIFORM backdrop (blur of a constant
    // is that constant, and the shader's saturation mix is a no-op on gray):
    // linear-space luma compression into the recipe's [min, max]
    // (the backdrop-blur shader), conversion back to
    // sRGB, then the tint source-over in sRGB space (how quads blend into
    // the framebuffer).

    fn srgb_to_linear(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn hsla_to_rgb(color: Hsla) -> [f32; 3] {
        let c = (1.0 - (2.0 * color.l - 1.0).abs()) * color.s;
        let h6 = color.h * 6.0;
        let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
        let m = color.l - c / 2.0;
        let (r, g, b) = match h6 as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        [r + m, g + m, b + m]
    }

    fn wcag_luminance(rgb: [f32; 3]) -> f32 {
        0.2126 * srgb_to_linear(rgb[0])
            + 0.7152 * srgb_to_linear(rgb[1])
            + 0.0722 * srgb_to_linear(rgb[2])
    }

    fn contrast_ratio(a: f32, b: f32) -> f32 {
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Composite the glass over a uniform gray backdrop (sRGB `pole`),
    /// returning the surface's sRGB color.
    fn glass_composite(glass: &MenuGlass, pole: f32) -> [f32; 3] {
        hsla_to_rgb(glass.over(crate::ui_types::hsla(0.0, 0.0, pole, 1.0)))
    }

    #[test]
    fn menu_glass_survives_hostile_backdrops() {
        let themes = [
            Theme::default_dark(),
            Theme::resolve(&crate::theme::SpaceTheme::preset_sand()),
        ];
        for (theme, weight) in themes
            .iter()
            .flat_map(|t| [(t, GlassWeight::Regular), (t, GlassWeight::Dense)])
        {
            let glass = menu_glass(theme, weight);
            let dark_glass = crate::theme::relative_luminance(theme.palette_bg) < 0.5;
            for (label, ink) in [
                ("text_primary", theme.text_primary),
                ("text_secondary", theme.text_secondary),
            ] {
                let text = wcag_luminance(hsla_to_rgb(ink));
                for pole in [0.0, 1.0] {
                    let surface = wcag_luminance(glass_composite(&glass, pole));
                    let ratio = contrast_ratio(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{label} {ratio:.2}:1 on {} glass over pole {pole}",
                        if dark_glass { "dark" } else { "light" },
                    );
                }
            }
            // The material must also stay convincingly on its own pole in
            // the worst case (the "washed-out gray mush" regression guard):
            // dark glass over a WHITE page, light glass over a BLACK page.
            let hostile = if dark_glass { 1.0 } else { 0.0 };
            let worst = glass_composite(&glass, hostile);
            let mean = (worst[0] + worst[1] + worst[2]) / 3.0;
            if dark_glass {
                assert!(mean < 0.35, "dark glass washed out over white: {mean:.3}");
            } else {
                assert!(mean > 0.75, "light glass swallowed by black: {mean:.3}");
            }
        }
    }
}

#[cfg(test)]
mod grain_tests {
    static GRAIN_1X: &[u8] = include_bytes!("../assets/grain.png");
    static GRAIN_2X: &[u8] = include_bytes!("../assets/grain@2x.png");
    static GRAIN_3X: &[u8] = include_bytes!("../assets/grain@3x.png");
    const GRAIN_TILE_POINTS: f32 = 100.0;

    #[test]
    fn every_grain_asset_is_a_png() {
        for bytes in [GRAIN_1X, GRAIN_2X, GRAIN_3X] {
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        }
    }

    fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
        let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        (w, h)
    }

    #[test]
    fn each_mask_is_one_texel_per_device_pixel() {
        // The whole reason the old grain read as mush: a 256-point tile meant
        // every texel spanned 2x2 device pixels on Retina. Each asset must be
        // exactly the tile size times its scale.
        for (bytes, scale) in [(GRAIN_1X, 1u32), (GRAIN_2X, 2), (GRAIN_3X, 3)] {
            let (w, h) = png_dimensions(bytes);
            let expected = GRAIN_TILE_POINTS as u32 * scale;
            assert_eq!((w, h), (expected, expected), "scale {scale}");
        }
    }

    #[test]
    fn the_three_scales_are_distinct_rasterisations() {
        // A generator bug that wrote the same bytes to all three would still
        // pass the dimension check if the header were patched, and would put
        // a 1x tile on a Retina display -- the exact mush this pass fixed.
        assert_ne!(GRAIN_1X, GRAIN_2X);
        assert_ne!(GRAIN_2X, GRAIN_3X);
        assert_ne!(GRAIN_1X, GRAIN_3X);
        // And each larger scale carries strictly more pixels, so none is a
        // padded copy of a smaller one.
        assert!(GRAIN_2X.len() > GRAIN_1X.len());
        assert!(GRAIN_3X.len() > GRAIN_2X.len());
    }
}

#[cfg(test)]
mod list_row_tests {
    
    use crate::theme::{PRESETS, Theme};

    /// What you type is the largest type in its panel, in every space.
    #[test]
    fn the_field_outranks_its_rows() {
        for preset in PRESETS {
            let theme = Theme::resolve(&preset.space_theme());
            assert!(super::field_text(&theme) > crate::ui_types::px(super::MENU_ROW_TEXT), "{}", preset.name);
        }
    }

}
