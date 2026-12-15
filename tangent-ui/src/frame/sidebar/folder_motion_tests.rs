//! Saved folders open and close through the product's Secant root. The
//! glide itself is the kit's (`folders_open_and_close_and_respect_reduced_motion`).

use super::super::behaviour_gate::SecantDriver;
use super::super::test_frame::SPACE;
use crate::state::{ProfileKey, SavedTab, SavedTarget, WindowState};
use secant::a11y::accesskit::Role;
use uuid::Uuid;

pub(super) fn saved(id: u128, is_folder: bool, depth: u8) -> SavedTab {
    SavedTab {
        target: SavedTarget::new(ProfileKey::new("Default"), SPACE, Uuid::from_u128(id)),
        title: format!("Saved {id}"),
        url: if is_folder { String::new() } else { format!("https://saved-{id}.example/") },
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
    }
}

/// A folder holding two rows, then a row after it.
fn seed(state: &mut WindowState) {
    state.saved_tabs = vec![saved(100, true, 0), saved(101, false, 1), saved(102, false, 1), saved(103, false, 0)];
}

fn toggle(state: &mut WindowState) {
    let folder = state.saved_tabs[0].key();
    if !state.collapsed_saved_folders.remove(&folder) {
        state.collapsed_saved_folders.insert(folder);
    }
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
    let open = top(&mut cx, "Saved 103").expect("the row after the folder shows");
    assert!(top(&mut cx, "Saved 101").is_some());
    cx.host(toggle);
    let shut = top(&mut cx, "Saved 103").expect("the row after the folder still shows");
    assert!(shut < open, "the next row rose from {open} to {shut}");
    cx.host(toggle);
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
    assert!(top(&mut cx, "Saved 103").is_some());
    assert!(top(&mut cx, "Saved 102").is_none());
    cx.a11y_click(Role::Button, "Saved 102");
    assert!(top(&mut cx, "Saved 103").is_none());
    assert!(top(&mut cx, "Saved 104").is_some());
    cx.a11y_click(Role::Button, "Saved 101");
    assert!(top(&mut cx, "Saved 104").is_none());
    assert!(top(&mut cx, "Saved 105").is_some());
    cx.a11y_click(Role::Button, "Saved 101");
    assert!(top(&mut cx, "Saved 104").is_some());
    assert!(top(&mut cx, "Saved 103").is_none());
    cx.a11y_click(Role::Button, "Saved 102");
    assert!(top(&mut cx, "Saved 103").is_some());
}
