//! App-wide update facts, with per-window hover and disclosure state.
use std::cell::Cell;
use std::rc::Rc;

use secant::prelude::*;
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
    hovering: Cell<bool>,
    entered: Cell<Option<f64>>,
    pinned: Cell<bool>,
    settings: Cell<bool>,
    closed: Cell<bool>,
    motion: Cell<ExpandAnim>,
}

impl Disclosure {
    fn close(&self) {
        self.pinned.set(false);
        self.settings.set(false);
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
    Oklch::new(l, (c * seed.s.sqrt()).min(secant::color::gamut_max_chroma(l, hue)), hue)
}

fn action(host: &Rc<Host>, notice: &UpdateNotice, action: &'static str) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    let build = notice.build.clone();
    move |_| {
        host.emit(HostEvent::UpdateNotice {
            build: build.clone(),
            action: action.into(),
        })
    }
}

fn notes(host: &Rc<Host>) -> impl Fn(&mut Act) + 'static {
    let host = host.clone();
    move |_| {
        host.emit(HostEvent::Navigate {
            target: "new_tab",
            input: NOTES.into(),
        })
    }
}

pub(super) fn element(cx: &mut Cx, notice: &UpdateNotice, host: &Rc<Host>) -> El {
    let installed = notice.phase == UpdatePhase::Installed;
    let (title, verb, request) = match notice.phase {
        UpdatePhase::Available => ("Update available", "Download update", "download"),
        UpdatePhase::Ready => ("Update ready", "Restart and update", "restart"),
        UpdatePhase::Installed => ("Tangent updated", "Release notes", "acknowledge"),
    };
    let state = cx.component(&format!("update-{}-{:?}", notice.build, notice.phase), |cx| {
        cx.state("disclosure", || Rc::new(Disclosure::default())).get(cx)
    });
    let now = cx.now();
    let still = cx.reduced_motion() || cx.instant();
    // The input clock can still be at the last frame before a long idle.
    if state.hovering.get() && state.entered.get().is_none() {
        state.entered.set(Some(now));
    }
    let age = state.entered.get().map(|start| (now - start).max(0.0));
    let open = !installed && !state.closed.get() && (state.pinned.get() || age.is_some_and(|s| s >= DWELL));
    let mut motion = state.motion.get();
    let (reveal, running) = motion.advance(if open { 1.0 } else { 0.0 }, now, still);
    state.motion.set(motion);
    let waiting = age.is_some_and(|s| s < DWELL) && !state.closed.get();
    let lift = if still {
        0.0
    } else {
        age.map_or(0.0, |s| ((s / DWELL).min(1.0) as f32 * std::f32::consts::PI).sin())
    };
    let flowing = !still && reveal > 0. && !state.settings.get();
    cx.animate_while(running || waiting || flowing);

    let dark = cx.theme().dark;
    let seed = cx.theme().spec.seed;
    let tint = |l, c, shift| Paint::Raw(tone(seed, l, c, shift), 1.);
    let accent = if dark {
        tint(0.84, 0.14, 0.)
    } else {
        tint(0.45, 0.20, 0.)
    };
    let sky = if dark {
        Gradient::linear(132.)
            .stop(0., tint(0.32, 0.085, -8.))
            .stop(1., tint(0.25, 0.05, 12.))
    } else {
        Gradient::linear(132.)
            .stop(0., tint(0.99, 0.012, -8.))
            .stop(1., tint(0.935, 0.048, 12.))
    };
    let enabled = open && reveal >= 0.999;
    let release_link = row()
        .align(Align::Center)
        .gap(2.)
        .child(text("Release notes").font_size(11.5).weight(530.).ink(accent))
        .child(symbol(Glyph::Forward, 14.).rotate(-45.).ink(accent));
    let mut caption = row().height(15.);
    if !installed {
        caption = caption.opacity(1. - reveal).child(
            text(format!("Tangent {}", notice.version))
                .font_size(11.5)
                .ink(Ink::Quiet)
                .truncate(),
        );
    }
    let mut heading = row()
        .grow()
        .min_width(0.)
        .height(COMPACT)
        .align(Align::Center)
        .gap(6.)
        .key("update-heading")
        .role(Role::Button)
        .focusable()
        .label(format!("{title} {}", notice.version))
        .cursor(Cursor::Pointer)
        .child(mark(installed, lift, seed, dark))
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(1.)
                .child(text(title).font_size(12.25).weight(650.).ink(Ink::Primary).truncate())
                .child(caption),
        );
    if installed {
        heading = heading
            .role(Role::Link)
            .label("Tangent updated. Release notes")
            .on_press(notes(host));
    } else {
        let toggle = state.clone();
        heading = heading.expanded(open).on_press(move |act| {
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
    let mut header = stack().grow().min_width(0.).height(COMPACT).child(heading.fill_width());
    if installed || reveal > 0. {
        let mut link = release_link.left(40.).top(25.).height(20.);
        if installed {
            link = link.pass_through();
        } else {
            link = link
                .key("update-notes")
                .role(Role::Link)
                .focusable()
                .disabled(!enabled)
                .label("Release notes")
                .opacity(reveal)
                .cursor(Cursor::Pointer)
                .on_press(notes(host));
        }
        header = header.child(link);
    }
    let close = row()
        .key("update-dismiss")
        .size(22., 24.)
        .radius(7.)
        .role(Role::Button)
        .label("Dismiss update notice")
        .focusable()
        .cursor(Cursor::Pointer)
        .align(Align::Center)
        .justify(Justify::Center)
        .hover(|s| s.fill(Tok::Hover))
        .press_scale(0.93)
        .child(icon(&glyph(Glyph::Close)).size(13., 13.).ink(Ink::Quiet).decorative())
        .on_press(action(host, notice, if installed { "acknowledge" } else { "dismiss" }));
    let header = row()
        .fill_width()
        .height(COMPACT)
        .shrink(0.)
        .padding_xy(7., 0.)
        .align(Align::Center)
        .child(header)
        .child(close);
    let hover = state.clone();
    let escape = state.clone();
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
        .hairline(Paint::white(if dark { 0.18 } else { 0.8 }))
        .on_hover(move |act, inside| {
            hover.hovering.set(inside);
            if !inside {
                hover.closed.set(false);
                if !hover.pinned.get() {
                    hover.settings.set(false);
                }
                hover.entered.set(None);
            }
            act.request_frame();
        })
        .on_press_outside(move |act| {
            leave.close();
            act.request_frame();
        })
        .on_key(move |act, key| {
            if key.key != Key::Escape || !open {
                return Handled::No;
            }
            escape.close();
            act.focus_key("update-heading");
            act.request_frame();
            Handled::Yes
        })
        .child(header);
    if reveal > 0.0 {
        let settings = state.settings.get();
        let swap = state.clone();
        let prefs = row()
            .key("update-settings")
            .size(33., 33.)
            .shrink(0.)
            .radius(9.)
            .role(Role::Button)
            .label(if settings { "Back to update" } else { "Update settings" })
            .focusable()
            .disabled(!enabled)
            .cursor(Cursor::Pointer)
            .justify(Justify::Center)
            .align(Align::Center)
            .fill(if dark { Paint::white(0.08) } else { Paint::black(0.05) })
            .hover(|s| s.fill(Tok::Hover))
            .press_scale(0.94)
            .child(symbol(if settings { Glyph::Back } else { Glyph::Cog }, 20.).ink(Ink::Primary))
            .on_press(move |act| {
                swap.settings.set(!settings);
                act.request_frame();
            });
        let mut details = row()
            .fill_width()
            .height(ACTION_HEIGHT)
            .shrink(0.)
            .padding_xy(9., 0.)
            .opacity(reveal)
            .gap(6.);
        let checked = notice.automatic_downloads == Some(true);
        let mut check = row()
            .size(15., 15.)
            .radius(5.)
            .align(Align::Center)
            .justify(Justify::Center)
            .hairline(Ink::Quiet);
        if checked {
            check = check.fill(accent).child(symbol(Glyph::Check, 15.).ink(if dark {
                Paint::black(1.)
            } else {
                Paint::white(1.)
            }));
        }
        let auto = row()
            .key("update-automatic")
            .height(33.)
            .grow()
            .min_width(0.)
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(6.)
            .role(Role::Checkbox)
            .selected(checked)
            .label("Automatically download updates")
            .focusable()
            .cursor(Cursor::Pointer)
            .disabled(!enabled || notice.automatic_downloads.is_none())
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
            .child(text("Auto-download").font_size(12.).ink(Ink::Primary));
        // Work in elapsed seconds, not frames. No motion clock when the
        // action is hidden, settings are open or Reduce Motion is enabled.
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
            .disabled(!enabled)
            .cursor(Cursor::Pointer)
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
            .hairline(Paint::white(0.22))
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
                    "Restart now"
                } else {
                    "Download"
                })
                .key("update-action-label")
                .font_size(12.)
                .weight(610.)
                .ink(Paint::white(1.)),
            );
        details = details.child(if settings { auto } else { button }).child(prefs);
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
        let (_, state) = test_frame::mount(|_| {});
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let notice = UpdateNotice {
            phase,
            build: "123".into(),
            version: "1.2.0".into(),
            automatic_downloads: Some(true),
        };
        let mut ui = Ui::new(PALETTES[0].spec(mode), move |cx| {
            column()
                .size(width, 160.)
                .padding_xy(8., 8.)
                .justify(Justify::End)
                .child(element(cx, &notice, &host))
        });
        ui.frame_at(width, 160., 0.);
        ui.frame_at(width, 160., 0.016);
        test_frame::take_events();
        ui
    }

    fn hover(ui: &mut Ui, width: f32) {
        ui.input(Input::PointerMove { x: 65., y: 130. });
        ui.frame_at(width, 160., 0.03);
    }

    fn click(ui: &mut Ui, key: &str) {
        let [x, y, w, h] = ui.rect_of_key(key).expect(key);
        let (x, y) = (x + w / 2., y + h / 2.);
        ui.input(Input::PointerMove { x, y });
        ui.input(Input::PointerDown { x, y });
        ui.input(Input::PointerUp { x, y });
        let width = ui.rect_of_key("update-card").unwrap()[2] + 16.;
        ui.settle(width, 160., 1. / 60., 20);
    }

    #[test]
    fn a_pass_over_the_card_never_exposes_restart() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 200.);
        hover(&mut ui, 200.);
        ui.frame_at(200., 160., 0.19);
        assert!(ui.rect_of_key("update-action").is_none());
        ui.input(Input::PointerMove { x: 0., y: 0. });
        ui.frame_at(200., 160., 0.21);
        ui.frame_at(200., 160., 0.8);
        assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
        assert!(test_frame::take_events().is_empty());
    }

    #[test]
    fn dwell_and_reversal_preserve_the_bottom_edge() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 260.);
        hover(&mut ui, 260.);
        for t in [0.18, 0.29, 0.36, 0.57] {
            ui.frame_at(260., 160., t);
            let [_, y, _, h] = ui.rect_of_key("update-card").unwrap();
            assert!((y + h - 152.).abs() < 0.01);
            if t == 0.36 {
                assert!(h > COMPACT && h < COMPACT + ACTION_HEIGHT);
            }
        }
        assert!(test_frame::take_events().is_empty());
        ui.input(Input::PointerMove { x: 0., y: 0. });
        for t in [0.60, 0.67, 0.88] {
            ui.frame_at(260., 160., t);
        }
        assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT);
    }

    #[test]
    fn idle_time_does_not_count_towards_dwell_and_the_setting_is_not_a_restart() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 200.);
        ui.input(Input::PointerMove { x: 65., y: 130. });
        for t in [10.0, 10.18] {
            ui.frame_at(200., 160., t);
            assert!(ui.rect_of_key("update-action").is_none());
        }
        for t in [10.3, 10.6] {
            ui.frame_at(200., 160., t);
        }
        click(&mut ui, "update-settings");
        assert!(ui.rect_of_key("update-action").is_none());
        click(&mut ui, "update-automatic");
        assert_eq!(
            test_frame::take_events(),
            [r#"{"type":"update_notice","build":"123","action":"disable-downloads"}"#]
        );
    }

    #[test]
    fn a_click_opens_without_hover_and_dismissal_only_hides_the_notice() {
        for (phase, verb) in [(UpdatePhase::Installed, "acknowledge"), (UpdatePhase::Ready, "dismiss")] {
            let mut ui = scene(phase, Appearance::Dark, 200.);
            ui.set_reduced_motion(true);
            if phase == UpdatePhase::Ready {
                click(&mut ui, "update-heading");
                assert!(ui.rect_of_key("update-action").is_some());
            }
            click(&mut ui, "update-dismiss");
            assert_eq!(
                test_frame::take_events(),
                [format!(r#"{{"type":"update_notice","build":"123","action":"{verb}"}}"#)]
            );
        }
    }

    #[test]
    fn explicit_actions_match_the_offered_build_and_phase() {
        for (phase, action) in [(UpdatePhase::Available, "download"), (UpdatePhase::Ready, "restart")] {
            let mut ui = scene(phase, Appearance::Light, 200.);
            ui.set_reduced_motion(true);
            hover(&mut ui, 200.);
            ui.frame_at(200., 160., 0.18);
            assert!(ui.rect_of_key("update-action").is_none());
            ui.frame_at(200., 160., 0.4);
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
    fn only_a_visible_action_keeps_the_motion_clock_running() {
        let mut ui = scene(UpdatePhase::Ready, Appearance::Dark, 260.);
        assert!(!ui.animating());
        hover(&mut ui, 260.);
        for t in [0.30, 0.60, 1., 8.] {
            ui.frame_at(260., 160., t);
        }
        // Leave the pointer in the header, away from the action.
        ui.input(Input::PointerMove { x: 60., y: 69. });
        ui.frame_at(260., 160., 9.);
        ui.frame_at(260., 160., 15.);
        assert!(ui.animating());
        click(&mut ui, "update-settings");
        assert!(!ui.animating());
        click(&mut ui, "update-settings");
        assert!(ui.animating());
        ui.set_reduced_motion(true);
        ui.settle(260., 160., 1. / 60., 20);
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
                ui.settle(200., 160., 1. / 60., 10);
                assert_eq!(ui.theme().dark, mode == Mode::Dark, "{}", preset.name);
                let [x, _, w, _] = ui.rect_of_key("update-action").unwrap();
                let [tx, _, tw, _] = ui.rect_of_key("update-action-label").unwrap();
                assert!(tx >= x + 22. && tx + tw <= x + w - 6., "{}", preset.name);
                assert_eq!(ui.rect_of_key("update-card").unwrap()[3], COMPACT + ACTION_HEIGHT);
                assert!(ui.rect_of_key("update-notes").is_some());
            }
        }
    }

    #[test]
    fn release_notes_open_a_new_tab_without_a_restart() {
        for phase in [UpdatePhase::Available, UpdatePhase::Ready, UpdatePhase::Installed] {
            let mut ui = scene(phase, Appearance::Light, 260.);
            hover(&mut ui, 260.);
            for t in [0.3, 0.6] {
                ui.frame_at(260., 160., t);
            }
            if phase == UpdatePhase::Installed {
                assert!(ui.rect_of_key("update-action").is_none());
                click(&mut ui, "update-heading");
            } else {
                click(&mut ui, "update-notes");
            }
            assert_eq!(
                test_frame::take_events(),
                [r#"{"type":"navigate","target":"new_tab","input":"https://tangent.place/release-notes/"}"#]
            );
        }
    }

    #[test]
    #[ignore = "Set TANGENT_SECANT_PNG_DIR to render the sidebar update states"]
    fn update_notice_pngs() {
        use crate::frame::secant_about::tests::snapshot;
        let mut gpu = secant::gpu::Headless::new().unwrap();
        for mode in [Appearance::Dark, Appearance::Light] {
            for phase in [UpdatePhase::Available, UpdatePhase::Ready, UpdatePhase::Installed] {
                for width in [200., 320.] {
                    let mut ui = scene(phase, mode, width);
                    hover(&mut ui, width);
                    for (name, t) in [("compact", 0.03), ("lift", 0.14), ("start", 0.30), ("open", 0.6)] {
                        ui.frame_at(width, 160., t);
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
