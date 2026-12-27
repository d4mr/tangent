use super::*;

/// Whether the host routes this window's keys to the chrome: one per-window
/// fact. Were surfaces to grab and release the host's keyboard one by one,
/// Landing losing focus would release keys while the palette it handed off to
/// is still open.
#[derive(Debug, Default)]
pub(super) struct KeyboardClaim {
    claimed: bool,
    keyboard_only: bool,
}

impl KeyboardClaim {
    /// The event that tells the host about a changed claim, if it changed.
    pub(super) fn update(&mut self, claimed: bool, keyboard_only: bool) -> Option<HostEvent> {
        (claimed != self.claimed || keyboard_only != self.keyboard_only).then(|| {
            self.claimed = claimed;
            self.keyboard_only = keyboard_only;
            HostEvent::KeyboardClaimChanged { claimed, keyboard_only }
        })
    }
}

#[cfg(test)]
mod keyboard_claim_tests {
    use super::*;

    #[test]
    fn folder_search_claims_only_typing_and_releases_it_on_dismissal() {
        let (mut frame, _) = test_frame::mount(|_| {});
        frame.advance_unseen();
        test_frame::take_events();
        for focused in [true, false] {
            frame.run_root_request(secant_sidebar::RootRequest::FolderSearchFocused(focused));
            frame.advance_unseen();
            let events = test_frame::take_events();
            assert!(events.iter().any(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                event["type"] == "keyboard_claim_changed" && event["claimed"] == focused
                    && event["keyboard_only"].as_bool().unwrap_or(false) == focused
            }), "{events:?}");
        }
    }

    #[test]
    fn docked_library_keeps_the_resize_edge_while_search_owns_typing() {
        use crate::state::LibrarySection;
        let (mut frame, _) = test_frame::mount(|_| {});
        frame.advance_unseen();
        test_frame::take_events();
        for (section, allowed) in [
            (LibrarySection::Downloads, true),
            (LibrarySection::Spaces, false),
            (LibrarySection::Media, true),
        ] {
            frame.open_library(section);
            frame.advance_unseen();
            let events = test_frame::take_events();
            assert!(events.iter().any(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                event["type"] == "keyboard_claim_changed" &&
                    event["claimed"] == true && event["keyboard_only"].as_bool().unwrap_or(false) == allowed
            }), "{section:?}: {events:?}");
        }
    }

    /// Landing (focused) then Cmd+L. The palette opens and Landing blurs, which
    /// must not release the host's keyboard: typing would go to the page under
    /// the open palette.
    #[test]
    fn one_surface_closing_does_not_release_keys_another_holds() {
        let mut claim = KeyboardClaim::default();
        let landing_focused = claim.update(true, false);
        let palette_opened = claim.update(true, false);
        let landing_blurred = claim.update(true, false);
        let palette_closed = claim.update(false, false);
        assert!(matches!(
            landing_focused,
            Some(HostEvent::KeyboardClaimChanged { claimed: true, .. })
        ));
        assert!(palette_opened.is_none());
        assert!(landing_blurred.is_none());
        assert!(matches!(
            palette_closed,
            Some(HostEvent::KeyboardClaimChanged { claimed: false, .. })
        ));
    }

    /// On the mounted chrome: Landing's field has the keys, then Cmd+L
    /// opens the palette, which takes focus and blurs Landing. The host must
    /// keep routing keys to the chrome the whole time and release them only
    /// when the palette closes.
    #[test]
    fn landing_then_cmd_l_never_releases_the_keys() {
        let (mut frame, _state) = test_frame::mount(|state| state.empty_state = true);
        frame.advance_unseen();
        let claims_sent = || -> Vec<bool> {
            test_frame::take_events()
                .iter()
                .filter_map(|json| {
                    let event: serde_json::Value = serde_json::from_str(json).ok()?;
                    (event["type"] == "keyboard_claim_changed")
                        .then(|| event["claimed"].as_bool())?
                })
                .collect()
        };
        claims_sent();

        // Cmd+T on Landing focuses its inline field (the Secant field reports it).
        frame.open_palette(PaletteMode::NewTab);
        frame.landing_focused_in_chrome(true);
        frame.advance_unseen();
        assert_eq!(claims_sent(), [true]);

        // Cmd+L: the palette opens and the field blurs, in one dispatch.
        frame.open_palette(PaletteMode::Navigate);
        frame.landing_focused_in_chrome(false);
        frame.advance_unseen();
        assert!(frame.palette.is_open());
        assert_eq!(claims_sent(), Vec::<bool>::new());

        frame.close_palette();
        frame.advance_unseen();
        assert_eq!(claims_sent(), [false]);
    }
}

/// The surfaces that can own this window's keys, read once from the root's
/// children. Key routing ([`Self::owner`]) and the keyboard claim
/// ([`Self::claims_keyboard`]) are both projections of it, so a surface that
/// routes every key always claims the keyboard too.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct KeySurfaces {
    space_draft: bool,
    profile_creation: bool,
    rename: bool,
    icon_picker: bool,
    theme_picker: bool,
    /// An auth or find card's field, or the cards' keyboard cursor, holds the
    /// keyboard.
    surface_cards: bool,
    history: bool,
    downloads: bool,
    palette: bool,
    tab_switcher: bool,
    peek: bool,
    landing_focused: bool,
}

/// Which surface a key goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyOwner {
    DiscardSpaceDraft,
    CloseProfileCreation,
    Rename,
    IconPicker,
    ThemePicker,
    SurfaceCards,
    History,
    Downloads,
    Palette,
    ClosePeek { promote: bool },
    BlurLanding,
    Unrouted,
}

impl KeySurfaces {
    pub(super) fn read(frame: &BrowserFrame) -> Self {
        let (rename, icon_picker, peek) = {
            let state = frame.state.borrow();
            (
                state.rename().is_some(),
                state.icon_picker_target().is_some(),
                state.peek.is_some(),
            )
        };
        KeySurfaces {
            space_draft: frame.space_draft.borrow().is_open(),
            profile_creation: frame.profile_creation.borrow().is_open(),
            rename,
            icon_picker,
            theme_picker: frame.theme_picker.is_open(),
            surface_cards: frame.surface_keyboard_claimed(),
            history: frame.history_panel.is_open(),
            downloads: frame.sidebar.downloads_panel_open(),
            palette: frame.palette.is_open(),
            tab_switcher: frame.tab_switcher.is_open(),
            peek,
            landing_focused: frame.landing_input.is_focused(),
        }
    }

    /// The precedence is the stacking order. Escape discards a space draft or
    /// the profile sheet first, as one lifecycle. Rename, the icon picker, the
    /// surface cards, history, the downloads library and the palette each own
    /// every key while open, in that order. A Peek's Escape / Cmd-W / Cmd-O sit
    /// below all of them: an attached Peek must not swallow the Escape that
    /// cancels a rename or closes the palette.
    pub(super) fn owner(&self, key: &str, platform: bool) -> KeyOwner {
        let escape = key == "escape";
        if self.theme_picker {
            KeyOwner::ThemePicker
        } else if escape && self.space_draft {
            KeyOwner::DiscardSpaceDraft
        } else if escape && self.profile_creation {
            KeyOwner::CloseProfileCreation
        } else if self.rename {
            KeyOwner::Rename
        } else if self.icon_picker {
            KeyOwner::IconPicker
        } else if self.surface_cards {
            KeyOwner::SurfaceCards
        } else if self.history {
            KeyOwner::History
        } else if self.downloads {
            KeyOwner::Downloads
        } else if self.palette {
            KeyOwner::Palette
        } else if self.peek && (escape || (platform && (key == "w" || key == "o"))) {
            KeyOwner::ClosePeek {
                promote: platform && key == "o",
            }
        } else if escape && self.landing_focused {
            KeyOwner::BlurLanding
        } else {
            KeyOwner::Unrouted
        }
    }

    pub(super) fn downloads_only(self) -> bool {
        self.downloads && !(Self { downloads: false, ..self }).claims_keyboard()
    }

    /// Whether the host must route this window's keys to the chrome: every surface
    /// that takes typing.
    pub(super) fn claims_keyboard(&self) -> bool {
        self.palette
            || self.tab_switcher
            || self.landing_focused
            || self.history
            || self.downloads
            || self.space_draft
            || self.profile_creation
            || self.rename
            || self.theme_picker
            || self.icon_picker
            || self.surface_cards
    }
}

#[cfg(test)]
mod key_routing_tests {
    use super::*;

    fn route(surfaces: KeySurfaces, key: &str) -> KeyOwner {
        surfaces.owner(key, false)
    }

    /// History, the downloads library and the palette stack in that
    /// order, and each takes every key, not only Escape.
    #[test]
    fn history_then_library_then_palette_own_the_keys() {
        let all = KeySurfaces {
            history: true,
            downloads: true,
            palette: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(all, "a"), KeyOwner::History);
        assert_eq!(route(all, "escape"), KeyOwner::History);
        let library_and_palette = KeySurfaces {
            history: false,
            ..all
        };
        assert_eq!(route(library_and_palette, "a"), KeyOwner::Downloads);
        let palette = KeySurfaces {
            downloads: false,
            ..library_and_palette
        };
        assert_eq!(route(palette, "down"), KeyOwner::Palette);
    }

    #[test]
    fn rename_and_the_icon_picker_sit_above_every_panel() {
        let panels = KeySurfaces {
            history: true,
            downloads: true,
            palette: true,
            ..KeySurfaces::default()
        };
        let renaming = KeySurfaces {
            rename: true,
            icon_picker: true,
            ..panels
        };
        assert_eq!(route(renaming, "a"), KeyOwner::Rename);
        assert_eq!(
            route(
                KeySurfaces {
                    rename: false,
                    ..renaming
                },
                "a"
            ),
            KeyOwner::IconPicker
        );
    }

    /// An auth or find card holding the keyboard sits under the icon picker and
    /// over every panel.
    #[test]
    fn surface_cards_sit_between_the_icon_picker_and_the_panels() {
        let cards = KeySurfaces {
            surface_cards: true,
            history: true,
            downloads: true,
            palette: true,
            peek: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(cards, "a"), KeyOwner::SurfaceCards);
        assert_eq!(route(cards, "escape"), KeyOwner::SurfaceCards);
        let picking = KeySurfaces {
            icon_picker: true,
            ..cards
        };
        assert_eq!(route(picking, "a"), KeyOwner::IconPicker);
    }

    /// Escape-only owners take Escape and let every other key through to
    /// the surface below.
    #[test]
    fn a_draft_takes_escape_and_passes_typing_down() {
        let surfaces = KeySurfaces {
            space_draft: true,
            profile_creation: true,
            rename: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(surfaces, "escape"), KeyOwner::DiscardSpaceDraft);
        assert_eq!(route(surfaces, "a"), KeyOwner::Rename);
        let surfaces = KeySurfaces {
            space_draft: false,
            ..surfaces
        };
        assert_eq!(route(surfaces, "escape"), KeyOwner::CloseProfileCreation);
    }

    #[test]
    fn a_peek_closes_only_under_no_key_owning_surface() {
        let peek = KeySurfaces {
            peek: true,
            ..KeySurfaces::default()
        };
        assert_eq!(
            route(peek, "escape"),
            KeyOwner::ClosePeek { promote: false }
        );
        assert_eq!(
            peek.owner("w", true),
            KeyOwner::ClosePeek { promote: false }
        );
        assert_eq!(peek.owner("o", true), KeyOwner::ClosePeek { promote: true });
        assert_eq!(route(peek, "w"), KeyOwner::Unrouted);
        let under_palette = KeySurfaces {
            palette: true,
            ..peek
        };
        assert_eq!(route(under_palette, "escape"), KeyOwner::Palette);
    }

    #[test]
    fn escape_blurs_a_focused_landing_and_nothing_else_routes() {
        let landing = KeySurfaces {
            landing_focused: true,
            ..KeySurfaces::default()
        };
        assert_eq!(route(landing, "escape"), KeyOwner::BlurLanding);
        assert_eq!(route(landing, "a"), KeyOwner::Unrouted);
        assert_eq!(route(KeySurfaces::default(), "escape"), KeyOwner::Unrouted);
    }

    /// Claim and routing agree: a surface that takes every key also claims the
    /// host's keyboard, or its keys would go to the page.
    #[test]
    fn every_surface_that_takes_typing_claims_the_keyboard() {
        let typing = [
            KeySurfaces {
                theme_picker: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                rename: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                icon_picker: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                surface_cards: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                history: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                downloads: true,
                ..KeySurfaces::default()
            },
            KeySurfaces {
                palette: true,
                ..KeySurfaces::default()
            },
        ];
        for surfaces in typing {
            assert_ne!(route(surfaces, "a"), KeyOwner::Unrouted, "{surfaces:?}");
            assert!(
                surfaces.claims_keyboard(),
                "{surfaces:?} routes keys without claiming them"
            );
        }
        assert!(!KeySurfaces::default().claims_keyboard());
    }
}
