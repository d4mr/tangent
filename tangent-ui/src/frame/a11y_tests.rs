//! What assistive technology and the keyboard get from the real chrome.
//!
//! These tests mount the production [`BrowserFrame`] in a GPUI test window and
//! read the AccessKit tree the window hands its platform adapter — exactly
//! what VoiceOver receives on macOS — so roles, labels, selection, actions and
//! keyboard focus are checked where they leave GPUI, not inferred from code.

use super::*;
use crate::state::{BROWSER, ProfileKey, Space, Tab, TabKey};
use crate::theme::SpaceTheme;
use gpui::accesskit::{Node, NodeId, Role, TreeUpdate};
use gpui::{AccessibleAction, TestAppContext, VisualTestContext};
use std::ffi::{CStr, c_char};
use uuid::Uuid;

thread_local! {
    static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn record_event(_user_data: *mut c_void, event_json: *const c_char) {
    let json = unsafe { CStr::from_ptr(event_json) }
        .to_string_lossy()
        .into_owned();
    EVENTS.with(|events| events.borrow_mut().push(json));
}

fn take_events() -> Vec<String> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

const SPACE: Uuid = Uuid::from_u128(0x5ace);
const URL: &str = "https://example.com/docs/page";

fn tab_key(n: u128) -> TabKey {
    TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n))
}

/// A window on one space with three live tabs, the second active, that can
/// go back but not forward.
fn mount(cx: &mut TestAppContext) -> &mut VisualTestContext {
    take_events();
    BROWSER.with(|browser| {
        browser.borrow_mut().spaces = vec![Space {
            id: SPACE,
            name: "Work".into(),
            icon: String::new(),
            profile_id: "Default".into(),
            theme: SpaceTheme::default_dark(),
        }];
    });
    let (width, height) = (1200.0, 800.0);
    let state = Rc::new(RefCell::new(WindowState::new(
        width,
        height,
        std::ptr::null_mut(),
        Some(record_event),
        None,
    )));
    {
        let mut state = state.borrow_mut();
        state.active_space_id = Some(SPACE);
        state.tabs = ["Alpha", "Beta", "Gamma"]
            .iter()
            .enumerate()
            .map(|(ix, title)| Tab {
                key: tab_key(ix as u128 + 1),
                title: (*title).into(),
                url: format!("https://{}.example/", title.to_lowercase()),
                favicon_png: None,
                is_loading: false,
                is_audible: false,
                is_muted: false,
                split_group: 0,
                space_id: SPACE,
                capture_flags: 0,
            })
            .collect();
        state.active_tab_id = Some(tab_key(2));
        state.url_text = URL.into();
        state.can_go_back = true;
        state.can_go_forward = false;
    }
    let theme = Theme::default_dark();
    let theme_shared = Rc::new(RefCell::new(theme.clone()));
    cx.update(|cx| {
        gpui_component::init(cx);
        bind_chrome_focus_keys(cx);
    });
    let window = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::Point::default(),
                        gpui::size(px(width as f32), px(height as f32)),
                    ))),
                    ..Default::default()
                },
                move |window, cx| BrowserFrame::build(state, theme_shared, theme, window, cx),
            )
        })
        .expect("the frame mounts in a test window");
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.activate_a11y();
    cx
}

fn tree(cx: &mut VisualTestContext) -> TreeUpdate {
    cx.run_until_parked();
    cx.a11y_tree()
        .expect("an accessibility tree once a screen reader is connected")
}

fn node(tree: &TreeUpdate, id: NodeId) -> &Node {
    &tree
        .nodes
        .iter()
        .find(|(node_id, _)| *node_id == id)
        .unwrap_or_else(|| panic!("{id:?} is not in the tree"))
        .1
}

/// `root` and everything under it, in the order assistive technology walks it.
fn walk(tree: &TreeUpdate, root: NodeId) -> Vec<NodeId> {
    let mut out = vec![root];
    for child in node(tree, root).children() {
        out.extend(walk(tree, *child));
    }
    out
}

fn only(tree: &TreeUpdate, role: Role) -> NodeId {
    let found: Vec<NodeId> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == role)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected exactly one {role:?}, found {found:?}"
    );
    found[0]
}

fn labelled(tree: &TreeUpdate, role: Role, label: &str) -> NodeId {
    tree.nodes
        .iter()
        .find(|(_, node)| node.role() == role && node.label() == Some(label))
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no {role:?} labelled {label:?} in the tree"))
}

/// The `(role, label)` of every labelled node under `root`, in walk order.
fn labelled_under(tree: &TreeUpdate, root: NodeId) -> Vec<(Role, String)> {
    walk(tree, root)
        .into_iter()
        .skip(1)
        .filter_map(|id| {
            let node = node(tree, id);
            node.label().map(|label| (node.role(), label.to_string()))
        })
        .collect()
}

fn focused_label(cx: &mut VisualTestContext) -> String {
    let tree = tree(cx);
    node(&tree, tree.focus)
        .label()
        .unwrap_or("<unlabelled>")
        .to_string()
}

/// The host's keyboard focus moving onto (`held`) or off the chrome.
fn chrome_keyboard(cx: &mut VisualTestContext, held: bool) {
    let frame = cx
        .update(|window, _| window.root::<BrowserFrame>())
        .flatten()
        .expect("the root view is the BrowserFrame");
    frame.update_in(cx, |frame, window, cx| {
        frame.set_chrome_keyboard(held, window, cx)
    });
    cx.run_until_parked();
}

fn focus_chrome(cx: &mut VisualTestContext) {
    chrome_keyboard(cx, true);
}

#[gpui::test]
fn the_top_bar_is_a_toolbar_of_labelled_controls(cx: &mut TestAppContext) {
    let cx = mount(cx);
    let tree = tree(cx);
    let toolbar = only(&tree, Role::Toolbar);
    let controls = labelled_under(&tree, toolbar);
    let position = |role: Role, label: &str| {
        controls
            .iter()
            .position(|(r, l)| *r == role && l == label)
            .unwrap_or_else(|| panic!("the toolbar has no {role:?} {label:?}: {controls:?}"))
    };
    let back = position(Role::Button, "Back");
    let forward = position(Role::Button, "Forward");
    let reload = position(Role::Button, "Reload");
    let address = position(Role::TextInput, "Address");
    assert!(
        back < forward && forward < reload && reload < address,
        "{controls:?}"
    );

    // Unavailable navigation says so instead of looking clickable.
    assert!(!node(&tree, labelled(&tree, Role::Button, "Back")).is_disabled());
    assert!(node(&tree, labelled(&tree, Role::Button, "Forward")).is_disabled());

    // The address reads as the whole URL, not the trimmed host the pill shows.
    assert_eq!(
        node(&tree, labelled(&tree, Role::TextInput, "Address")).value(),
        Some(URL)
    );
}

#[gpui::test]
fn the_sidebar_lists_tabs_by_title_with_the_active_one_selected(cx: &mut TestAppContext) {
    let cx = mount(cx);
    let tree = tree(cx);
    let list = labelled(&tree, Role::TabList, "Tabs");
    let tabs: Vec<(String, bool)> = walk(&tree, list)
        .into_iter()
        .map(|id| node(&tree, id))
        .filter(|node| node.role() == Role::Tab)
        .map(|node| {
            (
                node.label().unwrap_or("<unlabelled>").to_string(),
                node.is_selected() == Some(true),
            )
        })
        .collect();
    assert_eq!(
        tabs,
        vec![
            ("Alpha".to_string(), false),
            ("Beta".to_string(), true),
            ("Gamma".to_string(), false),
        ]
    );
    labelled(&tree, Role::Button, "New Tab");
    labelled(&tree, Role::Button, "Close Alpha");
}

#[gpui::test]
fn a_screen_reader_press_selects_a_tab_and_navigates(cx: &mut TestAppContext) {
    let cx = mount(cx);
    let tree = tree(cx);
    take_events();

    cx.simulate_a11y_action(labelled(&tree, Role::Tab, "Gamma"), AccessibleAction::Click);
    let gamma = tab_key(3).uuid().to_string();
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("\"tab_selected\"") && event.contains(&gamma)),
        "{events:?}"
    );

    cx.simulate_a11y_action(
        labelled(&tree, Role::Button, "Back"),
        AccessibleAction::Click,
    );
    let events = take_events();
    assert!(
        events.iter().any(|event| event.contains("\"nav_back\"")),
        "{events:?}"
    );

    cx.simulate_a11y_action(
        labelled(&tree, Role::Button, "Close Alpha"),
        AccessibleAction::Click,
    );
    let alpha = tab_key(1).uuid().to_string();
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("\"tab_closed\"") && event.contains(&alpha)),
        "{events:?}"
    );
}

/// Every keyboard stop in the mounted window, in order. Forward is
/// unavailable (nothing to go forward to), so it is not a stop.
const STOPS: [&str; 9] = [
    "Back",
    "Reload",
    "Copy link",
    "Address",
    "Site settings",
    "New Tab",
    "Alpha",
    "Beta",
    "Gamma",
];

#[gpui::test]
fn tab_walks_the_top_bar_then_the_sidebar_and_shift_tab_walks_back(cx: &mut TestAppContext) {
    let cx = mount(cx);
    focus_chrome(cx);

    let mut order = vec![focused_label(cx)];
    for _ in 0..STOPS.len() {
        cx.simulate_keystrokes("tab");
        order.push(focused_label(cx));
    }
    // Left to right along the top bar, then down the sidebar, then around.
    assert_eq!(order[..STOPS.len()], STOPS);
    assert_eq!(order[STOPS.len()], "Back");

    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_label(cx), "Gamma");
    cx.simulate_keystrokes("shift-tab shift-tab shift-tab shift-tab");
    assert_eq!(focused_label(cx), "Site settings");
}

#[gpui::test]
fn enter_and_space_activate_the_focused_control(cx: &mut TestAppContext) {
    let cx = mount(cx);
    focus_chrome(cx);
    for _ in 0..STOPS.len() - 1 {
        cx.simulate_keystrokes("tab");
    }
    assert_eq!(focused_label(cx), "Gamma");
    take_events();

    cx.simulate_keystrokes("enter");
    let gamma = tab_key(3).uuid().to_string();
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"tab_selected\"") && event.contains(&gamma))
    );

    for _ in 0..STOPS.len() - 1 {
        cx.simulate_keystrokes("shift-tab");
    }
    assert_eq!(focused_label(cx), "Back");
    cx.simulate_keystrokes("space");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"nav_back\""))
    );
}

#[gpui::test]
fn escape_hands_keyboard_focus_back_to_the_page(cx: &mut TestAppContext) {
    let cx = mount(cx);
    focus_chrome(cx);
    take_events();
    cx.simulate_keystrokes("escape");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"chrome_focus_released\""))
    );
    let tree = tree(cx);
    assert_eq!(tree.focus, walk(&tree, tree.focus)[0]);
    assert_eq!(node(&tree, tree.focus).role(), Role::Window);
}

#[gpui::test]
fn the_host_keyboard_returning_resumes_on_the_same_control(cx: &mut TestAppContext) {
    let cx = mount(cx);
    focus_chrome(cx);
    assert_eq!(focused_label(cx), "Back");
    cx.simulate_keystrokes("tab tab");
    assert_eq!(focused_label(cx), "Copy link");

    // Pane cycling lands on the chrome again (or the window comes back to
    // the front): the control that had focus keeps it.
    focus_chrome(cx);
    assert_eq!(focused_label(cx), "Copy link");
}

#[gpui::test]
fn the_host_keyboard_leaving_takes_focus_off_the_chrome(cx: &mut TestAppContext) {
    let cx = mount(cx);
    focus_chrome(cx);
    cx.simulate_keystrokes("tab");
    take_events();

    // The page took the keyboard (a click on it, pane cycling): no chrome
    // control keeps focus the keys no longer reach, and the host is not told
    // what it already knows.
    chrome_keyboard(cx, false);
    let tree = tree(cx);
    assert_eq!(node(&tree, tree.focus).role(), Role::Window);
    assert!(take_events().is_empty());

    // Entering again starts at the first control.
    focus_chrome(cx);
    assert_eq!(focused_label(cx), "Back");
}

#[gpui::test]
fn the_host_keyboard_leaving_keeps_the_palette_field(cx: &mut TestAppContext) {
    let cx = mount(cx);
    let frame = cx
        .update(|window, _| window.root::<BrowserFrame>())
        .flatten()
        .expect("the root view is the BrowserFrame");
    frame.update_in(cx, |frame, window, cx| {
        frame.open_palette(PaletteMode::Navigate, window, cx)
    });
    cx.run_until_parked();
    let before = tree(cx);
    assert_ne!(node(&before, before.focus).role(), Role::Window);

    // Focus that is not on a chrome control is not the chrome's to drop.
    chrome_keyboard(cx, false);
    let after = tree(cx);
    assert_eq!(after.focus, before.focus);
}

/// Back holds keyboard focus when the host says history has run out (Back
/// pressed at its start), so Back stops being a keyboard stop under the
/// focus.
fn back_goes_away_under_focus(cx: &mut VisualTestContext) {
    focus_chrome(cx);
    assert_eq!(focused_label(cx), "Back");
    let frame = cx
        .update(|window, _| window.root::<BrowserFrame>())
        .flatten()
        .expect("the root view is the BrowserFrame");
    frame.update(cx, |frame, cx| {
        frame.bridge.state.borrow_mut().can_go_back = false;
        cx.notify();
    });
    cx.run_until_parked();
    take_events();
}

#[gpui::test]
fn escape_still_leaves_the_chrome_after_the_focused_control_goes_away(cx: &mut TestAppContext) {
    let cx = mount(cx);
    back_goes_away_under_focus(cx);
    cx.simulate_keystrokes("escape");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"chrome_focus_released\""))
    );
}

#[gpui::test]
fn tab_still_walks_the_chrome_after_the_focused_control_goes_away(cx: &mut TestAppContext) {
    let cx = mount(cx);
    back_goes_away_under_focus(cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(focused_label(cx), "Reload");
}

/// ⌘L then Enter on the untouched address goes to that address. The bar
/// lists another space's tab under it, but nothing is armed until a key is.
#[gpui::test]
fn enter_on_the_untouched_address_goes_to_it(cx: &mut TestAppContext) {
    let cx = mount(cx);
    let home = Uuid::from_u128(0x40e);
    BROWSER.with(|browser| {
        let mut browser = browser.borrow_mut();
        let space = Space { id: home, name: "Home".into(), ..browser.spaces[0].clone() };
        browser.spaces.push(space);
    });
    let frame = cx.update(|window, _| window.root::<BrowserFrame>()).flatten().expect("the root view is the BrowserFrame");
    frame.update_in(cx, |frame, window, cx| {
        let elsewhere = Tab { key: tab_key(9), space_id: home, ..frame.bridge.state.borrow().tabs[0].clone() };
        frame.bridge.state.borrow_mut().tabs.push(elsewhere);
        frame.open_palette(PaletteMode::Navigate, window, cx)
    });
    cx.run_until_parked();
    take_events();
    cx.simulate_keystrokes("enter");
    let events = take_events();
    assert!(events.iter().any(|event| event.contains("\"type\":\"navigate\"") && event.contains(URL)), "{events:?}");
    assert!(!events.iter().any(|event| event.contains("tab_selected")), "{events:?}");
}
