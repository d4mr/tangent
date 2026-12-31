use super::*;

/// Where the Peek's card is at a given point in its growth.
///
/// `origin` is the clicked link's rect. With none reported the card sits at
/// its settled rect for the whole animation — it appears rather than guessing
/// an origin the user was not looking at.
///
/// Progress is clamped below at 0 and above at [`PEEK_GROWTH_OVERSHOOT_CAP`]:
/// the spring ([`eased_spring_out`]) carries the card a little PAST settled
/// mid-open and back — the host's presentation transform scales the page
/// with it — but the curve ends at exactly 1, so at rest the card and the
/// native web view reported at the settled rect agree exactly.
pub(crate) fn peek_growth_rect(
    origin: Option<crate::state::ViewportRect>,
    settled: crate::state::ViewportRect,
    progress: f32,
) -> crate::state::ViewportRect {
    let Some(origin) = origin else {
        return settled;
    };
    let start = peek_start_rect(origin, settled);
    let t = progress.clamp(0.0, PEEK_GROWTH_OVERSHOOT_CAP);
    let lerp = |from: f32, to: f32| from + (to - from) * t;
    // The centre and the WIDTH travel linearly, and so does the ASPECT, so the
    // height is width × aspect. A flat text link therefore grows width-first
    // and its height catches up; a square image grows evenly. The corner radius
    // travels WITH the card: the card is one uniformly scaled thing, so the
    // native page's layer corners (r in layer space, r·s on screen under the
    // host's scale) and this card agree at every frame.
    let aspect = |rect: crate::state::ViewportRect| rect.3 as f32 / rect.2.max(1) as f32;
    let width = lerp(start.2 as f32, settled.2 as f32);
    let height = width * lerp(aspect(start), aspect(settled));
    let centre_y = lerp(
        start.1 as f32 + start.3 as f32 / 2.0,
        settled.1 as f32 + settled.3 as f32 / 2.0,
    );
    (
        lerp(start.0 as f32, settled.0 as f32).round() as i32,
        (centre_y - height / 2.0).round() as i32,
        width.round() as i32,
        height.round() as i32,
        lerp(start.4 as f32, settled.4 as f32).round() as i32,
    )
}

/// The card's START rect for a growth (and END rect for the close melt),
/// top-left on the clicked link's top-left: the card appears AT the link, never
/// from a zero-width sliver.
///
/// Its WIDTH is the link element's own width, restricted to a MINIMUM of
/// [`PEEK_START_FRACTION`] of the settled card (a narrow text link is scaled up
/// to fit it) and to the settled width at most. Its HEIGHT is the LINK'S, not
/// the settled card's, so it starts about the size of the link and grows from
/// there: the card's scaled bar ([`peek_bar_height`]) plus a page part of
/// [`PEEK_START_PAGE_FACTOR`] times the link snapshot's height at its painted
/// width ([`peek_snapshot_width`]: the card's width, at most 3× the link), with
/// the snapshot at the top and a band of plate under it, never taller than the
/// settled card. The radius scales with the width. A point-only origin (no
/// element reported) has no link aspect to follow and starts as a minimum-width
/// copy of the settled card's aspect.
pub(crate) fn peek_start_rect(
    origin: crate::state::ViewportRect,
    settled: crate::state::ViewportRect,
) -> crate::state::ViewportRect {
    let min_width = (settled.2 as f32 * PEEK_START_FRACTION).round();
    let has_element = origin.2 > 0 && origin.3 > 0;
    let width = if has_element {
        (origin.2 as f32).clamp(min_width, settled.2.max(1) as f32)
    } else {
        min_width
    };
    let scale = if settled.2 > 0 {
        width / settled.2 as f32
    } else {
        1.0
    };
    let height = if has_element {
        let bar = peek_bar_height(width.round() as i32, settled.2) as f32;
        let snapshot_h =
            origin.3 as f32 * peek_snapshot_width(width, origin.2 as f32) / origin.2 as f32;
        bar + (snapshot_h * PEEK_START_PAGE_FACTOR).min((settled.3 as f32 - bar).max(0.0))
    } else {
        settled.3 as f32 * scale
    };
    (
        origin.0,
        origin.1,
        width.round() as i32,
        height.round() as i32,
        (settled.4 as f32 * scale).round() as i32,
    )
}

/// The Peek card's bar height while the card is `card_width` wide: the bare
/// [`crate::state::PEEK_BAR_HEIGHT`] strip scaled by the card's width ratio to
/// settled. The card grows and melts as ONE uniformly scaled thing, bar
/// included: a full-height bar on a third-width card reads as a different
/// object. The page part's aspect is free to differ from settled (the start
/// rect is link-shaped, [`peek_start_rect`]): the host's clip view takes the
/// presented rect with the card's rounded corners and the scale-to-fill's
/// overflow is clipped there. Settled (`card_width == settled_width`) it is
/// exactly `PEEK_BAR_HEIGHT`, so the settled page rect stays
/// [`WindowState::peek_overlay_rect`] by construction.
pub(crate) fn peek_bar_height(card_width: i32, settled_width: i32) -> i32 {
    peek_chrome_box(
        card_width,
        settled_width,
        crate::state::PEEK_BAR_HEIGHT as i32,
    )
}

/// The card's chrome above its page while the card is `card_width` wide:
/// the settled chrome ([`WindowState::peek_chrome_height`] — the bar, and a
/// find row while the Peek has one) scaled like the bar
/// ([`peek_bar_height`]). Settled it is exactly `settled_chrome`, so the
/// settled page rect stays [`WindowState::peek_overlay_rect`].
pub(crate) fn peek_chrome_box(card_width: i32, settled_width: i32, settled_chrome: i32) -> i32 {
    if settled_width <= 0 || card_width == settled_width {
        return settled_chrome;
    }
    (settled_chrome as f32 * card_width.max(0) as f32 / settled_width as f32).round() as i32
}

/// The MINIMUM size of the Peek card, relative to settled, when it first
/// appears at its link and when it has melted back into it: the link element is
/// scaled to fit at least this width.
pub(crate) const PEEK_START_FRACTION: f32 = 1.0 / 3.0;

/// The first frame's PAGE PART height as a multiple of the link snapshot's
/// height at the card's start width: the snapshot at the top with roughly its
/// own height again of plate beneath it.
pub(crate) const PEEK_START_PAGE_FACTOR: f32 = 2.25;

/// How far past settled the spring may carry the growth rect (the
/// [`eased_spring_out`] overshoot is ~0.4%; this is the safety cap on the
/// lerp, not a target).
pub(crate) const PEEK_GROWTH_OVERSHOOT_CAP: f32 = 1.02;

/// The Peek bar's padding at either end: its buttons sit this far inside the
/// card's edge, the same inset as the window's own bar.
pub(super) const PEEK_BAR_SIDE: f32 = 6.0;
/// The card's own action buttons' accessible names.
pub(super) const PEEK_CLOSE_LABEL: &str = "Close Peek";
pub(super) const PEEK_PROMOTE_LABEL: &str = "Open Peek as Tab";
pub(super) const PEEK_SPLIT_LABEL: &str = "Open Peek in Split";

/// The Peek PAGE's currently PRESENTED rect `(x, y, width, height)`: the page
/// part — below the card's scaled bar ([`peek_bar_height`]) — of the growing
/// (or melting) card ([`peek_growth_rect`]), clamped to non-negative size. The
/// host presents the full settled page scaled-to-fill into it, anchored
/// top-left, over a black plate, which is how the page grows out of the link
/// with its content and melts back
/// into it with its content. Because the bar scales with the card, this rect
/// keeps the settled page's aspect, so the fill scale is uniform with no
/// overflow and the page's rounded corners survive the whole motion. Once
/// settled it equals [`WindowState::peek_overlay_rect`] by construction: the
/// settled card is [`WindowState::peek_card_rect`] and the page rect is that
/// card minus the same bar box.
pub(crate) fn peek_presented_rect(
    origin: Option<crate::state::ViewportRect>,
    settled: crate::state::ViewportRect,
    settled_chrome: i32,
    progress: f32,
) -> (i32, i32, i32, i32) {
    let (x, y, width, height, _) = peek_growth_rect(origin, settled, progress);
    let chrome = peek_chrome_box(width, settled.2, settled_chrome);
    (x, y + chrome, width.max(0), (height - chrome).max(0))
}

/// The link snapshot's opacity over the Peek page at raw open-growth time
/// `opening`: 1 at the card's first frame and held there while the card covers
/// the first [`PEEK_SNAPSHOT_HOLD_PROGRESS`] of its GROWTH (the spring's eased
/// value, the same quantity the card's size follows) so the scaling is seen,
/// then fading linearly with the progress and gone at
/// [`PEEK_SNAPSHOT_FADE_PROGRESS`] of the way. The spring covers that by
/// ~130ms: the snapshot only has to sell the initial scaling, not ride the card
/// up to full size as a giant blurred link. Keyed to progress, not time, so it
/// cannot outlive the motion it explains. 0 once settled, while closing, or
/// with no growth at all. ONE function for both consumers — this overlay's own
/// paint while the Peek is Opening and the presentation report the host's Peek
/// page layer applies from the attach on — so the hand-over between the two
/// painters is seamless by construction.
pub(crate) fn peek_snapshot_alpha(opening: Option<f32>) -> f32 {
    match opening {
        Some(t) => {
            let progress = eased_spring_out(t);
            let span = PEEK_SNAPSHOT_FADE_PROGRESS - PEEK_SNAPSHOT_HOLD_PROGRESS;
            (1.0 - (progress - PEEK_SNAPSHOT_HOLD_PROGRESS) / span).clamp(0.0, 1.0)
        }
        None => 0.0,
    }
}

/// The growth progress (0..1 of the distance from the start rect to settled) up
/// to which the link snapshot is fully opaque, so the scaling is SEEN, and the
/// progress at which it has fully faded.
pub(crate) const PEEK_SNAPSHOT_HOLD_PROGRESS: f32 = 0.3;
pub(crate) const PEEK_SNAPSHOT_FADE_PROGRESS: f32 = 0.9;

/// The most the link snapshot is ever magnified over the link's own size on
/// screen. A tiny link scaled to fill the card's minimum width would be a
/// distorted zoom; capped, the snapshot sits top-left at up to this scale and
/// the rest of the card is the plate — the link's own dimmed background
/// ([`peek_plate_color`]) — so the card reads as a natural extension of the
/// page around the link.
pub(crate) const PEEK_SNAPSHOT_MAX_SCALE: f32 = 3.0;

/// The link snapshot's painted width inside a card `card_width` wide, for a
/// link `link_width` wide on screen: the card's width, capped at
/// [`PEEK_SNAPSHOT_MAX_SCALE`] times the link. ONE function for the overlay's
/// paint, the start rect's height, and (by the same arithmetic on the PNG's
/// pixel width over the backing scale) the host layer's snapshot layout.
pub(crate) fn peek_snapshot_width(card_width: f32, link_width: f32) -> f32 {
    if link_width <= 0.0 {
        return card_width.max(0.0);
    }
    card_width
        .max(0.0)
        .min(link_width * PEEK_SNAPSHOT_MAX_SCALE)
}

/// How much the link snapshot is darkened (black at this alpha over it) —
/// the overlay's paint, the host layer's dim sublayer, and the plate's start
/// colour ([`peek_plate_color`]) all use this one number so the band under
/// the snapshot continues the snapshot's own darkened background seamlessly.
pub(crate) const PEEK_SNAPSHOT_DIM: f32 = 0.35;

/// The Peek page area's PLATE colour: what shows under an unpainted page and
/// under the fading link snapshot.
///
/// The plate's resting value is the PAGE COLOUR when the host knows it, else
/// BLACK. During the open growth it STARTS from the clicked link's own
/// background (`snapshot_bg`, sampled from the snapshot), darkened exactly like
/// the snapshot, and blends to the resting value on the same curve the snapshot
/// fades on — so the card's first frame is the link extended (a link on a black
/// page opens black; one on a light page opens as that light grey, darkened),
/// and by the time the snapshot is gone the plate is the fallback. Settled,
/// closing, or with no snapshot it is the resting value outright.
pub(crate) fn peek_plate_color(
    snapshot_bg: Option<crate::ui_types::Hsla>,
    page_color: Option<crate::ui_types::Hsla>,
    opening: Option<f32>,
) -> crate::ui_types::Hsla {
    let rest = page_color.unwrap_or(crate::ui_types::black());
    let (Some(bg), Some(t)) = (snapshot_bg, opening) else {
        return rest;
    };
    let keep = peek_snapshot_alpha(Some(t));
    let start = crate::ui_types::Rgba::from(bg);
    let rest_rgb = crate::ui_types::Rgba::from(rest);
    let dim = 1.0 - PEEK_SNAPSHOT_DIM;
    let mix = |a: f32, b: f32| (a * dim) * keep + b * (1.0 - keep);
    crate::ui_types::Hsla::from(crate::ui_types::Rgba {
        r: mix(start.r, rest_rgb.r),
        g: mix(start.g, rest_rgb.g),
        b: mix(start.b, rest_rgb.b),
        a: 1.0,
    })
}

/// The link snapshot's BACKGROUND colour: the most common colour (quantised
/// to 5 bits per channel, then averaged exactly) along the image's border —
/// a text link's snapshot is its page background with a run of glyphs in the
/// middle, an image link's is the image's own edge. `None` for an empty
/// image. Reads RGBA rows; alpha is ignored (the PNG was encoded without
/// transparency).
pub(crate) fn snapshot_background(
    w: usize,
    h: usize,
    bytes: &[u8],
) -> Option<crate::ui_types::Hsla> {
    if w == 0 || h == 0 || bytes.len() < w * h * 4 {
        return None;
    }
    let mut bins: std::collections::HashMap<u16, (u64, u64, u64, u64)> =
        std::collections::HashMap::new();
    let mut visit = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        let (r, g, b) = (bytes[i] as u64, bytes[i + 1] as u64, bytes[i + 2] as u64);
        let key = (((r >> 3) << 10) | ((g >> 3) << 5) | (b >> 3)) as u16;
        let e = bins.entry(key).or_insert((0, 0, 0, 0));
        e.0 += 1;
        e.1 += r;
        e.2 += g;
        e.3 += b;
    };
    for x in 0..w {
        visit(x, 0);
        if h > 1 {
            visit(x, h - 1);
        }
    }
    for y in 1..h.saturating_sub(1) {
        visit(0, y);
        if w > 1 {
            visit(w - 1, y);
        }
    }
    let (n, r, g, b) = bins.values().copied().max_by_key(|e| e.0)?;
    if n == 0 {
        return None;
    }
    Some(crate::ui_types::Hsla::from(crate::ui_types::Rgba {
        r: r as f32 / n as f32 / 255.0,
        g: g as f32 / n as f32 / 255.0,
        b: b as f32 / n as f32 / 255.0,
        a: 1.0,
    }))
}

/// The Peek scrim's colour at a given recede: [`Theme::scrim_base`] at `0.72 *
/// recede` alpha, a dark tone which lifts page black to ~35/255 and crushes
/// page white to ~100. ONE function for both consumers — the host's native
/// scrim layer (packed
/// by [`scrim_argb`] into the presentation report) and the overlay's strip
/// scrim — so the dimmed original strip and the dimmed original page cannot
/// drift apart.
pub(crate) fn peek_scrim_color(theme: &Theme, recede: f32) -> crate::ui_types::Hsla {
    theme.scrim_base().alpha(0.72 * recede.clamp(0.0, 1.0))
}

/// One rectangle of the overlay's Peek scrim, in window logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScrimRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// The Peek scrim the OVERLAY paints (see the overlay root's render): the
/// whole window AROUND the page island the native scrim covers, so the
/// sidebar, the window's own bar and the frame around them dim with the
/// page. One colour for both painters ([`peek_scrim_color`]) so the window
/// behind the card reads as one surface.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PeekScrim {
    pub rects: Vec<ScrimRect>,
    pub color: crate::ui_types::Hsla,
}

/// The overlay scrim at `peek_recede`, `None` when nothing recedes or the
/// window has no area. `page` is the flush page island in window points (the
/// whole window in fullscreen); the native scrim covers it at the LIVE recede
/// (the host scales it with the island), so its receded rect is cut out of the
/// window and the four bands around it are painted here.
pub(crate) fn peek_scrim(
    theme: &Theme,
    page: (f32, f32, f32, f32),
    viewport_width: f32,
    viewport_height: f32,
    peek_recede: f32,
) -> Option<PeekScrim> {
    if peek_recede <= 0.0 || viewport_width <= 0.0 || viewport_height <= 0.0 {
        return None;
    }
    let color = peek_scrim_color(theme, peek_recede);
    if color.a <= 0.0 {
        return None;
    }
    let (x, y, width, height) = page;
    let inset = crate::state::PEEK_RECEDE_INSET * peek_recede.clamp(0.0, 1.0);
    let page_left = (x + inset).max(0.0);
    let page_top = (y + inset).max(0.0);
    let page_right = (x + width - inset).min(viewport_width);
    let page_bottom = (y + height - inset).min(viewport_height);
    let mut rects = Vec::new();
    let mut band = |left: f32, top: f32, right: f32, bottom: f32| {
        let (left, top) = (left.max(0.0), top.max(0.0));
        let (right, bottom) = (right.min(viewport_width), bottom.min(viewport_height));
        if right > left && bottom > top {
            rects.push(ScrimRect { left, top, width: right - left, height: bottom - top });
        }
    };
    // Above the page island (the window's bar and its gutter), below it (the
    // frame's bottom edge), and the two sides (the sidebar on the left).
    band(0.0, 0.0, viewport_width, page_top);
    band(0.0, page_bottom, viewport_width, viewport_height);
    band(0.0, page_top, page_left, page_bottom);
    band(page_right, page_top, viewport_width, page_bottom);
    Some(PeekScrim { rects, color })
}

/// Pack an Hsla as `0xAARRGGBB` (the `scrim_argb` field of
/// `TangentPeekPresentationCallback`): straight (non-premultiplied) 8-bit
/// channels, rounded, through [`crate::ui_types`]' own HSL→RGB so the host's scrim matches
/// the overlay's strip scrim byte for byte.
pub(crate) fn hsla_to_argb(color: crate::ui_types::Hsla) -> u32 {
    let rgba: crate::ui_types::Rgba = color.into();
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(rgba.a) << 24) | (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
}

/// The host-side scrim colour for a recede: [`peek_scrim_color`] packed by
/// [`hsla_to_argb`].
pub(crate) fn scrim_argb(theme: &Theme, recede: f32) -> u32 {
    hsla_to_argb(peek_scrim_color(theme, recede))
}

#[cfg(test)]
mod peek_growth_tests {
    use super::{
        PEEK_START_FRACTION, PEEK_START_PAGE_FACTOR, peek_bar_height, peek_growth_rect,
        peek_start_rect,
    };

    const ORIGIN: (i32, i32, i32, i32, i32) = (900, 600, 40, 20, 0);
    const SETTLED: (i32, i32, i32, i32, i32) = (272, 53, 548, 630, 10);

    /// The Peek starts AT the clicked link — a third-size copy of its settled
    /// card with its top-left on the link's top-left, never a zero-width sliver
    /// — and ends at its settled rect.
    ///
    /// Both ends matter. Starting anywhere else loses the connection to what
    /// was clicked — the whole point of the gesture — and ending anywhere else
    /// leaves the card misaligned with the native web view underneath, which
    /// is reported at the settled rect and never moves.
    #[test]
    fn growth_runs_from_the_clicked_link_to_the_settled_rect() {
        // The whole card travels, rect AND corner radius: the card is one
        // uniformly scaled thing.
        let at = |t| peek_growth_rect(Some(ORIGIN), SETTLED, t);
        let start = peek_start_rect(ORIGIN, SETTLED);
        assert_eq!(
            (start.0, start.1),
            (ORIGIN.0, ORIGIN.1),
            "starts on the link"
        );
        assert_eq!(
            (start.2, start.4),
            (
                (SETTLED.2 as f32 * PEEK_START_FRACTION).round() as i32,
                (SETTLED.4 as f32 * PEEK_START_FRACTION).round() as i32
            ),
            "a third of the settled width, a third of its radius"
        );
        assert!(
            start.3 < SETTLED.3 / 2,
            "a link starts link-shaped, not as a tall copy of the card: {}",
            start.3
        );
        assert!(start.2 > 0 && start.3 > 0, "never a zero-size sliver");
        assert_eq!(at(0.0), start);
        assert_eq!(at(1.0), SETTLED);

        // Halfway is genuinely between, on every edge and on the radius.
        let mid = peek_growth_rect(Some(ORIGIN), SETTLED, 0.5);
        for (from, at, to) in [
            (start.0, mid.0, SETTLED.0),
            (start.1, mid.1, SETTLED.1),
            (start.2, mid.2, SETTLED.2),
            (start.3, mid.3, SETTLED.3),
            (start.4, mid.4, SETTLED.4),
        ] {
            assert!(
                (at - from).abs() > 0 && (at - to).abs() > 0,
                "edge {from}->{to} did not move through {at}"
            );
            assert!(at > from.min(to) && at < from.max(to));
        }
    }

    /// A Peek with no reported click grows from its settled rect: it simply
    /// appears. Guessing an origin would put the animation somewhere the user
    /// was not looking, which is worse than no animation.
    #[test]
    fn a_peek_with_no_click_origin_never_moves() {
        for progress in [0.0_f32, 0.3, 0.75, 1.0] {
            assert_eq!(peek_growth_rect(None, SETTLED, progress), SETTLED);
        }
    }

    /// Progress is clamped at 0 below and at the overshoot cap above: the
    /// spring may carry the card a little past settled mid-open, but nothing
    /// can fling it further, and the curve's own end is exactly 1.
    #[test]
    fn out_of_range_progress_clamps_to_the_start_rect_and_the_overshoot_cap() {
        assert_eq!(
            peek_growth_rect(Some(ORIGIN), SETTLED, 1.4),
            peek_growth_rect(Some(ORIGIN), SETTLED, super::PEEK_GROWTH_OVERSHOOT_CAP)
        );
        assert_eq!(
            peek_growth_rect(Some(ORIGIN), SETTLED, -0.3),
            peek_start_rect(ORIGIN, SETTLED)
        );
        assert_eq!(peek_growth_rect(Some(ORIGIN), SETTLED, 1.0), SETTLED);
        assert_eq!(super::eased_spring_out(1.0), 1.0);
        assert_eq!(super::eased_spring_out(0.0), 0.0);
        // The spring overshoots a little and comes back: somewhere mid-way
        // the curve is above 1, never by more than the cap.
        let peak = (1..100)
            .map(|i| super::eased_spring_out(i as f32 / 100.0))
            .fold(0.0_f32, f32::max);
        assert!(
            peak > 1.001 && peak < super::PEEK_GROWTH_OVERSHOOT_CAP,
            "peak {peak}"
        );
    }

    /// The first frame is the LINK fitted into the minimum width and
    /// LINK-SHAPED: a narrow text
    /// link scales up to a third of the card's width and is as tall as its
    /// scaled bar plus `PEEK_START_PAGE_FACTOR` snapshot heights; a wide
    /// image link starts at its own width (never wider than settled); nothing
    /// starts taller than the settled card; a point-only origin (no element
    /// aspect) starts as a minimum-width copy of the card's aspect — all with
    /// a proportionally scaled radius, top-left on the link.
    #[test]
    fn the_start_rect_is_the_link_fitted_into_the_minimum_width() {
        let min_w = (SETTLED.2 as f32 * PEEK_START_FRACTION).round() as i32;
        let card_aspect = |w: i32| (SETTLED.3 as f32 * w as f32 / SETTLED.2 as f32).round() as i32;
        let link_shaped = |w: i32, ow: i32, oh: i32| {
            let snap_h = oh as f32 * w as f32 / ow as f32;
            (peek_bar_height(w, SETTLED.2) as f32 + snap_h * PEEK_START_PAGE_FACTOR).round() as i32
        };
        let narrow = peek_start_rect((40, 50, 120, 18, 0), SETTLED);
        assert_eq!(
            (narrow.0, narrow.1, narrow.2, narrow.3),
            (40, 50, min_w, link_shaped(min_w, 120, 18))
        );
        assert!(
            narrow.3 < card_aspect(min_w),
            "a text link is not a tall card"
        );
        let wide_w = min_w + 200;
        let wide = peek_start_rect((40, 50, wide_w, 60, 0), SETTLED);
        assert_eq!((wide.2, wide.3), (wide_w, link_shaped(wide_w, wide_w, 60)));
        let tall = peek_start_rect((40, 50, wide_w, 900, 0), SETTLED);
        assert_eq!(
            (tall.2, tall.3),
            (wide_w, SETTLED.3),
            "never taller than settled"
        );
        let huge = peek_start_rect((0, 0, SETTLED.2 * 3, 900, 0), SETTLED);
        assert_eq!((huge.2, huge.3, huge.4), (SETTLED.2, SETTLED.3, SETTLED.4));
        let point = peek_start_rect((40, 50, 0, 0, 0), SETTLED);
        assert_eq!((point.2, point.3), (min_w, card_aspect(min_w)));
        assert!(
            narrow.4 < SETTLED.4 && narrow.4 > 0,
            "radius scales with the card"
        );
    }

    /// The plate: at rest the page colour, else
    /// black; during the growth it starts as the link's own background
    /// darkened like the snapshot and blends to the resting value on the
    /// snapshot's fade — a link on a black page opens black, a link on a
    /// light page opens as that grey, and with no snapshot there is nothing
    /// to blend from.
    #[test]
    fn the_plate_starts_as_the_links_background_and_blends_to_the_fallback() {
        use super::{PEEK_SNAPSHOT_DIM, peek_plate_color, peek_snapshot_alpha};
        let white = crate::ui_types::white();
        let black = crate::ui_types::black();
        let page = crate::ui_types::hsla(0.6, 0.5, 0.5, 1.0);
        assert_eq!(peek_plate_color(None, None, None), black);
        assert_eq!(peek_plate_color(None, Some(page), None), page);
        assert_eq!(
            peek_plate_color(Some(white), Some(page), None),
            page,
            "settled: page colour"
        );
        assert_eq!(
            peek_plate_color(None, None, Some(0.0)),
            black,
            "no snapshot: nothing to blend"
        );
        let first = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.0)));
        let dimmed = 1.0 - PEEK_SNAPSHOT_DIM;
        assert!((first.r - dimmed).abs() < 0.01 && (first.g - dimmed).abs() < 0.01);
        let on_black = crate::ui_types::Rgba::from(peek_plate_color(Some(black), None, Some(0.0)));
        assert!(on_black.r < 0.01 && on_black.g < 0.01 && on_black.b < 0.01);
        // The fade is keyed to GROWTH PROGRESS: over once the card is 90% of
        // the way to settled, which the spring reaches by ~130ms — the
        // snapshot sells the initial scaling and is gone.
        assert_eq!(peek_snapshot_alpha(Some(0.0)), 1.0);
        assert_eq!(
            peek_snapshot_alpha(Some(0.04)),
            1.0,
            "held while the scaling is seen"
        );
        assert!(super::eased_spring_out(0.45) > super::PEEK_SNAPSHOT_FADE_PROGRESS);
        assert_eq!(peek_snapshot_alpha(Some(0.45)), 0.0, "gone by ~145ms");
        let done = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.45)));
        assert!(done.r < 0.01 && done.g < 0.01, "faded: black");
        let mid = crate::ui_types::Rgba::from(peek_plate_color(Some(white), None, Some(0.2)));
        assert!(
            mid.r < dimmed && mid.r > 0.0,
            "mid-fade is between: {}",
            mid.r
        );
    }
}

#[cfg(test)]
mod peek_presentation_tests {
    use super::{hsla_to_argb, peek_presented_rect, peek_scrim_color, scrim_argb};
    use crate::state::WindowState;
    use crate::theme::Theme;

    const ORIGIN: (i32, i32, i32, i32, i32) = (900, 600, 40, 20, 0);

    /// `0xAARRGGBB`, straight alpha, rounded 8-bit channels — the packing
    /// `TangentPeekPresentationCallback` documents. Pinned on the primaries
    /// and on a translucent grey so a channel-order or premultiply slip
    /// cannot pass.
    #[test]
    fn argb_packs_channels_in_aarrggbb_order() {
        assert_eq!(hsla_to_argb(crate::ui_types::white()), 0xFFFF_FFFF);
        assert_eq!(hsla_to_argb(crate::ui_types::black()), 0xFF00_0000);
        assert_eq!(
            hsla_to_argb(crate::ui_types::black().alpha(0.0)),
            0x0000_0000
        );
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(0.0, 1.0, 0.5, 1.0)),
            0xFFFF_0000
        );
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(1.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_FF00
        );
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(2.0 / 3.0, 1.0, 0.5, 1.0)),
            0xFF00_00FF
        );
        // Mid grey at half alpha: every channel rounds, none truncates
        // (0.5 * 255 = 127.5 -> 128), and the alpha is NOT multiplied in.
        assert_eq!(
            hsla_to_argb(crate::ui_types::hsla(0.0, 0.0, 0.5, 0.5)),
            0x8080_8080
        );
    }

    /// The overlay scrim dims the whole window AROUND the page island the
    /// native scrim covers (the sidebar included, so no sidebar shows undimmed
    /// beside a Peek), leaving the island's receded rect to the native scrim.
    #[test]
    fn the_overlay_scrim_covers_the_window_around_the_page_island() {
        let theme = Theme::default_dark();
        let (w, h) = (900.0_f32, 700.0_f32);
        let sidebar = 200.0_f32;
        let (ix, iy, iw, ih) =
            crate::state::content_hole_rect_with_bar(w, h, sidebar, crate::state::TOP_BAR_HEIGHT);
        let page = (ix as f32, iy as f32, iw as f32, ih as f32);
        let scrim = super::peek_scrim(&theme, page, w, h, 1.0).expect("a scrim");
        assert_eq!(scrim.color, super::peek_scrim_color(&theme, 1.0));
        let inset = crate::state::PEEK_RECEDE_INSET;
        let (left, top, right, bottom) = (
            ix as f32 + inset,
            iy as f32 + inset,
            (ix + iw) as f32 - inset,
            (iy + ih) as f32 - inset,
        );
        let covers = |x: f32, y: f32| {
            scrim
                .rects
                .iter()
                .any(|r| x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height)
        };
        for (x, y) in [
            (1.0, 1.0),
            (50.0, 300.0),
            (w - 1.0, 300.0),
            (450.0, h - 1.0),
            (450.0, 10.0),
        ] {
            assert!(covers(x, y), "({x}, {y}) should be dimmed");
        }
        for (x, y) in [
            (left + 1.0, top + 1.0),
            (right - 1.0, bottom - 1.0),
            ((left + right) / 2.0, (top + bottom) / 2.0),
        ] {
            assert!(!covers(x, y), "({x}, {y}) is the native scrim's");
        }
        for r in &scrim.rects {
            let overlap = r.left < right && r.left + r.width > left && r.top < bottom && r.top + r.height > top;
            assert!(!overlap, "{r:?}");
        }
        assert!(super::peek_scrim(&theme, page, w, h, 0.0).is_none());
    }

    /// The native scrim and the overlay's strip scrim are ONE colour: the
    /// packed report is exactly the painted Hsla, and its alpha follows the
    /// recede (0 at rest, 0.72 fully receded).
    #[test]
    fn the_scrim_report_is_the_painted_scrim_colour() {
        let theme = Theme::default_dark();
        for recede in [0.0_f32, 0.25, 0.5, 1.0] {
            let painted = peek_scrim_color(&theme, recede);
            assert!((painted.a - 0.72 * recede).abs() < 1e-6, "recede {recede}");
            assert_eq!(scrim_argb(&theme, recede), hsla_to_argb(painted));
        }
        assert_eq!(scrim_argb(&theme, 0.0) >> 24, 0, "no scrim at rest");
        assert_eq!(
            scrim_argb(&theme, 1.0) >> 24,
            (0.72_f32 * 255.0).round() as u32
        );
        // Out-of-range recedes clamp like every other consumer of the value.
        assert_eq!(scrim_argb(&theme, 1.6), scrim_argb(&theme, 1.0));
        assert_eq!(scrim_argb(&theme, -0.3), scrim_argb(&theme, 0.0));
    }

    /// Settled, the presented rect IS the Peek page rect the host attached at
    /// (`peek_overlay_rect`): the same card minus the same bar box, so the
    /// presentation (identity) and the placement cannot disagree by
    /// construction — with or without a click origin, and in fullscreen too.
    #[test]
    fn the_settled_presented_rect_is_the_peek_page_rect() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        for (fullscreen, peek_find) in [(false, false), (true, false), (false, true), (true, true)]
        {
            state.fullscreen = fullscreen;
            state.surfaces = if peek_find {
                vec![crate::state::peek_geometry_tests::peek_find_surface()]
            } else {
                Vec::new()
            };
            let settled = state.peek_card_rect();
            let (px_, py, pw, ph, _) = state.peek_overlay_rect();
            assert_eq!(
                peek_presented_rect(Some(ORIGIN), settled, state.peek_chrome_height(), 1.0),
                (px_, py, pw, ph)
            );
            assert_eq!(
                peek_presented_rect(None, settled, state.peek_chrome_height(), 0.3),
                (px_, py, pw, ph)
            );
            assert!(pw > 0 && ph > 0, "fixture must have a real page");
        }
    }

    /// Mid-growth the presented rect is the page part of the GROWING card:
    /// never negative, growing monotonically, and from the very first frame a
    /// real page area (the card starts at a third of its width, link-shaped,
    /// so there is a page to present under the bar at once — never a sliver,
    /// never a transparent beat) — the page appears where the card has reached and
    /// melts back the same way.
    #[test]
    fn mid_growth_presented_rect_is_the_growing_cards_page_part() {
        let state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let settled = state.peek_card_rect();
        let (sx, sy, sw, sh, _) = state.peek_overlay_rect();
        let mut last_area = -1;
        for progress in [0.0_f32, 0.1, 0.4, 0.7, 0.95, 1.0] {
            let (x, y, w, h) =
                peek_presented_rect(Some(ORIGIN), settled, state.peek_chrome_height(), progress);
            assert!(w > 0 && h > 0, "progress {progress}: no page area");
            if progress == 0.0 {
                assert_eq!(
                    w,
                    (sw as f32 / 3.0).round() as i32,
                    "a third of the page width"
                );
                // The page part is LINK-SHAPED at the start (the start rect
                // follows the link's aspect, `peek_start_rect`): the host
                // scale-to-fills the settled page into it by width and clips
                // the overflow at the presented rect.
                assert!(h < sh / 2, "link-shaped start, not a tall page (got {h})");
            }
            let area = w * h;
            assert!(
                area >= last_area,
                "progress {progress}: presented rect shrank"
            );
            last_area = area;
            if progress == 1.0 {
                assert_eq!((x, y, w, h), (sx, sy, sw, sh));
            }
        }
    }
}
