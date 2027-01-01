//! First Light. The gold dot in Tangent's icon rises out of the painted sky.
//! The score and the reveal share a downbeat, never a timer that advances setup.

pub(crate) mod eclipse;
mod import;
use crate::onboarding::transfer::{Choice, Page, Transfer};
use secant::paint::{Backdrop, BorderPlace, Fit, Shadow};
use secant::prelude::*;
use secant::vector::Icon;
use secant_kit::chrome::{Glyph, glyph, phosphor};
use std::rc::Rc;

use super::anim::eased_out_cubic;
use super::brand;
use super::secant_host::paint;
use crate::onboarding::{OnboardingBeat as Beat, OnboardingController};
use crate::theme::PRESETS;

pub const STAGE: &str = "onboarding";
/// Leaves an import opened from Settings. On screen whenever Escape does too.
pub(super) const CLOSE: &str = "onboarding-close";
const BEAT: f32 = 60.0 / 90.0;
pub(crate) const RELEASE: f32 = 8.0 * BEAT;
const WHITE: Paint = Paint::Rgba([0.99, 0.98, 0.95, 1.0]);
const INK: Paint = Paint::Rgba([0.055, 0.067, 0.13, 1.0]);

thread_local! {
    static SKY: Option<Bitmap> = Bitmap::from_png(include_bytes!("../../assets/onboarding/night-sky.png")).ok();
    pub(super) static MARK: Icon = Icon::from_svg(include_str!("../../assets/onboarding/mark.svg")).expect("Tangent mark");
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OnboardingAction {
    OpenAccount,
    ToggleSound,
    Skip,
    Advance,
    ConfirmStorage,
    StorageShown,
    Back,
    SelectPreset(usize),
    SelectEngine(usize),
    ToggleSuggestions,
    Transfer(Choice),
    Later,
    /// End an import opened from Settings.
    Close,
}

pub type ActionSink = Rc<dyn Fn(OnboardingAction)>;

#[derive(Clone, Debug, PartialEq)]
pub struct OnboardingViewModel {
    pub started_at: f64,
    pub paused_at: Option<f64>,
    pub eclipse: Option<ExternalTexture>,
    pub beat: Beat,
    pub storage_item: String,
    /// The macOS prompt in this view, while one is on screen.
    pub prompt: Option<[f32; 4]>,
    pub muted: bool,
    pub preset: Option<usize>,
    pub engines: Vec<crate::state::SearchEngineOption>,
    pub selected_engine: Option<String>,
    pub suggest: bool,
    pub import_only: bool,
    pub transfer: Transfer,
}

impl From<&OnboardingController> for OnboardingViewModel {
    fn from(ctrl: &OnboardingController) -> Self {
        Self {
            started_at: ctrl.started_at,
            paused_at: ctrl.paused_at,
            eclipse: None,
            beat: ctrl.beat,
            storage_item: ctrl.storage_item.clone(),
            prompt: ctrl.prompt,
            muted: ctrl.sound_muted,
            preset: ctrl.preset,
            engines: Vec::new(),
            selected_engine: ctrl.search_engine.clone(),
            suggest: ctrl.suggest,
            import_only: ctrl.import_only,
            transfer: ctrl.transfer.clone(),
        }
    }
}

fn plane() -> El {
    el().left(0.)
        .top(0.)
        .right(0.)
        .bottom(0.)
        .pass_through()
        .decorative()
}

fn control_icon(which: Glyph, size: f32, color: Paint) -> El {
    icon(&glyph(which)).size(size, size).ink(color).decorative()
}

fn ornament(name: &str, size: f32, color: Paint) -> El {
    phosphor(name).map_or_else(el, |mark| {
        icon(&mark).size(size, size).ink(color).decorative()
    })
}

fn button(key: &str, label: &str, action: OnboardingAction, sink: &ActionSink) -> El {
    let send = sink.clone();
    row()
        .key(key)
        .role(Role::Button)
        .label(label)
        .focusable()
        .focus_ring(true)
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .on_press(move |_| send(action))
        .animate_look(motion::SNAPPY)
}

// The painted sky stays visible through the same frosted surface and
// top-lit edge as Tangent's raised controls. Keep ink contrast independent
// of the user's theme preview behind it.
fn glass(surface: El, radius: f32) -> El {
    surface
        .radius(radius)
        .squircle()
        .backdrop(
            Backdrop::blur(9.)
                .saturate(1.35)
                .refract(1.5)
                .tint(Paint::rgba8(29, 39, 83, 86)),
        )
        .fill(
            Gradient::vertical()
                .stop(0., Paint::white(0.046))
                .stop(0.55, Paint::white(0.018))
                .stop(1., Paint::white(0.025)),
        )
        .border(1., super::secant_about::raised_rim(true))
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(2., 5.).paint(Paint::black(0.16)))
}

fn quiet_button(control: El, radius: f32) -> El {
    glass(control, radius)
        .hover(|s| s.fill(Paint::white(0.19)))
        .pressed(|s| s.fill(Paint::white(0.07)))
}

pub(super) fn ghost_button(control: El, radius: f32) -> El {
    control
        .radius(radius)
        .squircle()
        .fill(Paint::Clear)
        .hover(|s| s.fill(Paint::white(0.10)))
        .pressed(|s| s.fill(Paint::white(0.16)))
}

fn primary(label: &str, sink: &ActionSink) -> El {
    main_button(label, OnboardingAction::Advance, sink)
}

fn main_button(label: &str, action: OnboardingAction, sink: &ActionSink) -> El {
    white_button("onboarding-next", label, action, sink).child(control_icon(
        Glyph::Forward,
        20.,
        INK,
    ))
}

/// The one filled button of a page.
fn white_button(key: &str, label: &str, action: OnboardingAction, sink: &ActionSink) -> El {
    button(key, label, action, sink)
        .animate(motion::SMOOTH)
        .height(44.)
        .padding_xy(22., 0.)
        .gap(10.)
        .radius(14.)
        .squircle()
        .backdrop(Backdrop::blur(10.).saturate(1.25).refract(2.))
        .fill(
            Gradient::vertical()
                .stop(0., Paint::rgba8(255, 253, 245, 254))
                .stop(1., Paint::rgba8(242, 241, 254, 220)),
        )
        .border(
            1.,
            Gradient::vertical()
                .stop(0., WHITE)
                .stop(1., Paint::white(0.5)),
        )
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(4., 12.).paint(Paint::black(0.24)))
        .hover(|s| s.fill(WHITE))
        .pressed(|s| s.fill(Paint::white(0.76)))
        .child(text(label).font_size(14.).weight(590.).ink(INK))
}

fn utility(model: &OnboardingViewModel, sink: &ActionSink) -> El {
    let (label, glyph) = if model.muted {
        ("Turn sound on", Glyph::SpeakerMuted)
    } else {
        ("Mute sound", Glyph::Speaker)
    };
    let quiet = |el: El| quiet_button(el.height(34.), 11.);
    if model.import_only {
        let corner = row().right(18.).top(14.);
        if model.transfer.page == Page::Committing {
            return corner;
        }
        return corner.child(
            quiet(button(CLOSE, "Close import", OnboardingAction::Close, sink))
                .padding_xy(12., 0.)
                .child(text("Close").font_size(13.).weight(520.).ink(WHITE)),
        );
    }
    let sound = row().right(18.).top(14.).gap(7.).child(
        quiet(button(
            "onboarding-sound",
            label,
            OnboardingAction::ToggleSound,
            sink,
        ))
        .width(34.)
        .child(control_icon(glyph, 18., WHITE)),
    );
    if model.transfer.page == Page::Committing
        || matches!(
            model.beat,
            Beat::CheckingStorage { .. }
                | Beat::Storage { .. }
                | Beat::OpeningStorage { .. }
                | Beat::WaitingForStorage { .. }
        )
    {
        return sound;
    }
    sound.child(
        quiet(button(
            "onboarding-skip",
            "Skip setup",
            OnboardingAction::Skip,
            sink,
        ))
        .padding_xy(12., 0.)
        .child(text("Skip").font_size(13.).weight(520.).ink(WHITE)),
    )
}

fn heading(label: &str, size: f32) -> El {
    brand::display(label, size)
        .text_align(TextAlign::Center)
        .ink(WHITE)
}

fn caption(label: &str) -> El {
    brand::copy(label)
        .font_size(15.)
        .line_height(1.4)
        .text_align(TextAlign::Center)
        .wrap()
        .ink(Paint::white(0.82))
}

// Time is absolute within each scene. A dropped frame samples the next
// position directly and never stretches the music's two-bar build.
pub(crate) fn film_time(model: &OnboardingViewModel, now: f64, reduced: bool) -> f32 {
    if reduced {
        16.
    } else {
        (model.paused_at.unwrap_or(now) - model.started_at).max(0.) as f32
    }
}

fn arrival(w: f32, h: f32, t: f32, film: Option<ExternalTexture>, sink: &ActionSink) -> El {
    let ease = |at: f32, duration: f32| eased_out_cubic((t - at) / duration);
    let release = ease(RELEASE, 2. * BEAT);
    let mark_size = (h * 0.16).clamp(64., 124.);
    let title_size = (w * 0.071).min(h * 0.092).clamp(24., 68.);
    let y = h * 0.5 - release * (title_size * 0.5 + 24.);
    let mut scene = stack().fill_width().fill_height();
    if let Some(frame) = film.filter(|_| t < RELEASE) {
        scene = scene.child(
            texture(&frame)
                .left(0.)
                .top(0.)
                .size(w, h)
                .fit(Fit::Stretch)
                .decorative(),
        );
    } else {
        let radius = mark_size * 0.095;
        scene = scene.child(
            el().left(w * 0.5 - radius)
                .top(y - radius)
                .size(radius * 2., radius * 2.)
                .radius(radius)
                .fill(Paint::rgb8(255, 196, 74))
                .decorative(),
        );
    }
    // The icon's dot sits at (50,81) in the original 100-point view box.
    let mark = ease(7.35 * BEAT, 1.05 * BEAT);
    scene = scene.child(
        MARK.with(icon)
            .size(mark_size, mark_size)
            .left((w - mark_size) * 0.5)
            .top(y - mark_size * 0.81)
            .translate(0., (1. - mark) * -18.)
            .ink(WHITE)
            .opacity(mark)
            .decorative(),
    );
    if t >= RELEASE {
        let title = ease(RELEASE, BEAT * 1.5);
        let action = ease(RELEASE + BEAT * 0.75, BEAT);
        let mut copy = column()
            .left(0.)
            .right(0.)
            .top(h * 0.5 - title_size * 0.5 + 10.)
            .align(Align::Center)
            .gap(28.)
            .child(
                brand::welcome(title_size)
                    .opacity(title)
                    .translate(0., 16. * (1. - title)),
            );
        if action > 0. {
            copy = copy.child(
                primary("Get started", sink)
                    .opacity(action)
                    .translate(0., 8. * (1. - action)),
            );
        }
        scene = scene.child(copy);
    }
    scene
}

/// A single lens over the sky. Only the current choice and actual pointer
/// target get a local wash, so the light runs continuously across the list.
fn search(model: &OnboardingViewModel, w: f32, h: f32, sink: &ActionSink) -> El {
    let width = (w - 40.).clamp(240., 592.);
    let compact = h < 550.;
    let columns = if width >= 426. { 2 } else { 1 };
    let inset = if compact { 8. } else { 12. };
    let pad = if compact || width < 480. { 12. } else { 17. };
    let gap = 12.;
    let cell_width = (width - 2. * inset - gap * (columns - 1) as f32) / columns as f32;
    let engines: Vec<_> = model
        .engines
        .iter()
        .enumerate()
        .filter(|(_, engine)| engine.id.starts_with("curated:") || engine.is_default)
        .collect();
    let selected = engines
        .iter()
        .find(|(_, engine)| {
            model
                .selected_engine
                .as_ref()
                .map_or(engine.is_default, |id| *id == engine.id)
        })
        .map(|(_, engine)| *engine);

    let mut list = column()
        .key("search-options")
        .fill_width()
        .min_height(0.)
        .shrink(1.)
        .scroll()
        .gap(if compact { 2. } else { 4. })
        .padding(inset);
    for group in engines.chunks(columns) {
        let mut line = row().gap(gap).shrink(0.);
        for &(index, engine) in group {
            let active = selected.is_some_and(|e| e.id == engine.id);
            let mut cell = button(
                &format!("engine-{}", engine.id),
                &engine.name,
                OnboardingAction::SelectEngine(index),
                sink,
            )
            .role(Role::Radio)
            .selected(active)
            .press_scale(0.98)
            .width(cell_width)
            .height(if compact { 46. } else { 54. })
            .padding_xy(pad, 0.)
            .gap(if compact { 11. } else { 14. })
            .radius(14.)
            .squircle()
            .fill(Paint::white(if active { 0.13 } else { 0. }))
            .hover(move |s| s.fill(Paint::white(if active { 0.17 } else { 0.075 })))
            .pressed(|s| s.fill(Paint::white(0.19)))
            .child(super::secant_settings::engine_icon(engine))
            .child(
                text(&engine.name)
                    .grow()
                    .min_width(0.)
                    .truncate()
                    .font_size(if compact { 14. } else { 15. })
                    .weight(if active { 590. } else { 500. })
                    .ink(WHITE),
            );
            if active {
                cell = cell
                    .hairline(Paint::white(0.26))
                    .border_place(BorderPlace::Inside)
                    .child(
                        row()
                            .size(19., 19.)
                            .shrink(0.)
                            .radius(10.)
                            .fill(WHITE)
                            .align(Align::Center)
                            .justify(Justify::Center)
                            .child(control_icon(Glyph::Check, 13., INK)),
                    );
            }
            line = line.child(cell);
        }
        list = list.child(line);
    }

    let available = selected.is_some_and(|e| e.id.starts_with("curated:"));
    let detail = if let Some(engine) = selected.filter(|_| available) {
        format!(
            "Send what you type to {} for live suggestions.",
            engine.name
        )
    } else {
        "Suggestions stay on this device for this engine.".to_owned()
    };
    let enabled = available && model.suggest;
    let toggle = button(
        "onboarding-suggestions",
        "Search suggestions",
        OnboardingAction::ToggleSuggestions,
        sink,
    )
    .role(Role::Switch)
    .selected(enabled)
    .disabled(!available)
    .fill_width()
    .padding_xy(pad, if compact { 10. } else { 15. })
    .gap(18.)
    .shrink(0.)
    .radius(14.)
    .squircle()
    .hover(|s| s.fill(Paint::white(0.055)))
    .pressed(|s| s.fill(Paint::white(0.09)))
    .child(
        column()
            .grow()
            .min_width(0.)
            .gap(5.)
            .child(
                text("Search suggestions")
                    .font_size(14.)
                    .weight(560.)
                    .ink(WHITE),
            )
            .child(
                brand::copy(&detail)
                    .font_size(if compact { 12. } else { 13. })
                    .line_height(1.35)
                    .wrap()
                    .ink(Paint::white(0.72)),
            ),
    )
    .child(
        row()
            .size(38., 23.)
            .shrink(0.)
            .radius(12.)
            .padding(3.)
            .justify(if enabled {
                Justify::End
            } else {
                Justify::Start
            })
            .fill(if enabled {
                Paint::rgb8(103, 92, 213)
            } else {
                Paint::white(0.23)
            })
            .child(el().size(17., 17.).radius(9.).fill(WHITE)),
    );
    // Keep the privacy control in view. A short list needs no scroll cue.
    let edge = |before| {
        let (start, end, edge) = if before {
            (Paint::black(0.26), Paint::Clear, ScrollEdge::Before)
        } else {
            (Paint::Clear, Paint::black(0.26), ScrollEdge::After)
        };
        let fade = el()
            .left(0.)
            .right(0.)
            .height(14.)
            .fill(Gradient::vertical().stop(0., start).stop(1., end))
            .scroll_indicator("search-options", edge)
            .animate_look(motion::SNAPPY);
        if before {
            fade.top(0.)
        } else {
            fade.bottom(0.)
        }
    };
    let options = column()
        .min_height(0.)
        .shrink(1.)
        .clip()
        .child(list)
        .child(edge(true))
        .child(edge(false));
    let panel = column()
        .key("search-glass")
        .width(width)
        .min_height(0.)
        .shrink(1.)
        .radius(24.)
        .squircle()
        .clip()
        .backdrop(Backdrop::blur(14.).saturate(1.3).refract(2.))
        .fill(
            Gradient::linear(145.)
                .stop(0., Paint::white(0.095))
                .stop(0.6, Paint::white(0.046))
                .stop(1., Paint::white(0.06)),
        )
        .border(
            1.,
            Gradient::linear(155.)
                .stop(0., Paint::white(0.32))
                .stop(0.42, Paint::white(0.09))
                .stop(0.85, Paint::white(0.055))
                .stop(1., Paint::white(0.15)),
        )
        .border_place(BorderPlace::Inside)
        .shadow(Shadow::drop(8., 24.).paint(Paint::black(0.18)))
        .child(options)
        .child(
            el().height(1.)
                .shrink(0.)
                .margin_sides([inset + pad, 0., inset + pad, 0.])
                .fill(Paint::white(0.12))
                .decorative(),
        )
        .child(
            column()
                .shrink(0.)
                .padding_sides([inset, 6., inset, inset])
                .child(toggle),
        );

    let note = brand::copy("You can add a custom search engine later in Settings.")
        .key("search-custom-note")
        .width(width)
        .wrap()
        .text_align(TextAlign::Center)
        .font_size(12.)
        .line_height(1.35)
        .ink(Paint::white(0.68));
    let next = primary("Continue", sink).shrink(0.);
    let footer = column()
        .width(width)
        .align(Align::Center)
        .gap(10.)
        .shrink(0.);
    // At narrow widths, keep Continue on the same row as Back.
    let footer = if w < 560. {
        footer.child(note).child(next)
    } else {
        footer.child(next).child(note)
    };
    column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .padding_sides([0., 56., 0., if compact { 16. } else { 32. }])
        .gap(if compact { 12. } else { 26. })
        .child(
            heading(
                "Choose your search engine",
                (w * 0.058).min(h * 0.063).clamp(20., 36.),
            )
            .shrink(0.),
        )
        .child(panel)
        .child(footer)
}

const SYNC_COPY: &str = "Sign in or create a Tangent account\nto sync tabs, passwords and more.\nYou choose whether to sync cookies.";

fn setup(cx: &mut Cx, model: &OnboardingViewModel, w: f32, h: f32, sink: &ActionSink) -> El {
    if let Beat::Storage { skip } = model.beat {
        return import::storage_explanation(&model.storage_item, w, h, skip, sink);
    }
    if model.beat == Beat::Import {
        return import::panel(
            cx,
            &model.transfer,
            model.import_only,
            model.prompt,
            w,
            h,
            sink,
        );
    }
    if model.beat == Beat::Search {
        return search(model, w, h, sink);
    }
    let size = (w * 0.08).min(h * 0.083).clamp(23., 49.);
    let gap = (h * 0.045).clamp(12., 32.);
    let mut body = column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .padding_xy(16., 0.)
        .gap(gap);
    if model.beat == Beat::Sync {
        let width = ((w - 48.) / 2.).min(164.);
        let later = glass(
            button(
                "onboarding-next",
                "Not now",
                OnboardingAction::Advance,
                sink,
            ),
            14.,
        )
        .fill(Paint::rgba8(23, 28, 61, 186))
        .hover(|s| s.fill(Paint::rgba8(55, 62, 101, 230)))
        .pressed(|s| s.fill(Paint::rgba8(12, 16, 38, 235)))
        .size(width, 44.)
        .child(text("Not now").font_size(14.).weight(590.).ink(WHITE));
        return body
            .child(heading("Sync your devices", size))
            .child(caption(SYNC_COPY).fill_width())
            .child(
                row().gap(12.).child(later).child(
                    white_button(
                        "onboarding-account",
                        "Sign in",
                        OnboardingAction::OpenAccount,
                        sink,
                    )
                    .width(width),
                ),
            )
            .child(caption("You can always sign in later in Settings.").font_size(13.));
    }
    if model.beat == Beat::Tone {
        let selected = model.preset.unwrap_or(0);
        let side = ((w - 64.) / 6.).clamp(32., 52.);
        let mut palette = column().align(Align::Center).gap(6.);
        for (row_index, group) in PRESETS.chunks(6).enumerate() {
            let mut strip = row().gap(5.);
            for (i, preset) in group.iter().enumerate() {
                let index = row_index * 6 + i;
                let active = selected == index;
                let mut swatch = button(
                    &format!("onboarding-color-{index}"),
                    preset.name,
                    OnboardingAction::SelectPreset(index),
                    sink,
                )
                .size(side, side)
                .radius(side * 0.31)
                .squircle()
                .selected(active)
                .hover(|s| s.fill(Paint::white(0.14)))
                .press_scale(0.94)
                .pressed(|s| s.fill(Paint::white(0.2)));
                if active {
                    swatch = swatch.border(2., WHITE);
                }
                let d = side - 10.;
                strip = strip.child(
                    swatch.child(
                        el().size(d, d)
                            .radius(d * 0.27)
                            .squircle()
                            .fill(paint(preset.seed().to_hsla()))
                            .border(1., Paint::white(0.32))
                            .grain(preset.grain * 0.09)
                            .align(Align::Center)
                            .justify(Justify::Center)
                            .child(if active {
                                el().size(9., 9.)
                                    .radius(4.5)
                                    .fill(if preset.appearance.is_dark() {
                                        WHITE
                                    } else {
                                        INK
                                    })
                            } else {
                                el()
                            }),
                    ),
                );
            }
            palette = palette.child(strip);
        }
        body = body
            .child(heading("Color your space", size))
            .child(palette)
            .child(caption(PRESETS[selected].name))
            .child(primary("Continue", sink));
    } else {
        let key = |letter: &str| {
            glass(el().size(64., 64.), 16.)
                .align(Align::Center)
                .justify(Justify::Center)
                .child(text(letter).font_size(30.).weight(510.).ink(WHITE))
        };
        body = body
            .child(row().gap(8.).child(key("⌘")).child(key("T")))
            .child(
                column()
                    .gap(12.)
                    .align(Align::Center)
                    .child(heading("Open your first tab", size))
                    .child(caption("Press ⌘T to search or enter a web address.")),
            )
            .child(primary("Open a tab", sink));
    }
    body
}

/// How much of the painted sky the setup pages dim.
const NIGHT: f32 = 0.36;

// The host view is the inner window. AppKit owns its placement on the
// display, the translucent surround and the standard window buttons.
pub fn element(
    cx: &mut Cx,
    model: &OnboardingViewModel,
    sink: &ActionSink,
    width: f32,
    height: f32,
) -> El {
    let (w, h) = (width, height);
    let t = film_time(model, cx.now(), cx.reduced_motion());
    let welcome = matches!(model.beat, Beat::Arrival | Beat::CheckingStorage { .. });
    cx.animate_while(welcome && model.paused_at.is_none() && t < 16.);
    let stage = stack()
        .key(STAGE)
        .inset(0.)
        .clip()
        .focus_scope()
        // Keep accidental presses off the page without advancing the film.
        // Without a role of its own the stage would be one large button to
        // VoiceOver, and none of the words on it could be read.
        .role(Role::Group)
        .on_press(|_| {});
    let mut root = stack()
        .key("onboarding-window")
        .size(w, h)
        .radius(20.)
        .squircle()
        .clip()
        .fill(INK);
    if let Some(bitmap) = SKY.with(Clone::clone) {
        root = root.child(
            image(&bitmap)
                .left(0.)
                .top(0.)
                .right(0.)
                .bottom(0.)
                .fit(Fit::Cover)
                .scale(if welcome {
                    1. + 0.085 * (1. - eased_out_cubic(t / 16.))
                } else {
                    1.
                })
                .decorative(),
        );
    }
    if welcome {
        root = root.child(arrival(w, h, t, model.eclipse, sink));
    } else if matches!(
        model.beat,
        Beat::OpeningStorage { .. } | Beat::WaitingForStorage { .. }
    ) {
        // No fade here. The first submitted frame releases the native request.
        root =
            root.child(plane().fill(Paint::black(0.45)))
                .child(import::keychain_companion_frame(
                    &model.storage_item,
                    false,
                    model.prompt,
                    w,
                    h,
                ));
    } else {
        // One night sky for the whole of setup. A chosen color belongs to the
        // space. A pale one here would turn the sky grey under white type.
        root = root
            .child(
                plane()
                    .fill(paint(PRESETS[0].seed().to_hsla()))
                    .opacity(NIGHT)
                    .enter(|s| s.opacity(0.))
                    .animate_look(motion::SMOOTH),
            )
            .child(
                plane().fill(
                    Gradient::radial([0.5, 0.48], [0.78, 0.87])
                        .stop(0., Paint::black(0.62))
                        .stop(1., Paint::black(0.36)),
                ),
            )
            .child(
                setup(cx, model, w, h, sink)
                    .key(format!("setup-{:?}-{:?}", model.beat, model.transfer.page))
                    .enter(|s| s.opacity(0.))
                    .animate_look(motion::SMOOTH),
            );
        if matches!(
            model.beat,
            Beat::Home | Beat::Sync | Beat::Tone | Beat::Search
        ) || (model.beat == Beat::Import
            && matches!(
                model.transfer.page,
                Page::Profiles
                    | Page::Summary
                    | Page::Review
                    | Page::Data
                    | Page::Destination
                    | Page::Keychain
            ))
            || (model.import_only && model.transfer.page == Page::Browsers)
        {
            root = root.child(
                ghost_button(
                    button("onboarding-back", "Back", OnboardingAction::Back, sink),
                    11.,
                )
                .left(18.)
                .bottom(16.)
                .padding_xy(12., 8.)
                .gap(6.)
                .child(control_icon(Glyph::Back, 18., WHITE))
                .child(text("Back").font_size(13.).ink(WHITE)),
            );
        }
    }
    let window = root
        .inset(0.)
        .child(
            plane()
                .radius(20.)
                .squircle()
                .border(1., Paint::white(0.19)),
        )
        .child(utility(model, sink));
    // Secant gives its outermost node a reserved key. Keep the stage as a
    // child so it can also be identified for native input claims.
    stack()
        .fill_width()
        .fill_height()
        .child(stage.child(window))
}

#[cfg(test)]
mod tests {
    use super::super::test_frame::{mount, take_events};
    use super::*;
    use secant_kit::chrome::PALETTES;
    use std::cell::RefCell;

    fn screen(w: f32, h: f32, beat: Beat, sink: ActionSink) -> Ui {
        let model = OnboardingViewModel {
            started_at: 0.,
            paused_at: None,
            eclipse: None,
            beat,
            storage_item: "Tangent Nightly Safe Storage".into(),
            prompt: None,
            preset: None,
            engines: crate::state::BrowserSettingsSnapshot::default().search_engines,
            selected_engine: None,
            suggest: false,
            import_only: false,
            transfer: Default::default(),
            muted: false,
        };
        brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
            element(cx, &model, &sink, w, h)
        })
    }

    #[test]
    fn the_sky_never_changes_between_setup_pages_or_colors() {
        // The left margin holds the background alone, between the window
        // buttons and Back.
        let Ok(mut gpu) = secant::gpu::Headless::new() else {
            eprintln!("no GPU, sky not compared");
            return;
        };
        let dir = std::env::var_os("TANGENT_SECANT_PNG_DIR").map(std::path::PathBuf::from);
        let (w, h) = (1040., 660.);
        let mut first: Option<Vec<u8>> = None;
        for (name, beat) in [
            ("sync", Beat::Sync),
            ("tone", Beat::Tone),
            ("search", Beat::Search),
            ("home", Beat::Home),
            ("import", Beat::Import),
        ] {
            for preset in [0, 2, 8] {
                // Midnight, Pine, Linen
                let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
                model.beat = beat;
                model.preset = Some(preset);
                let sink: ActionSink = Rc::new(|_| {});
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &model, &sink, w, h)
                });
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                ui.settle(w, h, 1. / 60., 120);
                let image = gpu.render(ui.scene(), w, h, 1.).unwrap();
                let margin: Vec<u8> = (120..560)
                    .flat_map(|y| {
                        let row = (y * w as usize + 6) * 4;
                        image.rgba[row..row + 40 * 4].to_vec()
                    })
                    .collect();
                match &first {
                    Some(sky) => assert!(
                        *sky == margin,
                        "{name} with {} changes the sky",
                        PRESETS[preset].name
                    ),
                    None => first = Some(margin),
                }
                if let Some(dir) = &dir {
                    std::fs::create_dir_all(dir).unwrap();
                    image
                        .write_png(dir.join(format!("sky-{name}-{preset}.png")))
                        .unwrap();
                }
            }
        }
    }

    #[test]
    #[ignore = "writes search setup previews to TANGENT_SECANT_PNG_DIR"]
    fn search_setup_pngs() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for (w, h) in [(1040., 660.), (480., 360.), (360., 640.)] {
            let mut welcome = screen(w, h, Beat::Arrival, Rc::new(|_| {}));
            welcome.set_reduced_motion(true);
            welcome.frame_at(w, h, 0.);
            super::super::secant_about::tests::snapshot(
                &mut gpu,
                &welcome,
                (w, h),
                &format!("welcome-{w}"),
            );
            let mut ui = screen(w, h, Beat::Search, Rc::new(|_| {}));
            ui.set_reduced_motion(true);
            ui.frame_at(w, h, 0.);
            ui.settle(w, h, 1. / 60., 120);
            super::super::secant_about::tests::snapshot(
                &mut gpu,
                &ui,
                (w, h),
                &format!("search-setup-{w}"),
            );
        }
    }

    #[test]
    fn search_keeps_suggestions_visible_and_the_grid_scrolls_only_when_needed() {
        for (w, h) in [(1040., 660.), (480., 360.), (360., 640.)] {
            let sent = Rc::new(RefCell::new(Vec::new()));
            let record = sent.clone();
            let mut ui = screen(
                w,
                h,
                Beat::Search,
                Rc::new(move |choice| record.borrow_mut().push(choice)),
            );
            ui.set_reduced_motion(true);
            ui.frame_at(w, h, 0.);
            ui.settle(w, h, 1. / 60., 120);
            let [left, _, width, _] = ui.rect_of_key("search-glass").unwrap();
            let [_, top, _, height] = ui.rect_of_key("search-options").unwrap();
            let [x, y, tw, th] = ui.rect_of_key("onboarding-suggestions").unwrap();
            assert!(y >= top + height && y + th < ui.rect_of_key("onboarding-next").unwrap()[1]);
            assert!(x > left && x + tw < left + width);
            let [nx, ny, nw, nh] = ui.rect_of_key("search-custom-note").unwrap();
            assert!(nx >= 0. && nx + nw <= w && ny > y + th && ny + nh <= h);
            for key in ["onboarding-back", "onboarding-next"] {
                let [bx, by, bw, bh] = ui.rect_of_key(key).unwrap();
                assert!(
                    ny + nh <= by || by + bh <= ny || bx + bw <= nx || nx + nw <= bx,
                    "{key} at {w}×{h}"
                );
            }
            assert_eq!(
                ui.scroll_state("search-options").unwrap().max > 0.,
                w < 1040.
            );
            for key in ["engine-curated:duckduckgo", "onboarding-suggestions"] {
                let [x, y, w, h] = ui.rect_of_key(key).unwrap();
                ui.input(Input::PointerDown {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
                ui.input(Input::PointerUp {
                    x: x + w / 2.,
                    y: y + h / 2.,
                });
            }
            ui.frame_at(w, h, 3.);
            assert_eq!(
                *sent.borrow(),
                [
                    OnboardingAction::SelectEngine(1),
                    OnboardingAction::ToggleSuggestions
                ]
            );
        }
    }

    #[test]
    fn welcome_fits_and_retains_its_accessible_name() {
        for (w, h) in [(360., 640.), (480., 360.), (1040., 660.)] {
            let mut ui = screen(w, h, Beat::Arrival, Rc::new(|_| {}));
            ui.set_reduced_motion(true);
            ui.frame_at(w, h, 0.);
            let [x, y, width, height] = ui.rect_of_key("welcome-title").unwrap();
            assert!(x > 0. && x + width < w);
            assert!(y + height < ui.rect_of_key("onboarding-next").unwrap()[1]);
            let [x, _, width, _] = ui.rect_of_key("welcome-wordmark").unwrap();
            assert!(x > 0. && x + width < w);
            assert!(ui.find_label("Welcome to Tangent").is_some());
        }
    }

    #[test]
    fn onboarding_uses_bundled_faces_and_keeps_system_controls() {
        let mut ui = screen(1040., 660., Beat::Search, Rc::new(|_| {}));
        ui.set_reduced_motion(true);
        ui.settle(1040., 660., 1. / 60., 120);
        let face = |label: &str| {
            let run = ui
                .scene()
                .texts()
                .find(|t| t.shaped.shown == label)
                .unwrap_or_else(|| panic!("missing {label}"));
            run.shaped.runs[0].font.data.data()
        };
        let display = include_bytes!("../../assets/brand/fraunces.ttf").as_slice();
        let copy = include_bytes!("../../assets/brand/instrument-sans.ttf").as_slice();
        assert!(face("Choose your search engine") == display);
        assert!(face("You can add a custom search engine later in Settings.") == copy);
        assert!(![display, copy].contains(&face("Continue")));
    }

    #[test]
    fn accidental_clicks_do_not_end_the_film() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let record = sent.clone();
        let mut ui = screen(
            1040.,
            660.,
            Beat::Arrival,
            Rc::new(move |a| record.borrow_mut().push(a)),
        );
        ui.frame_at(1040., 660., 0.);
        for (x, y) in [(520., 330.), (125., 53.)] {
            ui.input(Input::PointerMove { x, y });
            ui.input(Input::PointerDown { x, y });
            ui.input(Input::PointerUp { x, y });
            ui.frame_at(1040., 660., 0.5);
        }
        assert!(sent.borrow().is_empty());
        let (x, y) = ui.find_label("Skip setup").unwrap();
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        ui.frame_at(1040., 660., 1.);
        assert_eq!(*sent.borrow(), [OnboardingAction::Skip]);
    }

    /// A window with an import opened from Settings, and its real key route.
    fn import_from_settings() -> (
        super::super::BrowserFrame,
        super::super::secant_overlay::OverlayRoot,
        impl Fn(&mut super::super::secant_overlay::OverlayRoot, &mut super::super::BrowserFrame),
    ) {
        use super::super::{
            HostBridge,
            secant_overlay::{OverlayPaint, OverlayRoot},
            secant_sidebar::RootRequest,
        };
        let (mut frame, state) = mount(|_| {});
        let mut root = OverlayRoot::new(1.);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        let now = std::cell::Cell::new(20.);
        let layout = move |root: &mut OverlayRoot, frame: &mut super::super::BrowserFrame| {
            frame.run_root_requests(root.take_requests());
            frame.advance_unseen();
            // Long enough for a page to have come in.
            for _ in 0..90 {
                let paint = OverlayPaint::capture(
                    &state.borrow(),
                    &frame.theme_shared.borrow(),
                    &frame.root_facts(),
                );
                now.set(now.get() + 1. / 30.);
                root.layout(paint, 1400., 900., now.get());
            }
        };
        take_events();
        frame.run_root_requests(vec![RootRequest::ImportFromBrowser]);
        layout(&mut root, &mut frame);
        (frame, root, layout)
    }

    #[test]
    fn an_import_from_settings_is_only_the_import() {
        use crate::onboarding::transfer::fixtures;
        let (mut frame, mut root, layout) = import_from_settings();
        let events = take_events().join("\n");
        assert!(
            events.contains(r#""import_only":true"#) && events.contains("discover"),
            "{events}"
        );
        assert!(!events.contains("storage"), "{events}");
        let on_screen = |root: &mut super::super::secant_overlay::OverlayRoot, key: &str| {
            root.ui().rect_of_key(key).is_some()
        };
        // No sound, no welcome, no way to skip setup.
        assert!(
            on_screen(&mut root, CLOSE)
                && !on_screen(&mut root, "onboarding-skip")
                && !on_screen(&mut root, "onboarding-sound")
        );
        frame.onboarding_import_reply(fixtures::sources());
        layout(&mut root, &mut frame);
        assert!(on_screen(&mut root, "onboarding-back"));
        assert!(root.ui().find_label("Start fresh").is_none());
        // Return with nothing focused neither imports nor leaves.
        root.handle_key(true, "enter", None, 0);
        root.handle_key(true, "t", None, 8);
        layout(&mut root, &mut frame);
        assert_eq!(
            frame.onboarding_projection().unwrap().transfer.page,
            Page::Browsers
        );
        assert!(!frame.palette.is_open());

        frame.handle_onboarding_action(OnboardingAction::Transfer(Choice::Browser(1)));
        frame.onboarding_import_reply(fixtures::preview());
        // Back goes up a page, and from the first page to Settings.
        frame.handle_onboarding_action(OnboardingAction::Back);
        assert_eq!(
            frame.onboarding_projection().unwrap().transfer.page,
            Page::Browsers
        );
        frame.handle_onboarding_action(OnboardingAction::Transfer(Choice::Browser(1)));
        frame.onboarding_import_reply(fixtures::preview());
        frame.handle_onboarding_action(OnboardingAction::Transfer(Choice::Commit));
        layout(&mut root, &mut frame);
        // An import that is running isn't ended by a stray key.
        root.handle_key(true, "escape", None, 0);
        layout(&mut root, &mut frame);
        assert_eq!(
            frame.onboarding_projection().unwrap().transfer.page,
            Page::Committing
        );
        frame.onboarding_import_reply(fixtures::finished());
        layout(&mut root, &mut frame);
        assert!(
            root.ui().find_label("Done").is_some() && root.ui().find_label("Continue").is_none()
        );
        take_events();
        frame.handle_onboarding_action(OnboardingAction::Advance);
        assert!(frame.onboarding_projection().is_none());
        let events = take_events().join("\n");
        assert!(
            events.contains("onboarding_finished") && events.contains(r#""import_only":true"#),
            "{events}"
        );
        // Settings stays in front: no new tab.
        assert!(!frame.palette.is_open());
    }

    #[test]
    fn every_way_out_of_an_import_leads_back_to_settings() {
        use crate::onboarding::transfer::{Reply, fixtures};
        for way in [
            "escape",
            "Back",
            "Close import",
            "Cancel",
            "close button",
            "close button while importing",
        ] {
            let (mut frame, mut root, layout) = import_from_settings();
            if way != "Cancel" {
                frame.onboarding_import_reply(fixtures::sources());
            }
            if way == "escape" || way == "close button while importing" {
                frame.handle_onboarding_action(OnboardingAction::Transfer(Choice::Browser(1)));
                frame.onboarding_import_reply(fixtures::preview());
            }
            if way == "close button while importing" {
                frame.handle_onboarding_action(OnboardingAction::Transfer(Choice::Commit));
                assert_eq!(
                    frame.onboarding_projection().unwrap().transfer.page,
                    Page::Committing
                );
            }
            layout(&mut root, &mut frame);
            take_events();
            match way {
                "escape" => {
                    root.handle_key(true, "escape", None, 0);
                }
                "close button" | "close button while importing" => {
                    frame.onboarding_import_reply(Reply::Close)
                }
                label => {
                    let (x, y) = root
                        .ui()
                        .find_label(label)
                        .unwrap_or_else(|| panic!("missing {label}"));
                    for kind in [2, 0, 1] {
                        root.handle_mouse(kind, x.into(), y.into(), 0, 0, 1, 0., 0.);
                    }
                }
            }
            layout(&mut root, &mut frame);
            assert!(frame.onboarding_projection().is_none(), "{way}");
            assert!(root.ui().rect_of_key(STAGE).is_none(), "{way}");
            let events = take_events().join("\n");
            assert_eq!(
                events.matches("onboarding_finished").count(),
                1,
                "{way}: {events}"
            );
        }
        // The button of first setup's window never reaches it.
        let (mut frame, _) = mount(|_| {});
        frame.onboarding = Some(OnboardingController::new(true, 0.));
        frame.onboarding_import_reply(Reply::Close);
        assert!(frame.onboarding_projection().is_some());
    }

    #[test]
    fn a_private_window_starts_no_import() {
        use super::super::secant_sidebar::RootRequest;
        let (mut frame, _) = mount(|state| state.seal = crate::state::Seal::Refusing);
        take_events();
        frame.run_root_requests(vec![RootRequest::ImportFromBrowser]);
        assert!(frame.onboarding_projection().is_none());
        assert!(!take_events().join(" ").contains("onboarding"));
    }

    /// The pages of an import opened from Settings, with the longest
    /// sentences, in every size.
    #[test]
    fn import_notices_are_on_screen_beside_the_buttons() {
        use crate::onboarding::transfer::{Reply, fixtures};
        let mut gpu = std::env::var_os("TANGENT_SECANT_PNG_DIR")
            .map(|_| secant::gpu::Headless::new().unwrap());
        for (w, h) in [(1040., 660.), (480., 360.), (360., 640.)] {
            for state in [
                "browsers",
                "again",
                "elsewhere",
                "elsewhere-review",
                "second-profile",
                "result",
            ] {
                let mut model = OnboardingViewModel::from(&OnboardingController::import_only(0.));
                let t = &mut model.transfer;
                t.reply(fixtures::sources());
                if state != "browsers" {
                    t.choose(Choice::Browser(if state == "second-profile" {
                        0
                    } else {
                        1
                    }));
                    let mut preview = fixtures::preview();
                    if let Reply::Preview { earlier, .. } = &mut preview
                        && state != "second-profile"
                    {
                        *earlier = "p1".into();
                    }
                    t.reply(preview);
                }
                if state == "elsewhere-review" {
                    t.choose(Choice::Manual);
                    t.reply(fixtures::preview());
                }
                if state.starts_with("elsewhere") {
                    t.reply(Reply::Elsewhere {
                        active: true,
                        profiles: None,
                        earlier: vec![],
                    });
                }
                if state == "result" {
                    t.choose(Choice::Commit);
                    t.reply(
                        serde_json::from_str(
                            r#"{"kind":"finished","dropped":42,"sessions_kept":3}"#,
                        )
                        .unwrap(),
                    );
                }
                let notice = t.notice(true);
                assert_eq!(
                    notice.is_some(),
                    !matches!(state, "browsers" | "result"),
                    "{state}"
                );
                let sent = Rc::new(RefCell::new(Vec::new()));
                let record = sent.clone();
                let sink: ActionSink = Rc::new(move |action| record.borrow_mut().push(action));
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &model, &sink, w, h)
                });
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                ui.settle(w, h, 1. / 60., 120);
                if let Some(gpu) = &mut gpu {
                    super::super::secant_about::tests::snapshot(
                        gpu,
                        &ui,
                        (w, h),
                        &format!("import-{state}-{w}"),
                    );
                }
                let shown = |words: &str| {
                    ui.scene()
                        .texts()
                        .find(|t| t.shaped.shown == words)
                        .map(|t| (t.origin, t.shaped.height))
                };
                if let Some(notice) = notice {
                    let ([x, y], height) =
                        shown(&notice).unwrap_or_else(|| panic!("{state} at {w}: {notice}"));
                    let button = ui.rect_of_key("onboarding-next").unwrap();
                    assert!(
                        x >= 0. && y >= 0. && y + height <= button[1],
                        "{state} at {w}"
                    );
                }
                if state == "result" {
                    assert!(shown("Nothing new was imported").is_some());
                    assert!(
                        shown("3 sites you already use in Tangent kept their sign-in there.")
                            .is_some()
                    );
                    assert!(ui.find_label("Try again").is_none());
                }
                if state.starts_with("elsewhere") {
                    let [x, y, a, b] = ui.rect_of_key("onboarding-next").unwrap();
                    ui.input(Input::PointerDown {
                        x: x + a / 2.,
                        y: y + b / 2.,
                    });
                    ui.input(Input::PointerUp {
                        x: x + a / 2.,
                        y: y + b / 2.,
                    });
                    assert!(sent.borrow().is_empty(), "{state} at {w}");
                }
                for key in [CLOSE, "onboarding-back"] {
                    if key == "onboarding-back" && state == "result" {
                        continue;
                    }
                    let [x, y, a, b] = ui
                        .rect_of_key(key)
                        .unwrap_or_else(|| panic!("{key} in {state}"));
                    assert!(x >= 0. && y >= 0. && x + a <= w && y + b <= h);
                }
            }
        }
    }

    #[test]
    fn first_run_skip_waits_for_storage_but_never_discovers_sources() {
        use crate::onboarding::transfer::Reply;
        let (mut frame, _) = mount(|_| {});
        let mut ctrl = OnboardingController::new(true, 0.);
        ctrl.sound_muted = true;
        frame.onboarding = Some(ctrl);
        take_events();
        frame.handle_onboarding_action(OnboardingAction::Skip);
        frame.handle_onboarding_action(OnboardingAction::Advance);
        let events = take_events();
        assert_eq!(events.len(), 1);
        assert!(events[0].contains("check_storage"));
        frame.onboarding_import_reply(Reply::StorageItem {
            name: "Tangent Dev Safe Storage".into(),
        });
        frame.onboarding_import_reply(Reply::StorageReady);
        assert_eq!(
            frame.onboarding_projection().unwrap().beat,
            Beat::Storage { skip: true }
        );
        frame.handle_onboarding_action(OnboardingAction::ConfirmStorage);
        assert!(take_events().is_empty());
        frame.handle_onboarding_action(OnboardingAction::StorageShown);
        frame.handle_onboarding_action(OnboardingAction::StorageShown);
        let events = take_events();
        assert_eq!(events.len(), 1);
        assert!(events[0].contains("open_storage"));
        frame.onboarding_import_reply(Reply::StorageReady);
        assert!(frame.onboarding_projection().is_none());
        let events = take_events().join(" ");
        assert!(events.contains("onboarding_finished") && !events.contains("discover"));
    }

    #[test]
    fn silent_storage_never_opens_the_context_sheet_or_requests_interaction() {
        use crate::onboarding::transfer::Reply;
        for skip in [false, true] {
            let (mut frame, _) = mount(|_| {});
            let mut ctrl = OnboardingController::new(true, 0.);
            ctrl.sound_muted = true;
            frame.onboarding = Some(ctrl);
            take_events();
            frame.handle_onboarding_action(if skip {
                OnboardingAction::Skip
            } else {
                OnboardingAction::Advance
            });
            assert_eq!(
                frame.onboarding_projection().unwrap().beat,
                Beat::CheckingStorage { skip }
            );
            frame.onboarding_import_reply(Reply::StorageReady);
            frame.onboarding_import_reply(Reply::StorageItem {
                name: "stale".into(),
            });
            assert_eq!(
                frame.onboarding_projection().map(|model| model.beat),
                (!skip).then_some(Beat::Import)
            );
            let events = take_events().join(" ");
            assert!(events.contains("check_storage") && !events.contains("open_storage"));
            assert_eq!(events.contains("discover"), !skip);
            assert_eq!(events.contains("onboarding_finished"), skip);
        }
    }

    #[test]
    fn safe_storage_context_names_the_actual_item() {
        let mut gpu = std::env::var_os("TANGENT_SECANT_PNG_DIR")
            .map(|_| secant::gpu::Headless::new().unwrap());
        for (w, h) in [(1040., 660.), (480., 360.), (360., 640.)] {
            for (beat, name) in [
                (Beat::Storage { skip: false }, "storage"),
                (Beat::OpeningStorage { skip: false }, "companion"),
            ] {
                let mut ui = screen(w, h, beat, Rc::new(|_| {}));
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                ui.frame_at(w, h, 0.5);
                assert!(ui.rect_of_key("onboarding-skip").is_none());
                if matches!(beat, Beat::Storage { .. }) {
                    let [_, y, _, height] = ui.rect_of_key("onboarding-next").unwrap();
                    assert!(y + height <= h && height >= 40.);
                    assert!(
                        ui.tree_json()
                            .to_string()
                            .contains("Tangent Nightly Safe Storage")
                    );
                }
                if let Some(gpu) = &mut gpu {
                    super::super::secant_about::tests::snapshot(
                        gpu,
                        &ui,
                        (w, h),
                        &format!("{name}-{w}"),
                    );
                }
            }
        }
    }

    #[test]
    fn reveal_tracks_downbeat_and_settles() {
        assert!(SKY.with(|v| v.is_some()));
        let mut ui = screen(1000., 700., Beat::Arrival, Rc::new(|_| {}));
        ui.frame_at(1000., 700., 0.);
        assert!(ui.animating());
        assert!(ui.rect_of_key("onboarding-skip").is_some());
        ui.frame_at(1000., 700., 5.);
        assert!(ui.rect_of_key("onboarding-next").is_none());
        ui.frame_at(1000., 700., 7.);
        assert!(ui.rect_of_key("onboarding-next").is_some());
        ui.frame_at(1000., 700., 18.);
        assert!(!ui.animating());
    }

    #[test]
    fn controls_stay_in_the_panel_and_clear_the_native_window_buttons() {
        for (w, h) in [
            (1040., 660.),
            (1480., 920.),
            (1152., 720.),
            (540., 920.),
            (360., 640.),
            (480., 360.),
        ] {
            for beat in [
                Beat::Arrival,
                Beat::Search,
                Beat::Tone,
                Beat::Sync,
                Beat::Home,
            ] {
                let mut ui = screen(w, h, beat, Rc::new(|_| {}));
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                assert_eq!(ui.rect_of_key(STAGE), Some([0., 0., w, h]));
                let [left, top, width, height] = ui.rect_of_key("onboarding-window").unwrap();
                assert!((2. * left + width - w).abs() < 1.1 && (2. * top + height - h).abs() < 1.1);
                assert_eq!([left, top, width, height], [0., 0., w, h]);
                for key in ["onboarding-next", "onboarding-skip", "onboarding-sound"] {
                    let [x, y, a, b] = ui.rect_of_key(key).unwrap();
                    assert!(x >= 90. || y >= 48., "{key} overlaps native traffic lights");
                    assert!(
                        x >= left
                            && y >= top
                            && x + a <= left + width + 1.
                            && y + b <= top + height + 1.,
                        "{key} in {beat:?} at {w}x{h}"
                    );
                }
            }
        }
    }

    #[test]
    fn sync_explanation_fits_without_clipping_line_ends() {
        for (w, h) in [(360., 640.), (480., 360.), (1040., 660.)] {
            let mut ui = screen(w, h, Beat::Sync, Rc::new(|_| {}));
            ui.set_reduced_motion(true);
            ui.frame_at(w, h, 0.);
            // The page fades in, so its text isn't in the first frame.
            ui.settle(w, h, 1. / 60., 120);
            let copy = ui
                .scene()
                .texts()
                .find(|t| t.shaped.shown == SYNC_COPY)
                .unwrap();
            assert_eq!(copy.shaped.lines.len(), 3);
            let [x, y] = copy.origin;
            let [left, _, width, _] = copy.clip.as_ref().map_or([0., 0., w, h], |c| c.rect);
            for edge in &copy.shaped.edges {
                assert!((left - 1. ..=left + width + 1.).contains(&(x + edge.x)));
            }
            assert!(y + copy.shaped.height <= ui.rect_of_key("onboarding-account").unwrap()[1]);
        }
    }

    #[test]
    fn keyboard_and_reduced_motion() {
        for beat in [
            Beat::Arrival,
            Beat::Search,
            Beat::Tone,
            Beat::Sync,
            Beat::Home,
        ] {
            let sent = Rc::new(RefCell::new(Vec::new()));
            let record = sent.clone();
            let mut ui = screen(
                480.,
                360.,
                beat,
                Rc::new(move |action| record.borrow_mut().push(action)),
            );
            ui.set_reduced_motion(true);
            ui.frame_at(480., 360., 0.);
            let [x, y, w, h] = ui.rect_of_key("onboarding-next").unwrap();
            assert!(x >= 0. && y >= 0. && x + w <= 480. && y + h <= 360.);
            assert!(ui.focus_key("onboarding-next"));
            for key in [Key::Enter, Key::Escape] {
                ui.input(Input::KeyDown {
                    key,
                    modifiers: Modifiers::NONE,
                    repeat: false,
                });
                ui.input(Input::KeyUp {
                    key,
                    modifiers: Modifiers::NONE,
                });
            }
            assert_eq!(*sent.borrow(), [OnboardingAction::Advance]);
        }
    }

    #[test]
    fn only_first_run_commits_and_skip_discards_the_preview() {
        for (first_run, skip) in [(true, true), (true, false), (false, false)] {
            let (mut frame, _) = mount(|_| {});
            let mut ctrl = OnboardingController::new(first_run, 0.);
            ctrl.sound_muted = true;
            frame.onboarding = Some(ctrl);
            take_events();
            frame.handle_onboarding_action(OnboardingAction::Advance);
            if first_run {
                assert_eq!(
                    frame.onboarding_projection().unwrap().beat,
                    Beat::CheckingStorage { skip: false }
                );
                frame.onboarding_import_reply(crate::onboarding::transfer::Reply::StorageReady);
                assert_eq!(frame.onboarding_projection().unwrap().beat, Beat::Import);
            }
            frame.handle_onboarding_action(OnboardingAction::Later);
            frame.handle_onboarding_action(OnboardingAction::SelectEngine(2));
            frame.handle_onboarding_action(OnboardingAction::ToggleSuggestions);
            frame.handle_onboarding_action(OnboardingAction::Advance);
            frame.onboarding_import_reply(crate::onboarding::transfer::Reply::Account {
                available: true,
            });
            frame.handle_onboarding_action(OnboardingAction::SelectPreset(2));
            frame.handle_onboarding_action(OnboardingAction::Advance);
            frame.handle_onboarding_action(OnboardingAction::Back);
            assert_eq!(frame.onboarding_projection().unwrap().preset, Some(2));
            frame.handle_onboarding_action(OnboardingAction::Advance);
            assert_eq!(frame.onboarding_projection().unwrap().beat, Beat::Sync);
            frame.handle_onboarding_action(OnboardingAction::Skip);
            assert_eq!(frame.onboarding_projection().unwrap().beat, Beat::Home);
            if skip {
                frame.handle_onboarding_action(OnboardingAction::Skip);
            } else {
                frame.run_command(crate::commands::Command::NewTab);
            }
            assert!(frame.onboarding_projection().is_none());
            let events = take_events().join("\n");
            assert_eq!(
                events.contains("space_theme_changed"),
                first_run && !skip,
                "{events}"
            );
            assert!(events.contains("onboarding_finished"), "{events}");
            assert_eq!(
                events.contains("curated:kagi"),
                first_run && !skip,
                "{events}"
            );
            assert_eq!(
                events.contains(r#""suggest":true"#),
                first_run && !skip,
                "{events}"
            );
            assert_eq!(frame.palette.is_open(), !skip);
        }
    }

    #[test]
    fn stage_handles_real_input_and_hands_off_to_empty_landing() {
        use super::super::{
            HostBridge,
            secant_overlay::{OverlayPaint, OverlayRoot},
        };
        let (mut frame, state) = mount(|state| state.empty_state = true);
        let mut controller = OnboardingController::new(true, 0.);
        controller.sound_muted = true;
        frame.onboarding = Some(controller);
        let mut root = OverlayRoot::new(1.);
        root.attach_sidebar(state.clone(), HostBridge::for_window(state.clone()));
        let layout = |root: &mut OverlayRoot, frame: &mut super::super::BrowserFrame| {
            frame.run_root_requests(root.take_requests());
            frame.advance_unseen();
            let facts = frame.root_facts();
            let paint =
                OverlayPaint::capture(&state.borrow(), &frame.theme_shared.borrow(), &facts);
            root.layout(paint, 1400., 900., 20.);
        };
        layout(&mut root, &mut frame);
        for label in [
            "Get started",
            "Continue",
            "Start fresh",
            "DuckDuckGo",
            "Continue",
            "Pine",
            "Continue",
        ] {
            assert!(root.handle_key(true, "escape", None, 0));
            assert!(root.handle_key(false, "escape", None, 0));
            layout(&mut root, &mut frame);
            let (x, y) = root
                .ui()
                .find_label(label)
                .unwrap_or_else(|| panic!("missing {label}"));
            for kind in [2, 0, 1] {
                assert!(root.handle_mouse(kind, x.into(), y.into(), 0, 0, 1, 0., 0.));
            }
            layout(&mut root, &mut frame);
            if matches!(
                frame.onboarding_projection().unwrap().beat,
                Beat::CheckingStorage { .. }
            ) {
                frame.onboarding_import_reply(crate::onboarding::transfer::Reply::StorageItem {
                    name: "Tangent Nightly Safe Storage".into(),
                });
                layout(&mut root, &mut frame);
            }
            if matches!(
                frame.onboarding_projection().unwrap().beat,
                Beat::OpeningStorage { .. }
            ) {
                assert!(root.ui().rect_of_key("keychain-companion-top").is_some());
                frame.handle_onboarding_action(OnboardingAction::StorageShown);
                frame.onboarding_import_reply(crate::onboarding::transfer::Reply::StorageReady);
                layout(&mut root, &mut frame);
            }
        }
        assert_eq!(frame.onboarding_projection().unwrap().preset, Some(2));
        let fresh = frame.landing_projection().unwrap().fresh;
        assert!(root.handle_key(true, "t", None, 8));
        layout(&mut root, &mut frame);
        assert!(root.ui().rect_of_key(STAGE).is_none());
        assert_eq!(frame.landing_projection().unwrap().fresh, fresh + 1);
        assert_eq!(
            root.ui().focused_key(),
            Some(super::super::secant_landing::FIELD)
        );
    }

    #[test]
    fn arc_controls_and_scroll_layout() {
        use crate::onboarding::transfer::{Reply, fixtures};
        let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
        model.beat = Beat::Import;
        let Reply::Sources { mut sources } = fixtures::arc_sources() else {
            unreachable!()
        };
        sources.truncate(2);
        for name in [
            "Research",
            "Weekend",
            "School",
            "Volunteer",
            "Design",
            "Archive",
        ] {
            let mut extra = sources[0].clone();
            extra.name = name.into();
            sources.push(extra);
        }
        let t = &mut model.transfer;
        t.reply(Reply::Sources { sources });
        t.choose(Choice::Browser(0));
        for i in 0..8 {
            t.reply(if i % 2 == 0 {
                fixtures::preview()
            } else {
                fixtures::work_preview()
            });
        }
        t.choose(Choice::ToggleCollection(0, 1));
        t.choose(Choice::ToggleProfile(1));

        let dir = std::env::var_os("TANGENT_SECANT_PNG_DIR").map(std::path::PathBuf::from);
        let mut gpu = dir.as_ref().map(|_| secant::gpu::Headless::new().unwrap());
        for (w, h, reduced) in [(1040., 660., false), (480., 360., true)] {
            let sent = Rc::new(RefCell::new(Vec::new()));
            let record = sent.clone();
            let sink: ActionSink = Rc::new(move |action| record.borrow_mut().push(action));
            let view = model.clone();
            let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                element(cx, &view, &sink, w, h)
            });
            ui.set_reduced_motion(reduced);
            ui.frame_at(w, h, 0.);
            ui.frame_at(w, h, 0.5);
            let [x, y, width, height] = ui.rect_of_key("transfer-list-Summary").unwrap();
            let footer = ui.rect_of_key("onboarding-next").unwrap();
            let heading = ui.rect_of_key("transfer-heading").unwrap();
            let [left, _, width_actions, _] = ui.rect_of_key("transfer-footer").unwrap();
            assert!((left + width_actions / 2. - w / 2.).abs() < 1.);
            assert!(
                height > h * 0.5 && y + height <= footer[1] && footer[1] + footer[3] <= h,
                "list {y} + {height} vs {footer:?}"
            );
            assert!(ui.scroll_state("transfer-list-Summary").unwrap().max > 200.);
            for key in [
                "transfer-ToggleProfile(0)",
                "transfer-ToggleCollection(0, 0)",
            ] {
                let [x, y, _, h] = ui.rect_of_key(key).unwrap();
                ui.input(Input::PointerDown {
                    x: x + 40.,
                    y: y + h / 2.,
                });
                ui.input(Input::PointerUp {
                    x: x + 40.,
                    y: y + h / 2.,
                });
            }
            ui.frame_at(w, h, 0.75);
            assert_eq!(
                *sent.borrow(),
                [
                    OnboardingAction::Transfer(Choice::ToggleProfile(0)),
                    OnboardingAction::Transfer(Choice::ToggleCollection(0, 0))
                ]
            );
            ui.input(Input::PointerLeave);
            for (i, dy) in [0., -179., -2000., 2000.].into_iter().enumerate() {
                let at = 1. + i as f64;
                ui.frame_at(w, h, at - 0.016);
                if dy != 0. {
                    ui.input(Input::Scroll {
                        x: x + width / 2.,
                        y: y + height / 2.,
                        dx: 0.,
                        dy,
                        precise: true,
                        phase: secant::ScrollPhase::Wheel,
                    });
                }
                ui.frame_at(w, h, at);
                ui.frame_at(w, h, at + 0.08);
                let moving = ui.rect_of_key("onboarding-next").unwrap();
                ui.frame_at(w, h, at + 0.7);
                let state = ui.scroll_state("transfer-list-Summary").unwrap();
                assert_eq!(
                    (state.edges().before, state.edges().after),
                    (i == 1 || i == 2, i != 2)
                );
                let now = ui.rect_of_key("onboarding-next").unwrap();
                assert_eq!(now[1], footer[1]);
                let title = ui.rect_of_key("transfer-heading").unwrap();
                if reduced || i == 3 {
                    assert!((now[0] - footer[0]).abs() < 0.5);
                    assert_eq!(title, heading);
                } else if i == 1 {
                    assert!(
                        title[1] < heading[1] && title[1] >= 10.,
                        "{heading:?} -> {title:?}"
                    );
                    assert!(
                        moving[0] > footer[0] && moving[0] < now[0],
                        "{footer:?} -> {moving:?} -> {now:?}"
                    );
                }
                if let (Some(gpu), Some(dir)) = (&mut gpu, &dir) {
                    std::fs::create_dir_all(dir).unwrap();
                    gpu.render(ui.scene(), w, h, 1.)
                        .unwrap()
                        .write_png(dir.join(format!("arc-{w}-{i}.png")))
                        .unwrap();
                }
            }
        }
    }

    #[test]
    #[ignore = "offscreen review frames; set TANGENT_SECANT_PNG_DIR"]
    fn onboarding_review() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = (1040., 660.);
        let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
        let sink: ActionSink = Rc::new(|_| {});
        let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
            let view = cx.read::<Option<OnboardingViewModel>>();
            element(cx, view.as_ref().as_ref().unwrap(), &sink, w, h)
        });
        let mut film = eclipse::Eclipse::new(gpu.context(), [1560, 990]);
        gpu.set_texture(&film.texture, &film.view);
        let mut raw = std::env::var_os("TANGENT_REVIEW_ALL")
            .map(|_| std::fs::File::create(dir.join("review.rgba")).unwrap());
        use crate::onboarding::transfer::fixtures;
        for i in 0..912 {
            match i {
                240 => {
                    model.beat = Beat::Import;
                    model.transfer.reply(fixtures::arc_sources());
                }
                294 => {
                    model.transfer.choose(Choice::Browser(0));
                    model.transfer.reply(fixtures::preview());
                    model.transfer.reply(fixtures::work_preview());
                }
                378 => {
                    model.transfer.choose(Choice::Commit);
                }
                394 => {
                    use crate::onboarding::transfer::{Receipt, Reply};
                    for (links, favorites, spaces) in [(42, 6, 2), (28, 0, 1)] {
                        model.transfer.reply(Reply::Finished(Receipt {
                            links,
                            favorites,
                            spaces,
                            profile: true,
                            ..Receipt::default()
                        }));
                    }
                }
                450 => {
                    model.transfer.choose(Choice::Another);
                }
                484 => {
                    model.transfer.choose(Choice::Browser(3));
                    model.transfer.reply(fixtures::locked_preview());
                    model.transfer.reply(fixtures::locked_preview());
                }
                518 => {
                    model.transfer.choose(Choice::Manual);
                    model.transfer.choose(Choice::Source(3));
                    model.transfer.reply(fixtures::locked_preview());
                }
                562 => {
                    model.transfer.choose(Choice::Data);
                }
                605 | 668 => {
                    model.transfer.choose(Choice::Review);
                }
                617 => {
                    model.transfer.choose(Choice::Destination);
                }
                642 => {
                    model.transfer.choose(Choice::Profile(1));
                }
                704 => {
                    model.transfer.choose(Choice::Commit);
                }
                716 => {
                    model
                        .transfer
                        .reply(crate::onboarding::transfer::Reply::Finished(
                            crate::onboarding::transfer::Receipt {
                                links: 23,
                                ..Default::default()
                            },
                        ));
                }
                750 => model.beat = Beat::Tone,
                776 => model.preset = Some(8),
                800 => model.preset = Some(2),
                828 => model.beat = Beat::Home,
                _ => {}
            }
            let t = i as f32 / 30.;
            model.eclipse = (t < RELEASE).then_some(film.texture);
            ui.provide(Some(model.clone()));
            ui.frame_at(w, h, i as f64 / 30.);
            if i == 816 {
                assert!(ui.find_label("Pine").is_some());
            }
            if i == 878 {
                assert!(ui.find_label("Open a tab").is_some());
            }
            let still = [
                0, 15, 30, 48, 68, 90, 120, 133, 145, 162, 195, 239, 270, 330, 420, 470, 500, 540,
                592, 664, 690, 740, 816, 878,
            ]
            .contains(&i);
            if still || raw.is_some() {
                if model.eclipse.is_some() {
                    film.draw(gpu.context(), t, w, h);
                }
                let image = gpu.render(ui.scene(), w, h, 1.).unwrap();
                if still {
                    image
                        .write_png(dir.join(format!("frame-{i:03}.png")))
                        .unwrap();
                }
                if let Some(file) = raw.as_mut() {
                    use std::io::Write;
                    file.write_all(&image.rgba).unwrap();
                }
            }
        }
    }

    #[test]
    #[ignore = "offscreen review of imported space icons"]
    fn arc_icon_review() {
        let mut gpu = secant::gpu::Headless::new().unwrap();
        let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |_| {
            let mut list = column().padding(16.).fill(INK);
            for group in super::super::spaces::ARC_PICKS.chunks(8) {
                let mut strip = row();
                for name in group {
                    strip = strip.child(import::icon_slot(ornament(name, 22., WHITE), 44.));
                }
                list = list.child(strip);
            }
            list
        });
        ui.frame_at(384., 340., 0.);
        let dir = std::path::PathBuf::from(std::env::var("TANGENT_SECANT_PNG_DIR").unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        gpu.render(ui.scene(), 384., 340., 2.)
            .unwrap()
            .write_png(dir.join("space-grid.png"))
            .unwrap();
    }

    #[test]
    fn keychain_companion_clears_appkit_panels() {
        // layoutWelcome centers the card on the full display. NSPanel.center()
        // leaves a quarter of the spare *visible* height above the panel.
        // The same card can land on different displays. All sizes are points.
        for (display_h, menu, dock, w, h) in [
            (1117_f32, 30., 0., 1040., 660.),
            (1117., 30., 0., 1480., 920.),
            (1440., 30., 0., 1040., 660.),
            (900., 30., 60., 1040., 660.),
            (780., 30., 0., 998., 624.),
            (600., 30., 0., 624., 480.),
            (540., 30., 0., 499., 432.),
            (450., 30., 0., 360., 360.),
        ] {
            for importing in [true, false] {
                let mut model = OnboardingViewModel::from(&OnboardingController::new(true, 0.));
                if importing {
                    model.beat = Beat::Import;
                    model.transfer.page = Page::Committing;
                    model.transfer.keychain_prompt = Some("Arc".into());
                } else {
                    model.beat = Beat::OpeningStorage { skip: false };
                    model.storage_item = "Tangent Nightly Safe Storage".into();
                }
                let sink: ActionSink = Rc::new(|_| {});
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &model, &sink, w, h)
                });
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                let card_top = ((display_h - h) / 2.).ceil();
                for (pw, ph) in [(440., 250.), (480., 300.), (520., 360.)] {
                    let left = (w - pw) / 2.;
                    let top = menu + ((display_h - menu - dock - ph) / 4.).ceil() - card_top;
                    // A panel covering the entire card leaves no room for text.
                    if left <= 0. && top <= 0. && left + pw >= w && top + ph >= h {
                        continue;
                    }
                    for key in ["keychain-companion-top", "keychain-companion-bottom"] {
                        let rect @ [x, y, width, height] = ui.rect_of_key(key).unwrap();
                        assert!(width > 0. && height > 0. && y >= 48. && y + height <= h);
                        assert!(
                            x + width <= left
                                || x >= left + pw
                                || y + height <= top
                                || y >= top + ph,
                            "{key} {rect:?} overlaps {pw}×{ph} panel at ({left}, {top}) on {display_h} pt display, importing={importing}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_guide_stands_beside_the_prompt_and_follows_it() {
        let overlap = |a: [f32; 4], b: [f32; 4]| {
            a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
        };
        for (w, h) in [
            (1480., 920.),
            (1040., 660.),
            (998., 624.),
            (624., 480.),
            (360., 640.),
        ] {
            for importing in [true, false] {
                let mut model = OnboardingViewModel::from(&OnboardingController::new(true, 0.));
                if importing {
                    model.beat = Beat::Import;
                    model.transfer.page = Page::Committing;
                    // The longest name of an item.
                    model.transfer.keychain_prompt = Some("Edge".into());
                } else {
                    model.beat = Beat::WaitingForStorage { skip: false };
                }
                let sink: ActionSink = Rc::new(|_| {});
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    let view = cx.read::<Option<OnboardingViewModel>>();
                    element(cx, view.as_ref().as_ref().unwrap(), &sink, w, h)
                });
                ui.set_reduced_motion(true);
                let mut at = 0.;
                let (pw, ph) = (434., 204.);
                let mut shown = 0;
                let mut hidden = 0;
                for x in [-pw + 30., 0., (w - pw) / 2., w - pw, w - 30.] {
                    for y in [-ph + 20., 0., (h - ph) / 4., (h - ph) / 2., h - ph, h - 20.] {
                        model.prompt = Some([x, y, pw, ph]);
                        ui.provide(Some(model.clone()));
                        ui.frame_at(w, h, at);
                        ui.frame_at(w, h, at + 1.);
                        at += 2.;
                        assert!(ui.rect_of_key("keychain-companion-top").is_none());
                        let Some(guide) = ui.rect_of_key("keychain-guide") else {
                            hidden += 1;
                            continue;
                        };
                        shown += 1;
                        let context = format!("{w}x{h} prompt ({x}, {y}) guide {guide:?}");
                        assert!(!overlap(guide, [x, y, pw, ph]), "{context}");
                        assert!(guide[0] >= 0. && guide[0] + guide[2] <= w, "{context}");
                        assert!(guide[1] >= 48. && guide[1] + guide[3] <= h, "{context}");
                        // Close enough to belong to it.
                        let near = [x - 20., y - 260., pw + 40., ph + 520.];
                        assert!(overlap(guide, near), "{context}");
                    }
                }
                assert!(
                    shown > 0 && (w < 700. || hidden == 0),
                    "{w}x{h}: {shown} shown, {hidden} hidden"
                );
                // On another display, or gone: the usual place, pointing at nothing.
                for prompt in [
                    Some([w + 200., 100., pw, ph]),
                    Some([-pw - 500., 100., pw, ph]),
                    None,
                ] {
                    model.prompt = prompt;
                    ui.provide(Some(model.clone()));
                    ui.frame_at(w, h, at);
                    at += 1.;
                    assert!(ui.rect_of_key("keychain-guide").is_none());
                    assert!(ui.rect_of_key("keychain-companion-top").is_some());
                }
            }
        }
    }

    /// Every page and state of the import, for the controls' geometry and,
    /// with TANGENT_SECANT_PNG_DIR, as pictures.
    #[test]
    fn import_pages_fit_and_keep_their_controls_apart() {
        use crate::onboarding::transfer::{Item, Left, Reason, Receipt, Reply, fixtures};
        const LONG: &str = "Dr. Wilhelmina Featherstonehaugh-Cholmondeley (research and teaching)";
        let mut states: Vec<(&str, Transfer)> = Vec::new();
        let mut add = |name, t: &Transfer| states.push((name, t.clone()));
        let part = |item, reason, count| Left {
            item,
            reason,
            count,
            retry: !matches!(reason, Reason::WrongKey | Reason::Skipped),
        };
        let mut t = Transfer::default();
        add("searching", &t);
        let mut none = t.clone();
        none.reply(Reply::Sources { sources: vec![] });
        add("no-browsers", &none);
        t.reply(fixtures::full_sources());
        t.sources[2].name = LONG.into();
        add("browsers", &t);
        let mut firefox = t.clone();
        firefox.choose(Choice::Browser(3));
        firefox.reply(fixtures::preview());
        add("firefox", &firefox);
        firefox.choose(Choice::Commit);
        add("copying", &firefox);
        firefox.reply(Reply::Finished(Receipt {
            links: 42,
            favorites: 6,
            spaces: 2,
            sessions: 31,
            dropped: 3,
            overflow: 12,
            left: vec![part(Item::Passwords, Reason::PrimaryPassword, 0)],
            ..Receipt::default()
        }));
        add("firefox-result", &firefox);
        t.choose(Choice::Browser(1));
        add("reading", &t);
        t.reply(fixtures::locked_preview());
        t.reply(fixtures::locked_preview());
        t.drafts[1].warning = "Chrome’s bookmarks couldn’t be read. ".into();
        add("chrome", &t);
        let mut one = t.clone();
        one.choose(Choice::Manual);
        add("profiles", &one);
        one.choose(Choice::Source(2));
        one.reply(fixtures::locked_preview());
        add("review", &one);
        one.choose(Choice::Data);
        one.choose(Choice::PasswordFile);
        add("data", &one);
        one.choose(Choice::Review);
        add("review-file", &one);
        one.choose(Choice::Destination);
        add("destination", &one);
        t.choose(Choice::Commit);
        add("approval", &t);
        t.choose(Choice::ConfirmKeychain);
        add("waiting", &t);
        t.reply(fixtures::denied());
        t.reply(Reply::Finished(Receipt {
            links: 4,
            profile: true,
            warning: "A space kept its default colors. ".into(),
            left: vec![
                part(Item::Passwords, Reason::Denied, 0),
                part(Item::Tabs, Reason::Unreadable, 0),
                part(Item::SignIns, Reason::WrongKey, 0),
                part(Item::Bookmarks, Reason::Skipped, 4),
            ],
            ..Receipt::default()
        }));
        add("denied", &t);
        t.choose(Choice::Another);
        t.imported.extend([1, 2]);
        add("browsers-after", &t);
        t.choose(Choice::Browser(1));
        add("still-there", &t);
        let mut dia = Transfer::default();
        dia.reply(fixtures::full_sources());
        dia.choose(Choice::Browser(0));
        dia.reply(fixtures::locked_preview());
        add("dia", &dia);
        dia.choose(Choice::ToggleCollection(0, 1));
        dia.choose(Choice::Commit);
        add("approval-all", &dia);
        dia.choose(Choice::ConfirmKeychain);
        dia.reply(Reply::Finished(Receipt {
            left: vec![
                part(Item::Passwords, Reason::Denied, 0),
                part(Item::SignIns, Reason::Denied, 0),
                part(Item::Tabs, Reason::Denied, 0),
            ],
            ..Receipt::default()
        }));
        add("nothing", &dia);

        let dir = std::env::var_os("TANGENT_SECANT_PNG_DIR").map(std::path::PathBuf::from);
        let mut gpu = dir.as_ref().map(|_| secant::gpu::Headless::new().unwrap());
        for (w, h) in [(1040., 660.), (480., 360.), (360., 360.)] {
            for (name, transfer) in &states {
                let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
                model.beat = Beat::Import;
                model.transfer = transfer.clone();
                let sink: ActionSink = Rc::new(|_| {});
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &model, &sink, w, h)
                });
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                ui.frame_at(w, h, 1.);
                if let (Some(gpu), Some(dir)) = (&mut gpu, &dir) {
                    std::fs::create_dir_all(dir).unwrap();
                    gpu.render(ui.scene(), w, h, 1.)
                        .unwrap()
                        .write_png(dir.join(format!("import-{w}-{name}.png")))
                        .unwrap();
                }
                let context = format!("{name} at {w}x{h}");
                if let Some([x, y, width, height]) = ui.rect_of_key("transfer-footer") {
                    assert!(
                        x >= 0. && x + width <= w && y + height <= h,
                        "{context}: footer {x} {width}"
                    );
                    if let Some(back) = ui.rect_of_key("onboarding-back") {
                        let apart = back[0] + back[2] <= x || back[1] >= y + height;
                        assert!(apart, "{context}: Back {back:?} under the footer at {x}");
                    }
                }
                if let Some([x, _, width, _]) = ui.rect_of_key("onboarding-next") {
                    assert!(x >= 0. && x + width <= w, "{context}: next {x} {width}");
                }
            }
        }
    }

    #[test]
    fn helium_names_its_own_key_and_says_why_no_passwords_come() {
        use crate::onboarding::transfer::fixtures;
        let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
        model.beat = Beat::Import;
        model.transfer.reply(fixtures::helium_sources());
        model.transfer.choose(Choice::Browser(0));
        model.transfer.reply(fixtures::preview());
        let summary = model.clone();
        let mut data = model.clone();
        data.transfer.choose(Choice::Manual);
        data.transfer.reply(fixtures::preview());
        data.transfer.choose(Choice::Data);
        assert_eq!(data.transfer.page, Page::Data);
        model.transfer.choose(Choice::Commit);
        let approval = model.clone();
        model.transfer.choose(Choice::ConfirmKeychain);
        let waiting = model.clone();
        model.transfer.reply(fixtures::finished());
        assert_eq!(model.transfer.page, Page::Done);
        let none = "Helium doesn’t save passwords, so there are none to bring.";
        let key = "“Helium Storage Key”";
        for (view, expected) in [
            (summary, none),
            (data, none),
            (approval, key),
            (waiting, key),
            (model, none),
        ] {
            for (w, h) in [(1040., 660.), (700., 640.)] {
                let page = view.transfer.page;
                let view = view.clone();
                let sink: ActionSink = Rc::new(|_| {});
                let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                    element(cx, &view, &sink, w, h)
                });
                ui.set_reduced_motion(true);
                ui.frame_at(w, h, 0.);
                ui.frame_at(w, h, 1.);
                let tree = ui.tree_json().to_string();
                assert!(tree.contains(expected), "{page:?} at {w}x{h}");
                assert!(!tree.contains("Safe Storage"), "{page:?} at {w}x{h}");
                // VoiceOver reads the same words, each as its own text.
                let spoken = secant::a11y::Bridge::new().full(&ui);
                assert!(
                    spoken.nodes.iter().any(|(_, node)| {
                        node.value().is_some_and(|words| words.contains(expected))
                    }),
                    "{page:?} at {w}x{h} isn’t read out"
                );
            }
        }
    }

    #[test]
    fn keychain_handoff_and_companion_frame_layout() {
        use crate::onboarding::transfer::fixtures;
        let mut model = OnboardingViewModel::from(&OnboardingController::new(false, 0.));
        model.beat = Beat::Import;
        model.transfer.reply(
            serde_json::from_str(
                r#"{"kind":"sources","sources":[
                  {"browser":"Arc","name":"Personal","history":true,"sessions":true}
                ]}"#,
            )
            .unwrap(),
        );
        model.transfer.choose(Choice::Browser(0));
        model.transfer.reply(fixtures::preview());
        assert!(model.transfer.choose(Choice::Commit).is_none());
        assert_eq!(model.transfer.page, Page::Keychain);

        let dir = std::env::var_os("TANGENT_SECANT_PNG_DIR").map(std::path::PathBuf::from);
        let mut gpu = dir.as_ref().map(|_| secant::gpu::Headless::new().unwrap());
        let (w, h) = (1040., 660.);

        // 1. Pre-flight Keychain explainer page.
        {
            let view = model.clone();
            let sink: ActionSink = Rc::new(|_| {});
            let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                element(cx, &view, &sink, w, h)
            });
            ui.set_reduced_motion(true);
            ui.frame_at(w, h, 0.);
            ui.frame_at(w, h, 0.5);
            let confirm = ui.rect_of_key("onboarding-next").unwrap();
            let skip = ui.rect_of_key("transfer-Transfer(SkipProtected)").unwrap();
            let list = ui.rect_of_key("transfer-list-Keychain").unwrap();
            assert!(list[1] + list[3] <= confirm[1] + 1.);
            assert!(confirm[1] + confirm[3] <= h);
            assert!(skip[1] + skip[3] <= h);
            if let (Some(gpu), Some(dir)) = (&mut gpu, &dir) {
                std::fs::create_dir_all(dir).unwrap();
                gpu.render(ui.scene(), w, h, 2.)
                    .unwrap()
                    .write_png(dir.join("keychain-preflight.png"))
                    .unwrap();
            }
        }

        // 2. Live companion while the Keychain lookup is pending.
        assert!(model.transfer.choose(Choice::ConfirmKeychain).is_some());
        assert_eq!(model.transfer.page, Page::Committing);
        assert_eq!(model.transfer.keychain_prompt.as_deref(), Some("Arc"));
        for (w, h, browser, file) in [
            (w, h, "Arc", "keychain-companion.png"),
            (480., 360., "Arc", "keychain-companion-compact.png"),
            (360., 360., "Edge", ""),
            (360., 640., "Edge", ""),
            (520., 360., "Chrome", ""),
            (540., 419., "Dia", ""),
            (480., 420., "Brave", ""),
            (559., 599., "Vivaldi", ""),
            (700., 640., "Helium", ""),
            (560., 600., "Edge", ""),
            (999., 615., "Chrome", ""),
            (1480., 920., "Edge", ""),
        ] {
            let mut view = model.clone();
            view.transfer.keychain_prompt = Some(browser.into());
            let sink: ActionSink = Rc::new(|_| {});
            let mut ui = brand::ui(PALETTES[0].spec(Appearance::Dark), move |cx| {
                let (width, height) = cx.size().unwrap_or((w, h));
                element(cx, &view, &sink, width, height)
            });
            ui.set_reduced_motion(!file.is_empty());
            // Start on the opposite side of the compact breakpoint and
            // verify the first frame following a change of display or zoom.
            let (start_w, start_h) = if h < 600. {
                (1480., 920.)
            } else {
                (480., 360.)
            };
            ui.frame_at(start_w, start_h, 0.);
            ui.frame_at(w, h, 0.5);
            assert_eq!(ui.rect_of_key("onboarding-window"), Some([0., 0., w, h]));
            let top = ui.rect_of_key("keychain-companion-top").unwrap();
            let bottom = ui.rect_of_key("keychain-companion-bottom").unwrap();
            let context = format!("{browser} {w}×{h}: {top:?}, {bottom:?}");
            for [x, y, width, height] in [top, bottom] {
                assert!(x >= 0. && x + width <= w + 0.5, "{context}");
                assert!(y >= 0. && y + height <= h + 0.5, "{context}");
                assert!((x + width / 2. - w / 2.).abs() < 1., "{context}");
            }
            let gap = bottom[1] - (top[1] + top[3]);
            assert!((0.0..=12.).contains(&gap), "{context}");
            assert!(
                top[1] >= 48. || (top[0] >= 90. && top[0] + top[2] <= w - 52.),
                "{context}"
            );
            if !file.is_empty()
                && let (Some(gpu), Some(dir)) = (&mut gpu, &dir)
            {
                gpu.render(ui.scene(), w, h, 2.)
                    .unwrap()
                    .write_png(dir.join(file))
                    .unwrap();
            }
        }
    }
}
