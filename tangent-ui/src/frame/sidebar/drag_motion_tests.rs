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
    [
        r.y0 as f32,
        ((r.x0 + r.x1) / 2.0) as f32,
        ((r.y0 + r.y1) / 2.0) as f32,
        r.y1 as f32,
    ]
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
        cx.mouse(
            2,
            from.0 + (to.0 - from.0) * t,
            from.1 + (to.1 - from.1) * t,
            0,
            0,
            1,
        );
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
    let reorder = events
        .iter()
        .find(|json| json.contains("tab_reordered"))
        .expect("the drop asks for a reorder");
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
    let top = |cx: &mut SecantDriver, key: &str| {
        cx.rect_of_key(key)
            .unwrap_or_else(|| panic!("{key} is not shown"))[1]
    };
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
    let toggle = cx
        .rect_of_key(probe_keys::TOGGLE_BUTTON)
        .expect("the toggle");
    assert_eq!(toggle[0], 86.0, "past the traffic lights");
    assert_eq!(toggle[1] + toggle[3] / 2.0, 26.0, "on the lights' axis");
    let [top, x, ..] = row(&mut cx, "Tab 0");
    cx.host(|state| state.sidebar_transition_width = Some(crate::ui_types::px(120.0)));
    assert_eq!(
        cx.rect_of_key(probe_keys::TOGGLE_BUTTON),
        Some(toggle),
        "the toggle does not travel"
    );
    assert_eq!(
        cx.rect_of_key(probe_keys::SIDEBAR).expect("the sidebar")[2],
        120.0
    );
    let [moved_top, moved_x, ..] = row(&mut cx, "Tab 0");
    assert_eq!(
        (moved_top, moved_x),
        (top, x - 80.0),
        "the rows go by the width lost"
    );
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
    assert!(
        !take_events()
            .iter()
            .any(|json| json.contains("tab_reordered"))
    );
}

#[test]
fn saved_rows_make_room_where_a_today_tab_will_land() {
    fn seeded(state: &mut WindowState) {
        seed(state);
        state.saved_tabs = (0..3)
            .map(|n| super::folder_motion_tests::saved(200 + n, false, 0))
            .collect();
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

#[test]
fn the_active_favorite_and_active_today_tab_cannot_split_with_themselves() {
    fn seeded(state: &mut WindowState) {
        seed(state);
        state.saved_tabs = (0..3)
            .map(|n| {
                let mut tile = super::folder_motion_tests::saved(400 + n, false, 0);
                tile.is_favorite = true;
                tile
            })
            .collect();
    }
    let mut cx = SecantDriver::mount_product(seeded);
    cx.host(|state| {
        state.saved_tabs[0].tab_key = Some(key(1));
        state.active_tab_id = Some(key(1));
    });
    let sidebar_w = cx.read(|state| f32::from(state.sidebar_width));
    let [_, fx, fy, _] = row(&mut cx, "Saved 400");
    // Only a different Favorite can leave the lane to split with this page.
    carry(&mut cx, (fx, fy), (sidebar_w + 300.0, fy));
    let ghost = cx.rect_of_key("tile-face").expect("favourite tile ghost");
    assert!(
        ghost[0] >= 0.0 && ghost[0] + ghost[2] <= sidebar_w,
        "tile ghost stayed in sidebar [0..{sidebar_w}]: {ghost:?}"
    );
    // Continue dragging past the left window edge: still inside the sidebar.
    cx.mouse(2, -80.0, fy, 0, 0, 1);
    let ghost = cx.rect_of_key("tile-face").expect("favourite tile ghost");
    assert!(
        ghost[0] >= 0.0 && ghost[0] + ghost[2] <= sidebar_w,
        "tile ghost stayed inside left edge: {ghost:?}"
    );
    cx.key(&Keystroke::parse("escape"));

    cx.host(|state| state.active_tab_id = Some(key(0)));
    // Drag the active Today tab (which cannot drop on the page) far onto the webpage:
    // its ghost stays inside the sidebar and no page split target opens.
    let [_, tx, ty, _] = row(&mut cx, "Tab 0");
    carry(&mut cx, (tx, ty), (sidebar_w + 300.0, ty));
    let preview = cx.rect_of_key("__drag").expect("active tab ghost");
    assert!(
        preview[0] >= 0.0 && preview[0] + preview[2] <= sidebar_w,
        "active tab ghost stayed in sidebar [0..{sidebar_w}]: {preview:?}"
    );
    assert!(
        !cx.tree()
            .nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|l| l.starts_with("Split to"))),
        "no page split target for active tab"
    );
    cx.key(&Keystroke::parse("escape"));
}

#[test]
fn expanded_favorites_bottom_row_keeps_the_drop_and_its_anchor() {
    // Ten tiles fill two rows of five. A new tile makes rows of 4, 4, 3.
    for (source, event) in [
        ("Tab 1", "tab_favorite_set"),
        ("Saved 410", "saved_tab_favorite_changed"),
    ] {
        for column in 0..3 {
            let mut cx = SecantDriver::mount_product(|state| {
                seed(state);
                state.sidebar_width = crate::ui_types::px(322.0);
                state.saved_tabs = (0..=10)
                    .map(|i| {
                        let mut tile = super::folder_motion_tests::saved(400 + i, false, 0);
                        tile.is_favorite = i < 10;
                        tile.favorite_index = i as u32;
                        tile
                    })
                    .collect();
            });
            let [_, x, y, _] = row(&mut cx, source);
            let [_, _, first, _] = row(&mut cx, "Saved 400");
            let [_, middle, second, _] = row(&mut cx, "Saved 407");
            let third = second + (second - first);
            carry(&mut cx, (x, y), (middle, second));
            let [left, _, width, _] = cx
                .rect_of_key("favorites-drop-zone")
                .expect("grid takes drops");
            let tx = left + (column as f32 + 0.5) * width / 3.0;
            // Cross the old header and move within the new row before release.
            for dx in [0.0, 2.0, 0.0] {
                cx.mouse(2, tx + dx, third, 0, 0, 1);
                let [left, top, width, height] =
                    cx.rect_of_key("favorites-well").unwrap_or_else(|| {
                        panic!("lost row three dragging {source} to column {column}")
                    });
                assert!(
                    (left..left + width).contains(&tx) && (top..top + height).contains(&third),
                    "well at {left}, {top} missed {tx}, {third}"
                );
            }
            take_events();
            cx.mouse(1, tx, third, 0, 0, 1);
            let events = take_events();
            let before = match column {
                0 | 1 => serde_json::Value::String(uuid::Uuid::from_u128(408 + column).to_string()),
                _ => serde_json::Value::Null,
            };
            let drops: Vec<_> = events
                .iter()
                .map(|e| serde_json::from_str::<serde_json::Value>(e).unwrap())
                .filter(|e| e["type"] != "window_drag_zones")
                .collect();
            assert_eq!(drops.len(), 1, "{events:?}");
            assert_eq!(drops[0]["type"], event);
            assert_eq!(drops[0]["favorite"], true);
            assert_eq!(drops[0].get("before_saved_id"), Some(&before), "{events:?}");
        }
    }
}

#[test]
fn favorites_drop_targets_follow_the_sidebar_url_bar() {
    for label in ["Saved 400", "Saved 407"] {
        let mut cx = SecantDriver::mount_product(|state| {
            seed(state);
            state.sidebar_url_bar = true;
            state.sidebar_width = crate::ui_types::px(322.0);
            state.saved_tabs = (0..8)
                .map(|i| {
                    let mut tile = super::folder_motion_tests::saved(400 + i, false, 0);
                    tile.is_favorite = true;
                    tile.favorite_index = i as u32;
                    tile
                })
                .collect();
        });
        let [_, x, y, _] = row(&mut cx, "Tab 1");
        let [_, tx, ty, _] = row(&mut cx, label);
        carry(&mut cx, (x, y), (tx, ty));
        let [_, top, _, height] = cx
            .rect_of_key("favorites-well")
            .unwrap_or_else(|| panic!("no well over {label} at {ty}"));
        assert!(
            (top..=top + height).contains(&ty),
            "well at {top} misses {label} at {ty}"
        );
        take_events();
        cx.mouse(1, tx, ty, 0, 0, 1);
        let events = take_events();
        assert!(
            events
                .iter()
                .any(|e| e.contains("tab_favorite_set") && e.contains(r#""favorite":true"#)),
            "{events:?}"
        );
    }
}

#[test]
fn dragging_a_tab_to_the_top_of_an_empty_favorites_space_opens_the_well() {
    // 1. Default state: the dismissible empty-favorites card is already present
    //    at the top of the sidebar and accepts a dragged tab directly.
    crate::state::set_favorites_hint_dismissed(false);
    let mut cx = SecantDriver::mount_product(seed);
    let [_, x, y, _] = row(&mut cx, "Tab 1");
    carry(&mut cx, (x, y), (x, 59.0));
    assert!(
        cx.rect_of_key("favorites-empty-card").is_some(),
        "empty favourites card takes the drop"
    );
    take_events();
    cx.mouse(1, x, 59.0, 0, 0, 1);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|json| json.contains(r#""type":"tab_favorite_set""#)
                && json.contains(r#""favorite":true"#)),
        "promoted to favourite via empty card: {events:#?}"
    );

    // 2. Once the hint card is dismissed, pushing a dragged tab to the ceiling
    //    under the traffic lights opens the dynamic favourites drop well.
    let mut cx = SecantDriver::mount_product(|state| {
        seed(state);
        crate::state::set_favorites_hint_dismissed(true);
    });
    let [_, x, y, _] = row(&mut cx, "Tab 1");
    carry(&mut cx, (x, y), (x, 59.0));
    assert!(
        cx.rect_of_key("favorites-well").is_some(),
        "favourites well opens when dragged to the ceiling"
    );
    take_events();
    cx.mouse(1, x, 59.0, 0, 0, 1);
    let events = take_events();
    crate::state::set_favorites_hint_dismissed(false);
    assert!(
        events
            .iter()
            .any(|json| json.contains(r#""type":"tab_favorite_set""#)
                && json.contains(r#""favorite":true"#)),
        "promoted to favourite via well: {events:#?}"
    );
}

#[test]
fn switching_spaces_with_different_favorite_counts_never_jumps_header_or_tabs() {
    use super::super::BROWSER;
    use super::super::test_frame::SPACE;
    use crate::state::{ProfileKey, SavedTarget, Space};
    use crate::theme::SpaceTheme;
    use uuid::Uuid;

    const SPACE_B: Uuid = Uuid::from_u128(0xBB02);
    fn seed_two(state: &mut WindowState) {
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces.push(Space {
                host_bound: true,
                id: SPACE_B,
                name: "ManyFavs".into(),
                icon: String::new(),
                profile_id: "Default".into(),
                theme: SpaceTheme::default_dark(),
            });
        });
        let mut t0 = tab(0);
        t0.space_id = SPACE;
        let mut t1 = tab(1);
        t1.space_id = SPACE_B;
        state.tabs = vec![t0.clone(), t1];
        state.active_tab_id = Some(t0.key);
        state.saved_tabs = (0..5)
            .map(|n| {
                let mut tile = super::folder_motion_tests::saved(500 + n, false, 0);
                tile.target = SavedTarget::new(
                    ProfileKey::new("Default"),
                    SPACE_B,
                    Uuid::from_u128(500 + n),
                );
                tile.is_favorite = true;
                tile
            })
            .collect();
    }
    fn switch_to_b(state: &mut WindowState) {
        state.active_space_id = Some(SPACE_B);
    }
    let mut cx = SecantDriver::mount_product(seed_two);
    // Start in SPACE (0 favourites), switch to SPACE_B (5 favourites = 2 rows).
    cx.host(switch_to_b);
    let header_first = cx.rect_of_key("space-header-slot").expect("header")[1];
    let tab_first = row(&mut cx, "Tab 1")[0];
    // Compare with a settled frame in SPACE_B: zero vertical jump on switch.
    cx.host(|_| {});
    let header_rest = cx.rect_of_key("space-header-slot").expect("header")[1];
    let tab_rest = row(&mut cx, "Tab 1")[0];
    assert_eq!(
        header_first, header_rest,
        "space header did not jump vertically after space switch"
    );
    assert_eq!(
        tab_first, tab_rest,
        "tabs did not jump vertically after space switch"
    );
    // And verify the header sits cleanly below both rows of favourites (44 + 12 + 44 + 8 + 44 + 12 = 164).
    assert!(
        header_first >= 160.0,
        "header below both rows of favourites, got {header_first}"
    );
}

#[test]
fn drop_on_an_unknown_saved_folder_targets_its_id() {
    let mut cx = SecantDriver::mount_product(|state| {
        seed(state);
        use super::folder_motion_tests::saved;
        state.saved_tabs = vec![
            saved(100, true, 0),
            saved(101, false, 1),
            saved(102, false, 0),
        ];
    });
    let [_, x, y, _] = row(&mut cx, "Tab 0");
    let tree = cx.tree();
    let header = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Saved 100"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let to = (
        ((header.x0 + header.x1) / 2.) as f32,
        ((header.y0 + header.y1) / 2.) as f32,
    );
    carry(&mut cx, (x, y), to);
    take_events();
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    let events = take_events();
    let save = events
        .iter()
        .find(|e| e.contains("tab_save_requested"))
        .expect("save into folder");
    let save: serde_json::Value = serde_json::from_str(save).unwrap();
    assert_eq!(save["folder_id"], uuid::Uuid::from_u128(100).to_string());
    assert!(
        cx.read(|state| state.visible_saved_rows(super::super::test_frame::SPACE)[0].collapsed)
    );
}
