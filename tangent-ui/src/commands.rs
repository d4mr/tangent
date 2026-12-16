//! The command table: every Tangent command, one row each.
//!
//! The palette lists these rows, the host installs their key equivalents and
//! menu items from them, and every dispatched command id is resolved against
//! them. Nothing else names a command, and no label is ever a key:
//! dispatch matches on [`Command`], and a label is presentation only.
//!
//! A row answers four questions:
//! - what the command does: its [`Route`];
//! - which ids the host dispatches for it, when Rust runs it: Chromium
//!   commands Tangent takes over (Cmd+Y, Ctrl+Tab, Cmd+1..9), or ids of
//!   Tangent's own (Cmd+S, Ctrl+1..9);
//! - which key and menu the host binds it to;
//! - how the palette offers it.
//!
//! The host reads the binding half through `command_binding_at`
//! and installs it once into the main menu. It hands every command id it
//! executes to `window_run_command`, which answers whether this
//! table claims it; an unclaimed id keeps Chromium's behaviour.

use std::ffi::CStr;
use std::sync::LazyLock;

use crate::host_event::HostEvent;

// Chromium command ids (chrome_command_ids.h). The host static_asserts each
// against Chromium's own constant, and abi_drift holds every value here
// equal to its `TANGENT_COMMAND_*` define in the FFI header.
const COMMAND_IDC_RELOAD: i32 = 33002;
const COMMAND_IDC_NEW_WINDOW: i32 = 34000;
const COMMAND_IDC_NEW_TAB: i32 = 34014;
const COMMAND_IDC_CLOSE_TAB: i32 = 34015;
const COMMAND_IDC_SELECT_NEXT_TAB: i32 = 34016;
const COMMAND_IDC_SELECT_PREVIOUS_TAB: i32 = 34017;
const COMMAND_IDC_SELECT_TAB_0: i32 = 34018;
const COMMAND_IDC_SELECT_LAST_TAB: i32 = 34026;
const COMMAND_IDC_RESTORE_TAB: i32 = 34028;
const COMMAND_IDC_CYCLE_TO_NEXT_TAB: i32 = 34062;
const COMMAND_IDC_CYCLE_TO_PREV_TAB: i32 = 34063;
const COMMAND_IDC_COPY_URL: i32 = 34071;
const COMMAND_IDC_BOOKMARK_THIS_TAB: i32 = 35000;
const COMMAND_IDC_PRINT: i32 = 35003;
const COMMAND_IDC_FIND: i32 = 37000;
const COMMAND_IDC_ZOOM_PLUS: i32 = 38001;
const COMMAND_IDC_ZOOM_NORMAL: i32 = 38002;
const COMMAND_IDC_ZOOM_MINUS: i32 = 38003;
const COMMAND_IDC_FOCUS_LOCATION: i32 = 39001;
const COMMAND_IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY: i32 = 39007;
const COMMAND_IDC_DEV_TOOLS: i32 = 40004;
const COMMAND_IDC_SHOW_HISTORY: i32 = 40010;
const COMMAND_IDC_SHOW_DOWNLOADS: i32 = 40012;
const COMMAND_IDC_OPTIONS: i32 = 40015;
const COMMAND_IDC_ABOUT: i32 = 40018;

// Tangent's own command ids. Chromium's bounded commands end at 54034 and its
// menu placeholders grow down from 57343 (now 57310); the host
// static_asserts that this block sits between them.
const COMMAND_TANGENT_FIRST: i32 = 56000;
const COMMAND_TANGENT_TOGGLE_SIDEBAR: i32 = 56000;
const COMMAND_TANGENT_DOWNLOADS: i32 = 56001;
/// Ctrl+1..8; the Nth space is this id plus N.
const COMMAND_TANGENT_SELECT_SPACE_0: i32 = 56002;
/// Ctrl+9.
const COMMAND_TANGENT_SELECT_LAST_SPACE: i32 = 56010;
/// Split View's keys: Ctrl+Shift+=, -, S, O.
const COMMAND_TANGENT_ADD_SPLIT_VIEW: i32 = 56011;
const COMMAND_TANGENT_SEPARATE_SPLIT: i32 = 56012;
const COMMAND_TANGENT_SWAP_SPLIT_SIDES: i32 = 56013;
const COMMAND_TANGENT_FOCUS_OTHER_PANE: i32 = 56014;
const COMMAND_TANGENT_TOGGLE_URL_BAR: i32 = 56015;
const COMMAND_TANGENT_LAST: i32 = 56015;
const _: () = assert!(
    COMMAND_TANGENT_FIRST == COMMAND_TANGENT_TOGGLE_SIDEBAR
        && COMMAND_TANGENT_SELECT_SPACE_0 + 8 == COMMAND_TANGENT_SELECT_LAST_SPACE
        && COMMAND_TANGENT_ADD_SPLIT_VIEW == COMMAND_TANGENT_SELECT_LAST_SPACE + 1
        && COMMAND_TANGENT_SEPARATE_SPLIT == COMMAND_TANGENT_ADD_SPLIT_VIEW + 1
        && COMMAND_TANGENT_SWAP_SPLIT_SIDES == COMMAND_TANGENT_SEPARATE_SPLIT + 1
        && COMMAND_TANGENT_FOCUS_OTHER_PANE == COMMAND_TANGENT_SWAP_SPLIT_SIDES + 1
        && COMMAND_TANGENT_TOGGLE_URL_BAR == COMMAND_TANGENT_FOCUS_OTHER_PANE + 1
        && COMMAND_TANGENT_LAST == COMMAND_TANGENT_TOGGLE_URL_BAR,
    "Tangent's command block is contiguous: sidebar, downloads, nine spaces, four split keys, URL bar"
);

// Key modifier bits of a [`Key`] (`TangentCommandBindingInfo::modifiers`).
const COMMAND_MODIFIER_COMMAND: u8 = 1;
const COMMAND_MODIFIER_SHIFT: u8 = 2;
const COMMAND_MODIFIER_CONTROL: u8 = 4;
const COMMAND_MODIFIER_OPTION: u8 = 8;

// Where the menu bar shows a binding (`TangentCommandBinding::menu`).
const COMMAND_MENU_NONE: u8 = 0;
const COMMAND_MENU_VIEW: u8 = 1;
const COMMAND_MENU_WINDOW: u8 = 2;
const COMMAND_MENU_EDIT: u8 = 3;

/// `ui::KeyboardCode` (Windows virtual-key) values the table binds.
const VKEY_TAB: u16 = 0x09;
/// The `=`/`+` key.
const VKEY_OEM_PLUS: u16 = 0xBB;
/// The `-`/`_` key.
const VKEY_OEM_MINUS: u16 = 0xBD;

/// Only explicit builds offer the account service. A web page, extension
/// or profile preference cannot redirect a sign-in to another operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServicePage {
    Account,
    Feedback,
    Bug,
    Feature,
}

impl ServicePage {
    pub fn url(self) -> Option<String> {
        if self == Self::Account {
            let origin = match option_env!("TANGENT_SYNC_ORIGIN") {
                Some(tangent_sync_browser::SERVICE) => tangent_sync_browser::SERVICE,
                Some(tangent_sync_browser::LAB)
                    if cfg!(debug_assertions) || option_env!("TANGENT_LOCAL_LAB").is_some() =>
                {
                    tangent_sync_browser::LAB
                }
                _ => return None,
            };
            return Some(format!("{origin}/"));
        }
        let base = match option_env!("TANGENT_SERVICE_ORIGIN") {
            Some("https://account.tangent.place") => "https://account.tangent.place",
            Some("http://127.0.0.1:53613") if cfg!(debug_assertions) || option_env!("TANGENT_LOCAL_LAB").is_some() => "http://127.0.0.1:53613",
            _ => return None,
        };
        let path = match self {
            Self::Account | Self::Devices => "/",
            Self::Feedback => "/feedback",
            Self::Bug => "/bug",
            Self::Feature => "/feature",
        };
        Some(format!("{base}{path}"))
    }
}

/// A profile-local manager. Only the category crosses the event boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SavedData {
    Passwords,
    Addresses,
    Payments,
}

impl SavedData {
    fn key(self) -> &'static str {
        match self {
            Self::Passwords => "passwords",
            Self::Addresses => "addresses",
            Self::Payments => "payments",
        }
    }
}

/// Every Tangent command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    // Run by the window's chrome.
    NewTab,
    OpenLocation,
    FocusPrompts,
    SelectTab(Ordinal),
    NextTab,
    PreviousTab,
    SelectSpace(Ordinal),
    ToggleSidebar,
    ToggleUrlBarPlacement,
    NewSpace,
    CopyCurrentUrl,
    History,
    Downloads,
    ToggleWebKit,
    /// Open "Split with…" for the shown tab.
    AddSplitView,
    /// Separate the split the shown tab is a pane of.
    SeparateSplit,
    /// Exchange the shown split's panes (and their widths).
    SwapSplitSides,
    /// Make the shown split's other pane the active one.
    FocusOtherPane,
    /// Give the shown split's panes equal widths.
    ResetSplitRatio,
    // Sent to the host as an event.
    ToggleFrameRateMonitor,
    PictureInPicture,
    Settings,
    SavedData(SavedData),
    Service(ServicePage),
    About,
    SurfaceGallery,
    DevLab,
    Extensions,
    // Chromium commands the palette asks the host to run.
    ReopenClosedTab,
    SaveTab,
    CloseTab,
    FindInPage,
    TranslatePage,
    Reload,
    Print,
    NewWindow,
    ZoomIn,
    ZoomOut,
    ActualSize,
    DeveloperTools,
}

/// A numbered shortcut's target: the Nth entry (0-based, at most 7), or the
/// last. Cmd+9 and Ctrl+9 mean "the last", not "the ninth", as in Chromium.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ordinal {
    Nth(u8),
    Last,
}

impl Ordinal {
    /// Ctrl/Cmd+1..9 in order.
    const ALL: [Ordinal; 9] = [
        Ordinal::Nth(0),
        Ordinal::Nth(1),
        Ordinal::Nth(2),
        Ordinal::Nth(3),
        Ordinal::Nth(4),
        Ordinal::Nth(5),
        Ordinal::Nth(6),
        Ordinal::Nth(7),
        Ordinal::Last,
    ];

    /// Resolve against a list of `len` entries. Past the end is `None`.
    pub fn index_in(self, len: usize) -> Option<usize> {
        match self {
            Ordinal::Nth(n) => Some(usize::from(n)).filter(|&n| n < len),
            Ordinal::Last => len.checked_sub(1),
        }
    }

    /// The digit key that names it: 1..8, and 9 for the last.
    fn digit(self) -> u8 {
        match self {
            Ordinal::Nth(n) => n + 1,
            Ordinal::Last => 9,
        }
    }
}

/// What running a command does.
#[derive(Clone, Debug)]
pub enum Route {
    /// The window's chrome runs it ([`crate::frame::BrowserFrame::run_command`]).
    Window(WindowCommand),
    /// One host event.
    Host(HostEvent),
    /// The host runs this Chromium command through its one command funnel,
    /// exactly as a menu click would.
    Browser(i32),
}

/// A command the window's chrome runs. [`crate::frame::BrowserFrame::run_command`]
/// matches every variant with no catch-all, so a command routed here without
/// an executor fails to compile instead of logging at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    NewTab,
    OpenLocation,
    FocusPrompts,
    SelectTab(Ordinal),
    /// Ctrl+Tab (`forward`) and Ctrl+Shift+Tab.
    CycleTab {
        forward: bool,
    },
    SelectSpace(Ordinal),
    ToggleSidebar,
    ToggleUrlBarPlacement,
    NewSpace,
    CopyCurrentUrl,
    History,
    Downloads,
    ToggleWebKit,
    AddSplitView,
    SeparateSplit,
    SwapSplitSides,
    FocusOtherPane,
    ResetSplitRatio,
    Settings,
    Service(ServicePage),
    About,
    SurfaceGallery,
    DevLab,
}

/// A key equivalent: a `ui::KeyboardCode` and `COMMAND_MODIFIER_*` bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: u16,
    pub modifiers: u8,
}

impl Key {
    const fn new(modifiers: u8, code: u16) -> Self {
        Self { code, modifiers }
    }

    /// The menu-style glyphs for this key: modifiers in macOS order
    /// (⌃⌥⇧⌘), then the key.
    pub fn glyphs(self) -> String {
        let mut out = String::new();
        for (bit, glyph) in [
            (COMMAND_MODIFIER_CONTROL, '⌃'),
            (COMMAND_MODIFIER_OPTION, '⌥'),
            (COMMAND_MODIFIER_SHIFT, '⇧'),
            (COMMAND_MODIFIER_COMMAND, '⌘'),
        ] {
            if self.modifiers & bit != 0 {
                out.push(glyph);
            }
        }
        match self.code {
            VKEY_TAB => out.push('⇥'),
            VKEY_OEM_PLUS => out.push('='),
            VKEY_OEM_MINUS => out.push('-'),
            code => out.extend(char::from_u32(u32::from(code))),
        }
        out
    }
}

/// How the palette offers a command.
#[derive(Clone, Copy, Debug)]
pub struct PaletteEntry {
    /// Search words, space separated, lowercase. They list the row; they
    /// never run it.
    pub keywords: &'static str,
    /// What typed in full, and nothing else, makes Enter run this command
    /// instead of navigating or searching: lowercase, never a single word
    /// anyone types to search for (no "zoom", no "print", no letters).
    pub names: &'static [&'static str],
    pub glyph: &'static str,
}

/// One command's row.
#[derive(Clone, Copy, Debug)]
pub struct CommandRow {
    pub command: Command,
    /// The ids the host dispatches that Rust runs as this command. The first
    /// carries the key and the menu item; the rest are Chromium's other
    /// spellings of the same command (Cmd+Option+Right is Ctrl+Tab's twin).
    pub ids: &'static [i32],
    pub key: Option<Key>,
    /// `COMMAND_MENU_*`. NONE still installs the key, on a hidden item.
    pub menu: u8,
    /// Menu and palette title. `None` keeps a host menu item's own title.
    pub label: Option<&'static CStr>,
    pub palette: Option<PaletteEntry>,
    /// Writes a durable record; a sealed window refuses it.
    pub writes_durable: bool,
}

impl CommandRow {
    const fn new(command: Command) -> Self {
        Self {
            command,
            ids: &[],
            key: None,
            menu: COMMAND_MENU_NONE,
            label: None,
            palette: None,
            writes_durable: false,
        }
    }

    const fn claims(mut self, ids: &'static [i32]) -> Self {
        self.ids = ids;
        self
    }

    const fn key(mut self, modifiers: u8, code: u16, menu: u8) -> Self {
        self.key = Some(Key::new(modifiers, code));
        self.menu = menu;
        self
    }

    const fn palette(
        mut self,
        label: &'static CStr,
        keywords: &'static str,
        names: &'static [&'static str],
        glyph: &'static str,
    ) -> Self {
        self.label = Some(label);
        self.palette = Some(PaletteEntry {
            keywords,
            names,
            glyph,
        });
        self
    }

    const fn durable(mut self) -> Self {
        self.writes_durable = true;
        self
    }

    /// The title as text. Every label is a literal in this file and ASCII.
    pub fn label_str(&self) -> &'static str {
        self.label
            .and_then(|label| label.to_str().ok())
            .unwrap_or_default()
    }
}

const CMD: u8 = COMMAND_MODIFIER_COMMAND;
const SHIFT: u8 = COMMAND_MODIFIER_SHIFT;
const CTRL: u8 = COMMAND_MODIFIER_CONTROL;

const SELECT_TAB_IDS: [i32; 8] = [
    COMMAND_IDC_SELECT_TAB_0,
    COMMAND_IDC_SELECT_TAB_0 + 1,
    COMMAND_IDC_SELECT_TAB_0 + 2,
    COMMAND_IDC_SELECT_TAB_0 + 3,
    COMMAND_IDC_SELECT_TAB_0 + 4,
    COMMAND_IDC_SELECT_TAB_0 + 5,
    COMMAND_IDC_SELECT_TAB_0 + 6,
    COMMAND_IDC_SELECT_TAB_0 + 7,
];

const SELECT_SPACE_IDS: [i32; 8] = [
    COMMAND_TANGENT_SELECT_SPACE_0,
    COMMAND_TANGENT_SELECT_SPACE_0 + 1,
    COMMAND_TANGENT_SELECT_SPACE_0 + 2,
    COMMAND_TANGENT_SELECT_SPACE_0 + 3,
    COMMAND_TANGENT_SELECT_SPACE_0 + 4,
    COMMAND_TANGENT_SELECT_SPACE_0 + 5,
    COMMAND_TANGENT_SELECT_SPACE_0 + 6,
    COMMAND_TANGENT_SELECT_SPACE_0 + 7,
];

/// The palette's rows come first, in its rank order.
static ROWS: LazyLock<Vec<CommandRow>> = LazyLock::new(|| {
    use Command as C;
    let mut rows = vec![
        CommandRow::new(C::NewSpace)
            .palette(
                c"New Space",
                "new space create workspace",
                &["new space"],
                crate::icons::PLUS,
            )
            .durable(),
        CommandRow::new(C::ToggleSidebar)
            .claims(&[COMMAND_TANGENT_TOGGLE_SIDEBAR])
            .key(CMD, b'S' as u16, COMMAND_MENU_VIEW)
            .palette(
                c"Toggle Sidebar",
                "toggle sidebar hide show panel",
                &["toggle sidebar"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::ToggleUrlBarPlacement)
            .claims(&[COMMAND_TANGENT_TOGGLE_URL_BAR])
            .key(CMD | SHIFT, b'D' as u16, COMMAND_MENU_VIEW)
            .palette(
                c"Switch URL Bar Placement",
                "switch move url address bar placement top sidebar",
                &["switch url bar placement", "move address bar"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::CopyCurrentUrl)
            .claims(&[COMMAND_IDC_COPY_URL])
            .key(CMD | SHIFT, b'C' as u16, COMMAND_MENU_EDIT)
            .palette(
                c"Copy Current URL",
                "copy url link address",
                &["copy current url", "copy url"],
                crate::icons::LINK,
            ),
        CommandRow::new(C::History)
            .claims(&[COMMAND_IDC_SHOW_HISTORY])
            .key(CMD, b'Y' as u16, COMMAND_MENU_NONE)
            .palette(
                c"Show History",
                "history visited recent browsing back",
                &["show history", "history", "hist"],
                crate::icons::HISTORY,
            ),
        // Tangent's own id carries the menu item and Cmd+Shift+J. Chromium's
        // IDC_SHOW_DOWNLOADS has no key here (its Cmd+Option+L menu item is
        // deleted) and stays disabled, but it is still claimed: any Chromium
        // code that executes it reaches the Library, never the stock page.
        CommandRow::new(C::Downloads)
            .claims(&[COMMAND_TANGENT_DOWNLOADS, COMMAND_IDC_SHOW_DOWNLOADS])
            .key(CMD | SHIFT, b'J' as u16, COMMAND_MENU_WINDOW)
            .palette(
                c"Downloads",
                "downloads files library saved disk",
                &["downloads"],
                crate::icons::SQUARE_LIBRARY,
            ),
        CommandRow::new(C::NextTab)
            .claims(&[COMMAND_IDC_CYCLE_TO_NEXT_TAB, COMMAND_IDC_SELECT_NEXT_TAB])
            .key(CTRL, VKEY_TAB, COMMAND_MENU_NONE)
            .palette(
                c"Next Tab",
                "next tab cycle switch forward",
                &["next tab"],
                crate::icons::CHEVRON_RIGHT,
            ),
        CommandRow::new(C::PreviousTab)
            .claims(&[
                COMMAND_IDC_CYCLE_TO_PREV_TAB,
                COMMAND_IDC_SELECT_PREVIOUS_TAB,
            ])
            .key(CTRL | SHIFT, VKEY_TAB, COMMAND_MENU_NONE)
            .palette(
                c"Previous Tab",
                "previous tab cycle switch back",
                &["previous tab"],
                crate::icons::CHEVRON_LEFT,
            ),
        CommandRow::new(C::ReopenClosedTab).palette(
            c"Reopen Closed Tab",
            "reopen closed tab undo restore",
            &["reopen closed tab"],
            crate::icons::CORNER_DOWN_LEFT,
        ),
        CommandRow::new(C::SaveTab)
            .palette(
                c"Save Tab to Space",
                "save tab keep pin space",
                &["save tab to space"],
                crate::icons::BOOKMARK_PLUS,
            )
            .durable(),
        CommandRow::new(C::CloseTab).palette(
            c"Close Tab",
            "close tab",
            &["close tab"],
            crate::icons::X,
        ),
        CommandRow::new(C::FindInPage).palette(
            c"Find in Page",
            "find search page text",
            &["find in page"],
            crate::icons::SEARCH,
        ),
        CommandRow::new(C::TranslatePage).palette(
            c"Translate Page",
            "translate page language offline original",
            &["translate", "translate page", "show original"],
            crate::icons::TRANSLATE,
        ),
        CommandRow::new(C::Reload).palette(
            c"Reload Page",
            "reload refresh",
            &["reload page"],
            crate::icons::ROTATE_CW,
        ),
        CommandRow::new(C::Print).palette(c"Print", "print paper pdf", &[], crate::icons::FILE),
        CommandRow::new(C::NewWindow).palette(
            c"New Window",
            "new window",
            &["new window"],
            crate::icons::EXTERNAL,
        ),
        CommandRow::new(C::ZoomIn).palette(
            c"Zoom In",
            "zoom in bigger larger",
            &["zoom in"],
            crate::icons::PLUS,
        ),
        CommandRow::new(C::ZoomOut).palette(
            c"Zoom Out",
            "zoom out smaller",
            &["zoom out"],
            crate::icons::MINUS,
        ),
        CommandRow::new(C::ActualSize).palette(
            c"Actual Size",
            "zoom reset actual size 100",
            &["actual size"],
            crate::icons::SEARCH,
        ),
        CommandRow::new(C::DeveloperTools).palette(
            c"Developer Tools",
            "developer tools devtools inspect console",
            &["developer tools", "devtools"],
            crate::icons::SETTINGS,
        ),
        CommandRow::new(C::ToggleFrameRateMonitor).palette(
            c"Toggle Frame Rate Monitor",
            "fps monitor framerate performance frames per second",
            &["fps", "fps monitor", "frame rate monitor", "toggle frame rate monitor"],
            crate::icons::SETTINGS,
        ),
        CommandRow::new(C::PictureInPicture).palette(
            c"Picture in Picture",
            "pip video pop out floating picture",
            &["picture in picture", "pip"],
            crate::icons::PIP,
        ),
        CommandRow::new(C::Settings)
            .claims(&[COMMAND_IDC_OPTIONS])
            .palette(
                c"Settings",
                "settings preferences options configure passwords autofill privacy",
                &["settings"],
                crate::icons::SETTINGS,
            ),
        CommandRow::new(C::SavedData(SavedData::Passwords)).palette(
            c"Saved Passwords",
            "passwords saved logins credentials password manager autofill",
            &["passwords", "saved passwords", "password manager", "manage passwords", "saved logins"],
            crate::icons::SHIELD,
        ),
        CommandRow::new(C::SavedData(SavedData::Addresses)).palette(
            c"Saved Addresses",
            "saved addresses contact information phone email postal shipping autofill",
            &["saved addresses", "manage addresses", "autofill addresses"],
            crate::icons::MAP_PIN,
        ),
        CommandRow::new(C::SavedData(SavedData::Payments)).palette(
            c"Payment Methods",
            "payment methods saved cards credit debit bank accounts iban autofill",
            &["payment methods", "saved cards", "manage cards", "saved payment methods"],
            crate::icons::CLIPBOARD,
        ),
        CommandRow::new(C::Service(ServicePage::Account)).palette(
            c"Tangent Account",
            "tangent account sign in sync devices",
            &["tangent account", "sign in to tangent"],
            crate::icons::USER_ROUND,
        ),
        CommandRow::new(C::Service(ServicePage::Feedback)).palette(
            c"Send Feedback",
            "feedback suggestions contact tangent",
            &["send feedback", "feedback"],
            crate::icons::CLIPBOARD,
        ),
        CommandRow::new(C::Service(ServicePage::Bug)).palette(
            c"Report a Bug",
            "report bug issue broken problem",
            &["report a bug", "report bug", "bug report"],
            crate::icons::SHIELD,
        ),
        CommandRow::new(C::Service(ServicePage::Feature)).palette(
            c"Request a Feature",
            "request a feature feature request idea suggestion",
            &["request a feature", "feature request"],
            crate::icons::PLUS,
        ),
        CommandRow::new(C::About)
            .claims(&[COMMAND_IDC_ABOUT])
            .palette(
                c"About Tangent",
                "about tangent version build chromium webkit updates info",
                &["about tangent"],
                crate::icons::SETTINGS,
            ),
        CommandRow::new(C::SurfaceGallery).palette(
            c"Surface Gallery",
            "surface gallery preview prompts cards dialogs",
            &["surface gallery", "surfaces"],
            crate::icons::SQUARE_LIBRARY,
        ),
        CommandRow::new(C::DevLab).palette(
            c"UI Lab",
            "dev lab developer playground ui inspector debug flags hints reset",
            &["ui lab", "dev", "dev lab", "developer playground", "debug"],
            crate::icons::SETTINGS,
        ),
        CommandRow::new(C::Extensions).palette(
            c"Extensions",
            "extensions addons manage install",
            &["extensions"],
            crate::icons::PUZZLE,
        ),
        CommandRow::new(C::ToggleWebKit).palette(
            c"Play with WebKit",
            "webkit widevine drm fairplay netflix video engine switch chromium",
            &["webkit", "widevine", "play with webkit", "switch to webkit", "switch to chromium"],
            crate::icons::PIP,
        ),
        // Split View: Tangent's own ids, on Control+Shift so no Chromium
        // Command shortcut moves.
        CommandRow::new(C::AddSplitView)
            .claims(&[COMMAND_TANGENT_ADD_SPLIT_VIEW])
            .key(CTRL | SHIFT, VKEY_OEM_PLUS, COMMAND_MENU_NONE)
            .palette(
                c"Add Split View",
                "split view side by side two tabs panes pair",
                &["split", "split view", "add split view", "split with"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::SeparateSplit)
            .claims(&[COMMAND_TANGENT_SEPARATE_SPLIT])
            .key(CTRL | SHIFT, VKEY_OEM_MINUS, COMMAND_MENU_NONE)
            .palette(
                c"Separate Split",
                "separate split view unsplit panes",
                &["unsplit", "separate split", "separate tabs"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::SwapSplitSides)
            .claims(&[COMMAND_TANGENT_SWAP_SPLIT_SIDES])
            .key(CTRL | SHIFT, b'S' as u16, COMMAND_MENU_NONE)
            .palette(
                c"Swap Split Sides",
                "swap split sides panes left right exchange",
                &["swap split sides", "swap sides"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::FocusOtherPane)
            .claims(&[COMMAND_TANGENT_FOCUS_OTHER_PANE])
            .key(CTRL | SHIFT, b'O' as u16, COMMAND_MENU_NONE)
            .palette(
                c"Focus Other Pane",
                "focus other pane split switch side",
                &["focus other pane", "other pane"],
                crate::icons::PANEL_LEFT,
            ),
        CommandRow::new(C::ResetSplitRatio).palette(
            c"Reset Split to Equal Widths",
            "reset split equal widths half ratio panes",
            &["reset split", "equal widths", "reset split to equal widths"],
            crate::icons::PANEL_LEFT,
        ),
        // Cmd+T opens the new-tab entry surface, Cmd+L the address palette.
        // Chromium's own menu items keep their titles and keys.
        CommandRow::new(C::NewTab).claims(&[COMMAND_IDC_NEW_TAB]),
        CommandRow::new(C::OpenLocation).claims(&[COMMAND_IDC_FOCUS_LOCATION]),
        // Cmd+Opt+Shift+A: the keyboard path to a prompt card. The stock
        // command would focus a stock bubble on a hidden host.
        CommandRow::new(C::FocusPrompts)
            .claims(&[COMMAND_IDC_FOCUS_INACTIVE_POPUP_FOR_ACCESSIBILITY]),
    ];
    // Cmd+1..9 select the window's visible tabs. Chromium's own hidden
    // shortcuts dispatch these ids; Tangent claims them.
    for ordinal in Ordinal::ALL {
        let ids: &'static [i32] = match ordinal {
            Ordinal::Nth(n) => std::slice::from_ref(&SELECT_TAB_IDS[usize::from(n)]),
            Ordinal::Last => &[COMMAND_IDC_SELECT_LAST_TAB],
        };
        rows.push(CommandRow::new(C::SelectTab(ordinal)).claims(ids));
    }
    // Ctrl+1..9 select the window's spaces in rail order. Control, not
    // Command: Cmd+1..9 are the tabs above, and Cmd+Option+Left/Right are
    // Chromium's previous/next tab.
    for ordinal in Ordinal::ALL {
        let ids: &'static [i32] = match ordinal {
            Ordinal::Nth(n) => std::slice::from_ref(&SELECT_SPACE_IDS[usize::from(n)]),
            Ordinal::Last => &[COMMAND_TANGENT_SELECT_LAST_SPACE],
        };
        rows.push(CommandRow::new(C::SelectSpace(ordinal)).claims(ids).key(
            CTRL,
            u16::from(b'0' + ordinal.digit()),
            COMMAND_MENU_NONE,
        ));
    }
    rows
});

/// Every row.
pub fn rows() -> &'static [CommandRow] {
    &ROWS
}

/// The row of `command`. Every command has exactly one.
pub fn row(command: Command) -> &'static CommandRow {
    rows()
        .iter()
        .find(|row| row.command == command)
        .expect("every command has a row")
}

/// The command the host's `id` runs in Rust, if this table claims it.
pub fn claimed(id: i32) -> Option<Command> {
    rows()
        .iter()
        .find(|row| row.ids.contains(&id))
        .map(|row| row.command)
}

/// The palette's commands, in rank order. A sealed window offers none that
/// writes a durable record.
pub fn palette_commands(refuses_durable: bool) -> Vec<Command> {
    rows()
        .iter()
        .filter(|row| row.palette.is_some())
        .filter(|row| !matches!(row.command, Command::Service(page) if page.url().is_none()))
        .filter(|row| !(refuses_durable && row.writes_durable))
        .map(|row| row.command)
        .collect()
}

impl Command {
    /// What running this command does.
    pub fn route(self) -> Route {
        use Command as C;
        use WindowCommand as W;
        match self {
            C::NewTab => Route::Window(W::NewTab),
            C::OpenLocation => Route::Window(W::OpenLocation),
            C::FocusPrompts => Route::Window(W::FocusPrompts),
            C::SelectTab(ordinal) => Route::Window(W::SelectTab(ordinal)),
            C::NextTab => Route::Window(W::CycleTab { forward: true }),
            C::PreviousTab => Route::Window(W::CycleTab { forward: false }),
            C::SelectSpace(ordinal) => Route::Window(W::SelectSpace(ordinal)),
            C::ToggleSidebar => Route::Window(W::ToggleSidebar),
            C::ToggleUrlBarPlacement => Route::Window(W::ToggleUrlBarPlacement),
            C::NewSpace => Route::Window(W::NewSpace),
            C::CopyCurrentUrl => Route::Window(W::CopyCurrentUrl),
            C::History => Route::Window(W::History),
            C::Downloads => Route::Window(W::Downloads),
            C::ToggleWebKit => Route::Window(W::ToggleWebKit),
            C::AddSplitView => Route::Window(W::AddSplitView),
            C::SeparateSplit => Route::Window(W::SeparateSplit),
            C::SwapSplitSides => Route::Window(W::SwapSplitSides),
            C::FocusOtherPane => Route::Window(W::FocusOtherPane),
            C::ResetSplitRatio => Route::Window(W::ResetSplitRatio),
            C::ToggleFrameRateMonitor => Route::Host(HostEvent::ToggleFrameRateMonitor),
            C::PictureInPicture => Route::Host(HostEvent::PipToggle),
            C::Settings => Route::Window(W::Settings),
            C::SavedData(kind) => Route::Host(HostEvent::BrowserSettingAction {
                key: "saved_data".into(),
                value: kind.key().into(),
            }),
            C::Service(page) => Route::Window(W::Service(page)),
            C::About => Route::Window(W::About),
            C::SurfaceGallery => Route::Window(W::SurfaceGallery),
            C::DevLab => Route::Window(W::DevLab),
            C::Extensions => Route::Host(HostEvent::Navigate {
                target: "new_tab",
                input: "chrome://extensions".into(),
            }),
            C::ReopenClosedTab => Route::Browser(COMMAND_IDC_RESTORE_TAB),
            C::SaveTab => Route::Browser(COMMAND_IDC_BOOKMARK_THIS_TAB),
            C::CloseTab => Route::Browser(COMMAND_IDC_CLOSE_TAB),
            C::FindInPage => Route::Browser(COMMAND_IDC_FIND),
            C::TranslatePage => Route::Host(HostEvent::TranslatePage { receipt: None, refresh: false }),
            C::Reload => Route::Browser(COMMAND_IDC_RELOAD),
            C::Print => Route::Browser(COMMAND_IDC_PRINT),
            C::NewWindow => Route::Browser(COMMAND_IDC_NEW_WINDOW),
            C::ZoomIn => Route::Browser(COMMAND_IDC_ZOOM_PLUS),
            C::ZoomOut => Route::Browser(COMMAND_IDC_ZOOM_MINUS),
            C::ActualSize => Route::Browser(COMMAND_IDC_ZOOM_NORMAL),
            // The DevTools controller forces the page's internal owner into an
            // independent undocked window, exactly as Cmd+Option+I.
            C::DeveloperTools => Route::Browser(COMMAND_IDC_DEV_TOOLS),
        }
    }

    /// The query matches this command: its label or keywords contain it.
    pub fn matches(self, query_lc: &str) -> bool {
        let row = row(self);
        query_lc.is_empty()
            || row.label_str().to_lowercase().contains(query_lc)
            || row
                .palette
                .is_some_and(|entry| entry.keywords.contains(query_lc))
    }

    /// The query is one of this command's own [`PaletteEntry::names`], so
    /// Enter runs it rather than navigating. A keyword or a label prefix is
    /// only a match ([`Self::matches`]): typed text navigates or searches
    /// unless it unmistakably names a command.
    pub fn strongly_matches(self, query_lc: &str) -> bool {
        row(self)
            .palette
            .is_some_and(|entry| entry.names.contains(&query_lc))
    }
}

/// One binding the host installs: a claimed id with, for a row's first id,
/// its key, menu and title. `command_binding_at` hands these out
/// as `CommandBindingInfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub command: i32,
    pub key: Option<Key>,
    pub menu: u8,
    pub title: Option<&'static CStr>,
}

/// The host's install list: one binding per claimed id. Only the first id of
/// a row carries its key, menu and title; the others route alone.
pub fn bindings() -> &'static [Binding] {
    static BINDINGS: LazyLock<Vec<Binding>> = LazyLock::new(|| {
        rows()
            .iter()
            .flat_map(|row| {
                row.ids.iter().enumerate().map(move |(at, &command)| {
                    let primary = at == 0;
                    Binding {
                        command,
                        key: row.key.filter(|_| primary),
                        menu: if primary { row.menu } else { COMMAND_MENU_NONE },
                        title: row.label.filter(|_| primary),
                    }
                })
            })
            .collect()
    });
    &BINDINGS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_command_has_exactly_one_row() {
        let commands: Vec<Command> = rows().iter().map(|row| row.command).collect();
        let unique: HashSet<Command> = commands.iter().copied().collect();
        assert_eq!(unique.len(), commands.len());
        // Spot-check the parameterized families are complete.
        for ordinal in Ordinal::ALL {
            row(Command::SelectTab(ordinal));
            row(Command::SelectSpace(ordinal));
        }
    }

    #[test]
    fn no_id_is_claimed_twice_and_no_key_is_bound_twice() {
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        for row in rows() {
            for id in row.ids {
                assert!(ids.insert(*id), "id {id} claimed twice");
            }
            if let Some(key) = row.key {
                assert!(keys.insert(key), "{} bound twice", key.glyphs());
                assert!(!row.ids.is_empty(), "{:?} has a key but no id", row.command);
            }
        }
    }

    /// Spaces must not take a key Chromium already uses for tabs. Cmd+1..9
    /// select tabs, Cmd+Option+Left/Right are previous/next tab and
    /// Cmd+Option+Up/Down focus panes.
    #[test]
    fn space_keys_collide_with_no_chromium_tab_key() {
        let chromium_tab_digits: Vec<Key> =
            (b'1'..=b'9').map(|d| Key::new(CMD, u16::from(d))).collect();
        for ordinal in Ordinal::ALL {
            let key = row(Command::SelectSpace(ordinal))
                .key
                .expect("spaces are bound");
            assert_eq!(key.modifiers, CTRL, "{}", key.glyphs());
            assert!(!chromium_tab_digits.contains(&key));
            assert_eq!(key.modifiers & COMMAND_MODIFIER_OPTION, 0);
        }
        assert_eq!(
            row(Command::SelectSpace(Ordinal::Nth(0)))
                .key
                .unwrap()
                .glyphs(),
            "⌃1"
        );
        assert_eq!(
            row(Command::SelectSpace(Ordinal::Last))
                .key
                .unwrap()
                .glyphs(),
            "⌃9"
        );
    }

    /// Split View's keys are Tangent's own
    /// ids on Control+Shift: no Command shortcut of Chromium's moves, and
    /// none is a space's Control+digit.
    #[test]
    fn split_keys_are_control_shift_on_tangents_own_ids() {
        for (command, id, glyphs) in [
            (Command::AddSplitView, COMMAND_TANGENT_ADD_SPLIT_VIEW, "⌃⇧="),
            (Command::SeparateSplit, COMMAND_TANGENT_SEPARATE_SPLIT, "⌃⇧-"),
            (Command::SwapSplitSides, COMMAND_TANGENT_SWAP_SPLIT_SIDES, "⌃⇧S"),
            (Command::FocusOtherPane, COMMAND_TANGENT_FOCUS_OTHER_PANE, "⌃⇧O"),
        ] {
            let row = row(command);
            assert_eq!(row.ids, &[id], "{command:?}");
            assert_eq!(claimed(id), Some(command));
            let key = row.key.expect("split commands are bound");
            assert_eq!(key.modifiers, CTRL | SHIFT, "{command:?}");
            assert_eq!(key.glyphs(), glyphs);
            assert!(matches!(command.route(), Route::Window(_)), "{command:?}");
        }
        let reset = row(Command::ResetSplitRatio);
        assert!(reset.ids.is_empty() && reset.key.is_none() && reset.palette.is_some(), "Reset is palette-only");
        assert!(matches!(Command::ResetSplitRatio.route(), Route::Window(WindowCommand::ResetSplitRatio)));
    }

    #[test]
    fn cmd_s_toggles_the_sidebar_from_tangents_own_view_menu_item() {
        let row = row(Command::ToggleSidebar);
        assert_eq!(row.key.unwrap().glyphs(), "⌘S");
        assert_eq!(row.menu, COMMAND_MENU_VIEW);
        assert_eq!(row.ids, &[COMMAND_TANGENT_TOGGLE_SIDEBAR]);
        assert_eq!(row.label_str(), "Toggle Sidebar");
        // Chromium's Save Page As is not Tangent's: it keeps its own command.
        assert_eq!(claimed(35004), None);
    }

    #[test]
    fn cmd_y_and_cmd_shift_j_open_tangents_own_surfaces() {
        assert_eq!(claimed(COMMAND_IDC_SHOW_HISTORY), Some(Command::History));
        assert_eq!(row(Command::History).key.unwrap().glyphs(), "⌘Y");
        assert!(matches!(
            Command::History.route(),
            Route::Window(WindowCommand::History)
        ));

        assert_eq!(claimed(COMMAND_TANGENT_DOWNLOADS), Some(Command::Downloads));
        // Chromium's own downloads command, executed by any stock caller,
        // reaches the same row.
        assert_eq!(
            claimed(COMMAND_IDC_SHOW_DOWNLOADS),
            Some(Command::Downloads)
        );
        assert_eq!(row(Command::Downloads).key.unwrap().glyphs(), "⇧⌘J");
        assert!(matches!(
            Command::Downloads.route(),
            Route::Window(WindowCommand::Downloads)
        ));
    }

    #[test]
    fn ctrl_tab_and_its_chromium_twins_reach_the_displayed_order_commands() {
        assert_eq!(
            claimed(COMMAND_IDC_CYCLE_TO_NEXT_TAB),
            Some(Command::NextTab)
        );
        assert_eq!(claimed(COMMAND_IDC_SELECT_NEXT_TAB), Some(Command::NextTab));
        assert_eq!(
            claimed(COMMAND_IDC_CYCLE_TO_PREV_TAB),
            Some(Command::PreviousTab)
        );
        assert_eq!(
            claimed(COMMAND_IDC_SELECT_PREVIOUS_TAB),
            Some(Command::PreviousTab)
        );
        assert_eq!(row(Command::NextTab).key.unwrap().glyphs(), "⌃⇥");
        assert_eq!(row(Command::PreviousTab).key.unwrap().glyphs(), "⌃⇧⇥");
    }

    #[test]
    fn numbered_ids_map_to_their_ordinals() {
        assert_eq!(
            claimed(COMMAND_IDC_SELECT_TAB_0 + 3),
            Some(Command::SelectTab(Ordinal::Nth(3)))
        );
        assert_eq!(
            claimed(COMMAND_IDC_SELECT_LAST_TAB),
            Some(Command::SelectTab(Ordinal::Last))
        );
        assert_eq!(
            claimed(COMMAND_TANGENT_SELECT_SPACE_0 + 7),
            Some(Command::SelectSpace(Ordinal::Nth(7)))
        );
        assert_eq!(
            claimed(COMMAND_TANGENT_SELECT_LAST_SPACE),
            Some(Command::SelectSpace(Ordinal::Last))
        );
        assert_eq!(Ordinal::Nth(2).index_in(3), Some(2));
        assert_eq!(Ordinal::Nth(3).index_in(3), None);
        assert_eq!(Ordinal::Last.index_in(3), Some(2));
        assert_eq!(Ordinal::Last.index_in(0), None);
    }

    #[test]
    fn tangents_own_ids_stay_inside_their_block() {
        for row in rows() {
            for &id in row.ids {
                if id >= COMMAND_TANGENT_FIRST {
                    assert!(id <= COMMAND_TANGENT_LAST, "{id} outside Tangent's block");
                }
            }
        }
        assert_eq!(
            COMMAND_TANGENT_SELECT_SPACE_0 + 8,
            COMMAND_TANGENT_SELECT_LAST_SPACE
        );
    }

    /// A claimed id runs in Rust; a Browser route asks the host to run a
    /// Chromium command. If one id were both, the host would hand it straight
    /// back to Rust.
    #[test]
    fn a_command_the_palette_hands_to_the_host_is_never_claimed() {
        for row in rows() {
            match row.command.route() {
                Route::Browser(id) => {
                    assert_eq!(claimed(id), None, "{:?}", row.command);
                    assert!(row.ids.is_empty());
                }
                Route::Host(_) => assert!(row.ids.is_empty(), "{:?}", row.command),
                Route::Window(_) => {}
            }
        }
    }

    #[test]
    fn palette_rows_have_a_distinct_valid_label() {
        let labels: Vec<&str> = rows()
            .iter()
            .filter(|row| row.palette.is_some())
            .map(CommandRow::label_str)
            .collect();
        assert!(labels.iter().all(|label| !label.is_empty()));
        let unique: HashSet<&&str> = labels.iter().collect();
        assert_eq!(unique.len(), labels.len());
        assert!(labels.len() >= 20, "palette offers {}", labels.len());
    }

    #[test]
    fn a_sealed_window_offers_no_durable_command() {
        let sealed = palette_commands(true);
        assert!(!sealed.is_empty());
        assert!(sealed.iter().all(|command| !row(*command).writes_durable));
        assert!(palette_commands(false).contains(&Command::NewSpace));
        assert!(palette_commands(false).contains(&Command::SaveTab));
    }

    #[test]
    fn the_host_install_list_is_the_table() {
        let bindings = bindings();
        let claimed_ids: usize = rows().iter().map(|row| row.ids.len()).sum();
        assert_eq!(bindings.len(), claimed_ids);
        let sidebar = bindings
            .iter()
            .find(|binding| binding.command == COMMAND_TANGENT_TOGGLE_SIDEBAR)
            .unwrap();
        assert_eq!(sidebar.key, Some(Key::new(CMD, u16::from(b'S'))));
        assert_eq!(sidebar.menu, COMMAND_MENU_VIEW);
        assert_eq!(sidebar.title, Some(c"Toggle Sidebar"));
        // A secondary spelling routes only: no key, no item, no title.
        let twin = bindings
            .iter()
            .find(|binding| binding.command == COMMAND_IDC_SELECT_NEXT_TAB)
            .unwrap();
        assert_eq!(
            (twin.key, twin.menu, twin.title),
            (None, COMMAND_MENU_NONE, None)
        );
    }

    /// The window executor has no catch-all that only logs: a command routed to
    /// the window with no arm would then compile and silently do nothing. The
    /// route names what the window runs.
    #[test]
    fn window_routes_name_what_the_window_runs() {
        use WindowCommand as W;
        for (command, expected) in [
            (Command::NextTab, W::CycleTab { forward: true }),
            (Command::PreviousTab, W::CycleTab { forward: false }),
            (
                Command::SelectTab(Ordinal::Last),
                W::SelectTab(Ordinal::Last),
            ),
            (
                Command::SelectSpace(Ordinal::Nth(2)),
                W::SelectSpace(Ordinal::Nth(2)),
            ),
            (Command::History, W::History),
            (Command::Downloads, W::Downloads),
            (Command::ToggleSidebar, W::ToggleSidebar),
            (Command::ToggleUrlBarPlacement, W::ToggleUrlBarPlacement),
        ] {
            match command.route() {
                Route::Window(window) => assert_eq!(window, expected, "{command:?}"),
                other => panic!("{command:?} routes to {other:?}"),
            }
        }
    }

    #[test]
    fn names_are_lowercase_unique_and_never_one_letter() {
        let mut seen = HashSet::new();
        for row in rows() {
            for name in row.palette.map_or(&[][..], |entry| entry.names) {
                assert_eq!(*name, name.to_lowercase(), "{:?}", row.command);
                assert!(name.len() >= 3, "{name:?} is too short to name a command");
                assert!(seen.insert(*name), "{name:?} names two commands");
            }
        }
    }

    /// The command Enter would run for `typed` instead of navigating.
    fn strong(typed: &str) -> Option<Command> {
        let query = typed.trim().to_lowercase();
        palette_commands(false)
            .into_iter()
            .find(|command| command.strongly_matches(&query))
    }

    /// Typed text navigates or searches unless it unmistakably names a command:
    /// everyday words and single letters never run one on Enter.
    #[test]
    fn everyday_words_and_single_letters_navigate_rather_than_run_a_command() {
        let everyday = [
            "zoom", "search", "tab", "pdf", "inspect", "console", "find", "print", "page", "new",
            "close", "copy", "save", "reload", "refresh", "window", "video", "files", "link",
            "back", "recent", "toggle", "show", "open", "size", "100", "in", "out",
        ];
        for typed in everyday {
            assert_eq!(strong(typed), None, "{typed:?} must navigate or search");
        }
        for letter in 'a'..='z' {
            let typed = letter.to_string();
            assert_eq!(strong(&typed), None, "{typed:?} must navigate or search");
        }
    }

    #[test]
    fn service_pages_use_only_the_configured_origin_and_static_path() {
        for (name, page, path) in [
            ("tangent account", ServicePage::Account, "/"),
            ("manage tangent devices", ServicePage::Devices, "/"),
            ("feedback", ServicePage::Feedback, "/feedback"),
            ("report a bug", ServicePage::Bug, "/bug"),
            ("feature request", ServicePage::Feature, "/feature"),
        ] {
            let cmd = Command::Service(page);
            assert!(cmd.strongly_matches(name) && cmd.matches(name));
            assert!(
                matches!(cmd.route(), Route::Window(WindowCommand::Service(target)) if target == page)
            );
            assert_eq!(palette_commands(false).contains(&cmd), page.url().is_some());
            if let Some(url) = page.url() {
                assert_eq!(
                    url,
                    format!(
                        "{}{path}",
                        if page == ServicePage::Account {
                            option_env!("TANGENT_SYNC_ORIGIN")
                        } else {
                            option_env!("TANGENT_SERVICE_ORIGIN")
                        }
                        .unwrap_or_default()
                    )
                );
            }
        }
    }

    /// The commands' own names still run them ("pip" is not a search), and
    /// "hist" opens History although its label is "Show History".
    #[test]
    fn a_commands_own_name_runs_it() {
        for (typed, command) in [
            ("FPS", Command::ToggleFrameRateMonitor),
            ("frame rate monitor", Command::ToggleFrameRateMonitor),
            ("pip", Command::PictureInPicture),
            ("hist", Command::History),
            ("History", Command::History),
            ("show history", Command::History),
            ("devtools", Command::DeveloperTools),
            ("Developer Tools", Command::DeveloperTools),
            ("new space", Command::NewSpace),
            ("toggle sidebar", Command::ToggleSidebar),
            ("downloads", Command::Downloads),
            ("settings", Command::Settings),
            ("password manager", Command::SavedData(SavedData::Passwords)),
            ("saved addresses", Command::SavedData(SavedData::Addresses)),
            ("saved cards", Command::SavedData(SavedData::Payments)),
            ("extensions", Command::Extensions),
            ("webkit", Command::ToggleWebKit),
            ("widevine", Command::ToggleWebKit),
            ("play with webkit", Command::ToggleWebKit),
            ("split view", Command::AddSplitView),
            ("Add Split View", Command::AddSplitView),
            ("unsplit", Command::SeparateSplit),
            ("separate split", Command::SeparateSplit),
            ("swap sides", Command::SwapSplitSides),
            ("focus other pane", Command::FocusOtherPane),
            ("reset split", Command::ResetSplitRatio),
            ("zoom in", Command::ZoomIn),
            ("find in page", Command::FindInPage),
        ] {
            assert_eq!(strong(typed), Some(command), "{typed:?}");
        }
        assert!(Command::Downloads.matches("lib"));
    }
}
