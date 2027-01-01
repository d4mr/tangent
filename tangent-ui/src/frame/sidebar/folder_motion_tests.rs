//! Saved folders open and close through the product's Secant root. The
//! glide itself is the kit's (`folders_open_and_close_and_respect_reduced_motion`).

use super::super::behaviour_gate::{Keystroke, SecantDriver};
use super::super::test_frame::{SPACE, take_events};
use crate::state::{ProfileKey, SavedTab, SavedTarget, WindowState};
use secant::a11y::accesskit::Role;
use uuid::Uuid;

pub(super) fn saved(id: u128, is_folder: bool, depth: u8) -> SavedTab {
    SavedTab {
        target: SavedTarget::new(ProfileKey::new("Default"), SPACE, Uuid::from_u128(id)),
        title: format!("Saved {id}"),
        url: if is_folder {
            String::new()
        } else {
            format!("https://saved-{id}.example/")
        },
        favicon_png: None,
        tab_key: None,
        is_favorite: false,
        favorite_index: 0,
        icon: String::new(),
        is_folder,
        depth,
        has_peek: false,
        peek_is_loading: false,
        peek_favicon_png: None,
        split_layout: None,
        folder_open: false,
    }
}

/// A folder holding two rows, then a row after it.
fn seed(state: &mut WindowState) {
    state.saved_tabs = vec![
        saved(100, true, 0),
        saved(101, false, 1),
        saved(102, false, 1),
        saved(103, false, 0),
    ];
}

fn top(cx: &mut SecantDriver, label: &str) -> Option<f32> {
    let tree = cx.tree();
    tree.nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Tab && node.label() == Some(label))
        .and_then(|(_, node)| node.bounds())
        .map(|r| r.y0 as f32)
}

#[test]
fn a_folder_closes_over_its_rows_and_opens_back() {
    let mut cx = SecantDriver::mount_product(seed);
    cx.host(|state| state.saved_tabs[0].folder_open = true);
    let open = top(&mut cx, "Saved 103").expect("the row after the folder shows");
    assert!(top(&mut cx, "Saved 101").is_some());
    cx.host(|state| state.saved_tabs[0].folder_open = false);
    let shut = top(&mut cx, "Saved 103").expect("the row after the folder still shows");
    assert!(shut < open, "the next row rose from {open} to {shut}");
    cx.host(|state| state.saved_tabs[0].folder_open = true);
    assert_eq!(top(&mut cx, "Saved 103"), Some(open));
}

#[test]
fn imported_subfolders_toggle_independently_and_keep_their_state() {
    let mut cx = SecantDriver::mount_product(|state| {
        state.saved_tabs = vec![
            saved(100, true, 0), // an imported folder
            saved(101, true, 1), // chrome
            saved(102, true, 2), // Bookmarks Bar
            saved(103, false, 3),
            saved(104, false, 2),
            saved(105, false, 1),
        ];
    });
    assert!(top(&mut cx, "Saved 105").is_none());
    take_events();
    cx.a11y_click(Role::Button, "Saved 100");
    assert_toggle(100);
    assert!(top(&mut cx, "Saved 105").is_none(), "wait for the host");
    cx.host(|state| state.saved_tabs[0].folder_open = true);
    assert!(top(&mut cx, "Saved 105").is_some());
    assert!(top(&mut cx, "Saved 104").is_none());
    cx.a11y_click(Role::Button, "Saved 101");
    assert_toggle(101);
    cx.host(|state| state.saved_tabs[1].folder_open = true);
    assert!(top(&mut cx, "Saved 104").is_some());
    assert!(top(&mut cx, "Saved 103").is_none());
    cx.host(|state| state.saved_tabs[0].folder_open = false);
    assert!(top(&mut cx, "Saved 104").is_none());
    cx.host(|state| state.saved_tabs[0].folder_open = true);
    assert!(top(&mut cx, "Saved 104").is_some());
    assert!(top(&mut cx, "Saved 103").is_none());
    cx.a11y_click(Role::Button, "Saved 102");
    assert_toggle(102);
    cx.host(|state| state.saved_tabs[2].folder_open = true);
    assert!(top(&mut cx, "Saved 103").is_some());
}

fn assert_toggle(id: u128) {
    let events = take_events();
    let toggles: Vec<_> = events
        .iter()
        .filter(|event| event.contains("saved_folder_toggled"))
        .collect();
    assert_eq!(toggles.len(), 1, "{events:?}");
    assert!(toggles[0].contains(&Uuid::from_u128(id).to_string()));
}

#[test]
fn narrow_folder_arrow_row_and_keyboard_request_the_same_change() {
    for light in [false, true] {
        let mut cx = SecantDriver::mount_product(|state| {
            seed(state);
            state.sidebar_width = crate::ui_types::px(160.0);
        });
        if light {
            cx.host(|_| {
                crate::state::BROWSER.with(|browser| {
                    browser.borrow_mut().spaces[0].theme.appearance =
                        crate::theme::Appearance::Light;
                })
            });
        }
        let [x, y, w, h] = cx.rect_of_key("disclosure").unwrap();
        let arrow = (x + w * 0.5, y + h * 0.5);
        assert!(arrow.0 < 160.0);
        for (open, point) in [
            (false, arrow),
            (true, cx.a11y().centre(Role::Button, "Saved 100").unwrap()),
        ] {
            cx.mouse(2, point.0, point.1, u32::MAX, 0, 0);
            cx.motion_frame(0.016, |_, ui| {
                assert_eq!(ui.theme().dark, !light);
                assert_eq!(ui.cursor(), secant::Cursor::Pointer);
            });
            take_events();
            cx.mouse(0, point.0, point.1, 0, 0, 1);
            cx.mouse(1, point.0, point.1, 0, 0, 1);
            assert_toggle(100);
            assert_eq!(top(&mut cx, "Saved 101").is_some(), open);
            cx.host(|state| state.saved_tabs[0].folder_open ^= true);
        }

        cx.chrome_keyboard(true);
        for _ in 0..20 {
            if cx.a11y().focused() == r#"Button "Saved 100""# {
                break;
            }
            cx.key(&Keystroke::parse("tab"));
        }
        assert_eq!(cx.a11y().focused(), r#"Button "Saved 100""#);
        for key in ["right", "left", "enter", "space"] {
            take_events();
            assert!(cx.key(&Keystroke::parse(key)), "{key}");
            assert_toggle(100);
            cx.host(|state| state.saved_tabs[0].folder_open ^= true);
        }
        cx.key(&Keystroke::parse("escape"));
        assert_eq!(cx.a11y().focused(), "Window");
    }
}

#[test]
fn unknown_saved_folders_hide_descendants_and_keep_root_slots() {
    let cx = SecantDriver::mount_product(|state| {
        state.saved_tabs = vec![
            saved(100, true, 0),
            saved(101, true, 1),
            saved(102, false, 2),
            saved(103, false, 1),
            saved(104, false, 0),
        ];
    });
    cx.read(|state| {
        let rows = state.visible_saved_rows(SPACE);
        assert_eq!(rows.iter().map(|r| r.index).collect::<Vec<_>>(), [0, 4]);
        assert_eq!(rows[0].child_count, 2);
        assert_eq!(
            state
                .saved_slot_target(
                    SPACE,
                    &crate::state::SavedSlot::After(state.saved_tabs[0].key())
                )
                .before,
            Some(state.saved_tabs[4].key())
        );
        assert_eq!(
            state.visible_tabs(SPACE),
            [crate::state::VisibleTab::Saved(state.saved_tabs[4].key())]
        );
    });
}
