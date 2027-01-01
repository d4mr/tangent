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
        engine_remembered: false,
        engine_switchable: false,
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

const CHROMIUM_PAGE: EngineContext = EngineContext {
    engine: PageEngine::Chromium,
    can_enter_webkit: false,
    may_remember: true,
};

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
    assert!(
        frame.site_menu.presence.is_mounted(),
        "closing is a motion, not a cut"
    );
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
    let rows = setting_rows(Some(&facts(1)), 125, CHROMIUM_PAGE);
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
    assert_eq!(setting_rows(None, 100, CHROMIUM_PAGE).len(), 1);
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
    assert!(
        take_events()
            .iter()
            .any(|e| e.contains(r#""type":"transient_ui_closed""#))
    );
    // The next opening counts from what it found.
    frame.toggle_site_menu();
    frame.advance_unseen();
    assert!(frame.site_menu.is_open());
}

#[test]
fn right_clicking_an_extension_keeps_the_site_menu_open() {
    let (mut frame, state) = mount(|_| {});
    frame.toggle_site_menu();
    state.borrow_mut().site_controls = Some(facts(frame.site_menu.generation));
    take_events();

    frame.site_menu_from_chrome(SitePress::ExtensionMenu("ublock".into()));
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|e| e == r#"{"type":"extension_context_requested","id":"ublock"}"#),
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.contains(r#""type":"transient_ui_closed""#)),
        "opening the extension context menu must not dismiss the site menu: {events:?}"
    );
    assert!(frame.site_menu.is_open());

    // Choosing a leaving command (Options, Manage, Remove) ends the host session.
    state.borrow_mut().site_controls_ended += 1;
    frame.advance_unseen();
    assert!(!frame.site_menu.is_open());
    assert!(
        take_events()
            .iter()
            .any(|e| e.contains(r#""type":"transient_ui_closed""#))
    );
}

// --- The WebKit tab's rows ---

fn webkit_facts(generation: u64) -> SiteControls {
    SiteControls {
        engine_switchable: true,
        cookies: SiteCookies::Hidden,
        permissions: Vec::new(),
        ..facts(generation)
    }
}

fn webkit_target() -> crate::state::TabKey {
    crate::state::TabKey::new(
        crate::state::ProfileKey::new("Default"),
        uuid::Uuid::from_u128(7),
    )
}

/// A site menu open on a WebKit page, with Chromium's push for it landed.
fn open_on_webkit(
    seed: impl FnOnce(&mut crate::state::WindowState),
) -> (
    BrowserFrame,
    std::rc::Rc<std::cell::RefCell<crate::state::WindowState>>,
) {
    let (mut frame, state) = mount(|state| {
        state.page_engine = PageEngine::WebKit;
        state.active_tab_id = Some(webkit_target());
        seed(state);
    });
    frame.toggle_site_menu();
    state.borrow_mut().site_controls = Some(webkit_facts(frame.site_menu.generation));
    take_events();
    (frame, state)
}

fn row_ids(frame: &BrowserFrame) -> Vec<String> {
    frame
        .site_menu_projection()
        .expect("the menu is open")
        .rows
        .into_iter()
        .map(|row| row.0)
        .collect()
}

#[test]
fn a_non_web_chromium_page_has_no_engine_rows() {
    let (mut frame, state) = mount(|state| {
        state.url_text = "chrome://settings".into();
        state.active_tab_id = Some(webkit_target());
    });
    frame.toggle_site_menu();
    state.borrow_mut().site_controls = Some(SiteControls {
        engine_switchable: true,
        engine_remembered: true,
        ..facts(frame.site_menu.generation)
    });
    assert_eq!(
        row_ids(&frame),
        ["site-permission-0", "site-cookies", "site-zoom"]
    );
}

#[test]
fn a_web_chromium_page_offers_the_webkit_toggle_and_switches_on_press() {
    let (mut frame, state) = mount(|state| {
        state.empty_state = false;
        state.url_text = "https://www.netflix.com/".into();
        state.active_tab_id = Some(webkit_target());
    });
    frame.toggle_site_menu();
    state.borrow_mut().site_controls = Some(facts(frame.site_menu.generation));
    take_events();
    assert_eq!(
        row_ids(&frame),
        [
            "site-engine",
            "site-permission-0",
            "site-cookies",
            "site-zoom"
        ]
    );
    let rows = frame.site_menu_projection().unwrap().rows;
    assert_eq!(
        (rows[0].3.as_str(), rows[0].4.as_str(), rows[0].5),
        ("Play with WebKit", "For protected video (DRM)", Some(false))
    );
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine".into()));
    let events = take_events();
    let wanted = format!(
        r#"{{"type":"page_engine_requested","target":{{"profile_key":"Default","tab_id":"{}"}},"engine":1}}"#,
        uuid::Uuid::from_u128(7)
    );
    assert!(events.contains(&wanted), "{events:?}");
    assert!(!frame.site_menu.is_open());
}

#[test]
fn a_webkit_page_offers_the_way_back_the_remember_switch_and_says_what_it_lacks() {
    let (frame, _state) = open_on_webkit(|_| {});
    assert_eq!(
        row_ids(&frame),
        [
            "site-engine",
            "site-engine-remember",
            "site-engine-note",
            "site-zoom"
        ]
    );
    let rows = frame.site_menu_projection().unwrap().rows;
    assert_eq!(
        (rows[0].3.as_str(), rows[0].4.as_str(), rows[0].5),
        ("Playing with WebKit", "Switch back to Chromium", Some(true))
    );
    assert_eq!(
        (rows[1].3.as_str(), rows[1].5),
        ("Always use WebKit for example.com", Some(false))
    );
    assert_eq!(
        (rows[2].3.as_str(), rows[2].5),
        ("Extensions don't run in this tab", None)
    );
}

#[test]
fn switching_back_names_the_tab_and_closes_the_menu() {
    let (mut frame, _state) = open_on_webkit(|_| {});
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine".into()));
    let events = take_events();
    let wanted = format!(
        r#"{{"type":"page_engine_requested","target":{{"profile_key":"Default","tab_id":"{}"}},"engine":0}}"#,
        uuid::Uuid::from_u128(7)
    );
    assert!(events.contains(&wanted), "{events:?}");
    assert!(!frame.site_menu.is_open());
}

#[test]
fn the_remember_switch_asks_for_the_flip_and_waits_for_chromium() {
    let (mut frame, state) = open_on_webkit(|_| {});
    let generation = frame.site_menu.generation;
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine-remember".into()));
    let wanted = format!(
        r#"{{"type":"webkit_origin_remembered","generation":{generation},"remember":true}}"#
    );
    assert!(take_events().contains(&wanted));
    assert!(frame.site_menu.is_open(), "the menu stays for the answer");
    // The switch moves only when Chromium says it moved.
    assert_eq!(frame.site_menu_projection().unwrap().rows[1].5, Some(false));
    state.borrow_mut().site_controls = Some(SiteControls {
        engine_remembered: true,
        ..webkit_facts(generation)
    });
    assert_eq!(frame.site_menu_projection().unwrap().rows[1].5, Some(true));
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine-remember".into()));
    let wanted = format!(
        r#"{{"type":"webkit_origin_remembered","generation":{generation},"remember":false}}"#
    );
    assert!(take_events().contains(&wanted));
}

#[test]
fn a_window_that_keeps_nothing_offers_no_remember_switch() {
    let (mut frame, _state) = open_on_webkit(|state| state.seal = crate::state::Seal::Refusing);
    assert_eq!(
        row_ids(&frame),
        ["site-engine", "site-engine-note", "site-zoom"]
    );
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine-remember".into()));
    assert!(
        !take_events()
            .iter()
            .any(|event| event.contains("webkit_origin_remembered"))
    );
}

#[test]
fn a_page_that_cannot_switch_shows_no_switch_and_a_press_does_nothing() {
    let (mut frame, state) = open_on_webkit(|_| {});
    let generation = frame.site_menu.generation;
    state.borrow_mut().site_controls = Some(SiteControls {
        engine_switchable: false,
        ..webkit_facts(generation)
    });
    assert_eq!(
        row_ids(&frame),
        ["site-engine", "site-engine-note", "site-zoom"]
    );
    assert_eq!(frame.site_menu_projection().unwrap().rows[0].5, None);
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine".into()));
    assert!(
        !take_events()
            .iter()
            .any(|event| event.contains("page_engine_requested"))
    );
    assert!(frame.site_menu.is_open());
}

#[test]
fn another_openings_facts_show_no_engine_rows() {
    let (mut frame, state) = open_on_webkit(|_| {});
    let stale = frame.site_menu.generation + 1;
    state.borrow_mut().site_controls = Some(webkit_facts(stale));
    assert_eq!(row_ids(&frame), ["site-zoom"]);
    frame.site_menu_from_chrome(SitePress::Toggle("site-engine".into()));
    assert!(
        !take_events()
            .iter()
            .any(|event| event.contains("page_engine_requested"))
    );
}

#[test]
fn the_engine_reads_hostile_host_values_as_chromium() {
    assert_eq!(PageEngine::from_host(0), PageEngine::Chromium);
    assert_eq!(PageEngine::from_host(1), PageEngine::WebKit);
    assert_eq!(PageEngine::from_host(2), PageEngine::Chromium);
    assert_eq!(PageEngine::from_host(255), PageEngine::Chromium);
    assert_eq!(PageEngine::WebKit.wire(), 1);
    assert_eq!(PageEngine::Chromium.wire(), 0);
}

#[test]
fn the_top_bar_names_webkit_only_on_a_webkit_page_it_shows() {
    use super::super::secant_top_bar::{RootFacts, TopBarModel};
    let facts = RootFacts::default();
    let (_frame, state) = mount(|state| {
        state.empty_state = false;
        state.active_tab_id = Some(webkit_target());
    });
    let chromium = TopBarModel::capture(&state.borrow(), &facts);
    assert!(!chromium.webkit);
    state.borrow_mut().page_engine = PageEngine::WebKit;
    let webkit = TopBarModel::capture(&state.borrow(), &facts);
    assert!(webkit.webkit);
    // The chip is the only thing the engine changes in the bar.
    assert_eq!(
        TopBarModel {
            webkit: false,
            ..webkit
        },
        chromium
    );
    state.borrow_mut().empty_state = true;
    assert!(
        !TopBarModel::capture(&state.borrow(), &facts).webkit,
        "no page, no chip"
    );
}
