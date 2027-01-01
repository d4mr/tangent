//! App-wide update facts, with per-window hover and disclosure state.
use std::cell::Cell;
use std::rc::Rc;

use secant::prelude::*;
use secant::theme::Theme;
use secant::vector::{Icon, Path};
use secant_kit::chrome::{Glyph, glyph};

use super::Host;
use crate::frame::secant_media_chip::ExpandAnim;
use crate::host_event::HostEvent;
use crate::state::{UpdateNotice, UpdatePhase};

pub(super) const COMPACT: f32 = 52.0;
const ACTION_HEIGHT: f32 = 42.;
const DWELL: f64 = 0.25;
const NOTES: &str = "https://tangent.place/release-notes/";

#[derive(Default)]
struct Disclosure {
    over_heading: Cell<bool>,
    entered: Cell<Option<f64>>,
    pinned: Cell<bool>,
    closed: Cell<bool>,
    motion: Cell<ExpandAnim>,
}

impl Disclosure {
    fn close(&self) {
        self.pinned.set(false);
        self.closed.set(self.entered.get().is_some());
    }
}

fn symbol(which: Glyph, size: f32) -> El {
    icon(&glyph(which)).size(size, size).decorative()
}

// Two halves of one orbit, so the planet actually occludes its far side.
// The lighting and grain stay on the sphere while the orbit tilts on hover.
fn mark(installed: bool, lift: f32, seed: Seed, dark: bool) -> El {
    fn orbit(d: &str) -> Icon {
        Icon::new(
            [0., 0., 34., 34.],
            vec![Path::parse(d).expect("orbit arc").stroke(1.65)],
        )
    }
    thread_local! {
        static FAR: Icon = orbit("M1.2 17 C1.2 11.8 32.8 11.8 32.8 17");
        static NEAR: Icon = orbit("M1.2 17 C1.2 22.2 32.8 22.2 32.8 17");
    }
    let tint = |l, c, shift| Paint::Raw(tone(seed, l, c, shift), 1.);
    let mut globe = el()
        .size(23., 23.)
        .radius(12.)
        .left(5.5)
        .top(5.5)
        .fill(
            Gradient::radial([0.28, 0.16], [0.87, 0.87])
                .stop(0., tint(0.97, 0.046, -18.))
                .stop(0.48, tint(0.80, 0.13, -8.))
                .stop(0.87, tint(0.57, 0.18, 13.))
                .stop(1., tint(0.66, 0.13, 19.)),
        )
        .grain(0.115)
        .shadow(Shadow::drop(1., 4.).paint(Paint::black(0.10)));
    let mut art = stack().size(34., 34.).shrink(0.);
    if installed {
        // A softly lit crescent with a dimly visible night side.
        globe = globe.clip().child(
            el().size(23., 23.)
                .radius(12.)
                .left(5.)
                .top(-5.)
                .fill(
                    Gradient::linear(130.)
                        .stop(0., tint(if dark { 0.43 } else { 0.91 }, 0.07, -8.))
                        .stop(1., tint(if dark { 0.31 } else { 0.85 }, 0.09, 8.)),
                )
                .grain(0.08)
                .shadow(Shadow::drop(0., 3.).paint(Paint::black(0.15))),
        );
        art = art.child(globe);
    } else {
        let ring = |shape: &Icon, color| {
            icon(shape)
                .size(34., 34.)
                .left(0.)
                .top(0.)
                .ink(color)
                .rotate(-27. - 11. * lift)
                .decorative()
        };
        art = art
            .child(FAR.with(|i| ring(i, tint(if dark { 0.69 } else { 0.62 }, 0.10, -4.))))
            .child(globe)
            .child(NEAR.with(|i| ring(i, tint(if dark { 0.94 } else { 0.53 }, 0.115, 5.))));
    }
    art.translate(0., -1.5 * lift).pass_through()
}

// Preserve the active space’s hue, including low-saturation and custom themes.
// Keep highlights in gamut so clipping never brightens the button under white type.
fn tone(seed: Seed, l: f32, c: f32, shift: f32) -> Oklch {
    let hue = (seed.h_deg + shift).rem_euclid(360.);
    Oklch::new(
        l,
        (c * seed.s.sqrt()).min(secant::color::gamut_max_chroma(l, hue)),
        hue,
    )
}

pub(crate) fn action(
    host: &Rc<Host>,
    notice: &UpdateNotice,
    action: &'static str,
) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    let build = notice.build.clone();
    move |_| {
        host.emit(HostEvent::UpdateNotice {
            build: build.clone(),
            action: action.into(),
        })
    }
}

pub(crate) fn notes(host: &Rc<Host>) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| {
        host.emit(HostEvent::Navigate {
            target: "new_tab",
            input: NOTES.into(),
        })
    }
}

fn background(seed: Seed, dark: bool) -> Gradient {
    let tint = |l, c, shift| Paint::Raw(tone(seed, l, c, shift), 1.);
    if dark {
        Gradient::linear(132.)
            .stop(0., tint(0.315, 0.055, -8.))
            .stop(1., tint(0.275, 0.042, 12.))
    } else {
        Gradient::linear(132.)
            .stop(0., tint(0.985, 0.012, -8.))
            .stop(1., tint(0.955, 0.032, 12.))
    }
}

fn close_action(host: &Rc<Host>, notice: &UpdateNotice) -> impl Fn(&mut Act) + 'static {
    action(
        host,
        notice,
        if notice.phase == UpdatePhase::Installed {
            "acknowledge"
        } else {
            "dismiss"
        },
    )
}

fn escape_key(
    host: &Rc<Host>,
    notice: &UpdateNotice,
    expanded: Option<Rc<Disclosure>>,
) -> impl Fn(&mut Act, KeyPress) -> Handled + 'static {
    let close = close_action(host, notice);
    move |act, key| {
        if key.key != Key::Escape || key.modifiers != Modifiers::NONE {
            return Handled::No;
        }
        if !key.repeat {
            if let Some(state) = &expanded {
                state.close();
                act.focus_key("update-heading");
                act.request_frame();
            } else {
                close(act);
            }
        }
        Handled::Yes
    }
}

// A bounded wash for the checkbox and close button. Secant supplies the
// keyboard focus ring. The disclosure and text link have their own looks.
fn interactive(control: El, theme: &Theme) -> El {
    let wash = secant_kit::wash(theme);
    control
        .focusable()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(wash.rest))
        .pressed(move |s| s.fill(wash.hover))
        .animate_look(secant::motion::SNAPPY)
}

fn dismiss(host: &Rc<Host>, notice: &UpdateNotice, theme: &Theme) -> El {
    interactive(row(), theme)
        .key("update-dismiss")
        .size(24., 24.)
        .radius(12.)
        .shrink(0.)
        .role(Role::Button)
        .label("Dismiss update notice")
        .align(Align::Center)
        .justify(Justify::Center)
        .press_scale(0.93)
        .child(
            icon(&glyph(Glyph::Close))
                .size(13., 13.)
                .ink(Ink::Quiet)
                .decorative(),
        )
        .on_press(close_action(host, notice))
}

// The menu, sidebar and About all use Sparkle’s measured whole percent.
// An unknown length is a moving highlight, never a made-up percentage.
pub(crate) fn progress(cx: &mut Cx, key: &'static str, percent: Option<u8>, label: &str) -> El {
    // Smooth the paint only. Text and accessibility report the actual sample.
    // A newly opened view starts at its current value, never back at zero.
    let now = cx.now();
    let target = f32::from(percent.unwrap_or_default());
    let fill = cx.component(key, |cx| {
        let state = cx
            .state("fill", || Rc::new(Cell::new((now, target, target))))
            .get(cx);
        let (start, from, to) = state.get();
        let t = ((now - start) / 0.18).clamp(0., 1.) as f32;
        let current = if t >= 1. {
            to
        } else {
            from + (to - from) * (1. - (1. - t).powi(3))
        };
        if cx.reduced_motion() || cx.instant() || percent.is_none() || target < current {
            state.set((now, target, target));
            return target;
        }
        if to != target {
            state.set((now, current, target));
        }
        cx.animate_while(current != target);
        current
    });
    let mut track = row()
        .key(key)
        .fill_width()
        .height(5.)
        .radius(2.5)
        .clip()
        .role(Role::ProgressBar)
        .label(label)
        .fill(if cx.theme().dark {
            Paint::white(0.12)
        } else {
            Paint::black(0.09)
        });
    if let Some(value) = percent {
        track = track.value(format!("{value}%"));
        if fill > 0. {
            track = track.child(
                el().height(5.)
                    .width_pct(fill)
                    .key("measured-fill")
                    .radius(2.5)
                    .fill(Tok::Accent),
            );
        }
    } else {
        let moving = !cx.reduced_motion() && !cx.instant();
        cx.animate_while(moving);
        let t = if moving {
            (cx.now() * 2.7).sin() as f32
        } else {
            0.
        };
        let center = 0.5 + 0.31 * t;
        track = track.child(
            el().fill_width().height(5.).fill(
                Gradient::horizontal()
                    .stop(center - 0.19, Paint::Clear)
                    .stop(center, Tok::Accent)
                    .stop(center + 0.19, Paint::Clear),
            ),
        );
    }
    track
}

fn transfer_header(
    cx: &mut Cx,
    title: &str,
    percent: Option<u8>,
    remaining: f32,
    width: f32,
) -> El {
    // Leave room for “Downloading” and a three-digit percentage beside ×.
    let narrow = width < 210.;
    let brand = mark(false, remaining, cx.theme().spec.seed, cx.theme().dark);
    let brand = if narrow {
        stack()
            .size(24., 34.)
            .shrink(0.)
            .child(brand.left(-5.).scale(0.7))
    } else {
        brand
    };
    let mut line = row()
        .fill_width()
        .align(Align::Center)
        .justify(Justify::Between)
        .gap(4.)
        .child(
            text(title)
                .key("transfer-title")
                .shrink(0.)
                .font_size(if narrow { 11.5 } else { 12. })
                .weight(620.)
                .ink(Ink::Primary),
        );
    if let Some(value) = percent {
        line = line.child(
            text(format!("{value}%"))
                .key("transfer-percent")
                .shrink(0.)
                .font_size(11.5)
                .weight(560.)
                .ink(Ink::Quiet),
        );
    }
    row()
        .grow()
        .min_width(0.)
        .gap(6.)
        .align(Align::Center)
        .child(brand)
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(6.)
                .opacity(1. - remaining.powi(3))
                .translate(0., 6. * remaining)
                .child(line)
                .child(progress(cx, "update-progress", percent, title)),
        )
}

pub(super) fn element(cx: &mut Cx, width: f32, notice: &UpdateNotice, host: &Rc<Host>) -> El {
    // Sparkle reports that the process is still running before sending quit.
    // The same message must remain useful if the person cancels a quit prompt.
    let status = match notice.phase {
        UpdatePhase::Restarting => Some(("Restarting…", "Finishing update")),
        UpdatePhase::WaitingForQuit => Some(("Waiting for quit", "Quit with ⌘Q")),
        UpdatePhase::QuitRequested => Some(("Quit requested", "Use ⌘Q to finish")),
        UpdatePhase::RestartFailed => Some(("Update stopped", "Settings → About")),
        _ => None,
    };
    if let Some((title, detail)) = status {
        let theme = cx.theme();
        let mut card = row()
            .key("update-card")
            .role(Role::Group)
            .label(title)
            .fill_width()
            .height(COMPACT)
            .padding_xy(7., 0.)
            .align(Align::Center)
            .gap(4.)
            .radius(13.)
            .squircle()
            .fill(background(theme.spec.seed, theme.dark))
            .child(
                column()
                    .grow()
                    .min_width(0.)
                    .gap(2.)
                    .child(
                        text(title)
                            .weight(620.)
                            .font_size(12.)
                            .ink(Ink::Primary)
                            .truncate(),
                    )
                    .child(text(detail).font_size(11.).ink(Ink::Quiet).truncate()),
            );
        if notice.phase == UpdatePhase::WaitingForQuit {
            card = card.child(
                secant_kit::in_surface(row(), theme)
                    .key("update-retry")
                    .height(30.)
                    .padding_xy(7., 0.)
                    .radius(8.)
                    .shrink(0.)
                    .role(Role::Button)
                    .label("Retry quit")
                    .focusable()
                    .cursor(Cursor::Pointer)
                    .align(Align::Center)
                    .child(text("Retry").weight(600.).font_size(12.).ink(Ink::Primary))
                    .on_press(action(host, notice, "retry-quit")),
            );
        }
        return card
            .on_key(escape_key(host, notice, None))
            .child(dismiss(host, notice, theme));
    }
    let installed = notice.phase == UpdatePhase::Installed;
    // A recheck, unknown length, byte samples and extraction are one
    // continuous presentation of this offer, never a new card per sample.
    let transfer = match notice.phase {
        UpdatePhase::Downloading(percent) => Some(("Downloading", percent)),
        UpdatePhase::Preparing => Some(("Preparing…", None)),
        _ => None,
    };
    let (title, verb, request) = match notice.phase {
        UpdatePhase::Available | UpdatePhase::Downloading(_) | UpdatePhase::Preparing => {
            ("Update available", "Download update", "download")
        }
        UpdatePhase::Ready => ("Update ready", "Restart and update", "restart"),
        UpdatePhase::Installed => ("Tangent updated", "Release notes", "acknowledge"),
        _ => return el(),
    };
    let state = cx.component(&format!("update-{}-{request}", notice.build), |cx| {
        cx.state("disclosure", || Rc::new(Disclosure::default()))
            .get(cx)
    });
    let now = cx.now();
    let still = cx.reduced_motion() || cx.instant();
    // The input clock can still be at the last frame before a long idle.
    // Only the heading starts disclosure. Dwelling over × must never
    // replace the close target under a stationary pointer with Restart.
    if state.over_heading.get() && state.entered.get().is_none() {
        state.entered.set(Some(now));
    }
    let age = state.entered.get().map(|start| (now - start).max(0.0));
    let open = transfer.is_none()
        && !installed
        && !state.closed.get()
        && (state.pinned.get() || age.is_some_and(|s| s >= DWELL));
    let mut motion = state.motion.get();
    let (reveal, running) = motion.advance(if open { 1.0 } else { 0.0 }, now, still);
    state.motion.set(motion);
    let waiting = age.is_some_and(|s| s < DWELL) && !state.closed.get();
    let lift = if still {
        0.0
    } else {
        age.map_or(0.0, |s| {
            ((s / DWELL).min(1.0) as f32 * std::f32::consts::PI).sin()
        })
    };
    let available = request != "download" || notice.can_check;
    let flowing = available && !still && reveal > 0. && transfer.is_none();
    cx.animate_while(running || waiting || flowing);

    let dark = cx.theme().dark;
    let seed = cx.theme().spec.seed;
    let tint = move |l, c, shift| Paint::Raw(tone(seed, l, c, shift), 1.);
    let accent = if dark {
        tint(0.84, 0.14, 0.)
    } else {
        tint(0.45, 0.20, 0.)
    };
    let sky = background(seed, dark);
    let enabled = open && reveal >= 0.999;
    let mut caption = row().height(15.);
    if !installed {
        // Hand the same line over to the link without drawing two
        // strings on top of each other during the transition.
        caption = caption.opacity((1. - 2. * reveal).max(0.)).child(
            text(if notice.version.is_empty() {
                "Tangent".into()
            } else {
                format!("Tangent {}", notice.version)
            })
            .font_size(11.5)
            .ink(Ink::Quiet)
            .truncate(),
        );
    }
    let mut heading = row()
        .radius(9.)
        .grow()
        .min_width(0.)
        .height(COMPACT)
        .align(Align::Center)
        .gap(6.)
        .key("update-heading")
        .child(mark(installed, lift, seed, dark))
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(1.)
                .child(if installed {
                    row()
                        .align(Align::Center)
                        .gap(4.)
                        .child(crate::frame::brand::wordmark(13.).translate(0., 1.5))
                        .child(
                            text("updated")
                                .font_size(12.25)
                                .weight(650.)
                                .ink(Ink::Primary)
                                .decorative(),
                        )
                } else {
                    text(title)
                        .font_size(12.25)
                        .weight(650.)
                        .ink(Ink::Primary)
                        .truncate()
                })
                .child(caption),
        );
    if !installed {
        let toggle = state.clone();
        let hover = state.clone();
        let down = state.clone();
        heading = heading
            // Leave the keyboard ring inside the card and clear of the
            // action row. Clicking a disabled checkbox must not erase part
            // of a ring painted over that checkbox by the heading.
            .top(8.)
            .left(0.)
            .height(COMPACT - 16.)
            .role(Role::Button)
            .label(format!("{title} {}", notice.version))
            .focusable()
            .cursor(Cursor::Pointer)
            .hover(|s| s.opacity(0.84))
            .pressed(|s| s.opacity(0.62))
            .animate_look(secant::motion::SNAPPY)
            .expanded(open)
            // A deliberate press owns disclosure until release. Don't let
            // the dwell timer put Download or Restart under a held button.
            .on_pointer_down(move |act, p| {
                if !open && p.button == Button::Primary {
                    down.closed.set(true);
                    act.request_frame();
                }
            })
            .on_hover(move |act, inside| {
                hover.over_heading.set(inside);
                if !inside && !open {
                    hover.entered.set(None);
                }
                act.request_frame();
            })
            .on_press(move |act| {
                if open {
                    toggle.close();
                } else {
                    toggle.closed.set(false);
                    toggle.pinned.set(true);
                }
                act.request_frame();
            });
    }
    // The release link is a sibling of the disclosure, with a separate hit
    // target and focus stop. Never nest a link inside the disclosure button.
    let mut header = stack()
        .grow()
        .min_width(0.)
        .height(COMPACT)
        .child(heading.fill_width());
    if installed || reveal > 0. {
        let active = installed || enabled;
        let link = row()
            .key("update-notes")
            .left(40.)
            .top(27.)
            .height(18.)
            .align(Align::Center)
            .gap(2.)
            .radius(4.)
            .role(Role::Link)
            .label(if installed {
                "Tangent updated. Release notes"
            } else {
                "Release notes"
            })
            .focusable()
            .disabled(!active)
            .opacity(if installed {
                1.
            } else {
                (2. * reveal - 1.).max(0.)
            })
            .native_cursor(if active {
                Cursor::Pointer
            } else {
                Cursor::Default
            })
            .on_press(notes(host))
            .group("update-link")
            .pressed(|s| s.opacity(0.62))
            .animate_look(secant::motion::SNAPPY)
            .child(
                text("Release notes")
                    .font_size(11.5)
                    .weight(530.)
                    .ink(accent),
            )
            .child(
                symbol(Glyph::Forward, 14.)
                    .rotate(-45.)
                    .ink(accent)
                    .group_hover("update-link", |s| s.translate(1., -1.))
                    .animate_look(secant::motion::SNAPPY),
            )
            .child(
                el().left(0.)
                    .right(16.)
                    .bottom(2.)
                    .height(1.)
                    .fill(accent)
                    .opacity(0.)
                    .group_hover("update-link", |s| s.opacity(1.))
                    .animate_look(secant::motion::SNAPPY)
                    .decorative()
                    .pass_through(),
            );
        header = header.child(link);
    }
    if let Some((status, percent)) = transfer {
        // Retire the controls immediately, keeping their geometry just long
        // enough to fade into the live header. The bottom edge stays put.
        header = transfer_header(cx, status, percent, reveal, width);
    }
    let close = dismiss(host, notice, cx.theme());
    let header = row()
        .fill_width()
        .height(COMPACT)
        .shrink(0.)
        .padding_xy(7., 0.)
        .align(Align::Center)
        .child(header)
        .child(close);
    let hover = state.clone();
    let leave = state.clone();
    let mut card = column()
        .key("update-card")
        .fill_width()
        .height(COMPACT + ACTION_HEIGHT * reveal)
        .clip()
        .radius(13.)
        .squircle()
        .fill(sky)
        .grain(if dark { 0.068 } else { 0.022 })
        .shadow(Shadow::drop(3., 12.).paint(Paint::black(if dark { 0.14 } else { 0.08 })))
        .on_hover(move |act, inside| {
            if !inside {
                hover.over_heading.set(false);
                hover.closed.set(false);
                hover.entered.set(None);
            }
            act.request_frame();
        })
        .on_press_outside(move |act| {
            leave.close();
            act.request_frame();
        })
        .on_key(escape_key(host, notice, open.then(|| state.clone())))
        .child(header);
    if reveal > 0.0 {
        // The two actions share the same row, even at minimum sidebar width.
        let narrow = width < 248.;
        let mut details = row()
            .fill_width()
            .height(ACTION_HEIGHT)
            .shrink(0.)
            .padding_xy(9., 0.)
            .opacity(reveal)
            .translate(
                0.,
                if transfer.is_some() {
                    -10. * (1. - reveal)
                } else {
                    0.
                },
            )
            .gap(6.);
        let checked = notice.automatic_downloads == Some(true);
        // Let the checkbox follow the expanding card, with a short, soft
        // overshoot. Driving it from reveal keeps interrupted hovers reversible.
        let arrive = ((reveal - 0.35) / 0.65).clamp(0., 1.);
        let pop = 1. + 0.08 * (arrive * std::f32::consts::PI).sin() - 0.4 * (1. - arrive).powi(2);
        let check = row()
            .size(15., 15.)
            .shrink(0.)
            .radius(5.)
            .align(Align::Center)
            .justify(Justify::Center)
            .fill(if checked {
                accent
            } else if dark {
                Paint::white(0.11)
            } else {
                Paint::black(0.06)
            })
            .hairline(if checked {
                Paint::Clear
            } else if dark {
                Paint::white(0.27)
            } else {
                Paint::black(0.24)
            })
            .animate_look(secant::motion::SNAPPY)
            .scale(pop)
            .child(
                symbol(Glyph::Check, 15.)
                    .ink(if dark {
                        Paint::black(1.)
                    } else {
                        Paint::white(1.)
                    })
                    .scale(if checked { 1. } else { 0.5 })
                    .opacity(if checked { 1. } else { 0. })
                    .animate_look(secant::motion::SNAPPY),
            );
        let tip = cx.theme().clone();
        let can_toggle = enabled && notice.automatic_downloads.is_some();
        let setting = if notice.automatic_downloads.is_none() {
            "Enable automatic checks in Update Settings to download automatically"
        } else {
            "Automatically download updates"
        };
        let auto = interactive(row(), cx.theme())
            .radius(7.)
            .key("update-automatic")
            .height(33.)
            .width(if narrow { 58. } else { 114. })
            .shrink(0.)
            .padding_xy(4., 0.)
            .align(Align::Center)
            .gap(6.)
            .opacity(if notice.automatic_downloads.is_some() {
                arrive
            } else {
                0.5 * arrive
            })
            .translate(-9. * (1. - arrive), 0.)
            .tooltip(move || secant_kit::tooltip(&tip, setting))
            .role(Role::Checkbox)
            .selected(checked)
            .label(setting)
            .cursor(if can_toggle {
                Cursor::Pointer
            } else {
                Cursor::Default
            })
            .disabled(!can_toggle)
            .on_press(action(
                host,
                notice,
                if checked {
                    "disable-downloads"
                } else {
                    "enable-downloads"
                },
            ))
            .child(check)
            .child(
                text(if narrow { "Auto" } else { "Auto-download" })
                    .font_size(11.5)
                    .weight(520.)
                    .ink(Ink::Primary),
            );
        // Work in elapsed seconds, not frames. No motion clock when the
        // action is hidden or Reduce Motion is enabled.
        let phase = if flowing {
            (now.rem_euclid(4.8) * std::f64::consts::TAU / 4.8) as f32
        } else {
            0.
        };
        let glow = 0.5 + 0.31 * phase.sin();
        let button = row()
            .key("update-action")
            .grow()
            .min_width(0.)
            .height(33.)
            .radius(8.)
            .squircle()
            .role(Role::Button)
            .label(verb)
            .focusable()
            .disabled(!enabled || !available)
            .opacity(if available { 1. } else { 0.5 })
            .cursor(if enabled && available {
                Cursor::Pointer
            } else {
                Cursor::Default
            })
            .justify(Justify::Center)
            .align(Align::Center)
            .gap(5.)
            .fill(
                Gradient::linear(98. + 9. * phase.cos())
                    .stop(0., tint(0.42, 0.18, -14.))
                    .stop(glow, tint(0.54, 0.225, 14. + 13. * phase.cos()))
                    .stop(1., tint(0.415, 0.185, -4.)),
            )
            .grain(0.044)
            .hover(|s| s.border(1.5, Paint::white(0.58)))
            .pressed(move |s| s.fill(tint(0.37, 0.17, 0.)))
            .press_scale(0.97)
            .on_press(action(host, notice, request))
            .child(
                symbol(
                    if request == "restart" {
                        Glyph::Reload
                    } else {
                        Glyph::Download
                    },
                    17.,
                )
                .ink(Paint::white(1.)),
            )
            .child(
                text(if request == "restart" {
                    if narrow { "Restart" } else { "Restart now" }
                } else {
                    "Download"
                })
                .key("update-action-label")
                .font_size(12.)
                .weight(610.)
                .ink(Paint::white(1.)),
            );
        details = details.child(auto).child(button);
        if !enabled {
            details = details.pass_through();
        }
        card = card.child(details);
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{HostBridge, test_frame};
    use secant::Input;
    use secant_kit::chrome::PALETTES;

    fn scene(phase: UpdatePhase, mode: Appearance, width: f32) -> Ui {
        scene_with_setting(phase, mode, width, Some(true), true)
    }

    fn scene_with_setting(
        phase: UpdatePhase,
        mode: Appearance,
        width: f32,
        automatic_downloads: Option<bool>,
        can_check: bool,
    ) -> Ui {
        let (_, state) = test_frame::mount(|s| {
            s.sidebar_width = width.into();
            s.tabs = vec![test_frame::tab(0)];
        });
        let model = super::super::SidebarModel::capture(&state.borrow());
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let notice = UpdateNotice {
            phase,
            build: "123".into(),
            version: "1.2.0".into(),
            automatic_downloads,
            sidebar_visible: true,
            can_check,
        };
        let extras = super::super::SidebarExtras {
            update: Some(notice),
            favorites_hint_dismissed: true,
            ..Default::default()
        };
        let mut ui = Ui::new(PALETTES[0].spec(mode), move |cx| {
            stack()
                .fill_width()
                .fill_height()
                .child(super::super::element(
                    cx, &model, &host, None, None, None, &extras,
                ))
        });
        ui.frame_at(width, HEIGHT, 0.);
        ui.frame_at(width, HEIGHT, 0.016);
        test_frame::take_events();
        ui
    }

    const HEIGHT: f32 = 800.;

    fn hover(ui: &mut Ui, width: f32) {
        let [x, y, _, h] = ui.rect_of_key("update-card").unwrap();
        ui.input(Input::PointerMove {
            x: x + 57.,
            y: y + h / 2.,
        });
        ui.frame_at(width, HEIGHT, 0.03);
    }

    // Secant receives tracking moves even over window drag zones. A real
    // mouse-down at the same point would be lost before reaching Secant.
    fn check_target(ui: &Ui, key: &str, width: f32, x: f32, y: f32) {
        use crate::frame::{drag_regions, secant_overlay::keyed_geometry};
        let geometry = keyed_geometry(ui);
        let flags = drag_regions::DragRegionUi {
            enabled: true,
            sidebar_expanded: true,
            sidebar_width: width,
            window: (width, HEIGHT),
            ..Default::default()
        };
        let zones =
            drag_regions::compute_drag_zones(&drag_regions::layout_from(&flags, &geometry, false));
        let drags = |x, y| {
            zones
                .iter()
                .any(|z| x >= z.x && x < z.x + z.w && y >= z.y && y < z.y + z.h)
        };
        assert!(
            !drags(x, y),
            "{key} at {x},{y} starts a window drag: {zones:?}"
        );
        assert!(
            drags(x, HEIGHT / 2.),
            "unused space above the footer must still drag"
        );
    }

    fn click(ui: &mut Ui, key: &str) {
        let [x, y, w, h] = ui.rect_of_key(key).expect(key);
        let (x, y) = (x + w / 2., y + h / 2.);
        let width = ui.rect_of_key("update-card").unwrap()[2] + 16.;
        ui.input(Input::PointerMove { x, y });
        ui.frame(width, HEIGHT, 1. / 60.);
        check_target(ui, key, width, x, y);
        ui.input(Input::PointerDown { x, y });
        ui.frame(width, HEIGHT, 1. / 60.);
        let [left, top, w, h] = ui.rect_of_key(key).expect(key);
        assert!(
            x >= left && x < left + w && y >= top && y < top + h,
            "{key} moved off the pointer"
        );
        ui.input(Input::PointerUp { x, y });
        ui.settle(width, HEIGHT, 1. / 60., 20);
    }

    #[test]
    fn an_expanded_offer_folds_into_progress_without_restarting_for_each_sample() {
        let (_, state) = test_frame::mount(|_| {});
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let phase = Rc::new(Cell::new(UpdatePhase::Available));
        let source = phase.clone();
        let mut ui = Ui::new(PALETTES[0].spec(Appearance::Dark), move |cx| {
            let notice = UpdateNotice {
                phase: source.get(),
                build: "42".into(),
                version: "1.2".into(),
                automatic_downloads: Some(true),
                sidebar_visible: true,
                can_check: true,
            };
            column()
                .size(280., 160.)
                .justify(Justify::End)
                .child(element(cx, 280., &notice, &host))
        });
        ui.frame_at(280., 160., 0.);
        ui.input(Input::PointerMove { x: 65., y: 130. });
        ui.frame_at(280., 160., 0.03);
        for t in [0.3, 0.6] {
            ui.frame_at(280., 160., t);
        }
        assert_eq!(
            ui.rect_of_key("update-card").unwrap()[3],
            COMPACT + ACTION_HEIGHT
        );
        phase.set(UpdatePhase::Downloading(None));
        ui.frame_at(280., 160., 0.61);
        ui.frame_at(280., 160., 0.67);
        let [_, y, _, height] = ui.rect_of_key("update-card").unwrap();
        assert!(height > COMPACT && height < COMPACT + ACTION_HEIGHT);
        assert!((y + height - 160.).abs() < 0.01);
        phase.set(UpdatePhase::Downloading(Some(34)));
        ui.frame_at(280., 160., 0.75);
        ui.frame_at(280., 160., 0.8);
        let partial = ui.rect_of_key("measured-fill").unwrap()[2];
        ui.frame_at(280., 160., 1.);
        assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
        assert!(partial > 0. && partial < ui.rect_of_key("measured-fill").unwrap()[2]);
        assert!(!ui.animating());
    }

    #[test]
    fn a_full_percentage_fits_beside_the_title_and_close_button() {
        for mode in [Appearance::Light, Appearance::Dark] {
            let ui = scene(UpdatePhase::Downloading(Some(100)), mode, 200.);
            let [x, _, w, _] = ui.rect_of_key("transfer-title").unwrap();
            let [p, _, pw, _] = ui.rect_of_key("transfer-percent").unwrap();
            let [close, _, _, _] = ui.rect_of_key("update-dismiss").unwrap();
            assert!(
                x + w < p && p + pw <= close,
                "{x} + {w}, {p} + {pw}, {close}"
            );
        }
    }

    #[test]
    fn transfer_is_dismissible_but_cannot_restart_or_cancel() {
        for phase in [
            UpdatePhase::Downloading(None),
            UpdatePhase::Downloading(Some(43)),
            UpdatePhase::Preparing,
        ] {
            let mut ui = scene(phase, Appearance::Dark, 200.);
            hover(&mut ui, 200.);
            ui.frame_at(200., HEIGHT, 0.9);
            assert!(ui.rect_of_key("update-progress").is_some());
            assert!(ui.rect_of_key("update-action").is_none());
            click(&mut ui, "update-dismiss");
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"update_notice","build":"123","action":"dismiss"}"#]
            );
        }
    }

    #[test]
    fn a_pass_over_the_card_never_exposes_restart() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 200.);
        hover(&mut ui, 200.);
        ui.frame_at(200., HEIGHT, 0.19);
        assert!(ui.rect_of_key("update-action").is_none());
        ui.input(Input::PointerMove { x: 0., y: 0. });
        ui.frame_at(200., HEIGHT, 0.21);
        ui.frame_at(200., HEIGHT, 0.8);
        assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
        assert!(test_frame::take_events().is_empty());
    }

    #[test]
    fn dwell_and_reversal_preserve_the_bottom_edge() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 260.);
        hover(&mut ui, 260.);
        for t in [0.18, 0.29, 0.36, 0.57] {
            ui.frame_at(260., HEIGHT, t);
            let [_, y, _, h] = ui.rect_of_key("update-card").unwrap();
            assert!((y + h - (HEIGHT - 44.)).abs() < 0.01);
            if t == 0.36 {
                assert!(h > COMPACT && h < COMPACT + ACTION_HEIGHT);
            }
        }
        assert!(test_frame::take_events().is_empty());
        ui.input(Input::PointerMove { x: 0., y: 0. });
        for t in [0.60, 0.67, 0.88] {
            ui.frame_at(260., HEIGHT, t);
        }
        assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
    }

    #[test]
    fn automatic_downloads_and_the_action_share_one_row_without_moving_the_button() {
        for width in [200., 263., 264., 320.] {
            let mut ui = scene(UpdatePhase::Available, Appearance::Light, width);
            hover(&mut ui, width);
            for t in [0.3, 0.38] {
                ui.frame_at(width, HEIGHT, t);
            }
            let button = ui.rect_of_key("update-action").unwrap();
            ui.frame_at(width, HEIGHT, 0.6);
            let [x, y, w, h] = ui.rect_of_key("update-automatic").unwrap();
            let [bx, by, bw, bh] = ui.rect_of_key("update-action").unwrap();
            assert_eq!(button[0], bx);
            assert_eq!(button[2], bw);
            assert_eq!((y, h), (by, bh));
            assert!(x + w < bx && bx + bw < width);
            let [tx, _, tw, _] = ui.rect_of_key("update-action-label").unwrap();
            assert!(tx >= bx + 22. && tx + tw <= bx + bw - 5.);
            assert!(test_frame::take_events().is_empty());
        }
    }

    #[test]
    fn idle_time_does_not_count_towards_dwell_and_the_setting_is_not_a_restart() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 200.);
        ui.input(Input::PointerMove {
            x: 65.,
            y: HEIGHT - 70.,
        });
        for t in [10.0, 10.18] {
            ui.frame_at(200., HEIGHT, t);
            assert!(ui.rect_of_key("update-action").is_none());
        }
        for t in [10.3, 10.6] {
            ui.frame_at(200., HEIGHT, t);
        }
        assert!(ui.rect_of_key("update-action").is_some());
        click(&mut ui, "update-automatic");
        assert_eq!(
            test_frame::take_events(),
            [r#"{"type":"update_notice","build":"123","action":"disable-downloads"}"#]
        );
    }

    #[test]
    fn a_click_opens_without_hover_and_dismissal_only_hides_the_notice() {
        for (phase, verb) in [
            (UpdatePhase::Installed, "acknowledge"),
            (UpdatePhase::Ready, "dismiss"),
        ] {
            let mut ui = scene(phase, Appearance::Dark, 200.);
            ui.set_reduced_motion(true);
            if phase == UpdatePhase::Ready {
                click(&mut ui, "update-heading");
                assert!(ui.rect_of_key("update-action").is_some());
            }
            click(&mut ui, "update-dismiss");
            assert_eq!(
                test_frame::take_events(),
                [format!(
                    r#"{{"type":"update_notice","build":"123","action":"{verb}"}}"#
                )]
            );
        }
    }

    #[test]
    fn explicit_actions_match_the_offered_build_and_phase() {
        for (phase, action) in [
            (UpdatePhase::Available, "download"),
            (UpdatePhase::Ready, "restart"),
        ] {
            let mut ui = scene(phase, Appearance::Light, 200.);
            ui.set_reduced_motion(true);
            hover(&mut ui, 200.);
            ui.frame_at(200., HEIGHT, 0.18);
            assert!(ui.rect_of_key("update-action").is_none());
            ui.frame_at(200., HEIGHT, 0.4);
            click(&mut ui, "update-action");
            let events = test_frame::take_events();
            assert_eq!(
                events,
                [format!(
                    r#"{{"type":"update_notice","build":"123","action":"{action}"}}"#
                )]
            );
        }
    }

    #[test]
    fn installed_close_survives_dwell_press_frame_and_host_reply() {
        use crate::frame::behaviour_gate::{SecantDriver, sidebar_seed};

        let mut driver = SecantDriver::mount_product(|state| {
            sidebar_seed(state);
            state.sidebar_width = 200.0.into();
            state.update_notice = Some(UpdateNotice {
                phase: UpdatePhase::Installed,
                build: "202612200655".into(),
                version: "1.2.0".into(),
                automatic_downloads: Some(true),
                sidebar_visible: true,
                can_check: true,
            });
        });
        let [x, y, w, h] = driver.rect_of_key("update-dismiss").unwrap();
        let (x, y) = (x + w / 2., y + h / 2.);
        driver.mouse(2, x, y, 0, 0, 0);
        driver.dwell(500);
        test_frame::take_events();
        driver.mouse(0, x, y, 0, 0, 1);
        driver.dwell(100);
        driver.mouse(1, x, y, 0, 0, 1);
        let events = test_frame::take_events();
        let updates: Vec<_> = events
            .iter()
            .filter(|e| e.contains("update_notice"))
            .collect();
        assert_eq!(
            updates,
            [r#"{"type":"update_notice","build":"202612200655","action":"acknowledge"}"#]
        );
        driver.host(|state| {
            let notice = state.update_notice.as_mut().unwrap();
            notice.phase = UpdatePhase::Idle;
            notice.build.clear();
            notice.sidebar_visible = false;
        });
        driver.dwell(500);
        assert!(driver.rect_of_key("update-card").is_none());
    }

    fn keypress(ui: &mut Ui, key: Key) {
        if key == Key::Tab && ui.focused_key().is_none() {
            // Start at the first card stop, walking through the real rows.
            for _ in 0..40 {
                ui.input(Input::KeyDown {
                    key,
                    modifiers: Modifiers::NONE,
                    repeat: false,
                });
                ui.input(Input::KeyUp {
                    key,
                    modifiers: Modifiers::NONE,
                });
                ui.frame(200., HEIGHT, 1. / 60.);
                if ui.focused_key().is_some_and(|k| k.starts_with("update-")) {
                    return;
                }
            }
            panic!("Tab never reached the card");
        }
        ui.input(Input::KeyDown {
            key,
            modifiers: Modifiers::NONE,
            repeat: false,
        });
        ui.input(Input::KeyUp {
            key,
            modifiers: Modifiers::NONE,
        });
        ui.settle(200., HEIGHT, 1. / 60., 20);
    }

    #[test]
    fn tab_return_and_space_follow_the_visible_controls() {
        use UpdatePhase::*;
        for key in [Key::Enter, Key::Char(' ')] {
            for phase in [
                Available,
                Ready,
                Installed,
                Downloading(None),
                Downloading(Some(52)),
                Preparing,
                Restarting,
                WaitingForQuit,
                QuitRequested,
                RestartFailed,
            ] {
                let mut ui = scene(phase, Appearance::Light, 200.);
                ui.set_reduced_motion(true);
                let mut activate = |target, verb| {
                    keypress(&mut ui, Key::Tab);
                    assert_eq!(ui.focused_key(), Some(target), "{phase:?}");
                    keypress(&mut ui, key);
                    let events = test_frame::take_events();
                    match verb {
                        "open" => assert!(events.is_empty()),
                        "notes" => assert_eq!(
                            events,
                            [
                                r#"{"type":"navigate","target":"new_tab","input":"https://tangent.place/release-notes/"}"#
                            ]
                        ),
                        _ => assert_eq!(
                            events,
                            [format!(
                                r#"{{"type":"update_notice","build":"123","action":"{verb}"}}"#
                            )]
                        ),
                    }
                };
                match phase {
                    Available | Ready => {
                        activate("update-heading", "open");
                        activate("update-notes", "notes");
                    }
                    Installed => activate("update-notes", "notes"),
                    WaitingForQuit => activate("update-retry", "retry-quit"),
                    _ => {}
                }
                // Hold the host reply to walk the rest of the same tree.
                activate(
                    "update-dismiss",
                    if phase == Installed {
                        "acknowledge"
                    } else {
                        "dismiss"
                    },
                );
                if matches!(phase, Available | Ready) {
                    activate("update-automatic", "disable-downloads");
                    activate(
                        "update-action",
                        if phase == Available {
                            "download"
                        } else {
                            "restart"
                        },
                    );
                }
            }
        }
    }

    #[test]
    fn busy_sparkle_blocks_download_but_keeps_the_staged_reply_live() {
        for phase in [UpdatePhase::Available, UpdatePhase::Ready] {
            let mut ui = scene_with_setting(phase, Appearance::Light, 200., Some(true), false);
            ui.set_reduced_motion(true);
            keypress(&mut ui, Key::Tab);
            keypress(&mut ui, Key::Enter);
            let ready = phase == UpdatePhase::Ready;
            assert_eq!(ui.focus_key("update-action"), ready);
            click(&mut ui, "update-action");
            assert_eq!(ui.cursor() == Cursor::Pointer, ready);
            let events = test_frame::take_events();
            if ready {
                assert_eq!(
                    events,
                    [r#"{"type":"update_notice","build":"123","action":"restart"}"#]
                );
            } else {
                assert!(events.is_empty());
            }
        }
    }

    #[test]
    fn automatic_checks_gate_the_checkbox_but_never_restart() {
        for setting in [None, Some(false)] {
            let mut ui =
                scene_with_setting(UpdatePhase::Ready, Appearance::Dark, 200., setting, true);
            ui.set_reduced_motion(true);
            keypress(&mut ui, Key::Tab);
            keypress(&mut ui, Key::Enter);
            let [x, y, w, h] = ui.rect_of_key("update-automatic").unwrap();
            ui.input(Input::PointerMove {
                x: x + w / 2.,
                y: y + h / 2.,
            });
            assert_eq!(ui.cursor() == Cursor::Pointer, setting.is_some());
            assert_eq!(ui.focus_key("update-automatic"), setting.is_some());
            click(&mut ui, "update-automatic");
            let events = test_frame::take_events();
            if setting.is_some() {
                assert_eq!(
                    events,
                    [r#"{"type":"update_notice","build":"123","action":"enable-downloads"}"#]
                );
            } else {
                assert!(events.is_empty());
            }
            click(&mut ui, "update-action");
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"update_notice","build":"123","action":"restart"}"#]
            );
        }
    }

    #[test]
    fn two_product_sidebars_hide_the_build_without_changing_either_space() {
        use crate::frame::behaviour_gate::{SecantDriver, sidebar_seed};
        use crate::state::{BROWSER, WindowState};

        fn offer(state: &mut WindowState) {
            sidebar_seed(state);
            state.update_notice = Some(UpdateNotice {
                phase: UpdatePhase::Ready,
                build: "123".into(),
                version: "1.2".into(),
                automatic_downloads: Some(true),
                sidebar_visible: true,
                can_check: true,
            });
        }
        for different in [false, true] {
            let mut first = SecantDriver::mount_product(offer);
            let mut other = SecantDriver::mount_product(offer);
            if different {
                other.host(|state| {
                    BROWSER.with(|browser| {
                        let mut browser = browser.borrow_mut();
                        let home = browser.spaces.last_mut().unwrap();
                        home.profile_id = "Second".into();
                        state.active_space_id = Some(home.id);
                    });
                });
            }
            let left = first.read(|s| s.active_space_id);
            let right = other.read(|s| s.active_space_id);
            assert_eq!(left != right, different);
            for window in [&mut first, &mut other] {
                assert!(window.rect_of_key("update-dismiss").is_some());
                window.host(|s| s.update_notice.as_mut().unwrap().sidebar_visible = false);
                assert!(window.rect_of_key("update-card").is_none());
                assert_eq!(
                    window.read(|s| s.update_notice.as_ref().unwrap().phase),
                    UpdatePhase::Ready
                );
            }
            assert_eq!(first.read(|s| s.active_space_id), left);
            assert_eq!(other.read(|s| s.active_space_id), right);
        }
    }

    #[test]
    fn focused_escape_dismisses_only_after_folding_the_offer() {
        use UpdatePhase::*;
        for phase in [
            Available,
            Ready,
            Installed,
            Downloading(None),
            Downloading(Some(52)),
            Preparing,
            Restarting,
            WaitingForQuit,
            QuitRequested,
            RestartFailed,
        ] {
            let mut ui = scene(phase, Appearance::Light, 200.);
            ui.set_reduced_motion(true);
            keypress(&mut ui, Key::Tab);
            if matches!(phase, Available | Ready) {
                keypress(&mut ui, Key::Enter);
                assert!(ui.rect_of_key("update-action").is_some());
                keypress(&mut ui, Key::Escape);
                assert!(ui.rect_of_key("update-action").is_none());
                assert!(test_frame::take_events().is_empty());
            }
            keypress(&mut ui, Key::Escape);
            let verb = if phase == Installed {
                "acknowledge"
            } else {
                "dismiss"
            };
            assert_eq!(
                test_frame::take_events(),
                [format!(
                    r#"{{"type":"update_notice","build":"123","action":"{verb}"}}"#
                )],
                "{phase:?}"
            );
        }
    }

    #[test]
    fn pressing_before_dwell_keeps_the_disclosure_under_the_pointer() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Light, 200.);
        ui.set_reduced_motion(true);
        hover(&mut ui, 200.);
        let rect = ui.rect_of_key("update-heading").unwrap();
        let [x, y, _, _] = rect;
        let (x, y) = (x + 49., y + 26.);
        ui.input(Input::PointerDown { x, y });
        ui.frame_at(200., HEIGHT, 0.6);
        assert_eq!(ui.rect_of_key("update-heading"), Some(rect));
        assert!(ui.rect_of_key("update-action").is_none());
        ui.input(Input::PointerUp { x, y });
        ui.frame_at(200., HEIGHT, 0.7);
        assert!(ui.rect_of_key("update-action").is_some());
        assert!(test_frame::take_events().is_empty());
    }

    #[test]
    fn dwelling_over_close_never_puts_restart_under_the_pointer() {
        for phase in [UpdatePhase::Available, UpdatePhase::Ready] {
            let mut ui = scene(phase, Appearance::Dark, 200.);
            let rect = ui.rect_of_key("update-dismiss").unwrap();
            let [x, y, w, h] = rect;
            let (x, y) = (x + w / 2., y + h / 2.);
            ui.input(Input::PointerMove { x, y });
            for t in [0.03, 0.4, 0.9] {
                ui.frame_at(200., HEIGHT, t);
            }
            assert_eq!(ui.rect_of_key("update-dismiss"), Some(rect));
            ui.input(Input::PointerDown { x, y });
            ui.frame(200., HEIGHT, 1. / 60.);
            ui.input(Input::PointerUp { x, y });
            ui.frame_at(200., HEIGHT, 1.);
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"update_notice","build":"123","action":"dismiss"}"#]
            );
        }
    }

    #[test]
    fn controls_paint_hover_and_press_at_minimum_width() {
        use UpdatePhase::*;
        let mut missing = Vec::new();
        for mode in [Appearance::Light, Appearance::Dark] {
            for (phase, target) in [
                (Installed, "update-notes"),
                (Installed, "update-dismiss"),
                (Available, "update-heading"),
                (Available, "update-dismiss"),
                (Available, "update-notes"),
                (Available, "update-automatic"),
                (Available, "update-action"),
                (Ready, "update-heading"),
                (Ready, "update-dismiss"),
                (Ready, "update-notes"),
                (Ready, "update-automatic"),
                (Ready, "update-action"),
                (Downloading(None), "update-dismiss"),
                (Downloading(Some(42)), "update-dismiss"),
                (Preparing, "update-dismiss"),
                (Restarting, "update-dismiss"),
                (WaitingForQuit, "update-retry"),
                (WaitingForQuit, "update-dismiss"),
                (QuitRequested, "update-dismiss"),
                (RestartFailed, "update-dismiss"),
            ] {
                let mut ui = scene(phase, mode, 200.);
                ui.set_reduced_motion(true);
                if matches!(phase, Available | Ready)
                    && !matches!(target, "update-heading" | "update-dismiss")
                {
                    keypress(&mut ui, Key::Tab);
                    keypress(&mut ui, Key::Enter);
                }
                ui.input(Input::PointerMove { x: 0., y: 0. });
                ui.settle(200., HEIGHT, 1. / 60., 10);
                let [x, y, w, h] = ui.rect_of_key(target).expect(target);
                let (x, y) = (x + w / 2., y + h / 2.);
                let rest = ui.scene().clone();
                ui.input(Input::PointerMove { x, y });
                ui.settle(200., HEIGHT, 1. / 60., 10);
                assert_eq!(ui.cursor(), Cursor::Pointer, "{phase:?} {target}");
                let native = if target == "update-notes" {
                    Cursor::Pointer
                } else {
                    Cursor::Default
                };
                assert_eq!(ui.native_cursor_at(x, y), native, "{phase:?} {target}");
                let hover = ui.scene().clone();
                ui.input(Input::PointerDown { x, y });
                ui.settle(200., HEIGHT, 1. / 60., 10);
                if rest == hover || &hover == ui.scene() {
                    missing.push((mode, phase, target, rest == hover, &hover == ui.scene()));
                }
            }
        }
        assert!(missing.is_empty(), "missing hover or press: {missing:?}");
    }

    #[test]
    fn product_sidebar_sends_the_build_instead_of_the_display_version() {
        use crate::frame::behaviour_gate::{SecantDriver, sidebar_seed};

        let mut driver = SecantDriver::mount_product(|state| {
            sidebar_seed(state);
            state.sidebar_width = 300.0.into();
            state.update_notice = Some(UpdateNotice {
                phase: UpdatePhase::Ready,
                build: "202612200655".into(),
                version: "1.2.0".into(),
                automatic_downloads: Some(true),
                sidebar_visible: true,
                can_check: true,
            });
        });
        let [x, y, w, h] = driver.rect_of_key("update-heading").unwrap();
        driver.mouse(2, x + w / 2., y + h / 2., 0, 0, 0);
        driver.dwell(500);
        let [x, y, w, h] = driver.rect_of_key("update-action").unwrap();
        test_frame::take_events();
        for kind in [2, 0, 1] {
            driver.mouse(kind, x + w / 2., y + h / 2., 0, 0, 1);
        }
        let events = test_frame::take_events();
        let updates: Vec<_> = events
            .iter()
            .filter(|e| e.contains("update_notice"))
            .collect();
        assert_eq!(
            updates,
            [r#"{"type":"update_notice","build":"202612200655","action":"restart"}"#]
        );
    }

    #[test]
    fn restart_keeps_status_and_retry_is_a_distinct_press() {
        for width in [200., 300.] {
            let mut ready = scene(UpdatePhase::Ready, Appearance::Dark, width);
            hover(&mut ready, width);
            for t in [0.3, 0.4, 0.6] {
                ready.frame_at(width, HEIGHT, t);
            }
            click(&mut ready, "update-action");
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"update_notice","build":"123","action":"restart"}"#]
            );
            for phase in [
                UpdatePhase::Restarting,
                UpdatePhase::WaitingForQuit,
                UpdatePhase::QuitRequested,
                UpdatePhase::RestartFailed,
            ] {
                let mut ui = scene(phase, Appearance::Dark, width);
                assert!(ui.rect_of_key("update-action").is_none());
                assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
                assert_eq!(
                    ui.rect_of_key("update-retry").is_some(),
                    phase == UpdatePhase::WaitingForQuit
                );
                if phase == UpdatePhase::WaitingForQuit {
                    click(&mut ui, "update-retry");
                    assert_eq!(
                        test_frame::take_events(),
                        [r#"{"type":"update_notice","build":"123","action":"retry-quit"}"#]
                    );
                }
            }
        }
    }

    #[test]
    fn only_a_visible_action_keeps_the_motion_clock_running() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 260.);
        assert!(!ui.animating());
        hover(&mut ui, 260.);
        for t in [0.30, 0.60, 1., 8.] {
            ui.frame_at(260., HEIGHT, t);
        }
        // Leave the pointer in the header, away from the action.
        ui.input(Input::PointerMove {
            x: 60.,
            y: HEIGHT - 116.,
        });
        ui.frame_at(260., HEIGHT, 9.);
        ui.frame_at(260., HEIGHT, 15.);
        assert!(ui.animating());
        ui.set_reduced_motion(true);
        ui.settle(260., HEIGHT, 1. / 60., 20);
        assert!(!ui.animating());
        assert!(test_frame::take_events().is_empty());
    }

    #[test]
    fn every_space_preset_fits_both_appearances_at_minimum_width() {
        use crate::frame::secant_overlay::theme_spec;
        use crate::theme::{Appearance as Mode, PRESETS, Theme};
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 200.);
        ui.set_reduced_motion(true);
        click(&mut ui, "update-heading");
        for preset in PRESETS {
            for mode in [Mode::Light, Mode::Dark] {
                let mut space = preset.space_theme();
                space.appearance = mode;
                let spec = theme_spec(&Theme::resolve(&space));
                ui.set_theme(spec);
                ui.settle(200., HEIGHT, 1. / 60., 10);
                assert_eq!(ui.theme().dark, mode == Mode::Dark, "{}", preset.name);
                let [x, _, w, _] = ui.rect_of_key("update-action").unwrap();
                let [ax, _, aw, _] = ui.rect_of_key("update-automatic").unwrap();
                assert!(ax + aw < x);
                let [tx, _, tw, _] = ui.rect_of_key("update-action-label").unwrap();
                assert!(tx >= x + 22. && tx + tw <= x + w - 6., "{}", preset.name);
                assert_eq!(
                    ui.rect_of_key("update-card").unwrap()[3],
                    COMPACT + ACTION_HEIGHT
                );
                assert!(ui.rect_of_key("update-notes").is_some());
            }
        }
    }

    #[test]
    fn release_notes_open_a_new_tab_without_a_restart() {
        for phase in [
            UpdatePhase::Available,
            UpdatePhase::Ready,
            UpdatePhase::Installed,
        ] {
            let mut ui = scene(phase, Appearance::Light, 260.);
            hover(&mut ui, 260.);
            for t in [0.3, 0.6] {
                ui.frame_at(260., HEIGHT, t);
            }
            if phase == UpdatePhase::Installed {
                assert!(ui.rect_of_key("update-action").is_none());
                assert!(ui.rect_of_key("brand-wordmark").is_some());
                assert!(ui.find_label("Tangent updated. Release notes").is_some());
            }
            click(&mut ui, "update-notes");
            assert_eq!(
                test_frame::take_events(),
                [
                    r#"{"type":"navigate","target":"new_tab","input":"https://tangent.place/release-notes/"}"#
                ]
            );
        }
    }

    #[test]
    #[ignore = "Set TANGENT_SECANT_PNG_DIR to render the sidebar update states"]
    fn update_notice_pngs() {
        use crate::frame::secant_about::tests::snapshot;
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for mode in [Appearance::Dark, Appearance::Light] {
            for phase in [
                UpdatePhase::Available,
                UpdatePhase::Ready,
                UpdatePhase::Installed,
                UpdatePhase::Downloading(None),
                UpdatePhase::Downloading(Some(47)),
                UpdatePhase::Preparing,
                UpdatePhase::Restarting,
                UpdatePhase::WaitingForQuit,
                UpdatePhase::QuitRequested,
                UpdatePhase::RestartFailed,
            ] {
                for width in [200., 320.] {
                    let mut ui = scene(phase, mode, width);
                    hover(&mut ui, width);
                    for (name, t) in [
                        ("compact", 0.03),
                        ("lift", 0.14),
                        ("start", 0.30),
                        ("arriving", 0.375),
                        ("open", 0.6),
                    ] {
                        ui.frame_at(width, HEIGHT, t);
                        if name != "start" {
                            snapshot(
                                &mut gpu,
                                &ui,
                                (width, 160.),
                                &format!("notice-{mode:?}-{phase:?}-{width}-{name}"),
                            );
                        }
                    }
                }
            }
        }
    }
}
