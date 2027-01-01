//! Split View in the sidebar, driven through the product's root: a Today tab
//! dragged onto the middle of another and held there splits them; a tile's
//! indicator, left or right button, separates it.

use super::super::behaviour_gate::SecantDriver;
use super::super::test_frame::{tab, take_events};
use crate::state::{TabKey, WindowState};
use secant::a11y::accesskit::{Node, Role};

fn key(n: usize) -> TabKey {
    tab(n).key
}

/// Five Today tabs, the first shown.
fn seed(state: &mut WindowState) {
    state.tabs = (0..5).map(tab).collect();
    state.active_tab_id = Some(key(0));
}

/// As [`seed`], with Tab 2 and Tab 3 a split.
fn with_split(state: &mut WindowState) {
    seed(state);
    state.tabs[2].split_group = 5;
    state.tabs[3].split_group = 5;
}

/// The bounds `[x0, y0, x1, y1]` of the node `label` names, with `role`.
fn bounds(cx: &mut SecantDriver, role: Role, label: &str) -> [f32; 4] {
    let tree = cx.tree();
    let node: &Node = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == role && node.label() == Some(label))
        .map(|(_, node)| node)
        .unwrap_or_else(|| panic!("{label} is not shown"));
    let r = node.bounds().expect("a shown node has bounds");
    [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32]
}

fn centre(cx: &mut SecantDriver, role: Role, label: &str) -> (f32, f32) {
    let [x0, y0, x1, y1] = bounds(cx, role, label);
    ((x0 + x1) / 2.0, (y0 + y1) / 2.0)
}

/// Press on Tab `from`, carry the pointer in steps to the middle of the row
/// labelled `onto` (wherever the rooms have moved it), and hold.
fn carry_onto(cx: &mut SecantDriver, from: &str, onto: &str) -> (f32, f32) {
    let start = centre(cx, Role::Tab, from);
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    let to = centre(cx, Role::Tab, onto);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(
            2,
            start.0 + (to.0 - start.0) * t,
            start.1 + (to.1 - start.1) * t,
            0,
            0,
            1,
        );
    }
    // The rows make room as the drag passes; end on the target's middle as
    // it now stands.
    let mut at = centre(cx, Role::Tab, onto);
    for _ in 0..3 {
        cx.mouse(2, at.0, at.1, 0, 0, 1);
        at = centre(cx, Role::Tab, onto);
    }
    at
}

fn split_creates(events: &[String]) -> Vec<&String> {
    events
        .iter()
        .filter(|json| json.contains(r#""type":"split_create""#))
        .collect()
}

#[test]
fn a_today_tab_held_on_another_splits_with_it() {
    let mut cx = SecantDriver::mount_product(seed);
    let at = carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    // The slot opening onto the row taps; the drop itself is silent.
    let held = take_events();
    assert!(
        held.iter()
            .any(|json| json.contains(r#""pattern":"alignment""#)),
        "{held:#?}"
    );
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(
        created[0].contains(&key(2).uuid().to_string()),
        "the target joins the shown tab: {}",
        created[0]
    );
    assert!(
        !events
            .iter()
            .any(|json| json.contains(r#""type":"haptic""#)),
        "{events:#?}"
    );
    assert!(
        !events.iter().any(|json| json.contains("tab_reordered")),
        "a split is not a reorder: {events:#?}"
    );
}

/// Held at a row's top edge, outside its middle band, a drop still
/// reorders, however long it rests. (The gate's driver fast-forwards the
/// rows' springs, so a pass over a middle band cannot be timed shorter than
/// the dwell here.)
#[test]
fn held_at_a_rows_edge_it_still_reorders() {
    let mut cx = SecantDriver::mount_product(seed);
    let [_, top, _, _] = bounds(&mut cx, Role::Tab, "Tab 1");
    let start = centre(&mut cx, Role::Tab, "Tab 3");
    let to = (start.0, top + 2.0);
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(2, start.0, start.1 + (to.1 - start.1) * t, 0, 0, 1);
    }
    cx.dwell(300);
    take_events();
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    let events = take_events();
    assert!(split_creates(&events).is_empty(), "{events:#?}");
    let reorder = events
        .iter()
        .find(|json| json.contains("tab_reordered"))
        .unwrap_or_else(|| panic!("{events:#?}"));
    assert!(reorder.contains(&key(1).uuid().to_string()), "{reorder}");
}

#[test]
fn the_engaged_row_highlights_full_width_as_a_split_target() {
    let mut cx = SecantDriver::mount_product(seed);
    let rest = bounds(&mut cx, Role::Tab, "Tab 2");
    carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    let engaged = bounds(&mut cx, Role::Tab, "Tab 2");
    let (rest_w, engaged_w) = (rest[2] - rest[0], engaged[2] - engaged[0]);
    assert!(
        (engaged_w - rest_w).abs() < 1.0,
        "the target stays full width (no half-width squish): {rest_w} -> {engaged_w}"
    );
    assert!(
        cx.rect_of_key("onto-slot").is_some(),
        "accent split-target highlight shows over the engaged row"
    );
    assert!(
        cx.rect_of_key("onto-badge").is_some(),
        "trailing split badge shows on the engaged row"
    );
}

/// The slot follows the pointer across the engaged row: over its trailing
/// half the slot opens there and the target keeps the leading half; the
/// drop puts the shown tab on the pointer's side, so the target joins on
/// the other.
#[test]
fn the_slot_follows_the_pointer_across_the_engaged_row() {
    let mut cx = SecantDriver::mount_product(seed);
    let rest = bounds(&mut cx, Role::Tab, "Tab 2");
    let rest_w = rest[2] - rest[0];
    let at = carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    let trailing = (rest[0] + rest_w * 0.85, at.1);
    for _ in 0..3 {
        cx.mouse(2, trailing.0, trailing.1, 0, 0, 1);
    }
    assert!(
        cx.rect_of_key("onto-slot").is_some(),
        "full-width split highlight stays engaged"
    );
    let leading = (rest[0] + rest_w * 0.15, at.1);
    for _ in 0..3 {
        cx.mouse(2, leading.0, leading.1, 0, 0, 1);
    }
    assert!(
        cx.rect_of_key("onto-slot").is_some(),
        "full-width split highlight stays engaged across halves"
    );
    for _ in 0..3 {
        cx.mouse(2, trailing.0, trailing.1, 0, 0, 1);
    }
    take_events();
    cx.mouse(1, trailing.0, trailing.1, 0, 0, 1);
    let events = take_events();
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(
        created[0].contains(r#""side":"left""#),
        "the shown tab lands on the right, the target joins on the left: {}",
        created[0]
    );
}

#[test]
fn a_drop_on_the_leading_half_joins_the_target_on_the_right() {
    let mut cx = SecantDriver::mount_product(seed);
    let rest = bounds(&mut cx, Role::Tab, "Tab 2");
    let at = carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    let leading = (rest[0] + (rest[2] - rest[0]) * 0.15, at.1);
    for _ in 0..3 {
        cx.mouse(2, leading.0, leading.1, 0, 0, 1);
    }
    take_events();
    cx.mouse(1, leading.0, leading.1, 0, 0, 1);
    let events = take_events();
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(created[0].contains(r#""side":"right""#), "{}", created[0]);
}

#[test]
fn a_tab_in_a_split_is_never_a_split_target() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    take_events();
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    assert!(split_creates(&events).is_empty(), "{events:#?}");
}

#[test]
fn a_tab_in_a_split_never_splits_again() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = carry_onto(&mut cx, "Tab 2", "Tab 0");
    cx.dwell(200);
    take_events();
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    assert!(split_creates(&events).is_empty(), "{events:#?}");
}

/// A tab let go high on a split folder's header lands before the split: a
/// split folder only reorders (never becomes a 2-pane drag-onto target).
#[test]
fn a_tab_dropped_high_on_a_split_header_lands_before_the_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    let [x0, top, x1, _] = bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    let start = centre(&mut cx, Role::Tab, "Tab 4");
    let to = ((x0 + x1) / 2.0, top + 6.0);
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(
            2,
            start.0 + (to.0 - start.0) * t,
            start.1 + (to.1 - start.1) * t,
            0,
            0,
            1,
        );
    }
    cx.dwell(200);
    take_events();
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    let events = take_events();
    assert!(split_creates(&events).is_empty(), "{events:#?}");
    let reorder = events
        .iter()
        .find(|json| json.contains("tab_reordered"))
        .unwrap_or_else(|| panic!("{events:#?}"));
    assert!(
        reorder.contains(&key(4).uuid().to_string())
            && reorder.contains(&key(2).uuid().to_string()),
        "before the split's lead: {reorder}"
    );
}

#[test]
fn dragging_a_pane_past_another_tab_extracts_only_that_pane() {
    let mut cx = SecantDriver::mount_product(with_split);
    let start = centre(&mut cx, Role::Tab, "Tab 3");
    let [.., bottom] = bounds(&mut cx, Role::Tab, "Tab 4");
    take_events();
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(2, start.0, start.1 + (bottom + 44.0 - start.1) * t, 0, 0, 1);
    }
    cx.mouse(1, start.0, bottom + 44.0, 0, 0, 1);
    let events = take_events();
    assert!(
        !events.iter().any(|json| json.contains("tab_selected")),
        "{events:#?}"
    );
    assert!(
        !events.iter().any(|json| json.contains("tab_reordered")),
        "{events:#?}"
    );
    let drops = saved_events(&events, "split_pane_dropped");
    assert_eq!(drops.len(), 1, "{events:#?}");
    let drop: serde_json::Value = serde_json::from_str(drops[0]).unwrap();
    assert_eq!(drop["target"]["tab_id"], key(3).uuid().to_string());
    assert_eq!(drop["partner_id"], key(2).uuid().to_string());
    assert_eq!(drop["swap"], false);
    assert!(drop["before_tab_id"].is_null());
}

#[test]
fn a_pane_can_leave_above_its_own_split_without_anchoring_to_itself() {
    let mut cx = SecantDriver::mount_product(with_split);
    let [left, top, right, _] = bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    let at = ((left + right) / 2., top + 3.);
    take_events();
    carry_to(&mut cx, "Tab 2", at);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let drops = saved_events(&events, "split_pane_dropped");
    assert_eq!(drops.len(), 1, "{events:#?}");
    let drop: serde_json::Value = serde_json::from_str(drops[0]).unwrap();
    assert_eq!(drop["target"]["tab_id"], key(2).uuid().to_string());
    assert_eq!(drop["before_tab_id"], key(3).uuid().to_string());
    assert_eq!(drop["swap"], false);
}

#[test]
fn a_split_child_drag_keeps_the_header_and_swaps_only_on_its_sibling() {
    for (from, to) in [("Tab 2", "Tab 3"), ("Tab 3", "Tab 2"), ("Tab 3", "Tab 3")] {
        let mut cx = SecantDriver::mount_product(with_split);
        let header = bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3");
        let at = centre(&mut cx, Role::Tab, to);
        take_events();
        if from == to {
            let away = centre(&mut cx, Role::Tab, "Tab 2");
            carry_to(&mut cx, from, away);
            cx.mouse(2, at.0, at.1, 0, 0, 1);
        } else {
            carry_to(&mut cx, from, at);
        }
        assert_eq!(bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3"), header);
        cx.mouse(1, at.0, at.1, 0, 0, 1);
        let events = take_events();
        assert!(
            !events
                .iter()
                .any(|e| e.contains("tab_reordered") || e.contains("tab_selected")),
            "{events:#?}"
        );
        let drops = saved_events(&events, "split_pane_dropped");
        assert_eq!(drops.len(), usize::from(from != to), "{events:#?}");
        assert!(
            drops.iter().all(|e| e.contains(r#""swap":true"#)),
            "{events:#?}"
        );
    }
}

#[test]
fn saved_panes_drag_individually_even_when_unloaded() {
    for (to, swap) in [("Docs", true), ("Notes", false)] {
        let mut cx = SecantDriver::mount_product(saved_split);
        let at = centre(&mut cx, Role::Tab, to);
        take_events();
        carry_to(&mut cx, "Mail", at);
        cx.mouse(1, at.0, at.1, 0, 0, 1);
        let events = take_events();
        let drops = saved_events(&events, "saved_split_pane_dropped");
        assert_eq!(drops.len(), 1, "{events:#?}");
        let drop: serde_json::Value = serde_json::from_str(drops[0]).unwrap();
        assert_eq!(drop["swap"], swap);
        assert_eq!(drop["pane_id"], saved_uuid(3));
        assert_eq!(drop["partner_id"], saved_uuid(2));
        assert!(
            !events
                .iter()
                .any(|e| e.contains("saved_tab_activated") || e.contains("saved_tab_moved")),
            "{events:#?}"
        );
    }
}

#[test]
fn dragging_a_collapsed_split_header_up_emits_tab_reordered() {
    fn collapsed_bottom_split(state: &mut WindowState) {
        seed(state);
        state.tabs[3].split_group = 5;
        state.tabs[4].split_group = 5;
        state.active_tab_id = Some(key(3));
        state.collapsed_today_splits.insert(5);
    }
    let mut cx = SecantDriver::mount_product(collapsed_bottom_split);
    let start = centre(&mut cx, Role::Tab, "Tab 3 · Tab 4");
    let [x0, top, x1, _] = bounds(&mut cx, Role::Tab, "Tab 0");
    let to = ((x0 + x1) / 2.0, top + 4.0);
    take_events();
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(
            2,
            start.0 + (to.0 - start.0) * t,
            start.1 + (to.1 - start.1) * t,
            0,
            0,
            1,
        );
    }
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    let events = take_events();
    let reorder = events
        .iter()
        .find(|json| json.contains("tab_reordered"))
        .unwrap_or_else(|| panic!("expected tab_reordered, got: {events:#?}"));
    assert!(
        reorder.contains(&key(3).uuid().to_string())
            && reorder.contains(&key(0).uuid().to_string()),
        "collapsed split dragged before Tab 0: {reorder}"
    );
}

#[test]
fn a_split_is_a_minimal_folder_with_indented_panes_clear_of_the_rail_and_scales_to_many() {
    fn three_way(state: &mut WindowState) {
        seed(state);
        state.tabs[2].split_group = 5;
        state.tabs[3].split_group = 5;
        state.tabs[4].split_group = 5;
        state.active_tab_id = Some(key(2));
    }
    let mut cx = SecantDriver::mount_product(three_way);
    let header = bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3 · Tab 4");
    let p0 = bounds(&mut cx, Role::Tab, "Tab 2");
    let p1 = bounds(&mut cx, Role::Tab, "Tab 3");
    let p2 = bounds(&mut cx, Role::Tab, "Tab 4");
    let single = bounds(&mut cx, Role::Tab, "Tab 0");
    assert!(
        header[3] <= p0[1] && p0[3] <= p1[1] && p1[3] <= p2[1],
        "vertical minimal folder stack: {header:?} {p0:?} {p1:?} {p2:?}"
    );
    // Child tab pills start cleanly past the vertical guide rail so the rail
    // never runs underneath a selected child's candy pill.
    let rail = cx
        .rect_of_key("split-guide-rail")
        .expect("split guide rail present");
    assert!(
        rail[0] + rail[2] < p0[0],
        "guide rail ({rail:?}) stays strictly to the left of child pill ({p0:?})"
    );
    assert!(
        (p0[2] - single[2]).abs() < 1.0
            && (p1[2] - single[2]).abs() < 1.0
            && (p2[2] - single[2]).abs() < 1.0,
        "child pills align flush on the trailing edge"
    );
    // The disclosure beside the active split's header folds and unfolds it.
    let fold = bounds(&mut cx, Role::Button, "Tab 2 panes");
    press(&mut cx, fold);
    assert!(
        !labels(&mut cx, Role::Tab)
            .iter()
            .any(|t| t == "Tab 2" || t == "Tab 3" || t == "Tab 4"),
        "collapsed hides child panes"
    );
    press(&mut cx, fold);
    assert!(
        labels(&mut cx, Role::Tab).iter().any(|t| t == "Tab 2")
            && labels(&mut cx, Role::Tab).iter().any(|t| t == "Tab 4"),
        "expanded restores all panes"
    );
}

#[test]
fn clicking_an_inactive_split_header_switches_to_it_immediately() {
    let mut cx = SecantDriver::mount_product(with_split);
    // Active tab is Tab 0 (outside the split); collapse the split first via state.
    cx.host(|state| {
        state.collapsed_today_splits.insert(5);
    });
    let header = bounds(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    take_events();
    press(&mut cx, header);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_selected") && json.contains(&key(2).uuid().to_string())),
        "clicking an inactive combined split switches directly to it: {events:#?}"
    );
    // Still collapsed as a combined tab, until its disclosure is pressed.
    assert!(
        !labels(&mut cx, Role::Tab).iter().any(|t| t == "Tab 2"),
        "switching keeps collapsed state until the disclosure is pressed"
    );
    cx.host(|state| state.active_tab_id = Some(key(2)));
    let fold = bounds(&mut cx, Role::Button, "Tab 2 panes");
    press(&mut cx, fold);
    assert!(
        labels(&mut cx, Role::Tab)
            .iter()
            .any(|t| t == "Tab 2" && labels(&mut cx, Role::Tab).contains(&"Tab 3".to_string())),
        "the disclosure expands it"
    );
}

#[test]
fn double_clicking_a_today_split_header_renames_it_inline_and_outside_click_commits() {
    let mut cx = SecantDriver::mount_product(with_split);
    let header = centre(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    cx.mouse(2, header.0, header.1, u32::MAX, 0, 0);
    cx.mouse(0, header.0, header.1, 0, 0, 2);
    cx.mouse(1, header.0, header.1, 0, 0, 2);
    assert!(
        labels(&mut cx, Role::TextInput)
            .iter()
            .any(|l| l == "Rename"),
        "inline rename field opened: {:?}",
        labels(&mut cx, Role::TextInput)
    );
    cx.key(&Keystroke::parse("cmd-a"));
    type_text(&mut cx, "Research");
    // Clicking outside the rename input exits edit mode and commits the edit.
    let outside = centre(&mut cx, Role::Tab, "Tab 0");
    cx.mouse(0, outside.0, outside.1, 0, 0, 1);
    cx.mouse(1, outside.0, outside.1, 0, 0, 1);
    assert!(
        !labels(&mut cx, Role::TextInput)
            .iter()
            .any(|l| l == "Rename"),
        "clicking outside exits inline rename"
    );
    assert!(
        labels(&mut cx, Role::Tab).iter().any(|l| l == "Research"),
        "custom split name committed on outside click: {:?}",
        labels(&mut cx, Role::Tab)
    );
    assert!(
        labels(&mut cx, Role::Tab).iter().any(|l| l == "Tab 2"),
        "panes stay addressable underneath"
    );
}

#[test]
fn default_split_title_shortens_verbose_page_titles() {
    assert_eq!(
        crate::state::default_split_title([
            (
                "Gmail: Secure, AI-Powered Email for Everyone",
                "https://mail.google.com/"
            ),
            (
                "Wikipedia, the free encyclopedia",
                "https://en.wikipedia.org/"
            ),
        ]),
        "Gmail · Wikipedia"
    );
    assert_eq!(
        crate::state::default_split_title([
            (
                "(14) Inbox - you@gmail.com - Gmail",
                "https://mail.google.com/"
            ),
            (
                "GitHub · Build and ship software on a single, collaborative platform",
                "https://github.com/"
            ),
        ]),
        "Inbox · GitHub"
    );
    assert_eq!(
        crate::state::default_split_title([
            ("", "https://www.linear.app/inbox"),
            ("Docs", "https://docs.example/"),
        ]),
        "Linear · Docs"
    );
}

#[test]
fn a_press_on_the_indicator_separates_the_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    let header = centre(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    cx.mouse(2, header.0, header.1, u32::MAX, 0, 0);
    let at = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    take_events();
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let closes: Vec<_> = events
        .iter()
        .filter(|json| json.contains(r#""type":"split_close""#))
        .collect();
    assert_eq!(closes.len(), 1, "{events:#?}");
    assert!(
        closes[0].contains(&key(2).uuid().to_string()),
        "{}",
        closes[0]
    );
    assert!(
        !events.iter().any(|json| json.contains("tab_selected")),
        "the press is the indicator's own: {events:#?}"
    );
}

#[test]
fn a_right_press_on_the_indicator_opens_the_split_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    let header = centre(&mut cx, Role::Tab, "Tab 2 · Tab 3");
    cx.mouse(2, header.0, header.1, u32::MAX, 0, 0);
    let at = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    take_events();
    cx.mouse(0, at.0, at.1, 1, 0, 1);
    cx.mouse(1, at.0, at.1, 1, 0, 1);
    let events = take_events();
    assert!(
        !events.iter().any(|json| json.contains("split_close")),
        "a right press does not separate: {events:#?}"
    );
    let menus: Vec<_> = events
        .iter()
        .filter(|json| json.contains("tab_context_requested"))
        .collect();
    assert_eq!(menus.len(), 1, "{events:#?}");
    assert!(
        menus[0].contains(&key(2).uuid().to_string()),
        "the split's menu, asked for its lead tab: {}",
        menus[0]
    );
}

#[test]
fn a_half_of_the_tile_selects_closes_and_asks_for_its_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = centre(&mut cx, Role::Tab, "Tab 3");
    take_events();
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_selected") && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
    cx.mouse(0, at.0, at.1, 1, 0, 1);
    cx.mouse(1, at.0, at.1, 1, 0, 1);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_context_requested")
                && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
    let close = centre(&mut cx, Role::Button, "Close Tab 3");
    cx.mouse(2, close.0, close.1, 0, 0, 0);
    cx.mouse(0, close.0, close.1, 0, 0, 1);
    cx.mouse(1, close.0, close.1, 0, 0, 1);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_closed") && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
}

// ---- the command bar's split commands -------------------------------------------

use super::super::behaviour_gate::Keystroke;
use crate::commands::Command;

/// The labels of the nodes with `role`, in tree order.
fn labels(cx: &mut SecantDriver, role: Role) -> Vec<String> {
    cx.tree()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect()
}

fn type_text(cx: &mut SecantDriver, text: &str) {
    for c in text.chars() {
        cx.key(&Keystroke::parse(&c.to_string()));
    }
}

#[test]
fn add_split_view_lists_the_tabs_the_shown_one_can_pair_with() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.host(|state| state.active_tab_id = Some(key(1)));
    take_events();
    cx.command(Command::AddSplitView);
    assert!(
        labels(&mut cx, Role::TextInput)
            .iter()
            .any(|name| name == "Split with…"),
        "{:?}",
        labels(&mut cx, Role::TextInput)
    );
    let rows = labels(&mut cx, Role::ListItem);
    // Not the shown tab, not the split's panes; no commands, no search.
    assert_eq!(rows, ["Tab 0", "Tab 4"], "{rows:?}");
    type_text(&mut cx, "4");
    assert_eq!(labels(&mut cx, Role::ListItem), ["Tab 4"]);
    take_events();
    cx.key(&Keystroke::parse("enter"));
    let events = take_events();
    assert!(
        !events
            .iter()
            .any(|json| json.contains("palette_query") || json.contains("navigate")),
        "{events:#?}"
    );
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(
        created[0].contains(&key(4).uuid().to_string()),
        "{}",
        created[0]
    );
}

#[test]
fn the_command_bar_offers_the_split_command_that_would_act() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(
        rows.iter().any(|row| row == "Add Split View"),
        "a single tab can split: {rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row == "Separate Split"),
        "it is in no split: {rows:?}"
    );
    cx.key(&Keystroke::parse("escape"));

    cx.host(|state| state.active_tab_id = Some(key(2)));
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(rows.iter().any(|row| row == "Separate Split"), "{rows:?}");
    assert!(
        !rows.iter().any(|row| row == "Add Split View"),
        "a pane does not split again: {rows:?}"
    );
}

#[test]
fn separate_split_separates_the_shown_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.host(|state| state.active_tab_id = Some(key(3)));
    take_events();
    cx.command(Command::SeparateSplit);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains(r#""type":"split_close""#)
                && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
    // A pane cannot open "Split with…".
    cx.command(Command::AddSplitView);
    assert!(
        !labels(&mut cx, Role::TextInput)
            .iter()
            .any(|name| name == "Split with…")
    );
}

#[test]
fn split_commands_on_a_single_tab_with_no_partner_do_nothing() {
    fn alone(state: &mut WindowState) {
        state.tabs = vec![tab(0)];
        state.active_tab_id = Some(key(0));
    }
    let mut cx = SecantDriver::mount_product(alone);
    take_events();
    cx.command(Command::AddSplitView);
    cx.command(Command::SeparateSplit);
    assert!(
        !labels(&mut cx, Role::TextInput)
            .iter()
            .any(|name| name == "Split with…")
    );
    let events = take_events();
    assert!(
        !events.iter().any(|json| json.contains("split_")),
        "{events:#?}"
    );
}

#[test]
fn the_top_bar_split_button_opens_split_with_or_the_split_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.a11y_click(Role::Button, "Split View");
    assert!(
        labels(&mut cx, Role::TextInput)
            .iter()
            .any(|name| name == "Split with…")
    );
    cx.key(&Keystroke::parse("escape"));
    cx.host(|state| {
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.5);
    });
    take_events();
    cx.a11y_click(Role::Button, "Split View Options");
    let events = take_events();
    // The pane's split menu is the host's native one, asked for its tab.
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_context_requested")
                && json.contains(&key(2).uuid().to_string())),
        "{events:#?}"
    );
    assert!(
        !events.iter().any(|json| json.contains("split_close")),
        "{events:#?}"
    );
}

/// Split View's keys: each asks the host about the shown split, and a tab in no
/// split asks nothing.
#[test]
fn swap_focus_other_and_reset_ask_the_host_about_the_shown_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    take_events();
    cx.command(Command::SwapSplitSides);
    cx.command(Command::FocusOtherPane);
    cx.command(Command::ResetSplitRatio);
    assert!(
        take_events()
            .iter()
            .all(|json| !json.contains("split_") && !json.contains("tab_selected")),
        "Tab 0 is in no split"
    );

    cx.host(|state| {
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.62);
    });
    take_events();
    cx.command(Command::SwapSplitSides);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains(r#""type":"split_swap""#)
                && json.contains(&key(2).uuid().to_string())),
        "{events:#?}"
    );
    cx.command(Command::FocusOtherPane);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_selected") && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
    cx.command(Command::ResetSplitRatio);
    let events = take_events();
    let reset = events
        .iter()
        .find(|json| json.contains(r#""type":"split_ratio_committed""#))
        .unwrap_or_else(|| panic!("{events:#?}"));
    assert!(
        reset.contains(r#""ratio":0.5"#) && reset.contains(&key(2).uuid().to_string()),
        "{reset}"
    );
}

/// "Reset Split to Equal Widths" is offered only while the panes are
/// uneven; Swap and Focus Other only on a pane.
#[test]
fn the_command_bar_offers_reset_only_for_uneven_panes() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.host(|state| {
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.5);
    });
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(rows.iter().any(|row| row == "Swap Split Sides"), "{rows:?}");
    assert!(
        !rows.iter().any(|row| row == "Reset Split to Equal Widths"),
        "{rows:?}"
    );
    cx.key(&Keystroke::parse("escape"));
    cx.host(|state| state.page_panes.split_ratio = Some(0.62));
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(
        rows.iter().any(|row| row == "Reset Split to Equal Widths"),
        "{rows:?}"
    );
}

/// "Split with…" takes a URL or a search too: Return with no tab row
/// chosen opens it as the trailing pane, in one request.
#[test]
fn split_with_opens_a_typed_url_beside_the_shown_tab() {
    let mut cx = SecantDriver::mount_product(seed);
    cx.command(Command::AddSplitView);
    type_text(&mut cx, "example.com/x");
    assert!(
        labels(&mut cx, Role::ListItem)
            .iter()
            .all(|row| !row.starts_with("Tab ")),
        "no tab matches"
    );
    take_events();
    cx.key(&Keystroke::parse("enter"));
    let events = take_events();
    let opened: Vec<_> = events
        .iter()
        .filter(|json| json.contains(r#""type":"split_open_url""#))
        .collect();
    assert_eq!(opened.len(), 1, "{events:#?}");
    assert!(
        opened[0].contains(r#""input":"example.com/x""#) && opened[0].contains(r#""side":"right""#),
        "{}",
        opened[0]
    );
    assert!(
        opened[0].contains(&key(0).uuid().to_string()),
        "anchored on the shown tab: {}",
        opened[0]
    );
    assert!(
        !events
            .iter()
            .any(|json| json.contains(r#""type":"navigate""#) || json.contains("split_create")),
        "{events:#?}"
    );
}

// ---- the split divider ----------------------------------------------------

/// As [`with_split`], Tab 2's split shown at even widths.
fn shown_split(state: &mut WindowState) {
    with_split(state);
    state.active_tab_id = Some(key(2));
    state.page_panes.split_ratio = Some(0.5);
}

fn ratio_commits(events: &[String]) -> Vec<f32> {
    events
        .iter()
        .filter(|json| json.contains(r#""type":"split_ratio_committed""#))
        .map(|json| {
            let value: serde_json::Value = serde_json::from_str(json).expect("json");
            value["ratio"].as_f64().expect("a ratio") as f32
        })
        .collect()
}

#[test]
fn the_split_divider_is_a_separator_between_the_panes() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let [x0, _, x1, _] = bounds(&mut cx, Role::Splitter, "Resize split");
    let island = cx.read(|state| state.page_rect());
    let divider = cx
        .read(|state| state.split_divider())
        .expect("a split shows its divider");
    assert_eq!(
        (x0, x1 - x0),
        (divider.0 as f32, crate::devtools_dock::PANE_GAP as f32)
    );
    assert!(x0 > island.0 as f32 + crate::devtools_dock::MIN_SPLIT_PANE as f32 - 1.0);
}

#[test]
fn dragging_the_divider_resizes_live_and_commits_once_on_release() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let at = centre(&mut cx, Role::Splitter, "Resize split");
    take_events();
    cx.mouse(2, at.0, at.1, u32::MAX, 0, 0);
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    for step in 1..=6 {
        cx.mouse(2, at.0 + 15.0 * step as f32, at.1, 0, 0, 1);
    }
    let live = cx.read(|state| state.shown_split_ratio()).unwrap();
    assert!(live > 0.5, "the panes follow the pointer: {live}");
    assert!(
        ratio_commits(&take_events()).is_empty(),
        "no commit mid-drag"
    );
    cx.mouse(1, at.0 + 90.0, at.1, 0, 0, 1);
    let commits = ratio_commits(&take_events());
    assert_eq!(commits.len(), 1, "{commits:?}");
    assert!(
        (commits[0] - live).abs() < 1e-4,
        "it commits what showed: {commits:?} vs {live}"
    );
    // Shown until the host answers; then the host's ratio is the layout's.
    assert_eq!(cx.read(|state| state.shown_split_ratio()), Some(live));
    cx.host(|state| {
        let facts = state.page_panes;
        state.answer_split_drag(facts);
    });
    assert_eq!(
        cx.read(|state| state.shown_split_ratio()),
        Some(0.5),
        "a refused commit leaves the old ratio"
    );
}

#[test]
fn the_divider_snaps_to_a_detent_with_a_tap_unless_command_is_held() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let at = centre(&mut cx, Role::Splitter, "Resize split");
    take_events();
    cx.mouse(2, at.0, at.1, u32::MAX, 0, 0);
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    // Off the half, then back within ten points of it.
    cx.mouse(2, at.0 + 40.0, at.1, 0, 0, 1);
    cx.mouse(2, at.0 + 6.0, at.1, 0, 0, 1);
    assert_eq!(cx.read(|state| state.shown_split_ratio()), Some(0.5));
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains(r#""pattern":"alignment""#)),
        "{events:#?}"
    );
    // Command held (bit 8 of the host's mouse modifiers).
    cx.mouse(2, at.0 + 40.0, at.1, 0, 8, 1);
    cx.mouse(2, at.0 + 6.0, at.1, 0, 8, 1);
    let free = cx.read(|state| state.shown_split_ratio()).unwrap();
    assert!(free > 0.5, "no snap while Command is held: {free}");
    cx.mouse(1, at.0 + 6.0, at.1, 0, 8, 1);
}

#[test]
fn arrows_nudge_the_divider_and_a_double_click_evens_it() {
    fn uneven(state: &mut WindowState) {
        shown_split(state);
        state.page_panes.split_ratio = Some(0.6);
    }
    let mut cx = SecantDriver::mount_product(uneven);
    let at = centre(&mut cx, Role::Splitter, "Resize split");
    cx.mouse(2, at.0, at.1, u32::MAX, 0, 0);
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    take_events();
    cx.mouse(0, at.0, at.1, 0, 0, 2);
    cx.mouse(1, at.0, at.1, 0, 0, 2);
    assert_eq!(ratio_commits(&take_events()), [0.5], "double-click resets");
    cx.host(|state| {
        let facts = state.page_panes;
        state.answer_split_drag(facts);
    });
    cx.a11y_focus(Role::Splitter, "Resize split");
    cx.key(&Keystroke::parse("left"));
    let commits = ratio_commits(&take_events());
    assert_eq!(commits.len(), 1);
    assert!((commits[0] - 0.59).abs() < 1e-4, "{commits:?}");
    cx.host(|state| {
        let facts = state.page_panes;
        state.answer_split_drag(facts);
    });
    cx.key(&Keystroke::parse("shift-right"));
    let commits = ratio_commits(&take_events());
    assert!((commits[0] - 0.64).abs() < 1e-4, "{commits:?}");
}

// ---- per-pane bars --------------------------------------------------------

/// The nodes `role` and `label` name, left to right: `[x0, y0, x1, y1]`.
fn all_bounds(cx: &mut SecantDriver, role: Role, label: &str) -> Vec<[f32; 4]> {
    let tree = cx.tree();
    let mut found: Vec<[f32; 4]> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role && node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .map(|r| [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32])
        .collect();
    found.sort_by(|a, b| a[0].total_cmp(&b[0]));
    found
}

fn press(cx: &mut SecantDriver, [x0, y0, x1, y1]: [f32; 4]) {
    let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    cx.mouse(2, x, y, u32::MAX, 0, 0);
    cx.mouse(0, x, y, 0, 0, 1);
    cx.mouse(1, x, y, 0, 0, 1);
}

/// Tab 2 shown on the left, Tab 3 (with history of its own) on the right.
fn panes_with_history(state: &mut WindowState) {
    shown_split(state);
    state.tabs[3].can_go_back = true;
    state.tabs[3].url = "https://example.org/page".into();
}

#[test]
fn each_pane_wears_its_own_bar_over_its_own_card() {
    let mut cx = SecantDriver::mount_product(panes_with_history);
    let divider = cx.read(|state| state.split_divider()).expect("split");
    let backs = all_bounds(&mut cx, Role::Button, "Back");
    assert_eq!(backs.len(), 2, "{backs:?}");
    assert!(
        backs[0][2] <= divider.0 as f32 && backs[1][0] >= (divider.0 + divider.2) as f32,
        "one bar per card: {backs:?}"
    );
    // The shown pane's card has the ring.
    let ring = cx
        .rect_of_key(crate::frame::secant_top_bar::PANE_RING)
        .expect("the shown pane has a ring");
    assert!(
        ring[0] + ring[2] <= divider.0 as f32 + 2.0,
        "around the leading card: {ring:?}"
    );
    // The shown pane's bar closes its own tab; the other bar closes the other.
    take_events();
    cx.a11y_click(Role::Button, "Close Tab 3");
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains("tab_closed") && json.contains(&key(3).uuid().to_string())),
        "{events:#?}"
    );
}

#[test]
fn the_other_panes_bar_navigates_its_own_tab_and_its_address_shows_it() {
    let mut cx = SecantDriver::mount_product(panes_with_history);
    let backs = all_bounds(&mut cx, Role::Button, "Back");
    take_events();
    press(&mut cx, backs[1]);
    let events = take_events();
    let back = events
        .iter()
        .find(|json| json.contains(r#""type":"nav_back""#))
        .unwrap_or_else(|| panic!("{events:#?}"));
    assert!(
        back.contains(&key(3).uuid().to_string()),
        "it names its own tab: {back}"
    );
    // The shown pane's back names no tab: the host's shown pane.
    cx.host(|state| state.can_go_back = true);
    let backs = all_bounds(&mut cx, Role::Button, "Back");
    take_events();
    press(&mut cx, backs[0]);
    let events = take_events();
    let back = events
        .iter()
        .find(|json| json.contains(r#""type":"nav_back""#))
        .unwrap_or_else(|| panic!("{events:#?}"));
    assert!(!back.contains("target"), "{back}");
}

#[test]
fn the_ring_follows_the_shown_pane() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let divider = cx.read(|state| state.split_divider()).expect("split");
    cx.host(|state| state.active_tab_id = Some(key(3)));
    cx.dwell(400);
    let ring = cx
        .rect_of_key(crate::frame::secant_top_bar::PANE_RING)
        .expect("ring");
    assert!(
        ring[0] >= (divider.0 + divider.2) as f32 - 2.0,
        "around the trailing card now: {ring:?}"
    );
}

// ---- saved splits ---------------------------------------------------------

use crate::state::{ProfileKey, SavedTab, SavedTarget, SplitLayout};

fn saved_row(n: u128, title: &str, depth: u8) -> SavedTab {
    SavedTab {
        target: SavedTarget::new(
            ProfileKey::new("Default"),
            super::super::test_frame::SPACE,
            uuid::Uuid::from_u128(0x1000 + n),
        ),
        title: title.into(),
        url: format!("https://{}.example/", title.to_lowercase()),
        favicon_png: None,
        tab_key: None,
        is_favorite: false,
        favorite_index: 0,
        icon: String::new(),
        is_folder: false,
        depth,
        has_peek: false,
        peek_is_loading: false,
        peek_favicon_png: None,
        split_layout: None,
        folder_open: false,
    }
}

fn split_folder(n: u128, layout: SplitLayout) -> SavedTab {
    SavedTab {
        is_folder: true,
        folder_open: true,
        url: String::new(),
        split_layout: Some(layout),
        ..saved_row(n, "", 0)
    }
}

/// Today as [`seed`]; Saved: an unnamed saved split of Docs and Mail, then
/// Notes.
fn saved_split(state: &mut WindowState) {
    seed(state);
    state.saved_tabs = vec![
        split_folder(1, SplitLayout::SideBySide),
        saved_row(2, "Docs", 1),
        saved_row(3, "Mail", 1),
        saved_row(4, "Notes", 0),
    ];
}

fn saved_uuid(n: u128) -> String {
    uuid::Uuid::from_u128(0x1000 + n).to_string()
}

fn saved_events<'a>(events: &'a [String], kind: &str) -> Vec<&'a String> {
    events
        .iter()
        .filter(|json| json.contains(&format!(r#""type":"{kind}""#)))
        .collect()
}

#[test]
fn saved_split_accepts_two_to_four_direct_url_rows() {
    let space = super::super::test_frame::SPACE;
    let mut state = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
    state.saved_tabs = vec![
        split_folder(1, SplitLayout::Stacked),
        saved_row(2, "Docs", 1),
        saved_row(3, "Mail", 1),
    ];
    let key = state.saved_tabs[0].key();
    let split = state
        .saved_split(space, &key)
        .expect("two rows: a saved split");
    assert_eq!(split.layout, SplitLayout::Stacked);
    assert_eq!(split.panes, [1, 2]);
    assert_eq!(
        state.saved_split_title(&state.saved_tabs[0], &split),
        "Docs · Mail"
    );
    state.saved_tabs[0].title = "Research".into();
    assert_eq!(
        state.saved_split_title(&state.saved_tabs[0], &split),
        "Research"
    );

    for n in 4..=5 {
        state.saved_tabs.push(saved_row(n, "News", 1));
        assert_eq!(
            state.saved_split(space, &key).unwrap().panes,
            (1..n as usize).collect::<Vec<_>>()
        );
        assert_eq!(state.visible_saved_rows(space).len(), 1);
    }
    state.saved_tabs.push(saved_row(6, "Extra", 1));
    let malformed: [Vec<SavedTab>; 4] = [
        vec![
            split_folder(1, SplitLayout::SideBySide),
            saved_row(2, "Docs", 1),
        ],
        state.saved_tabs.clone(),
        vec![
            split_folder(1, SplitLayout::SideBySide),
            saved_row(2, "Docs", 1),
            SavedTab {
                is_folder: true,
                url: String::new(),
                ..saved_row(3, "Inner", 1)
            },
        ],
        // The entry on a URL row means nothing.
        vec![
            SavedTab {
                split_layout: Some(SplitLayout::SideBySide),
                ..saved_row(1, "Docs", 0)
            },
            saved_row(2, "Mail", 0),
            saved_row(3, "Notes", 0),
        ],
    ];
    for rows in malformed {
        state.saved_tabs = rows;
        let key = state.saved_tabs[0].key();
        assert_eq!(
            state.saved_split(space, &key),
            None,
            "{:?}",
            state
                .saved_tabs
                .iter()
                .map(|row| &row.title)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn four_saved_panes_are_addressable_and_leave_the_next_row_alone() {
    let mut cx = SecantDriver::mount_product(|state| {
        saved_split(state);
        state.saved_tabs.insert(3, saved_row(5, "Calendar", 1));
        state.saved_tabs.insert(4, saved_row(6, "Issues", 1));
    });
    let header = bounds(&mut cx, Role::Tab, "Docs · Mail +2");
    let third = bounds(&mut cx, Role::Tab, "Calendar");
    let fourth = bounds(&mut cx, Role::Tab, "Issues");
    let next = bounds(&mut cx, Role::Tab, "Notes");
    assert!(header[3] <= third[1] && third[3] <= fourth[1] && fourth[3] <= next[1]);
    for (pane, id) in [(third, 5), (fourth, 6)] {
        take_events();
        press(&mut cx, pane);
        let events = take_events();
        let activated = saved_events(&events, "saved_tab_activated");
        assert_eq!(activated.len(), 1, "{events:#?}");
        assert!(activated[0].contains(&saved_uuid(id)));
    }
}

#[test]
fn an_unnamed_saved_split_is_a_minimal_folder_whose_panes_are_each_addressable() {
    let mut cx = SecantDriver::mount_product(saved_split);
    let (header, docs, mail, notes) = (
        bounds(&mut cx, Role::Tab, "Docs · Mail"),
        bounds(&mut cx, Role::Tab, "Docs"),
        bounds(&mut cx, Role::Tab, "Mail"),
        bounds(&mut cx, Role::Tab, "Notes"),
    );
    assert!(
        header[3] <= docs[1] && docs[3] <= mail[1] && mail[3] <= notes[1],
        "vertical minimal folder stack"
    );
    assert!(
        docs[0] > header[0] && mail[0] > header[0],
        "child pills are indented cleanly past the guide rail"
    );
    assert!(
        (docs[2] - notes[2]).abs() < 1.0 && (mail[2] - notes[2]).abs() < 1.0,
        "child pills align flush on trailing edge"
    );
    take_events();
    press(&mut cx, mail);
    let events = take_events();
    let activated = saved_events(&events, "saved_tab_activated");
    assert_eq!(activated.len(), 1, "{events:#?}");
    assert!(
        activated[0].contains(&saved_uuid(3)),
        "the pane pressed is the one shown: {}",
        activated[0]
    );
    // Its right button asks for the split's menu, built for the folder.
    let (x, y) = ((docs[0] + docs[2]) / 2.0, (docs[1] + docs[3]) / 2.0);
    cx.mouse(0, x, y, 1, 0, 1);
    cx.mouse(1, x, y, 1, 0, 1);
    let events = take_events();
    let menus = saved_events(&events, "saved_folder_context_requested");
    assert_eq!(menus.len(), 1, "{events:#?}");
    assert!(menus[0].contains(&saved_uuid(1)), "{}", menus[0]);
}

#[test]
fn a_named_saved_split_switches_when_inactive_and_folds_by_its_disclosure() {
    fn named(state: &mut WindowState) {
        saved_split(state);
        state.saved_tabs[0].title = "Research".into();
        state.saved_tabs[0].icon = "phosphor:books".into();
        state.saved_tabs[1].tab_key = Some(key(2));
        state.saved_tabs[2].tab_key = Some(key(3));
    }
    let mut cx = SecantDriver::mount_product(named);
    let header = bounds(&mut cx, Role::Tab, "Research");
    let docs = bounds(&mut cx, Role::Tab, "Docs");
    assert!(
        header[3] <= docs[1],
        "panes sit directly underneath the named split header"
    );
    // Inactive: clicking the header switches directly to the split.
    take_events();
    press(&mut cx, header);
    let events = take_events();
    let activated = saved_events(&events, "saved_tab_activated");
    assert_eq!(
        activated.len(),
        1,
        "clicking inactive saved split header activates it: {events:#?}"
    );
    assert!(
        activated[0].contains(&saved_uuid(2)),
        "activates lead pane: {}",
        activated[0]
    );
    // Active: its disclosure collapses and expands the minimal folder.
    cx.host(|state| state.active_tab_id = Some(key(2)));
    let fold = bounds(&mut cx, Role::Button, "Research panes");
    press(&mut cx, fold);
    assert_eq!(
        saved_events(&take_events(), "saved_folder_toggled").len(),
        1
    );
    cx.host(|state| state.saved_tabs[0].folder_open = false);
    assert!(
        !labels(&mut cx, Role::Tab)
            .iter()
            .any(|row| row == "Docs" || row == "Mail"),
        "collapsed hides panes"
    );
    press(&mut cx, fold);
    assert_eq!(
        saved_events(&take_events(), "saved_folder_toggled").len(),
        1
    );
    cx.host(|state| state.saved_tabs[0].folder_open = true);
    assert!(
        labels(&mut cx, Role::Tab).iter().any(|row| row == "Docs")
            && labels(&mut cx, Role::Tab).iter().any(|row| row == "Mail"),
        "expanded shows panes again"
    );
}

#[test]
fn the_saved_split_tiles_end_control_unloads_a_loaded_split_and_removes_an_unloaded_one() {
    fn loaded(state: &mut WindowState) {
        saved_split(state);
        state.tabs.push(tab(7));
        state.tabs.push(tab(8));
        state.tabs[5].split_group = 9;
        state.tabs[6].split_group = 9;
        state.saved_tabs[1].tab_key = Some(key(7));
        state.saved_tabs[2].tab_key = Some(key(8));
    }
    let mut cx = SecantDriver::mount_product(loaded);
    assert!(
        !labels(&mut cx, Role::Tab).iter().any(|row| row == "Tab 7"),
        "a loaded saved split's tabs are not in Today"
    );
    let header = bounds(&mut cx, Role::Tab, "Docs · Mail");
    cx.mouse(
        2,
        (header[0] + header[2]) / 2.0,
        (header[1] + header[3]) / 2.0,
        0,
        0,
        0,
    );
    take_events();
    cx.a11y_click(Role::Button, "Unload Docs · Mail");
    let events = take_events();
    let unloads = saved_events(&events, "saved_tab_unloaded");
    assert_eq!(unloads.len(), 1, "{events:#?}");
    assert!(
        unloads[0].contains(&saved_uuid(1)),
        "both panes unload: {}",
        unloads[0]
    );

    let mut cx = SecantDriver::mount_product(saved_split);
    let header = bounds(&mut cx, Role::Tab, "Docs · Mail");
    cx.mouse(
        2,
        (header[0] + header[2]) / 2.0,
        (header[1] + header[3]) / 2.0,
        0,
        0,
        0,
    );
    take_events();
    cx.a11y_click(Role::Button, "Remove Docs · Mail");
    let events = take_events();
    let removes = saved_events(&events, "saved_tab_removed");
    assert_eq!(removes.len(), 1, "{events:#?}");
    assert!(removes[0].contains(&saved_uuid(1)), "{}", removes[0]);
}

// ---- stacked layout -------------------------------------------------------

#[test]
fn a_stacked_split_turns_its_divider_and_its_indicator() {
    fn stacked(state: &mut WindowState) {
        shown_split(state);
        state.tabs[2].split_stacked = true;
        state.tabs[3].split_stacked = true;
        state.page_panes.stacked = true;
    }
    let mut cx = SecantDriver::mount_product(stacked);
    let [x0, y0, x1, y1] = bounds(&mut cx, Role::Splitter, "Resize split");
    assert!(
        x1 - x0 > y1 - y0,
        "the divider runs across: {:?}",
        [x0, y0, x1, y1]
    );
    let island = cx.read(|state| state.page_rect());
    assert!(
        y0 > island.1 as f32 + crate::devtools_dock::split_min_pane(true) as f32 - 1.0,
        "between an upper and a lower pane"
    );
    // The other pane's bar stands under the divider, over its own card.
    let backs = {
        let mut backs = all_bounds(&mut cx, Role::Button, "Back");
        backs.sort_by(|a, b| a[1].total_cmp(&b[1]));
        backs
    };
    assert_eq!(backs.len(), 2, "{backs:?}");
    assert!(
        backs[1][1] >= y1,
        "the lower pane's bar is below the divider: {backs:?}"
    );
}

// ---- page-edge drop targets -----------------------------------------------

fn page_drops(events: &[String]) -> Vec<&String> {
    events
        .iter()
        .filter(|json| {
            json.contains(r#""type":"split_create""#)
                || json.contains(r#""type":"split_replace_pane""#)
        })
        .collect()
}

/// Press on Today tab `from` and carry it to `to`, holding there.
fn carry_to(cx: &mut SecantDriver, from: &str, to: (f32, f32)) {
    let start = centre(cx, Role::Tab, from);
    cx.mouse(2, start.0, start.1, u32::MAX, 0, 0);
    cx.mouse(0, start.0, start.1, 0, 0, 1);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        cx.mouse(
            2,
            start.0 + (to.0 - start.0) * t,
            start.1 + (to.1 - start.1) * t,
            0,
            0,
            1,
        );
    }
    for _ in 0..3 {
        cx.mouse(2, to.0, to.1, 0, 0, 1);
    }
}

fn durable_sources(state: &mut WindowState) {
    seed(state);
    let mut docs = saved_row(1, "Docs", 0);
    docs.is_favorite = true;
    let mut mail = saved_row(2, "Mail", 0);
    mail.is_favorite = true;
    mail.favorite_index = 1;
    mail.tab_key = Some(key(1));
    let mut notes = saved_row(3, "Notes", 0);
    notes.tab_key = Some(key(2));
    state.saved_tabs = vec![docs, mail, notes, saved_row(4, "Paper", 0)];
}

fn assert_sidebar_pair(events: &[String], left: &str, right: &str) {
    let drops = saved_events(events, "sidebar_split_requested");
    assert_eq!(drops.len(), 1, "{events:#?}");
    let event: serde_json::Value = serde_json::from_str(drops[0]).unwrap();
    assert_eq!(
        event["space_id"],
        super::super::test_frame::SPACE.to_string()
    );
    for (index, id) in [left, right].iter().enumerate() {
        let row = &event["targets"][index];
        let field = if row["kind"] == "saved" {
            "saved_id"
        } else {
            "tab_id"
        };
        assert_eq!(row["target"][field], *id, "{event}");
    }
    for kind in [
        "saved_tab_activated",
        "saved_tab_removed",
        "favorite_demoted",
        "saved_tab_moved_to_folder",
        "tab_selected",
    ] {
        assert!(saved_events(events, kind).is_empty(), "{events:#?}");
    }
}

#[test]
fn a_held_saved_or_favorite_row_splits_without_unsaving() {
    for (from, onto, left, right) in [
        ("Notes", "Paper", saved_uuid(3), saved_uuid(4)),
        ("Paper", "Notes", saved_uuid(3), saved_uuid(4)),
        ("Docs", "Notes", saved_uuid(1), saved_uuid(3)),
        ("Notes", "Tab 3", saved_uuid(3), key(3).uuid().to_string()),
    ] {
        let mut cx = SecantDriver::mount_product(durable_sources);
        let rest = bounds(&mut cx, Role::Tab, onto);
        let at = carry_onto(&mut cx, from, onto);
        cx.dwell(200);
        let fraction = if from == "Paper" { 0.8 } else { 0.2 };
        let x = rest[0] + (rest[2] - rest[0]) * fraction;
        for _ in 0..3 {
            cx.mouse(2, x, at.1, 0, 0, 1);
        }
        take_events();
        cx.mouse(1, x, at.1, 0, 0, 1);
        assert_sidebar_pair(&take_events(), &left, &right);
    }
}

#[test]
fn split_picker_pairs_a_favorite_with_an_unloaded_saved_row_without_any_today_tabs() {
    fn only_saved(state: &mut WindowState) {
        durable_sources(state);
        state
            .tabs
            .retain(|tab| tab.key == key(1) || tab.key == key(2));
        state.active_tab_id = Some(key(1));
    }
    let mut cx = SecantDriver::mount_product(only_saved);
    cx.command(Command::AddSplitView);
    let rows = labels(&mut cx, Role::ListItem);
    assert_eq!(rows, ["Docs", "Notes", "Paper"]);
    type_text(&mut cx, "paper");
    take_events();
    cx.key(&Keystroke::parse("enter"));
    assert_sidebar_pair(&take_events(), &saved_uuid(2), &saved_uuid(4));
}

#[test]
fn a_page_edge_drop_accepts_saved_tabs_and_favorites_on_either_side() {
    for (from, active, fraction, left, right) in [
        ("Docs", 1, 0.2, saved_uuid(1), saved_uuid(2)),
        ("Paper", 2, 0.8, saved_uuid(3), saved_uuid(4)),
        ("Docs", 0, 0.8, key(0).uuid().to_string(), saved_uuid(1)),
    ] {
        let mut cx = SecantDriver::mount_product(durable_sources);
        match active {
            1 => cx.host(|state| state.active_tab_id = Some(key(1))),
            2 => cx.host(|state| state.active_tab_id = Some(key(2))),
            _ => {}
        }
        let (x, y, w, h) = cx.read(|state| state.page_rect());
        let at = (x as f32 + w as f32 * fraction, y as f32 + h as f32 / 2.);
        carry_to(&mut cx, from, at);
        take_events();
        cx.mouse(1, at.0, at.1, 0, 0, 1);
        assert_sidebar_pair(&take_events(), &left, &right);
    }
}

#[test]
fn a_split_preview_follows_the_pointer_then_retracts_without_a_drop() {
    let mut cx = SecantDriver::mount_product(seed);
    let start = centre(&mut cx, Role::Tab, "Tab 3");
    let page = cx.read(|state| state.page_rect());
    let (x, y, w, h) = page;
    let mid = y as f32 + h as f32 / 2.;
    take_events();
    carry_to(&mut cx, "Tab 3", (x as f32 + 16., mid));
    let [left, right] = crate::devtools_dock::split_panes_on(page, 0.5, false);
    assert_eq!(cx.read(|s| s.split_preview), right.0 - x);
    cx.mouse(2, x as f32 + w as f32 * 0.8, mid, 0, 0, 1);
    assert_eq!(cx.read(|s| s.split_preview), left.2 - w);
    assert_eq!(cx.read(|s| s.page_rect()), page);
    cx.mouse(2, start.0, start.1, 0, 0, 1);
    assert_eq!(cx.read(|s| s.split_preview), 0);
    cx.mouse(1, start.0, start.1, 0, 0, 1);
    let events = take_events();
    assert!(
        !events.iter().any(|e| e.contains("tab_selected")),
        "{events:#?}"
    );
    assert!(page_drops(&events).is_empty(), "{events:#?}");
    assert!(
        events
            .iter()
            .any(|e| e.contains("split_preview") && e.contains(r#""offset":0"#))
    );
}

#[test]
fn a_today_tab_dropped_on_a_pages_edge_splits_on_that_side() {
    for (fraction, side) in [(0.2, "left"), (0.8, "right")] {
        let mut cx = SecantDriver::mount_product(seed);
        let (x, y, w, h) = cx.read(|state| state.page_rect());
        let at = (x as f32 + w as f32 * fraction, y as f32 + h as f32 / 2.0);
        carry_to(&mut cx, "Tab 3", at);
        let label = if side == "left" {
            "Split to the left"
        } else {
            "Split to the right"
        };
        assert!(
            labels(&mut cx, Role::Group)
                .iter()
                .any(|group| group == label),
            "the target shows while the tab is held: {:?}",
            labels(&mut cx, Role::Group)
        );
        take_events();
        cx.mouse(1, at.0, at.1, 0, 0, 1);
        let events = take_events();
        let drops = page_drops(&events);
        assert_eq!(drops.len(), 1, "{events:#?}");
        assert!(
            drops[0].contains(&key(3).uuid().to_string())
                && drops[0].contains(&format!(r#""side":"{side}""#)),
            "{}",
            drops[0]
        );
        assert!(
            !events.iter().any(|json| json.contains("tab_reordered")),
            "{events:#?}"
        );
        assert!(
            !labels(&mut cx, Role::Group)
                .iter()
                .any(|group| group.starts_with("Split to")),
            "the targets go with the drag"
        );
    }
}

#[test]
fn over_a_split_the_drop_replaces_the_pane_under_the_pointer() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let divider = cx.read(|state| state.split_divider()).expect("split");
    let (_, y, _, h) = cx.read(|state| state.page_rect());
    let at = (
        (divider.0 + divider.2) as f32 + 60.0,
        y as f32 + h as f32 / 2.0,
    );
    carry_to(&mut cx, "Tab 4", at);
    take_events();
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let drops = page_drops(&events);
    assert_eq!(drops.len(), 1, "{events:#?}");
    let replaced: serde_json::Value = serde_json::from_str(drops[0]).expect("json");
    assert_eq!(replaced["type"], "split_replace_pane", "{}", drops[0]);
    assert_eq!(
        replaced["target"]["tab_id"],
        key(3).uuid().to_string(),
        "the trailing pane: {}",
        drops[0]
    );
    assert_eq!(
        replaced["replacement"]["tab_id"],
        key(4).uuid().to_string(),
        "{}",
        drops[0]
    );
}

#[test]
fn today_rows_move_through_intermediate_positions_on_split_and_separate() {
    let mut cx = SecantDriver::mount_product(seed);
    let row = format!("tab-{}", key(1).uuid());
    for group in [7, 0] {
        let before = cx.rect_of_key(&row).unwrap();
        cx.motion_frame(1.0, |state, _| {
            for tab in &mut state.tabs[..2] {
                tab.split_group = group;
            }
        });
        cx.motion_frame(0.045, |_, _| {});
        let mid = cx.rect_of_key(&row).unwrap();
        cx.motion_frame(0.85, |_, _| {});
        let end = cx.rect_of_key(&row).unwrap();
        for axis in [0, 1] {
            let progress = (mid[axis] - before[axis]) / (end[axis] - before[axis]);
            assert!(
                progress > 0.0 && progress < 1.0,
                "{group}: {before:?} → {mid:?} → {end:?}"
            );
        }
    }
}

#[test]
fn page_card_reverses_from_its_current_aspect_ratio() {
    let mut cx = SecantDriver::mount_product(seed);
    let (x, y, w, h) = cx.read(|s| s.page_rect());
    let center = (x + w / 2) as f32;
    let mid = (y + h / 2) as f32;
    carry_to(&mut cx, "Tab 4", (center, mid));
    let ratio = |cx: &mut SecantDriver| {
        let [_, _, width, height] = cx.rect_of_key("page-drag-card").unwrap();
        width / height
    };
    let full = ratio(&mut cx);
    let aim = |cx: &mut SecantDriver, x| {
        cx.motion_frame(0.01, |_, ui| {
            ui.input(secant::Input::PointerMove { x, y: mid });
        });
        cx.motion_frame(0.0, |_, _| {});
    };
    aim(&mut cx, x as f32 + 10.);
    cx.motion_frame(0.035, |_, _| {});
    let between = ratio(&mut cx);
    assert!(
        between > full * 0.51 && between < full * 0.95,
        "{full} → {between}"
    );
    aim(&mut cx, center);
    let reversed = ratio(&mut cx);
    assert!((reversed - between).abs() < full * 0.12);
    cx.motion_frame(0.045, |_, _| {});
    assert!(ratio(&mut cx) > reversed && ratio(&mut cx) < full);
    cx.motion_frame(0.1, |_, _| {});
    assert!((ratio(&mut cx) - full).abs() < 0.01);
}

#[test]
fn center_selects_while_an_edge_previews_a_proportional_card_and_taps_once() {
    const TITLE: &str = "North Valley Weather Office | Official Website with a very long title";
    let mut cx = SecantDriver::mount_product(|state| {
        seed(state);
        state.tabs[4].title = TITLE.into();
    });
    let (x, y, w, h) = cx.read(|state| state.page_rect());
    let mid = (y + h / 2) as f32;
    let center = (x + w / 2) as f32;
    carry_to(&mut cx, TITLE, (center, mid));
    let [_, _, wide, high] = cx.rect_of_key("page-drag-card").expect("whole page");
    assert_eq!(cx.read(|s| s.split_preview), 0);
    take_events();
    for offset in [16., 18., 16.] {
        cx.mouse(2, x as f32 + offset, mid, 0, 0, 1);
    }
    let [_, _, narrow, tall] = cx.rect_of_key("page-drag-card").expect("half page");
    let pane_width =
        cx.read(|s| crate::devtools_dock::split_panes_on(s.page_rect(), 0.5, false)[0].2);
    assert!(
        (wide / high * pane_width as f32 / w as f32 - narrow / tall).abs() < 0.01,
        "{wide}×{high} to {narrow}×{tall}"
    );
    let [_, _, width, height] = cx.rect_of_key("page-drag-title").expect("wrapped title");
    assert!(
        width <= narrow - 22. && (30.0..=46.).contains(&height),
        "{width}×{height} in {narrow}×{tall}"
    );
    let changes = take_events();
    assert_eq!(
        changes
            .iter()
            .filter(|e| e.contains(r#""pattern":"alignment""#))
            .count(),
        1,
        "{changes:?}"
    );
    cx.mouse(2, center, mid, 0, 0, 1);
    assert_eq!(cx.read(|s| s.split_preview), 0);
    take_events();
    cx.mouse(1, center, mid, 0, 0, 1);
    let events = take_events();
    assert_eq!(saved_events(&events, "tab_selected").len(), 1, "{events:?}");
    assert!(page_drops(&events).is_empty());
    assert!(!events.iter().any(|e| e.contains("haptic")));
}

#[test]
fn focus_cycles_through_all_four_and_pair_only_commands_stay_quiet() {
    let mut cx = SecantDriver::mount_product(|s| {
        shown_split(s);
        s.tabs[0].split_group = 5;
        s.tabs[1].split_group = 5;
        s.page_panes.pane_count = 4;
    });
    for index in 0..4 {
        cx.motion_frame(0.1, |s, _| s.active_tab_id = Some(key(index)));
        take_events();
        cx.command(Command::SwapSplitSides);
        cx.command(Command::ResetSplitRatio);
        cx.command(Command::FocusOtherPane);
        let events = take_events();
        assert!(
            !events.iter().any(
                |event| event.contains("split_swap") || event.contains("split_ratio_committed")
            )
        );
        let selections = saved_events(&events, "tab_selected");
        assert_eq!(selections.len(), 1);
        assert!(selections[0].contains(&key((index + 1) % 4).uuid().to_string()));
    }
}

#[test]
fn gaps_insert_on_the_split_axis_and_four_panes_only_replace() {
    for count in 2..=4 {
        for stacked in [false, true] {
            let mut cx = SecantDriver::mount_product(shown_split);
            if count >= 3 {
                cx.host(|s| {
                    s.tabs[1].split_group = 5;
                    s.page_panes.pane_count = 3;
                });
            }
            if count == 4 {
                cx.host(|s| {
                    s.tabs[0].split_group = 5;
                    s.page_panes.pane_count = 4;
                    s.active_tab_id = Some(key(3));
                });
            }
            if stacked {
                cx.host(|s| s.page_panes.stacked = true);
            }
            let rects = cx.read(|s| s.page_panes.rects(s.page_rect()));
            let (x, y, w, h) = rects[count - 1];
            let at = if stacked {
                ((x + w / 2) as f32, (y + h - 8) as f32)
            } else {
                ((x + w - 8) as f32, (y + h / 2) as f32)
            };
            carry_to(&mut cx, "Tab 4", at);
            let [_, _, width, height] = cx.rect_of_key("page-drag-card").expect("page preview");
            let (dw, dh) = cx.read(|s| {
                let facts = crate::devtools_dock::PaneFacts {
                    pane_count: (count + 1).min(4),
                    ..s.page_panes
                };
                let (_, _, w, h) = facts.rects(s.page_rect())[facts.count() - 1];
                (w as f32, h as f32 + crate::state::TOP_BAR_HEIGHT)
            });
            assert!(
                (width * dh - height * dw).abs() <= dw + dh,
                "{width}×{height} vs {dw}×{dh}"
            );
            assert_eq!(cx.read(|s| s.page_panes.rects(s.page_rect())), rects);
            take_events();
            cx.mouse(1, at.0, at.1, 0, 0, 1);
            let events = take_events();
            let drops = page_drops(&events);
            assert_eq!(drops.len(), 1, "{events:?}");
            let event: serde_json::Value = serde_json::from_str(drops[0]).unwrap();
            assert_eq!(event["target"]["tab_id"], key(3).uuid().to_string());
            assert_eq!(event["replacement"]["tab_id"], key(4).uuid().to_string());
            assert_eq!(event["side"].as_str(), (count < 4).then_some("right"));
        }
    }
}

#[test]
fn the_page_takes_no_tab_it_could_not_place() {
    // The shown tab itself, and a pane of a split, offer no target.
    let mut cx = SecantDriver::mount_product(with_split);
    let (x, y, w, h) = cx.read(|state| state.page_rect());
    let at = (x as f32 + w as f32 * 0.2, y as f32 + h as f32 / 2.0);
    for from in ["Tab 0", "Tab 2"] {
        carry_to(&mut cx, from, at);
        assert!(
            !labels(&mut cx, Role::Group)
                .iter()
                .any(|group| group.starts_with("Split to")),
            "{from}"
        );
        take_events();
        cx.mouse(1, at.0, at.1, 0, 0, 1);
        assert!(page_drops(&take_events()).is_empty(), "{from}");
    }
}

// ---- Peek to split --------------------------------------------------------

#[test]
fn the_peek_card_opens_its_page_in_split() {
    let mut cx = SecantDriver::mount_product(super::super::behaviour_gate::peek_seed);
    let control = bounds(&mut cx, Role::Button, crate::frame::PEEK_SPLIT_LABEL);
    take_events();
    press(&mut cx, control);
    let events = take_events();
    let opened = saved_events(&events, "peek_opened_in_split");
    assert_eq!(opened.len(), 1, "{events:#?}");
    assert!(
        opened[0].contains(&uuid::Uuid::from_u128(0xBEEF).to_string())
            && opened[0].contains(r#""generation":7"#),
        "{}",
        opened[0]
    );
    assert!(
        saved_events(&events, "peek_promoted").is_empty(),
        "{events:#?}"
    );
}
