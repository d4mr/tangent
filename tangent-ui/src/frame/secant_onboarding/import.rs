//! Progressive disclosure. Browser > profile (only if needed) > summary.
//! Each detail page edits the same draft. Only the review action commits.
use super::*;
use crate::onboarding::transfer::{Choice, Group, Item, Left, Page, Reason, Transfer};
const GOLD: Paint = Paint::Rgba([1., 0.81, 0.49, 1.]);

fn count(n: usize, singular: &str) -> String {
    format!("{n} {singular}{}", if n == 1 { "" } else { "s" })
}

fn item_name(item: Item) -> &'static str {
    match item {
        Item::Tabs => "tabs",
        Item::Bookmarks => "bookmarks",
        Item::Passwords => "passwords",
        Item::PasswordFile => "passwords from a file",
        Item::SignIns => "sign-ins",
        Item::History => "history",
    }
}

/// "passwords, sign-ins and tabs"
fn item_names(items: &[Item]) -> String {
    let names: Vec<_> = items.iter().map(|i| item_name(*i)).collect();
    match names.as_slice() {
        [] => String::new(),
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        [one, ..] => (*one).into(),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Why something chosen didn't arrive, for a person.
fn left_reason(left: &Left, browser: &str) -> String {
    match left.reason {
        Reason::Denied => "Access wasn’t allowed in the macOS prompt.".into(),
        Reason::NoKey => format!(
            "{browser}’s key isn’t in this Mac’s Keychain. Open {browser} once, then try again."
        ),
        Reason::KeyError => "macOS couldn’t open the Keychain. Unlock it, then try again.".into(),
        Reason::WrongKey => format!("The key on this Mac doesn’t open {browser}’s data."),
        Reason::Unreadable => {
            format!("Tangent couldn’t read {browser}’s file. It’s damaged or from a newer version.")
        }
        Reason::PrimaryPassword => format!("{browser} protects them with a Primary Password."),
        Reason::Canceled => "No file was chosen.".into(),
        Reason::Skipped if left.count == 1 => "1 entry is damaged or incomplete.".into(),
        Reason::Skipped if left.count > 1 => {
            format!("{} entries are damaged or incomplete.", left.count)
        }
        Reason::Skipped => "Some entries are damaged or incomplete.".into(),
        Reason::NoRoom => format!(
            "Tangent has no room for the sign-ins of {}.",
            count(left.count, "site")
        ),
        Reason::Destination => "Tangent couldn’t save them.".into(),
    }
}

/// Said wherever the choices or the result would otherwise lack passwords
/// without a word.
fn no_passwords(browser: &str) -> String {
    format!("{browser} doesn’t save passwords, so there are none to bring.")
}

fn keychain_label(browser: &str) -> String {
    match browser {
        "Edge" => "Microsoft Edge Safe Storage".into(),
        "Helium" => "Helium Storage Key".into(),
        other => format!("{other} Safe Storage"),
    }
}

fn link(label: &str, action: OnboardingAction, sink: &ActionSink) -> El {
    let control = button(&format!("transfer-{action:?}"), label, action, sink);
    let style = match action {
        OnboardingAction::Transfer(Choice::Manual) => ghost_button,
        _ => quiet_button,
    };
    style(control, 14.)
        .animate(motion::SMOOTH)
        .height(44.)
        .padding_xy(16., 0.)
        .child(text(label).font_size(14.).ink(WHITE))
}

fn option(
    label: &str,
    detail: &str,
    glyph: &str,
    choice: Option<Choice>,
    selected: Option<bool>,
    sink: &ActionSink,
) -> El {
    let icon = ornament(
        glyph,
        22.,
        if selected == Some(true) { GOLD } else { WHITE },
    );
    option_row(label, detail, icon, choice, selected, sink)
}
pub(super) fn icon_slot(icon: El, side: f32) -> El {
    el().size(side, side)
        .shrink(0.)
        .align(Align::Center)
        .justify(Justify::Center)
        .child(icon)
}

fn option_row(
    label: &str,
    detail: &str,
    icon: El,
    choice: Option<Choice>,
    selected: Option<bool>,
    sink: &ActionSink,
) -> El {
    let mut item = if let Some(choice) = choice {
        button(
            &format!("transfer-{choice:?}"),
            label,
            OnboardingAction::Transfer(choice),
            sink,
        )
        .hover(|s| s.fill(Paint::white(0.17)))
        .pressed(|s| s.fill(Paint::white(0.075)))
    } else {
        row().align(Align::Center).opacity(0.63)
    };
    let active = selected == Some(true);
    item = glass(item, 15.)
        .fill_width()
        .shrink(0.)
        .min_height(if detail.is_empty() { 40. } else { 52. })
        .padding_xy(16., 7.)
        .gap(14.);
    if active {
        item = item
            .fill(Paint::white(0.135))
            .border(1., Paint::rgba8(255, 207, 125, 126));
    }
    item = item.child(icon_slot(icon, 30.));
    let mut info = column().grow().min_width(0.).gap(3.).child(
        text(label)
            .font_size(15.)
            .weight(560.)
            .ink(WHITE)
            .truncate(),
    );
    if !detail.is_empty() {
        info = info.child(text(detail).font_size(13.).ink(Paint::white(0.72)).wrap());
    }
    item = item.child(info);
    if let Some(value) = selected {
        let mut selection = el()
            .size(21., 21.)
            .radius(7.)
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center);
        selection = if value {
            selection
                .fill(GOLD)
                .child(control_icon(Glyph::Check, 16., INK))
        } else {
            selection.border(1.5, Paint::white(0.4))
        };
        item = item.selected(value).child(selection);
    } else if choice.is_some() {
        item = item.child(control_icon(Glyph::ChevronRight, 18., Paint::white(0.76)));
    }
    item
}

fn collection_icon(group: &Group, side: f32) -> El {
    let radius = side * 0.31;
    let size = side * 0.62;
    let mut tile = el()
        .size(side, side)
        .radius(radius)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(Paint::white(0.13))
        .border(1., Paint::white(0.18));

    let mark = if group.favorite_tiles {
        tile = tile.fill(
            Gradient::vertical()
                .stop(0., Paint::rgb8(222, 163, 66))
                .stop(1., Paint::rgb8(172, 102, 36)),
        );
        ornament("star", size, WHITE)
    } else if group.icon.is_empty() {
        ornament("folder", size, WHITE)
    } else {
        let mut colors = group.colors.iter().filter_map(|hex| {
            let value = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
            Some(Paint::rgb8(
                (value >> 16) as u8,
                (value >> 8) as u8,
                value as u8,
            ))
        });
        if let Some(first) = colors.next() {
            let last = colors.next_back().unwrap_or(first);
            tile = tile.fill(Gradient::vertical().stop(0., first).stop(1., last));
        }
        if let Some(name) = group.icon.strip_prefix("phosphor:") {
            ornament(name, size, WHITE)
        } else {
            text(&group.icon).font_size(side * 0.55)
        }
    };
    tile.child(plane().fill(Paint::black(0.21)).radius(radius).squircle())
        .child(mark)
}

fn toggle(choice: Choice, label: &str, checked: bool, mixed: bool, sink: &ActionSink) -> El {
    let mut mark = el()
        .size(16., 16.)
        .shrink(0.)
        .radius(5.)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative();
    mark = if checked {
        mark.fill(GOLD).child(control_icon(
            if mixed { Glyph::Minus } else { Glyph::Check },
            13.,
            INK,
        ))
    } else {
        mark.border(1., Paint::white(0.5))
    };
    button(
        &format!("transfer-{choice:?}"),
        label,
        OnboardingAction::Transfer(choice),
        sink,
    )
    .role(Role::Checkbox)
    .selected(checked)
    .fill_width()
    .shrink(0.)
    .height(30.)
    .gap(9.)
    .padding_xy(8., 0.)
    .radius(9.)
    .squircle()
    .hover(|s| s.fill(Paint::white(0.08)))
    .pressed(|s| s.fill(Paint::white(0.13)))
    .child(mark)
}

// A decorative transfer mark. Use the same Tangent artwork as About and Settings.
fn transfer_mark(cx: &Cx, t: &Transfer) -> El {
    thread_local! {
        static ARC: Bitmap = Bitmap::from_png(include_bytes!("../../../assets/onboarding/arc-logo.png"))
            .expect("bundled Arc logo");
    }
    let dot = |opacity| {
        el().size(4., 4.)
            .radius(2.)
            .fill(GOLD)
            .opacity(opacity)
            .decorative()
    };
    let browser = t.browser();
    let icon = t
        .sources
        .iter()
        .find(|s| s.browser == browser)
        .and_then(|s| s.icon.as_ref());
    let source = match icon {
        _ if browser == "Arc" => image(&ARC.with(Clone::clone))
            .fit(Fit::Contain)
            .size(48., 48.),
        Some(icon) => image(icon).fit(Fit::Contain).size(48., 48.),
        None => icon_slot(ornament("globe", 40., WHITE), 48.),
    };
    row()
        .key("transfer-mark")
        .align(Align::Center)
        .gap(6.)
        .height(52.)
        .shrink(0.)
        .pass_through()
        .decorative()
        .child(source.rotate(-10.).margin_xy(5., 0.).decorative())
        .child(dot(1.))
        .child(dot(0.66))
        .child(dot(0.36))
        .child(
            super::super::secant_about::emblem(cx, 46.)
                .rotate(9.)
                .margin_xy(5., 0.)
                .decorative(),
        )
}

fn group_detail(browser: &str, group: &Group) -> String {
    let own_spaces = crate::onboarding::transfer::has_own_spaces(browser);
    if group.locked == Some(Item::Tabs) && own_spaces {
        return "After approval".into();
    }
    let kind = if group.favorite_tiles {
        return format!("{} across all spaces", count(group.count, "tile"));
    } else if !group.space {
        "Folder"
    } else if own_spaces {
        "Space"
    } else {
        "Open tabs"
    };
    if group.locked.is_some() {
        format!("{kind}  ·  after approval")
    } else {
        format!(
            "{kind}  ·  {}",
            count(group.count, if group.space { "tab" } else { "link" })
        )
    }
}

fn summary(t: &Transfer, mut list: El, sink: &ActionSink) -> El {
    for (i, profile) in t.drafts.iter().enumerate() {
        let source = &t.sources[profile.source];
        let name = source.label();
        let nothing = profile.groups.is_empty() && !source.logins && !source.sessions;
        let included = profile.included && !nothing;
        let mixed = included && profile.selected.len() < profile.groups.len();
        let detail = if nothing {
            "Nothing to import".into()
        } else if !included {
            "Not selected".into()
        } else {
            let selected = profile.selected.iter().map(|&j| &profile.groups[j]);
            if profile.selected.is_empty() || selected.clone().all(|g| g.locked.is_some()) {
                String::new()
            } else if selected.clone().all(|g| g.favorite_tiles) {
                "Favorites only".into()
            } else {
                count(
                    selected
                        .filter(|g| !g.favorite_tiles)
                        .map(|g| g.count)
                        .sum(),
                    "saved tab",
                )
            }
        };
        let header = toggle(
            Choice::ToggleProfile(i),
            &format!("Profile {name}"),
            included,
            mixed,
            sink,
        )
        .disabled(nothing)
        .child(
            text(name)
                .shrink(1.)
                .min_width(0.)
                .truncate()
                .weight(610.)
                .font_size(15.)
                .ink(WHITE),
        )
        .child(
            row()
                .align(Align::Center)
                .child(
                    text("Profile")
                        .font_size(11.)
                        .weight(540.)
                        .ink(Paint::white(0.80)),
                )
                .padding_xy(6., 2.)
                .radius(5.)
                .squircle()
                .fill(Paint::white(0.09))
                .shrink(0.),
        )
        .child(el().grow())
        .child(
            text(detail)
                .font_size(12.)
                .ink(Paint::white(0.72))
                .shrink(0.),
        );
        let mut card = glass(column().role(Role::Group).label(name), 16.)
            .fill_width()
            .shrink(0.)
            .padding_xy(7., 5.)
            .child(header);
        if !profile.groups.is_empty() {
            card = card.child(
                el().height(1.)
                    .margin_xy(8., 3.)
                    .fill(Paint::white(0.10))
                    .decorative(),
            );
        }
        for (j, group) in profile.groups.iter().enumerate() {
            let selected = included && profile.selected.contains(&j);
            let detail = group_detail(&source.browser, group);
            let item = toggle(
                Choice::ToggleCollection(i, j),
                &format!("{name}, {}, {detail}", group.name),
                selected,
                false,
                sink,
            )
            .padding_sides([28., 0., 8., 0.])
            .child(collection_icon(group, 21.).shrink(0.))
            .child(
                text(&group.name)
                    .grow()
                    .min_width(0.)
                    .truncate()
                    .font_size(13.)
                    .weight(480.)
                    .ink(WHITE),
            )
            .child(
                text(detail)
                    .font_size(12.)
                    .ink(Paint::white(0.73))
                    .shrink(0.),
            )
            .opacity(if selected { 1. } else { 0.61 });
            card = card.child(item);
        }
        if !profile.warning.is_empty() {
            card = card.child(caption(&profile.warning).ink(GOLD));
        }
        list = list.child(card);
    }
    if t.has_logins() {
        list = list.child(option(
            "Saved passwords",
            "Passwords you already have in Tangent stay unchanged.",
            "key",
            Some(Choice::Passwords),
            Some(t.passwords),
            sink,
        ));
    } else if t.current().is_some_and(|s| !s.saves_passwords()) {
        list = list.child(option(
            "Saved passwords",
            &no_passwords(t.browser()),
            "key",
            None,
            None,
            sink,
        ));
    }
    if t.has_sessions() {
        list = list.child(option(
            "Stay signed in",
            "Copy sign-ins, so websites don’t ask you again.",
            "lock",
            Some(Choice::Sessions),
            Some(t.sessions),
            sink,
        ));
    }
    if t.needs_keychain_handoff() {
        list = list.child(caption(&approval_note(t)).font_size(13.));
    }
    list
}

fn approval_note(t: &Transfer) -> String {
    format!(
        "macOS may ask you once to allow access to your {} {}.",
        t.browser(),
        item_names(&t.protected_items())
    )
}

/// What didn't arrive, why, and one way to do only that again.
fn leftovers(t: &Transfer, mut list: El, sink: &ActionSink) -> El {
    let browser = t.browser();
    let several = t.sources.iter().filter(|s| s.browser == browser).count() > 1;
    if t.can_retry() {
        list = list.child(option(
            "Try again",
            "Brings over only what’s missing.",
            "arrow-clockwise",
            (!t.elsewhere).then_some(Choice::TryAgain),
            None,
            sink,
        ));
    }
    let mut rows: Vec<(String, Vec<Item>, Vec<&str>)> = Vec::new();
    for (source, left) in &t.left {
        let source = &t.sources[*source];
        if source.browser != browser {
            continue;
        }
        for part in left {
            let reason = left_reason(part, browser);
            let at = rows
                .iter()
                .position(|(r, ..)| *r == reason)
                .unwrap_or_else(|| {
                    rows.push((reason, Vec::new(), Vec::new()));
                    rows.len() - 1
                });
            let (_, items, names) = &mut rows[at];
            if !items.contains(&part.item) {
                items.push(part.item);
            }
            if !names.contains(&source.label()) {
                names.push(source.label());
            }
        }
    }
    for (reason, items, names) in rows {
        let title = capitalized(&item_names(&items));
        let detail = if several {
            format!("{}: {reason}", names.join(", "))
        } else {
            reason
        };
        list = list.child(
            glass(
                row()
                    .role(Role::Group)
                    .label(format!("Not imported: {title}. {detail}")),
                15.,
            )
            .fill_width()
            .shrink(0.)
            .align(Align::Center)
            .padding_xy(16., 9.)
            .gap(14.)
            .child(icon_slot(ornament("warning-circle", 22., GOLD), 30.))
            .child(
                column()
                    .grow()
                    .min_width(0.)
                    .gap(3.)
                    .child(text(&title).font_size(15.).weight(560.).ink(WHITE).wrap())
                    .child(text(&detail).font_size(13.).ink(Paint::white(0.72)).wrap()),
            ),
        );
    }
    list
}

fn browser_list(t: &Transfer, mut list: El, sink: &ActionSink) -> El {
    for (i, source) in t.sources.iter().enumerate() {
        let profiles = t
            .sources
            .iter()
            .enumerate()
            .filter(|(_, s)| s.browser == source.browser);
        let group = t.page == Page::Browsers;
        if group && t.sources[..i].iter().any(|s| s.browser == source.browser) {
            continue;
        }
        if !group && t.current().is_none_or(|s| s.browser != source.browser) {
            continue;
        }
        let done = if group {
            profiles.clone().all(|(j, _)| t.imported.contains(&j))
        } else {
            t.imported.contains(&i)
        };
        let count = profiles.count();
        let leftovers = group && done && t.browser_has_leftovers(&source.browser);
        let detail = if leftovers {
            "Some things were left out".into()
        } else if done {
            "Imported".into()
        } else if !group {
            source.browser.clone()
        } else if count > 1 {
            format!("{count} profiles")
        } else if source.name == "Default" {
            "Default profile".into()
        } else {
            source.name.clone()
        };
        let title = if group { &source.browser } else { &source.name };
        let glyph = if leftovers {
            "warning-circle"
        } else if done {
            "check-circle"
        } else if !group {
            "user-circle"
        } else {
            match source.browser.as_str() {
                "Chrome" => "google-chrome-logo",
                "Firefox" => "firefox-logo",
                "Arc" => "arc-logo",
                _ => "globe",
            }
        };
        let glyph = if phosphor(glyph).is_some() {
            glyph
        } else {
            "globe"
        };
        let action = if group {
            Choice::Browser(i)
        } else {
            Choice::Source(i)
        };
        let icon = if group && !done {
            source
                .icon
                .as_ref()
                .map(|bmp| image(bmp).size(30., 30.).decorative())
        } else {
            None
        }
        .unwrap_or_else(|| ornament(glyph, 22., WHITE));
        list = list.child(option_row(
            title,
            &detail,
            icon,
            (!done || leftovers).then_some(action),
            None,
            sink,
        ));
    }
    list
}

// An illustration only. Leave password entry entirely to macOS.
fn keychain_preview(item: &str) -> El {
    let choice = |label: &str, primary: bool| {
        row()
            .radius(999.)
            .padding_xy(13., 5.)
            .fill(if primary { GOLD } else { Paint::white(0.11) })
            .child(
                text(label)
                    .font_size(12.)
                    .weight(if primary { 620. } else { 480. })
                    .ink(if primary { INK } else { WHITE }),
            )
    };
    glass(column().gap(17.), 20.)
        .fill_width()
        .padding(20.)
        .fill(
            Gradient::vertical()
                .stop(0., Paint::white(0.14))
                .stop(1., Paint::white(0.065)),
        )
        .child(
            row()
                .align(Align::Center)
                .gap(15.)
                .child(
                    row()
                        .size(46., 46.)
                        .shrink(0.)
                        .radius(23.)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .fill(Paint::rgba8(255, 207, 125, 30))
                        .child(ornament("key", 27., GOLD)),
                )
                .child(
                    text(format!(
                        "Tangent wants to use your confidential information stored in “{item}” in your keychain."
                    ))
                    .grow()
                    .min_width(0.)
                    .font_size(13.)
                    .weight(540.)
                    .line_height(1.38)
                    .ink(WHITE)
                    .wrap(),
                ),
        )
        .child(
            row()
                .fill_width()
                .align(Align::Center)
                .gap(7.)
                .decorative()
                .child(choice("Always Allow", false))
                .child(el().grow())
                .child(choice("Deny", false))
                .child(choice("Allow", true)),
        )
}

pub(super) fn storage_explanation(item: &str, w: f32, h: f32, skip: bool, sink: &ActionSink) -> El {
    let compact = h < 540. || w < 500.;
    let width = (w - 48.).min(492.);
    let mut body = column()
        .width(width)
        .align(Align::Center)
        .gap(if compact { 12. } else { 20. })
        .child(heading("Protect your sign-ins", if compact { 24. } else { 40. }))
        .child(caption("Tangent uses your Mac’s Keychain to protect saved passwords and cookies on this Mac.").font_size(if compact { 13. } else { 16. }));
    if !compact {
        body = body.child(
            column()
                .fill_width()
                .align(Align::Center)
                .gap(9.)
                .child(caption("macOS prompt preview").font_size(12.).weight(550.))
                .child(keychain_preview(item)),
        );
    }
    let guidance = if compact {
        &format!(
            "If macOS asks about “{item}”, confirm it with your Mac login password and choose “Allow”."
        )
    } else {
        "If macOS asks, confirm with your Mac login password, or Touch ID if it’s offered, and choose “Allow”. Only macOS sees your password."
    };
    body = body.child(
        caption(guidance)
            .font_size(if compact { 13. } else { 14. })
            .ink(WHITE),
    );
    column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .padding_sides([0., 58., 0., 20.])
        .gap(if compact { 12. } else { 24. })
        .child(
            column()
                .key("storage-explanation")
                .width(width)
                .grow()
                .min_height(0.)
                .scroll()
                .align(Align::Center)
                .child(el().grow())
                .child(body.shrink(0.)),
        )
        .child(main_button(
            if skip { "Finish setup" } else { "Continue" },
            OnboardingAction::ConfirmStorage,
            sink,
        ))
        .child(el().grow().max_height(if compact {
            0.
        } else {
            (h - 530.).max(0.) * 0.5
        }))
}

const GUIDE_GAP: f32 = 16.;
const GUIDE_MARGIN: f32 = 12.;
// Clear of the window buttons and the sound control.
const GUIDE_TOP: f32 = 52.;

/// Where the guide goes beside a prompt that was found.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Spot {
    Below {
        left: f32,
        top: f32,
        width: f32,
    },
    Above {
        left: f32,
        bottom: f32,
        width: f32,
    },
    Beside {
        left: f32,
        top: f32,
        width: f32,
    },
    /// The prompt covers the view. Any text would be under it.
    Nowhere,
}

/// The first place with room, in the order people read: below, right, left,
/// above. `tall` and `side_tall` are what the guide needs at most.
fn guide_spot([x, y, pw, ph]: [f32; 4], w: f32, h: f32, tall: f32, side_tall: f32) -> Spot {
    let width = (w - 2. * GUIDE_MARGIN).min(400.);
    let left =
        (x + (pw - width) / 2.).clamp(GUIDE_MARGIN, (w - width - GUIDE_MARGIN).max(GUIDE_MARGIN));
    let below = (y + ph + GUIDE_GAP).max(GUIDE_TOP);
    if below + tall <= h - GUIDE_MARGIN {
        return Spot::Below {
            left,
            top: below,
            width,
        };
    }
    let side_top = y.min(h - GUIDE_MARGIN - side_tall).max(GUIDE_TOP);
    if side_top + side_tall <= h - GUIDE_MARGIN {
        let right = (x + pw + GUIDE_GAP).max(GUIDE_MARGIN);
        let room = w - GUIDE_MARGIN - right;
        if room >= 230. {
            return Spot::Beside {
                left: right,
                top: side_top,
                width: room.min(330.),
            };
        }
        let room = x - GUIDE_GAP - GUIDE_MARGIN;
        if room >= 230. {
            let width = room.min(330.);
            return Spot::Beside {
                left: x - GUIDE_GAP - width,
                top: side_top,
                width,
            };
        }
    }
    if y - GUIDE_GAP - tall >= GUIDE_TOP {
        return Spot::Above {
            left,
            bottom: h - y + GUIDE_GAP,
            width,
        };
    }
    Spot::Nowhere
}

/// The text next to a pending Keychain request. `prompt` is where the macOS
/// prompt is in this view, if it was found.
pub(super) fn keychain_companion_frame(
    item: &str,
    importing: bool,
    prompt: Option<[f32; 4]>,
    w: f32,
    h: f32,
) -> El {
    // A prompt outside this view, on another display for example, covers
    // nothing here and has no side to stand on.
    let prompt = prompt.filter(|[x, y, pw, ph]| *x < w && *y < h && x + pw > 0. && y + ph > 0.);
    if let Some(prompt) = prompt {
        return companion_beside(item, importing, prompt, w, h);
    }
    // Without a position, keep both instructions together near the bottom,
    // clear of the top corner controls and of where macOS puts panels.
    let compact = h < 600. || w < 560.;
    let short = h < 500.;
    let note = |label: &str| {
        caption(label)
            .font_size(13.)
            .line_height(if short { 1.2 } else { 1.4 })
            .max_width(w - 48.)
    };
    let guide = if compact {
        note(if short && w < 560. {
            "If macOS asks, choose “Allow”."
        } else {
            "If macOS asks, confirm with your Mac login password and choose “Allow”."
        })
        .ink(WHITE)
    } else {
        glass(column().align(Align::Center).gap(6.), 20.)
            .max_width(w - 48.)
            .padding_xy(22., 15.)
            .child(guide_title(&format!("Look for “{item}”")))
            .child(
                caption("If macOS asks, confirm with your Mac login password, or Touch ID if it’s offered, and choose “Allow”.")
                    .font_size(13.),
            )
    };

    let inset = if short {
        8.
    } else if compact {
        20.
    } else {
        h * 0.1
    };
    column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::End)
        .padding_sides([0., 0., 0., inset])
        .gap(if compact { 4. } else { 10. })
        .child(guide.key("keychain-companion-top").shrink(0.))
        .child(
            note(guide_detail(importing, short))
                .key("keychain-companion-bottom")
                .shrink(0.),
        )
}

fn guide_title(label: &str) -> El {
    row()
        .align(Align::Center)
        .gap(8.)
        .child(ornament("key", 18., GOLD).shrink(0.))
        .child(
            text(label)
                .font_size(17.)
                .weight(600.)
                .min_width(0.)
                .text_align(TextAlign::Center)
                .ink(WHITE)
                .wrap(),
        )
}

fn guide_detail(importing: bool, short: bool) -> &'static str {
    if importing {
        "“Deny” imports only what isn’t protected."
    } else if short {
        "This key protects your passwords and cookies."
    } else {
        "Tangent needs this key to protect saved passwords and cookies."
    }
}

fn companion_beside(item: &str, importing: bool, prompt: [f32; 4], w: f32, h: f32) -> El {
    let full = guide_spot(prompt, w, h, 176., 250.);
    let brief = full == Spot::Nowhere;
    // Little room: one short sentence is better than none.
    let spot = if brief {
        guide_spot(prompt, w, h, 44., 90.)
    } else {
        full
    };
    let place = match spot {
        Spot::Below { left, top, width } | Spot::Beside { left, top, width } => {
            column().left(left).top(top).width(width)
        }
        Spot::Above {
            left,
            bottom,
            width,
        } => column().left(left).bottom(bottom).width(width),
        Spot::Nowhere => return stack().fill_width().fill_height(),
    };
    let guide = if brief {
        place.child(
            caption("Confirm it here, then choose “Allow”.")
                .font_size(13.)
                .line_height(1.3)
                .ink(WHITE),
        )
    } else {
        let card = glass(column().align(Align::Center).gap(7.), 20.)
            .fill_width()
            .padding_xy(18., 14.)
            .child(guide_title(&format!("Allow “{item}”")))
            .child(
                caption("Enter your Mac login password in the macOS window, or use Touch ID if it’s offered. Then choose “Allow”.")
                    .font_size(13.)
                    .ink(WHITE),
            )
            .child(caption(guide_detail(importing, false)).font_size(12.).line_height(1.3));
        place.child(card)
    };
    stack().fill_width().fill_height().child(
        guide
            .key("keychain-guide")
            .align(Align::Center)
            .animate(motion::SNAPPY),
    )
}

pub(super) fn panel(
    cx: &mut Cx,
    t: &Transfer,
    import_only: bool,
    prompt: Option<[f32; 4]>,
    w: f32,
    h: f32,
    sink: &ActionSink,
) -> El {
    if t.page == Page::Committing
        && let Some(browser) = t.keychain_prompt.as_deref()
    {
        return keychain_companion_frame(&keychain_label(browser), true, prompt, w, h);
    }
    let wide = (w - 48.).clamp(260., 476.);
    let compact = h < 500.;
    let key = format!("transfer-list-{:?}", t.page);
    let mut list = column()
        .key(key.clone())
        .fill_width()
        .scroll()
        .gap(7.)
        .padding(2.);
    let mut actions = row().align(Align::Center).justify(Justify::Center).gap(10.);
    // From Settings there is nothing to start fresh or to continue with.
    let later = || {
        if import_only {
            return match (t.page, t.imported.is_empty()) {
                (Page::Discovering | Page::Reading, _) => {
                    link("Cancel", OnboardingAction::Close, sink)
                }
                (_, false) => link("Done", OnboardingAction::Close, sink),
                (_, true) => el(),
            };
        }
        link(
            if t.imported.is_empty() {
                "Start fresh"
            } else {
                "Continue"
            },
            OnboardingAction::Later,
            sink,
        )
    };
    let apply = || main_button("Done", OnboardingAction::Transfer(Choice::Review), sink);
    let mut message = t.warning.clone();
    let missing = t.left.keys().any(|i| t.sources[*i].browser == t.browser());
    let source = t.browser();
    let name = t.current().map_or("", |s| s.label());
    let (title, description) = match t.page {
        Page::Discovering | Page::Reading | Page::Committing => {
            let waiting = t.page == Page::Committing;
            if !waiting {
                actions = actions.child(later());
            }
            (
                if waiting {
                    "Bringing things over"
                } else if t.page == Page::Reading {
                    "Getting your preview ready"
                } else {
                    "Finding your browsers"
                }
                .to_owned(),
                if waiting {
                    let progress = if t.batch && t.drafts.len() > 1 {
                        format!("{name}  ·  ")
                    } else {
                        String::new()
                    };
                    format!("{progress}Your originals stay in {source}.")
                } else {
                    "Looking on this Mac…".into()
                },
            )
        }
        Page::Browsers | Page::Profiles => {
            list = browser_list(t, list, sink);
            actions = actions.child(later());
            if t.sources.is_empty() {
                actions = actions.child(main_button(
                    "Check again",
                    OnboardingAction::Transfer(Choice::Retry),
                    sink,
                ));
                (
                    "No profiles found".into(),
                    "Open your old browser on this Mac once, then check again.".into(),
                )
            } else if t.page == Page::Profiles {
                (
                    format!("Which {source} profile?"),
                    "Start with one profile. You can import another next.".into(),
                )
            } else {
                (
                    "Bring your browsers with you".into(),
                    "Tabs, bookmarks, passwords and sign-ins. Start with one browser.".into(),
                )
            }
        }
        Page::Summary => {
            list = summary(t, list, sink);
            actions = actions.child(link(
                "Customize",
                OnboardingAction::Transfer(Choice::Manual),
                sink,
            ));
            let can_import = t.pending().next().is_some() && !t.elsewhere;
            actions = actions.child(
                main_button(
                    &if w < 460. {
                        "Import".into()
                    } else {
                        format!("Import {source}")
                    },
                    OnboardingAction::Transfer(Choice::Commit),
                    sink,
                )
                .disabled(!can_import)
                .opacity(if can_import { 1. } else { 0.42 }),
            );
            (
                format!("Keep your {source} setup"),
                match t.joins() {
                    Some(name) => format!("Choose what to bring. It goes to the profile “{name}”."),
                    None => "Choose what to bring. Each profile stays separate in Tangent.".into(),
                },
            )
        }
        Page::Review => {
            let mut data = Vec::new();
            if t.count() > 0 {
                data.push(count(t.count(), "saved tab"));
            }
            if t.locked_selection() {
                data.push("Protected tabs".into());
            }
            if t.favorite_count() > 0 {
                data.push(count(t.favorite_count(), "favorite tile"));
            }
            if !t.can_import() && data.is_empty() {
                data.push("Choose data".into());
            }
            if t.history {
                data.push("History".into());
            }
            if t.passwords && t.current().is_some_and(|s| s.logins) {
                data.push("Passwords".into());
            }
            if t.password_file {
                data.push("Passwords from a file".into());
            }
            if t.sessions && t.current().is_some_and(|s| s.sessions) {
                data.push("Stay signed in".into());
            }
            list = list
                .child(option(
                    "What to bring",
                    &data.join("  ·  "),
                    "bookmarks",
                    Some(Choice::Data),
                    None,
                    sink,
                ))
                .child(option(
                    "Where it goes",
                    &format!(
                        "{}  →  {}",
                        t.profile_label(),
                        if !t.needs_space() {
                            "Profile only".into()
                        } else {
                            t.space_label()
                        }
                    ),
                    "stack",
                    Some(Choice::Destination),
                    None,
                    sink,
                ));
            if t.password_file {
                list = list.child(caption(
                    "You choose the file next. Delete it after importing.",
                ));
            }
            if t.needs_keychain_handoff() {
                list = list.child(caption(&approval_note(t)).font_size(13.));
            }
            // Back leads to the same choice when there's no room for both.
            if w >= 400. && !import_only {
                actions = actions.child(later());
            }
            if t.can_import() {
                actions = actions.child(
                    main_button(
                        if t.password_file {
                            "Choose file"
                        } else {
                            "Import"
                        },
                        OnboardingAction::Transfer(Choice::Commit),
                        sink,
                    )
                    .disabled(t.elsewhere)
                    .opacity(if t.elsewhere { 0.42 } else { 1. }),
                );
            } else {
                actions = actions.child(main_button(
                    "Choose data",
                    OnboardingAction::Transfer(Choice::Data),
                    sink,
                ));
            }
            (
                format!("Import from {source}"),
                format!("{name}  ·  Your originals stay in {source}."),
            )
        }
        Page::Data => {
            for (i, g) in t.groups.iter().enumerate() {
                list = list.child(option_row(
                    &g.name,
                    &if g.favorite_tiles {
                        format!(
                            "{} shared across this profile’s spaces",
                            count(g.count, "favorite tile")
                        )
                    } else {
                        group_detail(source, g)
                    },
                    collection_icon(g, 26.),
                    Some(Choice::Group(i)),
                    Some(t.selected.contains(&i)),
                    sink,
                ));
            }
            if t.current().is_some_and(|s| s.history) {
                list = list.child(option(
                    "Browsing history",
                    "Up to 5,000 pages from the last 90 days",
                    "clock-counter-clockwise",
                    Some(Choice::History),
                    Some(t.history),
                    sink,
                ));
            }
            let logins = t.current().is_some_and(|s| s.logins);
            let never = t.current().is_some_and(|s| !s.saves_passwords());
            list = list.child(option(
                "Saved passwords",
                &if logins {
                    "Passwords you already have in Tangent stay unchanged.".into()
                } else if never {
                    no_passwords(source)
                } else {
                    "No saved passwords found in this profile.".into()
                },
                "key",
                logins.then_some(Choice::Passwords),
                logins.then_some(t.passwords),
                sink,
            ));
            if t.current().is_some_and(|s| s.sessions) {
                list = list.child(option(
                    "Stay signed in",
                    "Copy sign-ins, so websites don’t ask you again.",
                    "lock",
                    Some(Choice::Sessions),
                    Some(t.sessions),
                    sink,
                ));
            } else {
                list = list.child(option(
                    "Stay signed in",
                    "No saved sessions found in this profile.",
                    "lock",
                    None,
                    None,
                    sink,
                ));
            }
            list = list.child(option(
                "Passwords from a file",
                "Only for a CSV file exported from a password manager.",
                "file-csv",
                Some(Choice::PasswordFile),
                Some(t.password_file),
                sink,
            ));
            actions = actions.child(apply());
            message.clear();
            (
                "What to bring".into(),
                "Pick the collections and profile data you want to keep.".into(),
            )
        }
        Page::Destination => {
            for (i, p) in t.profiles.iter().enumerate() {
                list = list.child(option(
                    &p.name,
                    "",
                    "user-circle",
                    Some(Choice::Profile(i)),
                    Some(t.profile == p.id),
                    sink,
                ));
            }
            if t.can_create {
                list = list.child(option(
                    "New profile",
                    &format!("Keep this {source} profile separate"),
                    "user-plus",
                    Some(Choice::NewProfile),
                    Some(t.profile == "new"),
                    sink,
                ));
            }
            if t.needs_space() {
                list = list.child(
                    text("Spaces")
                        .font_size(14.)
                        .weight(550.)
                        .ink(Paint::white(0.75))
                        .padding_xy(8., 6.),
                );
                if t.has_spaces() {
                    list = list.child(option(
                        &format!("Keep {source} spaces"),
                        "Keep space names, colors and icons where available",
                        "squares-four",
                        Some(Choice::Split),
                        Some(t.space == "split"),
                        sink,
                    ));
                }
                if let Some(p) = t.target() {
                    for (i, s) in p.spaces.iter().enumerate() {
                        list = list.child(option(
                            &s.name,
                            "Add a folder to this space",
                            "folder",
                            Some(Choice::Space(i)),
                            Some(t.space == s.id),
                            sink,
                        ));
                    }
                }
                list = list.child(option(
                    "One new space",
                    "Keep everything together",
                    "plus",
                    Some(Choice::NewSpace),
                    Some(t.space == "new"),
                    sink,
                ));
            }
            actions = actions.child(apply());
            message.clear();
            (
                "Where it goes".into(),
                "Profiles keep history and passwords separate. Spaces organize tabs.".into(),
            )
        }
        Page::Keychain => {
            let item = keychain_label(source);
            let items = item_names(&t.protected_items());
            list = list
                .align(Align::Center)
                .gap(18.)
                .child(
                    column()
                        .fill_width()
                        .align(Align::Center)
                        .shrink(0.)
                        .gap(8.)
                        .child(caption("macOS prompt preview").font_size(12.).weight(550.))
                        .child(keychain_preview(&item)),
                )
                .child(
                    column()
                        .align(Align::Center)
                        .gap(6.)
                        .shrink(0.)
                        .child(
                            caption(
                                "Confirm with your Mac login password or, if offered, Touch ID.",
                            )
                            .font_size(14.)
                            .ink(WHITE),
                        )
                        .child(caption("Then choose “Allow”.").font_size(14.)),
                )
                .child(
                    row()
                        .align(Align::Center)
                        .gap(6.)
                        .shrink(0.)
                        .child(ornament("lock", 14., GOLD))
                        .child(caption("Only macOS sees your password.").font_size(13.)),
                );
            actions = actions
                .child(
                    link(
                        if w < 400. {
                            "Skip"
                        } else if t.has_open_selection() {
                            "Import the rest"
                        } else {
                            "Not now"
                        },
                        OnboardingAction::Transfer(Choice::SkipProtected),
                        sink,
                    )
                    .disabled(t.elsewhere)
                    .opacity(if t.elsewhere { 0.42 } else { 1. }),
                )
                .child(
                    main_button(
                        "Continue",
                        OnboardingAction::Transfer(Choice::ConfirmKeychain),
                        sink,
                    )
                    .disabled(t.elsewhere)
                    .opacity(if t.elsewhere { 0.42 } else { 1. }),
                );
            message.clear();
            (
                format!("Unlock your {source} data"),
                format!("macOS asks once before Tangent can copy your {items}."),
            )
        }
        Page::Done => {
            let r = &t.receipt;
            message = r.warning.trim().into();
            let mut summary = Vec::new();
            if r.links > 0 {
                summary.push(count(r.links, "saved tab"));
            }
            if r.favorites > 0 {
                summary.push(count(r.favorites, "favorite tile"));
            }
            if r.spaces > 0 {
                summary.push(count(r.spaces, "new space"));
            }
            if t.profiles_created > 0 {
                summary.push(count(t.profiles_created, "new profile"));
            }
            if r.history > 0 {
                summary.push(format!("{} sent to History", count(r.history, "page")));
            }
            if r.passwords > 0 {
                summary.push(count(r.passwords, "password"));
            }
            if r.sessions > 0 {
                summary.push(format!("{} kept signed in", count(r.sessions, "site")));
            }
            if missing {
                list = leftovers(t, list, sink);
            }
            if r.overflow > 0 {
                list = list.child(caption(&format!(
                    "{} additional tabs are available in search.",
                    r.overflow
                )));
            }
            if r.dropped > 0 {
                list = list.child(caption(&format!(
                    "{} skipped, already here or over the limit.",
                    count(r.dropped, "link")
                )));
            }
            if r.passwords_kept > 0 {
                list = list.child(caption(&format!(
                    "{} already in Tangent, left as they were.",
                    count(r.passwords_kept, "password")
                )));
            }
            if r.sessions_kept > 0 {
                list = list.child(caption(&format!(
                    "{} you already use in Tangent kept {} sign-in there.",
                    count(r.sessions_kept, "site"),
                    if r.sessions_kept == 1 { "its" } else { "their" }
                )));
            }
            if r.passwords == 0 && t.current().is_some_and(|s| !s.saves_passwords()) {
                list = list.child(caption(&no_passwords(source)));
            }
            if t.password_file {
                list = list.child(caption("Remember to delete the password file."));
            }
            if t.imported.len() < t.sources.len() {
                actions = actions.child(link(
                    "Import another",
                    OnboardingAction::Transfer(Choice::Another),
                    sink,
                ));
            }
            actions = actions.child(primary(if import_only { "Done" } else { "Continue" }, sink));
            (
                if summary.is_empty() && message.is_empty() && (r.arrived() || !missing) {
                    "Nothing new was imported".into()
                } else if !r.arrived() && t.profiles_created == 0 {
                    if missing && t.imported.contains(&t.source) {
                        format!("Still in {source}")
                    } else {
                        "Nothing new was imported".into()
                    }
                } else if message.is_empty() && !missing {
                    format!("Imported from {source}")
                } else {
                    "Import summary".into()
                },
                if summary.is_empty() {
                    format!("Your originals stay in {source}.")
                } else {
                    summary.join("  ·  ")
                },
            )
        }
    };
    // In place of the introduction, where it's read before Import is pressed
    // and never scrolls away.
    let description = t.notice(import_only).unwrap_or(description);
    if !message.is_empty() {
        list = list.child(caption(&message).ink(GOLD));
    }
    if t.page == Page::Done && missing
        || matches!(
            t.page,
            Page::Summary
                | Page::Profiles
                | Page::Data
                | Page::Destination
                | Page::Browsers
                | Page::Review
                | Page::Keychain
        )
    {
        let width = (w - 44.).min(match t.page {
            Page::Summary => 582.,
            Page::Keychain => 442.,
            _ => 500.,
        });
        // Reserve the same amount inside the scroll content that the title
        // can travel. Scrolling never changes the viewport or scroll range.
        let travel: f32 = if w >= 750. && !cx.reduced_motion() {
            38.
        } else {
            0.
        };
        let scroll = cx.scroll_state(&key);
        let offset = scroll.map_or(0., |s| s.offset);
        let remaining = scroll.map_or(0., |s| s.max - s.offset);
        let docked = w < 460. || (!cx.reduced_motion() && offset > 10.);
        let shift = (travel - offset).max(0.);
        let fade = |top: bool, distance: f32| {
            let navy = if top {
                Paint::rgb8(10, 13, 30)
            } else {
                Paint::rgb8(17, 21, 43)
            };
            let (start, end) = if top {
                (navy, Paint::Clear)
            } else {
                (Paint::Clear, navy)
            };
            let shade = el()
                .left(0.)
                .right(0.)
                .height(32.)
                .fill(Gradient::vertical().stop(0., start).stop(1., end))
                .opacity((distance / 16.).clamp(0., 1.) * 0.96)
                .decorative()
                .pass_through();
            if top { shade.top(0.) } else { shade.bottom(0.) }
        };
        let region = column()
            .width(width)
            .shrink(1.)
            .min_height(0.)
            .clip()
            .child(
                list.shrink(1.)
                    .min_height(0.)
                    .padding_sides([4., 6. + travel, 4., 6.]),
            )
            .child(fade(true, offset - travel))
            .child(fade(false, remaining));
        let mut header = column()
            .key("transfer-heading")
            .translate(0., shift)
            .align(Align::Center)
            .gap(5.)
            .shrink(0.);
        // Keep the full list viewport in short windows and leave the top
        // corners clear for the window controls when the heading docks.
        if t.page == Page::Summary && h >= 600. && w >= 500. {
            header = header.child(transfer_mark(cx, t));
        }
        let header = header
            .child(heading(&title, if compact { 23. } else { 31. }).wrap())
            .child(caption(&description).font_size(13.).wrap());
        let controls = actions.key("transfer-footer").shrink(0.);
        return column()
            .fill_width()
            .fill_height()
            .align(Align::Center)
            .justify(Justify::Center)
            .padding_sides([18., 54. - travel, 18., 12.])
            .gap(if compact { 6. } else { 12. })
            .child(header)
            .child(region)
            .child(
                row()
                    .fill_width()
                    .shrink(0.)
                    .justify(if docked {
                        Justify::End
                    } else {
                        Justify::Center
                    })
                    .child(controls),
            );
    }
    list = list.max_height((h - 266.).max(84.));
    column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .padding_xy(18., if compact { 44. } else { 60. })
        .gap(if compact { 10. } else { 24. })
        .child(
            column()
                .align(Align::Center)
                .gap(9.)
                .max_width(w - 44.)
                .child(heading(&title, if compact { 23. } else { (w * 0.061).min(41.) }).wrap())
                .child(caption(&description)),
        )
        .child(column().width(wide).child(list))
        .child(actions)
}
