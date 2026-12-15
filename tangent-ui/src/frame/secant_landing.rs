//! Landing: the empty space's plate, its greeting, the new-tab field with its
//! completions, and a quiet line of places to go, over Landing's projection
//! ([`LandingProjection`]).
//!
//! The field is secant-kit's command bar set into the page
//! ([`CommandBar::inline`]): one look and one row for typing where to go,
//! here and in the bar ⌘L hangs over a page.
//!
//! The frame's root stays the authority on whether Landing shows, its
//! arrival, the field's keyboard claim, its query and rows, the armed row
//! and what Enter or a row does: Cmd+T there asks for a fresh field (this
//! one takes focus on each), the field's focus and each edit are reported
//! to it ([`RootRequest::LandingFocused`], [`RootRequest::LandingInput`]),
//! and Enter or a pressed row acts through it
//! ([`RootRequest::LandingSubmit`], [`RootRequest::LandingActivate`]).

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::chrome::{CommandBar, command_bar, glaze, glyph};

use super::landing::LandingProjection;
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use crate::commands::Command;
use crate::theme::Theme;

/// The field's key: focus follows it.
pub(crate) const FIELD: &str = "landing-field";
/// The field's glass: the panel the overlay publishes for it, its
/// completions included.
pub(crate) const GLASS: &str = "landing-new-tab";
/// That glass's corner radius.
pub(crate) const GLASS_RADIUS: f32 = CommandBar::RADIUS;

/// The field's measure: the command bar's widest.
const FIELD_W: f32 = 640.0;
/// The line of places under the field: its height and how far below.
const ACTIONS_H: f32 = 30.0;
const ACTIONS_GAP: f32 = 18.0;

/// Landing for one window: the projection and where its plate sits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingModel {
    pub landing: LandingProjection,
    /// The plate's left, top, right inset and bottom inset, in points.
    pub left: f32,
    pub top: f32,
    pub inset: f32,
    pub radius: f32,
    pub has_top_bar: bool,
    pub plate: Hsla,
    /// The greeting's size and line height, the gap above the field and
    /// the arrival's rise.
    pub greeting: (f32, f32),
    pub gap: f32,
    pub rise: f32,
}

impl LandingModel {
    pub(crate) fn capture(landing: LandingProjection, theme: &Theme, sidebar_width: f32, has_top_bar: bool) -> Self {
        let edge: f32 = theme.metrics.edge_padding.into();
        let bar: f32 = if has_top_bar { theme.metrics.top_bar_height.into() } else { 0.0 };
        let greeting: f32 = theme.text.greeting.into();
        Self {
            landing,
            left: sidebar_width,
            top: edge + bar,
            inset: edge,
            radius: theme.metrics.island_radius.into(),
            has_top_bar,
            plate: theme.landing_plate(),
            greeting: (greeting * 2.0, greeting * 2.4),
            gap: f32::from(theme.space.xl) * 2.0,
            rise: theme.space.md.into(),
        }
    }
}

/// The keys a command answers to, as glyphs: its own in the command table,
/// else the host's standing accelerator for the two it keeps itself (New
/// Tab and Settings are Chromium's own ⌘T and ⌘,).
fn keys(command: Command) -> Option<String> {
    crate::commands::row(command).key.map(crate::commands::Key::glyphs).or_else(|| match command {
        Command::NewTab => Some("⌘T".into()),
        Command::Settings => Some("⌘,".into()),
        _ => None,
    })
}

/// One place under the field: its glyph, its name and its keys, quiet
/// until the pointer finds it. A press runs the command, as its keys do.
fn action(cx: &mut Cx, command: Command, host: &Rc<Host>) -> El {
    let entry = crate::commands::row(command);
    let g = glaze(cx);
    let run = host.clone();
    let mut chip = row()
        .key(format!("landing-action-{}", entry.label_str()))
        .height(ACTIONS_H)
        .padding_xy(10.0, 0.0)
        .gap(7.0)
        .align(Align::Center)
        .radius(9.0)
        .squircle()
        .fill(Paint::Clear)
        .animate_look(motion::SNAPPY)
        .hover(move |el| el.fill(g.row_hover))
        .pressed(move |el| el.fill(g.row_press))
        .role(Role::Button)
        .label(entry.label_str())
        .cursor(Cursor::Pointer)
        .on_press(move |_| run.request(RootRequest::Command(command)))
        .child(icon(&glyph(super::palette::command_glyph(command))).size(14.0, 14.0).ink(Ink::Faint).decorative())
        .child(text(entry.label_str()).font_size(12.5).weight(450.0).ink(Ink::Quiet));
    if let Some(keys) = keys(command) {
        chip = chip.description(keys.clone()).child(text(keys).font_size(11.5).weight(450.0).ink(Ink::Faint));
    }
    chip
}

/// Landing's plate over the empty island: the greeting, the field and the line
/// of places on its optical centre (two parts above, three below), each
/// arriving in turn. The field's completions hang under it, over the line, so
/// nothing on the page moves when they come and go.
pub(crate) fn element(cx: &mut Cx, model: &LandingModel, host: &Rc<Host>) -> El {
    let landing = &model.landing;
    let [greeting_t, field_t] = landing.arrival;
    // A fresh field for each Cmd+T: what it holds starts empty.
    let query = cx.state(&format!("landing-query-{}", landing.fresh), String::new);
    let typed = !query.get(cx).is_empty();
    let rows = landing.rows.iter().enumerate().map(|(i, row)| super::secant_command_bar::row(cx, row).key(format!("result-{i}")));
    let (arm, edit, pick, submit) = (host.clone(), host.clone(), host.clone(), query.clone());
    let mut bar = command_bar(cx, query)
        .inline(cx, FIELD, GLASS)
        .placeholder(super::page_identity::ADDRESS_PLACEHOLDER)
        .rows(rows)
        // The root arms 1-based, 0 for none (Enter takes the query).
        .selected(landing.armed.checked_sub(1))
        .on_select(move |_, index| arm.request(RootRequest::LandingArm(index.map_or(0, |i| i + 1))))
        // Each edit reaches the root: its one query path.
        .on_edit(move |_, text| edit.request(RootRequest::LandingInput(text.to_owned())))
        .on_pick(move |act, index| match index {
            // A row's press acts on that row; Enter acts as the root's own
            // Enter does (on its armed row, else the query).
            Some(index) if act.by_pointer() => {
                pick.request(RootRequest::LandingActivate(index + 1));
                act.blur();
            }
            _ => {
                let input = submit.get(act);
                // An empty field ignores Enter and keeps the keyboard.
                if input.is_empty() {
                    return;
                }
                pick.request(RootRequest::LandingSubmit(input));
                act.blur();
            }
        })
        // Escape lets the keyboard go (and is still the root's, which
        // releases the field the same way).
        .on_dismiss(|act| act.blur());
    // At rest the field says which keys reach it.
    if let (false, false, Some(keys)) = (typed, landing.focused, keys(Command::NewTab)) {
        bar = bar.hint(keys);
    }
    // The bar hangs from the top of a slot one head tall: its results open
    // downward out of the flow, over the line below.
    let slot = el()
        .fill_width()
        .max_width(FIELD_W)
        .height(CommandBar::HEAD)
        .z(1)
        .child(El::from(bar).left(0.0).right(0.0).top(0.0));
    // The line of places yields to typing: while the field holds words and
    // the keyboard it fades and stops taking the pointer, in the room it
    // keeps.
    let mut actions = row()
        .key("landing-actions")
        .height(ACTIONS_H)
        .gap(6.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .animate_look(motion::SMOOTH)
        .children(landing.actions.iter().map(|&command| action(cx, command, host)));
    if typed && landing.focused {
        actions = actions.opacity(0.0).pass_through();
    }
    let arriving = |el: El, t: f32| if t < 1.0 { el.opacity(t).translate(0.0, model.rise * (1.0 - t)) } else { el };
    let greeting = text(landing.greeting)
        .font_size(model.greeting.0)
        .line_height(model.greeting.1 / model.greeting.0)
        .weight(540.0)
        .letter_spacing(-0.014 * model.greeting.0)
        .ink(Ink::Primary)
        .wrap()
        .text_align(TextAlign::Center);
    let pair = column()
        .fill_width()
        .fill_height()
        .padding_xy(24.0, 0.0)
        .align(Align::Center)
        .child(el().grow_by(2.0))
        .child(arriving(greeting, greeting_t))
        .child(el().height(model.gap))
        .child(arriving(slot, field_t))
        .child(el().height(ACTIONS_GAP))
        .child(arriving(actions, field_t))
        .child(el().grow_by(3.0));
    // A press on the plate outside the field lets the keyboard go; the press is
    // still the page's.
    let r = model.radius;
    let top_r = if model.has_top_bar { 0.0 } else { r };
    stack()
        .left(model.left)
        .top(model.top)
        .right(model.inset)
        .bottom(model.inset)
        .radii([top_r, top_r, r, r])
        .clip()
        .fill(paint(model.plate))
        .on_press_through(|act| act.blur())
        .child(pair)
}
