//! Saved data lives in the displayed profile. Only the native controller can
//! issue an unlock or resolve an entry. This window receives display metadata
//! and, briefly, a rendered password. No password enters Secant's text tree.
use super::secant_about::{
    Craft, Mark, PANEL_RADIUS, Weight, button_label, card, emblem, ico, mark, push_button, raised,
    recessed, rule,
};
use super::secant_sidebar::{Host, RootRequest};
use secant::prelude::*;
use secant_kit::{Kit, Material};
use serde::Deserialize;
use std::rc::Rc;

pub(crate) const PANEL: &str = "saved-data-page";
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

fn navigation(cx: &Cx, c: &Craft, m: &Model, host: &Rc<Host>) -> El {
    let mut rail = column()
        .width(202.)
        .fill_height()
        .padding_xy(14., 24.)
        .gap(5.)
        .fill(super::secant_settings::rail_tint(c.dark))
        .hairline_sides([false, true, false, false], c.rule())
        .role(Role::TabList)
        .label("Autofill sections")
        .child(
            row()
                .fill_width()
                .height(40.)
                .padding_xy(10., 0.)
                .gap(10.)
                .align(Align::Center)
                .child(emblem(cx, 23.))
                .child(
                    text("Autofill")
                        .font_size(16.)
                        .weight(650.)
                        .ink(Ink::Primary),
                ),
        )
        .child(el().height(10.));
    for (key, title, symbol) in SECTIONS {
        let active = key == m.category;
        let ink = if active { Ink::Primary } else { Ink::Quiet };
        let tab = row()
            .fill_width()
            .height(38.)
            .gap(11.)
            .padding_xy(11., 0.)
            .radius(9.)
            .squircle()
            .align(Align::Center)
            .role(Role::Tab)
            .selected(active)
            .label(title)
            .child(ico(symbol, 17., ink))
            .child(text(title).font_size(13.5).weight(550.).ink(ink));
        let wash = c.wash;
        rail = rail.child(if active {
            raised(tab, c)
        } else {
            tab.cursor(Cursor::Pointer)
                .hover(move |s| s.fill(wash.hover))
                .animate_look(motion::SNAPPY)
                .on_press(m.send(host, key))
        });
    }
    rail
}

fn symbol(m: &Model, item: &Entry) -> &'static str {
    match m.category.as_str() {
        "passwords" => "key",
        "addresses" => "map-pin",
        _ if item.bank => "bank",
        _ => "credit-card",
    }
}

fn details(c: &Craft, m: &Model, host: &Rc<Host>, index: usize) -> El {
    let item = &m.rows[index];
    let login = m.category == "passwords";
    let label = match m.category.as_str() {
        "passwords" => "Username",
        "addresses" => "Address",
        _ if item.bank => "Account type",
        _ => "Expiration",
    };
    let mut facts = card(c);
    let mut count = 0;
    for (name, value) in [(label, &item.detail), ("Contact", &item.extra)] {
        if value.is_empty() {
            continue;
        }
        if count > 0 {
            facts = facts.child(rule(c, 18.));
        }
        count += 1;
        facts = facts.child(
            column()
                .fill_width()
                .padding_xy(18., 16.)
                .gap(5.)
                .child(text(name).font_size(12.5).ink(Ink::Quiet))
                .child(
                    text(value.clone())
                        .font_size(15.)
                        .line_height(1.45)
                        .ink(Ink::Primary)
                        .wrap(),
                ),
        );
    }
    if login {
        let shown = m.reveal.as_ref().filter(|_| m.selected == Some(index));
        let (name, icon, action) = if shown.is_some() {
            ("Hide password", "eye-slash", "hide".into())
        } else {
            ("Show password", "eye", format!("show/{index}"))
        };
        let value = if let Some(bitmap) = shown {
            row()
                .fill_width()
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
                )
        } else {
            text("••••••••••••")
                .font_size(15.)
                .ink(Ink::Primary)
                .truncate()
                .into()
        };
        facts = facts.child(rule(c, 18.)).child(
            row()
                .fill_width()
                .padding_xy(18., 16.)
                .align(Align::Center)
                .gap(12.)
                .child(
                    column()
                        .grow()
                        .min_width(0.)
                        .gap(5.)
                        .child(text("Password").font_size(12.5).ink(Ink::Quiet))
                        .child(value),
                )
                .child(
                    push_button(c, Weight::Raised, 34., ico(icon, 18., Ink::Primary))
                        .label(format!("{name} for {}", item.title))
                        .on_press(m.send(host, &action)),
                ),
        );
    }
    let mut detail = column()
        .key(format!("saved-detail-{index}"))
        .grow()
        .min_width(0.)
        .fill_height()
        .align(Align::Center)
        .scroll()
        .child(
            column()
                .fill_width()
                .gap(18.)
                .child(
                    row()
                        .fill_width()
                        .gap(14.)
                        .align(Align::Center)
                        .child(
                            raised(
                                row()
                                    .size(46., 46.)
                                    .radius(14.)
                                    .squircle()
                                    .align(Align::Center)
                                    .justify(Justify::Center),
                                c,
                            )
                            .child(ico(
                                symbol(m, item),
                                23.,
                                Ink::Primary,
                            )),
                        )
                        .child(
                            text(item.title.clone())
                                .font_size(21.)
                                .weight(625.)
                                .letter_spacing(-0.35)
                                .ink(Ink::Primary)
                                .wrap()
                                .grow()
                                .min_width(0.),
                        ),
                )
                .child(facts),
        );
    if login || m.category == "payments" {
        let hint = if login {
            "Revealed passwords hide after 15 seconds."
        } else {
            "Only the last digits are shown."
        };
        detail = detail.child(
            row()
                .fill_width()
                .padding_xy(2., 14.)
                .gap(7.)
                .align(Align::Center)
                .child(ico("lock-simple", 14., Ink::Quiet))
                .child(
                    text(hint)
                        .font_size(12.5)
                        .ink(Ink::Quiet)
                        .wrap()
                        .grow()
                        .min_width(0.),
                ),
        );
    }
    detail
}

fn entries(cx: &mut Cx, c: &Craft, m: &Model, host: &Rc<Host>, width: f32) -> El {
    let split = width >= 655.;
    let query = cx.state("query", String::new);
    let choice = cx.state("choice", || m.selected);
    // Keep the query and selection mounted through a second device prompt.
    if m.status == "checking" {
        return message(c, m, host, false);
    }
    let filter = query.get(cx).trim().to_lowercase();
    let results: Vec<_> = m
        .rows
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            (filter.is_empty()
                || [&item.title, &item.detail, &item.extra]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&filter)))
            .then_some(index)
        })
        .collect();
    let chosen = choice.get(cx).filter(|i| results.contains(i));
    let current = chosen.or_else(|| results.first().copied());
    let hide = || {
        let action = m.send(host, "hide");
        let shown = m.reveal.is_some();
        move |act: &mut Act| {
            if shown {
                action(act);
            }
        }
    };
    if !split && let Some(index) = chosen {
        let mask = hide();
        return column()
            .fill_width()
            .grow()
            .min_height(0.)
            .gap(16.)
            .child(
                row().fill_width().child(
                    push_button(
                        c,
                        Weight::Quiet,
                        32.,
                        row()
                            .gap(6.)
                            .align(Align::Center)
                            .child(ico("arrow-left", 16., Ink::Primary))
                            .child(button_label("Back to list")),
                    )
                    .label("Back to list")
                    .on_press(move |act| {
                        mask(act);
                        choice.set(act, None);
                        act.scroll_to(&format!("saved-entry-{index}"));
                    }),
                ),
            )
            .child(
                row()
                    .fill_width()
                    .grow()
                    .min_height(0.)
                    .child(details(c, m, host, index)),
            );
    }
    let mask = hide();
    let mask_keys = hide();
    let matching = results.clone();
    let search = recessed(
        row()
            .fill_width()
            .height(40.)
            .padding_xy(12., 0.)
            .gap(8.)
            .radius(11.)
            .align(Align::Center)
            .on_press(|act| act.focus_key(SEARCH)),
        c,
    )
    .child(ico("magnifying-glass", 17., Ink::Quiet))
    .child(
        field(query)
            .key(SEARCH)
            .grow()
            .min_width(0.)
            .font_size(13.5)
            .focus_ring(false)
            .label("Search saved data")
            .on_edit(move |act, _| {
                mask(act);
                choice.set(act, None);
                act.scroll_to("saved-results-start");
            })
            .on_key(move |act, press| {
                if matching.is_empty() {
                    return Handled::No;
                }
                let pos = matching
                    .iter()
                    .position(|i| Some(*i) == current)
                    .unwrap_or(0);
                let next = match press.key {
                    Key::Down if split => (pos + 1).min(matching.len() - 1),
                    Key::Up if split => pos.saturating_sub(1),
                    Key::Enter if !split => pos,
                    _ => return Handled::No,
                };
                mask_keys(act);
                let index = matching[next];
                choice.set(act, Some(index));
                act.scroll_to(&format!("saved-entry-{index}"));
                Handled::Yes
            })
            .placeholder(match m.category.as_str() {
                "passwords" => "Search sites or usernames",
                "addresses" => "Search names or addresses",
                _ => "Search cards or accounts",
            }),
    );
    let mut list = column()
        .key("saved-data-results")
        .grow()
        .fill_width()
        .min_height(0.)
        .scroll()
        .gap(4.)
        .child(el().key("saved-results-start").height(1.));
    for index in &results {
        let index = *index;
        let item = &m.rows[index];
        let active = split && current == Some(index);
        let wash = c.wash;
        let mask = hide();
        let line = row()
            .key(format!("saved-entry-{index}"))
            .fill_width()
            .height(64.)
            .padding_xy(12., 0.)
            .gap(11.)
            .radius(11.)
            .squircle()
            .align(Align::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .selected(active)
            .label(format!("Open {}", item.title))
            .child(ico(symbol(m, item), 18., Ink::Quiet))
            .child(
                column()
                    .grow()
                    .min_width(0.)
                    .gap(4.)
                    .child(
                        text(item.title.clone())
                            .weight(575.)
                            .font_size(14.)
                            .ink(Ink::Primary)
                            .truncate(),
                    )
                    .child(
                        text(item.detail.clone())
                            .font_size(12.5)
                            .ink(Ink::Quiet)
                            .truncate(),
                    ),
            )
            .on_press(move |act| {
                mask(act);
                choice.set(act, Some(index));
            });
        list = list.child(if active {
            raised(line, c)
        } else {
            let mut line = line.hover(move |s| s.fill(wash.hover));
            if !split {
                line = line.child(mark(Mark::Caret, 12., Ink::Quiet));
            }
            line
        });
    }
    let mut master = column().fill_height().gap(10.).min_width(0.).child(search);
    if split {
        master = master.width((width * 0.38).clamp(264., 365.));
    } else {
        master = master.grow();
    }
    master = master.child(list);
    let mut body = row()
        .fill_width()
        .grow()
        .min_height(0.)
        .gap(22.)
        .child(master);
    if split {
        body = body
            .child(el().width(1.).fill_height().fill(c.rule()))
            .child(if let Some(index) = current {
                details(c, m, host, index)
            } else {
                column()
                    .grow()
                    .fill_height()
                    .child(message(c, m, host, true))
            });
    } else if results.is_empty() {
        return column()
            .fill_width()
            .grow()
            .min_height(0.)
            .child(body.grow_by(0.).height(46.))
            .child(message(c, m, host, true));
    }
    body
}

pub(super) fn element(cx: &mut Cx, m: &Model, host: &Rc<Host>, w: f32, h: f32) -> El {
    manager(cx, m, host, w, h, false)
}

fn manager(cx: &mut Cx, m: &Model, host: &Rc<Host>, w: f32, h: f32, preview: bool) -> El {
    let c = super::secant_settings::page_craft(cx.theme());
    let rail = w >= 970.;
    let gutter = if w < 620. { 16. } else { 28. };
    let width = (w - 16. - if rail { 202. } else { 0. } - 2. * gutter).clamp(1., 1160.);
    let ready = m.status == "ready";
    let passwords = m.category == "passwords";
    let (title, edit) = match m.category.as_str() {
        "passwords" => ("Saved Passwords", "Manage Passwords"),
        "addresses" => ("Saved Addresses", "Edit Addresses"),
        _ => ("Payment Methods", "Edit Payment Methods"),
    };
    let mut header = row().fill_width().align(Align::Center).gap(10.).child(
        text(title)
            .grow()
            .min_width(0.)
            .font_size(if width < 420. { 21. } else { 27. })
            .weight(660.)
            .letter_spacing(-0.4)
            .ink(Ink::Primary)
            .wrap(),
    );
    if !preview {
        header = header.window_drag();
    }
    if ready && passwords {
        header = header.child(
            push_button(
                &c,
                Weight::Raised,
                34.,
                row()
                    .align(Align::Center)
                    .gap(6.)
                    .child(ico("lock-simple", 16., Ink::Primary))
                    .child(button_label("Lock")),
            )
            .label("Lock passwords")
            .on_press(m.send(host, "lock")),
        );
    }
    header = header.child(
        push_button(&c, Weight::Quiet, 32., mark(Mark::Close, 14., Ink::Quiet))
            .label("Close saved data")
            .on_press(m.dismiss(host)),
    );
    let mut page = column()
        .width(width)
        .fill_height()
        .gap(if width < 420. { 12. } else { 20. })
        .child(header);
    if !rail {
        page = page.child(segments(&c, m, host, width < 412.));
    }
    if (ready || m.status == "checking") && !m.rows.is_empty() {
        page = page.child(cx.component(&m.token, |cx| entries(cx, &c, m, host, width)));
    } else {
        page = page.child(message(&c, m, host, false));
    }
    if ready {
        let caption = if passwords && width > 540. {
            "Locks after one minute or when you leave this window.".to_string()
        } else {
            format!("{} saved", m.rows.len())
        };
        page = page.child(
            row()
                .fill_width()
                .align(Align::Center)
                .gap(8.)
                .hairline_sides([true, false, false, false], c.rule())
                .padding_sides([0., 12., 0., 0.])
                .child(
                    text(caption)
                        .grow()
                        .min_width(0.)
                        .font_size(12.5)
                        .ink(Ink::Quiet)
                        .wrap(),
                )
                .child(
                    push_button(&c, Weight::Raised, 34., button_label(edit))
                        .label(edit)
                        .on_press(m.send(host, "manage")),
                ),
        );
    }
    let mut frame = row()
        .size((w - 16.).max(1.), (h - 40.).max(1.))
        .radius(PANEL_RADIUS)
        .squircle()
        .clip()
        .material(cx, Material::Thick)
        .hairline(super::secant_settings::page_rim(c.dark))
        .role(Role::Group)
        .label("Autofill");
    if rail {
        frame = frame.child(navigation(cx, &c, m, host));
    }
    frame = frame.child(
        column()
            .grow()
            .min_width(0.)
            .fill_height()
            .align(Align::Center)
            .padding_xy(0., if h < 480. { 12. } else { 22. })
            .child(page),
    );
    if preview {
        return frame.key(m.token.clone());
    }
    stack()
        .fill_width()
        .fill_height()
        .child(
            el().key(BACKDROP)
                .inset(0.)
                .fill(Paint::black(if c.dark { 0.36 } else { 0.18 }))
                .window_drag(),
        )
        .child(frame.key(PANEL).left(8.).top(32.))
}

fn sample(category: &str, status: &str) -> Model {
    let rows = match category {
        "addresses" => vec![
            ("Ada Example", "1 Example Street", "ada@example.test"),
            ("Studio", "2 Example Street", ""),
        ],
        "payments" => vec![
            ("Visa •••• 4242", "Expires 09/30", ""),
            ("Mastercard •••• 4444", "Expires 05/29", ""),
        ],
        _ => vec![
            ("example.org", "ada@example.org", ""),
            ("example.test", "work@example.test", ""),
            ("shop.example", "personal", ""),
        ],
    };
    Model {
        token: format!("preview-{category}-{status}"),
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

/// The catalog never claims real window keys or receives a production model.
pub(super) fn preview(
    cx: &mut Cx,
    host: &Rc<Host>,
    category: &str,
    status: &str,
    width: f32,
    height: f32,
) -> El {
    let model = sample(category, status);
    cx.component(&model.token, |cx| {
        manager(cx, &model, host, width + 16., height + 40., true)
    })
}
#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, over_wallpaper, snapshot, themes};
    use super::*;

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
                    value: format!("preview-{category}-{status}/{action}")
                }],
                "{label}"
            );
        }
    }

    fn click(ui: &mut Ui, size: (f32, f32), label: &str) {
        let (x, y) = ui
            .find_label(label)
            .unwrap_or_else(|| panic!("missing {label}"));
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.settle(size.0, size.1, 1. / 60., 30);
    }

    #[test]
    fn manager_scales_with_the_window_and_keeps_selection_out_of_host_events() {
        let size = (1280., 820.);
        let (mut ui, host) = build(
            themes().next().unwrap().1,
            sample("passwords", "ready"),
            size,
        );
        let [_, _, width, height] = ui.rect_of_key(PANEL).unwrap();
        assert!(width > 1200. && height > 740.);
        click(&mut ui, size, "Open example.test");
        assert!(ui.find_label("Show password for example.test").is_some());
        click(&mut ui, size, "Search saved data");
        ui.input(Input::KeyDown {
            key: Key::Down,
            modifiers: Modifiers::default(),
            repeat: false,
        });
        ui.frame_at(size.0, size.1, 2.);
        assert!(ui.find_label("Show password for shop.example").is_some());
        assert!(host.take_requests().is_empty());
        click(&mut ui, size, "Show password for shop.example");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "saved_data_action".into(),
                value: "preview-passwords-ready/show/2".into()
            }]
        );
    }

    #[test]
    fn narrow_search_keeps_the_filter_when_going_back() {
        let size = (380., 560.);
        let mut model = sample("passwords", "ready");
        for i in 0..150 {
            model.rows.push(Entry {
                title: format!("long-{i}.example"),
                detail: "test".into(),
                extra: String::new(),
                bank: false,
            });
        }
        let (mut ui, host) = build(themes().next().unwrap().1, model, size);
        click(&mut ui, size, "Search saved data");
        ui.input(Input::Commit {
            text: "long-148".into(),
        });
        ui.frame_at(size.0, size.1, 2.);
        assert!(ui.find_label("Open example.org").is_none());
        click(&mut ui, size, "Open long-148.example");
        assert!(
            ui.find_label("Show password for long-148.example")
                .is_some()
        );
        click(&mut ui, size, "Back to list");
        assert!(ui.find_label("Open long-148.example").is_some());
        assert!(ui.find_label("Open example.org").is_none());
        assert!(host.take_requests().is_empty());
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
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
                let size = (1220., 780.);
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
