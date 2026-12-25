//! Saved data lives in the displayed profile. Only the native controller can
//! issue an unlock or resolve an entry. This window receives display metadata
//! and, briefly, a rendered password. No password enters Secant's text tree.
use super::secant_about::{
    Craft, Mark, Weight, button_label, card, mark, push_button, raised, recessed, rule,
};
use super::secant_settings::{move_keyboard, page_craft, page_radii, page_rim};
use super::secant_sidebar::{Host, RootRequest};
use crate::commands::SavedData;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};
use serde::Deserialize;
use std::rc::Rc;

pub(crate) const PANEL: &str = "saved-data-page";
pub(super) const DRAG: &str = "saved-data-drag";
pub(super) const FIELD_PREFIX: &str = "saved-data-field-";
const SEARCH: &str = "saved-data-field-query";

const RESULTS: &str = "saved-data-results";
const RESULT_HEIGHT: f32 = 64.;
const RESULT_GAP: f32 = 4.;
const RESULT_PITCH: f32 = RESULT_HEIGHT + RESULT_GAP;
/// Where the first result starts: under the list's own start.
const RESULTS_TOP: f32 = 1. + RESULT_GAP;
/// Lists from this many results on hold only the rows in sight and those the
/// keyboard can go to next. For a client that reads the accessibility tree the
/// others are there too, without what is drawn in them. A shorter list is
/// quick to build whole, and then costs less to scroll.
const WINDOWED: usize = 300;
/// How far the keyboard can get before the next frame builds more rows.
const REACH: usize = 3;

// Use the browser's line glyphs throughout, including the empty search state.
fn line(which: Glyph, size: f32, ink: Ink) -> El {
    icon(&glyph(which)).size(size, size).ink(ink).decorative()
}

pub(super) fn section_icon(kind: SavedData) -> Glyph {
    match kind {
        SavedData::Passwords => Glyph::Key,
        SavedData::Addresses => Glyph::MapPin,
        SavedData::Payments => Glyph::CreditCard,
    }
}

const SECTIONS: [(SavedData, &str); 3] = [
    (SavedData::Passwords, "Passwords"),
    (SavedData::Addresses, "Addresses"),
    (SavedData::Payments, "Payments"),
];

#[derive(Deserialize, PartialEq)]
struct Entry {
    title: String,
    detail: String,
    #[serde(default)]
    extra: String,
    #[serde(default)]
    bank: bool,
    #[serde(default)]
    contact: std::collections::BTreeMap<String, String>,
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
    for (kind, label) in SECTIONS {
        let key = kind.key();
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
            tab = tab.child(line(
                section_icon(kind),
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
                .focusable()
                .on_press(m.send(host, key))
        });
    }
    tabs
}

fn message(c: &Craft, m: &Model, host: &Rc<Host>, filtering: bool) -> El {
    let (symbol, title, hint, action) = match m.status.as_str() {
        "locked" => (
            Glyph::Fingerprint,
            "Passwords are locked",
            "Use Touch ID or your Mac password to view saved logins.",
            Some(("Unlock Passwords", "unlock")),
        ),
        "denied" => (
            Glyph::Fingerprint,
            "Passwords are still locked",
            "Verification didn’t finish. Try again when you’re ready.",
            Some(("Try Again", "unlock")),
        ),
        "unsupported" => (
            Glyph::Lock,
            "Device unlock unavailable",
            "Passwords stay locked until a supported device screen lock is available.",
            None,
        ),
        "checking" => (
            Glyph::Fingerprint,
            "Waiting for Touch ID",
            "Follow the prompt on your Mac.",
            None,
        ),
        "saving" => (
            Glyph::MapPin,
            "Saving address…",
            "Waiting for the address book.",
            None,
        ),
        "conflict" => (
            Glyph::MapPin,
            "Address changed",
            "Reload the address book before editing again.",
            Some(("Reload", "retry")),
        ),
        "loading" => (
            Glyph::Loader,
            "Loading saved data…",
            "Reading from the active profile.",
            None,
        ),
        "unavailable" => (
            Glyph::Lock,
            "Saved data unavailable",
            "This profile may still be loading.",
            Some(("Retry", "retry")),
        ),
        _ if filtering => (
            Glyph::Search,
            "No matches",
            "Try a different name or clear your search.",
            None,
        ),
        _ if m.category == "passwords" => (
            Glyph::Key,
            "No saved passwords",
            "Save a login the next time you sign in to a website.",
            None,
        ),
        _ if m.category == "addresses" => (
            Glyph::MapPin,
            "No saved addresses",
            "Add a mailing address or contact to fill forms faster.",
            None,
        ),
        _ => (
            Glyph::CreditCard,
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
                    .size(64., 64.)
                    .radius(19.)
                    .squircle()
                    .justify(Justify::Center)
                    .align(Align::Center),
                c,
            )
            .child(line(symbol, 42., Ink::Accent)),
        )
        .child(
            text(title)
                .font_size(21.)
                .weight(620.)
                .letter_spacing(-0.35)
                .ink(Ink::Primary),
        )
        .child(text(hint).wrap().font_size(13.5).ink(Ink::Quiet));
    if let Some((label, command)) = action {
        content = content.child(
            push_button(
                c,
                Weight::Raised,
                38.,
                row()
                    .gap(7.)
                    .align(Align::Center)
                    .child(line(
                        if command == "unlock" {
                            Glyph::Key
                        } else {
                            Glyph::Reload
                        },
                        16.,
                        Ink::Primary,
                    ))
                    .child(button_label(label)),
            )
            .margin_sides([0., 8., 0., 0.])
            .label(label)
            .focusable()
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

fn symbol(m: &Model, item: &Entry) -> Glyph {
    match m.category.as_str() {
        "passwords" => Glyph::Key,
        "addresses" => Glyph::MapPin,
        _ if item.bank => Glyph::Bank,
        _ => Glyph::CreditCard,
    }
}

const ADD_ADDRESS: &str = "saved-add-address";
const EDIT_ADDRESS: &str = "saved-edit-address";

/// Open the editor for the address at `index`, the keyboard in its first field.
fn edit_address(act: &mut Act, editor: State<Option<usize>>, index: usize) {
    editor.set(act, Some(index));
    move_keyboard(act, &format!("{FIELD_PREFIX}{}", CONTACT_FIELDS[0].0));
}

const CONTACT_FIELDS: [(&str, &str); 10] = [
    ("name", "Full name"),
    ("company", "Organization"),
    ("street", "Street address"),
    ("line2", "Apartment, suite, etc."),
    ("city", "City"),
    ("state", "State or province"),
    ("postal", "Postal code"),
    ("country", "Country code (e.g. US)"),
    ("email", "Email"),
    ("phone", "Phone"),
];

fn address_editor(
    cx: &mut Cx,
    c: &Craft,
    m: &Model,
    host: &Rc<Host>,
    editor: State<Option<usize>>,
    index: usize,
    width: f32,
) -> El {
    let original = m.rows.get(index);
    let adding = original.is_none();
    let title = if adding {
        "Add Address"
    } else {
        "Edit Address"
    };
    let fields = CONTACT_FIELDS.map(|(key, _)| {
        cx.state(key, || {
            original
                .and_then(|r| r.contact.get(key))
                .cloned()
                .unwrap_or_default()
        })
    });
    let mut form = column()
        .width(width.min(660.))
        .gap(16.)
        .child(text(title).font_size(18.).weight(620.).ink(Ink::Primary));
    let mut pos = 0;
    while pos < fields.len() {
        let mut pair = row().fill_width().gap(14.);
        let count = if width >= 535. { 2 } else { 1 };
        for i in pos..pos + count {
            let (key, label) = CONTACT_FIELDS[i];
            pair = pair.child(
                column()
                    .grow()
                    .basis(0.)
                    .min_width(0.)
                    .gap(6.)
                    .child(text(label).font_size(12.5).weight(550.).ink(Ink::Quiet))
                    .child(
                        recessed(
                            row()
                                .fill_width()
                                .height(39.)
                                .radius(10.)
                                .align(Align::Center)
                                .padding_xy(12., 0.),
                            c,
                        )
                        .child(
                            field(fields[i])
                                .key(format!("{FIELD_PREFIX}{key}"))
                                .label(label)
                                .grow()
                                .min_width(0.)
                                .font_size(14.)
                                .placeholder(label),
                        ),
                    ),
            );
        }
        pos += count;
        form = form.child(pair);
    }
    let error = cx.state("error", String::new);
    let note = error.get(cx);
    if !note.is_empty() {
        form = form.child(text(note).font_size(13.).ink(Ink::Primary).wrap());
    }
    let token = m.token.clone();
    let target = host.clone();
    let save = push_button(c, Weight::Raised, 36., button_label("Save Address"))
        .label("Save Address")
        .focusable()
        .on_press(move |act| {
            let mut contact = serde_json::Map::new();
            for (i, (k, _)) in CONTACT_FIELDS.iter().enumerate() {
                let mut value = fields[i].get(act).trim().to_string();
                if value.len() > 1024 || value.chars().any(char::is_control) {
                    error.set(
                        act,
                        "Use a single line of up to 1,024 bytes in each field.".into(),
                    );
                    return;
                }
                if *k == "country" {
                    value.make_ascii_uppercase();
                    if value.len() != 2 || !value.bytes().all(|b| b.is_ascii_uppercase()) {
                        error.set(act, "Enter the two-letter country code.".into());
                        act.focus_key("saved-data-field-country");
                        return;
                    }
                }
                contact.insert(k.to_string(), value.into());
            }
            if ["name", "company", "street", "email", "phone"]
                .iter()
                .all(|k| contact[*k] == "")
            {
                error.set(
                    act,
                    "Enter a name, organization, street, email or phone number.".into(),
                );
                return;
            }
            let body = serde_json::json!({"index":index,"contact":contact});
            target.request(RootRequest::BrowserSettingAction {
                key: "saved_data_action".into(),
                value: format!("{token}/save-address/{body}"),
            });
        });
    let cancel = push_button(c, Weight::Quiet, 36., button_label("Cancel"))
        .label("Cancel editing")
        .focusable()
        .on_press(move |act| {
            editor.set(act, None);
            move_keyboard(act, if adding { ADD_ADDRESS } else { EDIT_ADDRESS });
        });
    column()
        .fill_width()
        .grow()
        .min_height(0.)
        .gap(14.)
        .child(
            column()
                .grow()
                .min_height(0.)
                .scroll()
                .fill_width()
                .align(Align::Center)
                .child(form),
        )
        .child(
            row()
                .fill_width()
                .gap(10.)
                .justify(Justify::End)
                .child(cancel)
                .child(save),
        )
}

fn details(
    c: &Craft,
    m: &Model,
    host: &Rc<Host>,
    index: usize,
    editor: State<Option<usize>>,
) -> El {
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
        let wash = c.wash;
        let shown = m.reveal.as_ref().filter(|_| m.selected == Some(index));
        let (name, icon, action) = if shown.is_some() {
            ("Hide password", Glyph::EyeOff, "hide".into())
        } else {
            ("Show password", Glyph::Eye, format!("show/{index}"))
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
                    row()
                        .size(36., 36.)
                        .radius(18.)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .role(Role::Button)
                        .label(format!("{name} for {}", item.title))
                        .cursor(Cursor::Pointer)
                        .hover(move |s| s.fill(wash.hover))
                        .press_scale(0.94)
                        .pressed(move |s| s.fill(wash.press))
                        .animate_look(motion::SNAPPY)
                        .focusable()
                        .on_press(m.send(host, &action))
                        .child(line(icon, 18., Ink::Primary)),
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
                            .child(line(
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
            "Passwords hide after 15 seconds. The list locks after one minute."
        } else {
            "Only the last digits are shown."
        };
        detail = detail.child(
            row()
                .fill_width()
                .padding_xy(2., 14.)
                .gap(7.)
                .align(Align::Center)
                .child(line(Glyph::Lock, 14., Ink::Quiet))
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
    if m.category == "addresses" {
        detail = detail.child(
            row().fill_width().padding_xy(0., 16.).child(
                push_button(c, Weight::Quiet, 34., button_label("Edit Address"))
                    .key(EDIT_ADDRESS)
                    .label("Edit Address")
                    .focusable()
                    .on_press(move |act| edit_address(act, editor, index)),
            ),
        );
    }
    detail
}

/// Which of `count` results to build: those in `window` (the list's content in
/// points), the ones around `near` (the chosen row and the focused one), and
/// the first and last, where Tab enters the list.
fn built_rows(count: usize, window: std::ops::Range<f32>, near: [Option<usize>; 2]) -> Vec<usize> {
    let row = |y: f32| ((y - RESULTS_TOP) / RESULT_PITCH).max(0.);
    let seen = row(window.start) as usize..row(window.end).ceil() as usize;
    let around = near
        .into_iter()
        .flatten()
        .map(|at| at.saturating_sub(REACH)..at + REACH + 1);
    let ends = [0..REACH, count.saturating_sub(REACH)..count];
    let mut rows: Vec<usize> = std::iter::once(seen)
        .chain(around)
        .chain(ends)
        .flat_map(|range| range.start.min(count)..range.end.min(count))
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows
}

fn entries(
    cx: &mut Cx,
    c: &Craft,
    m: &Model,
    host: &Rc<Host>,
    width: f32,
    editor: State<Option<usize>>,
    every_row: bool,
) -> El {
    let split = width >= 655.;
    let query = cx.state("query", String::new);
    let choice = cx.state("choice", || m.selected);
    // The entry the keyboard was last on, or that the list is to show.
    let near = cx.state("near", || None::<usize>);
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
                            .child(line(Glyph::Back, 16., Ink::Primary))
                            .child(button_label("Back to list")),
                    )
                    .label("Back to list")
                    .focusable()
                    .on_press(move |act| {
                        mask(act);
                        choice.set(act, None);
                        near.set(act, Some(index));
                        act.scroll_to(&format!("saved-entry-{index}"));
                    }),
                ),
            )
            .child(
                row()
                    .fill_width()
                    .grow()
                    .min_height(0.)
                    .child(details(c, m, host, index, editor)),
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
    .child(line(Glyph::Search, 18., Ink::Quiet))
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
        .key(RESULTS)
        .grow()
        .fill_width()
        .min_height(0.)
        .scroll()
        .gap(RESULT_GAP)
        .child(el().key("saved-results-start").height(1.));
    let built = (results.len() >= WINDOWED).then(|| {
        let at = |entry: Option<usize>| results.iter().position(|i| Some(*i) == entry);
        let window = cx.scroll_window(RESULTS, 6. * RESULT_PITCH);
        built_rows(results.len(), window, [at(current), at(near.get(cx))])
    });
    // As tall as the rows it stands for, and the gaps between them.
    let spacer = |rows: usize| {
        (rows > 0).then(|| {
            el().height(rows as f32 * RESULT_PITCH - RESULT_GAP)
                .pass_through()
                .decorative()
        })
    };
    let mut skipped = 0;
    for (at, &index) in results.iter().enumerate() {
        let drawn = built
            .as_ref()
            .is_none_or(|rows| rows.binary_search(&at).is_ok());
        if !drawn && !every_row {
            skipped += 1;
            continue;
        }
        list = list.children(spacer(std::mem::take(&mut skipped)));
        let item = &m.rows[index];
        let active = split && current == Some(index);
        let wash = c.wash;
        let mask = hide();
        let mut entry = row()
            .key(format!("saved-entry-{index}"))
            .fill_width()
            .height(RESULT_HEIGHT)
            .padding_xy(12., 0.)
            .gap(11.)
            .radius(11.)
            .squircle()
            .align(Align::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .selected(active)
            .label(format!("Open {}", item.title))
            .focusable()
            .on_press(move |act| {
                mask(act);
                choice.set(act, Some(index));
            });
        if built.is_some() {
            entry = entry.on_focus_change(move |act, inside| {
                if inside {
                    near.set(act, Some(index));
                }
            });
        }
        if !drawn {
            list = list.child(entry);
            continue;
        }
        let entry = entry.child(line(symbol(m, item), 18., Ink::Quiet)).child(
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
        );
        list = list.child(if active {
            raised(entry, c)
        } else {
            let mut entry = entry.hover(move |s| s.fill(wash.hover));
            if !split {
                entry = entry.child(mark(Mark::Caret, 12., Ink::Quiet));
            }
            entry
        });
    }
    list = list.children(spacer(skipped));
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
                details(c, m, host, index, editor)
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

pub(super) fn element(
    cx: &mut Cx,
    model: Option<&Model>,
    host: &Rc<Host>,
    rect: [f32; 4],
    bar: bool,
    every_row: bool,
) -> El {
    let [x, y, w, h] = rect;
    let page = if let Some(m) = model {
        manager(cx, m, host, w, h, !bar, every_row)
    } else {
        column()
            .size(w, h)
            .align(Align::Center)
            .justify(Justify::Center)
            .child(
                text("Select this tab in a regular profile to view saved data.")
                    .wrap()
                    .ink(Ink::Quiet),
            )
    };
    stack().fill_width().fill_height().child(
        page.key(PANEL)
            .left(x)
            .top(y)
            .radii(page_radii(bar))
            .squircle()
            .clip()
            .hairline(page_rim(cx.theme().dark))
            .children((!bar).then(|| {
                el().key(DRAG)
                    .left(0.)
                    .top(0.)
                    .right(0.)
                    .height(14.)
                    .window_drag()
            })),
    )
}

fn manager(
    cx: &mut Cx,
    m: &Model,
    host: &Rc<Host>,
    w: f32,
    h: f32,
    draggable: bool,
    every_row: bool,
) -> El {
    let c = page_craft(cx.theme());
    let gutter = if w < 620. { 16. } else { 32. };
    let width = (w - 2. * gutter).clamp(1., 960.);
    let ready = m.status == "ready";
    let passwords = m.category == "passwords";
    let title = text("Autofill")
        .font_size(if width < 540. { 22. } else { 27. })
        .weight(660.)
        .letter_spacing(-0.4)
        .ink(Ink::Primary);
    let tabs = segments(&c, m, host, width < 390.);
    let mut header = if width >= 620. {
        row()
            .fill_width()
            .align(Align::Center)
            .child(title)
            .child(el().grow())
            .child(row().width(430.).child(tabs))
    } else {
        column().fill_width().gap(14.).child(title).child(tabs)
    };
    if draggable {
        header = header.window_drag();
    }
    let mut page = column()
        .keeps_focus_inside()
        .width(width)
        .fill_height()
        .gap(if width < 420. { 14. } else { 24. })
        .child(header);
    let editor = cx.component(&format!("edit-{}", m.token), |cx| {
        cx.state("address-editor", || None::<usize>)
    });
    let editing = editor
        .get(cx)
        .filter(|_| m.category == "addresses" && ready);
    if ready && editing.is_none() {
        let count = m.rows.len();
        let mut actions = row().fill_width().align(Align::Center).gap(8.).child(
            text(format!("{count} saved"))
                .font_size(13.)
                .ink(Ink::Quiet)
                .grow(),
        );
        if passwords {
            actions = actions.child(
                push_button(
                    &c,
                    Weight::Quiet,
                    34.,
                    row()
                        .align(Align::Center)
                        .gap(6.)
                        .child(line(Glyph::Lock, 16., Ink::Primary))
                        .child(button_label("Lock")),
                )
                .label("Lock passwords")
                .focusable()
                .on_press(m.send(host, "lock")),
            );
        }
        page = page.child(actions.child(if m.category == "addresses" {
            push_button(&c, Weight::Raised, 34., button_label("Add Address"))
                .key(ADD_ADDRESS)
                .label("Add Address")
                .focusable()
                .on_press(move |act| edit_address(act, editor, count))
        } else {
            let edit = if passwords {
                "Manage Passwords"
            } else {
                "Edit Payment Methods"
            };
            push_button(&c, Weight::Raised, 34., button_label(edit))
                .label(edit)
                .focusable()
                .on_press(m.send(host, "manage"))
        }));
    }
    if let Some(index) = editing {
        page = page.child(cx.component(&format!("{}-editor-{index}", m.token), |cx| {
            address_editor(cx, &c, m, host, editor, index, width)
        }));
    } else if (ready || m.status == "checking") && !m.rows.is_empty() {
        page = page.child(cx.component(&m.token, |cx| {
            entries(cx, &c, m, host, width, editor, every_row)
        }));
    } else {
        page = page.child(message(&c, m, host, false));
    }
    column()
        .size(w, h)
        .align(Align::Center)
        .padding_xy(0., if h < 480. { 14. } else { 28. })
        .role(Role::Group)
        .label("Autofill")
        .child(page)
}

fn sample(category: &str, status: &str) -> Model {
    let rows = match category {
        "addresses" => vec![
            ("Ada Patel", "1 Example Street", "ada@example.test"),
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
                    contact: Default::default(),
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
        manager(cx, &model, host, width, height, false, false).key(model.token.clone())
    })
}
#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, missed_by_tab, over_wallpaper, snapshot, themes};
    use super::*;

    fn build(spec: ThemeSpec, model: Model, size: (f32, f32)) -> (Ui, Rc<Host>) {
        let host = host();
        let sink = host.clone();
        let dark = spec.appearance == Appearance::Dark;
        let mut ui = super::super::brand::ui(spec, move |cx| {
            let rect = [8., 8., size.0 - 16., size.1 - 16.];
            let frame = el().inset(0.).fill(secant_kit::chrome::frame_gradient(
                cx,
                if dark { 0.82 } else { 0.72 },
            ));
            let plate = el()
                .left(8.)
                .top(8.)
                .size(rect[2], rect[3])
                .radii(page_radii(false))
                .squircle()
                .fill(secant_kit::chrome::page_plate(cx));
            over_wallpaper(
                dark,
                stack()
                    .fill_width()
                    .fill_height()
                    .child(frame)
                    .child(plate)
                    .child(element(cx, Some(&model), &sink, rect, false, false)),
            )
        });
        ui.frame_at(size.0, size.1, 1.);
        (ui, host)
    }

    #[test]
    fn tab_navigation_owns_the_page_even_during_a_late_model_push() {
        use crate::frame::{
            HostBridge, secant_overlay,
            secant_sidebar::SidebarHost,
            secant_top_bar::RootFacts,
            secant_underlay, test_frame,
            underlay::{UnderlayFacts, UnderlayPaint},
        };
        let (_frame, state) = test_frame::mount(|s| {
            let mut settings = test_frame::tab(0);
            settings.title = "Settings".into();
            settings.url = "tangent://settings".into();
            let mut passwords = test_frame::tab(1);
            passwords.title = "Saved Passwords".into();
            passwords.url = "tangent://passwords".into();
            s.active_tab_id = Some(passwords.key.clone());
            s.tabs = vec![settings, passwords];
            s.empty_state = false;
            s.saved_data = Some(Rc::new(sample("passwords", "ready")));
        });
        let theme = crate::theme::Theme::default_dark();
        let capture = || {
            secant_overlay::OverlayPaint::capture(&state.borrow(), &theme, &RootFacts::default())
        };
        let overlay = capture();
        assert!(overlay.sidebar.is_some());
        assert!(overlay.top_bar.is_none() && overlay.settings.is_none());
        let (rect, bar, _) = overlay.saved_data.as_ref().unwrap();
        let rect = *rect;
        assert!(!bar && rect[0] > 100.);
        let under = UnderlayPaint::new(&UnderlayFacts::capture(&state.borrow(), &theme), &theme);
        let mut ui = crate::frame::brand::ui(secant_overlay::theme_spec(&theme), move |cx| {
            stack()
                .fill_width()
                .fill_height()
                .child(secant_underlay::element(&under))
                .child(secant_overlay::element(cx, &overlay))
        });
        let host = Host::new(state.clone(), HostBridge::for_window(state.clone()));
        ui.provide(SidebarHost(Some(host)));
        ui.settle(1400., 900., 1. / 60., 30);
        assert_eq!(ui.rect_of_key(PANEL), Some(rect));
        assert!(ui.find_label("Search saved data").is_some());
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        if std::env::var_os("TANGENT_SECANT_PNG_DIR").is_some() {
            snapshot(
                &mut secant::gpu::Headless::new().unwrap(),
                &ui,
                (1400., 900.),
                "autofill-tab",
            );
        }

        // Even before the host clears its projection, Settings wins.
        let original = state.borrow().tabs[0].key.clone();
        state.borrow_mut().active_tab_id = Some(original);
        let returned = capture();
        assert!(returned.settings.is_some() && returned.saved_data.is_none());
    }

    #[test]
    fn saved_data_is_a_page_and_leaves_the_sidebar_alone() {
        use crate::state::is_secant_native_page_url;
        for url in [
            "tangent://passwords",
            "tangent://addresses",
            "tangent://payments",
        ] {
            assert!(is_secant_native_page_url(url));
            assert!(!is_secant_native_page_url(&format!("{url}/other")));
        }
        let host = host();
        for bar in [false, true] {
            let sink = host.clone();
            let rect = [220., if bar { 52. } else { 8. }, 800., 600.];
            let model = sample("passwords", "locked");
            let mut ui = super::super::brand::ui(themes().next().unwrap().1, move |cx| {
                element(cx, Some(&model), &sink, rect, bar, false)
            });
            ui.frame_at(1040., 680., 1.);
            assert_eq!(ui.rect_of_key(PANEL), Some(rect));
            assert_eq!(ui.rect_of_key(DRAG).is_some(), !bar);
            assert!(ui.find_label("Close saved data").is_none());
            assert!(ui.rect_of_key("saved-data-backdrop").is_none());
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        }
    }

    #[test]
    fn locked_and_unavailable_states_have_no_login_actions() {
        for (name, spec) in themes() {
            for state in ["locked", "checking", "unsupported", "denied", "unavailable"] {
                let (ui, _) = build(spec, sample("passwords", state), (390., 580.));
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
            ("payments", "ready", "Edit Payment Methods", "manage"),
            ("payments", "ready", "Passwords", "passwords"),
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
    fn tab_reaches_every_control_of_every_kind_and_state() {
        let mut missed = Vec::new();
        for size in [(1120., 720.), (380., 560.)] {
            for category in ["passwords", "addresses", "payments"] {
                for status in ["ready", "locked", "denied", "unavailable"] {
                    let model = sample(category, status);
                    let opened = model.rows.first().map(|row| format!("Open {}", row.title));
                    let (mut ui, _) = build(themes().next().unwrap().1, model, size);
                    let mut look = |ui: &mut Ui, what: &str| {
                        missed.extend(missed_by_tab(ui, size).into_iter().map(|control| {
                            format!("{category} {status} {what} at {size:?}: {control}")
                        }));
                    };
                    look(&mut ui, "first");
                    if let Some(row) = opened {
                        click(&mut ui, size, &row);
                        look(&mut ui, "opened");
                    }
                    if ui.find_label("Edit Address").is_some() {
                        click(&mut ui, size, "Edit Address");
                        look(&mut ui, "editing");
                    }
                }
            }
        }
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn editing_an_address_keeps_the_draft_local_until_saved() {
        let size = (1120., 720.);
        let mut model = sample("addresses", "ready");
        model.rows[0].contact.insert("country".into(), "IN".into());
        model.rows[0]
            .contact
            .insert("name".into(), "Ada Patel".into());
        let (mut ui, host) = build(themes().next().unwrap().1, model, size);
        click(&mut ui, size, "Add Address");
        click(&mut ui, size, "Save Address");
        assert!(host.take_requests().is_empty());
        click(&mut ui, size, "Cancel editing");
        click(&mut ui, size, "Edit Address");
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        click(&mut ui, size, "Save Address");
        let requests = host.take_requests();
        let [RootRequest::BrowserSettingAction { key, value }] = requests.as_slice() else {
            panic!("expected one save")
        };
        assert_eq!(key, "saved_data_action");
        let draft: serde_json::Value = serde_json::from_str(
            value
                .strip_prefix("preview-addresses-ready/save-address/")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(draft["index"], 0);
        assert_eq!(draft["contact"]["name"], "Ada Patel");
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
                contact: Default::default(),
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

    /// `n` logins, `site-0.example` and on.
    fn long(n: usize) -> Model {
        let mut model = sample("passwords", "ready");
        model.rows = (0..n)
            .map(|i| Entry {
                title: format!("site-{i}.example"),
                detail: format!("person-{i}"),
                extra: String::new(),
                bank: false,
                contact: Default::default(),
            })
            .collect();
        model
    }

    fn press(ui: &mut Ui, size: (f32, f32), key: Key, modifiers: Modifiers) {
        ui.input(Input::KeyDown {
            key,
            modifiers,
            repeat: false,
        });
        ui.settle(size.0, size.1, 1. / 60., 60);
    }

    /// Row `index` is built and entirely inside the list.
    fn in_sight(ui: &Ui, index: usize) -> bool {
        let [_, top, _, height] = ui.rect_of_key(RESULTS).unwrap();
        ui.rect_of_key(&format!("saved-entry-{index}"))
            .is_some_and(|[_, y, _, h]| y >= top - 0.5 && y + h <= top + height + 0.5)
    }

    /// How long the list is, rows out of sight included.
    fn length(ui: &Ui) -> f32 {
        ui.rect_of_key(RESULTS).unwrap()[3] + ui.scroll_state(RESULTS).unwrap().max
    }

    fn wheel(ui: &mut Ui, size: (f32, f32), dy: f32) {
        let [x, y, ..] = ui.rect_of_key(RESULTS).unwrap();
        ui.input(Input::Scroll {
            x: x + 40.,
            y: y + 40.,
            dx: 0.,
            dy,
            precise: true,
            phase: ScrollPhase::Wheel,
        });
        ui.settle(size.0, size.1, 1. / 60., 60);
    }

    #[test]
    fn a_list_builds_the_rows_that_show_however_many_there_are() {
        let size = (1120., 720.);
        let work = |n: usize| {
            let (mut ui, _) = build(themes().next().unwrap().1, long(n), size);
            click(&mut ui, size, "Search saved data");
            let mut before = ui.stats().nodes_built;
            let mut most = |ui: &Ui| {
                let built = ui.stats().nodes_built - before;
                before = ui.stats().nodes_built;
                built
            };
            ui.input(Input::Commit { text: "e".into() });
            ui.frame_at(size.0, size.1, 2.);
            let typed = most(&ui);
            ui.input(Input::KeyDown {
                key: Key::Down,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            ui.frame_at(size.0, size.1, 2.1);
            (typed, most(&ui))
        };
        assert_eq!(work(5000), work(WINDOWED));
        // The list is as long as if every row were built.
        for n in [WINDOWED - 1, WINDOWED, 1000] {
            let (ui, _) = build(themes().next().unwrap().1, long(n), size);
            assert_eq!(length(&ui), 1. + n as f32 * RESULT_PITCH, "{n} rows");
        }
    }

    #[test]
    fn a_screen_reader_is_told_of_every_row() {
        for every_row in [false, true] {
            let (sink, model) = (host(), long(400));
            let mut ui = super::super::brand::ui(themes().next().unwrap().1, move |cx| {
                element(
                    cx,
                    Some(&model),
                    &sink,
                    [0., 0., 1120., 720.],
                    false,
                    every_row,
                )
            });
            ui.frame_at(1120., 720., 1.);
            let built = (0..400)
                .filter(|i| ui.rect_of_key(&format!("saved-entry-{i}")).is_some())
                .count();
            assert_eq!(built == 400, every_row, "{built} rows");
        }
    }

    #[test]
    fn the_arrows_reach_rows_that_were_not_built() {
        let size = (1120., 720.);
        let (mut ui, _) = build(themes().next().unwrap().1, long(400), size);
        click(&mut ui, size, "Search saved data");
        for i in 1..60 {
            press(&mut ui, size, Key::Down, Modifiers::NONE);
            assert!(
                ui.find_label(&format!("Show password for site-{i}.example"))
                    .is_some(),
                "{i}"
            );
            assert!(in_sight(&ui, i), "{i}");
        }
        // From a list that was scrolled away, too.
        wheel(&mut ui, size, -9000.);
        assert!(!in_sight(&ui, 59));
        press(&mut ui, size, Key::Down, Modifiers::NONE);
        assert!(in_sight(&ui, 60));
        wheel(&mut ui, size, -9000.);
        press(&mut ui, size, Key::Up, Modifiers::NONE);
        assert!(in_sight(&ui, 59));
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
    }

    #[test]
    fn tab_walks_the_rows_and_keeps_its_place() {
        for size in [(1120., 720.), (380., 560.)] {
            let (mut ui, _) = build(themes().next().unwrap().1, long(400), size);
            click(&mut ui, size, "Search saved data");
            let on = |ui: &Ui| ui.focused_key().map(str::to_string);
            // Tab enters at the first row wherever the list is.
            wheel(&mut ui, size, -3000.);
            for i in 0..40 {
                press(&mut ui, size, Key::Tab, Modifiers::NONE);
                assert_eq!(on(&ui), Some(format!("saved-entry-{i}")));
                assert!(in_sight(&ui, i), "{i}");
            }
            // The last row lets go of it, and takes it back.
            assert!(ui.focus_key("saved-entry-399"));
            ui.settle(size.0, size.1, 1. / 60., 300);
            press(&mut ui, size, Key::Tab, Modifiers::NONE);
            assert!(!on(&ui).is_some_and(|key| key.starts_with("saved-entry-")));
            press(&mut ui, size, Key::Tab, Modifiers::SHIFT);
            assert_eq!(on(&ui).as_deref(), Some("saved-entry-399"));
            // Scrolling the row away leaves the keyboard on it.
            wheel(&mut ui, size, 90000.);
            assert!(!in_sight(&ui, 399));
            assert_eq!(on(&ui).as_deref(), Some("saved-entry-399"));
            press(&mut ui, size, Key::Tab, Modifiers::SHIFT);
            assert_eq!(on(&ui).as_deref(), Some("saved-entry-398"));
            assert!(in_sight(&ui, 398));
        }
    }

    #[test]
    fn going_back_shows_the_row_that_was_open() {
        let size = (380., 560.);
        let (mut ui, _) = build(themes().next().unwrap().1, long(400), size);
        wheel(&mut ui, size, -200. * RESULT_PITCH);
        assert!(in_sight(&ui, 202));
        click(&mut ui, size, "Open site-202.example");
        assert!(
            ui.find_label("Show password for site-202.example")
                .is_some()
        );
        click(&mut ui, size, "Back to list");
        // The scroll springs all the way there.
        ui.settle(size.0, size.1, 1. / 60., 300);
        assert!(in_sight(&ui, 202));
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
    }

    #[test]
    fn a_search_ends_where_its_results_do() {
        let size = (1120., 720.);
        let (mut ui, _) = build(themes().next().unwrap().1, long(400), size);
        wheel(&mut ui, size, -9000.);
        click(&mut ui, size, "Search saved data");
        ui.input(Input::Commit {
            text: "site-29".into(),
        });
        ui.settle(size.0, size.1, 1. / 60., 60);
        // 29 and 290 to 299, from the top.
        assert!(in_sight(&ui, 29) && in_sight(&ui, 290));
        assert_eq!(length(&ui), 1. + 11. * RESULT_PITCH);
        assert!(ui.find_label("Show password for site-29.example").is_some());
        assert!(ui.rect_of_key("saved-entry-0").is_none());
        press(&mut ui, size, Key::Down, Modifiers::NONE);
        assert!(
            ui.find_label("Show password for site-290.example")
                .is_some()
        );
    }

    #[test]
    #[ignore = "writes synthetic Secant page previews"]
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
                let (mut ui, _) = build(spec, sample(category, status), size);
                snapshot(
                    &mut gpu,
                    &ui,
                    size,
                    &format!("saved-{name}-{category}-{status}"),
                );
                if category == "passwords" && status == "ready" {
                    let (x, y) = ui.find_label("Show password for example.org").unwrap();
                    ui.input(Input::PointerMove { x, y });
                    ui.settle(size.0, size.1, 1. / 60., 30);
                    snapshot(&mut gpu, &ui, size, &format!("saved-{name}-eye-hover"));
                }
            }
        }
    }
}
