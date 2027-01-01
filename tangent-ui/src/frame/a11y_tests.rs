//! What assistive technology and the keyboard get from the real chrome.
//!
//! These tests mount the production [`BrowserFrame`] under its Secant root and
//! read the AccessKit tree the root hands its platform adapter — exactly what
//! VoiceOver receives on macOS — so roles, labels, selection, actions and
//! keyboard focus are checked where they leave the chrome, not inferred from
//! code.

use super::behaviour_gate::{Keystroke, SecantDriver};
use super::test_frame::take_events;
use super::*;
use crate::commands::SettingsSection;
use crate::state::{BROWSER, ProfileKey, Space, Tab, TabKey};
use secant::a11y::accesskit::{Node, NodeId, Role, TreeUpdate};
use uuid::Uuid;

const SPACE: Uuid = super::test_frame::SPACE;
const URL: &str = "https://example.com/docs/page";

fn tab_key(n: u128) -> TabKey {
    TabKey::new(ProfileKey::new("Default"), Uuid::from_u128(n))
}

/// A window on one space with three live tabs, the second active, that can
/// go back but not forward.
fn seed(state: &mut WindowState) {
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
            can_go_back: false,
            can_go_forward: false,
            security_level: Default::default(),
            url_bar_color: None,
            split_stacked: false,
            in_other_window: false,
        })
        .collect();
    state.active_tab_id = Some(tab_key(2));
    state.url_text = URL.into();
    state.can_go_back = true;
    state.can_go_forward = false;
}

fn mount() -> SecantDriver {
    let mut driver = SecantDriver::mount_product(seed);
    take_events();
    driver.host(|_| {});
    driver
}

fn tree(driver: &mut SecantDriver) -> TreeUpdate {
    driver.tree()
}

fn keys(driver: &mut SecantDriver, keys: &str) {
    for key in keys.split_whitespace() {
        driver.key(&Keystroke::parse(key));
    }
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

fn focused_label(driver: &mut SecantDriver) -> String {
    let tree = tree(driver);
    node(&tree, tree.focus)
        .label()
        .unwrap_or("<unlabelled>")
        .to_string()
}

fn focus_chrome(driver: &mut SecantDriver) {
    driver.chrome_keyboard(true);
}

#[test]
fn the_top_bar_is_a_toolbar_of_labelled_controls() {
    let mut cx = mount();
    let tree = tree(&mut cx);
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
}

/// The address reads as the whole URL, not the trimmed host the pill shows.
#[test]
fn the_address_reads_as_the_whole_url() {
    let mut cx = mount();
    let tree = tree(&mut cx);
    assert_eq!(
        node(&tree, labelled(&tree, Role::TextInput, "Address")).value(),
        Some(URL)
    );
}

/// Copy link is a control like its neighbours, so the keyboard reaches it.
#[test]
fn copy_link_is_a_keyboard_stop() {
    let mut cx = mount();
    focus_chrome(&mut cx);
    keys(&mut cx, "tab tab tab");
    assert_eq!(focused_label(&mut cx), "Copy link");
}

/// The system's Reduce Motion reaches the tree that draws the chrome.
#[test]
fn the_chrome_tree_follows_reduce_motion() {
    let mut cx = mount();
    assert!(cx.tree_reduces_motion());
}

#[test]
fn the_sidebar_lists_tabs_by_title_with_the_active_one_selected() {
    let mut cx = mount();
    let tree = tree(&mut cx);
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

#[test]
fn a_screen_reader_press_selects_a_tab_and_navigates() {
    let mut cx = mount();
    take_events();

    cx.a11y_click(Role::Tab, "Gamma");
    let gamma = tab_key(3).uuid().to_string();
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("\"tab_selected\"") && event.contains(&gamma)),
        "{events:?}"
    );

    cx.a11y_click(Role::Button, "Back");
    let events = take_events();
    assert!(
        events.iter().any(|event| event.contains("\"nav_back\"")),
        "{events:?}"
    );

    cx.a11y_click(Role::Button, "Close Alpha");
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
const STOPS: [&str; 11] = [
    "Back",
    "Reload",
    "Address",
    "Copy link",
    "Site settings",
    "Dismiss Favorites hint",
    "New Tab",
    "Alpha",
    "Beta",
    "Gamma",
    "Downloads",
];

#[test]
fn tab_walks_the_top_bar_then_the_sidebar_and_shift_tab_walks_back() {
    let mut cx = mount();
    focus_chrome(&mut cx);

    let mut order = vec![focused_label(&mut cx)];
    for _ in 0..STOPS.len() {
        keys(&mut cx, "tab");
        order.push(focused_label(&mut cx));
    }
    // Left to right along the top bar, then down the sidebar, then around.
    assert_eq!(order[..STOPS.len()], STOPS);
    assert_eq!(order[STOPS.len()], "Back");

    for stop in STOPS.iter().rev() {
        keys(&mut cx, "shift-tab");
        assert_eq!(focused_label(&mut cx), *stop);
    }
}

#[test]
fn enter_and_space_activate_the_focused_control() {
    let mut cx = mount();
    focus_chrome(&mut cx);
    let gamma_stop = STOPS.iter().position(|stop| *stop == "Gamma").unwrap();
    for _ in 0..gamma_stop {
        keys(&mut cx, "tab");
    }
    assert_eq!(focused_label(&mut cx), "Gamma");
    take_events();

    keys(&mut cx, "enter");
    let gamma = tab_key(3).uuid().to_string();
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"tab_selected\"") && event.contains(&gamma))
    );

    for _ in 0..gamma_stop {
        keys(&mut cx, "shift-tab");
    }
    assert_eq!(focused_label(&mut cx), "Back");
    keys(&mut cx, "space");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"nav_back\""))
    );
}

#[test]
fn escape_hands_keyboard_focus_back_to_the_page() {
    let mut cx = mount();
    focus_chrome(&mut cx);
    take_events();
    keys(&mut cx, "escape");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"chrome_focus_released\""))
    );
    let tree = tree(&mut cx);
    assert_eq!(tree.focus, walk(&tree, tree.focus)[0]);
    assert_eq!(node(&tree, tree.focus).role(), Role::Window);
}

#[test]
fn the_host_keyboard_returning_resumes_on_the_same_control() {
    let mut cx = mount();
    focus_chrome(&mut cx);
    assert_eq!(focused_label(&mut cx), "Back");
    keys(&mut cx, "tab tab");
    assert_eq!(focused_label(&mut cx), "Address");

    // Pane cycling lands on the chrome again (or the window comes back to
    // the front): the control that had focus keeps it.
    focus_chrome(&mut cx);
    assert_eq!(focused_label(&mut cx), "Address");
}

#[test]
fn the_host_keyboard_leaving_takes_focus_off_the_chrome() {
    let mut cx = mount();
    focus_chrome(&mut cx);
    keys(&mut cx, "tab");
    take_events();

    // The page took the keyboard (a click on it, pane cycling): no chrome
    // control keeps focus the keys no longer reach, and the host is not told
    // what it already knows.
    cx.chrome_keyboard(false);
    let after = tree(&mut cx);
    assert_eq!(node(&after, after.focus).role(), Role::Window);
    let events = take_events();
    assert!(
        !events
            .iter()
            .any(|event| event.contains("chrome_focus_released")),
        "{events:?}"
    );

    // Entering again starts at the first control.
    focus_chrome(&mut cx);
    assert_eq!(focused_label(&mut cx), "Back");
}

#[test]
fn the_host_keyboard_leaving_keeps_the_palette_field() {
    let mut cx = mount();
    cx.push_frame(|frame| frame.open_palette(PaletteMode::Navigate));
    let before = tree(&mut cx);
    assert_ne!(node(&before, before.focus).role(), Role::Window);

    // Focus that is not on a chrome control is not the chrome's to drop.
    cx.chrome_keyboard(false);
    let after = tree(&mut cx);
    assert_eq!(
        node(&after, after.focus).role(),
        node(&before, before.focus).role()
    );
    assert_eq!(
        node(&after, after.focus).label(),
        node(&before, before.focus).label()
    );
}

/// Back holds keyboard focus when the host says history has run out (Back
/// pressed at its start), so Back stops being a keyboard stop under the
/// focus.
fn back_goes_away_under_focus(cx: &mut SecantDriver) {
    focus_chrome(cx);
    assert_eq!(focused_label(cx), "Back");
    cx.host(|state| state.can_go_back = false);
    take_events();
}

#[test]
fn escape_still_leaves_the_chrome_after_the_focused_control_goes_away() {
    let mut cx = mount();
    back_goes_away_under_focus(&mut cx);
    keys(&mut cx, "escape");
    assert!(
        take_events()
            .iter()
            .any(|event| event.contains("\"chrome_focus_released\""))
    );
}

#[test]
fn tab_still_walks_the_chrome_after_the_focused_control_goes_away() {
    let mut cx = mount();
    back_goes_away_under_focus(&mut cx);
    keys(&mut cx, "tab");
    assert_eq!(focused_label(&mut cx), "Reload");
}

/// ⌘L then Enter on the untouched address goes to that address. The bar
/// lists another space's tab under it, but nothing is armed until a key is.
#[test]
fn enter_on_the_untouched_address_goes_to_it() {
    fn with_a_tab_elsewhere(state: &mut WindowState) {
        seed(state);
        let home = Uuid::from_u128(0x40e);
        BROWSER.with(|browser| {
            let mut browser = browser.borrow_mut();
            let space = Space {
                id: home,
                name: "Home".into(),
                ..browser.spaces[0].clone()
            };
            browser.spaces.push(space);
        });
        let elsewhere = Tab {
            key: tab_key(9),
            space_id: home,
            ..state.tabs[0].clone()
        };
        state.tabs.push(elsewhere);
    }
    let mut cx = SecantDriver::mount_product(with_a_tab_elsewhere);
    cx.push_frame(|frame| frame.open_palette(PaletteMode::Navigate));
    take_events();
    keys(&mut cx, "enter");
    let events = take_events();
    assert!(
        events
            .iter()
            .any(|event| event.contains("\"type\":\"navigate\"") && event.contains(URL)),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|event| event.contains("tab_selected")),
        "{events:?}"
    );
}

/// Settings is chrome like the bars around it: Tab reaches its rows, and an
/// import opened from there gives the keyboard and the pointer back.
#[test]
fn the_import_row_takes_the_keyboard_and_the_pointer_again_after_an_import() {
    const ROW: &str = "Import from Another Browser";
    let mut cx = SecantDriver::mount_product(settings_seed);
    cx.host(|_| {});
    let reach = |cx: &mut SecantDriver| {
        focus_chrome(cx);
        let mut seen = Vec::new();
        for _ in 0..90 {
            let at = focused_label(cx);
            if at == ROW {
                return;
            }
            seen.push(at);
            keys(cx, "tab");
        }
        panic!("Tab never reached the row: {seen:?}");
    };
    reach(&mut cx);
    take_events();
    keys(&mut cx, "enter");
    assert!(take_events().join(" ").contains("onboarding_presented"));
    keys(&mut cx, "escape");
    assert!(take_events().join(" ").contains("onboarding_finished"));
    // On the same row, without another Tab.
    assert_eq!(focused_label(&mut cx), ROW);

    // The pointer: pressed, away with Escape, and back over the row.
    let place = cx.rect_of_key("settings-import-browser");
    let shows_hover = |cx: &mut SecantDriver| {
        let [x, y, w, h] = cx.rect_of_key("settings-import-browser").unwrap();
        cx.mouse(2, x + w / 2., 5., 0, 0, 0);
        let rest = cx.drawn();
        cx.mouse(2, x + w / 2., y + h / 2., 0, 0, 0);
        let over = cx.drawn();
        cx.mouse(2, x + w / 2., 5., 0, 0, 0);
        assert_eq!(rest, cx.drawn());
        rest != over
    };
    cx.chrome_keyboard(false);
    assert!(shows_hover(&mut cx));
    let [x, y, w, h] = cx.rect_of_key("settings-import-browser").unwrap();
    for kind in [2, 0, 1] {
        cx.mouse(kind, x + w / 2., y + h / 2., 0, 0, 1);
    }
    assert!(take_events().join(" ").contains("onboarding_presented"));
    keys(&mut cx, "escape");
    // Where it was, and no control of a page nobody types in is focused.
    assert_eq!(cx.rect_of_key("settings-import-browser"), place);
    assert_ne!(focused_label(&mut cx), ROW);
    assert!(shows_hover(&mut cx));
}

/// [`seed`] with Settings in the active tab.
fn settings_seed(state: &mut WindowState) {
    seed(state);
    state.tabs[1].url = "about:blank#tangent-settings".into();
    state.url_text = "about:blank#tangent-settings".into();
}

fn show_section(state: &mut WindowState, section: SettingsSection) {
    let serial = state.settings_visit.map_or(0, |visit| visit.serial) + 1;
    state.settings_visit = Some(crate::state::SettingsVisit {
        serial,
        section,
        archive_row: false,
    });
}

/// Settings opened, and nobody pressed anything in it yet.
fn on_settings() -> SecantDriver {
    let mut cx = SecantDriver::mount_product(settings_seed);
    cx.host(|_| {});
    cx.page_keyboard(true);
    take_events();
    cx
}

#[test]
fn the_keyboard_on_a_page_tangent_draws_starts_before_its_first_control() {
    let mut cx = on_settings();
    assert_eq!(focused_label(&mut cx), "Settings");
    let start = cx.drawn();
    keys(&mut cx, "tab");
    assert_eq!(focused_label(&mut cx), "General");
    assert_ne!(
        cx.drawn(),
        start,
        "Tab shows where it went, the start doesn't show"
    );
    // Every section is a stop, and Space or Return shows it.
    keys(&mut cx, "tab space");
    assert!(cx.rect_of_key("settings-scroll-search").is_some());
    assert_eq!(focused_label(&mut cx), "Search");
    keys(&mut cx, "tab enter");
    assert!(cx.rect_of_key("settings-scroll-spaces").is_some());
    // The page keeps the keyboard: there is no chrome to leave.
    keys(&mut cx, "escape");
    assert!(
        !take_events()
            .iter()
            .any(|event| event.contains("chrome_focus_released"))
    );
}

#[test]
fn a_page_tangent_draws_keeps_its_place_while_the_keyboard_is_elsewhere() {
    let mut cx = on_settings();
    keys(&mut cx, "tab tab tab");
    let place = focused_label(&mut cx);
    assert_ne!(place, "Settings");
    // F6 into the chrome and out again.
    cx.page_keyboard(false);
    focus_chrome(&mut cx);
    assert_ne!(focused_label(&mut cx), place);
    cx.chrome_keyboard(false);
    cx.page_keyboard(true);
    assert_eq!(focused_label(&mut cx), place);

    // The command bar over it.
    cx.push_frame(|frame| frame.open_palette(PaletteMode::Navigate));
    cx.page_keyboard(false);
    keys(&mut cx, "escape");
    cx.page_keyboard(true);
    cx.dwell(1000);
    assert_eq!(focused_label(&mut cx), place);

    // A press on nothing takes it back to the start.
    let [x, y, w, h] = cx.rect_of_key("settings-header").unwrap();
    for kind in [2, 0, 1] {
        cx.mouse(kind, x + w - 4., y + h - 4., 0, 0, 1);
    }
    assert_eq!(focused_label(&mut cx), "Settings");
}

/// Walks Tab through the page from where the keyboard is, gives the page other
/// widths at each stop, and lists the stops that lost it. Returns how many
/// stops there were too.
fn lost_at_other_widths(cx: &mut SecantDriver, page: &str, lost: &mut Vec<String>) -> usize {
    let at = |cx: &mut SecantDriver| (cx.focused_key(), focused_label(cx));
    let first = at(cx);
    for stops in 1..200 {
        let stop = at(cx);
        for width in [620., 1280., 900., 1280.] {
            cx.resize(width, 800.);
            let now = at(cx);
            if now != stop {
                lost.push(format!("{page} at {width}: {stop:?} -> {now:?}"));
                break;
            }
        }
        cx.resize(1280., 800.);
        if at(cx) != stop && !cx.focus_key(&stop.0) {
            return stops;
        }
        keys(cx, "tab");
        if at(cx) == first {
            return stops;
        }
    }
    panic!("Tab never comes round on {page}");
}

/// A page Tangent draws lays itself out again as its window gets narrower, or
/// as a split takes half of it: the keyboard stays on its control.
#[test]
fn settings_keeps_the_keyboard_at_every_width() {
    let sections = SettingsSection::GROUPS
        .into_iter()
        .flat_map(|(_, sections)| sections)
        .copied();
    let (mut lost, mut stops) = (Vec::new(), 0);
    for section in sections {
        let mut cx = on_settings();
        assert!(cx.focus_key(&format!("settings-nav-{}", section.slug())));
        keys(&mut cx, "space");
        stops += lost_at_other_widths(&mut cx, &format!("{section:?}"), &mut lost);
    }
    assert!(stops > 150, "only {stops} stops");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

#[test]
fn extensions_keeps_the_keyboard_at_every_width() {
    let mut cx = on_settings();
    cx.host(|state| state.tabs[1].url = "about:blank#tangent-extensions".into());
    keys(&mut cx, "tab");
    let mut lost = Vec::new();
    let stops = lost_at_other_widths(&mut cx, "Extensions", &mut lost);
    assert!(stops > 5, "only {stops} stops");
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// The same for a control that was pressed: its focus doesn't show, but Space
/// still goes to it.
#[test]
fn a_pressed_control_keeps_the_keyboard_at_another_width() {
    let mut cx = on_settings();
    let key = "settings-nav-search";
    let [x, y, w, h] = cx.rect_of_key(key).unwrap();
    for kind in [2, 0, 1] {
        cx.mouse(kind, x + w / 2., y + h / 2., 0, 0, 1);
    }
    assert_eq!(cx.focused_key(), key);
    cx.resize(620., 800.);
    assert_eq!(cx.focused_key(), key);
    // A width that changes as the keyboard leaves doesn't bring it back.
    cx.page_keyboard(false);
    cx.resize(1280., 800.);
    assert_eq!(cx.focused_key(), "");
}

#[test]
fn another_page_takes_the_keyboard_at_its_own_start() {
    let mut cx = on_settings();
    keys(&mut cx, "tab tab");
    // Tangent draws the next page too: the host's focus doesn't move.
    cx.host(|state| state.tabs[1].url = "about:blank#tangent-extensions".into());
    assert_eq!(focused_label(&mut cx), "Extensions");
    // A web page has its own keyboard focus.
    cx.host(|state| state.active_tab_id = Some(tab_key(1)));
    cx.page_keyboard(false);
    let after = tree(&mut cx);
    assert_eq!(node(&after, after.focus).role(), Role::Window);
    // The host's word can come before the tab does.
    cx.page_keyboard(true);
    cx.host(|state| state.active_tab_id = Some(tab_key(2)));
    assert_eq!(focused_label(&mut cx), "Extensions");
}

/// Two pages Tangent draws side by side: the keyboard is in the active one.
#[test]
fn the_active_pane_of_a_split_has_the_keyboard() {
    let mut cx = SecantDriver::mount_product(|state| {
        settings_seed(state);
        state.tabs[0].url = "about:blank#tangent-extensions".into();
        for tab in &mut state.tabs[..2] {
            tab.split_group = 1;
        }
        state.page_panes = crate::devtools_dock::PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            ..Default::default()
        };
    });
    cx.host(|_| {});
    assert!(cx.read(|state| state.split_panes().is_some()));
    cx.page_keyboard(true);
    assert_eq!(focused_label(&mut cx), "Settings");
    keys(&mut cx, "tab");
    assert_eq!(focused_label(&mut cx), "General");
    cx.host(|state| state.active_tab_id = Some(tab_key(1)));
    assert_eq!(focused_label(&mut cx), "Extensions");
}

/// A web page (tab 1, the active one) beside Settings (tab 2).
fn beside_settings() -> SecantDriver {
    let mut cx = SecantDriver::mount_product(|state| {
        settings_seed(state);
        for tab in &mut state.tabs[..2] {
            tab.split_group = 1;
        }
        state.active_tab_id = Some(tab_key(1));
        state.page_panes = crate::devtools_dock::PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            ..Default::default()
        };
    });
    cx.host(|_| {});
    take_events();
    cx
}

fn press_at(cx: &mut SecantDriver, kinds: &[u32], x: f32, y: f32, button: u32) -> usize {
    for &kind in kinds {
        cx.mouse(kind, x, y, button, 0, 1);
    }
    take_events()
        .iter()
        .filter(|event| event.contains("\"tab_selected\""))
        .count()
}

fn middle(cx: &mut SecantDriver, key: &str) -> (f32, f32) {
    let [x, y, w, h] = cx.rect_of_key(key).unwrap_or_else(|| panic!("no {key}"));
    (x + w / 2., y + h / 2.)
}

/// One click in the inactive half shows the section and makes the half the
/// active one, and the keyboard is on what was pressed.
#[test]
fn a_press_in_the_inactive_half_acts_and_selects_its_tab() {
    let mut cx = beside_settings();
    let (x, y) = middle(&mut cx, "settings-nav-search");
    cx.mouse(2, x, y, 0, 0, 0);
    assert_eq!(
        take_events()
            .iter()
            .filter(|event| event.contains("tab_selected"))
            .count(),
        0,
        "the pointer over it selects nothing"
    );
    cx.mouse(0, x, y, 0, 0, 1);
    let events = take_events();
    let selected: Vec<_> = events
        .iter()
        .filter(|event| event.contains("\"tab_selected\""))
        .collect();
    assert_eq!(selected.len(), 1, "{events:?}");
    assert!(
        selected[0].contains(&Uuid::from_u128(2).to_string()),
        "{selected:?}"
    );
    // The host selects the tab while the button is still down.
    cx.host(|state| state.active_tab_id = Some(tab_key(2)));
    cx.page_keyboard(true);
    assert_eq!(press_at(&mut cx, &[1], x, y, 0), 0);
    assert!(
        cx.rect_of_key("settings-scroll-search").is_some(),
        "the press did what it says"
    );
    assert_eq!(focused_label(&mut cx), "Search");
    // The active half has nothing to select.
    let (x, y) = middle(&mut cx, "settings-nav-spaces");
    assert_eq!(press_at(&mut cx, &[2, 0, 1], x, y, 0), 0);
    assert!(cx.rect_of_key("settings-scroll-spaces").is_some());
}

/// Any part of the page and any button; not the other half, the wheel, or a
/// surface drawn over the page. The keyboard goes to the page's start.
#[test]
fn only_a_press_on_the_inactive_half_itself_selects_it() {
    let mut cx = beside_settings();
    let page = |cx: &mut SecantDriver| cx.rect_of_key(super::secant_settings::PANEL).unwrap();
    for button in [0, 1, 2] {
        for (across, down) in [
            (0.02, 0.98),
            (0.5, 0.5),
            (0.98, 0.5),
            (0.5, 0.98),
            (0.98, 0.02),
            (0.02, 0.02),
        ] {
            // A press can land on a setting that moves the page.
            let [x, y, w, h] = page(&mut cx);
            assert_eq!(
                press_at(&mut cx, &[2, 0, 1], x + w * across, y + h * down, button),
                1,
                "button {button} at {across}, {down}"
            );
        }
    }
    let [x, y, w, h] = page(&mut cx);
    for (kind, dy) in [(5, 0.), (3, -40.), (6, 0.)] {
        cx.scroll(kind, x + w / 2., y + h / 2., 0., dy);
    }
    assert_eq!(
        press_at(&mut cx, &[2, 4], x + w / 2., y + h / 2., 0),
        0,
        "the wheel and the pointer"
    );
    assert_eq!(
        press_at(&mut cx, &[2, 0, 1], x - w / 2., y + h / 2., 0),
        0,
        "the web page's half"
    );
    cx.push_frame(|frame| frame.open_palette(PaletteMode::Navigate));
    let (px, py) = middle(&mut cx, "palette");
    assert!(px > x - w, "the command bar is over the pages");
    assert_eq!(
        press_at(&mut cx, &[2, 0, 1], px.max(x + 4.), py, 0),
        0,
        "the command bar over it"
    );
}

/// Each window's press is its own: the other's split stays as it is.
#[test]
fn a_press_in_one_windows_half_leaves_the_other_window() {
    let (mut one, mut two) = (beside_settings(), beside_settings());
    let (x, y) = middle(&mut one, "settings-nav-search");
    assert_eq!(press_at(&mut one, &[2, 0], x, y, 0), 1);
    one.host(|state| state.active_tab_id = Some(tab_key(2)));
    one.page_keyboard(true);
    press_at(&mut one, &[1], x, y, 0);
    assert!(one.rect_of_key("settings-scroll-search").is_some());
    assert!(two.rect_of_key("settings-scroll-search").is_none());
    assert!(two.read(|state| state.active_tab_id == Some(tab_key(1))));
    assert_eq!(
        press_at(&mut two, &[2, 0, 1], x, y, 0),
        1,
        "it still has its own inactive half"
    );
    assert_eq!(press_at(&mut one, &[2, 0, 1], x, y, 0), 0);
}

/// uBlock Origin fetches filter lists by itself and tells nobody, so the host
/// is asked for them each time Settings begins to show them.
#[test]
fn settings_asks_for_the_filter_lists_as_it_shows_them() {
    let mut cx = SecantDriver::mount_product(settings_seed);
    let asked = |cx: &mut SecantDriver, push: fn(&mut WindowState)| {
        cx.host(push);
        take_events()
            .iter()
            .filter(|event| event.contains("adblock_refresh"))
            .count()
    };
    assert_eq!(asked(&mut cx, |_| {}), 0, "another section shows");
    assert_eq!(
        asked(&mut cx, |state| show_section(
            state,
            SettingsSection::AdBlocker
        )),
        1
    );
    assert_eq!(asked(&mut cx, |_| {}), 0, "they still show");
    assert_eq!(
        asked(&mut cx, |state| state.active_tab_id = Some(tab_key(1))),
        0
    );
    assert_eq!(
        asked(&mut cx, |state| state.active_tab_id = Some(tab_key(2))),
        1,
        "back on the tab"
    );
}
