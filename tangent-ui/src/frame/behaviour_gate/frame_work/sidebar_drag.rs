//! What one point of a sidebar drag costs, by how many tabs the list holds.

use super::*;

fn drag(tabs: usize) -> (Window, Vec<Work>, Vec<u64>) {
    let mut window = Window::new();
    window.push(|state| {
        let mut left = tabs;
        state.tabs.retain(|tab| {
            tab.space_id == HOME || {
                let keep = left > 0;
                left = left.saturating_sub(1);
                keep
            }
        });
    });
    window.driver.frame.begin_sidebar_resize(200.0);
    window.run(0.2);
    let mut frames = Vec::new();
    let mut whole = Vec::new();
    for step in 0..240 {
        let away = if step % 160 < 80 {
            step % 160
        } else {
            160 - step % 160
        };
        let started = std::time::Instant::now();
        window
            .driver
            .frame
            .update_sidebar_resize(px(240.0 + away as f32));
        let now = window.driver.now();
        let (work, _) = window.tick(now);
        whole.push(started.elapsed().as_micros() as u64);
        frames.extend(work);
    }
    (window, frames, whole)
}

#[test]
#[ignore = "prints times"]
fn what_a_sidebar_drag_costs() {
    let middle = |mut all: Vec<u64>| {
        all.sort_unstable();
        (all[all.len() / 2], all[all.len() * 9 / 10])
    };
    for round in 0..2 {
        for tabs in [5, 40, 60] {
            let (_, frames, whole) = drag(tabs);
            let of = |f: &dyn Fn(&Work) -> u64| middle(frames.iter().skip(20).map(f).collect());
            println!(
                "round {round} tabs={tabs:<3} frames={} built={:?} reused={:?} measures={:?} shapes={:?} | us view={:?} layout={:?} paint={:?} tick with gpu={:?}",
                frames.len(),
                of(&|w| w.built),
                of(&|w| w.reused),
                of(&|w| w.measures),
                of(&|w| w.shapes),
                of(&|w| w.spent[0]),
                of(&|w| w.spent[1]),
                of(&|w| w.spent[2]),
                middle(whole),
            );
        }
    }
}

/// The lists fill the width they get, so none of their rows is built again
/// for one.
#[test]
fn a_sidebar_drag_builds_no_rows() {
    let most = |tabs| drag(tabs).1.iter().skip(20).map(|work| work.built).max();
    let few = most(5);
    assert!(
        few.is_some_and(|built| built > 0),
        "the drag built nothing: {few:?}"
    );
    assert_eq!(few, most(60));
}
