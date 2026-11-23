//! The underlay parity gate (P1, `docs/secant-migration-plan.md`).
//!
//! The product's GPUI underlay ([`UnderlayFrame`], its real render) is drawn
//! with gpui_wgpu's own shader, and the Secant underlay
//! (`secant_underlay.rs`) is drawn by Secant, from the same facts and theme;
//! every pixel of every fixture and of every frame of two motion sequences
//! must match exactly, alpha included. Zero tolerance: this is the frame
//! fill and the island elevation, the protected gradient (`docs/motion.md`).
//!
//! The reference and the comparison are `parity_harness.rs`.
//!
//! Run with `cargo test --features underlay-parity underlay_parity`. Set
//! `TANGENT_PARITY_OUT=<dir>` to also write each pair and its difference as
//! PNGs.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::px;
use image::RgbaImage;

use super::parity_harness::{Gpui, HEIGHT, Report, SecantTarget, WIDTH, compare, tree_ui};
use super::secant_underlay;
use super::underlay::{UnderlayFacts, UnderlayFrame, UnderlayPaint};
use crate::state::WindowState;
use crate::theme::{Appearance, PRESETS, SpaceTheme, Theme};

struct Gate {
    gpui: Gpui<UnderlayFrame>,
    state: Rc<RefCell<WindowState>>,
    theme: Rc<RefCell<Theme>>,
    secant: SecantTarget,
    ui: secant::Ui,
    report: Report,
}

impl Gate {
    fn new() -> Self {
        let state = Rc::new(RefCell::new(state()));
        let theme = Rc::new(RefCell::new(Theme::default_dark()));
        let gpui = {
            let (state, theme) = (state.clone(), theme.clone());
            Gpui::new(move || UnderlayFrame::new(state, theme)).expect("the GPUI reference starts")
        };
        Self {
            gpui,
            state,
            theme,
            secant: SecantTarget::new().expect("a Secant device"),
            ui: secant_underlay::new_ui(2.0),
            report: Report::default(),
        }
    }

    fn set(&mut self, state: WindowState, theme: Theme) {
        *self.state.borrow_mut() = state;
        *self.theme.borrow_mut() = theme;
    }

    fn paint(&self) -> UnderlayPaint {
        let state = self.state.borrow();
        let theme = self.theme.borrow();
        UnderlayPaint::new(&UnderlayFacts::capture(&state, &theme), &theme)
    }

    /// The underlay's own Secant tree for `paint`.
    fn secant(&mut self, paint: UnderlayPaint, scale: f32) -> RgbaImage {
        self.ui.provide(paint);
        self.secant.draw(&mut self.ui, WIDTH, HEIGHT, scale)
    }

    /// Another tree instead of the underlay's own (the gate's self-test).
    fn secant_tree(&mut self, tree: secant::El, scale: f32) -> RgbaImage {
        let tree = RefCell::new(Some(tree));
        let mut ui = tree_ui(move || tree.borrow_mut().take().unwrap_or_else(secant::prelude::el));
        self.secant.draw(&mut ui, WIDTH, HEIGHT, scale)
    }

    /// Draw the current state both ways and record the comparison.
    fn check(&mut self, name: &str, scale: f32) {
        let gpui = self.gpui.draw(scale).expect("GPUI draws");
        let secant = self.secant(self.paint(), scale);
        self.report.record(name, scale, &gpui, &secant);
    }

    fn finish(self, what: &str) {
        self.report.finish(what);
    }
}

fn state() -> WindowState {
    WindowState::new(WIDTH as f64, HEIGHT as f64, std::ptr::null_mut(), None, None)
}

fn preset(name: &str) -> SpaceTheme {
    PRESETS.iter().find(|preset| preset.name == name).expect("a preset").space_theme()
}

/// A three-seed dark gradient and a two-seed light one: the frame fill is a
/// sliced Oklab gradient only for multi-seed themes.
fn gradient_dark() -> SpaceTheme {
    SpaceTheme {
        seed_colors: vec![
            crate::oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
            crate::oklch::constrain(0.28, 0.85, 152.0).to_hsla(),
            crate::oklch::constrain(0.26, 0.85, 15.0).to_hsla(),
        ],
        grain: 0.0,
        appearance: Appearance::Dark,
        translucency: 0.0,
    }
}

fn gradient_light(translucency: f32) -> SpaceTheme {
    SpaceTheme {
        seed_colors: vec![
            crate::oklch::constrain(0.90, 0.40, 75.0).to_hsla(),
            crate::oklch::constrain(0.86, 0.55, 205.0).to_hsla(),
        ],
        grain: 0.0,
        appearance: Appearance::Light,
        translucency,
    }
}

#[test]
fn underlay_parity_fixtures_match_pixel_for_pixel() {
    let mut gate = Gate::new();
    let themes: Vec<(&str, SpaceTheme)> = vec![
        ("midnight", preset("Midnight")),
        ("linen", preset("Linen")),
        ("gradient_dark", gradient_dark()),
        ("gradient_light", gradient_light(0.0)),
        ("gradient_translucent", gradient_light(0.6)),
    ];
    for (theme_name, space_theme) in &themes {
        let theme = Theme::resolve(space_theme);
        let cases: Vec<(&str, Box<dyn Fn(&mut WindowState)>)> = vec![
            ("flush", Box::new(|_| {})),
            ("receded", Box::new(|s: &mut WindowState| s.peek_recede = 0.37)),
            ("wide_sidebar", Box::new(|s: &mut WindowState| s.sidebar_width = px(263.5).into())),
            ("landing", Box::new(|s: &mut WindowState| s.empty_state = true)),
            ("fullscreen", Box::new(|s: &mut WindowState| s.fullscreen = true)),
        ];
        for (case, apply) in &cases {
            for scale in [2.0, 1.0, 1.5] {
                let mut s = state();
                apply(&mut s);
                gate.set(s, theme.clone());
                gate.check(&format!("{theme_name}_{case}_{scale}x"), scale);
            }
        }
    }
    gate.finish("underlay fixtures");
}

/// Frame for frame through the two motions the underlay carries: the Peek
/// recede (the plate follows the live `peek_recede`) and theme travel (the
/// overlay writes `Theme::lerp(from, to, t)` into the shared theme each
/// frame; the underlay paints whatever is there).
#[test]
fn underlay_parity_sequences_match_frame_for_frame() {
    let mut gate = Gate::new();
    let theme = Theme::resolve(&gradient_dark());
    for frame in 0..=24 {
        let mut s = state();
        s.peek_recede = frame as f32 / 24.0;
        gate.set(s, theme.clone());
        gate.check(&format!("recede_{frame:02}"), 2.0);
    }
    let (from, to) = (Theme::resolve(&gradient_dark()), Theme::resolve(&gradient_light(0.3)));
    for frame in 0..=20 {
        let t = super::anim::eased_out_cubic(frame as f32 / 20.0);
        gate.set(state(), Theme::lerp(&from, &to, t));
        gate.check(&format!("travel_{frame:02}"), 2.0);
    }
    gate.finish("underlay sequence frames");
}

/// The gate is trusted only after it fails on purpose: a one-step change to
/// the plate's lightness, the default (perceptual) gradient mix, and the
/// exact shadow falloff are each caught; and the reference keeps real alpha
/// (a translucent frame reads back translucent, not opaque over black).
#[test]
fn underlay_parity_gate_fails_on_purpose() {
    use secant::prelude::*;
    let mut gate = Gate::new();
    let theme = Theme::resolve(&gradient_light(0.6));
    gate.set(state(), theme.clone());
    let gpui = gate.gpui.draw(2.0).expect("GPUI draws");
    let paint = gate.paint();
    assert!(gpui.get_pixel(4, 4).0[3] < 250, "the reference reads the frame's real alpha: {:?}", gpui.get_pixel(4, 4));
    assert_eq!(compare(&gpui, &gate.secant(paint.clone(), 2.0)).pixels, 0, "the baseline matches");

    let mut lighter = paint.clone();
    if let Some(plate) = &mut lighter.plate {
        plate.color.l += 1.0 / 255.0;
    }
    assert!(compare(&gpui, &gate.secant(lighter, 2.0)).pixels > 0, "a one-step plate change is caught");

    // The same tree with one thing changed each: the frame's gradients in
    // Secant's own (perceptual) mix, then the plate's shadow with Secant's
    // exact falloff. Everything else is the underlay's own element.
    let frame_only = UnderlayPaint { plate: None, ..paint.clone() };
    let plate_only = UnderlayPaint { frame: Vec::new(), ..paint.clone() };
    let perceptual = stack().fill_width().fill_height().child(column().inset(0.0).children(paint.frame.iter().map(
        |(slice, weight)| {
            let fill: Fill = match *slice {
                crate::theme::FrameSlice::Solid(c) => Paint::hsla(c.h, c.s, c.l, c.a).into(),
                crate::theme::FrameSlice::Gradient([(c0, p0), (c1, p1)]) => Gradient::linear(180.0)
                    .undithered()
                    .stop(p0, Paint::hsla(c0.h, c0.s, c0.l, c0.a))
                    .stop(p1, Paint::hsla(c1.h, c1.s, c1.l, c1.a))
                    .into(),
            };
            el().fill_width().grow_by(*weight).shrink(1.0).basis(0.0).fill(fill)
        },
    )));
    let perceptual = stack().fill_width().fill_height().child(perceptual).child(secant_underlay::element(&plate_only));
    assert!(
        compare(&gpui, &gate.secant_tree(perceptual, 2.0)).pixels > 0,
        "the perceptual gradient mix is caught"
    );
    let plate = paint.plate.clone().expect("a plate in the flush layout");
    let (x, y, w, h) = plate.rect;
    let exact = stack().fill_width().fill_height().child(secant_underlay::element(&frame_only)).child(
        el().left(x)
            .top(y)
            .size(w, h)
            .radius(plate.radius)
            .fill(Paint::hsla(plate.color.h, plate.color.s, plate.color.l, 1.0))
            .shadow(Shadow::drop(1.0, 6.0).paint(Paint::black(0.25)).show_under()),
    );
    assert!(
        compare(&gpui, &gate.secant_tree(exact, 2.0)).pixels > 0,
        "the exact shadow falloff is caught"
    );
}
