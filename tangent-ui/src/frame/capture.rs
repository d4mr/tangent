//! What a tab is capturing, as the chrome says it: a dot on its sidebar row
//! and a pill in the top bar while it is the active tab.
//!
//! The facts are Chromium's (`surfaces::TabCaptureFlags`, read from its
//! `MediaStreamCaptureIndicator`) and cross as `TangentTabInfo.capture_flags`.
//! This module only presents them.

use secant::paint::BorderPlace;
use secant::prelude::*;
use secant_kit::Themed;
use secant_kit::chrome::spacing::{ICON, INDENT, ROW_HEIGHT, ROW_LEAD};
use secant_kit::chrome::{Glyph, glyph};

/// `TANGENT_TAB_CAPTURE_*` (`tangent_gpui.h`).
const CAMERA: u8 = 1;
const MICROPHONE: u8 = 2;
const SCREEN: u8 = 4;
const MIRRORED: u8 = 8;

/// The dot on a tab row's favicon.
const DOT: f32 = 8.0;
/// How far the dot hangs past the favicon's corner.
const DOT_OVERHANG: f32 = 2.0;

/// What one tab is capturing right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Capture(u8);

impl Capture {
    pub(crate) fn new(flags: u8) -> Self {
        Self(flags & (CAMERA | MICROPHONE | SCREEN | MIRRORED))
    }

    #[cfg(test)]
    pub(crate) fn is_active(self) -> bool {
        self.0 != 0
    }

    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    /// The words for assistive technology and the tooltip; `None` when the
    /// tab captures nothing.
    pub(crate) fn label(self) -> Option<String> {
        let mut clauses = Vec::new();
        match (self.has(CAMERA), self.has(MICROPHONE)) {
            (true, true) => clauses.push("using your camera and microphone"),
            (true, false) => clauses.push("using your camera"),
            (false, true) => clauses.push("using your microphone"),
            (false, false) => {}
        }
        if self.has(SCREEN) {
            clauses.push("sharing your screen");
        }
        if self.has(MIRRORED) {
            clauses.push("this tab is being shared");
        }
        let mut words = clauses.join(", ");
        let first = words.get_mut(..1)?;
        first.make_ascii_uppercase();
        Some(words)
    }

    /// One mark per kind of capture, in the order the label names them.
    fn glyphs(self) -> Vec<Glyph> {
        let mut glyphs = Vec::new();
        if self.has(CAMERA) {
            glyphs.push(Glyph::Camera);
        }
        if self.has(MICROPHONE) {
            glyphs.push(Glyph::Mic);
        }
        if self.has(SCREEN | MIRRORED) {
            glyphs.push(Glyph::Share);
        }
        glyphs
    }
}

/// The dot's left and top inside a row at `depth`.
fn dot_origin(depth: u8) -> (f32, f32) {
    (
        ROW_LEAD + INDENT * f32::from(depth) + ICON - DOT + DOT_OVERHANG,
        (ROW_HEIGHT + ICON) / 2.0 - DOT + DOT_OVERHANG,
    )
}

/// The dot's centre inside a row at `depth`.
#[cfg(test)]
pub(super) fn dot_centre(depth: u8) -> (f32, f32) {
    let (left, top) = dot_origin(depth);
    (left + DOT / 2.0, top + DOT / 2.0)
}

/// `row` with the capture dot on its favicon's corner. A tab capturing
/// nothing gets its row back untouched. A tab row is one control to
/// assistive technology, so the words join what the row already says
/// (`says`) in its description. The dot has no press of its own: a press on
/// it is the row's.
pub(super) fn on_row(cx: &Cx, row: El, capture: Capture, depth: u8, says: &[&str]) -> El {
    let Some(label) = capture.label() else {
        return row;
    };
    let description = says
        .iter()
        .copied()
        .chain([label.as_str()])
        .collect::<Vec<_>>()
        .join(", ");
    let theme = cx.kit_theme().clone();
    let (left, top) = dot_origin(depth);
    row.description(description).child(
        el().key("capture")
            .left(left)
            .top(top)
            .size(DOT, DOT)
            .radius(DOT / 2.0)
            .fill(Tok::Accent)
            .border(1.0, Tok::Surface)
            .tooltip(move || secant_kit::tooltip(&theme, label.clone()).layer(Place::TOOLTIP)),
    )
}

/// The top bar's privacy pill for the active tab; `None` when it captures
/// nothing.
pub(super) fn top_bar_pill(cx: &Cx, capture: Capture) -> Option<El> {
    let label = capture.label()?;
    let theme = cx.kit_theme().clone();
    let tip = label.clone();
    let (fill, rim) = (
        Paint::Raw(theme.accent, if theme.dark { 0.30 } else { 0.18 }),
        Paint::Raw(theme.accent, 0.35),
    );
    Some(
        row()
            .key("capture")
            .height(24.0)
            .padding_xy(6.0, 0.0)
            .gap(4.0)
            .radius(12.0)
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center)
            .fill(fill)
            .hairline(rim)
            .border_place(BorderPlace::Inside)
            .role(Role::Status)
            .label(label)
            .tooltip(move || secant_kit::tooltip(&theme, tip.clone()).layer(Place::TOOLTIP))
            .children(capture.glyphs().into_iter().map(|mark| {
                icon(&glyph(mark))
                    .size(14.0, 14.0)
                    .ink(Ink::Primary)
                    .decorative()
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bits_are_the_headers() {
        let header = include_str!("../../include/tangent_gpui.h");
        for (name, bit) in [
            ("CAMERA", CAMERA),
            ("MICROPHONE", MICROPHONE),
            ("SCREEN", SCREEN),
            ("MIRRORED", MIRRORED),
        ] {
            assert!(
                header.contains(&format!("#define TANGENT_TAB_CAPTURE_{name} {bit}")),
                "{name} = {bit}"
            );
        }
    }

    #[test]
    fn no_capture_says_nothing() {
        let capture = Capture::new(0);
        assert!(!capture.is_active());
        assert_eq!(capture.label(), None);
        assert!(capture.glyphs().is_empty());
    }

    #[test]
    fn a_bit_outside_the_contract_is_no_capture() {
        assert_eq!(Capture::new(0b1111_0000), Capture::default());
    }

    #[test]
    fn each_capture_is_named() {
        let said = |flags| Capture::new(flags).label().expect("active");
        assert_eq!(said(CAMERA), "Using your camera");
        assert_eq!(said(MICROPHONE), "Using your microphone");
        assert_eq!(said(SCREEN), "Sharing your screen");
        assert_eq!(said(MIRRORED), "This tab is being shared");
    }

    #[test]
    fn combined_captures_are_all_named() {
        let said = |flags| Capture::new(flags).label().expect("active");
        assert_eq!(
            said(CAMERA | MICROPHONE),
            "Using your camera and microphone"
        );
        assert_eq!(
            said(CAMERA | SCREEN),
            "Using your camera, sharing your screen"
        );
        assert_eq!(
            said(MICROPHONE | SCREEN),
            "Using your microphone, sharing your screen"
        );
        assert_eq!(
            said(CAMERA | MICROPHONE | SCREEN | MIRRORED),
            "Using your camera and microphone, sharing your screen, this tab is being shared"
        );
    }

    #[test]
    fn each_kind_of_capture_has_one_mark() {
        assert_eq!(
            Capture::new(CAMERA | MICROPHONE).glyphs(),
            [Glyph::Camera, Glyph::Mic]
        );
        assert_eq!(
            Capture::new(SCREEN | MIRRORED).glyphs(),
            [Glyph::Share],
            "both are sharing"
        );
    }
}
