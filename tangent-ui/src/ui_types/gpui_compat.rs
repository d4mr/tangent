//! Every conversion between the chrome's value types and GPUI's, for the GPUI
//! host views that remain. Nothing outside those views depends on this file;
//! removing GPUI removes it and its `mod` line in `ui_types.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

use super::{Bounds, BoxShadow, Hsla, Pixels, PngImage, Point, Rgba, Size, TouchPhase};
use crate::theme::FrameSlice;

/// The color space every frame gradient interpolates in: the one
/// `theme::mix_oklab` mirrors on the CPU.
pub(crate) const GRADIENT_SPACE: gpui::ColorSpace = gpui::ColorSpace::Oklab;

impl From<Hsla> for gpui::Hsla {
    fn from(color: Hsla) -> Self {
        gpui::Hsla { h: color.h, s: color.s, l: color.l, a: color.a }
    }
}

impl From<gpui::Hsla> for Hsla {
    fn from(color: gpui::Hsla) -> Self {
        Hsla { h: color.h, s: color.s, l: color.l, a: color.a }
    }
}

impl From<Rgba> for gpui::Rgba {
    fn from(color: Rgba) -> Self {
        gpui::Rgba { r: color.r, g: color.g, b: color.b, a: color.a }
    }
}

impl From<gpui::Rgba> for Rgba {
    fn from(color: gpui::Rgba) -> Self {
        Rgba { r: color.r, g: color.g, b: color.b, a: color.a }
    }
}

impl From<Hsla> for gpui::Fill {
    fn from(color: Hsla) -> Self {
        gpui::Hsla::from(color).into()
    }
}

impl From<Hsla> for gpui::Background {
    fn from(color: Hsla) -> Self {
        gpui::Hsla::from(color).into()
    }
}

impl From<Rgba> for gpui::Hsla {
    fn from(color: Rgba) -> Self {
        gpui::Rgba::from(color).into()
    }
}

impl From<Rgba> for gpui::Fill {
    fn from(color: Rgba) -> Self {
        gpui::Rgba::from(color).into()
    }
}

impl From<Rgba> for gpui::Background {
    fn from(color: Rgba) -> Self {
        gpui::Rgba::from(color).into()
    }
}

impl From<FrameSlice> for gpui::Background {
    fn from(slice: FrameSlice) -> Self {
        match slice {
            FrameSlice::Solid(color) => color.into(),
            FrameSlice::Gradient([(color0, p0), (color1, p1)]) => gpui::linear_gradient(
                180.0,
                gpui::linear_color_stop(color0, p0),
                gpui::linear_color_stop(color1, p1),
            )
            .color_space(GRADIENT_SPACE),
        }
    }
}

impl From<FrameSlice> for gpui::Fill {
    fn from(slice: FrameSlice) -> Self {
        gpui::Background::from(slice).into()
    }
}

impl From<Pixels> for gpui::Pixels {
    fn from(length: Pixels) -> Self {
        gpui::px(length.as_f32())
    }
}

impl From<gpui::Pixels> for Pixels {
    fn from(length: gpui::Pixels) -> Self {
        super::px(f32::from(length))
    }
}

impl From<Pixels> for gpui::Length {
    fn from(length: Pixels) -> Self {
        gpui::Pixels::from(length).into()
    }
}

impl From<Pixels> for gpui::DefiniteLength {
    fn from(length: Pixels) -> Self {
        gpui::Pixels::from(length).into()
    }
}

impl From<Pixels> for gpui::AbsoluteLength {
    fn from(length: Pixels) -> Self {
        gpui::Pixels::from(length).into()
    }
}

impl From<Point<Pixels>> for gpui::Point<gpui::Pixels> {
    fn from(point: Point<Pixels>) -> Self {
        gpui::point(point.x.into(), point.y.into())
    }
}

impl From<gpui::Point<gpui::Pixels>> for Point<Pixels> {
    fn from(point: gpui::Point<gpui::Pixels>) -> Self {
        super::point(point.x.into(), point.y.into())
    }
}

impl From<Size<Pixels>> for gpui::Size<gpui::Pixels> {
    fn from(size: Size<Pixels>) -> Self {
        gpui::size(size.width.into(), size.height.into())
    }
}

impl From<gpui::Size<gpui::Pixels>> for Size<Pixels> {
    fn from(size: gpui::Size<gpui::Pixels>) -> Self {
        super::size(size.width.into(), size.height.into())
    }
}

impl From<Bounds<Pixels>> for gpui::Bounds<gpui::Pixels> {
    fn from(bounds: Bounds<Pixels>) -> Self {
        gpui::Bounds::new(bounds.origin.into(), bounds.size.into())
    }
}

impl From<gpui::Bounds<gpui::Pixels>> for Bounds<Pixels> {
    fn from(bounds: gpui::Bounds<gpui::Pixels>) -> Self {
        Bounds::new(bounds.origin.into(), bounds.size.into())
    }
}

impl From<TouchPhase> for gpui::TouchPhase {
    fn from(phase: TouchPhase) -> Self {
        match phase {
            TouchPhase::Started => gpui::TouchPhase::Started,
            TouchPhase::Moved => gpui::TouchPhase::Moved,
            TouchPhase::Ended => gpui::TouchPhase::Ended,
            TouchPhase::Cancelled => gpui::TouchPhase::Cancelled,
        }
    }
}

impl From<gpui::TouchPhase> for TouchPhase {
    fn from(phase: gpui::TouchPhase) -> Self {
        match phase {
            gpui::TouchPhase::Started => TouchPhase::Started,
            gpui::TouchPhase::Moved => TouchPhase::Moved,
            gpui::TouchPhase::Ended => TouchPhase::Ended,
            gpui::TouchPhase::Cancelled => TouchPhase::Cancelled,
        }
    }
}

impl From<BoxShadow> for gpui::BoxShadow {
    fn from(shadow: BoxShadow) -> Self {
        gpui::BoxShadow {
            color: shadow.color.into(),
            offset: shadow.offset.into(),
            blur_radius: shadow.blur_radius.into(),
            spread_radius: shadow.spread_radius.into(),
            inset: shadow.inset,
        }
    }
}

/// A theme's shadows for GPUI's `.shadow(..)`.
pub fn gpui_shadows(shadows: Vec<BoxShadow>) -> Vec<gpui::BoxShadow> {
    shadows.into_iter().map(Into::into).collect()
}

thread_local! {
    /// GPUI's image for each live [`PngImage`]. A GPUI `Image` hashes its
    /// bytes when built, so one is built per PNG rather than per render. The
    /// `Weak` pins the allocation, so an address cannot be reused while its
    /// entry stands.
    static GPUI_IMAGES: RefCell<HashMap<usize, (Weak<PngImage>, Arc<gpui::Image>)>> =
        RefCell::new(HashMap::new());
}

/// The GPUI image for `png`, built once for the life of the allocation. Each
/// new image first drops those whose PNG is gone, since they hold a full copy
/// of its bytes.
pub fn gpui_image(png: &Arc<PngImage>) -> Arc<gpui::Image> {
    let key = Arc::as_ptr(png) as usize;
    GPUI_IMAGES.with(|images| {
        let mut images = images.borrow_mut();
        if let Some((_, image)) = images.get(&key) {
            return image.clone();
        }
        images.retain(|_, (held, _)| held.strong_count() > 0);
        let image = Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.bytes().to_vec()));
        images.insert(key, (Arc::downgrade(png), image.clone()));
        image
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_types::{black, hsla, point, px, rgb, rgba, size, transparent_black, white};

    fn gpui_color(color: Hsla) -> gpui::Hsla {
        gpui::Hsla { h: color.h, s: color.s, l: color.l, a: color.a }
    }

    fn same_bits(ours: Hsla, theirs: gpui::Hsla) -> bool {
        [ours.h, ours.s, ours.l, ours.a].map(f32::to_bits) == [theirs.h, theirs.s, theirs.l, theirs.a].map(f32::to_bits)
    }

    /// Every color operation against GPUI's own, over a grid that crosses
    /// each hue sextant, the lightness extremes and the alpha edge cases.
    #[test]
    fn colors_match_gpui_bit_for_bit() {
        let steps = [0.0, 0.08, 1.0 / 6.0, 0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0, 0.75, 5.0 / 6.0, 0.97, 1.0];
        let alphas = [0.0, 0.003, 0.25, 0.5, 0.999, 1.0];
        let mut grid = Vec::new();
        for h in steps {
            for s in [0.0, 0.33, 1.0] {
                for l in [0.0, 0.2, 0.5, 0.8, 1.0] {
                    for a in alphas {
                        grid.push(hsla(h, s, l, a));
                    }
                }
            }
        }
        for &color in &grid {
            let theirs = gpui_color(color);
            let (ours_rgb, their_rgb) = (color.to_rgb(), theirs.to_rgb());
            assert_eq!(
                [ours_rgb.r, ours_rgb.g, ours_rgb.b, ours_rgb.a].map(f32::to_bits),
                [their_rgb.r, their_rgb.g, their_rgb.b, their_rgb.a].map(f32::to_bits),
                "{color:?}"
            );
            assert!(same_bits(Hsla::from(ours_rgb), gpui::Hsla::from(their_rgb)), "{color:?}");
            assert!(same_bits(color.alpha(0.4), theirs.alpha(0.4)));
            assert!(same_bits(color.opacity(0.4), theirs.opacity(0.4)));
            assert!(same_bits(color.grayscale(), theirs.grayscale()));
        }
        for &base in grid.iter().step_by(17) {
            for &over in grid.iter().step_by(23) {
                assert!(same_bits(base.blend(over), gpui_color(base).blend(gpui_color(over))), "{base:?} {over:?}");
            }
        }
    }

    #[test]
    fn hex_constructors_and_named_colors_match_gpui() {
        for hex in [0u32, 0x12345678, 0x80FF00CC, 0xFFFFFFFF] {
            let (ours, theirs) = (rgba(hex), gpui::rgba(hex));
            assert_eq!([ours.r, ours.g, ours.b, ours.a], [theirs.r, theirs.g, theirs.b, theirs.a]);
            let (ours, theirs) = (rgb(hex), gpui::rgb(hex));
            assert_eq!([ours.r, ours.g, ours.b, ours.a], [theirs.r, theirs.g, theirs.b, theirs.a]);
        }
        assert!(same_bits(black(), gpui::black()));
        assert!(same_bits(white(), gpui::white()));
        assert!(same_bits(transparent_black(), gpui::transparent_black()));
        assert!(same_bits(hsla(1.4, -0.2, 0.5, 2.0), gpui::hsla(1.4, -0.2, 0.5, 2.0)));
    }

    #[test]
    fn pixels_order_and_print_like_gpui() {
        assert_eq!(format!("{:?}", px(1.5)), format!("{:?}", gpui::px(1.5)));
        assert_eq!(format!("{}", px(-2.0)), format!("{}", gpui::px(-2.0)));
        assert_eq!(format!("{:?}", size(px(3.0), px(4.0))), format!("{:?}", gpui::size(gpui::px(3.0), gpui::px(4.0))));
        // Equal under `==`, ordered under `total_cmp`: both halves are GPUI's.
        assert_eq!(px(0.0), px(-0.0));
        assert_eq!(px(0.0).cmp(&px(-0.0)), gpui::px(0.0).cmp(&gpui::px(-0.0)));
        assert_eq!(px(7.0) / px(2.0), gpui::px(7.0) / gpui::px(2.0));
    }

    #[test]
    fn values_survive_the_round_trip() {
        let color = hsla(0.61, 0.92, 0.46, 0.5);
        assert_eq!(Hsla::from(gpui::Hsla::from(color)), color);
        let bounds = Bounds::new(point(px(1.5), px(-2.0)), size(px(30.0), px(40.25)));
        assert_eq!(Bounds::from(gpui::Bounds::from(bounds)), bounds);
        for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended, TouchPhase::Cancelled] {
            assert_eq!(TouchPhase::from(gpui::TouchPhase::from(phase)), phase);
        }
    }

    #[test]
    fn one_png_builds_one_gpui_image() {
        let png = Arc::new(PngImage::from_bytes(vec![1, 2, 3]));
        let first = gpui_image(&png);
        assert!(Arc::ptr_eq(&first, &gpui_image(&png)));
        assert_eq!(first.bytes, vec![1, 2, 3]);
    }

    /// A frame gradient keeps its stops and the Oklab contract through the
    /// conversion, the one place a `FrameSlice` becomes a GPUI fill.
    #[test]
    fn a_frame_gradient_converts_under_the_contract() {
        let (c0, c1) = (hsla(0.1, 0.5, 0.5, 1.0), hsla(0.7, 0.5, 0.4, 1.0));
        let expected = gpui::linear_gradient(
            180.0,
            gpui::linear_color_stop(gpui::Hsla::from(c0), -0.25),
            gpui::linear_color_stop(gpui::Hsla::from(c1), 1.5),
        )
        .color_space(GRADIENT_SPACE);
        assert_eq!(gpui::Background::from(FrameSlice::Gradient([(c0, -0.25), (c1, 1.5)])), expected);
    }
}
