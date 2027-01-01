use super::*;
use crate::frame::secant_about::tests::{host, snapshot, themes};
use secant_kit::chrome::PALETTES;

const WINDOW: (f32, f32) = (360.0, 400.0);

fn account(key: u64, name: &str, address: &str) -> SignInAccount {
    SignInAccount {
        key,
        name: name.into(),
        address: address.into(),
        ..SignIn::sample().accounts[1].clone()
    }
}

/// Every state a person can meet, each with an account that's one line, two
/// lines or too long for the card.
fn states() -> Vec<(&'static str, SignIn)> {
    let base = SignIn {
        accounts: Vec::new(),
        others: Vec::new(),
        ..SignIn::sample()
    };
    let one = SignIn {
        state: SignInState::Confirm,
        accounts: vec![account(0, "Ada Lovelace", "ada.lovelace@example.com")],
        proceed: Some(1),
        first_name: "Ada".into(),
        others: vec![(2, "google.com".into())],
        ..base.clone()
    };
    let new = SignIn {
        accounts: vec![account(0, "Ada at Work", "ada@analytical.example")],
        shares: vec![SharedField::Name, SharedField::Email, SharedField::Picture],
        privacy: Some(1),
        terms: Some(2),
        proceed: Some(3),
        others: vec![(4, String::new())],
        ..one.clone()
    };
    let several = SignIn {
        provider: String::new(),
        accounts: vec![
            SignInAccount {
                provider: "google.com".into(),
                ..account(1, "Ada Lovelace", "ada.lovelace@example.com")
            },
            SignInAccount {
                provider: "github.com".into(),
                ..account(2, "ada", "ada")
            },
        ],
        logins: vec![(3, "idp.example".into())],
        others: vec![(4, "google.com".into()), (5, "github.com".into())],
        ..base.clone()
    };
    vec![
        ("one", one.clone()),
        ("choose", SignIn::sample()),
        ("new", new.clone()),
        (
            "long",
            SignIn {
                site: "accounts.a-remarkably-long-shop-name.example".into(),
                embedder: "a-page-with-another-long-name.example".into(),
                accounts: vec![account(
                    0,
                    "Augusta Ada King, Countess of Lovelace",
                    "augusta.ada.king.lovelace@analytical-engines.example",
                )],
                first_name: "Augusta Ada King of".into(),
                ..new
            },
        ),
        ("several", several),
        (
            "verifying",
            SignIn {
                state: SignInState::Verifying,
                proceed: None,
                others: Vec::new(),
                ..one.clone()
            },
        ),
        (
            "connecting",
            SignIn {
                state: SignInState::Connecting,
                ..base.clone()
            },
        ),
        (
            "signed-out",
            SignIn {
                state: SignInState::SignedOut,
                logins: vec![(1, "google.com".into())],
                ..base.clone()
            },
        ),
        (
            "failed",
            SignIn {
                state: SignInState::Failed,
                proceed: Some(1),
                details: Some(2),
                ..base
            },
        ),
    ]
}

fn show(facts: SignIn, spec: ThemeSpec) -> (Ui, Rc<Host>) {
    let host = host();
    let wire = host.clone();
    let mut ui = Ui::new(spec, move |cx| {
        let card = sign_in_card(cx, &Wire::Root(wire.clone()), SurfaceId(9), &facts);
        let page = Oklch::new(if cx.theme().dark { 0.24 } else { 0.985 }, 0.0, 0.0);
        stack()
            .fill_width()
            .fill_height()
            .fill(Paint::Raw(page, 1.0))
            .child(
                column()
                    .left(20.0)
                    .top(20.0)
                    .width(GALLERY_CARD)
                    .child(card),
            )
    });
    ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 90);
    (ui, host)
}

fn press(ui: &mut Ui, label: &str) {
    let (x, y) = ui.find_label(label).unwrap_or_else(|| panic!("no {label}"));
    ui.input(Input::PointerMove { x, y });
    ui.input(Input::PointerDown { x, y });
    ui.input(Input::PointerUp { x, y });
    ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
}

fn dark() -> ThemeSpec {
    PALETTES[0].spec(Appearance::Dark)
}

#[test]
fn every_answer_of_every_state_sends_its_own_key() {
    let labels: [(&str, &[(&str, u64)]); 9] = [
        ("one", &[("Continue as Ada", 1), ("Use another account", 2)]),
        (
            "choose",
            &[
                ("Ada Lovelace, ada.lovelace@example.com", 1),
                ("Ada at Work, ada@analytical.example", 2),
                ("Use another account", 3),
            ],
        ),
        (
            "new",
            &[
                ("Privacy policy", 1),
                ("Terms", 2),
                ("Continue as Ada", 3),
                ("Use another account", 4),
            ],
        ),
        (
            "long",
            &[
                ("Privacy policy", 1),
                ("Terms", 2),
                ("Continue", 3),
                ("Use another account", 4),
            ],
        ),
        (
            "several",
            &[
                ("Ada Lovelace, ada.lovelace@example.com · Google", 1),
                ("ada, ada · GitHub", 2),
                ("Sign in to idp.example", 3),
                ("Use another Google account", 4),
                ("Use another GitHub account", 5),
            ],
        ),
        ("verifying", &[]),
        ("connecting", &[]),
        ("signed-out", &[("Sign in to Google", 1)]),
        ("failed", &[("Close", 1), ("More details", 2)]),
    ];
    for ((state, facts), (named, answers)) in states().into_iter().zip(labels) {
        assert_eq!(state, named);
        assert_eq!(
            facts.keys(),
            answers.iter().map(|(_, key)| *key).collect::<Vec<_>>(),
            "{state}: drawn and walked in one order"
        );
        let (mut ui, host) = show(facts, dark());
        assert!(
            ui.diagnostics().is_empty(),
            "{state}: {:?}",
            ui.diagnostics()
        );
        for (label, key) in answers {
            // Let go beside it: nothing is taken.
            let (x, y) = ui
                .find_label(label)
                .unwrap_or_else(|| panic!("{state}: no {label}"));
            assert!(
                x > 20.0 && x < 20.0 + GALLERY_CARD && y < WINDOW.1,
                "{state}: {label} is off the card"
            );
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerMove { x: 1.0, y: 1.0 });
            ui.input(Input::PointerUp { x: 1.0, y: 1.0 });
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
            assert!(host.take_requests().is_empty(), "{state}: {label}");
            press(&mut ui, label);
            let choices = vec![*key];
            assert_eq!(
                host.take_requests(),
                [RootRequest::AnswerSurface {
                    id: SurfaceId(9),
                    action: SurfaceAction::Choose,
                    choices
                }],
                "{state}: {label}"
            );
        }
        press(&mut ui, "Dismiss");
        assert_eq!(
            host.take_requests(),
            [RootRequest::AnswerSurface {
                id: SurfaceId(9),
                action: SurfaceAction::Dismiss,
                choices: Vec::new()
            }],
            "{state}: the corner X"
        );
    }
}

#[test]
fn the_words_name_who_asks_and_what_they_get() {
    let of = |state: &str| {
        states()
            .into_iter()
            .find(|(name, _)| *name == state)
            .unwrap()
            .1
    };
    assert_eq!(
        (heading(&of("one")).as_str(), under(&of("one")).as_str()),
        ("Sign in to example.com", "with your Google account")
    );
    assert_eq!(
        shared(&of("new")),
        "example.com gets your name, email address and photo."
    );
    assert_eq!(
        under(&of("long")),
        "on a-page-with-another-long-name.example, with your Google account"
    );
    assert_eq!(heading(&of("failed")), "Google couldn’t sign you in");
    assert_eq!(under(&of("signed-out")), "You’re signed out of Google.");
    // Close to a known name isn't that name.
    let fake = SignIn {
        provider: "google.com.example".into(),
        ..of("one")
    };
    assert_eq!(under(&fake), "with your google.com.example account");
    let just = SignIn {
        shares: vec![SharedField::Email],
        ..of("new")
    };
    assert_eq!(shared(&just), "example.com gets your email address.");
}

#[test]
#[ignore = "writes PNGs; run on demand"]
fn sign_in_pngs() {
    let mut gpu = secant::gpu::Headless::new().expect("a GPU");
    let picture = |name: &str| {
        let dir = std::env::var("TANGENT_SIGN_IN_PICTURES").ok()?;
        let bytes = std::fs::read(std::path::Path::new(&dir).join(name)).ok()?;
        Some(std::sync::Arc::new(crate::ui_types::PngImage::from_bytes(
            bytes,
        )))
    };
    for (theme, spec) in
        themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
    {
        for (state, mut facts) in states() {
            facts.site_icon = picture("site.png");
            facts.provider_icon = if facts.provider.is_empty() {
                None
            } else {
                picture("provider.png")
            };
            for (index, account) in facts.accounts.iter_mut().enumerate() {
                account.picture = picture(&format!("account-{index}.png"));
            }
            let (ui, _) = show(facts, spec);
            snapshot(&mut gpu, &ui, WINDOW, &format!("sign-in-{state}-{theme}"));
        }
    }
}

/// The card beside a prompt built from the same parts, over a white page and
/// a black one, in a deep blue Space: the two are the same material.
#[test]
#[ignore = "writes PNGs; run on demand"]
fn sign_in_beside_a_prompt_pngs() {
    let mut gpu = secant::gpu::Headless::new().expect("a GPU");
    let blue = secant_kit::chrome::Palette {
        name: "blue",
        l: 0.42,
        s: 0.75,
        h: 268.0,
    };
    let spec = blue.spec(secant::theme::Appearance::Dark);
    for (page, l) in [("white", 1.0), ("black", 0.16)] {
        let host = host();
        let wire = host.clone();
        let facts = SignIn {
            site_icon: None,
            ..SignIn::sample()
        };
        let mut ui = Ui::new(spec, move |cx| {
            let craft = Craft::of(cx.theme());
            let prompt = shell(cx, SurfaceId(8), "prompt")
                .child(header(
                    medallion(&craft, Sign::Key, Tone::Plain),
                    title("Sign in to example.com with google.com"),
                    None,
                    Some(dismiss(&craft, &Wire::Root(wire.clone()), SurfaceId(8))),
                ))
                .child(well(&craft).child(well_row().child(body("Choose an account"))));
            let card = sign_in_card(cx, &Wire::Root(wire.clone()), SurfaceId(9), &facts);
            stack()
                .fill_width()
                .fill_height()
                .fill(Paint::Raw(Oklch::new(l, 0.0, 0.0), 1.0))
                .child(
                    column()
                        .left(20.0)
                        .top(20.0)
                        .width(GALLERY_CARD)
                        .child(prompt),
                )
                .child(
                    column()
                        .left(360.0)
                        .top(20.0)
                        .width(GALLERY_CARD)
                        .child(card),
                )
        });
        ui.settle(700.0, 280.0, 1.0 / 60.0, 90);
        snapshot(&mut gpu, &ui, (700.0, 280.0), &format!("beside-{page}"));
    }
}
