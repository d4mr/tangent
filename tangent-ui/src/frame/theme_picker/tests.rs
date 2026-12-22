use super::*;
fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}");
}

#[test]
fn linked_translation_preserves_oklch_relationships() {
    let mut seeds = vec![
        SeedPos {
            l: 0.28,
            s: 0.7,
            h_deg: 350.0,
        },
        SeedPos {
            l: 0.38,
            s: 0.6,
            h_deg: 15.0,
        },
        SeedPos {
            l: 0.48,
            s: 0.8,
            h_deg: 55.0,
        },
    ];
    let before = seeds.clone();
    translate_linked_depth(&mut seeds, 1, 0.58);
    let s = seeds[1].s;
    translate_linked_colour(&mut seeds, 1, s, 85.0);

    for ix in 1..seeds.len() {
        close(seeds[ix].l - seeds[0].l, before[ix].l - before[0].l);
        close(
            hue_delta(seeds[ix].h_deg, seeds[0].h_deg),
            hue_delta(before[ix].h_deg, before[0].h_deg),
        );
        close(seeds[ix].s, before[ix].s);
        let color = seeds[ix].color();
        assert!(color.c <= oklch::gamut_max_chroma(color.l, color.h_deg) + 1e-5);
    }
    close(seeds[1].l, 0.58);
    close(seeds[1].h_deg, 85.0);
}

#[test]
fn linked_translation_clamps_as_a_group_at_the_puck_band() {
    let mut seeds = vec![
        SeedPos {
            l: 0.40,
            s: 0.5,
            h_deg: 10.0,
        },
        SeedPos {
            l: 0.88,
            s: 0.8,
            h_deg: 70.0,
        },
    ];
    translate_linked_depth(&mut seeds, 0, 0.90);
    translate_linked_colour(&mut seeds, 0, 1.0, 40.0);
    close(seeds[1].l, oklch::PUCK_L_MAX);
    close(seeds[1].l - seeds[0].l, 0.48);
    close(hue_delta(seeds[1].h_deg, seeds[0].h_deg), 60.0);
    // Chroma clamps as a group too: the rim stops the vivid seed and the
    // pair keeps its 0.3 spread.
    close(seeds[1].s, 1.0);
    close(seeds[0].s, 0.7);
}

/// The + control derives from the PRIMARY at the arrangement's own harmony
/// step, and stops at the product cap. A new color is never picked freely.
#[test]
fn added_seed_extends_the_arrangement_harmony_step() {
    let first = SeedPos {
        l: 0.30,
        s: 0.60,
        h_deg: 350.0,
    };
    let second = derive_new_seed(&[first]).expect("second seed");
    close(
        hue_delta(second.h_deg, first.h_deg),
        oklch::HARMONY_DEFAULT_STEP,
    );
    // The primary's depth and vividness carry forward — the new stop is a
    // sibling of the identity color, not an independent pick.
    close(second.l, first.l);
    close(second.s, first.s);

    let third = derive_new_seed(&[first, second]).expect("third seed");
    close(
        hue_delta(third.h_deg, second.h_deg),
        oklch::HARMONY_DEFAULT_STEP,
    );
    assert!(derive_new_seed(&[first, second, third]).is_none());
}

/// Check the harmony algorithm used for suggested colours.
#[test]
fn harmony_projection_binds_hue_depth_and_vividness() {
    // A deliberately incoherent arrangement: unrelated hues, one stop far
    // brighter than the primary, one far more vivid.
    let mut seeds = vec![
        SeedPos {
            l: 0.30,
            s: 0.55,
            h_deg: 20.0,
        },
        SeedPos {
            l: 0.85,
            s: 1.00,
            h_deg: 200.0,
        },
        SeedPos {
            l: 0.20,
            s: 0.05,
            h_deg: 95.0,
        },
    ];
    oklch::harmonize_seeds(&mut seeds, 0);

    // The primary is untouched: it is the space's identity.
    close(seeds[0].l, 0.30);
    close(seeds[0].s, 0.55);
    close(seeds[0].h_deg, 20.0);

    let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
    assert!(
        (oklch::HARMONY_ANALOGOUS.0..=oklch::HARMONY_ANALOGOUS.1).contains(&step.abs())
            || (oklch::HARMONY_SOFT_COMPLEMENT.0..=oklch::HARMONY_SOFT_COMPLEMENT.1)
                .contains(&step.abs()),
        "adjacent step {step} is not a legal harmony interval"
    );
    // One step, applied uniformly — not a per-seed hue free-for-all.
    close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);

    for seed in &seeds[1..] {
        assert!(
            (seed.l - seeds[0].l).abs() <= oklch::HARMONY_L_BAND + 1e-5,
            "depth {} escaped the band around {}",
            seed.l,
            seeds[0].l
        );
        assert!(
            (seed.s - seeds[0].s).abs() <= oklch::HARMONY_S_BAND + 1e-5,
            "vividness {} escaped the band around {}",
            seed.s,
            seeds[0].s
        );
    }
}

/// Dragging ANY puck sets the arrangement's step, not just the primary's —
/// otherwise the third puck's hue control would do nothing (its hue would
/// be recomputed from a step it had no say in and snap straight back).
#[test]
fn any_dragged_puck_redefines_the_harmony_step() {
    let arrangement = || {
        vec![
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 0.0,
            },
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 36.0,
            },
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 72.0,
            },
        ]
    };

    // The user widens the arrangement by dragging the LAST puck. Its
    // offset is two steps from the primary, so the step it implies is half
    // the distance it travelled.
    let mut seeds = arrangement();
    seeds[2].h_deg = 140.0;
    oklch::harmonize_seeds(&mut seeds, 2);
    let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
    close(step, oklch::HARMONY_ANALOGOUS.1);
    close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);

    // Reaching the soft-complement family means asking for a step no
    // analogous clamp can absorb. Only the SECOND puck can express one
    // directly: it sits a single step out, so its offset IS the step,
    // while later pucks divide their travel by their index and top out
    // near 90°.
    let mut seeds = arrangement();
    seeds[1].h_deg = 160.0;
    oklch::harmonize_seeds(&mut seeds, 1);
    let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
    assert!(
        (oklch::HARMONY_SOFT_COMPLEMENT.0..=oklch::HARMONY_SOFT_COMPLEMENT.1).contains(&step.abs()),
        "step {step} should have snapped to the soft-complement interval"
    );
    close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);
}

/// Hue travel is signed by the shortest arc, so a puck dragged
/// counter-clockwise builds a counter-clockwise arrangement rather than
/// being flipped to the long way round.
#[test]
fn harmony_preserves_the_direction_the_user_dragged() {
    let mut seeds = vec![
        SeedPos {
            l: 0.30,
            s: 0.55,
            h_deg: 0.0,
        },
        SeedPos {
            l: 0.30,
            s: 0.55,
            h_deg: 36.0,
        },
    ];
    seeds[1].h_deg = 330.0;
    oklch::harmonize_seeds(&mut seeds, 1);
    assert!(
        hue_delta(seeds[1].h_deg, seeds[0].h_deg) < 0.0,
        "a counter-clockwise drag must not resolve clockwise"
    );
}

/// A single-seed theme has no relationship to constrain, and presets are
/// single-seed: harmonizing must leave them exactly alone.
#[test]
fn single_seed_arrangements_pass_through_untouched() {
    let mut seeds = vec![SeedPos {
        l: 0.41,
        s: 0.63,
        h_deg: 271.0,
    }];
    oklch::harmonize_seeds(&mut seeds, 0);
    close(seeds[0].l, 0.41);
    close(seeds[0].s, 0.63);
    close(seeds[0].h_deg, 271.0);
}
mod field_dots_tests {
    use super::FieldBand;
    use crate::theme::Appearance;

    /// The wave spans only its appearance's usable depths: no near-black end
    /// in a light space, no glare in a dark one. Every preset seed of an
    /// appearance is reachable on its wave.
    #[test]
    fn each_wave_spans_its_appearance_and_reaches_its_presets() {
        let dark = FieldBand::for_appearance(Appearance::Dark);
        let light = FieldBand::for_appearance(Appearance::Light);
        assert!(
            light.lightness(1.0) >= crate::oklch::LIGHT_BAND.0,
            "the light wave entered the split-polarity dead zone"
        );
        assert!(
            dark.lightness(1.0) <= crate::oklch::DARK_SAFE_MAX,
            "the dark wave entered the split-polarity dead zone"
        );
        for preset in crate::theme::PRESETS {
            let band = FieldBand::for_appearance(preset.appearance);
            let l = preset.seed().l;
            let back = band.lightness(band.radius(l));
            assert!(
                (back - l).abs() < 1e-3,
                "{} is unreachable on its wave",
                preset.name
            );
        }
    }
}

#[test]
fn unlink_preserves_raw_neighbours_through_colour_depth_and_vivid_edits() {
    let (mut frame, state) = test_frame::mount(|_| {});
    let raw = [0xff0000ff, 0x0f0f21ff, 0x0000ffff]
        .map(|word| crate::theme::hsla_from_rgba_u32(word).unwrap());
    BROWSER.with(|catalog| catalog.borrow_mut().spaces[0].theme.seed_colors = raw.to_vec());
    let picker = &mut frame.theme_picker;
    picker.open_for_space(test_frame::SPACE);
    picker.from_chrome(ThemePress::ToggleLink);
    picker.from_chrome(ThemePress::Select(1));
    let mut previous = raw[1];
    for press in [
        ThemePress::Nudge(ThemeControl::Field(Some(1)), 1., 0.),
        ThemePress::Nudge(ThemeControl::Depth, 1., 0.),
        ThemePress::Vivid,
    ] {
        picker.from_chrome(press);
        let changed = picker.target_space_theme().unwrap().seed_colors;
        assert_ne!(changed[1], previous);
        previous = changed[1];
        assert_eq!(changed[0], raw[0]);
        assert_eq!(changed[2], raw[2]);
    }
    picker.from_chrome(ThemePress::Dismiss);
    assert!(state.borrow().space_theme_preview.is_none());
    assert_eq!(
        state
            .borrow()
            .presented_space(test_frame::SPACE)
            .unwrap()
            .theme
            .seed_colors,
        raw
    );
}

#[test]
fn every_hue_gains_chroma_at_full_strength_and_keeps_contrast_after_storage() {
    use crate::oklch::Oklch;
    for appearance in [Appearance::Light, Appearance::Dark] {
        let band = FieldBand::for_appearance(appearance);
        let start = oklch::seed_for_appearance(PRESETS[0].seed(), PRESETS[0].s, appearance).l;
        for hue in 0..360 {
            for count in 1..=UI_MAX_SEEDS {
                let mut working = Working {
                    target: ThemePickerTarget::Draft,
                    seeds: (0..count)
                        .map(|i| SeedPos {
                            l: start,
                            s: 1.0,
                            h_deg: ((hue + i * 137) % 360) as f32,
                        })
                        .collect(),
                    active: 0,
                    linked: true,
                    g: 0.0,
                    translucency: 0.0,
                };
                working.vivid(appearance);
                let mut seeds = Vec::new();
                for seed in working.seeds {
                    assert!((band.min_l()..=band.max_l()).contains(&seed.l));
                    let before = oklch::c_max(start, seed.h_deg);
                    let color = seed.color();
                    assert!(color.c > before * 1.15, "{appearance:?} {color:?} {before}");
                    let rgb = u32::from_str_radix(&color.to_hex()[1..], 16).unwrap();
                    seeds.push(crate::theme::hsla_from_rgba_u32((rgb << 8) | 255).unwrap());
                }
                let theme = Theme::resolve(&SpaceTheme {
                    seed_colors: seeds,
                    appearance,
                    ..Default::default()
                });
                for &stop in &theme.frame_stops {
                    let l = Oklch::from_hsla(stop).l;
                    for (ink, floor) in [
                        (theme.text_primary, oklch::LC_NORMAL_TEXT),
                        (theme.text_secondary, oklch::LC_UI_MIN),
                        (theme.text_muted, oklch::LC_UI_MIN),
                    ] {
                        let lc = oklch::worst_case_lc(l, 1.0, Oklch::from_hsla(ink).l);
                        assert!(lc >= floor, "{appearance:?} hue {hue} stop {l} scored {lc}");
                    }
                }
            }
        }
    }
}

// Golden frame stops for old arbitrary RGB values. Raw red and blue are
// outside today's chroma budget, even though both are legal catalog input.
#[test]
fn legacy_stops_keep_their_exact_paint() {
    let input = |words: &[u32], appearance| SpaceTheme {
        seed_colors: words
            .iter()
            .map(|&word| crate::theme::hsla_from_rgba_u32(word).unwrap())
            .collect(),
        appearance,
        ..Default::default()
    };
    for (theme, first, last) in [
        (
            input(&[0xff0000ff, 0x0000ffff], Appearance::Dark),
            "#a27b75",
            "#3c5488",
        ),
        (
            input(&[0x00ff00ff], Appearance::Light),
            "#c8d8c6",
            "#c8d8c6",
        ),
        (
            input(&[0x211d2aff, 0x0f0f21ff], Appearance::Dark),
            "#211d2a",
            "#0f0f21",
        ),
    ] {
        let resolved = Theme::resolve(&theme);
        let stops = resolved.frame_stops;
        assert_eq!(crate::theme::hsla_to_rgb_hex(stops[0]), first);
        assert_eq!(crate::theme::hsla_to_rgb_hex(*stops.last().unwrap()), last);
    }
}
