//! The catalog `tangent://surfaces` shows beside its prompt cards: every
//! state of the Tangent Account sheet (sign-in, recovery, the account, sync
//! status, the deletion review, earlier data, devices and sign-out), and the
//! window notices that can be drawn without a window of their own.
//!
//! The account sheet is AppKit's (`tangent_account_sheet_mac.inc`): AppKit
//! lays it out and owns its text, fields and credentials. Its look is the
//! Secant artwork `secant_account.rs` exports into that sheet. The sheet's
//! own test walks through it and writes down what stands where on every page
//! (`account_pages.json`). These previews draw those pages from that same
//! artwork, so they hold no copy or measure of their own.
//! `scripts/test-account-sheet.sh` fails when the sheet has changed since,
//! and its `--write` brings the pages here up to date.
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
        Self {
            rebind: RebindModel::capture(REBIND_SAMPLE.into(), theme),
        }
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
    Rc::new(RefCell::new(WindowState::new(
        1.0,
        1.0,
        std::ptr::null_mut(),
        None,
        None,
    )))
}

/// What a sandboxed press would have asked the root, in words.
pub(crate) fn describe(request: &RootRequest) -> Option<String> {
    match request {
        RootRequest::BrowserSettingAction { key, value } if key == "saved_data_action" => {
            let (_, action) = value.split_once('/')?;
            Some(format!(
                "Autofill · {}",
                match action {
                    "unlock" => "Unlock passwords",
                    "manage" => "Open editor",
                    _ if action.starts_with("save-address/") => "Save address",
                    "close" => "Close",
                    "lock" => "Lock",
                    _ if action.starts_with("show/") => "Show password",
                    _ => action,
                }
            ))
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
    /// The password, the email address, both keys and erasing the account.
    Account,
    /// Signing out, and an account sheet with no sync behind it.
    SignedOut,
    /// The signed-in sheet's status lines.
    Status,
    /// Paused uploads, the deletion question and each way it ends.
    Deletions,
    /// Bringing back what was deleted or changed.
    Earlier,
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
            Self::Account => "Account",
            Self::SignedOut => "Signed out and unavailable",
            Self::Status => "Status",
            Self::Deletions => "Deletion review",
            Self::Earlier => "Earlier data",
            Self::Devices => "Devices",
            Self::Autofill => "Autofill",
            Self::Notices => "Window notices",
        }
    }

    pub(crate) fn note(self) -> &'static str {
        match self {
            Self::SignIn => {
                "The native Tangent Account sheet, drawn from its own artwork, copy and layout. Fields take no text and nothing is sent."
            }
            Self::Recovery => {
                "The recovery key, shown once, and resetting a forgotten password with it."
            }
            Self::Account => {
                "Changing the password, the email address and both keys, and erasing the account."
            }
            Self::SignedOut => {
                "Signing out of this Mac, and the sheet when sync is off or Keychain is locked."
            }
            Self::Status => {
                "What the signed-in sheet says while sync runs, and when it needs attention."
            }
            Self::Deletions => {
                "Uploads pause before deletions reach other devices. The review, and each way it ends."
            }
            Self::Earlier => "Going back to a moment before something went missing or was changed.",
            Self::Devices => "Signed-in devices with their open tabs, and signing the others out.",
            Self::Autofill => {
                "Try the manager with sample records. Unlock and reveal actions stay in this gallery."
            }
            Self::Notices => {
                "Real chrome elements on a host of the gallery's own: their presses reach no window."
            }
        }
    }

    /// How many previews the page shows, without building them.
    pub(crate) fn count(self) -> usize {
        match self {
            Self::Autofill => AUTOFILL_CELLS.len(),
            Self::Notices => 1,
            page => SHOWN.iter().filter(|(shown, ..)| *shown == page).count(),
        }
    }
}

/// One page of the catalog, built for `room` points of width.
pub(crate) fn section(
    cx: &mut Cx,
    page: CatalogPage,
    facts: &CatalogFacts,
    sandbox: &Rc<Host>,
    say: &Say,
    room: f32,
) -> Section {
    let dark = cx.theme().dark;
    let (width, cells) = match page {
        CatalogPage::Autofill => return autofill(cx, sandbox, room),
        CatalogPage::Notices => (
            SHEET_W,
            vec![Cell {
                name: "Profile Rebind Notice".into(),
                height: NOTICE_H,
                element: rebind_cell(cx, facts, sandbox),
            }],
        ),
        page => (
            SHEET_W,
            SHOWN
                .iter()
                .filter(|(shown, ..)| *shown == page)
                // Its heading and the room under it.
                .filter_map(|(_, name, heading)| {
                    sheet(name).map(|sheet| Cell {
                        name: heading.to_string(),
                        height: sheet.height + 54.0,
                        element: sheet_element(sheet, dark, say),
                    })
                })
                .collect(),
        ),
    };
    Section {
        key: page.key(),
        width,
        cells,
    }
}

impl CatalogPage {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 10] = [
        Self::SignIn,
        Self::Recovery,
        Self::Account,
        Self::SignedOut,
        Self::Status,
        Self::Deletions,
        Self::Earlier,
        Self::Devices,
        Self::Autofill,
        Self::Notices,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::SignIn => "catalog-sign-in",
            Self::Recovery => "catalog-recovery",
            Self::Account => "catalog-account",
            Self::SignedOut => "catalog-signed-out",
            Self::Status => "catalog-status",
            Self::Deletions => "catalog-deletions",
            Self::Earlier => "catalog-earlier",
            Self::Devices => "catalog-devices",
            Self::Autofill => "catalog-autofill",
            Self::Notices => "catalog-notices",
        }
    }
}

/// The Autofill manager's previews: heading, category and status.
const AUTOFILL_CELLS: [(&str, &str, &str); 4] = [
    ("Locked", "passwords", "locked"),
    ("Saved passwords", "passwords", "ready"),
    ("Saved addresses", "addresses", "ready"),
    ("Payment methods", "payments", "ready"),
];

fn autofill(cx: &mut Cx, sandbox: &Rc<Host>, room: f32) -> Section {
    let width = room.clamp(300.0, 1100.0);
    let height = 540.0;
    let cells = AUTOFILL_CELLS
        .into_iter()
        .map(|(name, category, status)| Cell {
            name: name.into(),
            height,
            element: super::secant_saved_data::preview(
                cx, sandbox, category, status, width, height,
            ),
        })
        .collect();
    let page = CatalogPage::Autofill;
    Section {
        key: page.key(),
        width,
        cells,
    }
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
const CARD_INSET: f32 = 14.0;
const ICON_SIZE: f32 = 18.0;
const PANEL_H: f32 = 212.0;
const ROW_H: f32 = 52.0;

/// The artwork `secant_account.rs` exports and the sheet embeds: the panel,
/// then 25 rows of controls, at twice the size.
const ART_LIGHT: &[u8] = include_bytes!("../../../tangent-chromium/browser/sync/account-light.png");
const ART_DARK: &[u8] = include_bytes!("../../../tangent-chromium/browser/sync/account-dark.png");

/// Rows of the artwork that aren't buttons, as `AccountPart` numbers them.
/// The pages name the others themselves; a button's hovered and pressed rows
/// follow its own.
const FIELD: u32 = 0;
const FOCUS: u32 = 1;
const CLOSE: u32 = 11;
const CARD: u32 = 17;
const LAPTOP: u32 = 21;
const ICONS: u32 = 22;
const ICONS_IN_ROW: u32 = 12;
const ICON_CELL: f32 = 36.0;

/// A cut piece's place: (dark, left, top, width, height), the measures as
/// bits.
type PieceKey = (bool, u32, u32, u32, u32);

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
            *slot = Bitmap::from_png(if dark { ART_DARK } else { ART_LIGHT })
                .map_err(|error| log::error!("account art: {error}"))
                .ok();
        }
        slot.clone()
    })
}

/// The piece of the artwork at `(left, top)`, `width` × `height` points:
/// what `DrawAccountArt` takes for a view of that size.
fn piece(dark: bool, left: f32, top: f32, width: f32, height: f32) -> Option<Bitmap> {
    let key = (
        dark,
        left.to_bits(),
        top.to_bits(),
        width.to_bits(),
        height.to_bits(),
    );
    PIECES.with(|pieces| {
        pieces
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let art = art(dark)?;
                let scale = art.width() as f32 / SHEET_W;
                let (x, y) = (
                    (left * scale).round() as usize,
                    (top * scale).round() as usize,
                );
                let (w, h) = (
                    (width * scale).round() as usize,
                    (height * scale).round() as usize,
                );
                if w == 0 || h == 0 || x + w > art.width() as usize || y + h > art.height() as usize
                {
                    return None;
                }
                let stride = art.width() as usize * 4;
                let mut rgba = Vec::with_capacity(w * h * 4);
                for row in y..y + h {
                    rgba.extend_from_slice(
                        &art.pixels()[row * stride + x * 4..row * stride + (x + w) * 4],
                    );
                }
                Bitmap::from_premultiplied_rgba(w as u32, h as u32, rgba).ok()
            })
            .clone()
    })
}

/// A piece of one row of the artwork, over its whole box.
fn art_layer(dark: bool, row: u32, width: f32, height: f32) -> Option<El> {
    let top = PANEL_H + row as f32 * ROW_H + (ROW_H - height) / 2.0;
    piece(dark, (SHEET_W - width) / 2.0, top, width, height)
        .map(|bitmap| image(&bitmap).inset(0.0).fit(Fit::Stretch).decorative())
}

/// The panel behind a sheet `height` tall: its sky and both pairs of
/// corners at their own size, the plain middle stretched, as the sheet's
/// canvas draws it.
fn panel_art(dark: bool) -> El {
    let slice = |top: f32, height: f32| {
        piece(dark, 0.0, top, SHEET_W, height)
            .map(|bitmap| image(&bitmap).fit(Fit::Stretch).decorative())
    };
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
    account_color_alpha(dark, light, on_dark, 1.0)
}

fn account_color_alpha(dark: bool, light: u32, on_dark: u32, alpha: f32) -> Paint {
    let rgb = if dark { on_dark } else { light };
    Paint::rgba8(
        (rgb >> 16) as u8,
        (rgb >> 8) as u8,
        rgb as u8,
        (alpha * 255.0).round() as u8,
    )
}

const LINK: (u32, u32) = (0x484eac, 0xb8beff);
const RED: (u32, u32) = (0xb12a37, 0xffaaaa);
const INK: (u32, u32) = (0x222330, 0xf7f7fa);

// --- The sheet's pages --------------------------------------------------------

/// One page of the sheet, as its own test saw it (`Describe` in
/// `scripts/account-sheet-test.mm`).
#[derive(serde::Deserialize)]
struct Sheet {
    name: String,
    title: String,
    height: f32,
    parts: Vec<Piece>,
}

/// One thing on a page or on a card.
#[derive(serde::Deserialize)]
struct Piece {
    /// Left, top, width and height, from the page's or the card's corner.
    at: [f32; 4],
    #[serde(flatten)]
    is: Is,
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Is {
    Text {
        words: String,
        size: f32,
        weight: f32,
        /// RGBA in the light and the dark appearance.
        ink: [u32; 2],
        /// The height of a line, and how many there may be (0: any).
        line: f32,
        lines: u32,
        mono: bool,
        right: bool,
    },
    /// `right` is what stays free after its text.
    Field {
        words: String,
        typed: String,
        on: bool,
        centred: bool,
        right: f32,
    },
    /// Shows or hides what is in a field.
    Eye {
        words: String,
        icon: u32,
        enabled: bool,
    },
    /// A button of the artwork: `art` is its first row there.
    Button {
        words: String,
        art: u32,
        enabled: bool,
    },
    /// A whole row of a card.
    Row {
        words: String,
        icon: u32,
        leaves: bool,
        leads_on: bool,
        enabled: bool,
    },
    /// A short link at the end of a field's name.
    Aside {
        words: String,
        enabled: bool,
    },
    /// Shows or hides the tabs of one device.
    Tabs {
        words: String,
        on: bool,
    },
    Check {
        words: String,
        size: f32,
        on: bool,
    },
    Date {
        words: String,
    },
    /// A list on a card, `content` tall, which scrolls when the card isn't.
    Card {
        parts: Vec<Piece>,
        rules: Vec<f32>,
        content: f32,
    },
    Icon {
        icon: u32,
    },
    Laptop,
    Warning,
}

/// Every page the sheet's test goes through, by name.
fn recorded() -> &'static [Sheet] {
    static PAGES: std::sync::LazyLock<Vec<Sheet>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("account_pages.json"))
            .map_err(|error| log::error!("account pages: {error}"))
            .unwrap_or_default()
    });
    &PAGES
}

fn sheet(name: &str) -> Option<&'static Sheet> {
    recorded().iter().find(|sheet| sheet.name == name)
}

/// The pages the gallery shows: where, the page's own name, and its heading.
const SHOWN: [(CatalogPage, &str, &str); 58] = {
    use CatalogPage::*;
    [
        (SignIn, "email", "Sign Up · Email"),
        (SignIn, "invalid", "Sign Up · Invalid Email"),
        (SignIn, "code", "Sign Up · Code"),
        (SignIn, "expired", "Sign Up · Code Expired"),
        (SignIn, "password", "Sign Up · Password"),
        (SignIn, "shown", "Sign Up · Password Shown"),
        (SignIn, "mismatch", "Sign Up · Passwords Differ"),
        (SignIn, "signin", "Sign In · Password"),
        (SignIn, "withoutpassword", "Sign In · Without The Password"),
        (SignIn, "success", "Signed In"),
        (Recovery, "firstkey", "Recovery Key Shown Once"),
        (Recovery, "firstkeytrouble", "Recovery Key · Sync Stopped"),
        (Recovery, "recoverycode", "Reset · Code"),
        (Recovery, "recovery", "Reset · Recovery Key"),
        (Account, "account", "Account"),
        (Account, "accountpending", "Account · Email Change Waiting"),
        (Account, "changepassword", "Change Password"),
        (Account, "wrongpassword", "Change Password · Wrong Password"),
        (Account, "changeemail", "Change Email"),
        (Account, "proof", "Change Email · Code"),
        (Account, "waits", "Change Email · Waiting"),
        (Account, "newrecoverykey", "New Recovery Key"),
        (Account, "newkey", "New Recovery Key · Shown Once"),
        (Account, "newencryptionkey", "New Encryption Key"),
        (Account, "mustwait", "Too Early For This Device"),
        (Account, "erase", "Erase Account"),
        (SignedOut, "signout", "Sign Out · Keep Or Remove"),
        (SignedOut, "signoutunsent", "Sign Out · Changes Not Sent"),
        (SignedOut, "signoutunknown", "Sign Out · Couldn’t Check"),
        (SignedOut, "remove", "Sign Out · Remove Everything"),
        (
            SignedOut,
            "removeunsent",
            "Sign Out · Remove Unsent Changes",
        ),
        (SignedOut, "removing", "Sign Out · Removing"),
        (SignedOut, "notremoved", "Sign Out · Nothing Removed"),
        (SignedOut, "signedout", "Sign Out · Done"),
        (SignedOut, "unavailable", "Unavailable"),
        (SignedOut, "locked", "Session Locked"),
        (Status, "active", "Status · Connected"),
        (Status, "connecting", "Status · Connecting"),
        (Status, "offline", "Status · Offline"),
        (Status, "kept", "Status · Kept Local Data"),
        (Status, "update", "Status · Update Needed"),
        (Status, "remote", "Status · Signed Out Remotely"),
        (Status, "full", "Status · Account Full"),
        (Status, "attention", "Status · Needs Attention"),
        (Status, "choices", "Cookies"),
        (Deletions, "pending", "Deletions · Uploads Paused"),
        (Deletions, "deletions", "Deletions · Review"),
        (Deletions, "checking", "Deletions · Checking"),
        (Deletions, "confirmed", "Deletions · Confirmed"),
        (Deletions, "restoring", "Deletions · Restoring"),
        (Deletions, "updated", "Deletions · Changed Meanwhile"),
        (Deletions, "stale", "Deletions · Stale Review"),
        (Earlier, "past", "Earlier Data · Moment"),
        (Earlier, "found", "Earlier Data · What Changed"),
        (Devices, "devices", "Devices"),
        (Devices, "devicetabs", "Devices · Open Tabs"),
        (Devices, "signoutother", "Devices · Sign Out One"),
        (Devices, "signoutothers", "Devices · Sign Out All Others"),
    ]
};

/// What a press on `words` says.
fn said(control: El, words: &str, say: &Say) -> El {
    let say = say.clone();
    let heard = format!("Tangent Account · {words}");
    control
        .role(Role::Button)
        .label(words.to_string())
        .cursor(Cursor::Pointer)
        .on_press(move |act| say(act, heard.clone()))
}

/// How far a pressed control shrinks: the smaller it is, the more it gives.
fn give(width: f32) -> f32 {
    if width > 200.0 { 0.985 } else { 0.95 }
}

/// What lies behind a row or an icon while it's hovered or pressed.
fn wash(dark: bool, [_, _, width, height]: [f32; 4], [x, y]: [f32; 2], radius: f32) -> El {
    let paint = move |alpha| account_color_alpha(dark, 0x252035, 0xffffff, alpha);
    el().left(x)
        .top(y)
        .size(width - 2.0 * x, height - 2.0 * y)
        .radius(radius)
        .decorative()
        .fill(paint(0.0))
        .hover(move |s| s.fill(paint(0.05)))
        .pressed(move |s| s.fill(paint(0.1)))
        .animate_look(motion::SNAPPY)
}

/// A short link: underlined under the pointer, fainter under a press.
fn link(words: &str, size: f32, width: f32, ink: Paint) -> El {
    let line = ink;
    stack()
        .decorative()
        .pressed(|s| s.opacity(0.65))
        .child(
            text(words.to_string())
                .font_size(size)
                .weight(500.0)
                .ink(ink)
                .left(4.0)
                .top(3.0),
        )
        .child(
            el().left(4.0)
                .top(size + 4.5)
                .size(width, 1.0)
                .decorative()
                .hover(move |s| s.fill(line)),
        )
}

/// The icon at `index` of the artwork, as `DrawAccountIcon` finds it.
fn sheet_icon(dark: bool, index: u32) -> El {
    let cells = ICON_CELL * ICONS_IN_ROW as f32;
    let left = (SHEET_W - cells) / 2.0 + ((index % ICONS_IN_ROW) as f32 + 0.5) * ICON_CELL
        - ICON_SIZE / 2.0;
    let top = PANEL_H + ((ICONS + index / ICONS_IN_ROW) as f32 + 0.5) * ROW_H - ICON_SIZE / 2.0;
    stack().size(ICON_SIZE, ICON_SIZE).decorative().children(
        piece(dark, left, top, ICON_SIZE, ICON_SIZE)
            .map(|bitmap| image(&bitmap).inset(0.0).decorative()),
    )
}

/// A button of the artwork, with its resting, hovered and pressed pieces and
/// its title over them.
fn button(
    dark: bool,
    art: u32,
    [_, _, width, height]: [f32; 4],
    words: &str,
    enabled: bool,
    say: &Say,
) -> El {
    let layer = |state| art_layer(dark, art + state, width, height);
    let rest = layer(0).map(|rest| rest.opacity(if enabled { 1.0 } else { 0.6 }));
    let mut button = stack().children(rest);
    if enabled {
        button = button
            .children(layer(1).map(|hover| {
                hover
                    .opacity(0.0)
                    .hover(|s| s.opacity(1.0))
                    .pressed(|s| s.opacity(0.0))
                    .animate_look(motion::SNAPPY)
            }))
            .children(layer(2).map(|pressed| pressed.opacity(0.0).pressed(|s| s.opacity(1.0))))
            .press_scale(give(width));
    }
    if art != CLOSE {
        // Disabled titles keep three quarters of their ink.
        let alpha = if enabled { 1.0 } else { 0.75 };
        let (size, weight, (light, on_dark)) = match art {
            5 => (14.0, 600.0, RED),
            8 => (13.0, 500.0, LINK),
            14 => (14.0, 600.0, (0xffffff, 0xffffff)),
            18 => (12.5, 600.0, INK),
            _ => (14.0, 600.0, (0xffffff, 0x1a1b23)),
        };
        let title = text(words.to_string())
            .font_size(size)
            .weight(weight)
            .ink(account_color_alpha(dark, light, on_dark, alpha));
        button = button.child(
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .decorative()
                .child(title),
        );
    }
    if enabled {
        said(button, words, say)
    } else {
        button.role(Role::Button).label(words.to_string())
    }
}

/// A small box with a check mark, as a system checkbox.
fn check(dark: bool, words: &str, size: f32, on: bool) -> El {
    let mark = icon(&glyph(Glyph::Check))
        .size(11.0, 11.0)
        .ink(Paint::white(1.0))
        .decorative();
    let blank = if dark {
        Paint::white(0.14)
    } else {
        Paint::black(0.1)
    };
    let square = row()
        .size(15.0, 15.0)
        .radius(4.5)
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative()
        .fill(if on {
            account_color(dark, 0x0088ff, 0x0091ff)
        } else {
            blank
        })
        .children(on.then_some(mark));
    let ink = if dark {
        Paint::white(0.85)
    } else {
        Paint::black(0.85)
    };
    row().align(Align::Center).gap(6.0).child(square).child(
        text(words.to_string())
            .font_size(size)
            .weight(if size > 13.0 { 500.0 } else { 400.0 })
            .ink(ink),
    )
}

/// A card: its three slices of the artwork, its lines, and what is on it.
fn card(
    dark: bool,
    [_, _, width, height]: [f32; 4],
    parts: &'static [Piece],
    rules: &[f32],
    content: f32,
    say: &Say,
) -> El {
    let end = 22.0;
    let slice = |top: f32, height: f32| {
        piece(
            dark,
            (SHEET_W - width) / 2.0,
            PANEL_H + CARD as f32 * ROW_H + top,
            width,
            height,
        )
        .map(|bitmap| image(&bitmap).fit(Fit::Stretch).decorative())
    };
    let art = column()
        .inset(0.0)
        .decorative()
        .pass_through()
        .children(slice(0.0, end).map(|top| top.size(width, end)))
        .children(slice(end, ROW_H - 2.0 * end).map(|middle| middle.width(width).grow()))
        .children(slice(ROW_H - end, end).map(|foot| foot.size(width, end)));
    let line = account_color_alpha(dark, 0x252035, 0xffffff, 0.1);
    let rows = stack()
        .size(width, content)
        .shrink(0.0)
        .children(rules.iter().map(|y| {
            el().left(CARD_INSET)
                .top(*y)
                .size(width - 2.0 * CARD_INSET, 0.5)
                .fill(line)
                .decorative()
        }))
        .children(parts.iter().map(|part| place(dark, part, say)));
    let list = column().inset(0.0).child(rows);
    stack().child(art).child(if content > height {
        list.scroll()
    } else {
        list
    })
}

/// One thing of a page, where the sheet has it.
fn place(dark: bool, part: &'static Piece, say: &Say) -> El {
    let [left, top, width, height] = part.at;
    let drawn = match &part.is {
        Is::Text {
            words,
            size,
            weight,
            ink,
            line,
            lines,
            mono,
            right,
        } => {
            let rgba = ink[dark as usize];
            let label = text(words.clone())
                .font_size(*size)
                .weight(*weight)
                .line_height(line / size)
                .font(if *mono { Font::Mono } else { Font::System })
                .text_align(if *right {
                    TextAlign::End
                } else {
                    TextAlign::Start
                })
                .ink(Paint::rgba8(
                    (rgba >> 24) as u8,
                    (rgba >> 16) as u8,
                    (rgba >> 8) as u8,
                    rgba as u8,
                ));
            let label = match lines {
                0 => label.wrap(),
                1 => label.truncate(),
                lines => label.wrap().max_lines(*lines),
            };
            // AppKit keeps two points free on both sides of a label's words.
            return label.left(left + 2.0).top(top).width(width - 4.0);
        }
        Is::Field {
            words,
            typed,
            on,
            centred,
            right,
        } => {
            let empty = typed.is_empty();
            let ink = if empty {
                (0x7d7f8e, 0x8a8c99)
            } else {
                (0x000000, 0xffffff)
            };
            let shown = text(if empty { words } else { typed }.clone())
                .font_size(15.0)
                .ink(account_color(dark, ink.0, ink.1))
                .text_align(if *centred {
                    TextAlign::Center
                } else {
                    TextAlign::Start
                })
                .truncate()
                .grow();
            stack()
                .children(art_layer(
                    dark,
                    if *on { FOCUS } else { FIELD },
                    width,
                    height,
                ))
                .child(
                    row()
                        .inset(0.0)
                        .padding_sides([if *centred { *right } else { 13.0 }, 0.0, *right, 0.0])
                        .align(Align::Center)
                        .child(shown),
                )
        }
        Is::Eye {
            words,
            icon,
            enabled,
        } => {
            let mark = sheet_icon(dark, *icon)
                .left((width - ICON_SIZE) / 2.0)
                .top((height - ICON_SIZE) / 2.0);
            let eye = stack();
            if *enabled {
                let mark = mark
                    .opacity(0.75)
                    .hover(|s| s.opacity(1.0))
                    .animate_look(motion::SNAPPY);
                said(
                    eye.child(wash(dark, part.at, [3.0, 3.0], 9.0))
                        .child(mark)
                        .press_scale(give(width)),
                    words,
                    say,
                )
            } else {
                eye.child(mark.opacity(0.4))
                    .role(Role::Button)
                    .label(words.clone())
            }
        }
        Is::Button {
            words,
            art,
            enabled,
        } => button(dark, *art, part.at, words, *enabled, say),
        Is::Row {
            words,
            icon: which,
            leaves,
            leads_on,
            enabled,
        } => {
            let (light, on_dark) = if *leaves { RED } else { INK };
            let row = stack()
                .children(enabled.then(|| wash(dark, part.at, [5.0, 4.0], 11.0)))
                .child(
                    sheet_icon(dark, *which)
                        .left(CARD_INSET)
                        .top((height - ICON_SIZE) / 2.0),
                )
                .child(
                    row()
                        .inset(0.0)
                        .padding_sides([CARD_INSET + ICON_SIZE + 12.0, 0.0, 0.0, 0.0])
                        .align(Align::Center)
                        .decorative()
                        .child(
                            text(words.clone())
                                .font_size(14.0)
                                .weight(500.0)
                                .ink(account_color(dark, light, on_dark)),
                        ),
                )
                .children(leads_on.then(|| {
                    let ink = account_color_alpha(dark, 0x626370, 0xb1b2bf, 0.8);
                    icon(&glyph(Glyph::ChevronRight))
                        .size(18.0, 18.0)
                        .left(width - CARD_INSET - 13.75)
                        .top(height / 2.0 - 9.0)
                        .ink(ink)
                        .decorative()
                }))
                .opacity(if *enabled { 1.0 } else { 0.5 });
            if *enabled {
                said(row.press_scale(give(width)), words, say)
            } else {
                row.role(Role::Button).label(words.clone())
            }
        }
        Is::Aside { words, enabled } => {
            let shown = link(
                words,
                13.0,
                width - 8.0,
                account_color_alpha(dark, LINK.0, LINK.1, if *enabled { 1.0 } else { 0.5 }),
            );
            let aside = stack().child(shown.inset(0.0));
            if *enabled {
                said(aside.press_scale(give(width)), words, say)
            } else {
                aside.role(Role::Button).label(words.clone())
            }
        }
        Is::Tabs { words, on } => {
            let ink = account_color(dark, LINK.0, LINK.1);
            let chevron = icon(&glyph(if *on {
                Glyph::ChevronDown
            } else {
                Glyph::ChevronRight
            }))
            .size(12.0, 12.0)
            .left(width - 14.5)
            .top((height - 12.0) / 2.0 + 0.5)
            .ink(ink)
            .decorative();
            said(
                stack()
                    .child(
                        link(words, 12.0, width - 20.0, ink)
                            .inset(0.0)
                            .child(chevron),
                    )
                    .press_scale(give(width)),
                words,
                say,
            )
        }
        Is::Check { words, size, on } => check(dark, words, *size, *on),
        Is::Date { words } => {
            let ink = account_color(dark, INK.0, INK.1);
            let arrow = |which| icon(&glyph(which)).size(11.0, 11.0).ink(ink).decorative();
            let stepper = column()
                .size(15.0, 22.0)
                .radius(5.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .decorative()
                .fill(if dark {
                    Paint::white(0.12)
                } else {
                    Paint::black(0.07)
                });
            row()
                .align(Align::Center)
                .justify(Justify::End)
                .gap(5.0)
                .child(text(words.clone()).font_size(14.0).ink(ink))
                .child(
                    stepper
                        .child(arrow(Glyph::ChevronUp))
                        .child(arrow(Glyph::ChevronDown)),
                )
        }
        Is::Card {
            parts,
            rules,
            content,
        } => card(dark, part.at, parts, rules, *content, say),
        Is::Icon { icon } => sheet_icon(dark, *icon),
        Is::Laptop => stack()
            .decorative()
            .children(art_layer(dark, LAPTOP, width, height)),
        Is::Warning => icon(&glyph(Glyph::TriangleAlert))
            .ink(account_color(dark, RED.0, RED.1))
            .decorative(),
    };
    drawn.left(left).top(top).size(width, height)
}

/// One page of the sheet, drawn as the sheet lays it out.
fn sheet_element(sheet: &'static Sheet, dark: bool, say: &Say) -> El {
    stack()
        .key(format!("catalog-sheet-{}", sheet.name))
        .size(SHEET_W, sheet.height)
        .role(Role::Group)
        .label(format!("{} preview", sheet.title))
        .shadow(Shadow::drop(6.0, 22.0).paint(Paint::black(if dark { 0.42 } else { 0.18 })))
        .shadow(Shadow::drop(1.0, 3.0).paint(Paint::black(0.12)))
        .radius(super::secant_about::PANEL_RADIUS)
        .squircle()
        .child(panel_art(dark))
        .children(sheet.parts.iter().map(|part| place(dark, part, say)))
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
                '\'' if chars.get(i + 2) == Some(&'\'')
                    || (chars.get(i + 1) == Some(&'\\') && chars.get(i + 3) == Some(&'\'')) =>
                {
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
            // A format that is all values, like "%@ · %@", says nothing itself.
            if !template.contains("%@") || template.replace("%@", "").trim().len() < 8 {
                return false;
            }
            let parts: Vec<&str> = template.split("%@").collect();
            let (first, last) = (parts[0], parts[parts.len() - 1]);
            if !shown.starts_with(first)
                || !shown.ends_with(last)
                || shown.len() < first.len() + last.len()
            {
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

    /// Pages that only differ in what the pointer does, in sample values, or
    /// in a build for the local lab.
    const LEFT_OUT: [&str; 9] = [
        "hover",
        "pressed",
        "devicesmany",
        "devicesone",
        "signoutone",
        "removeone",
        "removeunknown",
        "lab",
        "labcode",
    ];

    /// The sheet's pages are read whole, and each is shown once or left out on
    /// purpose: a new page fails here until somebody decides.
    #[test]
    fn every_page_is_shown_or_left_out() {
        let mut decided: Vec<&str> = SHOWN
            .iter()
            .map(|(_, name, _)| *name)
            .chain(LEFT_OUT)
            .collect();
        let mut pages: Vec<&str> = recorded().iter().map(|sheet| sheet.name.as_str()).collect();
        decided.sort_unstable();
        pages.sort_unstable();
        assert_eq!(decided, pages);
        let total: usize = CatalogPage::ALL
            .into_iter()
            .filter(|page| !matches!(page, CatalogPage::Autofill | CatalogPage::Notices))
            .map(CatalogPage::count)
            .sum();
        assert_eq!(total, SHOWN.len());
        assert!(
            CatalogPage::ALL.into_iter().all(|page| page.count() > 0),
            "no empty page"
        );
    }

    /// The words under a title of `-showMessage:`.
    fn detail(name: &str) -> &'static str {
        let words = |part: &'static Piece| match &part.is {
            Is::Text { words, .. } => Some(words.as_str()),
            _ => None,
        };
        sheet(name)
            .unwrap()
            .parts
            .iter()
            .filter_map(words)
            .nth(1)
            .unwrap()
    }

    /// The sheet's test speaks for the coordinator and the engine. What it has
    /// the sheet show has to be what they say.
    #[test]
    fn the_messages_are_the_real_ones() {
        let copy = native_copy();
        let elsewhere = [
            "signout",
            "signoutunsent",
            "signoutunknown",
            "remove",
            "removeunsent",
            "removing",
            "choices",
            "deletions",
        ];
        let messages = SHOWN.iter().filter(|(page, name, _)| {
            matches!(
                page,
                CatalogPage::SignedOut | CatalogPage::Status | CatalogPage::Deletions
            ) && !elsewhere.contains(name)
        });
        // The coordinator puts the reason after an outcome that ends a paragraph.
        let said = |words: &str| {
            native(&copy, words)
                || copy
                    .iter()
                    .any(|outcome| outcome.ends_with("\n\n") && words.starts_with(outcome.as_str()))
        };
        for (_, name, _) in messages.chain(&[(CatalogPage::Recovery, "firstkey", "")]) {
            assert!(
                said(detail(name)),
                "{name}: {:?} is nowhere in the app",
                detail(name)
            );
        }
        assert!(
            !said("Connected at last")
                && !said("Couldn’t sign out, so nothing was lost.\n\nOffline.")
        );
    }

    /// The artwork is the sheet's: 444 points wide, a 212-point panel and
    /// 25 rows of controls at twice the size, cut where the sheet cuts it.
    #[test]
    fn the_artwork_is_the_sheets() {
        for dark in [false, true] {
            let art = art(dark).expect("the art decodes");
            assert_eq!(
                (art.width(), art.height()),
                (888, 2 * (PANEL_H as u32 + 25 * ROW_H as u32))
            );
            let cut =
                || piece(dark, 26.0, PANEL_H + 2.0 * ROW_H, 392.0, ROW_H).expect("a primary piece");
            let primary = cut();
            assert_eq!((primary.width(), primary.height()), (784, 2 * ROW_H as u32));
            assert!(
                primary
                    .pixels()
                    .iter()
                    .skip(3)
                    .step_by(4)
                    .any(|alpha| *alpha > 0),
                "the button is drawn"
            );
            // A piece is cut once and kept.
            assert_eq!(cut().id(), primary.id());
        }
    }

    fn catalog_ui(dark: bool) -> (Ui, Rc<Host>, Rc<RefCell<Vec<String>>>) {
        let sandbox = sandbox_host();
        let view_sandbox = sandbox.clone();
        let said = Rc::new(RefCell::new(Vec::new()));
        let heard = said.clone();
        let say: Say = Rc::new(move |_, words| heard.borrow_mut().push(words));
        let facts = CatalogFacts::capture(&if dark {
            crate::theme::Theme::default_dark()
        } else {
            crate::theme::Theme::resolve(&crate::theme::SpaceTheme::preset_sand())
        });
        let spec = PALETTES[0].spec(if dark {
            Appearance::Dark
        } else {
            Appearance::Light
        });
        let mut ui = Ui::new(spec, move |cx| {
            let sections: Vec<Section> = CatalogPage::ALL
                .into_iter()
                .filter(|page| *page != CatalogPage::Autofill)
                .map(|page| section(cx, page, &facts, &view_sandbox, &say, SHEET_W))
                .collect();
            column()
                .width(SHEET_W)
                .gap(20.0)
                .scroll()
                .fill_height()
                .children(
                    sections
                        .into_iter()
                        .flat_map(|section| section.cells.into_iter().map(|cell| cell.element)),
                )
        });
        ui.frame_at(SHEET_W, 40_000.0, 10.0);
        (ui, sandbox, said)
    }

    #[test]
    fn every_state_builds_clean_in_both_appearances() {
        for dark in [false, true] {
            let (ui, _, _) = catalog_ui(dark);
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
            for (_, name, _) in SHOWN {
                let key = format!("catalog-sheet-{name}");
                let [_, _, width, height] =
                    ui.rect_of_key(&key).unwrap_or_else(|| panic!("no {key}"));
                assert_eq!(
                    [width, height],
                    [SHEET_W, sheet(name).unwrap().height],
                    "{name}"
                );
            }
        }
    }

    /// Presses on the previews only say what they would ask; the notice's
    /// own press reaches the sandbox, whose events go nowhere.
    #[test]
    fn presses_reach_no_window() {
        let (mut ui, sandbox, said) = catalog_ui(false);
        for label in [
            "Delete on all devices",
            "Review deletions",
            "Devices and open tabs",
        ] {
            let (x, y) = ui
                .find_label(label)
                .unwrap_or_else(|| panic!("no {label:?}"));
            ui.input(Input::PointerMove { x, y });
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.settle(SHEET_W, 40_000.0, 1.0 / 60.0, 30);
        }
        assert_eq!(
            said.borrow().as_slice(),
            [
                "Tangent Account · Delete on all devices",
                "Tangent Account · Review deletions",
                "Tangent Account · Devices and open tabs"
            ]
        );
        let (x, y) = ui.find_label(REBIND_SAMPLE).expect("the notice");
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.settle(SHEET_W, 40_000.0, 1.0 / 60.0, 30);
        let requests = sandbox.take_requests();
        assert_eq!(requests, [RootRequest::DismissRebindNotice]);
        assert_eq!(describe(&requests[0]).as_deref(), Some("Dismiss notice"));
        let state = sandbox_state();
        assert!(
            state.borrow().event_callback.is_none() && state.borrow().user_data.is_null(),
            "the sandbox has nowhere to send an event"
        );
    }

    /// Each state, in each appearance, to PNG: `TANGENT_SECANT_PNG_DIR`
    /// names the directory.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn catalog_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for dark in [false, true] {
            for (_, name, _) in SHOWN {
                let say: Say = Rc::new(|_, _| {});
                let view = sheet(name).unwrap();
                let spec = PALETTES[0].spec(if dark {
                    Appearance::Dark
                } else {
                    Appearance::Light
                });
                let mut ui = Ui::new(spec, move |_| {
                    column()
                        .padding(24.0)
                        .child(sheet_element(view, dark, &say))
                });
                let window = (SHEET_W + 48.0, view.height + 48.0);
                ui.frame_at(window.0, window.1, 10.0);
                super::super::secant_about::tests::snapshot(
                    &mut gpu,
                    &ui,
                    window,
                    &format!("account-{name}-{}", if dark { "dark" } else { "light" }),
                );
            }
        }
    }
}
