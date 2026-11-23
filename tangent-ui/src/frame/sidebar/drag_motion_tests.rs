//! Today and saved reorders, driven through the product's root: a drop asks the
//! host, and the host's order is what shows. The room's springs and the seat's
//! fold are the kit's own (`a_dragged_row_opens_a_room_and_folds_its_seat`);
//! these hold the product's lists to them.

use super::super::behaviour_gate::{Keystroke, SecantDriver};
use super::super::test_frame::{tab, take_events};
use crate::state::{TabKey, WindowState};
use secant::a11y::accesskit::{Node, Role};

const ROWS: usize = 5;

fn key(n: usize) -> TabKey {
    tab(n).key
}

fn seed(state: &mut WindowState) {
    state.tabs = (0..ROWS).map(tab).collect();
    state.active_tab_id = Some(key(0));
}

/// Row `label`'s `[top, centre x, centre y, bottom]`.
fn row(cx: &mut SecantDriver, label: &str) -> [f32; 4] {
    let tree = cx.tree();
    let node: &Node = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Tab && node.label() == Some(label))
        .map(|(_, node)| node)
        .unwrap_or_else(|| panic!("{label} is not shown"));
    let r = node.bounds().expect("a shown row has bounds");
    [r.y0 as f32, ((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32, r.y1 as f32]
}

fn tops(cx: &mut SecantDriver, labels: &[String]) -> Vec<f32> {
    labels.iter().map(|label| row(cx, label)[0]).collect()
}

fn today() -> Vec<String> {
    (0..ROWS).map(|n| format!("Tab {n}")).collect()
}

/// Press at `from` and carry the pointer to `to`, in steps, and hold.
fn carry(cx: &mut SecantDriver, from: (f32, f32), to: (f32, f32)) {
    cx.mouse(2, from.0, from.1, u32::MAX, 0, 0);
    cx.mouse(0, from.0, from.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(2, from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, 0, 0, 1);
    }
}

#[test]
fn the_drop_asks_the_host_and_its_order_is_what_shows() {
    let mut cx = SecantDriver::mount_product(seed);
    let labels = today();
    let rest = tops(&mut cx, &labels);
    let [_, x, y, _] = row(&mut cx, "Tab 3");
    let above_row_1 = (x, rest[1] + 2.0);
    carry(&mut cx, (x, y), above_row_1);

    take_events();
    cx.mouse(1, above_row_1.0, above_row_1.1, 0, 0, 1);
    let events = take_events();
    let reorder = events.iter().find(|json| json.contains("tab_reordered")).expect("the drop asks for a reorder");
    assert!(reorder.contains(&key(1).uuid().to_string()), "{reorder}");

    // The host's order shows the move.
    cx.host(|state| {
        let moved = state.tabs.remove(3);
        state.tabs.insert(1, moved);
    });
    let order: Vec<String> = [0, 3, 1, 2, 4].iter().map(|n| format!("Tab {n}")).collect();
    assert_eq!(tops(&mut cx, &order), rest);
}

#[test]
fn rows_make_room_where_the_drag_will_land() {
    let mut cx = SecantDriver::mount_product(seed);
    let labels = today();
    let rest = tops(&mut cx, &labels);
    let pitch = rest[1] - rest[0];
    let [_, x, y, _] = row(&mut cx, "Tab 3");
    carry(&mut cx, (x, y), (x, rest[1] + 2.0));
    let carried = tops(&mut cx, &labels);
    assert_eq!(carried[0], rest[0]);
    assert_eq!(carried[1], rest[1] + pitch);
    assert_eq!(carried[2], rest[2] + pitch);
    // The room opened above row 1 is exactly the seat row 3 folded.
    assert_eq!(carried[4], rest[4]);
}

/// With Saved empty the column runs: tiles, header, the rule's 16pt, New
/// Tab, then the first tab one row gap below it.
#[test]
fn an_empty_saved_section_leaves_no_hole() {
    fn seeded(state: &mut WindowState) {
        seed(state);
        let mut tile = super::folder_motion_tests::saved(300, false, 0);
        tile.is_favorite = true;
        state.saved_tabs = vec![tile];
    }
    let mut cx = SecantDriver::mount_product(seeded);
    let top = |cx: &mut SecantDriver, key: &str| cx.rect_of_key(key).unwrap_or_else(|| panic!("{key} is not shown"))[1];
    assert_eq!(top(&mut cx, "space-header-slot"), 112.0);
    assert_eq!(top(&mut cx, "pinned-rule"), 144.0);
    assert_eq!(top(&mut cx, "new-tab"), 160.0);
    assert_eq!(row(&mut cx, "Tab 0")[0], 196.0);
}

/// Part-way through collapsing, the sidebar clips to the width on screen:
/// the toggle stays put beside the traffic lights and the rows slide out.
#[test]
fn a_collapsing_sidebar_holds_its_toggle_and_slides_its_rows_out() {
    use super::super::drag_regions::probe_keys;
    let mut cx = SecantDriver::mount_product(seed);
    let toggle = cx.rect_of_key(probe_keys::TOGGLE_BUTTON).expect("the toggle");
    assert_eq!(toggle[0], 86.0, "past the traffic lights");
    assert_eq!(toggle[1] + toggle[3] / 2.0, 26.0, "on the lights' axis");
    let [top, x, ..] = row(&mut cx, "Tab 0");
    cx.host(|state| state.sidebar_transition_width = Some(crate::ui_types::px(120.0)));
    assert_eq!(cx.rect_of_key(probe_keys::TOGGLE_BUTTON), Some(toggle), "the toggle does not travel");
    assert_eq!(cx.rect_of_key(probe_keys::SIDEBAR).expect("the sidebar")[2], 120.0);
    let [moved_top, moved_x, ..] = row(&mut cx, "Tab 0");
    assert_eq!((moved_top, moved_x), (top, x - 80.0), "the rows go by the width lost");
}

#[test]
fn a_reorder_the_host_never_applies_lets_go() {
    let mut cx = SecantDriver::mount_product(seed);
    let labels = today();
    let rest = tops(&mut cx, &labels);
    let [_, x, y, _] = row(&mut cx, "Tab 3");
    let to = (x, rest[1] + 2.0);
    carry(&mut cx, (x, y), to);
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    cx.host(|_| {});
    assert_eq!(tops(&mut cx, &labels), rest);
}

#[test]
fn a_cancelled_drag_puts_every_row_back() {
    let mut cx = SecantDriver::mount_product(seed);
    let labels = today();
    let rest = tops(&mut cx, &labels);
    let [_, x, y, _] = row(&mut cx, "Tab 0");
    let [.., bottom] = row(&mut cx, "Tab 4");
    carry(&mut cx, (x, y), (x, bottom - 2.0));
    take_events();
    cx.key(&Keystroke::parse("escape"));
    assert_eq!(tops(&mut cx, &labels), rest);
    assert!(!take_events().iter().any(|json| json.contains("tab_reordered")));
}

#[test]
fn saved_rows_make_room_where_a_today_tab_will_land() {
    fn seeded(state: &mut WindowState) {
        seed(state);
        state.saved_tabs = (0..3).map(|n| super::folder_motion_tests::saved(200 + n, false, 0)).collect();
    }
    let mut cx = SecantDriver::mount_product(seeded);
    let saved: Vec<String> = (0..3).map(|n| format!("Saved {}", 200 + n)).collect();
    let rest = tops(&mut cx, &saved);
    let pitch = rest[1] - rest[0];
    let [_, x, y, _] = row(&mut cx, "Tab 0");
    carry(&mut cx, (x, y), (x, rest[1] + 2.0));
    let carried = tops(&mut cx, &saved);
    assert_eq!(carried[0], rest[0]);
    assert_eq!(carried[1], rest[1] + pitch);
    assert_eq!(carried[2], rest[2] + pitch);
    cx.key(&Keystroke::parse("escape"));
    assert_eq!(tops(&mut cx, &saved), rest);
}
