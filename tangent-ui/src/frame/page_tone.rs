//! Light or dark glass for the cards over a page.
//!
//! In a dark Space a card is always dark glass. In a light one it is light
//! glass, unless the page under it is mostly dark. That is decided once, when
//! the card opens, from the first captured picture of the page, and holds
//! until no card is open: a card never changes while the page scrolls, and
//! one that opens beside another takes its tone.
//!
//! The picture comes some frames after the card asked for it. Until then the
//! card is held ([`El::held`]): laid out, so where it is going to be is
//! known, and not drawn. Without a picture in time the page's own colour, as
//! the host reports it for the toolbar, decides.
//!
//! One owner: the window's root writes the tone ([`Decider::follow`]); the
//! cards read it as they are built ([`over_page`]).

use std::cell::Cell;
use std::rc::Rc;

use objc2_core_video as cv;
use secant::prelude::*;
use secant::theme::Theme;

use crate::state::ContentFrame;

/// The longest a card waits for a picture of the page, in seconds.
const WAIT: f64 = 0.05;
/// How far beyond a card the page's light reaches into its glass, in points.
const REACH: f32 = 26.0;
/// Pages darker than this (Oklab lightness) are dark.
const SWITCH: f32 = 0.5;

/// Read by the cards as they are built.
#[derive(Clone, Default)]
pub(super) struct CardTone(Rc<Shared>);

#[derive(Default)]
struct Shared {
    /// `None` until it is decided for the cards now open.
    dark: Cell<Option<bool>>,
    /// The last build had a card in it.
    open: Cell<bool>,
}

impl CardTone {
    /// The root is about to be built.
    pub(super) fn begin(&self) {
        self.set_open(false);
    }

    pub(super) fn is_open(&self) -> bool {
        self.0.open.get()
    }

    pub(super) fn set_open(&self, open: bool) {
        self.0.open.set(open);
    }
}

/// Whether the web page the window shows is dark, as far as the host can say
/// without a picture; `None` with no web page there (a page Tangent draws, an
/// empty window), where cards are what the Space is.
pub(super) type Guess = Option<bool>;

/// Build a card that floats over the page, contents and all, in its tone.
pub(super) fn over_page(cx: &mut Cx, guess: Guess, card: impl FnOnce(&mut Cx) -> El) -> El {
    let tone = cx.read::<CardTone>();
    tone.0.open.set(true);
    if cx.theme().dark || cx.read::<secant_kit::FrostFallback>().0 {
        return card(cx);
    }
    match tone.0.dark.get() {
        Some(true) => {
            let dark = Theme::resolve(ThemeSpec { appearance: Appearance::Dark, ..cx.theme().spec });
            cx.themed(&dark, card)
        }
        Some(false) => card(cx),
        None => card(cx).held(guess.is_some()),
    }
}

/// The window root's side: when the tone is decided.
#[derive(Default)]
pub(super) struct Decider {
    tone: CardTone,
    /// The tick a card was first waiting on.
    since: Option<f64>,
}

impl Decider {
    pub(super) fn attach(ui: &mut Ui) -> Self {
        let decider = Self::default();
        ui.provide(decider.tone.clone());
        decider
    }

    /// Before a tick's frame, from what the last one laid out. `read` says
    /// whether the page is dark under a rect, if there is a picture of it.
    /// Returns whether cards that waited are now to be shown.
    pub(super) fn follow(&mut self, ui: &mut Ui, page: [f32; 4], guess: Guess, now: f64, read: impl FnOnce([f32; 4]) -> Option<bool>) -> bool {
        let shared = &self.tone.0;
        if !shared.open.get() {
            shared.dark.set(None);
            self.since = None;
            return false;
        }
        if shared.dark.get().is_some() {
            return false;
        }
        let held = ui.held_panes();
        if held.is_empty() {
            // Shown without waiting: it stays as it is until it closes, in
            // another Space or over another page too.
            shared.dark.set(Some(ui.theme().dark));
            return false;
        }
        let since = *self.since.get_or_insert(now);
        // The frontmost one with page under it.
        let decided = match held.iter().rev().find_map(|&pane| overlap(pane, page)) {
            None => Some(false),
            Some(pane) => read(pane).or_else(|| (now - since >= WAIT).then_some(guess.unwrap_or(false))),
        };
        if decided.is_some() {
            shared.dark.set(decided);
            self.since = None;
            ui.update::<CardTone>(|_| {});
        }
        decided.is_some()
    }
}

/// The part of `a` in `b` (`x, y, w, h`), if any.
pub(super) fn overlap(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (w, h) = ((a[0] + a[2]).min(b[0] + b[2]) - x, (a[1] + a[3]).min(b[1] + b[3]) - y);
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

/// Whether a colour counts as dark.
pub(super) fn is_dark(r: f32, g: f32, b: f32) -> bool {
    Oklch::from_srgb(r, g, b).l < SWITCH
}

/// Whether most of the captured page under `pane` (window points) is dark.
/// `None` where the picture has nothing under it or cannot be read.
pub(super) fn dark_under(frame: &ContentFrame, [x, y, w, h]: [f32; 4]) -> Option<bool> {
    const ACROSS: usize = 24;
    const DOWN: usize = 16;
    let buffer = &*frame.buffer;
    if cv::CVPixelBufferGetPixelFormatType(buffer) != cv::kCVPixelFormatType_32BGRA {
        return None;
    }
    let page = [f32::from(frame.bounds.origin.x), f32::from(frame.bounds.origin.y), f32::from(frame.bounds.size.width), f32::from(frame.bounds.size.height)];
    let [x, y, w, h] = overlap([x - REACH, y - REACH, w + 2.0 * REACH, h + 2.0 * REACH], page)?;
    // From the window to the part of the buffer the page fills.
    let content = frame.content;
    let column = |i: usize| content.origin.x + (x + w * (i as f32 + 0.5) / ACROSS as f32 - page[0]) / page[2] * content.size.width;
    let line = |j: usize| content.origin.y + (y + h * (j as f32 + 0.5) / DOWN as f32 - page[1]) / page[3] * content.size.height;
    let (width, height) = (cv::CVPixelBufferGetWidth(buffer), cv::CVPixelBufferGetHeight(buffer));
    // SAFETY: a live buffer; unlocked below with the same flags.
    if unsafe { cv::CVPixelBufferLockBaseAddress(buffer, cv::CVPixelBufferLockFlags::ReadOnly) } != cv::kCVReturnSuccess {
        return None;
    }
    let base = cv::CVPixelBufferGetBaseAddress(buffer) as *const u8;
    let stride = cv::CVPixelBufferGetBytesPerRow(buffer);
    let dark = (!base.is_null() && width > 0 && height > 0 && stride >= width * 4).then(|| {
        let points = (0..DOWN).flat_map(|j| (0..ACROSS).map(move |i| (i, j)));
        points
            .filter(|&(i, j)| {
                let (column, line) = ((column(i) as usize).min(width - 1), (line(j) as usize).min(height - 1));
                // SAFETY: inside the locked buffer: `line < height` and
                // `column * 4 + 3 < width * 4 <= stride`.
                let [b, g, r] = std::array::from_fn(|c| f32::from(unsafe { *base.add(line * stride + column * 4 + c) }) / 255.0);
                is_dark(r, g, b)
            })
            .count()
    });
    // SAFETY: locked above.
    unsafe { cv::CVPixelBufferUnlockBaseAddress(buffer, cv::CVPixelBufferLockFlags::ReadOnly) };
    dark.map(|dark| dark * 2 > ACROSS * DOWN)
}

#[cfg(test)]
mod tests {
    use super::super::content_frame_tests::painted;
    use super::*;

    /// What counts is what most of the page under the card is, not its
    /// average, and nothing beside the card but the light that reaches it.
    #[test]
    fn a_card_is_over_a_dark_page_when_most_of_what_is_under_it_is_dark() {
        let page = (200.0, 40.0, 800.0, 600.0);
        // Black on the left half, white on the right.
        let halves = painted(page, |x, _| if x < 400 { [0; 3] } else { [255; 3] });
        assert_eq!(dark_under(&halves, [250.0, 100.0, 200.0, 200.0]), Some(true));
        assert_eq!(dark_under(&halves, [750.0, 100.0, 200.0, 200.0]), Some(false));
        assert_eq!(dark_under(&halves, [450.0, 100.0, 200.0, 200.0]), Some(true), "more of it on the dark half");
        assert_eq!(dark_under(&halves, [100.0, 100.0, 200.0, 200.0]), Some(true), "partly beside the page");
        assert_eq!(dark_under(&halves, [0.0, 100.0, 100.0, 200.0]), None, "nothing under it");
        // A dark page with bright text on it stays a dark page.
        let text = painted(page, |x, y| if x % 5 == 0 || y % 9 == 0 { [255; 3] } else { [18; 3] });
        assert_eq!(dark_under(&text, [300.0, 100.0, 300.0, 300.0]), Some(true));
        for (color, dark) in [([255, 115, 0], false), ([255, 0, 0], false), ([0, 0, 160], true), ([60, 60, 60], true), ([128, 128, 128], false)] {
            assert_eq!(dark_under(&painted(page, |_, _| color), [300.0, 100.0, 300.0, 300.0]), Some(dark), "{color:?}");
        }
    }

    /// Only the part of the buffer the page fills is the page.
    #[test]
    fn the_bars_of_a_letterboxed_picture_are_not_the_page() {
        let bars = painted((0.0, 0.0, 400.0, 400.0), |_, y| if (100..300).contains(&y) { [255; 3] } else { [0; 3] });
        let boxed = ContentFrame::new(bars.buffer.clone(), (0.0, 0.0, 800.0, 400.0), (0, 100, 400, 200)).unwrap();
        for y in [0.0, 150.0, 300.0] {
            assert_eq!(dark_under(&boxed, [100.0, y, 200.0, 100.0]), Some(false));
        }
    }
}
