//! "Active in another window" overlay over the island while this viewport's
//! committed presentation is [`crate::state::RemoteActiveOverlay`].
//!
//! Tangent paints the tab's captured page contents underneath a GPU-frosted
//! veil and floats a glass card with a one-click "Take Over Here" action that
//! reclaims the live tab back into this window.

use std::rc::Rc;

use secant::paint::{Backdrop, BorderPlace, Fit};
use secant::prelude::*;
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_about::{Craft, Weight, push_button};
use super::secant_host::paint;
use super::secant_sidebar::Host;
use crate::host_event::HostEvent;
use crate::state::{Png, RemoteActiveOverlay, TabTarget};
use crate::theme::Theme;
use crate::ui_types::Hsla;

/// Full-island container key: published as an input claim while shown so
/// hover and clicks on the overlay never fall through.
pub(crate) const PANEL: &str = "remote-active-panel";
/// Centered glass card key: published to the host's frontmost glass region.
pub(crate) const CARD: &str = "remote-active-card";
/// Take-over button key.
pub(crate) const TAKE_OVER_BUTTON: &str = "remote-active-take-over";
/// Card corner radius in points.
pub(crate) const CARD_RADIUS: f32 = 18.0;

const CARD_W: f32 = 356.0;

/// Everything needed to draw the remote-active island overlay for one window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RemoteActiveModel {
    pub target: TabTarget,
    pub title: String,
    pub favicon: Option<Png>,
    pub snapshot: Option<Png>,
    pub left: f32,
    pub top: f32,
    pub inset: f32,
    pub radius: f32,
    pub has_top_bar: bool,
    pub plate: Hsla,
    pub dark: bool,
}

impl RemoteActiveModel {
    pub(crate) fn capture(
        overlay: &RemoteActiveOverlay,
        theme: &Theme,
        sidebar_width: f32,
        has_top_bar: bool,
    ) -> Self {
        let edge: f32 = theme.metrics.edge_padding.into();
        let bar: f32 = if has_top_bar {
            theme.metrics.top_bar_height.into()
        } else {
            0.0
        };
        Self {
            target: overlay.target.clone(),
            title: overlay.title.clone(),
            favicon: overlay.favicon_png.clone(),
            snapshot: overlay.snapshot_png.clone(),
            left: sidebar_width,
            top: edge + bar,
            inset: edge,
            radius: theme.metrics.island_radius.into(),
            has_top_bar,
            plate: super::page_card_surface(theme, super::PageCardSurface::Glass),
            dark: theme.appearance.is_dark(),
        }
    }
}

/// Build the full-island Secant overlay: captured tab contents under a soft
/// GPU frost, with a centered Secant glass card to take the tab back.
pub(crate) fn element(cx: &mut Cx, model: &RemoteActiveModel, host: &Rc<Host>) -> El {
    let dark = model.dark;
    let craft = Craft::of(cx.theme());
    let r = model.radius;
    let island_radii = if model.has_top_bar {
        [0.0, 0.0, r, r]
    } else {
        [r, r, r, r]
    };

    let mut island = stack()
        .key(PANEL)
        .left(model.left)
        .top(model.top)
        .right(model.inset)
        .bottom(model.inset)
        .radii(island_radii)
        .squircle()
        .clip()
        .fill(paint(model.plate));

    // Background of the tab's captured contents, softly frosted on the GPU so
    // the actual page stays recognizable beneath the Secant card.
    if let Some(snapshot) = model
        .snapshot
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        island = island
            .child(
                image(&snapshot)
                    .key("remote-active-snapshot")
                    .inset(0.0)
                    .fit(Fit::Cover)
                    .decorative(),
            )
            .child(
                el().key("remote-active-veil")
                    .inset(0.0)
                    .backdrop(Backdrop::blur(8.0).saturate(0.84).tint(if dark {
                        Paint::black(0.46)
                    } else {
                        Paint::white(0.42)
                    }))
                    .fill(
                        Gradient::linear(180.0)
                            .stop(
                                0.0,
                                if dark {
                                    Paint::black(0.14)
                                } else {
                                    Paint::white(0.12)
                                },
                            )
                            .stop(
                                1.0,
                                if dark {
                                    Paint::black(0.28)
                                } else {
                                    Paint::white(0.24)
                                },
                            ),
                    )
                    .decorative(),
            );
    }

    // Emblem: the tab's favicon in a squircle well + an overlapping-window corner badge.
    let favicon_face = match model
        .favicon
        .as_ref()
        .and_then(super::secant_favicons::bitmap)
    {
        Some(bitmap) => image(&bitmap)
            .size(24.0, 24.0)
            .radius(6.0)
            .squircle()
            .decorative(),
        None => icon(&glyph(Glyph::Globe))
            .size(22.0, 22.0)
            .ink(Ink::Quiet)
            .decorative(),
    };
    let well = row()
        .size(50.0, 50.0)
        .radius(14.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(if dark {
            Paint::white(0.07)
        } else {
            Paint::black(0.05)
        })
        .hairline(if dark {
            Paint::white(0.14)
        } else {
            Paint::black(0.10)
        })
        .border_place(BorderPlace::Inside)
        .child(favicon_face);

    let corner_badge = row()
        .right(-4.0)
        .bottom(-4.0)
        .size(22.0, 22.0)
        .radius(7.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(Paint::Ink(Ink::Accent))
        .hairline(if dark {
            Paint::black(0.35)
        } else {
            Paint::white(0.85)
        })
        .border_place(BorderPlace::Inside)
        .child(
            icon(&glyph(Glyph::OtherWindow))
                .size(12.5, 12.5)
                .ink(Paint::white(0.96))
                .decorative(),
        );

    let emblem = stack().size(50.0, 50.0).child(well).child(corner_badge);

    let show_tab_title = !model.title.trim().is_empty() && model.title != "This tab";
    let mut copy = column().fill_width().gap(5.0).align(Align::Center).child(
        text("Open in another window")
            .fill_width()
            .font_size(15.5)
            .weight(600.0)
            .ink(Ink::Primary)
            .wrap()
            .text_align(TextAlign::Center),
    );
    if show_tab_title {
        copy = copy.child(
            text(model.title.clone())
                .key("remote-active-title")
                .fill_width()
                .font_size(13.0)
                .weight(500.0)
                .ink(Ink::Quiet)
                .truncate()
                .text_align(TextAlign::Center),
        );
    }
    copy = copy.child(
        text("This tab is active in another Tangent window. Bring it here to continue in this window.")
            .key("remote-active-body")
            .fill_width()
            .font_size(12.0)
            .line_height(1.42)
            .ink(Ink::Faint)
            .wrap()
            .text_align(TextAlign::Center),
    );

    let take_over_host = host.clone();
    let take_over_target = model.target.clone();
    let action_button = push_button(
        &craft,
        Weight::Raised,
        36.0,
        row()
            .gap(7.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .child(
                icon(&glyph(Glyph::OtherWindow))
                    .size(14.0, 14.0)
                    .ink(Ink::Primary)
                    .decorative(),
            )
            .child(
                text("Take Over Here")
                    .font_size(13.0)
                    .weight(600.0)
                    .ink(Ink::Primary),
            ),
    )
    .key(TAKE_OVER_BUTTON)
    .fill_width()
    .radius(10.0)
    .label("Take Over Here")
    .focusable()
    .on_press(move |_| {
        take_over_host.emit(HostEvent::TabSelected {
            target: take_over_target.clone(),
        });
    });

    // Crisp all-around bezel + elevation so the card stays sharply separated
    // even over dark page snapshots.
    let card_bezel = if dark {
        Paint::white(0.16)
    } else {
        Paint::black(0.10)
    };
    let card = column()
        .key(CARD)
        .fill_width()
        .max_width(CARD_W)
        .padding_xy(26.0, 26.0)
        .gap(16.0)
        .align(Align::Center)
        .radius(CARD_RADIUS)
        .squircle()
        .clip()
        .material(cx, secant_kit::Material::Thick)
        .elevation(cx.theme(), 4)
        .hairline(card_bezel)
        .border_place(BorderPlace::Inside)
        .child(emblem)
        .child(copy)
        .child(action_button);

    let centered = column()
        .fill_width()
        .fill_height()
        .padding_xy(20.0, 0.0)
        .align(Align::Center)
        .child(el().grow_by(2.0))
        .child(card)
        .child(el().grow_by(3.0));

    island.child(centered)
}

#[cfg(test)]
mod tests {
    use super::super::secant_about::tests::themes;
    use super::*;
    use crate::state::{ProfileKey, TabTarget, WindowState};
    use std::cell::RefCell;
    use std::ffi::{CStr, c_char, c_void};
    use uuid::Uuid;

    extern "C" fn record_event(user_data: *mut c_void, json: *const c_char) {
        let log = unsafe { &*(user_data as *const RefCell<Vec<String>>) };
        let text = unsafe { CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned();
        log.borrow_mut().push(text);
    }

    #[test]
    fn take_over_button_emits_tab_selected_for_remote_target() {
        let target = TabTarget::new(ProfileKey::new("Default"), Uuid::from_u128(42));
        let overlay = RemoteActiveOverlay {
            target: target.clone(),
            title: "weekend hikes - Google Search".into(),
            favicon_png: None,
            snapshot_png: None,
        };
        let theme = Theme::default_dark();
        let model = RemoteActiveModel::capture(&overlay, &theme, 260.0, true);
        let events = Box::new(RefCell::new(Vec::<String>::new()));
        let user_data = (&*events as *const RefCell<Vec<String>>) as *mut c_void;
        let state = Rc::new(RefCell::new(WindowState::new(
            1200.0,
            800.0,
            user_data,
            Some(record_event),
            None,
        )));
        let host = Host::new(state.clone(), super::super::HostBridge::for_window(state));
        let (_, spec) = themes().next().expect("at least one theme");
        let mut ui = secant::Ui::new(spec, {
            let model = model.clone();
            let host = host.clone();
            move |cx| {
                stack()
                    .fill_width()
                    .fill_height()
                    .child(element(cx, &model, &host))
            }
        });
        ui.frame_at(1200.0, 800.0, 1.0);
        assert!(
            ui.diagnostics().is_empty(),
            "diagnostics: {:?}",
            ui.diagnostics()
        );
        assert!(ui.rect_of_key(PANEL).is_some(), "island panel exists");
        assert!(ui.rect_of_key(CARD).is_some(), "glass card exists");
        let [x, y, w, h] = ui
            .rect_of_key(TAKE_OVER_BUTTON)
            .expect("take over button exists");
        let card = ui.rect_of_key(CARD).expect("card rect");
        let body = ui
            .rect_of_key("remote-active-body")
            .expect("body text rect");
        assert!(
            body[0] >= card[0] && body[0] + body[2] <= card[0] + card[2] + 0.5,
            "body overflows card: body={body:?} card={card:?}"
        );
        assert!(
            body[3] > 20.0,
            "body text should wrap onto multiple lines inside the card: {body:?}"
        );
        let (cx, cy) = (x + w * 0.5, y + h * 0.5);
        ui.input(Input::PointerMove { x: cx, y: cy });
        ui.input(Input::PointerDown { x: cx, y: cy });
        ui.input(Input::PointerUp { x: cx, y: cy });
        ui.frame_at(1200.0, 800.0, 1.016);
        let sent = events.borrow();
        assert_eq!(sent.len(), 1, "expected 1 host event, got {sent:?}");
        assert!(
            sent[0].contains("\"tab_selected\""),
            "unexpected event: {}",
            sent[0]
        );
        assert!(
            sent[0].contains(&target.uuid().to_string()),
            "missing tab id: {}",
            sent[0]
        );
    }

    #[test]
    fn narrow_window_keeps_card_and_text_inside_island() {
        let target = TabTarget::new(ProfileKey::new("Default"), Uuid::from_u128(99));
        let overlay = RemoteActiveOverlay {
            target,
            title: "A very long tab title that must truncate cleanly inside narrow windows".into(),
            favicon_png: None,
            snapshot_png: None,
        };
        let theme = Theme::default_dark();
        let model = RemoteActiveModel::capture(&overlay, &theme, 240.0, true);
        let state = Rc::new(RefCell::new(WindowState::new(
            560.0,
            700.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        let host = Host::new(state.clone(), super::super::HostBridge::for_window(state));
        let (_, spec) = themes().next().expect("at least one theme");
        let mut ui = secant::Ui::new(spec, move |cx| {
            stack()
                .fill_width()
                .fill_height()
                .child(element(cx, &model, &host))
        });
        ui.frame_at(560.0, 700.0, 1.0);
        let island = ui.rect_of_key(PANEL).expect("island");
        let card = ui.rect_of_key(CARD).expect("card");
        assert!(
            card[0] >= island[0] && card[0] + card[2] <= island[0] + island[2] + 0.5,
            "card overflowed narrow island: card={card:?} island={island:?}"
        );
    }
}
