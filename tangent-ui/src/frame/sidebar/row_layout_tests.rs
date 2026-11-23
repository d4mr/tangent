//! A row's hover control reserves no width: the title runs the full row at
//! rest and ends before the control only while the row is hovered.

use super::super::drag::RowList;
use super::super::test_window::{mount, tab, tick};
use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext, px};

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} was not painted"))
}

#[gpui::test]
fn the_close_button_takes_title_room_only_while_hovered(cx: &mut TestAppContext) {
    let (cx, _) = mount(cx, |state| {
        let mut only = tab(0);
        only.title = "A page title long enough to run past the end of any sidebar row".into();
        state.active_tab_id = Some(only.key.clone());
        state.tabs = vec![only];
    });
    tick(cx);
    let theme = crate::theme::Theme::default_dark();
    let row = bounds(cx, Box::leak(format!("{:?}-row-0", RowList::Today).into_boxed_str()));
    // The row's content ends at the column's md axis.
    let content_end = row.right() - theme.space.md.into();
    let title = bounds(cx, "sidebar-row-title");
    assert!(
        title.right() >= content_end - px(0.5),
        "at rest the title ends at {:?}, short of the row's content edge {content_end:?}",
        title.right()
    );

    cx.simulate_mouse_move(row.center(), None, Modifiers::default());
    tick(cx);
    let hovered = bounds(cx, "sidebar-row-title");
    let control = px(18.0) + theme.space.sm.into();
    assert!(
        hovered.right() <= content_end - control + px(0.5),
        "hovered, the title ends at {:?} and runs under the close button",
        hovered.right()
    );
}
