//! An open saved tab stays in sight in a closed folder, and in the closed
//! Saved section, with the folders on the way to it. Driven through the
//! product's Secant root.

use super::super::behaviour_gate::{Keystroke, SecantDriver};
use super::super::test_frame::{SPACE, tab, take_events};
use super::folder_motion_tests::saved;
use crate::state::{VisibleTab, WindowState};
use secant::a11y::accesskit::{Node, Role};
use uuid::Uuid;

/// Row `id` of the space, bound to Tab `n`.
fn open(id: u128, depth: u8, n: usize) -> crate::state::SavedTab {
    let mut row = saved(id, false, depth);
    row.tab_key = Some(tab(n).key);
    row
}

/// 100 { 101, 102 open, 103, 110 { 111, 112 { 113, 114 open } } }, 120,
/// every folder closed; Tab 0 is a Today tab.
fn seed(state: &mut WindowState) {
    state.tabs = (0..3).map(tab).collect();
    state.active_tab_id = Some(tab(1).key);
    state.saved_tabs = vec![
        saved(100, true, 0),
        saved(101, false, 1),
        open(102, 1, 1),
        saved(103, false, 1),
        saved(110, true, 1),
        saved(111, false, 2),
        saved(112, true, 2),
        saved(113, false, 3),
        open(114, 3, 2),
        saved(120, false, 0),
    ];
}

fn close_tab(state: &mut WindowState, n: usize) {
    state.tabs.retain(|open| open.key != tab(n).key);
}

fn set_open(state: &mut WindowState, open: bool) {
    for row in &mut state.saved_tabs {
        row.folder_open = open && row.is_folder;
    }
}

fn node<T>(cx: &mut SecantDriver, label: &str, read: impl Fn(&Node) -> T) -> Option<T> {
    let tree = cx.tree();
    tree.nodes
        .iter()
        .find(|(_, node)| {
            matches!(node.role(), Role::Tab | Role::Button) && node.label() == Some(label)
        })
        .map(|(_, node)| read(node))
}

fn rect(cx: &mut SecantDriver, label: &str) -> [f32; 4] {
    let r = node(cx, label, |node| {
        node.bounds().expect("a shown row has bounds")
    })
    .unwrap_or_else(|| panic!("{label} is not shown"));
    [r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32]
}

/// The Saved rows and folders on screen, top to bottom, by number.
fn rows(cx: &mut SecantDriver) -> Vec<u128> {
    let tree = cx.tree();
    let mut rows: Vec<(f64, u128)> = tree
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::Tab | Role::Button))
        .filter_map(|(_, node)| {
            Some((
                node.bounds()?.y0,
                node.label()?.strip_prefix("Saved ")?.parse().ok()?,
            ))
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|row| row.1).collect()
}

fn click(cx: &mut SecantDriver, x: f32, y: f32) {
    cx.mouse(2, x, y, u32::MAX, 0, 0);
    cx.mouse(0, x, y, 0, 0, 1);
    cx.mouse(1, x, y, 0, 0, 1);
}

fn press(cx: &mut SecantDriver, label: &str) -> Vec<String> {
    let [x0, y0, x1, y1] = rect(cx, label);
    take_events();
    click(cx, (x0 + x1) / 2.0, (y0 + y1) / 2.0);
    take_events()
        .into_iter()
        .filter(|event| !event.contains("window_drag_zones"))
        .collect()
}

fn press_header(cx: &mut SecantDriver) {
    let [x, y, _, h] = cx.rect_of_key("space-header-slot").unwrap();
    click(cx, x + 40.0, y + h / 2.0);
}

fn uuid(id: u128) -> String {
    Uuid::from_u128(id).to_string()
}

type Change = fn(&mut WindowState);

#[test]
fn a_closed_folder_shows_only_its_open_tabs_in_order_and_reads_closed() {
    let mut cx = SecantDriver::mount_product(seed);
    assert_eq!(rows(&mut cx), [100, 102, 110, 112, 114, 120]);
    for folder in [100, 110, 112] {
        assert_eq!(
            node(&mut cx, &format!("Saved {folder}"), |node| node
                .is_expanded()),
            Some(Some(false)),
            "{folder} says it is closed"
        );
    }
    // At the places the whole list has them: indented as deep as they are.
    cx.host(|state| set_open(state, true));
    assert_eq!(
        rows(&mut cx),
        [100, 101, 102, 103, 110, 111, 112, 113, 114, 120]
    );
    // With no open tab in it, a closed folder is only its row.
    cx.host(|state| {
        set_open(state, false);
        close_tab(state, 2);
    });
    assert_eq!(rows(&mut cx), [100, 102, 120]);
    cx.host(|state| close_tab(state, 1));
    assert_eq!(rows(&mut cx), [100, 120]);
    // Opened from anywhere (a link, the command bar, another window).
    cx.host(|state| state.tabs.push(tab(2)));
    assert_eq!(rows(&mut cx), [100, 110, 112, 114, 120]);
}

#[test]
fn the_closed_section_shows_the_open_tabs_and_a_press_opens_it() {
    let mut cx = SecantDriver::mount_product(seed);
    press_header(&mut cx);
    assert!(cx.read(|state| state.saved_section_collapsed));
    assert_eq!(rows(&mut cx), [100, 102, 110, 112, 114]);
    // The keyboard's order is what is on screen.
    let order = cx.read(|state| state.visible_tabs(SPACE));
    let at = |id: u128| {
        cx.read(|state| {
            VisibleTab::Saved(
                state
                    .saved_tabs
                    .iter()
                    .find(|row| row.key().uuid() == Uuid::from_u128(id))
                    .unwrap()
                    .key(),
            )
        })
    };
    assert_eq!(order, [at(102), at(114), VisibleTab::Live(tab(0).key)]);
    press_header(&mut cx);
    assert_eq!(rows(&mut cx), [100, 102, 110, 112, 114, 120]);
    // With nothing open it folds to nothing, as it always did.
    cx.host(|state| state.tabs.truncate(1));
    press_header(&mut cx);
    assert_eq!(rows(&mut cx), Vec::<u128>::new());
}

#[test]
fn every_folder_in_sight_opens_when_pressed() {
    let mut cx = SecantDriver::mount_product(seed);
    // The outer folder: its own disclosure.
    let events = press(&mut cx, "Saved 100");
    assert!(
        events.len() == 1
            && events[0].contains("saved_folder_toggled")
            && events[0].contains(&uuid(100)),
        "{events:?}"
    );
    assert!(!events[0].contains("reveal"), "{events:?}");
    // One inside it reads closed even when its own disclosure is open:
    // opening it opens what is closed around it.
    cx.host(|state| state.saved_tabs[4].folder_open = true);
    assert_eq!(rows(&mut cx), [100, 102, 110, 112, 114, 120]);
    let events = press(&mut cx, "Saved 110");
    assert!(
        events.len() == 1
            && events[0].contains(&uuid(110))
            && events[0].contains(r#""reveal":true"#),
        "{events:?}"
    );
    // In the closed section, that includes the section.
    press_header(&mut cx);
    let events = press(&mut cx, "Saved 100");
    assert!(
        events.len() == 1
            && events[0].contains(&uuid(100))
            && events[0].contains(r#""reveal":true"#),
        "{events:?}"
    );
    assert!(!cx.read(|state| state.saved_section_collapsed));
}

#[test]
fn a_row_in_a_closed_folder_does_all_a_row_does() {
    let mut cx = SecantDriver::mount_product(seed);
    cx.host(|state| state.saved_section_collapsed = true);
    let events = press(&mut cx, "Saved 114");
    assert!(
        events
            .iter()
            .any(|event| event.contains("saved_tab_activated") && event.contains(&uuid(114))),
        "{events:?}"
    );
    // Its menu.
    let [x0, y0, x1, y1] = rect(&mut cx, "Saved 114");
    let (x, y) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    cx.mouse(0, x, y, 1, 0, 1);
    cx.mouse(1, x, y, 1, 0, 1);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("context") && event.contains(&uuid(114))),
        "{events:?}"
    );
    // Its close button.
    cx.mouse(2, x, y, u32::MAX, 0, 0);
    click(&mut cx, x1 - 14.0, y);
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("saved_tab_unloaded") && event.contains(&uuid(114))),
        "{events:?}"
    );
    // Its name, edited in place: nothing opens for it, and it goes with the row.
    cx.host(|state| {
        let target = state.saved_tabs[8].target();
        assert!(state.begin_saved_rename(target, false));
        assert!(state.saved_section_collapsed);
    });
    assert_eq!(rows(&mut cx), [100, 102, 110, 112, 114]);
    cx.host(|state| {
        close_tab(state, 2);
        state.prune_saved_rename();
        assert!(state.rename().is_none());
    });
}

/// Tab stops at the folders in sight, as at any folder (saved tabs are
/// stepped through with the numbers and Control-Tab, in `visible_tabs`' order).
#[test]
fn the_keyboard_walks_the_folders_in_sight() {
    let mut cx = SecantDriver::mount_product(seed);
    cx.chrome_keyboard(true);
    let mut walked = Vec::new();
    for _ in 0..24 {
        cx.key(&Keystroke::parse("tab"));
        let focused = cx.a11y().focused();
        if let Some(id) = focused
            .split("\"Saved ")
            .nth(1)
            .and_then(|rest| rest.trim_end_matches('"').parse::<u128>().ok())
            && !walked.contains(&id)
        {
            walked.push(id);
        }
    }
    assert_eq!(walked, [100, 110, 112]);
}

/// Carry `from`'s row to `to` and let go; what the host is asked.
fn drop_at(cx: &mut SecantDriver, from: &str, to: (f32, f32)) -> Vec<serde_json::Value> {
    let [x0, y0, x1, y1] = rect(cx, from);
    let start = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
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
    take_events();
    cx.mouse(1, to.0, to.1, 0, 0, 1);
    take_events()
        .iter()
        .map(|event| serde_json::from_str(event).unwrap())
        .collect()
}

#[test]
fn a_drop_beside_the_open_tab_lands_there_in_the_whole_folder() {
    for (edge, before) in [(0.15, 102), (0.85, 103)] {
        let mut cx = SecantDriver::mount_product(|state| {
            seed(state);
            // Only 102 open: the row after it on screen is out of the folder.
            close_tab(state, 2);
        });
        let [x0, y0, _, y1] = rect(&mut cx, "Saved 102");
        let events = drop_at(&mut cx, "Tab 0", (x0 + 60.0, y0 + (y1 - y0) * edge));
        let save = events
            .iter()
            .find(|event| event["type"] == "tab_save_requested")
            .unwrap_or_else(|| panic!("{events:?}"));
        assert_eq!(save["folder_id"], uuid(100));
        assert_eq!(
            save["before_saved_id"],
            uuid(before),
            "{edge}: next to 102 in the whole folder"
        );
    }
    // Behind the last row the closed section shows: before the hidden 120.
    let mut cx = SecantDriver::mount_product(|state| {
        seed(state);
        state.saved_tabs.insert(9, open(119, 0, 2));
        state.saved_section_collapsed = true;
    });
    let [x0, y0, _, y1] = rect(&mut cx, "Saved 119");
    let events = drop_at(&mut cx, "Tab 0", (x0 + 60.0, y0 + (y1 - y0) * 0.9));
    let save = events
        .iter()
        .find(|event| event["type"] == "tab_save_requested")
        .unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(
        (&save["folder_id"], &save["before_saved_id"]),
        (&serde_json::Value::Null, &uuid(120).into())
    );
}

#[test]
fn the_shown_tab_drags_out_and_the_closed_folder_still_takes_drops() {
    let mut cx = SecantDriver::mount_product(seed);
    let [x0, y0, _, _] = rect(&mut cx, "Saved 120");
    let events = drop_at(&mut cx, "Saved 114", (x0 + 60.0, y0 + 10.0));
    let moved = events
        .iter()
        .find(|event| event["type"] == "saved_tab_moved_to_folder")
        .unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(moved["target"]["saved_id"], uuid(114));
    assert_eq!(
        (&moved["folder_id"], &moved["before_saved_id"]),
        (&"".into(), &uuid(120).into())
    );
    // The middle of the closed folder's own row still means into it, at its end.
    let mut cx = SecantDriver::mount_product(seed);
    let [x0, y0, _, y1] = rect(&mut cx, "Saved 100");
    let events = drop_at(&mut cx, "Tab 0", (x0 + 60.0, (y0 + y1) / 2.0));
    let save = events
        .iter()
        .find(|event| event["type"] == "tab_save_requested")
        .unwrap_or_else(|| panic!("{events:?}"));
    assert_eq!(
        (&save["folder_id"], &save["before_saved_id"]),
        (&uuid(100).into(), &serde_json::Value::Null)
    );
}

/// A folder stands while a row of it is carried: it isn't the row lifted.
#[test]
fn a_folder_stands_while_a_row_is_dragged_out_of_it() {
    for all in [false, true] {
        let mut cx = SecantDriver::mount_product(seed);
        if all {
            cx.host(|state| set_open(state, true));
        }
        let before = rect(&mut cx, "Saved 120")[1];
        let [x0, y0, _, y1] = rect(&mut cx, "Saved 102");
        let y = (y0 + y1) / 2.0;
        cx.mouse(2, x0 + 60.0, y, u32::MAX, 0, 0);
        cx.mouse(0, x0 + 60.0, y, 0, 0, 1);
        for step in 1..=6 {
            cx.mouse(2, x0 + 60.0, y + step as f32, 0, 0, 1);
        }
        let during = rect(&mut cx, "Saved 120")[1];
        assert!(
            (during - before).abs() < 6.0,
            "the row under the folder went from {before} to {during}"
        );
    }
}

/// Two windows on the space close their sections apart, and each shows the
/// tab that is open, whichever window shows it.
#[test]
fn each_window_shows_by_its_own_closed_section() {
    let mut one = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
    let mut two = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
    for state in [&mut one, &mut two] {
        state.active_space_id = Some(SPACE);
        seed(state);
    }
    two.active_tab_id = Some(tab(2).key);
    one.saved_section_collapsed = true;
    let ids = |state: &WindowState| {
        state
            .visible_saved_rows(SPACE)
            .iter()
            .map(|row| state.saved_tabs[row.index].key().uuid().as_u128())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&one), [100, 102, 110, 112, 114]);
    assert_eq!(ids(&two), [100, 102, 110, 112, 114, 120]);
    let press = |state: &WindowState| {
        state
            .saved_folder_press(&state.saved_tabs[0].key())
            .unwrap()
            .1
    };
    assert!(press(&one) && !press(&two));
}

const FRAME: f64 = 1.0 / 120.0;

fn tops(cx: &mut SecantDriver, labels: &[&str]) -> Vec<f32> {
    labels.iter().map(|label| rect(cx, label)[1]).collect()
}

/// Frames until nothing moves, with the top of each of `labels` in each.
fn film(cx: &mut SecantDriver, labels: &[&str], update: fn(&mut WindowState)) -> Vec<Vec<f32>> {
    cx.motion_frame(FRAME, |state, _| update(state));
    let mut film = vec![tops(cx, labels)];
    for _ in 0..90 {
        cx.motion_frame(FRAME, |_, _| {});
        film.push(tops(cx, labels));
    }
    film
}

/// Sixty rows after the open one: they fold away below it with the folder's
/// spring. The open tab never leaves, and the row under the folder never jumps.
#[test]
fn closing_a_folder_of_sixty_folds_the_others_around_the_open_tab() {
    let mut cx = SecantDriver::mount_product(|state| {
        state.tabs = (0..3).map(tab).collect();
        state.active_tab_id = Some(tab(1).key);
        state.saved_tabs = vec![saved(100, true, 0)];
        state.saved_tabs[0].folder_open = true;
        state.saved_tabs.push(open(200, 1, 1));
        state
            .saved_tabs
            .extend((201..260).map(|id| saved(id, false, 1)));
        state.saved_tabs.push(saved(300, false, 0));
    });
    cx.motion_frame(FRAME, |_, _| {});
    let labels = ["Saved 200", "Saved 300"];
    let rest = tops(&mut cx, &labels);
    for (closes, update) in [
        (
            true,
            (|state| state.saved_tabs[0].folder_open = false) as fn(&mut WindowState),
        ),
        (false, |state| state.saved_tabs[0].folder_open = true),
    ] {
        let film = film(&mut cx, &labels, update);
        assert!(
            film.iter().all(|tops| (tops[0] - rest[0]).abs() < 0.01),
            "the open tab stays at {}: {film:?}",
            rest[0]
        );
        let below: Vec<f32> = film.iter().map(|tops| tops[1]).collect();
        // Closed, the folder keeps a row and the space under its last one.
        let shut = rest[0] + 38.0;
        let (from, to) = if closes {
            (rest[1], shut)
        } else {
            (shut, rest[1])
        };
        assert!(
            (below.last().unwrap() - to).abs() < 0.6,
            "it ends at {to}: {below:?}"
        );
        // A spring, not a jump: no frame takes a quarter of the way.
        let steps: Vec<f32> = std::iter::once(from)
            .chain(below.iter().copied())
            .collect::<Vec<_>>()
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .collect();
        assert!(
            steps.iter().all(|step| *step < (from - to).abs() * 0.25),
            "{steps:?}"
        );
        assert!(
            steps.iter().filter(|step| **step > 0.5).count() > 8,
            "{steps:?}"
        );
    }
}

/// In a closed folder a tab opened elsewhere grows in, and a closed one
/// collapses, as rows of the list do.
#[test]
fn a_tab_comes_and_goes_in_a_closed_folder_with_the_lists_motion() {
    let mut cx = SecantDriver::mount_product(|state| {
        seed(state);
        close_tab(state, 2);
    });
    cx.motion_frame(FRAME, |_, _| {});
    let below = ["Saved 120"];
    let steps: [(f32, Change); 4] = [
        // 114 with its two folders, then without them; then 102, the last.
        (116.0, |state| state.tabs.push(tab(2))),
        (-116.0, |state| close_tab(state, 2)),
        (-40.0, |state| close_tab(state, 1)),
        (40.0, |state| state.tabs.push(tab(1))),
    ];
    for (way, update) in steps {
        let from = tops(&mut cx, &below)[0];
        let tops: Vec<f32> = std::iter::once(from)
            .chain(
                film(&mut cx, &below, update)
                    .into_iter()
                    .map(|tops| tops[0]),
            )
            .collect();
        assert!(
            (tops.last().unwrap() - from - way).abs() < 0.01,
            "{way}: {tops:?}"
        );
        // No jump, one way but for the spring's settling, over several frames.
        let moves: Vec<f32> = tops
            .windows(2)
            .map(|pair| (pair[1] - pair[0]) / way)
            .collect();
        assert!(
            moves.iter().all(|part| (-0.03..0.3).contains(part)),
            "{way}: {tops:?}"
        );
        assert!(
            moves.iter().filter(|part| **part > 0.01).count() > 5,
            "{way}: {tops:?}"
        );
    }
    assert_eq!(rows(&mut cx), [100, 102, 120]);
}

#[test]
fn under_reduced_motion_the_open_tab_neither_moves_nor_fades() {
    let mut cx = SecantDriver::mount_product(seed);
    let shut = rows(&mut cx);
    cx.host(|state| set_open(state, true));
    cx.host(|state| set_open(state, false));
    assert_eq!(rows(&mut cx), shut);
}

/// TANGENT_SECANT_PNG_DIR=… cargo test --lib open_in_closed_pngs -- --ignored
#[test]
#[ignore = "writes PNGs; run on demand"]
fn open_in_closed_pngs() {
    let dir = std::path::PathBuf::from(
        std::env::var("TANGENT_SECANT_PNG_DIR").expect("TANGENT_SECANT_PNG_DIR"),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let mut headless = secant::gpu::Headless::new().expect("a GPU");
    fn names(state: &mut WindowState) {
        seed(state);
        let names = [
            "Research",
            "Reading notes",
            "Type specimens",
            "Old drafts",
            "Client work",
            "Invoices",
            "Harbour",
            "Brief",
            "Moodboard",
            "Train times",
        ];
        for (row, name) in state.saved_tabs.iter_mut().zip(names) {
            row.title = name.into();
        }
        for (tab, name) in state
            .tabs
            .iter_mut()
            .zip(["Weather", "Type specimens", "Moodboard"])
        {
            tab.title = name.into();
        }
    }
    let shots: [(&str, Change); 5] = [
        ("one-open", |state| close_tab(state, 2)),
        ("three-levels", |state| {
            close_tab(state, 1);
            state.active_tab_id = Some(tab(2).key);
        }),
        ("two-branches", |_| {}),
        ("section-closed", |state| {
            state.saved_section_collapsed = true
        }),
        ("all-open", |state| set_open(state, true)),
    ];
    for light in [false, true] {
        for (name, change) in shots {
            let mut cx = SecantDriver::mount_product(names);
            if light {
                cx.host(|_| {
                    crate::state::BROWSER.with(|browser| {
                        browser.borrow_mut().spaces[0].theme.appearance =
                            crate::theme::Appearance::Light
                    })
                });
            }
            cx.host(change);
            for _ in 0..90 {
                cx.motion_frame(FRAME, |_, _| {});
            }
            let ground = if light {
                [0.86, 0.87, 0.9, 1.0]
            } else {
                [0.12, 0.12, 0.15, 1.0]
            };
            let path = dir.join(format!(
                "{name}-{}.png",
                if light { "light" } else { "dark" }
            ));
            cx.motion_frame(FRAME, |_, ui| {
                headless
                    .render_over(ui.scene(), 300.0, 520.0, 2.0, ground)
                    .unwrap()
                    .write_png(&path)
                    .unwrap()
            });
            println!("{}", path.display());
            // And with the pointer on the outer folder, then on one in it.
            for (at, folder) in [("outer", "Research"), ("inner", "Client work")] {
                let Some(r) = node(&mut cx, folder, |node| node.bounds()).flatten() else {
                    continue;
                };
                let [x0, y0, x1, y1] = [r.x0, r.y0, r.x1, r.y1].map(|v| v as f32);
                cx.mouse(2, (x0 + x1) / 2.0, (y0 + y1) / 2.0, u32::MAX, 0, 0);
                for _ in 0..30 {
                    cx.motion_frame(FRAME, |_, _| {});
                }
                let path = path.with_extension(format!("{at}.png"));
                cx.motion_frame(FRAME, |_, ui| {
                    headless
                        .render_over(ui.scene(), 300.0, 520.0, 2.0, ground)
                        .unwrap()
                        .write_png(&path)
                        .unwrap()
                });
                println!("{}", path.display());
            }
        }
    }
}
