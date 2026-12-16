//! The catalog `tangent://surfaces` shows beside its prompt cards: every
//! state of the Tangent Account sheet (sign-in, recovery, sync status, the
//! deletion review, devices and sign-out), and the window notices that can
//! be drawn without a window of their own.
//!
//! The account sheet is AppKit's (`tangent_account_sheet_mac.inc`): AppKit
//! lays it out and owns its text, fields and credentials. Its look is the
//! Secant artwork `secant_account.rs` exports into that sheet. These
//! previews draw that same exported artwork, cut as the sheet cuts it, and
//! lay each state out with the sheet's own measures and copy. The copy is
//! held to the native source by a test, so a state that changes there
//! fails here until the preview follows.
//!
//! Nothing here can act. The sheets' fields are drawn wells that take no
//! text, their answers only say what they would have asked, and the real
//! chrome elements shown here run against a host of their own
//! ([`sandbox_host`]): a detached window state with no event callback, so
//! a host event goes nowhere and a root request waits in a queue no root
//! reads.
//!
//! Elements whose keys the overlay looks up anywhere in its tree (the
//! translation panel, the remote-active card) are not shown: a copy here
//! would be taken for the window's own (its Escape, its glass backdrop).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use secant::paint::Fit;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_rebind_notice::RebindModel;
use super::secant_sidebar::{Host, RootRequest};
use crate::state::WindowState;

// --- What the page hands the catalog ----------------------------------------

/// What the catalog takes from the window's theme: the notices that are
/// coloured by it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CatalogFacts {
    pub rebind: RebindModel,
}

/// A sample notice: the words a profile rebind shows.
const REBIND_SAMPLE: &str = "Space moved to Work";

impl CatalogFacts {
    pub(crate) fn capture(theme: &crate::theme::Theme) -> Self {
        Self { rebind: RebindModel::capture(REBIND_SAMPLE.into(), theme) }
    }
}

/// A host of the catalog's own: a window state that belongs to no window
/// and has no event callback. A host event sent through it is dropped and
/// a root request waits in its queue until the catalog reads it.
pub(crate) fn sandbox_host() -> Rc<Host> {
    let state = sandbox_state();
    Host::new(state.clone(), super::HostBridge::for_window(state))
}

/// The sandbox host as the gallery keeps it in its state.
#[derive(Clone)]
pub(crate) struct Sandbox(pub Rc<Host>);

impl Default for Sandbox {
    fn default() -> Self {
        Sandbox(sandbox_host())
    }
}

/// The sandbox's window state: no window, no user data, no callbacks.
fn sandbox_state() -> Rc<RefCell<WindowState>> {
    Rc::new(RefCell::new(WindowState::new(1.0, 1.0, std::ptr::null_mut(), None, None)))
}

/// What a sandboxed press would have asked the root, in words.
pub(crate) fn describe(request: &RootRequest) -> Option<String> {
    match request {
        RootRequest::BrowserSettingAction { key, value } if key == "saved_data_action" => {
            let (_, action) = value.split_once('/')?;
            Some(format!("Autofill · {}", match action {
                "unlock" => "Unlock passwords",
                "manage" => "Open editor",
                _ if action.starts_with("save-address/") => "Save address",
                "close" => "Close",
                "lock" => "Lock",
                _ if action.starts_with("show/") => "Show password",
                _ => action,
            }))
        }
        RootRequest::DismissRebindNotice => Some("Dismiss notice".into()),
        _ => None,
    }
}

/// One preview in a section: its heading, what it shows, and about how
/// tall it stands (to share the cells among columns evenly).
pub(crate) struct Cell {
    pub name: String,
    pub element: El,
    pub height: f32,
}

/// One page's previews, all `width` wide; the page's title and note are
/// its [`CatalogPage`]'s.
pub(crate) struct Section {
    pub key: &'static str,
    pub width: f32,
    pub cells: Vec<Cell>,
}

/// What a press on a preview says.
pub(crate) type Say = Rc<dyn Fn(&mut Act, String)>;

/// The catalog's pages, after the prompt cards: each is one entry in the
/// gallery's rail, and only the page shown is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CatalogPage {
    /// Creating an account and signing in.
    SignIn,
    /// Resetting a password with the recovery key.
    Recovery,
    /// Signing out, and an account sheet with no sync behind it.
    SignedOut,
    /// The signed-in sheet's status lines.
    Status,
    /// Paused uploads, the deletion question and each way it ends.
    Deletions,
    /// Signed-in devices and signing them out.
    Devices,
    /// The Autofill manager.
    Autofill,
    /// Notices hung over the window.
    Notices,
}

impl CatalogPage {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::SignIn => "Sign up and sign in",
            Self::Recovery => "Recovery",
            Self::SignedOut => "Signed out and unavailable",
            Self::Status => "Status",
            Self::Deletions => "Deletion review",
            Self::Devices => "Devices",
            Self::Autofill => "Autofill",
            Self::Notices => "Window notices",
        }
    }

    pub(crate) fn note(self) -> &'static str {
        match self {
            Self::SignIn => "The native Tangent Account sheet, drawn from its own artwork and copy. Fields take no text and nothing is sent.",
            Self::Recovery => "Resetting a forgotten password with the recovery key saved at sign-up.",
            Self::SignedOut => "Signing out of this Mac, and the sheet when sync is off or Keychain is locked.",
            Self::Status => "What the signed-in sheet says while sync runs, and when it needs attention.",
            Self::Deletions => "Uploads pause before deletions reach other devices. The review, and each way it ends.",
            Self::Devices => "Signed-in devices with their open tabs, and signing the others out.",
            Self::Autofill => "Try the manager with sample records. Unlock and reveal actions stay in this gallery.",
            Self::Notices => "Real chrome elements on a host of the gallery's own: their presses reach no window.",
        }
    }

    /// How many previews the page shows, without building them.
    pub(crate) fn count(self) -> usize {
        match self {
            Self::Autofill => AUTOFILL_CELLS.len(),
            Self::Notices => 1,
            page => sheets().iter().filter(|sheet| sheet.page == page).count(),
        }
    }
}

/// One page of the catalog, built for `room` points of width.
pub(crate) fn section(cx: &mut Cx, page: CatalogPage, facts: &CatalogFacts, sandbox: &Rc<Host>, say: &Say, room: f32) -> Section {
    let dark = cx.theme().dark;
    let (width, cells) = match page {
        CatalogPage::Autofill => return autofill(cx, sandbox, room),
        CatalogPage::Notices => (SHEET_W, vec![Cell { name: "Profile Rebind Notice".into(), height: NOTICE_H, element: rebind_cell(cx, facts, sandbox) }]),
        page => (
            SHEET_W,
            sheets()
                .into_iter()
                .filter(|sheet| sheet.page == page)
                .map(|sheet| Cell { name: sheet.name.to_string(), height: sheet.estimated_height(), element: sheet_element(&sheet, dark, say) })
                .collect(),
        ),
    };
    Section { key: page.key(), width, cells }
}

impl CatalogPage {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 8] = [Self::SignIn, Self::Recovery, Self::SignedOut, Self::Status, Self::Deletions, Self::Devices, Self::Autofill, Self::Notices];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::SignIn => "catalog-sign-in",
            Self::Recovery => "catalog-recovery",
            Self::SignedOut => "catalog-signed-out",
            Self::Status => "catalog-status",
            Self::Deletions => "catalog-deletions",
            Self::Devices => "catalog-devices",
            Self::Autofill => "catalog-autofill",
            Self::Notices => "catalog-notices",
        }
    }
}

/// The Autofill manager's previews: heading, category and status.
const AUTOFILL_CELLS: [(&str, &str, &str); 4] =
    [("Locked", "passwords", "locked"), ("Saved passwords", "passwords", "ready"), ("Saved addresses", "addresses", "ready"), ("Payment methods", "payments", "ready")];

fn autofill(cx: &mut Cx, sandbox: &Rc<Host>, room: f32) -> Section {
    let width = room.clamp(300.0, 1100.0);
    let height = 540.0;
    let cells = AUTOFILL_CELLS.into_iter().map(|(name, category, status)| Cell {
        name: name.into(),
        height,
        element: super::secant_saved_data::preview(cx, sandbox, category, status, width, height),
    }).collect();
    let page = CatalogPage::Autofill;
    Section { key: page.key(), width, cells }
}

// --- Window notices -----------------------------------------------------------

const NOTICE_H: f32 = 64.0;

/// The rebind notice itself, as it hangs under the top bar: its own
/// element, standing in a strip as wide as the sheets.
fn rebind_cell(cx: &mut Cx, facts: &CatalogFacts, sandbox: &Rc<Host>) -> El {
    let mut model = facts.rebind.clone();
    model.top = 14.0;
    model.right = 14.0;
    stack()
        .key("catalog-rebind")
        .size(SHEET_W, NOTICE_H)
        .radius(14.0)
        .squircle()
        // A faint plate, so the pill's edges read on any space.
        .fill(Paint::black(0.06))
        .child(super::secant_rebind_notice::element(cx, &model, sandbox))
}

// --- The account sheet's artwork ------------------------------------------------

/// The sheet's measures (`tangent_account_sheet_mac.inc`).
const SHEET_W: f32 = 444.0;
const INSET: f32 = 30.0;
const COLUMN: f32 = SHEET_W - 2.0 * INSET;
const PANEL_H: f32 = 212.0;
const ROW_H: f32 = 52.0;

/// The artwork `secant_account.rs` exports and the sheet embeds: the panel,
/// then 17 rows of controls, at twice the size.
const ART_LIGHT: &[u8] = include_bytes!("../../../tangent-chromium/browser/sync/account-light.png");
const ART_DARK: &[u8] = include_bytes!("../../../tangent-chromium/browser/sync/account-dark.png");

/// Rows of the artwork, as `AccountPart` numbers them; a control's hover
/// and pressed rows follow its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Field = 0,
    Focus = 1,
    Primary = 2,
    Danger = 5,
    Back = 8,
    Close = 11,
    Remove = 14,
}

impl Part {
    fn states(self) -> u32 {
        if matches!(self, Part::Field | Part::Focus) { 1 } else { 3 }
    }
}

/// A cut piece's place: (dark, left, top, width, height), the measures as
/// bits.
type PieceKey = (bool, u32, u32, u32, u32);

/// A sample device: its name, whether it is this Mac, and its tabs as
/// (space, title, address).
type SampleDevice = (&'static str, bool, &'static [(&'static str, &'static str, &'static str)]);

thread_local! {
    static ART: RefCell<[Option<Bitmap>; 2]> = const { RefCell::new([None, None]) };
    /// Cut pieces by (dark, left, top, width, height) in points: a piece
    /// keeps its bitmap (and so its texture) from frame to frame.
    static PIECES: RefCell<HashMap<PieceKey, Option<Bitmap>>> = RefCell::new(HashMap::new());
}

fn art(dark: bool) -> Option<Bitmap> {
    ART.with(|art| {
        let mut art = art.borrow_mut();
        let slot = &mut art[dark as usize];
        if slot.is_none() {
            *slot = Bitmap::from_png(if dark { ART_DARK } else { ART_LIGHT }).map_err(|error| log::error!("account art: {error}")).ok();
        }
        slot.clone()
    })
}

/// The piece of the artwork at `(left, top)`, `width` × `height` points:
/// what `DrawAccountArt` takes for a view of that size.
fn piece(dark: bool, left: f32, top: f32, width: f32, height: f32) -> Option<Bitmap> {
    let key = (dark, left.to_bits(), top.to_bits(), width.to_bits(), height.to_bits());
    PIECES.with(|pieces| {
        pieces
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let art = art(dark)?;
                let scale = art.width() as f32 / SHEET_W;
                let (x, y) = ((left * scale).round() as usize, (top * scale).round() as usize);
                let (w, h) = ((width * scale).round() as usize, (height * scale).round() as usize);
                if w == 0 || h == 0 || x + w > art.width() as usize || y + h > art.height() as usize {
                    return None;
                }
                let stride = art.width() as usize * 4;
                let mut rgba = Vec::with_capacity(w * h * 4);
                for row in y..y + h {
                    rgba.extend_from_slice(&art.pixels()[row * stride + x * 4..row * stride + (x + w) * 4]);
                }
                Bitmap::from_premultiplied_rgba(w as u32, h as u32, rgba).ok()
            })
            .clone()
    })
}

/// A piece drawn over its box.
fn art_layer(dark: bool, top: f32, width: f32, height: f32) -> Option<El> {
    piece(dark, (SHEET_W - width) / 2.0, top, width, height).map(|bitmap| image(&bitmap).inset(0.0).fit(Fit::Stretch).decorative())
}

/// The panel behind a sheet `height` tall: its sky and both pairs of
/// corners at their own size, the plain middle stretched, as the sheet's
/// canvas draws it.
fn panel_art(dark: bool) -> El {
    let slice = |top: f32, height: f32| piece(dark, 0.0, top, SHEET_W, height).map(|bitmap| image(&bitmap).fit(Fit::Stretch).decorative());
    let foot = 42.0;
    column()
        .inset(0.0)
        .decorative()
        .pass_through()
        .children(slice(0.0, 150.0).map(|sky| sky.size(SHEET_W, 150.0)))
        .children(slice(150.0, PANEL_H - 150.0 - foot).map(|middle| middle.width(SHEET_W).grow()))
        .children(slice(PANEL_H - foot, foot).map(|foot_art| foot_art.size(SHEET_W, foot)))
}

/// An sRGB colour by appearance, as `AccountColor(light, dark)`.
fn account_color(dark: bool, light: u32, on_dark: u32) -> Paint {
    account_color_alpha(dark, light, on_dark, 255)
}

fn account_color_alpha(dark: bool, light: u32, on_dark: u32, alpha: u8) -> Paint {
    let rgb = if dark { on_dark } else { light };
    Paint::rgba8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha)
}

/// `NSColor.labelColor`.
fn label_ink(dark: bool) -> Paint {
    if dark { Paint::white(0.85) } else { Paint::black(0.85) }
}

/// The sheet's muted text.
fn muted_ink(dark: bool) -> Paint {
    account_color(dark, 0x595b6c, 0xbfc1ce)
}

/// A control of the artwork, `width` × `height`, with its resting, hovered
/// and pressed pieces, and its title over them as the sheet draws it.
fn control(dark: bool, part: Part, width: f32, height: f32, label: &str, enabled: bool, say: &Say) -> El {
    let row_top = |state: u32| PANEL_H + (part as u32 + state) as f32 * ROW_H + (ROW_H - height) / 2.0;
    let opacity = if enabled { 1.0 } else { 0.6 };
    let mut control = stack().size(width, height).children(art_layer(dark, row_top(0), width, height).map(|rest| rest.opacity(opacity)));
    if enabled && part.states() == 3 {
        control = control
            .children(art_layer(dark, row_top(1), width, height).map(|hover| hover.opacity(0.0).hover(|s| s.opacity(1.0)).pressed(|s| s.opacity(0.0))))
            .children(art_layer(dark, row_top(2), width, height).map(|pressed| pressed.opacity(0.0).pressed(|s| s.opacity(1.0))));
    }
    if part != Part::Close {
        // Disabled titles keep three quarters of their ink.
        let alpha = if enabled { 255 } else { 191 };
        let (size, weight, ink) = match part {
            Part::Back => (13.0, 500.0, account_color_alpha(dark, 0x484eac, 0xb8beff, alpha)),
            Part::Danger => (14.0, 600.0, account_color_alpha(dark, 0xb12a37, 0xffaaaa, alpha)),
            Part::Remove => (14.0, 600.0, account_color_alpha(dark, 0xffffff, 0xffffff, alpha)),
            _ => (14.0, 600.0, account_color_alpha(dark, 0xffffff, 0x1a1b23, alpha)),
        };
        control = control.child(
            row().inset(0.0).align(Align::Center).justify(Justify::Center).decorative().child(text(label.to_string()).font_size(size).weight(weight).ink(ink)),
        );
    }
    if !enabled {
        return control.role(Role::Button).label(label.to_string());
    }
    let say = say.clone();
    let words = format!("Tangent Account · {label}");
    control.role(Role::Button).label(label.to_string()).cursor(Cursor::Pointer).on_press(move |act| say(act, words.clone()))
}

/// A field's well with its placeholder: drawn, never editable.
fn well(dark: bool, placeholder: &str, code: bool, focused: bool) -> El {
    let part = if focused { Part::Focus } else { Part::Field };
    let words = text(placeholder.to_string()).font_size(if code { 16.0 } else { 15.0 }).weight(if code { 500.0 } else { 400.0 }).ink(if dark {
        Paint::white(0.3)
    } else {
        Paint::black(0.28)
    });
    let line = if code { row().justify(Justify::Center) } else { row().padding_sides([11.0, 0.0, 13.0, 0.0]) };
    stack()
        .size(COLUMN, 42.0)
        .children(art_layer(dark, PANEL_H + part as u32 as f32 * ROW_H + (ROW_H - 42.0) / 2.0, COLUMN, 42.0))
        .child(line.inset(0.0).align(Align::Center).decorative().child(words))
}

// --- The sheet's states ------------------------------------------------------------


/// What the sheet stacks under its title, in its order.
#[derive(Clone, Debug, PartialEq)]
enum Block {
    /// `-field:placeholder:secure:`: its name, then its well.
    Field { name: &'static str, placeholder: &'static str, code: bool, focused: bool },
    Gap(f32),
    /// Small muted words, as the sign-in note.
    Note(String),
    /// A full-width answer under the text (40 points, then 10).
    Button { label: &'static str, danger: bool },
    /// `-warn:`: a red line with a warning sign.
    Warn(&'static str),
    /// The solid red answer of `-reviewRemoval:`, as large as the main one.
    Remove(&'static str),
    /// "Forgot password?" under the password field.
    Forgot,
    /// `-showList:`: the read-only list.
    List(String),
}

/// One state of the sheet, as the sheet would show it.
#[derive(Clone, Debug, PartialEq)]
struct Sheet {
    page: CatalogPage,
    name: &'static str,
    title: String,
    detail: String,
    /// The step in the corner; only a sheet with a field shows one.
    progress: Option<String>,
    body: Vec<Block>,
    error: Option<&'static str>,
    primary: &'static str,
    primary_enabled: bool,
    back: Option<&'static str>,
}

impl Sheet {
    fn new(page: CatalogPage, name: &'static str, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Sheet {
            page,
            name,
            title: title.into(),
            detail: detail.into(),
            progress: None,
            body: Vec::new(),
            error: None,
            primary: "Done",
            primary_enabled: true,
            back: None,
        }
    }

    /// `-showMessage:detail:allowSignOut:`.
    fn message(page: CatalogPage, name: &'static str, title: impl Into<String>, detail: impl Into<String>, signed_in: bool, deletions: bool) -> Self {
        let mut sheet = Sheet::new(page, name, title, detail);
        if signed_in {
            if deletions {
                sheet.body.push(Block::Button { label: "Review deletions…", danger: false });
            }
            sheet.body.push(Block::Button { label: "Passwords, payments and cookies…", danger: false });
            sheet.body.push(Block::Button { label: "Devices and open tabs", danger: false });
            sheet.body.push(Block::Button { label: "Sign out of this Mac", danger: true });
        }
        sheet
    }

    fn body(mut self, body: Vec<Block>) -> Self {
        self.body = body;
        self
    }

    fn finish(mut self, primary: &'static str, back: Option<&'static str>) -> Self {
        self.primary = primary;
        self.back = back;
        self
    }

    fn busy(mut self) -> Self {
        self.primary_enabled = false;
        self
    }

    fn progress(mut self, progress: impl Into<String>) -> Self {
        self.progress = Some(progress.into());
        self
    }

    fn error(mut self, error: &'static str) -> Self {
        self.error = Some(error);
        self
    }

    fn has_field(&self) -> bool {
        self.body.iter().any(|block| matches!(block, Block::Field { .. }))
    }

    /// About how tall the sheet stands, from its own arithmetic.
    fn estimated_height(&self) -> f32 {
        let lines = |words: &str, per_line: f32, line: f32| {
            words.split('\n').map(|part| (part.chars().count() as f32 / per_line).ceil().max(1.0)).sum::<f32>() * line
        };
        let mut y = 104.0 + lines(&self.title, 26.0, 31.0) + 7.0 + lines(&self.detail, 50.0, 18.0) + 21.0;
        for block in &self.body {
            y += match block {
                Block::Field { .. } => 16.0 + 7.0 + 42.0,
                Block::Gap(gap) => *gap,
                Block::Note(words) => lines(words, 56.0, 16.0),
                Block::Button { .. } => 50.0,
                Block::Warn(words) => lines(words, 44.0, 18.0) + 12.0,
                Block::Remove(_) => 54.0,
                Block::Forgot => 36.0,
                Block::List(_) => 174.0,
            };
        }
        if self.has_field() {
            y += 26.0;
        }
        y += 44.0 + if self.back.is_some() { 8.0 + 30.0 + 17.0 } else { 28.0 };
        // Its heading and the room under it.
        y + 26.0 + 28.0
    }
}

/// `%@` filled in order, as `stringWithFormat:` fills it.
fn fill(template: &str, values: &[&str]) -> String {
    let mut out = String::new();
    let mut values = values.iter();
    let mut parts = template.split("%@").peekable();
    while let Some(part) = parts.next() {
        out.push_str(part);
        if parts.peek().is_some() {
            out.push_str(values.next().copied().unwrap_or(""));
        }
    }
    out
}

/// A sample address: nobody's.
const SAMPLE_EMAIL: &str = "demo@example.test";

/// The deletion review's list, as `-reviewDeletions:` writes it.
fn deletion_list(counts: &[(&str, u32, u32)]) -> String {
    counts.iter().map(|(label, deleting, left)| format!("{}\n", fill("%@\n%@ to delete · %@ left\n", &[label, &deleting.to_string(), &left.to_string()]))).collect()
}

/// Kind labels the review shows (`-reviewDeletions:`'s `labels`).
const DELETION_LABELS: [&str; 4] = ["Bookmarks, folders and saved tabs", "Spaces", "Addresses", "Dictionary words"];

/// The devices list, as `-showDevices:` writes it: sample devices and tabs.
fn device_list() -> String {
    let devices: [SampleDevice; 2] = [
        ("Studio Mac", true, &[("Home", "Example Docs", "https://example.com/docs"), ("Reading", "A long read", "https://example.org/article")]),
        ("Travel Laptop", false, &[("Work", "Quarterly plan", "https://example.net/plan")]),
    ];
    let mut out = String::new();
    for (name, current, tabs) in devices {
        out.push_str(&format!("{name}{}\n", if current { " (this Mac)" } else { "" }));
        for (space, title, url) in tabs {
            out.push_str(&format!("  {space}  ·  {title}\n  {url}\n"));
        }
        out.push('\n');
    }
    out
}

/// Every state the catalog shows, with sample values only.
fn sheets() -> Vec<Sheet> {
    use CatalogPage::{Deletions, Devices, Recovery, SignIn, SignedOut, Status};
    let email_field = |focused| Block::Field { name: "Email address", placeholder: "you@example.com", code: false, focused };
    let password = |focused| Block::Field { name: "Password", placeholder: "At least 15 characters", code: false, focused };
    let confirm = Block::Field { name: "Confirm password", placeholder: "Enter it again", code: false, focused: false };
    let account_password = |focused| Block::Field { name: "Password", placeholder: "Account password", code: false, focused };
    let signup_detail = "Sync all regular profiles, including spaces, bookmarks, tabs, 90 days of history, passwords, addresses, payment methods, contact suggestions, search shortcuts, dictionary, site permissions and extension settings. Private windows stay out of sync.";
    let signup_note = Block::Note("Your data is encrypted on this Mac. Keychain saves your session.".into());
    let recovery_key = "SAMPLE-0000-0000-0000-0000-0000";
    vec![
        // Signing up and in.
        Sheet::new(SignIn, "Sign Up · Email", "Tangent Sync", signup_detail)
            .body(vec![email_field(true), Block::Gap(12.0), Block::Button { label: "Sync cookies to stay signed in", danger: false }, signup_note.clone()])
            .progress("1 of 3")
            .finish("Create account", Some("Sign in instead")),
        Sheet::new(SignIn, "Sign Up · Invalid Email", "Tangent Sync", signup_detail)
            .body(vec![email_field(true), Block::Gap(12.0), Block::Button { label: "Sync cookies to stay signed in", danger: false }, signup_note])
            .progress("1 of 3")
            .error("Enter a valid email address.")
            .finish("Create account", Some("Sign in instead")),
        Sheet::new(SignIn, "Sign Up · Code", "Check your email", fill("We sent a code to %@. Enter it within the time shown in the email.", &[SAMPLE_EMAIL]))
            .body(vec![Block::Field { name: "Sign-in code", placeholder: "6 digits", code: true, focused: true }])
            .progress("2 of 3")
            .finish("Continue", Some("Change email or resend")),
        Sheet::new(SignIn, "Sign Up · Password", "Create a password", "Use at least 15 characters. You’ll also get a recovery key.")
            .body(vec![password(true), Block::Gap(13.0), confirm.clone(), Block::Gap(14.0)])
            .progress("3 of 3")
            .error("The passwords don’t match. Try again.")
            .finish("Turn on sync", Some("Back to code")),
        Sheet::message(
            SignIn,
            "Recovery Key Shown Once",
            "Save your recovery key",
            fill("Keep this key somewhere safe. It can help you regain access to your account.\n\n%@\n\n%@", &[recovery_key, "Connecting…"]),
            false,
            false,
        ),
        Sheet::new(SignIn, "Sign In · Password", "Sign in", SAMPLE_EMAIL)
            .body(vec![account_password(true), Block::Forgot])
            .progress("2 of 3")
            .finish("Sign in", Some("Back")),
        // Recovery.
        Sheet::new(Recovery, "Recovery · Key", "Use your recovery key", "Enter the key you saved when you created your account.")
            .body(vec![Block::Field { name: "Recovery key", placeholder: "Recovery key", code: false, focused: true }])
            .progress("Reset")
            .finish("Continue", Some("Cancel reset")),
        Sheet::new(Recovery, "Recovery · New Password", "Reset password", "Use at least 15 characters. Resetting signs out other devices.")
            .body(vec![password(true), Block::Gap(13.0), confirm, Block::Gap(14.0)])
            .progress("Reset")
            .finish("Reset password", Some("Back to code")),
        // Signing out, and no account at all.
        Sheet::message(SignedOut, "Sign Out · Checking", "Sign out of this Mac?", "Checking for changes that haven’t been sent…", false, false),
        Sheet::new(SignedOut, "Sign Out · Keep Or Remove", "Sign out of this Mac?", "Sync stops on this Mac. Keep the data that’s here, or remove it. Your account and other devices keep theirs.")
            .body(vec![Block::Button { label: "Remove data from this Mac…", danger: true }])
            .finish("Keep data on this Mac", Some("Cancel")),
        Sheet::new(
            SignedOut,
            "Sign Out · Remove Everything",
            "Permanently remove everything?",
            "Every profile and space on this Mac is erased, with its passwords, cookies, history, bookmarks, tabs, extensions and settings.",
        )
        .body(vec![
            Block::Warn("You can’t undo this."),
            Block::Warn("Data that sync never sends is lost for good, such as what extensions and websites store on this Mac, your downloads list, history older than 90 days and cookies you left out of sync."),
            Block::Warn("One change hasn’t been sent yet. It’s lost too."),
            Block::Gap(4.0),
            Block::Note("Your account, your other devices and the files in your Downloads folder stay as they are. Tangent restarts as if it were new.".into()),
            Block::Gap(18.0),
            Block::Remove("Permanently remove everything"),
        ])
        .finish("Cancel", None),
        Sheet::new(SignedOut, "Sign Out · Removing", "Removing data from this Mac…", "Tangent signs out first, and removes nothing if that fails. Then it restarts and erases everything. If it’s interrupted, it goes on the next time Tangent opens.")
            .finish("Removing…", None)
            .busy(),
        Sheet::message(SignedOut, "Sign Out · Done", "Tangent Sync", "Signed out. Your local data stays on this Mac.", false, false),
        Sheet::message(SignedOut, "Unavailable", "Tangent Account", "Sync isn’t configured in this build. Your profiles, spaces and bookmarks stay on this Mac.", false, false),
        Sheet::message(SignedOut, "Session Locked", "Tangent Sync", "Couldn’t read the session. Unlock Keychain and restart Tangent.", false, false),
        // Signed in: status and recovery from trouble.
        Sheet::message(Status, "Status · Connected", "Tangent Sync", "Connected", true, false),
        Sheet::message(Status, "Status · Offline", "Tangent Sync", "Offline. Sync will retry automatically.", true, false),
        Sheet::message(
            Status,
            "Status · Removed Elsewhere",
            "Tangent Sync",
            fill("“%@” was removed on another device. %@", &["Work", "Review its tabs and remove the space from the sidebar to continue."]),
            true,
            false,
        ),
        Sheet::message(Status, "Status · Kept Local Data", "Tangent Sync", "Some changes couldn’t be applied. Local data was kept.", true, false),
        Sheet::message(Status, "Status · Update Needed", "Tangent Sync", "Update Tangent to resume syncing.", true, false),
        Sheet::message(Status, "Status · Signed Out Remotely", "Tangent Sync", "Signed out remotely. Sign in again.", true, false),
        // The deletion review (a2acea97): paused uploads, the question, and
        // each way it ends.
        Sheet::message(Deletions, "Deletions · Uploads Paused", "Tangent Sync", "Uploads paused. Review the changes before deleting data on other devices.", true, true),
        Sheet::new(Deletions, "Deletions · Review", "Delete on all devices?", "These changes were made on this Mac. Uploads will stay paused if you decide later.")
            .body(vec![
                Block::List(deletion_list(&[(DELETION_LABELS[0], 2, 0), (DELETION_LABELS[1], 1, 3), (DELETION_LABELS[2], 4, 0), (DELETION_LABELS[3], 12, 0)])),
                Block::Button { label: "Bring them back", danger: false },
                Block::Button { label: "Delete on all devices", danger: true },
            ])
            .finish("Decide later", None),
        Sheet::message(Deletions, "Deletions · Checking", "Tangent Sync", "Checking for newer changes…", false, false),
        Sheet::message(Deletions, "Deletions · Confirmed", "Tangent Sync", "Confirmed. Sync will resume automatically.", false, false),
        Sheet::message(Deletions, "Deletions · Restoring", "Tangent Sync", "Restoring the items on this Mac.", false, false),
        Sheet::message(Deletions, "Deletions · Changed Meanwhile", "Tangent Sync", "The changes have been updated. Open Tangent Account again to review them.", false, false),
        Sheet::message(Deletions, "Deletions · Stale Review", "Review needed", "Sync changed while you were reviewing. Open Tangent Account again to see the latest changes.", false, false),
        // Devices.
        Sheet::new(Devices, "Devices", "Devices", "Signed-in devices and their open tabs")
            .body(vec![Block::List(device_list()), Block::Button { label: "Sign out other devices…", danger: false }]),
        Sheet::message(Devices, "Devices · Checking", "Devices", "Checking signed-in devices…", false, false),
        Sheet::new(Devices, "Devices · Sign Out Others", "Sign out other devices?", "Enter your password to keep only this Mac signed in. Local data on other devices will remain.")
            .body(vec![account_password(true)])
            .progress("")
            .finish("Sign out other devices", Some("Cancel")),
    ]
}

/// A sheet's name as a key: "Deletions · Review" is `deletions-review`.
fn slug(name: &str) -> String {
    name.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("-")
}

/// One state of the sheet, drawn as the sheet lays it out.
fn sheet_element(sheet: &Sheet, dark: bool, say: &Say) -> El {
    let text_at = |words: &str, size: f32, weight: f32, ink: Paint| {
        row().padding_sides([INSET - 2.0, 0.0, INSET, 0.0]).child(text(words.to_string()).font_size(size).weight(weight).ink(ink).wrap().width(COLUMN))
    };
    let at_inset = |el: El| row().padding_sides([INSET, 0.0, 0.0, 0.0]).child(el);
    let gap = |height: f32| el().height(height.max(0.0)).shrink(0.0);

    let mut content = column()
        .width(SHEET_W)
        .padding_sides([0.0, 104.0, 0.0, 0.0])
        .child(text_at(&sheet.title, 25.0, 600.0, label_ink(dark)))
        .child(gap(7.0))
        .child(text_at(&sheet.detail, 14.0, 400.0, muted_ink(dark)))
        .child(gap(21.0));
    for block in &sheet.body {
        match block {
            Block::Field { name, placeholder, code, focused } => {
                content = content.child(text_at(name, 13.0, 500.0, label_ink(dark))).child(gap(7.0)).child(at_inset(well(dark, placeholder, *code, *focused).label(name.to_string())));
            }
            Block::Gap(height) => {
                content = content.child(gap(*height));
            }
            Block::Note(words) => {
                content = content.child(text_at(words, 13.0, 400.0, muted_ink(dark)));
            }
            Block::Button { label, danger } => {
                let part = if *danger { Part::Danger } else { Part::Primary };
                content = content.child(at_inset(control(dark, part, COLUMN, 40.0, label, true, say))).child(gap(10.0));
            }
            Block::Warn(words) => {
                let red = account_color(dark, 0xb12a37, 0xffaaaa);
                let sign = icon(&glyph(Glyph::TriangleAlert)).size(18.0, 18.0).ink(red).decorative();
                let line = text(words.to_string()).font_size(14.0).weight(600.0).ink(red).wrap().width(COLUMN - 28.0);
                content = content.child(at_inset(row().gap(8.0).child(sign).child(line))).child(gap(12.0));
            }
            Block::Remove(label) => {
                let remove = control(dark, Part::Remove, COLUMN + 8.0, ROW_H, label, true, say);
                content = content.child(stack().size(SHEET_W, 54.0).child(remove.left(INSET - 4.0).top(-4.0)));
            }
            Block::Forgot => {
                content = content.child(gap(4.0)).child(at_inset(control(dark, Part::Back, COLUMN, 30.0, "Forgot password?", true, say))).child(gap(2.0));
            }
            Block::List(words) => {
                // Scrolls, as the sheet's text view does.
                let list = column()
                    .size(COLUMN, 160.0)
                    .scroll()
                    .child(text(words.clone()).font_size(13.0).line_height(1.25).ink(account_color(dark, 0x26273c, 0xf1f1fd)).wrap().width(COLUMN));
                content = content.child(at_inset(list)).child(gap(14.0));
            }
        }
    }
    if sheet.has_field() {
        // The error line under the last field.
        let error = text(sheet.error.unwrap_or("").to_string()).font_size(12.0).weight(500.0).ink(account_color(dark, 0xb12a37, 0xffabab));
        content = content.child(gap(5.0)).child(row().height(18.0).padding_sides([INSET - 2.0, 0.0, 0.0, 0.0]).child(error)).child(gap(3.0));
    }
    // The answer stands 4 points above where it moves the flow, 52 tall,
    // and the flow moves on 44 points.
    let primary = control(dark, Part::Primary, COLUMN + 8.0, ROW_H, sheet.primary, sheet.primary_enabled, say);
    content = content.child(stack().size(SHEET_W, 44.0).child(primary.left(INSET - 4.0).top(-4.0)));
    content = match sheet.back {
        Some(back) => content.child(gap(8.0)).child(at_inset(control(dark, Part::Back, COLUMN, 30.0, back, true, say))).child(gap(17.0)),
        None => content.child(gap(28.0)),
    };

    // The corner: the app's name, the step, and the close button.
    let name = text("Tangent").font_size(18.0).weight(600.0).letter_spacing(-0.55).ink(Paint::white(1.0)).left(INSET + 29.0).top(24.0).decorative();
    let step = sheet.progress.as_ref().filter(|_| sheet.has_field()).map(|progress| {
        row()
            .left(SHEET_W - 119.0)
            .top(26.0)
            .size(59.0, 18.0)
            .justify(Justify::End)
            .decorative()
            .child(text(progress.clone()).font_size(12.0).weight(600.0).ink(Paint::white(1.0)))
    });
    let close = control(dark, Part::Close, 30.0, 30.0, "Close", true, say).left(SHEET_W - 50.0).top(19.0);

    // A column: the content's flow sets the height, and the art and the
    // corner, pinned, lie out of it.
    column()
        .key(format!("catalog-sheet-{}", slug(sheet.name)))
        .width(SHEET_W)
        .role(Role::Group)
        .label(format!("{} preview", sheet.title))
        .shadow(Shadow::drop(6.0, 22.0).paint(Paint::black(if dark { 0.42 } else { 0.18 })))
        .shadow(Shadow::drop(1.0, 3.0).paint(Paint::black(0.12)))
        .radius(super::secant_about::PANEL_RADIUS)
        .squircle()
        .child(panel_art(dark))
        .child(content)
        .child(name)
        .children(step)
        .child(close)
}

#[cfg(test)]
mod tests {
    use secant_kit::chrome::PALETTES;

    use super::*;

    /// Every string literal of a C, Objective-C or Rust source, with
    /// adjacent literals joined as the compiler joins them.
    fn literals(source: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0;
        let mut joined = false;
        while i < chars.len() {
            match chars[i] {
                '/' if chars.get(i + 1) == Some(&'/') => {
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                '\'' if chars.get(i + 2) == Some(&'\'') || (chars.get(i + 1) == Some(&'\\') && chars.get(i + 3) == Some(&'\'')) => {
                    // A character literal: '"' is no string.
                    i += if chars[i + 1] == '\\' { 4 } else { 3 };
                    joined = false;
                    continue;
                }
                '"' => {
                    let mut literal = String::new();
                    i += 1;
                    while i < chars.len() && chars[i] != '"' {
                        if chars[i] == '\\' && i + 1 < chars.len() {
                            i += 1;
                            literal.push(match chars[i] {
                                'n' => '\n',
                                't' => '\t',
                                other => other,
                            });
                        } else {
                            literal.push(chars[i]);
                        }
                        i += 1;
                    }
                    match out.last_mut() {
                        Some(last) if joined => last.push_str(&literal),
                        _ => out.push(literal),
                    }
                    joined = true;
                    i += 1;
                    continue;
                }
                c if c.is_whitespace() || c == '@' => {
                    i += 1;
                    continue;
                }
                _ => joined = false,
            }
            i += 1;
        }
        out
    }

    /// The copy the account sheet, its coordinator and the sync engine's
    /// status can show.
    fn native_copy() -> Vec<String> {
        [
            include_str!("../../../tangent-chromium/browser/sync/tangent_account_sheet_mac.inc"),
            include_str!("../../../tangent-chromium/browser/sync/tangent_account_mac.mm"),
            include_str!("../../../sync/browser/src/lib.rs"),
        ]
        .into_iter()
        .flat_map(literals)
        .collect()
    }

    /// Whether `shown` is one of `copy`, or one of its `%@`/`%ld` formats
    /// filled in.
    fn native(copy: &[String], shown: &str) -> bool {
        copy.iter().any(|literal| {
            if literal == shown {
                return true;
            }
            let template = literal.replace("%ld", "%@");
            if !template.contains("%@") {
                return false;
            }
            let parts: Vec<&str> = template.split("%@").collect();
            let (first, last) = (parts[0], parts[parts.len() - 1]);
            if !shown.starts_with(first) || !shown.ends_with(last) || shown.len() < first.len() + last.len() {
                return false;
            }
            let mut rest = &shown[first.len()..shown.len() - last.len()];
            for part in &parts[1..parts.len() - 1] {
                match rest.find(part) {
                    Some(at) => rest = &rest[at + part.len()..],
                    None => return false,
                }
            }
            true
        })
    }

    /// A preview that drifts from the native sheet fails here: every word
    /// it shows is the sheet's (or sample values filled into its formats).
    #[test]
    fn every_preview_shows_the_native_copy() {
        let copy = native_copy();
        assert!(copy.iter().any(|literal| literal.contains("Delete on all devices?")), "the parser reads the sheet: {:?}", &copy[..copy.len().min(8)]);
        for sheet in sheets() {
            let mut shown: Vec<String> = vec![sheet.title.clone(), sheet.primary.to_string()];
            // The signed-in address is the person's own, not copy.
            if sheet.detail != SAMPLE_EMAIL {
                shown.push(sheet.detail.clone());
            }
            shown.extend(sheet.back.map(str::to_string));
            shown.extend(sheet.error.map(str::to_string));
            shown.extend(sheet.progress.clone().filter(|progress| !progress.is_empty()));
            for block in &sheet.body {
                match block {
                    Block::Field { name, placeholder, .. } => shown.extend([name.to_string(), placeholder.to_string()]),
                    Block::Note(words) => shown.push(words.clone()),
                    Block::Button { label, .. } | Block::Warn(label) | Block::Remove(label) => shown.push(label.to_string()),
                    Block::Forgot => shown.push("Forgot password?".into()),
                    Block::Gap(_) | Block::List(_) => {}
                }
            }
            for words in shown {
                assert!(native(&copy, &words), "{}: {words:?} is not in the native sheet", sheet.name);
            }
        }
        for label in DELETION_LABELS.iter().chain([&"%@\n%@ to delete · %@ left\n\n", &"  %@  ·  %@\n  %@\n", &" (this Mac)"]) {
            assert!(copy.iter().any(|literal| literal == label), "{label:?} is not in the native sheet");
        }
    }

    /// The drift check catches a drifted preview.
    #[test]
    fn the_copy_check_fails_on_drift() {
        let copy = native_copy();
        assert!(native(&copy, "Delete on all devices?"));
        assert!(native(&copy, &fill("We sent a code to %@. Enter it within the time shown in the email.", &[SAMPLE_EMAIL])));
        assert!(!native(&copy, "Delete everywhere?"));
        assert!(!native(&copy, "We sent a code to demo@example.test. Enter it soon."));
    }

    /// Every sheet is on a page, and each page's count is what it builds.
    #[test]
    fn every_page_counts_what_it_shows() {
        let total: usize = CatalogPage::ALL.into_iter().filter(|page| !matches!(page, CatalogPage::Autofill | CatalogPage::Notices)).map(CatalogPage::count).sum();
        assert_eq!(total, sheets().len());
        assert!(CatalogPage::ALL.into_iter().all(|page| page.count() > 0), "no empty page");
        assert_eq!(CatalogPage::Deletions.count(), sheets().iter().filter(|sheet| sheet.name.starts_with("Deletions")).count());
    }

    /// Every state the deletion review can reach is shown.
    #[test]
    fn the_deletion_review_is_covered() {
        let names: Vec<&str> = sheets().iter().map(|sheet| sheet.name).collect();
        for name in ["Deletions · Uploads Paused", "Deletions · Review", "Deletions · Checking", "Deletions · Confirmed", "Deletions · Changed Meanwhile", "Deletions · Stale Review"] {
            assert!(names.contains(&name), "no {name:?}");
        }
        let paused = sheets().into_iter().find(|sheet| sheet.name == "Deletions · Uploads Paused").unwrap();
        assert_eq!(paused.body.first(), Some(&Block::Button { label: "Review deletions…", danger: false }));
    }

    /// The artwork is the sheet's: 444 points wide, a 212-point panel and
    /// 17 rows of controls at twice the size, cut where the sheet cuts it.
    #[test]
    fn the_artwork_is_the_sheets() {
        for dark in [false, true] {
            let art = art(dark).expect("the art decodes");
            assert_eq!((art.width(), art.height()), (888, 2 * (PANEL_H as u32 + 17 * ROW_H as u32)));
            let primary = piece(dark, INSET - 4.0, PANEL_H + 2.0 * ROW_H, COLUMN + 8.0, ROW_H).expect("a primary piece");
            assert_eq!((primary.width(), primary.height()), (2 * (COLUMN as u32 + 8), 2 * ROW_H as u32));
            assert!(primary.pixels().iter().skip(3).step_by(4).any(|alpha| *alpha > 0), "the button is drawn");
            // A piece is cut once and kept.
            assert_eq!(piece(dark, INSET - 4.0, PANEL_H + 2.0 * ROW_H, COLUMN + 8.0, ROW_H).unwrap().id(), primary.id());
        }
    }

    fn catalog_ui(dark: bool) -> (Ui, Rc<Host>, Rc<RefCell<Vec<String>>>) {
        let sandbox = sandbox_host();
        let view_sandbox = sandbox.clone();
        let said = Rc::new(RefCell::new(Vec::new()));
        let heard = said.clone();
        let say: Say = Rc::new(move |_, words| heard.borrow_mut().push(words));
        let facts = CatalogFacts::capture(&if dark { crate::theme::Theme::default_dark() } else { crate::theme::Theme::resolve(&crate::theme::SpaceTheme::preset_sand()) });
        let spec = PALETTES[0].spec(if dark { Appearance::Dark } else { Appearance::Light });
        let mut ui = Ui::new(spec, move |cx| {
            let sections: Vec<Section> = CatalogPage::ALL.into_iter().filter(|page| *page != CatalogPage::Autofill).map(|page| section(cx, page, &facts, &view_sandbox, &say, SHEET_W)).collect();
            column().width(SHEET_W).gap(20.0).scroll().fill_height().children(sections.into_iter().flat_map(|section| section.cells.into_iter().map(|cell| cell.element)))
        });
        ui.frame_at(SHEET_W, 40_000.0, 10.0);
        (ui, sandbox, said)
    }

    #[test]
    fn every_state_builds_clean_in_both_appearances() {
        for dark in [false, true] {
            let (ui, _, _) = catalog_ui(dark);
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
            for sheet in sheets() {
                let key = format!("catalog-sheet-{}", slug(sheet.name));
                let [_, _, width, height] = ui.rect_of_key(&key).unwrap_or_else(|| panic!("no {key}"));
                assert_eq!(width, SHEET_W, "{}", sheet.name);
                assert!(height > 200.0, "{}: {height}", sheet.name);
            }
        }
    }

    /// Presses on the previews only say what they would ask; the notice's
    /// own press reaches the sandbox, whose events go nowhere.
    #[test]
    fn presses_reach_no_window() {
        let (mut ui, sandbox, said) = catalog_ui(false);
        for label in ["Delete on all devices", "Review deletions…", "Sign out other devices…"] {
            let (x, y) = ui.find_label(label).unwrap_or_else(|| panic!("no {label:?}"));
            ui.input(Input::PointerMove { x, y });
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.settle(SHEET_W, 40_000.0, 1.0 / 60.0, 30);
        }
        assert_eq!(said.borrow().as_slice(), ["Tangent Account · Delete on all devices", "Tangent Account · Review deletions…", "Tangent Account · Sign out other devices…"]);
        let (x, y) = ui.find_label(REBIND_SAMPLE).expect("the notice");
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.settle(SHEET_W, 40_000.0, 1.0 / 60.0, 30);
        let requests = sandbox.take_requests();
        assert_eq!(requests, [RootRequest::DismissRebindNotice]);
        assert_eq!(describe(&requests[0]).as_deref(), Some("Dismiss notice"));
        let state = sandbox_state();
        assert!(state.borrow().event_callback.is_none() && state.borrow().user_data.is_null(), "the sandbox has nowhere to send an event");
    }

    /// Each state, in each appearance, to PNG: `TANGENT_SECANT_PNG_DIR`
    /// names the directory.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn catalog_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for dark in [false, true] {
            for sheet in sheets() {
                let say: Say = Rc::new(|_, _| {});
                let view = sheet.clone();
                let spec = PALETTES[0].spec(if dark { Appearance::Dark } else { Appearance::Light });
                let mut ui = Ui::new(spec, move |_| column().padding(24.0).child(sheet_element(&view, dark, &say)));
                let window = (SHEET_W + 48.0, sheet.estimated_height() + 48.0);
                ui.frame_at(window.0, window.1, 10.0);
                let name = slug(sheet.name);
                super::super::secant_about::tests::snapshot(&mut gpu, &ui, window, &format!("account-{name}-{}", if dark { "dark" } else { "light" }));
            }
        }
    }
}
