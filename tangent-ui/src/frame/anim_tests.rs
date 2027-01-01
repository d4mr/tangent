//! The motion vocabulary's laws (`frame/anim.rs`): the settle curve, the
//! press impulse and panel presence.

use super::anim::{self};

#[test]
fn a_closed_panel_stays_mounted_for_its_exit_but_takes_no_input() {
    anim::set_reduce_motion(false);
    let mut presence = anim::Presence::default();
    assert!(!presence.is_mounted());
    presence.set(true);
    assert!(presence.is_open() && presence.is_moving());
    assert!(presence.visibility() < 1.0);
    std::thread::sleep(std::time::Duration::from_millis(40));
    let shown = presence.visibility();
    assert!(shown > 0.0 && shown < 1.0, "{shown}");
    // Interrupted mid-entry: the exit starts from what is on screen.
    presence.set(false);
    assert!(!presence.is_open());
    assert!(presence.is_mounted());
    let from = presence.visibility();
    assert!((from - shown).abs() < 0.1, "jumped from {shown} to {from}");
    std::thread::sleep(std::time::Duration::from_millis(
        anim::PANEL_EXIT_MS as u64 + 20,
    ));
    assert!(!presence.is_mounted() && !presence.is_moving());
}

#[test]
fn reduce_motion_opens_and_closes_at_once() {
    anim::set_reduce_motion(true);
    let mut presence = anim::Presence::default();
    presence.set(true);
    assert_eq!(presence.visibility(), 1.0);
    presence.set(false);
    assert!(!presence.is_mounted());
    anim::set_reduce_motion(false);
}
