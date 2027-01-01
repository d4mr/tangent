//! The site menu: the popover behind the top bar's sliders button.
//!
//! Every per-site fact on it is Chromium's — one PageInfo session for the
//! page the menu opened on ([`SiteControls`]) — and every write goes back
//! through Chromium's own gateway for it ([`HostEvent::SiteControl`]): a
//! switch moves when Chromium says it moved. The panel hangs from a beak
//! that points at its button, and arrives and leaves on the house panel
//! motion ([`components::presented`] over a [`Presence`]).

use super::anim::Presence;
use super::*;
use crate::host_event::{HostEvent, SiteControlAction};
use crate::state::{PageEngine, SecurityLevel, SiteControls, SiteCookies};
use crate::surfaces::PermissionKind;

const BEAK_H: f32 = 9.0;
pub(super) const PANEL_TOP: f32 =
    crate::state::EDGE_PADDING + crate::state::TOP_BAR_HEIGHT - 2.0 + BEAK_H;
const WEB_STORE: &str = "https://chromewebstore.google.com/category/extensions";
/// macOS's privacy indicators: green for the camera, orange for the mic.
const HUE_CAMERA: f32 = 150.0;
const HUE_MIC: f32 = 58.0;

/// The site menu's own state: whether it is open, which opening it is, and
/// its motion. Facts live in [`crate::state::WindowState::site_controls`].
pub(super) struct SiteMenu {
    presence: Presence,
    /// The current opening. The host's facts and every write carry it.
    generation: u64,
    /// The host's count of ended sessions when this opening began.
    ended_at_open: u64,
}

impl SiteMenu {
    pub(super) fn new() -> Self {
        SiteMenu {
            presence: Presence::default(),
            generation: 0,
            ended_at_open: 0,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Start leaving. False if it was not open.
    pub(super) fn close(&mut self) -> bool {
        let was_open = self.is_open();
        self.presence.set(false);
        was_open
    }

    /// The panel's entry or exit is still under way.
    pub(super) fn is_moving(&self) -> bool {
        self.presence.is_moving()
    }
}

/// One "this site" row: Chromium's words and the control Chromium allows.
pub(crate) struct SettingRow {
    pub(crate) id: String,
    pub(crate) kind: RowKind,
    /// The page is using it right now, in a signal at this hue.
    pub(crate) in_use: Option<f32>,
    pub(crate) title: String,
    pub(crate) state: String,
    pub(crate) control: RowControl,
}

/// What a row is about: its glyph's subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    Permission(PermissionKind),
    Cookies,
    Zoom,
    /// The page plays in WebKit, and the way back.
    Engine,
    /// Always open this site in WebKit.
    EngineRemember,
    /// What a WebKit tab leaves behind.
    EngineNote,
}

pub(crate) enum RowControl {
    None,
    Switch { on: bool, action: SiteControlAction },
    Zoom,
    Engine { on: bool, press: EnginePress },
}

/// What a press on an engine row asks the host for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnginePress {
    SwitchToWebKit,
    BackToChromium,
    Remember(bool),
}

/// The window's facts about the engine rows, beside the session's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EngineContext {
    engine: PageEngine,
    /// True when the active Chromium page is a web page that can enter WebKit.
    can_enter_webkit: bool,
    /// False in a window that keeps nothing (Incognito, a sealed space).
    may_remember: bool,
}

impl EngineContext {
    fn of(state: &crate::state::WindowState) -> Self {
        let can_enter_webkit = state.active_tab_id.is_some()
            && !state.empty_state
            && (state.url_text.starts_with("https://") || state.url_text.starts_with("http://"));
        Self {
            engine: state.page_engine,
            can_enter_webkit,
            may_remember: !state.seal.refuses_durable(),
        }
    }
}

/// Engine rows: on a WebKit page, the switch back, the remember toggle
/// where the window may keep it, and what the tab does without; on a web
/// Chromium page, a manual switch into WebKit for protected video (DRM).
fn engine_rows(facts: &SiteControls, context: EngineContext) -> Vec<SettingRow> {
    if context.engine != PageEngine::WebKit {
        if !context.can_enter_webkit {
            return Vec::new();
        }
        return vec![SettingRow {
            id: "site-engine".into(),
            kind: RowKind::Engine,
            in_use: None,
            title: "Play with WebKit".into(),
            state: "For protected video (DRM)".into(),
            control: RowControl::Engine {
                on: false,
                press: EnginePress::SwitchToWebKit,
            },
        }];
    }
    let control = if facts.engine_switchable {
        RowControl::Engine {
            on: true,
            press: EnginePress::BackToChromium,
        }
    } else {
        RowControl::None
    };
    let mut rows = vec![SettingRow {
        id: "site-engine".into(),
        kind: RowKind::Engine,
        in_use: None,
        title: "Playing with WebKit".into(),
        state: "Switch back to Chromium".into(),
        control,
    }];
    if facts.engine_switchable && context.may_remember {
        let on = facts.engine_remembered;
        rows.push(SettingRow {
            id: "site-engine-remember".into(),
            kind: RowKind::EngineRemember,
            in_use: None,
            title: format!("Always use WebKit for {}", facts.site),
            state: if on { "On" } else { "Off" }.into(),
            control: RowControl::Engine {
                on,
                press: EnginePress::Remember(!on),
            },
        });
    }
    rows.push(SettingRow {
        id: "site-engine-note".into(),
        kind: RowKind::EngineNote,
        in_use: None,
        title: "Extensions don't run in this tab".into(),
        state: "Chromium site settings don't apply".into(),
        control: RowControl::None,
    });
    rows
}

/// The rows, in order: a WebKit page's engine rows, every PageInfo
/// permission, third-party cookies when Chromium shows that control, and
/// zoom.
fn setting_rows(
    facts: Option<&SiteControls>,
    zoom: i32,
    context: EngineContext,
) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    if let Some(facts) = facts {
        rows.extend(engine_rows(facts, context));
        rows.extend(
            facts
                .permissions
                .iter()
                .enumerate()
                .map(|(row, permission)| {
                    let hue = if permission.kind == PermissionKind::Microphone {
                        HUE_MIC
                    } else {
                        HUE_CAMERA
                    };
                    let action = SiteControlAction::Permission { row };
                    SettingRow {
                        id: format!("site-permission-{row}"),
                        kind: RowKind::Permission(permission.kind),
                        in_use: permission.in_use.then_some(hue),
                        title: permission.title.clone(),
                        state: permission.state.clone(),
                        control: if permission.settable {
                            RowControl::Switch {
                                on: permission.on,
                                action,
                            }
                        } else {
                            RowControl::None
                        },
                    }
                }),
        );
        if facts.cookies != SiteCookies::Hidden {
            let allowed = facts.cookies == SiteCookies::Allowed;
            let mut state = String::from(if allowed { "Allowed" } else { "Blocked" });
            if facts.cookies_enforced {
                state.push_str(" by your settings");
            } else if let Some(count) = facts.cookie_sites_allowed {
                // Chromium's count of sites allowed to use cookies here.
                state += &format!(
                    " · {count} site{} allowed",
                    if count == 1 { "" } else { "s" }
                );
            }
            let action = SiteControlAction::ThirdPartyCookies { blocked: allowed };
            let control = if facts.cookies_enforced {
                RowControl::None
            } else {
                RowControl::Switch {
                    on: allowed,
                    action,
                }
            };
            let title = String::from("Third-Party Cookies");
            rows.push(SettingRow {
                id: "site-cookies".into(),
                kind: RowKind::Cookies,
                in_use: None,
                title,
                state,
                control,
            });
        }
    }
    let state = if zoom == 100 {
        String::from("Default")
    } else {
        format!("{zoom}%")
    };
    let title = String::from("Zoom");
    rows.push(SettingRow {
        id: "site-zoom".into(),
        kind: RowKind::Zoom,
        in_use: None,
        title,
        state,
        control: RowControl::Zoom,
    });
    rows
}

impl BrowserFrame {
    pub(super) fn toggle_site_menu(&mut self) {
        let was_open = self.site_menu.is_open();
        self.close_transient_ui();
        if was_open {
            return;
        }
        let ended = self.state.borrow().site_controls_ended;
        let menu = &mut self.site_menu;
        menu.ended_at_open = ended;
        // From wherever a departure left it.
        menu.presence.set(true);
        menu.generation += 1;
        let generation = menu.generation;
        self.emit(HostEvent::TransientUiOpened);
        self.emit(HostEvent::SiteControlsOpened { generation });
    }

    /// Render-time, at the top of the root render before any other borrow:
    /// close if the host ended this opening's session.
    pub(super) fn sync_site_menu(&mut self) {
        let ended = self.state.borrow().site_controls_ended;
        if self.site_menu.is_open() && ended != self.site_menu.ended_at_open {
            self.close_transient_ui();
        }
    }

    fn site_control(&mut self, control: SiteControlAction) {
        self.emit(HostEvent::SiteControl {
            generation: self.site_menu.generation,
            control,
        });
    }

    fn engine_press(&mut self, press: EnginePress) {
        match press {
            EnginePress::SwitchToWebKit => {
                let target = self.state.borrow().active_tab_id.clone();
                if let Some(target) = target {
                    self.leave_site_menu(HostEvent::PageEngineRequested {
                        target,
                        engine: PageEngine::WebKit.wire(),
                    });
                }
            }
            EnginePress::BackToChromium => {
                let target = self.state.borrow().active_tab_id.clone();
                if let Some(target) = target {
                    self.leave_site_menu(HostEvent::PageEngineRequested {
                        target,
                        engine: PageEngine::Chromium.wire(),
                    });
                }
            }
            EnginePress::Remember(remember) => {
                self.emit(HostEvent::WebkitOriginRemembered {
                    generation: self.site_menu.generation,
                    remember,
                });
            }
        }
    }

    /// Every action that leaves the menu's own settings closes it first.
    fn leave_site_menu(&mut self, event: HostEvent) {
        self.close_transient_ui();
        self.emit(event);
    }
}

/// A row of the site menu, as [`SiteMenuProjection::rows`] holds it.
pub(crate) type SiteRow = (String, RowKind, Option<f32>, String, String, Option<bool>);

/// What a chrome drawing the open menu shows: this opening's facts (none
/// until Chromium's push for it lands), the rows they make (zoom's last),
/// and the extensions with the one whose popup is pending.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SiteMenuProjection {
    pub site: Option<String>,
    pub security: Option<SecurityLevel>,
    pub rows: Vec<SiteRow>,
    pub zoom: i32,
    /// Each extension and whether it is pinned.
    pub extensions: Vec<(super::secant_top_bar::Pinned, bool)>,
    pub pending: Option<String>,
    /// The menu's entry, linear `0..=1`: its presence.
    pub arrival: f32,
}

/// A press on a chrome's menu: each does what this menu's control does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SitePress {
    Command(crate::commands::Command),
    Extension(String),
    ExtensionMenu(String),
    Pin(String),
    AddExtensions,
    Manage,
    Toggle(String),
    Security,
    Settings,
    Dismiss,
}

impl BrowserFrame {
    pub(crate) fn site_menu_projection(&self) -> Option<SiteMenuProjection> {
        if !self.site_menu.is_open() {
            return None;
        }
        let state = self.state.borrow();
        let facts = state
            .site_controls
            .clone()
            .filter(|facts| facts.generation == self.site_menu.generation);
        let rows = setting_rows(
            facts.as_ref(),
            state.zoom_percent,
            EngineContext::of(&state),
        )
        .into_iter()
        .map(|row| {
            let switch = match row.control {
                RowControl::Switch { on, .. } | RowControl::Engine { on, .. } => Some(on),
                _ => None,
            };
            (
                row.id.to_string(),
                row.kind,
                row.in_use,
                row.title,
                row.state,
                switch,
            )
        })
        .collect();
        Some(SiteMenuProjection {
            site: facts
                .as_ref()
                .map(|facts| facts.site.clone())
                .filter(|site| !site.is_empty()),
            security: facts.as_ref().map(|facts| facts.security_level),
            rows,
            zoom: state.zoom_percent,
            extensions: state
                .extension_actions
                .iter()
                .map(|action| {
                    let pinned = super::secant_top_bar::Pinned {
                        id: action.id.clone(),
                        title: action.title.clone(),
                        badge: action.badge.clone(),
                        icon: action.icon_png.clone(),
                    };
                    (pinned, action.pinned)
                })
                .collect(),
            pending: self.extension_pending_id.clone(),
            arrival: self.site_menu.presence.progress(),
        })
    }

    /// A press on a chrome's menu, through the paths this menu's own
    /// controls take.
    pub(crate) fn site_menu_from_chrome(&mut self, press: SitePress) {
        if !self.site_menu.is_open() {
            return;
        }
        match press {
            SitePress::Command(command) => {
                // A page key closes the menu first; the zoom steps keep it.
                if !matches!(
                    command,
                    crate::commands::Command::ZoomIn
                        | crate::commands::Command::ZoomOut
                        | crate::commands::Command::ActualSize
                ) {
                    self.close_transient_ui();
                }
                self.run_command(command);
            }
            SitePress::Extension(id) => self.run_extension_action(id, None),
            // Keep the site menu open while the native context menu tracks:
            // Pin/Unpin updates in place, and commands that leave the menu
            // (Options, Manage, Remove) end the host's site controls session.
            SitePress::ExtensionMenu(id) => self.emit(HostEvent::ExtensionContextRequested { id }),
            SitePress::Pin(id) => self.emit(HostEvent::ExtensionPinToggled { id }),
            SitePress::AddExtensions => self.leave_site_menu(HostEvent::Navigate {
                target: "new_tab",
                input: WEB_STORE.into(),
            }),
            SitePress::Manage => self.leave_site_menu(HostEvent::ExtensionsManage),
            SitePress::Toggle(id) => {
                let control = {
                    let state = self.state.borrow();
                    let facts = state
                        .site_controls
                        .clone()
                        .filter(|facts| facts.generation == self.site_menu.generation);
                    setting_rows(
                        facts.as_ref(),
                        state.zoom_percent,
                        EngineContext::of(&state),
                    )
                    .into_iter()
                    .find(|row| row.id.as_str() == id)
                    .map(|row| row.control)
                };
                match control {
                    Some(RowControl::Switch { action, .. }) => self.site_control(action),
                    Some(RowControl::Engine { press, .. }) => self.engine_press(press),
                    _ => {}
                }
            }
            SitePress::Security => self.leave_site_menu(HostEvent::SiteSettingsRequested {
                page: None,
                anchor: None,
            }),
            SitePress::Settings => {
                self.site_control(SiteControlAction::SiteSettings);
                self.close_transient_ui();
            }
            SitePress::Dismiss => self.close_transient_ui(),
        }
    }
}

#[cfg(test)]
#[path = "menus_tests.rs"]
mod tests;
