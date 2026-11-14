//! The owned prompt cards drawn by Secant (P2, inventory "Owned prompt
//! cards"): a pane's column of cards over its page, from the host's surface
//! list ([`WindowState::surfaces`]) and the presentation the GPUI card layer
//! keeps ([`PromptFacts`]: opened quiet cards, chooser picks), acting as
//! GPUI's cards do. The look is secant-kit's (`card`, `button`, `list_row`);
//! what a press does is held to GPUI's by the behavioural gate.
//!
//! One authority for the presentation: the arming clock (a card ignores answers
//! for its first half second), the opened quiet cards and the chooser picks
//! stay in `SurfacesUi`. A press here asks the root ([`RootRequest`]) and the
//! root's `answer_surface` holds an early answer. Every press acts as the
//! button goes down.
//!
//! Ported: permission (and its quiet line), extension install, device
//! chooser, download warning, infobar, password save, sad tab and the
//! content chip. Not yet: the HTTP auth and find cards (their text fields
//! and keyboard claim) and the extension-refusal feedback card; while the
//! switch is on those are not drawn.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{Glyph, toolbar_button};
use secant_kit::{Variant, button, card, list_row};

use super::secant_sidebar::{Host, RootRequest};
use super::surfaces::{PROMPTS_LABEL, PromptFacts, action_label, card_column, chooser_answer, request_line};
use crate::state::WindowState;
use crate::surfaces::{
    ChooserAdapter, ContentChip, DeviceChooser, DownloadWarning, ExtensionInstall, InfoBar, Pane, PasswordSave, PermissionPrompt,
    SadTab, Surface, SurfaceAction, SurfaceButton, SurfaceFacts, SurfaceId,
};

/// The key of a card's shell: its rect is the card's input claim.
pub(crate) fn card_key(id: SurfaceId) -> String {
    format!("prompt-card-{}", id.0)
}

/// Everything the cards show for one window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PromptsModel {
    /// Each pane's column, `(left, top, width)` in window points, and its
    /// cards in the host's order.
    pub columns: Vec<((f32, f32, f32), Vec<Surface>)>,
    pub facts: PromptFacts,
}

impl PromptsModel {
    pub(crate) fn capture(state: &WindowState, facts: &PromptFacts) -> Self {
        let panes = state.page_layout();
        let columns = [Pane::Leading, Pane::Trailing]
            .into_iter()
            .filter_map(|pane| {
                let cards: Vec<Surface> = state.surfaces.iter().filter(|s| s.pane == pane && ported(&s.facts)).cloned().collect();
                let column = card_column(pane, &panes);
                (!cards.is_empty() && column.2 > 0.0).then_some((column, cards))
            })
            .collect();
        Self { columns, facts: facts.clone() }
    }

    /// The cards shown, whose rects are the window's input claims.
    pub(crate) fn ids(&self) -> Vec<SurfaceId> {
        self.columns.iter().flat_map(|(_, cards)| cards.iter().map(|card| card.id)).collect()
    }
}

/// The kinds drawn so far.
fn ported(facts: &SurfaceFacts) -> bool {
    !matches!(facts, SurfaceFacts::HttpAuth(_) | SurfaceFacts::Find(_))
}

fn ask(host: &Rc<Host>, request: RootRequest) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| host.request(request.clone())
}

fn answer(host: &Rc<Host>, id: SurfaceId, action: SurfaceAction, choices: Vec<u64>) -> impl Fn(&mut Act) + 'static {
    ask(host, RootRequest::AnswerSurface { id, action, choices })
}

/// How a card answer looks: the one filled primary, a secondary beside it,
/// or a quiet text action beneath the pair.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Filled,
    Ghost,
    Quiet,
}

fn look_button(cx: &mut Cx, label: &str, look: Look, press: impl Fn(&mut Act) + 'static) -> El {
    let variant = match look {
        Look::Filled => Variant::Primary,
        Look::Ghost => Variant::Secondary,
        Look::Quiet => Variant::Ghost,
    };
    let mut b = button(cx, label.to_string()).variant(variant);
    if look != Look::Quiet {
        b = b.grow();
    }
    El::from(b).on_press_down(press)
}

/// A card's answers: a pair side by side with the primary trailing, a lone
/// button full width, the quiet actions centred beneath.
fn answer_stack(pair: Vec<El>, quiet: Vec<El>) -> El {
    let row_pair = pair.len() == 2;
    let pair = if row_pair { row().gap(8.0).fill_width().children(pair.into_iter().rev()) } else { column().gap(8.0).fill_width().children(pair) };
    let mut stack = column().gap(10.0).fill_width().child(pair);
    if !quiet.is_empty() {
        stack = stack.child(row().gap(16.0).fill_width().justify(Justify::Center).children(quiet));
    }
    stack
}

/// The answers, each with its label, the first filled unless it only
/// declines, the last a ghost, any between quiet.
fn surface_buttons(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, answers: Vec<(SurfaceAction, String)>) -> El {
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
        let el = look_button(cx, &label, look, answer(host, id, action, Vec::new()));
        if look == Look::Quiet { quiet.push(el) } else { pair.push(el) }
    }
    answer_stack(pair, quiet)
}

/// Chromium's own buttons, in its order: each chooses its key.
fn chromium_buttons(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, buttons: &[SurfaceButton]) -> El {
    let (mut pair, mut quiet) = (Vec::new(), Vec::new());
    for (index, b) in buttons.iter().enumerate() {
        let look = if b.prominent {
            Look::Filled
        } else if index + 1 == buttons.len() || buttons.len() < 3 {
            Look::Ghost
        } else {
            Look::Quiet
        };
        let el = look_button(cx, &b.label, look, answer(host, id, SurfaceAction::Choose, vec![b.key]));
        if look == Look::Quiet { quiet.push(el) } else { pair.push(el) }
    }
    answer_stack(pair, quiet)
}

/// A card's heading, with the corner X when the card can be dismissed.
fn heading(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, title: &str, dismiss: bool) -> El {
    let mut row = row().gap(8.0).fill_width().align(Align::Start).child(text(title.to_string()).weight(600.0).wrap().grow());
    if dismiss {
        row = row.child(El::from(toolbar_button(cx, Glyph::Close, "Dismiss")).on_press_down(answer(host, id, SurfaceAction::Dismiss, Vec::new())));
    }
    row
}

fn quiet_line(words: impl Into<String>) -> El {
    text(words.into()).font_size(12.0).ink(Ink::Faint).wrap()
}

fn secondary(words: impl Into<String>) -> El {
    text(words.into()).ink(Ink::Quiet).wrap()
}

fn link(host: &Rc<Host>, id: SurfaceId, action: SurfaceAction, choices: Vec<u64>, words: &str) -> El {
    text(words.to_string())
        .ink(Ink::Accent)
        .wrap()
        // secant has no link role yet (kit item): a button meanwhile.
        .role(Role::Button)
        .label(words.to_string())
        .cursor(Cursor::Pointer)
        .on_press_down(answer(host, id, action, choices))
}

/// A card's shell: a dialog named by its heading.
fn shell(cx: &mut Cx, id: SurfaceId, label: &str) -> El {
    card(cx).key(card_key(id)).fill_width().role(Role::Dialog).label(label.to_string())
}

fn permission_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, prompt: &PermissionPrompt) -> El {
    let title = format!("{} wants to", prompt.origin);
    let mut card = shell(cx, id, &title).child(heading(cx, host, id, &title, true));
    if let Some(embedding) = &prompt.embedding_origin {
        card = card.child(quiet_line(format!("Embedded in {embedding}")));
    }
    card = card.child(column().gap(6.0).children(prompt.requests.iter().map(|request| secondary(request_line(request).1))));
    let answers = prompt.actions().into_iter().map(|action| (action, action_label(action).to_string())).collect();
    card.child(surface_buttons(cx, host, id, answers))
}

/// A permission Chromium marked quiet: one line that opens into the full
/// card on a press (re-arming it, in the root).
fn quiet_permission(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, prompt: &PermissionPrompt) -> El {
    let label = prompt.requests.first().map(|r| request_line(r).1).unwrap_or_else(|| "Use a permission".into());
    let line = format!("{} asked to {}", prompt.origin, label.to_lowercase());
    card(cx)
        .key(card_key(id))
        .fill_width()
        .role(Role::Button)
        .label(line.clone())
        .expanded(false)
        .cursor(Cursor::Pointer)
        .on_press_down(ask(host, RootRequest::ExpandSurface(id)))
        .child(row().gap(8.0).fill_width().child(secondary(line).grow()).child(mark_chevron()))
}

fn mark_chevron() -> El {
    text("⌄").ink(Ink::Faint).decorative()
}

fn extension_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, prompt: &ExtensionInstall) -> El {
    let mut card = shell(cx, id, &prompt.title).child(heading(cx, host, id, &prompt.title, true));
    if !prompt.permissions.is_empty() {
        card = card.child(quiet_line("It can:"));
        for permission in &prompt.permissions {
            card = card.child(
                column()
                    .gap(2.0)
                    .child(secondary(permission.message.clone()))
                    .children(permission.details.iter().map(|detail| quiet_line(detail.clone()).padding_sides([0.0, 0.0, 0.0, 10.0]))),
            );
        }
    }
    let answers = prompt
        .actions()
        .into_iter()
        .map(|action| {
            let label = if action == SurfaceAction::Allow { prompt.accept_label.clone().unwrap_or_default() } else { prompt.abort_label.clone() };
            (action, label)
        })
        .collect();
    card.child(surface_buttons(cx, host, id, answers))
}

fn chooser_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, chooser: &DeviceChooser, facts: &PromptFacts) -> El {
    let selected = facts.selection(id).to_vec();
    let mut card = shell(cx, id, &chooser.title).child(heading(cx, host, id, &chooser.title, true));
    card = match &chooser.adapter {
        ChooserAdapter::Off(note) | ChooserAdapter::Unauthorized(note) => {
            let mut body = column().gap(4.0).child(secondary(note.message.clone()));
            if !note.link.is_empty() {
                body = body.child(link(host, id, SurfaceAction::OpenSettings, Vec::new(), &note.link));
            }
            card.child(body)
        }
        ChooserAdapter::Ready if chooser.options.is_empty() => {
            card.child(quiet_line(if chooser.searching { "Looking for devices…".to_string() } else { chooser.empty_text.clone() }))
        }
        ChooserAdapter::Ready => {
            let choosable = chooser.can_choose();
            let rows = chooser.options.iter().map(|option| {
                let status = if option.connected {
                    Some("Connected")
                } else if option.paired {
                    Some("Paired")
                } else {
                    None
                };
                let mut row = list_row(cx, option.label.clone()).selected(selected.contains(&option.key)).key(format!("option-{}", option.key));
                if let Some(status) = status {
                    row = row.detail(status);
                }
                let mut row = El::from(row).disabled(!choosable);
                if choosable {
                    row = row.on_press_down(ask(host, RootRequest::ToggleSurfaceOption { id, key: option.key, multiple: chooser.multiple }));
                }
                row
            });
            let card = card.child(column().fill_width().children(rows));
            if chooser.searching { card.child(quiet_line("Looking for more devices…")) } else { card }
        }
    };
    let answer_now = chooser_answer(chooser, &selected);
    let primary = {
        let b = button(cx, chooser.ok_label.clone()).variant(Variant::Primary).grow();
        let host = host.clone();
        // Off, it still keeps its press from the page: a disabled button is not
        // hit, so its slot is.
        let enabled = answer_now.is_some();
        let slot = row().grow().on_press_down(move |_| {
            if let Some((action, choices)) = answer_now.clone() {
                host.request(RootRequest::AnswerSurface { id, action, choices });
            }
        });
        slot.child(El::from(b).disabled(!enabled))
    };
    let cancel = look_button(cx, &chooser.cancel_label, Look::Ghost, answer(host, id, SurfaceAction::Deny, Vec::new()));
    let mut quiet = Vec::new();
    if chooser.rescan {
        let rescan = look_button(cx, action_label(SurfaceAction::Rescan), Look::Quiet, answer(host, id, SurfaceAction::Rescan, Vec::new()));
        // Off while a scan runs; the host would refuse it then.
        quiet.push(if chooser.can_rescan() { rescan } else { rescan.opacity(0.5) });
    }
    card.child(answer_stack(vec![primary, cancel], quiet))
}

fn download_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, warning: &DownloadWarning) -> El {
    // No corner X: a held download has no "decide later" answer.
    let mut card = shell(cx, id, &warning.file_name).child(heading(cx, host, id, &warning.file_name, false)).child(secondary(warning.summary.clone()));
    if let Some(detail) = &warning.detail {
        card = card.child(quiet_line(detail.clone()));
    }
    card.child(chromium_buttons(cx, host, id, &warning.actions))
}

fn password_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, prompt: &PasswordSave) -> El {
    let mut card = shell(cx, id, &prompt.title).child(heading(cx, host, id, &prompt.title, true)).child(secondary(prompt.origin.clone()));
    let account = match (&prompt.username, &prompt.federation) {
        (Some(username), Some(federation)) => Some(format!("{username} with {federation}")),
        (Some(username), None) => Some(username.clone()),
        (None, Some(federation)) => Some(format!("With {federation}")),
        (None, None) => None,
    };
    if let Some(account) = account {
        card = card.child(text(account).wrap());
    }
    card.child(chromium_buttons(cx, host, id, &prompt.actions))
}

fn sad_tab_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, sad: &SadTab) -> El {
    // No corner X: it goes when the renderer comes back.
    let mut words = column().gap(4.0).child(text(sad.message.clone()).wrap());
    for line in &sad.advice {
        words = words.child(quiet_line(line.clone()));
    }
    let words = words.child(quiet_line(sad.error_code.clone()));
    let answers = vec![(SurfaceAction::Allow, sad.button_label.clone()), (SurfaceAction::FollowLink, sad.link.clone())];
    shell(cx, id, &sad.message).child(words).child(surface_buttons(cx, host, id, answers))
}

fn chip_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, chip: &ContentChip) -> El {
    let toggle = if chip.bubble.is_some() { SurfaceAction::Close } else { SurfaceAction::Open };
    // Open, the bubble's title is the header: one name, said once.
    let heading = match &chip.bubble {
        Some(bubble) => bubble.title.trim_end_matches(':').to_string(),
        None => chip.tooltip.clone(),
    };
    let header = row()
        .gap(8.0)
        .fill_width()
        .role(Role::Button)
        .label(heading.clone())
        .expanded(chip.bubble.is_some())
        .cursor(Cursor::Pointer)
        .on_press_down(answer(host, id, toggle, Vec::new()))
        .child(secondary(heading.clone()).grow())
        .child(mark_chevron());
    // No corner X: the chip goes when Chromium's icon would.
    let mut card = shell(cx, id, &heading).child(header);
    let Some(bubble) = &chip.bubble else {
        return card;
    };
    if let Some(message) = &bubble.message {
        card = card.child(secondary(message.clone()));
    }
    for entry in &bubble.entries {
        card = card.child(link(host, id, SurfaceAction::Choose, vec![entry.key], &entry.title));
    }
    if let Some(choice) = &bubble.choice {
        for (action, label, selected) in [
            (SurfaceAction::Allow, &choice.allow_label, choice.allow_selected),
            (SurfaceAction::Deny, &choice.block_label, !choice.allow_selected),
        ] {
            let radio = text(if selected { "◉" } else { "○" }).ink(if choice.modifiable { Ink::Accent } else { Ink::Faint }).decorative();
            let mut row = row().gap(8.0).fill_width().child(radio).child(text(label.clone()).wrap().grow());
            if choice.modifiable {
                row = row.role(Role::Radio).label(label.clone()).selected(selected).cursor(Cursor::Pointer).on_press_down(answer(host, id, action, Vec::new()));
            }
            card = card.child(row);
        }
    }
    let answers = [(SurfaceAction::Done, &bubble.done), (SurfaceAction::OpenSettings, &bubble.manage)]
        .into_iter()
        .filter_map(|(action, label)| label.clone().map(|label| (action, label)))
        .collect();
    card.child(surface_buttons(cx, host, id, answers))
}

fn infobar_card(cx: &mut Cx, host: &Rc<Host>, id: SurfaceId, infobar: &InfoBar) -> El {
    let name = infobar.title.clone().unwrap_or_else(|| infobar.message.clone());
    let mut card = shell(cx, id, &name);
    let mut words = column().gap(4.0).fill_width();
    if let Some(title) = &infobar.title {
        words = words.child(text(title.clone()).weight(600.0).wrap());
    }
    words = words.child(secondary(infobar.message.clone()));
    if let Some(words_link) = &infobar.link {
        words = words.child(link(host, id, SurfaceAction::FollowLink, Vec::new(), words_link));
    }
    card = if infobar.closeable {
        card.child(
            row().gap(8.0).fill_width().align(Align::Start).child(words.grow()).child(
                El::from(toolbar_button(cx, Glyph::Close, "Dismiss")).on_press_down(answer(host, id, SurfaceAction::Dismiss, Vec::new())),
            ),
        )
    } else {
        card.child(words)
    };
    let buttons = infobar.buttons();
    if !buttons.is_empty() {
        card = card.child(surface_buttons(cx, host, id, buttons));
    }
    card
}

fn card_element(cx: &mut Cx, host: &Rc<Host>, surface: &Surface, facts: &PromptFacts) -> El {
    let id = surface.id;
    match &surface.facts {
        SurfaceFacts::Permission(prompt) if prompt.quiet && !facts.expanded(id) => quiet_permission(cx, host, id, prompt),
        SurfaceFacts::Permission(prompt) => permission_card(cx, host, id, prompt),
        SurfaceFacts::ExtensionInstall(prompt) => extension_card(cx, host, id, prompt),
        SurfaceFacts::DeviceChooser(chooser) => chooser_card(cx, host, id, chooser, facts),
        SurfaceFacts::DownloadWarning(warning) => download_card(cx, host, id, warning),
        SurfaceFacts::InfoBar(infobar) => infobar_card(cx, host, id, infobar),
        SurfaceFacts::PasswordSave(prompt) => password_card(cx, host, id, prompt),
        SurfaceFacts::SadTab(sad) => sad_tab_card(cx, host, id, sad),
        SurfaceFacts::ContentChip(chip) => chip_card(cx, host, id, chip),
        // Not ported: never captured ([`ported`]).
        SurfaceFacts::HttpAuth(_) | SurfaceFacts::Find(_) => el(),
    }
}

/// The cards for `model`: each pane's column over its page, one group for
/// assistive technology while any card shows.
pub(crate) fn element(cx: &mut Cx, model: &PromptsModel, host: &Rc<Host>) -> El {
    let mut layer = stack().fill_width().fill_height();
    if model.columns.is_empty() {
        return layer;
    }
    layer = layer.role(Role::Group).label(PROMPTS_LABEL);
    for ((left, top, width), cards) in &model.columns {
        let column = column()
            .left(*left)
            .top(*top)
            .width(*width)
            .gap(8.0)
            .children(cards.iter().map(|surface| card_element(cx, host, surface, &model.facts)));
        layer = layer.child(column);
    }
    layer
}
