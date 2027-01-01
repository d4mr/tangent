//! A Peek that parks, and one that ends, are different things: the first
//! moves nothing and the second does. The root is mounted with motion on and
//! its clocks held, so what moves reads mid-way and what lands reads landed.

use super::*;

fn origin() -> Option<crate::state::ViewportRect> {
    Some((400, 300, 120, 24, 4))
}

/// Mail, the bound favourite, holds the Peek.
fn anchored(state: &mut WindowState) {
    page_seed(state);
    let anchor = peek_snapshot(None).anchor;
    let mail = state
        .saved_tabs
        .iter_mut()
        .find(|row| row.title == "Mail")
        .expect("Mail");
    (mail.tab_key, mail.has_peek) = (Some(anchor.clone()), true);
    state
        .tabs
        .iter_mut()
        .find(|tab| tab.title == "Mail")
        .expect("its tab")
        .key = anchor;
    state.peek_presentation_callback = Some(peek_report_sink);
}

/// The Peek opened over it here and came to rest.
fn opened(state: &mut WindowState) {
    anchored(state);
    open_peek(state, origin());
}

fn moving(seed: fn(&mut WindowState)) -> SecantDriver {
    let mut driver = SecantDriver::mount_product(seed);
    driver.clock(250);
    super::anim::set_reduce_motion(false);
    take_events();
    driver
}

fn recede(driver: &SecantDriver) -> f32 {
    driver.read(|state| state.peek_recede)
}

fn dismissals() -> usize {
    selection_events()
        .iter()
        .filter(|event| event["type"] == "peek_dismissed")
        .count()
}

fn park(state: &mut WindowState) {
    state.set_peek(None);
}

fn attach(state: &mut WindowState) {
    state.set_peek(Some(peek_snapshot(origin())));
}

/// The host ends a Peek and takes it off the favourite's row in one push.
fn end(state: &mut WindowState) {
    state.set_peek(None);
    state
        .saved_tabs
        .iter_mut()
        .for_each(|row| row.has_peek = false);
}

#[test]
fn a_parked_peek_leaves_and_comes_back_without_moving() {
    let mut driver = moving(opened);
    assert_eq!(recede(&driver), 1.0);
    for _ in 0..2 {
        driver.host(park);
        assert_eq!(
            recede(&driver),
            0.0,
            "the page underneath stands where it belongs at once"
        );
        assert!(driver.frame.peek_close.is_none(), "no melt");
        driver.host(attach);
        assert_eq!(recede(&driver), 1.0, "and the Peek is back as it was left");
        assert!(
            driver.frame.peek_open_clock.started().is_none(),
            "without growing again"
        );
    }
    assert_eq!(dismissals(), 0);
}

#[test]
fn a_window_that_did_not_see_it_open_shows_it_settled() {
    let mut driver = moving(anchored);
    driver.host(attach);
    assert_eq!(recede(&driver), 1.0);
    assert!(driver.frame.peek_open_clock.started().is_none());
}

#[test]
fn an_opening_and_an_ending_still_move() {
    let mut driver = moving(anchored);
    driver.host(|state| open_peek(state, origin()));
    assert!(recede(&driver) < 1.0, "the island recedes on a clock");
    assert!(
        driver.frame.peek_open_clock.started().is_some(),
        "and the card grows"
    );
    driver.clock(400);
    assert_eq!(recede(&driver), 1.0);
    driver.host(end);
    assert!(
        recede(&driver) > 0.0,
        "a Peek that ended lets the island back on a clock"
    );
    driver.clock(400);
    assert_eq!(recede(&driver), 0.0);
}

/// Its close was asked for: a switch in the middle of the melt carries it out.
#[test]
fn a_melt_cut_short_by_a_switch_still_closes_the_peek() {
    let mut driver = moving(opened);
    let (x, y) = aim(
        &mut driver,
        &At::Named(Role::Button, super::super::PEEK_CLOSE_LABEL),
    )
    .expect("the close button");
    driver.mouse(0, x, y, 0, 0, 1);
    driver.mouse(1, x, y, 0, 0, 1);
    assert!(driver.frame.peek_close.is_some(), "a dismissal melts");
    assert_eq!(dismissals(), 0, "and tells the host when it has");
    driver.host(park);
    assert_eq!(dismissals(), 1);
    assert_eq!(recede(&driver), 0.0);
}

/// "The host may also use this press" is not "nothing was pressed".
#[test]
fn a_press_on_a_tile_or_row_parks_and_only_a_press_on_nothing_dismisses() {
    for name in ["Docs", "Mail", "Alpha", "Notes", "Paper"] {
        let mut driver = moving(opened);
        selection_click(&mut driver, name, 0, 0);
        assert!(driver.frame.peek_close.is_none(), "{name}: nothing closes");
        assert!(!take_events().is_empty(), "{name}: it was pressed");
    }
    let mut driver = moving(opened);
    let bottom = driver.read(|state| state.height as f32) - 90.0;
    driver.mouse(0, 100.0, bottom, 0, 0, 1);
    driver.mouse(1, 100.0, bottom, 0, 0, 1);
    assert!(
        driver.frame.peek_close.is_some(),
        "the bare sidebar is outside the Peek"
    );
}

/// The favourite's tile wears the badge while the Peek is here and while it
/// is parked, and changes with its facts though nothing else does.
#[test]
fn the_tile_wears_the_badge_until_the_peek_ends() {
    let mut driver = moving(opened);
    assert!(driver.rect_of_key("peek").is_some(), "attached");
    driver.host(park);
    assert!(driver.rect_of_key("peek").is_some(), "parked");
    let blank = driver.drawn();
    driver.host(|state| {
        state
            .saved_tabs
            .iter_mut()
            .filter(|row| row.has_peek)
            .for_each(|row| row.peek_is_loading = true)
    });
    let loading = driver.drawn();
    assert_ne!(blank, loading, "the page loads");
    driver.host(|state| {
        state
            .saved_tabs
            .iter_mut()
            .filter(|row| row.has_peek)
            .for_each(|row| {
                row.peek_favicon_png =
                    Some(std::sync::Arc::new(crate::ui_types::PngImage::from_bytes(
                        super::super::secant_favicons::tests::VALID.to_vec(),
                    )))
            })
    });
    assert_ne!(driver.drawn(), loading, "its icon arrives");
    driver.host(end);
    assert!(driver.rect_of_key("peek").is_none(), "gone with the Peek");
}
