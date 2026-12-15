//! Brand type is local to Tangent's overlay. Controls inherit the native UI
//! font, including when they sit inside onboarding.
use secant::prelude::*;
use secant::vector::Icon;

const DISPLAY: &str = "Tangent Display";
const COPY: &str = "Tangent Copy";

pub(super) fn ui(theme: ThemeSpec, root: impl Fn(&mut Cx) -> El + 'static) -> Ui {
    Ui::new_with_fonts(
        theme,
        root,
        &[
            (DISPLAY, include_bytes!("../../assets/brand/fraunces.ttf")),
            (
                COPY,
                include_bytes!("../../assets/brand/instrument-sans.ttf"),
            ),
        ],
    )
    .expect("valid bundled Tangent typefaces")
}

pub(super) fn display(label: &str, size: f32) -> El {
    text(label)
        .font(Font::Family(DISPLAY))
        .font_size(size)
        .weight(620.)
        .letter_spacing(-0.034 * size)
        .line_height(1.14)
}

pub(super) fn copy(label: &str) -> El {
    text(label).font(Font::Family(COPY)).weight(500.)
}

thread_local! {
    static WORD: Icon = Icon::from_svg(include_str!("../../assets/brand/wordmark.svg")).expect("Tangent wordmark");
    // Only the soft shadow is pre-rendered. Its alpha follows the SVG paper.
    static STICKER_SHADOW: Bitmap = Bitmap::from_png(include_bytes!("../../assets/brand/sticker-shadow.png")).expect("Tangent sticker shadow");
    // Secant tints an icon as a unit. Keep the paper and lettering in the
    // same view box so they scale together at every display density.
    static STICKER: (Icon, Icon) = {
        let art = Icon::from_svg(include_str!("../../assets/brand/sticker.svg")).expect("Tangent sticker");
        let (paper, letters) = art.shapes().split_first().expect("sticker backing");
        (Icon::new(art.view(), vec![paper.clone()]), Icon::new(art.view(), letters.to_vec()))
    };
}

// These marks accompany an accessible emblem or an explicitly labelled
// sentence. Avoid a second reading of the name.
pub(super) fn wordmark(height: f32) -> El {
    WORD.with(|word| icon(word))
        .key("brand-wordmark")
        .size(3.4 * height, height)
        .ink(Ink::Primary)
        .decorative()
}

pub(super) fn welcome(size: f32) -> El {
    row()
        .key("welcome-title")
        .role(Role::Image)
        .label("Welcome to Tangent")
        .align(Align::Center)
        .gap(size * 0.2)
        .child(
            display("Welcome to", size)
                .ink(Paint::rgb8(247, 236, 220))
                .decorative(),
        )
        .child(
            STICKER
                .with(|(paper, letters)| {
                    stack()
                        .child(STICKER_SHADOW.with(|shadow| {
                            image(shadow)
                                .inset(-0.64 * size)
                                .pass_through()
                                .decorative()
                        }))
                        .child(
                            icon(paper)
                                .inset(0.)
                                .ink(Paint::rgb8(251, 250, 246))
                                .decorative(),
                        )
                        .child(
                            icon(letters)
                                .inset(0.)
                                .ink(Paint::rgb8(71, 80, 190))
                                .decorative(),
                        )
                })
                .key("welcome-wordmark")
                // Centre the letter bodies on the serif baseline. The
                // sticker's box also includes the g descender and keyline.
                .size(4.04 * size, 1.30 * size)
                .translate(0., size * 0.09)
                .decorative(),
        )
}

#[test]
fn sticker_paper_is_one_closed_contour() {
    use secant::vector::{Draw, Seg, Shape};

    fn solid_outline(shape: &Shape) -> bool {
        matches!(shape.draw, Draw::Fill { .. })
            && matches!(shape.segs.as_slice(), [Seg::Move(_), inner @ .., Seg::Close]
                if !inner.iter().any(|seg| matches!(seg, Seg::Move(_) | Seg::Close)))
    }

    // A single SVG path can still contain a cutout in a letter.
    let cutout =
        Icon::from_svg(r#"<svg viewBox="0 0 10 10"><path d="M0 0H10V10H0Z M3 3V7H7V3Z"/></svg>"#)
            .unwrap();
    assert!(!solid_outline(&cutout.shapes()[0]));
    STICKER.with(|(paper, letters)| {
        assert!(solid_outline(&paper.shapes()[0]));
        assert!(!letters.shapes().is_empty());
    });
}

#[test]
fn sticker_shadow_darkens_without_clipping() {
    STICKER_SHADOW.with(|shadow| {
        let width = shadow.width() as usize;
        let height = shadow.height() as usize;
        let mut visible = false;
        for (i, pixel) in shadow.pixels().chunks_exact(4).enumerate() {
            if pixel[3] == 0 {
                continue;
            }
            // A tinted pixel can lighten the darkest areas of the sky.
            assert_eq!(&pixel[..3], &[0, 0, 0]);
            assert!((1..width - 1).contains(&(i % width)));
            assert!((1..height - 1).contains(&(i / width)));
            visible = true;
        }
        assert!(visible);
    });
}
