//! The captured page under glass lands exactly where the host captured it from,
//! at the size it was captured at. With DevTools docked the page view holds
//! only part of the island; painting the capture across the whole island would
//! stretch the page behind the command bar.

use super::test_window::{mount, tick};
use crate::state::{ContentFrame, content_hole_rect};
use gpui::TestAppContext;
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;

fn pixel_buffer(width: usize, height: usize) -> CFRetained<CVPixelBuffer> {
    let mut buffer = std::ptr::null_mut();
    // SAFETY: `buffer` is a valid out-pointer; no attributes or allocator.
    let status = unsafe {
        objc2_core_video::CVPixelBufferCreate(
            None,
            width,
            height,
            objc2_core_video::kCVPixelFormatType_32BGRA,
            None,
            std::ptr::NonNull::from(&mut buffer),
        )
    };
    assert_eq!(status, objc2_core_video::kCVReturnSuccess);
    // SAFETY: a successful Create call hands over a +1 reference.
    unsafe { CFRetained::from_raw(std::ptr::NonNull::new(buffer).unwrap()) }
}

/// A steady frame: the page fills its 2x buffer.
fn frame((x, y, w, h): (f64, f64, f64, f64)) -> ContentFrame {
    let buffer = pixel_buffer(w as usize * 2, h as usize * 2);
    ContentFrame::new(buffer, (x, y, w, h), (0, 0, w as i32 * 2, h as i32 * 2)).expect("a paintable frame")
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
        let frame = frame(rect);
        let bounds = frame.bounds;
        state.borrow_mut().content_frame = Some(frame);
        tick(cx);
        assert_eq!(cx.debug_bounds("captured-page"), Some(bounds.into()), "DevTools docked {dock}");
    }
    state.borrow_mut().content_frame = None;
    tick(cx);
    assert_eq!(cx.debug_bounds("captured-page"), None);
}

/// Mid-resize the buffer keeps its pinned size and viz letterboxes the page
/// inside it: only the page's part of the buffer may land on the page.
#[test]
fn a_letterboxed_frame_maps_its_content_onto_the_page() {
    let buffer = pixel_buffer(1000, 800);
    let frame = ContentFrame::new(buffer, (300.0, 50.0, 400.0, 200.0), (0, 150, 1000, 500)).unwrap();
    let painted = frame.buffer_bounds(frame.bounds);
    // 1000 buffer px span the 400pt page: 0.4pt per buffer pixel.
    assert_eq!(painted.size, crate::ui_types::size(crate::ui_types::px(400.0), crate::ui_types::px(320.0)));
    let content_on_screen = crate::ui_types::Bounds::new(
        crate::ui_types::point(painted.origin.x, painted.origin.y + crate::ui_types::px(150.0 * 0.4)),
        crate::ui_types::size(crate::ui_types::px(1000.0 * 0.4), crate::ui_types::px(500.0 * 0.4)),
    );
    assert_eq!(content_on_screen, frame.bounds);
}

#[test]
fn a_frame_no_pixel_can_land_from_is_refused() {
    let page = (0.0, 0.0, 100.0, 50.0);
    for (rect, content) in [
        ((0.0, 0.0, 0.0, 10.0), (0, 0, 200, 100)),
        ((0.0, 0.0, 10.0, -1.0), (0, 0, 200, 100)),
        ((f64::NAN, 0.0, 10.0, 10.0), (0, 0, 200, 100)),
        ((0.0, 0.0, f64::INFINITY, 10.0), (0, 0, 200, 100)),
        (page, (0, 0, 0, 100)),
        (page, (-1, 0, 200, 100)),
        (page, (0, 1, 200, 100)),
        (page, (1, 0, 200, 100)),
    ] {
        let frame = ContentFrame::new(pixel_buffer(200, 100), rect, content);
        assert!(frame.is_none(), "{rect:?} content {content:?}");
    }
    assert!(ContentFrame::new(pixel_buffer(200, 100), page, (0, 0, 200, 100)).is_some());
}
