//! The Create Space draft reflows at every sidebar width and scrolls in a
//! short window instead of squishing, driven through the production frame.

use super::super::test_window::{mount, tick, with_frame};
use super::FTUX_ROW_HEIGHT;
use crate::state::{BROWSER, ProfileOption, WindowState};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use std::cell::RefCell;
use std::rc::Rc;

/// Top to bottom: each part must sit wholly below the one before it.
const STACK: [&str; 8] = [
    "space-ftux-title",
    "space-ftux-subtitle",
    "space-ftux-name",
    "space-ftux-profile",
    "space-ftux-theme",
    "space-ftux-spacer",
    "space-ftux-create",
    "space-ftux-cancel",
];
const ROWS: [&str; 4] = [
    "space-ftux-name",
    "space-ftux-profile",
    "space-ftux-theme",
    "space-ftux-create",
];

fn bounds(cx: &mut VisualTestContext, part: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(part)
        .unwrap_or_else(|| panic!("{part} was not painted"))
}

fn open_draft(
    cx: &mut TestAppContext,
) -> (&mut VisualTestContext, Rc<RefCell<WindowState>>) {
    let (cx, state) = mount(cx, |_| {});
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        browser.profiles = vec![ProfileOption {
            key: "Default".into(),
            name: "A profile name long enough to need truncating".into(),
        }];
        browser.default_profile_key = "Default".into();
    });
    // The draft's entry slide is presentation; land it at once.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    with_frame(cx, |frame, window, cx| frame.open_space_draft(window, cx));
    (cx, state)
}

fn resize_sidebar(cx: &mut VisualTestContext, width: f32) {
    with_frame(cx, move |frame, _, cx| {
        frame.begin_sidebar_resize(cx);
        frame.update_sidebar_resize(px(width), cx);
    });
    tick(cx);
}

fn assert_reflowed(cx: &mut VisualTestContext, state: &RefCell<WindowState>, width: f32) {
    let column = bounds(cx, "space-ftux");
    assert!(
        (f32::from(column.size.width) - width).abs() < 0.5,
        "the draft column is {:?} wide in a {width}px sidebar",
        column.size.width
    );
    // The sidebar's clip and the page beside it follow the resize too:
    // the column starts at the window edge, wholly shown.
    assert_eq!(
        state.borrow().effective_sidebar_width(),
        px(width).into(),
        "the sidebar clip / page placement kept a stale width"
    );
    assert!(
        f32::from(column.left()).abs() < 0.5,
        "the draft column starts at {:?}, not the window edge, in a {width}px sidebar",
        column.left()
    );
    for row in ROWS {
        let b = bounds(cx, row);
        assert!(
            (f32::from(b.size.height) - FTUX_ROW_HEIGHT).abs() < 0.5,
            "{row} is squished to {:?} at {width}px",
            b.size.height
        );
        assert!(
            b.left() >= column.left() && b.right() <= column.right(),
            "{row} {b:?} spills out of the column {column:?} at {width}px"
        );
    }
    let profile = bounds(cx, "space-ftux-profile");
    for part in ["space-ftux-profile-picker", "space-ftux-profile-info"] {
        let b = bounds(cx, part);
        assert!(
            b.left() >= profile.left() && b.right() <= profile.right(),
            "{part} {b:?} spills out of the profile row {profile:?} at {width}px"
        );
        assert!(
            f32::from(b.size.width) > 0.0,
            "{part} is squished to nothing at {width}px"
        );
    }
    for pair in STACK.windows(2) {
        let (above, below) = (bounds(cx, pair[0]), bounds(cx, pair[1]));
        assert!(
            above.bottom() <= below.top() + px(0.5),
            "{} {above:?} overlaps {} {below:?} at {width}px",
            pair[0],
            pair[1]
        );
    }
}

#[gpui::test]
fn the_draft_reflows_across_the_whole_resize_range(cx: &mut TestAppContext) {
    let (cx, state) = open_draft(cx);
    for width in [420.0, 160.0, 280.0] {
        resize_sidebar(cx, width);
        assert_reflowed(cx, &state, width);
    }
}

#[gpui::test]
fn a_short_window_scrolls_the_draft_instead_of_squishing_it(cx: &mut TestAppContext) {
    let (cx, state) = open_draft(cx);
    cx.simulate_resize(size(px(1400.0), px(420.0)));
    for width in [160.0, 420.0] {
        resize_sidebar(cx, width);
        assert_reflowed(cx, &state, width);
    }
}

#[gpui::test]
fn the_draft_presents_no_page_strip_over_its_own_frame(cx: &mut TestAppContext) {
    let (cx, _state) = open_draft(cx);
    tick(cx);
    assert!(
        cx.debug_bounds("top-bar").is_none(),
        "a draft has no page, so the window must not paint a page strip over it"
    );
    with_frame(cx, |frame, _, cx| {
        frame.discard_space_draft(cx);
    });
    tick(cx);
    assert!(
        cx.debug_bounds("top-bar").is_some(),
        "the strip must come back with the page when the draft is discarded"
    );
}
