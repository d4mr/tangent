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
//! ([`CardId::Feedback`], an extension refusal's feedback form, and
//! [`CardId::Crash`]). They lead the leading pane's column and its keyboard
//! order and share the cards' shell, arming and keyboard path. A feedback
//! form answers into Rust state (`BROWSER`, the window's own state), never
//! as a host event; the crash card's answer is the host's to carry out.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::*;
use crate::extension_refusals::{AlertId, AlertPhase};
use crate::host_event::{DragZone, HostEvent};
use crate::state::CrashReports;
use crate::surfaces::{
    ChooserAdapter, Credentials, DeviceChooser, Pane, PermissionKind, PermissionRequest, Surface,
    SurfaceAction, SurfaceFacts, SurfaceId,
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

/// Which card: one the host's surface list projects, or one Tangent raises
/// itself, whose answers go to Rust state and never to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum CardId {
    Surface(SurfaceId),
    /// An extension refusal's feedback form.
    Feedback(AlertId),
    /// Tangent quit unexpectedly: may the report be sent?
    Crash,
}

/// The crash card's three answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CrashAnswer {
    /// These reports and no later one.
    Send,
    /// These, and every later one without asking.
    Always,
    /// None of them, and they are deleted.
    NotNow,
}

impl CrashAnswer {
    const ALL: [Self; 3] = [Self::NotNow, Self::Send, Self::Always];

    pub(crate) fn label(self, crashes: u32) -> &'static str {
        match self {
            Self::Send if crashes > 1 => "Send Reports",
            Self::Send => "Send Report",
            Self::Always => "Always Send",
            Self::NotNow => "Not Now",
        }
    }

    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Always => "always",
            Self::NotNow => "not_now",
        }
    }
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
    /// The crash card, above them; set every render.
    crash: Option<CrashReports>,
    /// The asking feedback cards, whose answer fields are keyboard stops.
    feedback_fields: HashSet<AlertId>,
    /// Quiet surfaces the user opened into full cards.
    expanded: HashSet<SurfaceId>,
    /// Each device chooser's selected option keys, pruned every render to
    /// the options still listed: what looks selected is what gets sent.
    selected: HashMap<SurfaceId, Vec<u64>>,
    last_sent: Option<Vec<DragZone>>,
    /// The live auth cards, whose fields are keyboard stops.
    auth_fields: HashSet<SurfaceId>,
    /// A card's text field in the chrome has the keyboard, as the chrome
    /// last reported ([`BrowserFrame::card_field_focused_in_chrome`]).
    field_focused: bool,
    /// Whether the cards hold the keyboard (a card's field is focused, or
    /// the keyboard cursor is set).
    keys_claimed: bool,
    /// The control the keyboard is on, while the cards hold it through the
    /// "focus inactive dialog" command.
    key_cursor: Option<KeyCursor>,
}

/// What the cards' presentation holds that a chrome drawing them shows:
/// the quiet cards the user opened, each chooser's selection and the
/// window's feedback cards (Tangent's own, above the leading column's). The
/// arming clock stays here: a drawn card's answers come back through
/// [`BrowserFrame::answer_surface`], which holds them until armed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PromptFacts {
    pub expanded: Vec<SurfaceId>,
    pub selected: Vec<(SurfaceId, Vec<u64>)>,
    pub feedback: Vec<FeedbackCard>,
    pub crash: Option<CrashReports>,
}

impl PromptFacts {
    pub(crate) fn expanded(&self, id: SurfaceId) -> bool {
        self.expanded.contains(&id)
    }

    pub(crate) fn selection(&self, id: SurfaceId) -> &[u64] {
        self.selected
            .iter()
            .find(|(card, _)| *card == id)
            .map_or(&[], |(_, keys)| keys.as_slice())
    }
}

/// Publish the cards the chrome shows as the window's input claims, on change.
pub(crate) fn publish_claims(
    cell: &Rc<RefCell<SurfacesUi>>,
    bridge: &HostBridge,
    rects: Vec<[f32; 4]>,
) {
    let zones: Vec<DragZone> = rects
        .into_iter()
        .map(|[x, y, w, h]| DragZone { x, y, w, h })
        .collect();
    let changed = {
        let Ok(mut ui) = cell.try_borrow_mut() else {
            return;
        };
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
    pub(crate) fn prompt_facts(&self) -> PromptFacts {
        let mut expanded: Vec<SurfaceId> = self.expanded.iter().copied().collect();
        expanded.sort_by_key(|id| id.0);
        let mut selected: Vec<(SurfaceId, Vec<u64>)> = self
            .selected
            .iter()
            .map(|(id, keys)| (*id, keys.clone()))
            .collect();
        selected.sort_by_key(|(id, _)| id.0);
        PromptFacts {
            expanded,
            selected,
            feedback: self.app_cards.clone(),
            crash: self.crash,
        }
    }

    /// Opens a quiet card.
    pub(crate) fn expand_from_chrome(&mut self, id: SurfaceId) {
        self.expand(id);
    }

    /// A press on a chooser's option.
    pub(crate) fn toggle_from_chrome(&mut self, id: SurfaceId, key: u64, multiple: bool) {
        self.toggle_option(id, key, multiple);
    }

    /// Opens a quiet card; it re-arms, as a card first shown.
    fn expand(&mut self, id: SurfaceId) {
        if self.expanded.insert(id) {
            self.shown_at.insert(id.into(), Instant::now());
        }
    }

    /// Prunes presentation state to the live surfaces. Returns whether an auth
    /// or feedback card's fields went away (focus may have gone with them).
    fn reconcile(&mut self, live: &[Surface], now: Instant) -> bool {
        let app_cards = &self.app_cards;
        let crash = self.crash.is_some();
        let showing = |id: &CardId| match id {
            CardId::Surface(id) => live.iter().any(|s| s.id == *id),
            CardId::Feedback(alert) => app_cards.iter().any(|card| card.alert == *alert),
            CardId::Crash => crash,
        };
        self.shown_at.retain(|id, _| showing(id));
        self.first_seen.retain(|id, _| showing(id));
        self.expanded.retain(|id| live.iter().any(|s| s.id == *id));
        let fields_before = self.auth_fields.len() + self.feedback_fields.len();
        self.feedback_fields.retain(|alert| {
            app_cards
                .iter()
                .any(|card| card.alert == *alert && card.asking())
        });
        self.auth_fields.retain(|id| {
            live.iter()
                .any(|s| s.id == *id && matches!(s.facts, SurfaceFacts::HttpAuth(_)))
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
        if crash {
            self.shown_at.entry(CardId::Crash).or_insert(now);
            self.first_seen.entry(CardId::Crash).or_insert(now);
        }
        let cursor_lost = self.revalidate_cursor(live);
        self.auth_fields.len() + self.feedback_fields.len() != fields_before || cursor_lost
    }

    /// Takes this render's app cards, before [`Self::reconcile`]. A new card
    /// arms from now, and so does one whose buttons changed (the form became
    /// "saved"): [Done] appears where [Save Report] was clicked.
    fn set_app_cards(&mut self, cards: Vec<FeedbackCard>, now: Instant) {
        for card in &cards {
            let saved = |card: &FeedbackCard| matches!(card.phase, AlertPhase::Saved(_));
            let was_saved = self
                .app_cards
                .iter()
                .find(|old| old.alert == card.alert)
                .map(saved);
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
            stops.into_iter().next().map(|stop| KeyCursor {
                id: cursor.id,
                stop,
            })
        };
        self.key_cursor.is_none()
    }

    /// Puts the keyboard cursor on the first card's first control. Returns
    /// false, and sets nothing, when no card takes the keyboard.
    fn focus_first(&mut self, live: &[Surface]) -> bool {
        self.key_cursor = key_order(live, self).into_iter().next();
        self.key_cursor.is_some()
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

    fn armed(&self, id: impl Into<CardId>, now: Instant) -> bool {
        self.shown_at
            .get(&id.into())
            .is_some_and(|shown| now.saturating_duration_since(*shown) >= ARM_DELAY)
    }
}

/// Tangent's copy and glyph for a permission. `None` for kinds without copy
/// yet: those render Chromium's localized name under the generic glyph.
fn permission_copy(kind: PermissionKind) -> Option<(&'static str, &'static str)> {
    use crate::icons::{BELL, CAMERA, CLIPBOARD, MAP_PIN, MIC, SHIELD};
    use PermissionKind::*;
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
pub(super) fn chooser_answer(
    chooser: &DeviceChooser,
    selected: &[u64],
) -> Option<(SurfaceAction, Vec<u64>)> {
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
    /// The crash card's button.
    Crash(CrashAnswer),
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
        SurfaceFacts::Permission(prompt) => prompt
            .actions()
            .into_iter()
            .map(answer)
            .chain([dismiss])
            .collect(),
        SurfaceFacts::ExtensionInstall(prompt) => prompt
            .actions()
            .into_iter()
            .map(answer)
            .chain([dismiss])
            .collect(),
        SurfaceFacts::FedCm(sign_in) => sign_in
            .keys()
            .into_iter()
            .map(choose)
            .chain([dismiss])
            .collect(),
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
            let mut stops: Vec<KeyStop> =
                auth.saved.iter().map(|saved| choose(saved.key)).collect();
            if ui.auth_fields.contains(&surface.id) {
                stops.extend([KeyStop::AuthField(0), KeyStop::AuthField(1)]);
            }
            stops.extend([KeyStop::SignIn, answer(SurfaceAction::Deny), dismiss]);
            stops
        }
        // A held download has no "decide later": no corner X to reach.
        SurfaceFacts::DownloadWarning(warning) => warning
            .actions
            .iter()
            .map(|action| choose(action.key))
            .collect(),
        SurfaceFacts::InfoBar(infobar) => {
            let mut stops = Vec::new();
            if infobar.link.is_some() {
                stops.push(answer(SurfaceAction::FollowLink));
            }
            stops.extend(
                infobar
                    .buttons()
                    .into_iter()
                    .map(|(action, _)| answer(action)),
            );
            if infobar.closeable {
                stops.push(dismiss);
            }
            stops
        }
        SurfaceFacts::AddressSave(_) => {
            vec![
                dismiss,
                answer(SurfaceAction::Deny),
                answer(SurfaceAction::Allow),
            ]
        }
        SurfaceFacts::PasswordSave(prompt) => prompt
            .actions
            .iter()
            .map(|action| choose(action.key))
            .chain([dismiss])
            .collect(),
        // The page's own controls: no corner X, as the stock page has none.
        SurfaceFacts::SadTab(_) => {
            vec![
                answer(SurfaceAction::FollowLink),
                answer(SurfaceAction::Allow),
            ]
        }
        SurfaceFacts::ContentChip(chip) => match &chip.bubble {
            None => vec![answer(SurfaceAction::Open)],
            Some(bubble) => {
                let mut stops = vec![answer(SurfaceAction::Close)];
                stops.extend(bubble.entries.iter().map(|entry| choose(entry.key)));
                if bubble
                    .choice
                    .as_ref()
                    .is_some_and(|choice| choice.modifiable)
                {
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
    if ui.feedback_fields.contains(&card.alert) {
        stops.extend([KeyStop::FeedbackField(0), KeyStop::FeedbackField(1)]);
    }
    stops.extend([
        KeyStop::Feedback(FeedbackAnswer::Save),
        KeyStop::Feedback(FeedbackAnswer::Cancel),
    ]);
    stops
}

/// One card's keyboard stops; none for a card that is gone.
fn card_stops(id: CardId, live: &[Surface], ui: &SurfacesUi) -> Vec<KeyStop> {
    match id {
        CardId::Surface(id) => live
            .iter()
            .find(|s| s.id == id)
            .map(|s| key_stops(s, ui))
            .unwrap_or_default(),
        CardId::Feedback(alert) => ui
            .app_cards
            .iter()
            .find(|card| card.alert == alert)
            .map(|card| feedback_stops(card, ui))
            .unwrap_or_default(),
        CardId::Crash => crash_stops(ui),
    }
}

/// The crash card's keyboard stops, in the order its buttons are read.
fn crash_stops(ui: &SurfacesUi) -> Vec<KeyStop> {
    ui.crash
        .iter()
        .flat_map(|_| CrashAnswer::ALL.map(KeyStop::Crash))
        .collect()
}

/// Every keyboard stop of the window's cards, in the order they render: the
/// leading pane's column (app cards first), then the trailing pane's.
fn key_order(live: &[Surface], ui: &SurfacesUi) -> Vec<KeyCursor> {
    let app = ui.app_cards.iter().flat_map(|card| {
        feedback_stops(card, ui).into_iter().map(|stop| KeyCursor {
            id: card.key(),
            stop,
        })
    });
    let surfaces = [Pane::Leading, Pane::Trailing, Pane::Third, Pane::Fourth]
        .into_iter()
        .flat_map(|pane| live.iter().filter(move |s| s.pane == pane))
        .flat_map(|surface| {
            key_stops(surface, ui).into_iter().map(|stop| KeyCursor {
                id: surface.id.into(),
                stop,
            })
        });
    let crash = crash_stops(ui).into_iter().map(|stop| KeyCursor {
        id: CardId::Crash,
        stop,
    });
    crash.chain(app).chain(surfaces).collect()
}

/// Where a pane's column of cards sits: `(left, top, width)` in window
/// space. Inside that pane's page in the page layout (its share of a split,
/// beside any docked DevTools), the leading pane's cards hugging its leading
/// edge and the trailing pane's its trailing edge; a single page holds both.
/// A Peek's surfaces are the Peek card's (`render_peek_find_row`).
pub(super) fn card_column(
    pane: Pane,
    panes: &[crate::devtools_dock::PaneLayout; 4],
) -> (f32, f32, f32) {
    let index = match pane {
        Pane::Leading | Pane::Peek => 0,
        Pane::Trailing => 1,
        Pane::Third => 2,
        Pane::Fourth => 3,
    };
    let page = if panes[index].page_w > 0 {
        panes[index]
    } else {
        panes[0]
    };
    let card_w = CARD_W.min(page.page_w as f32 - 2.0 * CARD_INSET).max(0.0);
    let left = if pane == Pane::Trailing {
        (page.page_x + page.page_w) as f32 - CARD_INSET - card_w
    } else {
        page.page_x as f32 + CARD_INSET
    };
    (left, page.page_y as f32 + CARD_INSET, card_w)
}

impl BrowserFrame {
    /// What the frame keeps of the cards it shows: their presentation, and
    /// which of them have fields.
    pub(super) fn sync_surfaces(&self) {
        let surfaces = self.state.borrow().surfaces.clone();
        let now = Instant::now();
        let app_cards = self.feedback_cards();
        let mut ui = self.surfaces_ui.borrow_mut();
        ui.set_app_cards(app_cards.clone(), now);
        ui.crash = self
            .state
            .borrow()
            .browser_settings
            .crash_reports
            .filter(CrashReports::asks);
        let fields_dropped = ui.reconcile(&surfaces, now);
        ui.feedback_fields.extend(
            app_cards
                .iter()
                .filter(|card| card.asking())
                .map(|card| card.alert),
        );
        ui.auth_fields.extend(
            surfaces
                .iter()
                .filter(|surface| matches!(surface.facts, SurfaceFacts::HttpAuth(_)))
                .map(|surface| surface.id),
        );
        if fields_dropped && ui.keys_claimed {
            ui.keys_claimed = ui.key_cursor.is_some() || ui.field_focused;
        }
    }

    /// An answer from a card. Dropped (silently: the user just clicks again)
    /// until the card is armed and the window is active.
    pub(super) fn answer_surface(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        choices: Vec<u64>,
    ) {
        self.send_surface_answer(id, action, choices, None);
    }

    /// [`Self::answer_surface`] for every payload: `credentials` exactly for
    /// [`SurfaceAction::SignIn`].
    fn send_surface_answer(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        choices: Vec<u64>,
        credentials: Option<Credentials>,
    ) {
        debug_assert_eq!(action == SurfaceAction::SignIn, credentials.is_some());
        if !self.window_active || !self.surfaces_ui.borrow().armed(id, Instant::now()) {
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
    fn answer_find(&mut self, id: SurfaceId, action: SurfaceAction, query: Option<String>) {
        debug_assert_eq!(action == SurfaceAction::Find, query.is_some());
        if !self.window_active {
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

    /// Whether an auth card's field holds the keyboard.
    pub(super) fn surface_keyboard_claimed(&self) -> bool {
        self.surfaces_ui.borrow().keys_claimed
    }

    /// The host's "focus inactive dialog" command (Cmd+Opt+Shift+A): the
    /// keyboard goes to the first card's first control. With no card that
    /// takes it, nothing happens.
    pub fn focus_surfaces(&mut self) {
        let live = self.state.borrow().surfaces.clone();
        if !self.surfaces_ui.borrow_mut().focus_first(&live) {
            return;
        }
        self.surfaces_ui.borrow_mut().keys_claimed = true;
    }

    /// Credentials typed into a chrome's auth card: answered as this card's
    /// Sign in is (held until armed).
    pub(super) fn sign_in_from_chrome(&mut self, id: SurfaceId, credentials: Credentials) {
        self.send_surface_answer(id, SurfaceAction::SignIn, Vec::new(), Some(credentials));
    }

    /// A chrome's find card: a query, the next or previous match, or its
    /// dismissal, sent as this card's field and buttons send them.
    pub(super) fn find_from_chrome(
        &mut self,
        id: SurfaceId,
        action: SurfaceAction,
        query: Option<String>,
    ) {
        self.answer_find(id, action, query);
    }

    /// Whether a chrome's card field holds the keyboard: the cards' claim,
    /// as a focused field of these cards makes it.
    pub(super) fn card_field_focused_in_chrome(&mut self, focused: bool) {
        let mut ui = self.surfaces_ui.borrow_mut();
        ui.field_focused = focused;
        ui.keys_claimed = focused;
    }

    /// The crash card's answer. The host carries it out and takes the card
    /// from every window; only the host knows whether that worked.
    pub(super) fn answer_crash(&mut self, answer: CrashAnswer) {
        if !self.window_active
            || !self
                .surfaces_ui
                .borrow()
                .armed(CardId::Crash, Instant::now())
        {
            return;
        }
        self.emit(HostEvent::BrowserSettingAction {
            key: "crash_answer".into(),
            value: answer.wire().into(),
        });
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

    /// [`Self::answer_feedback`] with the two answers in hand (`None` when
    /// the form has no fields): the one path a feedback answer takes, from
    /// these cards or from a chrome drawing them.
    pub(super) fn settle_feedback(
        &mut self,
        alert: AlertId,
        answer: FeedbackAnswer,
        answers: Option<(String, String)>,
    ) {
        let key = CardId::Feedback(alert);
        if !self.window_active || !self.surfaces_ui.borrow().armed(key, Instant::now()) {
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
                    browser
                        .borrow_mut()
                        .extension_refusals
                        .save(alert, &trying, &expected, now_ms)
                });
            }
            FeedbackAnswer::Cancel | FeedbackAnswer::Done => {
                self.state.borrow_mut().settle_extension_alert(alert);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surfaces::{ChooserOption, ContentChip, Find, PermissionPrompt, SadTab};

    /// Cards sit inside their pane's page: never over a DevTools card docked
    /// left of the page, nor over one docked right of the trailing pane.
    #[test]
    fn card_columns_stay_inside_their_pane_page() {
        use crate::devtools_dock::{DevToolsDock, DockSide, PaneFacts, page_layout};
        let island = (240, 44, 1200, 848);
        let inside = |pane, layout: &crate::devtools_dock::PaneLayout, panes| {
            let (left, _, width) = card_column(pane, panes);
            assert!(width > 0.0);
            assert!(
                left >= layout.page_x as f32,
                "{pane:?} starts before its page"
            );
            assert!(
                left + width <= (layout.page_x + layout.page_w) as f32,
                "{pane:?} ends past its page"
            );
        };
        let left_dock = DevToolsDock {
            side: DockSide::Left,
            width: 480.0,
            height: 320.0,
        };
        let single = PaneFacts {
            split_ratio: None,
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let panes = page_layout(island, single, left_dock);
        inside(Pane::Leading, &panes[0], &panes);
        inside(Pane::Trailing, &panes[0], &panes);

        let right_dock = DevToolsDock {
            side: DockSide::Right,
            ..left_dock
        };
        let split = PaneFacts {
            split_ratio: Some(0.5),
            pane_count: 2,
            devtools: [false, true, false, false],
            stacked: false,
        };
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
        assert!(
            !ui.armed(SurfaceId(8), t0 + ARM_DELAY),
            "unknown ids never arm"
        );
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
        Surface {
            id: SurfaceId(id),
            pane: Pane::Leading,
            facts: SurfaceFacts::DeviceChooser(chooser),
        }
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
        assert!(
            ui.selection(id).is_empty(),
            "a selection never outlives its device"
        );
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
        assert_eq!(
            chooser_answer(&picker, &[2]),
            Some((SurfaceAction::Choose, vec![2]))
        );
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
        assert_eq!(
            chooser_answer(&scan, &[1]),
            Some((SurfaceAction::Allow, vec![]))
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

    #[test]
    fn the_keyboard_walks_a_sign_in_sheet_as_it_is_drawn() {
        use crate::surfaces::{SignInAccount, SignInState};
        let ui = SurfacesUi::default();
        let sheet = |facts| Surface {
            id: SurfaceId(7),
            pane: Pane::Leading,
            facts: SurfaceFacts::FedCm(facts),
        };
        let mut facts = crate::surfaces::SignIn::sample();
        let keys = |facts: &crate::surfaces::SignIn| -> Vec<KeyStop> {
            key_stops(&sheet(facts.clone()), &ui)
        };
        let choose = |key| KeyStop::Answer(SurfaceAction::Choose, vec![key]);
        assert_eq!(
            keys(&facts),
            [
                choose(1),
                choose(2),
                choose(3),
                stop(SurfaceAction::Dismiss)
            ]
        );
        facts.state = SignInState::Verifying;
        facts.accounts = facts
            .accounts
            .into_iter()
            .take(1)
            .map(|a| SignInAccount { key: 0, ..a })
            .collect();
        facts.others.clear();
        assert_eq!(
            keys(&facts),
            [stop(SurfaceAction::Dismiss)],
            "nothing to choose while it signs in"
        );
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
            Some(KeyCursor {
                id: SurfaceId(1).into(),
                stop: stop(SurfaceAction::Allow)
            })
        );
    }

    fn find(text: &str, text_serial: u64, focus_serial: u64) -> Find {
        Find {
            text: text.into(),
            text_serial,
            focus_serial,
            result: None,
            final_update: false,
        }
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
        assert!(
            !ui.focus_first(&[find]),
            "a find card's keyboard path is its field"
        );
        assert_eq!(ui.key_cursor, None);
    }

    #[test]
    fn a_cards_stops_follow_its_controls_and_end_at_the_corner_x() {
        let ui = SurfacesUi::default();
        assert_eq!(
            key_stops(&prompt_surface(1, Pane::Leading, false), &ui),
            vec![
                stop(SurfaceAction::Allow),
                stop(SurfaceAction::Deny),
                stop(SurfaceAction::Dismiss)
            ]
        );
        assert_eq!(
            key_stops(&prompt_surface(1, Pane::Leading, true), &ui),
            vec![KeyStop::Expand]
        );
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
            Some(KeyCursor {
                id: SurfaceId(1).into(),
                stop: stop(SurfaceAction::Allow)
            })
        );
    }

    #[test]
    fn a_card_that_goes_away_releases_the_keyboard() {
        let mut ui = SurfacesUi::default();
        let both = [
            prompt_surface(1, Pane::Leading, false),
            prompt_surface(2, Pane::Leading, false),
        ];
        let t0 = Instant::now();
        ui.reconcile(&both, t0);
        assert!(ui.focus_first(&both));
        // The card under the cursor is answered; the next one must not
        // inherit an Enter meant for it.
        assert!(ui.reconcile(&both[1..], t0), "the claim must be re-derived");
        assert_eq!(ui.key_cursor, None);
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
                    entries: vec![crate::surfaces::ChipEntry {
                        key: 3,
                        title: "popup.test".into(),
                    }],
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
    fn under_policy_a_chip_offers_no_radio() {
        let ui = SurfacesUi::default();
        assert!(
            !key_stops(&open_chip(false), &ui)
                .iter()
                .any(|stop| matches!(
                    stop,
                    KeyStop::Answer(SurfaceAction::Allow | SurfaceAction::Deny, _)
                ))
        );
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
    fn the_crash_card_leads_the_keyboard_and_arms_like_any_card() {
        let mut ui = SurfacesUi::default();
        let t0 = Instant::now();
        let live = [prompt_surface(7, Pane::Leading, false)];
        ui.crash = Some(CrashReports {
            unanswered: 2,
            ..CrashReports::default()
        });
        ui.reconcile(&live, t0);
        assert!(!ui.armed(CardId::Crash, t0));
        assert!(ui.armed(CardId::Crash, t0 + ARM_DELAY));
        let crash: Vec<_> = CrashAnswer::ALL
            .map(|answer| KeyCursor {
                id: CardId::Crash,
                stop: KeyStop::Crash(answer),
            })
            .into();
        assert_eq!(key_order(&live, &ui)[..3], crash);
        assert_eq!(ui.prompt_facts().crash, ui.crash);
        ui.crash = None;
        ui.reconcile(&live, t0 + ARM_DELAY);
        assert!(
            !ui.armed(CardId::Crash, t0 + ARM_DELAY),
            "answered, it is gone"
        );
        assert!(
            key_order(&live, &ui)
                .iter()
                .all(|cursor| cursor.id != CardId::Crash)
        );
    }

    /// "Always Send" leaves nothing to ask, whatever is unanswered.
    #[test]
    fn the_crash_card_asks_only_while_a_crash_is_unanswered() {
        let reports = |always_send, unanswered| CrashReports {
            always_send,
            unanswered,
            ..CrashReports::default()
        };
        assert!(reports(false, 1).asks());
        assert!(!reports(false, 0).asks());
        assert!(!reports(true, 3).asks());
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
