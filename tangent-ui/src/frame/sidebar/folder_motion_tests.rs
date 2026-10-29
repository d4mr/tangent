//! Saved folders unfold and fold on a spring instead of popping.

use super::super::drag::RowList;
use super::super::test_window::{SPACE, mount, tick, with_frame};
use crate::state::{ProfileKey, SavedTab, SavedTarget};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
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
    }
}

fn row(cx: &mut VisualTestContext, ix: usize) -> Bounds<Pixels> {
    cx.debug_bounds(Box::leak(format!("{:?}-row-{ix}", RowList::Saved).into_boxed_str()))
        .unwrap_or_else(|| panic!("saved row {ix} was not painted"))
}

/// A folder holding two rows, then a row after it.
fn mounted(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let (cx, _) = mount(cx, |state| {
        state.saved_tabs = vec![
            saved(100, true, 0),
            saved(101, false, 1),
            saved(102, false, 1),
            saved(103, false, 0),
        ];
    });
    tick(cx);
    cx
}

fn toggle(cx: &mut VisualTestContext) {
    with_frame(cx, |frame, _, _| {
        let mut state = frame.state.borrow_mut();
        let folder = state.saved_tabs[0].key();
        if !state.collapsed_saved_folders.remove(&folder) {
            state.collapsed_saved_folders.insert(folder);
        }
    });
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..60 {
        std::thread::sleep(std::time::Duration::from_millis(8));
        tick(cx);
    }
}

#[gpui::test]
fn a_folder_folds_and_unfolds_its_rows_instead_of_popping(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    let open = [row(cx, 0), row(cx, 3)];
    let shut_at = open[0].bottom();

    // Closing: the row after the folder glides up, it does not jump.
    toggle(cx);
    let after = row(cx, 1).top();
    assert!(
        after > shut_at && after < open[1].top(),
        "mid-fold, the next row is at {after:?} (shut {shut_at:?}, open {:?})",
        open[1].top()
    );
    settle(cx);
    assert_eq!(row(cx, 1).top(), shut_at);

    // Opening: the same glide back down.
    toggle(cx);
    let after = row(cx, 3).top();
    assert!(after > shut_at && after < open[1].top(), "mid-unfold at {after:?}");
    settle(cx);
    assert_eq!(row(cx, 3).top(), open[1].top());
}

#[gpui::test]
fn reduce_motion_folds_at_once(cx: &mut TestAppContext) {
    let cx = mounted(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let shut_at = row(cx, 0).bottom();
    toggle(cx);
    assert_eq!(row(cx, 1).top(), shut_at);
}
