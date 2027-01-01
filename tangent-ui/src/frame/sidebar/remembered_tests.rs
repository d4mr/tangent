//! The standing surfaces are remembered (`cx.memo` in the overlay's root):
//! the root builds for every fact of the window, and the sidebar and the
//! bar each only for their own, their nodes kept in between. Driven through
//! the product's Secant root.

use super::super::behaviour_gate::SecantDriver;
use super::super::test_frame::tab;
use crate::state::WindowState;
use secant::a11y::accesskit::Role;

/// Five Today tabs, the first shown.
fn seed(state: &mut WindowState) {
    state.tabs = (0..5).map(tab).collect();
    state.active_tab_id = Some(tab(0).key);
}

fn labels(cx: &mut SecantDriver, role: Role) -> Vec<String> {
    cx.tree()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect()
}

/// What the Secant root did across `step`: builds, remembered views run and
/// reused, nodes made and kept.
fn work(cx: &mut SecantDriver, step: impl FnOnce(&mut SecantDriver)) -> (u64, u64, u64, u64, u64) {
    let before = cx.stats();
    step(cx);
    let after = cx.stats();
    (
        after.builds - before.builds,
        after.memo_runs - before.memo_runs,
        after.memo_reuses - before.memo_reuses,
        after.nodes_built - before.nodes_built,
        after.nodes_kept - before.nodes_kept,
    )
}

/// The root builds for every fact of the window, but the sidebar is built
/// only for its own: a fact of the bar alone leaves the sidebar's nodes as
/// they were, and the bar shows it.
#[test]
fn a_fact_of_the_bar_alone_does_not_build_the_sidebar() {
    let mut cx = SecantDriver::mount_product(seed);
    let back = |cx: &mut SecantDriver| {
        let tree = cx.tree();
        let node = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Back"))
            .map(|(_, node)| node.is_disabled());
        node.expect("the bar has a Back button")
    };
    assert!(back(&mut cx), "nowhere to go back to yet");
    let rows = labels(&mut cx, Role::Tab).len();
    assert!(rows >= 5, "the sidebar shows its tabs: {rows}");
    let (builds, runs, reuses, built, kept) =
        work(&mut cx, |cx| cx.host(|state| state.can_go_back = true));
    assert!(builds >= 1, "the root built for it");
    assert!(!back(&mut cx), "and the bar shows it");
    // The bar ran, once for the fact and again while its buttons settle;
    // the sidebar was reused in every one of those builds.
    assert!(
        runs >= 1 && reuses >= builds,
        "{builds} builds ran {runs} views and reused {reuses}"
    );
    assert!(
        kept > built,
        "most of the tree was kept, not made: {built} made, {kept} kept"
    );
    assert_eq!(
        labels(&mut cx, Role::Tab).len(),
        rows,
        "the kept sidebar is all there"
    );
}

/// And the other way: a new tab builds the sidebar, which shows it, and the
/// bar is the one kept.
#[test]
fn a_fact_of_the_sidebar_alone_does_not_build_the_bar() {
    let mut cx = SecantDriver::mount_product(seed);
    let (_, runs, reuses, _, kept) = work(&mut cx, |cx| {
        cx.host(|state| {
            let mut another = tab(7);
            another.title = "Another".into();
            state.tabs.push(another);
        })
    });
    assert!(
        labels(&mut cx, Role::Tab)
            .iter()
            .any(|title| title == "Another"),
        "the sidebar shows the new tab"
    );
    assert!(
        runs >= 1 && reuses >= 1 && kept > 0,
        "ran {runs}, reused {reuses}, kept {kept} nodes"
    );
    // A tick with no new fact still builds the root (the host hands it
    // the window's facts each tick), which runs neither: only the root's
    // own few nodes are made.
    let (builds, runs, reuses, built, kept) = work(&mut cx, |cx| cx.host(|_| {}));
    assert_eq!(runs, 0, "{builds} builds reused {reuses} views");
    assert!(
        reuses >= 2 * builds && kept > 5 * built,
        "{builds} builds reused {reuses} views, made {built} nodes and kept {kept}"
    );
}
