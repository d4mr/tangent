//! The card a site opens to sign in with an account elsewhere.

use super::*;
use crate::surfaces::{SharedField, SignIn, SignInAccount, SignInReason, SignInState};

/// The names people know the large providers by. Exact domains only: any
/// other is named by the domain itself, never by a guess.
const PROVIDERS: [(&str, &str); 9] = [
    ("google.com", "Google"),
    ("apple.com", "Apple"),
    ("microsoft.com", "Microsoft"),
    ("live.com", "Microsoft"),
    ("facebook.com", "Facebook"),
    ("github.com", "GitHub"),
    ("linkedin.com", "LinkedIn"),
    ("x.com", "X"),
    ("yahoo.com", "Yahoo"),
];

fn provider_name(domain: &str) -> &str {
    PROVIDERS
        .iter()
        .find(|(known, _)| *known == domain)
        .map_or(domain, |(_, name)| name)
}

pub(super) fn heading(facts: &SignIn) -> String {
    let site = &facts.site;
    match (facts.state, facts.reason) {
        (SignInState::Failed, _) if facts.provider.is_empty() => {
            format!("Couldn’t sign in to {site}")
        }
        (SignInState::Failed, _) => {
            format!("{} couldn’t sign you in", provider_name(&facts.provider))
        }
        (SignInState::Verifying | SignInState::Connecting, _) => format!("Signing in to {site}…"),
        (_, SignInReason::SignIn) => format!("Sign in to {site}"),
        (_, SignInReason::SignUp) => format!("Sign up for {site}"),
        (_, SignInReason::Use) => format!("Use {site}"),
        (_, SignInReason::Continue) => format!("Continue to {site}"),
    }
}

/// The line under the heading. A frame of another site also names the page
/// it's on, in every state.
fn under(facts: &SignIn) -> String {
    let provider = provider_name(&facts.provider);
    let line = match facts.state {
        SignInState::Failed => "Try again in a moment.".into(),
        // The spinner's words say it.
        SignInState::Connecting => String::new(),
        SignInState::SignedOut if provider.is_empty() => "Sign in to your account first.".into(),
        SignInState::SignedOut => format!("You’re signed out of {provider}."),
        _ if provider.is_empty() => "with one of your accounts".into(),
        _ => format!("with your {provider} account"),
    };
    match (facts.embedder.as_str(), line.as_str()) {
        ("", _) => line,
        (page, "") => format!("on {page}"),
        (page, _) if line.starts_with("with") => format!("on {page}, {line}"),
        (page, _) => format!("on {page}. {line}"),
    }
}

/// "reddit.com gets your name, email address and photo."
fn shared(facts: &SignIn) -> String {
    let words: Vec<&str> = facts
        .shares
        .iter()
        .map(|field| match field {
            SharedField::Name => "name",
            SharedField::Email => "email address",
            SharedField::Username => "username",
            SharedField::Phone => "phone number",
            SharedField::Picture => "photo",
        })
        .collect();
    let list = match words.split_last() {
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    format!("{} gets your {list}.", facts.site)
}

fn picture(png: Option<&crate::state::Png>) -> Option<Bitmap> {
    png.and_then(crate::frame::secant_favicons::bitmap)
}

/// Who asks, with whose account beside it.
fn asker(craft: &Craft, facts: &SignIn) -> El {
    let site = match picture(facts.site_icon.as_ref()) {
        Some(icon) => image(&icon)
            .size(28.0, 28.0)
            .radius(8.0)
            .squircle()
            .decorative(),
        None => recessed(
            row()
                .size(28.0, 28.0)
                .radius(8.0)
                .squircle()
                .align(Align::Center)
                .justify(Justify::Center),
            craft,
        )
        .child(line(Glyph::Globe, 15.0, Ink::Quiet))
        .decorative(),
    };
    let Some(provider) = picture(facts.provider_icon.as_ref()) else {
        return site;
    };
    let badge = row()
        .left(17.0)
        .top(17.0)
        .size(18.0, 18.0)
        .radius(9.0)
        .fill(Paint::white(1.0))
        .hairline(Paint::black(0.14))
        .border_place(BorderPlace::Outside)
        .align(Align::Center)
        .justify(Justify::Center)
        .child(image(&provider).size(12.0, 12.0).decorative())
        .decorative();
    stack()
        .size(35.0, 35.0)
        .child(site.left(0.0).top(0.0))
        .child(badge)
}

fn face(craft: &Craft, account: &SignInAccount) -> El {
    if let Some(photo) = picture(account.picture.as_ref()) {
        return image(&photo).size(32.0, 32.0).radius(16.0).decorative();
    }
    let letter: String = account
        .name
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    recessed(
        row()
            .size(32.0, 32.0)
            .radius(16.0)
            .align(Align::Center)
            .justify(Justify::Center),
        craft,
    )
    .child(text(letter).font_size(13.0).weight(600.0).ink(Ink::Quiet))
    .decorative()
}

fn last_used(theme: &Theme) -> El {
    row()
        .height(19.0)
        .padding_xy(7.5, 0.0)
        .radius(9.5)
        .align(Align::Center)
        .fill(Paint::Raw(
            theme.accent,
            if theme.dark { 0.22 } else { 0.14 },
        ))
        .child(
            text("Last used")
                .font_size(10.5)
                .weight(600.0)
                .ink(Ink::Accent),
        )
}

fn account_row(cx: &Cx, wire: &Wire, id: SurfaceId, account: &SignInAccount, busy: bool) -> El {
    let theme = cx.theme();
    let craft = Craft::of(theme);
    let mut detail = account.address.clone();
    if !account.provider.is_empty() {
        let at = provider_name(&account.provider);
        detail = if detail.is_empty() {
            at.into()
        } else {
            format!("{detail} · {at}")
        };
    }
    let lone = detail.is_empty() || detail == account.name;
    let name = text(account.name.clone())
        .font_size(13.0)
        .weight(600.0)
        .line_height(1.25)
        .ink(Ink::Primary)
        .truncate();
    let words = column()
        .grow()
        .min_width(0.0)
        .gap(1.0)
        .child(name)
        .children((!lone).then(|| {
            text(detail.clone())
                .font_size(11.5)
                .line_height(1.3)
                .ink(Ink::Quiet)
                .truncate()
        }));
    let row = row()
        .fill_width()
        .min_height(50.0)
        .padding_xy(8.0, 7.0)
        .gap(10.0)
        .align(Align::Center)
        .radius(8.0)
        .squircle()
        .child(face(&craft, account))
        .child(words)
        .children(busy.then(searching_mark))
        .children(account.last_used.then(|| last_used(theme)));
    if account.key == 0 {
        return row;
    }
    let (hover, press) = (craft.wash.hover, craft.wash.press);
    row.key(format!("account-{}", account.key))
        .role(Role::Button)
        .label(if lone {
            account.name.clone()
        } else {
            format!("{}, {detail}", account.name)
        })
        .focusable()
        .press_keeps_focus()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(hover))
        .pressed(move |s| s.fill(press))
        // On release, so that dragging off a row takes nothing.
        .on_press(answer(wire, id, SurfaceAction::Choose, vec![account.key]))
}

/// What the site gets, with its terms as words of the sentence.
fn gets(wire: &Wire, id: SurfaceId, facts: &SignIn) -> El {
    let word = |words: &str| {
        text(words.to_string())
            .font_size(11.5)
            .line_height(1.35)
            .ink(Ink::Quiet)
    };
    let term = |words: &str, label: &str, key: u64| {
        row()
            .role(Role::Link)
            .label(label)
            .focusable()
            .native_cursor(Cursor::Pointer)
            .group("sign-in-term")
            .pressed(|s| s.opacity(0.62))
            .child(word(words).ink(Ink::Primary).weight(550.0))
            .child(
                el().left(0.0)
                    .right(0.0)
                    .bottom(0.0)
                    .height(1.0)
                    .fill(Ink::Primary)
                    .opacity(0.0)
                    .group_hover("sign-in-term", |s| s.opacity(1.0))
                    .decorative()
                    .pass_through(),
            )
            .on_press(answer(wire, id, SurfaceAction::Choose, vec![key]))
    };
    let privacy = facts
        .privacy
        .map(|key| term("privacy policy", "Privacy policy", key));
    let terms = facts.terms.map(|key| term("terms", "Terms", key));
    let both = privacy.is_some() && terms.is_some();
    let mut said = column()
        .fill_width()
        .padding_sides([12.0, 9.0, 12.0, 10.0])
        .gap(1.0)
        .child(word(&shared(facts)).wrap());
    if privacy.is_some() || terms.is_some() {
        said = said.child(
            row()
                .gap(3.5)
                .child(word("See its"))
                .children(privacy)
                .children(both.then(|| word("and")))
                .children(terms),
        );
    }
    said
}

pub(super) fn sign_in_card(cx: &Cx, wire: &Wire, id: SurfaceId, facts: &SignIn) -> El {
    let craft = Craft::of(cx.theme());
    let busy = matches!(
        facts.state,
        SignInState::Verifying | SignInState::Connecting
    );
    let mut card = shell(cx, id, &heading(facts))
        .shortcut(
            "escape",
            answer(wire, id, SurfaceAction::Dismiss, Vec::new()),
        )
        .child(header(
            asker(&craft, facts),
            title(heading(facts)),
            Some(under(facts))
                .filter(|line| !line.is_empty())
                .map(|line| {
                    text(line)
                        .font_size(12.0)
                        .line_height(1.3)
                        .ink(Ink::Quiet)
                        .wrap()
                }),
            Some(dismiss(&craft, wire, id)),
        ));
    if !facts.accounts.is_empty() {
        let rows = facts
            .accounts
            .iter()
            .map(|account| account_row(cx, wire, id, account, busy));
        let mut list = well(&craft).child(
            column()
                .fill_width()
                .max_height(216.0)
                .scroll()
                .padding(4.0)
                .gap(2.0)
                .children(rows),
        );
        if !facts.shares.is_empty() {
            list = list.child(rule(&craft, 12.0)).child(gets(wire, id, facts));
        }
        card = card.child(list);
    } else if busy {
        card = card.child(
            row()
                .align(Align::Center)
                .gap(7.0)
                .child(searching_mark())
                .child(note(format!(
                    "Connecting to {}…",
                    provider_name(&facts.provider)
                ))),
        );
    }
    let button = |label: &str, look: Look, key: u64| Answer {
        letters: label.chars().count(),
        el: answer_face(cx.theme(), label, look).on_press(answer(
            wire,
            id,
            SurfaceAction::Choose,
            vec![key],
        )),
    };
    let mut main = Vec::new();
    let mut quiet = Vec::new();
    if let Some(key) = facts.proceed {
        main.push(match facts.state {
            SignInState::Failed => button("Close", Look::Ghost, key),
            _ => button(&proceed_label(facts), Look::Filled, key),
        });
    }
    for (index, (key, provider)) in facts.logins.iter().enumerate() {
        let label = format!("Sign in to {}", provider_name(provider));
        // The way on when nothing else is.
        if index == 0 && facts.state == SignInState::SignedOut {
            main.push(button(&label, Look::Filled, *key));
        } else {
            quiet.push(button(&label, Look::Quiet, *key));
        }
    }
    for (key, provider) in &facts.others {
        let label = if facts.others.len() == 1 || provider.is_empty() {
            "Use another account".to_string()
        } else {
            format!("Use another {} account", provider_name(provider))
        };
        quiet.push(button(&label, Look::Quiet, *key));
    }
    if let Some(key) = facts.details {
        quiet.push(button("More details", Look::Quiet, key));
    }
    if main.is_empty() && quiet.is_empty() {
        return card;
    }
    // The quiet answers stand under one another, close to the card's foot.
    let foot = if quiet.is_empty() { 0.0 } else { -5.0 };
    let main = (!main.is_empty()).then(|| answer_stack(main, Vec::new()));
    let quiet = quiet.into_iter().map(|answer| answer.el.fill_width());
    card.child(
        column()
            .fill_width()
            .gap(4.0)
            .margin_sides([0.0, 0.0, 0.0, foot])
            .children(main)
            .children(quiet),
    )
}

/// A first name that would crowd the button is left out.
fn proceed_label(facts: &SignIn) -> String {
    match facts.first_name.trim() {
        "" => "Continue".into(),
        name if name.chars().count() > 18 => "Continue".into(),
        name => format!("Continue as {name}"),
    }
}

#[cfg(test)]
#[path = "sign_in_tests.rs"]
mod tests;
