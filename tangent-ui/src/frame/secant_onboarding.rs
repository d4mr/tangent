//! Tangent first-run onboarding drawn by Secant (`docs/onboarding-spec.md`).
//!
//! Aesthetic direction (locked): Dusk Atelier
//! - Beat 0 (Arrival): Open Canvas directly over `dusk-arrival.png` (zero card,
//!   zero box). Tilted Tangent mark, serif display headline, one subtitle line,
//!   tactile alabaster `Begin ->` pill, quiet top-right Sound + Skip controls.
//! - Beat 1 (Import): Full-window 2-Pane Migration Studio inside ONE
//!   architectural glass sheet (`Smoked Crystal` in dark mode, `Frosted Alabaster`
//!   in light mode) over `dusk-import.png`, split by a 1px vertical hairline.
//!   Left pane lists all N detected browser profiles with routing, toggles, and
//!   a 1-open-row category accordion. Right pane shows the live summary board of
//!   all created Tangent Profiles with mini browser icon + profile count badges
//!   and live Spaces / Bookmarks / History / Logins / Sessions manifests.
//! - Beat 2 (Tone) & Beat 3 (Home): Live Tangent sidebar stays open on the left;
//!   a compact single-plane glass panel floats on the right over Dusk Atelier.
//!
//! Zero nested glass panels, zero em dashes in user-facing copy.

use std::cell::RefCell;

use secant::paint::{Backdrop, Fit, Shadow};
use secant::prelude::*;
use secant::text::Font;

use crate::onboarding::{
    BrowserKind, ImportCategoryMask, ImportRunState, OnboardingBeat, OnboardingController,
    PermissionGatedBrowser, SearchEngineChoice, SourceProfile, TargetProfileId,
    TargetProfileSummary,
};
use crate::theme::PRESETS;

/// Embedded Dusk Atelier canvases (`1344x896` PNG — fits inside Secant's 2048 atlas).
pub const DUSK_ARRIVAL_PNG: &[u8] = include_bytes!("../../assets/onboarding/dusk-arrival.png");
pub const DUSK_IMPORT_PNG: &[u8] = include_bytes!("../../assets/onboarding/dusk-import.png");

/// Actions emitted by the onboarding Secant view back to its controller / host.
#[derive(Clone, Debug, PartialEq)]
pub enum OnboardingAction {
    ToggleSound,
    Skip,
    Advance,
    Back,
    ToggleSource { source_id: String, enabled: bool },
    ToggleExpandSource { source_id: String },
    CycleSourceTarget { source_id: String },
    ToggleCategory { source_id: String, category: OnboardingCategoryField },
    CreateTargetProfile { name: String },
    RemoveTargetProfile { target_id: TargetProfileId },
    RequestFolderAccess { browser: BrowserKind },
    StartImport,
    SelectPreset(usize),
    SelectGrain(f32),
    SelectSearchEngine(SearchEngineChoice),
    ToggleDefaultBrowser,
    ToggleKeepInDock,
    ToggleCrashReports,
    CompleteOnboarding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingCategoryField {
    Spaces,
    Bookmarks,
    History,
    Logins,
    Sessions,
}

/// Immutable projection painted by `secant_onboarding::element`.
#[derive(Clone, Debug, PartialEq)]
pub struct OnboardingViewModel {
    pub beat: OnboardingBeat,
    pub dark: bool,
    pub sidebar_width: f32,
    pub sound_muted: bool,
    pub sources: Vec<SourceRowModel>,
    pub permission_gated: Vec<PermissionGatedBrowser>,
    pub target_summaries: Vec<TargetProfileSummary>,
    pub expanded_source_id: Option<String>,
    pub any_source_enabled: bool,
    pub requires_keychain_unlock: bool,
    pub import_run: ImportRunState,
    pub selected_preset_index: usize,
    pub grain: f32,
    pub search_engine: SearchEngineChoice,
    pub make_default_browser: bool,
    pub keep_in_dock: bool,
    pub crash_reports: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRowModel {
    pub id: String,
    pub browser: BrowserKind,
    pub display_name: String,
    pub enabled: bool,
    pub target_profile_id: TargetProfileId,
    pub target_profile_name: String,
    pub categories: ImportCategoryMask,
    pub spaces_count: usize,
    pub favorites_count: usize,
    pub bookmarks_count: usize,
    pub has_history: bool,
    pub has_logins: bool,
    pub has_sessions: bool,
}

impl OnboardingViewModel {
    pub fn capture(ctrl: &OnboardingController, dark: bool, sidebar_width: f32) -> Self {
        let target_summaries = ctrl.target_summaries();
        let snapshot = ctrl.snapshot();
        let sources: Vec<SourceRowModel> = snapshot
            .map(|snap| {
                snap.sources
                    .iter()
                    .filter_map(|src| project_source_row(src, ctrl))
                    .collect()
            })
            .unwrap_or_default();
        let permission_gated = snapshot
            .map(|snap| snap.permission_gated.clone())
            .unwrap_or_default();

        Self {
            beat: ctrl.beat,
            dark,
            sidebar_width,
            sound_muted: ctrl.sound_muted,
            sources,
            permission_gated,
            target_summaries,
            expanded_source_id: ctrl.expanded_source_id.clone(),
            any_source_enabled: ctrl.plan.any_source_enabled(),
            requires_keychain_unlock: ctrl.plan.requires_keychain_unlock(),
            import_run: ctrl.import_run.clone(),
            selected_preset_index: ctrl.selected_preset_index,
            grain: ctrl.grain,
            search_engine: ctrl.search_engine,
            make_default_browser: ctrl.make_default_browser,
            keep_in_dock: ctrl.keep_in_dock,
            crash_reports: ctrl.crash_reports,
        }
    }
}

fn project_source_row(src: &SourceProfile, ctrl: &OnboardingController) -> Option<SourceRowModel> {
    let routing = ctrl.plan.routings.iter().find(|r| r.source_id == src.id)?;
    let target_name = ctrl
        .plan
        .targets
        .iter()
        .find(|t| t.id == routing.target_profile_id)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| "Personal".to_string());

    Some(SourceRowModel {
        id: src.id.clone(),
        browser: src.browser,
        display_name: src.display_name.clone(),
        enabled: routing.enabled,
        target_profile_id: routing.target_profile_id.clone(),
        target_profile_name: target_name,
        categories: routing.categories,
        spaces_count: src.categories.spaces.len(),
        favorites_count: src.categories.favorites_count,
        bookmarks_count: src.categories.bookmarks_count,
        has_history: src.categories.has_history,
        has_logins: src.categories.has_logins,
        has_sessions: src.categories.has_sessions,
    })
}

/// Thread-local decoded painting cache (decoded once per thread).
struct PaintingCache {
    arrival: Option<Bitmap>,
    import: Option<Bitmap>,
}

thread_local! {
    static PAINTINGS: RefCell<PaintingCache> = const {
        RefCell::new(PaintingCache { arrival: None, import: None })
    };
}

fn arrival_bitmap() -> Option<Bitmap> {
    PAINTINGS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.arrival.is_none() {
            cache.arrival = Bitmap::from_png(DUSK_ARRIVAL_PNG).ok();
        }
        cache.arrival.clone()
    })
}

fn import_bitmap() -> Option<Bitmap> {
    PAINTINGS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.import.is_none() {
            cache.import = Bitmap::from_png(DUSK_IMPORT_PNG).ok();
        }
        cache.import.clone()
    })
}

/// Dusk Atelier palette switching cleanly between Smoked Crystal (Dark) and
/// Frosted Alabaster (Light).
#[derive(Clone, Copy)]
struct Palette {
    sheet_fill: Paint,
    sheet_border: Paint,
    hairline: Paint,
    row_hover: Paint,
    ink_primary: Paint,
    ink_secondary: Paint,
    ink_muted: Paint,
    accent: Paint,
    cta_bg: Paint,
    cta_fg: Paint,
    toggle_on: Paint,
    toggle_off: Paint,
}

impl Palette {
    fn for_mode(dark: bool) -> Self {
        if dark {
            // Smoked Crystal
            Self {
                sheet_fill: Paint::Rgba([0.075, 0.090, 0.122, 0.74]),
                sheet_border: Paint::Rgba([1.0, 0.97, 0.92, 0.14]),
                hairline: Paint::Rgba([1.0, 0.97, 0.92, 0.10]),
                row_hover: Paint::Rgba([1.0, 0.97, 0.92, 0.055]),
                ink_primary: Paint::Rgba([0.965, 0.945, 0.910, 0.98]),
                ink_secondary: Paint::Rgba([0.840, 0.815, 0.775, 0.84]),
                ink_muted: Paint::Rgba([0.730, 0.705, 0.675, 0.64]),
                accent: Paint::Rgba([0.886, 0.663, 0.431, 1.0]),
                cta_bg: Paint::Rgba([0.965, 0.941, 0.898, 0.97]),
                cta_fg: Paint::Rgba([0.098, 0.110, 0.141, 1.0]),
                toggle_on: Paint::Rgba([0.886, 0.663, 0.431, 0.95]),
                toggle_off: Paint::Rgba([1.0, 1.0, 1.0, 0.18]),
            }
        } else {
            // Frosted Alabaster
            Self {
                sheet_fill: Paint::Rgba([0.965, 0.945, 0.910, 0.80]),
                sheet_border: Paint::Rgba([0.24, 0.19, 0.14, 0.14]),
                hairline: Paint::Rgba([0.24, 0.19, 0.14, 0.11]),
                row_hover: Paint::Rgba([0.24, 0.19, 0.14, 0.05]),
                ink_primary: Paint::Rgba([0.118, 0.110, 0.102, 0.96]),
                ink_secondary: Paint::Rgba([0.255, 0.235, 0.215, 0.84]),
                ink_muted: Paint::Rgba([0.390, 0.365, 0.335, 0.68]),
                accent: Paint::Rgba([0.690, 0.395, 0.190, 1.0]),
                cta_bg: Paint::Rgba([0.125, 0.122, 0.118, 0.96]),
                cta_fg: Paint::Rgba([0.975, 0.955, 0.920, 1.0]),
                toggle_on: Paint::Rgba([0.690, 0.395, 0.190, 0.95]),
                toggle_off: Paint::Rgba([0.24, 0.19, 0.14, 0.20]),
            }
        }
    }
}

fn browser_tint(browser: BrowserKind) -> Paint {
    match browser {
        BrowserKind::Arc => Paint::Rgba([0.38, 0.44, 0.95, 0.95]),
        BrowserKind::Chrome => Paint::Rgba([0.26, 0.56, 0.92, 0.95]),
        BrowserKind::Dia => Paint::Rgba([0.86, 0.47, 0.32, 0.95]),
        BrowserKind::Brave => Paint::Rgba([0.94, 0.38, 0.18, 0.95]),
        BrowserKind::Edge => Paint::Rgba([0.14, 0.66, 0.78, 0.95]),
        BrowserKind::Firefox => Paint::Rgba([0.95, 0.52, 0.18, 0.95]),
        BrowserKind::Zen => Paint::Rgba([0.56, 0.64, 0.52, 0.95]),
    }
}

fn browser_monogram(browser: BrowserKind) -> &'static str {
    match browser {
        BrowserKind::Arc => "A",
        BrowserKind::Chrome => "C",
        BrowserKind::Dia => "D",
        BrowserKind::Brave => "B",
        BrowserKind::Edge => "E",
        BrowserKind::Firefox => "F",
        BrowserKind::Zen => "Z",
    }
}

/// Callback sink type used by the Secant onboarding element tree.
pub type ActionSink = std::rc::Rc<dyn Fn(OnboardingAction)>;

/// Build the full Secant element tree for the current onboarding beat.
pub fn element(cx: &mut Cx, model: &OnboardingViewModel, emit: &ActionSink) -> El {
    let palette = Palette::for_mode(model.dark);
    match model.beat {
        OnboardingBeat::Arrival => arrival_view(model, palette, emit),
        OnboardingBeat::Import => import_studio_view(cx, model, palette, emit),
        OnboardingBeat::Tone => tone_view(model, palette, emit),
        OnboardingBeat::Home => home_view(model, palette, emit),
        OnboardingBeat::Completed => el().pass_through().decorative(),
    }
}

fn backdrop_canvas(bmp: Option<Bitmap>, fallback_dark: bool) -> El {
    if let Some(bitmap) = bmp {
        image(&bitmap)
            .left(0.0)
            .top(0.0)
            .right(0.0)
            .bottom(0.0)
            .fit(Fit::Cover)
            .decorative()
    } else {
        el().left(0.0)
            .top(0.0)
            .right(0.0)
            .bottom(0.0)
            .fill(if fallback_dark {
                Paint::Rgba([0.09, 0.11, 0.14, 1.0])
            } else {
                Paint::Rgba([0.92, 0.89, 0.84, 1.0])
            })
            .decorative()
    }
}

fn top_utility_bar(model: &OnboardingViewModel, emit: &ActionSink, on_dark_canvas: bool) -> El {
    let fg = if on_dark_canvas || model.dark {
        Paint::Rgba([0.95, 0.93, 0.89, 0.82])
    } else {
        Paint::Rgba([0.16, 0.14, 0.12, 0.80])
    };
    let sound_label = if model.sound_muted { "Sound off" } else { "Sound on" };
    let e_sound = emit.clone();
    let e_skip = emit.clone();

    row()
        .right(24.0)
        .top(18.0)
        .gap(16.0)
        .align(Align::Center)
        .child(
            el().key("onboarding-sound-toggle")
                .padding_xy(8.0, 5.0)
                .radius(8.0)
                .on_press(move |_| e_sound(OnboardingAction::ToggleSound))
                .child(text(sound_label).font_size(12.5).weight(500.0).ink(fg)),
        )
        .child(
            el().key("onboarding-skip")
                .padding_xy(8.0, 5.0)
                .radius(8.0)
                .on_press(move |_| e_skip(OnboardingAction::Skip))
                .child(text("Skip").font_size(12.5).weight(500.0).ink(fg)),
        )
}

/// Beat 0: Open Canvas Arrival — zero card, zero box over `dusk-arrival.png`.
fn arrival_view(model: &OnboardingViewModel, _palette: Palette, emit: &ActionSink) -> El {
    let scrim = Gradient::horizontal()
        .stop(0.0, Paint::Rgba([0.06, 0.08, 0.11, 0.62]))
        .stop(0.54, Paint::Rgba([0.06, 0.08, 0.11, 0.24]))
        .stop(1.0, Paint::Rgba([0.06, 0.08, 0.11, 0.0]));

    let e_begin = emit.clone();
    let badge = el()
        .size(44.0, 44.0)
        .radius(13.0)
        .squircle()
        .fill(Paint::Rgba([0.96, 0.94, 0.90, 0.96]))
        .shadow(Shadow::drop(10.0, 24.0).paint(Paint::black(0.32)))
        .align(Align::Center)
        .justify(Justify::Center)
        .child(
            text("T")
                .font(Font::Family("Fraunces"))
                .font_size(24.0)
                .weight(700.0)
                .ink(Paint::Rgba([0.24, 0.27, 0.68, 1.0])),
        );

    let begin_btn = el()
        .key("onboarding-begin")
        .height(44.0)
        .padding_xy(24.0, 0.0)
        .radius(22.0)
        .fill(Paint::Rgba([0.965, 0.941, 0.898, 0.97]))
        .shadow(Shadow::drop(8.0, 22.0).paint(Paint::black(0.28)))
        .align(Align::Center)
        .justify(Justify::Center)
        .on_press(move |_| e_begin(OnboardingAction::Advance))
        .child(
            text("Begin ->")
                .font_size(14.5)
                .weight(600.0)
                .ink(Paint::Rgba([0.10, 0.11, 0.14, 1.0])),
        );

    let hero_copy = column()
        .left(64.0)
        .top(128.0)
        .width(460.0)
        .gap(18.0)
        .align(Align::Start)
        .child(badge)
        .child(
            text("A calmer place on the web.")
                .font(Font::Family("Fraunces"))
                .font_size(44.0)
                .line_height(1.08)
                .weight(500.0)
                .ink(Paint::Rgba([0.98, 0.96, 0.92, 0.98])),
        )
        .child(
            text("Spaces, quiet glass, and a browser built to stay out of your way.")
                .font_size(15.5)
                .line_height(1.48)
                .weight(400.0)
                .ink(Paint::Rgba([0.91, 0.89, 0.84, 0.84])),
        )
        .child(el().height(8.0))
        .child(begin_btn);

    stack()
        .key("onboarding-beat-arrival")
        .left(0.0)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .child(backdrop_canvas(arrival_bitmap(), true))
        .child(
            el().left(0.0)
                .top(0.0)
                .right(0.0)
                .bottom(0.0)
                .fill(scrim)
                .pass_through()
                .decorative(),
        )
        .child(hero_copy)
        .child(top_utility_bar(model, emit, true))
}

/// Beat 1: Full-window 2-Pane Migration Studio inside ONE architectural glass sheet.
fn import_studio_view(
    cx: &mut Cx,
    model: &OnboardingViewModel,
    p: Palette,
    emit: &ActionSink,
) -> El {
    let new_profile_name = cx.component("onboarding", |cx| cx.state("new-profile-name", String::new));

    let left_pane = import_left_pane(model, p, emit);
    let right_pane = import_right_pane(model, p, emit, new_profile_name);

    let body = row()
        .grow()
        .fill_width()
        .child(left_pane)
        .child(el().width(1.0).fill_height().fill(p.hairline))
        .child(right_pane);

    let footer = import_footer(model, p, emit);

    let sheet = column()
        .key("onboarding-migration-sheet")
        .left(44.0)
        .top(56.0)
        .right(44.0)
        .bottom(36.0)
        .radius(20.0)
        .squircle()
        .clip()
        .backdrop(Backdrop::blur(32.0).saturate(1.22).refract(4.0))
        .fill(p.sheet_fill)
        .border(1.0, p.sheet_border)
        .shadow(Shadow::drop(22.0, 56.0).paint(Paint::black(if model.dark { 0.44 } else { 0.16 })))
        .child(body)
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(footer);

    stack()
        .key("onboarding-beat-import")
        .left(0.0)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .child(backdrop_canvas(import_bitmap(), model.dark))
        .child(sheet)
        .child(top_utility_bar(model, emit, false))
}

fn import_left_pane(model: &OnboardingViewModel, p: Palette, emit: &ActionSink) -> El {
    let mut list = column().fill_width().gap(2.0).scroll().grow();

    if model.sources.is_empty() && model.permission_gated.is_empty() {
        list = list.child(
            column()
                .padding_xy(24.0, 28.0)
                .gap(6.0)
                .child(
                    text("No browser profiles detected yet.")
                        .font_size(14.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                )
                .child(
                    text("You can start fresh now and import from Tangent Settings anytime.")
                        .font_size(12.5)
                        .ink(p.ink_muted),
                ),
        );
    }

    for src in &model.sources {
        let expanded = model.expanded_source_id.as_deref() == Some(src.id.as_str());
        list = list.child(source_profile_row(src, expanded, p, emit));
        list = list.child(el().height(1.0).fill_width().fill(p.hairline));
    }

    for gated in &model.permission_gated {
        let browser = gated.browser;
        let e_grant = emit.clone();
        list = list.child(
            row()
                .fill_width()
                .padding_xy(24.0, 12.0)
                .align(Align::Center)
                .justify(Justify::Between)
                .child(
                    row()
                        .gap(10.0)
                        .align(Align::Center)
                        .child(mini_browser_dot(browser))
                        .child(
                            column()
                                .gap(2.0)
                                .child(
                                    text(browser.display_name())
                                        .font_size(13.5)
                                        .weight(500.0)
                                        .ink(p.ink_primary),
                                )
                                .child(
                                    text("macOS folder access needed to inspect profiles.")
                                        .font_size(11.5)
                                        .ink(p.ink_muted),
                                ),
                        ),
                )
                .child(
                    el().padding_xy(10.0, 5.0)
                        .radius(7.0)
                        .border(1.0, p.hairline)
                        .on_press(move |_| {
                            e_grant(OnboardingAction::RequestFolderAccess { browser })
                        })
                        .child(
                            text("Grant access")
                                .font_size(12.0)
                                .weight(500.0)
                                .ink(p.ink_primary),
                        ),
                ),
        );
        list = list.child(el().height(1.0).fill_width().fill(p.hairline));
    }

    column()
        .grow_by(1.05)
        .fill_height()
        .child(
            column()
                .padding_xy(24.0, 20.0)
                .gap(4.0)
                .child(
                    text("Found on this Mac")
                        .font(Font::Family("Fraunces"))
                        .font_size(20.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                )
                .child(
                    text("Choose which profiles to bring in and where each one lands.")
                        .font_size(12.5)
                        .ink(p.ink_secondary),
                ),
        )
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(list)
}

fn source_profile_row(
    src: &SourceRowModel,
    expanded: bool,
    p: Palette,
    emit: &ActionSink,
) -> El {
    let id_expand = src.id.clone();
    let id_route = src.id.clone();
    let id_toggle = src.id.clone();
    let next_enabled = !src.enabled;

    let e_expand = emit.clone();
    let e_route = emit.clone();
    let e_toggle = emit.clone();

    let summary_text = format_source_counts(src);

    let header = row()
        .fill_width()
        .padding_xy(24.0, 12.0)
        .gap(12.0)
        .align(Align::Center)
        .child(
            row()
                .grow()
                .gap(10.0)
                .align(Align::Center)
                .on_press(move |_| {
                    e_expand(OnboardingAction::ToggleExpandSource {
                        source_id: id_expand.clone(),
                    })
                })
                .child(mini_browser_dot(src.browser))
                .child(
                    column()
                        .gap(2.0)
                        .child(
                            text(format!("{} · {}", src.browser.display_name(), src.display_name))
                                .font_size(13.5)
                                .weight(500.0)
                                .ink(if src.enabled { p.ink_primary } else { p.ink_muted }),
                        )
                        .child(
                            text(summary_text)
                                .font_size(11.5)
                                .ink(p.ink_muted),
                        ),
                ),
        )
        .child(
            el().key(format!("route-{}", src.id))
                .padding_xy(9.0, 4.0)
                .radius(6.0)
                .border(1.0, p.hairline)
                .on_press(move |_| {
                    e_route(OnboardingAction::CycleSourceTarget {
                        source_id: id_route.clone(),
                    })
                })
                .child(
                    text(format!("-> {}", src.target_profile_name))
                        .font_size(11.5)
                        .weight(500.0)
                        .ink(if src.enabled { p.ink_secondary } else { p.ink_muted }),
                ),
        )
        .child(toggle_pill(
            &format!("toggle-{}", src.id),
            src.enabled,
            p,
            move |_| {
                e_toggle(OnboardingAction::ToggleSource {
                    source_id: id_toggle.clone(),
                    enabled: next_enabled,
                })
            },
        ));

    let mut container = column().fill_width().child(header);

    if expanded && src.enabled {
        let mut chips = row()
            .fill_width()
            .padding_xy(54.0, 8.0)
            .gap(8.0)
            .wrap();

        if src.spaces_count > 0 || src.favorites_count > 0 {
            chips = chips.child(category_chip(
                &src.id,
                OnboardingCategoryField::Spaces,
                format!("Spaces ({})", src.spaces_count),
                src.categories.spaces,
                p,
                emit,
            ));
        }
        if src.bookmarks_count > 0 {
            chips = chips.child(category_chip(
                &src.id,
                OnboardingCategoryField::Bookmarks,
                format!("Bookmarks ({})", src.bookmarks_count),
                src.categories.bookmarks,
                p,
                emit,
            ));
        }
        if src.has_history {
            chips = chips.child(category_chip(
                &src.id,
                OnboardingCategoryField::History,
                "History".to_string(),
                src.categories.history,
                p,
                emit,
            ));
        }
        if src.has_logins {
            chips = chips.child(category_chip(
                &src.id,
                OnboardingCategoryField::Logins,
                "Logins".to_string(),
                src.categories.logins,
                p,
                emit,
            ));
        }
        if src.has_sessions {
            chips = chips.child(category_chip(
                &src.id,
                OnboardingCategoryField::Sessions,
                "Sessions".to_string(),
                src.categories.sessions,
                p,
                emit,
            ));
        }

        container = container.child(chips).child(el().height(6.0));
    }

    container
}

fn category_chip(
    source_id: &str,
    field_kind: OnboardingCategoryField,
    label: String,
    active: bool,
    p: Palette,
    emit: &ActionSink,
) -> El {
    let sid = source_id.to_string();
    let e = emit.clone();
    el().padding_xy(9.0, 4.0)
        .radius(6.0)
        .fill(if active { p.row_hover } else { Paint::Clear })
        .border(1.0, if active { p.accent } else { p.hairline })
        .on_press(move |_| {
            e(OnboardingAction::ToggleCategory {
                source_id: sid.clone(),
                category: field_kind,
            })
        })
        .child(
            text(label)
                .font_size(11.5)
                .weight(if active { 500.0 } else { 400.0 })
                .ink(if active { p.ink_primary } else { p.ink_muted }),
        )
}

fn import_right_pane(
    model: &OnboardingViewModel,
    p: Palette,
    emit: &ActionSink,
    new_profile_name: State<String>,
) -> El {
    let mut cards = column().fill_width().gap(0.0).scroll().grow();

    for summary in &model.target_summaries {
        let can_remove = !summary.is_existing
            && summary.enabled_source_ids.is_empty()
            && model.target_summaries.len() > 1;
        cards = cards.child(target_profile_summary_row(summary, can_remove, p, emit));
        cards = cards.child(el().height(1.0).fill_width().fill(p.hairline));
    }

    // Inline "+ New profile" creation row
    let e_create = emit.clone();
    let state_submit = new_profile_name.clone();
    let state_btn = new_profile_name.clone();
    let e_btn = emit.clone();

    let create_row = row()
        .fill_width()
        .padding_xy(24.0, 12.0)
        .gap(8.0)
        .align(Align::Center)
        .child(
            field(new_profile_name)
                .key("onboarding-new-profile-input")
                .grow()
                .font_size(12.5)
                .placeholder("New Tangent profile name…")
                .label("New Tangent profile name")
                .on_submit(move |act| {
                    let name = state_submit.get(act);
                    if !name.trim().is_empty() {
                        e_create(OnboardingAction::CreateTargetProfile { name });
                        state_submit.set(act, String::new());
                    }
                }),
        )
        .child(
            el().key("onboarding-add-profile")
                .padding_xy(10.0, 5.0)
                .radius(6.0)
                .border(1.0, p.hairline)
                .on_press(move |act| {
                    let name = state_btn.get(act);
                    let chosen = if name.trim().is_empty() {
                        "Work".to_string()
                    } else {
                        name
                    };
                    e_btn(OnboardingAction::CreateTargetProfile { name: chosen });
                    state_btn.set(act, String::new());
                })
                .child(
                    text("+ New profile")
                        .font_size(12.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                ),
        );

    column()
        .grow_by(0.95)
        .fill_height()
        .child(
            column()
                .padding_xy(24.0, 20.0)
                .gap(4.0)
                .child(
                    text("Your Tangent profiles")
                        .font(Font::Family("Fraunces"))
                        .font_size(20.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                )
                .child(
                    text("Each profile keeps its own cookies, sessions, logins, and Spaces.")
                        .font_size(12.5)
                        .ink(p.ink_secondary),
                ),
        )
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(cards)
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(create_row)
}

fn target_profile_summary_row(
    summary: &TargetProfileSummary,
    can_remove: bool,
    p: Palette,
    emit: &ActionSink,
) -> El {
    let mut badges = row().gap(8.0).align(Align::Center).wrap();
    for badge in &summary.browser_badges {
        badges = badges.child(
            row()
                .gap(5.0)
                .padding_xy(7.0, 3.0)
                .radius(99.0)
                .fill(p.row_hover)
                .align(Align::Center)
                .child(mini_browser_dot(badge.browser))
                .child(
                    text(format!("{} {}", badge.browser.display_name(), badge.profile_count))
                        .font_size(11.5)
                        .weight(500.0)
                        .ink(p.ink_primary),
                ),
        );
    }
    if can_remove {
        let tid = summary.id.clone();
        let e = emit.clone();
        badges = badges.child(
            el().key(format!("remove-target-{}", summary.id.as_str()))
                .padding_xy(6.0, 2.0)
                .radius(5.0)
                .on_press(move |_| {
                    e(OnboardingAction::RemoveTargetProfile {
                        target_id: tid.clone(),
                    })
                })
                .child(text("Remove").font_size(11.0).ink(p.ink_muted)),
        );
    }

    let mut manifest_parts: Vec<String> = Vec::new();
    if !summary.space_names.is_empty() {
        manifest_parts.push(format!("{} spaces", summary.space_names.len()));
    }
    if summary.favorites_count > 0 {
        manifest_parts.push(format!("{} favorites", summary.favorites_count));
    }
    if summary.bookmarks_count > 0 {
        manifest_parts.push(format!("{} bookmarks", summary.bookmarks_count));
    }
    if summary.importing_history {
        manifest_parts.push("History".to_string());
    }
    if summary.importing_logins {
        manifest_parts.push("Logins".to_string());
    }
    if summary.importing_sessions {
        manifest_parts.push("Sessions".to_string());
    }

    let manifest_line = if manifest_parts.is_empty() {
        "Clean profile with no imported data".to_string()
    } else {
        manifest_parts.join(" · ")
    };

    let mut col = column()
        .fill_width()
        .padding_xy(24.0, 14.0)
        .gap(7.0)
        .child(
            row()
                .fill_width()
                .align(Align::Center)
                .justify(Justify::Between)
                .child(
                    text(&summary.name)
                        .font_size(14.5)
                        .weight(600.0)
                        .ink(p.ink_primary),
                )
                .child(badges),
        )
        .child(
            text(manifest_line)
                .font_size(12.0)
                .ink(p.ink_secondary),
        );

    if let Some((browser, ref prof_name)) = summary.primary_session_source {
        if summary.enabled_source_ids.len() > 1 {
            col = col.child(
                text(format!(
                    "Primary sessions: {} ({}). Other browsers backfill unique sites.",
                    browser.display_name(),
                    prof_name
                ))
                .font_size(11.0)
                .ink(p.ink_muted),
            );
        }
    }

    col
}

fn import_footer(model: &OnboardingViewModel, p: Palette, emit: &ActionSink) -> El {
    let e_back = emit.clone();
    let e_skip = emit.clone();
    let e_import = emit.clone();

    let status_note = match &model.import_run {
        ImportRunState::Running { progress, .. } => format!(
            "Importing ({}/{}) · {}",
            progress.completed_sources, progress.total_sources, progress.current_label
        ),
        ImportRunState::Failed { message, .. } => format!("Import paused: {message}"),
        _ if model.requires_keychain_unlock => {
            "macOS will ask once for your Keychain password to unlock logins and sessions."
                .to_string()
        }
        _ => "Everything stays local on this Mac.".to_string(),
    };

    let cta_label = if matches!(model.import_run, ImportRunState::Running { .. }) {
        "Importing…"
    } else if model.any_source_enabled {
        "Import & continue ->"
    } else {
        "Continue fresh ->"
    };
    let will_import = model.any_source_enabled;

    row()
        .fill_width()
        .padding_xy(24.0, 14.0)
        .align(Align::Center)
        .justify(Justify::Between)
        .child(
            row()
                .gap(12.0)
                .align(Align::Center)
                .child(
                    el().padding_xy(10.0, 6.0)
                        .radius(8.0)
                        .on_press(move |_| e_back(OnboardingAction::Back))
                        .child(text("Back").font_size(13.0).ink(p.ink_secondary)),
                )
                .child(text(status_note).font_size(12.0).ink(p.ink_muted)),
        )
        .child(
            row()
                .gap(12.0)
                .align(Align::Center)
                .child(
                    el().padding_xy(10.0, 6.0)
                        .radius(8.0)
                        .on_press(move |_| e_skip(OnboardingAction::Advance))
                        .child(text("Start empty").font_size(13.0).ink(p.ink_secondary)),
                )
                .child(
                    el().key("onboarding-import-continue")
                        .height(36.0)
                        .padding_xy(18.0, 0.0)
                        .radius(18.0)
                        .fill(p.cta_bg)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .on_press(move |_| {
                            if will_import {
                                e_import(OnboardingAction::StartImport);
                            } else {
                                e_import(OnboardingAction::Advance);
                            }
                        })
                        .child(
                            text(cta_label)
                                .font_size(13.0)
                                .weight(600.0)
                                .ink(p.cta_fg),
                        ),
                ),
        )
}

/// Beat 2: Live Tone — real Tangent sidebar visible on left, compact glass card on right.
fn tone_view(model: &OnboardingViewModel, p: Palette, emit: &ActionSink) -> El {
    let mut swatches = row().gap(10.0).wrap();
    for (idx, preset) in PRESETS.iter().enumerate() {
        let selected = model.selected_preset_index == idx;
        let e = emit.clone();
        let seed = preset.seed().to_hsla();
        let swatch_paint = Paint::hsla(seed.h, seed.s, seed.l, 1.0);
        swatches = swatches.child(
            el().key(format!("preset-{idx}"))
                .size(34.0, 34.0)
                .radius(17.0)
                .fill(swatch_paint)
                .border(
                    if selected { 2.5 } else { 1.0 },
                    if selected { p.ink_primary } else { p.hairline },
                )
                .on_press(move |_| e(OnboardingAction::SelectPreset(idx))),
        );
    }

    let mut grain_row = row().gap(8.0).wrap();
    for (label, value) in [
        ("Off", 0.0_f32),
        ("Subtle", 0.25_f32),
        ("Paper", 0.55_f32),
        ("Canvas", 0.85_f32),
    ] {
        let active = (model.grain - value).abs() < 0.08;
        let e = emit.clone();
        grain_row = grain_row.child(
            el().padding_xy(10.0, 5.0)
                .radius(8.0)
                .fill(if active { p.row_hover } else { Paint::Clear })
                .border(1.0, if active { p.accent } else { p.hairline })
                .on_press(move |_| e(OnboardingAction::SelectGrain(value)))
                .child(
                    text(label)
                        .font_size(12.0)
                        .weight(if active { 600.0 } else { 400.0 })
                        .ink(if active { p.ink_primary } else { p.ink_secondary }),
                ),
        );
    }

    let mut search_row = row().gap(8.0).wrap();
    for engine in SearchEngineChoice::ALL {
        let active = model.search_engine == engine;
        let e = emit.clone();
        search_row = search_row.child(
            el().padding_xy(12.0, 6.0)
                .radius(8.0)
                .fill(if active { p.row_hover } else { Paint::Clear })
                .border(1.0, if active { p.accent } else { p.hairline })
                .on_press(move |_| e(OnboardingAction::SelectSearchEngine(engine)))
                .child(
                    text(engine.label())
                        .font_size(12.5)
                        .weight(if active { 600.0 } else { 400.0 })
                        .ink(if active { p.ink_primary } else { p.ink_secondary }),
                ),
        );
    }

    let e_back = emit.clone();
    let e_next = emit.clone();

    let card = column()
        .key("onboarding-tone-sheet")
        .width(440.0)
        .padding_xy(28.0, 26.0)
        .gap(18.0)
        .radius(20.0)
        .squircle()
        .clip()
        .backdrop(Backdrop::blur(32.0).saturate(1.22).refract(4.0))
        .fill(p.sheet_fill)
        .border(1.0, p.sheet_border)
        .shadow(Shadow::drop(18.0, 44.0).paint(Paint::black(if model.dark { 0.40 } else { 0.14 })))
        .child(
            column()
                .gap(4.0)
                .child(
                    text("Set the tone")
                        .font(Font::Family("Fraunces"))
                        .font_size(24.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                )
                .child(
                    text("Every Space can wear its own wash. Changes apply live to your sidebar.")
                        .font_size(13.0)
                        .ink(p.ink_secondary),
                ),
        )
        .child(swatches)
        .child(
            column()
                .gap(8.0)
                .child(
                    text("Texture grain")
                        .font_size(12.5)
                        .weight(500.0)
                        .ink(p.ink_secondary),
                )
                .child(grain_row),
        )
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(
            column()
                .gap(8.0)
                .child(
                    text("Default search")
                        .font_size(12.5)
                        .weight(500.0)
                        .ink(p.ink_secondary),
                )
                .child(search_row),
        )
        .child(el().height(4.0))
        .child(
            row()
                .fill_width()
                .align(Align::Center)
                .justify(Justify::Between)
                .child(
                    el().padding_xy(10.0, 6.0)
                        .radius(8.0)
                        .on_press(move |_| e_back(OnboardingAction::Back))
                        .child(text("Back").font_size(13.0).ink(p.ink_secondary)),
                )
                .child(
                    el().key("onboarding-tone-next")
                        .height(36.0)
                        .padding_xy(18.0, 0.0)
                        .radius(18.0)
                        .fill(p.cta_bg)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .on_press(move |_| e_next(OnboardingAction::Advance))
                        .child(text("Continue ->").font_size(13.0).weight(600.0).ink(p.cta_fg)),
                ),
        );

    stack()
        .key("onboarding-beat-tone")
        .left(model.sidebar_width)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .child(backdrop_canvas(arrival_bitmap(), model.dark))
        .child(
            column()
                .fill_width()
                .fill_height()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(card),
        )
        .child(top_utility_bar(model, emit, false))
}

/// Beat 3: Make It Home — 3 quiet defaults + final handoff into live Tangent.
fn home_view(model: &OnboardingViewModel, p: Palette, emit: &ActionSink) -> El {
    let e_def = emit.clone();
    let e_dock = emit.clone();
    let e_crash = emit.clone();
    let e_back = emit.clone();
    let e_done = emit.clone();

    let card = column()
        .key("onboarding-home-sheet")
        .width(440.0)
        .padding_xy(28.0, 26.0)
        .gap(16.0)
        .radius(20.0)
        .squircle()
        .clip()
        .backdrop(Backdrop::blur(32.0).saturate(1.22).refract(4.0))
        .fill(p.sheet_fill)
        .border(1.0, p.sheet_border)
        .shadow(Shadow::drop(18.0, 44.0).paint(Paint::black(if model.dark { 0.40 } else { 0.14 })))
        .child(
            column()
                .gap(4.0)
                .child(
                    text("Make it home")
                        .font(Font::Family("Fraunces"))
                        .font_size(24.0)
                        .weight(500.0)
                        .ink(p.ink_primary),
                )
                .child(
                    text("Three quiet defaults. Nothing enabled behind your back.")
                        .font_size(13.0)
                        .ink(p.ink_secondary),
                ),
        )
        .child(default_toggle_row(
            "opt-default-browser",
            "Set Tangent as default browser",
            "Open links from Mail, Slack, and Messages here.",
            model.make_default_browser,
            p,
            move |_| e_def(OnboardingAction::ToggleDefaultBrowser),
        ))
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(default_toggle_row(
            "opt-keep-dock",
            "Keep Tangent in Dock",
            "One click away whenever you want it.",
            model.keep_in_dock,
            p,
            move |_| e_dock(OnboardingAction::ToggleKeepInDock),
        ))
        .child(el().height(1.0).fill_width().fill(p.hairline))
        .child(default_toggle_row(
            "opt-crash-reports",
            "Send anonymous crash reports",
            "Off by default. Helps catch regressions early.",
            model.crash_reports,
            p,
            move |_| e_crash(OnboardingAction::ToggleCrashReports),
        ))
        .child(el().height(6.0))
        .child(
            row()
                .fill_width()
                .align(Align::Center)
                .justify(Justify::Between)
                .child(
                    el().padding_xy(10.0, 6.0)
                        .radius(8.0)
                        .on_press(move |_| e_back(OnboardingAction::Back))
                        .child(text("Back").font_size(13.0).ink(p.ink_secondary)),
                )
                .child(
                    el().key("onboarding-finish")
                        .height(38.0)
                        .padding_xy(22.0, 0.0)
                        .radius(19.0)
                        .fill(p.cta_bg)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .on_press(move |_| e_done(OnboardingAction::CompleteOnboarding))
                        .child(
                            text("Open Tangent ->")
                                .font_size(13.5)
                                .weight(600.0)
                                .ink(p.cta_fg),
                        ),
                ),
        );

    stack()
        .key("onboarding-beat-home")
        .left(model.sidebar_width)
        .top(0.0)
        .right(0.0)
        .bottom(0.0)
        .child(backdrop_canvas(arrival_bitmap(), model.dark))
        .child(
            column()
                .fill_width()
                .fill_height()
                .align(Align::Center)
                .justify(Justify::Center)
                .child(card),
        )
        .child(top_utility_bar(model, emit, false))
}

fn default_toggle_row(
    key: &str,
    title: &str,
    subtitle: &str,
    on: bool,
    p: Palette,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    row()
        .fill_width()
        .gap(12.0)
        .align(Align::Center)
        .justify(Justify::Between)
        .child(
            column()
                .grow()
                .gap(2.0)
                .child(text(title).font_size(13.5).weight(500.0).ink(p.ink_primary))
                .child(text(subtitle).font_size(11.5).ink(p.ink_muted)),
        )
        .child(toggle_pill(key, on, p, on_press))
}

fn mini_browser_dot(browser: BrowserKind) -> El {
    el().size(18.0, 18.0)
        .radius(5.0)
        .squircle()
        .fill(browser_tint(browser))
        .align(Align::Center)
        .justify(Justify::Center)
        .child(
            text(browser_monogram(browser))
                .font_size(10.0)
                .weight(700.0)
                .ink(Paint::Rgba([1.0, 1.0, 1.0, 0.96])),
        )
}

fn toggle_pill(
    key: &str,
    on: bool,
    p: Palette,
    on_press: impl Fn(&mut Act) + 'static,
) -> El {
    el().key(key)
        .size(34.0, 20.0)
        .radius(10.0)
        .fill(if on { p.toggle_on } else { p.toggle_off })
        .padding_xy(2.0, 2.0)
        .justify(if on { Justify::End } else { Justify::Start })
        .align(Align::Center)
        .on_press(on_press)
        .child(
            el().size(16.0, 16.0)
                .radius(8.0)
                .fill(Paint::Rgba([0.99, 0.98, 0.96, 0.98])),
        )
}

fn format_source_counts(src: &SourceRowModel) -> String {
    let mut parts = Vec::new();
    if src.spaces_count > 0 {
        parts.push(format!("{} spaces", src.spaces_count));
    }
    if src.bookmarks_count > 0 {
        parts.push(format!("{} bookmarks", src.bookmarks_count));
    }
    if src.has_logins {
        parts.push("Logins".to_string());
    }
    if src.has_sessions {
        parts.push("Sessions".to_string());
    }
    if src.has_history {
        parts.push("History".to_string());
    }
    if parts.is_empty() {
        "Profile ready".to_string()
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onboarding::{
        AccessState, DiscoveredSpace, DiscoverySnapshot, SourceCategories, SourceProfile,
    };
    use std::path::PathBuf;
    use std::rc::Rc;

    #[test]
    fn dusk_atelier_paintings_decode_and_fit_secant_atlas() {
        let arrival = Bitmap::from_png(DUSK_ARRIVAL_PNG).expect("arrival PNG decodes");
        let import = Bitmap::from_png(DUSK_IMPORT_PNG).expect("import PNG decodes");
        assert_eq!((arrival.width(), arrival.height()), (1344, 896));
        assert_eq!((import.width(), import.height()), (1344, 896));
        assert!(arrival.height() + import.height() < 2048);
    }

    #[test]
    fn all_beats_build_and_layout_in_dark_and_light_modes() {
        let mut ctrl = OnboardingController::default();
        let disc_gen = ctrl.begin_discovery();
        ctrl.finish_discovery(
            disc_gen,
            DiscoverySnapshot {
                sources: vec![
                    SourceProfile {
                        id: "arc:Default".into(),
                        browser: BrowserKind::Arc,
                        profile_dir_name: "Default".into(),
                        display_name: "Personal".into(),
                        profile_path: PathBuf::from("/tmp/arc"),
                        access: AccessState::Readable,
                        categories: SourceCategories {
                            spaces: vec![DiscoveredSpace {
                                source_space_id: "s1".into(),
                                title: "Home".into(),
                                saved_items: 8,
                                has_favorites: true,
                            }],
                            favorites_count: 5,
                            bookmarks_count: 14,
                            has_history: true,
                            has_logins: true,
                            has_sessions: true,
                        },
                    },
                    SourceProfile {
                        id: "chrome:Profile 1".into(),
                        browser: BrowserKind::Chrome,
                        profile_dir_name: "Profile 1".into(),
                        display_name: "Work".into(),
                        profile_path: PathBuf::from("/tmp/chrome"),
                        access: AccessState::Readable,
                        categories: SourceCategories {
                            spaces: vec![],
                            favorites_count: 0,
                            bookmarks_count: 64,
                            has_history: true,
                            has_logins: true,
                            has_sessions: true,
                        },
                    },
                ],
                permission_gated: vec![PermissionGatedBrowser {
                    browser: BrowserKind::Firefox,
                    path: PathBuf::from("/tmp/firefox"),
                }],
            },
        );

        let sink: ActionSink = Rc::new(|_| {});
        for beat in [
            OnboardingBeat::Arrival,
            OnboardingBeat::Import,
            OnboardingBeat::Tone,
            OnboardingBeat::Home,
        ] {
            ctrl.beat = beat;
            for dark in [true, false] {
                let model = OnboardingViewModel::capture(&ctrl, dark, 240.0);
                let sink = sink.clone();
                let spec = ThemeSpec {
                    seed: Seed::project(secant::color::Oklch { l: 0.18, c: 0.04, h_deg: 260.0 }),
                    appearance: if dark { Appearance::Dark } else { Appearance::Light },
                };
                let mut ui = secant::Ui::new(spec, move |cx| element(cx, &model, &sink));
                let scene = ui.frame_at(1280.0, 820.0, 0.0);
                assert!(scene.quads().next().is_some(), "beat {beat:?} (dark={dark}) rendered empty scene");
            }
        }
    }
}
