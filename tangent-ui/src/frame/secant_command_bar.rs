//! The command bar: secant-kit's `command_bar` over the palette's own
//! projection ([`PaletteProjection`]): its rows in arming order and the armed
//! one. The look is the kit's; what a key or press does is the palette's,
//! reached as a [`RootRequest`] and held to it by the behavioural gate.
//!
//! The palette (`palette.rs`) stays the authority on the mode, the query
//! the host autocompletes, the armed row and what Enter or a row does. The
//! kit field edits the query and hands each edit to it; each opening starts
//! the field afresh from the palette's query, focused with its text
//! selected ([`FIELD`], focused by the overlay root).

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{CommandKind, CommandRow, command_bar, command_row};

use super::palette::{PaletteProjection, PaletteRowFact, PaletteRowKind};
use super::secant_sidebar::{Host, RootRequest};

/// The field's key: the root focuses it when
/// an opening appears.
pub(crate) const FIELD: &str = "palette-production-input";

/// The field's placeholder (and name) in "Split with…" mode.
pub(crate) const SPLIT_WITH: &str = "Split with…";

/// How far below the window's top the bar hangs.
const TOP: f32 = 96.0;

fn kind(kind: PaletteRowKind) -> CommandKind {
    match kind {
        PaletteRowKind::Tab => CommandKind::Tab,
        PaletteRowKind::Search => CommandKind::Search,
        PaletteRowKind::History => CommandKind::History,
        PaletteRowKind::Url => CommandKind::Url,
        PaletteRowKind::Command => CommandKind::Action,
    }
}

/// One result as the kit draws it: the command bar's row, and Landing's.
/// `current` is whether it answers what the field holds. An edit is in the
/// field before the root has heard of it, and until then Right must not take
/// over a row of the words before.
pub(crate) fn row(cx: &Cx, fact: &PaletteRowFact, current: bool) -> CommandRow {
    let mut line = command_row(cx, kind(fact.kind), fact.title.clone());
    if let Some(glyph) = fact.glyph {
        line = line.glyph(glyph);
    }
    if let Some(bitmap) = fact
        .favicon
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        line = line.icon(&bitmap);
    }
    if let Some(words) = fact.words.as_ref().filter(|_| current) {
        line = line.words(words.clone());
    }
    if let Some(detail) = &fact.detail {
        line = line.detail(detail.clone());
    }
    if let Some(keys) = &fact.shortcut {
        line = line.shortcut(keys.clone());
    }
    line
}

/// The open bar over a scrim across the window, for `palette`, acting
/// through `host`.
pub(crate) fn element(
    cx: &mut Cx,
    palette: &PaletteProjection,
    host: &Rc<Host>,
    window_width: f32,
) -> El {
    // The field's query, born with this opening from the palette's.
    let query = cx.state(&format!("command-query-{}", palette.opened), || {
        palette.input.clone()
    });
    let current = query.get(cx) == palette.input;
    let rows = palette
        .rows
        .iter()
        .enumerate()
        .map(|(i, fact)| row(cx, fact, current).key(format!("result-{i}")));
    let (arm, edit, pick, dismiss) = (host.clone(), host.clone(), host.clone(), host.clone());
    let mut bar = command_bar(cx, query);
    if palette.mode == crate::state::PaletteMode::SplitWith {
        bar = bar.placeholder(SPLIT_WITH);
    }
    let bar = bar
        .window_width(window_width)
        .rows(rows)
        // The palette arms 1-based, 0 for none (Enter takes the query).
        .selected(palette.armed.checked_sub(1))
        .picked(palette.picked)
        .on_select(move |_, index| arm.request(RootRequest::PaletteArm(index.map_or(0, |i| i + 1))))
        // Each edit reaches the palette: its one query path.
        .on_edit(move |_, text| edit.request(RootRequest::PaletteInput(text.to_owned())))
        .on_pick(move |act, index| match index {
            // A row's press acts on that row; Enter acts as the palette's
            // own Enter does (on its armed row, else the query).
            Some(index) if act.by_pointer() => {
                pick.request(RootRequest::PaletteActivate(index + 1))
            }
            _ => pick.request(RootRequest::PaletteSubmit),
        })
        .on_dismiss(move |_| dismiss.request(RootRequest::ClosePalette))
        // The arrival is the palette's own: one authority.
        .arrival(palette.arrival);
    let close = host.clone();
    let scrim = el()
        .fill_width()
        .fill_height()
        .fill(bar.scrim())
        .on_press_through(move |_| close.request(RootRequest::ClosePalette));
    stack().fill_width().fill_height().child(scrim).child(
        column()
            .fill_width()
            .padding_sides([0.0, TOP, 0.0, 0.0])
            .align(Align::Center)
            .child(bar),
    )
}

#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::{host, themes};
    use super::*;
    use std::cell::RefCell;

    /// An edit is in the field before the palette has heard of it. A frame
    /// drawn in between still has the rows of the words before, and Right must
    /// not take one of those over.
    #[test]
    fn right_ignores_a_row_of_the_words_before() {
        let host = host();
        let input = Rc::new(RefCell::new(String::new()));
        let heard = input.clone();
        let (_, spec) = themes().next().unwrap();
        let mut ui = Ui::new(spec, move |cx| {
            let palette = PaletteProjection {
                mode: crate::state::PaletteMode::NewTab,
                input: heard.borrow().clone(),
                rows: vec![PaletteRowFact {
                    kind: PaletteRowKind::Search,
                    title: "games".into(),
                    words: Some("games".into()),
                    detail: None,
                    shortcut: None,
                    favicon: None,
                    glyph: None,
                }],
                armed: 1,
                picked: false,
                opened: 1,
                arrival: 1.0,
            };
            element(cx, &palette, &host, 900.0)
        });
        let right = |ui: &mut Ui| {
            ui.input(Input::KeyDown {
                key: Key::Right,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            let length = ui.focused_field_len_utf16().unwrap();
            ui.focused_field_substring_utf16(0, length).unwrap()
        };
        ui.frame(900.0, 640.0, 0.0);
        assert!(ui.focus_key(FIELD));
        ui.input(Input::Commit { text: "g".into() });
        ui.frame(900.0, 640.0, 0.016);
        assert_eq!(right(&mut ui), "g");
        *input.borrow_mut() = "g".into();
        ui.act(|act| act.request_frame());
        ui.frame(900.0, 640.0, 0.016);
        assert_eq!(right(&mut ui), "games");
    }
}
