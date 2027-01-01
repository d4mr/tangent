//! The window's underlay: a paint-only surface with the full-window frame fill
//! and the island plate with its elevation, behind the page compositor, no
//! input, no text, no accessibility.
//!
//! Every input is one [`UnderlayFacts`] capture plus the shared resolved
//! Every input is one [`UnderlayFacts`] capture plus the shared resolved theme,
//! turned into an [`UnderlayPaint`]. The frame is one dithered gradient with
//! Secant's grain over the whole window, so neither can seam.
//!
//! Timing. [`super::fire_window_frame`] runs the overlay first (its render
//! Timing. [`super::fire_window_frame`] runs the overlay first (its tick writes
//! the shared theme and runs the clocks), then ticks this surface with facts
//! captured after it, on the same host tick: the underlay shows the same theme
//! and recede the overlay drew. It draws only when the facts changed or a
//! previous present was skipped.

use std::ffi::c_void;
use std::ptr::NonNull;

use secant::Rounding;
use secant::prelude::*;

pub(crate) use super::secant_host::Tick;
use super::secant_host::{HostLayer, Schedule, frame_fill, paint, report};
use super::underlay::{UnderlayFacts, UnderlayPaint};

/// The underlay as a Secant tree: a full-size stack, the frame as one
/// continuous element over all of it, and each card plate pinned at its own
/// rect (leaving divider gaps completely open to the continuous frame).
pub(crate) fn element(paint_spec: &UnderlayPaint) -> El {
    let mut root = stack().fill_width().fill_height();
    if let Some(frame) = &paint_spec.frame {
        root = root.child(el().inset(0.0).fill(frame_fill(frame)).grain(frame.grain));
    }
    for plate in &paint_spec.plates {
        let (x, y, width, height) = plate.rect;
        let shadows = plate.shadows.iter().map(|shadow| {
            // `blur` is the deviation; Secant's blur is twice it. The shadow
            // paints under the element too.
            Shadow::drop(shadow.offset.1, shadow.blur * 2.0)
                .x(shadow.offset.0)
                .spread(shadow.spread)
                .paint(paint(shadow.color))
                .falloff(Falloff::Gpui)
                .show_under()
        });
        if plate.glass {
            root = root.child(
                el().left(x)
                    .top(y)
                    .size(width, height)
                    .radius(plate.radius)
                    .fill(paint(plate.color))
                    .shadows(shadows),
            );
        } else {
            // Keep the drop shadow on the exact island outline, and draw the
            // opaque page backing FLUSH with the island's straight edges (so
            // it aligns to the sub-pixel with the top bar's cap during loads,
            // space switches, and resizes) while increasing its corner radius
            // slightly (+3pt) so the curved corners tuck cleanly behind
            // Chromium's anti-aliased rounded corners with zero bright halo.
            const CORNER_TUCK: f32 = 3.0;
            root = root.child(
                el().left(x)
                    .top(y)
                    .size(width, height)
                    .radius(plate.radius)
                    .fill(Paint::Clear)
                    .shadows(shadows),
            );
            if width > 0.0 && height > 0.0 {
                let tuck_radius = if plate.radius > 0.0 {
                    (plate.radius + CORNER_TUCK)
                        .min(width * 0.5)
                        .min(height * 0.5)
                } else {
                    0.0
                };
                root = root.child(
                    el().left(x)
                        .top(y)
                        .size(width, height)
                        .radius(tuck_radius)
                        .fill(paint(plate.color)),
                );
            }
        }
    }
    root
}

fn root(cx: &mut Cx) -> El {
    element(&cx.read::<UnderlayPaint>())
}

/// A Secant `Ui` holding the underlay tree, laid out on device pixels at
/// `scale` ([`Rounding::DevicePixels`]).
pub(crate) fn new_ui(scale: f32) -> Ui {
    // The theme only resolves roles; every paint here is a raw colour.
    let mut ui = Ui::new(
        ThemeSpec {
            seed: Seed::new(0.26, 0.7, 265.0),
            appearance: Appearance::Dark,
        },
        root,
    );
    ui.set_rounding(Rounding::DevicePixels { scale });
    ui.set_reduced_motion(super::anim::reduce_motion());
    ui
}

/// One window's Secant underlay: its own `CAMetalLayer` on the host's
/// underlay view, a surface on the process's Secant device, and the tree.
pub(crate) struct SecantUnderlay {
    ui: Ui,
    schedule: Schedule<UnderlayFacts>,
    layer: HostLayer,
    /// The layer still holds the window-sized texture it drew into.
    staged: bool,
}

impl SecantUnderlay {
    /// Put a transparent `CAMetalLayer` on `view` (the host's underlay view,
    /// sorted below the page compositor) and a Secant surface on it. The host
    /// keeps only the last sublayer of this view after the attach and sets
    /// `presentsWithTransaction` on it, so this layer must be the one added
    /// last.
    ///
    /// # Safety
    /// `view` must be the live host NSView; it outlives this underlay (the
    /// window's destroy drops it first).
    pub(crate) unsafe fn attach(
        view: NonNull<c_void>,
        width: f64,
        height: f64,
        scale: f32,
    ) -> Result<Self, String> {
        // Safety: forwarded from the caller.
        let layer = unsafe { HostLayer::attach("under", view, width, height, scale) }?;
        Ok(Self {
            ui: new_ui(scale),
            schedule: Schedule::default(),
            layer,
            staged: false,
        })
    }

    /// The host resized the window or moved it to another display.
    pub(crate) fn set_size_and_scale(&mut self, width: f64, height: f64, scale: f32) {
        if self.layer.set_size_and_scale(width, height, scale) {
            self.ui.set_rounding(Rounding::DevicePixels { scale });
            self.schedule.invalidate();
        }
    }

    /// One host tick, after the overlay's frame: draw if the window is on
    /// screen and the facts changed or a present is owed.
    pub(crate) fn tick(
        &mut self,
        facts: UnderlayFacts,
        paint_spec: UnderlayPaint,
        now: f64,
        visible: bool,
    ) -> super::SurfaceReport {
        let visible = visible && !self.layer.is_occluded();
        self.schedule.set_visible(visible);
        if !visible {
            self.layer.trim();
            return super::SurfaceReport::default();
        }
        self.ui.set_reduced_motion(super::anim::reduce_motion());
        let tick = if self.schedule.wants(&facts, now) {
            self.ui.provide(paint_spec);
            let presented = self.layer.present(&mut self.ui, now);
            self.staged = true;
            self.schedule.done(facts, presented, now, self.ui.wake_in())
        } else {
            // At rest the underlay needs no window-sized texture. While it
            // moves, making one anew for every frame costs more than the
            // drawing; a drawn tick always asks for the one that ends here.
            if std::mem::take(&mut self.staged) {
                self.layer.trim();
            }
            Tick::Clean
        };
        report(tick, self.schedule.demand(now))
    }

    pub(crate) fn set_hidden(&mut self) {
        self.schedule.set_visible(false);
        self.layer.trim();
    }

    /// Take the layer off the host view (the window is going away).
    pub(crate) fn detach(self) {
        self.layer.detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::WindowState;
    use crate::theme::Theme;

    fn facts(recede: f32) -> UnderlayFacts {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        state.peek_recede = recede;
        UnderlayFacts::capture(&state, &Theme::default_dark())
    }

    /// The tree has no clock of its own: once drawn, an idle window's
    /// underlay asks the host for nothing, so the frame clock can sleep.
    #[test]
    fn a_drawn_underlay_owes_no_further_frame() {
        let theme = Theme::default_dark();
        let facts = facts(0.0);
        let mut ui = new_ui(2.0);
        ui.provide(UnderlayPaint::new(&facts, &theme));
        let mut schedule = Schedule::default();
        assert!(schedule.wants(&facts, 1.0));
        super::super::secant_host::host_frame(&mut ui, 1280.0, 800.0, 1.0);
        assert_eq!(
            ui.wake_in(),
            None,
            "nothing in the underlay moves on its own"
        );
        assert_eq!(
            schedule.done(facts.clone(), true, 1.0, ui.wake_in()),
            Tick::Presented
        );
        assert!(!schedule.wants(&facts, 2.0), "still facts draw nothing");
        assert_eq!(
            schedule.demand(2.0),
            super::super::secant_host::Demand::Idle
        );
    }

    /// The frame is ONE dithered gradient quad over the whole window, with
    /// the theme's grain on it, whatever the stop count: nothing to seam.
    #[test]
    fn the_frame_is_one_dithered_gradient_with_grain() {
        use secant::scene::Prim;
        for space in [
            crate::theme::SpaceTheme {
                grain: 0.5,
                translucency: 0.46,
                ..crate::theme::SpaceTheme::default_dark()
            },
            crate::theme::SpaceTheme {
                seed_colors: vec![
                    crate::oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
                    crate::oklch::constrain(0.27, 0.90, 235.0).to_hsla(),
                    crate::oklch::constrain(0.28, 0.85, 152.0).to_hsla(),
                ],
                grain: 0.5,
                translucency: 0.46,
                ..crate::theme::SpaceTheme::default_dark()
            },
        ] {
            let theme = Theme::resolve(&space);
            let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
            state.empty_state = true; // no plate: the frame alone
            let facts = UnderlayFacts::capture(&state, &theme);
            let mut ui = new_ui(2.0);
            ui.provide(UnderlayPaint::new(&facts, &theme));
            let scene = super::super::secant_host::host_frame(&mut ui, 1280.0, 800.0, 1.0);
            let quads: Vec<_> = scene
                .prims
                .iter()
                .filter_map(|prim| {
                    if let Prim::Quad(quad) = prim {
                        Some(quad)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(quads.len(), 1, "one element paints the frame");
            assert_eq!(quads[0].rect, [0.0, 0.0, 1280.0, 800.0]);
            assert_eq!(quads[0].grain, theme.grain);
            let gradient = quads[0].gradient.expect("the frame is a gradient");
            assert!(gradient.dither, "the frame must not band");
            assert_eq!(gradient.stops.len as usize, theme.frame_paint().stops.len());
        }
    }

    /// A frame sequence through the dirty edge: the first frame draws, a
    /// still frame does not, a changed frame does, a skipped present is
    /// retried on the next tick even with unchanged facts (and only commits
    /// once presented), and a resize owes a redraw of unchanged facts.
    #[test]
    fn the_schedule_draws_exactly_the_frames_that_need_it() {
        let mut schedule = Schedule::default();
        let mut log = Vec::new();
        let mut tick =
            |schedule: &mut Schedule<UnderlayFacts>, facts: UnderlayFacts, presents: bool| {
                let tick = if schedule.wants(&facts, 0.0) {
                    schedule.done(facts, presents, 0.0, None)
                } else {
                    Tick::Clean
                };
                log.push(tick);
            };
        tick(&mut schedule, facts(0.0), true); // first frame
        tick(&mut schedule, facts(0.0), true); // still
        tick(&mut schedule, facts(0.5), false); // changed, present skipped
        tick(&mut schedule, facts(0.5), true); // owed: retried
        tick(&mut schedule, facts(0.5), true); // still
        schedule.invalidate(); // resized
        tick(&mut schedule, facts(0.5), true); // owed: redrawn
        tick(&mut schedule, facts(1.0), false); // skipped ...
        tick(&mut schedule, facts(0.5), true); // ... back to what was shown: still owed
        tick(&mut schedule, facts(0.5), true);
        use Tick::*;
        assert_eq!(
            log,
            [
                Presented, Clean, Skipped, Presented, Clean, Presented, Skipped, Presented, Clean
            ]
        );
    }

    /// The opaque page plate shares the exact straight left/right/top/bottom
    /// edges of the island (flush with the top bar cap — zero 1.5pt ledge)
    /// while tucking only its corner arcs slightly inward behind Chromium's
    /// anti-aliased rounded corners.
    #[test]
    fn page_plate_is_flush_with_island_edges_and_tucks_corners() {
        use secant::scene::Prim;
        let theme = Theme::default_dark();
        let facts = facts(0.0);
        let paint_spec = UnderlayPaint::new(&facts, &theme);
        assert_eq!(paint_spec.plates.len(), 1);
        let expected = paint_spec.plates[0].rect;
        let island_r = paint_spec.plates[0].radius;
        let mut ui = new_ui(2.0);
        ui.provide(paint_spec);
        let scene = super::super::secant_host::host_frame(&mut ui, 1280.0, 800.0, 1.0);
        let quads: Vec<_> = scene
            .prims
            .iter()
            .filter_map(|prim| {
                if let Prim::Quad(quad) = prim {
                    Some(quad)
                } else {
                    None
                }
            })
            .collect();
        // Frame quad + shadow caster (alpha == 0) + opaque page backing quad.
        let plate_quad = quads
            .iter()
            .find(|q| {
                q.rect == [expected.0, expected.1, expected.2, expected.3] && q.color[3] > 0.5
            })
            .expect("opaque plate must be flush with island edges");
        assert!(
            plate_quad.radii[0] > island_r,
            "corner radius {} must tuck inside island radius {}",
            plate_quad.radii[0],
            island_r
        );
    }
}
