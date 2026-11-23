//! Owned surfaces on the page: the cards Tangent draws for prompts Chromium
//! would otherwise show as stock bubbles.
//!
//! A pure projection of `WindowState::surfaces` (the host's complete list for
//! this window) over `WindowState::page_rect`. The only state kept here is
//! presentation: when each card first appeared (the activation guard), which
//! quiet cards the user expanded, and the card bounds last claimed from the
//! host. Answers go back as [`HostEvent::SurfaceAction`]; the host routes them
//! to the owning tab and ignores any id it no longer displays.
//!
//! Input: the host NSView is click-through over the page, so a card is
//! clickable only where it is claimed. The shown cards' bounds go out as
//! [`HostEvent::InputClaims`] on change ([`publish_claims`]).
//!
//! Keys: a card never takes the keyboard by itself (no autofocus, no
//! keyboard default). Clicking into an auth card's field does, the find
//! card's field when Chromium asks for it (only ever on the user's own
//! Cmd+F), and the user's "focus inactive dialog" command (Cmd+Opt+Shift+A),
//! which puts a keyboard cursor on the first card's first control. Tab and
//! the arrows move it between controls and cards, Enter or Space uses the
//! control under it (held by the same arming delay as a click), and Escape
//! dismisses the card when it can be dismissed. The claim is derived from
//! whether such a field is focused or the cursor is set, and released by
//! Escape, an outside click, or the card going away.
//!
//! App cards: the same layer also draws cards Tangent raises itself
//! ([`CardId::Feedback`]), today an extension refusal's feedback form.
//! They lead the leading pane's column and its keyboard order, share the
//! cards' shell, arming and keyboard path, and answer into Rust state
//! (`BROWSER`, the window's own state), never as a host event.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, Div, Focusable, Pixels, SharedString, Stateful, Subscription};
use gpui_component::input::{IndentInline, Input, OutdentInline, Textarea, TextareaState};

use super::*;
use crate::extension_refusals::{AlertId, AlertPhase};
use crate::host_event::{DragZone, HostEvent};
use crate::surfaces::{
    ChooserAdapter, ChooserOption, Credentials, DeviceChooser, DownloadWarning, ExtensionInstall,
    ContentChip, Find, HttpAuth, InfoBar, Pane, PasswordSave, SadTab,
    PermissionKind, PermissionPrompt, PermissionRequest, Surface, SurfaceAction, SurfaceButton,
    SurfaceFacts, SurfaceId,
};

/// What assistive technology calls the layer while it shows any card.
pub(super) const PROMPTS_LABEL: &str = "Page prompts";
/// Card width (logical px); narrower pages shrink it to fit.
const CARD_W: f32 = 320.0;
/// Inset from the page edges.
const CARD_INSET: f32 = 12.0;
/// A card ignores activations until it has been on screen this long, so a
/// page cannot spawn a prompt under a click already in flight (clickjacking).
/// Expanding a quiet card restarts it: its buttons are new under the cursor.
const ARM_DELAY: Duration = Duration::from_millis(500);
const TEXT: f32 = components::MENU_ROW_TEXT;
const ICON: f32 = 14.0;
const EXTENSION_ICON: f32 = 28.0;
const OPTION_H: f32 = components::MENU_ROW_HEIGHT;
/// Tallest the device list grows before it scrolls.
const OPTION_LIST_MAX_H: f32 = 5.5 * OPTION_H;

/// The text fields of one auth card. Their contents are the only copy of what
/// the user typed until it is sent; they die with the card.
pub(super) struct AuthFields {
    username: Entity<InputState>,
    password: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl AuthFields {
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.username.read(cx).focus_handle(cx).is_focused(window)
            || self.password.read(cx).focus_handle(cx).is_focused(window)
    }
}

/// What a find card's field has taken from Chromium so far.
#[derive(Debug, Default)]
struct FindSeen {
    /// `None` until the field first takes Chromium's text.
    text_serial: Option<u64>,
    focus_serial: u64,
}

/// What the field must do to follow Chromium's facts.
#[derive(Debug, PartialEq)]
struct FindSync {
    /// Take this text: the card is new, or Chromium replaced the text.
    text: Option<String>,
    /// Take focus and select the text: Chromium asked again.
    focus: bool,
}

impl FindSeen {
    fn follow(&mut self, find: &Find) -> FindSync {
        let text = (self.text_serial != Some(find.text_serial)).then(|| find.text.clone());
        self.text_serial = Some(find.text_serial);
        let focus = find.focus_serial > self.focus_serial;
        self.focus_serial = find.focus_serial;
        FindSync { text, focus }
    }
}

/// The text field of one find card. What it holds is the user's; Chromium's
/// text replaces it only as [`FindSeen::follow`] says.
pub(super) struct FindField {
    input: Entity<InputState>,
    seen: FindSeen,
    /// The query Chromium holds: the last one sent, or the text taken from
    /// it. The input reports a change on Enter with the text unchanged, and
    /// Chromium reads a repeated query as one more find-next.
    query: String,
    _subscription: Subscription,
}

impl FindField {
    /// Whether `query` is news to Chromium; it becomes what Chromium holds.
    fn changes_query(&mut self, query: &str) -> bool {
        let news = self.query != query;
        if news {
            self.query = query.to_owned();
        }
        news
    }
}

impl FindField {
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }
}

/// Which card: one the host's surface list projects, or one Tangent raises
/// itself, whose answers go to Rust state and never to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum CardId {
    Surface(SurfaceId),
    /// An extension refusal's feedback form.
    Feedback(AlertId),
}

impl From<SurfaceId> for CardId {
    fn from(id: SurfaceId) -> Self {
        Self::Surface(id)
    }
}

/// One feedback card as this window shows it, projected every render from
/// the alerts the window holds and the refusal model's phase for each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FeedbackCard {
    pub(crate) alert: AlertId,
    pub(crate) extension_name: String,
    /// What is saved besides the two answers, read-only.
    pub(crate) context: String,
    pub(crate) phase: AlertPhase,
}

impl FeedbackCard {
    fn key(&self) -> CardId {
        CardId::Feedback(self.alert)
    }

    /// The form is up: the answer fields, [Save Report] and [Cancel].
    pub(crate) fn asking(&self) -> bool {
        matches!(self.phase, AlertPhase::Form | AlertPhase::SaveFailed(_))
    }
}

/// A feedback card's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedbackAnswer {
    Save,
    Cancel,
    Done,
}

impl FeedbackAnswer {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Save => "Save Report",
            Self::Cancel => "Cancel",
            Self::Done => "Done",
        }
    }
}

/// A feedback card's two answer fields. Like the auth fields, they hold the
/// only copy of what the user typed until it is saved, and die with the
/// form.
pub(super) struct FeedbackFields {
    trying: Entity<TextareaState>,
    expected: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}

impl FeedbackFields {
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.trying.read(cx).focus_handle(cx).is_focused(window)
            || self.expected.read(cx).focus_handle(cx).is_focused(window)
    }
}

#[derive(Default)]
pub(crate) struct SurfacesUi {
    /// When each displayed card first rendered (an app card also when its
    /// buttons changed). Pruned to the live set every render, so a card
    /// that leaves and returns re-arms.
    shown_at: HashMap<CardId, Instant>,
    /// When each displayed card first rendered, and only then: its arrival
    /// clock. Re-arming (an expand, a form turning "saved") restamps
    /// `shown_at`, never this, so a card on screen never fades in again.
    /// Pruned with `shown_at`.
    first_seen: HashMap<CardId, Instant>,
    /// This window's app cards, in render order; set every render.
    app_cards: Vec<FeedbackCard>,
    /// Each asking feedback card's fields, created on its first render.
    feedback_fields: HashMap<AlertId, FeedbackFields>,
    /// Quiet surfaces the user opened into full cards.
    expanded: HashSet<SurfaceId>,
    /// Each device chooser's selected option keys, pruned every render to
    /// the options still listed: what looks selected is what gets sent.
    selected: HashMap<SurfaceId, Vec<u64>>,
    /// Card bounds painted this frame (window space), by the card probes.
    painted: Vec<Bounds<Pixels>>,
    last_sent: Option<Vec<DragZone>>,
    /// Each live auth card's fields, created on its first render.
    auth_fields: HashMap<SurfaceId, AuthFields>,
    /// Each live find card's field, created on its first render.
    find_fields: HashMap<SurfaceId, FindField>,
    /// Whether the cards hold the keyboard (an auth or find
    /// field is focused, or the keyboard cursor is set). Only
    /// [`BrowserFrame::sync_surface_keyboard`] writes it.
    keys_claimed: bool,
    /// The control the keyboard is on, while the cards hold it through the
    /// "focus inactive dialog" command.
    key_cursor: Option<KeyCursor>,
    /// The Secant overlay draws the cards (its switch): the claims are the
    /// shown cards', published by [`publish_claims`], and GPUI's unseen
    /// probes claim nothing.
    #[cfg(feature = "secant-overlay")]
    pub(crate) secant: bool,
}

/// What the cards' presentation holds that a chrome drawing them shows:
/// the quiet cards the user opened, each chooser's selection and the
/// window's feedback cards (Tangent's own, above the leading column's). The
/// arming clock stays here: a drawn card's answers come back through
/// [`BrowserFrame::answer_surface`], which holds them until armed.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PromptFacts {
    pub expanded: Vec<SurfaceId>,
    pub selected: Vec<(SurfaceId, Vec<u64>)>,
    pub feedback: Vec<FeedbackCard>,
}

#[cfg(feature = "secant-overlay")]
impl PromptFacts {
    pub(crate) fn expanded(&self, id: SurfaceId) -> bool {
        self.expanded.contains(&id)
    }

    pub(crate) fn selection(&self, id: SurfaceId) -> &[u64] {
        self.selected.iter().find(|(card, _)| *card == id).map_or(&[], |(_, keys)| keys.as_slice())
    }
}

/// Publish the cards the chrome shows as the window's input claims, on change.
#[cfg(feature = "secant-overlay")]
pub(crate) fn publish_claims(cell: &Rc<RefCell<SurfacesUi>>, bridge: &HostBridge, rects: Vec<[f32; 4]>) {
    let zones: Vec<DragZone> = rects.into_iter().map(|[x, y, w, h]| DragZone { x, y, w, h }).collect();
    let changed = {
        let Ok(mut ui) = cell.try_borrow_mut() else { return };
        if ui.last_sent.as_ref() == Some(&zones) {
            false
        } else {
            ui.last_sent = Some(zones.clone());
            true
        }
    };
    if changed {
        bridge.emit(HostEvent::InputClaims { zones });
    }
}

impl SurfacesUi {
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn prompt_facts(&self) -> PromptFacts {
        let mut expanded: Vec<SurfaceId> = self.expanded.iter().copied().collect();
        expanded.sort_by_key(|id| id.0);
        let mut selected: Vec<(SurfaceId, Vec<u64>)> = self.selected.iter().map(|(id, keys)| (*id, keys.clone())).collect();
        selected.sort_by_key(|(id, _)| id.0);
        PromptFacts { expanded, selected, feedback: self.app_cards.clone() }
    }

    /// Opens a quiet card.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn expand_from_chrome(&mut self, id: SurfaceId) {
        self.expand(id);
    }

    /// A press on a chooser's option.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn toggle_from_chrome(&mut self, id: SurfaceId, key: u64, multiple: bool) {
        self.toggle_option(id, key, multiple);
    }

    /// Whether a card's text field has focus (its keys are its own).
    fn field_focused(&self, window: &Window, cx: &App) -> bool {
        self.auth_fields.values().any(|f| f.focused(window, cx))
            || self.find_fields.values().any(|f| f.focused(window, cx))
            || self.feedback_fields.values().any(|f| f.focused(window, cx))
    }

    /// Opens a quiet card; it re-arms, as a card first shown.
    fn expand(&mut self, id: SurfaceId) {
        if self.expanded.insert(id) {
            self.shown_at.insert(id.into(), Instant::now());
        }
    }

    /// Prunes presentation state to the live surfaces. Returns whether an auth
    /// or find card's fields went away (focus may have gone with them).
    fn reconcile(&mut self, live: &[Surface], now: Instant) -> bool {
        let app_cards = &self.app_cards;
        let showing = |id: &CardId| match id {
            CardId::Surface(id) => live.iter().any(|s| s.id == *id),
            CardId::Feedback(alert) => app_cards.iter().any(|card| card.alert == *alert),
        };
        self.shown_at.retain(|id, _| showing(id));
        self.first_seen.retain(|id, _| showing(id));
        self.expanded.retain(|id| live.iter().any(|s| s.id == *id));
        let fields_before = self.auth_fields.len() + self.find_fields.len() + self.feedback_fields.len();
        self.feedback_fields.retain(|alert, _| app_cards.iter().any(|card| card.alert == *alert && card.asking()));
        self.auth_fields.retain(|id, _| {
            live.iter()
                .any(|s| s.id == *id && matches!(s.facts, SurfaceFacts::HttpAuth(_)))
        });
        self.find_fields.retain(|id, _| {
            live.iter().any(|s| s.id == *id && matches!(s.facts, SurfaceFacts::Find(_)))
        });
        self.selected.retain(|id, keys| {
            let Some(SurfaceFacts::DeviceChooser(chooser)) =
                live.iter().find(|s| s.id == *id).map(|s| &s.facts)
            else {
                return false;
            };
            if !chooser.can_choose() {
                return false;
            }
            keys.retain(|key| chooser.options.iter().any(|o| o.key == *key));
            !keys.is_empty()
        });
        for surface in live {
            self.shown_at.entry(surface.id.into()).or_insert(now);
            self.first_seen.entry(surface.id.into()).or_insert(now);
        }
        for card in &self.app_cards {
            self.first_seen.entry(card.key()).or_insert(now);
        }
        let cursor_lost = self.revalidate_cursor(live);
        self.auth_fields.len() + self.find_fields.len() + self.feedback_fields.len() != fields_before
            || cursor_lost
    }

    /// Takes this render's app cards, before [`Self::reconcile`]. A new card
    /// arms from now, and so does one whose buttons changed (the form became
    /// "saved"): [Done] appears where [Save Report] was clicked.
    fn set_app_cards(&mut self, cards: Vec<FeedbackCard>, now: Instant) {
        for card in &cards {
            let saved = |card: &FeedbackCard| matches!(card.phase, AlertPhase::Saved(_));
            let was_saved = self.app_cards.iter().find(|old| old.alert == card.alert).map(saved);
            if was_saved != Some(saved(card)) {
                self.shown_at.insert(card.key(), now);
            }
        }
        self.app_cards = cards;
    }

    /// Keeps the keyboard cursor on a live control: a control that went away
    /// (a quiet card opened, a device left the list) moves it to its card's
    /// first control; a card that went away releases the keyboard, so an
    /// Enter meant for it never lands on another. Returns whether the cursor
    /// was released.
    fn revalidate_cursor(&mut self, live: &[Surface]) -> bool {
        let Some(cursor) = self.key_cursor.clone() else {
            return false;
        };
        let stops = card_stops(cursor.id, live, self);
        self.key_cursor = if stops.contains(&cursor.stop) {
            Some(cursor)
        } else {
            stops.into_iter().next().map(|stop| KeyCursor { id: cursor.id, stop })
        };
        self.key_cursor.is_none()
    }

    /// Puts the keyboard cursor on the first card's first control. Returns
    /// false, and sets nothing, when no card takes the keyboard.
    fn focus_first(&mut self, live: &[Surface]) -> bool {
        self.key_cursor = key_order(live, self).into_iter().next();
        self.key_cursor.is_some()
    }

    /// Moves the keyboard cursor one control forward or back, across cards,
    /// wrapping at the ends.
    fn step(&mut self, live: &[Surface], forward: bool) {
        let order = key_order(live, self);
        if order.is_empty() {
            self.key_cursor = None;
            return;
        }
        let len = order.len();
        let at = self.key_cursor.as_ref().and_then(|c| order.iter().position(|o| o == c));
        let next = match at {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None => 0,
        };
        self.key_cursor = Some(order[next].clone());
    }

    /// Whether the keyboard cursor is on this control.
    fn key_on(&self, id: impl Into<CardId>, stop: &KeyStop) -> bool {
        let id = id.into();
        self.key_cursor.as_ref().is_some_and(|c| c.id == id && c.stop == *stop)
    }

    /// A click on an option: toggles it in a multi-choice, replaces the
    /// choice otherwise.
    fn toggle_option(&mut self, id: SurfaceId, key: u64, multiple: bool) {
        let keys = self.selected.entry(id).or_default();
        if let Some(at) = keys.iter().position(|k| *k == key) {
            keys.remove(at);
        } else if multiple {
            keys.push(key);
        } else {
            *keys = vec![key];
        }
        if keys.is_empty() {
            self.selected.remove(&id);
        }
    }

    fn selection(&self, id: SurfaceId) -> &[u64] {
        self.selected.get(&id).map_or(&[], Vec::as_slice)
    }

    /// How far through its arrival a card is, on the house panel motion,
    /// from when it first showed: 1 once it has landed.
    fn arrival(&self, id: impl Into<CardId>, reduce_motion: bool) -> f32 {
        self.first_seen.get(&id.into()).map_or(1.0, |seen| {
            let t = super::anim::motion_progress(*seen, super::anim::PANEL_ENTER_MS, reduce_motion);
            super::anim::eased_out_cubic(t)
        })
    }

    fn armed(&self, id: impl Into<CardId>, now: Instant) -> bool {
        self.shown_at
            .get(&id.into())
            .is_some_and(|shown| now.saturating_duration_since(*shown) >= ARM_DELAY)
    }
}

/// Tangent's copy and glyph for a permission. `None` for kinds without copy
/// yet: those render Chromium's localized name under the generic glyph.
fn permission_copy(kind: PermissionKind) -> Option<(&'static str, &'static str)> {
    use PermissionKind::*;
    use crate::icons::{BELL, CAMERA, CLIPBOARD, MAP_PIN, MIC, SHIELD};
    Some(match kind {
        Camera => (CAMERA, "Use your camera"),
        Microphone => (MIC, "Use your microphone"),
        CameraPanTiltZoom => (CAMERA, "Move your camera"),
        Geolocation => (MAP_PIN, "Know your location"),
        Notifications => (BELL, "Show notifications"),
        Clipboard => (CLIPBOARD, "See text and images you copy"),
        MidiSysex => (SHIELD, "Control and reprogram your MIDI devices"),
        StorageAccess => (SHIELD, "Use its cookies and site data here"),
        WindowManagement => (SHIELD, "Manage windows on all your displays"),
        LocalFonts => (SHIELD, "Use the fonts on your computer"),
        IdleDetection => (SHIELD, "Know when you're using this device"),
        MultipleDownloads => (SHIELD, "Download multiple files"),
        LocalNetwork => (SHIELD, "Find and connect to devices on your network"),
        KeyboardLock => (SHIELD, "Take over your keyboard"),
        PointerLock => (SHIELD, "Lock and hide your pointer"),
        Vr => (SHIELD, "Use your virtual reality devices"),
        Ar => (SHIELD, "Map your surroundings in 3D"),
        HandTracking => (SHIELD, "Track your hands"),
        Sensors => (SHIELD, "Use your motion sensors"),
        CapturedSurfaceControl => (SHIELD, "Scroll and zoom the tab you share"),
        // Chromium's text names the specifics (the protocol, the file, the
        // app, the provider); generic copy would hide what is being granted.
        Other | ProtocolHandler | FileSystemAccess | WebAppInstallation | IdentityProvider => {
            return None;
        }
        // Site-menu rows only; no prompt asks for these.
        Sound | Popups | JavaScript | AutoPictureInPicture => return None,
    })
}

pub(super) fn request_line(request: &PermissionRequest) -> (&'static str, String) {
    match permission_copy(request.kind) {
        Some((icon, label)) => (icon, label.to_string()),
        None if request.chromium_name.is_empty() => {
            (crate::icons::SHIELD, String::from("Use a permission"))
        }
        None => (crate::icons::SHIELD, request.chromium_name.clone()),
    }
}

/// What Escape answers on a card the keyboard cursor is on: its dismiss, or
/// an open chip's close (the stock bubble's Escape); else nothing.
fn escape_answer(stops: &[KeyStop]) -> Option<SurfaceAction> {
    [SurfaceAction::Dismiss, SurfaceAction::Close]
        .into_iter()
        .find(|&action| stops.contains(&KeyStop::Answer(action, Vec::new())))
}

pub(super) fn action_label(action: SurfaceAction) -> &'static str {
    match action {
        SurfaceAction::Allow => "Allow",
        SurfaceAction::AllowOnce => "Allow this time",
        SurfaceAction::Deny => "Don't allow",
        SurfaceAction::Dismiss => "Not now",
        SurfaceAction::Choose => "Choose",
        SurfaceAction::Rescan => "Search again",
        SurfaceAction::OpenSettings => "Open settings",
        SurfaceAction::SignIn => "Sign in",
        SurfaceAction::FollowLink => "Learn more",
        SurfaceAction::Find => "Find",
        SurfaceAction::FindNext => "Next match",
        SurfaceAction::FindPrevious => "Previous match",
        SurfaceAction::Open => "Open",
        SurfaceAction::Close => "Close",
        SurfaceAction::Done => "Done",
    }
}

/// What the chooser's primary button sends, or `None` while it is disabled.
pub(super) fn chooser_answer(chooser: &DeviceChooser, selected: &[u64]) -> Option<(SurfaceAction, Vec<u64>)> {
    if !selected.is_empty() && chooser.can_choose() {
        Some((SurfaceAction::Choose, selected.to_vec()))
    } else if chooser.ok_without_choice {
        Some((SurfaceAction::Allow, Vec::new()))
    } else {
        None
    }
}

/// One keyboard stop on a card: what Enter or Space does there.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyStop {
    /// The button that sends this answer.
    Answer(SurfaceAction, Vec<u64>),
    /// A quiet permission card opens into the full card.
    Expand,
    /// A device in a chooser's list is selected or cleared.
    Toggle(u64),
    /// The keyboard moves into an auth card's field: 0 username, 1 password.
    AuthField(usize),
    /// The auth card sends what its fields hold.
    SignIn,
    /// The keyboard moves into a feedback card's field: 0 "what were you
    /// trying to do", 1 "what did you expect".
    FeedbackField(usize),
    /// A feedback card's button.
    Feedback(FeedbackAnswer),
}

/// Where the keyboard cursor is: one stop of one card.
#[derive(Clone, Debug, PartialEq, Eq)]
struct KeyCursor {
    id: CardId,
    stop: KeyStop,
}

/// A card's keyboard stops, in the order its controls render, the corner X
/// last. Empty for a find card: its field is its keyboard path (Cmd+F).
fn key_stops(surface: &Surface, ui: &SurfacesUi) -> Vec<KeyStop> {
    let answer = |action| KeyStop::Answer(action, Vec::new());
    let choose = |key| KeyStop::Answer(SurfaceAction::Choose, vec![key]);
    let dismiss = answer(SurfaceAction::Dismiss);
    match &surface.facts {
        SurfaceFacts::Permission(prompt) if prompt.quiet && !ui.expanded.contains(&surface.id) => {
            vec![KeyStop::Expand]
        }
        SurfaceFacts::Permission(prompt) => {
            prompt.actions().into_iter().map(answer).chain([dismiss]).collect()
        }
        SurfaceFacts::ExtensionInstall(prompt) => {
            prompt.actions().into_iter().map(answer).chain([dismiss]).collect()
        }
        SurfaceFacts::DeviceChooser(chooser) => {
            let mut stops = Vec::new();
            match &chooser.adapter {
                ChooserAdapter::Off(note) | ChooserAdapter::Unauthorized(note) => {
                    if !note.link.is_empty() {
                        stops.push(answer(SurfaceAction::OpenSettings));
                    }
                }
                ChooserAdapter::Ready if chooser.can_choose() => {
                    stops.extend(chooser.options.iter().map(|o| KeyStop::Toggle(o.key)));
                }
                ChooserAdapter::Ready => {}
            }
            if let Some((action, choices)) = chooser_answer(chooser, ui.selection(surface.id)) {
                stops.push(KeyStop::Answer(action, choices));
            }
            stops.push(answer(SurfaceAction::Deny));
            if chooser.can_rescan() {
                stops.push(answer(SurfaceAction::Rescan));
            }
            stops.push(dismiss);
            stops
        }
        SurfaceFacts::HttpAuth(auth) => {
            let mut stops: Vec<KeyStop> = auth.saved.iter().map(|saved| choose(saved.key)).collect();
            if ui.auth_fields.contains_key(&surface.id) {
                stops.extend([KeyStop::AuthField(0), KeyStop::AuthField(1)]);
            }
            stops.extend([KeyStop::SignIn, answer(SurfaceAction::Deny), dismiss]);
            stops
        }
        // A held download has no "decide later": no corner X to reach.
        SurfaceFacts::DownloadWarning(warning) => {
            warning.actions.iter().map(|action| choose(action.key)).collect()
        }
        SurfaceFacts::InfoBar(infobar) => {
            let mut stops = Vec::new();
            if infobar.link.is_some() {
                stops.push(answer(SurfaceAction::FollowLink));
            }
            stops.extend(infobar.buttons().into_iter().map(|(action, _)| answer(action)));
            if infobar.closeable {
                stops.push(dismiss);
            }
            stops
        }
        SurfaceFacts::PasswordSave(prompt) => {
            prompt.actions.iter().map(|action| choose(action.key)).chain([dismiss]).collect()
        }
        // The page's own controls: no corner X, as the stock page has none.
        SurfaceFacts::SadTab(_) => {
            vec![answer(SurfaceAction::FollowLink), answer(SurfaceAction::Allow)]
        }
        SurfaceFacts::ContentChip(chip) => match &chip.bubble {
            None => vec![answer(SurfaceAction::Open)],
            Some(bubble) => {
                let mut stops = vec![answer(SurfaceAction::Close)];
                stops.extend(bubble.entries.iter().map(|entry| choose(entry.key)));
                if bubble.choice.as_ref().is_some_and(|choice| choice.modifiable) {
                    stops.push(answer(SurfaceAction::Allow));
                    stops.push(answer(SurfaceAction::Deny));
                }
                if bubble.manage.is_some() {
                    stops.push(answer(SurfaceAction::OpenSettings));
                }
                if bubble.done.is_some() {
                    stops.push(answer(SurfaceAction::Done));
                }
                stops
            }
        },
        SurfaceFacts::Find(_) => Vec::new(),
    }
}

/// A feedback card's keyboard stops, in the order its controls render.
fn feedback_stops(card: &FeedbackCard, ui: &SurfacesUi) -> Vec<KeyStop> {
    if !card.asking() {
        return vec![KeyStop::Feedback(FeedbackAnswer::Done)];
    }
    let mut stops = Vec::new();
    if ui.feedback_fields.contains_key(&card.alert) {
        stops.extend([KeyStop::FeedbackField(0), KeyStop::FeedbackField(1)]);
    }
    stops.extend([KeyStop::Feedback(FeedbackAnswer::Save), KeyStop::Feedback(FeedbackAnswer::Cancel)]);
    stops
}

/// What Escape answers on a feedback card: [Cancel], or [Done] once saved.
fn feedback_escape(stops: &[KeyStop]) -> Option<FeedbackAnswer> {
    [FeedbackAnswer::Cancel, FeedbackAnswer::Done]
        .into_iter()
        .find(|&answer| stops.contains(&KeyStop::Feedback(answer)))
}

/// One card's keyboard stops; none for a card that is gone.
fn card_stops(id: CardId, live: &[Surface], ui: &SurfacesUi) -> Vec<KeyStop> {
    match id {
        CardId::Surface(id) => {
            live.iter().find(|s| s.id == id).map(|s| key_stops(s, ui)).unwrap_or_default()
        }
        CardId::Feedback(alert) => ui
            .app_cards
            .iter()
            .find(|card| card.alert == alert)
            .map(|card| feedback_stops(card, ui))
            .unwrap_or_default(),
    }
}

/// Every keyboard stop of the window's cards, in the order they render: the
/// leading pane's column (app cards first), then the trailing pane's.
fn key_order(live: &[Surface], ui: &SurfacesUi) -> Vec<KeyCursor> {
    let app = ui.app_cards.iter().flat_map(|card| {
        feedback_stops(card, ui).into_iter().map(|stop| KeyCursor { id: card.key(), stop })
    });
    let surfaces = [Pane::Leading, Pane::Trailing]
        .into_iter()
        .flat_map(|pane| live.iter().filter(move |s| s.pane == pane))
        .flat_map(|surface| {
            key_stops(surface, ui).into_iter().map(|stop| KeyCursor { id: surface.id.into(), stop })
        });
    app.chain(surfaces).collect()
}

/// Where a pane's column of cards sits: `(left, top, width)` in window
/// space. Inside that pane's page in the page layout (its share of a split,
/// beside any docked DevTools), the leading pane's cards hugging its leading
/// edge and the trailing pane's its trailing edge; a single page holds both.
/// A Peek's surfaces are the Peek card's (`render_peek_find_row`).
pub(super) fn card_column(pane: Pane, panes: &[crate::devtools_dock::PaneLayout; 2]) -> (f32, f32, f32) {
    let page = if pane == Pane::Trailing && panes[1].page_w > 0 { panes[1] } else { panes[0] };
    let card_w = CARD_W.min(page.page_w as f32 - 2.0 * CARD_INSET).max(0.0);
    let left = if pane == Pane::Trailing {
        (page.page_x + page.page_w) as f32 - CARD_INSET - card_w
    } else {
        page.page_x as f32 + CARD_INSET
    };
    (left, page.page_y as f32 + CARD_INSET, card_w)
}

pub(super) fn card_probe(cell: Rc<RefCell<SurfacesUi>>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _window, _cx| {
            if let Ok(mut ui) = cell.try_borrow_mut() {
                ui.painted.push(bounds);
            }
        },
        |_bounds, _prepaint, _window, _cx| {},
    )
    .absolute()
    .inset_0()
}

/// The layer's LAST child: runs after every card probe of the frame, pushes
/// the claimed rects on change, and resets the probe list for the next
/// frame. Rc cells + a bridge clone only (the paint-probe idiom).
fn claims_assembler(cell: Rc<RefCell<SurfacesUi>>, bridge: HostBridge) -> impl IntoElement {
    gpui::canvas(
        |_bounds, _window, _cx| {},
        move |_bounds, _prepaint, _window, _cx| {
            let changed = {
                let mut ui = cell.borrow_mut();
                #[cfg(feature = "secant-overlay")]
                if ui.secant {
                    ui.painted.clear();
                    return;
                }
                let zones: Vec<DragZone> = std::mem::take(&mut ui.painted)
                    .into_iter()
                    .map(|b| DragZone {
                        x: b.origin.x.into(),
                        y: b.origin.y.into(),
                        w: b.size.width.into(),
                        h: b.size.height.into(),
                    })
                    .collect();
                if ui.last_sent.as_ref() == Some(&zones) {
                    None
                } else {
                    ui.last_sent = Some(zones.clone());
                    Some(zones)
                }
            };
            if let Some(zones) = changed {
                bridge.emit(HostEvent::InputClaims { zones });
            }
        },
    )
    .absolute()
    .inset_0()
}

impl BrowserFrame {
    /// What the frame keeps of the cards it shows: their presentation, their
    /// fields, and a find card following the host. Returns what it read.
    pub(super) fn sync_surfaces(&self, window: &mut Window, cx: &mut Context<Self>) -> (Vec<Surface>, Vec<FeedbackCard>) {
        let surfaces = self.state.borrow().surfaces.clone();
        let now = Instant::now();
        let app_cards = self.feedback_cards();
        self.surfaces_ui.borrow_mut().set_app_cards(app_cards.clone(), now);
        let fields_dropped = self.surfaces_ui.borrow_mut().reconcile(&surfaces, now);
        for card in app_cards.iter().filter(|card| card.asking()) {
            if !self.surfaces_ui.borrow().feedback_fields.contains_key(&card.alert) {
                let fields = self.new_feedback_fields(window, cx);
                self.surfaces_ui.borrow_mut().feedback_fields.insert(card.alert, fields);
            }
        }
        for surface in &surfaces {
            if matches!(surface.facts, SurfaceFacts::HttpAuth(_))
                && !self.surfaces_ui.borrow().auth_fields.contains_key(&surface.id)
            {
                let fields = self.new_auth_fields(surface.id, window, cx);
                self.surfaces_ui.borrow_mut().auth_fields.insert(surface.id, fields);
            }
            if let SurfaceFacts::Find(find) = &surface.facts {
                self.follow_find(surface.id, find, window, cx);
            }
        }
        if fields_dropped && self.surfaces_ui.borrow().keys_claimed {
            self.sync_surface_keyboard(window, cx);
        }
        (surfaces, app_cards)
    }

    /// The owned-surface layer: one column of cards per pane, anchored to the
    /// pane's top edge inside the page. Always mounted, so the claims drop to
    /// empty the frame the last card goes away.
    pub(super) fn render_surfaces(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let (surfaces, app_cards) = self.sync_surfaces(window, cx);
        let panes = self.state.borrow().page_layout();

        let mut layer = div().id("page-prompts").absolute().inset_0();
        for pane in [Pane::Leading, Pane::Trailing] {
            let (left, top, card_w) = card_column(pane, &panes);
            let mut cards: Vec<gpui::AnyElement> = Vec::new();
            // Each card arrives on the house panel motion from when it first
            // showed; it leaves when the host removes it.
            let reduce = cx.reduce_motion();
            let mut arriving = false;
            let mut arrive = |card: Stateful<Div>, id: CardId| {
                let visibility = self.surfaces_ui.borrow().arrival(id, reduce);
                arriving |= visibility < 1.0;
                components::arriving(card, visibility, components::PanelAnchor::Above).into_any_element()
            };
            if pane == Pane::Leading {
                cards.extend(app_cards.iter().map(|card| arrive(self.render_feedback_card(card, cx), card.key())));
            }
            cards.extend(
                surfaces
                    .iter()
                    .filter(|s| s.pane == pane)
                    .map(|surface| arrive(self.render_surface_card(surface, cx), surface.id.into())),
            );
            if arriving {
                window.request_animation_frame();
            }
            if cards.is_empty() || card_w <= 0.0 {
                continue;
            }
            layer = layer.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(card_w))
                    .flex()
                    .flex_col()
                    .gap(theme.space.sm)
                    .children(cards),
            );
        }
        // One group for assistive technology while any card shows: the
        // page's prompts, each a dialog named by its heading.
        if !surfaces.is_empty() || !app_cards.is_empty() {
            layer = layer.role(gpui::Role::Group).aria_label(PROMPTS_LABEL);
        }
        layer.child(claims_assembler(self.surfaces_ui.clone(), self.bridge.clone()))
    }

    fn render_surface_card(&self, surface: &Surface, cx: &mut Context<Self>) -> Stateful<Div> {
        match &surface.facts {
            SurfaceFacts::Permission(prompt) => {
                let expanded = self.surfaces_ui.borrow().expanded.contains(&surface.id);
                if prompt.quiet && !expanded {
                    self.render_quiet_permission(surface.id, prompt, cx)
                } else {
                    self.render_permission_card(surface.id, prompt, cx)
                }
            }
            SurfaceFacts::ExtensionInstall(prompt) => {
                self.render_extension_install_card(surface.id, prompt, cx)
            }
            SurfaceFacts::DeviceChooser(chooser) => {
                self.render_device_chooser_card(surface.id, chooser, cx)
            }
            SurfaceFacts::HttpAuth(auth) => self.render_http_auth_card(surface.id, auth, cx),
            SurfaceFacts::DownloadWarning(warning) => {
                self.render_download_warning_card(surface.id, warning, cx)
            }
            SurfaceFacts::InfoBar(infobar) => self.render_infobar_card(surface.id, infobar, cx),
            SurfaceFacts::Find(find) => self.render_find_card(surface.id, find, cx),
            SurfaceFacts::PasswordSave(prompt) => {
                self.render_password_save_card(surface.id, prompt, cx)
            }
            SurfaceFacts::SadTab(sad) => self.render_sad_tab_card(surface.id, sad, cx),
            SurfaceFacts::ContentChip(chip) => self.render_content_chip(surface.id, chip, cx),
        }
    }

    /// Rings the control the keyboard cursor is on ([`components::focus_ring`]).
    fn key_ring<E: Styled>(&self, id: impl Into<CardId>, stop: &KeyStop, element: E) -> E {
        if self.surfaces_ui.borrow().key_on(id, stop) {
            element.shadow(vec![components::focus_ring(&self.theme)])
        } else {
            element
        }
    }

    fn surface_card_shell(&self, id: SurfaceId, name: &str, label: impl Into<SharedString>) -> Stateful<Div> {
        self.card_shell(ElementId::Name(format!("surface-{name}-{}", id.0).into()), label)
    }

    /// Every card's frame, a surface's or an app card's.
    /// A non-modal dialog named `label` (its heading) to assistive
    /// technology.
    fn card_shell(&self, id: ElementId, label: impl Into<SharedString>) -> Stateful<Div> {
        let theme = &self.theme;
        // Opaque: the card sits on the native page and stays while menus
        // come and go. The window has one native glass rect, which the
        // frontmost menu takes, so a glass card would lose its frost and let
        // page content bleed through the copy.
        components::card_surface(theme, theme.radius.panel)
            .id(id)
            .relative()
            .w_full()
            .p(theme.space.lg)
            .flex()
            .flex_col()
            .gap(theme.space.md)
            .text_size(px(TEXT))
            .text_color(theme.text_primary)
            .child(card_probe(self.surfaces_ui.clone()))
            .role(gpui::Role::Dialog)
            .aria_label(label)
    }

    /// An accent text link answering `action` with `choices`; its element id
    /// is `surface-<id>-<name>`.
    fn surface_link(
        &self,
        id: SurfaceId,
        name: &str,
        action: SurfaceAction,
        choices: Vec<u64>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.key_ring(id, &KeyStop::Answer(action, choices.clone()), div())
            .id(ElementId::Name(format!("surface-{}-{name}", id.0).into()))
            .role(gpui::Role::Link)
            .aria_label(text.clone())
            .text_color(self.theme.accent)
            .cursor_pointer()
            .child(text)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.answer_surface(id, action, choices.clone(), window);
                }),
            )
    }

    /// An answer from a card. Dropped (silently: the user just clicks again)
    /// until the card is armed and the window is active.
    pub(super) fn answer_surface(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        choices: Vec<u64>,
        window: &Window,
    ) {
        self.send_surface_answer(id, action, choices, None, window);
    }

    /// [`Self::answer_surface`] for every payload: `credentials` exactly for
    /// [`SurfaceAction::SignIn`].
    fn send_surface_answer(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        choices: Vec<u64>,
        credentials: Option<Credentials>,
        window: &Window,
    ) {
        debug_assert_eq!(action == SurfaceAction::SignIn, credentials.is_some());
        if !window.is_window_active() || !self.surfaces_ui.borrow().armed(id, Instant::now()) {
            return;
        }
        self.emit(HostEvent::SurfaceAction {
            id: id.0.to_string(),
            action,
            choices: choices.iter().map(u64::to_string).collect(),
            credentials,
            query: None,
        });
    }

    /// A find card's answer: `query` exactly for [`SurfaceAction::Find`].
    /// Not held for the arming delay: only the user can open a find, it
    /// grants nothing, and the first keystrokes after Cmd+F must not be lost.
    fn answer_find(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        query: Option<String>,
        window: &Window,
    ) {
        debug_assert_eq!(action == SurfaceAction::Find, query.is_some());
        if !window.is_window_active() {
            return;
        }
        self.emit(HostEvent::SurfaceAction {
            id: id.0.to_string(),
            action,
            choices: Vec::new(),
            credentials: None,
            query,
        });
    }

    fn render_permission_card(
        &self,
        id: SurfaceId,
        prompt: &PermissionPrompt,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        // The origin leads and wraps whole: Chromium formatted it for
        // security display, and the registrable domain is at its end.
        let card = self.surface_card_shell(id, "permission", format!("{} wants to", prompt.origin)).child(
            div()
                .pr(theme.space.xl)
                .flex()
                .flex_col()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("{} wants to", prompt.origin)),
                )
                .when_some(prompt.embedding_origin.clone(), |column, embedding| {
                    column.child(small_muted(theme, format!("Embedded in {embedding}")))
                }),
        );

        let card = card.child(div().flex().flex_col().gap(theme.space.sm).children(prompt.requests.iter().map(|request| {
            let (glyph, label) = request_line(request);
            div()
                .flex()
                .items_center()
                .gap(theme.space.sm)
                .text_color(theme.text_secondary)
                .child(crate::icons::icon(glyph, px(ICON), theme.text_secondary))
                .child(label)
        })));

        let buttons = prompt.actions().into_iter().map(|action| (action, action_label(action).into()));
        card.child(self.surface_buttons(id, buttons, cx))
        .child(self.surface_dismiss(id, cx))
    }

    /// The answers, each with its label (kinds whose labels Chromium authors
    /// pass those through), laid out by [`answer_stack`]: the first filled
    /// unless it only declines, the last a ghost, any between quiet.
    fn surface_buttons(
        &self,
        id: SurfaceId,
        answers: impl IntoIterator<Item = (SurfaceAction, SharedString)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let answers: Vec<_> = answers.into_iter().collect();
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
            let answer = self.surface_answer(id, action, look, label.clone(), cx).child(label);
            if look == Look::Quiet { quiet.push(answer) } else { pair.push(answer) }
        }
        answer_stack(&self.theme, pair, quiet)
    }

    /// One answer in `look`; the caller adds its label.
    fn surface_answer(&self, id: SurfaceId, action: SurfaceAction, look: Look, label: SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let element = look.element(ElementId::Name(format!("surface-{}-{action:?}", id.0).into()), &self.theme, label);
        self.key_ring(id, &KeyStop::Answer(action, Vec::new()), element).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.answer_surface(id, action, Vec::new(), window);
            }),
        )
    }

    /// Chromium's own buttons, in its order: each chooses its `key`. Element
    /// ids are `surface-<id>-<name>-<key>`.
    fn chromium_buttons(&self, id: SurfaceId, name: &str, buttons: &[SurfaceButton], cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let (mut pair, mut quiet) = (Vec::new(), Vec::new());
        for (index, button) in buttons.iter().enumerate() {
            let key = button.key;
            let button_id = ElementId::Name(format!("surface-{}-{name}-{key}", id.0).into());
            let look = if button.prominent {
                Look::Filled
            } else if index + 1 == buttons.len() || buttons.len() < 3 {
                Look::Ghost
            } else {
                Look::Quiet
            };
            let element = self.key_ring(id, &KeyStop::Answer(SurfaceAction::Choose, vec![key]), look.element(button_id, theme, button.label.clone()));
            let column = if look == Look::Quiet { &mut quiet } else { &mut pair };
            column.push(element.child(button.label.clone()).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.answer_surface(id, SurfaceAction::Choose, vec![key], window);
                }),
            ));
        }
        answer_stack(theme, pair, quiet)
    }

    /// The card's corner X: [`SurfaceAction::Dismiss`], which every kind
    /// accepts but a download warning and an infobar Chromium marks not
    /// closeable (no decision recorded).
    fn surface_dismiss(&self, id: SurfaceId, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let dismiss = KeyStop::Answer(SurfaceAction::Dismiss, Vec::new());
        div().absolute().top(theme.space.md).right(theme.space.md).child(
            self.key_ring(
                id,
                &dismiss,
                components::row_control(
                    theme,
                    ElementId::Name(format!("surface-{}-dismiss", id.0).into()),
                    crate::icons::X,
                    theme.text_muted,
                )
                .role(gpui::Role::Button)
                .aria_label("Dismiss"),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.answer_surface(id, SurfaceAction::Dismiss, Vec::new(), window);
                }),
            ),
        )
    }

    fn render_extension_install_card(
        &self,
        id: SurfaceId,
        prompt: &ExtensionInstall,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let icon: gpui::AnyElement = match &prompt.icon_png {
            Some(png) => img(png.clone())
                .size(px(EXTENSION_ICON))
                .flex_none()
                .into_any_element(),
            None => crate::icons::icon(crate::icons::PUZZLE, px(EXTENSION_ICON), theme.text_muted)
                .into_any_element(),
        };
        let mut card = self
            .surface_card_shell(id, "extension-install", prompt.title.clone())
            .child(icon_title(theme, icon, prompt.title.clone()).pr(theme.space.xl));
        if !prompt.permissions.is_empty() {
            card = card.child(small_muted(theme, "It can:"));
            for permission in &prompt.permissions {
                card = card.child(
                    div()
                        .flex()
                        .flex_col()
                        .text_color(theme.text_secondary)
                        .child(permission.message.clone())
                        .children(
                            permission
                                .details
                                .iter()
                                .map(|detail| small_muted(theme, detail.clone()).pl(theme.space.md)),
                        ),
                );
            }
        }
        let accept = prompt.accept_label.clone().unwrap_or_default();
        let abort = prompt.abort_label.clone();
        let buttons = prompt.actions().into_iter().map(|action| {
            let label = if action == SurfaceAction::Allow { accept.clone() } else { abort.clone() };
            (action, label.into())
        });
        card.child(self.surface_buttons(id, buttons, cx))
        .child(self.surface_dismiss(id, cx))
    }

    /// A device chooser: Chromium's title, the live device list (selection is
    /// local until the primary button sends it), and Chromium's labels.
    fn render_device_chooser_card(
        &self,
        id: SurfaceId,
        chooser: &DeviceChooser,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let selected: Vec<u64> = self.surfaces_ui.borrow().selection(id).to_vec();
        let mut card = self.surface_card_shell(id, "device-chooser", chooser.title.clone()).child(
            div()
                .pr(theme.space.xl)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(chooser.title.clone()),
        );
        card = match &chooser.adapter {
            ChooserAdapter::Off(note) | ChooserAdapter::Unauthorized(note) => {
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(theme.space.xs)
                    .text_color(theme.text_secondary)
                    .child(note.message.clone());
                if !note.link.is_empty() {
                    body = body.child(self.surface_link(
                        id,
                        "settings",
                        SurfaceAction::OpenSettings,
                        Vec::new(),
                        note.link.clone(),
                        cx,
                    ));
                }
                card.child(body)
            }
            ChooserAdapter::Ready if chooser.options.is_empty() => card.child(small_muted(
                theme,
                if chooser.searching {
                    String::from("Looking for devices…")
                } else {
                    chooser.empty_text.clone()
                },
            )),
            ChooserAdapter::Ready => {
                let choosable = chooser.can_choose();
                let rows = chooser.options.iter().map(|option| {
                    self.render_chooser_option(id, option, chooser.multiple, choosable,
                                               selected.contains(&option.key), cx)
                });
                let list = div()
                    .id(ElementId::Name(format!("surface-{}-options", id.0).into()))
                    .max_h(px(OPTION_LIST_MAX_H))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows);
                let card = card.child(list);
                if chooser.searching {
                    card.child(small_muted(theme, "Looking for more devices…"))
                } else {
                    card
                }
            }
        };

        let answer = chooser_answer(chooser, &selected);
        let primary = components::primary_button(
            ElementId::Name(format!("surface-{}-choose", id.0).into()),
            theme,
            answer.is_some(),
        )
        .role(gpui::Role::Button)
        .aria_label(chooser.ok_label.clone())
        .aria_disabled(answer.is_none());
        let primary = match &answer {
            Some((action, choices)) => {
                self.key_ring(id, &KeyStop::Answer(*action, choices.clone()), primary)
            }
            None => primary,
        }
        .child(chooser.ok_label.clone())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if let Some((action, choices)) = answer.clone() {
                    this.answer_surface(id, action, choices, window);
                }
            }),
        );
        let cancel = self
            .surface_answer(id, SurfaceAction::Deny, Look::Ghost, chooser.cancel_label.clone().into(), cx)
            .child(chooser.cancel_label.clone());
        let mut quiet = Vec::new();
        if chooser.rescan {
            let rescan = self
                .surface_answer(id, SurfaceAction::Rescan, Look::Quiet, action_label(SurfaceAction::Rescan).into(), cx)
                .child(crate::icons::icon(crate::icons::ROTATE_CW, px(ICON), theme.text_muted))
                .child(action_label(SurfaceAction::Rescan));
            // Off while a scan runs; the host would refuse it then.
            quiet.push(if chooser.can_rescan() { rescan } else { rescan.opacity(0.5).cursor_default() });
        }
        card.child(answer_stack(theme, vec![primary, cancel], quiet)).child(self.surface_dismiss(id, cx))
    }

    fn render_chooser_option(
        &self,
        id: SurfaceId,
        option: &ChooserOption,
        multiple: bool,
        choosable: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let key = option.key;
        let status = if option.connected {
            Some("Connected")
        } else if option.paired {
            Some("Paired")
        } else {
            None
        };
        const GROUP: &str = "chooser-option";
        let rest = selected.then_some(theme.surface_active);
        let hover = if selected { rest } else { choosable.then_some(theme.surface_hover) };
        let mut row = div()
            .id(ElementId::Name(format!("surface-{}-option-{key}", id.0).into()))
            .role(gpui::Role::ListItem)
            .aria_label(option.label.clone())
            .aria_selected(selected)
            .aria_disabled(!choosable)
            .group(GROUP)
            .relative()
            .h(px(OPTION_H))
            .flex_none()
            .px(theme.space.sm)
            // The keyboard ring's corner; the plate draws the fill.
            .rounded(theme.radius.md)
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .child(crate::squircle::state_plate(GROUP, theme.radius.md, rest, hover))
            .when(!choosable, |row| row.text_color(theme.text_muted));
        row = self.key_ring(id, &KeyStop::Toggle(key), row);
        if let Some(level) = option.signal {
            row = row.child(signal_bars(level, theme));
        }
        row = row
            .child(div().flex_1().truncate().child(option.label.clone()))
            .when_some(status, |row, status| row.child(small_muted(theme, status)))
            .when(selected, |row| {
                row.child(crate::icons::icon(crate::icons::CHECK, px(ICON), theme.text_secondary))
            });
        if choosable {
            row = row.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.surfaces_ui.borrow_mut().toggle_option(id, key, multiple);
                    cx.notify();
                }),
            );
        }
        row
    }

    fn new_auth_fields(
        &self,
        id: SurfaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AuthFields {
        let username = cx.new(|cx| InputState::new(window, cx).placeholder("Username"));
        let password =
            cx.new(|cx| InputState::new(window, cx).placeholder("Password").masked(true));
        let subscriptions = [&username, &password].map(|input| {
            cx.subscribe_in(
                input,
                window,
                move |this: &mut BrowserFrame, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Focus | InputEvent::Blur => this.sync_surface_keyboard(window, cx),
                    InputEvent::PressEnter { .. } => this.submit_credentials(id, window, cx),
                    _ => {}
                },
            )
        });
        AuthFields { username, password, _subscriptions: subscriptions }
    }

    fn new_find_field(
        &self,
        id: SurfaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FindField {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in page"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this: &mut BrowserFrame, input, event: &InputEvent, window, cx| match event {
                InputEvent::Focus | InputEvent::Blur => this.sync_surface_keyboard(window, cx),
                // Only the user's edits: taking Chromium's text (set_value)
                // emits nothing, so it is never echoed back.
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    let news = this
                        .surfaces_ui
                        .borrow_mut()
                        .find_fields
                        .get_mut(&id)
                        .is_some_and(|field| field.changes_query(&query));
                    if !news {
                        return;
                    }
                    this.answer_find(id, SurfaceAction::Find, Some(query), window);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => {
                    let action =
                        if *shift { SurfaceAction::FindPrevious } else { SurfaceAction::FindNext };
                    this.answer_find(id, action, None, window);
                }
            },
        );
        FindField { input, seen: FindSeen::default(), query: String::new(), _subscription: subscription }
    }

    /// Brings a find card's field in line with Chromium: creates it on first
    /// sight, takes Chromium's text when [`FindSeen::follow`] says so, and
    /// takes focus (selecting the text, as the stock bar does) when Chromium
    /// asked for it. Entity updates run deferred, outside this render.
    fn follow_find(&self, id: SurfaceId, find: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if !self.surfaces_ui.borrow().find_fields.contains_key(&id) {
            let field = self.new_find_field(id, window, cx);
            self.surfaces_ui.borrow_mut().find_fields.insert(id, field);
        }
        let (input, sync) = {
            let mut ui = self.surfaces_ui.borrow_mut();
            let field = ui.find_fields.get_mut(&id).expect("inserted above");
            let sync = field.seen.follow(find);
            if let Some(text) = &sync.text {
                field.query = text.clone();
            }
            (field.input.clone(), sync)
        };
        if sync == (FindSync { text: None, focus: false }) {
            return;
        }
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| {
                if let Some(text) = sync.text {
                    state.set_value(text, window, cx);
                }
                if sync.focus {
                    state.focus(window, cx);
                    let end = state.value().len();
                    state.set_selected_range(0..end, cx);
                }
            });
        });
        if sync.focus {
            self.sync_surface_keyboard(window, cx);
        }
    }

    /// The tab's find: the field, Chromium's count, previous / next, close.
    /// The arrows are off while there is nothing to step through (no text,
    /// or a final result of no matches), as on the stock bar.
    fn render_find_card(&self, id: SurfaceId, find: &Find, cx: &mut Context<Self>) -> Stateful<Div> {
        let card = self.surface_card_shell(id, "find", "Find in page");
        match self.find_controls(id, find, cx) {
            Some(controls) => card.child(controls),
            None => card,
        }
    }

    /// The attached Peek page's find bar: the find card's controls as a row
    /// of the Peek card's chrome, under its bar
    /// ([`crate::state::WindowState::peek_chrome_height`]).
    pub(super) fn render_peek_find_row(
        &self,
        id: SurfaceId,
        find: &Find,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        div()
            .id(ElementId::Name(format!("surface-peek-find-{}", id.0).into()))
            .relative()
            .size_full()
            .px(theme.space.sm)
            .flex()
            .items_center()
            .bg(theme.palette_bg)
            .text_size(px(TEXT))
            .text_color(theme.text_primary)
            .child(card_probe(self.surfaces_ui.clone()))
            .children(self.find_controls(id, find, cx).map(|controls| controls.flex_1()))
    }

    /// The find controls both presentations share.
    fn find_controls(&self, id: SurfaceId, find: &Find, cx: &mut Context<Self>) -> Option<Div> {
        let theme = &self.theme;
        let input = self.surfaces_ui.borrow().find_fields.get(&id).map(|f| f.input.clone())?;
        let has_text = !input.read(cx).value().is_empty();
        let can_step = has_text && !find.no_match();
        let count = find
            .result
            .filter(|_| has_text)
            .map(|result| format!("{}/{}", result.active, result.matches));
        let step = |action: SurfaceAction, icon: &'static str| {
            let button = components::row_control(
                theme,
                ElementId::Name(format!("surface-{}-{action:?}", id.0).into()),
                icon,
                theme.text_muted,
            )
            .role(gpui::Role::Button)
            .aria_label(action_label(action))
            .aria_disabled(!can_step);
            if can_step {
                button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.answer_find(id, action, None, window);
                    }),
                )
            } else {
                button.opacity(0.4).cursor_default()
            }
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(theme.space.xs)
                .child(card_field(theme, &input).flex_1().min_w_0())
                .children(count.map(|count| {
                    div()
                        .flex_none()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_muted)
                        .child(count)
                }))
                .child(step(SurfaceAction::FindPrevious, crate::icons::ARROW_UP))
                .child(step(SurfaceAction::FindNext, crate::icons::ARROW_DOWN))
                .child(
                    components::row_control(
                        theme,
                        ElementId::Name(format!("surface-{}-dismiss", id.0).into()),
                        crate::icons::X,
                        theme.text_muted,
                    )
                    .role(gpui::Role::Button)
                    .aria_label("Close find")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.answer_find(id, SurfaceAction::Dismiss, None, window);
                        }),
                    ),
                ),
        )
    }

    /// Whether an auth card's field holds the keyboard.
    pub(super) fn surface_keyboard_claimed(&self) -> bool {
        self.surfaces_ui.borrow().keys_claimed
    }

    /// Gives the keyboard back to the page (Escape, an outside click): moves
    /// focus off an auth or find card's field and clears the keyboard
    /// cursor; the claim follows.
    pub(super) fn release_surface_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.surfaces_ui.borrow_mut().key_cursor = None;
        let root = self.focus_handle.clone();
        window.defer(cx, move |window, cx| root.focus(window, cx));
        self.sync_surface_keyboard(window, cx);
    }

    /// The host's "focus inactive dialog" command (Cmd+Opt+Shift+A): the
    /// keyboard goes to the first card's first control. With no card that
    /// takes it, nothing happens.
    pub fn focus_surfaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.state.borrow().surfaces.clone();
        if !self.surfaces_ui.borrow_mut().focus_first(&live) {
            return;
        }
        self.focus_handle.clone().focus(window, cx);
        self.sync_surface_keyboard(window, cx);
        cx.notify();
    }

    /// Whether the cards hold the keyboard through the cursor (no card field
    /// is focused; a field's keys are its own).
    pub(super) fn surface_cursor_active(&self, window: &Window, cx: &App) -> bool {
        let ui = self.surfaces_ui.borrow();
        ui.key_cursor.is_some() && !ui.field_focused(window, cx)
    }

    /// A key while the cards hold the keyboard through the cursor.
    pub(super) fn surface_cursor_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = self.state.borrow().surfaces.clone();
        match event.keystroke.key.as_str() {
            "tab" => {
                let forward = !event.keystroke.modifiers.shift;
                self.surfaces_ui.borrow_mut().step(&live, forward);
            }
            "down" | "right" => self.surfaces_ui.borrow_mut().step(&live, true),
            "up" | "left" => self.surfaces_ui.borrow_mut().step(&live, false),
            "enter" | "space" => self.use_key_stop(&live, window, cx),
            "escape" => {
                let leave = {
                    let ui = self.surfaces_ui.borrow();
                    ui.key_cursor.as_ref().map(|cursor| (cursor.id, card_stops(cursor.id, &live, &ui)))
                };
                match leave {
                    Some((CardId::Surface(id), stops)) => {
                        if let Some(action) = escape_answer(&stops) {
                            self.answer_surface(id, action, Vec::new(), window);
                        }
                    }
                    Some((CardId::Feedback(alert), stops)) => {
                        if let Some(answer) = feedback_escape(&stops) {
                            self.answer_feedback(alert, answer, window, cx);
                        }
                    }
                    None => {}
                }
                self.release_surface_keyboard(window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Enter or Space on the control under the keyboard cursor: what a click
    /// on it does.
    fn use_key_stop(&mut self, live: &[Surface], window: &mut Window, cx: &mut Context<Self>) {
        let Some(KeyCursor { id, stop }) = self.surfaces_ui.borrow().key_cursor.clone() else {
            return;
        };
        let (id, stop) = match (id, stop) {
            (CardId::Surface(id), stop) => (id, stop),
            (CardId::Feedback(alert), KeyStop::Feedback(answer)) => {
                return self.answer_feedback(alert, answer, window, cx);
            }
            (CardId::Feedback(alert), KeyStop::FeedbackField(index)) => {
                let input = {
                    let mut ui = self.surfaces_ui.borrow_mut();
                    ui.key_cursor = None;
                    ui.feedback_fields.get(&alert).map(|fields| {
                        if index == 0 { fields.trying.clone() } else { fields.expected.clone() }
                    })
                };
                if let Some(input) = input {
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
                return self.sync_surface_keyboard(window, cx);
            }
            (CardId::Feedback(_), _) => return,
        };
        match stop {
            KeyStop::Answer(action, choices) => self.answer_surface(id, action, choices, window),
            KeyStop::Expand => self.surfaces_ui.borrow_mut().expand(id),
            KeyStop::Toggle(key) => {
                let multiple = live.iter().any(|s| {
                    s.id == id
                        && matches!(&s.facts, SurfaceFacts::DeviceChooser(c) if c.multiple)
                });
                self.surfaces_ui.borrow_mut().toggle_option(id, key, multiple);
            }
            KeyStop::AuthField(index) => {
                let input = {
                    let mut ui = self.surfaces_ui.borrow_mut();
                    ui.key_cursor = None;
                    ui.auth_fields.get(&id).map(|fields| {
                        if index == 0 { fields.username.clone() } else { fields.password.clone() }
                    })
                };
                if let Some(input) = input {
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
                self.sync_surface_keyboard(window, cx);
            }
            KeyStop::SignIn => self.submit_credentials(id, window, cx),
            KeyStop::FeedbackField(_) | KeyStop::Feedback(_) => {}
        }
    }

    /// Escape while a card field holds the keyboard. In a find field it ends
    /// the find (the stock bar's Escape); in an auth field it only gives the
    /// keyboard back, since the challenge still waits for an answer.
    pub(super) fn surface_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self
            .surfaces_ui
            .borrow()
            .find_fields
            .iter()
            .find(|(_, field)| field.focused(window, cx))
            .map(|(id, _)| *id);
        if let Some(id) = find {
            self.answer_find(id, SurfaceAction::Dismiss, None, window);
        }
        self.release_surface_keyboard(window, cx);
    }

    /// Re-derives whether the cards hold the keyboard from which field is
    /// focused, after the current focus change has fully run (a blur here and
    /// a focus in the Landing field arrive as separate events, in either
    /// order). The host claim is the root's, so releasing never takes the keyboard from the palette or the
    /// Landing field.
    fn sync_surface_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| {
            let focused = {
                let ui = this.surfaces_ui.borrow();
                ui.key_cursor.is_some() || ui.field_focused(window, cx)
            };
            if focused == this.surfaces_ui.borrow().keys_claimed {
                return;
            }
            this.surfaces_ui.borrow_mut().keys_claimed = focused;
            cx.notify();
        });
    }

    /// Credentials typed into a chrome's auth card: answered as this card's
    /// Sign in is (held until armed).
    #[cfg(feature = "secant-overlay")]
    pub(super) fn sign_in_from_chrome(&mut self, id: SurfaceId, credentials: Credentials, window: &Window) {
        self.send_surface_answer(id, SurfaceAction::SignIn, Vec::new(), Some(credentials), window);
    }

    /// A chrome's find card: a query, the next or previous match, or its
    /// dismissal, sent as this card's field and buttons send them.
    #[cfg(feature = "secant-overlay")]
    pub(super) fn find_from_chrome(&mut self, id: SurfaceId, action: SurfaceAction, query: Option<String>, window: &Window) {
        self.answer_find(id, action, query, window);
    }

    /// Whether a chrome's card field holds the keyboard: the cards' claim,
    /// as a focused field of these cards makes it.
    #[cfg(feature = "secant-overlay")]
    pub(super) fn card_field_focused_in_chrome(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.surfaces_ui.borrow().keys_claimed != focused {
            self.surfaces_ui.borrow_mut().keys_claimed = focused;
            cx.notify();
        }
    }

    fn submit_credentials(&mut self, id: SurfaceId, window: &mut Window, cx: &mut Context<Self>) {
        let credentials = {
            let ui = self.surfaces_ui.borrow();
            let Some(fields) = ui.auth_fields.get(&id) else {
                return;
            };
            Credentials {
                username: fields.username.read(cx).value().to_string(),
                password: fields.password.read(cx).value().to_string(),
            }
        };
        self.send_surface_answer(id, SurfaceAction::SignIn, Vec::new(), Some(credentials), window);
    }

    /// An HTTP auth challenge: who asks, the password manager's saved
    /// credential (by username; its password never leaves the host), and
    /// fields for typing another. Nothing is focused until the user clicks a
    /// field.
    fn render_http_auth_card(
        &self,
        id: SurfaceId,
        auth: &HttpAuth,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let fields = self
            .surfaces_ui
            .borrow()
            .auth_fields
            .get(&id)
            .map(|f| (f.username.clone(), f.password.clone()));
        // Chromium's security-formatted origin without its scheme: the host
        // is the name, and the line below says when it is not private.
        let host = auth.origin.split_once("://").map_or(auth.origin.as_str(), |(_, host)| host);
        let proxy = if auth.proxy { "the proxy " } else { "" };
        let title = format!("Sign in to {proxy}{host}");
        let mut card = self
            .surface_card_shell(id, "http-auth", title.clone())
            .child(div().pr(theme.space.xl).font_weight(gpui::FontWeight::SEMIBOLD).child(title));
        if auth.not_private {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .text_size(theme.text.sidebar_row)
                    .text_color(theme.text_muted)
                    .child(crate::icons::icon(crate::icons::SHIELD, px(ICON), theme.text_muted))
                    .child("Your connection to this site isn't private"),
            );
        }
        let saved = auth.saved.clone();
        if let Some(saved) = &saved {
            let key = saved.key;
            let stop = KeyStop::Answer(SurfaceAction::Choose, vec![key]);
            card = card.child(
                self.key_ring(
                    id,
                    &stop,
                    components::primary_button(
                        ElementId::Name(format!("surface-{}-saved-{key}", id.0).into()),
                        theme,
                        true,
                    )
                    .role(gpui::Role::Button)
                    .aria_label(format!("Sign in as {}", saved.username)),
                )
                .child(format!("Sign in as {}", saved.username))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.answer_surface(id, SurfaceAction::Choose, vec![key], window);
                    }),
                ),
            );
        }
        if let Some((username, password)) = fields {
            // Tab walks username → password and Shift-Tab back, as a sign-in
            // form does. A single-line field passes its Tab binding on.
            let to = |input: &Entity<InputState>| {
                let input = input.clone();
                move |window: &mut Window, cx: &mut App| input.update(cx, |state, cx| state.focus(window, cx))
            };
            let (to_password, to_username) = (to(&password), to(&username));
            let username_field = card_field(theme, &username)
                .on_action(move |_: &IndentInline, window, cx| to_password(window, cx));
            let password_field = card_field(theme, &password)
                .on_action(move |_: &OutdentInline, window, cx| to_username(window, cx));
            card = card
                .child(self.key_ring(id, &KeyStop::AuthField(0), username_field))
                .child(self.key_ring(id, &KeyStop::AuthField(1), password_field));
        }
        let sign_in_id = ElementId::Name(format!("surface-{}-SignIn", id.0).into());
        // With a saved credential, its button is the primary answer.
        let sign_in = if saved.is_some() { Look::Ghost } else { Look::Filled }.element(sign_in_id, theme, action_label(SurfaceAction::SignIn));
        let sign_in = self.key_ring(id, &KeyStop::SignIn, sign_in);
        let sign_in = sign_in.child(action_label(SurfaceAction::SignIn)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.submit_credentials(id, window, cx);
            }),
        );
        let cancel = self.surface_answer(id, SurfaceAction::Deny, Look::Ghost, "Cancel".into(), cx).child("Cancel");
        card.child(answer_stack(theme, vec![sign_in, cancel], Vec::new())).child(self.surface_dismiss(id, cx))
    }

    /// A held download: Chromium's verdict and its own buttons, each choosing
    /// the command behind it. No corner X: a held download has no "decide
    /// later" answer, and the card would have no way back.
    fn render_download_warning_card(
        &self,
        id: SurfaceId,
        warning: &DownloadWarning,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let mut card = self
            .surface_card_shell(id, "download-warning", warning.file_name.clone())
            .child(icon_title(
                theme,
                crate::icons::icon(crate::icons::SHIELD, px(ICON), theme.text_secondary),
                warning.file_name.clone(),
            ))
            .child(div().text_color(theme.text_secondary).child(warning.summary.clone()));
        if let Some(detail) = &warning.detail {
            card = card.child(small_muted(theme, detail.clone()));
        }
        card.child(self.chromium_buttons(id, "download", &warning.actions, cx))
    }

    /// The password manager's save / update prompt: Chromium's title, the
    /// site and the username, and Chromium's own buttons, each choosing the
    /// answer behind it. The corner X closes it undecided, as the stock
    /// bubble's does.
    fn render_password_save_card(
        &self,
        id: SurfaceId,
        prompt: &PasswordSave,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let mut card = self
            .surface_card_shell(id, "password-save", prompt.title.clone())
            .child(
                icon_title(
                    theme,
                    crate::icons::icon(crate::icons::LOCK, px(ICON), theme.text_secondary),
                    prompt.title.clone(),
                )
                .pr(theme.space.xl),
            )
            .child(div().text_color(theme.text_secondary).child(prompt.origin.clone()));
        let account = match (&prompt.username, &prompt.federation) {
            (Some(username), Some(federation)) => Some(format!("{username} with {federation}")),
            (Some(username), None) => Some(username.clone()),
            (None, Some(federation)) => Some(format!("With {federation}")),
            (None, None) => None,
        };
        if let Some(account) = account {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .text_color(theme.text_primary)
                    .child(crate::icons::icon(crate::icons::USER_ROUND, px(ICON), theme.text_muted))
                    .child(account),
            );
        }
        card.child(self.chromium_buttons(id, "password", &prompt.actions, cx))
            .child(self.surface_dismiss(id, cx))
    }

    /// A tab whose renderer is gone: Chromium's Sad Tab words, its advice
    /// after a repeated crash, the error code, the help link and its reload
    /// button. No corner X: it goes when the renderer comes back.
    fn render_sad_tab_card(&self, id: SurfaceId, sad: &SadTab, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        // Chromium's calm sentence leads; its exclamation title is not our
        // voice. The error code is for a support thread, so it whispers.
        let mut text = div().flex().flex_col().gap(theme.space.xs).child(sad.message.clone());
        for line in &sad.advice {
            text = text.child(small_muted(theme, line.clone()));
        }
        let text = text.child(small_muted(theme, sad.error_code.clone()));
        let answers = [
            (SurfaceAction::Allow, sad.button_label.clone().into()),
            (SurfaceAction::FollowLink, sad.link.clone().into()),
        ];
        self.surface_card_shell(id, "sad-tab", sad.message.clone()).child(text).child(self.surface_buttons(id, answers, cx))
    }

    /// A content-setting chip (blocked pop-ups): one line in Chromium's words
    /// that opens, on a click, into Chromium's bubble: the blocked entries
    /// (each opens that pop-up), the radio (selected here, committed when
    /// the bubble closes), the manage link and Done. The header closes it.
    /// No corner X: the chip goes when Chromium's icon would.
    fn render_content_chip(&self, id: SurfaceId, chip: &ContentChip, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let (toggle, chevron) = match chip.bubble {
            None => (SurfaceAction::Open, crate::icons::CHEVRON_RIGHT),
            Some(_) => (SurfaceAction::Close, crate::icons::CHEVRON_DOWN),
        };
        // Open, the bubble's title is the header: one name, said once.
        let heading = match &chip.bubble {
            Some(bubble) => bubble.title.trim_end_matches(':').to_string(),
            None => chip.tooltip.clone(),
        };
        let header = self
            .key_ring(id, &KeyStop::Answer(toggle, Vec::new()), div())
            .id(ElementId::Name(format!("surface-{}-chip", id.0).into()))
            .role(gpui::Role::Button)
            .aria_label(heading.clone())
            .aria_expanded(chip.bubble.is_some())
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .cursor_pointer()
            .text_color(theme.text_secondary)
            .child(crate::icons::icon(crate::icons::SHIELD, px(ICON), theme.text_secondary))
            .child(div().flex_1().min_w_0().child(heading.clone()))
            .child(crate::icons::icon(chevron, px(ICON), theme.text_muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.answer_surface(id, toggle, Vec::new(), window);
                }),
            );
        let card = self.surface_card_shell(id, "content-chip", heading).child(header);
        let Some(bubble) = &chip.bubble else {
            return card;
        };
        let mut card = card;
        if let Some(message) = &bubble.message {
            card = card.child(div().text_color(theme.text_secondary).child(message.clone()));
        }
        for entry in &bubble.entries {
            card = card.child(self.surface_link(
                id,
                &format!("entry-{}", entry.key),
                SurfaceAction::Choose,
                vec![entry.key],
                entry.title.clone(),
                cx,
            ));
        }
        if let Some(choice) = &bubble.choice {
            for (action, label, selected) in [
                (SurfaceAction::Allow, &choice.allow_label, choice.allow_selected),
                (SurfaceAction::Deny, &choice.block_label, !choice.allow_selected),
            ] {
                let ink = if choice.modifiable { theme.accent } else { theme.text_muted };
                // A real radio in both states, so both rows share one edge.
                let radio = div().flex_none().size(px(ICON)).rounded_full().border_1()
                    .border_color(if selected { ink } else { theme.text_muted })
                    .flex().items_center().justify_center()
                    .when(selected, |radio| radio.child(div().size(px(ICON / 2.0)).rounded_full().bg(ink)));
                let row = div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .text_color(if choice.modifiable { theme.text_primary } else { theme.text_muted })
                    .child(radio)
                    .child(div().flex_1().min_w_0().child(label.clone()));
                card = card.child(if choice.modifiable {
                    self.key_ring(id, &KeyStop::Answer(action, Vec::new()), row)
                        .id(ElementId::Name(format!("surface-{}-{action:?}", id.0).into()))
                        .role(gpui::Role::RadioButton)
                        .aria_label(label.clone())
                        .aria_toggled(if selected { gpui::Toggled::True } else { gpui::Toggled::False })
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.answer_surface(id, action, Vec::new(), window);
                            }),
                        )
                        .into_any_element()
                } else {
                    row.into_any_element()
                });
            }
        }
        let answers = [(SurfaceAction::Done, &bubble.done), (SurfaceAction::OpenSettings, &bubble.manage)]
            .into_iter()
            .filter_map(|(action, label)| label.clone().map(|label| (action, label.into())));
        card.child(self.surface_buttons(id, answers, cx))
    }

    /// An infobar: Chromium's message, its link, and the buttons it labels.
    /// A compact card in the pane's column (the doc's full-width bar waits on
    /// per-pane geometry from the host).
    fn render_infobar_card(
        &self,
        id: SurfaceId,
        infobar: &InfoBar,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let mut card = self.surface_card_shell(id, "infobar", infobar.title.clone().unwrap_or_else(|| infobar.message.clone()));
        let mut text = div()
            .when(infobar.closeable, |text| text.pr(theme.space.xl))
            .flex()
            .flex_col()
            .gap(theme.space.xs)
            .text_color(theme.text_secondary);
        if let Some(title) = &infobar.title {
            text = text.child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_primary)
                    .child(title.clone()),
            );
        }
        text = text.child(infobar.message.clone());
        if let Some(link) = &infobar.link {
            text = text.child(self.surface_link(id, "link", SurfaceAction::FollowLink, Vec::new(), link.clone(), cx));
        }
        card = card.child(text);
        let buttons = infobar.buttons();
        if !buttons.is_empty() {
            let buttons = buttons.into_iter().map(|(action, label)| (action, label.into()));
            card = card.child(self.surface_buttons(id, buttons, cx));
        }
        if infobar.closeable {
            card = card.child(self.surface_dismiss(id, cx));
        }
        card
    }

    /// This window's feedback cards: the refusal alerts it holds whose
    /// notice was answered with [Send Feedback…], oldest first.
    fn feedback_cards(&self) -> Vec<FeedbackCard> {
        let held = self.state.borrow().extension_alerts().to_vec();
        BROWSER.with(|browser| {
            let refusals = &browser.borrow().extension_refusals;
            held.into_iter()
                .filter_map(|alert| {
                    let refused = refusals.alert(alert)?;
                    if refused.phase == AlertPhase::Notice {
                        return None;
                    }
                    Some(FeedbackCard {
                        alert,
                        extension_name: refused.refusal.extension_name.clone(),
                        context: refusals.report_for(alert, "", "")?.context_block(),
                        phase: refused.phase.clone(),
                    })
                })
                .collect()
        })
    }

    fn new_feedback_fields(&self, window: &mut Window, cx: &mut Context<Self>) -> FeedbackFields {
        let trying = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 5));
        let expected = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 5));
        let subscriptions = [&trying, &expected].map(|input| {
            cx.subscribe_in(
                input,
                window,
                |this: &mut BrowserFrame, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Focus | InputEvent::Blur) {
                        this.sync_surface_keyboard(window, cx);
                    }
                },
            )
        });
        FeedbackFields { trying, expected, _subscriptions: subscriptions }
    }

    /// An extension refusal's feedback form: the two questions, the
    /// read-only block of what is saved with them, [Save Report] and
    /// [Cancel]. Once saved it says where, with [Done]. Tangent's own card,
    /// never an imitation of the native notice that opened it.
    fn render_feedback_card(&self, card: &FeedbackCard, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let alert = card.alert;
        let heading = |text: String| div().pr(theme.space.xl).font_weight(gpui::FontWeight::SEMIBOLD).child(text);
        let id = ElementId::Name(format!("app-feedback-{}", card.alert).into());
        if let AlertPhase::Saved(path) = &card.phase {
            return self
                .card_shell(id, "Report saved")
                .child(heading("Report saved".into()))
                .child(small_muted(theme, format!("Saved on this Mac to {}. Nothing was sent.", path.display())))
                .child(self.feedback_button(alert, FeedbackAnswer::Done, true, cx));
        }
        let title = format!("Send feedback about {}", card.extension_name);
        let mut form = self
            .card_shell(id, title.clone())
            .child(heading(title))
            .child(small_muted(theme, "Tell us what you needed, so we know what to support next."));
        let fields = self
            .surfaces_ui
            .borrow()
            .feedback_fields
            .get(&card.alert)
            .map(|f| (f.trying.clone(), f.expected.clone()));
        if let Some((trying, expected)) = fields {
            let field = |label: &'static str, index: usize, input: Entity<TextareaState>| {
                div()
                    .flex()
                    .flex_col()
                    .gap(theme.space.xs)
                    .child(div().text_color(theme.text_secondary).child(label))
                    .child(
                        self.key_ring(
                            CardId::Feedback(alert),
                            &KeyStop::FeedbackField(index),
                            div()
                                .px(theme.space.sm)
                                .py(theme.space.xs)
                                .rounded(theme.radius.sm)
                                .bg(theme.surface_hover)
                                // A click in the field focuses it; it must
                                // not reach the root's outside-click release.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Textarea::new(&input)
                                        .aria_label(label)
                                        .appearance(false)
                                        .bordered(false)
                                        .w_full(),
                                ),
                        ),
                    )
            };
            form = form
                .child(field("What were you trying to do?", 0, trying))
                .child(field("What did you expect to happen?", 1, expected));
        }
        form = form.child(small_muted(theme, "Saved on this Mac with your answers; nothing is sent:")).child(
            div()
                .p(theme.space.sm)
                .rounded(theme.radius.sm)
                .bg(theme.surface_hover)
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_secondary)
                .child(card.context.clone()),
        );
        if let AlertPhase::SaveFailed(error) = &card.phase {
            form = form.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .text_size(theme.text.sidebar_row)
                    .child(crate::icons::icon(crate::icons::SHIELD, px(ICON), theme.text_secondary))
                    .child(error.clone()),
            );
        }
        form.child(answer_stack(
            theme,
            vec![
                self.feedback_button(alert, FeedbackAnswer::Save, true, cx),
                self.feedback_button(alert, FeedbackAnswer::Cancel, false, cx),
            ],
            Vec::new(),
        ))
    }

    fn feedback_button(
        &self,
        alert: AlertId,
        answer: FeedbackAnswer,
        primary: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let id = ElementId::Name(format!("app-feedback-{alert}-{answer:?}").into());
        let look = if primary { Look::Filled } else { Look::Ghost };
        self.key_ring(CardId::Feedback(alert), &KeyStop::Feedback(answer), look.element(id, theme, answer.label()))
            .child(answer.label())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.answer_feedback(alert, answer, window, cx);
                }),
            )
    }

    /// A feedback card's answer, into Rust state (never a host event).
    /// Dropped, like a surface's, until the card is armed and the window
    /// active. [Save Report] is the only path that writes a report.
    fn answer_feedback(
        &mut self,
        alert: AlertId,
        answer: FeedbackAnswer,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let answers = self.surfaces_ui.borrow().feedback_fields.get(&alert).map(|f| {
            (f.trying.read(cx).value().to_string(), f.expected.read(cx).value().to_string())
        });
        self.settle_feedback(alert, answer, answers, window, cx);
    }

    /// [`Self::answer_feedback`] with the two answers in hand (`None` when
    /// the form has no fields): the one path a feedback answer takes, from
    /// these cards or from a chrome drawing them.
    pub(super) fn settle_feedback(
        &mut self,
        alert: AlertId,
        answer: FeedbackAnswer,
        answers: Option<(String, String)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let key = CardId::Feedback(alert);
        if !window.is_window_active() || !self.surfaces_ui.borrow().armed(key, Instant::now()) {
            return;
        }
        match answer {
            FeedbackAnswer::Save => {
                let Some((trying, expected)) = answers else {
                    return;
                };
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_millis());
                BROWSER.with(|browser| {
                    browser.borrow_mut().extension_refusals.save(alert, &trying, &expected, now_ms)
                });
            }
            FeedbackAnswer::Cancel | FeedbackAnswer::Done => {
                self.state.borrow_mut().settle_extension_alert(alert);
            }
        }
        cx.notify();
    }

    /// Chromium decided this request should not interrupt (abusive or
    /// unwanted-by-signal origins): a one-line card that opens into the full
    /// card on click.
    fn render_quiet_permission(
        &self,
        id: SurfaceId,
        prompt: &PermissionPrompt,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let (glyph, label) = prompt
            .requests
            .first()
            .map(request_line)
            .unwrap_or((crate::icons::SHIELD, String::from("Use a permission")));
        let line = format!("{} asked to {}", prompt.origin, label.to_lowercase());
        self.key_ring(id, &KeyStop::Expand, self.surface_card_shell(id, "quiet-permission", line.clone()))
            // The whole card is the button that opens it.
            .role(gpui::Role::Button)
            .aria_expanded(false)
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .text_color(theme.text_secondary)
                    .child(crate::icons::icon(glyph, px(ICON), theme.text_secondary))
                    // min_w_0 lets a long origin wrap instead of shoving the
                    // chevron through the card's edge.
                    .child(div().flex_1().min_w_0().child(line))
                    .child(crate::icons::icon(crate::icons::CHEVRON_DOWN, px(ICON), theme.text_muted).flex_none()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.surfaces_ui.borrow_mut().expand(id);
                    cx.notify();
                }),
            )
    }
}

/// How a card answer looks: the one filled primary, a ghost beside it, or
/// a quiet text action beneath the pair.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Filled,
    Ghost,
    Quiet,
}

impl Look {
    fn element(self, id: ElementId, theme: &Theme, label: impl Into<SharedString>) -> Stateful<Div> {
        let element = match self {
            Look::Filled => components::primary_button(id, theme, true),
            Look::Ghost => components::secondary_button(id, theme, true),
            Look::Quiet => div()
                .id(id)
                .flex()
                .items_center()
                .gap(theme.space.xs)
                .text_size(theme.text.sidebar_row)
                .text_color(theme.text_secondary)
                .hover(|style| style.text_color(theme.text_primary))
                .cursor_pointer(),
        };
        element.role(gpui::Role::Button).aria_label(label)
    }
}

/// Web Bluetooth's signal strength: four bars, `level` (0..=4) of them lit.
fn signal_bars(level: u8, theme: &Theme) -> Div {
    let mut bars = div().flex_none().flex().items_end().gap(px(1.5)).h(px(ICON));
    for bar in 0..4u8 {
        bars = bars.child(
            div()
                .w(px(2.5))
                .h(px(4.0 + 3.0 * f32::from(bar)))
                .rounded_full()
                .bg(if bar < level { theme.text_secondary } else { theme.surface_active }),
        );
    }
    bars
}

/// A card's answers: a pair side by side with the primary trailing (the
/// macOS order), a lone button full width, the quiet actions centred
/// beneath. Never three full-width buttons.
fn answer_stack(theme: &Theme, pair: Vec<Stateful<Div>>, quiet: Vec<Stateful<Div>>) -> Div {
    let row = pair.len() == 2;
    let pair = div()
        .flex()
        .gap(theme.space.sm)
        .map(|stack| if row { stack.flex_row_reverse() } else { stack.flex_col() })
        .children(pair.into_iter().map(|button| button.when(row, |b| b.flex_1())));
    div()
        .flex()
        .flex_col()
        .gap(theme.space.md)
        .child(pair)
        .when(!quiet.is_empty(), |stack| stack.child(div().flex().justify_center().gap(theme.space.lg).children(quiet)))
}

/// A card's text field: the quiet well, in the card's own type size (the
/// component's default is a step larger and padded twice).
fn card_field(theme: &Theme, input: &Entity<InputState>) -> Div {
    div()
        .h(px(components::BUTTON_HEIGHT))
        .px(theme.space.sm)
        .rounded(theme.radius.md)
        .bg(theme.surface_hover)
        .flex()
        .items_center()
        // A click in the field focuses it; it must not reach the root's
        // outside-click release.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .text_size(px(TEXT))
                .px_0()
                .w_full(),
        )
}

/// A card's secondary line: small and muted.
fn small_muted(theme: &Theme, text: impl IntoElement) -> Div {
    div().text_size(theme.text.sidebar_row).text_color(theme.text_muted).child(text)
}

/// A card's heading after a leading icon.
fn icon_title(theme: &Theme, icon: impl IntoElement, title: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(theme.space.sm)
        .child(icon)
        .child(div().flex_1().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cards sit inside their pane's page: never over a DevTools card docked
    /// left of the page, nor over one docked right of the trailing pane.
    #[test]
    fn card_columns_stay_inside_their_pane_page() {
        use crate::devtools_dock::{DevToolsDock, DockSide, PaneFacts, page_layout};
        let island = (240, 44, 1200, 848);
        let inside = |pane, layout: &crate::devtools_dock::PaneLayout, panes| {
            let (left, _, width) = card_column(pane, panes);
            assert!(width > 0.0);
            assert!(left >= layout.page_x as f32, "{pane:?} starts before its page");
            assert!(left + width <= (layout.page_x + layout.page_w) as f32, "{pane:?} ends past its page");
        };
        let left_dock = DevToolsDock { side: DockSide::Left, width: 480.0, height: 320.0 };
        let single = PaneFacts { split_ratio: None, devtools: [true, false] };
        let panes = page_layout(island, single, left_dock);
        inside(Pane::Leading, &panes[0], &panes);
        inside(Pane::Trailing, &panes[0], &panes);

        let right_dock = DevToolsDock { side: DockSide::Right, ..left_dock };
        let split = PaneFacts { split_ratio: Some(0.5), devtools: [false, true] };
        let panes = page_layout(island, split, right_dock);
        inside(Pane::Leading, &panes[0], &panes);
        inside(Pane::Trailing, &panes[1], &panes);
    }

    #[test]
    fn a_card_arms_only_after_the_delay() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        ui.reconcile(&[prompt_surface(7, Pane::Leading, false)], t0);
        assert!(!ui.armed(SurfaceId(7), t0));
        assert!(!ui.armed(SurfaceId(7), t0 + ARM_DELAY - Duration::from_millis(1)));
        assert!(ui.armed(SurfaceId(7), t0 + ARM_DELAY));
        assert!(!ui.armed(SurfaceId(8), t0 + ARM_DELAY), "unknown ids never arm");
    }

    #[test]
    fn a_surface_that_leaves_and_returns_rearms() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        ui.reconcile(&[prompt_surface(7, Pane::Leading, false)], t0);
        ui.expanded.insert(SurfaceId(7));
        let later = t0 + ARM_DELAY * 4;
        ui.reconcile(&[], later);
        assert!(ui.expanded.is_empty());
        ui.reconcile(&[prompt_surface(7, Pane::Leading, false)], later);
        assert!(!ui.armed(SurfaceId(7), later));
    }

    fn chooser(keys: &[u64]) -> DeviceChooser {
        DeviceChooser {
            title: "example.com wants to connect".into(),
            options: keys
                .iter()
                .map(|&key| ChooserOption {
                    key,
                    label: format!("device {key}"),
                    connected: false,
                    paired: false,
                    signal: None,
                })
                .collect(),
            empty_text: "No devices found".into(),
            ok_label: "Connect".into(),
            cancel_label: "Cancel".into(),
            multiple: false,
            choosable: true,
            ok_without_choice: false,
            rescan: true,
            searching: false,
            adapter: ChooserAdapter::Ready,
        }
    }

    fn chooser_surface(id: u64, chooser: DeviceChooser) -> Surface {
        Surface { id: SurfaceId(id), pane: Pane::Leading, facts: SurfaceFacts::DeviceChooser(chooser) }
    }

    #[test]
    fn a_vanished_device_leaves_the_selection() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        let id = SurfaceId(3);
        ui.reconcile(&[chooser_surface(3, chooser(&[10, 11]))], t0);
        ui.toggle_option(id, 11, false);
        assert_eq!(ui.selection(id), [11]);
        ui.reconcile(&[chooser_surface(3, chooser(&[10, 12]))], t0);
        assert!(ui.selection(id).is_empty(), "a selection never outlives its device");
        assert_eq!(chooser_answer(&chooser(&[10, 12]), ui.selection(id)), None);
    }

    #[test]
    fn single_choice_replaces_and_multiple_toggles() {
        let mut ui = SurfacesUi::default();
        let id = SurfaceId(3);
        ui.toggle_option(id, 1, false);
        ui.toggle_option(id, 2, false);
        assert_eq!(ui.selection(id), [2]);
        ui.toggle_option(id, 2, false);
        assert!(ui.selection(id).is_empty());
        ui.toggle_option(id, 1, true);
        ui.toggle_option(id, 2, true);
        assert_eq!(ui.selection(id), [1, 2]);
    }

    #[test]
    fn the_primary_answer_follows_what_the_host_accepts() {
        let mut picker = chooser(&[1, 2]);
        assert_eq!(chooser_answer(&picker, &[]), None);
        assert_eq!(chooser_answer(&picker, &[2]), Some((SurfaceAction::Choose, vec![2])));
        picker.searching = true;
        assert_eq!(
            chooser_answer(&picker, &[2]),
            Some((SurfaceAction::Choose, vec![2])),
            "a running scan does not close the choice (as stock)"
        );
        picker.searching = false;
        picker.adapter = ChooserAdapter::Off(Default::default());
        assert_eq!(chooser_answer(&picker, &[2]), None);
        let mut scan = chooser(&[1]);
        scan.choosable = false;
        scan.ok_without_choice = true;
        assert_eq!(chooser_answer(&scan, &[1]), Some((SurfaceAction::Allow, vec![])));
    }

    fn find(text: &str, text_serial: u64, focus_serial: u64) -> Find {
        Find { text: text.into(), text_serial, focus_serial, result: None, final_update: false }
    }

    #[test]
    fn a_find_field_takes_chromiums_text_only_when_chromium_replaces_it() {
        let mut seen = FindSeen::default();
        // A new card takes Chromium's text, and focus only when asked.
        assert_eq!(
            seen.follow(&find("apple", 3, 1)),
            FindSync { text: Some("apple".into()), focus: true }
        );
        // The user typed: Chromium's facts follow with the same serial, and
        // the field (which already says so) is left alone.
        assert_eq!(seen.follow(&find("apples", 3, 1)), FindSync { text: None, focus: false });
        // Chromium replaced the text (the macOS find pasteboard).
        assert_eq!(
            seen.follow(&find("pear", 4, 1)),
            FindSync { text: Some("pear".into()), focus: false }
        );
        // Cmd+F again.
        assert_eq!(seen.follow(&find("pear", 4, 2)), FindSync { text: None, focus: true });
    }

    #[test]
    fn a_find_card_that_returns_unasked_does_not_take_the_keyboard() {
        let mut seen = FindSeen::default();
        assert_eq!(
            seen.follow(&find("apple", 9, 0)),
            FindSync { text: Some("apple".into()), focus: false }
        );
    }

    #[test]
    fn kinds_without_copy_show_chromiums_name() {
        let request = PermissionRequest {
            kind: PermissionKind::ProtocolHandler,
            chromium_name: "Open mailto links".into(),
        };
        assert_eq!(request_line(&request).1, "Open mailto links");
        let camera = PermissionRequest {
            kind: PermissionKind::Camera,
            chromium_name: "ignored".into(),
        };
        assert_eq!(request_line(&camera).1, "Use your camera");
    }

    fn prompt_surface(id: u64, pane: Pane, quiet: bool) -> Surface {
        Surface {
            id: SurfaceId(id),
            pane,
            facts: SurfaceFacts::Permission(PermissionPrompt {
                origin: "meet.example.com".into(),
                embedding_origin: None,
                requests: vec![],
                allow_once_available: false,
                quiet,
            }),
        }
    }

    fn stop(action: SurfaceAction) -> KeyStop {
        KeyStop::Answer(action, Vec::new())
    }

    #[test]
    fn a_card_takes_the_keyboard_only_when_asked() {
        let mut ui = SurfacesUi::default();
        let live = [prompt_surface(1, Pane::Leading, false)];
        ui.reconcile(&live, Instant::now());
        assert_eq!(ui.key_cursor, None, "no card takes the keyboard by itself");
        assert!(ui.focus_first(&live));
        assert_eq!(
            ui.key_cursor,
            Some(KeyCursor { id: SurfaceId(1).into(), stop: stop(SurfaceAction::Allow) })
        );
    }

    #[test]
    fn nothing_takes_the_keyboard_without_a_card_that_has_controls() {
        let mut ui = SurfacesUi::default();
        assert!(!ui.focus_first(&[]));
        let find = Surface {
            id: SurfaceId(2),
            pane: Pane::Leading,
            facts: SurfaceFacts::Find(find("", 0, 0)),
        };
        assert!(!ui.focus_first(&[find]), "a find card's keyboard path is its field");
        assert_eq!(ui.key_cursor, None);
    }

    #[test]
    fn a_cards_stops_follow_its_controls_and_end_at_the_corner_x() {
        let ui = SurfacesUi::default();
        assert_eq!(
            key_stops(&prompt_surface(1, Pane::Leading, false), &ui),
            vec![stop(SurfaceAction::Allow), stop(SurfaceAction::Deny), stop(SurfaceAction::Dismiss)]
        );
        assert_eq!(key_stops(&prompt_surface(1, Pane::Leading, true), &ui), vec![KeyStop::Expand]);
    }

    #[test]
    fn tab_crosses_cards_in_render_order_and_wraps() {
        let mut ui = SurfacesUi::default();
        // The trailing card is listed first; the leading pane's column still
        // comes first, as the cards render.
        let live = [prompt_surface(2, Pane::Trailing, true), prompt_surface(1, Pane::Leading, true)];
        ui.reconcile(&live, Instant::now());
        assert!(ui.focus_first(&live));
        assert_eq!(ui.key_cursor.as_ref().map(|c| c.id), Some(CardId::Surface(SurfaceId(1))));
        ui.step(&live, true);
        assert_eq!(ui.key_cursor.as_ref().map(|c| c.id), Some(CardId::Surface(SurfaceId(2))));
        ui.step(&live, true);
        assert_eq!(ui.key_cursor.as_ref().map(|c| c.id), Some(CardId::Surface(SurfaceId(1))), "wraps");
        ui.step(&live, false);
        assert_eq!(ui.key_cursor.as_ref().map(|c| c.id), Some(CardId::Surface(SurfaceId(2))), "back wraps");
    }

    #[test]
    fn an_opened_quiet_card_keeps_the_keyboard_on_its_first_answer() {
        let mut ui = SurfacesUi::default();
        let live = [prompt_surface(1, Pane::Leading, true)];
        let t0 = Instant::now();
        ui.reconcile(&live, t0);
        assert!(ui.focus_first(&live));
        ui.expanded.insert(SurfaceId(1));
        assert!(!ui.reconcile(&live, t0));
        assert_eq!(
            ui.key_cursor,
            Some(KeyCursor { id: SurfaceId(1).into(), stop: stop(SurfaceAction::Allow) })
        );
    }

    #[test]
    fn a_card_that_goes_away_releases_the_keyboard() {
        let mut ui = SurfacesUi::default();
        let both = [prompt_surface(1, Pane::Leading, false), prompt_surface(2, Pane::Leading, false)];
        let t0 = Instant::now();
        ui.reconcile(&both, t0);
        assert!(ui.focus_first(&both));
        // The card under the cursor is answered; the next one must not
        // inherit an Enter meant for it.
        assert!(ui.reconcile(&both[1..], t0), "the claim must be re-derived");
        assert_eq!(ui.key_cursor, None);
    }

    #[test]
    fn a_closed_chip_offers_only_to_open() {
        let ui = SurfacesUi::default();
        let chip = Surface {
            id: SurfaceId(6),
            pane: Pane::Leading,
            facts: SurfaceFacts::ContentChip(ContentChip {
                tooltip: "Pop-ups blocked".into(),
                bubble: None,
            }),
        };
        let stops = key_stops(&chip, &ui);
        assert_eq!(stops, vec![KeyStop::Answer(SurfaceAction::Open, Vec::new())]);
        assert_eq!(escape_answer(&stops), None);
    }

    fn open_chip(modifiable: bool) -> Surface {
        Surface {
            id: SurfaceId(6),
            pane: Pane::Leading,
            facts: SurfaceFacts::ContentChip(ContentChip {
                tooltip: "Pop-ups blocked".into(),
                bubble: Some(crate::surfaces::ChipBubble {
                    title: "Pop-ups blocked:".into(),
                    message: None,
                    entries: vec![crate::surfaces::ChipEntry { key: 3, title: "popup.test".into() }],
                    choice: Some(crate::surfaces::ChipChoice {
                        allow_label: "Always allow".into(),
                        block_label: "Continue blocking".into(),
                        allow_selected: false,
                        modifiable,
                    }),
                    manage: Some("Manage".into()),
                    done: Some("Done".into()),
                }),
            }),
        }
    }

    #[test]
    fn an_open_chip_offers_its_bubble_and_escape_closes_it() {
        let ui = SurfacesUi::default();
        let stops = key_stops(&open_chip(true), &ui);
        assert_eq!(
            stops,
            vec![
                KeyStop::Answer(SurfaceAction::Close, Vec::new()),
                KeyStop::Answer(SurfaceAction::Choose, vec![3]),
                KeyStop::Answer(SurfaceAction::Allow, Vec::new()),
                KeyStop::Answer(SurfaceAction::Deny, Vec::new()),
                KeyStop::Answer(SurfaceAction::OpenSettings, Vec::new()),
                KeyStop::Answer(SurfaceAction::Done, Vec::new()),
            ]
        );
        assert_eq!(escape_answer(&stops), Some(SurfaceAction::Close));
        // A card that can be dismissed is dismissed.
        assert_eq!(
            escape_answer(&[
                KeyStop::Answer(SurfaceAction::Allow, Vec::new()),
                KeyStop::Answer(SurfaceAction::Dismiss, Vec::new()),
            ]),
            Some(SurfaceAction::Dismiss)
        );
    }

    #[test]
    fn under_policy_a_chip_offers_no_radio() {
        let ui = SurfacesUi::default();
        assert!(!key_stops(&open_chip(false), &ui).iter().any(|stop| matches!(
            stop,
            KeyStop::Answer(SurfaceAction::Allow | SurfaceAction::Deny, _)
        )));
    }

    #[test]
    fn a_sad_tab_offers_its_link_and_reload_and_no_corner_x() {
        let ui = SurfacesUi::default();
        let sad = Surface {
            id: SurfaceId(5),
            pane: Pane::Leading,
            facts: SurfaceFacts::SadTab(SadTab {
                title: "Aw, Snap!".into(),
                message: "Something went wrong.".into(),
                advice: Vec::new(),
                error_code: "Error code: 5".into(),
                button_label: "Reload".into(),
                link: "Learn more".into(),
            }),
        };
        assert_eq!(
            key_stops(&sad, &ui),
            vec![
                KeyStop::Answer(SurfaceAction::FollowLink, Vec::new()),
                KeyStop::Answer(SurfaceAction::Allow, Vec::new()),
            ]
        );
    }

    fn feedback_card(alert: AlertId, phase: AlertPhase) -> FeedbackCard {
        FeedbackCard {
            alert,
            extension_name: "Tab Saver".into(),
            context: "Tangent 0.9.0".into(),
            phase,
        }
    }

    fn app(alert: AlertId) -> CardId {
        CardId::Feedback(alert)
    }

    #[test]
    fn an_app_card_leads_the_keyboard_order() {
        let mut ui = SurfacesUi::default();
        let live = [prompt_surface(1, Pane::Leading, false)];
        let t0 = Instant::now();
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Form)], t0);
        ui.reconcile(&live, t0);
        assert!(ui.focus_first(&live));
        assert_eq!(
            ui.key_cursor,
            Some(KeyCursor { id: app(4), stop: KeyStop::Feedback(FeedbackAnswer::Save) })
        );
        ui.step(&live, true);
        assert_eq!(
            ui.key_cursor,
            Some(KeyCursor { id: app(4), stop: KeyStop::Feedback(FeedbackAnswer::Cancel) })
        );
        ui.step(&live, true);
        assert_eq!(ui.key_cursor.as_ref().map(|c| c.id), Some(CardId::Surface(SurfaceId(1))));
        assert_eq!(
            feedback_escape(&card_stops(app(4), &live, &ui)),
            Some(FeedbackAnswer::Cancel),
            "Escape on the form cancels it"
        );
    }

    #[test]
    fn a_saved_feedback_card_rearms_and_offers_only_done() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Form)], t0);
        ui.reconcile(&[], t0);
        assert!(!ui.armed(app(4), t0));
        let t1 = t0 + ARM_DELAY;
        assert!(ui.armed(app(4), t1));
        // The same render again does not re-arm it.
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::SaveFailed("blank".into()))], t1);
        assert!(ui.armed(app(4), t1));
        // Saved: [Done] lands where [Save Report] was, so it re-arms.
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Saved("/x.json".into()))], t1);
        ui.reconcile(&[], t1);
        assert!(!ui.armed(app(4), t1));
        assert!(ui.armed(app(4), t1 + ARM_DELAY));
        let stops = card_stops(app(4), &[], &ui);
        assert_eq!(stops, vec![KeyStop::Feedback(FeedbackAnswer::Done)]);
        assert_eq!(feedback_escape(&stops), Some(FeedbackAnswer::Done));
    }

    #[test]
    fn a_settled_feedback_card_releases_the_keyboard_and_its_arming() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Form)], t0);
        ui.reconcile(&[], t0);
        assert!(ui.focus_first(&[]));
        ui.set_app_cards(Vec::new(), t0);
        assert!(ui.reconcile(&[], t0), "the claim must be re-derived");
        assert_eq!(ui.key_cursor, None);
        assert!(ui.shown_at.is_empty());
        assert!(ui.first_seen.is_empty());
    }

    #[test]
    fn re_arming_a_card_on_screen_never_replays_its_arrival() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now() - ARM_DELAY * 4;
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Form)], t0);
        let quiet = SurfaceId(9);
        ui.reconcile(&[], t0);
        ui.first_seen.insert(quiet.into(), t0);
        ui.expand(quiet);
        assert_eq!(ui.first_seen.get(&CardId::from(quiet)), Some(&t0), "expand re-arms only");
        assert_eq!(ui.arrival(quiet, false), 1.0);
        ui.set_app_cards(vec![feedback_card(4, AlertPhase::Saved("/x.json".into()))], Instant::now());
        ui.reconcile(&[], Instant::now());
        assert_eq!(ui.arrival(app(4), false), 1.0, "a form turning saved stays landed");
    }

    #[test]
    fn a_held_download_offers_no_corner_x_to_the_keyboard() {
        let ui = SurfacesUi::default();
        let warning = Surface {
            id: SurfaceId(3),
            pane: Pane::Leading,
            facts: SurfaceFacts::DownloadWarning(crate::surfaces::DownloadWarning {
                file_name: "x.sh".into(),
                summary: "dangerous".into(),
                detail: None,
                actions: vec![crate::surfaces::SurfaceButton {
                    key: 4,
                    label: "Delete".into(),
                    prominent: true,
                }],
            }),
        };
        assert_eq!(
            key_stops(&warning, &ui),
            vec![KeyStop::Answer(SurfaceAction::Choose, vec![4])]
        );
    }
}
