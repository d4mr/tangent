//! The site-controls push parses into typed facts (`site_controls_from_ffi`),
//! and the menu's events carry their opening.

use super::*;

#[test]
fn site_controls_parse_into_typed_facts_and_hostile_values_fail_closed() {
    use crate::state::{SecurityLevel, SiteCookies};
    use crate::surfaces::PermissionKind;
    let rows = [
        SitePermissionInfo {
            kind: 1,
            flags: SITE_PERMISSION_ON | SITE_PERMISSION_SETTABLE | SITE_PERMISSION_IN_USE,
            title: c"Camera".as_ptr(),
            state: c"Allowed".as_ptr(),
        },
        SitePermissionInfo {
            kind: 9_999,
            flags: 0,
            title: c"Thing".as_ptr(),
            state: c"Blocked by your organization".as_ptr(),
        },
    ];
    let info = SiteControlsInfo {
        generation: 4,
        site: c"example.com".as_ptr(),
        permissions: rows.as_ptr(),
        permission_count: rows.len(),
        cookie_sites_allowed: -1,
        security_level: 3,
        cookies: 7,
        cookies_enforced: false,
        engine_remembered: true,
        engine_switchable: false,
    };
    let facts = unsafe { site_controls_from_ffi(&info) }.expect("a push parses");
    assert_eq!(facts.generation, 4);
    assert!(facts.engine_remembered);
    assert!(!facts.engine_switchable);
    assert_eq!(facts.security_level, SecurityLevel::Secure);
    // An unknown cookie state shows no control; an uncounted total, none.
    assert_eq!(facts.cookies, SiteCookies::Hidden);
    assert_eq!(facts.cookie_sites_allowed, None);
    let camera = &facts.permissions[0];
    assert_eq!(camera.kind, PermissionKind::Camera);
    assert!(camera.on && camera.settable && camera.in_use);
    let other = &facts.permissions[1];
    assert_eq!(other.kind, PermissionKind::Other);
    assert!(!other.on && !other.settable && !other.in_use);
    assert_eq!(other.state, "Blocked by your organization");
    assert!(unsafe { site_controls_from_ffi(std::ptr::null()) }.is_none());
}

#[test]
fn site_controls_carry_their_opening_and_a_tagged_control() {
    use crate::host_event::{HostEvent, SiteControlAction};
    assert_eq!(
        HostEvent::SiteControlsOpened { generation: 7 }
            .to_json()
            .unwrap(),
        r#"{"type":"site_controls_opened","generation":7}"#
    );
    let control = HostEvent::SiteControl {
        generation: 7,
        control: SiteControlAction::Permission { row: 2 },
    };
    assert_eq!(
        control.to_json().unwrap(),
        r#"{"type":"site_control","generation":7,"control":{"kind":"permission","row":2}}"#
    );
}
