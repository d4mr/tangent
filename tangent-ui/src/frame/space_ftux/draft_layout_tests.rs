//! The Create Space draft reflows at every sidebar width and scrolls in a
//! short window instead of squishing, driven through the product's Secant
//! root.

use super::super::behaviour_gate::SecantDriver;
use super::{DRAFT_CANCEL_LABEL, DRAFT_CREATE_LABEL, FTUX_ROW_HEIGHT};
use crate::state::{BROWSER, ProfileOption, WindowState};
use crate::ui_types::px;
use secant::a11y::accesskit::Role;
use secant_kit::chrome::spacing::SIDEBAR_INSET;

const ROWS: [&str; 3] = [
    "space-draft-name-row",
    super::super::secant_space_draft::PROFILE_ROW,
    "space-draft-theme",
];

fn seed(_: &mut WindowState) {
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        browser.profiles = vec![ProfileOption {
            key: "Default".into(),
            name: "A profile name long enough to need truncating".into(),
        }];
        browser.default_profile_key = "Default".into();
    });
}

fn open_draft() -> SecantDriver {
    let mut cx = SecantDriver::mount_product(seed);
    cx.push_frame(|frame| frame.open_space_draft());
    cx
}

fn resize_sidebar(cx: &mut SecantDriver, width: f32) {
    thread_local!(static WIDTH: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) });
    WIDTH.with(|cell| cell.set(width));
    cx.push_frame(|frame| {
        let width = WIDTH.with(std::cell::Cell::get);
        let edge = f32::from(frame.state.borrow().effective_sidebar_width());
        frame.begin_sidebar_resize(edge);
        frame.update_sidebar_resize(px(width));
        frame.end_sidebar_resize();
    });
}

fn button(cx: &mut SecantDriver, label: &str) -> [f32; 4] {
    let tree = cx.tree();
    let r = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no {label} button"));
    [
        r.x0 as f32,
        r.y0 as f32,
        (r.x1 - r.x0) as f32,
        (r.y1 - r.y0) as f32,
    ]
}

fn assert_reflowed(cx: &mut SecantDriver, width: f32) {
    let column = cx.rect_of_key("space-draft").expect("the draft shows");
    // The sidebar's own inset on each side, whatever its width.
    assert!(
        (column[2] - (width - 2.0 * SIDEBAR_INSET)).abs() < 0.5,
        "the draft column is {} wide in a {width}px sidebar",
        column[2]
    );
    assert!(
        (column[0] - SIDEBAR_INSET).abs() < 0.5,
        "the draft column starts at {}, not the sidebar's inset",
        column[0]
    );
    let mut stack: Vec<(&str, [f32; 4])> = ROWS
        .iter()
        .map(|key| {
            (
                *key,
                cx.rect_of_key(key)
                    .unwrap_or_else(|| panic!("{key} is not shown")),
            )
        })
        .collect();
    for (key, rect) in &stack {
        assert!(
            (rect[3] - FTUX_ROW_HEIGHT).abs() < 0.5,
            "{key} is squished to {} at {width}px",
            rect[3]
        );
        assert!(
            rect[0] >= column[0] && rect[0] + rect[2] <= column[0] + column[2],
            "{key} {rect:?} spills out of {column:?}"
        );
    }
    stack.push(("Create", button(cx, DRAFT_CREATE_LABEL)));
    stack.push(("Cancel", button(cx, DRAFT_CANCEL_LABEL)));
    for pair in stack.windows(2) {
        let ((a, above), (b, below)) = (pair[0], pair[1]);
        assert!(
            above[1] + above[3] <= below[1] + 0.5,
            "{a} {above:?} overlaps {b} {below:?} at {width}px"
        );
    }
}

#[test]
fn the_draft_reflows_across_the_whole_resize_range() {
    let mut cx = open_draft();
    for width in [420.0, 160.0, 280.0] {
        resize_sidebar(&mut cx, width);
        assert_reflowed(&mut cx, width);
    }
}

#[test]
fn a_short_window_scrolls_the_draft_instead_of_squishing_it() {
    let mut cx = open_draft();
    cx.resize(1400.0, 420.0);
    for width in [160.0, 420.0] {
        resize_sidebar(&mut cx, width);
        assert_reflowed(&mut cx, width);
    }
}

#[test]
fn the_draft_presents_no_page_strip_over_its_own_frame() {
    let has_address = |cx: &mut SecantDriver| {
        cx.tree()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::TextInput && node.label() == Some("Address"))
    };
    let mut cx = open_draft();
    assert!(
        !has_address(&mut cx),
        "a draft has no page, so the window must not show a page strip over it"
    );
    cx.push_frame(|frame| {
        frame.discard_space_draft();
    });
    assert!(
        has_address(&mut cx),
        "the strip must come back with the page when the draft is discarded"
    );
}
