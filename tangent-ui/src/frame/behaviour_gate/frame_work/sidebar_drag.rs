//! What one point of a sidebar drag builds, by how many tabs the list holds.

use super::*;

/// Out and back once, two points at a time.
fn drag(tabs: usize) -> Vec<Work> {
    let mut window = Window::new();
    window.push(|state| {
        let mut left = tabs;
        state.tabs.retain(|tab| tab.space_id == HOME || {
            let keep = left > 0;
            left = left.saturating_sub(1);
            keep
        });
    });
    window.driver.frame.begin_sidebar_resize(200.0);
    window.run(0.2);
    let mut frames = Vec::new();
    for step in (0..160).step_by(2) {
        let away = if step < 80 { step } else { 160 - step };
        window.driver.frame.update_sidebar_resize(px(240.0 + away as f32));
        let now = window.driver.now();
        let (work, _) = window.tick(now);
        frames.extend(work);
    }
    frames
}

/// The lists fill the width they get, so none of their rows is built again
/// for one.
#[test]
fn a_sidebar_drag_builds_no_rows() {
    // The first frames still settle the list that was just shortened.
    let most = |tabs| drag(tabs).iter().skip(20).map(|work| work.built).max();
    let few = most(5);
    assert!(few.is_some_and(|built| built > 0), "the drag built nothing: {few:?}");
    assert_eq!(few, most(60));
}
