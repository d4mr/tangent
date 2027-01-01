//! What the frame tells the host's clock: a settled window asks for nothing, a
//! motion asks for the next vsync until it lands, and a timed confirmation asks
//! to be woken when it next changes.

use super::test_frame::mount;
use super::top_bar::{COPIED_HOLD_S, TRANSIENT_OUT_S};
use super::*;
use std::time::{Duration, Instant};

/// Tick as the host does until the frame stops asking for vsyncs.
fn settle(frame: &mut BrowserFrame) -> SurfaceReport {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let report = frame.advance_unseen();
        if !report.next_vsync {
            return report;
        }
        assert!(Instant::now() < deadline, "the frame never settled");
        std::thread::sleep(Duration::from_millis(8));
    }
}

#[test]
fn switching_url_bar_placement_reveals_a_collapsed_sidebar_and_moves_the_page() {
    let (mut frame, state) = mount(|state| {
        state.sidebar_collapsed = true;
        state.sidebar_url_bar = false;
        state.sidebar_autohide = false;
    });
    let top = state.borrow().page_rect().1;
    frame.run_command(crate::commands::Command::ToggleUrlBarPlacement);
    assert!(!state.borrow().sidebar_collapsed);
    assert!(!state.borrow().has_top_bar());
    assert!(state.borrow().page_rect().1 < top);
    frame.run_command(crate::commands::Command::ToggleUrlBarPlacement);
    assert!(state.borrow().has_top_bar());
    assert_eq!(state.borrow().page_rect().1, top);
}

#[test]
fn a_settled_window_asks_the_host_for_nothing() {
    let (mut frame, _) = mount(|_| {});
    settle(&mut frame);
    for _ in 0..3 {
        assert_eq!(frame.advance_unseen(), SurfaceReport::default());
    }
}

#[test]
fn a_motion_asks_for_the_next_vsync_until_it_lands() {
    let (mut frame, _) = mount(|_| {});
    settle(&mut frame);
    frame.toggle_site_menu();
    let moving = frame.advance_unseen();
    assert!(
        moving.next_vsync,
        "the menu's entry needs frames: {moving:?}"
    );
    assert_eq!(
        settle(&mut frame),
        SurfaceReport::default(),
        "landed, it asks for nothing"
    );
    assert!(frame.site_menu.is_open());
}

#[test]
fn a_timed_confirmation_wakes_the_host_instead_of_spinning() {
    let (mut frame, state) = mount(|_| {});
    settle(&mut frame);
    state.borrow_mut().url_text = "https://example.com/".into();
    frame.top_bar.copy_url();
    let arriving = frame.advance_unseen();
    assert!(
        arriving.next_vsync,
        "the pill's turn needs frames: {arriving:?}"
    );
    // Arrived, it holds: no frames, one wake for when it turns back.
    let held = settle(&mut frame);
    let hold_ms = (COPIED_HOLD_S * 1000.0).ceil() as u32;
    assert!(
        held.wake_in_ms > 0 && held.wake_in_ms <= hold_ms,
        "wakes for the pill turning back: {held:?}"
    );

    // Past the hold it fades on vsyncs, then asks for nothing again.
    std::thread::sleep(Duration::from_millis(u64::from(held.wake_in_ms) + 2));
    let fading = frame.advance_unseen();
    assert!(fading.next_vsync, "the fade needs frames: {fading:?}");
    std::thread::sleep(Duration::from_secs_f32(TRANSIENT_OUT_S + 0.01));
    assert_eq!(frame.advance_unseen(), SurfaceReport::default());
    assert_eq!(frame.top_bar.copied_ago(), None);
}

#[test]
fn page_edge_matches_the_frame_across_skips_reversals_and_settlement() {
    use crate::state::LibrarySection;
    use std::cell::Cell;

    thread_local! { static SENT: Cell<Option<crate::PageLayoutInfo>> = const { Cell::new(None) }; }
    extern "C" fn record(_: *mut std::ffi::c_void, layout: *const crate::PageLayoutInfo) {
        // SAFETY: the bridge passes a live layout for the duration of the callback.
        SENT.set(Some(unsafe { *layout }));
    }
    let (mut frame, state) = mount(|s| {
        s.sidebar_width = crate::ui_types::px(240.0);
        s.page_layout_callback = Some(record);
    });
    let check = |frame: &mut BrowserFrame, expected: i32| {
        SENT.set(None);
        frame.advance_unseen();
        let layout = SENT.take().expect("changed placement must reach Chromium");
        let s = state.borrow();
        assert_eq!(layout.island_x, expected);
        assert_eq!(
            layout.island_x as f32,
            f32::from(s.effective_sidebar_width())
        );
        assert_eq!(layout.panes, s.page_layout());
    };
    let sample = |t| state.borrow_mut().library.as_mut().unwrap().sample_at(t);
    let reveal = || state.borrow().library.as_ref().unwrap().reveal();
    frame.open_library(LibrarySection::Downloads);
    sample(0.82);
    check(&mut frame, 339);
    let before = reveal();
    frame.sidebar.close_downloads_panel();
    assert_eq!(reveal(), before);
    sample(0.5);
    check(&mut frame, 252);
    let before = reveal();
    frame.open_library(LibrarySection::Media);
    assert_eq!(reveal(), before);
    sample(1.0);
    check(&mut frame, 340);
    frame.advance_unseen();
    assert_eq!(SENT.take(), None, "idle must not republish geometry");
    frame.sidebar.close_downloads_panel();
    sample(1.0);
    check(&mut frame, 240);
    assert!(state.borrow().library.is_none());

    frame.toggle_sidebar_animated();
    frame.sidebar_clock.test_progress = Some(0.5);
    check(&mut frame, 37);
    frame.sidebar_clock.test_progress = Some(1.0);
    check(&mut frame, 8);

    // A new producer that forgets to request layout is covered too.
    state.borrow_mut().sidebar_collapsed = false;
    check(&mut frame, 240);
}
