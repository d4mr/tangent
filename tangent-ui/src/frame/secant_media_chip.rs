//! The sidebar's media chip drawn by Secant: the window's latest media
//! session, over the space rail. Chromium owns the session; what a press
//! asks goes to the host as GPUI's chip sends it.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::chrome::phosphor;

use super::secant_host::paint;
use super::secant_sidebar::Host;
use super::sidebar::MEDIA_CHIP_HEIGHT;
use super::spaces::{MEDIA_NEXT_LABEL, MEDIA_PAUSE_LABEL, MEDIA_PLAY_LABEL, MEDIA_PREVIOUS_LABEL, media_select_label, media_title};
use crate::host_event::HostEvent;
use crate::state::{MediaStatus, Png, TabKey};
use crate::theme::Theme;

/// The chip's key: it keeps its place above the rail in the footer.
pub(crate) const CHIP: &str = "media-chip";

/// The session, with the measures it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MediaChipModel {
    pub target: TabKey,
    pub title: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub artwork: Option<Png>,
    pub xs: f32,
    pub sm: f32,
    pub radius: f32,
    pub radius_sm: f32,
    pub caption: f32,
    pub fill: Hsla,
    pub hover: Hsla,
}

impl MediaChipModel {
    pub(crate) fn capture(media: &MediaStatus, theme: &Theme) -> Self {
        Self {
            target: media.key.clone(),
            title: media_title(media),
            playing: media.playing,
            can_previous: media.can_previous,
            can_next: media.can_next,
            artwork: media.artwork_png.clone(),
            xs: theme.space.xs.into(),
            sm: theme.space.sm.into(),
            radius: theme.radius.md.into(),
            radius_sm: theme.radius.sm.into(),
            caption: theme.text.caption.into(),
            fill: theme.surface_active,
            hover: theme.surface_hover,
        }
    }
}

type Artwork = Rc<RefCell<Option<(Png, Option<Bitmap>)>>>;

/// The artwork decoded, kept while the session shows the same image.
fn artwork(cache: &Artwork, png: &Png) -> Option<Bitmap> {
    let mut cache = cache.borrow_mut();
    if let Some((held, bitmap)) = cache.as_ref()
        && std::sync::Arc::ptr_eq(held, png)
    {
        return bitmap.clone();
    }
    let bitmap = Bitmap::from_png(png.bytes()).map_err(|error| log::warn!("media artwork did not decode: {error}")).ok();
    *cache = Some((png.clone(), bitmap.clone()));
    bitmap
}

/// The right button is not the chip's: it focuses the sidebar and goes on.
fn right_press(act: &mut Act, _: Pointer) {
    act.focus_key(secant_kit::chrome::SIDEBAR_NAV);
}

fn control(model: &MediaChipModel, name: &str, label: &str, press: HostEvent, host: &Rc<Host>) -> El {
    let host = host.clone();
    let hover = paint(model.hover);
    let mut button = column()
        .size(22.0, 22.0)
        .radius(model.radius_sm)
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(label.to_string())
        .hover(move |s| s.fill(hover.clone()))
        // Its press is its own, as GPUI's stops it.
        .press_keeps_focus()
        .on_press_down(move |_| host.emit(press.clone()))
        .on_context_menu(right_press)
        .menu_press(MenuPress::Through);
    if let Some(glyph) = phosphor(name) {
        button = button.child(icon(&glyph).size(12.0, 12.0).ink(Ink::Quiet).decorative());
    }
    button
}

/// The chip for `model`, acting through `host`.
pub(crate) fn element(cx: &mut Cx, model: &MediaChipModel, host: &Rc<Host>) -> El {
    let cache: Artwork = cx.state("media-artwork", Artwork::default).get(cx);
    let bitmap = model.artwork.as_ref().and_then(|png| artwork(&cache, png));
    if model.artwork.is_none() {
        cache.borrow_mut().take();
    }
    let art = match bitmap {
        Some(bitmap) => image(&bitmap).size(25.0, 25.0).decorative(),
        None => phosphor("speaker-high").map_or_else(el, |glyph| icon(&glyph).size(14.0, 14.0).ink(Ink::Quiet).decorative()),
    };
    let select = host.clone();
    let target = model.target.clone();
    let tile = column()
        .size(25.0, 25.0)
        .radius(model.radius_sm)
        .clip()
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(media_select_label(&model.title))
        .press_keeps_focus()
        .on_press_down(move |_| select.emit(HostEvent::MediaTabSelected { target: target.clone() }))
        .on_context_menu(right_press)
        .menu_press(MenuPress::Through)
        .child(art);
    let event = |control: &'static str| HostEvent::MediaControl { target: model.target.clone(), control };
    let mut chip = row()
        .fill_width()
        .height(36.0)
        .padding_xy(model.sm, 0.0)
        .gap(model.sm)
        .align(Align::Center)
        .radius(model.radius)
        .squircle()
        .fill(paint(model.fill))
        .child(tile)
        .child(text(model.title.clone()).font_size(model.caption).ink(Ink::Quiet).truncate().grow().decorative());
    if model.can_previous {
        chip = chip.child(control(model, "skip-back", MEDIA_PREVIOUS_LABEL, event("previous"), host));
    }
    chip = if model.playing {
        chip.child(control(model, "pause", MEDIA_PAUSE_LABEL, event("pause"), host))
    } else {
        chip.child(control(model, "play", MEDIA_PLAY_LABEL, event("play"), host))
    };
    if model.can_next {
        chip = chip.child(control(model, "skip-forward", MEDIA_NEXT_LABEL, event("next"), host));
    }
    column().key(CHIP).fill_width().height(MEDIA_CHIP_HEIGHT).padding_sides([0.0, 0.0, model.xs, 0.0]).justify(Justify::Center).child(chip)
}
