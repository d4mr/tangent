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
        cx.mouse(2, start.0 + (to.0 - start.0) * t, start.1 + (to.1 - start.1) * t, 0, 0, 1);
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
    events.iter().filter(|json| json.contains(r#""type":"split_create""#)).collect()
}

#[test]
fn a_today_tab_held_on_another_splits_with_it() {
    let mut cx = SecantDriver::mount_product(seed);
    let at = carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    take_events();
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(created[0].contains(&key(2).uuid().to_string()), "the target joins the shown tab: {}", created[0]);
    assert!(events.iter().any(|json| json.contains(r#""pattern":"alignment""#)), "{events:#?}");
    assert!(!events.iter().any(|json| json.contains("tab_reordered")), "a split is not a reorder: {events:#?}");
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
    let reorder = events.iter().find(|json| json.contains("tab_reordered")).unwrap_or_else(|| panic!("{events:#?}"));
    assert!(reorder.contains(&key(1).uuid().to_string()), "{reorder}");
}

#[test]
fn the_engaged_row_previews_the_slot_on_the_dragged_tabs_side() {
    let mut cx = SecantDriver::mount_product(seed);
    let rest = bounds(&mut cx, Role::Tab, "Tab 2");
    carry_onto(&mut cx, "Tab 0", "Tab 2");
    cx.dwell(200);
    let engaged = bounds(&mut cx, Role::Tab, "Tab 2");
    let (rest_w, engaged_w) = (rest[2] - rest[0], engaged[2] - engaged[0]);
    assert!(engaged_w < rest_w * 0.6, "the target compresses to a half: {rest_w} -> {engaged_w}");
    // Tab 0 is higher in the list, so it becomes the leading pane: the slot
    // opens on the left and the target keeps the right half.
    assert!(engaged[0] > rest[0] + rest_w * 0.4, "the target holds the trailing half: {engaged:?} of {rest:?}");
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

#[test]
fn a_split_is_one_row_with_its_halves_side_by_side() {
    let mut cx = SecantDriver::mount_product(with_split);
    let (lead, trail, single) = (bounds(&mut cx, Role::Tab, "Tab 2"), bounds(&mut cx, Role::Tab, "Tab 3"), bounds(&mut cx, Role::Tab, "Tab 0"));
    assert_eq!((lead[1], lead[3]), (trail[1], trail[3]), "one row");
    assert_eq!(lead[3] - lead[1], single[3] - single[1], "of a row's height");
    assert!(lead[2] < trail[0], "the leading pane's half comes first");
    let indicator = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    assert!(lead[2] <= indicator.0 && indicator.0 <= trail[0], "the indicator sits between the halves");
}

#[test]
fn a_press_on_the_indicator_separates_the_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    take_events();
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    let closes: Vec<_> = events.iter().filter(|json| json.contains(r#""type":"split_close""#)).collect();
    assert_eq!(closes.len(), 1, "{events:#?}");
    assert!(closes[0].contains(&key(2).uuid().to_string()), "{}", closes[0]);
    assert!(!events.iter().any(|json| json.contains("tab_selected")), "the press is the indicator's own: {events:#?}");
}

#[test]
fn a_right_press_on_the_indicator_separates_the_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    take_events();
    cx.mouse(0, at.0, at.1, 1, 0, 1);
    cx.mouse(1, at.0, at.1, 1, 0, 1);
    let events = take_events();
    let closes: Vec<_> = events.iter().filter(|json| json.contains(r#""type":"split_close""#)).collect();
    assert_eq!(closes.len(), 1, "{events:#?}");
    assert!(!events.iter().any(|json| json.contains("tab_context_requested")), "not the tab's menu: {events:#?}");
}

#[test]
fn a_half_of_the_tile_selects_closes_and_asks_for_its_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = centre(&mut cx, Role::Tab, "Tab 3");
    take_events();
    cx.mouse(0, at.0, at.1, 0, 0, 1);
    cx.mouse(1, at.0, at.1, 0, 0, 1);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains("tab_selected") && json.contains(&key(3).uuid().to_string())), "{events:#?}");
    cx.mouse(0, at.0, at.1, 1, 0, 1);
    cx.mouse(1, at.0, at.1, 1, 0, 1);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains("tab_context_requested") && json.contains(&key(3).uuid().to_string())), "{events:#?}");
    let close = centre(&mut cx, Role::Button, "Close Tab 3");
    cx.mouse(2, close.0, close.1, 0, 0, 0);
    cx.mouse(0, close.0, close.1, 0, 0, 1);
    cx.mouse(1, close.0, close.1, 0, 0, 1);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains("tab_closed") && json.contains(&key(3).uuid().to_string())), "{events:#?}");
}

// ---- the command bar's split commands -------------------------------------------

use super::super::behaviour_gate::Keystroke;
use crate::commands::Command;

/// The labels of the nodes with `role`, in tree order.
fn labels(cx: &mut SecantDriver, role: Role) -> Vec<String> {
    cx.tree().nodes.iter().filter(|(_, node)| node.role() == role).filter_map(|(_, node)| node.label().map(str::to_string)).collect()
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
    assert!(labels(&mut cx, Role::TextInput).iter().any(|name| name == "Split with…"), "{:?}", labels(&mut cx, Role::TextInput));
    let rows = labels(&mut cx, Role::ListItem);
    // Not the shown tab, not the split's panes; no commands, no search.
    assert_eq!(rows, ["Tab 0", "Tab 4"], "{rows:?}");
    type_text(&mut cx, "4");
    assert_eq!(labels(&mut cx, Role::ListItem), ["Tab 4"]);
    take_events();
    cx.key(&Keystroke::parse("enter"));
    let events = take_events();
    assert!(!events.iter().any(|json| json.contains("palette_query") || json.contains("navigate")), "{events:#?}");
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(created[0].contains(&key(4).uuid().to_string()), "{}", created[0]);
}

#[test]
fn the_command_bar_offers_the_split_command_that_would_act() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(rows.iter().any(|row| row == "Add Split View"), "a single tab can split: {rows:?}");
    assert!(!rows.iter().any(|row| row == "Separate Split"), "it is in no split: {rows:?}");
    cx.key(&Keystroke::parse("escape"));

    cx.host(|state| state.active_tab_id = Some(key(2)));
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(rows.iter().any(|row| row == "Separate Split"), "{rows:?}");
    assert!(!rows.iter().any(|row| row == "Add Split View"), "a pane does not split again: {rows:?}");
}

#[test]
fn separate_split_separates_the_shown_split() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.host(|state| state.active_tab_id = Some(key(3)));
    take_events();
    cx.command(Command::SeparateSplit);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains(r#""type":"split_close""#) && json.contains(&key(3).uuid().to_string())), "{events:#?}");
    // A pane cannot open "Split with…".
    cx.command(Command::AddSplitView);
    assert!(!labels(&mut cx, Role::TextInput).iter().any(|name| name == "Split with…"));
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
    assert!(!labels(&mut cx, Role::TextInput).iter().any(|name| name == "Split with…"));
    let events = take_events();
    assert!(!events.iter().any(|json| json.contains("split_")), "{events:#?}");
}

#[test]
fn the_top_bar_split_button_opens_split_with_or_separates() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.a11y_click(Role::Button, "Split View");
    assert!(labels(&mut cx, Role::TextInput).iter().any(|name| name == "Split with…"));
    cx.key(&Keystroke::parse("escape"));
    cx.host(|state| state.active_tab_id = Some(key(2)));
    take_events();
    cx.a11y_click(Role::Button, "Separate Split");
    let events = take_events();
    assert!(events.iter().any(|json| json.contains(r#""type":"split_close""#) && json.contains(&key(2).uuid().to_string())), "{events:#?}");
}
