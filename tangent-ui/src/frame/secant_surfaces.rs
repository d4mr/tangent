//! The owned prompt cards: a pane's column of cards over its page, from the
//! host's surface list ([`WindowState::surfaces`]) and the presentation the
//! frame keeps ([`PromptFacts`]: opened quiet cards, chooser picks). What a
//! press does is held by the behavioural gate.
//!
//! The look is the About sheet's craft ([`Craft`]): each card is a sheet of
//! Thick glass under one light from above, headed by a line mark for what
//! it is about, with what it concerns set in a recess and its answers
//! under that. Colour is spent on the one filled answer (the space's
//! accent, deep enough for white words), on what is selected, and on amber
//! where Chromium warns.
//!
//! One authority for the presentation: the arming clock (a card ignores answers
//! for its first half second), the opened quiet cards and the chooser picks
//! stay in `SurfacesUi`. A press here asks the root ([`RootRequest`]) and the
//! root's `answer_surface` holds an early answer. Every press acts as the
//! button goes down.
//!
//! All twelve kinds, and Tangent's own extension-refusal feedback card above
//! the leading column's. A card's text fields are core fields whose text is
//! this root's until it is sent (credentials on Sign in, a find query on each
//! edit, the answers on Save Report). While one of them has focus the cards
//! hold the keyboard: the root says so ([`RootRequest::CardFieldFocused`]).
//!
//! [`preview_gallery`] shows a sample of every card at once, live in the
//! window's theme, for looking at them without finding the page that
//! raises each. Its presses go to its own state ([`Wire::Gallery`]) and
//! never reach the root.

use std::path::PathBuf;
use std::rc::Rc;

use secant::color::gamut_max_chroma;
use secant::prelude::*;
use secant::theme::Theme;
use secant_kit::chrome::{Glyph, LOADER_PERIOD, glyph};
use secant_kit::{Kit, Material, Themed};

use super::secant_about::{Craft, Mark, ico, live_dot, mark, ph, raised, recessed, rule};
use super::secant_catalog::CatalogPage;
use super::secant_sidebar::{Host, RootRequest};
use super::surfaces::{
    CrashAnswer, FeedbackAnswer, FeedbackCard, PROMPTS_LABEL, PromptFacts, action_label,
    card_column, chooser_answer, request_line,
};
use crate::extension_refusals::{AlertId, AlertPhase};
use crate::state::{CrashReports, WindowState};
use crate::surfaces::{
    AdapterNote, ChipBubble, ChipChoice, ChipEntry, ChooserAdapter, ChooserOption, ContentChip,
    Credentials, DeviceChooser, DownloadWarning, ExtensionInstall, ExtensionPermission, Find,
    FindResult, HttpAuth, InfoBar, Pane, PasswordSave, PermissionKind, PermissionPrompt,
    PermissionRequest, SadTab, SavedCredential, Surface, SurfaceAction, SurfaceButton,
    SurfaceFacts, SurfaceId,
};

/// The key of a card's shell: its rect is the card's input claim.
pub(crate) fn card_key(id: SurfaceId) -> String {
    format!("prompt-card-{}", id.0)
}

/// The key of a feedback card's shell.
fn feedback_key(alert: AlertId) -> String {
    format!("prompt-feedback-{alert}")
}

/// The key of the crash card's shell.
const CRASH_KEY: &str = "prompt-crash";

/// Every card field's key starts so: one focused holds the keyboard.
pub(crate) const FIELD_PREFIX: &str = "prompt-field-";

/// The sign-in card's password field: the one secure field in the chrome.
fn auth_password_key(id: impl std::fmt::Display) -> String {
    format!("{FIELD_PREFIX}auth-{id}-password")
}

/// Whether this key is a password field, which no input method may see.
pub(crate) fn is_password_field(key: &str) -> bool {
    key.strip_prefix(FIELD_PREFIX)
        .is_some_and(|rest| rest.starts_with("auth-") && rest.ends_with("-password"))
}

/// The key of a find card's field, which Chromium's focus requests focus.
pub(crate) fn find_field_key(id: SurfaceId) -> String {
    format!("{FIELD_PREFIX}find-{}", id.0)
}

/// Everything the cards show for one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PromptsModel {
    /// Each pane's column, `(left, top, width)` in window points, and its
    /// cards in the host's order.
    pub columns: Vec<((f32, f32, f32), Vec<Surface>)>,
    pub facts: PromptFacts,
    /// The first column is the leading pane's, which carries Tangent's own
    /// cards above the pane's.
    leading_first: bool,
}

impl PromptsModel {
    pub(crate) fn capture(state: &WindowState, facts: &PromptFacts) -> Self {
        let panes = state.page_layout();
        let columns = [Pane::Leading, Pane::Trailing, Pane::Third, Pane::Fourth]
            .into_iter()
            .filter_map(|pane| {
                let cards: Vec<Surface> = state
                    .surfaces
                    .iter()
                    .filter(|s| s.pane == pane)
                    .cloned()
                    .collect();
                let column = card_column(pane, &panes);
                let own =
                    pane == Pane::Leading && (!facts.feedback.is_empty() || facts.crash.is_some());
                ((!cards.is_empty() || own) && column.2 > 0.0).then_some((pane, column, cards))
            })
            .collect::<Vec<_>>();
        let leading_first = columns
            .first()
            .is_some_and(|(pane, _, _)| *pane == Pane::Leading);
        let columns = columns
            .into_iter()
            .map(|(_, column, cards)| (column, cards))
            .collect();
        Self {
            columns,
            facts: facts.clone(),
            leading_first,
        }
    }

    /// Whether the leading column carries the feedback cards.
    fn feedback_shown(&self) -> bool {
        !self.facts.feedback.is_empty() && self.leading_first
    }

    /// The crash card the leading column carries, above everything else.
    fn crash_shown(&self) -> Option<&CrashReports> {
        self.facts.crash.as_ref().filter(|_| self.leading_first)
    }

    /// The keys of the cards shown, whose rects are the window's input
    /// claims.
    pub(crate) fn keys(&self) -> Vec<String> {
        let feedback = self
            .facts
            .feedback
            .iter()
            .filter(|_| self.feedback_shown())
            .map(|card| feedback_key(card.alert));
        let crash = self.crash_shown().map(|_| CRASH_KEY.to_string());
        crash
            .into_iter()
            .chain(feedback)
            .chain(
                self.columns
                    .iter()
                    .flat_map(|(_, cards)| cards.iter().map(|card| card_key(card.id))),
            )
            .collect()
    }

    /// Each find card's focus requests so far.
    pub(crate) fn find_focus(&self) -> Vec<(SurfaceId, u64)> {
        self.columns
            .iter()
            .flat_map(|(_, cards)| cards.iter())
            .filter_map(|card| match &card.facts {
                SurfaceFacts::Find(find) => Some((card.id, find.focus_serial)),
                _ => None,
            })
            .collect()
    }
}

// --- Where a press goes ---------------------------------------------------

/// Where a card's presses go: to the window's root, or (the gallery's
/// samples) into the gallery's own state and no further.
#[derive(Clone)]
enum Wire {
    Root(Rc<Host>),
    Gallery(State<Gallery>),
}

impl Wire {
    fn send(&self, act: &mut Act, request: RootRequest) {
        match self {
            Wire::Root(host) => host.request(request),
            Wire::Gallery(gallery) => gallery.update(act, |gallery| gallery.take(request)),
        }
    }
}

fn ask(wire: &Wire, request: RootRequest) -> impl Fn(&mut Act) + 'static {
    let wire = wire.clone();
    move |act| wire.send(act, request.clone())
}

fn answer(
    wire: &Wire,
    id: SurfaceId,
    action: SurfaceAction,
    choices: Vec<u64>,
) -> impl Fn(&mut Act) + 'static {
    ask(
        wire,
        RootRequest::AnswerSurface {
            id,
            action,
            choices,
        },
    )
}

mod sign_in;

// --- Marks ----------------------------------------------------------------

/// What a card is about: the line mark its header wears.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sign {
    Key,
    Lock,
    Shield,
    Warning,
    Puzzle,
    Bluetooth,
    Plug,
    Info,
    Frown,
    Report,
    Saved,
}

#[cfg(test)]
const SIGNS: [Sign; 11] = [
    Sign::Key,
    Sign::Lock,
    Sign::Shield,
    Sign::Warning,
    Sign::Puzzle,
    Sign::Bluetooth,
    Sign::Plug,
    Sign::Info,
    Sign::Frown,
    Sign::Report,
    Sign::Saved,
];

thread_local! {
    /// The signs the kit's glyphs lack (Lucide's key-round, bluetooth, plug,
    /// frown and message-square-warning), on its 24-unit box at its weight.
    static OWN_SIGNS: [Icon; 5] = {
        let stroke = |d: &str| Path::parse(d).expect("a sign's path data").stroke(1.7);
        let on_grid = |shapes| Icon::new([0.0, 0.0, 24.0, 24.0], shapes);
        [
            on_grid(vec![
                stroke("M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"),
                Path::circle(16.5, 7.5, 1.15).fill(),
            ]),
            on_grid(vec![stroke("M7 7 L17 17 L12 22 L12 2 L17 7 L7 17")]),
            on_grid(vec![stroke("M12 22 L12 17 M9 8 L9 2 M15 8 L15 2 M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z")]),
            on_grid(vec![stroke("M22 12 A10 10 0 1 1 2 12 A10 10 0 1 1 22 12 Z M16 16s-1.5-2-4-2-4 2-4 2 M9 9 L9.01 9 M15 9 L15.01 9")]),
            on_grid(vec![stroke("M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z M12 7 L12 10 M12 13.5 L12.01 13.5")]),
        ]
    };
}

/// A sign at `size` in `ink`.
fn sign(which: Sign, size: f32, ink: impl Into<Paint>) -> El {
    let own = |at: usize| OWN_SIGNS.with(|made| made[at].clone());
    let shape = match which {
        Sign::Key => own(0),
        Sign::Bluetooth => own(1),
        Sign::Plug => own(2),
        Sign::Frown => own(3),
        Sign::Report => own(4),
        Sign::Lock => glyph(Glyph::Lock),
        Sign::Shield => glyph(Glyph::Shield),
        Sign::Warning => glyph(Glyph::TriangleAlert),
        Sign::Puzzle => glyph(Glyph::Puzzle),
        Sign::Info => glyph(Glyph::Info),
        Sign::Saved => glyph(Glyph::Check),
    };
    icon(&shape).size(size, size).ink(ink).decorative()
}

/// One of the kit's line glyphs at `size` in `ink`.
fn line(which: Glyph, size: f32, ink: impl Into<Paint>) -> El {
    icon(&glyph(which)).size(size, size).ink(ink).decorative()
}

/// The glyph for a permission's icon as [`request_line`] names it.
fn request_glyph(name: &str) -> Glyph {
    use crate::icons::{BELL, CAMERA, CLIPBOARD, MAP_PIN, MIC};
    match name {
        CAMERA => Glyph::Camera,
        MIC => Glyph::Mic,
        MAP_PIN => Glyph::MapPin,
        BELL => Glyph::Bell,
        CLIPBOARD => Glyph::Clipboard,
        _ => Glyph::Shield,
    }
}

// --- The sheet and what furnishes it ----------------------------------------

/// A card's corner radius and the room inside its edge.
const RADIUS: f32 = 16.0;
const PAD: f32 = 14.0;

/// The amber a warning is marked in: Chromium's judgment that something is
/// unsafe, the one hue the cards spend that is not the space's own.
fn caution(dark: bool) -> Oklch {
    if dark {
        Oklch::new(0.83, 0.13, 80.0)
    } else {
        Oklch::new(0.56, 0.115, 68.0)
    }
}

/// The sheet's tint over what its glass blurs. Over a page the overlay has
/// no pixels to blur unless a panel asks for the page's capture, and Thick
/// glass's own tint would let a quarter of the raw page through sharp; this
/// one is deep enough that the card reads as one frosted sheet over
/// anything, and still takes a breath of colour from what is behind it.
/// Where the host says glass has nothing behind it (`frost`), it closes
/// further, as the kit's materials do.
fn ground(theme: &Theme, lift: f32, frost: bool) -> Paint {
    let h = theme.seed().h_deg;
    if theme.dark {
        let l = 0.215 + lift;
        Paint::Raw(
            Oklch::new(
                l,
                (theme.surface.c * 1.2).min(0.85 * gamut_max_chroma(l, h)),
                h,
            ),
            if frost { 0.96 } else { 0.88 },
        )
    } else {
        Paint::Raw(
            Oklch::new(0.97 + lift * 0.3, (theme.surface.c * 0.7).min(0.03), h),
            if frost { 0.96 } else { 0.90 },
        )
    }
}

/// Make `el` a sheet of the cards' glass, `level` steps above the page.
pub(super) fn glazed(el: El, cx: &Cx, level: u8) -> El {
    let ground = ground(cx.theme(), 0.0, cx.frost_fallback());
    el.squircle()
        .clip()
        .material(cx, Material::Thick)
        .fill(ground)
        .floating(cx, level)
}

/// A card's shell: a dialog named by its heading.
fn sheet(cx: &Cx, key: String, label: &str) -> El {
    glazed(
        column()
            .key(key)
            .fill_width()
            .padding(PAD)
            .gap(12.0)
            .radius(RADIUS),
        cx,
        4,
    )
    .role(Role::Dialog)
    .label(label.to_string())
}

fn shell(cx: &Cx, id: SurfaceId, label: &str) -> El {
    sheet(cx, card_key(id), label)
}

/// How a header's sign is set: on the theme's tint, or in amber where the
/// card warns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Plain,
    Caution,
}

/// The plate a header's sign sits on.
fn medallion(craft: &Craft, which: Sign, tone: Tone) -> El {
    let plate = row()
        .size(28.0, 28.0)
        .radius(8.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative();
    match tone {
        Tone::Plain => plate
            .fill(craft.tint)
            .child(sign(which, 15.0, Ink::Primary)),
        Tone::Caution => {
            let amber = caution(craft.dark);
            plate
                .fill(Paint::Raw(amber, if craft.dark { 0.15 } else { 0.14 }))
                .hairline(Paint::Raw(amber, if craft.dark { 0.30 } else { 0.34 }))
                .border_place(BorderPlace::Inside)
                .child(sign(which, 15.0, Paint::Raw(amber, 1.0)))
        }
    }
}

/// A card's title.
fn title(words: impl Into<String>) -> El {
    text(words.into())
        .font_size(13.5)
        .weight(620.0)
        .line_height(1.25)
        .ink(Ink::Primary)
        .wrap()
}

/// What a card says: its body text, and the quieter line under it.
fn body(words: impl Into<String>) -> El {
    text(words.into())
        .font_size(12.5)
        .line_height(1.35)
        .ink(Ink::Quiet)
        .wrap()
}

fn note(words: impl Into<String>) -> El {
    text(words.into())
        .font_size(11.5)
        .line_height(1.35)
        .ink(Ink::Faint)
        .wrap()
}

/// A small heading over a group inside a card.
fn caption(words: impl Into<String>) -> El {
    text(words.into())
        .font_size(11.5)
        .weight(600.0)
        .ink(Ink::Quiet)
        .wrap()
}

/// A small round or squared control that is only a mark: quiet until the
/// pointer is on it. Off, it keeps its place and its name and takes
/// nothing.
fn mark_button(craft: &Craft, face: El, size: f32, radius: f32, label: &str, enabled: bool) -> El {
    let wash = craft.wash;
    let button = row()
        .size(size, size)
        .radius(radius)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(label.to_string())
        .child(face);
    if enabled {
        button
            .focusable()
            .press_keeps_focus()
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(wash.hover))
            .press_scale(0.94)
            .pressed(move |s| s.fill(wash.press))
            .animate_look(motion::SNAPPY)
    } else {
        button.disabled(true).opacity(0.4)
    }
}

// Secant consumes the release after an on_press_down. Return and Space
// use on_press, so both routes need the same armed answer.
fn press_down(button: El, press: impl Fn(&mut Act) + 'static) -> El {
    let pointer = Rc::new(press);
    let keyboard = pointer.clone();
    button
        .on_press_down(move |act| pointer(act))
        .on_press(move |act| keyboard(act))
}

/// The corner X of a card that can be dismissed.
fn dismiss(craft: &Craft, wire: &Wire, id: SurfaceId) -> El {
    // Set a hair into the corner, so the X itself keeps the card's margin.
    let button = mark_button(
        craft,
        mark(Mark::Close, 12.0, Ink::Quiet),
        24.0,
        12.0,
        "Dismiss",
        true,
    )
    .margin_sides([0.0, 2.0, -4.0, 0.0]);
    press_down(button, answer(wire, id, SurfaceAction::Dismiss, Vec::new()))
}

/// A card's header: its sign, its title with an optional line under it,
/// and the corner X when the card can be dismissed.
fn header(medal: El, title: El, under: Option<El>, close: Option<El>) -> El {
    let words = column()
        .grow()
        .min_width(0.0)
        .min_height(28.0)
        .justify(Justify::Center)
        .gap(1.0)
        .child(title)
        .children(under);
    row()
        .fill_width()
        .gap(10.0)
        .align(Align::Start)
        .child(medal)
        .child(words)
        .children(close)
}

/// A recess in the card for what the card concerns.
fn well(craft: &Craft) -> El {
    recessed(column().fill_width().radius(10.0).squircle().clip(), craft)
}

/// A row in a [`well`].
fn well_row() -> El {
    row()
        .fill_width()
        .min_height(34.0)
        .padding_xy(11.0, 7.0)
        .gap(9.0)
        .align(Align::Center)
}

/// A [`well`] of `rows` with a rule between each, starting `inset` in.
fn well_rows(craft: &Craft, inset: f32, rows: impl IntoIterator<Item = El>) -> El {
    let mut list = well(craft);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(rule(craft, inset));
        }
        list = list.child(row);
    }
    list
}

/// Where a well's rule starts under a row led by a 14-point mark.
const MARKED_INSET: f32 = 34.0;

/// The down chevron of something that opens, turned up while it is open.
fn chevron(open: bool) -> El {
    line(Glyph::ChevronDown, 13.0, Ink::Faint)
        .rotate(if open { 180.0 } else { 0.0 })
        .animate_look(motion::SNAPPY)
}

/// The mark of a choice: filled and checked or dotted when it is the one
/// chosen, empty otherwise. `dot` is a radio's; a check is a list's.
fn choice_mark(theme: &Theme, on: bool, dot: bool) -> El {
    let craft = Craft::of(theme);
    let ring = row()
        .size(16.0, 16.0)
        .radius(8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative();
    if on {
        let body = primary_body(theme);
        let inner = if dot {
            el().size(6.0, 6.0).radius(3.0).fill(Paint::white(0.97))
        } else {
            mark(Mark::Check, 11.0, Paint::white(0.97))
        };
        ring.fill(
            Gradient::vertical()
                .stop(0.0, primary_tone(body, 0.04))
                .stop(1.0, primary_tone(body, -0.03)),
        )
        .hairline(
            Gradient::vertical()
                .stop(0.0, Paint::white(0.34))
                .stop(1.0, Paint::black(0.16)),
        )
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(0.5, 1.5).paint(Paint::black(if theme.dark { 0.30 } else { 0.14 })))
        .child(inner)
    } else if theme.dark {
        // A recess in a recess is lost on dark glass: the empty mark keeps
        // a ring of its own there.
        ring.fill(Paint::white(0.05))
            .border(1.0, Paint::white(0.24))
            .border_place(BorderPlace::Inside)
    } else {
        recessed(ring, &craft)
    }
}

// --- Answers ----------------------------------------------------------------

/// How a card answer looks: the one filled primary, a secondary beside it,
/// or a quiet text action beneath the pair.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Look {
    Filled,
    Ghost,
    Quiet,
}

/// The body of the one filled answer: the space's accent hue, at a depth
/// white words sit on in a light theme and a dark one alike.
fn primary_body(theme: &Theme) -> Oklch {
    let accent = theme.accent;
    let l = if theme.dark { 0.54 } else { 0.51 };
    let c = accent
        .c
        .clamp(0.105, 0.16)
        .min(0.9 * gamut_max_chroma(l, accent.h_deg));
    Oklch::new(l, c, accent.h_deg)
}

/// `body` moved `dl` in lightness, kept inside the gamut.
fn primary_tone(body: Oklch, dl: f32) -> Paint {
    let l = (body.l + dl).clamp(0.0, 1.0);
    Paint::Raw(
        Oklch::new(
            l,
            body.c.min(0.95 * gamut_max_chroma(l, body.h_deg)),
            body.h_deg,
        ),
        1.0,
    )
}

/// The filled answer's body `shift` lighter (under the pointer) or darker
/// (pressed): lit from above, with a line of light inside its top edge and
/// a shadow of its own hue setting it down.
fn filled(el: El, theme: &Theme, shift: f32) -> El {
    let body = primary_body(theme);
    let deep = Paint::Raw(
        Oklch::new(
            0.20,
            body.c.min(0.9 * gamut_max_chroma(0.20, body.h_deg)),
            body.h_deg,
        ),
        if theme.dark { 0.55 } else { 0.30 },
    );
    el.fill(
        Gradient::vertical()
            .stop(0.0, primary_tone(body, 0.045 + shift))
            .stop(1.0, primary_tone(body, -0.035 + shift)),
    )
    .hairline(
        Gradient::vertical()
            .stop(0.0, Paint::white(0.38))
            .stop(0.5, Paint::white(0.10))
            .stop(1.0, Paint::black(0.22)),
    )
    .border_place(BorderPlace::Inside)
    .shadows([
        Shadow::drop(1.0, 2.5).paint(deep),
        Shadow::inner(1.0, 1.0).paint(Paint::white(0.14)),
    ])
}

/// An answer's button, without its press.
pub(super) fn answer_face(theme: &Theme, label: &str, look: Look) -> El {
    let wash = Craft::of(theme).wash;
    let button = row()
        .height(if look == Look::Quiet { 26.0 } else { 30.0 })
        .padding_xy(12.0, 0.0)
        .radius(if look == Look::Quiet { 8.0 } else { 9.0 })
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(label.to_string())
        .focusable()
        // A press does not take focus from a field, as a macOS push button.
        .press_keeps_focus()
        .cursor(Cursor::Pointer);
    let words = text(label.to_string()).font_size(12.5);
    let button = match look {
        Look::Filled => {
            let (over, down) = (theme.clone(), theme.clone());
            filled(button, theme, 0.0)
                .hover(move |s| filled(s, &over, 0.03))
                .press_scale(0.985)
                .pressed(move |s| filled(s, &down, -0.04))
                .child(words.weight(600.0).ink(Paint::white(0.97)))
        }
        Look::Ghost => button
            .fill(wash.rest)
            .hairline(wash.rim)
            .border_place(BorderPlace::Inside)
            .hover(move |s| s.fill(wash.hover))
            .press_scale(0.985)
            .pressed(move |s| s.fill(wash.press))
            .child(words.weight(520.0).ink(Ink::Primary)),
        Look::Quiet => button
            .fill(Paint::Clear)
            .hover(move |s| s.fill(wash.rest))
            .pressed(move |s| s.fill(wash.hover))
            .child(
                words
                    .font_size(12.0)
                    .weight(500.0)
                    .ink(Ink::Quiet)
                    .hover(|s| s.ink(Ink::Primary))
                    .animate_look(motion::SNAPPY),
            ),
    };
    button.animate_look(motion::SNAPPY)
}

/// One answer of a card: its button, and how long its words are (a pair
/// with long words stacks).
pub(super) struct Answer {
    pub(super) letters: usize,
    pub(super) el: El,
}

fn look_button(cx: &Cx, label: &str, look: Look, press: impl Fn(&mut Act) + 'static) -> Answer {
    Answer {
        letters: label.chars().count(),
        el: press_down(answer_face(cx.theme(), label, look), press),
    }
}

/// The most letters a button of a pair holds on a card of the usual width.
const PAIR_LETTERS: usize = 18;

/// A card's answers: a pair side by side with the primary trailing (one
/// over the other when their words are long), a lone button full width,
/// and the quiet actions in a low bar tight under them.
pub(super) fn answer_stack(pair: Vec<Answer>, quiet: Vec<Answer>) -> El {
    // Each answer of a row fills a cell of its own, so the cells share the
    // row evenly whatever a button's own padding is.
    let cell = |answer: Answer| {
        row()
            .grow()
            .basis(0.0)
            .min_width(0.0)
            .child(answer.el.grow())
    };
    let abreast = pair.len() == 2 && pair.iter().all(|answer| answer.letters <= PAIR_LETTERS);
    let main = if abreast {
        row()
            .gap(8.0)
            .fill_width()
            .children(pair.into_iter().rev().map(cell))
    } else {
        column()
            .gap(6.0)
            .fill_width()
            .children(pair.into_iter().map(|answer| answer.el.fill_width()))
    };
    if quiet.is_empty() {
        return main;
    }
    // The bar's words sit in its middle: it gives back the room under them,
    // so the card's foot keeps the margin its sides have.
    column()
        .gap(4.0)
        .fill_width()
        .margin_sides([0.0, 0.0, 0.0, -5.0])
        .child(main)
        .child(
            row()
                .gap(6.0)
                .fill_width()
                .children(quiet.into_iter().map(cell)),
        )
}

/// The answers, each with its label, the first filled unless it only
/// declines, the last a ghost, any between quiet.
fn surface_buttons(
    cx: &Cx,
    wire: &Wire,
    id: SurfaceId,
    answers: Vec<(SurfaceAction, String)>,
) -> El {
    let last = answers.len().saturating_sub(1);
    let (mut pair, mut quiet) = (Vec::new(), Vec::new());
    for (index, (action, label)) in answers.into_iter().enumerate() {
        let look = if index == 0 && action != SurfaceAction::Deny {
            Look::Filled
        } else if index == last {
            Look::Ghost
        } else {
            Look::Quiet
        };
        let button = look_button(cx, &label, look, answer(wire, id, action, Vec::new()));
        if look == Look::Quiet {
            quiet.push(button)
        } else {
            pair.push(button)
        }
    }
    answer_stack(pair, quiet)
}

/// Chromium's own buttons, in its order: each chooses its key.
fn chromium_buttons(
    cx: &Cx,
    wire: &Wire,
    id: SurfaceId,
    buttons: &[SurfaceButton],
    press_on: secant_kit::chrome::PressOn,
) -> El {
    let (mut pair, mut quiet) = (Vec::new(), Vec::new());
    for (index, b) in buttons.iter().enumerate() {
        let look = if b.prominent {
            Look::Filled
        } else if index + 1 == buttons.len() || buttons.len() < 3 {
            Look::Ghost
        } else {
            Look::Quiet
        };
        let choose = answer(wire, id, SurfaceAction::Choose, vec![b.key]);
        let button = match press_on {
            secant_kit::chrome::PressOn::Down => look_button(cx, &b.label, look, choose),
            secant_kit::chrome::PressOn::Release => Answer {
                letters: b.label.chars().count(),
                el: answer_face(cx.theme(), &b.label, look).on_press(choose),
            },
        };
        if look == Look::Quiet {
            quiet.push(button)
        } else {
            pair.push(button)
        }
    }
    answer_stack(pair, quiet)
}

fn link(wire: &Wire, id: SurfaceId, action: SurfaceAction, choices: Vec<u64>, words: &str) -> El {
    // Keep the hit, focus and underline bounds on the words, even when
    // the surrounding column stretches to the full card width.
    let button = row()
        .role(Role::Link)
        .label(words)
        .focusable()
        .native_cursor(Cursor::Pointer)
        .group("surface-link")
        .pressed(|s| s.opacity(0.62))
        .child(
            text(words.to_string())
                .font_size(12.5)
                .line_height(1.35)
                .ink(Ink::Accent)
                .wrap(),
        )
        .child(
            el().left(0.)
                .right(0.)
                .bottom(0.)
                .height(1.)
                .fill(Ink::Accent)
                .opacity(0.)
                .group_hover("surface-link", |s| s.opacity(1.))
                .decorative()
                .pass_through(),
        );
    row().child(press_down(button, answer(wire, id, action, choices)))
}

// --- The cards ----------------------------------------------------------------

fn permission_card(cx: &Cx, wire: &Wire, id: SurfaceId, prompt: &PermissionPrompt) -> El {
    let craft = Craft::of(cx.theme());
    let label = format!("{} wants to", prompt.origin);
    // The origin leads, whole; what it wants is the rows under it.
    let wants = Span::new(prompt.origin.len()..label.len())
        .ink(Ink::Quiet)
        .weight(450.0);
    let title = rich_text(label.clone(), vec![wants])
        .font_size(13.5)
        .weight(620.0)
        .line_height(1.25)
        .ink(Ink::Primary)
        .wrap();
    let under = prompt
        .embedding_origin
        .as_ref()
        .map(|embedding| note(format!("Embedded in {embedding}")));
    let requests = prompt.requests.iter().map(|request| {
        let (name, words) = request_line(request);
        well_row()
            .child(line(request_glyph(name), 14.0, Ink::Quiet))
            .child(
                text(words)
                    .font_size(13.0)
                    .weight(500.0)
                    .ink(Ink::Primary)
                    .wrap()
                    .grow(),
            )
    });
    let answers = prompt
        .actions()
        .into_iter()
        .map(|action| (action, action_label(action).to_string()))
        .collect();
    shell(cx, id, &label)
        .shortcut(
            "escape",
            answer(wire, id, SurfaceAction::Dismiss, Vec::new()),
        )
        .child(header(
            medallion(&craft, Sign::Shield, Tone::Plain),
            title,
            under,
            Some(dismiss(&craft, wire, id)),
        ))
        .child(well_rows(&craft, MARKED_INSET, requests))
        .child(surface_buttons(cx, wire, id, answers))
}

/// A permission Chromium marked quiet: one line that opens into the full
/// card on a press (re-arming it, in the root).
fn quiet_permission(cx: &Cx, wire: &Wire, id: SurfaceId, prompt: &PermissionPrompt) -> El {
    let theme = cx.theme().clone();
    let frost = cx.frost_fallback();
    let asked = prompt.requests.first().map(request_line);
    let name = asked
        .as_ref()
        .map_or(crate::icons::SHIELD, |(name, _)| name);
    let label = asked.as_ref().map_or_else(
        || "Use a permission".to_string(),
        |(_, words)| words.clone(),
    );
    let words = format!("{} asked to {}", prompt.origin, label.to_lowercase());
    glazed(
        row()
            .key(card_key(id))
            .fill_width()
            .min_height(36.0)
            .padding_xy(12.0, 9.0)
            .gap(9.0)
            .align(Align::Center)
            .radius(13.0),
        cx,
        3,
    )
    .hover(move |s| s.fill(ground(&theme, 0.035, frost)))
    .press_scale(0.99)
    .pressed(|s| s.opacity(0.82))
    .animate_look(motion::SNAPPY)
    .role(Role::Button)
    .label(words.clone())
    .expanded(false)
    .cursor(Cursor::Pointer)
    .on_press_down(ask(wire, RootRequest::ExpandSurface(id)))
    .child(line(request_glyph(name), 14.0, Ink::Quiet))
    .child(
        text(words)
            .font_size(12.5)
            .line_height(1.3)
            .ink(Ink::Quiet)
            .wrap()
            .grow(),
    )
    .child(chevron(false))
}

fn extension_card(cx: &Cx, wire: &Wire, id: SurfaceId, prompt: &ExtensionInstall) -> El {
    let craft = Craft::of(cx.theme());
    // The extension's own icon when Chromium sends one.
    let medal = match prompt
        .icon_png
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        Some(bitmap) => image(&bitmap)
            .size(28.0, 28.0)
            .radius(7.0)
            .squircle()
            .decorative(),
        None => medallion(&craft, Sign::Puzzle, Tone::Plain),
    };
    let mut card = shell(cx, id, &prompt.title)
        .shortcut(
            "escape",
            answer(wire, id, SurfaceAction::Dismiss, Vec::new()),
        )
        .child(header(
            medal,
            title(prompt.title.clone()),
            None,
            Some(dismiss(&craft, wire, id)),
        ));
    use crate::surfaces::InstallPhase;
    match prompt.phase {
        InstallPhase::Installing => {
            return card.child(
                row()
                    .align(Align::Center)
                    .gap(7.0)
                    .child(searching_mark())
                    .child(note("Installing…")),
            );
        }
        InstallPhase::Installed => {
            if let Some(label) = &prompt.accept_label {
                card = card.child(link(wire, id, SurfaceAction::FollowLink, Vec::new(), label));
            }
            return card;
        }
        InstallPhase::Failed => {
            return card.child(note("Try installing it again from the Web Store."));
        }
        InstallPhase::Prompt => {}
    }
    if !prompt.permissions.is_empty() {
        let rows = prompt.permissions.iter().map(|permission| {
            let words = column()
                .grow()
                .min_width(0.0)
                .gap(2.0)
                .child(
                    text(permission.message.clone())
                        .font_size(12.5)
                        .weight(500.0)
                        .line_height(1.3)
                        .ink(Ink::Primary)
                        .wrap(),
                )
                .children(permission.details.iter().map(|detail| note(detail.clone())));
            well_row()
                .align(Align::Start)
                .padding_xy(11.0, 9.0)
                .child(mark(Mark::Check, 14.0, Ink::Quiet).margin_sides([0.0, 1.0, 0.0, 0.0]))
                .child(words)
        });
        card = card.child(
            column()
                .fill_width()
                .gap(6.0)
                .child(caption("It can:"))
                .child(well_rows(&craft, MARKED_INSET, rows)),
        );
    }
    // Commit on release so dragging off an install button cancels the press.
    let buttons = prompt.actions().into_iter().map(|action| {
        let (label, look) = match (action, &prompt.accept_label) {
            (SurfaceAction::Allow, Some(label)) => (label, Look::Filled),
            _ => (&prompt.abort_label, Look::Ghost),
        };
        Answer {
            letters: label.chars().count(),
            el: answer_face(cx.theme(), label, look).on_press(answer(wire, id, action, Vec::new())),
        }
    });
    card.child(answer_stack(buttons.collect(), Vec::new()))
}

/// A device's signal, of four bars.
fn signal_bars(level: u8) -> El {
    let bar = |index: u8| {
        el().width(2.5)
            .height(4.0 + 2.0 * f32::from(index))
            .radius(1.0)
            .fill(Ink::Quiet)
            .opacity(if index < level.min(4) { 1.0 } else { 0.28 })
    };
    row()
        .gap(1.5)
        .align(Align::End)
        .children((0..4).map(bar))
        .decorative()
}

/// Tangent's loading arc, small and quiet: a list still filling.
fn searching_mark() -> El {
    line(Glyph::Loader, 12.0, Ink::Faint).cycle(motion::Cycle::Spin {
        period: LOADER_PERIOD,
    })
}

fn chooser_card(
    cx: &Cx,
    wire: &Wire,
    id: SurfaceId,
    chooser: &DeviceChooser,
    facts: &PromptFacts,
) -> El {
    let theme = cx.theme().clone();
    let craft = Craft::of(&theme);
    let selected = facts.selection(id).to_vec();
    // Signal and the radio's state are Bluetooth's alone among the choosers.
    let radio = chooser.adapter != ChooserAdapter::Ready
        || chooser.options.iter().any(|option| option.signal.is_some());
    let medal = medallion(
        &craft,
        if radio { Sign::Bluetooth } else { Sign::Plug },
        Tone::Plain,
    );
    let card = shell(cx, id, &chooser.title).child(header(
        medal,
        title(chooser.title.clone()),
        None,
        Some(dismiss(&craft, wire, id)),
    ));
    let card = match &chooser.adapter {
        ChooserAdapter::Off(note) | ChooserAdapter::Unauthorized(note) => {
            let mut words = column()
                .fill_width()
                .padding_xy(11.0, 10.0)
                .gap(4.0)
                .child(body(note.message.clone()));
            if !note.link.is_empty() {
                words = words.child(link(
                    wire,
                    id,
                    SurfaceAction::OpenSettings,
                    Vec::new(),
                    &note.link,
                ));
            }
            card.child(well(&craft).child(words))
        }
        ChooserAdapter::Ready if chooser.options.is_empty() => {
            let words = if chooser.searching {
                "Looking for devices…".to_string()
            } else {
                chooser.empty_text.clone()
            };
            let state = row()
                .fill_width()
                .min_height(60.0)
                .padding_xy(11.0, 10.0)
                .gap(7.0)
                .align(Align::Center)
                .justify(Justify::Center);
            card.child(
                well(&craft).child(
                    state
                        .children(chooser.searching.then(searching_mark))
                        .child(note(words)),
                ),
            )
        }
        ChooserAdapter::Ready => {
            let choosable = chooser.can_choose();
            let wash = craft.wash;
            let rows = chooser.options.iter().map(|option| {
                let on = selected.contains(&option.key);
                let status = if option.connected {
                    Some("Connected")
                } else if option.paired {
                    Some("Paired")
                } else {
                    None
                };
                let mut row = row()
                    .key(format!("option-{}", option.key))
                    .fill_width()
                    .height(32.0)
                    .padding_sides([8.0, 0.0, 10.0, 0.0])
                    .gap(9.0)
                    .align(Align::Center)
                    .radius(7.0)
                    .squircle()
                    .role(Role::ListItem)
                    .label(option.label.clone())
                    .selected(on)
                    .focusable()
                    .cursor(Cursor::Pointer);
                row = if on {
                    row.fill(wash.selected)
                        .hairline(wash.rim)
                        .border_place(BorderPlace::Inside)
                } else {
                    row.fill(Paint::Clear)
                        .hairline(Paint::Clear)
                        .border_place(BorderPlace::Inside)
                        .hover(move |s| s.fill(wash.rest))
                        .pressed(move |s| s.fill(wash.hover))
                };
                row = row
                    .animate_look(motion::SNAPPY)
                    .child(choice_mark(&theme, on, false))
                    .child(
                        text(option.label.clone())
                            .font_size(13.0)
                            .weight(if on { 600.0 } else { 500.0 })
                            .ink(Ink::Primary)
                            .truncate()
                            .grow(),
                    );
                if let Some(status) = status {
                    row = row.child(
                        self::row()
                            .gap(5.0)
                            .align(Align::Center)
                            .children(option.connected.then(|| live_dot(&craft, true)))
                            .child(text(status).font_size(11.5).ink(Ink::Faint)),
                    );
                }
                row = row
                    .children(option.signal.map(signal_bars))
                    .disabled(!choosable);
                if choosable {
                    row = row.on_press_down(ask(
                        wire,
                        RootRequest::ToggleSurfaceOption {
                            id,
                            key: option.key,
                            multiple: chooser.multiple,
                        },
                    ));
                }
                row
            });
            let list = column()
                .key(format!("options-{}", id.0))
                .fill_width()
                .padding(4.0)
                .gap(2.0)
                .max_height(208.0)
                .scroll()
                .children(rows);
            let mut devices = well(&craft).child(list);
            if chooser.searching {
                devices = devices.child(rule(&craft, 12.0)).child(
                    self::row()
                        .fill_width()
                        .height(30.0)
                        .padding_xy(12.0, 0.0)
                        .gap(7.0)
                        .align(Align::Center)
                        .child(searching_mark())
                        .child(note("Looking for more devices…")),
                );
            }
            card.child(devices)
        }
    };
    let answer_now = chooser_answer(chooser, &selected);
    let primary = {
        // Off, it still keeps its press from the page: a disabled button is not
        // hit, so its slot is.
        let enabled = answer_now.is_some();
        let face = answer_face(&theme, &chooser.ok_label, Look::Filled).grow();
        let face = if enabled {
            face
        } else {
            face.disabled(true).opacity(0.45).cursor(Cursor::Default)
        };
        let wire = wire.clone();
        let slot = row().on_press_down(move |act| {
            if let Some((action, choices)) = answer_now.clone() {
                wire.send(
                    act,
                    RootRequest::AnswerSurface {
                        id,
                        action,
                        choices,
                    },
                );
            }
        });
        Answer {
            letters: chooser.ok_label.chars().count(),
            el: slot.child(face),
        }
    };
    let cancel = look_button(
        cx,
        &chooser.cancel_label,
        Look::Ghost,
        answer(wire, id, SurfaceAction::Deny, Vec::new()),
    );
    let mut quiet = Vec::new();
    if chooser.rescan {
        let mut rescan = look_button(
            cx,
            action_label(SurfaceAction::Rescan),
            Look::Quiet,
            answer(wire, id, SurfaceAction::Rescan, Vec::new()),
        );
        // Off while a scan runs; the host would refuse it then.
        if !chooser.can_rescan() {
            rescan.el = rescan.el.opacity(0.5);
        }
        quiet.push(rescan);
    }
    card.child(answer_stack(vec![primary, cancel], quiet))
}

fn download_card(cx: &Cx, wire: &Wire, id: SurfaceId, warning: &DownloadWarning) -> El {
    let craft = Craft::of(cx.theme());
    let mut words = column().fill_width().padding_xy(11.0, 10.0).gap(3.0).child(
        text(warning.summary.clone())
            .font_size(12.5)
            .weight(500.0)
            .line_height(1.35)
            .ink(Ink::Primary)
            .wrap(),
    );
    if let Some(detail) = &warning.detail {
        words = words.child(note(detail.clone()));
    }
    // No corner X: a held download has no "decide later" answer.
    shell(cx, id, &warning.file_name)
        .child(header(
            medallion(&craft, Sign::Warning, Tone::Caution),
            title(warning.file_name.clone()),
            None,
            None,
        ))
        .child(well(&craft).child(words))
        .child(chromium_buttons(
            cx,
            wire,
            id,
            &warning.actions,
            secant_kit::chrome::PressOn::Release,
        ))
}

fn address_card(cx: &Cx, wire: &Wire, id: SurfaceId, prompt: &crate::surfaces::AddressSave) -> El {
    let craft = Craft::of(cx.theme());
    let heading = match (prompt.update, prompt.account || prompt.migration) {
        (true, true) => "Update address in your account?",
        (true, false) => "Update address?",
        (false, true) => "Save address in your account?",
        (false, false) => "Save address?",
    };
    // Only the address scrolls. Even a long unbroken line must leave both
    // answers and the close button visible.
    let lines = prompt
        .address
        .lines()
        .chain([prompt.phone.as_str(), prompt.email.as_str()]);
    let mut details = column()
        .key(format!("address-{}", id.0))
        .fill_width()
        .min_width(0.0)
        .max_height(190.0)
        .scroll()
        .padding_xy(11.0, 10.0)
        .gap(3.0);
    for line in lines.filter(|line| !line.is_empty()) {
        details = details.child(
            text(line.to_owned())
                .fill_width()
                .font_size(13.0)
                .ink(Ink::Primary)
                .wrap(),
        );
    }
    if !prompt.previous.is_empty() {
        details = details.child(note(format!(
            "Previously saved\n{}",
            prompt.previous.join("\n")
        )));
    }
    let button = |label: &str, look, action| Answer {
        letters: label.len(),
        el: answer_face(cx.theme(), label, look).on_press(answer(wire, id, action, Vec::new())),
    };
    let primary = button(
        if prompt.update { "Update" } else { "Save" },
        Look::Filled,
        SurfaceAction::Allow,
    );
    let decline = button(
        if prompt.migration {
            "Never"
        } else {
            "No thanks"
        },
        Look::Ghost,
        SurfaceAction::Deny,
    );
    let close = mark_button(
        &craft,
        mark(Mark::Close, 12.0, Ink::Quiet),
        24.0,
        12.0,
        "Dismiss",
        true,
    )
    .margin_sides([0.0, 2.0, -4.0, 0.0])
    .on_press(answer(wire, id, SurfaceAction::Dismiss, Vec::new()));
    shell(cx, id, heading)
        .shortcut(
            "escape",
            answer(wire, id, SurfaceAction::Dismiss, Vec::new()),
        )
        .child(header(
            medallion(&craft, Sign::Info, Tone::Plain),
            title(heading),
            None,
            Some(close),
        ))
        .child(well(&craft).child(details))
        .child(answer_stack(vec![primary, decline], Vec::new()))
}

fn password_card(cx: &Cx, wire: &Wire, id: SurfaceId, prompt: &PasswordSave) -> El {
    let craft = Craft::of(cx.theme());
    let site = well_row()
        .child(line(Glyph::Globe, 14.0, Ink::Faint))
        .child(
            text(prompt.origin.clone())
                .font_size(12.5)
                .ink(Ink::Quiet)
                .wrap()
                .grow(),
        );
    let account = match (&prompt.username, &prompt.federation) {
        (Some(username), Some(federation)) => {
            Some((Some(username), Some(format!("with {federation}"))))
        }
        (Some(username), None) => Some((Some(username), None)),
        (None, Some(federation)) => Some((None, Some(format!("With {federation}")))),
        (None, None) => None,
    };
    let account = account.map(|(username, with)| {
        well_row()
            .child(line(Glyph::UserRound, 14.0, Ink::Faint))
            .children(username.map(|username| {
                text(username.clone())
                    .font_size(13.0)
                    .weight(550.0)
                    .ink(Ink::Primary)
                    .wrap()
                    .grow()
            }))
            .children(with.map(|with| text(with).font_size(12.0).ink(Ink::Faint)))
    });
    shell(cx, id, &prompt.title)
        .child(header(
            medallion(&craft, Sign::Key, Tone::Plain),
            title(prompt.title.clone()),
            None,
            Some(dismiss(&craft, wire, id)),
        ))
        .child(well_rows(
            &craft,
            MARKED_INSET,
            [Some(site), account].into_iter().flatten(),
        ))
        .child(chromium_buttons(
            cx,
            wire,
            id,
            &prompt.actions,
            secant_kit::chrome::PressOn::Down,
        ))
}

fn sad_tab_card(cx: &Cx, wire: &Wire, id: SurfaceId, sad: &SadTab) -> El {
    let craft = Craft::of(cx.theme());
    let mut words = column()
        .fill_width()
        .gap(6.0)
        .child(body(sad.message.clone()));
    if !sad.advice.is_empty() {
        let advice = sad.advice.iter().map(|line| {
            row()
                .fill_width()
                .gap(7.0)
                .align(Align::Start)
                .child(
                    el().size(3.0, 3.0)
                        .radius(1.5)
                        .fill(Ink::Faint)
                        .margin_sides([2.0, 7.0, 0.0, 0.0])
                        .decorative(),
                )
                .child(note(line.clone()).grow())
        });
        words = words.child(column().fill_width().gap(3.0).children(advice));
    }
    let answers = vec![
        (SurfaceAction::Allow, sad.button_label.clone()),
        (SurfaceAction::FollowLink, sad.link.clone()),
    ];
    // No corner X: it goes when the renderer comes back.
    shell(cx, id, &sad.message)
        .child(header(
            medallion(&craft, Sign::Frown, Tone::Plain),
            title(sad.title.clone()),
            None,
            None,
        ))
        .child(words)
        .child(surface_buttons(cx, wire, id, answers))
}

fn chip_card(cx: &Cx, wire: &Wire, id: SurfaceId, chip: &ContentChip) -> El {
    let theme = cx.theme().clone();
    let craft = Craft::of(&theme);
    let wash = craft.wash;
    let toggle = if chip.bubble.is_some() {
        SurfaceAction::Close
    } else {
        SurfaceAction::Open
    };
    // Open, the bubble's title is the header: one name, said once.
    let heading = match &chip.bubble {
        Some(bubble) => bubble.title.trim_end_matches(':').to_string(),
        None => chip.tooltip.clone(),
    };
    let open = chip.bubble.is_some();
    let header = row()
        .fill_width()
        .min_height(36.0)
        .padding_xy(12.0, 9.0)
        .gap(9.0)
        .align(Align::Center)
        .hover(move |s| s.fill(wash.rest))
        .pressed(move |s| s.fill(wash.hover))
        .animate_look(motion::SNAPPY)
        .role(Role::Button)
        .label(heading.clone())
        .expanded(open)
        .cursor(Cursor::Pointer)
        .on_press_down(answer(wire, id, toggle, Vec::new()))
        .child(sign(Sign::Shield, 14.0, Ink::Quiet))
        .child(
            text(heading.clone())
                .font_size(12.5)
                .weight(if open { 620.0 } else { 500.0 })
                .line_height(1.3)
                .ink(if open { Ink::Primary } else { Ink::Quiet })
                .wrap()
                .grow(),
        )
        .child(chevron(open));
    // No corner X: the chip goes when Chromium's icon would. Closed, it is
    // the one line; open, that line heads the bubble under it.
    let card = glazed(
        column()
            .key(card_key(id))
            .fill_width()
            .radius(if open { RADIUS } else { 13.0 }),
        cx,
        if open { 4 } else { 3 },
    )
    .role(Role::Dialog)
    .label(heading)
    .child(header);
    let Some(bubble) = &chip.bubble else {
        return card;
    };
    let mut inside = column()
        .fill_width()
        .padding_sides([PAD, 2.0, PAD, PAD])
        .gap(12.0);
    if let Some(message) = &bubble.message {
        inside = inside.child(body(message.clone()));
    }
    if !bubble.entries.is_empty() {
        let entries = bubble.entries.iter().map(|entry| {
            well_row()
                .hover(move |s| s.fill(wash.rest))
                .pressed(move |s| s.fill(wash.hover))
                .animate_look(motion::SNAPPY)
                .role(Role::Link)
                .label(entry.title.clone())
                .cursor(Cursor::Pointer)
                .on_press_down(answer(wire, id, SurfaceAction::Choose, vec![entry.key]))
                .child(line(Glyph::External, 14.0, Ink::Faint))
                .child(
                    text(entry.title.clone())
                        .font_size(12.5)
                        .line_height(1.3)
                        .ink(Ink::Accent)
                        .wrap()
                        .grow(),
                )
        });
        inside = inside.child(well_rows(&craft, MARKED_INSET, entries));
    }
    if let Some(choice) = &bubble.choice {
        let mut choices = column().fill_width().gap(2.0);
        for (action, label, selected) in [
            (
                SurfaceAction::Allow,
                &choice.allow_label,
                choice.allow_selected,
            ),
            (
                SurfaceAction::Deny,
                &choice.block_label,
                !choice.allow_selected,
            ),
        ] {
            let mut row = row()
                .fill_width()
                .min_height(28.0)
                .padding_xy(6.0, 5.0)
                .gap(9.0)
                .align(Align::Center)
                .radius(7.0)
                .squircle()
                .child(choice_mark(&theme, selected, true))
                .child(
                    text(label.clone())
                        .font_size(12.5)
                        .line_height(1.3)
                        .ink(if selected { Ink::Primary } else { Ink::Quiet })
                        .wrap()
                        .grow(),
                );
            // Fixed by policy, the choice is shown and neither is offered.
            row = if choice.modifiable {
                row.hover(move |s| s.fill(wash.rest))
                    .pressed(move |s| s.fill(wash.hover))
                    .animate_look(motion::SNAPPY)
                    .role(Role::Radio)
                    .label(label.clone())
                    .selected(selected)
                    .cursor(Cursor::Pointer)
                    .on_press_down(answer(wire, id, action, Vec::new()))
            } else {
                row.opacity(0.55)
            };
            choices = choices.child(row);
        }
        // The rows' own room sets their marks under the header's sign.
        inside = inside.child(choices.margin_xy(-6.0, 0.0));
    }
    let answers = [
        (SurfaceAction::Done, &bubble.done),
        (SurfaceAction::OpenSettings, &bubble.manage),
    ]
    .into_iter()
    .filter_map(|(action, label)| label.clone().map(|label| (action, label)))
    .collect();
    card.child(inside.child(surface_buttons(cx, wire, id, answers)))
}

pub(super) fn peek_notice(cx: &Cx, host: &Rc<Host>, id: SurfaceId, notice: &InfoBar) -> El {
    infobar_card(cx, &Wire::Root(host.clone()), id, notice)
}

fn infobar_card(cx: &Cx, wire: &Wire, id: SurfaceId, infobar: &InfoBar) -> El {
    let craft = Craft::of(cx.theme());
    let name = infobar
        .title
        .clone()
        .unwrap_or_else(|| infobar.message.clone());
    // Untitled, the message is all the bar says: it takes the title's ink.
    let (heading, message) = match &infobar.title {
        Some(words) => (title(words.clone()), Some(body(infobar.message.clone()))),
        None => (
            text(infobar.message.clone())
                .font_size(12.5)
                .weight(500.0)
                .line_height(1.35)
                .ink(Ink::Primary)
                .wrap(),
            None,
        ),
    };
    let mut under = column().fill_width().gap(4.0).children(message);
    if let Some(words) = &infobar.link {
        under =
            under.child(row().child(link(wire, id, SurfaceAction::FollowLink, Vec::new(), words)));
    }
    let under = (infobar.title.is_some() || infobar.link.is_some())
        .then_some(under.margin_sides([0.0, 2.0, 0.0, 0.0]));
    let close = infobar.closeable.then(|| dismiss(&craft, wire, id));
    let mut card = shell(cx, id, &name).child(header(
        medallion(&craft, Sign::Info, Tone::Plain),
        heading,
        under,
        close,
    ));
    if infobar.closeable {
        card = card.shortcut(
            "escape",
            answer(wire, id, SurfaceAction::Dismiss, Vec::new()),
        );
    }
    let buttons = infobar.buttons();
    if !buttons.is_empty() {
        card = card.child(surface_buttons(cx, wire, id, buttons));
    }
    card
}

/// Use the sheet's standard well and keep the accent outside the focused field.
pub(super) fn sunk(field: El, theme: &Theme) -> El {
    let craft = Craft::of(theme);
    let ring = if theme.dark {
        theme.accent
    } else {
        primary_body(theme)
    };
    let glow = Shadow::drop(0.0, 5.0)
        .spread(1.0)
        .paint(Paint::Raw(ring, 0.30));
    recessed(field, &craft)
        .focus_ring(false)
        .hover(move |s| s.fill(craft.well_hover))
        .focused(move |s| s.border(1.5, Paint::Raw(ring, 1.0)).shadow(glow))
        .animate_look(motion::SNAPPY)
}

/// A card's single-line field: Escape gives the keyboard back to the page
/// without taking the key.
fn card_field(cx: &Cx, value: State<String>, key: String, label: &str) -> El {
    sunk(
        field(value)
            .placeholder(label)
            .label(label)
            .key(key)
            .fill_width()
            .height(30.0)
            .padding_xy(10.0, 6.0)
            .radius(8.0)
            .squircle(),
        cx.theme(),
    )
    .shortcut_through("escape", |act| act.blur())
}

/// An HTTP auth challenge: who asks, the saved credential's button, fields
/// for another, Sign in and Cancel.
fn auth_card(cx: &mut Cx, wire: &Wire, id: SurfaceId, auth: &HttpAuth) -> El {
    let craft = Craft::of(cx.theme());
    let host_name = auth
        .origin
        .split_once("://")
        .map_or(auth.origin.as_str(), |(_, host)| host);
    let proxy = if auth.proxy { "the proxy " } else { "" };
    let label = format!("Sign in to {proxy}{host_name}");
    let mut card = shell(cx, id, &label).child(header(
        medallion(&craft, Sign::Lock, Tone::Plain),
        title(label.clone()),
        None,
        Some(dismiss(&craft, wire, id)),
    ));
    if auth.not_private {
        let amber = caution(craft.dark);
        card = card.child(
            row()
                .fill_width()
                .min_height(28.0)
                .padding_xy(9.0, 6.0)
                .gap(7.0)
                .align(Align::Center)
                .radius(8.0)
                .squircle()
                .fill(Paint::Raw(amber, if craft.dark { 0.11 } else { 0.10 }))
                .hairline(Paint::Raw(amber, if craft.dark { 0.20 } else { 0.24 }))
                .border_place(BorderPlace::Inside)
                .child(line(Glyph::ShieldAlert, 13.0, Paint::Raw(amber, 1.0)))
                .child(
                    text("Your connection to this site isn't private")
                        .font_size(11.5)
                        .line_height(1.3)
                        .ink(Ink::Quiet)
                        .wrap()
                        .grow(),
                ),
        );
    }
    if let Some(saved) = &auth.saved {
        // The saved credential is the one-press answer: a plate raised off
        // the card, above the fields for any other.
        let words = format!("Sign in as {}", saved.username);
        let who = Span::new("Sign in as ".len()..words.len())
            .ink(Ink::Primary)
            .weight(600.0);
        let (over, down) = (craft.plate_hover, craft.plate_press);
        card = card.child(
            raised(
                row()
                    .fill_width()
                    .height(36.0)
                    .padding_sides([10.0, 0.0, 9.0, 0.0])
                    .gap(9.0)
                    .radius(10.0)
                    .squircle()
                    .align(Align::Center),
                &craft,
            )
            .hover(move |s| s.fill(over))
            .press_scale(0.99)
            .pressed(move |s| s.fill(down))
            .animate_look(motion::SNAPPY)
            .role(Role::Button)
            .label(words.clone())
            .focusable()
            .press_keeps_focus()
            .cursor(Cursor::Pointer)
            .on_press_down(answer(wire, id, SurfaceAction::Choose, vec![saved.key]))
            .child(line(Glyph::UserRound, 15.0, Ink::Quiet))
            .child(
                rich_text(words, vec![who])
                    .font_size(12.5)
                    .weight(450.0)
                    .ink(Ink::Quiet)
                    .truncate()
                    .grow(),
            )
            .child(mark(Mark::Caret, 13.0, Ink::Faint)),
        );
    }
    let username = cx.state(&format!("auth-username-{}", id.0), String::new);
    let password = cx.state(&format!("auth-password-{}", id.0), String::new);
    // Enter in either field and the Sign in button send what they hold.
    let sign_in = || {
        let wire = wire.clone();
        move |act: &mut Act| {
            let credentials = Credentials {
                username: username.get(act),
                password: password.get(act),
            };
            wire.send(act, RootRequest::SignIn { id, credentials });
        }
    };
    card = card.child(
        column()
            .fill_width()
            .gap(6.0)
            .child(
                card_field(
                    cx,
                    username,
                    format!("{FIELD_PREFIX}auth-{}-username", id.0),
                    "Username",
                )
                .on_submit(sign_in()),
            )
            .child(
                card_field(cx, password, auth_password_key(id.0), "Password")
                    .secure()
                    .on_submit(sign_in()),
            ),
    );
    // With a saved credential, its button is the primary answer.
    let look = if auth.saved.is_some() {
        Look::Ghost
    } else {
        Look::Filled
    };
    let sign_in_button = look_button(cx, action_label(SurfaceAction::SignIn), look, sign_in());
    let cancel = look_button(
        cx,
        "Cancel",
        Look::Ghost,
        answer(wire, id, SurfaceAction::Deny, Vec::new()),
    );
    card.child(answer_stack(vec![sign_in_button, cancel], Vec::new()))
}

/// Chromium's find bar: the field, the match count, the steps and the X. The
/// field takes Chromium's text when the card appears or Chromium replaces it;
/// what the user types is theirs.
fn find_card(cx: &mut Cx, wire: &Wire, id: SurfaceId, find: &Find) -> El {
    let controls = find_row(cx, wire, id, find);
    glazed(
        column()
            .key(card_key(id))
            .fill_width()
            .padding(6.0)
            .radius(13.0),
        cx,
        4,
    )
    .role(Role::Dialog)
    .label("Find in page")
    .child(controls)
}

/// The find controls both presentations share: a card's, and the Peek
/// card's find row.
pub(super) fn find_controls(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, find: &Find) -> El {
    find_row(cx, &Wire::Root(host.clone()), id, find)
}

fn find_row(cx: &mut Cx, wire: &Wire, id: SurfaceId, find: &Find) -> El {
    let theme = cx.theme().clone();
    let craft = Craft::of(&theme);
    let query = cx.state(&format!("find-query-{}-{}", id.0, find.text_serial), || {
        find.text.clone()
    });
    let has_text = !query.get(cx).is_empty();
    let can_step = has_text && !find.no_match();
    let send = |action: SurfaceAction| {
        let wire = wire.clone();
        move |act: &mut Act| {
            wire.send(
                act,
                RootRequest::Find {
                    id,
                    action,
                    query: None,
                },
            )
        }
    };
    let edit = wire.clone();
    // The field itself, for the recess around it to focus (the key stays
    // for the host, which focuses it from outside the view).
    let focus = cx.component("find", |cx| cx.target(&id.0.to_string()));
    let input = field(query)
        .placeholder("Find in page")
        .label("Find in page")
        .key(find_field_key(id))
        .target(focus)
        .grow()
        .min_width(0.0)
        .height(28.0)
        .padding_xy(0.0, 5.5)
        .focus_ring(false)
        .on_edit(move |act, text| {
            edit.send(
                act,
                RootRequest::Find {
                    id,
                    action: SurfaceAction::Find,
                    query: Some(text.to_owned()),
                },
            )
        })
        .on_submit(send(SurfaceAction::FindNext))
        .shortcut("shift-enter", send(SurfaceAction::FindPrevious))
        .shortcut_through("escape", {
            let dismiss = send(SurfaceAction::Dismiss);
            move |act| {
                dismiss(act);
                act.blur();
            }
        });
    // The field's recess holds its magnifier and the count: a press on
    // either is a press on the field.
    let mut search = sunk(
        row()
            .grow()
            .min_width(0.0)
            .height(28.0)
            .padding_xy(8.0, 0.0)
            .gap(6.0)
            .radius(8.0)
            .squircle()
            .align(Align::Center),
        &theme,
    )
    .cursor(Cursor::Text)
    .on_press_down(move |act| focus.focus(act))
    .child(line(Glyph::Search, 13.0, Ink::Faint))
    .child(input);
    if let Some(result) = find.result.filter(|_| has_text) {
        search = search.child(
            text(format!("{}/{}", result.active, result.matches))
                .font(Font::Mono)
                .font_size(11.0)
                .ink(Ink::Faint),
        );
    }
    let mut controls = row()
        .gap(2.0)
        .fill_width()
        .align(Align::Center)
        .child(search.margin_sides([0.0, 0.0, 4.0, 0.0]));
    for (action, which) in [
        (SurfaceAction::FindPrevious, Glyph::ChevronUp),
        (SurfaceAction::FindNext, Glyph::ChevronDown),
    ] {
        let face = line(which, 14.0, if can_step { Ink::Quiet } else { Ink::Faint });
        let step = mark_button(&craft, face, 26.0, 7.0, action_label(action), can_step)
            .key(format!("find-{action:?}"));
        controls = controls.child(if can_step {
            step.on_press_down(send(action))
        } else {
            step
        });
    }
    controls.child(
        mark_button(
            &craft,
            mark(Mark::Close, 13.0, Ink::Quiet),
            26.0,
            7.0,
            "Close find",
            true,
        )
        .key("find-close")
        .on_press_down(send(SurfaceAction::Dismiss)),
    )
}

/// An extension refusal's feedback form, or its saved note. Its answers go to
/// Rust state through the root.
fn feedback_card(cx: &mut Cx, wire: &Wire, feedback: &FeedbackCard) -> El {
    let theme = cx.theme().clone();
    let craft = Craft::of(&theme);
    let alert = feedback.alert;
    let press = |answer: FeedbackAnswer, answers: Option<(State<String>, State<String>)>| {
        let wire = wire.clone();
        move |act: &mut Act| {
            let answers = answers.map(|(trying, expected)| (trying.get(act), expected.get(act)));
            wire.send(
                act,
                RootRequest::AnswerFeedback {
                    alert,
                    answer,
                    answers,
                },
            );
        }
    };
    if let AlertPhase::Saved(path) = &feedback.phase {
        let done = look_button(
            cx,
            FeedbackAnswer::Done.label(),
            Look::Filled,
            press(FeedbackAnswer::Done, None),
        );
        let saved = note(format!(
            "Saved on this Mac to {}. Nothing was sent.",
            path.display()
        ));
        return sheet(cx, feedback_key(alert), "Report saved")
            .child(header(
                medallion(&craft, Sign::Saved, Tone::Plain),
                title("Report saved"),
                Some(saved.margin_sides([0.0, 2.0, 0.0, 0.0])),
                None,
            ))
            .child(answer_stack(vec![done], Vec::new()));
    }
    let label = format!("Send feedback about {}", feedback.extension_name);
    let lead = note("Tell us what you needed, so we know what to support next.")
        .margin_sides([0.0, 2.0, 0.0, 0.0]);
    let mut form = sheet(cx, feedback_key(alert), &label).child(header(
        medallion(&craft, Sign::Report, Tone::Plain),
        title(label.clone()),
        Some(lead),
        None,
    ));
    let trying = cx.state(&format!("feedback-trying-{alert}"), String::new);
    let expected = cx.state(&format!("feedback-expected-{alert}"), String::new);
    for (index, (label, value)) in [
        ("What were you trying to do?", trying),
        ("What did you expect to happen?", expected),
    ]
    .into_iter()
    .enumerate()
    {
        // Core's field, growing by the lines it holds.
        let field = sunk(
            field(value)
                .lines(2, 5)
                .fill_width()
                .padding_xy(10.0, 7.0)
                .radius(8.0)
                .squircle()
                .font_size(12.5)
                .label(label)
                .key(format!("{FIELD_PREFIX}feedback-{alert}-{index}")),
            &theme,
        )
        .shortcut_through("escape", |act| act.blur());
        form = form.child(
            column()
                .gap(5.0)
                .fill_width()
                .child(caption(label))
                .child(field),
        );
    }
    form = form.child(
        column()
            .gap(5.0)
            .fill_width()
            .child(note(
                "Saved on this Mac with your answers; nothing is sent:",
            ))
            .child(
                well(&craft).child(
                    column().fill_width().padding_xy(10.0, 8.0).child(
                        text(feedback.context.clone())
                            .font(Font::Mono)
                            .font_size(10.5)
                            .line_height(1.45)
                            .ink(Ink::Quiet)
                            .wrap(),
                    ),
                ),
            ),
    );
    if let AlertPhase::SaveFailed(error) = &feedback.phase {
        form = form.child(warning_line(&craft, error.clone()));
    }
    let answers = Some((trying, expected));
    let save = look_button(
        cx,
        FeedbackAnswer::Save.label(),
        Look::Filled,
        press(FeedbackAnswer::Save, answers),
    );
    let cancel = look_button(
        cx,
        FeedbackAnswer::Cancel.label(),
        Look::Ghost,
        press(FeedbackAnswer::Cancel, answers),
    );
    form.child(answer_stack(vec![save, cancel], Vec::new()))
}

/// Tangent quit unexpectedly: may its report be sent? One card for however
/// many crashes are unanswered. Escape on it is Not Now.
fn crash_card(cx: &mut Cx, wire: &Wire, reports: &CrashReports) -> El {
    let craft = Craft::of(cx.theme());
    let crashes = reports.unanswered;
    let heading = match crashes {
        0 | 1 => "Tangent quit unexpectedly".to_string(),
        many => format!("Tangent quit unexpectedly {many} times"),
    };
    let lead = body(if crashes > 1 {
        "Reports help us fix it. They can contain addresses and parts of open pages."
    } else {
        "A report helps us fix it. It can contain addresses and parts of open pages."
    })
    .margin_sides([0.0, 2.0, 0.0, 0.0]);
    let press = |answer| ask(wire, RootRequest::AnswerCrash(answer));
    let mut card = sheet(cx, CRASH_KEY.into(), &heading)
        .shortcut("escape", press(CrashAnswer::NotNow))
        .child(header(
            medallion(&craft, Sign::Report, Tone::Plain),
            title(heading.clone()),
            Some(lead),
            None,
        ));
    if reports.answer_failed {
        card = card.child(warning_line(&craft, "Tangent couldn’t do that. Try again."));
    }
    let button = |cx: &Cx, answer: CrashAnswer, look| {
        look_button(cx, answer.label(crashes), look, press(answer))
    };
    let pair = vec![
        button(cx, CrashAnswer::Send, Look::Filled),
        button(cx, CrashAnswer::NotNow, Look::Ghost),
    ];
    let always = vec![button(cx, CrashAnswer::Always, Look::Quiet)];
    card.child(answer_stack(pair, always))
}

/// What went wrong with a card's last answer, in amber's company.
fn warning_line(craft: &Craft, words: impl Into<String>) -> El {
    row()
        .fill_width()
        .gap(7.0)
        .align(Align::Start)
        .child(
            sign(Sign::Warning, 13.0, Paint::Raw(caution(craft.dark), 1.0))
                .margin_sides([0.0, 1.5, 0.0, 0.0]),
        )
        .child(body(words).grow())
}

fn card_element(cx: &mut Cx, wire: &Wire, surface: &Surface, facts: &PromptFacts) -> El {
    let id = surface.id;
    match &surface.facts {
        SurfaceFacts::Permission(prompt) if prompt.quiet && !facts.expanded(id) => {
            quiet_permission(cx, wire, id, prompt)
        }
        SurfaceFacts::Permission(prompt) => permission_card(cx, wire, id, prompt),
        SurfaceFacts::ExtensionInstall(prompt) => extension_card(cx, wire, id, prompt),
        SurfaceFacts::FedCm(facts) => sign_in::sign_in_card(cx, wire, id, facts),
        SurfaceFacts::DeviceChooser(chooser) => chooser_card(cx, wire, id, chooser, facts),
        SurfaceFacts::DownloadWarning(warning) => download_card(cx, wire, id, warning),
        SurfaceFacts::InfoBar(infobar) => infobar_card(cx, wire, id, infobar),
        SurfaceFacts::AddressSave(prompt) => address_card(cx, wire, id, prompt),
        SurfaceFacts::PasswordSave(prompt) => password_card(cx, wire, id, prompt),
        SurfaceFacts::SadTab(sad) => sad_tab_card(cx, wire, id, sad),
        SurfaceFacts::ContentChip(chip) => chip_card(cx, wire, id, chip),
        SurfaceFacts::HttpAuth(auth) => auth_card(cx, wire, id, auth),
        SurfaceFacts::Find(find) => find_card(cx, wire, id, find),
    }
}

/// The cards for `model`: each pane's column over its page, one group for
/// assistive technology while any card shows.
pub(crate) fn element(cx: &mut Cx, model: &PromptsModel, host: &Rc<Host>) -> El {
    let mut layer = stack().fill_width().fill_height();
    if model.columns.is_empty() {
        return layer;
    }
    let wire = Wire::Root(host.clone());
    layer = layer.role(Role::Group).label(PROMPTS_LABEL);
    for (index, ((left, top, width), cards)) in model.columns.iter().enumerate() {
        let mut column = column().left(*left).top(*top).width(*width).gap(8.0);
        if index == 0 {
            column = column.children(
                model
                    .crash_shown()
                    .map(|reports| crash_card(cx, &wire, reports)),
            );
        }
        if index == 0 && model.feedback_shown() {
            column = column.children(
                model
                    .facts
                    .feedback
                    .iter()
                    .map(|card| feedback_card(cx, &wire, card)),
            );
        }
        column = column.children(
            cards
                .iter()
                .map(|surface| card_element(cx, &wire, surface, &model.facts)),
        );
        layer = layer.child(column);
    }
    layer
}

// --- The gallery --------------------------------------------------------------

/// The key of the gallery's page: the window claims its rect, as it does a
/// settings page's.
pub(crate) const GALLERY_PANEL: &str = "surfaces-gallery-panel";
/// The strip along the gallery's top edge that moves the window when no
/// toolbar is over it: the overlay reports it as the window's drag band.
pub(crate) const GALLERY_DRAG: &str = "surfaces-drag";
const GALLERY_DRAG_STRIP: f32 = 14.0;
/// Each page scrolls from its own top: its scroll's key is this and the
/// page's slug.
const GALLERY_SCROLL: &str = "surfaces-gallery-scroll";
/// What assistive technology calls the gallery.
const GALLERY_LABEL: &str = "Surface Gallery";

/// The samples' ids, far from any the host mints: a sample and a live card
/// never share a key.
const SAMPLE_IDS: u64 = 0x5A4D_504C_0000;
/// The cards' width over a page (`surfaces::CARD_W`): the samples are shown
/// at the size they have there.
const GALLERY_CARD: f32 = 320.0;
const GALLERY_GAP: f32 = 28.0;

/// One sample: a host surface, or one of Tangent's own cards.
#[derive(Clone, Debug, PartialEq)]
enum Sample {
    Card(Box<Surface>),
    Feedback(FeedbackCard),
    Crash(CrashReports),
}

/// The gallery's pages, one per entry in its rail. Only the page shown is
/// built.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GalleryPage {
    #[default]
    Permissions,
    Passwords,
    Choosers,
    Downloads,
    PageBars,
    Catalog(CatalogPage),
}

impl GalleryPage {
    /// The rail's groups, in order, under their headings.
    const GROUPS: [(&'static str, &'static [GalleryPage]); 4] = [
        (
            "Prompt cards",
            &[
                Self::Permissions,
                Self::Passwords,
                Self::Choosers,
                Self::Downloads,
                Self::PageBars,
            ],
        ),
        (
            "Tangent Account",
            &[
                Self::Catalog(CatalogPage::SignIn),
                Self::Catalog(CatalogPage::Recovery),
                Self::Catalog(CatalogPage::Account),
                Self::Catalog(CatalogPage::SignedOut),
            ],
        ),
        (
            "Sync",
            &[
                Self::Catalog(CatalogPage::Status),
                Self::Catalog(CatalogPage::Deletions),
                Self::Catalog(CatalogPage::Earlier),
                Self::Catalog(CatalogPage::Devices),
            ],
        ),
        (
            "Browser",
            &[
                Self::Catalog(CatalogPage::Autofill),
                Self::Catalog(CatalogPage::Notices),
            ],
        ),
    ];

    #[cfg(test)]
    fn all() -> impl Iterator<Item = GalleryPage> {
        Self::GROUPS
            .into_iter()
            .flat_map(|(_, pages)| pages.iter().copied())
    }

    fn title(self) -> &'static str {
        match self {
            Self::Permissions => "Permissions",
            Self::Passwords => "Passwords and sign-in",
            Self::Choosers => "Device choosers",
            Self::Downloads => "Downloads and extensions",
            Self::PageBars => "Page bars and errors",
            Self::Catalog(page) => page.title(),
        }
    }

    fn note(self) -> &'static str {
        match self {
            Self::Permissions => {
                "A site asking for the camera, microphone, notifications and more, open and quiet."
            }
            Self::Passwords => {
                "Saving and updating passwords, and signing in to a site or a proxy."
            }
            Self::Choosers => "Picking a Bluetooth device for a site, and when Bluetooth is off.",
            Self::Downloads => {
                "A risky download, adding an extension, and reporting an extension Tangent refused."
            }
            Self::PageBars => "Find in page, blocked pop-ups, info bars and a crashed tab.",
            Self::Catalog(page) => page.note(),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Permissions => "permissions",
            Self::Passwords => "passwords",
            Self::Choosers => "choosers",
            Self::Downloads => "downloads",
            Self::PageBars => "page-bars",
            Self::Catalog(page) => page.key().trim_start_matches("catalog-"),
        }
    }

    fn icon(self, ink: Ink) -> El {
        let name = match self {
            Self::Permissions => ph::PERMISSIONS,
            Self::Passwords => ph::PASSWORDS,
            Self::Choosers => ph::BLUETOOTH,
            Self::Downloads => ph::DOWNLOADS,
            Self::PageBars => ph::APP_WINDOW,
            Self::Catalog(CatalogPage::SignIn) => ph::USER_PLUS,
            Self::Catalog(CatalogPage::Recovery) => ph::LIFEBUOY,
            Self::Catalog(CatalogPage::Account) => ph::PROFILE,
            Self::Catalog(CatalogPage::SignedOut) => ph::SIGN_OUT,
            Self::Catalog(CatalogPage::Status) => ph::CLOUD_CHECK,
            Self::Catalog(CatalogPage::Deletions) => ph::TRASH,
            Self::Catalog(CatalogPage::Earlier) => ph::HISTORY,
            Self::Catalog(CatalogPage::Devices) => ph::DEVICES,
            Self::Catalog(CatalogPage::Autofill) => ph::ID_CARD,
            Self::Catalog(CatalogPage::Notices) => ph::BELL,
        };
        ico(name, 16.0, ink).decorative()
    }

    /// The page a prompt sample is shown on.
    fn of(sample: &Sample) -> Self {
        match sample {
            Sample::Feedback(_) => Self::Downloads,
            Sample::Crash(_) => Self::PageBars,
            Sample::Card(surface) => match &surface.facts {
                SurfaceFacts::Permission(_) => Self::Permissions,
                SurfaceFacts::AddressSave(_)
                | SurfaceFacts::PasswordSave(_)
                | SurfaceFacts::HttpAuth(_) => Self::Passwords,
                SurfaceFacts::FedCm(_) => Self::Passwords,
                SurfaceFacts::DeviceChooser(_) => Self::Choosers,
                SurfaceFacts::DownloadWarning(_) | SurfaceFacts::ExtensionInstall(_) => {
                    Self::Downloads
                }
                SurfaceFacts::Find(_)
                | SurfaceFacts::ContentChip(_)
                | SurfaceFacts::InfoBar(_)
                | SurfaceFacts::SadTab(_) => Self::PageBars,
            },
        }
    }

    /// How many previews the page shows.
    fn count(self, gallery: &Gallery) -> usize {
        match self {
            Self::Catalog(page) => page.count(),
            page => gallery
                .samples
                .iter()
                .filter(|(_, sample)| Self::of(sample) == page)
                .count(),
        }
    }
}

/// The gallery's own copy of what its samples show, changed by presses on
/// them and by nothing else.
#[derive(Clone, Debug, PartialEq)]
struct Gallery {
    samples: Vec<(&'static str, Sample)>,
    facts: PromptFacts,
    /// The last answer a sample gave, in words.
    said: Option<String>,
}

fn sample_button(key: u64, label: &str, prominent: bool) -> SurfaceButton {
    SurfaceButton {
        key,
        label: label.into(),
        prominent,
    }
}

/// The pop-up chip's bubble, open.
fn sample_bubble(allow_selected: bool) -> ChipBubble {
    ChipBubble {
        title: "Pop-ups blocked:".into(),
        message: None,
        entries: vec![
            ChipEntry {
                key: 1,
                title: "https://accounts.spotify.com/authorize".into(),
            },
            ChipEntry {
                key: 2,
                title: "https://ads.example.net/offer".into(),
            },
        ],
        choice: Some(ChipChoice {
            allow_label: "Always allow pop-ups and redirects from open.spotify.com".into(),
            block_label: "Continue blocking".into(),
            allow_selected,
            modifiable: true,
        }),
        manage: Some("Manage".into()),
        done: Some("Done".into()),
    }
}

/// Every sample, named as the gallery heads it.
fn samples() -> Vec<(&'static str, Sample)> {
    let mut next = SAMPLE_IDS;
    let mut card = |name: &'static str, facts: SurfaceFacts| {
        next += 1;
        (
            name,
            Sample::Card(Box::new(Surface {
                id: SurfaceId(next),
                pane: Pane::Leading,
                facts,
            })),
        )
    };
    let request = |kind| PermissionRequest {
        kind,
        chromium_name: String::new(),
    };
    let option = |key, label: &str, connected, paired, signal| ChooserOption {
        key,
        label: label.into(),
        connected,
        paired,
        signal,
    };
    let chooser = |title: &str, options, searching, adapter| DeviceChooser {
        title: title.into(),
        options,
        empty_text: "No compatible devices found.".into(),
        ok_label: "Pair".into(),
        cancel_label: "Cancel".into(),
        multiple: false,
        choosable: true,
        ok_without_choice: false,
        rescan: true,
        searching,
        adapter,
    };
    vec![
        card(
            "Password Save",
            SurfaceFacts::PasswordSave(PasswordSave {
                title: "Save password?".into(),
                origin: "x.com".into(),
                username: Some("sample.user".into()),
                federation: None,
                actions: vec![sample_button(1, "Save", true), sample_button(3, "Not now", false), sample_button(2, "Never", false)],
            }),
        ),
        card(
            "Camera & Mic Permission",
            SurfaceFacts::Permission(PermissionPrompt {
                origin: "meet.google.com".into(),
                embedding_origin: None,
                requests: vec![request(PermissionKind::Camera), request(PermissionKind::Microphone)],
                allow_once_available: true,
                quiet: false,
            }),
        ),
        card(
            "HTTP Auth",
            SurfaceFacts::HttpAuth(HttpAuth {
                origin: "https://staging.example.com".into(),
                proxy: false,
                not_private: true,
                saved: Some(SavedCredential { key: 1, username: "sample-user".into() }),
            }),
        ),
        card(
            "Bluetooth Chooser",
            SurfaceFacts::DeviceChooser(chooser(
                "configure.example.com wants to pair",
                vec![
                    option(1, "Desk Keyboard", true, true, Some(4)),
                    option(2, "Travel Mouse", false, true, Some(3)),
                    option(3, "Slim Keyboard", false, false, Some(2)),
                    option(4, "Kitchen Speaker", false, false, Some(1)),
                ],
                true,
                ChooserAdapter::Ready,
            )),
        ),
        card("Find in Page", SurfaceFacts::Find(Find { text: "tangent".into(), text_serial: 1, focus_serial: 0, result: Some(FindResult { matches: 12, active: 3 }), final_update: true })),
        card(
            "Quiet Permission",
            SurfaceFacts::Permission(PermissionPrompt {
                origin: "news.ycombinator.com".into(),
                embedding_origin: None,
                requests: vec![request(PermissionKind::Notifications)],
                allow_once_available: false,
                quiet: true,
            }),
        ),
        card(
            "Download Warning",
            SurfaceFacts::DownloadWarning(DownloadWarning {
                file_name: "installer-unsigned.dmg".into(),
                summary: "This file isn't commonly downloaded and may be dangerous.".into(),
                detail: Some("It could harm your Mac or read your personal information.".into()),
                actions: vec![sample_button(1, "Delete", true), sample_button(2, "Keep", false)],
            }),
        ),
        card(
            "Extension Install",
            SurfaceFacts::ExtensionInstall(ExtensionInstall {
                phase: crate::surfaces::InstallPhase::Prompt,
                name: "1Password – Password Manager".into(),
                title: "Add “1Password – Password Manager”?".into(),
                permissions: vec![
                    ExtensionPermission { message: "Read and change all your data on all websites".into(), details: Vec::new() },
                    ExtensionPermission { message: "Display notifications".into(), details: Vec::new() },
                    ExtensionPermission { message: "Communicate with cooperating native applications".into(), details: vec!["1Password 8 for Mac".into()] },
                ],
                accept_label: Some("Add extension".into()),
                abort_label: "Cancel".into(),
                icon_png: None,
            }),
        ),
        (
            "Extension Feedback",
            Sample::Feedback(FeedbackCard {
                alert: SAMPLE_IDS,
                extension_name: "uBlock Origin".into(),
                context: "Tangent 0.1.0\nExtension: uBlock Origin 1.62.0 (cjpalhdlnbpafiamejdnhcphjbkeiagm)\nAPI: windows.create\nArguments: [{\"type\":\"popup\",\"url\":\"chrome-extension://\"}]".into(),
                phase: AlertPhase::Form,
            }),
        ),
        ("Crash Report", Sample::Crash(CrashReports { unanswered: 1, ..CrashReports::default() })),
        ("Crash Report · Several, Failed", Sample::Crash(CrashReports { unanswered: 3, answer_failed: true, ..CrashReports::default() })),
        card("Content Chip", SurfaceFacts::ContentChip(ContentChip { tooltip: "Pop-ups blocked".into(), bubble: Some(sample_bubble(false)) })),
        card(
            "Password Update",
            SurfaceFacts::PasswordSave(PasswordSave {
                title: "Update password?".into(),
                origin: "github.com".into(),
                username: Some("sample-user".into()),
                federation: None,
                actions: vec![sample_button(1, "Update password", true), sample_button(2, "Not now", false)],
            }),
        ),
        card(
            "InfoBar",
            SurfaceFacts::InfoBar(InfoBar {
                title: Some("Translate this page?".into()),
                message: "This page is in Japanese. Tangent can show it in English.".into(),
                link: Some("Language settings".into()),
                ok_label: Some("Translate".into()),
                cancel_label: Some("Not now".into()),
                closeable: true,
            }),
        ),
        card(
            "Sad Tab",
            SurfaceFacts::SadTab(SadTab {
                title: "Aw, Snap!".into(),
                message: "Something went wrong while displaying this webpage.".into(),
                advice: vec!["Close other tabs or apps to free up memory".into(), "Restart Tangent if it keeps happening".into()],
                error_code: "Error code: RESULT_CODE_HUNG".into(),
                button_label: "Reload".into(),
                link: "Learn more".into(),
            }),
        ),
        card(
            "InfoBar · Update Notice",
            SurfaceFacts::InfoBar(InfoBar {
                title: None,
                message: "A new version of Tangent is ready. Relaunch to finish updating.".into(),
                link: Some("See what's new".into()),
                ok_label: Some("Relaunch".into()),
                cancel_label: None,
                closeable: true,
            }),
        ),
        card(
            "Chooser · Bluetooth Off",
            SurfaceFacts::DeviceChooser(chooser(
                "configure.example.com wants to pair",
                Vec::new(),
                false,
                ChooserAdapter::Off(AdapterNote { message: "Turn on Bluetooth to allow pairing.".into(), link: "Open Bluetooth settings".into() }),
            )),
        ),
        card(
            "HTTP Auth · Proxy",
            SurfaceFacts::HttpAuth(HttpAuth { origin: "http://proxy.example.test:3128".into(), proxy: true, not_private: true, saved: None }),
        ),
        card(
            "Password Save · Federated",
            SurfaceFacts::PasswordSave(PasswordSave {
                title: "Save sign-in?".into(),
                origin: "example.com".into(),
                username: Some("sample.user".into()),
                federation: Some("accounts.example.net".into()),
                actions: vec![sample_button(1, "Save", true), sample_button(2, "Never", false)],
            }),
        ),
        card("Sign In", SurfaceFacts::FedCm(crate::surfaces::SignIn::sample())),
        card(
            "Extension Install · Installing",
            SurfaceFacts::ExtensionInstall(ExtensionInstall {
                phase: crate::surfaces::InstallPhase::Installing,
                name: "Sample Reader".into(),
                title: "Adding “Sample Reader”".into(),
                permissions: Vec::new(),
                accept_label: None,
                abort_label: "Cancel".into(),
                icon_png: None,
            }),
        ),
        card(
            "Extension Install · Failed",
            SurfaceFacts::ExtensionInstall(ExtensionInstall {
                phase: crate::surfaces::InstallPhase::Failed,
                name: "Sample Reader".into(),
                title: "Couldn’t add “Sample Reader”".into(),
                permissions: Vec::new(),
                accept_label: None,
                abort_label: "Close".into(),
                icon_png: None,
            }),
        ),
    ]
}

/// A sample of every prompt card, the feedback card apart, and the
/// presentation the samples start in (the chooser with a device picked).
#[cfg(test)]
pub(crate) fn sample_gallery_cards() -> (Vec<Surface>, Vec<FeedbackCard>, PromptFacts) {
    let gallery = Gallery::new();
    let (mut cards, mut feedback) = (Vec::new(), Vec::new());
    for (_, sample) in gallery.samples {
        match sample {
            Sample::Card(surface) => cards.push(*surface),
            Sample::Feedback(card) => feedback.push(card),
            // Its facts are the window's (`PromptFacts::crash`), which the
            // gallery's stand-ins leave without one.
            Sample::Crash(_) => {}
        }
    }
    (cards, feedback, gallery.facts)
}

/// What a state's read falls back to: the samples as they start.
impl Default for Gallery {
    fn default() -> Self {
        Self::new()
    }
}

impl Gallery {
    fn new() -> Self {
        let samples = samples();
        let feedback = samples
            .iter()
            .filter_map(|(_, sample)| {
                if let Sample::Feedback(card) = sample {
                    Some(card.clone())
                } else {
                    None
                }
            })
            .collect();
        // The first chooser starts with its first device picked: the picked
        // row and the lit answer are both there to see.
        let selected = samples
            .iter()
            .find_map(|(_, sample)| match sample {
                Sample::Card(card) => match &card.facts {
                    SurfaceFacts::DeviceChooser(chooser) => chooser
                        .options
                        .first()
                        .map(|option| (card.id, vec![option.key])),
                    _ => None,
                },
                _ => None,
            })
            .into_iter()
            .collect();
        Gallery {
            samples,
            facts: PromptFacts {
                expanded: Vec::new(),
                selected,
                feedback,
                crash: None,
            },
            said: None,
        }
    }

    fn facts_of(&mut self, id: SurfaceId) -> Option<&mut SurfaceFacts> {
        self.samples
            .iter_mut()
            .find_map(|(_, sample)| match sample {
                Sample::Card(surface) if surface.id == id => Some(&mut surface.facts),
                _ => None,
            })
    }

    /// Take a sample's press: show what the card would have asked, and
    /// change the sample as the host's answer would.
    fn take(&mut self, request: RootRequest) {
        match request {
            RootRequest::ExpandSurface(id) => {
                if !self.facts.expanded.contains(&id) {
                    self.facts.expanded.push(id);
                }
                self.said = Some("Open".into());
            }
            RootRequest::ToggleSurfaceOption { id, key, multiple } => {
                // As `SurfacesUi::toggle_option`: a multi-choice toggles,
                // another replaces the choice.
                let at = self
                    .facts
                    .selected
                    .iter()
                    .position(|(card, _)| *card == id)
                    .unwrap_or_else(|| {
                        self.facts.selected.push((id, Vec::new()));
                        self.facts.selected.len() - 1
                    });
                let keys = &mut self.facts.selected[at].1;
                if let Some(held) = keys.iter().position(|k| *k == key) {
                    keys.remove(held);
                } else if multiple {
                    keys.push(key);
                } else {
                    *keys = vec![key];
                }
                if keys.is_empty() {
                    self.facts.selected.remove(at);
                }
                self.said = Some("Pick a device".into());
            }
            RootRequest::AnswerSurface {
                id,
                action,
                choices,
            } => {
                self.said = Some(if choices.is_empty() {
                    action_label(action).to_string()
                } else {
                    format!("{} {choices:?}", action_label(action))
                });
                match self.facts_of(id) {
                    Some(SurfaceFacts::ContentChip(chip)) => match action {
                        SurfaceAction::Open => chip.bubble = Some(sample_bubble(false)),
                        SurfaceAction::Close | SurfaceAction::Done => chip.bubble = None,
                        SurfaceAction::Allow | SurfaceAction::Deny => {
                            if let Some(choice) = chip
                                .bubble
                                .as_mut()
                                .and_then(|bubble| bubble.choice.as_mut())
                            {
                                choice.allow_selected = action == SurfaceAction::Allow;
                            }
                        }
                        _ => {}
                    },
                    Some(SurfaceFacts::DeviceChooser(chooser)) => {
                        chooser.searching = action == SurfaceAction::Rescan;
                        if action != SurfaceAction::Rescan {
                            self.facts.selected.retain(|(card, _)| *card != id);
                        }
                    }
                    // An answered quiet card goes back to its one line.
                    Some(SurfaceFacts::Permission(_)) => {
                        self.facts.expanded.retain(|card| *card != id)
                    }
                    _ => {}
                }
            }
            RootRequest::Find { id, action, query } => {
                self.said = Some(action_label(action).to_string());
                if let Some(SurfaceFacts::Find(find)) = self.facts_of(id) {
                    match (action, query) {
                        (SurfaceAction::Find, Some(query)) => {
                            find.result = (!query.is_empty()).then_some(FindResult {
                                matches: 12,
                                active: 1,
                            })
                        }
                        (SurfaceAction::FindNext | SurfaceAction::FindPrevious, _) => {
                            if let Some(result) =
                                find.result.as_mut().filter(|result| result.matches > 0)
                            {
                                let step = if action == SurfaceAction::FindNext {
                                    1
                                } else {
                                    result.matches - 1
                                };
                                result.active = (result.active + step - 1) % result.matches + 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            RootRequest::AnswerCrash(answer) => self.said = Some(answer.label(1).into()),
            RootRequest::SignIn { .. } => {
                self.said = Some(action_label(SurfaceAction::SignIn).into())
            }
            RootRequest::AnswerFeedback { alert, answer, .. } => {
                self.said = Some(answer.label().to_string());
                let phase = match answer {
                    FeedbackAnswer::Save => AlertPhase::Saved(PathBuf::from(
                        "~/Library/Application Support/Tangent/Extension Reports/ublock-origin.json",
                    )),
                    FeedbackAnswer::Cancel | FeedbackAnswer::Done => AlertPhase::Form,
                };
                for (_, sample) in &mut self.samples {
                    if let Sample::Feedback(card) = sample
                        && card.alert == alert
                    {
                        card.phase = phase.clone();
                    }
                }
            }
            _ => {}
        }
    }
}

/// How tall a sample stands, near enough to share the samples out among
/// the gallery's columns evenly.
fn sample_height(sample: &Sample, facts: &PromptFacts) -> f32 {
    let tall = match sample {
        Sample::Feedback(card) => {
            if card.asking() {
                500.0
            } else {
                130.0
            }
        }
        Sample::Crash(reports) => 160.0 + if reports.answer_failed { 30.0 } else { 0.0 },
        Sample::Card(surface) => match &surface.facts {
            SurfaceFacts::Permission(prompt) if prompt.quiet && !facts.expanded(surface.id) => 36.0,
            SurfaceFacts::Permission(prompt) => 150.0 + 34.0 * prompt.requests.len() as f32,
            SurfaceFacts::ExtensionInstall(prompt)
                if prompt.phase != crate::surfaces::InstallPhase::Prompt =>
            {
                110.0
            }
            SurfaceFacts::ExtensionInstall(prompt) => {
                150.0 + 40.0 * prompt.permissions.len() as f32
            }
            SurfaceFacts::FedCm(facts) => 90.0 + 52.0 * facts.accounts.len() as f32,
            SurfaceFacts::DeviceChooser(chooser) => {
                170.0 + 34.0 * chooser.options.len().min(6) as f32
            }
            SurfaceFacts::HttpAuth(auth) => {
                180.0
                    + if auth.saved.is_some() { 48.0 } else { 0.0 }
                    + if auth.not_private { 40.0 } else { 0.0 }
            }
            SurfaceFacts::DownloadWarning(_) => 170.0,
            SurfaceFacts::InfoBar(infobar) => {
                if infobar.title.is_some() {
                    150.0
                } else {
                    130.0
                }
            }
            SurfaceFacts::Find(_) => 40.0,
            SurfaceFacts::AddressSave(_) => 300.0,
            SurfaceFacts::PasswordSave(prompt) => {
                170.0 + if prompt.actions.len() > 2 { 26.0 } else { 0.0 }
            }
            SurfaceFacts::SadTab(sad) => 190.0 + 18.0 * sad.advice.len() as f32,
            SurfaceFacts::ContentChip(chip) => chip
                .bubble
                .as_ref()
                .map_or(36.0, |bubble| 190.0 + 36.0 * bubble.entries.len() as f32),
        },
    };
    // Its heading and the room under it.
    tall + 26.0 + GALLERY_GAP
}

/// The light along the gallery's own top edge, as a settings page has it.
fn page_rim(dark: bool) -> Gradient {
    let (light, strength) = if dark { (0.30, 0.81) } else { (0.95, 0.59) };
    Gradient::vertical()
        .stop(0.0, Paint::white(light * strength))
        .stop(0.04, Paint::white(0.15 * light * strength))
        .stop(0.4, Paint::Clear)
        .stop(1.0, Paint::Clear)
}

/// A sample of every prompt card at once, in `rect` of the window (a page's
/// island, with no toolbar over it): clear over the space's own plate, as
/// a settings page is, and live in the window's theme. The samples press,
/// type, pick and open as the real cards do, into the gallery's own state:
/// nothing reaches `host`.
#[cfg(test)]
pub(crate) fn preview_gallery(cx: &mut Cx, host: &Rc<Host>, rect: [f32; 4]) -> El {
    let facts = super::secant_catalog::CatalogFacts::capture(&crate::theme::Theme::default_dark());
    preview_gallery_in_pane(cx, host, rect, false, &facts)
}

/// [`preview_gallery`] in a pane: under a split's bar (`has_top_bar`) the
/// bar has the pane's top edge and moves the window, and the gallery keeps
/// only its lower corners and no drag strip of its own.
///
/// A rail of pages runs down its leading edge, as Settings' does: the
/// prompt cards by kind, then the catalog's pages
/// ([`super::secant_catalog`]: the account sheet's states, Autofill and
/// the window notices), whose presses go no further than this page
/// either. Only the page shown is built. The window's own `_host` is
/// never handed to any of them.
pub(crate) fn preview_gallery_in_pane(
    cx: &mut Cx,
    _host: &Rc<Host>,
    rect: [f32; 4],
    has_top_bar: bool,
    catalog: &super::secant_catalog::CatalogFacts,
) -> El {
    cx.scope("surfaces-gallery", |cx| {
        let craft = Craft::of(cx.theme());
        let state = cx.state("samples", Gallery::new);
        let sandbox = cx
            .state("sandbox", super::secant_catalog::Sandbox::default)
            .get(cx)
            .0;
        // What a sandboxed element last asked, kept until a sample or a
        // sheet answers after it.
        let sandbox_said = cx
            .state("sandbox-said", || {
                Rc::new(std::cell::RefCell::new(None::<String>))
            })
            .get(cx);
        if let Some(words) = sandbox
            .take_requests()
            .iter()
            .filter_map(super::secant_catalog::describe)
            .next_back()
        {
            *sandbox_said.borrow_mut() = Some(words);
        }
        let gallery = state.get(cx);
        let wire = Wire::Gallery(state);
        let [x, y, width, height] = rect;
        let page_state = cx.state("page", GalleryPage::default);
        let active = page_state.get(cx);

        // The page's plan, as Settings plans its own: a rail of pages (icons
        // alone on a narrow page), and the room beside it for the previews.
        let compact = width < super::secant_settings::RAIL_FULL_FROM;
        let rail_width = if compact {
            super::secant_settings::RAIL_COMPACT
        } else {
            super::secant_settings::RAIL_WIDTH
        };
        let detail = width - rail_width;
        let gutter = (detail * 0.045).clamp(20.0, 44.0).round();
        let room = (detail - 2.0 * gutter).max(200.0);
        let cell = |name: &str, element: El| {
            column()
                .gap(9.0)
                .child(
                    text(name.to_string())
                        .font_size(11.5)
                        .weight(600.0)
                        .letter_spacing(0.2)
                        .ink(Ink::Quiet)
                        .padding_sides([2.0, 0.0, 0.0, 0.0]),
                )
                .child(element)
        };
        // Cells go to the shortest of as many columns of `cell_width` as the
        // room holds.
        let masonry = |key: &str, cell_width: f32, most: usize, cells: Vec<(f32, El)>| {
            let across = (((room + GALLERY_GAP) / (cell_width + GALLERY_GAP)).floor() as usize)
                .clamp(1, most);
            let cell_width = cell_width.min(room);
            let measure = across as f32 * cell_width + (across - 1) as f32 * GALLERY_GAP;
            let mut columns: Vec<(f32, Vec<El>)> = (0..across).map(|_| (0.0, Vec::new())).collect();
            for (tall, element) in cells {
                let shortest = columns
                    .iter()
                    .enumerate()
                    .min_by(|a, b| a.1.0.total_cmp(&b.1.0))
                    .map_or(0, |(index, _)| index);
                columns[shortest].0 += tall;
                columns[shortest].1.push(element);
            }
            let grid =
                row()
                    .key(key.to_string())
                    .width(measure)
                    .gap(GALLERY_GAP)
                    .align(Align::Start)
                    .children(columns.into_iter().map(|(_, cells)| {
                        column().width(cell_width).gap(GALLERY_GAP).children(cells)
                    }));
            (grid, measure)
        };

        let (grid, measure) = match active {
            GalleryPage::Catalog(page) => {
                let say: super::secant_catalog::Say = {
                    let sandbox_said = sandbox_said.clone();
                    Rc::new(move |act: &mut Act, words: String| {
                        *sandbox_said.borrow_mut() = None;
                        state.update(act, |gallery| gallery.said = Some(words));
                    })
                };
                let section =
                    super::secant_catalog::section(cx, page, catalog, &sandbox, &say, room);
                let cells = section
                    .cells
                    .into_iter()
                    .map(|c| (c.height, cell(&c.name, c.element)))
                    .collect();
                masonry(section.key, section.width, 3, cells)
            }
            page => {
                let cells = gallery
                    .samples
                    .iter()
                    .filter(|(_, sample)| GalleryPage::of(sample) == page)
                    .map(|(name, sample)| {
                        let card = match sample {
                            Sample::Card(surface) => {
                                card_element(cx, &wire, surface, &gallery.facts)
                            }
                            Sample::Feedback(card) => feedback_card(cx, &wire, card),
                            Sample::Crash(reports) => crash_card(cx, &wire, reports),
                        };
                        (
                            sample_height(sample, &gallery.facts),
                            cell(name, card).fill_width(),
                        )
                    })
                    .collect();
                masonry("surfaces-gallery-measure", GALLERY_CARD, 4, cells)
            }
        };

        // What the last press would have asked of the host, said in a pill:
        // a sample answers nothing, and this is where that shows.
        let said = sandbox_said
            .borrow()
            .clone()
            .or_else(|| gallery.said.clone());
        let said = said.as_ref().map(|said| {
            recessed(
                row()
                    .key("surfaces-gallery-said")
                    .height(24.0)
                    .padding_xy(10.0, 0.0)
                    .gap(6.0)
                    .radius(12.0)
                    .align(Align::Center),
                &craft,
            )
            .child(text("Last answer").font_size(11.0).ink(Ink::Faint))
            .child(
                text(said.clone())
                    .font_size(11.0)
                    .weight(550.0)
                    .ink(Ink::Primary),
            )
        });
        let scroll_key = format!("{GALLERY_SCROLL}-{}", active.slug());
        let under_header = cx.scroll_edges(&scroll_key).unwrap_or_default().before;
        let roomy = measure > GALLERY_CARD;
        let header = row()
            .key("surfaces-gallery-header")
            .fill_width()
            .justify(Justify::Center)
            .padding_sides([
                gutter,
                if roomy { 26.0 } else { 20.0 },
                gutter,
                if roomy { 18.0 } else { 12.0 },
            ])
            .hairline_sides(
                [false, false, true, false],
                if under_header {
                    craft.rule()
                } else {
                    Paint::Clear
                },
            )
            .animate_look(motion::SNAPPY)
            .child(
                row()
                    .width(measure)
                    .gap(16.0)
                    .align(Align::End)
                    .child(
                        column()
                            .grow()
                            .min_width(0.0)
                            .gap(5.0)
                            .child(
                                text(active.title())
                                    .font_size(if roomy { 27.0 } else { 22.0 })
                                    .weight(660.0)
                                    .letter_spacing(-0.4)
                                    .ink(Ink::Primary),
                            )
                            .child(
                                text(active.note())
                                    .font_size(13.0)
                                    .line_height(1.35)
                                    .ink(Ink::Faint)
                                    .wrap(),
                            ),
                    )
                    .children(said),
            );
        // With no toolbar over it, the header's bare room moves the window too.
        let header = if has_top_bar {
            header
        } else {
            header.window_drag()
        };
        let scroll = column()
            .key(scroll_key)
            .fill_width()
            .grow()
            .align(Align::Center)
            .padding_sides([gutter, 6.0, gutter, 48.0])
            .scroll()
            .child(grid);
        let detail = column()
            .grow()
            .min_width(0.0)
            .fill_height()
            .child(header)
            .child(scroll);
        let rail = gallery_rail(
            cx,
            &craft,
            compact,
            rail_width,
            has_top_bar,
            active,
            page_state,
            &gallery,
        );

        let radius = super::secant_settings::PANEL_RADIUS;
        let radii = if has_top_bar {
            [0.0, 0.0, radius, radius]
        } else {
            [radius; 4]
        };
        // The light along the page's own top edge; under a split's bar the
        // bar has that edge, and the page only its sides and foot.
        let rim = el()
            .inset(0.0)
            .radii(radii)
            .squircle()
            .border_place(BorderPlace::Inside)
            .decorative()
            .pass_through();
        let rim = if has_top_bar {
            rim.hairline_sides(
                [false, true, true, true],
                if craft.dark {
                    Paint::white(0.05)
                } else {
                    Paint::white(0.45)
                },
            )
        } else {
            rim.hairline(page_rim(craft.dark))
        };
        // Alone in its tab there is no toolbar to hold: a quiet strip along
        // the top edge moves the window, over margin that has nothing to
        // press.
        let drag = (!has_top_bar).then(|| {
            el().key(GALLERY_DRAG)
                .left(0.0)
                .top(0.0)
                .right(0.0)
                .height(GALLERY_DRAG_STRIP)
                .window_drag()
        });
        let page = column()
            .key(GALLERY_PANEL)
            .left(x)
            .top(y)
            .size(width, height)
            .radii(radii)
            .squircle()
            .clip()
            // Clear: the underlay's plate and the space's gradient are the
            // page's ground.
            .fill(Paint::Clear)
            .role(Role::Group)
            .label(GALLERY_LABEL)
            .child(row().grow().fill_width().child(rail).child(detail))
            .children(drag)
            .child(rim);
        // The stack paints and handles nothing: a press beside the page
        // falls to what is under it.
        stack().fill_width().fill_height().child(page)
    })
}

/// The gallery's rail of pages, as Settings' rail of sections: the page's
/// name at its head (moving the window when no toolbar is over it), then
/// each group under its heading, each page with how many previews it has.
#[allow(clippy::too_many_arguments)]
fn gallery_rail(
    cx: &Cx,
    craft: &Craft,
    compact: bool,
    width: f32,
    has_top_bar: bool,
    active: GalleryPage,
    page: State<GalleryPage>,
    gallery: &Gallery,
) -> El {
    let c = *craft;
    let item = |which: GalleryPage| {
        let on = which == active;
        let plate = on.then(|| {
            raised(el().key("plate").inset(0.0).radius(8.0).squircle(), craft).decorative()
        });
        let ink = if on { Ink::Primary } else { Ink::Quiet };
        let face = if compact {
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(which.icon(ink))
        } else {
            row()
                .inset(0.0)
                .padding_xy(10.0, 0.0)
                .gap(10.0)
                .align(Align::Center)
                .child(which.icon(ink))
                .child(
                    text(which.title())
                        .font_size(13.0)
                        .weight(500.0)
                        .ink(ink)
                        .grow()
                        .min_width(0.0)
                        .truncate(),
                )
                .child(
                    text(which.count(gallery).to_string())
                        .font_size(11.5)
                        .weight(500.0)
                        .ink(Ink::Faint)
                        .decorative(),
                )
        };
        let mut item = stack()
            .key(format!("surfaces-nav-{}", which.slug()))
            .fill_width()
            .height(32.0)
            .radius(8.0)
            .squircle()
            .cursor(Cursor::Pointer)
            .role(Role::Tab)
            .label(which.title())
            .press_scale(0.98)
            .pressed(move |s| s.fill(c.wash.press))
            .animate_look(motion::SNAPPY)
            .selected(on)
            .on_press(move |act| page.set(act, which));
        if !on {
            item = item.hover(move |s| s.fill(c.wash.rest));
        }
        if compact {
            // An icon alone is named under the pointer.
            let theme = cx.theme().clone();
            item = item
                .tooltip(move || secant_kit::tooltip(&theme, which.title()).layer(Place::TOOLTIP));
        }
        item.children(plate).child(face)
    };

    let mut nav = column()
        .fill_width()
        .role(Role::TabList)
        .label("Surface groups");
    for (index, (heading, pages)) in GalleryPage::GROUPS.into_iter().enumerate() {
        if compact {
            // No room for a heading: a rule parts the groups instead.
            if index > 0 {
                nav = nav.child(
                    row()
                        .fill_width()
                        .padding_xy(8.0, 9.0)
                        .child(
                            el().grow()
                                .height(1.0)
                                .hairline_sides([true, false, false, false], c.rule()),
                        )
                        .decorative(),
                );
            }
        } else {
            nav = nav.child(
                row()
                    .padding_sides([10.0, if index == 0 { 2.0 } else { 18.0 }, 0.0, 7.0])
                    .child(
                        text(heading)
                            .font_size(11.0)
                            .weight(600.0)
                            .letter_spacing(0.3)
                            .ink(Ink::Faint),
                    ),
            );
        }
        nav = nav.child(
            column()
                .fill_width()
                .gap(2.0)
                .children(pages.iter().map(|&which| item(which))),
        );
    }

    let head = row()
        .key("surfaces-rail-head")
        .fill_width()
        .height(super::secant_settings::RAIL_HEAD)
        .gap(9.0)
        .align(Align::Center);
    let mark = icon(&glyph(Glyph::Grid))
        .size(18.0, 18.0)
        .ink(Ink::Primary)
        .decorative();
    let head = if compact {
        head.justify(Justify::Center).child(mark)
    } else {
        head.padding_xy(8.0, 0.0).child(mark).child(
            text("Surfaces")
                .font_size(15.0)
                .weight(650.0)
                .letter_spacing(-0.2)
                .ink(Ink::Primary),
        )
    };
    let head = if has_top_bar {
        head
    } else {
        head.window_drag()
    };

    // A shade of the plate, not a colour of its own, as Settings' rail.
    column()
        .key("surfaces-rail")
        .width(width)
        .fill_height()
        .padding_sides(if compact {
            [8.0, super::secant_settings::RAIL_TOP, 8.0, 0.0]
        } else {
            [12.0, super::secant_settings::RAIL_TOP, 12.0, 0.0]
        })
        .gap(if compact { 8.0 } else { 10.0 })
        .fill(super::secant_settings::rail_tint(c.dark))
        .hairline_sides([false, true, false, false], c.rule())
        .child(head)
        // A short window scrolls the rail rather than cutting it off.
        .child(
            column()
                .key("surfaces-rail-scroll")
                .fill_width()
                .grow()
                .scroll()
                .padding_sides([0.0, 0.0, 0.0, 12.0])
                .child(nav),
        )
}

#[cfg(test)]
mod tests {
    use secant_kit::chrome::{PALETTES, frame_gradient, page_plate};

    use super::super::secant_about::tests::{host, snapshot, themes};
    use super::*;

    const WINDOW: (f32, f32) = (1440.0, 900.0);
    const SIDEBAR: f32 = 220.0;

    /// The page island of `window` beside the sidebar.
    fn island(window: (f32, f32)) -> [f32; 4] {
        let (left, top, right, bottom) =
            crate::state::island_edges(window.0, window.1, SIDEBAR, 0.0);
        [left, top, right - left, bottom - top]
    }

    /// The gallery in a window of `window`, over what the window is there:
    /// a desktop, the space's translucent frame and the page's glass plate.
    fn gallery_in(spec: ThemeSpec, window: (f32, f32)) -> (Ui, Rc<Host>) {
        let host = host();
        let view_host = host.clone();
        let dark = spec.appearance == Appearance::Dark;
        let mut ui = Ui::new(spec, move |cx| {
            let tone = |l: f32, h: f32| {
                Paint::Raw(Oklch::new(if dark { l * 0.42 } else { l }, 0.07, h), 1.0)
            };
            let desktop = el()
                .inset(0.0)
                .fill(
                    Gradient::linear(130.0)
                        .stop(0.0, tone(0.80, 245.0))
                        .stop(0.55, tone(0.86, 60.0))
                        .stop(1.0, tone(0.74, 195.0)),
                )
                .pass_through();
            let frame = el()
                .inset(0.0)
                .fill(frame_gradient(&*cx, if dark { 0.82 } else { 0.72 }))
                .pass_through();
            let [x, y, width, height] = island(window);
            let plate = el()
                .left(x)
                .top(y)
                .size(width, height)
                .radius(super::super::secant_settings::PANEL_RADIUS)
                .squircle()
                .fill(page_plate(&*cx))
                .pass_through();
            stack()
                .fill_width()
                .fill_height()
                .child(desktop)
                .child(frame)
                .child(plate)
                .child(preview_gallery(cx, &view_host, island(window)))
        });
        ui.frame_at(window.0, window.1, 10.0);
        (ui, host)
    }

    fn press(ui: &mut Ui, window: (f32, f32), label: &str) {
        let (x, y) = ui
            .find_label(label)
            .unwrap_or_else(|| panic!("no element labelled {label:?}"));
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.settle(window.0, window.1, 1.0 / 60.0, 30);
    }

    /// Whether the tree holds an element labelled `label`, in view or not.
    fn labelled(ui: &Ui, label: &str) -> bool {
        ui.tree_json().to_string().contains(&format!("\"{label}\""))
    }

    #[test]
    fn every_sign_draws() {
        for which in SIGNS {
            let _ = sign(which, 15.0, Ink::Primary);
        }
    }

    #[test]
    fn the_samples_cover_every_kind() {
        let (cards, feedback, facts) = sample_gallery_cards();
        let has = |want: fn(&SurfaceFacts) -> bool| cards.iter().any(|card| want(&card.facts));
        assert!(has(
            |f| matches!(f, SurfaceFacts::Permission(p) if !p.quiet)
        ));
        assert!(has(|f| matches!(f, SurfaceFacts::Permission(p) if p.quiet)));
        assert!(has(|f| matches!(f, SurfaceFacts::ExtensionInstall(_))));
        assert!(has(
            |f| matches!(f, SurfaceFacts::DeviceChooser(c) if c.adapter == ChooserAdapter::Ready)
        ));
        assert!(has(
            |f| matches!(f, SurfaceFacts::DeviceChooser(c) if c.adapter != ChooserAdapter::Ready)
        ));
        assert!(has(|f| matches!(f, SurfaceFacts::HttpAuth(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::DownloadWarning(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::InfoBar(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::Find(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::PasswordSave(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::SadTab(_))));
        assert!(has(|f| matches!(f, SurfaceFacts::ContentChip(_))));
        assert_eq!(feedback.len(), 1);
        assert_eq!(facts.feedback, feedback);
        assert!(
            samples()
                .iter()
                .any(|(_, sample)| matches!(sample, Sample::Crash(reports) if reports.asks()))
        );
        let mut ids: Vec<u64> = cards.iter().map(|card| card.id.0).collect();
        ids.dedup();
        assert_eq!(ids.len(), cards.len(), "each sample has its own id");
        assert!(
            ids.iter().all(|id| *id > SAMPLE_IDS),
            "far from the host's ids"
        );
    }

    /// Open a page from the rail.
    fn open(ui: &mut Ui, window: (f32, f32), page: GalleryPage) {
        press(ui, window, page.title());
    }

    #[test]
    fn the_gallery_builds_clean_in_every_theme() {
        for (name, spec) in themes() {
            let (ui, _) = gallery_in(spec, WINDOW);
            assert!(
                ui.diagnostics().is_empty(),
                "{name}: {:?}",
                ui.diagnostics()
            );
            assert_eq!(
                ui.rect_of_key(GALLERY_PANEL),
                Some(island(WINDOW)),
                "{name}: the gallery is the island"
            );
            assert!(
                ui.rect_of_key("surfaces-rail").is_some(),
                "{name}: the rail"
            );
            assert!(
                labelled(&ui, "meet.google.com wants to"),
                "{name}: the first page is the permissions"
            );
        }
    }

    /// Every page opens from the rail, clean, with its own previews only.
    #[test]
    fn every_page_opens_from_the_rail() {
        let window = (1440.0, 1800.0);
        for appearance in [Appearance::Dark, Appearance::Light] {
            let (mut ui, _) = gallery_in(PALETTES[0].spec(appearance), window);
            for page in GalleryPage::all() {
                open(&mut ui, window, page);
                assert!(
                    ui.diagnostics().is_empty(),
                    "{}: {:?}",
                    page.title(),
                    ui.diagnostics()
                );
                assert!(
                    ui.rect_of_key(&format!("{GALLERY_SCROLL}-{}", page.slug()))
                        .is_some(),
                    "{} is shown",
                    page.title()
                );
                let tree = ui.tree_json().to_string();
                for (heading, sample) in samples() {
                    assert_eq!(
                        tree.contains(&format!("\"{heading}\"")),
                        GalleryPage::of(&sample) == page,
                        "{}: sample {heading:?}",
                        page.title()
                    );
                }
            }
        }
    }

    /// Every sample has a page, and the pages' counts add up.
    #[test]
    fn every_sample_has_a_page() {
        let gallery = Gallery::new();
        let prompts: usize = GalleryPage::all()
            .filter(|page| !matches!(page, GalleryPage::Catalog(_)))
            .map(|page| page.count(&gallery))
            .sum();
        assert_eq!(prompts, gallery.samples.len());
        assert!(
            GalleryPage::all().all(|page| page.count(&gallery) > 0),
            "no empty page"
        );
        let slugs: std::collections::HashSet<_> =
            GalleryPage::all().map(GalleryPage::slug).collect();
        assert_eq!(
            slugs.len(),
            GalleryPage::all().count(),
            "each page has its own key"
        );
    }

    #[test]
    fn the_gallery_fits_its_columns_to_the_page() {
        let measure = |window: (f32, f32)| {
            let (mut ui, _) = gallery_in(PALETTES[0].spec(Appearance::Dark), window);
            open(&mut ui, window, GalleryPage::Passwords);
            ui.rect_of_key("surfaces-gallery-measure")
                .expect("the grid")[2]
        };
        assert_eq!(
            measure((2200.0, 900.0)),
            4.0 * GALLERY_CARD + 3.0 * GALLERY_GAP
        );
        assert_eq!(measure(WINDOW), 2.0 * GALLERY_CARD + GALLERY_GAP);
        assert_eq!(measure((900.0, 800.0)), GALLERY_CARD);
    }

    /// A narrow page keeps a rail of icons alone, named under the pointer.
    #[test]
    fn a_narrow_page_keeps_an_icon_rail() {
        let narrow = (700.0, 900.0);
        let (ui, _) = gallery_in(PALETTES[0].spec(Appearance::Dark), narrow);
        assert_eq!(
            ui.rect_of_key("surfaces-rail").expect("the rail")[2],
            super::super::secant_settings::RAIL_COMPACT
        );
        assert!(
            labelled(&ui, GalleryPage::Catalog(CatalogPage::Deletions).title()),
            "an icon is still named"
        );
    }

    /// A sample acts as its card does, on the gallery alone: the root is
    /// asked for nothing.
    #[test]
    fn a_samples_presses_stay_in_the_gallery() {
        let window = (1440.0, 1800.0);
        let (mut ui, host) = gallery_in(PALETTES[0].spec(Appearance::Dark), window);
        let quiet = "news.ycombinator.com asked to show notifications";
        assert!(!labelled(&ui, "news.ycombinator.com wants to"));
        press(&mut ui, window, quiet);
        assert!(
            labelled(&ui, "news.ycombinator.com wants to"),
            "the quiet card opens"
        );
        open(&mut ui, window, GalleryPage::PageBars);
        press(&mut ui, window, "Continue blocking");
        press(
            &mut ui,
            window,
            "Always allow pop-ups and redirects from open.spotify.com",
        );
        press(&mut ui, window, "Done");
        assert!(
            !labelled(&ui, "Continue blocking"),
            "Done closes the bubble"
        );
        open(&mut ui, window, GalleryPage::Choosers);
        press(&mut ui, window, "Travel Mouse");
        open(&mut ui, window, GalleryPage::Passwords);
        press(&mut ui, window, "Never");
        // The catalog's sheets answer here too, and a page change keeps
        // what the samples were left showing.
        open(
            &mut ui,
            window,
            GalleryPage::Catalog(CatalogPage::Deletions),
        );
        press(&mut ui, window, "Delete on all devices");
        open(&mut ui, window, GalleryPage::PageBars);
        assert!(!labelled(&ui, "Continue blocking"), "the chip stays shut");
        assert!(
            ui.rect_of_key("surfaces-gallery-said").is_some(),
            "the gallery says what was answered"
        );
        assert!(host.take_requests().is_empty(), "nothing reaches the root");
    }

    /// The same card over a page asks the root.
    #[test]
    fn install_only_commits_on_release_inside_the_button() {
        let host = host();
        let view_host = host.clone();
        let (cards, _, facts) = sample_gallery_cards();
        let card = cards
            .into_iter()
            .find(|card| matches!(card.facts, SurfaceFacts::ExtensionInstall(_)))
            .unwrap();
        let id = card.id;
        let model = PromptsModel {
            columns: vec![((20.0, 20.0, GALLERY_CARD), vec![card])],
            facts,
            leading_first: true,
        };
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &view_host)
        });
        ui.frame_at(400.0, 600.0, 10.0);
        let (x, y) = ui.find_label("Add extension").unwrap();
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        assert!(host.take_requests().is_empty());
        ui.input(Input::PointerMove { x: 1.0, y: 1.0 });
        ui.input(Input::PointerUp { x: 1.0, y: 1.0 });
        assert!(host.take_requests().is_empty());
        press(&mut ui, (400.0, 600.0), "Add extension");
        assert_eq!(
            host.take_requests(),
            [RootRequest::AnswerSurface {
                id,
                action: SurfaceAction::Allow,
                choices: Vec::new()
            }]
        );
    }

    #[test]
    fn download_warning_only_commits_on_release_inside_the_button() {
        let host = host();
        let view_host = host.clone();
        let (cards, _, facts) = sample_gallery_cards();
        let card = cards
            .into_iter()
            .find(|card| matches!(card.facts, SurfaceFacts::DownloadWarning(_)))
            .unwrap();
        let id = card.id;
        let model = PromptsModel {
            columns: vec![((20.0, 20.0, GALLERY_CARD), vec![card])],
            facts,
            leading_first: true,
        };
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &view_host)
        });
        ui.frame_at(400.0, 600.0, 10.0);
        let (x, y) = ui.find_label("Keep").unwrap();
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        assert!(host.take_requests().is_empty());
        ui.input(Input::PointerMove { x: 1.0, y: 1.0 });
        ui.input(Input::PointerUp { x: 1.0, y: 1.0 });
        assert!(host.take_requests().is_empty());
        press(&mut ui, (400.0, 600.0), "Keep");
        assert_eq!(
            host.take_requests(),
            [RootRequest::AnswerSurface {
                id,
                action: SurfaceAction::Choose,
                choices: vec![2]
            }]
        );
    }

    #[test]
    fn a_card_over_a_page_asks_the_root() {
        let host = host();
        let view_host = host.clone();
        let (cards, _, facts) = sample_gallery_cards();
        let model = PromptsModel {
            columns: vec![(
                (20.0, 20.0, GALLERY_CARD),
                cards.into_iter().take(1).collect(),
            )],
            facts,
            leading_first: true,
        };
        let id = model.columns[0].1[0].id;
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &view_host)
        });
        ui.frame_at(400.0, 400.0, 10.0);
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        press(&mut ui, (400.0, 400.0), "Never");
        press(&mut ui, (400.0, 400.0), "Dismiss");
        assert_eq!(
            host.take_requests(),
            [
                RootRequest::AnswerSurface {
                    id,
                    action: SurfaceAction::Choose,
                    choices: vec![2]
                },
                RootRequest::AnswerSurface {
                    id,
                    action: SurfaceAction::Dismiss,
                    choices: Vec::new()
                },
            ]
        );
    }

    const CRASH_PAGE: f32 = 320.0;

    /// The crash card as a window draws it, over a page of `width`.
    fn crash_card_in(spec: ThemeSpec, reports: CrashReports, width: f32) -> (Ui, Rc<Host>) {
        let host = host();
        let view_host = host.clone();
        let facts = PromptFacts {
            crash: Some(reports),
            ..PromptFacts::default()
        };
        let column = GALLERY_CARD.min(width - 24.0);
        let model = PromptsModel {
            columns: vec![((12.0, 12.0, column), Vec::new())],
            facts,
            leading_first: true,
        };
        assert_eq!(model.keys(), [CRASH_KEY], "the card claims its own rect");
        let mut ui = Ui::new(spec, move |cx| {
            let page = el().inset(0.0).fill(page_plate(&*cx)).pass_through();
            stack()
                .fill_width()
                .fill_height()
                .child(page)
                .child(element(cx, &model, &view_host))
        });
        ui.frame_at(width, CRASH_PAGE, 10.0);
        ui.settle(width, CRASH_PAGE, 1.0 / 60.0, 30);
        (ui, host)
    }

    const ONE_CRASH: CrashReports = CrashReports {
        always_send: false,
        unanswered: 1,
        answer_failed: false,
        setting_failed: false,
    };

    #[test]
    fn each_button_of_the_crash_card_asks_for_its_own_answer() {
        for (crashes, send) in [(1, "Send Report"), (4, "Send Reports")] {
            let window = (400.0, CRASH_PAGE);
            let (mut ui, host) = crash_card_in(
                PALETTES[0].spec(Appearance::Dark),
                CrashReports {
                    unanswered: crashes,
                    ..ONE_CRASH
                },
                window.0,
            );
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
            for (label, answer) in [
                (send, CrashAnswer::Send),
                ("Not Now", CrashAnswer::NotNow),
                ("Always Send", CrashAnswer::Always),
            ] {
                press(&mut ui, window, label);
                assert_eq!(
                    host.take_requests(),
                    [RootRequest::AnswerCrash(answer)],
                    "{label}"
                );
            }
        }
    }

    /// Tab goes through the buttons in the order they are read; Return and
    /// Space press the one it is on, and Escape there is Not Now.
    #[test]
    fn the_crash_card_answers_to_the_keyboard() {
        let (mut ui, host) = crash_card_in(PALETTES[0].spec(Appearance::Dark), ONE_CRASH, 400.0);
        let key = |ui: &mut Ui, key: Key| {
            ui.input(Input::KeyDown {
                key,
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            ui.input(Input::KeyUp {
                key,
                modifiers: Modifiers::NONE,
            });
            ui.settle(400.0, CRASH_PAGE, 1.0 / 60.0, 30);
        };
        for (press, answer) in [
            (Key::Enter, CrashAnswer::NotNow),
            (Key::Char(' '), CrashAnswer::Send),
            (Key::Enter, CrashAnswer::Always),
        ] {
            key(&mut ui, Key::Tab);
            assert!(host.take_requests().is_empty(), "moving asks nothing");
            key(&mut ui, press);
            assert_eq!(host.take_requests(), [RootRequest::AnswerCrash(answer)]);
        }
        key(&mut ui, Key::Escape);
        assert_eq!(
            host.take_requests(),
            [RootRequest::AnswerCrash(CrashAnswer::NotNow)]
        );
    }

    #[test]
    fn the_crash_card_fits_a_narrow_page_and_says_when_an_answer_failed() {
        for reports in [
            ONE_CRASH,
            CrashReports {
                unanswered: 12,
                answer_failed: true,
                ..ONE_CRASH
            },
        ] {
            for (_, spec) in themes() {
                for width in [220.0, 400.0] {
                    let (ui, _) = crash_card_in(spec, reports, width);
                    assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
                    let [x, _, wide, tall] = ui.rect_of_key(CRASH_KEY).expect("the crash card");
                    assert!(
                        x + wide <= width && tall < CRASH_PAGE - 24.0,
                        "{wide} by {tall} at {width}"
                    );
                    assert_eq!(
                        labelled(&ui, "Tangent couldn’t do that. Try again."),
                        reports.answer_failed
                    );
                }
            }
        }
    }

    /// The crash card alone, light and dark, to PNG.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn crash_card_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            for (state, reports, width) in [
                ("one", ONE_CRASH, 400.0),
                (
                    "several-failed",
                    CrashReports {
                        unanswered: 3,
                        answer_failed: true,
                        ..ONE_CRASH
                    },
                    400.0,
                ),
                ("narrow", ONE_CRASH, 220.0),
            ] {
                let (ui, _) = crash_card_in(spec, reports, width);
                snapshot(
                    &mut gpu,
                    &ui,
                    (width, CRASH_PAGE),
                    &format!("crash-card-{state}-{name}"),
                );
            }
        }
    }

    /// The whole gallery, and each sample alone at twice the size, to PNG:
    /// `TANGENT_SECANT_PNG_DIR` names the directory.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn surfaces_gallery_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        let window = (1440.0, 1100.0);
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            // Every page, as the rail opens it.
            let (mut ui, _) = gallery_in(spec, window);
            for page in GalleryPage::all() {
                open(&mut ui, window, page);
                ui.settle(window.0, window.1, 1.0 / 60.0, 60);
                snapshot(
                    &mut gpu,
                    &ui,
                    window,
                    &format!("surfaces-gallery-{}-{name}", page.slug()),
                );
            }
            // The samples after presses: the quiet card open, the report
            // saved, and an answer under the pointer.
            let (mut ui, _) = gallery_in(spec, window);
            press(
                &mut ui,
                window,
                "news.ycombinator.com asked to show notifications",
            );
            open(&mut ui, window, GalleryPage::Downloads);
            press(&mut ui, window, "Save Report");
            open(&mut ui, window, GalleryPage::Passwords);
            let (x, y) = ui.find_label("Never").expect("the password card's Never");
            ui.input(Input::PointerMove { x, y });
            ui.settle(window.0, window.1, 1.0 / 60.0, 60);
            snapshot(
                &mut gpu,
                &ui,
                window,
                &format!("surfaces-gallery-states-{name}"),
            );
            // A narrow page: an icon rail and one column, as a split's pane
            // shows it.
            let narrow = (700.0, 1100.0);
            let (mut ui, _) = gallery_in(spec, narrow);
            open(
                &mut ui,
                narrow,
                GalleryPage::Catalog(CatalogPage::Deletions),
            );
            ui.settle(narrow.0, narrow.1, 1.0 / 60.0, 60);
            snapshot(
                &mut gpu,
                &ui,
                narrow,
                &format!("surfaces-gallery-narrow-{name}"),
            );
        }
    }
}
