// Some colors are reserved for future use
#![allow(dead_code)]

use gpui::Rgba;

/// Color palette for Tangent
pub struct Colors;

impl Colors {
    // Background colors
    pub fn bg_primary() -> Rgba {
        rgba(0x1a1a1aff)
    }

    pub fn bg_secondary() -> Rgba {
        rgba(0x242424ff)
    }

    pub fn bg_tertiary() -> Rgba {
        rgba(0x2e2e2eff)
    }

    pub fn bg_hover() -> Rgba {
        rgba(0x3a3a3aff)
    }

    pub fn bg_active() -> Rgba {
        rgba(0x444444ff)
    }

    // Text colors
    pub fn text_primary() -> Rgba {
        rgba(0xffffffff)
    }

    pub fn text_secondary() -> Rgba {
        rgba(0xb3b3b3ff)
    }

    pub fn text_muted() -> Rgba {
        rgba(0x666666ff)
    }

    // Accent colors
    pub fn accent() -> Rgba {
        rgba(0x5c7cffff)
    }

    pub fn accent_hover() -> Rgba {
        rgba(0x7b96ffff)
    }

    // Border
    pub fn border() -> Rgba {
        rgba(0x3a3a3aff)
    }

    pub fn border_subtle() -> Rgba {
        rgba(0x2a2a2aff)
    }
}

fn rgba(hex: u32) -> Rgba {
    let r = ((hex >> 24) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let b = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let a = (hex & 0xFF) as f32 / 255.0;
    Rgba { r, g, b, a }
}
