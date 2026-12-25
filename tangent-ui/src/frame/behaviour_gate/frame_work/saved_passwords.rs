//! The page of saved passwords in the product's window: what it costs, and
//! what a long list keeps for the keyboard and for assistive technology.

use super::*;
use crate::frame::secant_saved_data::Model;

/// A long list of saved logins costs what shows of it, when it opens and when
/// another part of the window changes.
#[test]
fn a_long_list_of_saved_passwords_costs_what_shows_of_it() {
    let built = |cost: &Cost| cost.most(|work| work.built);
    let work = |n: usize| {
        let mut window = Window::new();
        let opened = window.push(|state| {
            let mut row = tab(91, "Passwords");
            row.url = "tangent://passwords".into();
            state.tabs.push(row);
            state.active_tab_id = Some(key(91));
            state.url_text = "tangent://passwords".into();
            state.saved_data = Some(Rc::new(model(n, None)));
        });
        let title = window.push(|state| {
            let mut tabs = state.tabs.iter_mut();
            tabs.find(|row| row.key == key(22)).unwrap().title = "Progress".into();
        });
        (built(&opened), built(&title))
    };
    let (short, long) = (work(300), work(5000));
    assert!(long.0 < 2 * short.0, "to open: {short:?} then {long:?}");
    assert!(long.1 < 2 * short.1, "to follow: {short:?} then {long:?}");
}

/// `n` logins, `site-0.example` and on, with the password of one on show.
fn model(n: usize, password_of: Option<usize>) -> Model {
    let rows: Vec<_> = (0..n)
        .map(|i| serde_json::json!({"title": format!("site-{i}.example"), "detail": format!("person-{i}")}))
        .collect();
    let mut model: Model = serde_json::from_value(serde_json::json!({
        "token": "t", "category": "passwords", "status": "ready", "rows": rows, "selected": password_of,
    }))
    .unwrap();
    model.reveal = password_of.map(|_| secant::Bitmap::from_png(icon(0).unwrap().bytes()).unwrap());
    model
}

/// The product's window on `n` saved logins, `site-0.example` and on.
fn logins(n: usize) -> SecantDriver {
    let mut driver = SecantDriver::mount_product(page_seed);
    {
        let mut state = driver.state.borrow_mut();
        let mut row = tab(91, "Passwords");
        row.url = "tangent://passwords".into();
        state.tabs.push(row);
        state.active_tab_id = Some(key(91));
        state.url_text = "tangent://passwords".into();
    }
    show(&mut driver, n, None);
    driver
}

/// The host's push of the logins.
fn show(driver: &mut SecantDriver, n: usize, password_of: Option<usize>) {
    driver.state.borrow_mut().saved_data = Some(Rc::new(model(n, password_of)));
    driver.settle();
}

const LIST_KEY: &str = "saved-data-results";

fn scroll(driver: &mut SecantDriver, rows: f32) {
    let [x, y, ..] = driver.rect_of_key(LIST_KEY).unwrap();
    driver.scroll(9, x + 40.0, y + 40.0, 0.0, -68.0 * rows);
}

/// Row `index` is entirely inside the list.
fn in_sight(driver: &mut SecantDriver, index: usize) -> bool {
    let [_, top, _, height] = driver.rect_of_key(LIST_KEY).unwrap();
    driver
        .rect_of_key(&format!("saved-entry-{index}"))
        .is_some_and(|[_, y, _, h]| y >= top - 0.5 && y + h <= top + height + 0.5)
}

/// The logins the accessibility tree names, each with where it is.
fn named(driver: &mut SecantDriver) -> Vec<(String, f64)> {
    let tree = driver.tree();
    let logins = tree.nodes.iter().filter(|(_, node)| {
        node.role() == Role::Button
            && node
                .label()
                .is_some_and(|label| label.starts_with("Open site-"))
    });
    logins
        .map(|(_, node)| {
            assert!(node.supports_action(secant::a11y::accesskit::Action::Click));
            assert!(node.supports_action(secant::a11y::accesskit::Action::Focus));
            (node.label().unwrap().to_string(), node.bounds().unwrap().y0)
        })
        .collect()
}

/// VoiceOver counts and reaches every login, wherever the list is, though
/// most of them are only named. It asks for the tree on its own, so that is
/// enough: the system's setting is read only when a window comes to the front.
#[test]
fn whoever_reads_the_tree_finds_every_login() {
    use crate::frame::ASSISTIVE_NAVIGATION;
    const LOGINS: usize = 400;
    let mut driver = logins(LOGINS);
    assert!(named(&mut driver).len() < 60, "nobody asked yet");
    let ask: [fn(&SecantDriver); 2] = [
        |driver| driver.root.borrow().ask_for_tree(),
        |_| ASSISTIVE_NAVIGATION.set(true),
    ];
    for ask in ask {
        let mut driver = logins(LOGINS);
        ask(&driver);
        driver.settle();
        for (rows, first) in [(0.0, 0), (150.0, 150), (1000.0, LOGINS - 1)] {
            scroll(&mut driver, rows);
            assert!(
                in_sight(&mut driver, first) || in_sight(&mut driver, first + 1),
                "{first}"
            );
            let named = named(&mut driver);
            assert_eq!(named.len(), LOGINS);
            for (index, (name, y)) in named.iter().enumerate() {
                assert_eq!(name, &format!("Open site-{index}.example"));
                assert_eq!((y - named[0].1).round(), 68.0 * index as f64, "{name}");
            }
        }
        // From the end: one far out of sight is pressed, another focused.
        driver.a11y_click(Role::Button, "Open site-20.example");
        assert!(
            driver
                .a11y()
                .named(Role::Button, "Show password for site-20.example")
                .is_some()
        );
        driver.a11y_focus(Role::Button, "Open site-140.example");
        assert!(in_sight(&mut driver, 140));
        ASSISTIVE_NAVIGATION.set(false);
    }
}

/// The password on show belongs to one login. Whatever is chosen, scrolled or
/// searched while the host has yet to take it back, no other login shows it.
#[test]
fn a_shown_password_stays_with_its_login() {
    let mut driver = logins(400);
    let shown_for = |driver: &mut SecantDriver, what: &str| {
        let a11y = driver.a11y();
        let of = |verb: &str| {
            (0..400)
                .filter(|i| {
                    a11y.named(
                        Role::Button,
                        &format!("{verb} password for site-{i}.example"),
                    )
                    .is_some()
                })
                .collect::<Vec<_>>()
        };
        let (hide, show) = (of("Hide"), of("Show"));
        assert_eq!(hide.len() + show.len(), 1, "{what}: one login is open");
        assert!(hide.is_empty() || hide == [5], "{what}: {hide:?}");
        (hide, show)
    };
    let press = |driver: &mut SecantDriver, name: &str| {
        let (x, y) = driver
            .root
            .borrow_mut()
            .ui()
            .find_label(name)
            .unwrap_or_else(|| panic!("no {name}"));
        driver.mouse(0, x, y, 0, 0, 1);
        driver.mouse(1, x, y, 0, 0, 1);
    };
    driver.chrome_keyboard(true);
    press(&mut driver, "Open site-5.example");
    show(&mut driver, 400, Some(5));
    assert_eq!(shown_for(&mut driver, "shown").0, [5]);
    // Its row leaves the view and comes back.
    scroll(&mut driver, 200.0);
    assert!(!in_sight(&mut driver, 5));
    assert_eq!(shown_for(&mut driver, "scrolled away").0, [5]);
    press(&mut driver, "Open site-202.example");
    assert_eq!(shown_for(&mut driver, "another login").1, [202]);
    scroll(&mut driver, -400.0);
    assert_eq!(shown_for(&mut driver, "back at the top").1, [202]);
    for (what, press, open) in [
        ("search", "2", 2),
        ("next", "down", 12),
        ("next", "down", 20),
        ("before", "up", 12),
        ("all", "backspace", 0),
    ] {
        // The window's next frame takes the keyboard from the page's controls.
        let search = "saved-data-field-query";
        assert!(driver.root.borrow_mut().ui().focus_key(search));
        driver.key(&Keystroke::parse(press));
        assert_eq!(shown_for(&mut driver, what).1, [open], "{what}");
    }
    // Taken back, it's gone from its own login too.
    show(&mut driver, 400, None);
    press(&mut driver, "Open site-5.example");
    assert_eq!(shown_for(&mut driver, "taken back").1, [5]);
}
