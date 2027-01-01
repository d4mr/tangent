//! Translation controls shared by every platform backend.
use super::secant_about::{Craft, Mark, Weight, button_label, mark, push_button, rule};
use super::secant_sidebar::{Host, RootRequest};
use super::translation::{Action, Model, Stage};
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph, loader};
use std::rc::Rc;

pub(super) const PANEL: &str = "translation-panel";

fn press(host: &Rc<Host>, action: Action) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(RootRequest::Translation(action.clone()))
}

fn language(model: &Model, id: &str) -> String {
    match id {
        "" | "und" => "Choose language".into(),
        _ => model
            .languages
            .iter()
            .find(|l| l.id == id)
            .map_or_else(|| id.into(), |l| l.name.clone()),
    }
}

fn choice(name: &str, value: String) -> El {
    row()
        .fill_width()
        .height(36.)
        .padding_xy(10., 0.)
        .gap(8.)
        .align(Align::Center)
        .radius(7.)
        .label(format!("{name} {value}"))
        .child(text(name).font_size(12.).ink(Ink::Quiet).width(40.))
        .child(
            text(value)
                .font_size(13.)
                .weight(500.)
                .ink(Ink::Primary)
                .grow()
                .min_width(0.)
                .truncate(),
        )
}

pub(super) fn element(cx: &mut Cx, m: &Model, host: &Rc<Host>, width: f32, height: f32) -> El {
    let craft = Craft::of(cx.theme());
    let wash = craft.wash;
    let w = 306_f32.min(width - 16.);
    let (center, top) = m
        .anchor
        .map_or((width * 0.5, 44.), |[x, y, w, h]| (x + w * 0.5, y + h + 1.));
    let left = (center - w * 0.5).clamp(8., (width - w - 8.).max(8.));
    let tip = center - left;
    let surface = if craft.dark {
        Paint::Raw(Oklch::new(0.267, 0.008, cx.theme().seed().h_deg), 1.)
    } else {
        Paint::Raw(Oklch::new(0.985, 0.004, cx.theme().seed().h_deg), 1.)
    };
    let rim = if craft.dark {
        Paint::white(0.15)
    } else {
        Paint::black(0.13)
    };
    let mut panel = column()
        .key(PANEL)
        .width(w)
        .padding(14.)
        .gap(12.)
        .fill(surface)
        .radius(15.)
        .squircle()
        .hairline(rim)
        .shadow(Shadow::drop(8., 24.).paint(Paint::black(0.25)))
        .shadow(Shadow::drop(1., 4.).paint(Paint::black(0.14)))
        .focus_scope()
        .role(Role::Dialog)
        .label("Translate page")
        .on_press(|_| {});
    let working = m.stage.working();
    let (title, symbol) = match (m.picker, &m.stage) {
        (Some(source), _) => (
            if source {
                "Translate from"
            } else {
                "Translate to"
            },
            icon(&glyph(Glyph::ChevronRight))
                .size(17., 17.)
                .rotate(180.)
                .ink(Ink::Primary),
        ),
        (_, Stage::Translated) => (
            "Translated",
            mark(Mark::Check, 18., Ink::Accent).key("translation-done"),
        ),
        (_, Stage::Translating(..) | Stage::Applying) => {
            ("Translating…", loader(17.).key("translation-loader"))
        }
        (_, Stage::Restoring) => ("Restoring original…", loader(17.)),
        (_, Stage::Checking) => ("Checking languages…", loader(17.)),
        (_, Stage::Failed) => (
            "Translation failed",
            icon(&glyph(Glyph::Translate))
                .size(18., 18.)
                .ink(Ink::Quiet),
        ),
        _ => (
            "Translate page",
            icon(&glyph(Glyph::Translate))
                .size(18., 18.)
                .ink(Ink::Accent),
        ),
    };
    let symbol = if m.picker.is_some() {
        row()
            .size(22., 22.)
            .align(Align::Center)
            .justify(Justify::Center)
            .radius(6.)
            .hover(move |s| s.fill(wash.hover))
            .focusable()
            .role(Role::Button)
            .label("Back")
            .cursor(Cursor::Pointer)
            .on_press(press(host, Action::Back))
            .child(symbol)
    } else {
        symbol
    };
    panel = panel.child(
        row()
            .fill_width()
            .align(Align::Center)
            .gap(8.)
            .child(symbol)
            .child(
                text(title)
                    .font_size(14.)
                    .weight(600.)
                    .ink(Ink::Primary)
                    .grow(),
            )
            .child(
                row()
                    .key("translation-close")
                    .size(22., 22.)
                    .radius(7.)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .hover(move |s| s.fill(wash.hover))
                    .cursor(Cursor::Pointer)
                    .focusable()
                    .role(Role::Button)
                    .label("Close")
                    .on_press(press(host, Action::Close))
                    .child(mark(Mark::Close, 13., Ink::Quiet)),
            ),
    );
    if let Some(source) = m.picker {
        let current = if source {
            &m.pair.source
        } else {
            &m.pair.target
        };
        let rows = m.languages.iter().map(|l| {
            let mut item = row()
                .key(format!("language-{}", l.id))
                .fill_width()
                .height(31.)
                .shrink(0.)
                .align(Align::Center)
                .padding_xy(9., 0.)
                .radius(7.)
                .gap(6.)
                .hover(move |s| s.fill(wash.hover))
                .cursor(Cursor::Pointer)
                .focusable()
                .role(Role::Button)
                .label(l.name.clone())
                .on_press(press(host, Action::Choose(l.id.clone())))
                .child(
                    text(&l.name)
                        .font_size(13.)
                        .ink(Ink::Primary)
                        .grow()
                        .truncate(),
                );
            if current == &l.id {
                item = item
                    .fill(wash.rest)
                    .child(mark(Mark::Check, 15., Ink::Accent));
            }
            item
        });
        panel = panel.child(
            column()
                .key("translation-languages")
                .fill_width()
                .height(
                    (height - top - 90.)
                        .clamp(64., 279.)
                        .min(m.languages.len() as f32 * 31.),
                )
                .scroll()
                .children(rows),
        );
    } else {
        if !m.pair.source.is_empty() {
            let field = |source: bool, label: &str, id: &str| {
                let item = choice(label, language(m, id)).key(if source {
                    "translation-source"
                } else {
                    "translation-target"
                });
                if working || m.languages.is_empty() {
                    return item;
                }
                item.local_states()
                    .hover(move |s| s.fill(wash.hover))
                    .focusable()
                    .role(Role::Button)
                    .cursor(Cursor::Pointer)
                    .on_press(press(host, Action::Pick(source)))
                    .child(
                        icon(&glyph(Glyph::ChevronDown))
                            .size(14., 14.)
                            .ink(Ink::Quiet),
                    )
            };
            panel = panel.child(
                column()
                    .fill_width()
                    .padding(3.)
                    .fill(craft.well)
                    .radius(10.)
                    .hairline(craft.card_rim)
                    .child(field(true, "From", &m.pair.source))
                    .child(rule(&craft, 10.))
                    .child(field(false, "To", &m.pair.target)),
            );
        }
        let note = match &m.stage {
            Stage::Message(message) => Some(message.as_str()),
            Stage::Failed => Some("The page is unchanged. Try again."),
            Stage::Download => Some("Download language data to translate on this device."),
            Stage::Ready => Some("Page text stays on this device."),
            _ => None,
        };
        if let Some(note) = note {
            panel = panel.child(
                text(note)
                    .fill_width()
                    .wrap()
                    .font_size(12.)
                    .ink(Ink::Quiet),
            );
        }
        let mut actions = row()
            .fill_width()
            .gap(8.)
            .align(Align::Center)
            .justify(Justify::End);
        if let Stage::Translating(done, total) = m.stage {
            actions = actions.child(row().grow().basis(0.).child(secant_kit::progress(
                cx,
                "Translation",
                done as f32 / total.max(1) as f32,
            )));
        }
        let button = |label: &str, key: &str, weight, action| {
            push_button(&craft, weight, 31., button_label(label))
                .key(key)
                .focusable()
                .label(label)
                .on_press(press(host, action))
        };
        if m.applied.is_some() && !working {
            actions = actions.child(button(
                "Show Original",
                "translation-restore",
                Weight::Quiet,
                Action::Restore,
            ));
        }
        let primary = match &m.stage {
            Stage::Ready => Some("Translate"),
            Stage::Translated => Some("Done"),
            Stage::Download => Some("Download & Translate"),
            Stage::Failed => Some("Try Again"),
            Stage::Translating(..) | Stage::Applying => Some("Cancel"),
            _ => None,
        };
        if let Some(label) = primary {
            if m.applied.is_some() && m.stage == Stage::Download {
                panel = panel.child(actions);
                actions = row().fill_width().justify(Justify::End);
            }
            actions = actions.child(button(
                label,
                "translation-primary",
                Weight::Raised,
                if working {
                    Action::Cancel
                } else {
                    Action::Submit
                },
            ));
        }
        if primary.is_some() || (m.applied.is_some() && !working) {
            panel = panel.child(actions);
        }
    }
    if !working {
        panel = panel.on_press_outside(press(host, Action::Close));
    }
    let mut layer = stack()
        .fill_width()
        .fill_height()
        .child(panel.left(left).top(top + 8.));
    if m.anchor.is_some() && (16. ..=w - 16.).contains(&tip) {
        layer = layer.child(
            stack()
                .key("translation-arrow")
                .size(20., 9.)
                .left(center - 10.)
                .top(top)
                .clip()
                .decorative()
                .child(
                    el().size(16., 16.)
                        .left(2.)
                        .top(3.4)
                        .radius(2.)
                        .rotate(45.)
                        .fill(surface)
                        .hairline(rim),
                ),
        );
    }
    layer
}
