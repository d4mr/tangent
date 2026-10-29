//! The motion vocabulary's laws (`frame/anim.rs`): the settle curve, the
//! press impulse and panel presence.

use super::anim::{self, PRESS_IN_MS, PRESS_OUT_MS, press_depth};
use gpui::{AppContext as _, TestAppContext};

#[test]
fn settle_arrives_without_overshoot() {
    assert_eq!(anim::settle(0.0), 0.0);
    assert_eq!(anim::settle(1.0), 1.0);
    let samples: Vec<f32> = (0..=100).map(|i| anim::settle(i as f32 / 100.0)).collect();
    assert!(samples.windows(2).all(|pair| pair[1] >= pair[0]), "not monotone");
    assert!(samples.iter().all(|value| *value <= 1.0), "overshoots");
}

#[test]
fn a_press_lands_under_80ms_and_springs_back_by_itself() {
    assert_eq!(press_depth(-1.0), 0.0);
    assert_eq!(press_depth(0.0), 0.0);
    assert!((press_depth(PRESS_IN_MS) - 1.0).abs() < 1e-4);
    assert!(press_depth(PRESS_IN_MS / 2.0) > 0.8, "attack too soft");
    let release: Vec<f32> = (0..=24)
        .map(|i| press_depth(PRESS_IN_MS + PRESS_OUT_MS * i as f32 / 24.0))
        .collect();
    assert!(release.windows(2).all(|pair| pair[1] <= pair[0]), "release rings");
    assert_eq!(press_depth(PRESS_IN_MS + PRESS_OUT_MS), 0.0);
}

struct Panel {
    presence: anim::Presence,
}

fn panel(cx: &mut TestAppContext, reduce_motion: bool) -> gpui::Entity<Panel> {
    cx.update(|cx| cx.set_reduce_motion(reduce_motion));
    cx.new(|_| Panel {
        presence: anim::Presence::default(),
    })
}

#[gpui::test]
fn a_closed_panel_stays_mounted_for_its_exit_but_takes_no_input(cx: &mut TestAppContext) {
    let panel = panel(cx, false);
    panel.update(cx, |panel, cx| {
        assert!(!panel.presence.is_mounted());
        panel.presence.set(true, cx, |panel| &panel.presence);
        assert!(panel.presence.is_open() && panel.presence.is_moving());
        assert!(panel.presence.visibility() < 1.0);
    });
    std::thread::sleep(std::time::Duration::from_millis(40));
    panel.update(cx, |panel, cx| {
        let shown = panel.presence.visibility();
        assert!(shown > 0.0 && shown < 1.0, "{shown}");
        // Interrupted mid-entry: the exit starts from what is on screen.
        panel.presence.set(false, cx, |panel| &panel.presence);
        assert!(!panel.presence.is_open());
        assert!(panel.presence.is_mounted());
        let from = panel.presence.visibility();
        assert!((from - shown).abs() < 0.1, "jumped from {shown} to {from}");
    });
    std::thread::sleep(std::time::Duration::from_millis(
        anim::PANEL_EXIT_MS as u64 + 20,
    ));
    panel.update(cx, |panel, _| {
        assert!(!panel.presence.is_mounted() && !panel.presence.is_moving());
    });
}

#[gpui::test]
fn reduce_motion_opens_and_closes_at_once(cx: &mut TestAppContext) {
    let panel = panel(cx, true);
    panel.update(cx, |panel, cx| {
        panel.presence.set(true, cx, |panel| &panel.presence);
        assert_eq!(panel.presence.visibility(), 1.0);
        panel.presence.set(false, cx, |panel| &panel.presence);
        assert!(!panel.presence.is_mounted());
    });
}
