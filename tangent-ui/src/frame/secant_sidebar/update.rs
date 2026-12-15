//! App-wide update facts, with per-window hover and disclosure state.
use std::cell::Cell;
use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph, phosphor};

use super::Host;
use crate::frame::secant_media_chip::ExpandAnim;
use crate::host_event::HostEvent;
use crate::state::{UpdateNotice, UpdatePhase};

pub(super) const COMPACT: f32 = 52.0;
const DWELL: f64 = 0.25;
const NOTES: &str = "https://tangent.place/release-notes/";

#[derive(Default)]
struct Disclosure {
    hovering: Cell<bool>,
    entered: Cell<Option<f64>>,
    pinned: Cell<bool>,
    closed: Cell<bool>,
    motion: Cell<ExpandAnim>,
    highlight: Cell<Option<f64>>,
    sweep_pending: Cell<bool>,
}

impl Disclosure {
    fn close(&self) {
        self.pinned.set(false);
        self.closed.set(self.entered.get().is_some());
    }
}

fn symbol(name: &str, size: f32) -> El {
    icon(&phosphor(name).unwrap_or_else(|| glyph(Glyph::Reload)))
        .size(size, size)
        .decorative()
}

fn tint(light: f32, chroma: f32, hue: f32) -> Paint {
    Paint::Raw(Oklch::new(light, chroma, hue), 1.0)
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
        UpdatePhase::Installed => ("Tangent updated", "What’s new", "acknowledge"),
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
    let glint = if still {
        0.0
    } else {
        age.map_or(0.0, |s| ((s / DWELL).min(1.0) as f32 * std::f32::consts::PI).sin())
    };
    if state.sweep_pending.replace(false) {
        state.highlight.set(Some(now));
    }
    let sweep = state
        .highlight
        .get()
        .map_or(1.0, |t| ((now - t) / 0.25).clamp(0.0, 1.0) as f32);
    cx.animate_while(running || waiting || (!still && sweep < 1.0));

    let dark = cx.theme().dark;
    let violet = if dark {
        tint(0.84, 0.105, 299.)
    } else {
        tint(0.49, 0.19, 292.)
    };
    let sky = if dark {
        Gradient::linear(135.)
            .stop(0., tint(0.28, 0.061, 279.))
            .stop(1., tint(0.35, 0.093, 310.))
    } else {
        Gradient::linear(135.)
            .stop(0., tint(0.99, 0.01, 272.))
            .stop(1., tint(0.93, 0.056, 310.))
    };
    let mark = stack()
        .size(32., 34.)
        .shrink(0.)
        .child(
            symbol(if installed { "moon-stars" } else { "planet" }, 29.)
                .left(0.)
                .top(3.)
                .ink(violet)
                .rotate(-10. * glint)
                .translate(0., -2. * glint),
        )
        .child(
            symbol("star-four", 10.)
                .right(0.)
                .top(0.)
                .ink(if dark {
                    tint(0.94, 0.1, 88.)
                } else {
                    tint(0.64, 0.18, 62.)
                })
                .scale(1. + 0.42 * glint)
                .rotate(25. * glint),
        )
        .pass_through();
    let mut heading = row()
        .grow()
        .min_width(0.)
        .height(COMPACT)
        .align(Align::Center)
        .gap(8.)
        .key("update-heading")
        .role(Role::Button)
        .focusable()
        .label(format!("{title} {}", notice.version))
        .cursor(Cursor::Pointer)
        .child(mark)
        .child(
            column()
                .grow()
                .min_width(0.)
                .gap(1.)
                .child(text(title).font_size(12.5).weight(650.).ink(Ink::Primary).truncate())
                .child(
                    text(if installed {
                        "What’s new ↗".to_owned()
                    } else {
                        format!("Tangent {}", notice.version)
                    })
                    .font_size(11.)
                    .ink(if installed { violet } else { Ink::Quiet.into() })
                    .truncate(),
                ),
        );
    if installed {
        heading = heading
            .role(Role::Link)
            .label("Tangent updated. What’s new")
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
        .padding_xy(9., 0.)
        .align(Align::Center)
        .child(heading)
        .child(close);
    let hover = state.clone();
    let escape = state.clone();
    let leave = state.clone();
    let mut card = column()
        .key("update-card")
        .fill_width()
        .height(COMPACT + 91. * reveal)
        .clip()
        .radius(13.)
        .squircle()
        .fill(sky)
        .hairline(Paint::white(if dark { 0.18 } else { 0.8 }))
        .on_hover(move |act, inside| {
            hover.hovering.set(inside);
            if !inside {
                hover.closed.set(false);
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
        let enabled = open && reveal >= 0.999;
        let mut details = column()
            .fill_width()
            .height(91.)
            .shrink(0.)
            .padding_xy(9., 0.)
            .opacity(reveal)
            .gap(4.);
        let link = row()
            .height(18.)
            .fill_width()
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(3.)
            .role(Role::Link)
            .label("What’s new")
            .key("update-notes")
            .focusable()
            .disabled(!enabled)
            .cursor(Cursor::Pointer)
            .on_press(notes(host))
            .child(text("What’s new").font_size(11.5).weight(550.).ink(violet))
            .child(symbol("arrow-up-right", 12.).ink(violet));
        let checked = notice.automatic_downloads == Some(true);
        let auto = row()
            .key("update-automatic")
            .height(20.)
            .fill_width()
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(5.)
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
            .child(symbol(if checked { "check-square" } else { "square" }, 15.).ink(Ink::Quiet))
            .child(text("Auto-download updates").font_size(11.).ink(Ink::Quiet));
        let flash = if still {
            0.0
        } else {
            (sweep * std::f32::consts::PI).sin()
        };
        let glow = 0.15 + 0.55 * reveal - 0.40 * flash;
        let button = row()
            .key("update-action")
            .fill_width()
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
                Gradient::linear(98.)
                    .stop(0., tint(0.46, 0.21, 274.))
                    .stop(glow, tint(0.55 + 0.025 * flash, 0.245, 313. + 12. * flash))
                    .stop(1., tint(0.45, 0.225, 290.)),
            )
            .hairline(Paint::white(0.25))
            .press_scale(0.97)
            .on_hover(move |act, inside| {
                if inside {
                    state.sweep_pending.set(true);
                    act.request_frame();
                }
            })
            .on_press(action(host, notice, request))
            .child(
                symbol(
                    if request == "restart" {
                        "arrows-clockwise"
                    } else {
                        "download-simple"
                    },
                    14.,
                )
                .ink(Paint::white(1.)),
            )
            .child(text(verb).font_size(12.).weight(610.).ink(Paint::white(1.)));
        details = details.child(link).child(auto).child(button);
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
                assert!(h > COMPACT && h < COMPACT + 91.);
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
    fn release_notes_open_a_new_tab_without_a_restart() {
        for phase in [UpdatePhase::Ready, UpdatePhase::Installed] {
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
                    for (name, t) in [("compact", 0.03), ("glint", 0.14), ("start", 0.30), ("open", 0.6)] {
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
