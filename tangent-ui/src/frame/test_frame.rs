//! The production [`BrowserFrame`] on one space, with every host event it
//! emits recorded, for tests that drive the real chrome state rather than one
//! of its parts. No window: the frame is plain state.

use super::*;
use crate::state::{ProfileKey, Space, Tab, TabKey};
use std::ffi::{CStr, c_char};
use uuid::Uuid;

pub(super) const SPACE: Uuid = Uuid::from_u128(0x5ace);

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn record_event(_user_data: *mut c_void, event_json: *const c_char) {
    let json = unsafe { CStr::from_ptr(event_json) }
        .to_string_lossy()
        .into_owned();
    EVENTS.with(|events| events.borrow_mut().push(json));
}

/// Every host event emitted since the last call, as JSON, in order.
pub(super) fn take_events() -> Vec<String> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

pub(super) fn tab(n: usize) -> Tab {
    Tab {
        key: TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n as u128 + 1)),
        title: format!("Tab {n}"),
        url: format!("https://site-{n}.example/"),
        favicon_png: None,
        is_loading: false,
        is_audible: false,
        is_muted: false,
        split_group: 0,
        space_id: SPACE,
        capture_flags: 0,
        can_go_back: false,
        can_go_forward: false,
        security_level: Default::default(),
        url_bar_color: None,
        split_stacked: false,
        in_other_window: false,
    }
}

/// A frame on [`SPACE`] after `seed` fills its state, in an active window,
/// with its first frame advanced.
pub(super) fn mount(
    seed: impl FnOnce(&mut WindowState),
) -> (BrowserFrame, Rc<RefCell<WindowState>>) {
    take_events();
    BROWSER.with(|browser| {
        browser.borrow_mut().spaces = vec![Space {
            host_bound: true,
            id: SPACE,
            name: "Work".into(),
            icon: String::new(),
            profile_id: "Default".into(),
            theme: SpaceTheme::default_dark(),
        }];
        // No profile catalog unless the seed gives one: a seed's catalog
        // must not reach the next window.
        browser.borrow_mut().profiles = Vec::new();
    });
    let state = Rc::new(RefCell::new(WindowState::new(
        1400.0,
        900.0,
        std::ptr::null_mut(),
        Some(record_event),
        None,
    )));
    {
        let mut state = state.borrow_mut();
        state.active_space_id = Some(SPACE);
        seed(&mut state);
    }
    let theme = Theme::default_dark();
    let theme_shared = Rc::new(RefCell::new(theme.clone()));
    let mut frame = BrowserFrame::new(state.clone(), theme_shared, theme);
    frame.window_active = true;
    frame.advance_unseen();
    (frame, state)
}

#[test]
fn checking_mail_yields_commands_without_finishing_or_restarting_setup() {
    use crate::commands::Command;
    use crate::onboarding::{OnboardingBeat, OnboardingController, transfer::Reply};

    let (mut owner, _) = mount(|_| {});
    let (sibling, _) = mount(|_| {});
    let mut setup = OnboardingController::new(true, 0.);
    setup.beat = OnboardingBeat::Sync;
    setup.preset = Some(2);
    setup.sound_muted = true;
    owner.onboarding = Some(setup);
    take_events();

    owner.run_command(Command::NewTab);
    assert!(!owner.palette.is_open());
    owner.onboarding_import_reply(Reply::CheckingMail { active: true });
    assert!(owner.onboarding_projection().is_none());
    assert!(owner.root_facts().checking_mail);
    assert!(!sibling.root_facts().checking_mail);
    owner.run_command(Command::NewTab);
    assert!(owner.palette.is_open());
    assert!(!sibling.palette.is_open());
    owner.handle_onboarding_action(secant_onboarding::OnboardingAction::Skip);
    owner.onboarding_import_reply(Reply::CheckingMail { active: false });
    let returned = owner.onboarding_projection().unwrap();
    assert_eq!(returned.beat, OnboardingBeat::Sync);
    assert_eq!(returned.preset, Some(2));
    assert!(!owner.root_facts().checking_mail);
    assert!(!take_events().join(" ").contains("onboarding_finished"));
}

/// The pages Tangent draws open where the space has them already. Before the
/// window has a space the tabs it knows are other spaces', and selecting one
/// went nowhere.
#[test]
fn settings_waits_for_a_space_whatever_other_spaces_have_open() {
    use crate::commands::Command;
    let (mut frame, state) = mount(|s| {
        let mut settings = tab(0);
        settings.url = "tangent://settings".into();
        s.tabs = vec![settings];
    });
    for (space, event) in [
        (Some(SPACE), "\"tab_selected\""),
        (Some(Uuid::from_u128(0xa)), "\"navigate\""),
        (None, "\"navigate\""),
    ] {
        state.borrow_mut().active_space_id = space;
        take_events();
        frame.run_command(Command::Settings);
        let events = take_events().join(" ");
        assert!(events.contains(event), "{space:?}: {events}");
    }
}
