//! The captured page under glass lands exactly where the host captured it from,
//! at the size it was captured at. With DevTools docked the page view holds
//! only part of the island; painting the capture across the whole island would
//! stretch the page behind the command bar.

use crate::state::ContentFrame;
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;

pub(super) fn pixel_buffer(width: usize, height: usize) -> CFRetained<CVPixelBuffer> {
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
pub(super) fn frame((x, y, w, h): (f64, f64, f64, f64)) -> ContentFrame {
    let buffer = pixel_buffer(w as usize * 2, h as usize * 2);
    ContentFrame::new(buffer, (x, y, w, h), (0, 0, w as i32 * 2, h as i32 * 2)).expect("a paintable frame")
}

/// A steady frame at one pixel a point, painted by `color` (`x, y` to RGB).
pub(super) fn painted((x, y, w, h): (f64, f64, f64, f64), color: impl Fn(usize, usize) -> [u8; 3]) -> ContentFrame {
    let buffer = pixel_buffer(w as usize, h as usize);
    let flags = objc2_core_video::CVPixelBufferLockFlags(0);
    // SAFETY: a new BGRA buffer of this size; every write is inside it, and
    // it is unlocked with the same flags.
    unsafe {
        assert_eq!(objc2_core_video::CVPixelBufferLockBaseAddress(&buffer, flags), objc2_core_video::kCVReturnSuccess);
        let base = objc2_core_video::CVPixelBufferGetBaseAddress(&buffer) as *mut u8;
        let stride = objc2_core_video::CVPixelBufferGetBytesPerRow(&buffer);
        for (row, column) in (0..h as usize).flat_map(|row| (0..w as usize).map(move |column| (row, column))) {
            let [r, g, b] = color(column, row);
            base.add(row * stride + column * 4).cast::<[u8; 4]>().write_unaligned([b, g, r, 255]);
        }
        objc2_core_video::CVPixelBufferUnlockBaseAddress(&buffer, flags);
    }
    ContentFrame::new(buffer, (x, y, w, h), (0, 0, w as i32, h as i32)).expect("a paintable frame")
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
