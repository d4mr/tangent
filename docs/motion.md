# Motion

Motion explains where something came from or where it went. If it explains
nothing, it does not run.

## Principles

- Exits are faster than entries.
- Nothing waits for a motion before it accepts input. A menu that is leaving
  takes no clicks.
- An interrupted motion continues from what is on screen.
- Chrome motion arrives and stops. It does not bounce. The one exception is the
  small overshoot of an opening [Peek](peek.md).
- With Reduce Motion on, every motion shows its end state at once.
- A window at rest asks for no frames.

## The vocabulary

`tangent-ui/src/frame/anim.rs` holds the shared durations and curves. A new motion
takes both from there.

| Constant | Value | For |
| --- | --- | --- |
| `PRESS_IN_MS` | 60 ms | A press |
| `FADE_MS` | 120 ms | A small change of state |
| `PANEL_ENTER_MS` | 160 ms | A menu or panel arriving |
| `PANEL_EXIT_MS` | 100 ms | A menu or panel leaving |
| `PANEL_RISE` | 6 pt | How far a panel travels from its anchor |
| `LAYOUT_MS` | 190 ms | A change to the page's frame, such as the sidebar closing |
| `LAYOUT_SPRING` | about 200 ms | Rows making room and settling |

The compiler checks that exits are faster than entries and that a press lands in
under 80 ms.

- `eased_out_cubic` is the house curve.
- `Spring` carries its velocity, for gestures and layout whose target changes on
  the way.
- `Presence` replaces a panel's `open` flag. `is_open` is the fact for input and
  native glass. `visibility` is the fact for drawing. `is_mounted` keeps the panel
  drawn while it leaves.
- `AnimClock` is the clock behind each timed motion. The host's frame tick
  advances it.

Secant animates simple properties from one target to the next on its own. Use its
springs for those, and this module where the host or several surfaces need the
value.

## The space switch

The slide between spaces and the flow of colour that goes with it have constants
of their own: `SPACE_SLIDE_MS`, and the release spring in `frame/swipe.rs`. They are
tuned together and are deliberately not part of the vocabulary, so a change here
cannot alter them.

## Layout across the page boundary

A layout motion moves two things that are drawn separately: the interface and the
native page. They must agree in every frame.

- Sample each layout motion once per host frame. Painting, hit testing and
  geometry read that sample.
- Round shared edges once, before either side uses them.
- `BrowserFrame::advance_unseen` ends by calling `WindowState::sync_frame_layout`,
  which reports the layout to the host if it differs from the last one delivered.
  The frame that ends a motion still reports its final layout.

Test a new layout motion in `clock_report_tests`: skip frames, reverse halfway,
jump to the end, then tick at rest. The delivered rectangle must equal the painted
edge, and the tick at rest must send nothing.
