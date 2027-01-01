//! Tangent Extensions: the `tangent://extensions` tab, drawn by Secant in the
//! pane its tab has. Opened from the Site Menu (`Manage extensions`), the
//! Command Bar (`Extensions`), Tangent Settings, or navigating to
//! `tangent://extensions` / bare `chrome://extensions`.
//!
//! Like Tangent Settings ([`super::secant_settings`]), the page is pure glass:
//! Chromium's native WebContents view is hidden beneath it, so the Space's
//! live gradient, grain, macOS vibrancy and the underlay's translucent glass
//! plate ([`super::underlay`]) show right through. Every action is backed by
//! real Chromium extension APIs (`ExtensionRegistrar`, `ExtensionRegistry`,
//! `ToolbarActionsModel`, `UnpackedInstaller`, `ExtensionUpdater`, and
//! `prefs::kExtensionsUIDeveloperMode`), while deep sub-pages (`Details` at
//! `chrome://extensions/?id=<id>` and `Keyboard shortcuts` at
//! `chrome://extensions/shortcuts`) seamlessly open Chromium's full WebUI.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_about::{
    Craft, Mark, Weight, button_label, copied, counted, emblem, ico, mark, ph, push_button, raised,
    recessed,
};
use super::secant_favicons;
use super::secant_settings::{glass, page_craft, page_radii, page_rim, rail_tint, switch};
use super::secant_sidebar::{Host, RootRequest};
use crate::state::{BROWSER, InstalledExtension, WindowState};

/// Key for the Extensions page panel itself: the overlay claims its rect.
pub(crate) const PANEL: &str = "tangent-extensions-panel";
/// Key for the live search input: the overlay grabs keyboard focus while active.
pub(crate) const SEARCH_FIELD: &str = "extensions-search-field";
/// Key for the top drag strip when the page is frameless (no top bar).
pub(crate) const DRAG_STRIP_KEY: &str = "extensions-drag";

const RAIL_WIDTH: f32 = 220.0;
const RAIL_COMPACT: f32 = 52.0;
const RAIL_FULL_FROM: f32 = 680.0;
const RAIL_HEAD: f32 = 36.0;
const RAIL_TOP: f32 = 18.0;
const DRAG_STRIP: f32 = 14.0;
const MEASURE_MAX: f32 = 1040.0;
const TWO_UP_FROM: f32 = 680.0;
const GRID_GAP: f32 = 12.0;

const CHROME_WEB_STORE_URL: &str = "https://chromewebstore.google.com/";
const SHORTCUTS_URL: &str = "chrome://extensions/shortcuts";

/// Actions triggered by the Extensions page and forwarded to Chromium by `frame.rs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExtensionActionRequest {
    SetEnabled { id: String, enabled: bool },
    TogglePin(String),
    Reload(String),
    Remove(String),
    SetDeveloperMode(bool),
    LoadUnpacked,
    UpdateAll,
    OpenUrl(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    rect: [f32; 4],
    compact: bool,
    gutter: f32,
    measure: f32,
    two_up: bool,
}

impl Plan {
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

    fn rail(&self) -> f32 {
        if self.compact {
            RAIL_COMPACT
        } else {
            RAIL_WIDTH
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ExtensionsFilter {
    #[default]
    All,
    Enabled,
    Disabled,
    Unpacked,
}

impl ExtensionsFilter {
    const ALL: [Self; 4] = [Self::All, Self::Enabled, Self::Disabled, Self::Unpacked];

    fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Unpacked => "unpacked",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::All => "All Extensions",
            Self::Enabled => "Enabled",
            Self::Disabled => "Disabled",
            Self::Unpacked => "Unpacked",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::All => ph::EXTENSIONS,
            Self::Enabled => ph::CHECK_CIRCLE,
            Self::Disabled => ph::PAUSE_CIRCLE,
            Self::Unpacked => ph::CODE,
        }
    }

    fn matches(self, ext: &InstalledExtension) -> bool {
        match self {
            Self::All => true,
            Self::Enabled => ext.enabled,
            Self::Disabled => !ext.enabled,
            Self::Unpacked => ext.is_unpacked,
        }
    }
}

/// Snapshot of real browser state displayed in Tangent Extensions.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExtensionsModel {
    pub island: [f32; 4],
    pub has_top_bar: bool,
    pub profile_name: String,
    pub developer_mode: bool,
    pub extensions: Vec<InstalledExtension>,
}

impl ExtensionsModel {
    pub(crate) fn capture(state: &WindowState) -> Self {
        let (island, has_top_bar) = state.tangent_extensions_pane().unwrap_or_else(|| {
            let sidebar_w: f32 = state.effective_sidebar_width().into();
            let (left, top, right, bottom) =
                crate::state::island_edges(state.width as f32, state.height as f32, sidebar_w, 0.0);
            (
                [left, top, (right - left).max(0.0), (bottom - top).max(0.0)],
                false,
            )
        });
        let active_space_id = state.active_space_id;
        let profile_name = BROWSER.with(|b| {
            let browser = b.borrow();
            browser
                .spaces
                .iter()
                .find(|sp| Some(sp.id) == active_space_id)
                .map(|sp| {
                    super::space_ftux::profile_display_name(&browser.profiles, &sp.profile_id)
                })
                .unwrap_or_else(|| "Profile".to_string())
        });
        Self {
            island,
            has_top_bar,
            profile_name,
            developer_mode: state.extensions_developer_mode,
            extensions: state.installed_extensions.clone(),
        }
    }

    fn count_for(&self, filter: ExtensionsFilter) -> usize {
        self.extensions
            .iter()
            .filter(|ext| filter.matches(ext))
            .count()
    }
}

/// Case-insensitive substring match against name, description, version, or id.
fn matches_query(ext: &InstalledExtension, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    let needle = q.to_ascii_lowercase();
    ext.name.to_ascii_lowercase().contains(&needle)
        || ext.description.to_ascii_lowercase().contains(&needle)
        || ext.id.to_ascii_lowercase().contains(&needle)
        || ext.version.to_ascii_lowercase().contains(&needle)
}

fn send(host: &Rc<Host>, req: ExtensionActionRequest) {
    host.request(RootRequest::ExtensionAction(req));
}

// --- Parts ----------------------------------------------------------------

/// Small quiet hairline rule spanning the full width of a card's inner box.
fn card_rule(craft: &Craft) -> El {
    el().fill_width()
        .height(1.0)
        .hairline_sides([true, false, false, false], craft.rule())
        .decorative()
}

/// Compact square icon button for card footer actions (Pin, Reload).
fn icon_action_button(
    cx: &Cx,
    craft: &Craft,
    key: String,
    label: &'static str,
    which: Glyph,
    active: bool,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    let c = *craft;
    let theme = cx.theme().clone();
    let ink: Paint = if active {
        Tok::Accent.into()
    } else {
        Ink::Quiet.into()
    };
    let base = row()
        .key(key)
        .size(28.0, 28.0)
        .radius(8.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(label)
        .selected(active)
        .focusable()
        .on_press(on_press)
        .tooltip(move || secant_kit::tooltip(&theme, label).layer(Place::TOOLTIP))
        .child(icon(&glyph(which)).size(14.0, 14.0).ink(ink).decorative());
    let styled = if active {
        raised(base, craft)
            .hover(move |s| s.fill(c.plate_hover))
            .press_scale(0.96)
            .pressed(move |s| s.fill(c.plate_press))
    } else {
        base.fill(c.wash.rest)
            .hairline(c.wash.rim)
            .border_place(BorderPlace::Inside)
            .hover(move |s| s.fill(c.wash.hover))
            .press_scale(0.96)
            .pressed(move |s| s.fill(c.wash.press))
    };
    styled.animate_look(motion::SNAPPY)
}

/// An extension's 40x40 rounded icon tile: decoded PNG if present, otherwise a
/// recessed glass well carrying Tangent's clean monochrome puzzle glyph.
fn extension_icon(craft: &Craft, ext: &InstalledExtension) -> El {
    let bitmap = ext.icon_png.as_ref().and_then(secant_favicons::bitmap);
    let tile = if let Some(bmp) = bitmap {
        row()
            .size(40.0, 40.0)
            .radius(10.0)
            .squircle()
            .clip()
            .align(Align::Center)
            .justify(Justify::Center)
            .fill(if craft.dark {
                Paint::white(0.08)
            } else {
                Paint::white(0.75)
            })
            .hairline(craft.card_rim)
            .border_place(BorderPlace::Inside)
            .child(
                image(&bmp)
                    .size(32.0, 32.0)
                    .fit(Fit::Contain)
                    .radius(6.0)
                    .decorative(),
            )
            .decorative()
    } else {
        recessed(
            row()
                .size(40.0, 40.0)
                .radius(10.0)
                .squircle()
                .align(Align::Center)
                .justify(Justify::Center),
            craft,
        )
        .child(
            icon(&glyph(Glyph::Puzzle))
                .size(20.0, 20.0)
                .ink(Ink::Quiet)
                .decorative(),
        )
        .decorative()
    };
    if ext.enabled {
        tile
    } else {
        tile.opacity(0.55)
    }
}

/// A subtle pill badge (e.g. `Unpacked` or version).
fn badge_pill(craft: &Craft, label: &str, accent: bool) -> El {
    let fill = if accent {
        if craft.dark {
            Paint::white(0.11)
        } else {
            Paint::black(0.06)
        }
    } else {
        craft.wash.rest
    };
    row()
        .height(18.0)
        .padding_xy(6.0, 0.0)
        .radius(5.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(fill)
        .hairline(craft.wash.rim)
        .border_place(BorderPlace::Inside)
        .child(
            text(label)
                .font_size(10.5)
                .line_height(1.0)
                .weight(550.0)
                .ink(if accent { Ink::Quiet } else { Ink::Faint }),
        )
        .decorative()
}

/// One installed extension rendered as a glass card.
fn extension_card(
    cx: &mut Cx,
    craft: &Craft,
    ext: &InstalledExtension,
    developer_mode: bool,
    host: &Rc<Host>,
) -> El {
    let id = ext.id.clone();
    let display_name = if ext.name.trim().is_empty() {
        "Unnamed extension".to_string()
    } else {
        ext.name.clone()
    };
    let version = if ext.version.is_empty() {
        String::new()
    } else {
        format!("v{}", ext.version)
    };
    let description = if ext.description.is_empty() {
        "No description provided.".to_string()
    } else {
        ext.description.clone()
    };

    // Enable/disable switch
    let toggle_host = host.clone();
    let toggle_id = id.clone();
    let next_enabled = !ext.enabled;
    let toggle_label = format!("Toggle {display_name}");
    let mut toggle = switch(craft, ext.enabled, &toggle_label, move |_| {
        send(
            &toggle_host,
            ExtensionActionRequest::SetEnabled {
                id: toggle_id.clone(),
                enabled: next_enabled,
            },
        );
    })
    .key(format!("ext-toggle-{id}"));
    if !ext.can_disable {
        toggle = toggle.disabled(true).cursor(Cursor::Default).opacity(0.5);
    }

    // Header row: icon + title/version/unpacked + switch
    let title_row = row()
        .fill_width()
        .gap(6.0)
        .align(Align::Center)
        .child(
            text(display_name.clone())
                .font_size(14.0)
                .weight(600.0)
                .ink(if ext.enabled {
                    Ink::Primary
                } else {
                    Ink::Quiet
                })
                .truncate(),
        )
        .children((!version.is_empty()).then(|| text(version).font_size(11.5).ink(Ink::Faint)))
        .children(ext.is_unpacked.then(|| badge_pill(craft, "Unpacked", true)));

    let identity = column()
        .grow()
        .min_width(0.0)
        .gap(4.0)
        .child(title_row)
        .child(
            text(description)
                .font_size(12.0)
                .line_height(1.38)
                .ink(if ext.enabled { Ink::Quiet } else { Ink::Faint })
                .wrap(),
        );

    let top_row = row()
        .fill_width()
        .gap(12.0)
        .align(Align::Center)
        .child(extension_icon(craft, ext))
        .child(identity)
        .child(toggle);

    // Optional Developer Mode ID row (click to copy)
    let dev_id_row = developer_mode.then(|| {
        let copy_state_key = format!("ext-copy-id-{id}");
        let (copied_at, is_copied) = copied(cx, &copy_state_key);
        let id_to_copy = id.clone();
        let c = *craft;
        row()
            .key(format!("ext-id-{id}"))
            .fill_width()
            .height(24.0)
            .padding_xy(8.0, 0.0)
            .radius(6.0)
            .squircle()
            .gap(6.0)
            .align(Align::Center)
            .fill(c.well)
            .hover(move |s| s.fill(c.well_hover))
            .press_scale(0.985)
            .pressed(move |s| s.fill(c.wash.press))
            .animate_look(motion::SNAPPY)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label(format!("Copy ID for {display_name}"))
            .focusable()
            .on_press(move |act| {
                super::pasteboard::write(&id_to_copy);
                copied_at.set(act, act.now());
            })
            .child(
                text("Copy extension ID")
                    .font_size(11.0)
                    .ink(Ink::Quiet)
                    .grow()
                    .min_width(0.0)
                    .truncate(),
            )
            .child(if is_copied {
                row()
                    .gap(3.0)
                    .align(Align::Center)
                    .child(mark(Mark::Check, 11.0, Tok::Accent))
                    .child(
                        text("Copied")
                            .font_size(10.5)
                            .weight(550.0)
                            .ink(Tok::Accent),
                    )
            } else {
                mark(Mark::Copy, 11.0, Ink::Faint)
            })
    });

    // Footer actions: Details + Remove on left, Pin + Reload on right
    let details_host = host.clone();
    let details_url = format!("chrome://extensions/?id={id}");
    let details_btn = push_button(
        craft,
        Weight::Quiet,
        28.0,
        row()
            .gap(5.0)
            .align(Align::Center)
            .child(button_label("Details"))
            .child(mark(Mark::Out, 11.0, Ink::Faint)),
    )
    .key(format!("ext-details-{id}"))
    .label(format!("Details for {display_name}"))
    .focusable()
    .on_press(move |_| {
        send(
            &details_host,
            ExtensionActionRequest::OpenUrl(details_url.clone()),
        );
    });

    let remove_btn = ext.can_uninstall.then(|| {
        let remove_host = host.clone();
        let remove_id = id.clone();
        push_button(craft, Weight::Quiet, 28.0, button_label("Remove"))
            .key(format!("ext-remove-{id}"))
            .label(format!("Remove {display_name}"))
            .focusable()
            .on_press(move |_| {
                send(
                    &remove_host,
                    ExtensionActionRequest::Remove(remove_id.clone()),
                );
            })
    });

    let pin_btn = (ext.enabled && ext.can_pin).then(|| {
        let pin_host = host.clone();
        let pin_id = id.clone();
        let label = if ext.pinned {
            "Unpin from toolbar"
        } else {
            "Pin to toolbar"
        };
        icon_action_button(
            cx,
            craft,
            format!("ext-pin-{id}"),
            label,
            Glyph::Pin,
            ext.pinned,
            move |_| {
                send(&pin_host, ExtensionActionRequest::TogglePin(pin_id.clone()));
            },
        )
    });

    let reload_btn = (ext.is_unpacked || developer_mode).then(|| {
        let reload_host = host.clone();
        let reload_id = id.clone();
        icon_action_button(
            cx,
            craft,
            format!("ext-reload-{id}"),
            "Reload extension",
            Glyph::Reload,
            false,
            move |_| {
                send(
                    &reload_host,
                    ExtensionActionRequest::Reload(reload_id.clone()),
                );
            },
        )
    });

    let footer = row()
        .fill_width()
        .align(Align::Center)
        .justify(Justify::Between)
        .gap(8.0)
        .child(
            row()
                .gap(6.0)
                .align(Align::Center)
                .child(details_btn)
                .children(remove_btn),
        )
        .child(
            row()
                .gap(6.0)
                .align(Align::Center)
                .children(pin_btn)
                .children(reload_btn),
        );

    let upper = column()
        .fill_width()
        .grow()
        .gap(12.0)
        .child(top_row)
        .children(dev_id_row);

    glass(
        column()
            .key(format!("ext-card-{id}"))
            .padding(16.0)
            .gap(12.0)
            .radius(14.0)
            .squircle()
            .role(Role::Group)
            .label(display_name)
            .child(upper)
            .child(card_rule(craft))
            .child(footer),
        craft,
    )
}

/// Grid layout matching `secant_settings::grid`, setting equal-width cards
/// `across` to a row (including any lone card on the final line).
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
                .align(Align::Stretch)
                .children(cells.by_ref().take(across).map(|cell| cell.width(width))),
        );
    }
    grid
}

/// Calm empty state card when no extensions exist or match the active filter/search.
fn empty_state(
    craft: &Craft,
    filter: ExtensionsFilter,
    query: &str,
    query_state: State<String>,
    developer_mode: bool,
    host: &Rc<Host>,
) -> El {
    let has_query = !query.trim().is_empty();
    let (title, detail, glyph_kind) = if has_query {
        (
            "No matching extensions",
            format!(
                "Nothing matched “{}”. Try another name or clear your search.",
                query.trim()
            ),
            Glyph::Search,
        )
    } else {
        match filter {
            ExtensionsFilter::All => (
                "No extensions installed",
                "Add extensions from the Chrome Web Store, or enable Developer mode to load an unpacked folder.".to_string(),
                Glyph::Puzzle,
            ),
            ExtensionsFilter::Enabled => (
                "No enabled extensions",
                "Turn on an installed extension from All Extensions to use it in this profile.".to_string(),
                Glyph::Puzzle,
            ),
            ExtensionsFilter::Disabled => (
                "No disabled extensions",
                "Every extension installed in this profile is currently enabled.".to_string(),
                Glyph::Check,
            ),
            ExtensionsFilter::Unpacked => (
                "No unpacked extensions",
                "Use Load unpacked in Developer mode to test a local extension directory.".to_string(),
                Glyph::Code,
            ),
        }
    };

    let mut actions = column().gap(8.0).align(Align::Center);
    if has_query {
        actions = actions.child(
            push_button(craft, Weight::Raised, 30.0, button_label("Clear search"))
                .key("extensions-clear-search")
                .label("Clear search")
                .focusable()
                .on_press(move |act| query_state.set(act, String::new())),
        );
    } else {
        let store_host = host.clone();
        actions = actions.child(
            push_button(
                craft,
                Weight::Raised,
                30.0,
                row()
                    .gap(6.0)
                    .align(Align::Center)
                    .child(ico(ph::STOREFRONT, 14.0, Ink::Primary))
                    .child(button_label("Open Chrome Web Store"))
                    .child(mark(Mark::Out, 11.0, Ink::Faint)),
            )
            .key("extensions-empty-store")
            .label("Open Chrome Web Store")
            .focusable()
            .on_press(move |_| {
                send(
                    &store_host,
                    ExtensionActionRequest::OpenUrl(CHROME_WEB_STORE_URL.into()),
                );
            }),
        );
        if developer_mode {
            let load_host = host.clone();
            actions = actions.child(
                push_button(
                    craft,
                    Weight::Quiet,
                    30.0,
                    row()
                        .gap(6.0)
                        .align(Align::Center)
                        .child(ico(ph::FOLDER_OPEN, 14.0, Ink::Primary))
                        .child(button_label("Load unpacked")),
                )
                .key("extensions-empty-load-unpacked")
                .label("Load unpacked")
                .focusable()
                .on_press(move |_| {
                    send(&load_host, ExtensionActionRequest::LoadUnpacked);
                }),
            );
        }
    }

    glass(
        column()
            .key("extensions-empty-state")
            .fill_width()
            .padding_xy(28.0, 40.0)
            .gap(12.0)
            .radius(14.0)
            .squircle()
            .align(Align::Center)
            .child(
                recessed(
                    row()
                        .size(44.0, 44.0)
                        .radius(12.0)
                        .squircle()
                        .align(Align::Center)
                        .justify(Justify::Center),
                    craft,
                )
                .child(
                    icon(&glyph(glyph_kind))
                        .size(20.0, 20.0)
                        .ink(Ink::Quiet)
                        .decorative(),
                )
                .decorative(),
            )
            .child(
                column()
                    .gap(4.0)
                    .align(Align::Center)
                    .child(text(title).font_size(15.0).weight(600.0).ink(Ink::Primary))
                    .child(
                        text(detail)
                            .font_size(12.5)
                            .line_height(1.4)
                            .ink(Ink::Faint)
                            .max_width(420.0)
                            .wrap(),
                    ),
            )
            .child(actions),
        craft,
    )
}

// --- Rail -----------------------------------------------------------------

fn rail_head(cx: &Cx, plan: &Plan, has_top_bar: bool) -> El {
    let head = row()
        .key("extensions-rail-head")
        .fill_width()
        .height(RAIL_HEAD)
        .gap(9.0)
        .align(Align::Center);
    let head = if plan.compact {
        head.justify(Justify::Center).child(emblem(cx, 22.0))
    } else {
        head.padding_xy(8.0, 0.0).child(emblem(cx, 22.0)).child(
            text("Extensions")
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
    model: &ExtensionsModel,
    active: ExtensionsFilter,
    filter_state: State<ExtensionsFilter>,
    host: &Rc<Host>,
) -> El {
    let c = *craft;
    let compact = plan.compact;
    let has_unpacked = model.developer_mode || model.count_for(ExtensionsFilter::Unpacked) > 0;

    let filter_item = |which: ExtensionsFilter| {
        let on = which == active;
        let count = model.count_for(which);
        let plate = on.then(|| {
            raised(el().key("plate").inset(0.0).radius(8.0).squircle(), craft).decorative()
        });
        let ink = if on { Ink::Primary } else { Ink::Quiet };
        let face = if compact {
            row()
                .inset(0.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(ico(which.icon(), 16.0, ink))
        } else {
            row()
                .inset(0.0)
                .padding_xy(10.0, 0.0)
                .gap(10.0)
                .align(Align::Center)
                .child(ico(which.icon(), 16.0, ink))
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
                    text(count.to_string())
                        .font_size(11.5)
                        .weight(500.0)
                        .ink(if on { Ink::Quiet } else { Ink::Faint }),
                )
        };
        let mut item = stack()
            .key(format!("extensions-nav-{}", which.slug()))
            .fill_width()
            .height(32.0)
            .radius(8.0)
            .squircle()
            .cursor(Cursor::Pointer)
            .role(Role::Tab)
            .label(format!("{} ({count})", which.title()))
            .selected(on)
            .focusable()
            .on_press(move |act| filter_state.set(act, which));
        if on {
            item = item.hover(|s| s.opacity(0.92)).pressed(|s| s.opacity(0.8));
        } else {
            item = item
                .hover(move |s| s.fill(c.wash.rest))
                .pressed(move |s| s.fill(c.wash.hover))
                .animate_look(motion::SNAPPY);
        }
        if compact {
            let theme = cx.theme().clone();
            let label = format!("{} ({count})", which.title());
            item = item.tooltip(move || secant_kit::tooltip(&theme, &label).layer(Place::TOOLTIP));
        }
        item.children(plate).child(face)
    };

    let link_item =
        |slug: &'static str, title: &'static str, icon_name: &'static str, url: &'static str| {
            let open = host.clone();
            let face = if compact {
                row()
                    .inset(0.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .child(ico(icon_name, 16.0, Ink::Quiet))
            } else {
                row()
                    .inset(0.0)
                    .padding_xy(10.0, 0.0)
                    .gap(10.0)
                    .align(Align::Center)
                    .child(ico(icon_name, 16.0, Ink::Quiet))
                    .child(
                        text(title)
                            .font_size(13.0)
                            .weight(450.0)
                            .ink(Ink::Quiet)
                            .grow()
                            .min_width(0.0)
                            .truncate(),
                    )
                    .child(mark(Mark::Out, 11.0, Ink::Faint))
            };
            let mut item = stack()
                .key(format!("extensions-link-{slug}"))
                .fill_width()
                .height(32.0)
                .radius(8.0)
                .squircle()
                .cursor(Cursor::Pointer)
                .role(Role::Link)
                .label(title)
                .hover(move |s| s.fill(c.wash.rest))
                .pressed(move |s| s.fill(c.wash.hover))
                .animate_look(motion::SNAPPY)
                .focusable()
                .on_press(move |_| send(&open, ExtensionActionRequest::OpenUrl(url.into())));
            if compact {
                let theme = cx.theme().clone();
                item =
                    item.tooltip(move || secant_kit::tooltip(&theme, title).layer(Place::TOOLTIP));
            }
            item.child(face)
        };

    let visible_filters = ExtensionsFilter::ALL
        .into_iter()
        .filter(|&f| f != ExtensionsFilter::Unpacked || has_unpacked);

    let mut nav = column()
        .fill_width()
        .role(Role::TabList)
        .label("Extension filters");
    if !compact {
        nav = nav.child(
            row().padding_sides([10.0, 2.0, 0.0, 7.0]).child(
                text("Library")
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
            .children(visible_filters.map(filter_item)),
    );

    if compact {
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
    } else {
        nav = nav.child(
            row().padding_sides([10.0, 18.0, 0.0, 7.0]).child(
                text("Tools")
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
            .child(link_item(
                "shortcuts",
                "Keyboard Shortcuts",
                ph::SHORTCUTS,
                SHORTCUTS_URL,
            ))
            .child(link_item(
                "web-store",
                "Chrome Web Store",
                ph::STOREFRONT,
                CHROME_WEB_STORE_URL,
            )),
    );

    let profile_footer = (!compact).then(|| {
        row()
            .fill_width()
            .padding_sides([10.0, 8.0, 10.0, 4.0])
            .gap(7.0)
            .align(Align::Center)
            .child(ico(ph::PROFILE, 14.0, Ink::Faint))
            .child(
                text(format!("Profile: {}", model.profile_name))
                    .font_size(11.5)
                    .ink(Ink::Faint)
                    .truncate(),
            )
    });

    column()
        .key("extensions-rail")
        .width(plan.rail())
        .fill_height()
        .padding_sides(if compact {
            [8.0, RAIL_TOP, 8.0, 12.0]
        } else {
            [12.0, RAIL_TOP, 12.0, 12.0]
        })
        .gap(if compact { 8.0 } else { 10.0 })
        .fill(rail_tint(c.dark))
        .hairline_sides([false, true, false, false], c.rule())
        .child(rail_head(cx, plan, model.has_top_bar))
        .child(nav)
        .child(el().grow())
        .children(profile_footer)
}

// --- Page -----------------------------------------------------------------

/// Tangent Extensions as a page of Tangent's own: clear glass over its pane,
/// inheriting the active Space's live gradient, grain and vibrancy.
pub(crate) fn element(
    cx: &mut Cx,
    model: &ExtensionsModel,
    host: &Rc<Host>,
    window_w: f32,
    window_h: f32,
) -> El {
    let craft = page_craft(cx.theme());
    let plan = Plan::of(model.island, window_w, window_h);
    let (filter_state, query_state) = cx.component("extensions", |cx| {
        (
            cx.state("filter", || ExtensionsFilter::All),
            cx.state("query", String::new),
        )
    });
    let mut active = filter_state.get(cx);
    let has_unpacked = model.developer_mode || model.count_for(ExtensionsFilter::Unpacked) > 0;
    if active == ExtensionsFilter::Unpacked && !has_unpacked {
        active = ExtensionsFilter::All;
    }
    let query = query_state.get(cx);

    let scroll_key = format!("extensions-scroll-{}", active.slug());
    let under_header = cx.scroll_edges(&scroll_key).unwrap_or_default().before;
    let roomy = plan.two_up;

    let enabled_count = model.count_for(ExtensionsFilter::Enabled);
    let total_count = model.extensions.len();
    let subtitle = format!(
        "{} · {} enabled · {} profile",
        counted(total_count, "extension", "extensions"),
        enabled_count,
        model.profile_name
    );

    // Developer mode toggle pill
    let dev_host = host.clone();
    let next_dev = !model.developer_mode;
    let dev_switch = switch(&craft, model.developer_mode, "Developer mode", move |_| {
        send(
            &dev_host,
            ExtensionActionRequest::SetDeveloperMode(next_dev),
        );
    })
    .key("extensions-dev-mode-switch");

    let dev_pill = glass(
        row()
            .height(34.0)
            .padding_sides([12.0, 0.0, 8.0, 0.0])
            .gap(10.0)
            .radius(10.0)
            .squircle()
            .align(Align::Center)
            .child(
                text("Developer mode")
                    .font_size(12.5)
                    .weight(500.0)
                    .ink(Ink::Primary),
            )
            .child(dev_switch),
        &craft,
    );

    let title_row = if plan.measure < 350.0 {
        column().fill_width().gap(8.0)
    } else {
        row()
            .fill_width()
            .align(Align::Center)
            .justify(Justify::Between)
            .gap(12.0)
    };
    let title_row = title_row
        .child(
            column()
                .grow()
                .min_width(0.0)
                .gap(4.0)
                .child(
                    text(active.title())
                        .font_size(if roomy { 27.0 } else { 22.0 })
                        .weight(660.0)
                        .letter_spacing(-0.4)
                        .ink(Ink::Primary),
                )
                .child(
                    text(subtitle)
                        .font_size(13.0)
                        .line_height(1.35)
                        .ink(Ink::Faint)
                        .truncate(),
                ),
        )
        .child(dev_pill);

    // Search well + developer action buttons
    let clear_btn = (!query.is_empty()).then(|| {
        let c = craft;
        row()
            .key("extensions-search-clear")
            .size(20.0, 20.0)
            .radius(10.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .cursor(Cursor::Pointer)
            .role(Role::Button)
            .label("Clear search")
            .hover(move |s| s.fill(c.wash.hover))
            .press_scale(0.94)
            .pressed(move |s| s.fill(c.wash.press))
            .focusable()
            .on_press(move |act| query_state.set(act, String::new()))
            .child(mark(Mark::Close, 11.0, Ink::Faint))
    });

    let search_row = if !roomy && model.developer_mode {
        row().fill_width()
    } else {
        row().grow()
    };
    let search_well = recessed(
        search_row
            .min_width(160.0)
            .height(34.0)
            .padding_xy(11.0, 0.0)
            .gap(8.0)
            .radius(9.0)
            .squircle()
            .align(Align::Center),
        &craft,
    )
    .child(
        icon(&glyph(Glyph::Search))
            .size(14.0, 14.0)
            .ink(Ink::Faint)
            .decorative(),
    )
    .child(
        field(query_state)
            .key(SEARCH_FIELD)
            .grow()
            .font_size(13.0)
            .on_key(move |act, press| {
                if press.key == Key::Escape {
                    query_state.set(act, String::new());
                    act.blur();
                    Handled::Yes
                } else {
                    Handled::No
                }
            })
            .placeholder("Search extensions…")
            .label("Search extensions"),
    )
    .children(clear_btn);

    let dev_buttons = model.developer_mode.then(|| {
        let load_host = host.clone();
        let update_host = host.clone();
        let load_btn = push_button(
            &craft,
            Weight::Raised,
            34.0,
            row()
                .gap(6.0)
                .align(Align::Center)
                .child(ico(ph::FOLDER_OPEN, 14.0, Ink::Primary))
                .child(button_label("Load unpacked")),
        )
        .key("extensions-load-unpacked")
        .label("Load unpacked")
        .focusable()
        .on_press(move |_| send(&load_host, ExtensionActionRequest::LoadUnpacked));

        let update_btn = push_button(
            &craft,
            Weight::Quiet,
            34.0,
            row()
                .gap(6.0)
                .align(Align::Center)
                .child(ico(ph::RELOAD, 14.0, Ink::Primary))
                .child(button_label("Update")),
        )
        .key("extensions-update-all")
        .label("Update extensions")
        .focusable()
        .on_press(move |_| send(&update_host, ExtensionActionRequest::UpdateAll));

        row()
            .gap(8.0)
            .align(Align::Center)
            .child(load_btn)
            .child(update_btn)
    });

    let toolbar = if roomy || dev_buttons.is_none() {
        row()
            .fill_width()
            .gap(10.0)
            .align(Align::Center)
            .child(search_well)
            .children(dev_buttons)
    } else {
        column()
            .fill_width()
            .gap(8.0)
            .child(search_well)
            .children(dev_buttons)
    };

    let header = row()
        .key("extensions-header")
        .fill_width()
        .justify(Justify::Center)
        .padding_sides([
            plan.gutter,
            if roomy { 26.0 } else { 20.0 },
            plan.gutter,
            if roomy { 18.0 } else { 14.0 },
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
                .gap(14.0)
                .child(title_row)
                .child(toolbar),
        );
    let header = if model.has_top_bar {
        header
    } else {
        header.window_drag()
    };

    // Filtered extension list
    let filtered: Vec<&InstalledExtension> = model
        .extensions
        .iter()
        .filter(|ext| active.matches(ext) && matches_query(ext, &query))
        .collect();

    let body = if filtered.is_empty() {
        empty_state(
            &craft,
            active,
            &query,
            query_state,
            model.developer_mode,
            host,
        )
    } else {
        let across = if plan.two_up { 2 } else { 1 };
        let cards: Vec<El> = filtered
            .iter()
            .map(|ext| extension_card(cx, &craft, ext, model.developer_mode, host))
            .collect();
        grid(&plan, across, cards)
    };

    let scroll = column()
        .key(scroll_key.clone())
        .fill_width()
        .grow()
        .align(Align::Center)
        .padding_sides([plan.gutter, 6.0, plan.gutter, 40.0])
        .scroll()
        .child(
            column()
                .key("extensions-measure")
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
        .fill(Paint::Clear)
        .role(Role::Group)
        .label("Tangent Extensions")
        .page_keys(scroll_key)
        .child(
            row()
                .grow()
                .fill_width()
                .child(rail(cx, &craft, &plan, model, active, filter_state, host))
                .child(detail),
        )
        .children(drag)
        .child(rim);

    stack().fill_width().fill_height().child(page)
}

#[cfg(test)]
mod tests {
    use secant_kit::chrome::{PALETTES, page_plate};

    use super::super::secant_about::tests::{host, missed_by_tab, themes};
    use super::*;

    const WINDOW: (f32, f32) = (1440.0, 900.0);
    const SMALL: (f32, f32) = (900.0, 700.0);
    const SIDEBAR: f32 = 220.0;

    fn island(window: (f32, f32), sidebar: f32) -> [f32; 4] {
        let (left, top, right, bottom) =
            crate::state::island_edges(window.0, window.1, sidebar, 0.0);
        [left, top, right - left, bottom - top]
    }

    fn ext(
        id: &str,
        name: &str,
        enabled: bool,
        pinned: bool,
        is_unpacked: bool,
    ) -> InstalledExtension {
        InstalledExtension {
            id: id.into(),
            name: name.into(),
            version: "1.4.2".into(),
            description: format!("A helpful extension named {name}."),
            icon_png: None,
            enabled,
            pinned,
            can_pin: true,
            is_unpacked,
            can_disable: true,
            can_uninstall: true,
        }
    }

    fn sample_model(dev_mode: bool) -> ExtensionsModel {
        ExtensionsModel {
            island: island(WINDOW, SIDEBAR),
            has_top_bar: false,
            profile_name: "Personal".into(),
            developer_mode: dev_mode,
            extensions: vec![
                InstalledExtension {
                    can_uninstall: false,
                    ..ext("ublock123", "uBlock Origin", true, false, false)
                },
                ext("darkreader456", "Dark Reader", false, false, false),
                ext("devext789", "Tangent Test Extension", true, false, true),
            ],
        }
    }

    fn page_in(spec: ThemeSpec, model: ExtensionsModel, window: (f32, f32)) -> (Ui, Rc<Host>) {
        let host = host();
        let view_host = host.clone();
        let mut ui = Ui::new(spec, move |cx| {
            let [x, y, w, h] = Plan::of(model.island, window.0, window.1).rect;
            stack()
                .fill_width()
                .fill_height()
                .child(
                    el().left(x)
                        .top(y)
                        .size(w, h)
                        .fill(page_plate(cx))
                        .pass_through(),
                )
                .child(element(cx, &model, &view_host, window.0, window.1))
        });
        ui.frame(window.0, window.1, 1.0 / 60.0);
        (ui, host)
    }

    fn rect(ui: &Ui, key: &str) -> [f32; 4] {
        ui.rect_of_key(key)
            .unwrap_or_else(|| panic!("no element keyed {key:?}"))
    }

    fn press_key(ui: &mut Ui, window: (f32, f32), key: &str) {
        let [x, y, w, h] = rect(ui, key);
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        ui.input(Input::PointerMove { x: cx, y: cy });
        ui.input(Input::PointerDown { x: cx, y: cy });
        ui.input(Input::PointerUp { x: cx, y: cy });
        ui.frame(window.0, window.1, 1.0 / 60.0);
    }

    fn key(ui: &mut Ui, window: (f32, f32), key: Key) {
        ui.input(Input::KeyDown {
            key,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        ui.input(Input::KeyUp {
            key,
            modifiers: Modifiers::NONE,
        });
        ui.frame(window.0, window.1, 1.0 / 60.0);
    }

    #[test]
    fn cards_follow_permissions_and_keyboard_in_both_appearances() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            for enabled in [true, false] {
                let mut model = sample_model(false);
                model.extensions.truncate(2);
                model.extensions[0].enabled = enabled;
                model.extensions[1].enabled = enabled;
                model.extensions[1].pinned = true;
                let (mut ui, host) = page_in(PALETTES[0].spec(appearance), model, WINDOW);
                assert!(ui.rect_of_key("ext-remove-ublock123").is_none());
                assert!(ui.rect_of_key("ext-remove-darkreader456").is_some());
                let mut expected = vec![
                    "extensions-nav-all",
                    "extensions-nav-enabled",
                    "extensions-nav-disabled",
                    "extensions-link-shortcuts",
                    "extensions-link-web-store",
                    "extensions-dev-mode-switch",
                    SEARCH_FIELD,
                    "ext-toggle-ublock123",
                    "ext-details-ublock123",
                ];
                if enabled {
                    expected.push("ext-pin-ublock123");
                }
                expected.extend([
                    "ext-toggle-darkreader456",
                    "ext-details-darkreader456",
                    "ext-remove-darkreader456",
                ]);
                if enabled {
                    expected.push("ext-pin-darkreader456");
                }
                for stop in expected {
                    key(&mut ui, WINDOW, Key::Tab);
                    assert_eq!(ui.focused_key(), Some(stop));
                    if stop.starts_with("ext-") || stop == "extensions-dev-mode-switch" {
                        let [x, y, w, h] = rect(&ui, stop);
                        let (x, y) = (x + w / 2., y + h / 2.);
                        ui.input(Input::PointerMove { x, y });
                        ui.frame(WINDOW.0, WINDOW.1, 0.1);
                        assert_eq!(ui.cursor(), Cursor::Pointer, "{stop}");
                        for press in [Key::Enter, Key::Char(' ')] {
                            key(&mut ui, WINDOW, press);
                            assert_eq!(host.take_requests().len(), 1, "{stop}");
                        }
                        ui.input(Input::PointerDown { x, y });
                        ui.frame(WINDOW.0, WINDOW.1, 0.1);
                        assert!(host.take_requests().is_empty());
                        ui.input(Input::PointerUp { x, y });
                        ui.frame(WINDOW.0, WINDOW.1, 0.1);
                        assert_eq!(host.take_requests().len(), 1, "{stop}");
                    }
                }
                assert_eq!(ui.rect_of_key("ext-pin-ublock123").is_some(), enabled);
                assert_eq!(ui.rect_of_key("ext-pin-darkreader456").is_some(), enabled);
            }
        }
    }

    #[test]
    fn read_only_controls_and_developer_copy_respect_the_record() {
        let mut model = sample_model(true);
        let extension = &mut model.extensions[0];
        extension.name.clear();
        extension.can_disable = false;
        extension.can_pin = false;
        let (mut ui, host) = page_in(PALETTES[0].spec(Appearance::Light), model, WINDOW);
        assert!(ui.rect_of_key("ext-pin-ublock123").is_none());
        assert!(ui.rect_of_key("ext-remove-ublock123").is_none());
        assert!(!ui.focus_key("ext-toggle-ublock123"));
        press_key(&mut ui, WINDOW, "ext-toggle-ublock123");
        assert_ne!(ui.cursor(), Cursor::Pointer);
        assert!(host.take_requests().is_empty());
        let tree = ui.tree_json();
        let nodes = tree["nodes"].as_array().unwrap();
        assert!(nodes.iter().any(|node| node["text"] == "Unnamed extension"));
        assert!(!nodes.iter().any(|node| node["text"] == "ublock123"));
        assert!(ui.focus_key("ext-id-ublock123"));
        key(&mut ui, WINDOW, Key::Enter);
        assert_eq!(
            super::super::pasteboard::read().as_deref(),
            Some("ublock123")
        );
        assert!(
            ui.tree_json()["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|node| node["text"] == "Copied")
        );
    }

    #[test]
    fn rail_counts_and_empty_state_actions() {
        let (mut ui, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(true),
            WINDOW,
        );
        for (filter, count) in ExtensionsFilter::ALL.into_iter().zip([3, 2, 1, 1]) {
            let label = format!("{} ({count})", filter.title());
            assert!(ui.find_label(&label).is_some(), "{label}");
            press_key(
                &mut ui,
                WINDOW,
                &format!("extensions-nav-{}", filter.slug()),
            );
            let shown = ["ublock123", "darkreader456", "devext789"]
                .iter()
                .filter(|id| ui.rect_of_key(&format!("ext-card-{id}")).is_some())
                .count();
            assert_eq!(shown, count);
        }
        let model = ExtensionsModel {
            extensions: vec![],
            ..sample_model(true)
        };
        let (mut ui, host) = page_in(PALETTES[0].spec(Appearance::Light), model, WINDOW);
        for (control, request) in [
            (
                "extensions-empty-store",
                ExtensionActionRequest::OpenUrl(CHROME_WEB_STORE_URL.into()),
            ),
            (
                "extensions-empty-load-unpacked",
                ExtensionActionRequest::LoadUnpacked,
            ),
        ] {
            assert!(ui.focus_key(control));
            key(&mut ui, WINDOW, Key::Char(' '));
            assert_eq!(
                host.take_requests(),
                [RootRequest::ExtensionAction(request)]
            );
        }
    }

    #[test]
    fn narrow_cards_and_developer_controls_fit_and_counts_follow_the_catalog() {
        let window = (600., 400.);
        for appearance in [Appearance::Light, Appearance::Dark] {
            let model = ExtensionsModel {
                island: island(window, SIDEBAR),
                ..sample_model(true)
            };
            assert_eq!(
                ExtensionsFilter::ALL.map(|filter| model.count_for(filter)),
                [3, 2, 1, 1]
            );
            let (ui, _) = page_in(PALETTES[0].spec(appearance), model, window);
            let [x, _, w, _] = rect(&ui, PANEL);
            for control in [
                "extensions-dev-mode-switch",
                SEARCH_FIELD,
                "extensions-load-unpacked",
                "extensions-update-all",
                "ext-toggle-devext789",
                "ext-details-devext789",
                "ext-remove-devext789",
                "ext-pin-devext789",
                "ext-reload-devext789",
                "ext-id-devext789",
            ] {
                let [left, _, width, _] = rect(&ui, control);
                assert!(
                    left >= x && width > 0. && left + width <= x + w,
                    "{control} {left} {width} outside {x} {w}"
                );
            }
            assert!(ui.diagnostics().is_empty(), "{:?}", ui.diagnostics());
        }
    }

    #[test]
    fn escape_clears_only_the_focused_windows_search() {
        let (mut first, _) = page_in(
            PALETTES[0].spec(Appearance::Light),
            sample_model(false),
            WINDOW,
        );
        let (mut second, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(false),
            WINDOW,
        );
        for ui in [&mut first, &mut second] {
            assert!(ui.focus_key(SEARCH_FIELD));
            ui.input(Input::Commit {
                text: "dArK".into(),
            });
            ui.frame(WINDOW.0, WINDOW.1, 0.1);
            assert!(ui.rect_of_key("ext-card-ublock123").is_none());
        }
        key(&mut first, WINDOW, Key::Escape);
        assert!(first.rect_of_key("ext-card-ublock123").is_some());
        assert!(second.rect_of_key("ext-card-ublock123").is_none());
        press_key(&mut second, WINDOW, "extensions-search-clear");
        assert!(second.rect_of_key("ext-card-ublock123").is_some());
    }

    #[test]
    fn builds_clean_in_every_theme_and_developer_mode() {
        for (name, spec) in themes() {
            for dev in [false, true] {
                let (ui, _) = page_in(spec, sample_model(dev), WINDOW);
                assert!(
                    ui.diagnostics().is_empty(),
                    "{name} dev={dev}: {:?}",
                    ui.diagnostics()
                );
                assert_eq!(rect(&ui, PANEL), island(WINDOW, SIDEBAR));
            }
        }
    }

    /// Removing an extension moves the cards after it up, across the rows of
    /// the grid: the keyboard goes to the next card, not to the page's start.
    #[test]
    fn the_keyboard_goes_to_the_neighbour_of_a_removed_extension() {
        #[derive(Clone, Default)]
        struct Gone(Vec<&'static str>);
        let host = host();
        let view_host = host.clone();
        let mut ui = crate::frame::brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
            let gone = cx.read::<Gone>().0.clone();
            let mut model = sample_model(false);
            model
                .extensions
                .retain(|ext| !gone.contains(&ext.id.as_str()));
            element(cx, &model, &view_host, WINDOW.0, WINDOW.1)
        });
        ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
        for (id, next) in [("darkreader456", "devext789"), ("devext789", "ublock123")] {
            assert!(ui.focus_key(&format!("ext-remove-{id}")), "{id}");
            ui.update::<Gone>(|gone| gone.0.push(id));
            ui.settle(WINDOW.0, WINDOW.1, 1.0 / 60.0, 30);
            assert!(
                ui.focused_path()
                    .is_some_and(|path| path.contains(&format!("ext-card-{next}"))),
                "after {id}: {:?}",
                ui.focused_path()
            );
        }
    }

    #[test]
    fn wide_page_lays_cards_two_across_and_narrow_stacks_one_across() {
        let (ui, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(false),
            WINDOW,
        );
        let a = rect(&ui, "ext-card-ublock123");
        let b = rect(&ui, "ext-card-darkreader456");
        let c = rect(&ui, "ext-card-devext789");
        assert_eq!(a[1], b[1], "first two cards sit side by side");
        assert!(b[0] > a[0]);
        assert!(
            c[1] > a[1] && c[0] == a[0],
            "third card starts the second row"
        );
        assert!(
            (a[2] - c[2]).abs() <= 0.5,
            "lone last card keeps equal column width"
        );

        let narrow_model = ExtensionsModel {
            island: island(SMALL, SIDEBAR),
            ..sample_model(false)
        };
        let (small_ui, _) = page_in(PALETTES[0].spec(Appearance::Dark), narrow_model, SMALL);
        assert_eq!(rect(&small_ui, "extensions-rail")[2], RAIL_COMPACT);
        let sa = rect(&small_ui, "ext-card-ublock123");
        let sb = rect(&small_ui, "ext-card-darkreader456");
        assert_eq!(sa[0], sb[0], "narrow page stacks cards single-column");
        assert!(sb[1] > sa[1]);
    }

    #[test]
    fn card_and_toolbar_actions_emit_real_requests() {
        let (mut ui, host) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(true),
            WINDOW,
        );

        // Toggle enable switch (ublock123 is currently enabled -> request enabled: false)
        press_key(&mut ui, WINDOW, "ext-toggle-ublock123");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::SetEnabled { id, enabled: false })] if id == "ublock123"
        ));

        // Toggle pin
        press_key(&mut ui, WINDOW, "ext-pin-ublock123");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::TogglePin(id))] if id == "ublock123"
        ));

        // Reload
        press_key(&mut ui, WINDOW, "ext-reload-devext789");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::Reload(id))] if id == "devext789"
        ));

        // Details opens chrome://extensions/?id=<id>
        press_key(&mut ui, WINDOW, "ext-details-ublock123");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::OpenUrl(url))] if url == "chrome://extensions/?id=ublock123"
        ));

        // Remove
        press_key(&mut ui, WINDOW, "ext-remove-darkreader456");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::Remove(id))] if id == "darkreader456"
        ));

        // Developer mode actions: Load unpacked, Update, toggle dev mode off
        press_key(&mut ui, WINDOW, "extensions-load-unpacked");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(
                ExtensionActionRequest::LoadUnpacked
            )]
        ));
        press_key(&mut ui, WINDOW, "extensions-update-all");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(
                ExtensionActionRequest::UpdateAll
            )]
        ));
        press_key(&mut ui, WINDOW, "extensions-dev-mode-switch");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(
                ExtensionActionRequest::SetDeveloperMode(false)
            )]
        ));

        // Rail tools: Keyboard shortcuts & Chrome Web Store
        press_key(&mut ui, WINDOW, "extensions-link-shortcuts");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::OpenUrl(url))] if url == SHORTCUTS_URL
        ));
        press_key(&mut ui, WINDOW, "extensions-link-web-store");
        assert!(matches!(
            host.take_requests().as_slice(),
            [RootRequest::ExtensionAction(ExtensionActionRequest::OpenUrl(url))] if url == CHROME_WEB_STORE_URL
        ));
    }

    #[test]
    fn tab_reaches_every_control() {
        let mut missed = Vec::new();
        for (window, developer) in [(WINDOW, true), (SMALL, false)] {
            let model = ExtensionsModel {
                island: island(window, SIDEBAR),
                ..sample_model(developer)
            };
            let (mut ui, _) = page_in(PALETTES[0].spec(Appearance::Dark), model, window);
            missed.extend(missed_by_tab(&mut ui, window));
            // The empty state and the clear buttons.
            assert!(ui.focus_key(SEARCH_FIELD));
            ui.input(Input::Commit {
                text: "zzzz".into(),
            });
            ui.frame(window.0, window.1, 1.0 / 60.0);
            assert!(ui.rect_of_key("extensions-empty-state").is_some());
            missed.extend(missed_by_tab(&mut ui, window));
        }
        assert!(missed.is_empty(), "{missed:#?}");
    }

    #[test]
    fn rail_filters_and_live_search_narrow_cards() {
        let (mut ui, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(false),
            WINDOW,
        );
        assert!(ui.rect_of_key("ext-card-ublock123").is_some());
        assert!(ui.rect_of_key("ext-card-darkreader456").is_some());

        // Filter to Disabled
        press_key(&mut ui, WINDOW, "extensions-nav-disabled");
        assert!(ui.rect_of_key("ext-card-ublock123").is_none());
        assert!(ui.rect_of_key("ext-card-darkreader456").is_some());

        // Back to All, then type a search query
        press_key(&mut ui, WINDOW, "extensions-nav-all");
        assert!(ui.focus_key(SEARCH_FIELD));
        ui.input(Input::Commit {
            text: "ublock".into(),
        });
        ui.frame(WINDOW.0, WINDOW.1, 1.0 / 60.0);
        assert!(ui.rect_of_key("ext-card-ublock123").is_some());
        assert!(ui.rect_of_key("ext-card-darkreader456").is_none());

        // Non-matching query shows empty state and Clear search restores all
        ui.input(Input::Commit {
            text: "zzzz".into(),
        });
        ui.frame(WINDOW.0, WINDOW.1, 1.0 / 60.0);
        assert!(ui.rect_of_key("extensions-empty-state").is_some());
        press_key(&mut ui, WINDOW, "extensions-clear-search");
        assert!(ui.rect_of_key("ext-card-ublock123").is_some());
        assert!(ui.rect_of_key("ext-card-darkreader456").is_some());
    }

    #[test]
    fn frameless_page_has_drag_strip_and_split_page_omits_it() {
        let (ui, _) = page_in(
            PALETTES[0].spec(Appearance::Dark),
            sample_model(false),
            WINDOW,
        );
        let strip = rect(&ui, DRAG_STRIP_KEY);
        assert_eq!(strip[3], DRAG_STRIP);
        assert!(ui.window_drag_at(strip[0] + 40.0, strip[1] + DRAG_STRIP / 2.0));

        let split = ExtensionsModel {
            has_top_bar: true,
            ..sample_model(false)
        };
        let (split_ui, _) = page_in(PALETTES[0].spec(Appearance::Dark), split, WINDOW);
        assert!(split_ui.rect_of_key(DRAG_STRIP_KEY).is_none());
    }

    #[test]
    fn url_matcher_matches_root_and_leaves_subpaths_to_chromium() {
        use crate::state::{is_secant_native_page_url, is_tangent_extensions_url};
        for root in [
            "tangent://extensions",
            "tangent://extensions/",
            "chrome://extensions",
            "chrome://extensions/",
            "about:blank#tangent-extensions",
        ] {
            assert!(is_tangent_extensions_url(root), "root {root} should match");
            assert!(
                is_secant_native_page_url(root),
                "root {root} should be native"
            );
        }
        for sub in [
            "chrome://extensions/?id=abcdef",
            "tangent://extensions/?id=abcdef",
            "chrome://extensions/shortcuts",
            "tangent://extensions/shortcuts",
            "chrome://extensions/?chromium=1",
        ] {
            assert!(
                !is_tangent_extensions_url(sub),
                "subpath {sub} must stay in Chromium"
            );
        }
    }
}
