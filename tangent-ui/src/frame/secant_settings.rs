//! Tangent Settings: the `tangent://settings` tab, drawn by Secant in the
//! pane its tab has. Opened by `Cmd+,` / `Tangent -> Settings…`
//! (`IDC_OPTIONS`) or the Command Bar (`"Settings"`), and closed as any tab
//! is.
//!
//! The page is glass. Nothing of Chromium's is under it (the tab's native
//! view is hidden), so what shows through is the window itself: the desktop
//! behind the system's blur, the space's gradient and grain, and the
//! translucent plate the underlay lays in the pane ([`super::underlay`]).
//! The page paints no canvas of its own over that: a rail shaded into the
//! plate, and its groups as panes of glass resting in it, each lit along
//! its top edge ([`glass`]). So it wears the space's colours without naming
//! one, and moves with them while the theme picker, open over it, is
//! dragged.
//!
//! Alone in its tab the page takes the whole island and has no toolbar: its
//! name heads the rail, and its top margin moves the window. Beside another
//! tab in a split it sits under its pane's bar
//! ([`SettingsModel::has_top_bar`]). Either way it is a rail of sections
//! down its left and the section's real workspace, space, engine, shortcut
//! and Chromium controls in grouped cards, two columns across wherever the
//! pane has the room ([`Plan`]). The sidebar beside it stays live, so a
//! layout chosen here is seen at once.
//!
//! The emblem and copy confirmation are the About sheet's
//! ([`super::secant_about`]). Navigation uses the chrome's monochrome glyphs.
//! Bundled favicons identify search providers without fetching remote assets.

use std::rc::Rc;

use secant::prelude::*;
use secant::theme::Theme;
use secant_kit::chrome::{CARD_RADIUS, Glyph, SpaceIcon, frame_gradient, glyph, phosphor};
use uuid::Uuid;

use super::secant_about::{
    AboutModel, CHROMIUM_MAJOR, Craft, Mark, TAGLINE, Weight, button_label, card, counted,
    diagnostics_button, emblem, ico, live_dot, mark, ph, push_button, raised, raised_rim, recessed,
    rule, version_pill,
};
use super::secant_sidebar::{Host, RootRequest};
use crate::commands::{Command, Ordinal};
use crate::state::{
    BROWSER, BrowserSettingsSnapshot, LibrarySection, PageEngine, WindowState,
    is_tangent_settings_url,
};

/// The key a scrim behind Settings had while it was a sheet. A page has no
/// scrim, so nothing is keyed with it; the overlay still names it among its
/// claims.
pub(crate) const BACKDROP: &str = "tangent-settings-backdrop";
/// Key for the Settings page itself: the clear card over its pane. The
/// overlay claims its rect.
pub(crate) const PANEL: &str = "tangent-settings-panel";

/// Prefix of every text field's key in Settings: by it the overlay knows to
/// ask Chromium for the keyboard, which the page behind Settings holds.
pub(crate) const PROFILE_FIELD_PREFIX: &str = "settings-profile-field-";
const NEW_PROFILE_FIELD_KEY: &str = "settings-profile-field-new";
const WEBKIT_ORIGIN_FIELD_KEY: &str = "settings-profile-field-webkit-origin";
const RENAME_PROFILE_FIELD_KEY: &str = "settings-profile-field-rename";
const NEW_ENGINE_NAME_KEY: &str = "settings-profile-field-engine-name";
const NEW_ENGINE_KEYWORD_KEY: &str = "settings-profile-field-engine-keyword";
const NEW_ENGINE_URL_KEY: &str = "settings-profile-field-engine-url";
const ADBLOCK_LIST_SEARCH_KEY: &str = "settings-profile-field-adblock-list-search";
const ADBLOCK_IMPORT_LIST_KEY: &str = "settings-profile-field-adblock-import-list";
const ADBLOCK_TRUSTED_SITE_KEY: &str = "settings-profile-field-adblock-trusted-site";

/// Profile management actions triggered from `tangent://settings` → Profiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProfileActionRequest {
    Create { name: String },
    Rename { profile_key: String, name: String },
    Delete { profile_key: String },
    SetSpaceProfile { space_id: Uuid, profile_key: String },
}
/// Corner radius of the Settings page: the island's own.
pub(crate) const PANEL_RADIUS: f32 = CARD_RADIUS;

pub(super) const RAIL_WIDTH: f32 = 220.0;
/// The rail as icons alone, on a page narrower than [`RAIL_FULL_FROM`].
pub(super) const RAIL_COMPACT: f32 = 52.0;
pub(super) const RAIL_FULL_FROM: f32 = 680.0;
/// The rail's head (the emblem and the page's name) and the margin over it.
pub(super) const RAIL_HEAD: f32 = 36.0;
pub(super) const RAIL_TOP: f32 = 18.0;
/// The quiet strip along the top of a page with no toolbar over it: a
/// press there moves the window. Shallower than every top margin, so it
/// covers nothing that takes a press.
const DRAG_STRIP: f32 = 14.0;
const DRAG_STRIP_KEY: &str = "settings-drag";
/// The widest the content is set, centred in the room beside the rail.
const MEASURE_MAX: f32 = 1040.0;
/// The measure from which groups go two across.
const TWO_UP_FROM: f32 = 680.0;
/// Between two columns of groups, and between two cards of a grid.
const COLUMN_GAP: f32 = 20.0;
const GRID_GAP: f32 = 12.0;
/// Between a section's groups down the page.
const GROUP_GAP: f32 = 28.0;
/// Where a row's text starts when an icon leads it: the rule under it
/// starts there too.
const ICON_ROW_TEXT: f32 = 14.0 + 16.0 + 11.0;

/// How the page is laid out in the island it fills: the one place its
/// widths are decided, so every section agrees on them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    /// The page's rect in the window: x, y, width, height.
    rect: [f32; 4],
    /// The rail is icons alone.
    compact: bool,
    /// The room on each side of the content.
    gutter: f32,
    /// The content's width.
    measure: f32,
    /// Groups go two across.
    two_up: bool,
}

impl Plan {
    /// The plan for `island` (x, y, width, height); an empty one (a model
    /// made without a window) takes the window less its gutter.
    fn of(island: [f32; 4], window_w: f32, window_h: f32) -> Self {
        let rect = if island[2] > 0.0 && island[3] > 0.0 {
            island
        } else {
            [
                8.0,
                8.0,
                (window_w - 16.0).max(320.0),
                (window_h - 16.0).max(240.0),
            ]
        };
        let compact = rect[2] < RAIL_FULL_FROM;
        let detail = rect[2] - if compact { RAIL_COMPACT } else { RAIL_WIDTH };
        let gutter = (detail * 0.045).clamp(20.0, 44.0).round();
        let measure = (detail - 2.0 * gutter).clamp(160.0, MEASURE_MAX);
        Plan {
            rect,
            compact,
            gutter,
            measure,
            two_up: measure >= TWO_UP_FROM,
        }
    }

    /// The width of one of the two groups in a [`pair`].
    fn paired(&self) -> f32 {
        if self.two_up {
            (self.measure - COLUMN_GAP) / 2.0
        } else {
            self.measure
        }
    }

    fn rail(&self) -> f32 {
        if self.compact {
            RAIL_COMPACT
        } else {
            RAIL_WIDTH
        }
    }
}

pub(crate) use crate::commands::SettingsSection;

/// A replacement shell starts in the same section. Only the navigation
/// value crosses windows. The new controls bind to their own host.
pub(crate) fn carry_section(from: &Ui, to: &mut Ui) -> bool {
    let section = *from.models().read::<SettingsSection>();
    to.provide(section);
    *to.models().read::<SettingsSection>() == section
}

impl SettingsSection {
    /// The rail's quiet groups, in order.
    pub(super) const GROUPS: [(&'static str, &'static [Self]); 3] = [
        (
            "Workspace",
            &[
                Self::General,
                Self::Search,
                Self::Spaces,
                Self::Profiles,
                Self::Shortcuts,
            ],
        ),
        (
            "Web",
            &[
                Self::Engines,
                Self::AdBlocker,
                Self::Autofill,
                Self::Privacy,
            ],
        ),
        ("Tangent", &[Self::About]),
    ];

    pub(super) fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Search => "search",
            Self::Spaces => "spaces",
            Self::Profiles => "profiles",
            Self::Shortcuts => "shortcuts",
            Self::Engines => "engines",
            Self::AdBlocker => "adblocker",
            Self::Autofill => "autofill",
            Self::Privacy => "privacy",
            Self::About => "about",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Search => "Search",
            Self::Spaces => "Spaces",
            Self::Profiles => "Profiles",
            Self::Shortcuts => "Shortcuts",
            Self::Engines => "WebKit & Engines",
            Self::AdBlocker => "Ad Blocker",
            Self::Autofill => "Autofill",
            Self::Privacy => "Privacy",
            Self::About => "About",
        }
    }

    fn subtitle(self, private: bool) -> &'static str {
        match self {
            Self::Spaces if private => "An Incognito window has one space of its own.",
            Self::General => {
                "Sidebar, URL bar, startup, import, downloads, zoom and default browser."
            }
            Self::Search => "Default search engine, custom search providers and live completions.",
            Self::Spaces => "Switch spaces, start a new one, or change how this one looks.",
            Self::Profiles => {
                "Separate cookies, logins, history and extensions across your spaces."
            }
            Self::Shortcuts => "The keys that move you through tabs, splits and spaces.",
            Self::Engines => {
                "Two engines, one tab: Chromium by default, WebKit for protected video, plus performance."
            }
            Self::AdBlocker => {
                "Built-in uBlock Origin (Manifest V2): filter lists, default blocking rules, trusted sites and dashboard."
            }
            Self::Autofill => "Passwords, contact details and ways to pay for the active profile.",
            Self::Privacy => {
                "HTTPS, cookies, ad & tracker privacy, passwords, autofill and Chromium pages."
            }
            Self::About => "Updates, browser engines and diagnostics.",
        }
    }

    fn rail_icon(self, ink: Ink) -> El {
        let name = match self {
            Self::General => ph::GENERAL,
            // Let the 18 pt magnifier overhang the 16 pt column equally on both sides.
            Self::Search => {
                return icon(&glyph(Glyph::Search))
                    .size(18., 18.)
                    .margin_xy(-1., 0.)
                    .ink(ink)
                    .decorative();
            }
            Self::Spaces => ph::SPACES,
            Self::Profiles => ph::PROFILE,
            Self::Shortcuts => ph::SHORTCUTS,
            Self::Engines => ph::ENGINES,
            Self::AdBlocker => ph::SHIELD,
            Self::Autofill => {
                return icon(&glyph(Glyph::Key))
                    .size(16., 16.)
                    .ink(ink)
                    .decorative();
            }
            Self::Privacy => ph::PRIVACY,
            Self::About => ph::ABOUT,
        };
        ico(name, 16., ink)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsSpace {
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    pub profile_key: String,
    pub profile_name: String,
    pub active: bool,
    pub tab_count: usize,
    /// The space's own look for its tile: its first seed on the kit's
    /// manifold, in its appearance.
    pub theme: ThemeSpec,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SettingsProfile {
    pub key: String,
    pub name: String,
    pub is_default: bool,
    pub active: bool,
    /// Every space assigned to it, whether or not this window can show it.
    pub space_ids: Vec<Uuid>,
}

/// The tab in front of the window, as the engine section sees it. The
/// engine command acts on that tab alone, so only [`FrontTab::Page`] can
/// have an engine chosen for it here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrontTab {
    /// Settings itself: a page of Tangent's own, which neither engine
    /// draws. `beside` is the host of the page sharing a split with it.
    Settings { beside: Option<String> },
    /// A page, with Settings in the split's other pane. `web` is whether
    /// WebKit can draw it: http or https, as the engine command requires.
    Page { host: String, web: bool },
}

/// Snapshot of real browser state displayed in Tangent Settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsModel {
    /// The pane the page fills, in the window: x, y, width, height
    /// ([`WindowState::tangent_settings_pane`]: the whole island, or the
    /// page's pane of a split, following the sidebar as it resizes, hides
    /// and comes back).
    pub island: [f32; 4],
    /// The pane has its own bar over the page (a split). Without one the
    /// page is the whole card: all four corners are its own, and its top
    /// margin moves the window.
    pub has_top_bar: bool,
    /// The page a command last asked for ([`WindowState::settings_visit`]).
    pub visit: Option<crate::state::SettingsVisit>,
    pub spaces: Vec<SettingsSpace>,
    pub profiles: Vec<SettingsProfile>,
    pub active_space_name: String,
    pub active_profile_name: String,
    pub sidebar_collapsed: bool,
    pub sidebar_autohide: bool,
    pub sidebar_url_bar: bool,
    pub front: FrontTab,
    /// The engine drawing the tab in front.
    pub page_engine: PageEngine,
    pub saved_tabs: usize,
    /// A private window keeps nothing: nothing can be imported in it, and it
    /// has no space to add or theme.
    pub private: bool,
    pub browser_settings: BrowserSettingsSnapshot,
    pub about: AboutModel,
    pub update: Option<crate::state::UpdateNotice>,
}

/// The host of `url` without its scheme, path or a leading `www.`.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// A space's theme for its tile: its first seed, projected as the overlay
/// projects the frame's colour, without resolving (and caching) the
/// space's whole window theme.
fn tile_theme(theme: &crate::theme::SpaceTheme) -> ThemeSpec {
    let seed = theme
        .seed_colors
        .first()
        .map_or(Seed::new(0.18, 0.52, 280.0), |&color| {
            let tone = crate::oklch::Oklch::from_hsla(color);
            Seed::project(Oklch::new(tone.l, tone.c, tone.h_deg))
        });
    let appearance = match theme.appearance {
        crate::theme::Appearance::Light => Appearance::Light,
        crate::theme::Appearance::Dark => Appearance::Dark,
    };
    ThemeSpec { seed, appearance }
}

impl SettingsModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        let (island, has_top_bar) = state.tangent_settings_pane().unwrap_or_else(|| {
            let sidebar_w: f32 = state.effective_sidebar_width().into();
            let (left, top, right, bottom) =
                crate::state::island_edges(state.width as f32, state.height as f32, sidebar_w, 0.0);
            (
                [left, top, (right - left).max(0.0), (bottom - top).max(0.0)],
                false,
            )
        });
        let active_space_id = state.active_space_id;
        let private = state.seal.refuses_durable();
        // The spaces this window can show: an Incognito window has its own
        // one, which belongs to no profile in the catalog. Its settings are
        // the regular profile's, which the host names with them.
        let shown = state.presented_spaces();
        let profile_of = |sp: &crate::state::Space| {
            if private {
                state.browser_settings.profile_key.clone()
            } else {
                sp.profile_id.clone()
            }
        };
        let (spaces, profiles): (Vec<SettingsSpace>, Vec<SettingsProfile>) = BROWSER.with(|b| {
            let browser = b.borrow();
            let active_profile_key = shown
                .iter()
                .find(|sp| Some(sp.id) == active_space_id)
                .map(profile_of);
            let spaces: Vec<SettingsSpace> = shown
                .iter()
                .map(|sp| {
                    let profile_key = profile_of(sp);
                    let profile_name =
                        super::space_ftux::profile_display_name(&browser.profiles, &profile_key);
                    let tab_count = state.tabs.iter().filter(|t| t.space_id == sp.id).count();
                    SettingsSpace {
                        id: sp.id,
                        name: sp.name.clone(),
                        icon: sp.icon.clone(),
                        profile_key,
                        profile_name,
                        active: Some(sp.id) == active_space_id,
                        tab_count,
                        theme: tile_theme(&sp.theme),
                    }
                })
                .collect();
            let profiles: Vec<SettingsProfile> = browser
                .profiles
                .iter()
                .map(|p| {
                    let space_ids: Vec<Uuid> = browser
                        .spaces
                        .iter()
                        .filter(|sp| sp.profile_id == p.key)
                        .map(|sp| sp.id)
                        .collect();
                    SettingsProfile {
                        key: p.key.clone(),
                        name: p.name.clone(),
                        is_default: p.key == browser.default_profile_key,
                        active: active_profile_key.as_deref() == Some(p.key.as_str()),
                        space_ids,
                    }
                })
                .collect();
            (spaces, profiles)
        });
        let active_space_name = spaces
            .iter()
            .find(|s| s.active)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Space".to_string());
        let active_profile_name = profiles
            .iter()
            .find(|p| p.active)
            .map(|p| p.name.clone())
            .or_else(|| {
                spaces
                    .iter()
                    .find(|s| s.active)
                    .map(|s| s.profile_name.clone())
            })
            .unwrap_or_else(|| "Default".to_string());
        Self {
            island,
            has_top_bar,
            visit: state.settings_visit,
            spaces,
            profiles,
            active_space_name,
            active_profile_name,
            sidebar_collapsed: state.sidebar_collapsed,
            sidebar_autohide: state.sidebar_autohide,
            sidebar_url_bar: state.sidebar_url_bar,
            front: front_tab(state),
            page_engine: state.page_engine,
            saved_tabs: state.saved_tabs.iter().filter(|s| !s.is_folder).count(),
            private,
            browser_settings: state.browser_settings.clone(),
            about: AboutModel::capture(state),
            update: state.update_notice.clone(),
        }
    }
}

/// The tab in front: the page of a split whose other pane is Settings, read
/// from the address the engine command itself reads; Settings otherwise.
fn front_tab(state: &WindowState) -> FrontTab {
    let active = state
        .active_tab_id
        .as_ref()
        .and_then(|id| state.tabs.iter().find(|tab| &tab.key == id));
    let on_settings = state.empty_state
        || state.url_text.is_empty()
        || is_tangent_settings_url(&state.url_text)
        || active.is_none_or(|tab| is_tangent_settings_url(&tab.url));
    if on_settings {
        let beside = state.split_panes().and_then(|panes| {
            panes
                .into_iter()
                .find(|tab| !is_tangent_settings_url(&tab.url))
                .map(|tab| host_of(&tab.url).to_string())
        });
        FrontTab::Settings { beside }
    } else {
        FrontTab::Page {
            host: host_of(&state.url_text).to_string(),
            web: state.url_text.starts_with("https://") || state.url_text.starts_with("http://"),
        }
    }
}

// --- The glass ------------------------------------------------------------

/// The button that opens an import.
pub(super) const IMPORT_ROW: &str = "settings-import-browser";
/// The Ad Blocker section while it shows.
pub(super) const AD_BLOCKER_PAGE: &str = "settings-scroll-adblocker";
const ARCHIVE_ROW: &str = "settings-archive";

/// The About sheet's craft, set for a clear page over the space's own
/// plate rather than for Thick glass. Every surface here is a wash, never a
/// colour, so the space's gradient, its grain and the desktop behind them
/// stay in view through all of it: a card is a thin pane of white (enough
/// on a light space to lift off the plate, little enough to keep its tint),
/// a plate a thicker one, a well a shade.
pub(super) fn page_craft(theme: &Theme) -> Craft {
    let craft = Craft::of(theme);
    if theme.dark {
        Craft {
            card: Paint::white(0.06),
            card_rim: Paint::white(0.09),
            ..craft
        }
    } else {
        Craft {
            card: Paint::white(0.50),
            // Far enough apart to see on a card that is nearly white itself.
            plate: Paint::white(0.68),
            plate_hover: Paint::white(1.0),
            plate_press: Paint::white(0.30),
            ..craft
        }
    }
}

/// A pane's fill under the pointer and under a press: more of the same
/// white, so it brightens as glass does and never greys.
pub(super) fn pane_hover(craft: &Craft) -> Paint {
    if craft.dark {
        Paint::white(0.10)
    } else {
        Paint::white(0.70)
    }
}

pub(super) fn pane_press(craft: &Craft) -> Paint {
    if craft.dark {
        Paint::white(0.075)
    } else {
        Paint::white(0.40)
    }
}

/// The edge of a pane of glass under the light from above: a specular line
/// along its top that is gone by its shoulders, and the faintest line where
/// its foot meets the page.
fn glass_rim(dark: bool) -> Gradient {
    if dark {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.22))
            .stop(0.3, Paint::white(0.08))
            .stop(1.0, Paint::white(0.045))
    } else {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.95))
            .stop(0.45, Paint::white(0.5))
            .stop(1.0, Paint::black(0.075))
    }
}

/// Rest `el` in the page as a pane of glass: the card's wash, its lit rim,
/// and the contact shadow that sets it down on the plate.
pub(super) fn glass(el: El, craft: &Craft) -> El {
    el.fill(craft.card)
        .hairline(glass_rim(craft.dark))
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(1.0, 3.0).paint(Paint::black(if craft.dark { 0.14 } else { 0.045 })))
}

/// The light along the page's top edge, as the kit's page card wears it.
pub(super) fn page_rim(dark: bool) -> Gradient {
    let (light, strength) = if dark { (0.30, 0.81) } else { (0.95, 0.59) };
    Gradient::vertical()
        .stop(0.0, Paint::white(light * strength))
        .stop(0.04, Paint::white(0.15 * light * strength))
        .stop(0.4, Paint::Clear)
        .stop(1.0, Paint::Clear)
}

// --- Parts ----------------------------------------------------------------

/// A group: an optional quiet heading, its card (or cards), and an optional
/// note under them.
fn group(title: Option<&str>, body: El, note: Option<&str>) -> El {
    column()
        .fill_width()
        .gap(8.0)
        .children(title.map(|title| {
            text(title)
                .font_size(11.5)
                .weight(600.0)
                .ink(Ink::Quiet)
                .wrap()
        }))
        .child(body)
        .children(note.map(|note| {
            text(note)
                .font_size(11.5)
                .line_height(1.35)
                .ink(Ink::Faint)
                .wrap()
        }))
}

/// A card of `rows` with a rule between each, starting `inset` in.
fn rows(craft: &Craft, inset: f32, rows: impl IntoIterator<Item = El>) -> El {
    let mut list = glass(column().fill_width().radius(12.0).squircle().clip(), craft);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(rule(craft, inset));
        }
        list = list.child(row);
    }
    list
}

/// The rows a list can lose, with `last` (the field that adds one) under
/// them. Focus on a row that goes away moves to the next row, or the one
/// before the last; only an empty list hands it on to `last`.
fn rows_to_lose(craft: &Craft, inset: f32, lines: impl IntoIterator<Item = El>, last: El) -> El {
    let mut list = column().key("rows").fill_width().keeps_focus_inside();
    for (index, line) in lines.into_iter().enumerate() {
        if index > 0 {
            list = list.child(rule(craft, inset));
        }
        list = list.child(line);
    }
    rows(craft, inset, [list, last])
}

/// A button that has nothing to do until `ready`: until then it is faint and
/// takes no press and no focus.
fn when_ready(button: El, ready: bool) -> El {
    if ready {
        button.focusable()
    } else {
        button.disabled(true).opacity(0.45).cursor(Cursor::Default)
    }
}

/// What had focus is about to go or was a step to something else: the keyboard
/// moves to the control keyed `key`. After a pointer's press nothing has it.
pub(super) fn move_keyboard(act: &mut Act, key: &str) {
    if act.focus_visible() {
        act.focus_key(key)
    } else {
        act.blur()
    }
}

/// The least width a row's text is set in before its control goes under it.
const TEXT_LEAST: f32 = 120.0;

/// A row's two lines of text: what it is, and a line about it.
fn row_text(title: &str, detail: &str) -> El {
    column()
        .grow()
        .basis(TEXT_LEAST)
        .min_width(0.0)
        .gap(2.0)
        .child(
            text(title)
                .font_size(13.0)
                .weight(500.0)
                .ink(Ink::Primary)
                .wrap(),
        )
        .child(
            text(detail)
                .font_size(11.5)
                .line_height(1.35)
                .ink(Ink::Faint)
                .wrap(),
        )
}

/// A row that states a setting and ends in its control, which goes under the
/// text where it would squeeze it.
fn setting_row(title: &str, detail: &str, trailing: El) -> El {
    row()
        .fill_width()
        .wrap()
        .min_height(52.0)
        .padding_xy(14.0, 10.0)
        .gap(14.0)
        .align(Align::Center)
        .child(row_text(title, detail))
        .child(trailing)
}

/// Under this much room a row of choices goes below its text: beside it, one
/// of them would be cut off.
const CHOICES_BESIDE_FROM: f32 = 500.0;

/// A [`setting_row`] whose control is a row of choices, in a card `room`
/// wide ([`Plan::measure`], or [`Plan::paired`] in a [`pair`]).
fn choice_row(room: f32, title: &str, detail: &str, choices: El) -> El {
    if room >= CHOICES_BESIDE_FROM {
        return setting_row(title, detail, choices);
    }
    column()
        .fill_width()
        .padding_xy(14.0, 12.0)
        .gap(10.0)
        .align(Align::Start)
        .child(row().fill_width().child(row_text(title, detail)))
        .child(choices.max_width(room - 28.0).wrap())
}

/// A row that goes somewhere: a monochrome icon, its text, an optional key
/// hint, and a mark for where it leads ([`Mark::Caret`] further into
/// Tangent, [`Mark::Out`] out to a page).
fn link_row(
    craft: &Craft,
    icon: &str,
    title: &str,
    detail: &str,
    keys: Option<String>,
    leads: Mark,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    link_row_with_icon(
        craft,
        ico(icon, 16.0, Ink::Quiet),
        title,
        detail,
        keys,
        leads,
        on_press,
    )
}

fn link_row_with_icon(
    craft: &Craft,
    leading: El,
    title: &str,
    detail: &str,
    keys: Option<String>,
    leads: Mark,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    let wash = craft.wash;
    row()
        .key(format!(
            "settings-link-{}",
            title.to_lowercase().replace(' ', "-")
        ))
        .fill_width()
        .min_height(52.0)
        .padding_xy(14.0, 10.0)
        .gap(11.0)
        .align(Align::Center)
        .hover(move |s| s.fill(wash.rest))
        .pressed(move |s| s.fill(wash.hover))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Link)
        .label(title)
        .focusable()
        .on_press(on_press)
        .child(leading)
        .child(row_text(title, detail))
        .children(keys.map(|keys| {
            text(keys)
                .font_size(12.0)
                .letter_spacing(0.6)
                .ink(Ink::Faint)
        }))
        .child(mark(leads, 13.0, Ink::Faint))
}

/// A switch: a neutral track while off and filled with the
/// theme's accent while on, and a knob that springs across it.
pub(super) fn switch(
    craft: &Craft,
    on: bool,
    label: &str,
    on_toggle: impl Fn(&mut Act) + 'static,
) -> El {
    let knob = el()
        .key("knob")
        .left(2.0)
        .top(2.0)
        .size(17.0, 17.0)
        .radius(8.5)
        .fill(Paint::Raw(Oklch::new(0.985, 0.0, 0.0), 1.0))
        .shadows([
            Shadow::drop(0.0, 0.0).spread(0.5).paint(Paint::black(0.08)),
            Shadow::drop(1.0, 2.5).paint(Paint::black(0.30)),
        ])
        .translate(if on { 15.0 } else { 0.0 }, 0.0)
        .animate_look(Spring::new(0.30, 0.18))
        .decorative();
    let track = stack().size(36.0, 21.0).radius(10.5);
    let track = if on {
        let track = track
            .fill(Tok::Accent)
            .hairline(Paint::white(0.14))
            .border_place(BorderPlace::Inside);
        if craft.dark {
            track.shadow(Shadow::inner(1.0, 2.0).paint(Paint::black(0.14)))
        } else {
            track
        }
    } else if craft.dark {
        recessed(track, craft)
    } else {
        // Give the white knob contrast without a shadow inside the track.
        track.fill(Paint::black(0.14))
    };
    track
        .key(format!(
            "settings-switch-{}",
            label.to_lowercase().replace(' ', "-")
        ))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .role(Role::Switch)
        .focusable()
        .press_keeps_focus()
        .hover(|s| s.opacity(0.88))
        .press_scale(0.95)
        .pressed(|s| s.opacity(0.8))
        .label(label)
        .selected(on)
        .on_press(on_toggle)
        .child(knob)
}

/// One sculpted keycap: a body lit from above, a hard edge under it for the
/// key's side, and a soft shadow where it meets the card.
fn keycap(craft: &Craft, key: &str) -> El {
    let dark = craft.dark;
    let body = if dark {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.17))
            .stop(1.0, Paint::white(0.09))
    } else {
        Gradient::vertical()
            .stop(0.0, Paint::white(1.0))
            .stop(1.0, Paint::white(0.78))
    };
    row()
        .height(21.0)
        .min_width(21.0)
        .padding_xy(if key.chars().count() > 1 { 6.0 } else { 0.0 }, 0.0)
        .radius(5.5)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(body)
        .hairline(raised_rim(dark))
        .border_place(BorderPlace::Inside)
        .shadows([
            Shadow::drop(1.0, 0.0).paint(Paint::black(if dark { 0.42 } else { 0.16 })),
            Shadow::drop(2.0, 3.0).paint(craft.glaze.contact),
            Shadow::inner(1.0, 0.0).paint(Paint::white(if dark { 0.10 } else { 0.9 })),
        ])
        .child(text(key).font_size(11.5).weight(550.0).ink(Ink::Quiet))
        .decorative()
}

/// A chord as a run of keycaps.
fn keycaps(craft: &Craft, caps: &[String]) -> El {
    row()
        .gap(3.0)
        .align(Align::Center)
        .children(caps.iter().map(|cap| keycap(craft, cap)))
}

/// The mark of a choice among a few: filled with the accent and checked
/// when it is the one chosen, an empty ring otherwise.
fn choice_mark(on: bool) -> El {
    let ring = row()
        .size(16.0, 16.0)
        .radius(8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative();
    if on {
        ring.fill(Tok::Accent)
            .shadow(Shadow::inner(1.0, 1.0).paint(Paint::white(0.22)))
            .child(mark(Mark::Check, 11.0, Paint::white(0.96)))
    } else {
        ring.border(1.0, Ink::Faint)
            .border_place(BorderPlace::Inside)
            .opacity(0.7)
    }
}

/// One of a few choices shown as cards side by side: the chosen one is
/// raised off the page, the rest rest in it. `enabled` false leaves the
/// card dimmed and takes its press away.
fn choice_card(
    craft: &Craft,
    label: &str,
    chosen: bool,
    enabled: bool,
    body: El,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    let c = *craft;
    let shell = column()
        .grow()
        .basis(0.0)
        .min_width(0.0)
        .padding(9.0)
        .gap(10.0)
        .radius(14.0)
        .squircle()
        .key(format!(
            "settings-choice-{}",
            label.to_lowercase().replace(' ', "-")
        ))
        .role(Role::Radio)
        .label(label)
        .selected(chosen);
    let shell = if chosen {
        raised(shell, craft)
    } else {
        glass(shell, craft)
    };
    let shell = if !enabled {
        shell.opacity(0.5).disabled(true)
    } else if chosen {
        shell.cursor(Cursor::Pointer).focusable().on_press(on_press)
    } else {
        shell
            .cursor(Cursor::Pointer)
            .hover(move |s| s.fill(pane_hover(&c)))
            .press_scale(0.99)
            .pressed(move |s| s.fill(pane_press(&c)))
            .focusable()
            .on_press(on_press)
    };
    shell.animate_look(motion::SNAPPY).child(body)
}

/// A space's icon at `size`, in the ink of whatever it sits on.
fn space_icon(icon_spec: &SpaceIcon, size: f32) -> El {
    match icon_spec {
        SpaceIcon::Glyph(g) => icon(&glyph(*g))
            .size(size, size)
            .ink(Ink::Primary)
            .decorative(),
        SpaceIcon::Emoji(e) => text(e.clone()).font_size(size * 0.95).decorative(),
        SpaceIcon::Phosphor(name) => match phosphor(name) {
            Some(shape) => icon(&shape).size(size, size).ink(Ink::Primary).decorative(),
            None => icon(&glyph(Glyph::Globe))
                .size(size, size)
                .ink(Ink::Primary)
                .decorative(),
        },
    }
}

/// A space's tile: its icon on its own frame colour, lit like the app's.
fn space_tile(craft: &Craft, space: &SettingsSpace, size: f32) -> El {
    let theme = Theme::resolve(space.theme);
    let icon_spec = SpaceIcon::parse(&space.icon).unwrap_or(SpaceIcon::Glyph(Glyph::Globe));
    row()
        .size(size, size)
        .radius((size * 0.29).round())
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(frame_gradient(&theme, 1.0))
        .hairline(raised_rim(theme.dark))
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(1.0, 3.0).paint(craft.glaze.contact))
        .theme(&theme)
        .child(space_icon(&icon_spec, (size * 0.46).round()))
}

/// The row that opens the active space's theme picker.
fn theme_row(craft: &Craft, model: &SettingsModel, host: &Rc<Host>) -> El {
    let open = host.clone();
    // The space's own tile, in its own colours: what Customize will change.
    let tile = model
        .spaces
        .iter()
        .find(|space| space.active)
        .map(|space| space_tile(craft, space, 28.0));
    if model.private {
        return setting_row(
            "Space Theme",
            "An Incognito window always has its own look.",
            row().children(tile),
        );
    }
    let customize = push_button(craft, Weight::Quiet, 28.0, button_label("Customize…"))
        .key("settings-open-theme")
        .label("Customize Space Theme")
        .focusable()
        .on_press(move |_| open.request(RootRequest::OpenThemePicker));
    setting_row(
        "Space Theme",
        &format!(
            "Colour, gradient and grain for “{}”.",
            model.active_space_name
        ),
        row()
            .gap(10.0)
            .align(Align::Center)
            .children(tile)
            .child(customize),
    )
}

/// Two groups side by side while the page has room for two columns, one
/// over the other when it has not.
fn pair(plan: &Plan, first: El, second: El) -> El {
    if plan.two_up {
        let cell = |content: El| column().grow().basis(0.0).min_width(0.0).child(content);
        row()
            .fill_width()
            .gap(COLUMN_GAP)
            .align(Align::Start)
            .child(cell(first))
            .child(cell(second))
    } else {
        column()
            .fill_width()
            .gap(GROUP_GAP)
            .child(first)
            .child(second)
    }
}

/// `cells` laid `across` to a line over the page's measure, every cell the
/// same width (a short last line's too) at a height of its own.
fn grid(plan: &Plan, across: usize, cells: impl IntoIterator<Item = El>) -> El {
    let across = across.max(1);
    let width = ((plan.measure - GRID_GAP * (across - 1) as f32) / across as f32).floor();
    let mut cells = cells.into_iter().peekable();
    let mut grid = column().fill_width().gap(GRID_GAP);
    while cells.peek().is_some() {
        grid = grid.child(
            row()
                .fill_width()
                .gap(GRID_GAP)
                .children(cells.by_ref().take(across).map(|cell| cell.width(width))),
        );
    }
    grid
}

/// An icon in a small well: what leads a card that goes somewhere or names
/// an engine.
fn icon_well(craft: &Craft, name: &str, size: f32) -> El {
    let side = (size * 0.48).round();
    let face = if name == ph::PASSWORDS {
        icon(&glyph(Glyph::Key))
            .size(side, side)
            .ink(Ink::Primary)
            .decorative()
    } else {
        ico(name, side, Ink::Primary)
    };
    recessed(
        row()
            .size(size, size)
            .radius((size * 0.29).round())
            .squircle()
            .align(Align::Center)
            .justify(Justify::Center),
        craft,
    )
    .child(face)
    .decorative()
}

// --- General --------------------------------------------------------------

/// The miniature window at full scale, and the sidebar in it.
const MINI: (f32, f32) = (420.0, 132.0);
const MINI_SIDEBAR: f32 = 106.0;

/// A miniature of the window in the active space's own frame colour,
/// `width` across: the sidebar pinned beside the page, or (`floating`) the
/// page at full width with the sidebar away, sliding in over it while the
/// pointer is on the card named `hover`. When `url_in_sidebar` is true, the
/// address capsule sits inside the sidebar and the page fills the full card.
fn layout_preview(
    cx: &Cx,
    craft: &Craft,
    floating: bool,
    url_in_sidebar: bool,
    hover: &str,
    width: f32,
) -> El {
    let g = craft.glaze;
    let dark = craft.dark;
    // Everything in it is set at one scale and lands on the half point.
    let scale = (width / MINI.0).clamp(0.5, 1.0);
    let s = |points: f32| (points * scale * 2.0).round() / 2.0;
    let ink = |alpha: f32| {
        if dark {
            Paint::white(alpha)
        } else {
            Paint::black(alpha)
        }
    };
    let line = |percent: f32, height: f32, fill: Paint| {
        el().width_pct(percent)
            .height(s(height))
            .radius(s(height / 2.0))
            .fill(fill)
            .decorative()
    };
    let tile = || {
        el().grow()
            .height(s(14.0))
            .radius(s(4.0))
            .fill(g.tile)
            .decorative()
    };
    let tab = |percent: f32, selected: bool| {
        let tab = row()
            .fill_width()
            .height(s(12.5))
            .padding_xy(s(4.0), 0.0)
            .gap(s(4.0))
            .radius(s(4.0))
            .align(Align::Center)
            .child(
                el().size(s(5.5), s(5.5))
                    .radius(s(1.5))
                    .fill(ink(if selected { 0.34 } else { 0.16 })),
            )
            .child(line(percent, 3.5, ink(if selected { 0.30 } else { 0.12 })));
        if selected {
            tab.fill(g.row_selected)
        } else {
            tab
        }
    };
    let mut lights = row()
        .fill_width()
        .align(Align::Center)
        .gap(s(3.0))
        .margin_sides([s(1.0), s(0.5), s(1.0), s(3.5)])
        .children((0..3).map(|_| el().size(s(5.0), s(5.0)).radius(s(2.5)).fill(ink(0.20))));
    if url_in_sidebar {
        lights = lights
            .child(el().grow())
            .children((0..3).map(|_| el().size(s(4.0), s(4.0)).radius(s(1.5)).fill(ink(0.22))));
    }
    let mini_url = url_in_sidebar.then(|| {
        row()
            .fill_width()
            .height(s(13.0))
            .padding_xy(s(4.5), 0.0)
            .gap(s(3.5))
            .margin_sides([0.0, 0.0, 0.0, s(3.0)])
            .radius(s(4.0))
            .squircle()
            .align(Align::Center)
            .fill(g.well)
            .hairline(ink(0.14))
            .border_place(BorderPlace::Inside)
            .child(el().size(s(4.5), s(4.5)).radius(s(1.5)).fill(ink(0.32)))
            .child(line(56.0, 3.0, ink(0.32)))
            .child(el().grow())
            .child(el().size(s(4.0), s(4.0)).radius(s(1.5)).fill(ink(0.24)))
            .child(el().size(s(4.0), s(4.0)).radius(s(1.5)).fill(ink(0.24)))
    });
    let tabs = column()
        .width(s(MINI_SIDEBAR))
        .padding(s(6.5))
        .gap(s(2.5))
        .child(lights)
        .children(mini_url)
        .child(
            row()
                .fill_width()
                .gap(s(3.5))
                .margin_sides([0.0, 0.0, 0.0, s(3.0)])
                .child(tile())
                .child(tile())
                .child(tile()),
        )
        .child(tab(62.0, true))
        .child(tab(74.0, false))
        .children((!url_in_sidebar).then(|| tab(52.0, false)))
        .decorative();
    let block = || el().grow().fill_height().radius(s(5.0)).fill(ink(0.05));
    let top_strip = (!url_in_sidebar).then(|| {
        row()
            .fill_width()
            .height(s(15.0))
            .align(Align::Center)
            .justify(Justify::Center)
            .child(line(36.0, 6.0, ink(0.12)))
    });
    let page = column()
        .radius(s(6.5))
        .squircle()
        .clip()
        .fill(if dark {
            Paint::Raw(Oklch::new(0.155, 0.006, cx.theme().surface.h_deg), 1.0)
        } else {
            Paint::white(0.98)
        })
        .hairline(ink(0.08))
        .border_place(BorderPlace::Inside)
        .children(top_strip)
        .child(
            column()
                .grow()
                .fill_width()
                .padding_sides([
                    s(14.0),
                    s(if url_in_sidebar { 11.0 } else { 5.0 }),
                    s(14.0),
                    s(10.0),
                ])
                .gap(s(4.5))
                .child(line(40.0, 7.0, ink(0.15)))
                .child(line(84.0, 3.5, ink(0.07)))
                .child(
                    row()
                        .grow()
                        .fill_width()
                        .gap(s(6.0))
                        .margin_sides([0.0, s(3.0), 0.0, 0.0])
                        .child(block())
                        .child(block())
                        .child(block()),
                ),
        )
        .decorative();
    let window = stack()
        .fill_width()
        .height(s(MINI.1))
        .radius(9.0)
        .squircle()
        .clip()
        .fill(frame_gradient(cx, 1.0))
        .hairline(raised_rim(dark))
        .border_place(BorderPlace::Inside)
        .decorative();
    let edge = s(6.0);
    if floating {
        let drawer = tabs
            .left(edge)
            .top(edge)
            .bottom(edge)
            .radius(s(7.0))
            .squircle()
            .fill(frame_gradient(cx, 1.0))
            .hairline(raised_rim(dark))
            .border_place(BorderPlace::Inside)
            .shadow(Shadow::drop(2.0, 10.0).paint(Paint::black(if dark { 0.5 } else { 0.22 })))
            // Away at rest, as the real one is; under the pointer it comes in.
            .translate(-(s(MINI_SIDEBAR) + 20.0), 0.0)
            .group_hover(hover, |s| s.translate(0.0, 0.0))
            .animate_look(Spring::new(0.34, 0.10));
        window
            .child(page.left(edge).top(edge).right(edge).bottom(edge))
            .child(drawer)
    } else {
        window.child(
            row()
                .inset(0.0)
                .child(tabs)
                .child(page.grow().margin_sides([0.0, edge, edge, edge])),
        )
    }
}

fn send_setting(host: &Rc<Host>, key: &'static str, value: impl Into<String>) {
    host.request(RootRequest::BrowserSettingAction {
        key: key.to_string(),
        value: value.into(),
    });
}

const SAFE_BROWSING_TITLE: &str = "Warn About Dangerous Sites";
/// Google's terms ask for this notice where the protection is turned on.
const SAFE_BROWSING_LIMITS: &str = "No list is complete: some risky sites aren’t listed, and some safe sites are listed by mistake. Downloads and extensions aren’t checked.";

fn bool_setting_row(
    craft: &Craft,
    title: &str,
    detail: &str,
    on: bool,
    key: &'static str,
    host: &Rc<Host>,
) -> El {
    let h = host.clone();
    let next = if on { "false" } else { "true" };
    setting_row(
        title,
        detail,
        switch(craft, on, title, move |_| send_setting(&h, key, next))
            .key(format!("settings-toggle-{key}")),
    )
}

fn compact_download_path(path: &str) -> String {
    if path.is_empty() {
        return "~/Downloads".to_string();
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
        && let Some(rest) = path.strip_prefix(&home)
    {
        return if rest.is_empty() {
            "~".to_string()
        } else {
            format!("~{rest}")
        };
    }
    path.to_string()
}

/// The key of the archive's chosen one of its five choices, or of the first
/// while the setting isn't known yet.
pub(crate) fn archive_choice(model: &SettingsModel) -> String {
    let hours = model.browser_settings.archive_after_hours;
    format!("{ARCHIVE_ROW}-{}", if hours < 0 { 12 } else { hours })
}

/// One choice of a few, by pointer or keyboard.
fn segmented_pills<const N: usize>(
    craft: &Craft,
    options: [(&'static str, &'static str); N],
    active: &str,
    key_prefix: &str,
    setting_key: &'static str,
    host: &Rc<Host>,
) -> El {
    let host = host.clone();
    pills(
        craft,
        options,
        active,
        key_prefix,
        Pressable::Others,
        move |_, value| send_setting(&host, setting_key, value),
    )
}

/// Which of the [`pills`] can be pressed.
#[derive(Clone, Copy, PartialEq)]
enum Pressable {
    /// All but the active one.
    Others,
    All,
    None,
}

/// Choices side by side, the `active` one raised.
fn pills<const N: usize>(
    craft: &Craft,
    options: [(&'static str, &'static str); N],
    active: &str,
    key_prefix: &str,
    pressable: Pressable,
    pick: impl Fn(&mut Act, &'static str) + 'static,
) -> El {
    let c = *craft;
    let pick = Rc::new(pick);
    let mut bar = recessed(
        row()
            .padding(3.0)
            .gap(2.0)
            .radius(9.0)
            .squircle()
            .align(Align::Center),
        craft,
    );
    for (value, label) in options {
        let chosen = value == active;
        let pick = pick.clone();
        let mut pill = row()
            .key(format!("{key_prefix}-{value}"))
            .height(24.0)
            .padding_xy(if N > 3 { 8.0 } else { 10.0 }, 0.0)
            .radius(6.5)
            .squircle()
            .align(Align::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Radio)
            .label(label)
            .selected(chosen)
            .focusable()
            .press_keeps_focus()
            .disabled(pressable == Pressable::None)
            .child(
                text(label)
                    .font_size(12.0)
                    .weight(if chosen { 600.0 } else { 500.0 })
                    .ink(if chosen { Ink::Primary } else { Ink::Quiet }),
            );
        if !chosen {
            pill = pill
                .hover(move |s| s.fill(c.wash.rest))
                .press_scale(0.97)
                .pressed(move |s| s.fill(c.wash.hover))
                .animate_look(motion::SNAPPY);
        }
        if !chosen || pressable == Pressable::All {
            pill = pill.on_press(move |act| pick(act, value));
        }
        bar = bar.child(if chosen { raised(pill, craft) } else { pill });
    }
    bar
}

/// Under this much room the cards that choose a layout go one below the other.
const CARDS_BESIDE_FROM: f32 = 260.0;

fn general_body(cx: &Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    // Two cards side by side, while each has room for its name. A layout
    // card's own padding is 9 a side.
    let beside = plan.measure >= CARDS_BESIDE_FROM;
    let preview_width = if beside {
        (plan.measure - GRID_GAP) / 2.0
    } else {
        plan.measure
    } - 18.0;
    let pair_of_cards = || {
        if beside { row() } else { column() }
            .fill_width()
            .gap(GRID_GAP)
    };
    let layout = |title: &str, caption: &str, floating: bool| {
        let chosen = model.sidebar_autohide == floating;
        let (collapsed, change_mode) = (model.sidebar_collapsed, !chosen);
        let pick = host.clone();
        let name = if floating {
            "settings-layout-autohide"
        } else {
            "settings-layout-pinned"
        };
        let caption = row()
            .fill_width()
            .padding_sides([5.0, 0.0, 4.0, 3.0])
            .gap(8.0)
            .align(Align::Center)
            .child(
                column()
                    .grow()
                    .min_width(0.0)
                    .gap(2.0)
                    .child(text(title).font_size(13.5).weight(600.0).ink(Ink::Primary))
                    .child(text(caption).font_size(12.0).ink(Ink::Faint).truncate()),
            )
            .child(choice_mark(chosen));
        let body = column()
            .fill_width()
            .gap(10.0)
            .child(layout_preview(
                cx,
                &craft,
                floating,
                model.sidebar_url_bar,
                name,
                preview_width,
            ))
            .child(caption);
        // Choosing a layout shows it: the mode changes if it must, and a
        // sidebar that was put away comes back wearing it.
        choice_card(
            &craft,
            &format!("{title} sidebar"),
            chosen,
            true,
            body,
            move |_| {
                if change_mode {
                    pick.request(RootRequest::ToggleSidebarAutoHide);
                }
                if collapsed {
                    pick.request(RootRequest::Command(Command::ToggleSidebar));
                }
            },
        )
        .key(name)
        .group(name)
    };
    let layouts = pair_of_cards()
        .role(Role::RadioGroup)
        .label("Sidebar layout")
        .child(layout("Pinned", "Tabs stay beside the page", false))
        .child(layout("Auto-Hide", "Slides in from the left edge", true));

    let url_bar_card = |title: &str, caption: &str, in_sidebar: bool| {
        let chosen = model.sidebar_url_bar == in_sidebar;
        let (collapsed, change_mode) = (model.sidebar_collapsed, !chosen);
        let pick = host.clone();
        let name = if in_sidebar {
            "settings-urlbar-sidebar"
        } else {
            "settings-urlbar-top"
        };
        let caption = row()
            .fill_width()
            .padding_sides([5.0, 0.0, 4.0, 3.0])
            .gap(8.0)
            .align(Align::Center)
            .child(
                column()
                    .grow()
                    .min_width(0.0)
                    .gap(2.0)
                    .child(text(title).font_size(13.5).weight(600.0).ink(Ink::Primary))
                    .child(text(caption).font_size(12.0).ink(Ink::Faint).truncate()),
            )
            .child(choice_mark(chosen));
        let body = column()
            .fill_width()
            .gap(10.0)
            .child(layout_preview(
                cx,
                &craft,
                false,
                in_sidebar,
                name,
                preview_width,
            ))
            .child(caption);
        choice_card(
            &craft,
            &format!("{title} URL bar"),
            chosen,
            true,
            body,
            move |_| {
                if change_mode {
                    pick.request(RootRequest::Command(Command::ToggleUrlBarPlacement));
                } else if in_sidebar && collapsed {
                    pick.request(RootRequest::Command(Command::ToggleSidebar));
                }
            },
        )
        .key(name)
        .group(name)
    };
    let url_bar_modes = pair_of_cards()
        .role(Role::RadioGroup)
        .label("URL bar placement")
        .child(url_bar_card(
            "Top Bar",
            "Address bar sits above the page",
            false,
        ))
        .child(url_bar_card(
            "Sidebar",
            "Frameless page with URL bar in the sidebar",
            true,
        ));

    let toggle = host.clone();
    let show_sidebar = setting_row(
        "Show Sidebar",
        "Put it away for a full-width page, and bring it back the same way.",
        row()
            .gap(12.0)
            .align(Align::Center)
            .children(
                Chord::bound(Command::ToggleSidebar).map(|chord| keycaps(&craft, &chord.caps)),
            )
            .child(switch(
                &craft,
                !model.sidebar_collapsed,
                "Show Sidebar",
                move |_| toggle.request(RootRequest::Command(Command::ToggleSidebar)),
            )),
    );
    let account = host.clone();
    let account_link = link_row(
        &craft,
        ph::PROFILE,
        "Tangent Account",
        "Manage sync on this Mac.",
        None,
        Mark::Caret,
        move |_| send_setting(&account, "tangent_account", ""),
    )
    .native_cursor(Cursor::Pointer);
    let controls = column()
        .key("settings-general-controls")
        .fill_width()
        .gap(10.0)
        .child(group(
            Some("Sync"),
            rows(&craft, ICON_ROW_TEXT, [account_link]),
            None,
        ))
        .child(group(
            Some("Visibility"),
            rows(&craft, 14.0, [show_sidebar]),
            None,
        ))
        .child(group(
            Some("Appearance"),
            rows(&craft, 14.0, [theme_row(&craft, model, host)]),
            None,
        ));

    let (overview, downloads, history, extensions) =
        (host.clone(), host.clone(), host.clone(), host.clone());
    let jumps = rows(
        &craft,
        ICON_ROW_TEXT,
        [
            link_row(
                &craft,
                ph::SPACES,
                "Spaces Overview",
                "Every space and its tabs, side by side.",
                None,
                Mark::Caret,
                move |_| overview.request(RootRequest::OpenLibrary(LibrarySection::Spaces)),
            ),
            link_row(
                &craft,
                ph::DOWNLOADS,
                "Downloads & Media",
                "Recent downloads and saved media.",
                Chord::glyphs(Command::Downloads),
                Mark::Caret,
                move |_| downloads.request(RootRequest::Command(Command::Downloads)),
            ),
            link_row(
                &craft,
                ph::HISTORY,
                "History",
                "Search and reopen pages you have visited.",
                Chord::glyphs(Command::History),
                Mark::Caret,
                move |_| history.request(RootRequest::Command(Command::History)),
            ),
            link_row(
                &craft,
                ph::EXTENSIONS,
                "Extensions",
                "Manage extensions installed in this profile.",
                None,
                Mark::Caret,
                move |_| {
                    extensions.request(RootRequest::NavigateChromeUrl(
                        "tangent://extensions".to_string(),
                    ))
                },
            ),
        ],
    );
    let jumps = group(Some("Jump To"), jumps, None).key("settings-general-jumps");

    let bs = &model.browser_settings;
    let default_browser_trailing = if bs.is_default_browser {
        active_pill(cx.theme())
    } else {
        let h = host.clone();
        push_button(&craft, Weight::Raised, 28.0, button_label("Make Default"))
            .key("settings-make-default-browser")
            .label("Set Tangent as Default Browser")
            .focusable()
            .on_press(move |_| send_setting(&h, "set_default_browser", "true"))
    };
    let default_browser_row = setting_row(
        "Default Browser",
        if bs.is_default_browser {
            "Tangent is your default browser on macOS."
        } else {
            "Open links from other apps directly in Tangent."
        },
        default_browser_trailing,
    );
    let import = host.clone();
    let import_row = setting_row(
        "Import from Another Browser",
        if model.private {
            "A private window keeps nothing. Import from a regular window."
        } else {
            "Bring tabs, bookmarks, passwords and sign-ins from Arc, Chrome, Helium and others."
        },
        push_button(&craft, Weight::Raised, 28.0, button_label("Import…"))
            .key(IMPORT_ROW)
            .label("Import from Another Browser")
            .focusable()
            .focus_ring(true)
            .disabled(model.private)
            .opacity(if model.private { 0.45 } else { 1.0 })
            .on_press(move |_| import.request(RootRequest::ImportFromBrowser)),
    );
    let startup_row = choice_row(
        plan.measure,
        "On Startup",
        "Choose what Tangent shows when you launch a fresh session.",
        segmented_pills(
            &craft,
            [("restore", "Restore Session"), ("landing", "Fresh Landing")],
            &bs.startup_mode,
            "settings-startup",
            "startup_mode",
            host,
        ),
    );
    let archive_after = bs.archive_after_hours.to_string();
    let archive_row = choice_row(
        plan.measure,
        "Archive Unused Tabs After",
        "They stay in History, marked as archived. Saved tabs and Favorites stay where they are.",
        segmented_pills(
            &craft,
            [
                ("12", "12 hours"),
                ("24", "24 hours"),
                ("168", "7 days"),
                ("720", "30 days"),
                ("0", "Never"),
            ],
            &archive_after,
            ARCHIVE_ROW,
            "archive_after_hours",
            host,
        )
        .role(Role::RadioGroup)
        .label("Archive unused tabs after"),
    );
    let tabs_group =
        group(Some("Tabs"), rows(&craft, 14.0, [archive_row]), None).key("settings-general-tabs");
    let startup_group = group(
        Some("Startup & System"),
        rows(&craft, 14.0, [default_browser_row, import_row, startup_row]),
        None,
    )
    .key("settings-general-startup");

    let choose_dl = host.clone();
    let dl_path = compact_download_path(&bs.download_dir);
    let download_dir_row = setting_row(
        "Download Location",
        "Where downloaded files are saved for this profile.",
        row()
            .gap(10.0)
            .align(Align::Center)
            .child(
                text(dl_path)
                    .font(Font::Mono)
                    .font_size(11.5)
                    .ink(Ink::Quiet)
                    .max_width(if plan.two_up { 240.0 } else { 150.0 })
                    .truncate(),
            )
            .child(
                push_button(&craft, Weight::Quiet, 28.0, button_label("Change…"))
                    .key("settings-choose-download-dir")
                    .label("Change download folder")
                    .focusable()
                    .on_press(move |_| send_setting(&choose_dl, "choose_download_dir", "")),
            ),
    );
    let prompt_dl_row = bool_setting_row(
        &craft,
        "Ask Where to Save Each File",
        "Show a macOS save sheet before downloading files.",
        bs.prompt_for_download,
        "prompt_for_download",
        host,
    );
    let zoom_active = bs.default_zoom_percent.to_string();
    let zoom_row = choice_row(
        plan.measure,
        "Default Page Zoom",
        "Scale applied to web pages that do not have a custom zoom.",
        segmented_pills(
            &craft,
            [
                ("75", "75%"),
                ("90", "90%"),
                ("100", "100%"),
                ("110", "110%"),
                ("125", "125%"),
                ("150", "150%"),
            ],
            &zoom_active,
            "settings-zoom",
            "default_zoom_percent",
            host,
        ),
    );
    let browsing_group = group(
        Some("Downloads & Page Defaults"),
        rows(&craft, 14.0, [download_dir_row, prompt_dl_row, zoom_row]),
        None,
    )
    .key("settings-general-browsing");

    column()
        .fill_width()
        .gap(GROUP_GAP)
        .child(group(Some("Sidebar"), layouts, None))
        .child(group(Some("URL Bar"), url_bar_modes, None))
        .child(pair(plan, controls, jumps))
        .child(tabs_group)
        .child(startup_group)
        .child(browsing_group)
}

// --- Search ---------------------------------------------------------------

/// Bundled site marks. Listing providers must never contact any of them.
pub(super) fn engine_icon(engine: &crate::state::SearchEngineOption) -> El {
    macro_rules! marks {
        ($($slug:literal),+) => {
            thread_local! {
                static MARKS: [(&'static str, Option<Bitmap>); 10] = [
                    $((concat!("curated:", $slug), Bitmap::from_png(
                        include_bytes!(concat!("../../assets/search/", $slug, ".png"))
                    ).ok())),+
                ];
            }
        };
    }
    marks!(
        "google",
        "duckduckgo",
        "kagi",
        "brave",
        "perplexity",
        "bing",
        "ecosia",
        "startpage",
        "qwant",
        "yahoo"
    );
    let mark = MARKS.with(|marks| {
        marks
            .iter()
            .find(|(id, _)| *id == engine.id)
            .and_then(|(_, bitmap)| bitmap.clone())
    });
    let content = match mark {
        Some(bitmap) => image(&bitmap).size(20., 20.),
        None => text(
            engine
                .name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string(),
        )
        .font_size(14.)
        .weight(600.)
        .ink(Paint::black(0.8)),
    };
    row()
        .size(30., 30.)
        .shrink(0.)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(9.)
        .squircle()
        .fill(Paint::white(0.96))
        .border(1., Paint::black(0.06))
        .child(content)
        .decorative()
}

fn search_body(cx: &mut Cx, _plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    let c = craft;
    let bs = &model.browser_settings;

    let adding = cx.component("settings-search", |cx| cx.state("adding", || false));
    let draft_name = cx.component("settings-search", |cx| cx.state("draft-name", String::new));
    let draft_keyword = cx.component("settings-search", |cx| {
        cx.state("draft-keyword", String::new)
    });
    let draft_url = cx.component("settings-search", |cx| cx.state("draft-url", String::new));
    let is_adding = adding.get(cx);

    let active_engine_name = bs
        .search_engines
        .iter()
        .find(|e| e.is_default || e.id == bs.default_search_engine_id)
        .map(|e| e.name.as_str())
        .unwrap_or("No default engine");

    let summary = column()
        .grow()
        .min_width(0.0)
        .gap(2.0)
        .child(
            text(format!("Default: {active_engine_name}"))
                .font_size(13.5)
                .weight(600.0)
                .ink(Ink::Primary)
                .wrap(),
        )
        .child(
            text(format!(
                "Applies to “{}” profile's address bar, Landing and Command Bar.",
                model.active_profile_name
            ))
            .font_size(12.0)
            .ink(Ink::Faint)
            .truncate(),
        );

    let add_btn = push_button(
        &craft,
        Weight::Raised,
        30.0,
        row()
            .gap(6.0)
            .align(Align::Center)
            .child(mark(Mark::Plus, 12.0, Ink::Primary))
            .child(button_label("Add Search Engine")),
    )
    .key("settings-add-search-engine")
    .label("Add custom search engine")
    .focusable()
    .on_press(move |act| {
        draft_name.set(act, String::new());
        draft_keyword.set(act, String::new());
        draft_url.set(act, String::new());
        adding.set(act, true);
        act.focus_key(NEW_ENGINE_NAME_KEY);
    });

    let header_bar = row()
        .fill_width()
        .wrap()
        .gap(12.0)
        .align(Align::Center)
        .child(summary.basis(TEXT_LEAST))
        .child(add_btn);
    let mut col = column().fill_width().gap(GROUP_GAP).child(header_bar);

    if is_adding {
        let name_val = draft_name.get(cx);
        let kw_val = draft_keyword.get(cx);
        let url_val = draft_url.get(cx);
        let url_valid = !name_val.trim().is_empty()
            && (url_val.contains("%s") || url_val.contains("{searchTerms}"))
            && (url_val.trim().starts_with("https://") || url_val.trim().starts_with("http://"));

        let field_box = |state: State<String>,
                         key: &'static str,
                         placeholder: &'static str,
                         label: &'static str| {
            row()
                .fill_width()
                .height(34.0)
                .padding_xy(11.0, 0.0)
                .radius(9.0)
                .squircle()
                .align(Align::Center)
                .fill(if c.dark {
                    Paint::black(0.24)
                } else {
                    Paint::white(0.65)
                })
                .hairline(if c.dark {
                    Paint::white(0.12)
                } else {
                    Paint::black(0.12)
                })
                .border_place(BorderPlace::Inside)
                .child(
                    field(state)
                        .key(key)
                        .grow()
                        .font_size(13.0)
                        .focus_ring(false)
                        .placeholder(placeholder)
                        .label(label)
                        .on_key(move |act, press| {
                            if press.key == Key::Escape {
                                adding.set(act, false);
                                move_keyboard(act, "settings-add-search-engine");
                                Handled::Yes
                            } else {
                                Handled::No
                            }
                        }),
                )
        };

        let submit_host = host.clone();
        let save_name = name_val.clone();
        let save_kw = kw_val.clone();
        let save_url = url_val.clone();
        let save_btn = when_ready(
            push_button(
                &craft,
                Weight::Raised,
                30.0,
                button_label("Add & Set Default"),
            )
            .key("settings-search-engine-submit")
            .label("Add custom search engine")
            .on_press(move |act| {
                if !url_valid {
                    return;
                }
                let payload = serde_json::json!({
                    "name": save_name.trim(),
                    "keyword": save_kw.trim(),
                    "url": save_url.trim(),
                })
                .to_string();
                send_setting(&submit_host, "add_search_engine", payload);
                adding.set(act, false);
                draft_name.set(act, String::new());
                draft_keyword.set(act, String::new());
                draft_url.set(act, String::new());
                move_keyboard(act, "settings-add-search-engine");
            }),
            url_valid,
        );
        let cancel_btn = push_button(&craft, Weight::Quiet, 30.0, button_label("Cancel"))
            .key("settings-search-engine-cancel")
            .label("Cancel")
            .focusable()
            .on_press(move |act| {
                adding.set(act, false);
                move_keyboard(act, "settings-add-search-engine");
            });

        let creator = glass(
            column()
                .key("settings-search-engine-creator")
                .fill_width()
                .padding_xy(15.0, 14.0)
                .gap(10.0)
                .radius(14.0)
                .squircle()
                .child(
                    text("Custom Search Engine")
                        .font_size(13.0)
                        .weight(600.0)
                        .ink(Ink::Primary),
                )
                .child(
                    row()
                        .fill_width()
                        .gap(10.0)
                        .child(
                            field_box(
                                draft_name,
                                NEW_ENGINE_NAME_KEY,
                                "Name (e.g. Marginalia)",
                                "Search engine name",
                            )
                            .grow(),
                        )
                        .child(
                            field_box(
                                draft_keyword,
                                NEW_ENGINE_KEYWORD_KEY,
                                "Keyword (e.g. m)",
                                "Search engine keyword",
                            )
                            .width(180.0),
                        ),
                )
                .child(field_box(
                    draft_url,
                    NEW_ENGINE_URL_KEY,
                    "https://example.com/search?q=%s",
                    "Search URL with %s",
                ))
                .child(
                    row()
                        .fill_width()
                        .align(Align::Center)
                        .gap(8.0)
                        .child(
                            text("Use %s where the search query goes.")
                                .font_size(11.5)
                                .ink(Ink::Faint)
                                .grow(),
                        )
                        .child(cancel_btn)
                        .child(save_btn),
                ),
            &craft,
        );
        col = col.child(creator);
    }

    let engine_rows: Vec<El> = bs
        .search_engines
        .iter()
        .map(|engine| {
            let chosen = engine.is_default || engine.id == bs.default_search_engine_id;
            let select_host = host.clone();
            let select_id = engine.id.clone();
            let mut trailing = row().gap(8.0).align(Align::Center);
            if chosen {
                trailing = trailing.child(flat_tag_pill("Default", c.dark));
            } else if engine.is_custom {
                let rm_host = host.clone();
                let rm_id = engine.id.clone();
                trailing = trailing.child(
                    push_button(&craft, Weight::Quiet, 26.0, button_label("Remove"))
                        .key(format!("settings-remove-engine-{}", engine.id))
                        .label(format!("Remove {}", engine.name))
                        .focusable()
                        .on_press(move |_| {
                            send_setting(&rm_host, "remove_search_engine", rm_id.clone())
                        }),
                );
            }
            trailing = trailing.child(choice_mark(chosen));

            let mut r = row()
                .key(format!("settings-engine-row-{}", engine.id))
                .fill_width()
                .min_height(52.0)
                .padding_xy(14.0, 10.0)
                .gap(12.0)
                .align(Align::Center)
                .wrap()
                .cursor(Cursor::Pointer)
                .role(Role::Radio)
                .label(format!("Use {} as default search engine", engine.name))
                .selected(chosen)
                .child(engine_icon(engine))
                .child(row_text(&engine.name, &engine.url_hint))
                .child(trailing);
            // A legacy plain template may be missing the provider's
            // suggestion URL. Re-selecting its curated row refreshes it.
            if !chosen || (!bs.search_suggest_available && engine.id.starts_with("curated:")) {
                r = r
                    .hover(move |s| s.fill(c.wash.rest))
                    .pressed(move |s| s.fill(c.wash.hover))
                    .animate_look(motion::SNAPPY)
                    .focusable()
                    .on_press(move |_| {
                        send_setting(&select_host, "default_search_engine", select_id.clone())
                    });
            }
            r
        })
        .collect();

    let suggest_row = if bs.search_suggest_available {
        bool_setting_row(
            &craft,
            "Search Suggestions",
            &format!(
                "Send what you type to your default engine ({active_engine_name}) for live suggestions. Turn off to keep completions on this device."
            ),
            bs.search_suggest_enabled,
            "search_suggest_enabled",
            host,
        )
    } else {
        setting_row(
            "Search Suggestions",
            &format!(
                "{active_engine_name} has no compatible suggestion URL. Completions stay on this device."
            ),
            el(),
        )
    };

    col.child(group(None, rows(&craft, 14.0, [suggest_row]), None))
        .child(group(
            Some("Default Search Engine"),
            rows(&craft, 56.0, engine_rows),
            None,
        ))
}

// --- Spaces ---------------------------------------------------------------

const SPACE_CARD_HEIGHT: f32 = 76.0;
/// The least width a space's name and facts are set in before the mark at the
/// card's end goes under them.
const SPACE_FACTS_LEAST: f32 = 90.0;

/// The mark of the space this window is showing: the theme's accent, said
/// in a word.
fn active_pill(theme: &Theme) -> El {
    row()
        .height(20.0)
        .padding_sides([7.0, 0.0, 9.0, 0.0])
        .gap(5.0)
        .radius(10.0)
        .align(Align::Center)
        .fill(Paint::Raw(
            theme.accent,
            if theme.dark { 0.20 } else { 0.13 },
        ))
        .child(el().size(5.0, 5.0).radius(2.5).fill(Tok::Accent))
        .child(
            text("Active")
                .font_size(11.0)
                .weight(600.0)
                .ink(Ink::Primary),
        )
        .decorative()
}

/// Deterministic soft hue for a profile pill so spaces sharing a profile
/// wear the same flat badge and distinct profiles read apart at a glance.
fn profile_pill_hue(name: &str) -> f32 {
    const HUES: [f32; 6] = [245.0, 160.0, 295.0, 48.0, 200.0, 355.0];
    let hash = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    HUES[(hash as usize) % HUES.len()]
}

fn profile_pill(profile_name: &str, dark: bool) -> El {
    let hue = profile_pill_hue(profile_name);
    let fill = if dark {
        Paint::Raw(Oklch::new(0.74, 0.13, hue), 0.18)
    } else {
        Paint::Raw(Oklch::new(0.55, 0.15, hue), 0.13)
    };
    let ink = if dark {
        Paint::Raw(Oklch::new(0.86, 0.08, hue), 0.92)
    } else {
        Paint::Raw(Oklch::new(0.36, 0.11, hue), 0.92)
    };
    row()
        .height(18.0)
        .padding_sides([6.0, 0.0, 7.0, 0.0])
        .gap(4.0)
        .radius(9.0)
        .align(Align::Center)
        .min_width(0.0)
        .fill(fill)
        .child(ico(ph::PROFILE, 11.0, ink))
        .child(
            text(profile_name.to_string())
                .font_size(11.0)
                .weight(500.0)
                .ink(ink)
                .truncate(),
        )
}

fn space_card(cx: &Cx, craft: &Craft, space: &SettingsSpace, host: &Rc<Host>) -> El {
    let c = *craft;
    let (switch_to, id) = (host.clone(), space.id);
    let profile = profile_pill(&space.profile_name, craft.dark);
    let facts = column()
        .grow()
        .basis(SPACE_FACTS_LEAST)
        .min_width(0.0)
        .gap(6.0)
        .child(
            text(space.name.clone())
                .font_size(14.0)
                .weight(600.0)
                .ink(Ink::Primary)
                .truncate(),
        )
        .child(
            row()
                .fill_width()
                .min_width(0.0)
                .gap(8.0)
                .align(Align::Center)
                .child(profile)
                .child(
                    text(counted(space.tab_count, "tab", "tabs"))
                        .font_size(11.5)
                        .ink(Ink::Faint)
                        .truncate(),
                ),
        );
    let shell = row()
        .key(format!("settings-space-{}", space.id))
        .min_height(SPACE_CARD_HEIGHT)
        .wrap()
        .padding_sides([13.0, 13.0, 14.0, 13.0])
        .gap(13.0)
        .align(Align::Center)
        .radius(14.0)
        .squircle();
    // The space the window is showing has nowhere to switch to.
    let shell = if space.active {
        raised(shell, craft)
            .role(Role::Group)
            .label(format!("{}, active", space.name))
    } else {
        glass(shell, craft)
            .hover(move |s| s.fill(pane_hover(&c)))
            .press_scale(0.99)
            .pressed(move |s| s.fill(pane_press(&c)))
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Switch to {}", space.name))
            // The tab stays where it is, in its own space.
            .focusable()
            .on_press(move |_| switch_to.request(RootRequest::SwitchSpace(id)))
    };
    let trailing = if space.active {
        active_pill(cx.theme())
    } else {
        mark(Mark::Caret, 13.0, Ink::Faint)
    };
    shell
        .animate_look(motion::SNAPPY)
        .child(space_tile(craft, space, 48.0))
        .child(facts)
        .child(trailing)
}

fn spaces_body(cx: &Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    let (create, retheme) = (host.clone(), host.clone());
    let new_space = push_button(
        &craft,
        Weight::Raised,
        30.0,
        row()
            .gap(6.0)
            .align(Align::Center)
            .child(mark(Mark::Plus, 12.0, Ink::Primary))
            .child(button_label("New Space")),
    )
    .key("settings-new-space")
    .label("New Space")
    .focusable()
    .on_press(move |_| create.request(RootRequest::Command(Command::NewSpace)));
    // The active space's own tile on the button: what Customize will change.
    let tile = model
        .spaces
        .iter()
        .find(|space| space.active)
        .map(|space| space_tile(&craft, space, 18.0));
    let customize = push_button(
        &craft,
        Weight::Quiet,
        30.0,
        row()
            .gap(7.0)
            .align(Align::Center)
            .children(tile)
            .child(button_label("Customize Theme…")),
    )
    .key("settings-open-theme")
    .label("Customize Space Theme")
    .focusable()
    .on_press(move |_| retheme.request(RootRequest::OpenThemePicker));
    let summary = column()
        .grow()
        .min_width(0.0)
        .gap(2.0)
        .child(
            text(counted(model.spaces.len(), "Space", "Spaces"))
                .font_size(13.5)
                .weight(600.0)
                .ink(Ink::Primary),
        )
        .child(
            text(format!(
                "This window is showing “{}”.",
                model.active_space_name
            ))
            .font_size(12.0)
            .ink(Ink::Faint)
            .truncate(),
        );
    // An Incognito window has its one space, whose look is fixed.
    let buttons = row().wrap().gap(8.0).align(Align::Center);
    let buttons = if model.private {
        buttons
    } else {
        buttons.child(customize).child(new_space)
    };
    // Beside the count while there is room; under it on a narrow page.
    let actions = if plan.measure >= 500.0 {
        row()
            .key("settings-spaces-actions")
            .fill_width()
            .gap(12.0)
            .align(Align::Center)
            .child(summary)
            .child(buttons)
    } else {
        column()
            .key("settings-spaces-actions")
            .fill_width()
            .gap(12.0)
            .child(row().fill_width().child(summary))
            .child(buttons)
    };

    let cards = grid(
        plan,
        if plan.two_up { 2 } else { 1 },
        model
            .spaces
            .iter()
            .map(|space| space_card(cx, &craft, space, host)),
    );
    column()
        .fill_width()
        .gap(18.0)
        .child(actions)
        .child(group(
            None,
            cards,
            Some(if model.private {
                "An Incognito window stays in this space. Its tabs are gone when you close the window."
            } else {
                "Choosing a space switches this window to it. Each space keeps its own tabs and theme, in the profile it names."
            }),
        ))
}

// --- Profiles -------------------------------------------------------------

fn profile_badge_avatar(profile_name: &str, dark: bool) -> El {
    let hue = profile_pill_hue(profile_name);
    let fill = if dark {
        Paint::Raw(Oklch::new(0.74, 0.13, hue), 0.22)
    } else {
        Paint::Raw(Oklch::new(0.55, 0.15, hue), 0.16)
    };
    let ink = if dark {
        Paint::Raw(Oklch::new(0.88, 0.08, hue), 0.95)
    } else {
        Paint::Raw(Oklch::new(0.36, 0.11, hue), 0.95)
    };
    row()
        .size(38.0, 38.0)
        .radius(19.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(fill)
        .child(ico(ph::PROFILE, 18.0, ink))
        .decorative()
}

fn flat_tag_pill(label: &str, dark: bool) -> El {
    row()
        .height(20.0)
        .padding_xy(8.0, 0.0)
        .radius(10.0)
        .align(Align::Center)
        .fill(if dark {
            Paint::white(0.08)
        } else {
            Paint::black(0.06)
        })
        .child(
            text(label.to_string())
                .font_size(11.0)
                .weight(550.0)
                .ink(Ink::Quiet),
        )
        .decorative()
}

fn autofill_link(craft: &Craft, section: ModelHandle<SettingsSection>) -> El {
    surface_card(
        craft,
        ph::PASSWORDS,
        "Passwords & Autofill",
        "Saved passwords, addresses and payment methods.",
        move |act| section.set(act, SettingsSection::Autofill),
    )
}

fn autofill_switches(craft: &Craft, bs: &BrowserSettingsSnapshot, host: &Rc<Host>) -> El {
    rows(
        craft,
        14.0,
        [
            bool_setting_row(
                craft,
                "Offer to Save Passwords",
                "Prompt to save logins and fill saved credentials for this profile.",
                bs.offer_save_passwords,
                "offer_save_passwords",
                host,
            ),
            bool_setting_row(
                craft,
                "Autofill Addresses & Contact Info",
                "Fill saved addresses, phone numbers and emails into web forms.",
                bs.autofill_addresses,
                "autofill_addresses",
                host,
            ),
            bool_setting_row(
                craft,
                "Autofill Payment Methods",
                "Fill saved cards and payment details into checkout forms.",
                bs.autofill_payments,
                "autofill_payments",
                host,
            ),
        ],
    )
}

// Settings and the palette open the same profile-bound tab. Neither
// receives the private data the user views there.
fn autofill_body(cx: &Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    use crate::commands::SavedData;
    let craft = page_craft(cx.theme());
    let manage = |title, detail, kind| {
        let host = host.clone();
        let leading = icon(&glyph(super::secant_saved_data::section_icon(kind)))
            .size(16., 16.)
            .ink(Ink::Quiet)
            .decorative();
        link_row_with_icon(&craft, leading, title, detail, None, Mark::Out, move |_| {
            host.request(RootRequest::Command(Command::SavedData(kind)));
        })
    };
    let items = rows(
        &craft,
        ICON_ROW_TEXT,
        [
            manage(
                "Saved Passwords",
                "Find logins and verify your identity to view a password.",
                SavedData::Passwords,
            ),
            manage(
                "Saved Addresses",
                "Review mailing addresses, email addresses and phone numbers.",
                SavedData::Addresses,
            ),
            manage(
                "Payment Methods",
                "Review saved cards and bank accounts by their last digits.",
                SavedData::Payments,
            ),
        ],
    );
    let profile = model
        .profiles
        .iter()
        .find(|p| p.active)
        .map(|p| p.name.as_str())
        .unwrap_or("this profile");
    pair(
        plan,
        group(
            Some(&format!("Saved in {profile}")),
            items,
            Some("Use Touch ID or your Mac login password to unlock saved logins."),
        ),
        group(
            Some("When Filling Forms"),
            autofill_switches(&craft, &model.browser_settings, host),
            Some("Turning off autofill keeps the information already saved in this profile."),
        ),
    )
}

fn profiles_body(
    cx: &mut Cx,
    plan: &Plan,
    model: &SettingsModel,
    host: &Rc<Host>,
    section: ModelHandle<SettingsSection>,
) -> El {
    let craft = page_craft(cx.theme());
    let c = craft;

    let creating = cx.component("settings-profiles", |cx| cx.state("creating", || false));
    let new_name = cx.component("settings-profiles", |cx| cx.state("new-name", String::new));
    let renaming_key = cx.component("settings-profiles", |cx| {
        cx.state("renaming-key", || Option::<String>::None)
    });
    let rename_draft = cx.component("settings-profiles", |cx| {
        cx.state("rename-draft", String::new)
    });

    let is_creating = creating.get(cx);
    let active_rename = renaming_key.get(cx);

    let new_profile_btn = push_button(
        &craft,
        Weight::Raised,
        30.0,
        row()
            .gap(6.0)
            .align(Align::Center)
            .child(mark(Mark::Plus, 12.0, Ink::Primary))
            .child(button_label("New Profile")),
    )
    .key("settings-new-profile")
    .label("New Profile")
    .focusable()
    .on_press(move |act| {
        renaming_key.set(act, None);
        new_name.set(act, String::new());
        creating.set(act, true);
        act.focus_key(NEW_PROFILE_FIELD_KEY);
    });

    let summary = column()
        .grow()
        .min_width(0.0)
        .gap(2.0)
        .child(
            text(counted(model.profiles.len(), "Profile", "Profiles"))
                .font_size(13.5)
                .weight(600.0)
                .ink(Ink::Primary),
        )
        .child(
            text(format!(
                "{} uses “{}”.",
                if model.private {
                    "This Incognito window"
                } else {
                    "This space"
                },
                model.active_profile_name
            ))
            .font_size(12.0)
            .ink(Ink::Faint)
            .truncate(),
        );

    let actions = row()
        .key("settings-profiles-actions")
        .fill_width()
        .gap(12.0)
        .align(Align::Center)
        .child(summary)
        .child(new_profile_btn);

    let mut stack_col = column().fill_width().gap(18.0).child(actions);

    if is_creating {
        let submit_host = host.clone();
        let submit_enter = host.clone();
        let input_shell = row()
            .grow()
            .min_width(0.0)
            .height(34.0)
            .padding_xy(11.0, 0.0)
            .radius(9.0)
            .squircle()
            .align(Align::Center)
            .fill(if c.dark {
                Paint::black(0.24)
            } else {
                Paint::white(0.65)
            })
            .hairline(if c.dark {
                Paint::white(0.12)
            } else {
                Paint::black(0.12)
            })
            .border_place(BorderPlace::Inside)
            .child(
                field(new_name)
                    .key(NEW_PROFILE_FIELD_KEY)
                    .grow()
                    .font_size(13.0)
                    .focus_ring(false)
                    .placeholder("Profile name (e.g. Work, Personal, Studio)…")
                    .label("New profile name")
                    .on_submit(move |act| {
                        let trimmed = new_name.get(act).trim().to_string();
                        if !trimmed.is_empty() {
                            submit_enter.request(RootRequest::ProfileAction(
                                ProfileActionRequest::Create { name: trimmed },
                            ));
                            creating.set(act, false);
                            new_name.set(act, String::new());
                            move_keyboard(act, "settings-new-profile");
                        }
                    })
                    .on_key(move |act, press| {
                        if press.key == Key::Escape {
                            creating.set(act, false);
                            new_name.set(act, String::new());
                            move_keyboard(act, "settings-new-profile");
                            Handled::Yes
                        } else {
                            Handled::No
                        }
                    }),
            );
        let current_new = new_name.get(cx);
        let can_create = !current_new.trim().is_empty();
        let create_btn = when_ready(
            push_button(&craft, Weight::Raised, 30.0, button_label("Create"))
                .key("settings-profile-create-submit")
                .label("Create Profile")
                .on_press(move |act| {
                    let trimmed = current_new.trim().to_string();
                    if !trimmed.is_empty() {
                        submit_host.request(RootRequest::ProfileAction(
                            ProfileActionRequest::Create { name: trimmed },
                        ));
                        creating.set(act, false);
                        new_name.set(act, String::new());
                        move_keyboard(act, "settings-new-profile");
                    }
                }),
            can_create,
        );
        let cancel_btn = push_button(&craft, Weight::Quiet, 30.0, button_label("Cancel"))
            .key("settings-profile-create-cancel")
            .label("Cancel")
            .focusable()
            .on_press(move |act| {
                creating.set(act, false);
                new_name.set(act, String::new());
                move_keyboard(act, "settings-new-profile");
            });
        let creator_card = glass(
            row()
                .key("settings-profile-creator")
                .fill_width()
                .padding_xy(14.0, 12.0)
                .gap(10.0)
                .radius(14.0)
                .squircle()
                .align(Align::Center)
                .child(input_shell)
                .child(create_btn)
                .child(cancel_btn),
            &craft,
        );
        stack_col = stack_col.child(creator_card);
    }

    let profile_cards: Vec<El> = model
        .profiles
        .iter()
        .map(|profile| {
            let bound_spaces: Vec<&SettingsSpace> = profile
                .space_ids
                .iter()
                .filter_map(|sid| model.spaces.iter().find(|s| &s.id == sid))
                .collect();
            let is_renaming = active_rename.as_deref() == Some(profile.key.as_str());
            let can_delete = profile.space_ids.is_empty() && model.profiles.len() > 1;

            let header_row = if is_renaming {
                let save_host = host.clone();
                let enter_host = host.clone();
                let key_save = profile.key.clone();
                let key_enter = profile.key.clone();
                let opener = format!("settings-profile-rename-{}", profile.key);
                let [opener_enter, opener_escape, opener_save, opener_cancel] =
                    std::array::from_fn(|_| opener.clone());
                let draft_val = rename_draft.get(cx);
                let can_save = !draft_val.trim().is_empty();
                let input_shell = row()
                    .grow()
                    .min_width(0.0)
                    .height(32.0)
                    .padding_xy(10.0, 0.0)
                    .radius(8.0)
                    .squircle()
                    .align(Align::Center)
                    .fill(if c.dark {
                        Paint::black(0.24)
                    } else {
                        Paint::white(0.65)
                    })
                    .hairline(if c.dark {
                        Paint::white(0.12)
                    } else {
                        Paint::black(0.12)
                    })
                    .border_place(BorderPlace::Inside)
                    .child(
                        field(rename_draft)
                            .key(RENAME_PROFILE_FIELD_KEY)
                            .grow()
                            .font_size(13.0)
                            .focus_ring(false)
                            .placeholder("Profile name")
                            .label(format!("Rename {}", profile.name))
                            .on_submit(move |act| {
                                let trimmed = rename_draft.get(act).trim().to_string();
                                if !trimmed.is_empty() {
                                    enter_host.request(RootRequest::ProfileAction(
                                        ProfileActionRequest::Rename {
                                            profile_key: key_enter.clone(),
                                            name: trimmed,
                                        },
                                    ));
                                    renaming_key.set(act, None);
                                    move_keyboard(act, &opener_enter);
                                }
                            })
                            .on_key(move |act, press| {
                                if press.key == Key::Escape {
                                    renaming_key.set(act, None);
                                    move_keyboard(act, &opener_escape);
                                    Handled::Yes
                                } else {
                                    Handled::No
                                }
                            }),
                    );
                let save_btn = when_ready(
                    push_button(&craft, Weight::Raised, 28.0, button_label("Save"))
                        .key(format!("settings-profile-save-{}", profile.key))
                        .label("Save name")
                        .on_press(move |act| {
                            let trimmed = draft_val.trim().to_string();
                            if !trimmed.is_empty() {
                                save_host.request(RootRequest::ProfileAction(
                                    ProfileActionRequest::Rename {
                                        profile_key: key_save.clone(),
                                        name: trimmed,
                                    },
                                ));
                                renaming_key.set(act, None);
                                move_keyboard(act, &opener_save);
                            }
                        }),
                    can_save,
                );
                let cancel_btn = push_button(&craft, Weight::Quiet, 28.0, button_label("Cancel"))
                    .key(format!("settings-profile-cancel-{}", profile.key))
                    .label("Cancel rename")
                    .focusable()
                    .on_press(move |act| {
                        renaming_key.set(act, None);
                        move_keyboard(act, &opener_cancel);
                    });
                row()
                    .fill_width()
                    .gap(10.0)
                    .align(Align::Center)
                    .child(profile_badge_avatar(&profile.name, c.dark))
                    .child(input_shell)
                    .child(save_btn)
                    .child(cancel_btn)
            } else {
                let mut badges = row().gap(6.0).align(Align::Center);
                if profile.active {
                    badges = badges.child(active_pill(cx.theme()));
                }
                if profile.is_default {
                    badges = badges.child(flat_tag_pill("Default", c.dark));
                }
                let space_note = if profile.space_ids.is_empty() {
                    "No spaces assigned".to_string()
                } else {
                    counted(profile.space_ids.len(), "space", "spaces")
                };
                let info = column()
                    .grow()
                    .basis(TEXT_LEAST)
                    .min_width(0.0)
                    .gap(4.0)
                    .child(
                        row()
                            .gap(8.0)
                            .align(Align::Center)
                            .child(
                                text(profile.name.clone())
                                    .font_size(14.0)
                                    .weight(600.0)
                                    .ink(Ink::Primary)
                                    .truncate(),
                            )
                            .child(badges),
                    )
                    .child(text(space_note).font_size(12.0).ink(Ink::Faint).wrap());

                let rename_key = profile.key.clone();
                let rename_seed = profile.name.clone();
                let rename_btn = push_button(&craft, Weight::Quiet, 28.0, button_label("Rename"))
                    .key(format!("settings-profile-rename-{}", profile.key))
                    .label(format!("Rename {}", profile.name))
                    .focusable()
                    .on_press(move |act| {
                        creating.set(act, false);
                        rename_draft.set(act, rename_seed.clone());
                        renaming_key.set(act, Some(rename_key.clone()));
                        act.focus_key(RENAME_PROFILE_FIELD_KEY);
                    });

                let mut controls = row().gap(6.0).align(Align::Center).child(rename_btn);
                if can_delete {
                    let del_host = host.clone();
                    let del_key = profile.key.clone();
                    controls = controls.child(
                        push_button(&craft, Weight::Quiet, 28.0, button_label("Delete"))
                            .key(format!("settings-profile-delete-{}", profile.key))
                            .label(format!("Delete {}", profile.name))
                            .focusable()
                            .on_press(move |_| {
                                del_host.request(RootRequest::ProfileAction(
                                    ProfileActionRequest::Delete {
                                        profile_key: del_key.clone(),
                                    },
                                ));
                            }),
                    );
                }

                row()
                    .fill_width()
                    .wrap()
                    .gap(12.0)
                    .align(Align::Center)
                    .child(profile_badge_avatar(&profile.name, c.dark))
                    .child(info)
                    .child(controls)
            };

            let mut card = column()
                .key(format!("settings-profile-card-{}", profile.key))
                .fill_width()
                .padding_xy(15.0, 14.0)
                .gap(11.0)
                .radius(14.0)
                .squircle()
                .child(header_row);

            if !bound_spaces.is_empty() {
                let space_chips =
                    row()
                        .fill_width()
                        .wrap()
                        .gap(6.0)
                        .children(bound_spaces.into_iter().map(|sp| {
                            let switch_host = host.clone();
                            let sid = sp.id;
                            let chip = row()
                                .key(format!("settings-profile-space-{}", sp.id))
                                .height(26.0)
                                .padding_sides([5.0, 0.0, 9.0, 0.0])
                                .gap(6.0)
                                .radius(8.0)
                                .squircle()
                                .align(Align::Center)
                                .fill(if c.dark {
                                    Paint::white(0.06)
                                } else {
                                    Paint::black(0.05)
                                });
                            let chip = if sp.active {
                                chip
                            } else {
                                chip.hover(move |s| {
                                    s.fill(if c.dark {
                                        Paint::white(0.11)
                                    } else {
                                        Paint::black(0.09)
                                    })
                                })
                                .press_scale(0.97)
                                .pressed(move |s| {
                                    s.fill(if c.dark {
                                        Paint::white(0.15)
                                    } else {
                                        Paint::black(0.13)
                                    })
                                })
                                .animate_look(motion::SNAPPY)
                                .cursor(Cursor::Pointer)
                                .role(Role::Button)
                                .label(format!("Switch to {}", sp.name))
                                .focusable()
                                .on_press(move |_| {
                                    switch_host.request(RootRequest::SwitchSpace(sid))
                                })
                            };
                            chip.child(space_tile(&craft, sp, 16.0)).child(
                                text(sp.name.clone())
                                    .font_size(12.0)
                                    .weight(500.0)
                                    .ink(Ink::Primary),
                            )
                        }));
                card = card
                    .child(
                        el().fill_width()
                            .height(1.0)
                            .hairline_sides([true, false, false, false], c.rule())
                            .decorative(),
                    )
                    .child(space_chips);
            }

            if profile.active {
                raised(card, &craft)
            } else {
                glass(card, &craft)
            }
        })
        .collect();

    stack_col = stack_col.child(group(
        None,
        column().fill_width().gap(10.0).keeps_focus_inside().children(profile_cards),
        Some("Each profile keeps separate cookies, logins, bookmarks, history and extensions. You can delete a profile with no assigned spaces if you have another profile."),
    ));

    // An Incognito window's own space goes with its profile for good.
    if !model.private && !model.spaces.is_empty() && model.profiles.len() > 1 {
        let assignment_rows: Vec<El> =
            model
                .spaces
                .iter()
                .map(|sp| {
                    let pills = row().wrap().gap(5.0).align(Align::Center).children(
                        model.profiles.iter().map(|prof| {
                            let chosen = sp.profile_key == prof.key;
                            let rebind_host = host.clone();
                            let sid = sp.id;
                            let pkey = prof.key.clone();
                            let hue = profile_pill_hue(&prof.name);
                            let active_fill = if c.dark {
                                Paint::Raw(Oklch::new(0.74, 0.13, hue), 0.24)
                            } else {
                                Paint::Raw(Oklch::new(0.55, 0.15, hue), 0.18)
                            };
                            let active_ink = if c.dark {
                                Paint::Raw(Oklch::new(0.90, 0.08, hue), 0.96)
                            } else {
                                Paint::Raw(Oklch::new(0.32, 0.12, hue), 0.96)
                            };
                            let mut pill = row()
                                .key(format!("settings-assign-{}-{}", sp.id, prof.key))
                                .height(24.0)
                                .padding_xy(9.0, 0.0)
                                .radius(12.0)
                                .align(Align::Center)
                                .fill(if chosen {
                                    active_fill
                                } else if c.dark {
                                    Paint::white(0.05)
                                } else {
                                    Paint::black(0.04)
                                })
                                .cursor(Cursor::Pointer)
                                .role(Role::Button)
                                .label(format!("Assign {} to {}", sp.name, prof.name))
                                .selected(chosen)
                                .child(text(prof.name.clone()).font_size(11.5).weight(550.0).ink(
                                    if chosen {
                                        active_ink
                                    } else {
                                        Paint::Ink(Ink::Quiet)
                                    },
                                ));
                            if !chosen {
                                pill = pill
                                    .hover(move |s| {
                                        s.fill(if c.dark {
                                            Paint::white(0.10)
                                        } else {
                                            Paint::black(0.08)
                                        })
                                    })
                                    .press_scale(0.96)
                                    .pressed(move |s| {
                                        s.fill(if c.dark {
                                            Paint::white(0.15)
                                        } else {
                                            Paint::black(0.12)
                                        })
                                    })
                                    .animate_look(motion::SNAPPY)
                                    .focusable()
                                    .on_press(move |_| {
                                        rebind_host.request(RootRequest::ProfileAction(
                                            ProfileActionRequest::SetSpaceProfile {
                                                space_id: sid,
                                                profile_key: pkey.clone(),
                                            },
                                        ));
                                    });
                            }
                            pill
                        }),
                    );
                    let space_label = row()
                        .gap(10.0)
                        .align(Align::Center)
                        .min_width(140.0)
                        .child(space_tile(&craft, sp, 26.0))
                        .child(
                            text(sp.name.clone())
                                .font_size(13.0)
                                .weight(550.0)
                                .ink(Ink::Primary)
                                .truncate(),
                        );
                    if plan.measure >= 560.0 {
                        row()
                            .fill_width()
                            .padding_xy(16.0, 11.0)
                            .gap(12.0)
                            .align(Align::Center)
                            .child(space_label.grow())
                            .child(pills)
                    } else {
                        column()
                            .fill_width()
                            .padding_xy(16.0, 11.0)
                            .gap(8.0)
                            .child(space_label)
                            .child(pills)
                    }
                })
                .collect();
        stack_col = stack_col.child(group(
            Some("Space Assignments"),
            rows(&craft, 16.0, assignment_rows),
            Some("Choose which profile backs each space. Changing a space’s profile moves it into that profile’s cookies and extensions."),
        ));
    }

    let page = |icon: &str, title: &str, detail: &str, url: &'static str| {
        let open = host.clone();
        surface_card(&craft, icon, title, detail, move |_| {
            open.request(RootRequest::NavigateChromeUrl(url.to_string()))
        })
    };
    let across = if plan.two_up { 2 } else { 1 };
    stack_col.child(group(
        Some("Active Profile Data"),
        grid(
            plan,
            across,
            [
                autofill_link(&craft, section),
                page(
                    ph::EXTENSIONS,
                    "Extensions",
                    "Manage extensions installed in this profile.",
                    "chrome://extensions",
                ),
                page(
                    ph::CLEAR,
                    "Clear Browsing Data",
                    "Delete cookies, cache and history for this profile.",
                    "chrome://settings/clearBrowserData",
                ),
            ],
        ),
        Some("These pages open for the profile backing your current space."),
    ))
}

// --- Shortcuts ------------------------------------------------------------

/// A key chord as keycaps, one string a cap.
struct Chord {
    caps: Vec<String>,
}

impl Chord {
    /// The glyphs of the key Tangent's command table binds to `command`,
    /// if it binds one: the table is the one authority for its own keys.
    fn glyphs(command: Command) -> Option<String> {
        crate::commands::row(command).key.map(|key| key.glyphs())
    }

    /// One cap a glyph. Tab's arrow is in no face the page is set in, so
    /// its cap is lettered the way the key itself is.
    fn of(glyphs: &str) -> Chord {
        let cap = |glyph: char| {
            if glyph == '⇥' {
                "tab".to_string()
            } else {
                glyph.to_string()
            }
        };
        Chord {
            caps: glyphs.chars().map(cap).collect(),
        }
    }

    fn bound(command: Command) -> Option<Chord> {
        Self::glyphs(command).map(|glyphs| Chord::of(&glyphs))
    }

    /// The nine keys of an ordinal command whose first is `first` (say
    /// `⌃1`): its modifiers, then one cap for the run of digits.
    fn digits(first: &str) -> Chord {
        let mut caps: Vec<String> = first
            .chars()
            .filter(|c| !c.is_ascii_digit())
            .map(String::from)
            .collect();
        caps.push("1 – 9".to_string());
        Chord { caps }
    }
}

/// A shortcut row's label and chord.
type Shortcut = (String, Chord);

/// A command the table binds, under the table's own title for it. A
/// command it no longer binds yields no row, so the page cannot go stale.
fn bound(command: Command) -> Option<Shortcut> {
    Some((
        crate::commands::row(command).label_str().to_string(),
        Chord::bound(command)?,
    ))
}

/// A key Chromium's own menu owns and Tangent leaves in place.
fn chromium(label: &str, glyphs: &str) -> Option<Shortcut> {
    Some((label.to_string(), Chord::of(glyphs)))
}

fn shortcut_group(
    craft: &Craft,
    title: &str,
    shortcuts: impl IntoIterator<Item = Option<Shortcut>>,
) -> El {
    let list = shortcuts.into_iter().flatten().map(|(label, chord)| {
        row()
            .fill_width()
            .min_height(38.0)
            .padding_xy(14.0, 4.0)
            .gap(12.0)
            .align(Align::Center)
            .role(Role::Group)
            .label(format!("{label}, {}", chord.caps.concat()))
            .child(
                text(label)
                    .font_size(13.0)
                    .ink(Ink::Primary)
                    .wrap()
                    .grow()
                    .basis(0.0)
                    .min_width(0.0),
            )
            .child(keycaps(craft, &chord.caps))
    });
    group(Some(title), rows(craft, 14.0, list), None).key(format!(
        "settings-keys-{}",
        title.to_lowercase().replace([' ', '&'], "")
    ))
}

fn shortcuts_body(cx: &Cx, plan: &Plan) -> El {
    let craft = page_craft(cx.theme());
    let space_keys = Chord::glyphs(Command::SelectSpace(Ordinal::Nth(0)))
        .map(|first| ("Switch to Space 1 – 9".to_string(), Chord::digits(&first)));
    let navigation = shortcut_group(
        &craft,
        "Navigation",
        [
            chromium("New Tab", "⌘T"),
            chromium("Open Location", "⌘L"),
            bound(Command::CopyCurrentUrl),
            chromium("Reload Page", "⌘R"),
            chromium("Find in Page", "⌘F"),
            bound(Command::History),
        ],
    );
    let tabs = shortcut_group(
        &craft,
        "Tabs & Splits",
        [
            chromium("Close Tab", "⌘W"),
            chromium("Reopen Closed Tab", "⇧⌘T"),
            bound(Command::NextTab),
            bound(Command::PreviousTab),
            Some(("Select Tab 1 – 9".to_string(), Chord::digits("⌘1"))),
            bound(Command::AddSplitView),
            bound(Command::SeparateSplit),
            bound(Command::SwapSplitSides),
            bound(Command::FocusOtherPane),
        ],
    );
    let spaces = shortcut_group(&craft, "Spaces", [space_keys]);
    let chrome = shortcut_group(
        &craft,
        "Chrome",
        [
            bound(Command::ToggleSidebar),
            bound(Command::ToggleUrlBarPlacement),
            bound(Command::Downloads),
            chromium("Settings", "⌘,"),
            chromium("Developer Tools", "⌥⌘I"),
        ],
    );
    // Two columns of near equal length (nine rows and ten), so every key is
    // on one screen; down one column in reading order on a narrow page.
    let stacked = |first: El, second: El| {
        column()
            .fill_width()
            .gap(GROUP_GAP - 4.0)
            .child(first)
            .child(second)
    };
    if plan.two_up {
        pair(plan, stacked(navigation, chrome), stacked(tabs, spaces))
    } else {
        column()
            .fill_width()
            .gap(GROUP_GAP - 4.0)
            .child(navigation)
            .child(tabs)
            .child(spaces)
            .child(chrome)
    }
}

// --- WebKit & Engines -----------------------------------------------------

/// One thing an engine is for, as a quiet chip.
fn trait_chip(craft: &Craft, name: &str) -> El {
    row()
        .height(21.0)
        .padding_xy(8.0, 0.0)
        .radius(10.5)
        .align(Align::Center)
        .fill(craft.wash.rest)
        .hairline(craft.wash.rim)
        .border_place(BorderPlace::Inside)
        .child(text(name).font_size(11.0).weight(500.0).ink(Ink::Quiet))
        .decorative()
}

/// A fact about the tab: its name, and what holds of it.
fn fact_row(label: &str, value: El) -> El {
    row()
        .fill_width()
        .min_height(40.0)
        .padding_xy(14.0, 9.0)
        .gap(12.0)
        .align(Align::Center)
        .wrap()
        .child(
            text(label)
                .font_size(12.5)
                .ink(Ink::Faint)
                .grow()
                .shrink(0.0),
        )
        .child(value)
}

fn fact_value(value: impl Into<String>) -> El {
    text(value)
        .font_size(12.5)
        .weight(500.0)
        .ink(Ink::Quiet)
        .truncate()
}

fn engines_body(cx: &mut Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    let bs = &model.browser_settings;
    let dark = craft.dark;

    let engine_card = |key_id: &'static str,
                       name: &str,
                       standing: &str,
                       icon: &str,
                       about: &str,
                       traits: [&str; 3],
                       badge: El,
                       footer_line: String,
                       active_dot: bool| {
        let head = row()
            .fill_width()
            .gap(12.0)
            .align(Align::Center)
            .child(icon_well(&craft, icon, 40.0))
            .child(
                column()
                    .grow()
                    .min_width(0.0)
                    .gap(2.0)
                    .child(
                        text(name)
                            .font_size(15.0)
                            .weight(600.0)
                            .ink(Ink::Primary)
                            .truncate(),
                    )
                    .child(text(standing).font_size(12.0).ink(Ink::Faint).truncate()),
            )
            .child(badge);
        let footer = row()
            .fill_width()
            .min_height(24.0)
            .gap(7.0)
            .align(Align::Center)
            .child(live_dot(&craft, active_dot))
            .child(
                text(footer_line)
                    .font_size(12.0)
                    .weight(500.0)
                    .ink(Ink::Quiet)
                    .truncate(),
            );
        let body = column()
            .fill_width()
            .grow()
            .shrink(0.0)
            .padding_sides([15.0, 14.0, 15.0, 13.0])
            .gap(12.0)
            .child(head)
            .child(
                text(about)
                    .font_size(12.5)
                    .line_height(1.42)
                    .ink(Ink::Quiet)
                    .wrap(),
            )
            .child(
                row()
                    .fill_width()
                    .gap(6.0)
                    .wrap()
                    .children(traits.into_iter().map(|t| trait_chip(&craft, t))),
            )
            .child(el().grow().decorative())
            .child(
                el().fill_width()
                    .height(1.0)
                    .hairline_sides([true, false, false, false], craft.rule())
                    .decorative(),
            )
            .child(footer);
        card(&craft)
            .key(key_id)
            .grow()
            .shrink(1.0)
            .min_width(0.0)
            .child(body)
    };

    let chromium_card = engine_card(
        "settings-engine-chromium",
        &format!("Chromium {CHROMIUM_MAJOR}"),
        "Default for every tab",
        ph::CHROMIUM,
        "Draws every tab unless a site is set to WebKit: extensions, DevTools, and full web platform compatibility.",
        ["Extensions", "DevTools", "Web platform"],
        active_pill(cx.theme()),
        "Default engine".to_string(),
        true,
    );
    let wk_count = bs.webkit_origins.len();
    let webkit_footer = if wk_count == 0 {
        "Switch any tab via Site Menu or ⌘K".to_string()
    } else {
        format!("Automatic for {}", counted(wk_count, "site", "sites"))
    };
    let webkit_card = engine_card(
        "settings-engine-webkit",
        "Apple WebKit",
        "FairPlay DRM on demand",
        ph::WEBKIT,
        "Hardware-protected playback for Netflix, Apple TV+, Spotify, and other DRM streams at full resolution, with two-way session handoff.",
        ["FairPlay", "Hardware decoding", "Full resolution"],
        flat_tag_pill("On demand", dark),
        webkit_footer,
        wk_count > 0,
    );
    let cards = if plan.measure >= 520.0 {
        row().fill_width().gap(GRID_GAP)
    } else {
        column().fill_width().gap(GRID_GAP)
    }
    .child(chromium_card)
    .child(webkit_card);

    // --- Always Open in WebKit (profile pref: tangent.webkit_origins) ---
    let origin_draft = cx.state("settings-webkit-origin-draft", String::new);
    let draft_text = origin_draft.get(cx);
    let can_add = !draft_text.trim().is_empty();

    let mut origin_rows: Vec<El> = bs
        .webkit_origins
        .iter()
        .map(|origin| {
            let host_display = host_of(origin).to_string();
            let rm_host = host.clone();
            let rm_origin = origin.clone();
            row()
                .key(format!("settings-webkit-origin-{host_display}"))
                .fill_width()
                .min_height(52.0)
                .padding_xy(14.0, 9.0)
                .gap(12.0)
                .align(Align::Center)
                .child(icon_well(&craft, ph::WEBKIT, 30.0))
                .child(
                    column()
                        .grow()
                        .min_width(0.0)
                        .gap(2.0)
                        .child(
                            text(host_display.clone())
                                .font_size(13.5)
                                .weight(550.0)
                                .ink(Ink::Primary)
                                .truncate(),
                        )
                        .child(
                            text(origin.clone())
                                .font(Font::Mono)
                                .font_size(11.5)
                                .ink(Ink::Faint)
                                .truncate(),
                        ),
                )
                .child(
                    push_button(&craft, Weight::Quiet, 26.0, button_label("Remove"))
                        .key(format!("settings-webkit-remove-{host_display}"))
                        .label(format!("Remove {host_display} from WebKit"))
                        .focusable()
                        .on_press(move |_| {
                            send_setting(&rm_host, "remove_webkit_origin", &rm_origin)
                        }),
                )
        })
        .collect();

    if origin_rows.is_empty() {
        origin_rows.push(
            row()
                .fill_width()
                .min_height(50.0)
                .padding_xy(14.0, 11.0)
                .gap(10.0)
                .align(Align::Center)
                .child(ico(ph::GLOBE, 16.0, Ink::Faint))
                .child(
                    text("No sites configured yet — add a domain below, or toggle “Always use WebKit” from any page’s Site Menu.")
                        .font_size(12.5)
                        .ink(Ink::Quiet)
                        .wrap()
                        .grow(),
                ),
        );
    }

    // Inline add-site input row
    let add_submit_host = host.clone();
    let add_btn_host = host.clone();
    let draft_for_btn = draft_text.clone();
    let input_box = row()
        .grow()
        .min_width(0.0)
        .height(32.0)
        .padding_xy(10.0, 0.0)
        .radius(8.0)
        .squircle()
        .align(Align::Center)
        .fill(if dark {
            Paint::black(0.24)
        } else {
            Paint::white(0.65)
        })
        .hairline(if dark {
            Paint::white(0.12)
        } else {
            Paint::black(0.12)
        })
        .border_place(BorderPlace::Inside)
        .child(
            field(origin_draft)
                .key(WEBKIT_ORIGIN_FIELD_KEY)
                .grow()
                .font_size(13.0)
                .focus_ring(false)
                .placeholder("netflix.com or https://tv.apple.com")
                .label("Site domain to always open in WebKit")
                .on_submit(move |act| {
                    let val = origin_draft.get(act).trim().to_string();
                    if !val.is_empty() {
                        send_setting(&add_submit_host, "add_webkit_origin", &val);
                        origin_draft.set(act, String::new());
                    }
                }),
        );
    let add_btn = when_ready(
        push_button(&craft, Weight::Raised, 32.0, button_label("Add Site"))
            .key("settings-webkit-add-site")
            .label("Add site to Always Open in WebKit")
            .on_press(move |act| {
                let val = draft_for_btn.trim().to_string();
                if !val.is_empty() {
                    send_setting(&add_btn_host, "add_webkit_origin", &val);
                    origin_draft.set(act, String::new());
                    act.focus_key(WEBKIT_ORIGIN_FIELD_KEY);
                }
            }),
        can_add,
    );

    let suggestions: Vec<(&str, &str)> = [
        ("Netflix", "https://www.netflix.com"),
        ("Apple TV+", "https://tv.apple.com"),
        ("Spotify", "https://open.spotify.com"),
        ("Disney+", "https://www.disneyplus.com"),
        ("Prime Video", "https://www.primevideo.com"),
    ]
    .into_iter()
    .filter(|(_, url)| {
        let h = host_of(url);
        !bs.webkit_origins
            .iter()
            .any(|o| host_of(o).eq_ignore_ascii_case(h))
    })
    .collect();

    let mut add_block = column()
        .fill_width()
        .padding_xy(14.0, 12.0)
        .gap(10.0)
        .child(
            row()
                .fill_width()
                .gap(8.0)
                .align(Align::Center)
                .child(input_box)
                .child(add_btn),
        );

    if !suggestions.is_empty() {
        let mut chips = row()
            .fill_width()
            .gap(6.0)
            .wrap()
            .align(Align::Center)
            .child(
                text("Quick add:")
                    .font_size(11.5)
                    .ink(Ink::Faint)
                    .margin_sides([0.0, 0.0, 2.0, 0.0]),
            );
        for (label, url) in suggestions {
            let h = host.clone();
            let pill = row()
                .key(format!("settings-webkit-quick-{}", host_of(url)))
                .height(24.0)
                .padding_xy(9.0, 0.0)
                .gap(4.0)
                .radius(6.5)
                .squircle()
                .align(Align::Center)
                .fill(if dark {
                    Paint::white(0.06)
                } else {
                    Paint::black(0.05)
                })
                .hover(move |s| {
                    s.fill(if dark {
                        Paint::white(0.11)
                    } else {
                        Paint::black(0.09)
                    })
                })
                .press_scale(0.96)
                .pressed(move |s| {
                    s.fill(if dark {
                        Paint::white(0.16)
                    } else {
                        Paint::black(0.13)
                    })
                })
                .animate_look(motion::SNAPPY)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(format!("Always open {label} in WebKit"))
                .focusable()
                .on_press(move |_| send_setting(&h, "add_webkit_origin", url))
                .child(
                    text(format!("+ {label}"))
                        .font_size(11.5)
                        .weight(500.0)
                        .ink(Ink::Quiet),
                );
            chips = chips.child(pill);
        }
        add_block = add_block.child(chips);
    }

    let webkit_sites_note = format!(
        "Sites listed here automatically open in Apple WebKit for the “{}” profile. You can also switch any tab individually from its Site Menu.",
        model.active_profile_name
    );

    let performance = rows(
        &craft,
        14.0,
        [
            bool_setting_row(
                &craft,
                "Memory Saver",
                "Free memory from inactive background tabs so active spaces stay responsive.",
                bs.memory_saver_enabled,
                "memory_saver_enabled",
                host,
            ),
            bool_setting_row(
                &craft,
                "Hardware Acceleration",
                "Use GPU acceleration for pages and video decoding (takes effect after restarting Tangent).",
                bs.hardware_acceleration,
                "hardware_acceleration",
                host,
            ),
        ],
    );

    column()
        .fill_width()
        .gap(GROUP_GAP)
        .child(group(Some("Two Engines"), cards, None))
        .child(group(
            Some("Always Open in WebKit"),
            rows_to_lose(&craft, 14.0, origin_rows, add_block),
            Some(&webkit_sites_note),
        ))
        .child(group(Some("Performance & System"), performance, None))
}

// --- Ad Blocker (Bundled uBlock Origin) -----------------------------------

fn send_adblock_user_setting(host: &Rc<Host>, name: &'static str, value: serde_json::Value) {
    let payload = serde_json::json!({ "name": name, "value": value }).to_string();
    send_setting(host, "adblock_user_setting", payload);
}

fn adblock_bool_row(
    craft: &Craft,
    title: &str,
    detail: &str,
    on: bool,
    ubo_name: &'static str,
    host: &Rc<Host>,
) -> El {
    let h = host.clone();
    setting_row(
        title,
        detail,
        switch(craft, on, title, move |_| {
            send_adblock_user_setting(&h, ubo_name, serde_json::Value::Bool(!on))
        })
        .key(format!("settings-adblock-toggle-{ubo_name}")),
    )
}

fn format_thousands(n: i32) -> String {
    let digits = n.max(0).to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn format_storage_bytes(bytes: u64) -> String {
    if bytes < 1_000 {
        format!("{bytes} B")
    } else if bytes < 1_000_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    }
}

fn filter_group_label(group: &str) -> &'static str {
    match group {
        "default" => "Built-in",
        "ads" => "Ads",
        "privacy" => "Privacy",
        "malware" => "Malware Protection & Security",
        "multipurpose" => "Multipurpose",
        "annoyances" => "Annoyances",
        "cookies" => "Cookie Notices",
        "social" => "Social Widgets",
        "regions" => "Regions & Languages",
        "custom" => "Custom",
        _ => "Other",
    }
}

fn adblock_segmented_pills<const N: usize>(
    craft: &Craft,
    options: [(&'static str, &'static str); N],
    active: &str,
    key_prefix: &str,
    ubo_name: &'static str,
    numeric: bool,
    host: &Rc<Host>,
) -> El {
    let host = host.clone();
    pills(
        craft,
        options,
        active,
        key_prefix,
        Pressable::Others,
        move |_, value| {
            let value = if numeric {
                serde_json::Value::from(value.parse::<i64>().unwrap_or(50))
            } else {
                serde_json::Value::from(value)
            };
            send_adblock_user_setting(&host, ubo_name, value);
        },
    )
}

/// How long the page says how an update ended before it says when the lists
/// were last updated.
const LIST_OUTCOME_SECS: i64 = 60;

/// What the page says about the filter lists at `now` (Unix seconds), and in
/// how many seconds that will read differently by itself.
fn filter_list_status(
    ab: &crate::state::AdblockSettingsSnapshot,
    now: i64,
) -> (String, Option<i64>) {
    let since = now - ab.update_finished;
    let standing = (0..LIST_OUTCOME_SECS)
        .contains(&since)
        .then_some(LIST_OUTCOME_SECS - since);
    match (ab.update_outcome.as_str(), standing) {
        _ if ab.is_updating => ("Updating filter lists…".into(), None),
        ("failed", _) => (
            "Couldn’t update some lists. Check your connection.".into(),
            None,
        ),
        ("updated", Some(left)) => ("Filter lists updated".into(), Some(left)),
        ("current", Some(left)) => ("Already up to date".into(), Some(left)),
        _ if ab.lists_updated <= 0 => ("Filter lists not updated yet".into(), None),
        _ => {
            let age = (now - ab.lists_updated).max(0);
            let when = match age {
                0..60 => "just now".into(),
                _ => super::library::time_since(ab.lists_updated, now)
                    .replace("Yesterday", "yesterday"),
            };
            let step = if age < 3600 { 60 } else { 3600 };
            (format!("Last updated {when}"), Some(step - age % step))
        }
    }
}

/// The line under the ad blocker's name that says how its lists are, read
/// out as it changes. It keeps itself up to date while the page is open.
fn filter_list_line(cx: &mut Cx, ab: &crate::state::AdblockSettingsSnapshot) -> El {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (line, changes_in) = filter_list_status(ab, now);
    let at = changes_in.map(|seconds| cx.now() + seconds as f64);
    cx.rebuild_at("filter-list-line", at);
    let ink = if ab.update_outcome == "failed" && !ab.is_updating {
        Ink::Primary
    } else {
        Ink::Faint
    };
    text(line.clone())
        .key("settings-adblock-list-status")
        .font_size(12.0)
        .line_height(1.35)
        .ink(ink)
        .wrap()
        .role(Role::Status)
        .label(line)
}

fn adblocker_body(cx: &mut Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    let dark = craft.dark;
    let ab = &model.browser_settings.adblock;
    let ext_id = if ab.extension_id.is_empty() {
        "fkgkibajhfbepljeaefdnfnegdcjomkh"
    } else {
        ab.extension_id.as_str()
    };
    let ext_base = format!("chrome-extension://{ext_id}");

    // --- Status & Extension Lifecycle ---
    let (status_label, status_detail) = if !ab.installed {
        (
            if ab.bundled_available {
                "Starting…"
            } else {
                "Unavailable"
            },
            if ab.bundled_available {
                "Waiting for uBlock Origin to load.".to_string()
            } else {
                "This build is missing uBlock Origin.".to_string()
            },
        )
    } else if !ab.enabled {
        (
            "Disabled",
            format!(
                "uBlock Origin {} is installed for “{}” but turned off.",
                ab.version, model.active_profile_name
            ),
        )
    } else if !ab.ready {
        (
            "Starting…",
            format!(
                "uBlock Origin {} is loading its filter lists for “{}”.",
                ab.version, model.active_profile_name
            ),
        )
    } else {
        let total_selected = ab.filter_lists.iter().filter(|l| l.enabled).count();
        (
            "Active",
            format!(
                "uBlock Origin {} · {} network + {} cosmetic filters across {} active lists.",
                ab.version,
                format_thousands(ab.net_filter_count),
                format_thousands(ab.cosmetic_filter_count),
                total_selected,
            ),
        )
    };

    let mut header_actions = row().gap(8.0).align(Align::Center);
    if ab.installed && ab.enabled {
        let h = host.clone();
        // The resting words keep their room, so nothing beside it moves.
        let face = row()
            .align(Align::Center)
            .justify(Justify::Center)
            .child(
                button_label("Update Filter Lists").opacity(if ab.is_updating { 0.0 } else { 1.0 }),
            )
            .children(ab.is_updating.then(|| {
                row()
                    .inset(0.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .child(button_label("Updating…"))
            }));
        let waits = ab.is_updating || !ab.ready;
        header_actions = header_actions.child(
            push_button(&craft, Weight::Raised, 30.0, face)
                .key("settings-adblock-update-lists")
                .label("Update Filter Lists")
                .focusable()
                .focus_ring(true)
                .disabled(waits)
                .opacity(if waits { 0.65 } else { 1.0 })
                .on_press(move |_| send_setting(&h, "adblock_update_lists", "true")),
        );
    }

    let status_pill =
        row()
            .height(22.0)
            .padding_xy(9.0, 0.0)
            .gap(5.0)
            .radius(11.0)
            .align(Align::Center)
            .fill(if dark {
                Paint::white(0.08)
            } else {
                Paint::black(0.06)
            })
            .children((ab.installed && ab.enabled && ab.ready).then(|| live_dot(&craft, true)))
            .child(text(status_label).font_size(11.5).weight(600.0).ink(
                if ab.enabled && ab.ready {
                    Ink::Primary
                } else {
                    Ink::Quiet
                },
            ));

    let list_line = (ab.installed && ab.enabled && ab.ready).then(|| filter_list_line(cx, ab));
    let status_row = row()
        .fill_width()
        .padding_xy(14.0, 14.0)
        .gap(12.0)
        .align(Align::Center)
        .wrap()
        .child(icon_well(&craft, ph::SHIELD, 38.0))
        .child(
            column()
                .grow()
                .basis(TEXT_LEAST)
                .min_width(0.0)
                .gap(4.0)
                .child(
                    row()
                        .fill_width()
                        .gap(8.0)
                        .align(Align::Center)
                        .wrap()
                        .child(
                            text("uBlock Origin")
                                .font_size(14.5)
                                .weight(650.0)
                                .ink(Ink::Primary),
                        )
                        .child(status_pill),
                )
                .child(
                    text(status_detail)
                        .font_size(12.0)
                        .line_height(1.35)
                        .ink(Ink::Faint)
                        .wrap(),
                )
                .children(list_line),
        )
        .child(header_actions);

    let mut lifecycle_rows = vec![status_row];
    if ab.installed {
        lifecycle_rows.push(bool_setting_row(
            &craft,
            "Enable uBlock Origin",
            "Block ads, trackers, cryptominers and malicious domains across this profile.",
            ab.enabled,
            "adblock_enabled",
            host,
        ));
        lifecycle_rows.push(bool_setting_row(
            &craft,
            "Allow in Incognito",
            "Keep uBlock Origin active inside private Incognito windows.",
            ab.incognito_enabled,
            "adblock_incognito",
            host,
        ));
        if ab.enabled {
            lifecycle_rows.push(bool_setting_row(
                &craft,
                "Pin to Toolbar",
                "Show the uBlock Origin shield and live blocked counter in the top bar.",
                ab.pinned_to_toolbar,
                "adblock_pinned",
                host,
            ));
        }
    }

    let mut page_col = column().fill_width().gap(GROUP_GAP).child(group(
        Some("Built-in Ad Blocker"),
        rows(&craft, 14.0, lifecycle_rows),
        None,
    ));

    if !ab.installed || !ab.enabled {
        return page_col;
    }

    // --- General & Interface + Default Per-Site Behavior ---
    let mut general_rows = vec![
        adblock_bool_row(
            &craft,
            "Hide Placeholders of Blocked Elements",
            "Collapse empty boxes left behind when ads or frames are blocked.",
            ab.collapse_blocked,
            "collapseBlocked",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Show Blocked Count on Icon",
            "Display the number of blocked requests on the uBlock Origin toolbar badge.",
            ab.show_icon_badge,
            "showIconBadge",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Context Menu Integration",
            "Include “Block element…” in the page right-click context menu.",
            ab.context_menu_enabled,
            "contextMenuEnabled",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Color-Blind Friendly",
            "Use an accessible palette in uBlock Origin’s popup and logger.",
            ab.color_blind_friendly,
            "colorBlindFriendly",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Disable Tooltips",
            "Hide hover tooltips inside uBlock Origin’s popup and dashboard.",
            ab.tooltips_disabled,
            "tooltipsDisabled",
            host,
        ),
    ];
    if ab.cloud_storage_supported {
        general_rows.push(adblock_bool_row(
            &craft,
            "Enable Cloud Storage Support",
            "Allow syncing uBlock Origin settings through Chromium extension storage.",
            ab.cloud_storage_enabled,
            "cloudStorageEnabled",
            host,
        ));
    }
    general_rows.push(choice_row(
        plan.paired(),
        "uBlock Origin Theme",
        "Appearance used for uBlock Origin’s popup panel, logger and dashboard.",
        adblock_segmented_pills(
            &craft,
            [("auto", "Auto"), ("light", "Light"), ("dark", "Dark")],
            &ab.ui_theme,
            "settings-adblock-theme",
            "uiTheme",
            false,
            host,
        ),
    ));
    general_rows.push(adblock_bool_row(
        &craft,
        "I Am an Advanced User",
        "Unlock dynamic filtering rules and hidden settings in uBlock Origin.",
        ab.advanced_user_enabled,
        "advancedUserEnabled",
        host,
    ));

    let media_size_active = ab.large_media_size.to_string();
    let media_size_detail = format!(
        "Applies when “Block Large Media Elements” is enabled (currently {} KB).",
        ab.large_media_size
    );
    let default_behavior_rows = vec![
        adblock_bool_row(
            &craft,
            "Disable Cosmetic Filtering",
            "Skip hiding DOM elements by default (can be overridden per site).",
            ab.no_cosmetic_filtering,
            "noCosmeticFiltering",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Block Large Media Elements",
            "Block images, audio and video above the threshold below by default.",
            ab.no_large_media,
            "noLargeMedia",
            host,
        ),
        choice_row(
            plan.paired(),
            "Large Media Threshold",
            &media_size_detail,
            adblock_segmented_pills(
                &craft,
                [
                    ("25", "25 KB"),
                    ("50", "50 KB"),
                    ("100", "100 KB"),
                    ("250", "250 KB"),
                    ("500", "500 KB"),
                ],
                &media_size_active,
                "settings-adblock-media-size",
                "largeMediaSize",
                true,
                host,
            ),
        ),
        adblock_bool_row(
            &craft,
            "Block Remote Fonts",
            "Prevent pages from downloading third-party and custom web fonts.",
            ab.no_remote_fonts,
            "noRemoteFonts",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Disable JavaScript",
            "Block JavaScript execution by default across websites (override per site in uBO popup).",
            ab.no_scripting,
            "noScripting",
            host,
        ),
    ];

    page_col = page_col.child(pair(
        plan,
        group(
            Some("General & Interface"),
            rows(&craft, 14.0, general_rows),
            None,
        ),
        group(
            Some("Default Per-Site Behavior"),
            rows(&craft, 14.0, default_behavior_rows),
            Some("These defaults can be overridden per site from the uBlock Origin popup."),
        ),
    ));

    // --- Filter Lists & Engine ---
    let filter_engine_rows = vec![
        adblock_bool_row(
            &craft,
            "Auto-Update Filter Lists",
            "Periodically download differential filter list updates in the background.",
            ab.auto_update,
            "autoUpdate",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Suspend Network Until Filter Lists Load",
            "Hold early startup network requests until uBlock Origin’s lists are ready.",
            ab.suspend_until_lists_are_loaded,
            "suspendUntilListsAreLoaded",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Parse and Enforce Cosmetic Filters",
            "Hide ad containers and visual nuisances that cannot be blocked at the network layer.",
            ab.parse_cosmetic_filters,
            "parseAllABPHideFilters",
            host,
        ),
        adblock_bool_row(
            &craft,
            "Ignore Generic Cosmetic Filters",
            "Skip site-agnostic cosmetic rules to reduce memory and CPU overhead.",
            ab.ignore_generic_cosmetic_filters,
            "ignoreGenericCosmeticFilters",
            host,
        ),
    ];

    let search_state = cx.component("settings-adblock-lists", |cx| {
        cx.state("search", String::new)
    });
    let expanded_group = cx.component("settings-adblock-lists", |cx| {
        cx.state("expanded-group", || String::from("ads"))
    });
    let import_draft = cx.component("settings-adblock-lists", |cx| {
        cx.state("import-draft", String::new)
    });
    let query = search_state.get(cx);
    let query_lc = query.trim().to_ascii_lowercase();
    let active_expanded = expanded_group.get(cx);

    let search_box = row().fill_width().padding_xy(14.0, 10.0).child(
        row()
            .fill_width()
            .height(32.0)
            .padding_xy(10.0, 0.0)
            .gap(8.0)
            .radius(8.0)
            .squircle()
            .align(Align::Center)
            .fill(if dark {
                Paint::black(0.24)
            } else {
                Paint::white(0.65)
            })
            .hairline(if dark {
                Paint::white(0.12)
            } else {
                Paint::black(0.12)
            })
            .border_place(BorderPlace::Inside)
            .child(ico(ph::FUNNEL, 14.0, Ink::Faint))
            .child(
                field(search_state)
                    .key(ADBLOCK_LIST_SEARCH_KEY)
                    .grow()
                    .font_size(12.5)
                    .focus_ring(false)
                    .placeholder(
                        "Search filter lists (e.g. EasyList, Cookie, Annoyances, Japanese)…",
                    )
                    .label("Search uBlock Origin filter lists"),
            ),
    );

    let mut list_rows: Vec<El> = filter_engine_rows;
    list_rows.push(search_box);

    // Group filter lists in uBO's order.
    let mut group_order: Vec<String> = Vec::new();
    for item in &ab.filter_lists {
        if !group_order.contains(&item.group) {
            group_order.push(item.group.clone());
        }
    }

    if ab.filter_lists.is_empty() {
        list_rows.push(
            row()
                .fill_width()
                .min_height(46.0)
                .padding_xy(14.0, 10.0)
                .align(Align::Center)
                .child(
                    text("Waiting for uBlock Origin to report available filter lists…")
                        .font_size(12.5)
                        .ink(Ink::Quiet),
                ),
        );
    } else {
        for group_key in group_order {
            let group_items: Vec<&crate::state::AdblockFilterList> = ab
                .filter_lists
                .iter()
                .filter(|item| {
                    item.group == group_key
                        && (query_lc.is_empty()
                            || item.title.to_ascii_lowercase().contains(&query_lc)
                            || item.key.to_ascii_lowercase().contains(&query_lc)
                            || filter_group_label(&item.group)
                                .to_ascii_lowercase()
                                .contains(&query_lc))
                })
                .collect();
            if group_items.is_empty() {
                continue;
            }
            let enabled_in_group = group_items.iter().filter(|i| i.enabled).count();
            let is_open = !query_lc.is_empty() || active_expanded == group_key;
            let toggle_group = group_key.clone();
            let c = craft;
            let group_header = row()
                .key(format!("settings-adblock-group-{group_key}"))
                .fill_width()
                .min_height(42.0)
                .padding_xy(14.0, 8.0)
                .gap(10.0)
                .align(Align::Center)
                .cursor(Cursor::Pointer)
                .role(Role::Button)
                .label(format!("{} filter lists", filter_group_label(&group_key)))
                .hover(move |s| s.fill(c.wash.rest))
                .pressed(move |s| s.fill(c.wash.hover))
                .focusable()
                .on_press(move |act| {
                    let cur = expanded_group.get(act);
                    expanded_group.set(
                        act,
                        if cur == toggle_group {
                            String::new()
                        } else {
                            toggle_group.clone()
                        },
                    );
                })
                .children(
                    (plan.measure >= CARDS_BESIDE_FROM)
                        .then(|| ico(ph::LIST_CHECKS, 15.0, Ink::Quiet)),
                )
                .child(
                    text(filter_group_label(&group_key))
                        .font_size(13.0)
                        .weight(600.0)
                        .ink(Ink::Primary)
                        .wrap()
                        .grow()
                        .basis(0.0)
                        .min_width(0.0),
                )
                .child(
                    text(format!("{enabled_in_group} / {} active", group_items.len()))
                        .font_size(11.5)
                        .ink(Ink::Faint)
                        .shrink(0.0),
                )
                .child(
                    text(if is_open { "▾" } else { "▸" })
                        .font_size(12.0)
                        .ink(Ink::Faint),
                );
            list_rows.push(group_header);

            if is_open {
                for item in group_items {
                    let h = host.clone();
                    let list_key = item.key.clone();
                    let next_enabled = !item.enabled;
                    let stats = if item.entry_count > 0 {
                        format!(
                            "{} / {} rules used",
                            format_thousands(item.entry_used_count),
                            format_thousands(item.entry_count)
                        )
                    } else if item.is_custom {
                        item.key.clone()
                    } else {
                        String::new()
                    };
                    let mut trailing = row().gap(8.0).align(Align::Center);
                    if item.is_custom {
                        let rm_host = host.clone();
                        let rm_key = item.key.clone();
                        trailing = trailing.child(
                            push_button(&craft, Weight::Quiet, 24.0, button_label("Remove"))
                                .key(format!("settings-adblock-remove-list-{}", item.key))
                                .label(format!("Remove custom filter list {}", item.title))
                                .focusable()
                                .on_press(move |_| {
                                    send_setting(&rm_host, "adblock_remove_filter_list", &rm_key)
                                }),
                        );
                    }
                    trailing = trailing.child(
                        switch(&craft, item.enabled, &item.title, move |_| {
                            let payload =
                                serde_json::json!({ "key": list_key, "enabled": next_enabled })
                                    .to_string();
                            send_setting(&h, "adblock_toggle_filter_list", payload);
                        })
                        .key(format!("settings-adblock-list-{}", item.key)),
                    );
                    let row_el = row()
                        .fill_width()
                        .min_height(44.0)
                        .padding_sides([34.0, 8.0, 14.0, 8.0])
                        .gap(12.0)
                        .align(Align::Center)
                        .child(
                            column()
                                .grow()
                                .min_width(0.0)
                                .gap(2.0)
                                .child(
                                    text(&item.title)
                                        .font_size(12.5)
                                        .weight(500.0)
                                        .ink(Ink::Primary)
                                        .truncate(),
                                )
                                .children((!stats.is_empty()).then(|| {
                                    text(stats).font_size(11.0).ink(Ink::Faint).truncate()
                                })),
                        )
                        .child(trailing);
                    list_rows.push(row_el);
                }
            }
        }
    }

    // Inline import custom filter list URL
    let import_text = import_draft.get(cx);
    let can_import =
        import_text.trim().starts_with("https://") || import_text.trim().starts_with("http://");
    let import_submit_host = host.clone();
    let import_btn_host = host.clone();
    let import_val_for_btn = import_text.clone();
    let import_row = row()
        .fill_width()
        .padding_xy(14.0, 12.0)
        .gap(8.0)
        .align(Align::Center)
        .child(
            row()
                .grow()
                .min_width(0.0)
                .height(32.0)
                .padding_xy(10.0, 0.0)
                .radius(8.0)
                .squircle()
                .align(Align::Center)
                .fill(if dark {
                    Paint::black(0.24)
                } else {
                    Paint::white(0.65)
                })
                .hairline(if dark {
                    Paint::white(0.12)
                } else {
                    Paint::black(0.12)
                })
                .border_place(BorderPlace::Inside)
                .child(
                    field(import_draft)
                        .key(ADBLOCK_IMPORT_LIST_KEY)
                        .grow()
                        .font_size(12.5)
                        .focus_ring(false)
                        .placeholder(
                            "https://example.com/filters.txt — import custom filter list URL",
                        )
                        .label("Custom filter list URL to import")
                        .on_submit(move |act| {
                            let val = import_draft.get(act).trim().to_string();
                            if val.starts_with("https://") || val.starts_with("http://") {
                                send_setting(
                                    &import_submit_host,
                                    "adblock_import_filter_list",
                                    &val,
                                );
                                import_draft.set(act, String::new());
                            }
                        }),
                ),
        )
        .child(when_ready(
            push_button(&craft, Weight::Raised, 32.0, button_label("Import List"))
                .key("settings-adblock-import-list-btn")
                .label("Import custom filter list URL")
                .on_press(move |act| {
                    let val = import_val_for_btn.trim().to_string();
                    if val.starts_with("https://") || val.starts_with("http://") {
                        send_setting(&import_btn_host, "adblock_import_filter_list", &val);
                        import_draft.set(act, String::new());
                        act.focus_key(ADBLOCK_IMPORT_LIST_KEY);
                    }
                }),
            can_import,
        ));

    page_col = page_col.child(group(
        Some("Filter Lists & Engine"),
        rows_to_lose(&craft, 14.0, list_rows, import_row),
        None,
    ));

    // --- Trusted Sites (Allowlist) ---
    let trusted_draft = cx.component("settings-adblock-trusted", |cx| {
        cx.state("draft", String::new)
    });
    let trusted_text = trusted_draft.get(cx);
    let can_add_trusted = !trusted_text.trim().is_empty();

    let mut trusted_rows: Vec<El> = ab
        .trusted_sites
        .iter()
        .map(|directive| {
            let rm_host = host.clone();
            let rm_val = directive.clone();
            row()
                .fill_width()
                .min_height(44.0)
                .padding_xy(14.0, 8.0)
                .gap(10.0)
                .align(Align::Center)
                .child(ico(ph::GLOBE, 15.0, Ink::Quiet))
                .child(
                    text(directive)
                        .font(Font::Mono)
                        .font_size(12.5)
                        .ink(Ink::Primary)
                        .grow()
                        .truncate(),
                )
                .child(
                    push_button(&craft, Weight::Quiet, 26.0, button_label("Remove"))
                        .key(format!("settings-adblock-trusted-remove-{directive}"))
                        .label(format!("Remove {directive} from trusted sites"))
                        .focusable()
                        .on_press(move |_| {
                            send_setting(&rm_host, "adblock_remove_trusted_site", &rm_val)
                        }),
                )
        })
        .collect();

    if trusted_rows.is_empty() {
        trusted_rows.push(
            row()
                .fill_width()
                .min_height(46.0)
                .padding_xy(14.0, 10.0)
                .align(Align::Center)
                .child(
                    text("No trusted sites configured — uBlock Origin filters every website.")
                        .font_size(12.5)
                        .ink(Ink::Quiet),
                ),
        );
    }

    let add_trusted_submit_host = host.clone();
    let add_trusted_btn_host = host.clone();
    let trusted_for_btn = trusted_text.clone();
    let add_trusted_row = row()
        .fill_width()
        .padding_xy(14.0, 12.0)
        .gap(8.0)
        .align(Align::Center)
        .child(
            row()
                .grow()
                .min_width(0.0)
                .height(32.0)
                .padding_xy(10.0, 0.0)
                .radius(8.0)
                .squircle()
                .align(Align::Center)
                .fill(if dark {
                    Paint::black(0.24)
                } else {
                    Paint::white(0.65)
                })
                .hairline(if dark {
                    Paint::white(0.12)
                } else {
                    Paint::black(0.12)
                })
                .border_place(BorderPlace::Inside)
                .child(
                    field(trusted_draft)
                        .key(ADBLOCK_TRUSTED_SITE_KEY)
                        .grow()
                        .font_size(12.5)
                        .focus_ring(false)
                        .placeholder("example.com — disable uBlock Origin on this domain")
                        .label("Trusted site domain or directive")
                        .on_submit(move |act| {
                            let val = trusted_draft.get(act).trim().to_string();
                            if !val.is_empty() {
                                send_setting(
                                    &add_trusted_submit_host,
                                    "adblock_add_trusted_site",
                                    &val,
                                );
                                trusted_draft.set(act, String::new());
                            }
                        }),
                ),
        )
        .child(when_ready(
            push_button(&craft, Weight::Raised, 32.0, button_label("Add Site"))
                .key("settings-adblock-add-trusted-site")
                .label("Add trusted site to uBlock Origin allowlist")
                .on_press(move |act| {
                    let val = trusted_for_btn.trim().to_string();
                    if !val.is_empty() {
                        send_setting(&add_trusted_btn_host, "adblock_add_trusted_site", &val);
                        trusted_draft.set(act, String::new());
                        act.focus_key(ADBLOCK_TRUSTED_SITE_KEY);
                    }
                }),
            can_add_trusted,
        ));

    page_col = page_col.child(group(
        Some("Trusted Sites"),
        rows_to_lose(&craft, 14.0, trusted_rows, add_trusted_row),
        Some("Websites listed here are excluded from uBlock Origin filtering for this profile."),
    ));

    // --- Dashboard, Custom Rules & Data ---
    let open_ubo = |icon: &str, title: &str, detail: &str, path: &str| {
        let open = host.clone();
        let url = format!("{ext_base}/{path}");
        surface_card(&craft, icon, title, detail, move |_| {
            open.request(RootRequest::NavigateChromeUrl(url.clone()))
        })
    };
    let across = if plan.two_up { 2 } else { 1 };
    page_col = page_col.child(group(
        Some("uBlock Origin Dashboard & Rules"),
        grid(
            plan,
            across,
            [
                open_ubo(
                    ph::FILE_TEXT,
                    "My Filters",
                    "Write and manage custom static filter rules.",
                    "dashboard.html#1p-filters.html",
                ),
                open_ubo(
                    ph::CODE,
                    "My Rules",
                    "Edit permanent and temporary dynamic filtering rules.",
                    "dashboard.html#dyna-rules.html",
                ),
                open_ubo(
                    ph::TERMINAL,
                    "Network Logger",
                    "Inspect blocked and allowed requests in real time.",
                    "logger-ui.html",
                ),
                open_ubo(
                    ph::ADVANCED,
                    "Full uBlock Origin Dashboard",
                    "Back up, restore, and edit advanced hidden settings.",
                    "dashboard.html#settings.html",
                ),
            ],
        ),
        None,
    ));

    let confirm_reset = cx.component("settings-adblock-data", |cx| {
        cx.state("confirm-reset", || false)
    });
    let is_confirming = confirm_reset.get(cx);
    let reset_host = host.clone();
    let reset_trailing = if is_confirming {
        row()
            .gap(8.0)
            .align(Align::Center)
            .child(
                push_button(&craft, Weight::Quiet, 28.0, button_label("Cancel"))
                    .key("settings-adblock-reset-cancel")
                    .label("Cancel resetting uBlock Origin")
                    .focusable()
                    .on_press(move |act| {
                        confirm_reset.set(act, false);
                        move_keyboard(act, "settings-adblock-reset");
                    }),
            )
            .child(
                push_button(&craft, Weight::Raised, 28.0, button_label("Confirm Reset"))
                    .key("settings-adblock-reset-confirm")
                    .label("Confirm resetting uBlock Origin to defaults")
                    .focusable()
                    .on_press(move |act| {
                        confirm_reset.set(act, false);
                        move_keyboard(act, "settings-adblock-reset");
                        send_setting(&reset_host, "adblock_reset_settings", "true");
                    }),
            )
    } else {
        push_button(
            &craft,
            Weight::Quiet,
            28.0,
            button_label("Reset to Defaults…"),
        )
        .key("settings-adblock-reset")
        .label("Reset uBlock Origin to default settings")
        .focusable()
        .on_press(move |act| {
            confirm_reset.set(act, true);
            move_keyboard(act, "settings-adblock-reset-cancel");
        })
    };
    let storage_detail = if ab.storage_used_bytes > 0 {
        format!(
            "uBlock Origin storage used: {}. Resets all filter lists, custom filters and trusted sites.",
            format_storage_bytes(ab.storage_used_bytes)
        )
    } else {
        "Resets all uBlock Origin settings, filter lists, custom filters and trusted sites."
            .to_string()
    };
    page_col.child(group(
        Some("Data & Reset"),
        rows(
            &craft,
            14.0,
            [setting_row(
                "Reset uBlock Origin",
                &storage_detail,
                reset_trailing,
            )],
        ),
        None,
    ))
}

// --- Privacy & Chromium ---------------------------------------------------

const SURFACE_CARD_HEIGHT: f32 = 78.0;

/// Chromium's own settings page. Bare `chrome://settings` is this page
/// ([`is_tangent_settings_url`]), so the engine's is asked for by a query
/// that address does not carry.
pub(crate) const CHROMIUM_SETTINGS: &str = "chrome://settings/?chromium=1";

/// One of Chromium's own pages, as a card that opens it.
fn surface_card(
    craft: &Craft,
    icon: &str,
    title: &str,
    detail: &str,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    let c = *craft;
    let card = row()
        .height(SURFACE_CARD_HEIGHT)
        .padding_sides([14.0, 0.0, 15.0, 0.0])
        .gap(13.0)
        .align(Align::Center)
        .radius(14.0)
        .squircle();
    glass(card, craft)
        .hover(move |s| s.fill(pane_hover(&c)))
        .press_scale(0.99)
        .pressed(move |s| s.fill(pane_press(&c)))
        .animate_look(motion::SNAPPY)
        .cursor(Cursor::Pointer)
        .key(format!(
            "settings-card-{}",
            title.to_lowercase().replace(' ', "-")
        ))
        .role(Role::Link)
        .label(title)
        .focusable()
        .on_press(on_press)
        .child(icon_well(craft, icon, 38.0))
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(3.0)
                .child(
                    text(title)
                        .font_size(13.5)
                        .weight(600.0)
                        .ink(Ink::Primary)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font_size(12.0)
                        .line_height(1.35)
                        .ink(Ink::Faint)
                        .wrap()
                        .max_lines(2),
                ),
        )
        .child(mark(Mark::Out, 14.0, Ink::Faint))
}

const DNS_SERVERS: &str = "dns_over_https_templates";

/// The key of the text field in the [`proxy_url_row`] keyed `key_prefix`.
fn address_field_key(key_prefix: &str) -> String {
    format!(
        "{PROFILE_FIELD_PREFIX}{}",
        key_prefix.trim_start_matches("settings-")
    )
}

#[allow(clippy::too_many_arguments)]
fn proxy_url_row(
    cx: &Cx,
    craft: &Craft,
    key_prefix: &'static str,
    title: &'static str,
    detail: &'static str,
    placeholder: &'static str,
    current_value: &str,
    draft: State<String>,
    setting_key: &'static str,
    host: &Rc<Host>,
    // Set for the DNS server: whether its choices were opened.
    dns_opened: Option<State<bool>>,
) -> El {
    let dns = dns_opened.is_some();
    let dark = craft.dark;
    let draft_val = draft.get(cx);
    let active_display = if current_value.is_empty() {
        if dns { "None yet" } else { "Default / Off" }.to_string()
    } else {
        current_value.to_string()
    };
    let submit_host = host.clone();
    let save_host = host.clone();
    let clear_host = host.clone();
    let draft_for_save = draft_val.clone();
    let has_current = !current_value.is_empty();
    let field_key = address_field_key(key_prefix);
    let can_save = !draft_val.trim().is_empty() && !(dns && draft_val.trim() == current_value);

    let input_box = row()
        .grow()
        .min_width(0.0)
        .height(32.0)
        .padding_xy(10.0, 0.0)
        .radius(8.0)
        .squircle()
        .align(Align::Center)
        .fill(if dark {
            Paint::black(0.24)
        } else {
            Paint::white(0.65)
        })
        .hairline(if dark {
            Paint::white(0.12)
        } else {
            Paint::black(0.12)
        })
        .border_place(BorderPlace::Inside)
        .child(
            field(draft)
                .key(address_field_key(key_prefix))
                .grow()
                .font_size(12.5)
                .focus_ring(false)
                .placeholder(placeholder)
                .label(title)
                .on_submit(move |act| {
                    let val = draft.get(act).trim().to_string();
                    if dns {
                        // It stays in the field: it may need a correction.
                        if !val.is_empty() {
                            send_setting(&submit_host, setting_key, &val);
                        }
                        return;
                    }
                    send_setting(&submit_host, setting_key, &val);
                    draft.set(act, String::new());
                }),
        );

    let save_btn = when_ready(
        push_button(craft, Weight::Raised, 32.0, button_label("Save"))
            .key(format!("{key_prefix}-save"))
            .label(format!("Save {title}"))
            .on_press(move |act| {
                let val = draft_for_save.trim().to_string();
                if !val.is_empty() {
                    send_setting(&save_host, setting_key, &val);
                    if !dns {
                        draft.set(act, String::new());
                        act.focus_key(&field_key);
                    }
                }
            }),
        can_save,
    );

    let mut controls = row()
        .fill_width()
        .gap(8.0)
        .align(Align::Center)
        .child(input_box)
        .child(save_btn);

    if has_current {
        let clear_btn = push_button(craft, Weight::Quiet, 32.0, button_label("Clear"))
            .key(format!("{key_prefix}-clear"))
            .label(format!("Clear {title}"))
            .focusable()
            .on_press(move |act| {
                send_setting(&clear_host, setting_key, "");
                draft.set(act, String::new());
                if let Some(opened) = dns_opened {
                    opened.set(act, false);
                }
            });
        controls = controls.child(clear_btn);
    }

    column()
        .fill_width()
        .gap(8.0)
        .child(
            row()
                .fill_width()
                .gap(12.0)
                .align(Align::Center)
                .wrap()
                .child(row_text(title, detail))
                .child(
                    text(active_display)
                        .font_size(11.5)
                        .ink(if has_current { Ink::Accent } else { Ink::Faint })
                        .truncate(),
                ),
        )
        .child(controls)
}

const DNS_PRESETS: [(&str, &str); 4] = [
    ("Cloudflare", "https://cloudflare-dns.com/dns-query"),
    ("Quad9", "https://dns.quad9.net/dns-query"),
    ("Mullvad", "https://dns.mullvad.net/dns-query"),
    ("NextDNS", "https://dns.nextdns.io/dns-query"),
];

/// Secure DNS. The raised choice is the one in force: Custom only opens the
/// servers, and is in force once one of them is.
fn secure_dns_group(
    cx: &mut Cx,
    plan: &Plan,
    craft: &Craft,
    bs: &BrowserSettingsSnapshot,
    host: &Rc<Host>,
) -> El {
    let dark = craft.dark;
    let draft = cx.component("settings-privacy", |cx| cx.state("doh-draft", String::new));
    let opened = cx.component("settings-privacy", |cx| cx.state("doh-opened", || false));
    let (mode, server) = (
        bs.dns_over_https_mode.as_str(),
        bs.dns_over_https_templates.as_str(),
    );
    let (custom, locked) = (mode == "secure", bs.dns_over_https_locked);
    let choosing = opened.get(cx) && !custom && !locked;

    // While the servers are open, the choice in force closes them.
    let pressable = if locked {
        Pressable::None
    } else if choosing {
        Pressable::All
    } else {
        Pressable::Others
    };
    let pick_host = host.clone();
    let modes = pills(
        craft,
        [
            ("automatic", "Automatic"),
            ("secure", "Custom"),
            ("off", "Off"),
        ],
        mode,
        "settings-doh-mode",
        pressable,
        move |act, value| {
            opened.set(act, value == "secure");
            if value != "secure" {
                draft.set(act, String::new());
                send_setting(&pick_host, "dns_over_https_mode", value);
            }
        },
    );
    let detail = if locked {
        "This Mac is managed or has parental controls, and they decide this."
    } else if choosing && mode == "off" {
        "Pick a server below. Until then, Secure DNS stays off."
    } else if choosing {
        "Pick a server below. Until then, Automatic stays on."
    } else {
        "Encrypt DNS lookups to protect browsing destinations from local network observers."
    };
    let mode_row = choice_row(
        plan.measure,
        "DNS-over-HTTPS Mode",
        detail,
        if locked { modes.opacity(0.5) } else { modes },
    );

    let servers = ((custom && !locked) || choosing).then(|| {
        let mut presets = row().gap(6.0).wrap();
        for (label, template) in DNS_PRESETS {
            let active = custom && server == template;
            let h = host.clone();
            presets = presets.child(
                row()
                    .key(format!("settings-doh-preset-{label}"))
                    .height(26.0)
                    .padding_xy(10.0, 0.0)
                    .radius(7.0)
                    .squircle()
                    .align(Align::Center)
                    .fill(if active {
                        if dark { Paint::white(0.16) } else { Paint::black(0.12) }
                    } else if dark {
                        Paint::white(0.06)
                    } else {
                        Paint::black(0.05)
                    })
                    .hover(move |s| s.fill(if dark { Paint::white(0.14) } else { Paint::black(0.10) }))
                    .pressed(move |s| s.fill(if dark { Paint::white(0.22) } else { Paint::black(0.18) }))
                    .press_scale(0.97)
                    .animate_look(motion::SNAPPY)
                    .cursor(Cursor::Pointer)
                    .role(Role::Radio)
                    .label(format!("Use {label} Secure DNS"))
                    .selected(active)
                    .focusable()
                    .press_keeps_focus()
                    .on_press(move |act| {
                        draft.set(act, String::new());
                        send_setting(&h, DNS_SERVERS, template);
                    })
                    .child(text(label).font_size(12.0).weight(if active { 600.0 } else { 500.0 }).ink(Ink::Primary)),
            );
        }
        let refused = !bs.dns_over_https_refused.is_empty() && draft.get(cx).trim() == bs.dns_over_https_refused;
        column()
            .key("settings-doh-servers")
            .fill_width()
            .padding_xy(14.0, 12.0)
            .gap(12.0)
            .child(presets)
            .child(proxy_url_row(
                cx,
                craft,
                "settings-doh-template",
                "Custom DoH Provider URL",
                "Pick a preset above or enter any DNS-over-HTTPS URI template.",
                "https://dns.quad9.net/dns-query",
                server,
                draft,
                DNS_SERVERS,
                host,
                Some(opened),
            ))
            .children(refused.then(|| {
                text("This isn’t a DNS-over-HTTPS address. It starts with https:// and names a server, like the example.")
                    .key("settings-doh-refused")
                    .font_size(11.5)
                    .line_height(1.35)
                    .ink(Ink::Primary)
                    .wrap()
            }))
    });
    group(
        Some("Secure DNS (DNS-over-HTTPS)"),
        rows(craft, 14.0, [Some(mode_row), servers].into_iter().flatten()),
        Some(
            "Applies browser-wide across profiles. Automatic uses your system resolver with DoH upgrade when supported.",
        ),
    )
}

fn privacy_body(
    cx: &mut Cx,
    plan: &Plan,
    model: &SettingsModel,
    host: &Rc<Host>,
    section: ModelHandle<SettingsSection>,
) -> El {
    let craft = page_craft(cx.theme());
    let bs = &model.browser_settings;
    let ab = &bs.adblock;

    let comp_proxy_draft = cx.component("settings-privacy", |cx| {
        cx.state("comp-proxy-draft", String::new)
    });
    let ext_proxy_draft = cx.component("settings-privacy", |cx| {
        cx.state("ext-proxy-draft", String::new)
    });

    let protection = rows(
        &craft,
        14.0,
        [
            bool_setting_row(
                &craft,
                "Always Use HTTPS",
                "Upgrade navigations to HTTPS and warn before loading insecure HTTP sites.",
                bs.https_only_mode,
                "https_only_mode",
                host,
            ),
            bool_setting_row(
                &craft,
                "Block Third-Party Cookies",
                "Prevent sites from tracking you across domains using third-party cookies.",
                bs.block_third_party_cookies,
                "block_third_party_cookies",
                host,
            ),
            bool_setting_row(
                &craft,
                "Send Global Privacy Control (Sec-GPC)",
                "Tell websites not to sell or share your personal data via the Sec-GPC header and navigator.globalPrivacyControl.",
                bs.global_privacy_control,
                "global_privacy_control",
                host,
            ),
            bool_setting_row(
                &craft,
                "Fingerprinting Resistance",
                "Add subtle per-site session noise to Canvas, WebAudio, DOM rects, WebGL renderer info and CPU core counts.",
                bs.fingerprinting_protection,
                "fingerprinting_protection",
                host,
            ),
            bool_setting_row(
                &craft,
                "Strip Tracking Query Parameters",
                "Automatically remove utm_*, fbclid, gclid and similar ad/click tracking parameters from navigated URLs.",
                bs.strip_tracking_params,
                "strip_tracking_params",
                host,
            ),
            bool_setting_row(
                &craft,
                "Block Ad Measurement & Topics",
                "Disable Chromium Privacy Sandbox ad topics, remarketing and conversion measurement APIs.",
                bs.block_privacy_sandbox,
                "block_privacy_sandbox",
                host,
            ),
            bool_setting_row(
                &craft,
                "Prevent WebRTC Local IP Leak",
                "Keep WebRTC from exposing your local network IP address to websites.",
                bs.webrtc_prevent_local_ip_leak,
                "webrtc_prevent_local_ip_leak",
                host,
            ),
            bool_setting_row(
                &craft,
                "Block Trackers in WebKit Tabs",
                "Apply a lightweight third-party ad and tracker content rule list to pages opened in WebKit.",
                bs.webkit_content_blocking,
                "webkit_content_blocking",
                host,
            ),
            bool_setting_row(
                &craft,
                "Send “Do Not Track” Request",
                "Include a legacy Do Not Track header with your outgoing web requests.",
                bs.do_not_track,
                "do_not_track",
                host,
            ),
        ],
    );
    let autofill = autofill_switches(&craft, bs, host);

    let safe_browsing = bs.safe_browsing.map(|on| {
        let warnings = if bs.safe_browsing_locked {
            let state = if on { "On" } else { "Off" };
            setting_row(SAFE_BROWSING_TITLE, "An extension or your organization controls this.", text(state).font_size(12.5).ink(Ink::Quiet))
        } else {
            bool_setting_row(
                &craft,
                SAFE_BROWSING_TITLE,
                "Warns you before a site that may be deceptive or harmful, using lists from Google Safe Browsing kept on this Mac. When an address may be on a list, Tangent’s server is asked with a short code in place of the address.",
                on,
                "safe_browsing",
                host,
            )
        };
        group(Some("Safe Browsing"), rows(&craft, 14.0, [warnings]), Some(SAFE_BROWSING_LIMITS))
    });

    let doh_group = secure_dns_group(cx, plan, &craft, bs, host);

    // Optional User-Configured Privacy Proxies
    let proxies_group = group(
        Some("Custom Privacy Proxies (Optional)"),
        rows(
            &craft,
            14.0,
            [
                proxy_url_row(
                    cx,
                    &craft,
                    "settings-proxy-components",
                    "Component Updater Mirror URL",
                    "Override Chromium’s security component mirror (CRLSets, CT logs). Leave blank for Chromium’s default.",
                    "https://components.your-proxy.example/service/update2/json",
                    &bs.component_updater_proxy_url,
                    comp_proxy_draft,
                    "component_updater_proxy_url",
                    host,
                    None,
                ),
                proxy_url_row(
                    cx,
                    &craft,
                    "settings-proxy-extensions",
                    "Extension Update Proxy URL",
                    "Route Chrome Web Store extension update checks through your own HTTPS proxy. Leave blank for default.",
                    "https://extensions.your-proxy.example/service/update2/crx",
                    &bs.extension_update_proxy_url,
                    ext_proxy_draft,
                    "extension_update_proxy_url",
                    host,
                    None,
                ),
            ]
            .map(|row| row.padding_xy(14.0, 12.0)),
        ),
        Some("Tangent runs none of these. Only plain https:// URLs without query strings are accepted."),
    );

    let mut adblock_privacy_rows: Vec<El> = Vec::new();
    if ab.installed && ab.enabled {
        if ab.privacy_settings_supported {
            adblock_privacy_rows.push(adblock_bool_row(
                &craft,
                "Disable Pre-fetching",
                "Sites can ask Tangent to load their own next page before you click. Turn this on to refuse.",
                ab.prefetching_disabled,
                "prefetchingDisabled",
                host,
            ));
            adblock_privacy_rows.push(adblock_bool_row(
                &craft,
                "Disable Hyperlink Auditing",
                "Block <a ping> tracking beacons sent when clicking links.",
                ab.hyperlink_auditing_disabled,
                "hyperlinkAuditingDisabled",
                host,
            ));
        }
        adblock_privacy_rows.push(adblock_bool_row(
            &craft,
            "Block CSP Reports",
            "Prevent websites from sending Content-Security-Policy violation reports.",
            ab.no_csp_reports,
            "noCSPReports",
            host,
        ));
        if ab.cname_uncloak_supported {
            adblock_privacy_rows.push(adblock_bool_row(
                &craft,
                "Uncloak Canonical Names (CNAME)",
                "Resolve disguised first-party CNAME trackers against your filter lists.",
                ab.cname_uncloak_enabled,
                "cnameUncloakEnabled",
                host,
            ));
        }
    }
    adblock_privacy_rows.push(
        link_row(
            &craft,
            ph::SHIELD,
            "Ad Blocker & Filter Lists",
            if ab.installed && ab.enabled {
                "Configure uBlock Origin filter lists, default blocking rules and trusted sites."
            } else {
                "Open Ad Blocker to check the status of uBlock Origin."
            },
            None,
            Mark::Caret,
            move |act| section.set(act, SettingsSection::AdBlocker),
        )
        .key("settings-privacy-open-adblocker"),
    );

    let crash_reports = bs.crash_reports.map(|reports| {
        let detail = if reports.setting_failed {
            "Tangent couldn’t change this. Try again."
        } else {
            "Sends Veloccy, the maker of Tangent, a report when Tangent or a page crashes. It can contain addresses and parts of pages you had open."
        };
        group(
            Some("Crash Reports"),
            rows(&craft, 14.0, [bool_setting_row(&craft, "Send Crash Reports", detail, reports.always_send, "send_crash_reports", host)]),
            Some("Applies to every profile. Reports are deleted after 90 days."),
        )
    });

    let page = |icon: &str, title: &str, detail: &str, url: &'static str| {
        let open = host.clone();
        surface_card(&craft, icon, title, detail, move |_| {
            open.request(RootRequest::NavigateChromeUrl(url.to_string()))
        })
    };
    let across = if plan.two_up { 2 } else { 1 };
    column()
        .fill_width()
        .gap(GROUP_GAP)
        .child(group(Some("Browsing Protection"), protection, Some("Sensible privacy protections are enabled by default. Turn any protection off if a site requires it.")))
        .children(safe_browsing)
        .child(doh_group)
        .child(proxies_group)
        .child(pair(
            plan,
            group(
                Some("Ad & Tracker Privacy (uBlock Origin)"),
                rows(&craft, 14.0, adblock_privacy_rows),
                Some("Managed directly by Tangent’s bundled uBlock Origin extension for this profile."),
            ),
            group(Some("Autofill"), autofill, None),
        ))
        .children(crash_reports)
        .child(group(
            Some("On-Device Translation"),
            rows(&craft, 14., [setting_row("Translate Page",
                "On macOS 15 or later, choose Translate Page in the Command Bar. Apple identifies the language on this Mac. You can decline any language pack download. Installed packs use disk space and work offline.",
                el())]),
            Some("Use the translation icon or reopen Translate Page to change languages or show the original."),
        ))
        .child(group(
            Some("Data & Permissions"),
            grid(
                plan,
                across,
                [
                    autofill_link(&craft, section),
                    page(ph::PRIVACY, "Privacy & Security", "Secure connections, security keys and certificates.", "chrome://settings/privacy"),
                    page(ph::PERMISSIONS, "Site Permissions", "Camera, microphone, location, notifications and pop-ups.", "chrome://settings/content"),
                    page(ph::CLEAR, "Clear Browsing Data", "Delete cached files, cookies and history.", "chrome://settings/clearBrowserData"),
                ],
            ),
            None,
        ))
        .child(group(
            Some("Extensions & Engine"),
            grid(
                plan,
                across,
                [
                    page(ph::EXTENSIONS, "Extensions", "Inspect, turn off or remove installed extensions.", "chrome://extensions"),
                    page(ph::ADVANCED, "Full Chromium Settings", "Everything else the engine lets you change.", CHROMIUM_SETTINGS),
                ],
            ),
            Some(if model.private {
                "These pages open in a regular window of the same profile."
            } else {
                "Deep sub-pages open in a new tab for the profile backing your current space."
            }),
        ))
}

// --- About ----------------------------------------------------------------

fn update_status(cx: &mut Cx, craft: &Craft, model: &SettingsModel, host: &Rc<Host>) -> El {
    use super::secant_sidebar::update;
    use crate::state::UpdatePhase::*;
    let notice = model.update.as_ref();
    let (title, detail, command) = match notice.map(|n| n.phase) {
        None => (
            "Updates unavailable",
            "This build does not run the automatic updater.",
            None,
        ),
        Some(Idle) => (
            "Software updates",
            "Check for a newer version of Tangent.",
            Some(("Check for updates", "check")),
        ),
        Some(Checking) => (
            "Checking for updates…",
            "Looking for the latest version of Tangent.",
            None,
        ),
        Some(Installed) => (
            "Tangent updated",
            "The update was installed.",
            Some(("Check again", "check")),
        ),
        Some(UpToDate) => (
            "Tangent is up to date",
            "You have the latest version.",
            Some(("Check again", "check")),
        ),
        Some(Error) => (
            "Update failed",
            "Tangent couldn’t complete the update.",
            Some(("Try again", "check")),
        ),
        Some(Available) => (
            "Update available",
            "",
            Some(("Download update", "download")),
        ),
        Some(Downloading(_)) => ("Downloading update", "", None),
        Some(Preparing) => ("Preparing update", "You can keep browsing.", None),
        Some(Ready) => (
            "Update ready",
            "Restart now or install when you quit Tangent.",
            Some(("Restart now", "restart")),
        ),
        Some(Restarting) => ("Restarting to update…", "Finishing the update.", None),
        Some(WaitingForQuit) => (
            "Waiting for Tangent to quit",
            "Finish any quit prompts. If you cancelled, you can try again.",
            Some(("Retry quit", "retry-quit")),
        ),
        Some(QuitRequested) => (
            "Quit requested again",
            "If Tangent stays open, quit with ⌘Q to finish updating.",
            None,
        ),
        Some(RestartFailed) => (
            "Update interrupted",
            "Check for updates again to continue.",
            Some(("Check again", "check")),
        ),
    };
    let mut info = row_text(title, detail);
    let mut trailing = row().align(Align::Center).gap(8.);
    let mut bar = None;
    if let Some(n) = notice {
        if matches!(n.phase, Available | Downloading(_)) && !n.version.is_empty() {
            info = row_text(title, &format!("Tangent {}", n.version));
        }
        if let Downloading(value) = n.phase {
            if let Some(percent) = value {
                trailing =
                    trailing.child(text(format!("{percent}%")).weight(600.).ink(Ink::Primary));
            }
            bar = Some(update::progress(
                cx,
                "settings-update-progress",
                value,
                title,
            ));
        } else if n.phase == Preparing {
            bar = Some(update::progress(
                cx,
                "settings-update-progress",
                None,
                title,
            ));
        }
        if let Some((label, request)) = command {
            let enabled = !matches!(request, "check" | "download") || n.can_check;
            trailing = trailing.child(
                push_button(craft, Weight::Raised, 32., button_label(label))
                    .disabled(!enabled)
                    .cursor(if enabled {
                        Cursor::Pointer
                    } else {
                        Cursor::Default
                    })
                    .opacity(if enabled { 1. } else { 0.5 })
                    .key("settings-update-action")
                    .focusable()
                    .label(label)
                    .on_press(update::action(host, n, request)),
            );
        }
    }
    let status = column()
        .key("settings-update-status")
        .fill_width()
        .padding_xy(14., 12.)
        .gap(10.)
        .child(
            row()
                .fill_width()
                .align(Align::Center)
                .gap(12.)
                .child(info)
                .child(trailing),
        )
        .children(bar);
    let notes = link_row(
        craft,
        ph::ABOUT,
        "Release notes",
        "See what’s new in Tangent.",
        None,
        Mark::Out,
        update::notes(host),
    )
    .key("settings-update-notes")
    .focusable();
    group(Some("Updates"), rows(craft, 14., [status, notes]), None)
}

fn about_body(cx: &mut Cx, plan: &Plan, model: &SettingsModel, host: &Rc<Host>) -> El {
    let craft = page_craft(cx.theme());
    let roomy = plan.measure >= 520.0;
    let name = column()
        .grow()
        .min_width(0.0)
        .gap(if roomy { 5.0 } else { 3.0 })
        .child(super::brand::wordmark(if roomy { 34. } else { 24. }))
        .child(
            super::brand::copy(TAGLINE)
                .font_size(if roomy { 13.5 } else { 12.5 })
                .ink(Ink::Faint)
                .truncate(),
        );
    let identity = row()
        .fill_width()
        .padding(if roomy { 24.0 } else { 16.0 })
        .gap(if roomy { 22.0 } else { 14.0 })
        .align(Align::Center)
        .child(emblem(cx, if roomy { 84.0 } else { 52.0 }))
        .child(name)
        .child(version_pill(cx, &model.about, "settings-version-pill").focusable());

    let open_about = host.clone();
    let about_sheet = push_button(&craft, Weight::Quiet, 32.0, button_label("About Tangent…"))
        .key("settings-open-about")
        .label("Open About Tangent")
        .focusable()
        .on_press(move |_| open_about.request(RootRequest::OpenAbout));
    let report = rows(
        &craft,
        14.0,
        [
            setting_row(
                "Bug Report",
                "This build, its engines and the session's size, ready to paste.",
                diagnostics_button(cx, &model.about, "settings-copy-diagnostics").focusable(),
            ),
            setting_row(
                "About Tangent",
                "The compact sheet the Tangent menu opens.",
                about_sheet,
            ),
        ],
    );

    let session = format!(
        "{} · {} · {}",
        counted(model.spaces.len(), "space", "spaces"),
        counted(model.about.tab_count, "open tab", "open tabs"),
        counted(model.saved_tabs, "saved tab", "saved tabs")
    );
    column()
        .fill_width()
        .gap(GROUP_GAP)
        .child(rows(&craft, 14.0, [identity]))
        .child(update_status(cx, &craft, model, host))
        .child(pair(
            plan,
            group(
                Some("Build"),
                build_card(&craft, &model.about),
                Some(&session),
            ),
            group(Some("Diagnostics"), report, None),
        ))
}

/// The build as the About sheet's spec card states it, set in the page's
/// glass: its engines (and whether FairPlay is drawing the tab), its
/// renderer and the machine it runs on.
fn build_card(craft: &Craft, about: &AboutModel) -> El {
    let fairplay = row()
        .gap(6.0)
        .align(Align::Center)
        .role(Role::Group)
        .label(if about.webkit_active {
            "WebKit FairPlay is drawing this tab"
        } else {
            "WebKit FairPlay is ready"
        })
        .child(live_dot(craft, about.webkit_active))
        .child(fact_value("WebKit FairPlay"))
        .child(
            text(if about.webkit_active {
                "Active"
            } else {
                "Ready"
            })
            .font_size(12.5)
            .ink(Ink::Faint),
        );
    let engines = column()
        .gap(5.0)
        .align(Align::End)
        .child(fact_value(format!("Chromium {CHROMIUM_MAJOR}")))
        .child(fairplay);
    let machine = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let arch = format!("{} · {machine}", about.arch);
    let mono = Span {
        font: Some(Font::Mono),
        ..Span::new(arch.len() - machine.len()..arch.len())
    };
    rows(
        craft,
        14.0,
        [
            fact_row("Engines", engines),
            fact_row("Renderer", fact_value("Secant · Metal")),
            fact_row(
                "Architecture",
                rich_text(arch, vec![mono])
                    .font_size(12.5)
                    .weight(500.0)
                    .ink(Ink::Quiet),
            ),
        ],
    )
}

// --- The page -------------------------------------------------------------

/// The page's name at the head of its rail: the emblem, and the word while
/// the rail has room for it. Alone in its tab the page has no toolbar, so
/// this bare head moves the window as a title bar does.
fn rail_head(cx: &Cx, plan: &Plan, has_top_bar: bool) -> El {
    let head = row()
        .key("settings-rail-head")
        .fill_width()
        .height(RAIL_HEAD)
        .gap(9.0)
        .align(Align::Center);
    let head = if plan.compact {
        head.justify(Justify::Center).child(emblem(cx, 22.0))
    } else {
        head.padding_xy(8.0, 0.0).child(emblem(cx, 22.0)).child(
            text("Settings")
                .font_size(15.0)
                .weight(650.0)
                .letter_spacing(-0.2)
                .ink(Ink::Primary),
        )
    };
    if has_top_bar {
        head
    } else {
        head.window_drag()
    }
}

fn rail(
    cx: &Cx,
    craft: &Craft,
    plan: &Plan,
    has_top_bar: bool,
    active: SettingsSection,
    section: ModelHandle<SettingsSection>,
) -> El {
    let c = *craft;
    let compact = plan.compact;
    let item = |which: SettingsSection| {
        let on = which == active;
        let plate = on.then(|| {
            // Static inset plate (no layout-rect `.animate()` or `.shared()`):
            // stays locked to the rail when the browser sidebar opens/closes
            // and never jumps across section headings when switching sections.
            raised(el().key("plate").inset(0.0).radius(8.0).squircle(), craft).decorative()
        });
        let ink = if on { Ink::Primary } else { Ink::Quiet };
        let icon = which.rail_icon(ink).key("icon");
        let face = if compact {
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(icon)
        } else {
            row()
                .inset(0.0)
                .padding_xy(10.0, 0.0)
                .gap(10.0)
                .align(Align::Center)
                .child(icon)
                .child(
                    text(which.title())
                        .key("title")
                        .font_size(13.0)
                        .weight(500.0)
                        .ink(ink),
                )
        };
        let mut item = stack()
            .key(format!("settings-nav-{}", which.slug()))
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
            .focusable()
            .on_press(move |act| section.set(act, which));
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

    // A low window cuts the list off, so it scrolls.
    let side = if compact { 8.0 } else { 12.0 };
    let mut nav = column()
        .key("settings-rail-scroll")
        .fill_width()
        .grow()
        .min_height(0.0)
        .padding_sides([side, 0.0, side, 12.0])
        .scroll()
        .role(Role::TabList)
        .label("Settings sections");
    for (index, (heading, sections)) in SettingsSection::GROUPS.into_iter().enumerate() {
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
            // The room is the row's: a text box draws its line at its own corner.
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
                .shrink(0.0)
                .gap(2.0)
                .children(sections.iter().map(|&which| item(which))),
        );
    }

    // A shade of the plate, not a colour of its own: the space's gradient
    // and the desktop behind it show through the rail as through the page.
    column()
        .key("settings-rail")
        .width(plan.rail())
        .fill_height()
        .padding_sides([0.0, RAIL_TOP, 0.0, 0.0])
        .gap(if compact { 8.0 } else { 10.0 })
        .fill(rail_tint(c.dark))
        .hairline_sides([false, true, false, false], c.rule())
        .child(
            row()
                .fill_width()
                .padding_xy(side, 0.0)
                .child(rail_head(cx, plan, has_top_bar)),
        )
        .child(nav)
}

/// The rail's shade over the plate: darker on a dark space, a breath of
/// frost on a light one, never enough to hide the colour under it.
pub(super) fn rail_tint(dark: bool) -> Paint {
    if dark {
        Paint::black(0.12)
    } else {
        Paint::white(0.22)
    }
}

/// The page's corners: all four its own when it is the whole island, the
/// lower two under a split's bar.
pub(super) fn page_radii(has_top_bar: bool) -> [f32; 4] {
    if has_top_bar {
        [0.0, 0.0, PANEL_RADIUS, PANEL_RADIUS]
    } else {
        [PANEL_RADIUS; 4]
    }
}

/// Tangent Settings as a page: clear glass over its pane, with nothing
/// painted (and no press taken) anywhere else in the window, so the
/// sidebar beside it stays live.
pub(crate) fn element(
    cx: &mut Cx,
    model: &SettingsModel,
    host: &Rc<Host>,
    window_w: f32,
    window_h: f32,
) -> El {
    let craft = page_craft(cx.theme());
    let plan = Plan::of(model.island, window_w, window_h);
    let section = cx.model::<SettingsSection>();
    let active = *section.read(cx);

    // Each section scrolls from its own top; the header draws its rule only
    // while content has gone under it.
    let scroll_key = format!("settings-scroll-{}", active.slug());
    let under_header = cx.scroll_edges(&scroll_key).unwrap_or_default().before;
    let roomy = plan.two_up;
    let header = row()
        .key("settings-header")
        .fill_width()
        .justify(Justify::Center)
        .padding_sides([
            plan.gutter,
            if roomy { 26.0 } else { 20.0 },
            plan.gutter,
            if roomy { 20.0 } else { 14.0 },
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
            column()
                .width(plan.measure)
                .gap(5.0)
                .child(
                    text(active.title())
                        .font_size(if roomy { 27.0 } else { 22.0 })
                        .weight(660.0)
                        .letter_spacing(-0.4)
                        .ink(Ink::Primary),
                )
                .child(
                    text(active.subtitle(model.private))
                        .font_size(13.0)
                        .line_height(1.35)
                        .ink(Ink::Faint)
                        .wrap(),
                ),
        );
    // With no toolbar over it, the header's bare room moves the window too.
    let header = if model.has_top_bar {
        header
    } else {
        header.window_drag()
    };

    let body = match active {
        SettingsSection::General => general_body(cx, &plan, model, host),
        SettingsSection::Search => search_body(cx, &plan, model, host),
        SettingsSection::Spaces => spaces_body(cx, &plan, model, host),
        SettingsSection::Profiles => profiles_body(cx, &plan, model, host, section),
        SettingsSection::Shortcuts => shortcuts_body(cx, &plan),
        SettingsSection::Engines => engines_body(cx, &plan, model, host),
        SettingsSection::AdBlocker => adblocker_body(cx, &plan, model, host),
        SettingsSection::Autofill => autofill_body(cx, &plan, model, host),
        SettingsSection::Privacy => privacy_body(cx, &plan, model, host, section),
        SettingsSection::About => about_body(cx, &plan, model, host),
    };
    let scroll = column()
        .key(scroll_key.clone())
        .fill_width()
        .grow()
        .align(Align::Center)
        .padding_sides([plan.gutter, 4.0, plan.gutter, 40.0])
        .scroll()
        .child(
            column()
                .key("settings-measure")
                .width(plan.measure)
                .keeps_focus_inside()
                .child(body),
        );
    let detail = column()
        .grow()
        .min_width(0.0)
        .fill_height()
        .child(header)
        .child(scroll);

    let [x, y, width, height] = plan.rect;
    let radii = page_radii(model.has_top_bar);
    // The light along the page's own top edge; under a split's bar the bar
    // has that edge, and the page only its sides and foot.
    let rim = el()
        .key("rim")
        .inset(0.0)
        .radii(radii)
        .squircle()
        .border_place(BorderPlace::Inside)
        .decorative()
        .pass_through();
    let rim = if model.has_top_bar {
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
    // Alone in its tab there is no toolbar to hold: a quiet strip along the
    // top edge moves the window, over margin that has nothing to press.
    let drag = (!model.has_top_bar).then(|| {
        el().key(DRAG_STRIP_KEY)
            .left(0.0)
            .top(0.0)
            .right(0.0)
            .height(DRAG_STRIP)
            .window_drag()
    });
    let page = column()
        .key(PANEL)
        .left(x)
        .top(y)
        .size(width, height)
        .radii(radii)
        .squircle()
        .clip()
        // Clear: the underlay's glass plate, the space's gradient and grain
        // and the desktop behind them are the page's ground.
        .fill(Paint::Clear)
        .role(Role::Group)
        .label("Tangent Settings")
        .page_keys(scroll_key)
        .child(
            row()
                .grow()
                .fill_width()
                .child(rail(cx, &craft, &plan, model.has_top_bar, active, section))
                .child(detail),
        )
        .children(drag)
        .child(rim);

    // The stack paints and handles nothing: a press beside the page falls
    // to the sidebar under it. It must not be `pass_through`, which is
    // inherited and would take the pointer from the page.
    stack().fill_width().fill_height().child(page)
}

#[cfg(test)]
mod tests {
    use secant_kit::chrome::PALETTES;

    use secant_kit::chrome::page_plate;

    use super::super::secant_about::tests::{host, missed_by_tab, snapshot, themes};
    use super::*;
    use crate::state::CrashReports;

    /// A laptop's window with the sidebar pinned at its usual width, and a
    /// small one.
    const WINDOW: (f32, f32) = (1440.0, 900.0);
    const SMALL: (f32, f32) = (900.0, 700.0);
    const SIDEBAR: f32 = 220.0;

    /// The page island of `window` beside a sidebar `sidebar` wide, as
    /// [`SettingsModel::capture`] takes it.
    fn island(window: (f32, f32), sidebar: f32) -> [f32; 4] {
        let (left, top, right, bottom) =
            crate::state::island_edges(window.0, window.1, sidebar, 0.0);
        [left, top, right - left, bottom - top]
    }

    #[allow(clippy::too_many_arguments)]
    fn space(
        n: u128,
        name: &str,
        icon: &str,
        profile_key: &str,
        profile: &str,
        active: bool,
        tabs: usize,
        palette: usize,
    ) -> SettingsSpace {
        SettingsSpace {
            id: Uuid::from_u128(n),
            name: name.into(),
            icon: icon.into(),
            profile_key: profile_key.into(),
            profile_name: profile.into(),
            active,
            tab_count: tabs,
            theme: PALETTES[palette].spec(Appearance::Dark),
        }
    }

    const PERSONAL_KEY: &str = "33333333-3333-4333-8333-333333333333";
    const WORK_KEY: &str = "44444444-4444-4444-8444-444444444444";
    const SANDBOX_KEY: &str = "55555555-5555-4555-8555-555555555555";

    fn model() -> SettingsModel {
        SettingsModel {
            island: island(WINDOW, SIDEBAR),
            has_top_bar: false,
            visit: None,
            spaces: vec![
                space(
                    1,
                    "Work",
                    "phosphor:briefcase",
                    WORK_KEY,
                    "Studio",
                    true,
                    12,
                    0,
                ),
                space(2, "Personal", "🌿", PERSONAL_KEY, "Personal", false, 7, 2),
                space(
                    3,
                    "Reading",
                    "phosphor:book-open",
                    PERSONAL_KEY,
                    "Personal",
                    false,
                    1,
                    3,
                ),
            ],
            profiles: vec![
                SettingsProfile {
                    key: PERSONAL_KEY.into(),
                    name: "Personal".into(),
                    is_default: true,
                    active: false,
                    space_ids: vec![Uuid::from_u128(2), Uuid::from_u128(3)],
                },
                SettingsProfile {
                    key: WORK_KEY.into(),
                    name: "Studio".into(),
                    is_default: false,
                    active: true,
                    space_ids: vec![Uuid::from_u128(1)],
                },
                SettingsProfile {
                    key: SANDBOX_KEY.into(),
                    name: "Sandbox".into(),
                    is_default: false,
                    active: false,
                    space_ids: Vec::new(),
                },
            ],
            active_space_name: "Work".into(),
            active_profile_name: "Studio".into(),
            sidebar_collapsed: false,
            sidebar_autohide: false,
            sidebar_url_bar: false,
            front: FrontTab::Settings { beside: None },
            page_engine: PageEngine::Chromium,
            saved_tabs: 9,
            private: false,
            browser_settings: BrowserSettingsSnapshot::default(),
            update: None,
            about: AboutModel {
                channel: super::super::secant_about::Channel::Stable,
                version: "0.1.0".into(),
                build: None,
                arch: "Apple Silicon",
                webkit_active: false,
                space_count: 3,
                tab_count: 20,
            },
        }
    }

    /// A desktop for the window's glass to show: a soft, many-hued wallpaper
    /// (the About sheet's), pressed through as the real one is.
    fn desktop(dark: bool) -> El {
        let tone =
            |l: f32, h: f32| Paint::Raw(Oklch::new(if dark { l * 0.42 } else { l }, 0.07, h), 1.0);
        el().inset(0.0)
            .fill(
                Gradient::linear(130.0)
                    .stop(0.0, tone(0.80, 245.0))
                    .stop(0.55, tone(0.86, 60.0))
                    .stop(1.0, tone(0.74, 195.0)),
            )
            .pass_through()
    }

    /// The Settings tab in a split, beside `host` (front when `page_front`),
    /// in the right half of the island under its pane's bar.
    fn split(page_front: bool) -> SettingsModel {
        let [x, y, width, height] = island(WINDOW, SIDEBAR);
        let half = ((width - 8.0) / 2.0).floor();
        let front = if page_front {
            FrontTab::Page {
                host: "netflix.com".into(),
                web: true,
            }
        } else {
            FrontTab::Settings {
                beside: Some("netflix.com".into()),
            }
        };
        SettingsModel {
            island: [x + width - half, y + 40.0, half, height - 40.0],
            has_top_bar: true,
            front,
            ..model()
        }
    }

    /// The page in a window of `window` over what the window really is
    /// there: the desktop, the space's translucent frame over it, and the
    /// underlay's glass plate in the page's pane.
    fn page_in(spec: ThemeSpec, model: SettingsModel, window: (f32, f32)) -> (Ui, Rc<Host>) {
        let host = host();
        let view_host = host.clone();
        let dark = spec.appearance == Appearance::Dark;
        let mut ui = crate::frame::brand::ui(spec, move |cx| {
            // The frame and the plate are the window's, not things to press.
            let frame = el()
                .inset(0.0)
                .fill(frame_gradient(&*cx, if dark { 0.82 } else { 0.72 }))
                .pass_through();
            let [x, y, width, height] = Plan::of(model.island, window.0, window.1).rect;
            let plate = el()
                .left(x)
                .top(y)
                .size(width, height)
                .radii(page_radii(model.has_top_bar))
                .squircle()
                .fill(page_plate(&*cx))
                .pass_through();
            stack()
                .fill_width()
                .fill_height()
                .child(desktop(dark))
                .child(frame)
                .child(plate)
                .child(element(cx, &model, &view_host, window.0, window.1))
        });
        ui.frame_at(window.0, window.1, 10.0);
        (ui, host)
    }

    fn page(spec: ThemeSpec, model: SettingsModel) -> (Ui, Rc<Host>) {
        page_in(spec, model, WINDOW)
    }

    fn small() -> (Ui, Rc<Host>) {
        page_in(
            PALETTES[0].spec(Appearance::Dark),
            SettingsModel {
                island: island(SMALL, SIDEBAR),
                ..model()
            },
            SMALL,
        )
    }

    fn click(ui: &mut Ui, window: (f32, f32), x: f32, y: f32) {
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.settle(window.0, window.1, 1.0 / 60.0, 90);
    }

    fn press(ui: &mut Ui, label: &str) {
        let (x, y) = ui
            .find_label(label)
            .unwrap_or_else(|| panic!("no element labelled {label:?}"));
        click(ui, WINDOW, x, y);
    }

    fn press_key_in(ui: &mut Ui, window: (f32, f32), key: &str) {
        let [x, y, width, height] = ui
            .rect_of_key(key)
            .unwrap_or_else(|| panic!("no element keyed {key:?}"));
        click(ui, window, x + width / 2.0, y + height / 2.0);
    }

    fn press_key(ui: &mut Ui, key: &str) {
        press_key_in(ui, WINDOW, key);
    }

    /// Show `section` by its place on the rail.
    fn open_in(ui: &mut Ui, window: (f32, f32), section: SettingsSection) {
        press_key_in(ui, window, &format!("settings-nav-{}", section.slug()));
    }

    fn open(ui: &mut Ui, section: SettingsSection) {
        open_in(ui, WINDOW, section);
    }

    fn rect(ui: &Ui, key: &str) -> [f32; 4] {
        ui.rect_of_key(key)
            .unwrap_or_else(|| panic!("no element keyed {key:?}"))
    }

    /// Whether the tree holds an element labelled `label`, in view or not.
    fn labelled(ui: &Ui, label: &str) -> bool {
        ui.tree_json().to_string().contains(&format!("\"{label}\""))
    }

    #[test]
    fn replacement_keeps_profiles_without_changing_the_source() {
        let (mut old, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        let (mut new, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut old, SettingsSection::Profiles);
        assert!(carry_section(&old, &mut new));
        new.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 90);
        assert!(new.rect_of_key("settings-new-profile").is_some());
        open(&mut new, SettingsSection::General);
        assert!(new.rect_of_key("settings-new-profile").is_none());
        assert!(old.rect_of_key("settings-new-profile").is_some());
    }

    const SECTIONS: [SettingsSection; 10] = [
        SettingsSection::General,
        SettingsSection::Search,
        SettingsSection::Spaces,
        SettingsSection::Profiles,
        SettingsSection::Shortcuts,
        SettingsSection::Engines,
        SettingsSection::AdBlocker,
        SettingsSection::Autofill,
        SettingsSection::Privacy,
        SettingsSection::About,
    ];

    #[test]
    fn every_section_is_on_the_rail_once() {
        let listed: Vec<_> = SettingsSection::GROUPS
            .iter()
            .flat_map(|(_, sections)| sections.iter().copied())
            .collect();
        assert_eq!(listed, SECTIONS);
    }

    #[test]
    fn the_larger_search_icon_keeps_the_rail_aligned() {
        let (wide, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        let (narrow, _) = small();
        for ui in [&wide, &narrow] {
            let [x, _, w, h] = ui.rect_of_key_in("settings-nav-search", "icon").unwrap();
            let [left, _, width, _] = ui.rect_of_key_in("settings-nav-general", "icon").unwrap();
            assert_eq!([w, h], [18.0, 18.0]);
            assert_eq!(x + w / 2.0, left + width / 2.0);
        }
        let title_x = |row| wide.rect_of_key_in(row, "title").unwrap()[0];
        assert_eq!(
            title_x("settings-nav-search"),
            title_x("settings-nav-general")
        );
    }

    #[test]
    fn every_section_builds_clean_in_every_theme() {
        for (name, spec) in themes() {
            let (mut ui, _) = page(spec, model());
            assert_eq!(
                rect(&ui, PANEL),
                island(WINDOW, SIDEBAR),
                "{name}: the page is the island"
            );
            for section in SECTIONS {
                open(&mut ui, section);
                assert!(
                    ui.diagnostics().is_empty(),
                    "{name} {section:?}: {:?}",
                    ui.diagnostics()
                );
                assert!(
                    ui.rect_of_key(&format!("settings-scroll-{}", section.slug()))
                        .is_some(),
                    "{name}: {section:?} is shown"
                );
            }
        }
    }

    /// The plan is the island's: a full rail and two columns where there is
    /// room, the content held to its measure on a wide window, and an icon
    /// rail over one column on a narrow page.
    #[test]
    fn the_plan_follows_the_island() {
        let pinned = Plan::of(island(WINDOW, SIDEBAR), WINDOW.0, WINDOW.1);
        assert_eq!(
            pinned,
            Plan {
                rect: [220.0, 8.0, 1212.0, 884.0],
                compact: false,
                gutter: 44.0,
                measure: 904.0,
                two_up: true
            }
        );
        // The sidebar put away: the island is the window less its gutter.
        let hidden = Plan::of(island(WINDOW, 8.0), WINDOW.0, WINDOW.1);
        assert_eq!(
            (hidden.rect, hidden.measure, hidden.two_up),
            ([8.0, 8.0, 1424.0, 884.0], MEASURE_MAX, true)
        );
        let narrow = Plan::of(island(SMALL, SIDEBAR), SMALL.0, SMALL.1);
        assert_eq!(
            (
                narrow.compact,
                narrow.rail(),
                narrow.gutter,
                narrow.measure,
                narrow.two_up
            ),
            (true, RAIL_COMPACT, 28.0, 564.0, false)
        );
        // No island (a model made without a window): the window less its gutter.
        let bare = Plan::of([0.0; 4], 1000.0, 700.0);
        assert_eq!(bare.rect, [8.0, 8.0, 984.0, 684.0]);
        let tiny = Plan::of([0.0; 4], 200.0, 100.0);
        assert_eq!(tiny.rect, [8.0, 8.0, 320.0, 240.0]);
    }

    /// The page is the island and nothing else: a press beside it is not
    /// its own, so the sidebar there stays live. It is a tab, so nothing
    /// on it stands in for a toolbar or a close button.
    #[test]
    fn the_page_fills_the_island_and_leaves_the_sidebar_alone() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        assert_eq!(rect(&ui, PANEL), [220.0, 8.0, 1212.0, 884.0]);
        assert!(ui.rect_of_key(BACKDROP).is_none(), "a page has no scrim");
        assert!(
            ui.rect_of_key("settings-bar").is_none() && !labelled(&ui, "Close Settings"),
            "a tab has no modal bar"
        );
        assert_eq!(rect(&ui, "settings-rail")[2], RAIL_WIDTH);
        let head = rect(&ui, "settings-rail-head");
        assert!(
            head[1] >= 8.0 + DRAG_STRIP && head[0] >= 220.0,
            "the page's name heads its rail: {head:?}"
        );
        for (x, y) in [(110.0, 450.0), (110.0, 20.0), (4.0, 896.0), (1436.0, 450.0)] {
            ui.input(Input::PointerMove { x, y });
            assert!(
                !ui.input(Input::PointerDown { x, y }).yes(),
                "a press at {x},{y} is beside the page"
            );
            ui.input(Input::PointerUp { x, y });
            ui.frame(WINDOW.0, WINDOW.1, 1.0 / 60.0);
            assert!(
                host.take_requests().is_empty(),
                "a press beside the page asks for nothing"
            );
        }
        // A press on the page's bare glass is the page's, and asks nothing.
        let [x, y, width, height] = rect(&ui, "settings-rail");
        click(&mut ui, WINDOW, x + width / 2.0, y + height - 30.0);
        assert!(host.take_requests().is_empty());

        // Without an island the page takes the window less its gutter.
        let (ui, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            SettingsModel {
                island: [0.0; 4],
                ..model()
            },
            (1000.0, 700.0),
        );
        assert_eq!(rect(&ui, PANEL), [8.0, 8.0, 984.0, 684.0]);
    }

    /// Alone in its tab the page's top margin moves the window, and nothing
    /// that takes a press is under that margin; under a split's bar the
    /// bar does that, and the page declares no drag of its own.
    #[test]
    fn a_page_without_a_toolbar_moves_the_window_by_its_top() {
        let (ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        let [x, y, width, height] = rect(&ui, DRAG_STRIP_KEY);
        assert_eq!([x, y, width, height], [220.0, 8.0, 1212.0, DRAG_STRIP]);
        for at in [x + 30.0, x + width / 2.0, x + width - 30.0] {
            assert!(
                ui.window_drag_at(at, y + DRAG_STRIP / 2.0),
                "the strip moves the window at {at}"
            );
        }
        let [hx, hy, hw, hh] = rect(&ui, "settings-rail-head");
        assert!(
            ui.window_drag_at(hx + hw - 10.0, hy + hh / 2.0),
            "so does the rail's bare head"
        );
        let [nx, ny, nw, nh] = rect(&ui, "settings-nav-spaces");
        assert!(
            !ui.window_drag_at(nx + nw / 2.0, ny + nh / 2.0),
            "a rail item is pressed, not dragged"
        );
        for key in ["settings-nav-general", "settings-layout-pinned"] {
            assert!(
                rect(&ui, key)[1] >= y + DRAG_STRIP,
                "{key} is clear of the strip"
            );
        }

        let (ui, _) = page(PALETTES[0].spec(Appearance::Dark), split(false));
        assert!(
            ui.rect_of_key(DRAG_STRIP_KEY).is_none(),
            "a split's bar moves the window"
        );
        let [hx, hy, hw, hh] = rect(&ui, "settings-rail-head");
        assert!(!ui.window_drag_at(hx + hw - 10.0, hy + hh / 2.0));
        assert_eq!(rect(&ui, PANEL), split(false).island);
    }

    /// With the sidebar put away the page is as wide as the window, and its
    /// content keeps to its measure in the middle of the room.
    #[test]
    fn the_page_widens_when_the_sidebar_goes() {
        let hidden = SettingsModel {
            island: island(WINDOW, 8.0),
            sidebar_collapsed: true,
            ..model()
        };
        let (ui, _) = page(PALETTES[0].spec(Appearance::Dark), hidden);
        assert_eq!(rect(&ui, PANEL), [8.0, 8.0, 1424.0, 884.0]);
        let [x, _, width, _] = rect(&ui, "settings-measure");
        assert_eq!(width, MEASURE_MAX);
        let room = (8.0 + RAIL_WIDTH, 8.0 + 1424.0);
        assert!(
            (x - room.0 - (room.1 - x - width)).abs() <= 1.0,
            "the measure is centred beside the rail"
        );
    }

    /// On a laptop's window the sections are set two across and need no
    /// scrolling: General ends above the fold, and every shortcut is on
    /// the one screen.
    #[test]
    fn a_wide_page_sets_its_groups_two_across() {
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        let fold = 8.0 + 884.0;
        let (controls, jumps) = (
            rect(&ui, "settings-general-controls"),
            rect(&ui, "settings-general-jumps"),
        );
        assert_eq!(
            controls[1], jumps[1],
            "the controls and the jumps share a line"
        );
        assert!(jumps[0] >= controls[0] + controls[2], "side by side");
        assert!((controls[2] - jumps[2]).abs() <= 0.5, "in equal columns");
        assert!(
            controls[1] + controls[3] < fold && jumps[1] + jumps[3] < fold,
            "General ends above the fold: {controls:?} {jumps:?}"
        );
        let (pinned, autohide) = (
            rect(&ui, "settings-layout-pinned"),
            rect(&ui, "settings-layout-autohide"),
        );
        assert!(
            pinned[2] > 400.0 && (pinned[2] - autohide[2]).abs() <= 0.5,
            "the layout cards take the width: {pinned:?}"
        );

        open(&mut ui, SettingsSection::Shortcuts);
        let key = |ui: &Ui, group: &str| rect(ui, &format!("settings-keys-{group}"));
        let (navigation, tabs, spaces, chrome) = (
            key(&ui, "navigation"),
            key(&ui, "tabssplits"),
            key(&ui, "spaces"),
            key(&ui, "chrome"),
        );
        assert_eq!(
            navigation[1], tabs[1],
            "Navigation and Tabs & Splits head the two columns"
        );
        assert!(tabs[0] > navigation[0] && chrome[0] == navigation[0] && spaces[0] == tabs[0]);
        for group in [navigation, tabs, spaces, chrome] {
            assert!(
                group[1] + group[3] < fold,
                "every shortcut is on the one screen: {group:?}"
            );
        }

        open(&mut ui, SettingsSection::Engines);
        let (chromium, webkit) = (
            rect(&ui, "settings-engine-chromium"),
            rect(&ui, "settings-engine-webkit"),
        );
        assert!(
            chromium[1] == webkit[1] && chromium[3] == webkit[3] && webkit[0] > chromium[0],
            "the engines stand side by side, the same height"
        );

        open(&mut ui, SettingsSection::Spaces);
        let card = |ui: &Ui, n: u128| rect(ui, &format!("settings-space-{}", Uuid::from_u128(n)));
        let (first, second, third) = (card(&ui, 1), card(&ui, 2), card(&ui, 3));
        assert!(
            first[1] == second[1]
                && second[0] > first[0]
                && third[1] > first[1]
                && third[0] == first[0],
            "spaces are a grid of two"
        );
        assert!(
            (first[2] - third[2]).abs() <= 0.5,
            "a lone last card keeps the width of the rest"
        );
    }

    /// A narrow page keeps every section: the rail folds to its icons, the
    /// groups go one under another, and nothing leaves the page.
    #[test]
    fn a_narrow_page_folds_its_rail_and_stacks_its_groups() {
        let (mut ui, host) = small();
        let panel = rect(&ui, PANEL);
        assert_eq!(panel, island(SMALL, SIDEBAR));
        assert_eq!(rect(&ui, "settings-rail")[2], RAIL_COMPACT);
        let (controls, jumps) = (
            rect(&ui, "settings-general-controls"),
            rect(&ui, "settings-general-jumps"),
        );
        assert!(
            controls[0] == jumps[0] && jumps[1] > controls[1] + controls[3] - 0.5,
            "the jumps go under the controls"
        );
        for section in SECTIONS {
            open_in(&mut ui, SMALL, section);
            assert!(
                ui.diagnostics().is_empty(),
                "{section:?}: {:?}",
                ui.diagnostics()
            );
            let [x, _, width, _] = rect(&ui, "settings-measure");
            assert!(
                x >= panel[0] + RAIL_COMPACT && x + width <= panel[0] + panel[2],
                "{section:?} keeps inside the page: {x} {width}"
            );
        }
        assert!(host.take_requests().is_empty());
    }

    /// The layout cards choose the sidebar's mode and show the sidebar; the
    /// switch puts it away and brings it back.
    #[test]
    fn the_sidebar_controls_ask_for_the_real_toggles() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        press(&mut ui, "Pinned sidebar");
        assert!(
            host.take_requests().is_empty(),
            "the layout already chosen asks for nothing"
        );
        press(&mut ui, "Auto-Hide sidebar");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::ToggleSidebarAutoHide]
        ));
        press_key(&mut ui, "settings-switch-show-sidebar");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::ToggleSidebar)]
        ));

        let hidden = SettingsModel {
            sidebar_collapsed: true,
            sidebar_autohide: true,
            ..model()
        };
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), hidden);
        press(&mut ui, "Pinned sidebar");
        assert!(matches!(
            host.take_requests()[..],
            [
                RootRequest::ToggleSidebarAutoHide,
                RootRequest::Command(Command::ToggleSidebar)
            ]
        ));
    }

    #[test]
    fn the_url_bar_mode_cards_ask_for_the_real_toggle() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        press(&mut ui, "Top Bar URL bar");
        assert!(host.take_requests().is_empty(), "already in Top Bar mode");
        press(&mut ui, "Sidebar URL bar");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::ToggleUrlBarPlacement)]
        ));

        let in_sidebar = SettingsModel {
            sidebar_url_bar: true,
            ..model()
        };
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), in_sidebar);
        press(&mut ui, "Sidebar URL bar");
        assert!(
            host.take_requests().is_empty(),
            "already in Sidebar URL Bar mode"
        );
        press(&mut ui, "Top Bar URL bar");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::ToggleUrlBarPlacement)]
        ));
    }

    /// The theme picker and the jumps open over the page, which is a tab
    /// and stays where it is.
    #[test]
    fn every_archive_choice_is_a_press_away_by_pointer_and_keyboard() {
        let choices = [
            ("12", "12 hours"),
            ("24", "24 hours"),
            ("168", "7 days"),
            ("720", "30 days"),
            ("0", "Never"),
        ];
        let on = |hours: i32| SettingsModel {
            browser_settings: BrowserSettingsSnapshot {
                archive_after_hours: hours,
                ..Default::default()
            },
            island: island(SMALL, SIDEBAR),
            ..model()
        };
        let asked = |value: &str| {
            vec![RootRequest::BrowserSettingAction {
                key: "archive_after_hours".into(),
                value: value.into(),
            }]
        };
        for (value, label) in choices {
            let current = if value == "12" { 24 } else { 12 };
            let (mut ui, host) = page_in(PALETTES[0].spec(Appearance::Dark), on(current), SMALL);
            let key = format!("settings-archive-{value}");
            assert!(ui.focus_key(&key), "{label} takes the keyboard focus");
            ui.settle(SMALL.0, SMALL.1, 1.0 / 60.0, 90);
            let [x, _, width, _] = ui.rect_of_key(&key).unwrap();
            let [left, _, page, _] = island(SMALL, SIDEBAR);
            assert!(x >= left && x + width <= left + page, "{label} is cut off");
            press_key_in(&mut ui, SMALL, &key);
            assert_eq!(host.take_requests(), asked(value));
            for _ in 0..200 {
                ui.input(Input::KeyDown {
                    key: secant::Key::Tab,
                    modifiers: secant::Modifiers::NONE,
                    repeat: false,
                });
                ui.settle(SMALL.0, SMALL.1, 1.0 / 60.0, 4);
                if ui.focused_key() == Some(&key) {
                    break;
                }
            }
            assert_eq!(ui.focused_key(), Some(key.as_str()), "Tab reaches {label}");
            ui.input(Input::KeyDown {
                key: secant::Key::Enter,
                modifiers: secant::Modifiers::NONE,
                repeat: false,
            });
            ui.input(Input::KeyUp {
                key: secant::Key::Enter,
                modifiers: secant::Modifiers::NONE,
            });
            ui.settle(SMALL.0, SMALL.1, 1.0 / 60.0, 4);
            assert_eq!(host.take_requests(), asked(value));
        }
    }

    /// The smallest window there is, and one more with the sidebar dragged wide.
    const LEAST: (f32, f32) = (600.0, 400.0);
    /// About the narrowest that sets two groups side by side, beside a
    /// sidebar 200 wide: their columns are narrower than in [`SMALL`].
    const TWO_UP: (f32, f32) = (1200.0, 800.0);

    #[test]
    fn no_choice_is_cut_off_in_the_smallest_window() {
        for sidebar in [SIDEBAR, 300.0] {
            let place = island(LEAST, sidebar);
            let model = SettingsModel {
                island: place,
                ..model()
            };
            let (mut ui, _) = page_in(PALETTES[0].spec(Appearance::Dark), model, LEAST);
            for (section, group, choices) in [
                (
                    SettingsSection::General,
                    "settings-startup",
                    &["restore", "landing"][..],
                ),
                (
                    SettingsSection::General,
                    "settings-archive",
                    &["12", "24", "168", "720", "0"],
                ),
                (
                    SettingsSection::General,
                    "settings-zoom",
                    &["75", "90", "100", "110", "125", "150"],
                ),
                (
                    SettingsSection::Privacy,
                    "settings-doh-mode",
                    &["automatic", "secure", "off"],
                ),
                (
                    SettingsSection::AdBlocker,
                    "settings-adblock-theme",
                    &["auto", "light", "dark"],
                ),
                (
                    SettingsSection::AdBlocker,
                    "settings-adblock-media-size",
                    &["25", "50", "100", "250", "500"],
                ),
            ] {
                ui.provide(section);
                ui.settle(LEAST.0, LEAST.1, 1.0 / 60.0, 90);
                for choice in choices {
                    let key = format!("{group}-{choice}");
                    assert!(ui.focus_key(&key), "{key} takes the keyboard focus");
                    ui.settle(LEAST.0, LEAST.1, 1.0 / 60.0, 90);
                    let [x, y, width, height] = ui.rect_of_key(&key).unwrap();
                    assert!(
                        x >= place[0] && x + width <= place[0] + place[2] - 20.0,
                        "{key} is cut off beside a sidebar of {sidebar}"
                    );
                    assert!(
                        y >= place[1] && y + height <= place[1] + place[3],
                        "{key} is out of sight"
                    );
                }
            }
        }
    }

    /// Beside a control that takes the room, a description must not be set one
    /// letter to a line.
    #[test]
    fn no_description_is_squeezed_in_any_window() {
        const SENSIBLE: f64 = 75.0;
        let mut private = model();
        private.private = true;
        let mut busy = model();
        busy.browser_settings.adblock.cloud_storage_supported = true;
        busy.browser_settings.adblock.update_outcome = "failed".into();
        busy.browser_settings.download_dir =
            "/Volumes/A long disk name/Downloads from the browser".into();
        busy.browser_settings.dns_over_https_mode = "secure".into();
        busy.browser_settings.dns_over_https_templates = "https://dns.quad9.net/dns-query".into();
        assert!(Plan::of(island(TWO_UP, 200.0), TWO_UP.0, TWO_UP.1).two_up);
        let mut squeezed = Vec::new();
        for (window, sidebar) in [
            (LEAST, SIDEBAR),
            (LEAST, 300.0),
            (SMALL, SIDEBAR),
            ((1100.0, 733.0), 184.0),
            ((1100.0, 733.0), 8.0),
            (TWO_UP, 200.0),
            (WINDOW, SIDEBAR),
        ] {
            for model in [model(), private.clone(), busy.clone()] {
                let (mut ui, _) = page_in(
                    PALETTES[0].spec(Appearance::Dark),
                    SettingsModel {
                        island: island(window, sidebar),
                        ..model
                    },
                    window,
                );
                for section in SECTIONS {
                    ui.provide(section);
                    ui.settle(window.0, window.1, 1.0 / 60.0, 90);
                    let tree = ui.tree_json();
                    let texts: Vec<_> = tree["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|node| node["text"].is_string())
                        .collect();
                    assert!(texts.len() > 5, "{section:?} is read");
                    for node in texts {
                        let (width, height) = (
                            node["rect"][2].as_f64().unwrap(),
                            node["rect"][3].as_f64().unwrap(),
                        );
                        // More than one line, and none of them has room.
                        if height > 30.0 && width < SENSIBLE {
                            squeezed.push(format!(
                                "{window:?} beside {sidebar}, {section:?}: {width} x {height} {}",
                                node["text"]
                            ));
                        }
                    }
                }
            }
        }
        assert!(squeezed.is_empty(), "{}", squeezed.join("\n"));
    }

    /// A title stays in its column: never over its switch or into the count
    /// beside it.
    #[test]
    fn no_text_leaves_its_place_in_any_window() {
        let mut full = model();
        full.browser_settings.adblock.filter_lists =
            ["ads", "privacy", "malware", "multipurpose", "social"]
                .map(|group| crate::state::AdblockFilterList {
                    key: group.into(),
                    title: group.into(),
                    group: group.into(),
                    ..Default::default()
                })
                .into();
        full.browser_settings.dns_over_https_mode = "secure".into();
        full.browser_settings.dns_over_https_templates = "https://dns.quad9.net/dns-query".into();
        let mut wrong = Vec::new();
        for (window, sidebar) in [
            (LEAST, SIDEBAR),
            (LEAST, 300.0),
            (SMALL, SIDEBAR),
            (TWO_UP, 200.0),
            (WINDOW, SIDEBAR),
        ] {
            let (mut ui, _) = page_in(
                PALETTES[0].spec(Appearance::Dark),
                SettingsModel {
                    island: island(window, sidebar),
                    ..full.clone()
                },
                window,
            );
            for section in SECTIONS {
                ui.provide(section);
                ui.settle(window.0, window.1, 1.0 / 60.0, 90);
                let tree = ui.tree_json();
                let nodes = tree["nodes"].as_array().unwrap();
                let place = |node: &serde_json::Value| {
                    std::array::from_fn::<f64, 4, _>(|i| node["rect"][i].as_f64().unwrap())
                };
                let boxes: std::collections::HashMap<_, _> = nodes
                    .iter()
                    .map(|node| (node["path"].as_str().unwrap(), place(node)))
                    .collect();
                let [page_x, _, page, _] = rect(&ui, PANEL).map(f64::from);
                let mut before: Option<(&serde_json::Value, [f64; 4])> = None;
                for node in nodes.iter().filter(|node| node["text"].is_string()) {
                    let [x, y, width, height] = place(node);
                    let parent = node["path"].as_str().unwrap().rsplit_once('/').unwrap().0;
                    let [left, _, room, _] = boxes[parent];
                    if node["spills"] == true || x < left - 1.0 || x + width > left + room + 1.0 {
                        wrong.push(format!(
                            "{window:?} beside {sidebar}, {section:?}: {} leaves its column",
                            node["text"]
                        ));
                    }
                    if x < page_x || x + width > page_x + page - 10.0 {
                        wrong.push(format!(
                            "{window:?} beside {sidebar}, {section:?}: {} leaves the page",
                            node["text"]
                        ));
                    }
                    if let Some((other, [ox, oy, owidth, oheight])) = before
                        && x < ox + owidth - 1.0
                        && ox < x + width - 1.0
                        && y < oy + oheight - 1.0
                        && oy < y + height - 1.0
                    {
                        wrong.push(format!(
                            "{window:?} beside {sidebar}, {section:?}: {} runs into {}",
                            other["text"], node["text"]
                        ));
                    }
                    before = Some((node, [x, y, width, height]));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// What the pointer can press Tab reaches, in every section and with every
    /// control that shows only after a press or for some people.
    #[test]
    fn tab_reaches_every_control_of_every_section() {
        let mut full = model();
        let settings = &mut full.browser_settings;
        settings.crash_reports = Some(CrashReports::default());
        settings.safe_browsing = Some(true);
        settings.dns_over_https_mode = "secure".into();
        settings.dns_over_https_templates = "https://dns.example/query".into();
        settings.webkit_origins = vec!["https://video.example".into()];
        settings
            .search_engines
            .push(crate::state::SearchEngineOption {
                id: "custom:1".into(),
                name: "Wiki".into(),
                keyword: "wiki".into(),
                url_hint: "wiki.example".into(),
                is_default: false,
                is_custom: true,
            });
        let adblock = &mut settings.adblock;
        adblock.cloud_storage_supported = true;
        adblock.cname_uncloak_supported = true;
        adblock.ui_accent_custom = true;
        adblock.no_large_media = true;
        adblock.trusted_sites = vec!["trusted.example".into()];
        adblock.filter_lists.push(crate::state::AdblockFilterList {
            key: "https://lists.example/own.txt".into(),
            title: "Own list".into(),
            group: "custom".into(),
            enabled: true,
            is_custom: true,
            ..adblock.filter_lists[0].clone()
        });
        let mut missed = Vec::new();
        for (window, compact) in [(WINDOW, false), (LEAST, true)] {
            let model = SettingsModel {
                island: island(window, SIDEBAR),
                ..full.clone()
            };
            let (mut ui, _) = page_in(PALETTES[0].spec(Appearance::Dark), model, window);
            for section in SettingsSection::GROUPS
                .into_iter()
                .flat_map(|(_, sections)| sections.iter().copied())
            {
                open_in(&mut ui, window, section);
                missed.extend(
                    missed_by_tab(&mut ui, window)
                        .into_iter()
                        .map(|control| format!("{section:?}, compact {compact}: {control}")),
                );
                if section == SettingsSection::AdBlocker && ui.focus_key("settings-adblock-reset") {
                    ui.input(Input::KeyDown {
                        key: secant::Key::Enter,
                        modifiers: secant::Modifiers::NONE,
                        repeat: false,
                    });
                    ui.input(Input::KeyUp {
                        key: secant::Key::Enter,
                        modifiers: secant::Modifiers::NONE,
                    });
                    ui.settle(window.0, window.1, 1.0 / 60.0, 30);
                    assert!(ui.rect_of_key("settings-adblock-reset-confirm").is_some());
                    missed.extend(
                        missed_by_tab(&mut ui, window)
                            .into_iter()
                            .map(|control| format!("Reset, compact {compact}: {control}")),
                    );
                }
            }
        }
        assert!(missed.is_empty(), "{missed:#?}");
    }

    /// A low window scrolls to its last sections.
    #[test]
    fn every_section_can_be_reached_in_a_low_window() {
        for window in [LEAST, (1200.0, 400.0)] {
            let place = island(window, SIDEBAR);
            let (mut ui, _) = page_in(
                PALETTES[0].spec(Appearance::Dark),
                SettingsModel {
                    island: place,
                    ..model()
                },
                window,
            );
            let foot = place[1] + place[3];
            let inside = |ui: &Ui| {
                let [_, y, _, height] = rect(ui, "settings-nav-about");
                y >= place[1] && y + height <= foot
            };
            assert!(!inside(&ui), "{window:?} is low enough to try it");
            let [x, y, ..] = rect(&ui, "settings-nav-general");
            for _ in 0..10 {
                ui.input(Input::Scroll {
                    x: x + 10.0,
                    y: y + 10.0,
                    dx: 0.0,
                    dy: -1.0,
                    precise: false,
                    phase: ScrollPhase::Wheel,
                });
                ui.settle(window.0, window.1, 1.0 / 60.0, 30);
            }
            assert!(
                inside(&ui),
                "{window:?}: {:?}",
                rect(&ui, "settings-nav-about")
            );
            press_key_in(&mut ui, window, "settings-nav-about");
            assert_eq!(*ui.read::<SettingsSection>(), SettingsSection::About);
            assert_eq!(
                rect(&ui, "settings-rail-head")[1],
                place[1] + RAIL_TOP,
                "the emblem stays"
            );
        }
        // With room for all of them it holds still.
        let (ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        assert_eq!(ui.scroll_state("settings-rail-scroll").unwrap().max, 0.0);
    }

    /// Chromium hands the keyboard over only to a field whose key says it is
    /// one of Settings'.
    #[test]
    fn every_field_in_settings_takes_the_keyboard() {
        let mut full = model();
        full.browser_settings.dns_over_https_mode = "secure".into();
        full.browser_settings.dns_over_https_templates = "https://dns.quad9.net/dns-query".into();
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), full);
        let mut found = Vec::new();
        for section in SECTIONS {
            open(&mut ui, section);
            for opener in ["Add Search Engine", "New Profile"] {
                if labelled(&ui, opener) {
                    press(&mut ui, opener);
                    ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
                }
            }
            let tree = ui.tree_json();
            for node in tree["nodes"].as_array().unwrap() {
                if node["role"].as_str().is_some_and(|role| {
                    role.to_lowercase().contains("field") || role.to_lowercase().contains("input")
                }) {
                    let key = node["path"].as_str().unwrap().rsplit('/').next().unwrap();
                    assert!(key.starts_with(PROFILE_FIELD_PREFIX), "{section:?}: {key}");
                    found.push(key.to_string());
                }
            }
        }
        // Three of a new search engine, a new profile, a WebKit site, three of
        // the ad blocker, the DNS server and the two proxies.
        assert_eq!(found.len(), 11, "{found:?}");
    }

    #[test]
    fn the_page_says_how_a_list_update_ended() {
        const NOW: i64 = 1_766_480_000;
        let status = |outcome: &str, finished: i64, updated: i64, is_updating: bool| {
            let ab = crate::state::AdblockSettingsSnapshot {
                update_outcome: outcome.into(),
                update_finished: finished,
                lists_updated: updated,
                is_updating,
                ..Default::default()
            };
            let (line, left) = filter_list_status(&ab, NOW);
            (line, left.unwrap_or(0))
        };
        let is = |line: &str, left: i64| (line.to_string(), left);
        assert_eq!(
            status("", 0, 0, false),
            is("Filter lists not updated yet", 0)
        );
        assert_eq!(
            status("", 0, NOW - 7205, false),
            is("Last updated 2 hours ago", 3595)
        );
        assert_eq!(
            status("failed", NOW - 9000, NOW - 7205, true),
            is("Updating filter lists…", 0)
        );
        assert_eq!(
            status("updated", NOW - 10, NOW - 11, false),
            is("Filter lists updated", 50)
        );
        assert_eq!(
            status("current", NOW, NOW - 7205, false),
            is("Already up to date", 60)
        );
        // Then it says since when, and a failure stands until something changes.
        assert_eq!(
            status("updated", NOW - 60, NOW - 61, false),
            is("Last updated 1 minute ago", 59)
        );
        assert_eq!(
            status("current", NOW - 60, NOW - 5, false),
            is("Last updated just now", 55)
        );
        assert_eq!(
            status("failed", NOW - 9000, 0, false),
            is("Couldn’t update some lists. Check your connection.", 0)
        );
    }

    /// Nothing moves while the lists update, and the button waits.
    #[test]
    fn the_update_button_waits_and_keeps_its_place() {
        let shown = |is_updating: bool| {
            let mut m = model();
            m.island = island((1100.0, 733.0), 184.0);
            m.browser_settings.adblock.is_updating = is_updating;
            let (mut ui, host) = page_in(PALETTES[0].spec(Appearance::Dark), m, (1100.0, 733.0));
            ui.provide(SettingsSection::AdBlocker);
            ui.settle(1100.0, 733.0, 1.0 / 60.0, 90);
            (ui, host)
        };
        let ((mut rest, rest_host), (mut busy, busy_host)) = (shown(false), shown(true));
        for key in [
            "settings-adblock-update-lists",
            "settings-adblock-toggle-collapseBlocked",
        ] {
            assert_eq!(rect(&rest, key), rect(&busy, key), "{key} stays put");
        }
        assert!(labelled(&busy, "Updating filter lists…"));
        let (sent, waits) = (
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_update_lists".into(),
                value: "true".into(),
            }],
            vec![],
        );
        for (ui, host, expected, focuses) in [
            (&mut rest, rest_host, sent, true),
            (&mut busy, busy_host, waits, false),
        ] {
            press_key_in(ui, (1100.0, 733.0), "settings-adblock-update-lists");
            assert_eq!(host.take_requests(), expected);
            assert_eq!(ui.focus_key("settings-adblock-update-lists"), focuses);
        }
    }

    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn filter_list_pngs() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            for (size, window, sidebar) in [
                ("usual", TWO_UP, 200.0),
                ("least", LEAST, SIDEBAR),
                ("tight", LEAST, 300.0),
            ] {
                for (state, outcome, is_updating) in [
                    ("rest", "", false),
                    ("busy", "", true),
                    ("failed", "failed", false),
                ] {
                    let mut m = model();
                    m.island = island(window, sidebar);
                    m.browser_settings.adblock.update_outcome = outcome.into();
                    m.browser_settings.adblock.is_updating = is_updating;
                    m.browser_settings.adblock.lists_updated = 1_766_480_000;
                    let (mut ui, _) = page_in(spec, m, window);
                    ui.provide(SettingsSection::AdBlocker);
                    ui.settle(window.0, window.1, 1.0 / 60.0, 90);
                    if state == "failed" && size == "usual" {
                        assert!(ui.focus_key("settings-adblock-media-size-50"));
                        ui.settle(window.0, window.1, 1.0 / 60.0, 90);
                    }
                    snapshot(
                        &mut gpu,
                        &ui,
                        window,
                        &format!("lists-{size}-{state}-{name}"),
                    );
                }
            }
        }
    }

    /// Chromium writes the times as numbers with a fraction.
    #[test]
    fn list_times_arrive_as_chromium_writes_them() {
        let ab: crate::state::AdblockSettingsSnapshot = serde_json::from_str(
            r#"{"update_outcome":"current","update_finished":1766480000.0,"lists_updated":0}"#,
        )
        .unwrap();
        assert_eq!(
            (
                ab.update_outcome.as_str(),
                ab.update_finished,
                ab.lists_updated
            ),
            ("current", 1_766_480_000, 0)
        );
    }

    #[test]
    #[ignore = "Set TANGENT_SECANT_PNG_DIR to inspect the archive setting"]
    fn archive_setting_pngs() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            let small = SettingsModel {
                browser_settings: BrowserSettingsSnapshot {
                    archive_after_hours: 12,
                    ..Default::default()
                },
                island: island(SMALL, SIDEBAR),
                ..model()
            };
            let (mut ui, _) = page_in(spec, small, SMALL);
            assert!(ui.focus_key("settings-archive-24"));
            ui.settle(SMALL.0, SMALL.1, 1.0 / 60.0, 90);
            snapshot(&mut gpu, &ui, SMALL, &format!("archive-setting-{name}"));
            for (width, sidebar) in [("least", SIDEBAR), ("tight", 300.0)] {
                let least = SettingsModel {
                    island: island(LEAST, sidebar),
                    ..model()
                };
                let (mut ui, _) = page_in(
                    themes().find(|(other, _)| *other == name).unwrap().1,
                    least,
                    LEAST,
                );
                assert!(ui.focus_key("settings-archive-0"));
                ui.settle(LEAST.0, LEAST.1, 1.0 / 60.0, 90);
                snapshot(
                    &mut gpu,
                    &ui,
                    LEAST,
                    &format!("archive-setting-{width}-{name}"),
                );
            }
        }
    }

    #[test]
    fn general_links_open_over_the_page() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        press(&mut ui, "Customize Space Theme");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::OpenThemePicker]
        ));
        press(&mut ui, "Tangent Account");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "tangent_account".into(),
                value: String::new(),
            }]
        );
        press(&mut ui, "Spaces Overview");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::OpenLibrary(LibrarySection::Spaces)]
        ));
        press(&mut ui, "Downloads & Media");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::Downloads)]
        ));
        press(&mut ui, "History");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::History)]
        ));
    }

    #[test]
    fn another_browser_is_imported_from_the_general_page() {
        const KEY: &str = IMPORT_ROW;
        let sides = [(WINDOW, SIDEBAR), (SMALL, SIDEBAR), ((520., 700.), 8.)];
        for (window, sidebar) in sides {
            for private in [false, true] {
                let shown = SettingsModel {
                    island: island(window, sidebar),
                    private,
                    ..model()
                };
                let (mut ui, host) = page_in(PALETTES[0].spec(Appearance::Dark), shown, window);
                for _ in 0..12 {
                    let y = ui.rect_of_key(KEY).map_or(f32::MAX, |r| r[1] + r[3]);
                    if y < window.1 - 40. {
                        break;
                    }
                    ui.input(Input::Scroll {
                        x: window.0 - 60.,
                        y: window.1 / 2.,
                        dx: 0.,
                        dy: -160.,
                        precise: true,
                        phase: secant::ScrollPhase::Wheel,
                    });
                    ui.settle(window.0, window.1, 1. / 60., 60);
                }
                let [x, _, width, _] = rect(&ui, KEY);
                assert!(x >= 0. && x + width <= window.0, "{window:?}");
                assert!(labelled(&ui, "Import from Another Browser"));
                press_key_in(&mut ui, window, KEY);
                let asked = host.take_requests();
                if private {
                    assert!(asked.is_empty(), "{asked:?}");
                } else {
                    assert_eq!(asked, vec![RootRequest::ImportFromBrowser]);
                }
            }
        }
    }

    #[test]
    fn spaces_switch_create_and_retheme() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Spaces);
        press(&mut ui, "Switch to Personal");
        assert!(
            matches!(host.take_requests()[..], [RootRequest::SwitchSpace(id)] if id == Uuid::from_u128(2)),
            "switching keeps the tab"
        );
        press(&mut ui, "New Space");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::Command(Command::NewSpace)]
        ));
        press(&mut ui, "Customize Space Theme");
        assert!(matches!(
            host.take_requests()[..],
            [RootRequest::OpenThemePicker]
        ));
    }

    #[test]
    fn an_incognito_window_has_no_space_to_add_or_theme() {
        let (mut ui, _) = page(
            PALETTES[0].spec(Appearance::Dark),
            SettingsModel {
                private: true,
                ..model()
            },
        );
        for section in [SettingsSection::Spaces, SettingsSection::General] {
            open(&mut ui, section);
            assert!(ui.rect_of_key("settings-new-space").is_none());
            assert!(ui.rect_of_key("settings-open-theme").is_none());
        }
        assert!(labelled(
            &ui,
            "An Incognito window always has its own look."
        ));
    }

    /// The catalog's spaces are listed for an Incognito window too, but it can
    /// show only its own, so none of the others offers "Switch to".
    #[test]
    fn an_incognito_window_offers_its_own_space_and_every_profile() {
        use crate::frame::{behaviour_gate::sidebar_seed, test_frame};
        use crate::state::{BROWSER, ProfileOption};
        let (_frame, state) = test_frame::mount(sidebar_seed);
        BROWSER.with_borrow_mut(|browser| {
            browser.profiles = [
                (WORK_KEY, "Studio"),
                (PERSONAL_KEY, "Personal"),
                (SANDBOX_KEY, "Sandbox"),
            ]
            .map(|(key, name)| ProfileOption {
                key: key.into(),
                name: name.into(),
            })
            .into();
            for space in &mut browser.spaces {
                space.profile_id = WORK_KEY.into();
            }
            browser.spaces[0].profile_id = PERSONAL_KEY.into();
        });
        let everywhere = BROWSER.with_borrow(|browser| browser.spaces.len());
        let regular = SettingsModel::capture(&state.borrow());
        assert_eq!(regular.spaces.len(), everywhere);
        assert!(!regular.private);

        state
            .borrow_mut()
            .install_incognito_seal(Uuid::from_u128(0xACE));
        state.borrow_mut().browser_settings.profile_key = PERSONAL_KEY.into();
        let private = SettingsModel::capture(&state.borrow());
        assert!(private.private);
        assert_eq!(private.about.space_count, 1);
        assert!(
            matches!(&private.spaces[..], [space] if space.active && space.name == "Incognito" && space.profile_name == "Personal")
        );
        assert_eq!(
            (
                private.active_space_name.as_str(),
                private.active_profile_name.as_str()
            ),
            ("Incognito", "Personal")
        );
        let assigned = |model: &SettingsModel| {
            model
                .profiles
                .iter()
                .map(|profile| profile.space_ids.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(assigned(&private), assigned(&regular));

        let (mut ui, host) = page(
            PALETTES[0].spec(Appearance::Dark),
            SettingsModel {
                island: island(WINDOW, SIDEBAR),
                has_top_bar: false,
                ..private
            },
        );
        for section in [SettingsSection::Spaces, SettingsSection::Profiles] {
            open(&mut ui, section);
            let tree = ui.tree_json();
            for node in tree["nodes"].as_array().unwrap() {
                let label = node["label"].as_str().unwrap_or_default();
                assert!(
                    !label.starts_with("Switch to") && !label.starts_with("Assign"),
                    "{label} is offered in {}",
                    section.title()
                );
            }
        }
        // A profile with spaces isn't offered for deletion for want of them here.
        assert!(labelled(&ui, "Delete Sandbox"));
        assert!(!labelled(&ui, "Delete Studio") && !labelled(&ui, "Delete Personal"));
        assert!(host.take_requests().is_empty());
    }

    #[test]
    fn the_space_shown_is_no_button() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        for section in [SettingsSection::Spaces, SettingsSection::Profiles] {
            open(&mut ui, section);
            assert!(!labelled(&ui, "Switch to Work"));
            assert!(labelled(&ui, "Switch to Personal"));
        }
        open(&mut ui, SettingsSection::Spaces);
        press(&mut ui, "Work, active");
        assert!(host.take_requests().is_empty());
    }

    #[test]
    fn profiles_create_rename_delete_and_rebind() {
        let mut settings = model();
        // The last-used profile can have no spaces and may be deleted.
        for profile in &mut settings.profiles {
            profile.is_default = profile.name == "Sandbox";
        }
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), settings);
        open(&mut ui, SettingsSection::Profiles);

        // Create a profile via inline creator
        press(&mut ui, "New Profile");
        ui.input(Input::Commit {
            text: "Studio".into(),
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 2);
        press(&mut ui, "Create Profile");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::ProfileAction(ProfileActionRequest::Create { name })] if name == "Studio"
        ));

        // Rename an existing profile via inline editor (focus_key selects all text for instant replacement)
        press(&mut ui, "Rename Studio");
        ui.input(Input::Commit {
            text: "Client Work".into(),
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 2);
        press(&mut ui, "Save name");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::ProfileAction(ProfileActionRequest::Rename { profile_key, name })]
                if profile_key == WORK_KEY && name == "Client Work"
        ));

        // Escape cancels inline profile creation without sending a request
        press(&mut ui, "New Profile");
        assert!(ui.rect_of_key("settings-profile-creator").is_some());
        ui.input(Input::KeyDown {
            key: Key::Escape,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 2);
        assert!(ui.rect_of_key("settings-profile-creator").is_none());
        assert!(host.take_requests().is_empty());

        // Delete the unused last-used profile
        press(&mut ui, "Delete Sandbox");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::ProfileAction(ProfileActionRequest::Delete { profile_key })] if profile_key == SANDBOX_KEY
        ));

        // Rebind a space to another profile
        press(&mut ui, "Assign Work to Personal");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::ProfileAction(ProfileActionRequest::SetSpaceProfile { space_id, profile_key })]
                if *space_id == Uuid::from_u128(1) && profile_key == PERSONAL_KEY
        ));
    }

    /// The WebKit & Engines section manages profile-wide Always Open in WebKit
    /// origins and performance settings (never a disabled per-tab switcher).
    #[test]
    fn the_engine_cards_follow_the_engine_command() {
        let mut m = model();
        m.browser_settings.webkit_origins = vec!["https://open.spotify.com".into()];
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), m);
        open(&mut ui, SettingsSection::Engines);

        // Quick-add emits add_webkit_origin
        press_key(&mut ui, "settings-webkit-quick-netflix.com");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::BrowserSettingAction { key, value }]
                if key == "add_webkit_origin" && value == "https://www.netflix.com"
        ));

        // Remove emits remove_webkit_origin
        press_key(&mut ui, "settings-webkit-remove-open.spotify.com");
        assert!(matches!(
            &host.take_requests()[..],
            [RootRequest::BrowserSettingAction { key, value }]
                if key == "remove_webkit_origin" && value == "https://open.spotify.com"
        ));
    }

    #[derive(Clone, Default)]
    struct Changed(u32);

    /// The page over a model the test can change, as the host does; then it
    /// bumps [`Changed`].
    fn live(
        section: SettingsSection,
        model: SettingsModel,
        window: (f32, f32),
    ) -> (Ui, Rc<Host>, Rc<std::cell::RefCell<SettingsModel>>) {
        let (host, model) = (host(), Rc::new(std::cell::RefCell::new(model)));
        let (view_host, view_model) = (host.clone(), model.clone());
        let mut ui = crate::frame::brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
            let _ = cx.read::<Changed>();
            element(cx, &view_model.borrow(), &view_host, window.0, window.1)
        });
        ui.provide(section);
        ui.settle(window.0, window.1, 1.0 / 60.0, 30);
        (ui, host, model)
    }

    fn strike(ui: &mut Ui, key: secant::Key) {
        ui.input(Input::KeyDown {
            key,
            modifiers: secant::Modifiers::NONE,
            repeat: false,
        });
        ui.input(Input::KeyUp {
            key,
            modifiers: secant::Modifiers::NONE,
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
    }

    fn write(ui: &mut Ui, field: &str, words: &str) {
        assert!(ui.focus_key(field), "{field}");
        ui.input(Input::Commit { text: words.into() });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 4);
    }

    /// With nothing typed "Add Site" takes neither the keyboard nor a press.
    /// Every button that waits for a field is disabled until the field has
    /// something for it.
    #[test]
    fn a_button_that_waits_for_a_field_is_disabled_until_then() {
        use SettingsSection as S;
        for (section, opener, button, field, words) in [
            (
                S::Engines,
                "",
                "settings-webkit-add-site",
                WEBKIT_ORIGIN_FIELD_KEY,
                "one.test",
            ),
            (
                S::AdBlocker,
                "",
                "settings-adblock-import-list-btn",
                ADBLOCK_IMPORT_LIST_KEY,
                "https://one.test/a.txt",
            ),
            (
                S::AdBlocker,
                "",
                "settings-adblock-add-trusted-site",
                ADBLOCK_TRUSTED_SITE_KEY,
                "one.test",
            ),
            (
                S::Profiles,
                "settings-new-profile",
                "settings-profile-create-submit",
                NEW_PROFILE_FIELD_KEY,
                "Work",
            ),
        ] {
            let (mut ui, host, _) = live(section, model(), WINDOW);
            if !opener.is_empty() {
                assert!(ui.focus_key(opener));
                strike(&mut ui, secant::Key::Enter);
                assert_eq!(ui.focused_key(), Some(field));
            }
            let node = |ui: &Ui| {
                ui.tree_json()["nodes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|node| node["path"].as_str().unwrap().ends_with(button))
                    .unwrap()
                    .clone()
            };
            assert_eq!(node(&ui)["disabled"], true, "{button}");
            assert!(!ui.focus_key(button), "{button} takes no focus");
            ui.focus_key(field);
            press_key(&mut ui, button);
            assert!(host.take_requests().iter().all(|request| !matches!(request, RootRequest::BrowserSettingAction { key, .. } if key != "adblock_refresh")));
            write(&mut ui, field, words);
            assert_ne!(node(&ui)["disabled"], true, "{button} has something to do");
            assert!(ui.focus_key(button), "{button}");
        }
    }

    /// The keyboard stays where the work is: in the field after its button,
    /// on the neighbour of a row or a suggestion that went away.
    #[test]
    fn the_keyboard_goes_on_from_what_an_addition_or_a_removal_takes_away() {
        let site = |name: &str| format!("https://{name}.test");
        let mut m = model();
        m.browser_settings.webkit_origins = vec![site("a"), site("b"), site("c")];
        let (mut ui, host, model) = live(SettingsSection::Engines, m, WINDOW);
        let set = |ui: &mut Ui, sites: &[&str]| {
            model.borrow_mut().browser_settings.webkit_origins = sites
                .iter()
                .map(|name| {
                    if name.contains('.') {
                        format!("https://{name}")
                    } else {
                        site(name)
                    }
                })
                .collect();
            ui.update::<Changed>(|changed| changed.0 += 1);
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
        };
        for (button, left, goes_to) in [
            (
                "settings-webkit-remove-b.test",
                &["a", "c"][..],
                "settings-webkit-remove-c.test",
            ),
            (
                "settings-webkit-remove-c.test",
                &["a"],
                "settings-webkit-remove-a.test",
            ),
            (
                "settings-webkit-remove-a.test",
                &[],
                WEBKIT_ORIGIN_FIELD_KEY,
            ),
            (
                "settings-webkit-quick-netflix.com",
                &["www.netflix.com"],
                "settings-webkit-quick-tv.apple.com",
            ),
        ] {
            assert!(ui.focus_key(button), "{button}");
            strike(&mut ui, secant::Key::Enter);
            assert_eq!(host.take_requests().len(), 1, "{button}");
            assert_eq!(ui.focused_key(), Some(button), "nothing has changed yet");
            set(&mut ui, left);
            assert_eq!(ui.focused_key(), Some(goes_to), "after {button}");
        }
        write(&mut ui, WEBKIT_ORIGIN_FIELD_KEY, "d.test");
        assert!(ui.focus_key("settings-webkit-add-site"));
        strike(&mut ui, secant::Key::Enter);
        assert_eq!(host.take_requests().len(), 1);
        assert_eq!(ui.focused_key(), Some(WEBKIT_ORIGIN_FIELD_KEY));
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());

        // The same rule in the ad blocker's list, whose rows are named.
        let mut m = self::model();
        m.browser_settings.adblock.trusted_sites = vec!["a.test".into(), "b.test".into()];
        let (mut ui, _, model) = live(SettingsSection::AdBlocker, m, WINDOW);
        for (button, left, goes_to) in [
            (
                "settings-adblock-trusted-remove-a.test",
                vec!["b.test".to_string()],
                "settings-adblock-trusted-remove-b.test",
            ),
            (
                "settings-adblock-trusted-remove-b.test",
                vec![],
                ADBLOCK_TRUSTED_SITE_KEY,
            ),
        ] {
            assert!(ui.focus_key(button), "{button}");
            model.borrow_mut().browser_settings.adblock.trusted_sites = left;
            ui.update::<Changed>(|changed| changed.0 += 1);
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
            assert_eq!(ui.focused_key(), Some(goes_to), "after {button}");
        }
    }

    /// A small form that closes hands the keyboard to what opened it.
    #[test]
    fn a_form_that_closes_gives_the_keyboard_back_to_its_opener() {
        use SettingsSection as S;
        let rename = format!("settings-profile-rename-{WORK_KEY}");
        let cancel_rename = format!("settings-profile-cancel-{WORK_KEY}");
        for (section, opener, first, close) in [
            (
                S::Search,
                "settings-add-search-engine",
                NEW_ENGINE_NAME_KEY,
                "settings-search-engine-cancel",
            ),
            (
                S::Profiles,
                "settings-new-profile",
                NEW_PROFILE_FIELD_KEY,
                "settings-profile-create-cancel",
            ),
            (
                S::Profiles,
                &rename,
                RENAME_PROFILE_FIELD_KEY,
                &cancel_rename,
            ),
            (
                S::AdBlocker,
                "settings-adblock-reset",
                "settings-adblock-reset-cancel",
                "settings-adblock-reset-cancel",
            ),
        ] {
            let (mut ui, ..) = live(section, model(), WINDOW);
            assert!(ui.focus_key(opener), "{opener}");
            strike(&mut ui, secant::Key::Enter);
            assert_eq!(ui.focused_key(), Some(first));
            assert!(ui.focus_key(close), "{close}");
            strike(&mut ui, secant::Key::Enter);
            assert_eq!(ui.focused_key(), Some(opener));
            if first != close {
                strike(&mut ui, secant::Key::Enter);
                strike(&mut ui, secant::Key::Escape);
                assert_eq!(ui.focused_key(), Some(opener), "Escape in the field");
            }
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        }
    }

    /// Shortcuts has nothing to focus, so in a low window the keyboard scrolls
    /// the page to reach its lower rows.
    #[test]
    fn the_keyboard_scrolls_every_section_in_a_low_window() {
        let window = (1000.0, 500.0);
        let low = || SettingsModel {
            island: island(window, SIDEBAR),
            ..model()
        };
        for section in SECTIONS {
            let (mut ui, ..) = live(section, low(), window);
            let area = format!("settings-scroll-{}", section.slug());
            let max = ui.scroll_state(&area).unwrap().max;
            if max == 0.0 {
                continue;
            }
            assert!(ui.focus_key(&format!("settings-nav-{}", section.slug())));
            let mut at = |key: secant::Key| {
                ui.input(Input::KeyDown {
                    key,
                    modifiers: secant::Modifiers::NONE,
                    repeat: false,
                });
                ui.settle(window.0, window.1, 1.0 / 60.0, 240);
                ui.scroll_state(&area).unwrap().offset
            };
            let line = at(secant::Key::Down);
            assert!(line > 0.0, "{section:?}");
            assert!(at(secant::Key::PageDown) > line || line >= max - 1.0);
            assert!((at(secant::Key::End) - max).abs() < 1.0);
            assert!(at(secant::Key::Up) < max);
            assert!(at(secant::Key::Home) < 1.0);
        }
        assert!(
            live(SettingsSection::Shortcuts, low(), window)
                .0
                .scroll_state("settings-scroll-shortcuts")
                .unwrap()
                .max
                > 100.0
        );
    }

    /// The page shows the command table's own keys, and no row for a
    /// command the table does not bind.
    #[test]
    fn shortcuts_are_read_from_the_command_table() {
        assert_eq!(Chord::glyphs(Command::ToggleSidebar).as_deref(), Some("⌘S"));
        assert_eq!(
            Chord::bound(Command::Downloads).expect("bound").caps,
            ["⇧", "⌘", "J"]
        );
        assert_eq!(Chord::digits("⌃1").caps, ["⌃", "1 – 9"]);
        assert_eq!(
            Chord::bound(Command::NextTab).expect("bound").caps,
            ["⌃", "tab"],
            "Tab's cap is lettered"
        );
        assert_eq!(
            Chord::glyphs(Command::CopyCurrentUrl).as_deref(),
            Some("⇧⌘C")
        );
        assert!(
            bound(Command::NewSpace).is_none(),
            "an unbound command gets no row"
        );
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Shortcuts);
        for label in [
            "Toggle Sidebar, ⌘S",
            "Switch URL Bar Placement, ⇧⌘D",
            "Copy Current URL, ⇧⌘C",
            "Show History, ⌘Y",
            "Switch to Space 1 – 9, ⌃1 – 9",
            "New Tab, ⌘T",
        ] {
            assert!(labelled(&ui, label), "no shortcut row {label:?}");
        }
    }

    fn scroll_settings(ui: &mut Ui, dy: f32) {
        ui.input(Input::Scroll {
            x: 800.0,
            y: 450.0,
            dx: 0.0,
            dy,
            precise: true,
            phase: ScrollPhase::Wheel,
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 90);
    }

    #[test]
    fn autofill_uses_the_same_commands_as_the_palette() {
        use crate::commands::SavedData;
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Autofill);
        for (title, kind) in [
            ("Saved Passwords", SavedData::Passwords),
            ("Saved Addresses", SavedData::Addresses),
            ("Payment Methods", SavedData::Payments),
        ] {
            press(&mut ui, title);
            assert_eq!(
                host.take_requests(),
                vec![RootRequest::Command(Command::SavedData(kind))]
            );
        }
        for key in [
            "offer_save_passwords",
            "autofill_addresses",
            "autofill_payments",
        ] {
            press_key(&mut ui, &format!("settings-toggle-{key}"));
            assert!(
                matches!(&host.take_requests()[..], [RootRequest::BrowserSettingAction { key: actual, .. }] if actual == key)
            );
        }
    }

    #[test]
    fn privacy_cards_open_chromiums_pages() {
        assert!(
            !is_tangent_settings_url(CHROMIUM_SETTINGS),
            "Chromium's settings must not open this page again"
        );
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Privacy);
        scroll_settings(&mut ui, -2400.0);
        for (label, url) in [
            ("Privacy & Security", "chrome://settings/privacy"),
            ("Site Permissions", "chrome://settings/content"),
            ("Clear Browsing Data", "chrome://settings/clearBrowserData"),
            ("Extensions", "chrome://extensions"),
            ("Full Chromium Settings", CHROMIUM_SETTINGS),
        ] {
            press(&mut ui, label);
            assert!(
                matches!(&host.take_requests()[..], [RootRequest::NavigateChromeUrl(opened)] if opened == url),
                "{label}"
            );
        }
    }

    #[test]
    fn about_keeps_the_updater_when_the_sidebar_notice_is_dismissed() {
        use crate::state::{UpdateNotice, UpdatePhase::*};
        let spec = PALETTES[0].spec(Appearance::Dark);
        for phase in [
            None,
            Some(Idle),
            Some(Checking),
            Some(UpToDate),
            Some(Error),
            Some(Available),
            Some(Downloading(None)),
            Some(Downloading(Some(47))),
            Some(Preparing),
            Some(Ready),
            Some(Restarting),
            Some(WaitingForQuit),
            Some(QuitRequested),
            Some(RestartFailed),
            Some(Installed),
        ] {
            let update = phase.map(|phase| UpdateNotice {
                phase,
                build: "42".into(),
                version: "1.2.0".into(),
                automatic_downloads: Some(true),
                sidebar_visible: false,
                can_check: true,
            });
            let (mut ui, _) = page(spec, SettingsModel { update, ..model() });
            open(&mut ui, SettingsSection::About);
            assert!(ui.rect_of_key("settings-update-status").is_some());
            assert!(ui.rect_of_key("brand-wordmark").is_some());
            assert!(ui.find_label("Release notes").is_some());
            assert_eq!(
                ui.rect_of_key("settings-update-progress").is_some(),
                matches!(phase, Some(Downloading(_) | Preparing))
            );
            assert_eq!(
                ui.rect_of_key("settings-update-action").is_some(),
                matches!(
                    phase,
                    Some(
                        Idle | Error
                            | UpToDate
                            | Available
                            | Ready
                            | WaitingForQuit
                            | RestartFailed
                            | Installed
                    )
                )
            );
            if phase == Some(Ready) {
                assert!(ui.find_label("Restart now").is_some());
            }
        }
    }

    #[test]
    fn about_busy_sparkle_disables_only_checks_and_downloads() {
        use super::super::{HostBridge, test_frame};
        use crate::state::{UpdateNotice, UpdatePhase::*};
        for phase in [
            Idle,
            UpToDate,
            Installed,
            Error,
            Available,
            RestartFailed,
            Ready,
            WaitingForQuit,
        ] {
            let (_, state) = test_frame::mount(|_| {});
            let host = Host::new(state.clone(), HostBridge::for_window(state));
            let update = Some(UpdateNotice {
                phase,
                build: "12".into(),
                version: "1.2".into(),
                automatic_downloads: Some(true),
                sidebar_visible: false,
                can_check: false,
            });
            let m = SettingsModel { update, ..model() };
            let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
                let craft = page_craft(cx.theme());
                update_status(cx, &craft, &m, &host)
            });
            ui.frame_at(520., 220., 0.);
            let enabled = matches!(phase, Ready | WaitingForQuit);
            assert_eq!(ui.focus_key("settings-update-action"), enabled, "{phase:?}");
            assert!(ui.focus_key("settings-update-notes"));
            test_frame::take_events();
            press_key_in(&mut ui, (520., 220.), "settings-update-action");
            let events = test_frame::take_events();
            assert_eq!(!events.is_empty(), enabled, "{phase:?} {events:?}");
            assert_eq!(ui.cursor() == Cursor::Pointer, enabled);
        }
    }

    #[test]
    fn about_sends_the_displayed_operation_for_the_offered_build() {
        use super::super::{HostBridge, test_frame};
        use crate::state::{UpdateNotice, UpdatePhase::*};
        for (phase, build, action) in [
            (Idle, "", "check"),
            (Error, "", "check"),
            (Installed, "12", "check"),
            (UpToDate, "", "check"),
            (Available, "12", "download"),
            (Ready, "12", "restart"),
            (WaitingForQuit, "12", "retry-quit"),
            (RestartFailed, "12", "check"),
        ] {
            let (_, state) = test_frame::mount(|_| {});
            let host = Host::new(state.clone(), HostBridge::for_window(state));
            let update = Some(UpdateNotice {
                phase,
                build: build.into(),
                version: "1.2.0".into(),
                automatic_downloads: Some(true),
                sidebar_visible: false,
                can_check: true,
            });
            let m = SettingsModel { update, ..model() };
            let mut ui = Ui::new(PALETTES[0].spec(Appearance::Light), move |cx| {
                let craft = page_craft(cx.theme());
                update_status(cx, &craft, &m, &host)
            });
            ui.frame_at(520., 220., 0.);
            test_frame::take_events();
            press_key_in(&mut ui, (520., 220.), "settings-update-action");
            assert_eq!(
                test_frame::take_events(),
                [format!(
                    r#"{{"type":"update_notice","build":"{build}","action":"{action}"}}"#
                )]
            );
            ui.blur();
            for expected in ["settings-update-action", "settings-update-notes"] {
                ui.input(Input::KeyDown {
                    key: Key::Tab,
                    modifiers: Modifiers::NONE,
                    repeat: false,
                });
                ui.frame_at(520., 220., ui.now() + 0.1);
                assert_eq!(ui.focused_key(), Some(expected));
            }
            ui.input(Input::KeyDown {
                key: Key::Char(' '),
                modifiers: Modifiers::NONE,
                repeat: false,
            });
            ui.frame_at(520., 220., ui.now() + 0.1);
            assert_eq!(
                test_frame::take_events(),
                [
                    r#"{"type":"navigate","target":"new_tab","input":"https://tangent.place/release-notes/"}"#
                ]
            );
        }
    }

    #[test]
    #[ignore = "Set TANGENT_SECANT_PNG_DIR to inspect the update section"]
    fn about_update_pngs() {
        use crate::state::{UpdateNotice, UpdatePhase::*};
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (phase, name) in [
            (Available, "available"),
            (Downloading(Some(47)), "progress"),
            (Ready, "ready"),
        ] {
            let update = Some(UpdateNotice {
                phase,
                build: "42".into(),
                version: "1.2.0".into(),
                automatic_downloads: Some(true),
                sidebar_visible: false,
                can_check: true,
            });
            let (mut ui, _) = page_in(
                PALETTES[0].spec(Appearance::Dark),
                SettingsModel {
                    update,
                    island: island(SMALL, SIDEBAR),
                    ..model()
                },
                SMALL,
            );
            open_in(&mut ui, SMALL, SettingsSection::About);
            snapshot(&mut gpu, &ui, SMALL, &format!("about-update-{name}"));
        }
    }

    #[test]
    fn about_copies_and_opens_the_sheet() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::About);
        press(&mut ui, "Copy version");
        assert_eq!(
            super::super::pasteboard::read(),
            Some(model().about.summary())
        );
        assert!(
            ui.rect_of_key_in("settings-version-pill", "copied")
                .is_some(),
            "the pill confirms"
        );
        press(&mut ui, "Copy Diagnostics");
        assert_eq!(
            super::super::pasteboard::read(),
            Some(model().about.diagnostics())
        );
        press(&mut ui, "Open About Tangent");
        assert!(matches!(host.take_requests()[..], [RootRequest::OpenAbout]));
    }

    #[test]
    fn a_host_is_named_without_its_scheme_or_path() {
        assert_eq!(
            host_of("https://www.netflix.com/watch/1?t=2"),
            "netflix.com"
        );
        assert_eq!(host_of("chrome://settings/privacy"), "settings");
        assert_eq!(host_of("example.org"), "example.org");
    }

    #[test]
    fn search_section_switches_default_engine_and_toggles_suggestions() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Search);
        press(&mut ui, "Use Kagi as default search engine");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "default_search_engine".into(),
                value: "curated:kagi".into()
            }]
        );
        press_key(&mut ui, "settings-toggle-search_suggest_enabled");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "search_suggest_enabled".into(),
                value: "true".into()
            }]
        );
    }

    /// Scrolls `key` to the middle of the page, then presses it.
    fn press_key_in_view(ui: &mut Ui, key: &str) {
        let [_, y, ..] = rect(ui, key);
        scroll_settings(ui, 400.0 - y);
        press_key(ui, key);
    }

    /// The address rows keep the card's margins: their fields start where the
    /// presets do, and their buttons end where the switches do.
    #[test]
    fn address_rows_line_up_with_the_other_rows() {
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Privacy);
        press_key_in_view(&mut ui, "settings-doh-mode-secure");
        let rect = |key: &str| {
            ui.rect_of_key(key)
                .unwrap_or_else(|| panic!("no element keyed {key:?}"))
        };
        let [left, ..] = rect("settings-doh-preset-Cloudflare");
        let [x, _, width, _] = rect("settings-toggle-https_only_mode");
        let mut above = 0.0;
        for row in [
            "settings-doh-template",
            "settings-proxy-components",
            "settings-proxy-extensions",
        ] {
            let [field, ..] = rect(&address_field_key(row));
            let [save, top, wide, tall] = rect(&format!("{row}-save"));
            // The field's own padding is ten points.
            assert_eq!(field - 10.0, left, "{row}");
            assert_eq!(save + wide, x + width, "{row}");
            assert!(top - above > 60.0, "{row} keeps its distance");
            above = top + tall;
        }
    }

    #[test]
    fn privacy_toggles_emit_browser_setting_actions() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Privacy);
        // Sensible privacy defaults start ON, so toggling turns them OFF.
        press_key(&mut ui, "settings-toggle-https_only_mode");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "https_only_mode".into(),
                value: "false".into()
            }]
        );
        press_key(&mut ui, "settings-toggle-block_third_party_cookies");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "block_third_party_cookies".into(),
                value: "false".into()
            }]
        );
        for key in [
            "global_privacy_control",
            "fingerprinting_protection",
            "strip_tracking_params",
            "block_privacy_sandbox",
            "webrtc_prevent_local_ip_leak",
            "webkit_content_blocking",
        ] {
            press_key(&mut ui, &format!("settings-toggle-{key}"));
            assert_eq!(
                host.take_requests(),
                vec![RootRequest::BrowserSettingAction {
                    key: key.into(),
                    value: "false".into()
                }]
            );
        }
    }

    /// Custom without a server isn't a mode: Chromium would find no website.
    #[test]
    fn secure_dns_says_what_is_in_force_until_a_server_is_picked() {
        const QUAD9: &str = "https://dns.quad9.net/dns-query";
        let sent = |key: &str, value: &str| {
            vec![RootRequest::BrowserSettingAction {
                key: key.into(),
                value: value.into(),
            }]
        };
        let dns = |mode: &str, server: &str| {
            let mut m = model();
            m.browser_settings.dns_over_https_mode = mode.into();
            m.browser_settings.dns_over_https_templates = server.into();
            let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), m);
            open(&mut ui, SettingsSection::Privacy);
            (ui, host)
        };
        let servers = |ui: &Ui| ui.rect_of_key("settings-doh-servers").is_some();
        let says = |ui: &Ui, words: &str| ui.tree_json().to_string().contains(words);

        for (mode, line) in [
            ("automatic", "Until then, Automatic stays on."),
            ("off", "Until then, Secure DNS stays off."),
        ] {
            let (mut ui, host) = dns(mode, "");
            assert!(!servers(&ui), "{mode}");
            press_key_in_view(&mut ui, "settings-doh-mode-secure");
            assert!(host.take_requests().is_empty(), "nothing is stored yet");
            assert!(servers(&ui) && says(&ui, line), "{mode}");
            // The choice in force closes the servers again.
            press_key_in_view(&mut ui, &format!("settings-doh-mode-{mode}"));
            assert_eq!(host.take_requests(), sent("dns_over_https_mode", mode));
            assert!(!servers(&ui), "{mode}");

            press_key_in_view(&mut ui, "settings-doh-mode-secure");
            press_key_in_view(&mut ui, "settings-doh-preset-Quad9");
            assert_eq!(host.take_requests(), sent(DNS_SERVERS, QUAD9));
        }

        let (mut ui, host) = dns("secure", QUAD9);
        assert!(servers(&ui));
        press_key_in_view(&mut ui, "settings-doh-template-clear");
        assert_eq!(host.take_requests(), sent(DNS_SERVERS, ""));
    }

    #[test]
    fn a_locked_or_refused_dns_server_says_so() {
        let mut m = model();
        m.browser_settings.dns_over_https_mode = "off".into();
        m.browser_settings.dns_over_https_locked = true;
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), m);
        open(&mut ui, SettingsSection::Privacy);
        press_key_in_view(&mut ui, "settings-doh-mode-secure");
        assert!(ui.tree_json().to_string().contains("they decide this"));
        assert!(host.take_requests().is_empty());
        assert!(ui.rect_of_key("settings-doh-servers").is_none());

        let mut m = model();
        m.browser_settings.dns_over_https_refused = "dns.example".into();
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), m);
        open(&mut ui, SettingsSection::Privacy);
        press_key_in_view(&mut ui, "settings-doh-mode-secure");
        assert!(
            ui.rect_of_key("settings-doh-refused").is_none(),
            "not before it is typed here"
        );
        press_key_in_view(&mut ui, &address_field_key("settings-doh-template"));
        ui.input(Input::Commit {
            text: "dns.example".into(),
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 2);
        press_key_in_view(&mut ui, "settings-doh-template-save");
        assert!(
            matches!(&host.take_requests()[..], [RootRequest::BrowserSettingAction { key, value }] if key == DNS_SERVERS && value == "dns.example")
        );
        assert!(
            ui.rect_of_key("settings-doh-refused").is_some(),
            "what was typed stays, with the reason"
        );
    }

    #[test]
    fn safe_browsing_is_a_switch_unless_something_else_decides() {
        const SWITCH: &str = "settings-toggle-safe_browsing";
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Privacy);
        assert!(
            ui.rect_of_key(SWITCH).is_none(),
            "a build with no server to ask has no switch"
        );
        let shown = ui.tree_json().to_string();
        assert!(
            !shown.contains(SAFE_BROWSING_TITLE) && !shown.contains("Safe Browsing"),
            "nor a word about it"
        );
        for (on, next) in [(true, "false"), (false, "true")] {
            for locked in [false, true] {
                let mut model = model();
                model.browser_settings.safe_browsing = Some(on);
                model.browser_settings.safe_browsing_locked = locked;
                let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model);
                open(&mut ui, SettingsSection::Privacy);
                let shown = ui.tree_json().to_string();
                assert!(
                    shown.contains(SAFE_BROWSING_LIMITS),
                    "the limits are said before anyone turns it on"
                );
                assert_eq!(
                    shown.contains("An extension or your organization controls this."),
                    locked
                );
                let Some([_, y, _, _]) = ui.rect_of_key(SWITCH) else {
                    assert!(locked, "the switch is missing");
                    continue;
                };
                assert!(!locked, "a switch nobody can press");
                scroll_settings(&mut ui, 260.0 - y);
                press_key(&mut ui, SWITCH);
                assert_eq!(
                    host.take_requests(),
                    vec![RootRequest::BrowserSettingAction {
                        key: "safe_browsing".into(),
                        value: next.into()
                    }]
                );
            }
        }
    }

    /// The Safe Browsing group, light and dark, to PNG.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn safe_browsing_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            let mut model = model();
            model.browser_settings.safe_browsing = Some(true);
            let (mut ui, _) = page(spec, model);
            open(&mut ui, SettingsSection::Privacy);
            let [_, y, _, _] = ui
                .rect_of_key("settings-toggle-safe_browsing")
                .expect("the switch");
            scroll_settings(&mut ui, 300.0 - y);
            ui.input(Input::PointerLeave);
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 120);
            snapshot(&mut gpu, &ui, WINDOW, &format!("safe-browsing-{name}"));
        }
    }

    #[test]
    fn crash_reports_have_a_switch_only_where_they_can_be_sent() {
        let shown = |reports: Option<CrashReports>| {
            let mut model = model();
            model.browser_settings.crash_reports = reports;
            let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model);
            open(&mut ui, SettingsSection::Privacy);
            (ui, host)
        };
        const SWITCH: &str = "settings-toggle-send_crash_reports";
        const FAILED: &str = "Tangent couldn’t change this. Try again.";
        let (ui, _) = shown(None);
        assert!(
            ui.rect_of_key(SWITCH).is_none(),
            "a build with nowhere to send them has no switch"
        );
        for (always_send, next) in [(false, "true"), (true, "false")] {
            for setting_failed in [false, true] {
                let (mut ui, host) = shown(Some(CrashReports {
                    always_send,
                    setting_failed,
                    ..CrashReports::default()
                }));
                let [_, y, _, _] = ui.rect_of_key(SWITCH).expect("the switch");
                scroll_settings(&mut ui, 260.0 - y);
                assert_eq!(ui.tree_json().to_string().contains(FAILED), setting_failed);
                press_key(&mut ui, SWITCH);
                assert_eq!(
                    host.take_requests(),
                    vec![RootRequest::BrowserSettingAction {
                        key: "send_crash_reports".into(),
                        value: next.into()
                    }]
                );
            }
        }
    }

    /// Tab gets down to the crash switch and brings it into view.
    #[test]
    fn tab_reaches_the_crash_switch() {
        const SWITCH: &str = "settings-toggle-send_crash_reports";
        let mut model = model();
        model.browser_settings.crash_reports = Some(CrashReports::default());
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model);
        open(&mut ui, SettingsSection::Privacy);
        assert!(rect(&ui, SWITCH)[1] > WINDOW.1, "it starts below the fold");
        for _ in 0..200 {
            ui.input(Input::KeyDown {
                key: secant::Key::Tab,
                modifiers: secant::Modifiers::NONE,
                repeat: false,
            });
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 4);
            if ui.focused_key() == Some(SWITCH) {
                break;
            }
        }
        assert_eq!(ui.focused_key(), Some(SWITCH));
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 90);
        let [_, y, _, height] = rect(&ui, SWITCH);
        assert!(y >= 0.0 && y + height <= WINDOW.1, "it is in view");
        ui.input(Input::KeyDown {
            key: secant::Key::Enter,
            modifiers: secant::Modifiers::NONE,
            repeat: false,
        });
        ui.input(Input::KeyUp {
            key: secant::Key::Enter,
            modifiers: secant::Modifiers::NONE,
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 4);
        assert_eq!(
            host.take_requests(),
            [RootRequest::BrowserSettingAction {
                key: "send_crash_reports".into(),
                value: "true".into()
            }]
        );
    }

    /// The Privacy page at its crash switch, light and dark, to PNG.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn crash_switch_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        for (name, spec) in
            themes().filter(|(name, _)| ["midnight-dark", "linen-light"].contains(&name.as_str()))
        {
            for (state, always_send) in [("off", false), ("on", true)] {
                let mut model = model();
                model.browser_settings.crash_reports = Some(CrashReports {
                    always_send,
                    ..CrashReports::default()
                });
                let (mut ui, _) = page(spec, model);
                open(&mut ui, SettingsSection::Privacy);
                let [_, y, _, _] = ui
                    .rect_of_key("settings-toggle-send_crash_reports")
                    .expect("the switch");
                scroll_settings(&mut ui, 300.0 - y);
                ui.input(Input::PointerLeave);
                ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 120);
                snapshot(
                    &mut gpu,
                    &ui,
                    WINDOW,
                    &format!("crash-switch-{state}-{name}"),
                );
            }
        }
    }

    #[test]
    fn privacy_section_exposes_adblock_privacy_controls_and_jumps_to_adblocker() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::Privacy);
        if let Some([_, y, _, _]) = ui.rect_of_key("settings-adblock-toggle-prefetchingDisabled") {
            scroll_settings(&mut ui, 260.0 - y);
        }
        press_key(&mut ui, "settings-adblock-toggle-prefetchingDisabled");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_user_setting".into(),
                value: r#"{"name":"prefetchingDisabled","value":true}"#.into(),
            }]
        );
        press_key(&mut ui, "settings-adblock-toggle-noCSPReports");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_user_setting".into(),
                value: r#"{"name":"noCSPReports","value":true}"#.into(),
            }]
        );
        press_key(&mut ui, "settings-privacy-open-adblocker");
        assert!(ui.rect_of_key("settings-scroll-adblocker").is_some());
    }

    #[test]
    fn adblocker_section_controls_extension_ubo_settings_and_filter_lists() {
        let (mut ui, host) = page(PALETTES[0].spec(Appearance::Dark), model());
        open(&mut ui, SettingsSection::AdBlocker);
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());

        press_key(&mut ui, "settings-toggle-adblock_enabled");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_enabled".into(),
                value: "false".into()
            }]
        );

        press_key(&mut ui, "settings-adblock-toggle-collapseBlocked");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_user_setting".into(),
                value: r#"{"name":"collapseBlocked","value":false}"#.into(),
            }]
        );

        press_key(&mut ui, "settings-adblock-toggle-noScripting");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_user_setting".into(),
                value: r#"{"name":"noScripting","value":true}"#.into(),
            }]
        );

        press_key(&mut ui, "settings-adblock-update-lists");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_update_lists".into(),
                value: "true".into()
            }]
        );

        scroll_settings(&mut ui, -750.0);
        press_key(&mut ui, "settings-adblock-list-easylist");
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_toggle_filter_list".into(),
                value: r#"{"key":"easylist","enabled":false}"#.into(),
            }]
        );

        scroll_settings(&mut ui, -750.0);
        press_key(
            &mut ui,
            "settings-adblock-trusted-remove-chrome-extension-scheme",
        );
        assert_eq!(
            host.take_requests(),
            vec![RootRequest::BrowserSettingAction {
                key: "adblock_remove_trusted_site".into(),
                value: "chrome-extension-scheme".into(),
            }]
        );
    }

    #[test]
    fn adblocker_waits_for_the_component_without_offering_reinstall() {
        let mut m = model();
        m.browser_settings.adblock.installed = false;
        m.browser_settings.adblock.enabled = false;
        m.browser_settings.adblock.ready = false;
        m.browser_settings.adblock.bundled_available = true;
        let (mut ui, _) = page(PALETTES[0].spec(Appearance::Dark), m);
        open(&mut ui, SettingsSection::AdBlocker);
        assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        assert!(
            ui.rect_of_key("settings-adblock-toggle-collapseBlocked")
                .is_none()
        );
        assert!(ui.rect_of_key("settings-adblock-reinstall").is_none());
    }

    /// Every section per theme, to PNG, in a laptop's window beside a
    /// pinned sidebar; then the small window and the sidebar put away, in
    /// the first theme. `TANGENT_SECANT_PNG_DIR` names the directory,
    /// `TANGENT_SECANT_PNG_THEMES` a comma list of themes (default:
    /// midnight and linen, dark and light).
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn settings_pngs() {
        let wanted = std::env::var("TANGENT_SECANT_PNG_THEMES")
            .unwrap_or_else(|_| "midnight-dark,linen-light".into());
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        let mut shoot =
            |name: &str, spec: ThemeSpec, model: SettingsModel, window: (f32, f32), tag: &str| {
                let (mut ui, _) = page_in(spec, model, window);
                for section in SECTIONS {
                    open_in(&mut ui, window, section);
                    ui.input(Input::PointerLeave);
                    ui.settle(window.0, window.1, 1.0 / 60.0, 120);
                    snapshot(
                        &mut gpu,
                        &ui,
                        window,
                        &format!("settings-{name}{tag}-{}", section.slug()),
                    );
                }
            };
        let picked: Vec<_> = themes()
            .filter(|(name, _)| wanted.split(',').any(|want| want.trim() == name))
            .collect();
        for (name, spec) in &picked {
            shoot(name, *spec, model(), WINDOW, "");
        }
        if let Some((name, spec)) = picked.first() {
            shoot(
                name,
                *spec,
                SettingsModel {
                    island: island(SMALL, SIDEBAR),
                    ..model()
                },
                SMALL,
                "-small",
            );
            for sidebar in [SIDEBAR, 300.0] {
                shoot(
                    name,
                    *spec,
                    SettingsModel {
                        island: island(LEAST, sidebar),
                        ..model()
                    },
                    LEAST,
                    &format!("-least{sidebar}"),
                );
            }
            shoot(
                name,
                *spec,
                SettingsModel {
                    island: island(WINDOW, 8.0),
                    sidebar_collapsed: true,
                    ..model()
                },
                WINDOW,
                "-wide",
            );
            shoot(name, *spec, split(false), WINDOW, "-split");
            let on_webkit = SettingsModel {
                page_engine: PageEngine::WebKit,
                about: AboutModel {
                    webkit_active: true,
                    ..model().about
                },
                ..split(true)
            };
            shoot(name, *spec, on_webkit, WINDOW, "-webkit");
        }
    }
}
