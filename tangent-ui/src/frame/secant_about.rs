//! Floating "About Tangent" sheet: triggered from the macOS app menu
//! (`Tangent -> About Tangent`, `IDC_ABOUT`) or the Command Bar
//! (`"About Tangent"`). Dismisses on Escape, a press outside, or its close
//! button.
//!
//! This file also holds the craft vocabulary the sheet shares with Tangent
//! Settings ([`super::secant_settings`]): the neutral surfaces a sheet of
//! Thick glass is furnished with ([`Craft`]: cards resting in it, recesses
//! cut into it, plates raised off it, all under one light from above), the
//! Tangent emblem, and the copy confirmation. Colour is spent only on the
//! emblem (the app's own mark), the theme's accent on what is on, and the
//! dot of an engine that is drawing the tab.

use std::rc::Rc;

use secant::prelude::*;
use secant::text::Span;
use secant::theme::Theme;
use secant_kit::chrome::{Glaze, Glyph, glaze, glyph, phosphor};
use secant_kit::{Kit, Material, Wash, wash};

use super::secant_sidebar::{Host, RootRequest};
use crate::state::WindowState;

/// Key for the full-window dimmed scrim behind the popup (claimed from the page).
pub(crate) const BACKDROP: &str = "about-tangent-backdrop";
/// Key for the frosted glass card itself (used by `frontmost_glass` & claims).
pub(crate) const PANEL: &str = "about-tangent-panel";
/// Corner radius of the About card.
pub(crate) const PANEL_RADIUS: f32 = 22.0;

const SHEET_WIDTH: f32 = 348.0;
/// How long a copy's confirmation stands before the control reads as itself.
const COPIED_HOLD_SECS: f64 = 1.6;
/// The Chromium milestone this build embeds.
pub(super) const CHROMIUM_MAJOR: &str = "160";
/// The line under the product's name.
pub(super) const TAGLINE: &str = "A calm, fast browser for macOS";

/// The Phosphor icons both surfaces draw, by name: one list, so a test can
/// hold every name to the set the kit ships.
macro_rules! phosphor_names {
    ($($name:ident = $value:literal),* $(,)?) => {
        pub(super) mod ph {
            $(pub(in super::super) const $name: &str = $value;)*
            #[cfg(test)]
            pub(in super::super) const ALL: &[&str] = &[$($value),*];
        }
    };
}

phosphor_names! {
    GENERAL = "sliders-horizontal",
    SPACES = "squares-four",
    ENGINES = "cpu",
    SHORTCUTS = "keyboard",
    PRIVACY = "shield-check",
    ABOUT = "info",
    DOWNLOADS = "download-simple",
    HISTORY = "clock-counter-clockwise",
    PROFILE = "user-circle",
    CHROMIUM = "browser",
    WEBKIT = "film-strip",
    PASSWORDS = "key",
    PERMISSIONS = "hand-palm",
    CLEAR = "broom",
    EXTENSIONS = "puzzle-piece",
    ADVANCED = "wrench",
    CHECK_CIRCLE = "check-circle",
    PAUSE_CIRCLE = "pause-circle",
    CODE = "code",
    STOREFRONT = "storefront",
    FOLDER_OPEN = "folder-open",
    RELOAD = "arrows-clockwise",
    GLOBE = "globe",
    SHIELD = "shield",
    FUNNEL = "funnel",
    LIST_CHECKS = "list-checks",
    TERMINAL = "terminal",
    FILE_TEXT = "file-text",
    BLUETOOTH = "bluetooth",
    APP_WINDOW = "app-window",
    USER_PLUS = "user-plus",
    LIFEBUOY = "lifebuoy",
    SIGN_OUT = "sign-out",
    CLOUD_CHECK = "cloud-check",
    TRASH = "trash",
    DEVICES = "devices",
    ID_CARD = "identification-card",
    BELL = "bell",
}

/// A Phosphor icon at `size` in `ink`; a name the kit lacks leaves its room
/// empty rather than moving what is beside it.
pub(super) fn ico(name: &str, size: f32, ink: impl Into<Paint>) -> El {
    match phosphor(name) {
        Some(shape) => icon(&shape).size(size, size).ink(ink).decorative(),
        None => el().size(size, size).decorative(),
    }
}

/// The line marks a control carries: Phosphor's set here is its fill weight,
/// right for the rail's pictures and wrong for a close, a check or a caret,
/// which are drawn as the kit's strokes instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mark {
    Close,
    Check,
    /// Leads further into Tangent.
    Caret,
    /// Leads out to a page.
    Out,
    Plus,
    Copy,
}

thread_local! {
    /// The two marks the kit's glyphs lack, on its 24-unit box at its weight.
    static OWN_MARKS: (Icon, Icon) = {
        let stroke = |d: &str| Path::parse(d).expect("a mark's path data").stroke(1.7);
        (
            Icon::new([0.0, 0.0, 24.0, 24.0], vec![stroke("M7.5 16.5 L16.5 7.5 M9 7.5 L16.5 7.5 L16.5 15")]),
            Icon::new(
                [0.0, 0.0, 24.0, 24.0],
                vec![
                    stroke("M10.5 8.5 L18.5 8.5 Q20.5 8.5 20.5 10.5 L20.5 18.5 Q20.5 20.5 18.5 20.5 L10.5 20.5 Q8.5 20.5 8.5 18.5 L8.5 10.5 Q8.5 8.5 10.5 8.5 Z"),
                    stroke("M5.5 15.5 Q3.5 15.5 3.5 13.5 L3.5 5.5 Q3.5 3.5 5.5 3.5 L13.5 3.5 Q15.5 3.5 15.5 5.5"),
                ],
            ),
        )
    };
}

/// A line mark at `size` in `ink`.
pub(super) fn mark(which: Mark, size: f32, ink: impl Into<Paint>) -> El {
    let shape = match which {
        Mark::Close => glyph(Glyph::Close),
        Mark::Check => glyph(Glyph::Check),
        Mark::Caret => glyph(Glyph::ChevronRight),
        Mark::Plus => glyph(Glyph::Plus),
        Mark::Out => OWN_MARKS.with(|made| made.0.clone()),
        Mark::Copy => OWN_MARKS.with(|made| made.1.clone()),
    };
    icon(&shape).size(size, size).ink(ink).decorative()
}

/// The neutral surfaces a sheet of Thick glass is furnished with, for one
/// theme. The kit's glaze is tuned for chrome on the window frame, whose
/// light themes lift with white; a Thick sheet is already near white there,
/// so its cards, wells and plates are set here against the sheet itself and
/// only the glaze's rule and contact shadow, which hold on any surface, are
/// taken as they are.
#[derive(Clone, Copy)]
pub(super) struct Craft {
    pub dark: bool,
    /// The kit's in-surface wash: what a resting control and a hovered row
    /// are painted with.
    pub wash: Wash,
    pub glaze: Glaze,
    /// A grouped card resting in the sheet, and its edge.
    pub card: Paint,
    pub card_rim: Paint,
    /// The resting and hovered fill for a control on the sheet.
    pub well: Paint,
    pub well_hover: Paint,
    /// A plate raised off the sheet: at rest, under the pointer, pressed.
    pub plate: Paint,
    pub plate_hover: Paint,
    pub plate_press: Paint,
    /// The theme's own colour, mildly see-through: a flat ground for a sign
    /// or a letter on a floating card. A card is the raised layer already,
    /// so nothing raised rests on it.
    pub tint: Paint,
}

impl Craft {
    pub(super) fn of(theme: &Theme) -> Self {
        let dark = theme.dark;
        let pick = |on_dark: Paint, on_light: Paint| if dark { on_dark } else { on_light };
        Craft {
            dark,
            wash: wash(theme),
            glaze: glaze(theme),
            card: pick(Paint::white(0.045), Paint::white(0.58)),
            card_rim: pick(Paint::white(0.075), Paint::black(0.065)),
            well: pick(Paint::black(0.24), Paint::black(0.045)),
            well_hover: pick(Paint::black(0.32), Paint::black(0.075)),
            plate: pick(Paint::white(0.115), Paint::white(0.96)),
            plate_hover: pick(Paint::white(0.15), Paint::white(1.0)),
            plate_press: pick(Paint::white(0.09), Paint::black(0.04)),
            tint: Paint::Raw(theme.accent, if dark { 0.22 } else { 0.14 }),
        }
    }

    /// A one-device-pixel rule between rows.
    pub(super) fn rule(&self) -> Paint {
        self.glaze.rule
    }
}

/// The edge of something raised under the light from above: bright along
/// its top, in its own shade along its bottom.
pub(super) fn raised_rim(dark: bool) -> Gradient {
    if dark {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.26))
            .stop(0.42, Paint::white(0.07))
            .stop(1.0, Paint::black(0.24))
    } else {
        Gradient::vertical()
            .stop(0.0, Paint::black(0.06))
            .stop(1.0, Paint::black(0.16))
    }
}

/// Keep depth on dark sheets. On light sheets a uniform edge separates
/// the control from its card without a dark lip or a white bottom bevel.
pub(super) fn recessed(el: El, craft: &Craft) -> El {
    let well = el.fill(craft.well).border_place(BorderPlace::Inside);
    if craft.dark {
        let rim = Gradient::vertical()
            .stop(0.0, Paint::black(0.48))
            .stop(0.55, Paint::white(0.03))
            .stop(1.0, Paint::white(0.13));
        well.hairline(rim)
            .shadow(Shadow::inner(1.0, 2.5).paint(Paint::black(0.38)))
    } else {
        well.hairline(craft.rule())
    }
}

/// Raise `el` off the sheet: the plate's fill, its lit rim and the small
/// shadow that sets it down.
pub(super) fn raised(el: El, craft: &Craft) -> El {
    el.fill(craft.plate)
        .hairline(raised_rim(craft.dark))
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(1.0, 2.5).paint(craft.glaze.contact))
}

/// A grouped card resting in the sheet: a column that clips its rows to its
/// corners.
pub(super) fn card(craft: &Craft) -> El {
    column()
        .fill_width()
        .radius(12.0)
        .squircle()
        .clip()
        .fill(craft.card)
        .hairline(craft.card_rim)
        .border_place(BorderPlace::Inside)
}

/// A rule between two of a card's rows, starting `inset` in from its left
/// edge (where the rows' text starts) and stopping 14 short of its right.
pub(super) fn rule(craft: &Craft, inset: f32) -> El {
    row()
        .fill_width()
        .height(1.0)
        .padding_sides([inset, 0.0, 14.0, 0.0])
        .child(
            el().grow()
                .height(1.0)
                .hairline_sides([true, false, false, false], craft.rule()),
        )
        .decorative()
}

/// A sheet centred over the window. The row around it paints and handles
/// nothing, so a press beside the sheet falls to the scrim under it, while
/// the sheet (which paints) keeps every press on itself. It must not be
/// `pass_through`: that is inherited, and would take the pointer from the
/// sheet and everything in it.
pub(super) fn centered(sheet: El) -> El {
    row()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .child(sheet)
}

/// How much a button asks for the eye.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Weight {
    /// Resting in the sheet: a wash and a hairline.
    Quiet,
    /// Raised off it: the one action a group leads with.
    Raised,
}

/// A push button `height` tall around `face`, in a weight. The caller adds
/// its key, label and press.
pub(super) fn push_button(craft: &Craft, weight: Weight, height: f32, face: El) -> El {
    let c = *craft;
    let body = row()
        .height(height)
        .padding_xy(12.0, 0.0)
        .radius((height * 0.29).round())
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button);
    let body = match weight {
        Weight::Quiet => body
            .fill(c.wash.rest)
            .hairline(c.wash.rim)
            .border_place(BorderPlace::Inside)
            .hover(move |s| s.fill(c.wash.hover))
            .press_scale(0.985)
            .pressed(move |s| s.fill(c.wash.press)),
        Weight::Raised => raised(body, craft)
            .hover(move |s| s.fill(c.plate_hover))
            .press_scale(0.985)
            .pressed(move |s| s.fill(c.plate_press)),
    };
    body.animate_look(motion::SNAPPY).child(face)
}

/// A button's text.
pub(super) fn button_label(label: &str) -> El {
    text(label).font_size(12.5).weight(500.0).ink(Ink::Primary)
}

/// Whether the copy named `name` was made within the last
/// [`COPIED_HOLD_SECS`], and the state its press stamps with `act.now()`.
/// While it stands the view asks for one build at the moment it lapses,
/// and no frames before then.
pub(super) fn copied(cx: &mut Cx, name: &str) -> (State<f64>, bool) {
    let at = cx.state(name, || f64::NEG_INFINITY);
    let stamped = at.get(cx);
    let standing = (0.0..COPIED_HOLD_SECS).contains(&(cx.now() - stamped));
    cx.rebuild_at(name, standing.then_some(stamped + COPIED_HOLD_SECS));
    (at, standing)
}

/// A control's face and, while `confirmed`, a check and "Copied" in its
/// place. The resting face keeps its room and only fades, so the control
/// never changes size under the pointer.
pub(super) fn confirming(rest: El, confirmed: bool) -> El {
    let confirmation = confirmed.then(|| {
        row()
            .key("copied")
            .inset(0.0)
            .gap(5.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .enter(|s| s.opacity(0.0).translate(0.0, 3.0))
            .exit(|s| s.opacity(0.0))
            .animate_look(motion::SNAPPY)
            .child(
                mark(Mark::Check, 13.0, Ink::Accent)
                    .enter(|s| s.scale(0.4))
                    .animate_look(motion::BOUNCY),
            )
            .child(
                text("Copied")
                    .font_size(12.0)
                    .weight(550.0)
                    .ink(Ink::Primary),
            )
    });
    // A row, not a stack: a stack's children are all layered, so it has no
    // size of its own, and this takes its resting face's.
    row()
        .align(Align::Center)
        .justify(Justify::Center)
        .child(
            rest.opacity(if confirmed { 0.0 } else { 1.0 })
                .animate_look(motion::SNAPPY),
        )
        .children(confirmation)
}

/// Compiled macOS 26 Liquid Glass Blue-Hour Ridge + Cut B app icon
/// (`app.icns`, 256×256). The squircle body spans 206×206 centered inside the
/// 256×256 canvas with its natural macOS Liquid Glass shadow around it.
const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app_icon_256.png");
const APP_ICON_SCALE: f32 = 256.0 / 206.0;

thread_local! {
    static APP_ICON: Bitmap = Bitmap::from_png(APP_ICON_PNG).expect("valid compiled Tangent app icon PNG");
}

/// The Tangent emblem at `size`: the real compiled macOS Liquid Glass
/// Blue-Hour Ridge app icon, used identically in About Tangent, Settings'
/// rail header, and Settings -> About. Drawn without a layout-rect spring so
/// it stays locked to its header while the sidebar opens and closes.
pub(super) fn emblem(_cx: &impl secant_kit::Themed, size: f32) -> El {
    let icon_img = APP_ICON.with(Clone::clone);
    let draw = (size * APP_ICON_SCALE).round();
    let bleed = -((draw - size) * 0.5);
    stack()
        .size(size, size)
        .pass_through()
        .role(Role::Image)
        .label("Tangent")
        .child(
            image(&icon_img)
                .left(bleed)
                .top(bleed)
                .size(draw, draw)
                .fit(Fit::Contain)
                .decorative(),
        )
}

/// An engine's state dot: lit in a calm green with a soft halo while it
/// draws the tab, a quiet ring while it stands by.
pub(super) fn live_dot(craft: &Craft, live: bool) -> El {
    let dot = el().size(7.0, 7.0).radius(3.5).decorative();
    if live {
        let green = Oklch::new(if craft.dark { 0.78 } else { 0.64 }, 0.17, 150.0);
        dot.fill(Paint::Raw(green, 1.0)).shadow(
            Shadow::drop(0.0, 5.0)
                .spread(0.5)
                .paint(Paint::Raw(green, if craft.dark { 0.45 } else { 0.30 })),
        )
    } else {
        dot.border(1.0, Ink::Faint)
            .border_place(BorderPlace::Inside)
    }
}

/// Which release line this copy belongs to. Stable and Nightly are the same
/// binary inside different apps, so nothing compiled in can tell them apart:
/// the identifier of the app that was started is the authority, as it is for
/// the updater and the Keychain item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    Stable,
    Nightly,
    Dev,
}

impl Channel {
    /// An identifier that is neither release's is a build that is not a
    /// release, and never passes for Stable.
    pub(crate) fn of_bundle(identifier: Option<&str>) -> Self {
        match identifier {
            Some("place.tangent.browser") => Self::Stable,
            Some("place.tangent.browser.nightly") => Self::Nightly,
            _ => Self::Dev,
        }
    }

    #[cfg(not(test))]
    fn running() -> Self {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2_foundation::NSString;

        static RUNNING: std::sync::OnceLock<Channel> = std::sync::OnceLock::new();
        *RUNNING.get_or_init(|| {
            let Some(class) = AnyClass::get(c"NSBundle") else {
                return Self::Dev;
            };
            // Safety: `mainBundle` and `bundleIdentifier` are Foundation's
            // documented signatures; either may answer nil.
            let identifier = unsafe {
                let bundle: *mut AnyObject = msg_send![class, mainBundle];
                if bundle.is_null() {
                    None
                } else {
                    let identifier: Option<Retained<NSString>> =
                        msg_send![bundle, bundleIdentifier];
                    identifier.map(|identifier| identifier.to_string())
                }
            };
            Self::of_bundle(identifier.as_deref())
        })
    }

    #[cfg(test)]
    fn running() -> Self {
        Self::Dev
    }

    /// The word shown before the version. Stable is the unmarked one.
    fn name(self) -> Option<&'static str> {
        match self {
            Self::Stable => None,
            Self::Nightly => Some("Nightly"),
            Self::Dev => Some("Dev"),
        }
    }
}

/// Snapshot of browser facts shown inside the About popup.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AboutModel {
    pub channel: Channel,
    pub version: String,
    /// The number that the updater compares. Only a packaged build has one.
    pub build: Option<&'static str>,
    pub arch: &'static str,
    pub webkit_active: bool,
    pub space_count: usize,
    pub tab_count: usize,
}

/// `n` of a thing, in words: "1 tab", "3 tabs".
pub(super) fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl AboutModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        Self {
            channel: Channel::running(),
            // The same file names the version of the package and of sync.
            version: include_str!("../../../TANGENT_VERSION").trim().to_string(),
            build: option_env!("TANGENT_BUILD_NUMBER"),
            arch: match std::env::consts::ARCH {
                "aarch64" => "Apple Silicon",
                "x86_64" => "Intel",
                other => other,
            },
            webkit_active: state.page_engine == crate::state::PageEngine::WebKit
                && !state.empty_state,
            space_count: state.presented_spaces().len(),
            tab_count: state.tabs.len(),
        }
    }

    /// The machine architecture as macOS names it.
    fn machine(&self) -> &'static str {
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            other => other,
        }
    }

    fn session(&self) -> String {
        format!(
            "{} · {}",
            counted(self.space_count, "space", "spaces"),
            counted(self.tab_count, "tab", "tabs")
        )
    }

    /// Two Nightly builds have the same version, so a report names the build too.
    fn release(&self) -> String {
        let named = self.channel.name().map_or_else(
            || self.version.clone(),
            |name| format!("{name} {}", self.version),
        );
        self.build
            .map_or_else(|| named.clone(), |build| format!("{named} build {build}"))
    }

    /// What the version pill reads, and where its digits start. Stable says
    /// "Version"; the other channels say their name, and the build that
    /// tells two of their copies apart.
    pub(super) fn version_label(&self) -> (String, usize) {
        let lead = self.channel.name().unwrap_or("Version");
        let mut label = format!("{lead} {}", self.version);
        if let (Some(_), Some(build)) = (self.channel.name(), self.build) {
            label.push_str(" · ");
            label.push_str(build);
        }
        (label, lead.len() + 1)
    }

    /// One line naming the build: what the version pill copies.
    pub(super) fn summary(&self) -> String {
        format!(
            "Tangent {} (Chromium {CHROMIUM_MAJOR} + WebKit FairPlay, macOS {} [{}])",
            self.release(),
            self.arch,
            std::env::consts::ARCH,
        )
    }

    /// Every fact the sheet shows, a line each: what Copy Diagnostics
    /// copies into a bug report.
    pub(super) fn diagnostics(&self) -> String {
        format!(
            "Tangent {}\nEngines: Chromium {CHROMIUM_MAJOR} + Apple WebKit FairPlay (active tab: {})\nRenderer: Secant (Metal)\nArchitecture: {} ({})\nSession: {}",
            self.release(),
            if self.webkit_active {
                "WebKit FairPlay"
            } else {
                "Chromium"
            },
            self.arch,
            std::env::consts::ARCH,
            self.session().replace(" · ", ", "),
        )
    }
}

/// The recessed version pill: pressed, it copies the build's one-line
/// summary and confirms in place. `name` scopes its confirmation, so the
/// pill in Settings and the one in the sheet each answer for themselves.
pub(super) fn version_pill(cx: &mut Cx, model: &AboutModel, name: &str) -> El {
    let craft = Craft::of(cx.theme());
    let (copied_at, confirmed) = copied(cx, name);
    let summary = model.summary();
    let (label, digits_from) = model.version_label();
    let digits = Span {
        font: Some(Font::Mono),
        ..Span::new(digits_from..label.len())
    }
    .ink(Ink::Primary);
    let face = row()
        .gap(7.0)
        .align(Align::Center)
        .child(
            rich_text(label, vec![digits])
                .font_size(11.5)
                .weight(500.0)
                .ink(Ink::Quiet),
        )
        .child(mark(Mark::Copy, 13.0, Ink::Faint));
    let hover = craft.well_hover;
    recessed(
        row()
            .height(26.0)
            .padding_xy(11.0, 0.0)
            .radius(13.0)
            .align(Align::Center)
            .justify(Justify::Center),
        &craft,
    )
    .key(name)
    .hover(move |s| s.fill(hover))
    .press_scale(0.975)
    .pressed(|s| s.opacity(0.82))
    .animate_look(motion::SNAPPY)
    .cursor(Cursor::Pointer)
    .role(Role::Button)
    .label("Copy version")
    .on_press(move |act| {
        super::pasteboard::write(&summary);
        let now = act.now();
        copied_at.set(act, now);
    })
    .child(confirming(face, confirmed))
}

/// The raised Copy Diagnostics button, confirming in place.
pub(super) fn diagnostics_button(cx: &mut Cx, model: &AboutModel, name: &str) -> El {
    let craft = Craft::of(cx.theme());
    let (copied_at, confirmed) = copied(cx, name);
    let report = model.diagnostics();
    push_button(
        &craft,
        Weight::Raised,
        32.0,
        confirming(button_label("Copy Diagnostics"), confirmed),
    )
    .key(name)
    .label("Copy Diagnostics")
    .on_press(move |act| {
        super::pasteboard::write(&report);
        let now = act.now();
        copied_at.set(act, now);
    })
}

fn spec_row(label: &str, value: El) -> El {
    row()
        .fill_width()
        .min_height(34.0)
        .padding_xy(13.0, 8.0)
        .gap(12.0)
        .align(Align::Center)
        .child(text(label).font_size(12.0).ink(Ink::Faint).grow())
        .child(value)
}

fn spec_value(value: impl Into<String>) -> El {
    text(value).font_size(12.0).weight(500.0).ink(Ink::Quiet)
}

/// The spec card: engines (with the state of FairPlay playback in this
/// tab), renderer, architecture and the session's size.
pub(super) fn spec_card(cx: &Cx, model: &AboutModel) -> El {
    let craft = Craft::of(cx.theme());
    let fairplay = row()
        .gap(6.0)
        .align(Align::Center)
        .role(Role::Group)
        .label(if model.webkit_active {
            "WebKit FairPlay is drawing this tab"
        } else {
            "WebKit FairPlay is ready"
        })
        .child(live_dot(&craft, model.webkit_active))
        .child(spec_value("WebKit FairPlay"))
        .child(
            text(if model.webkit_active {
                "Active"
            } else {
                "Ready"
            })
            .font_size(12.0)
            .ink(Ink::Faint),
        );
    let engines = column()
        .gap(5.0)
        .align(Align::End)
        .child(spec_value(format!("Chromium {CHROMIUM_MAJOR}")))
        .child(fairplay);
    let arch = format!("{} · {}", model.arch, model.machine());
    let machine = Span {
        font: Some(Font::Mono),
        ..Span::new(arch.len() - model.machine().len()..arch.len())
    };
    card(&craft)
        .child(spec_row("Engines", engines))
        .child(rule(&craft, 13.0))
        .child(spec_row("Renderer", spec_value("Secant · Metal")))
        .child(rule(&craft, 13.0))
        .child(spec_row(
            "Architecture",
            rich_text(arch, vec![machine])
                .font_size(12.0)
                .weight(500.0)
                .ink(Ink::Quiet),
        ))
        .child(rule(&craft, 13.0))
        .child(spec_row("Session", spec_value(model.session())))
}

/// The floating About Tangent modal over a dimmed scrim.
pub(crate) fn element(cx: &mut Cx, model: &AboutModel, host: &Rc<Host>) -> El {
    let craft = Craft::of(cx.theme());

    let close_scrim = host.clone();
    let scrim = el()
        .key(BACKDROP)
        .inset(0.0)
        .fill(Paint::black(if craft.dark { 0.36 } else { 0.18 }))
        .on_press_down(move |_| close_scrim.request(RootRequest::CloseAbout));

    // A quiet close control pinned to the corner: only its glyph at rest.
    let close_host = host.clone();
    let wash = craft.wash;
    let close = row()
        .key("about-close-button")
        .right(10.0)
        .top(10.0)
        .size(24.0, 24.0)
        .radius(12.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .hover(move |s| s.fill(wash.hover))
        .press_scale(0.94)
        .pressed(move |s| s.fill(wash.press))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label("Close About Tangent")
        .focusable()
        .on_press(move |_| close_host.request(RootRequest::CloseAbout))
        .child(mark(Mark::Close, 13.0, Ink::Quiet));

    let identity = column()
        .align(Align::Center)
        .child(emblem(cx, 72.0))
        .child(super::brand::wordmark(25.).margin_sides([0.0, 15.0, 0.0, 0.0]))
        .child(
            super::brand::copy(TAGLINE)
                .font_size(12.5)
                .ink(Ink::Faint)
                .margin_sides([0.0, 3.0, 0.0, 0.0]),
        )
        .child(
            version_pill(cx, model, "about-version-pill")
                .focusable()
                .margin_sides([0.0, 13.0, 0.0, 0.0]),
        );

    let open_settings = host.clone();
    let settings = push_button(&craft, Weight::Quiet, 32.0, button_label("Settings…"))
        .key("about-open-settings")
        .grow()
        .basis(0.0)
        .label("Open Settings")
        .focusable()
        .on_press(move |_| open_settings.request(RootRequest::OpenSettings));
    let diagnostics = diagnostics_button(cx, model, "about-copy-version")
        .focusable()
        .grow()
        .basis(0.0);
    let actions = row()
        .fill_width()
        .gap(8.0)
        .child(settings)
        .child(diagnostics);

    let sheet = column()
        .key(PANEL)
        .width(SHEET_WIDTH)
        .padding_sides([16.0, 30.0, 16.0, 16.0])
        .align(Align::Center)
        .radius(PANEL_RADIUS)
        .squircle()
        .clip()
        .material(cx, Material::Thick)
        .floating(cx, 5)
        .role(Role::Dialog)
        .label("About Tangent")
        // Tab stays on the sheet: what is behind it is out of reach.
        .focus_scope()
        .child(identity)
        .child(spec_card(cx, model).margin_sides([0.0, 20.0, 0.0, 0.0]))
        .child(actions.margin_sides([0.0, 12.0, 0.0, 0.0]))
        .child(close);

    stack()
        .fill_width()
        .fill_height()
        .child(scrim)
        .child(centered(sheet))
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;

    use secant_kit::chrome::PALETTES;

    use super::*;

    pub(in super::super) fn host() -> Rc<Host> {
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            800.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        Host::new(state.clone(), super::super::HostBridge::for_window(state))
    }

    /// Every palette the kit ships, in both appearances.
    pub(in super::super) fn themes() -> impl Iterator<Item = (String, ThemeSpec)> {
        PALETTES.iter().flat_map(|palette| {
            [(Appearance::Dark, "dark"), (Appearance::Light, "light")].map(|(appearance, mode)| {
                (format!("{}-{mode}", palette.name), palette.spec(appearance))
            })
        })
    }

    /// A desktop to see glass against: a soft gradient behind everything.
    pub(in super::super) fn over_wallpaper(dark: bool, top: El) -> El {
        let tone =
            |l: f32, h: f32| Paint::Raw(Oklch::new(if dark { l * 0.42 } else { l }, 0.07, h), 1.0);
        let sky = Gradient::linear(130.0)
            .stop(0.0, tone(0.80, 245.0))
            .stop(0.55, tone(0.86, 60.0))
            .stop(1.0, tone(0.74, 195.0));
        stack()
            .fill_width()
            .fill_height()
            .child(el().inset(0.0).fill(sky))
            .child(top)
    }

    /// Write `ui`'s scene to `TANGENT_SECANT_PNG_DIR/name.png` at 2x.
    pub(in super::super) fn snapshot(
        gpu: &mut secant::gpu::Headless,
        ui: &Ui,
        size: (f32, f32),
        name: &str,
    ) {
        let dir = std::path::PathBuf::from(
            std::env::var("TANGENT_SECANT_PNG_DIR").expect("TANGENT_SECANT_PNG_DIR"),
        );
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        gpu.render(ui.scene(), size.0, size.1, 2.0)
            .unwrap()
            .write_png(&path)
            .unwrap();
        println!("{}", path.display());
    }

    /// Walk Tab once around `ui`, and name every control the pointer can press
    /// that the walk did not stop at. The plate of a search box counts by the
    /// field in it, which is all a press on the plate leads to.
    pub(in super::super) fn missed_by_tab(ui: &mut Ui, size: (f32, f32)) -> Vec<String> {
        use secant::a11y::{Bridge, accesskit::Action};
        let mut bridge = Bridge::new();
        let mut reached = Vec::new();
        loop {
            ui.input(Input::KeyDown {
                key: secant::Key::Tab,
                modifiers: secant::Modifiers::NONE,
                repeat: false,
            });
            ui.settle(size.0, size.1, 1.0 / 60.0, 4);
            let focus = bridge.full(ui).focus;
            if reached.contains(&focus) {
                break;
            }
            reached.push(focus);
        }
        let nodes = bridge.full(ui).nodes;
        let fields: Vec<_> = nodes
            .iter()
            .filter(|(id, node)| reached.contains(id) && node.supports_action(Action::SetValue))
            .map(|(id, _)| *id)
            .collect();
        let pressable = nodes
            .into_iter()
            .filter(|(_, node)| node.supports_action(Action::Click) && !node.is_disabled());
        let (stops, missed): (Vec<_>, Vec<_>) = pressable.partition(|(id, node)| {
            reached.contains(id) || node.children().iter().any(|child| fields.contains(child))
        });
        assert!(!stops.is_empty(), "the walk reached no control at all");
        missed
            .into_iter()
            .map(|(_, node)| format!("{:?} {:?}", node.role(), node.label()))
            .collect()
    }

    fn model(webkit_active: bool) -> AboutModel {
        AboutModel {
            channel: Channel::Stable,
            version: "0.1.0".into(),
            build: None,
            arch: "Apple Silicon",
            webkit_active,
            space_count: 3,
            tab_count: 12,
        }
    }

    fn sheet(spec: ThemeSpec, webkit_active: bool) -> (Ui, Rc<Host>) {
        let host = host();
        let (model, view_host) = (model(webkit_active), host.clone());
        let dark = spec.appearance == Appearance::Dark;
        let mut ui = super::super::brand::ui(spec, move |cx| {
            over_wallpaper(dark, element(cx, &model, &view_host))
        });
        ui.frame_at(900.0, 640.0, 10.0);
        (ui, host)
    }

    fn press(ui: &mut Ui, label: &str, now: f64) {
        let (x, y) = ui
            .find_label(label)
            .unwrap_or_else(|| panic!("no element labelled {label:?}"));
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.frame_at(900.0, 640.0, now);
    }

    #[test]
    fn a_report_names_the_build_that_tells_two_nightlies_apart() {
        let (plain, packaged) = (
            model(false),
            AboutModel {
                build: Some("202612181358"),
                ..model(false)
            },
        );
        for (without, with) in [
            (plain.summary(), packaged.summary()),
            (plain.diagnostics(), packaged.diagnostics()),
        ] {
            assert!(
                without.starts_with("Tangent 0.1.0") && !without.contains("build"),
                "{without}"
            );
            assert!(
                with.starts_with("Tangent 0.1.0 build 202612181358"),
                "{with}"
            );
        }
    }

    #[test]
    fn the_channel_is_read_from_the_app_that_was_started() {
        assert_eq!(
            Channel::of_bundle(Some("place.tangent.browser")),
            Channel::Stable
        );
        assert_eq!(
            Channel::of_bundle(Some("place.tangent.browser.nightly")),
            Channel::Nightly
        );
        // Anything else is not a release, and must never pass for Stable.
        for other in [
            Some("place.tangent.browser.dev"),
            Some("place.tangent.browser.nightly.helper"),
            Some("org.chromium.Chromium"),
            Some(""),
            None,
        ] {
            assert_eq!(Channel::of_bundle(other), Channel::Dev, "{other:?}");
        }
    }

    #[test]
    fn a_copy_that_is_not_stable_says_which_it_is() {
        let stable = AboutModel {
            build: Some("202612191839"),
            ..model(false)
        };
        let nightly = AboutModel {
            channel: Channel::Nightly,
            ..stable.clone()
        };
        let dev = AboutModel {
            channel: Channel::Dev,
            ..model(false)
        };
        assert_eq!(stable.version_label(), ("Version 0.1.0".to_string(), 8));
        assert_eq!(
            nightly.version_label(),
            ("Nightly 0.1.0 · 202612191839".to_string(), 8)
        );
        assert_eq!(dev.version_label(), ("Dev 0.1.0".to_string(), 4));
        for (report, start) in [
            (stable.summary(), "Tangent 0.1.0 build 202612191839 ("),
            (
                nightly.summary(),
                "Tangent Nightly 0.1.0 build 202612191839 (",
            ),
            (
                nightly.diagnostics(),
                "Tangent Nightly 0.1.0 build 202612191839\n",
            ),
            (dev.summary(), "Tangent Dev 0.1.0 ("),
        ] {
            assert!(report.starts_with(start), "{report}");
        }
        // The longest label still lays out cleanly on the sheet.
        let (shown, view_host) = (nightly.clone(), host());
        let (_, spec) = themes().next().unwrap();
        let mut ui = super::super::brand::ui(spec, move |cx| {
            over_wallpaper(true, element(cx, &shown, &view_host))
        });
        ui.frame_at(900.0, 640.0, 10.0);
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        assert!(ui.find_label("Copy version").is_some());
    }

    #[test]
    fn every_icon_name_is_one_the_kit_ships() {
        for name in ph::ALL {
            assert!(
                phosphor(name).is_some(),
                "the kit has no Phosphor icon named {name:?}"
            );
        }
    }

    #[test]
    fn the_sheet_builds_clean_in_every_theme() {
        for (name, spec) in themes() {
            let (ui, _) = sheet(spec, false);
            assert!(
                ui.diagnostics().is_empty(),
                "{name}: {:?}",
                ui.diagnostics()
            );
            for label in [
                "About Tangent",
                "Tangent",
                "Copy version",
                "Open Settings",
                "Copy Diagnostics",
                "Close About Tangent",
                "WebKit FairPlay is ready",
            ] {
                assert!(
                    ui.find_label(label).is_some(),
                    "{name}: nothing labelled {label:?}"
                );
            }
            assert!(ui.rect_of_key("brand-wordmark").is_some());
            let [_, _, width, height] = ui.rect_of_key(PANEL).expect("the sheet");
            assert_eq!(width, SHEET_WIDTH);
            assert!(
                (380.0..=470.0).contains(&height),
                "{name}: a compact sheet, not {height} tall"
            );
        }
    }

    #[test]
    fn its_controls_ask_what_the_root_already_answers() {
        let (mut ui, host) = sheet(PALETTES[0].spec(Appearance::Dark), true);
        assert!(
            ui.find_label("WebKit FairPlay is drawing this tab")
                .is_some()
        );
        press(&mut ui, "Open Settings", 10.1);
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::OpenSettings]
        ));
        press(&mut ui, "Close About Tangent", 10.2);
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::CloseAbout]
        ));
        // A press on the sheet itself is not a press on the scrim behind it.
        let [x, y, ..] = ui.rect_of_key(PANEL).expect("the sheet");
        ui.input(Input::PointerDown {
            x: x + 12.0,
            y: y + 12.0,
        });
        ui.input(Input::PointerUp {
            x: x + 12.0,
            y: y + 12.0,
        });
        ui.frame(900.0, 640.0, 1.0 / 60.0);
        assert!(
            host.take_requests().is_empty(),
            "a press on the sheet is the sheet's"
        );
        ui.input(Input::PointerDown { x: 8.0, y: 8.0 });
        ui.frame(900.0, 640.0, 1.0 / 60.0);
        assert!(
            matches!(host.take_requests()[..], [RootRequest::CloseAbout]),
            "a press on the scrim closes"
        );
    }

    /// A copy confirms where it was made, asks for one wake at the moment
    /// the confirmation lapses, and reads as itself again after it.
    #[test]
    fn a_copy_confirms_in_place_then_lapses() {
        let (mut ui, _) = sheet(PALETTES[0].spec(Appearance::Dark), false);
        let confirmed = |ui: &Ui, key: &str| ui.rect_of_key_in(key, "copied").is_some();
        assert!(!confirmed(&ui, "about-version-pill") && ui.wake_in().is_none());
        let pill = ui.rect_of_key("about-version-pill").expect("the pill");

        press(&mut ui, "Copy version", 10.1);
        assert_eq!(
            super::super::pasteboard::read().as_deref(),
            Some(model(false).summary().as_str())
        );
        assert!(confirmed(&ui, "about-version-pill"), "the pill confirms");
        assert!(
            !confirmed(&ui, "about-copy-version"),
            "the button did not copy"
        );
        assert_eq!(
            ui.rect_of_key("about-version-pill"),
            Some(pill),
            "confirming never resizes the pill"
        );
        assert!(
            ui.settle(900.0, 640.0, 1.0 / 60.0, 80) < 80,
            "the confirmation comes to rest"
        );
        let wake = ui.wake_in().expect("a wake for the lapse");
        assert!(wake > 0.0 && f64::from(wake) <= COPIED_HOLD_SECS, "{wake}");
        let now = ui.now();

        press(&mut ui, "Copy Diagnostics", now);
        let report = super::super::pasteboard::read().expect("a report");
        assert!(
            report.starts_with("Tangent 0.1.0\n") && report.contains("Session: 3 spaces, 12 tabs"),
            "{report}"
        );
        assert!(confirmed(&ui, "about-copy-version"));

        ui.frame_at(900.0, 640.0, now + COPIED_HOLD_SECS + 0.05);
        ui.settle(900.0, 640.0, 1.0 / 60.0, 120);
        assert!(
            !confirmed(&ui, "about-version-pill") && !confirmed(&ui, "about-copy-version"),
            "both read as themselves again"
        );
    }

    /// The sheet per theme, to PNG: `TANGENT_SECANT_PNG_DIR` names the
    /// directory.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn about_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for (name, spec) in themes() {
            let (mut ui, _) = sheet(spec, name.starts_with("pine"));
            ui.settle(900.0, 640.0, 1.0 / 60.0, 120);
            snapshot(&mut gpu, &ui, (900.0, 640.0), &format!("about-{name}"));
        }
        let (mut ui, _) = sheet(PALETTES[0].spec(Appearance::Dark), false);
        for name in [
            "about-focus-version",
            "about-focus-settings",
            "about-focus-diagnostics",
            "about-focus-close",
        ] {
            ui.input(secant::Input::KeyDown {
                key: secant::Key::Tab,
                modifiers: secant::Modifiers::NONE,
                repeat: false,
            });
            ui.settle(900.0, 640.0, 1.0 / 60.0, 120);
            snapshot(&mut gpu, &ui, (900.0, 640.0), name);
        }
        let (mut ui, _) = sheet(PALETTES[0].spec(Appearance::Dark), false);
        press(&mut ui, "Copy version", 10.1);
        press(&mut ui, "Copy Diagnostics", 10.15);
        for _ in 0..40 {
            let now = ui.now() + 1.0 / 60.0;
            ui.frame_at(900.0, 640.0, now);
        }
        snapshot(&mut gpu, &ui, (900.0, 640.0), "about-copied");
    }
}
