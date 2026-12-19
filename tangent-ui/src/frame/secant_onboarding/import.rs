//! Progressive disclosure. Browser > profile (only if needed) > summary.
//! Each detail page edits the same draft. Only the review action commits.
use super::*;
use crate::onboarding::transfer::{Choice, Group, Page, Transfer};
const GOLD: Paint = Paint::Rgba([1., 0.81, 0.49, 1.]);

fn count(n: usize, singular: &str) -> String {
    format!("{n} {singular}{}", if n == 1 { "" } else { "s" })
}

fn keychain_label(browser: &str) -> String {
    match browser {
        "Edge" => "Microsoft Edge Safe Storage".into(),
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

fn arc_toggle(choice: Choice, label: &str, checked: bool, mixed: bool, sink: &ActionSink) -> El {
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
fn arc_transfer_mark(cx: &Cx) -> El {
    thread_local! {
        static ARC: Bitmap = Bitmap::from_png(include_bytes!("../../../assets/onboarding/arc-logo.png"))
            .expect("bundled Arc logo");
    }
    let dot = |opacity| {
        el().size(4., 4.).radius(2.).fill(GOLD).opacity(opacity).decorative()
    };
    row()
        .key("arc-transfer-mark")
        .align(Align::Center)
        .gap(6.)
        .height(52.)
        .shrink(0.)
        .pass_through()
        .decorative()
        .child(
            image(&ARC.with(Clone::clone))
                .fit(Fit::Contain)
                .size(48., 48.)
                .rotate(-10.)
                .margin_xy(5., 0.)
                .decorative(),
        )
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

fn arc_summary(t: &Transfer, mut list: El, sink: &ActionSink) -> El {
    for (i, profile) in t.arc.iter().enumerate() {
        let name = &t.sources[profile.source].name;
        let included = !profile.selected.is_empty();
        let mixed = included && profile.selected.len() < profile.groups.len();
        let detail = if profile.groups.is_empty() {
            "Nothing to import".into()
        } else if !included {
            "Not selected".into()
        } else {
            let selected = profile.selected.iter().map(|&j| &profile.groups[j]);
            if selected.clone().all(|g| g.favorite_tiles) {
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
        let header = arc_toggle(
            Choice::ToggleProfile(i),
            &format!("Profile {name}"),
            included,
            mixed,
            sink,
        )
        .disabled(profile.groups.is_empty())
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
            let selected = profile.selected.contains(&j);
            let detail = if group.favorite_tiles {
                format!("{} across all spaces", count(group.count, "tile"))
            } else {
                let kind = if group.icon.is_empty() {
                    "Folder"
                } else {
                    "Space"
                };
                format!("{kind}  ·  {}", count(group.count, "tab"))
            };
            let item = arc_toggle(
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
    if t.arc_has_sessions() {
        list = list.child(option(
            "Stay signed in",
            "Copy sign-ins from selected profiles with Keychain access.",
            "lock",
            Some(Choice::Sessions),
            Some(t.sessions),
            sink,
        ));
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
        let detail = if done {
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
        let glyph = if done {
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
            (!done).then_some(action),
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
                    text(&format!(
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
            column().fill_width().align(Align::Center).gap(9.)
                .child(caption("macOS prompt preview").font_size(12.).weight(550.))
                .child(keychain_preview(item)),
        );
    }
    let guidance = if compact {
        &format!("If macOS asks about “{item}”, enter your login keychain password in the macOS dialog and choose “Allow”.")
    } else {
        "If prompted, enter your login keychain password in the macOS dialog and choose “Allow”. Only macOS receives your password."
    };
    body = body.child(caption(guidance).font_size(if compact { 13. } else { 14. }).ink(WHITE));
    column().fill_width().fill_height().align(Align::Center)
        .padding_sides([0., 58., 0., 20.]).gap(if compact { 12. } else { 24. })
        .child(column().key("storage-explanation").width(width).grow().min_height(0.).scroll()
            .align(Align::Center).child(el().grow()).child(body.shrink(0.)))
        .child(main_button(if skip { "Finish setup" } else { "Continue" }, OnboardingAction::ConfirmStorage, sink))
        .child(el().grow().max_height(if compact { 0. } else { (h - 530.).max(0.) * 0.5 }))
}

pub(super) fn keychain_companion_frame(item: &str, importing: bool, w: f32, h: f32) -> El {
    // The host centers this view on its display. The lookup signal carries
    // neither a dialog frame nor a guarantee that macOS will show a prompt.
    let compact = h < 600. || w < 560.;
    let guide = if compact {
        caption(if w < 560. && h < 440. {
            "If asked, choose “Allow”."
        } else {
            "If macOS asks, use your Mac login password and click “Allow”."
        })
        .font_size(13.)
        .max_width(w - if h < 440. { 184. } else { 48. })
        .ink(WHITE)
    } else {
        glass(column().align(Align::Center).gap(6.), 20.)
            .max_width(w - 48.)
            .padding_xy(22., 15.)
            .child(
                row()
                    .align(Align::Center)
                    .gap(8.)
                    .child(ornament("key", 18., GOLD).shrink(0.))
                    .child(
                        text(&format!("Look for “{item}”"))
                            .font_size(17.)
                            .weight(600.)
                            .min_width(0.)
                            .text_align(TextAlign::Center)
                            .ink(WHITE)
                            .wrap(),
                    ),
            )
            .child(
                caption("If macOS asks, use your Mac login password and click “Allow”.")
                    .font_size(13.),
            )
    };

    // Leave extra room for taller or vertically offset prompts. Reserve the
    // top corners for the native window controls and the sound button.
    let half_gap = (h * 0.5 - if compact { 96. } else { 158. }).clamp(130., 172.);
    let side = (h * 0.5 - half_gap).max(0.);
    let mut hint = column().align(Align::Center).gap(6.).child(guide);
    if !compact {
        hint = hint.child(ornament("caret-down", 18., GOLD));
    }
    column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .child(
            column()
                .height(side)
                .shrink(0.)
                .align(Align::Center)
                .justify(Justify::End)
                .child(hint.key("keychain-companion-top").shrink(0.)),
        )
        .child(el().grow().decorative())
        .child(
            column()
                .height(side)
                .shrink(0.)
                .max_width(w - 48.)
                .align(Align::Center)
                .child(
                    caption(if importing {
                        "“Deny” skips sign-ins and imports the rest."
                    } else {
                        "Tangent needs this key to protect saved passwords and cookies."
                    })
                        .key("keychain-companion-bottom")
                        .font_size(13.),
                ),
        )
}

pub(super) fn panel(cx: &mut Cx, t: &Transfer, w: f32, h: f32, sink: &ActionSink) -> El {
    if t.page == Page::Committing {
        if let Some(browser) = t.keychain_prompt.as_deref() {
            return keychain_companion_frame(&keychain_label(browser), true, w, h);
        }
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
    let later = || {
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
    let source = t.current().map(|s| s.browser.as_str()).unwrap_or("");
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
                    if t.needs_keychain_for_sessions() {
                        let item = keychain_label(if t.arc_batch { "Arc" } else { source });
                        format!(
                            "Allow Keychain access for “{item}” if macOS prompts. Your originals stay in place."
                        )
                    } else {
                        "Your originals stay in place.".into()
                    }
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
                    "Start with one browser. You can import from another right after.".into(),
                )
            }
        }
        Page::Arc => {
            list = arc_summary(t, list, sink);
            actions = actions.child(link(
                "Customize",
                OnboardingAction::Transfer(Choice::Manual),
                sink,
            ));
            let can_import = t.pending_arc().next().is_some();
            actions = actions.child(
                main_button(
                    "Import Arc",
                    OnboardingAction::Transfer(Choice::Commit),
                    sink,
                )
                .disabled(!can_import)
                .opacity(if can_import { 1. } else { 0.42 }),
            );
            (
                "Keep your Arc setup".into(),
                "Choose what to bring. Each profile stays separate in Tangent.".into(),
            )
        }
        Page::Review => {
            let mut data = Vec::new();
            if t.needs_space() {
                data.push(count(t.count(), "saved tab"));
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
            if t.passwords {
                data.push("Passwords from CSV".into());
            }
            if t.sessions {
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
            if t.passwords {
                list = list.child(caption(
                    "Choose your exported CSV when prompted. Delete it after importing.",
                ));
            }
            if t.needs_keychain_handoff() {
                list = list.child(
                    caption("Copying sign-ins requires Keychain access on this Mac.")
                        .font_size(13.),
                );
            }
            actions = actions.child(later());
            if t.can_import() {
                actions = actions.child(main_button(
                    if t.passwords {
                        "Choose CSV & import"
                    } else {
                        "Import"
                    },
                    OnboardingAction::Transfer(Choice::Commit),
                    sink,
                ));
            } else {
                actions = actions.child(main_button(
                    "Choose data",
                    OnboardingAction::Transfer(Choice::Data),
                    sink,
                ));
            }
            let name = t.current().map(|s| s.name.as_str()).unwrap_or("");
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
                        count(g.count, "saved tab")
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
            list = list.child(option(
                "Saved passwords",
                "From an exported CSV. Existing passwords stay unchanged.",
                "key",
                Some(Choice::Passwords),
                Some(t.passwords),
                sink,
            ));
            if t.current().is_some_and(|s| s.sessions) {
                let detail = if matches!(source, "Firefox" | "Zen") {
                    "Copy sign-ins from this profile."
                } else {
                    "Copy sign-ins from this profile with Keychain access."
                };
                list = list.child(option(
                    "Stay signed in",
                    detail,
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
                if t.groups.iter().any(|g| !g.icon.is_empty()) {
                    list = list.child(option(
                        "Keep Arc spaces",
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
            let browser = t.keychain_browser().unwrap_or(source);
            let item = keychain_label(browser);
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
                            caption("Enter your Mac login password in the macOS dialog.")
                                .font_size(14.)
                                .ink(WHITE),
                        )
                        .child(caption("Choose “Allow” for this import only.").font_size(14.)),
                )
                .child(
                    row()
                        .align(Align::Center)
                        .gap(6.)
                        .shrink(0.)
                        .child(ornament("lock", 14., GOLD))
                        .child(caption("Your sign-ins stay on this Mac.").font_size(13.)),
                );
            actions = actions
                .child(link(
                    if t.has_non_session_selection() {
                        "Import without sign-ins"
                    } else {
                        "Skip sign-ins"
                    },
                    OnboardingAction::Transfer(Choice::SkipSessionsAndCommit),
                    sink,
                ))
                .child(main_button(
                    "Continue",
                    OnboardingAction::Transfer(Choice::ConfirmKeychain),
                    sink,
                ));
            message.clear();
            (
                "Stay signed in".into(),
                format!(
                    "macOS may ask permission to copy your sign-ins from {browser}."
                ),
            )
        }
        Page::Done => {
            let r = &t.receipt;
            message = r.warning.clone();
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
            if t.arc_batch && t.profiles_created > 0 {
                summary.push(count(t.profiles_created, "new profile"));
            } else if r.profile {
                summary.push("New profile".into());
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
            if r.overflow > 0 {
                list = list.child(caption(&format!(
                    "{} additional tabs are available in search.",
                    r.overflow
                )));
            }
            if r.dropped > 0 {
                list = list.child(caption(&format!(
                    "{} duplicates or over-limit links skipped.",
                    r.dropped
                )));
            }
            if t.passwords {
                list = list.child(caption("Remember to delete your exported CSV."));
            }
            if t.imported.len() < t.sources.len() {
                list = list.child(caption("You can bring in another browser or profile now."));
                actions = actions.child(link(
                    "Import another",
                    OnboardingAction::Transfer(Choice::Another),
                    sink,
                ));
            }
            actions = actions.child(primary("Continue", sink));
            (
                if message.is_empty() {
                    format!("Imported from {source}")
                } else {
                    "Import summary".into()
                },
                summary.join("  ·  "),
            )
        }
    };
    if !message.is_empty() {
        list = list.child(caption(&message).ink(GOLD));
    }
    if matches!(
        t.page,
        Page::Arc
            | Page::Profiles
            | Page::Data
            | Page::Destination
            | Page::Browsers
            | Page::Review
            | Page::Keychain
    ) {
        let width = (w - 44.).min(match t.page {
            Page::Arc => 582.,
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
        if t.page == Page::Arc && h >= 600. && w >= 500. {
            header = header.child(arc_transfer_mark(cx));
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
