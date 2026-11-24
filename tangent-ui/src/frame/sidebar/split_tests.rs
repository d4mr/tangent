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
    let engaged = bounds(&mut cx, Role::Tab, "Tab 2");
    assert!(engaged[2] < rest[0] + rest_w * 0.6, "the target keeps the leading half: {engaged:?} of {rest:?}");
    let leading = (rest[0] + rest_w * 0.15, at.1);
    for _ in 0..3 {
        cx.mouse(2, leading.0, leading.1, 0, 0, 1);
    }
    let engaged = bounds(&mut cx, Role::Tab, "Tab 2");
    assert!(engaged[0] > rest[0] + rest_w * 0.4, "back over the leading half, the target keeps the trailing half: {engaged:?}");
    for _ in 0..3 {
        cx.mouse(2, trailing.0, trailing.1, 0, 0, 1);
    }
    take_events();
    cx.mouse(1, trailing.0, trailing.1, 0, 0, 1);
    let events = take_events();
    let created = split_creates(&events);
    assert_eq!(created.len(), 1, "{events:#?}");
    assert!(created[0].contains(r#""side":"left""#), "the shown tab lands on the right, the target joins on the left: {}", created[0]);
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
fn a_right_press_on_the_indicator_opens_the_split_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    let at = centre(&mut cx, Role::Button, "Unsplit Tab 2");
    take_events();
    cx.mouse(0, at.0, at.1, 1, 0, 1);
    cx.mouse(1, at.0, at.1, 1, 0, 1);
    let events = take_events();
    assert!(!events.iter().any(|json| json.contains("split_close")), "a right press does not separate: {events:#?}");
    let menus: Vec<_> = events.iter().filter(|json| json.contains("tab_context_requested")).collect();
    assert_eq!(menus.len(), 1, "{events:#?}");
    assert!(menus[0].contains(&key(2).uuid().to_string()), "the split's menu, asked for its lead tab: {}", menus[0]);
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
fn the_top_bar_split_button_opens_split_with_or_the_split_menu() {
    let mut cx = SecantDriver::mount_product(with_split);
    cx.a11y_click(Role::Button, "Split View");
    assert!(labels(&mut cx, Role::TextInput).iter().any(|name| name == "Split with…"));
    cx.key(&Keystroke::parse("escape"));
    cx.host(|state| {
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.5);
    });
    take_events();
    cx.a11y_click(Role::Button, "Split View Options");
    let events = take_events();
    // The pane's split menu is the host's native one, asked for its tab.
    assert!(events.iter().any(|json| json.contains("tab_context_requested") && json.contains(&key(2).uuid().to_string())), "{events:#?}");
    assert!(!events.iter().any(|json| json.contains("split_close")), "{events:#?}");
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
    assert!(take_events().iter().all(|json| !json.contains("split_") && !json.contains("tab_selected")), "Tab 0 is in no split");

    cx.host(|state| {
        state.active_tab_id = Some(key(2));
        state.page_panes.split_ratio = Some(0.62);
    });
    take_events();
    cx.command(Command::SwapSplitSides);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains(r#""type":"split_swap""#) && json.contains(&key(2).uuid().to_string())), "{events:#?}");
    cx.command(Command::FocusOtherPane);
    let events = take_events();
    assert!(events.iter().any(|json| json.contains("tab_selected") && json.contains(&key(3).uuid().to_string())), "{events:#?}");
    cx.command(Command::ResetSplitRatio);
    let events = take_events();
    let reset = events.iter().find(|json| json.contains(r#""type":"split_ratio_committed""#)).unwrap_or_else(|| panic!("{events:#?}"));
    assert!(reset.contains(r#""ratio":0.5"#) && reset.contains(&key(2).uuid().to_string()), "{reset}");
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
    assert!(!rows.iter().any(|row| row == "Reset Split to Equal Widths"), "{rows:?}");
    cx.key(&Keystroke::parse("escape"));
    cx.host(|state| state.page_panes.split_ratio = Some(0.62));
    cx.command(Command::OpenLocation);
    type_text(&mut cx, "split");
    let rows = labels(&mut cx, Role::ListItem);
    assert!(rows.iter().any(|row| row == "Reset Split to Equal Widths"), "{rows:?}");
}

/// "Split with…" takes a URL or a search too: Return with no tab row
/// chosen opens it as the trailing pane, in one request.
#[test]
fn split_with_opens_a_typed_url_beside_the_shown_tab() {
    let mut cx = SecantDriver::mount_product(seed);
    cx.command(Command::AddSplitView);
    type_text(&mut cx, "example.com/x");
    assert!(labels(&mut cx, Role::ListItem).iter().all(|row| !row.starts_with("Tab ")), "no tab matches");
    take_events();
    cx.key(&Keystroke::parse("enter"));
    let events = take_events();
    let opened: Vec<_> = events.iter().filter(|json| json.contains(r#""type":"split_open_url""#)).collect();
    assert_eq!(opened.len(), 1, "{events:#?}");
    assert!(opened[0].contains(r#""input":"example.com/x""#) && opened[0].contains(r#""side":"right""#), "{}", opened[0]);
    assert!(opened[0].contains(&key(0).uuid().to_string()), "anchored on the shown tab: {}", opened[0]);
    assert!(!events.iter().any(|json| json.contains(r#""type":"navigate""#) || json.contains("split_create")), "{events:#?}");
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
    let divider = cx.read(|state| state.split_divider()).expect("a split shows its divider");
    assert_eq!((x0, x1 - x0), (divider.0 as f32, crate::devtools_dock::PANE_GAP as f32));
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
    assert!(ratio_commits(&take_events()).is_empty(), "no commit mid-drag");
    cx.mouse(1, at.0 + 90.0, at.1, 0, 0, 1);
    let commits = ratio_commits(&take_events());
    assert_eq!(commits.len(), 1, "{commits:?}");
    assert!((commits[0] - live).abs() < 1e-4, "it commits what showed: {commits:?} vs {live}");
    // Shown until the host answers; then the host's ratio is the layout's.
    assert_eq!(cx.read(|state| state.shown_split_ratio()), Some(live));
    cx.host(|state| {
        let facts = state.page_panes;
        state.answer_split_drag(facts);
    });
    assert_eq!(cx.read(|state| state.shown_split_ratio()), Some(0.5), "a refused commit leaves the old ratio");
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
    assert!(events.iter().any(|json| json.contains(r#""pattern":"alignment""#)), "{events:#?}");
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
    assert!(backs[0][2] <= divider.0 as f32 && backs[1][0] >= (divider.0 + divider.2) as f32, "one bar per card: {backs:?}");
    // The shown pane's card has the ring.
    let ring = cx.rect_of_key(crate::frame::secant_top_bar::PANE_RING).expect("the shown pane has a ring");
    assert!(ring[0] + ring[2] <= divider.0 as f32 + 2.0, "around the leading card: {ring:?}");
    // The shown pane's bar closes its own tab; the other bar closes the other.
    take_events();
    cx.a11y_click(Role::Button, "Close Tab 3");
    let events = take_events();
    assert!(events.iter().any(|json| json.contains("tab_closed") && json.contains(&key(3).uuid().to_string())), "{events:#?}");
}

#[test]
fn the_other_panes_bar_navigates_its_own_tab_and_its_address_shows_it() {
    let mut cx = SecantDriver::mount_product(panes_with_history);
    let backs = all_bounds(&mut cx, Role::Button, "Back");
    take_events();
    press(&mut cx, backs[1]);
    let events = take_events();
    let back = events.iter().find(|json| json.contains(r#""type":"nav_back""#)).unwrap_or_else(|| panic!("{events:#?}"));
    assert!(back.contains(&key(3).uuid().to_string()), "it names its own tab: {back}");
    // The shown pane's back names no tab: the host's shown pane.
    cx.host(|state| state.can_go_back = true);
    let backs = all_bounds(&mut cx, Role::Button, "Back");
    take_events();
    press(&mut cx, backs[0]);
    let events = take_events();
    let back = events.iter().find(|json| json.contains(r#""type":"nav_back""#)).unwrap_or_else(|| panic!("{events:#?}"));
    assert!(!back.contains("target"), "{back}");
}

#[test]
fn the_ring_follows_the_shown_pane() {
    let mut cx = SecantDriver::mount_product(shown_split);
    let divider = cx.read(|state| state.split_divider()).expect("split");
    cx.host(|state| state.active_tab_id = Some(key(3)));
    cx.dwell(400);
    let ring = cx.rect_of_key(crate::frame::secant_top_bar::PANE_RING).expect("ring");
    assert!(ring[0] >= (divider.0 + divider.2) as f32 - 2.0, "around the trailing card now: {ring:?}");
}
