//! The site menu's sessions, writes and motion (`frame/menus.rs`).

use super::super::test_frame::{mount, take_events};
use super::*;
use crate::state::SitePermission;

fn facts(generation: u64) -> SiteControls {
    SiteControls {
        generation,
        site: "example.com".into(),
        security_level: SecurityLevel::Secure,
        cookies: SiteCookies::Blocked,
        cookies_enforced: false,
        cookie_sites_allowed: Some(2),
        permissions: vec![SitePermission {
            kind: PermissionKind::Camera,
            title: "Camera".into(),
            state: "Allowed".into(),
            on: true,
            settable: true,
            in_use: false,
        }],
    }
}

#[test]
fn each_opening_starts_its_own_session_and_writes_name_it() {
    let (mut frame, state) = mount(|_| {});
    frame.toggle_site_menu();
    let opened = take_events();
    assert!(
        opened
            .iter()
            .any(|e| e == r#"{"type":"site_controls_opened","generation":1}"#),
        "{opened:?}"
    );
    state.borrow_mut().site_controls = Some(facts(1));
    frame.advance_unseen();
    frame.site_control(SiteControlAction::Permission { row: 0 });
    assert!(take_events().iter().any(|e| e
        == r#"{"type":"site_control","generation":1,"control":{"kind":"permission","row":0}}"#));
    // Close and reopen: a new opening, so the last one's facts are not this
    // menu's until the host answers for generation 2.
    frame.toggle_site_menu();
    frame.toggle_site_menu();
    assert!(
        take_events()
            .iter()
            .any(|e| e == r#"{"type":"site_controls_opened","generation":2}"#)
    );
}

#[test]
fn the_menu_folds_away_visibly_and_reduce_motion_ends_it_at_once() {
    let (mut frame, _) = mount(|_| {});
    frame.toggle_site_menu();
    // Some of the entry, so there is a panel to fold away.
    std::thread::sleep(std::time::Duration::from_millis(40));
    assert!(frame.site_menu.presence.visibility() > 0.0);
    frame.close_transient_ui();
    assert!(!frame.site_menu.is_open());
    assert!(frame.site_menu.presence.is_mounted(), "closing is a motion, not a cut");
    super::super::anim::set_reduce_motion(true);
    frame.toggle_site_menu();
    assert_eq!(frame.site_menu.presence.visibility(), 1.0);
    frame.close_transient_ui();
    let gone = !frame.site_menu.presence.is_mounted();
    super::super::anim::set_reduce_motion(false);
    assert!(gone);
}

#[test]
fn rows_are_chromiums_facts_with_the_cookie_line_composed_here() {
    let rows = setting_rows(Some(&facts(1)), 125);
    let lines: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.title.as_str(), row.state.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            ("Camera", "Allowed"),
            ("Third-Party Cookies", "Blocked · 2 sites allowed"),
            ("Zoom", "125%")
        ]
    );
    assert!(matches!(
        rows[1].control,
        RowControl::Switch {
            on: false,
            action: SiteControlAction::ThirdPartyCookies { blocked: false }
        }
    ));
    // Without facts, only zoom: nothing is claimed about the page.
    assert_eq!(setting_rows(None, 100).len(), 1);
}

#[test]
fn a_session_the_host_ends_closes_the_menu_opened_on_it() {
    let (mut frame, state) = mount(|_| {});
    frame.toggle_site_menu();
    // Waiting for the host's first push is not an ended session.
    frame.advance_unseen();
    assert!(frame.site_menu.is_open());
    take_events();
    state.borrow_mut().site_controls = Some(facts(1));
    state.borrow_mut().site_controls_ended += 1;
    frame.advance_unseen();
    assert!(!frame.site_menu.is_open());
    assert!(take_events().iter().any(|e| e.contains(r#""type":"transient_ui_closed""#)));
    // The next opening counts from what it found.
    frame.toggle_site_menu();
    frame.advance_unseen();
    assert!(frame.site_menu.is_open());
}
