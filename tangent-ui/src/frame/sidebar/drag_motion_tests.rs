//! Today reorder motion, driven through the production frame: rows make
//! room on springs, the lifted seat folds, the drop holds and settles.

use super::super::drag::RowList;
use super::super::test_window::{mount, tab, tick, with_frame};
use crate::state::{DragIdentity, DragSource, TabKey};
use gpui::{Bounds, Pixels, Point, TestAppContext, VisualTestContext, px};

const ROWS: usize = 5;

fn row(cx: &mut VisualTestContext, ix: usize) -> Bounds<Pixels> {
    cx.debug_bounds(Box::leak(format!("{:?}-row-{ix}", RowList::Today).into_boxed_str()))
        .unwrap_or_else(|| panic!("Today row {ix} was not painted"))
}

fn rows(cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
    (0..ROWS).map(|ix| row(cx, ix)).collect()
}

/// The slot each rest row centre answers, from the frame's drag cell.
fn slots(cx: &mut VisualTestContext, at: &[Bounds<Pixels>]) -> Vec<usize> {
    let ys: Vec<Pixels> = at.iter().map(|b| b.center().y + px(1.0)).collect();
    let mut out = Vec::new();
    with_frame(cx, |frame, _, _| {
        let ui = frame.drag_ui.borrow();
        out = ys.iter().map(|y| ui.zones.today_slot(*y, ROWS)).collect();
    });
    out
}

fn key(n: usize) -> TabKey {
    tab(n).key
}

/// Pick up Today row `n` at its centre and carry it to `to`.
fn drag(cx: &mut VisualTestContext, n: usize, from: Point<Pixels>, to: Point<Pixels>) {
    with_frame(cx, move |frame, _, cx| {
        frame.begin_tab_drag(
            DragIdentity::Live(key(n)),
            &format!("Tab {n}"),
            None,
            DragSource::List,
            from,
        );
        frame.update_tab_drag(to, cx);
    });
}

fn mounted(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let (cx, _) = mount(cx, |state| {
        state.tabs = (0..ROWS).map(tab).collect();
        state.active_tab_id = Some(key(0));
    });
    cx.update(|_, cx| cx.set_reduce_motion(true));
    tick(cx);
    cx
}

#[gpui::test]
fn rows_make_room_where_the_drag_will_land(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    let rest = rows(cx);
    let rest_slots = slots(cx, &rest);
    let pitch = rest[1].top() - rest[0].top();

    // Row 3 carried above row 1: rows 1 and 2 step down a row to open
    // the slot, row 3's seat folds shut, row 4 is where it was.
    let above_row_1 = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
    drag(cx, 3, rest[3].center(), above_row_1);
    let carried = rows(cx);
    assert_eq!(carried[0].top(), rest[0].top());
    assert_eq!(carried[1].top(), rest[1].top() + pitch);
    assert_eq!(carried[2].top(), rest[2].top() + pitch);
    // Row 4 is where it was: the room opened above row 1 is exactly the
    // seat row 3 folded.
    assert_eq!(carried[4].top(), rest[4].top());
    // The room the slot opened never moves the slots themselves.
    assert_eq!(slots(cx, &rest), rest_slots);

    // Released there, the move names the row it lands in front of.
    with_frame(cx, move |frame, _, cx| frame.end_tab_drag(above_row_1, cx));
    let events = super::super::test_window::take_events();
    let reorder = events
        .iter()
        .find(|json| json.contains("tab_reordered"))
        .expect("the drop asks for a reorder");
    assert!(reorder.contains(&key(1).uuid().to_string()), "{reorder}");

    // Until the host applies it, the room and the folded seat hold: the
    // row never flashes back to where it was.
    tick(cx);
    assert_eq!(rows(cx), carried);

    // The host's order shows the move: the list lets go of both in the
    // same frame and the row is simply in its new place.
    host_moves(cx, 3, 1);
    assert_eq!(rows(cx), rest);
    with_frame(cx, |frame, _, _| assert!(frame.drag_ui.borrow().landing.is_none()));
}

/// The host applying a reorder: tab `n` moves in front of row `before`.
fn host_moves(cx: &mut VisualTestContext, n: usize, before: usize) {
    with_frame(cx, move |frame, _, _| {
        let mut state = frame.state.borrow_mut();
        let moved = state.tabs.remove(n);
        state.tabs.insert(before, moved);
    });
}

#[gpui::test]
fn the_dropped_row_settles_from_where_its_ghost_was_let_go(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    let rest = rows(cx);
    // Let go 2px into row 1, holding row 3 by its centre: the ghost's
    // top is 12px above row 1's.
    let let_go = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
    drag(cx, 3, rest[3].center(), let_go);
    // Let the room open fully before the drop.
    for _ in 0..40 {
        tick(cx);
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    with_frame(cx, move |frame, _, cx| frame.end_tab_drag(let_go, cx));
    host_moves(cx, 3, 1);
    let landed = row(cx, 1).top();
    assert!(
        landed < rest[1].top() && landed > rest[1].top() - px(12.0),
        "the landed row starts at {landed:?}, not between the ghost and its slot"
    );
}

#[gpui::test]
fn a_reorder_the_host_never_applies_lets_go(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    let rest = rows(cx);
    let let_go = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
    drag(cx, 3, rest[3].center(), let_go);
    with_frame(cx, move |frame, _, cx| frame.end_tab_drag(let_go, cx));
    assert_ne!(rows(cx), rest);
    cx.executor()
        .advance_clock(super::super::drag::LANDING_PATIENCE * 2);
    cx.run_until_parked();
    tick(cx);
    assert_eq!(rows(cx), rest);
}

#[gpui::test]
fn a_cancelled_drag_puts_every_row_back(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    let rest = rows(cx);
    let below_row_4 = Point::new(rest[4].center().x, rest[4].bottom() - px(2.0));
    drag(cx, 0, rest[0].center(), below_row_4);
    // Row 0's seat folded: row 1 has risen into it.
    assert_eq!(rows(cx)[1].top(), rest[0].top());
    with_frame(cx, |frame, _, cx| frame.cancel_tab_drag(cx));
    assert_eq!(rows(cx), rest);
}

#[gpui::test]
fn the_room_follows_the_pointer_mid_flight(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    let rest = rows(cx);
    let pitch = f32::from(rest[1].top() - rest[0].top());
    drag(cx, 4, rest[4].center(), Point::new(rest[1].center().x, rest[1].top() + px(2.0)));
    let gap = |cx: &mut VisualTestContext, slot: usize| {
        let mut value = 0.0;
        with_frame(cx, |frame, _, cx| {
            value = frame.sidebar.read(cx).today_gaps[slot].value();
        });
        value
    };
    let opening = gap(cx, 1);
    assert!(opening > 0.0 && opening < pitch, "slot 1 is {opening}px open");
    // Retarget before it lands: slot 1 closes from where it is (no
    // snap) while slot 3 opens.
    with_frame(cx, move |frame, _, cx| {
        frame.update_tab_drag(Point::new(rest[3].center().x, rest[3].top() + px(2.0)), cx)
    });
    let (closing, next) = (gap(cx, 1), gap(cx, 3));
    assert!(closing > 0.0, "slot 1 snapped shut");
    assert!(next > 0.0, "slot 3 did not start opening");
}

#[gpui::test]
fn saved_rows_make_room_where_a_today_tab_will_land(cx: &mut TestAppContext) {
    let (cx, _) = mount(cx, |state| {
        state.tabs = (0..ROWS).map(tab).collect();
        state.saved_tabs = (0..3).map(|n| super::folder_motion_tests::saved(200 + n, false, 0)).collect();
    });
    cx.update(|_, cx| cx.set_reduce_motion(true));
    tick(cx);
    let saved = |cx: &mut VisualTestContext| -> Vec<Bounds<Pixels>> {
        (0..3)
            .map(|ix| {
                cx.debug_bounds(Box::leak(format!("{:?}-row-{ix}", RowList::Saved).into_boxed_str()))
                    .unwrap_or_else(|| panic!("saved row {ix} was not painted"))
            })
            .collect()
    };
    let rest = saved(cx);
    let pitch = rest[1].top() - rest[0].top();

    // Today row 0 carried 2px into saved row 1: rows 1 and 2 step down a
    // row to open the slot, row 0 stays.
    let into_row_1 = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
    let from = row(cx, 0).center();
    drag(cx, 0, from, into_row_1);
    let carried = saved(cx);
    assert_eq!(carried[0].top(), rest[0].top());
    assert_eq!(carried[1].top(), rest[1].top() + pitch);
    assert_eq!(carried[2].top(), rest[2].top() + pitch);
    // The room never moves the slots: just below each rest row's centre
    // is still the slot after it.
    let below_centres: Vec<Pixels> = rest.iter().map(|b| b.center().y + px(1.0)).collect();
    with_frame(cx, move |frame, _, _| {
        let zones = &frame.drag_ui.borrow().zones;
        let slots: Vec<usize> = below_centres.iter().map(|y| zones.saved_slot(*y, 3)).collect();
        assert_eq!(slots, [1, 2, 3]);
    });

    with_frame(cx, |frame, _, cx| frame.cancel_tab_drag(cx));
    assert_eq!(saved(cx), rest);
}
