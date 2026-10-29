//! The site menu's sessions, writes and motion (`frame/menus.rs`).

use super::super::test_window::{mount, take_events, tick, with_frame};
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

#[gpui::test]
fn each_opening_starts_its_own_session_and_writes_name_it(cx: &mut gpui::TestAppContext) {
    let (cx, state) = mount(cx, |_| {});
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    let opened = take_events();
    assert!(
        opened
            .iter()
            .any(|e| e == r#"{"type":"site_controls_opened","generation":1}"#),
        "{opened:?}"
    );
    state.borrow_mut().site_controls = Some(facts(1));
    tick(cx);
    with_frame(cx, |frame, _, cx| {
        frame.flip(
            "site-permission-0".into(),
            SiteControlAction::Permission { row: 0 },
            cx,
        )
    });
    assert!(take_events().iter().any(|e| e
        == r#"{"type":"site_control","generation":1,"control":{"kind":"permission","row":0}}"#));
    // Close and reopen: a new opening, so the last one's facts are not this
    // menu's until the host answers for generation 2.
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    assert!(
        take_events()
            .iter()
            .any(|e| e == r#"{"type":"site_controls_opened","generation":2}"#)
    );
}

#[gpui::test]
fn the_menu_folds_away_visibly_and_reduce_motion_ends_it_at_once(cx: &mut gpui::TestAppContext) {
    let (cx, _) = mount(cx, |_| {});
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    // Some of the entry, so there is a panel to fold away.
    std::thread::sleep(std::time::Duration::from_millis(40));
    with_frame(cx, |frame, _, cx| {
        assert!(frame.site_menu.presence.visibility() > 0.0);
        frame.close_transient_ui(cx);
        assert!(!frame.site_menu.is_open());
        assert!(
            frame.site_menu.is_visible(),
            "closing is a motion, not a cut"
        );
    });
    cx.update(|_, cx| cx.set_reduce_motion(true));
    with_frame(cx, |frame, _, cx| {
        frame.toggle_site_menu(cx);
        assert_eq!(frame.site_menu.presence.visibility(), 1.0);
        frame.close_transient_ui(cx);
        assert!(!frame.site_menu.is_visible());
    });
}

#[test]
fn a_confirmed_toggle_travels_from_where_it_was() {
    let mut menu = SiteMenu::new();
    let row: SharedString = "site-permission-0".into();
    assert_eq!(menu.knob(&row, true), 1.0);
    menu.toggled = Some((row.clone(), Instant::now()));
    // Chromium has confirmed "on": the knob starts at off and travels.
    assert!(menu.knob(&row, true) < 0.5);
    // Another row is not moving.
    assert_eq!(menu.knob(&"site-cookies".into(), true), 1.0);
}

#[test]
fn rows_are_chromiums_facts_with_the_cookie_line_composed_here() {
    let theme = Theme::default();
    let rows = setting_rows(Some(&facts(1)), 125, &theme);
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
    assert_eq!(setting_rows(None, 100, &theme).len(), 1);
}

#[gpui::test]
fn a_session_the_host_ends_closes_the_menu_opened_on_it(cx: &mut gpui::TestAppContext) {
    let (cx, state) = mount(cx, |_| {});
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    // Waiting for the host's first push is not an ended session.
    tick(cx);
    with_frame(cx, |frame, _, _| assert!(frame.site_menu.is_open()));
    take_events();
    state.borrow_mut().site_controls = Some(facts(1));
    state.borrow_mut().site_controls_ended += 1;
    tick(cx);
    with_frame(cx, |frame, _, _| assert!(!frame.site_menu.is_open()));
    assert!(take_events().iter().any(|e| e.contains(r#""type":"transient_ui_closed""#)));
    // The next opening counts from what it found.
    with_frame(cx, |frame, _, cx| frame.toggle_site_menu(cx));
    tick(cx);
    with_frame(cx, |frame, _, _| assert!(frame.site_menu.is_open()));
}
