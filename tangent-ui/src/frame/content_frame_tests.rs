//! The captured page under glass lands exactly where the host captured it
//! from. With DevTools docked the page view holds only part of the island;
//! painting the capture across the whole island stretched the page behind
//! the command bar.

use super::test_window::{mount, tick};
use crate::state::{ContentFrame, content_hole_rect};
use gpui::{Bounds, Pixels, TestAppContext};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;

fn pixel_buffer() -> CFRetained<CVPixelBuffer> {
    let mut buffer = std::ptr::null_mut();
    // SAFETY: `buffer` is a valid out-pointer; no attributes or allocator.
    let status = unsafe {
        objc2_core_video::CVPixelBufferCreate(
            None,
            4,
            4,
            objc2_core_video::kCVPixelFormatType_32BGRA,
            None,
            std::ptr::NonNull::from(&mut buffer),
        )
    };
    assert_eq!(status, objc2_core_video::kCVReturnSuccess);
    // SAFETY: a successful Create call hands over a +1 reference.
    unsafe { CFRetained::from_raw(std::ptr::NonNull::new(buffer).unwrap()) }
}

fn host_rect((x, y, w, h): (f64, f64, f64, f64)) -> Bounds<Pixels> {
    ContentFrame::host_bounds(x, y, w, h).expect("a paintable rect")
}

#[gpui::test]
fn captured_page_paints_at_the_rect_it_was_captured_from(cx: &mut TestAppContext) {
    let (cx, state) = mount(cx, |_| {});
    let (x, y, w, h) = {
        let state = state.borrow();
        content_hole_rect(state.width as f32, state.height as f32, state.effective_sidebar_width().into())
    };
    let (x, y, w, h) = (x as f64, y as f64, w as f64, h as f64);
    // The page view's share of the island, as the host reports it: alone,
    // then with DevTools docked to the right, left and bottom.
    let layouts = [
        ("undocked", (x, y, w, h)),
        ("right", (x, y, w - 420.0, h)),
        ("left", (x + 420.0, y, w - 420.0, h)),
        ("bottom", (x, y, w, h - 300.0)),
    ];
    for (dock, rect) in layouts {
        let bounds = host_rect(rect);
        state.borrow_mut().content_frame = Some(ContentFrame { buffer: pixel_buffer(), bounds });
        tick(cx);
        assert_eq!(cx.debug_bounds("captured-page"), Some(bounds), "DevTools docked {dock}");
    }
    state.borrow_mut().content_frame = None;
    tick(cx);
    assert_eq!(cx.debug_bounds("captured-page"), None);
}

#[test]
fn a_rect_no_pixel_can_land_in_is_refused() {
    for (x, y, w, h) in [
        (0.0, 0.0, 0.0, 10.0),
        (0.0, 0.0, 10.0, -1.0),
        (f64::NAN, 0.0, 10.0, 10.0),
        (0.0, 0.0, f64::INFINITY, 10.0),
    ] {
        assert_eq!(ContentFrame::host_bounds(x, y, w, h), None, "{x},{y} {w}x{h}");
    }
}

