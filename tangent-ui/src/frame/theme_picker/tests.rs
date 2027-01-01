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
    translate_linked_colour(&mut seeds, 1, s, 85.0, 1.0);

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
    translate_linked_colour(&mut seeds, 0, 1.0, 40.0, 1.0);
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

#[test]
fn suggestions_follow_the_interval_without_rewriting_it() {
    let primary = SeedPos {
        l: 0.34,
        s: 0.93,
        h_deg: 0.0,
    };
    for (hue, expected_step) in [
        (8., 25.),
        (37., 37.),
        (330., -30.),
        (173., 170.),
        (230., -145.),
    ] {
        let secondary = SeedPos {
            l: 0.28,
            s: 0.2,
            h_deg: hue,
        };
        let added = derive_new_seed(&[primary, secondary]).unwrap();
        close(added.h_deg, (2.0_f32 * expected_step).rem_euclid(360.0));
        close(added.l, primary.l);
        close(added.s, primary.s);
    }
}

#[test]
fn independent_stops_keep_their_intervals_when_relinked() {
    let mut working = Working {
        target: ThemePickerTarget::Draft,
        seeds: vec![
            SeedPos {
                l: 0.35,
                s: 0.55,
                h_deg: 20.0
            };
            3
        ],
        active: 0,
        linked: false,
        quiet_l: 0.35,
        own_depth: true,
        g: 0.0,
        translucency: 0.0,
    };
    let band = FieldBand::for_appearance(Appearance::Dark);
    for (i, hue) in [350., 90., 170.].into_iter().enumerate() {
        working.active = i;
        working.colour(Appearance::Dark, 0.15 + 0.35 * i as f32, hue);
        working.depth(band, if i == 1 { band.max_l() } else { band.min_l() });
    }
    let chosen = working.seeds.clone();
    working.linked = true;
    working.colour(Appearance::Dark, 0.90, 190.);
    for (i, (&seed, &old)) in working.seeds.iter().zip(&chosen).enumerate() {
        close(seed.h_deg, [10., 110., 190.][i]);
        close(seed.s, 0.20 + 0.35 * i as f32);
        close(seed.l, old.l);
        for other in &chosen {
            assert!((seed.l - other.l).abs() <= oklch::HARMONY_L_BAND + 1e-5);
        }
    }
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
fn unlink_preserves_raw_neighbours_through_colour_and_depth_edits() {
    let (mut frame, state) = test_frame::mount(|_| {});
    let raw = [0xff0000ff, 0x0f0f21ff, 0x0000ffff]
        .map(|word| crate::theme::hsla_from_rgba_u32(word).unwrap());
    BROWSER.with(|catalog| catalog.borrow_mut().spaces[0].theme.seed_colors = raw.to_vec());
    let picker = &mut frame.theme_picker;
    picker.open_for_space(test_frame::SPACE);
    picker.take_press(ThemePress::ToggleLink);
    picker.take_press(ThemePress::Select(1));
    let mut previous = raw[1];
    for press in [
        ThemePress::Nudge(ThemeControl::Field(Some(1)), 1., 0.),
        ThemePress::Nudge(ThemeControl::Depth, 1., 0.),
        ThemePress::Nudge(ThemeControl::Field(Some(1)), 1., 0.),
    ] {
        picker.take_press(press);
        let changed = picker.target_space_theme().unwrap().seed_colors;
        assert_ne!(changed[1], previous);
        previous = changed[1];
        assert_eq!(changed[0], raw[0]);
        assert_eq!(changed[2], raw[2]);
    }
    picker.take_press(ThemePress::Dismiss);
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
fn a_pick_at_the_rim_is_strong_in_every_hue_and_keeps_contrast_after_storage() {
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
                    quiet_l: start,
                    own_depth: false,
                    g: 0.0,
                    translucency: 0.0,
                };
                working.colour(appearance, 1.0, hue as f32);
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
            "#bfddbc",
            "#bfddbc",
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

/// What the picker holds after `presses`, opened on `theme`.
fn picked(theme: SpaceTheme, presses: &[ThemePress]) -> Working {
    let (mut frame, _state) = test_frame::mount(|_| {});
    BROWSER.with(|catalog| catalog.borrow_mut().spaces[0].theme = theme);
    let picker = &mut frame.theme_picker;
    picker.open_for_space(test_frame::SPACE);
    for press in presses {
        picker.take_press(*press);
    }
    picker.working.clone().unwrap()
}

/// A pick on the disc, whose rect is a 200 point square at the origin.
fn pick(x: f32, y: f32) -> ThemePress {
    ThemePress::Begin {
        control: ThemeControl::Field(None),
        rect: (0., 0., 200., 200.),
        x,
        y,
    }
}

#[test]
fn a_picked_colour_is_as_strong_as_the_disc_shows_it() {
    for appearance in [Appearance::Dark, Appearance::Light] {
        let start = |presses: &[ThemePress]| {
            let mut all = vec![ThemePress::Appearance(appearance)];
            all.extend_from_slice(presses);
            picked(PRESETS[0].space_theme(), &all).active_pos()
        };
        let quiet = start(&[]);
        let rim = start(&[pick(20., 190.)]);
        assert!(
            rim.color().c > oklch::c_max(quiet.l, rim.h_deg) * 1.15,
            "{appearance:?} {rim:?}"
        );
        if !appearance.is_dark() {
            // In the light the disc is the colour itself.
            let shown = disc_tint(1.0, rim.h_deg.to_radians(), disc_lightness(appearance));
            assert_eq!(
                crate::theme::hsla_to_rgb_hex(rim.color().to_hsla()),
                crate::theme::hsla_to_rgb_hex(shown)
            );
        }
        // The middle keeps the theme's quiet depth, and the way there is even.
        let centre = start(&[pick(20., 190.), ThemePress::Move { x: 100., y: 100. }]);
        close(centre.s, 0.0);
        assert!(
            (centre.l - quiet.l).abs() < 0.01,
            "{appearance:?} {centre:?} {quiet:?}"
        );
        // Coming and going gives the same colour.
        assert_eq!(
            start(&[pick(180., 100.), ThemePress::Move { x: 20., y: 190. }]),
            rim
        );
    }
}

/// The catalog can hold any color, from an import or an older version. The
/// picker opens on it, shows it, and edits it.
#[test]
fn every_saved_colour_opens_and_edits() {
    let level = [0x00_u32, 0x55, 0xaa, 0xff];
    let colours: Vec<_> = (0..64)
        .map(|i| (level[i / 16] << 24) | (level[i / 4 % 4] << 16) | (level[i % 4] << 8) | 0xff)
        .map(|word| crate::theme::hsla_from_rgba_u32(word).unwrap())
        .collect();
    for appearance in [Appearance::Light, Appearance::Dark] {
        for (i, &colour) in colours.iter().enumerate() {
            for count in 1..=UI_MAX_SEEDS {
                let seed_colors = (0..count)
                    .map(|n| {
                        if n == 0 {
                            colour
                        } else {
                            colours[(i + n * 23) % 64]
                        }
                    })
                    .collect();
                let theme = SpaceTheme {
                    seed_colors,
                    appearance,
                    ..Default::default()
                };
                let other = if appearance.is_dark() {
                    Appearance::Light
                } else {
                    Appearance::Dark
                };
                for presses in [
                    vec![ThemePress::Nudge(ThemeControl::Depth, 1., 0.)],
                    vec![
                        pick(20., 190.),
                        ThemePress::End,
                        ThemePress::Appearance(other),
                        pick(180., 100.),
                    ],
                    vec![
                        ThemePress::ToggleLink,
                        pick(180., 100.),
                        ThemePress::End,
                        ThemePress::AddSeed,
                    ],
                ] {
                    assert!(!picked(theme.clone(), &presses).seeds.is_empty());
                }
            }
        }
    }
}

/// A light space keeps readable text at full strength on the whole wave.
#[test]
fn every_light_depth_is_readable_at_full_strength() {
    use crate::oklch::Oklch;
    let band = FieldBand::for_appearance(Appearance::Light);
    for depth in 0..=10 {
        for hue in (0..360).step_by(5) {
            let seed = SeedPos {
                l: band.lightness(depth as f32 / 10.0),
                s: full_strength(Appearance::Light),
                h_deg: hue as f32,
            };
            let theme = Theme::resolve(&SpaceTheme {
                seed_colors: vec![seed.color().to_hsla()],
                appearance: Appearance::Light,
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
                    assert!(lc >= floor, "hue {hue} depth {l} scored {lc}");
                }
            }
        }
    }
}

/// A pick is as strong after a turn through the other appearance.
#[test]
fn a_pick_stays_at_its_place_on_the_disc_in_the_other_appearance() {
    let place = |presses: &[ThemePress], appearance| {
        let seed = picked(PRESETS[0].space_theme(), presses).active_pos();
        (seed.s / full_strength(appearance), seed.h_deg)
    };
    let dark = [pick(20., 190.), ThemePress::End];
    let light = [
        dark.as_slice(),
        &[ThemePress::Appearance(Appearance::Light)],
    ]
    .concat();
    let back = [
        light.as_slice(),
        &[ThemePress::Appearance(Appearance::Dark)],
    ]
    .concat();
    let picked_at = place(&dark, Appearance::Dark);
    for (presses, appearance) in [(light, Appearance::Light), (back, Appearance::Dark)] {
        let now = place(&presses, appearance);
        close(now.0, picked_at.0);
        close(now.1, picked_at.1);
    }
}

#[test]
fn a_depth_set_on_the_wave_stays_through_every_pick() {
    let own = [
        pick(20., 190.),
        ThemePress::End,
        ThemePress::Nudge(ThemeControl::Depth, -4., 0.),
    ];
    let set = picked(PRESETS[0].space_theme(), &own).active_pos().l;
    let after = [own.as_slice(), &[pick(180., 100.)]].concat();
    assert_eq!(picked(PRESETS[0].space_theme(), &after).active_pos().l, set);

    // And after the picker is closed and opened again.
    let stored = |l: f32, s: f32| SpaceTheme {
        seed_colors: vec![SeedPos { l, s, h_deg: 200. }.color().to_hsla()],
        ..Default::default()
    };
    let deep = picked(stored(0.30, 0.9), &[]);
    assert!(deep.own_depth);
    let again = picked(stored(0.30, 0.9), &[pick(180., 100.)]).active_pos();
    assert!((again.l - 0.30).abs() < 0.01, "{again:?}");
    // A theme from before, with a colour at the depth every space starts from,
    // never had its depth set: a pick makes it strong.
    let dull = picked(
        stored(starting_l(Appearance::Dark), 0.9),
        &[pick(180., 100.)],
    )
    .active_pos();
    assert!(dull.l > 0.36, "{dull:?}");
}

#[test]
fn a_picked_colour_opens_again_as_picked() {
    let rim = picked(PRESETS[0].space_theme(), &[pick(20., 190.)]);
    let theme = SpaceTheme {
        seed_colors: vec![rim.active_pos().color().to_hsla()],
        ..PRESETS[0].space_theme()
    };
    assert!(!picked(theme, &[]).own_depth);
}
