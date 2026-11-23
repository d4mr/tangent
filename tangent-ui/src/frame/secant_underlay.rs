//! The window's underlay: a paint-only surface with the full-window frame fill
//! and the island plate with its elevation, behind the page compositor, no
//! input, no text, no accessibility.
//!
//! Exactness. Every input is one [`UnderlayFacts`] capture plus the shared
//! resolved theme, turned into an [`UnderlayPaint`] by the same theme calls
//! the GPUI render makes. The paints reproduce GPUI's pixels with the Secant
//! capabilities added for the port: GPUI's Oklab gradient
//! (`Interpolation::Gpui`), undithered; GPUI's shadow falloff
//! (`Falloff::Gpui`) shown under the plate as GPUI shows it; GPUI's colour
//! conversion (`Paint::hsla`); and GPUI's midpoint snapping. The parity gate
//! is `underlay_parity_tests.rs`.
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
use super::secant_host::{HostLayer, Schedule, paint, report, slice_fill};
use super::underlay::{UnderlayFacts, UnderlayPaint};

/// The underlay as a Secant tree. Mirrors `UnderlayFrame::render`: a
/// full-size stack; the frame fill as a pinned column of bands, each growing
/// by its weight from a zero basis; the plate pinned at its rect.
pub(crate) fn element(paint_spec: &UnderlayPaint) -> El {
    let mut root = stack().fill_width().fill_height();
    if !paint_spec.frame.is_empty() {
        root = root.child(column().inset(0.0).children(paint_spec.frame.iter().map(|(slice, weight)| {
            el().fill_width().grow_by(*weight).shrink(1.0).basis(0.0).fill(slice_fill(slice))
        })));
    }
    if let Some(plate) = &paint_spec.plate {
        let (x, y, width, height) = plate.rect;
        root = root.child(
            el().left(x)
                .top(y)
                .size(width, height)
                .radius(plate.radius)
                .fill(paint(plate.color))
                .shadows(plate.shadows.iter().map(|shadow| {
                    // GPUI's blur_radius is the deviation; Secant's blur is
                    // twice it. GPUI paints the shadow under the element too.
                    Shadow::drop(shadow.offset.1, shadow.blur * 2.0)
                        .x(shadow.offset.0)
                        .spread(shadow.spread)
                        .paint(paint(shadow.color))
                        .falloff(Falloff::Gpui)
                        .show_under()
                })),
        );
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
    let mut ui = Ui::new(ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark }, root);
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
    pub(crate) unsafe fn attach(view: NonNull<c_void>, width: f64, height: f64, scale: f32) -> Result<Self, String> {
        // Safety: forwarded from the caller.
        let layer = unsafe { HostLayer::attach(view, width, height, scale) }?;
        Ok(Self { ui: new_ui(scale), schedule: Schedule::default(), layer })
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
    pub(crate) fn tick(&mut self, facts: UnderlayFacts, paint_spec: UnderlayPaint, now: f64, visible: bool) -> super::SurfaceReport {
        self.schedule.set_visible(visible);
        self.ui.set_reduced_motion(super::anim::reduce_motion());
        let tick = if self.schedule.wants(&facts, now) {
            self.ui.provide(paint_spec);
            let presented = self.layer.present(&mut self.ui, now);
            self.schedule.done(facts, presented, now, self.ui.wake_in())
        } else {
            Tick::Clean
        };
        report(tick, self.schedule.demand(now))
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
        assert_eq!(ui.wake_in(), None, "nothing in the underlay moves on its own");
        assert_eq!(schedule.done(facts.clone(), true, 1.0, ui.wake_in()), Tick::Presented);
        assert!(!schedule.wants(&facts, 2.0), "still facts draw nothing");
        assert_eq!(schedule.demand(2.0), super::super::secant_host::Demand::Idle);
    }

    /// A frame sequence through the dirty edge: the first frame draws, a
    /// still frame does not, a changed frame does, a skipped present is
    /// retried on the next tick even with unchanged facts (and only commits
    /// once presented), and a resize owes a redraw of unchanged facts.
    #[test]
    fn the_schedule_draws_exactly_the_frames_that_need_it() {
        let mut schedule = Schedule::default();
        let mut log = Vec::new();
        let mut tick = |schedule: &mut Schedule<UnderlayFacts>, facts: UnderlayFacts, presents: bool| {
            let tick = if schedule.wants(&facts, 0.0) { schedule.done(facts, presents, 0.0, None) } else { Tick::Clean };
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
        assert_eq!(log, [Presented, Clean, Skipped, Presented, Clean, Presented, Skipped, Presented, Clean]);
    }
}
