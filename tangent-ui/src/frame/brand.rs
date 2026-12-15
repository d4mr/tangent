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
            (COPY, include_bytes!("../../assets/brand/instrument-sans.ttf")),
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
    static STICKER: Bitmap = Bitmap::from_png(include_bytes!("../../assets/brand/sticker.png")).expect("Tangent sticker");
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
        .child(display("Welcome to", size).ink(Paint::rgb8(247, 236, 220)).decorative())
        .child(
            STICKER.with(|art| image(art))
                .key("welcome-wordmark")
                // Centre the letter bodies on the serif baseline. The
                // sticker's box also includes the g descender and keyline.
                .size(4.04 * size, 1.30 * size)
                .translate(0., size * 0.09)
                .decorative(),
        )
}
