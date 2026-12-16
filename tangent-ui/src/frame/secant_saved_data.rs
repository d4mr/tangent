//! Saved data lives in the displayed profile. Only the native controller can
//! issue an unlock or resolve an entry. This window receives display metadata
//! and, briefly, a rendered password. No password enters Secant's text tree.
use super::secant_about::{
    Craft, Mark, PANEL_RADIUS, Weight, button_label, card, centered, ico, mark, push_button,
    raised, recessed, rule,
};
use super::secant_sidebar::{Host, RootRequest};
use secant::prelude::*;
use secant_kit::{Kit, Material};
use serde::Deserialize;
use std::rc::Rc;

pub(crate) const PANEL: &str = "saved-data-sheet";
pub(crate) const BACKDROP: &str = "saved-data-backdrop";
const SEARCH: &str = "saved-data-query";
const SECTIONS: [(&str, &str, &str); 3] = [
    ("passwords", "Passwords", "key"),
    ("addresses", "Addresses", "map-pin"),
    ("payments", "Payments", "credit-card"),
];

#[derive(Deserialize, PartialEq)]
struct Entry {
    title: String,
    detail: String,
    #[serde(default)]
    extra: String,
    #[serde(default)]
    bank: bool,
}

#[derive(Deserialize, PartialEq)]
pub(crate) struct Model {
    token: String,
    category: String,
    status: String,
    #[serde(default)]
    rows: Vec<Entry>,
    #[serde(default)]
    selected: Option<usize>,
    #[serde(skip)]
    pub(crate) reveal: Option<Bitmap>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedData")
            .field("category", &self.category)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Model {
    fn send(&self, host: &Rc<Host>, action: &str) -> impl Fn(&mut Act) + 'static {
        let host = host.clone();
        let value = format!("{}/{}", self.token, action);
        move |_| {
            host.request(RootRequest::BrowserSettingAction {
                key: "saved_data_action".into(),
                value: value.clone(),
            })
        }
    }

    pub(super) fn dismiss(&self, host: &Rc<Host>) -> impl Fn(&mut Act) + 'static {
        let close = self.send(host, "close");
        move |act| {
            act.blur();
            close(act);
        }
    }
}

fn segments(c: &Craft, m: &Model, host: &Rc<Host>, compact: bool) -> El {
    let mut tabs = recessed(
        row()
            .fill_width()
            .padding(3.)
            .gap(3.)
            .radius(12.)
            .squircle(),
        c,
    );
    for (key, label, symbol) in SECTIONS {
        let active = key == m.category;
        let mut tab = row()
            .grow()
            .basis(0.)
            .height(32.)
            .gap(6.)
            .radius(9.)
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::Button)
            .label(label)
            .selected(active);
        if !compact {
            tab = tab.child(ico(
                symbol,
                15.,
                if active { Ink::Primary } else { Ink::Quiet },
            ));
        }
        tab = tab.child(
            text(label)
                .font_size(if compact { 11. } else { 12.5 })
                .weight(550.)
                .ink(if active { Ink::Primary } else { Ink::Quiet }),
        );
        let wash = c.wash;
        tabs = tabs.child(if active {
            raised(tab, c)
        } else {
            tab.cursor(Cursor::Pointer)
                .hover(move |s| s.fill(wash.hover))
                .press_scale(0.975)
                .animate_look(motion::SNAPPY)
                .on_press(m.send(host, key))
        });
    }
    tabs
}

fn message(c: &Craft, m: &Model, host: &Rc<Host>, filtering: bool) -> El {
    let (symbol, title, hint, action) = match m.status.as_str() {
        "locked" => (
            "lock-key",
            "Passwords are locked",
            "Verify your identity with your fingerprint or device screen lock.",
            Some(("Unlock Passwords", "unlock")),
        ),
        "denied" => (
            "lock-key",
            "Passwords are still locked",
            "Verification didn’t finish. Try again when you’re ready.",
            Some(("Try Again", "unlock")),
        ),
        "unsupported" => (
            "lock-simple",
            "Device unlock unavailable",
            "Passwords stay locked until a supported device screen lock is available.",
            None,
        ),
        "checking" => (
            "fingerprint",
            "Waiting for device unlock",
            "Continue in the system prompt.",
            None,
        ),
        "loading" => (
            "address-book",
            "Loading saved data…",
            "Reading from the active profile.",
            None,
        ),
        "unavailable" => (
            "lock-simple",
            "Saved data unavailable",
            "This profile may still be loading.",
            Some(("Retry", "retry")),
        ),
        _ if filtering => (
            "magnifying-glass",
            "No matches",
            "Try a different name or clear your search.",
            None,
        ),
        _ if m.category == "passwords" => (
            "key",
            "No saved passwords",
            "Save a login the next time you sign in to a website.",
            None,
        ),
        _ if m.category == "addresses" => (
            "map-pin",
            "No saved addresses",
            "Add a mailing address or contact to fill forms faster.",
            None,
        ),
        _ => (
            "wallet",
            "No payment methods",
            "Add a card or bank account to use at checkout.",
            None,
        ),
    };
    let mut content = column()
        .fill_width()
        .gap(10.)
        .align(Align::Center)
        .child(
            raised(
                row()
                    .size(48., 48.)
                    .radius(15.)
                    .squircle()
                    .justify(Justify::Center)
                    .align(Align::Center),
                c,
            )
            .child(ico(symbol, 24., Ink::Primary)),
        )
        .child(text(title).font_size(17.).weight(600.).ink(Ink::Primary))
        .child(text(hint).wrap().font_size(12.5).ink(Ink::Quiet));
    if let Some((label, command)) = action {
        content = content.child(
            push_button(
                c,
                Weight::Raised,
                34.,
                row()
                    .gap(7.)
                    .align(Align::Center)
                    .child(ico("fingerprint", 16., Ink::Primary))
                    .child(button_label(label)),
            )
            .margin_sides([0., 5., 0., 0.])
            .label(label)
            .on_press(m.send(host, command)),
        );
    }
    column()
        .grow()
        .fill_width()
        .min_height(0.)
        .scroll()
        .justify(Justify::Center)
        .child(content)
}

fn entries(cx: &mut Cx, c: &Craft, m: &Model, host: &Rc<Host>) -> El {
    let query = cx.state("query", String::new);
    let filter = query.get(cx).trim().to_lowercase();
    let search = recessed(
        row()
            .fill_width()
            .height(36.)
            .padding_xy(12., 0.)
            .gap(8.)
            .radius(10.)
            .align(Align::Center)
            .on_press(|act| act.focus_key(SEARCH)),
        c,
    )
    .child(ico("magnifying-glass", 16., Ink::Quiet))
    .child(
        field(query)
            .key(SEARCH)
            .grow()
            .min_width(0.)
            .font_size(13.)
            .focus_ring(false)
            .label("Search saved data")
            .placeholder(match m.category.as_str() {
                "passwords" => "Search sites or usernames",
                "addresses" => "Search names, addresses or contacts",
                _ => "Search cards or accounts",
            }),
    );
    let mut list = card(c);
    let mut matches = 0;
    for (index, item) in m.rows.iter().enumerate() {
        if !filter.is_empty()
            && ![&item.title, &item.detail, &item.extra]
                .iter()
                .any(|s| s.to_lowercase().contains(&filter))
        {
            continue;
        }
        if matches > 0 {
            list = list.child(rule(c, 55.));
        }
        matches += 1;
        let login = m.category == "passwords";
        let selected = m.selected == Some(index);
        let icon = if login {
            "key"
        } else if item.bank {
            "bank"
        } else if m.category == "payments" {
            "credit-card"
        } else {
            "map-pin"
        };
        let mut labels = column().grow().min_width(0.).gap(3.).child(
            text(item.title.clone())
                .weight(550.)
                .font_size(13.5)
                .ink(Ink::Primary)
                .truncate(),
        );
        for detail in [&item.detail, &item.extra] {
            if !detail.is_empty() {
                labels = labels.child(text(detail.clone()).font_size(12.).ink(Ink::Quiet).wrap());
            }
        }
        let mut line = row()
            .key(format!("saved-entry-{index}"))
            .fill_width()
            .padding_xy(12., 12.)
            .gap(11.)
            .align(Align::Center)
            .child(
                raised(
                    row()
                        .size(32., 32.)
                        .radius(10.)
                        .squircle()
                        .justify(Justify::Center)
                        .align(Align::Center),
                    c,
                )
                .child(ico(icon, 16., Ink::Quiet)),
            )
            .child(labels);
        if login {
            let (label, action) = if selected {
                ("Hide password", "hide".to_string())
            } else {
                ("Show password", format!("show/{index}"))
            };
            line = line.child(
                push_button(
                    c,
                    Weight::Quiet,
                    29.,
                    ico(
                        if selected { "eye-slash" } else { "eye" },
                        16.,
                        Ink::Primary,
                    ),
                )
                .label(format!("{label} for {}", item.title))
                .on_press(m.send(host, &action)),
            );
        }
        list = list.child(line);
        if selected && let Some(bitmap) = &m.reveal {
            // A fixed dark well provides contrast in either appearance.
            list = list.child(
                row()
                    .margin_sides([12., 0., 12., 12.])
                    .height(36.)
                    .radius(9.)
                    .clip()
                    .align(Align::Center)
                    .padding_xy(10., 0.)
                    .fill(Paint::rgb8(31, 32, 40))
                    .child(
                        image(bitmap)
                            .grow()
                            .height(24.)
                            .fit(secant::paint::Fit::Contain)
                            .decorative(),
                    ),
            );
        }
    }
    let results = if matches == 0 {
        message(c, m, host, true)
    } else {
        column()
            .key("saved-data-results")
            .fill_width()
            .grow()
            .min_height(0.)
            .scroll()
            .child(list)
    };
    column()
        .fill_width()
        .grow()
        .min_height(0.)
        .gap(12.)
        .child(search)
        .child(results)
}

pub(super) fn element(cx: &mut Cx, m: &Model, host: &Rc<Host>, w: f32, h: f32) -> El {
    let c = Craft::of(cx.theme());
    let width = (w - 28.).clamp(260., 500.);
    let compact = width < 412.;
    let ready = m.status == "ready";
    let passwords = m.category == "passwords";
    let title = match m.category.as_str() {
        "passwords" => "Saved Passwords",
        "addresses" => "Saved Addresses",
        _ => "Payment Methods",
    };
    let detail = match (ready, passwords) {
        (true, true) => "Locks after one minute or when you leave this window",
        (true, false) if m.category == "payments" => "Only the last digits are shown",
        _ => "For the active profile",
    };
    let close = push_button(&c, Weight::Quiet, 26., mark(Mark::Close, 12., Ink::Quiet))
        .label("Close saved data")
        .on_press(m.dismiss(host));
    let header = row()
        .fill_width()
        .align(Align::Center)
        .gap(10.)
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(4.)
                .child(text(title).font_size(20.).weight(625.).ink(Ink::Primary))
                .child(text(detail).font_size(12.).ink(Ink::Quiet).wrap()),
        )
        .child(close);
    let body = if ready && !m.rows.is_empty() {
        cx.component(&m.token, |cx| entries(cx, &c, m, host))
    } else {
        message(&c, m, host, false)
    };
    let mut sheet = column()
        .key(PANEL)
        .width(width)
        .height((h - 32.).clamp(260., if ready { 506. } else { 368. }))
        .gap(15.)
        .padding(if compact { 14. } else { 20. })
        .radius(PANEL_RADIUS)
        .squircle()
        .clip()
        .material(cx, Material::Thick)
        .floating(cx, 5)
        .role(Role::Dialog)
        .label(title)
        .child(header)
        .child(segments(&c, m, host, compact))
        .child(body);
    if ready {
        let edit = match m.category.as_str() {
            "passwords" => "Manage Passwords",
            "addresses" => "Edit Addresses",
            _ => "Edit Payment Methods",
        };
        let mut footer = row()
            .fill_width()
            .align(Align::Center)
            .gap(8.)
            .child(
                push_button(&c, Weight::Quiet, 32., button_label(edit))
                    .label(edit)
                    .on_press(m.send(host, "manage")),
            )
            .child(el().grow());
        if passwords {
            footer = footer.child(
                push_button(&c, Weight::Raised, 32., button_label("Lock"))
                    .label("Lock passwords")
                    .on_press(m.send(host, "lock")),
            );
        }
        sheet = sheet.child(footer);
    }
    stack()
        .fill_width()
        .fill_height()
        .child(
            el().key(BACKDROP)
                .inset(0.)
                .fill(Paint::black(if c.dark { 0.36 } else { 0.18 }))
                .on_press_down(m.dismiss(host)),
        )
        .child(centered(sheet))
}

#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, over_wallpaper, snapshot, themes};
    use super::*;

    fn sample(category: &str, status: &str) -> Model {
        let rows = match category {
            "addresses" => vec![
                ("Ada Example", "123 Test Street", "ada@example.test"),
                ("Studio", "124 Test Street", ""),
            ],
            "payments" => vec![
                ("Visa •••• 1542", "Expires 09/30", ""),
                ("Mastercard •••• 0601", "Expires 05/29", ""),
            ],
            _ => vec![
                ("example.org", "ada@example.org", ""),
                ("example.test", "work@example.test", ""),
                ("shop.example", "personal", ""),
            ],
        };
        Model {
            token: "fixture".into(),
            category: category.into(),
            status: status.into(),
            selected: None,
            reveal: None,
            rows: if status == "ready" {
                rows.into_iter()
                    .map(|(a, b, c)| Entry {
                        title: a.into(),
                        detail: b.into(),
                        extra: c.into(),
                        bank: false,
                    })
                    .collect()
            } else {
                vec![]
            },
        }
    }

    fn build(spec: ThemeSpec, model: Model, size: (f32, f32)) -> (Ui, Rc<Host>) {
        let host = host();
        let sink = host.clone();
        let dark = spec.appearance == Appearance::Dark;
        let mut ui = super::super::brand::ui(spec, move |cx| {
            over_wallpaper(dark, element(cx, &model, &sink, size.0, size.1))
        });
        ui.frame_at(size.0, size.1, 1.);
        (ui, host)
    }

    #[test]
    fn locked_and_unavailable_states_have_no_login_actions() {
        for (name, spec) in themes() {
            for state in ["locked", "checking", "unsupported", "denied", "unavailable"] {
                let (ui, _) = build(spec.clone(), sample("passwords", state), (390., 580.));
                assert!(
                    ui.diagnostics().is_empty(),
                    "{name} {state} {:?}",
                    ui.diagnostics()
                );
                assert!(ui.find_label("Manage Passwords").is_none());
                assert!(ui.find_label("Show password for example.org").is_none());
                assert_eq!(
                    ui.find_label("Unlock Passwords").is_some(),
                    state == "locked"
                );
            }
        }
    }

    #[test]
    fn actions_are_bound_to_the_issued_view_and_do_not_send_row_data() {
        for (category, status, label, action) in [
            ("passwords", "locked", "Unlock Passwords", "unlock"),
            (
                "passwords",
                "ready",
                "Show password for example.org",
                "show/0",
            ),
            ("passwords", "ready", "Lock passwords", "lock"),
            ("addresses", "ready", "Edit Addresses", "manage"),
            ("payments", "ready", "Passwords", "passwords"),
            ("payments", "ready", "Close saved data", "close"),
        ] {
            let (mut ui, host) = build(
                themes().next().unwrap().1,
                sample(category, status),
                (820., 620.),
            );
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
            let (x, y) = ui
                .find_label(label)
                .unwrap_or_else(|| panic!("missing {label}"));
            ui.input(Input::PointerMove { x, y });
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.frame_at(820., 620., 1.2);
            assert_eq!(
                host.take_requests(),
                vec![RootRequest::BrowserSettingAction {
                    key: "saved_data_action".into(),
                    value: format!("fixture/{action}")
                }],
                "{label}"
            );
        }
    }

    #[test]
    #[ignore = "writes synthetic Secant panel previews"]
    fn saved_data_pngs() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (name, spec) in themes().take(2) {
            for (category, status) in [
                ("passwords", "locked"),
                ("passwords", "ready"),
                ("addresses", "ready"),
                ("payments", "ready"),
            ] {
                let size = (650., 580.);
                let (ui, _) = build(spec.clone(), sample(category, status), size);
                snapshot(
                    &mut gpu,
                    &ui,
                    size,
                    &format!("saved-{name}-{category}-{status}"),
                );
            }
        }
    }
}
