//! The sidebar's media mini-player: the window's latest media session, anchored
//! right above the space rail.
//!
//! At rest (compact): a crisp single 40pt card with the tab's favicon/artwork
//! on the left, centered Previous / Play-Pause / Next transport controls, and
//! Mute/Unmute on the right. On hover, the card smoothly animates UPWARDS
//! (keeping the bottom transport row and all compact buttons 100% stationary)
//! to reveal the title, Picture-in-Picture and Stop controls, and a live
//! click/drag seek bar when the session reports a finite duration. Clicking
//! anywhere on the card body jumps straight to the playing tab.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::paint::BorderPlace;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph, phosphor};

use super::secant_host::paint;
use super::secant_sidebar::Host;
use super::spaces::{
    MEDIA_NEXT_LABEL, MEDIA_PAUSE_LABEL, MEDIA_PLAY_LABEL, MEDIA_PREVIOUS_LABEL,
    media_select_label, media_title,
};
use crate::host_event::HostEvent;
use crate::state::{MediaStatus, Png, TabKey, WindowState};
use crate::theme::Theme;

/// The chip's key: it keeps its place above the rail in the footer.
pub(crate) const CHIP: &str = "media-chip";

const COMPACT_HEIGHT: f32 = 40.0;
const EXPANDED_HEADER_HEIGHT: f32 = 30.0;
const SEEK_ROW_HEIGHT: f32 = 22.0;
const EXPAND_IN_DURATION: f64 = 0.22;
const EXPAND_OUT_DURATION: f64 = 0.16;
const HOVER_OUT_GRACE: f64 = 0.05;
const CARD_RADIUS: f32 = 10.0;
// Equal end slots keep the transport centered on the card in every mute state.
const END_SLOT: f32 = 26.0;
const PLAY_PAUSE_SIZE: f32 = 18.0;
const SPEAKER_SIZE: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ExpandAnim {
    from: f32,
    target: f32,
    started_at: f64,
    eased: f32,
}

impl ExpandAnim {
    pub(super) fn at(value: f32, now: f64) -> Self {
        Self {
            from: value,
            target: value,
            started_at: now,
            eased: value,
        }
    }

    pub(super) fn advance(&mut self, want_target: f32, now: f64, still: bool) -> (f32, bool) {
        if still {
            *self = Self::at(want_target, now);
            return (want_target, false);
        }
        if (want_target - self.target).abs() > 1e-4 {
            self.from = self.eased;
            self.target = want_target;
            self.started_at = now;
        }
        let span = (self.target - self.from).abs();
        if span <= 1e-4 {
            self.eased = self.target;
            return (self.target, false);
        }
        let base_dur = if self.target > self.from {
            EXPAND_IN_DURATION
        } else {
            EXPAND_OUT_DURATION
        };
        let dur = (base_dur * span as f64).max(0.01);
        let t = ((now - self.started_at) / dur).clamp(0.0, 1.0) as f32;
        self.eased = self.from + (self.target - self.from) * ease_out_cubic(t);
        if t >= 1.0 {
            self.from = self.target;
            self.eased = self.target;
            (self.target, false)
        } else {
            (self.eased, true)
        }
    }
}

pub(crate) const MEDIA_MUTE_LABEL: &str = "Mute";
pub(crate) const MEDIA_UNMUTE_LABEL: &str = "Unmute";
pub(crate) const MEDIA_PIP_LABEL: &str = "Picture in Picture";
pub(crate) const MEDIA_STOP_LABEL: &str = "Stop playback";

/// The session, with the measures and colors it is drawn at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MediaChipModel {
    pub target: TabKey,
    pub title: String,
    pub playing: bool,
    pub player_muted: Option<bool>,
    pub can_previous: bool,
    pub can_next: bool,
    pub icon_png: Option<Png>,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playback_rate: f64,
    pub position_updated_at: Option<std::time::Instant>,
    pub dark: bool,
    pub fill: Hsla,
    pub hover: Hsla,
    pub radius_sm: f32,
}

impl MediaChipModel {
    pub(crate) fn capture(media: &MediaStatus, state: &WindowState, theme: &Theme) -> Self {
        let live_tab = state.tabs.iter().find(|t| t.key == media.key);
        // Prefer the tab's crisp high-DPI favicon for the compact brand mark,
        // falling back to MediaSession artwork when no tab favicon exists.
        let icon_png = live_tab
            .and_then(|t| t.favicon_png.clone())
            .or_else(|| media.artwork_png.clone());
        Self {
            target: media.key.clone(),
            title: media_title(media),
            playing: media.playing,
            player_muted: media.player_muted,
            can_previous: media.can_previous,
            can_next: media.can_next,
            icon_png,
            duration_ms: media.duration_ms,
            position_ms: media.position_ms,
            playback_rate: media.playback_rate,
            position_updated_at: media.position_updated_at,
            dark: theme.appearance.is_dark(),
            fill: theme.surface_active,
            hover: theme.surface_hover,
            radius_sm: theme.radius.sm.into(),
        }
    }
}

type Artwork = Rc<RefCell<Option<(Png, Option<Bitmap>)>>>;

/// The icon/artwork decoded, kept while the session shows the same image.
fn artwork(cache: &Artwork, png: &Png) -> Option<Bitmap> {
    let mut cache = cache.borrow_mut();
    if let Some((held, bitmap)) = cache.as_ref()
        && std::sync::Arc::ptr_eq(held, png)
    {
        return bitmap.clone();
    }
    let bitmap = Bitmap::from_png(png.bytes())
        .map_err(|error| log::warn!("media artwork did not decode: {error}"))
        .ok();
    *cache = Some((png.clone(), bitmap.clone()));
    bitmap
}

/// The right button is not the chip's: it focuses the sidebar and goes on.
fn right_press(act: &mut Act, _: Pointer) {
    act.focus_key(secant_kit::chrome::SIDEBAR_NAV);
}

fn format_ms(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

fn live_position_ms(model: &MediaChipModel) -> u64 {
    if model.duration_ms == 0 {
        return 0;
    }
    let base = model.position_ms as f64;
    let delta_ms = if model.playing && model.playback_rate > 0.0 {
        model.position_updated_at.map_or(0.0, |at| {
            at.elapsed().as_secs_f64() * 1000.0 * model.playback_rate
        })
    } else {
        0.0
    };
    (base + delta_ms).clamp(0.0, model.duration_ms as f64) as u64
}

/// The seek row's time slots and the track between them, points.
fn seek_track(card_width: f32) -> (f32, f32) {
    let time_slot = if card_width >= 180.0 { 30.0 } else { 0.0 };
    let times = if time_slot > 0.0 {
        time_slot * 2.0 + 12.0
    } else {
        0.0
    };
    (time_slot, (card_width - 20.0 - times).max(32.0))
}

/// Seconds until playback next changes what the seek row shows: its fill
/// grown by a thirty-second of a point (less cannot be seen), or its time
/// by a second. A long song moves the fill a point a second or so, and
/// building that for every vsync drew nothing most times.
fn next_seek_change(model: &MediaChipModel, live_ms: u64, track_w: f32) -> f64 {
    let rate = model.playback_rate.max(0.01);
    let fill = model.duration_ms as f64 / track_w as f64 / 32.0;
    let second = 1000.0 - (live_ms % 1000) as f64;
    fill.min(second) / rate / 1000.0
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

#[allow(clippy::too_many_arguments)]
fn icon_button(
    cx: &Cx,
    model: &MediaChipModel,
    key: &'static str,
    size: f32,
    icon_size: f32,
    glyph_icon: Option<secant::vector::Icon>,
    ink: Ink,
    label: &str,
    press: HostEvent,
    host: &Rc<Host>,
) -> El {
    let host = host.clone();
    // The muted speaker already has the normal hover wash at rest.
    let hover = if key == "media-mute" && model.player_muted == Some(true) {
        if model.dark {
            Paint::white(0.22)
        } else {
            Paint::black(0.16)
        }
    } else {
        paint(model.hover)
    };
    let activate = move |_: &mut Act| host.emit(press.clone());
    let tip_theme = cx.theme().clone();
    let tip_label = label.to_string();
    let mut button = column()
        .key(key)
        .size(size, size)
        .radius(6.0)
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(label.to_string())
        .tooltip(move || secant_kit::tooltip(&tip_theme, tip_label.clone()).layer(Place::TOOLTIP))
        .hover(move |s| s.fill(hover))
        .pressed(|s| s.fill(Tok::Press))
        .press_scale(0.94)
        .press_keeps_focus()
        .focusable()
        .on_press_down(activate.clone())
        .on_press(activate)
        .on_context_menu(right_press)
        .menu_press(MenuPress::Through);
    if let Some(g) = glyph_icon {
        button = button.child(icon(&g).size(icon_size, icon_size).ink(ink).decorative());
    }
    button
}

fn disabled_icon_slot(
    key: &'static str,
    size: f32,
    icon_size: f32,
    glyph_icon: Option<secant::vector::Icon>,
) -> El {
    let mut slot = column()
        .key(key)
        .size(size, size)
        .align(Align::Center)
        .justify(Justify::Center)
        .opacity(0.28)
        .decorative();
    if let Some(g) = glyph_icon {
        slot = slot.child(
            icon(&g)
                .size(icon_size, icon_size)
                .ink(Ink::Quiet)
                .decorative(),
        );
    }
    slot
}

fn card_rim(dark: bool) -> Gradient {
    if dark {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.16))
            .stop(0.45, Paint::white(0.05))
            .stop(1.0, Paint::white(0.04))
    } else {
        Gradient::vertical()
            .stop(0.0, Paint::white(0.75))
            .stop(1.0, Paint::black(0.07))
    }
}

/// The mini-player card for `model` at `card_width` points, acting through `host`.
pub(crate) fn element(cx: &mut Cx, model: &MediaChipModel, card_width: f32, host: &Rc<Host>) -> El {
    // The chip's own names: the decoded artwork, and what its hover and
    // scrub hold between builds.
    let now = cx.now();
    let (cache, hovered, left_at, scrubbing, anim) = cx.component("media-chip", |cx| {
        (
            cx.state("artwork", Artwork::default).get(cx),
            cx.state("hovered", || Rc::new(Cell::new(false))).get(cx),
            cx.state("left-at", || Rc::new(Cell::new(None::<f64>)))
                .get(cx),
            cx.state("scrub", || Rc::new(Cell::new(None::<f32>)))
                .get(cx),
            cx.state("expand", move || {
                Rc::new(Cell::new(ExpandAnim::at(0.0, now)))
            })
            .get(cx),
        )
    });
    let bitmap = model.icon_png.as_ref().and_then(|png| artwork(&cache, png));
    if model.icon_png.is_none() {
        cache.borrow_mut().take();
    }

    // Hover & scrub state drive smooth upward expansion on BOTH hover-in and
    // hover-out (clock-anchored so waking from idle never jumps on frame 1),
    // while keeping the compact bottom transport row anchored at the exact same
    // screen coordinates.
    let still = cx.reduced_motion() || cx.instant();
    let in_grace = !still
        && !hovered.get()
        && scrubbing.get().is_none()
        && left_at.get().is_some_and(|t| now - t < HOVER_OUT_GRACE);
    let want_open = hovered.get() || scrubbing.get().is_some() || in_grace;
    let target = if want_open { 1.0_f32 } else { 0.0_f32 };
    let mut state = anim.get();
    let (eased, animating_expand) = state.advance(target, now, still);
    anim.set(state);

    let has_seek = model.duration_ms > 0;
    let upper_full = EXPANDED_HEADER_HEIGHT + if has_seek { SEEK_ROW_HEIGHT } else { 0.0 };
    let upper_h = upper_full * eased;
    let animating_seek = eased > 0.05 && has_seek && model.playing && scrubbing.get().is_none();
    cx.animate_while(in_grace || animating_expand);
    let (time_slot, track_w) = seek_track(card_width);
    cx.rebuild_at(
        "seek",
        animating_seek.then(|| now + next_seek_change(model, live_position_ms(model), track_w)),
    );

    let event = |control: &'static str| HostEvent::MediaControl {
        target: model.target.clone(),
        control,
    };

    // --- Fixed bottom transport row (40pt, never moves on hover) ---
    let art = match bitmap {
        Some(bitmap) => image(&bitmap)
            .size(20.0, 20.0)
            .radius(5.0)
            .squircle()
            .decorative(),
        // Keep the artwork placeholder distinct from the mute button opposite it.
        None => phosphor("music-notes").map_or_else(el, |g| {
            icon(&g).size(14.0, 14.0).ink(Ink::Quiet).decorative()
        }),
    };
    let art_slot = column()
        .key("media-artwork-slot")
        .size(END_SLOT, END_SLOT)
        .align(Align::Center)
        .justify(Justify::Center)
        .decorative()
        .child(art);

    let prev_el = if model.can_previous {
        icon_button(
            cx,
            model,
            "media-prev",
            26.0,
            13.0,
            phosphor("skip-back"),
            Ink::Quiet,
            MEDIA_PREVIOUS_LABEL,
            event("previous"),
            host,
        )
    } else {
        disabled_icon_slot("media-prev", 26.0, 13.0, phosphor("skip-back"))
    };

    let play_pause_el = if model.playing {
        icon_button(
            cx,
            model,
            "media-play-pause",
            28.0,
            PLAY_PAUSE_SIZE,
            phosphor("pause"),
            Ink::Primary,
            MEDIA_PAUSE_LABEL,
            event("pause"),
            host,
        )
    } else {
        icon_button(
            cx,
            model,
            "media-play-pause",
            28.0,
            PLAY_PAUSE_SIZE,
            phosphor("play"),
            Ink::Primary,
            MEDIA_PLAY_LABEL,
            event("play"),
            host,
        )
    };

    let next_el = if model.can_next {
        icon_button(
            cx,
            model,
            "media-next",
            26.0,
            13.0,
            phosphor("skip-forward"),
            Ink::Quiet,
            MEDIA_NEXT_LABEL,
            event("next"),
            host,
        )
    } else {
        disabled_icon_slot("media-next", 26.0, 13.0, phosphor("skip-forward"))
    };

    let mute_el = if let Some(muted) = model.player_muted {
        let btn = icon_button(
            cx,
            model,
            "media-mute",
            END_SLOT,
            SPEAKER_SIZE,
            Some(glyph(if muted {
                Glyph::SpeakerMuted
            } else {
                Glyph::Speaker
            })),
            if muted { Ink::Primary } else { Ink::Quiet },
            if muted {
                MEDIA_UNMUTE_LABEL
            } else {
                MEDIA_MUTE_LABEL
            },
            event(if muted { "unmute" } else { "mute" }),
            host,
        );
        if muted {
            btn.fill(paint(model.hover))
        } else {
            btn
        }
    } else {
        disabled_icon_slot(
            "media-mute",
            END_SLOT,
            SPEAKER_SIZE,
            Some(glyph(Glyph::Speaker)),
        )
    };

    let transport = row()
        .key("media-transport")
        .grow()
        .height(COMPACT_HEIGHT)
        .align(Align::Center)
        .justify(Justify::Center)
        .gap(4.0)
        .child(prev_el)
        .child(play_pause_el)
        .child(next_el);

    let bottom_row = row()
        .key("media-bottom-row")
        .fill_width()
        .height(COMPACT_HEIGHT)
        .padding_xy(10.0, 0.0)
        .gap(6.0)
        .align(Align::Center)
        .child(art_slot)
        .child(transport)
        .child(mute_el);

    // --- Expanding upper section (reveals upwards on hover) ---
    let upper = if upper_h > 0.25 {
        let pip_btn = icon_button(
            cx,
            model,
            "media-pip",
            24.0,
            15.0,
            Some(glyph(Glyph::PictureInPicture)),
            Ink::Quiet,
            MEDIA_PIP_LABEL,
            event("pip"),
            host,
        );
        let stop_btn = icon_button(
            cx,
            model,
            "media-stop",
            24.0,
            14.0,
            Some(glyph(Glyph::Close)),
            Ink::Quiet,
            MEDIA_STOP_LABEL,
            event("stop"),
            host,
        );
        let header_row = row()
            .key("media-header-row")
            .fill_width()
            .height(EXPANDED_HEADER_HEIGHT)
            .padding_sides([10.0, 6.0, 8.0, 0.0])
            .gap(4.0)
            .align(Align::Center)
            .child(
                text(model.title.clone())
                    .key("media-title")
                    .font_size(12.0)
                    .weight(500.0)
                    .ink(Ink::Primary)
                    .truncate()
                    .grow()
                    .decorative(),
            )
            .child(pip_btn)
            .child(stop_btn);

        let seek_row = has_seek.then(|| {
            let live_ms = live_position_ms(model);
            let frac = scrubbing.get().unwrap_or_else(|| {
                (live_ms as f32 / model.duration_ms.max(1) as f32).clamp(0.0, 1.0)
            });
            let shown_ms = (frac as f64 * model.duration_ms as f64).round() as u64;
            let show_times = time_slot > 0.0;
            let fill_w = (track_w * frac).clamp(0.0, track_w);
            let track_bg = if model.dark {
                Paint::white(0.14)
            } else {
                Paint::black(0.12)
            };
            let fill_bg = if model.dark {
                Paint::white(0.82)
            } else {
                Paint::black(0.72)
            };
            let thumb_size = 8.0_f32;
            let thumb_x = (fill_w - thumb_size * 0.5).clamp(0.0, (track_w - thumb_size).max(0.0));

            let dur = model.duration_ms;
            let seek_down_scrub = scrubbing.clone();
            let seek_move_scrub = scrubbing.clone();
            let seek_up_scrub = scrubbing.clone();
            let seek_down_host = host.clone();
            let seek_up_host = host.clone();
            let seek_down_target = model.target.clone();
            let seek_up_target = model.target.clone();

            let bar = stack()
                .key("media-seek-track")
                .width(track_w)
                .height(16.0)
                .cursor(Cursor::Pointer)
                .role(Role::ProgressBar)
                .label("Playback position")
                .press_keeps_focus()
                // Claim primary press-down so seeking never jumps to the tab.
                .on_press_down(|_| {})
                .capture()
                .on_pointer_down(move |act, p| {
                    if p.button != Button::Primary {
                        return;
                    }
                    let f = (p.local.0 / track_w).clamp(0.0, 1.0);
                    seek_down_scrub.set(Some(f));
                    let position_ms = (f as f64 * dur as f64).round() as u64;
                    seek_down_host.emit(HostEvent::MediaSeek {
                        target: seek_down_target.clone(),
                        position_ms,
                    });
                    act.request_frame();
                })
                .on_pointer_move(move |act, p| {
                    if seek_move_scrub.get().is_some() {
                        let f = (p.local.0 / track_w).clamp(0.0, 1.0);
                        seek_move_scrub.set(Some(f));
                        act.request_frame();
                    }
                })
                .on_pointer_up(move |act, p| {
                    if seek_up_scrub.take().is_some() {
                        let f = (p.local.0 / track_w).clamp(0.0, 1.0);
                        let position_ms = (f as f64 * dur as f64).round() as u64;
                        seek_up_host.emit(HostEvent::MediaSeek {
                            target: seek_up_target.clone(),
                            position_ms,
                        });
                        act.request_frame();
                    }
                })
                .on_context_menu(right_press)
                .menu_press(MenuPress::Through)
                .child(
                    el().left(0.0)
                        .top(6.5)
                        .size(track_w, 3.0)
                        .radius(1.5)
                        .fill(track_bg)
                        .decorative(),
                )
                .child(
                    el().left(0.0)
                        .top(6.5)
                        .size(fill_w, 3.0)
                        .radius(1.5)
                        .fill(fill_bg)
                        .decorative(),
                )
                .child(
                    el().left(thumb_x)
                        .top(4.0)
                        .size(thumb_size, thumb_size)
                        .radius(thumb_size * 0.5)
                        .fill(fill_bg)
                        .decorative(),
                );

            let mut seek_line = row()
                .key("media-seek-row")
                .fill_width()
                .height(SEEK_ROW_HEIGHT)
                .padding_sides([10.0, 4.0, 10.0, 0.0])
                .gap(6.0)
                .align(Align::Center);
            if show_times {
                seek_line = seek_line
                    .child(
                        row().width(time_slot).justify(Justify::Start).child(
                            text(format_ms(shown_ms))
                                .font_size(10.0)
                                .ink(Ink::Faint)
                                .decorative(),
                        ),
                    )
                    .child(bar)
                    .child(
                        row().width(time_slot).justify(Justify::End).child(
                            text(format_ms(model.duration_ms))
                                .font_size(10.0)
                                .ink(Ink::Faint)
                                .decorative(),
                        ),
                    );
            } else {
                seek_line = seek_line.justify(Justify::Center).child(bar);
            }
            seek_line
        });

        Some(
            column()
                .key("media-upper")
                .fill_width()
                .height(upper_h)
                .clip()
                .opacity(eased)
                .translate(0.0, (1.0 - eased) * 5.0)
                .justify(Justify::End)
                .child(header_row)
                .children(seek_row),
        )
    } else {
        None
    };

    let select = host.clone();
    let target = model.target.clone();
    let hover_flag = hovered.clone();
    let hover_left = left_at.clone();
    let chip = column()
        .key("media-card")
        .fill_width()
        .height(COMPACT_HEIGHT + upper_h)
        .radius(CARD_RADIUS)
        .squircle()
        .clip()
        .fill(paint(model.fill))
        .hairline(card_rim(model.dark))
        .border_place(BorderPlace::Inside)
        .cursor(Cursor::Pointer)
        .role(Role::Button)
        .label(media_select_label(&model.title))
        .press_keeps_focus()
        .on_hover(move |act, inside| {
            if hover_flag.replace(inside) != inside {
                hover_left.set((!inside).then_some(act.now()));
                act.request_frame();
            }
        })
        .on_press_down(move |_| {
            select.emit(HostEvent::MediaTabSelected {
                target: target.clone(),
            })
        })
        .on_context_menu(right_press)
        .menu_press(MenuPress::Through)
        .children(upper)
        .child(bottom_row);

    column()
        .key(CHIP)
        .fill_width()
        .height(COMPACT_HEIGHT + upper_h)
        .justify(Justify::End)
        .child(chip)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use secant::Input;

    use super::*;
    use crate::frame::secant_sidebar::Host;
    use crate::state::{MediaStatus, ProfileKey, TabKey, WindowState};
    use crate::theme::Theme;

    fn test_host() -> (Rc<Host>, Rc<RefCell<Vec<String>>>) {
        let events = Rc::new(RefCell::new(Vec::<String>::new()));
        let sink = events.clone();
        extern "C" fn cb(ud: *mut std::ffi::c_void, json: *const std::ffi::c_char) {
            let sink = unsafe { &*(ud as *const RefCell<Vec<String>>) };
            let text = unsafe { std::ffi::CStr::from_ptr(json) }
                .to_string_lossy()
                .into_owned();
            sink.borrow_mut().push(text);
        }
        let ud = Rc::as_ptr(&sink) as *mut std::ffi::c_void;
        let state = Rc::new(RefCell::new(WindowState::new(
            1280.0,
            800.0,
            ud,
            Some(cb),
            None,
        )));
        let bridge = crate::frame::HostBridge::for_window(state.clone());
        let host = Host::new(state, bridge);
        // Keep `sink` alive alongside `events` returned to caller.
        let _ = sink;
        (host, events)
    }

    fn sample_media(duration_ms: u64) -> MediaStatus {
        MediaStatus {
            key: TabKey::new(ProfileKey::new("Default"), uuid::Uuid::from_bytes([3; 16])),
            title: "A Walk Through the Old Harbour Town".into(),
            playing: true,
            player_muted: Some(false),
            can_previous: true,
            can_next: true,
            artwork_png: None,
            duration_ms,
            position_ms: duration_ms / 3,
            playback_rate: 0.0,
            position_updated_at: None,
        }
    }

    fn sample_model(duration_ms: u64) -> MediaChipModel {
        let state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        MediaChipModel::capture(&sample_media(duration_ms), &state, &Theme::default_dark())
    }

    /// Hovering the media card expands it UPWARDS while keeping every compact
    /// bottom-row button at the exact same `(x, y)` coordinates, and exposes
    /// PiP, Stop, and the interactive seek bar.
    #[test]
    fn hover_expands_upwards_without_moving_compact_buttons_and_wires_controls() {
        let (host, events) = test_host();
        let model = sample_model(180_000);
        let h = host.clone();
        let m = model.clone();
        let mut ui = Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            move |cx| {
                column()
                    .width(220.0)
                    .height(300.0)
                    .child(el().grow())
                    .child(element(cx, &m, 220.0, &h))
                    .child(el().height(36.0).fill_width())
            },
        );
        ui.set_reduced_motion(true);
        ui.frame(220.0, 300.0, 0.0);
        ui.frame(220.0, 300.0, 0.016);

        let compact_card = ui.rect_of_key("media-card").expect("compact card");
        let compact_art = ui.rect_of_key("media-artwork-slot").expect("art");
        let compact_prev = ui.rect_of_key("media-prev").expect("prev");
        let compact_play = ui.rect_of_key("media-play-pause").expect("play");
        let compact_next = ui.rect_of_key("media-next").expect("next");
        let compact_mute = ui.rect_of_key("media-mute").expect("mute");
        let center_x = |rect: [f32; 4]| rect[0] + rect[2] * 0.5;
        assert_eq!(
            center_x(compact_play),
            center_x(compact_card),
            "transport centered on the card"
        );
        assert!((compact_card[3] - COMPACT_HEIGHT).abs() < 0.01);
        assert!(ui.rect_of_key("media-pip").is_none(), "PiP hidden at rest");

        // Hover the card: expands upwards, bottom row stays pinned to the same coordinates.
        ui.input(Input::PointerMove {
            x: compact_card[0] + 50.0,
            y: compact_card[1] + 20.0,
        });
        ui.frame(220.0, 300.0, 0.016);
        ui.frame(220.0, 300.0, 0.016);

        let expanded_card = ui.rect_of_key("media-card").expect("expanded card");
        assert!(
            expanded_card[3] > compact_card[3] + 40.0,
            "card expanded: {expanded_card:?}"
        );
        assert!(
            ((expanded_card[1] + expanded_card[3]) - (compact_card[1] + compact_card[3])).abs()
                < 0.01,
            "bottom edge stayed anchored while expanding upwards"
        );
        assert_eq!(
            ui.rect_of_key("media-artwork-slot"),
            Some(compact_art),
            "artwork did not move"
        );
        assert_eq!(
            ui.rect_of_key("media-prev"),
            Some(compact_prev),
            "prev did not move"
        );
        assert_eq!(
            ui.rect_of_key("media-play-pause"),
            Some(compact_play),
            "play/pause did not move"
        );
        assert_eq!(
            ui.rect_of_key("media-next"),
            Some(compact_next),
            "next did not move"
        );
        assert_eq!(
            ui.rect_of_key("media-mute"),
            Some(compact_mute),
            "mute did not move"
        );

        // Clicking PiP emits media_control "pip", NOT media_tab_selected.
        let pip = ui.rect_of_key("media-pip").expect("pip button");
        ui.input(Input::PointerDown {
            x: pip[0] + pip[2] * 0.5,
            y: pip[1] + pip[3] * 0.5,
        });
        ui.frame(220.0, 300.0, 0.016);
        assert!(
            events
                .borrow()
                .last()
                .unwrap()
                .contains(r#""control":"pip""#),
            "events={:?}",
            events.borrow()
        );

        // Clicking seek track at midpoint emits media_seek (~90_000ms), NOT media_tab_selected.
        let seek = ui.rect_of_key("media-seek-track").expect("seek track");
        ui.input(Input::PointerDown {
            x: seek[0] + seek[2] * 0.5,
            y: seek[1] + seek[3] * 0.5,
        });
        ui.input(Input::PointerUp {
            x: seek[0] + seek[2] * 0.5,
            y: seek[1] + seek[3] * 0.5,
        });
        ui.frame(220.0, 300.0, 0.016);
        assert!(
            events
                .borrow()
                .iter()
                .any(|e| e.contains(r#""type":"media_seek""#) && e.contains("90000")),
            "events={:?}",
            events.borrow()
        );

        // Clicking the card header title area jumps straight to that tab.
        let header = ui.rect_of_key("media-header-row").expect("header row");
        ui.input(Input::PointerDown {
            x: header[0] + 24.0,
            y: header[1] + header[3] * 0.5,
        });
        ui.frame(220.0, 300.0, 0.016);
        assert!(
            events
                .borrow()
                .last()
                .unwrap()
                .contains(r#""type":"media_tab_selected""#),
            "events={:?}",
            events.borrow()
        );
    }

    /// An open card builds again when its seek row would look different, not
    /// on every vsync: a four-minute song moves the fill half a point a
    /// second. A clip of a few seconds still moves with every frame.
    #[test]
    fn playback_asks_for_a_frame_only_when_the_seek_row_changes() {
        let frames = |duration_ms: u64| {
            let (host, _events) = test_host();
            let mut model = sample_model(duration_ms);
            model.playback_rate = 1.0;
            model.position_updated_at = Some(std::time::Instant::now());
            let mut ui = Ui::new(
                ThemeSpec {
                    seed: Seed::new(0.26, 0.7, 265.0),
                    appearance: Appearance::Dark,
                },
                move |cx| {
                    column()
                        .width(220.0)
                        .height(300.0)
                        .child(el().grow())
                        .child(element(cx, &model, 220.0, &host))
                },
            );
            ui.frame_at(220.0, 300.0, 0.0);
            let card = ui.rect_of_key("media-card").expect("card");
            ui.input(Input::PointerMove {
                x: card[0] + 50.0,
                y: card[1] + 20.0,
            });
            for frame in 1..90 {
                ui.frame_at(220.0, 300.0, frame as f64 / 120.0);
            }
            assert!(ui.rect_of_key("media-seek-track").is_some(), "open");
            // The next second, drawn as the host's clock draws it.
            let mut due = 90.0 / 120.0 + ui.wake_in().expect("playback goes on") as f64;
            (90..210)
                .filter(|frame| {
                    let now = *frame as f64 / 120.0;
                    let drawn = now >= due;
                    if drawn {
                        ui.frame_at(220.0, 300.0, now);
                        due = now + ui.wake_in().expect("playback goes on") as f64;
                    }
                    drawn
                })
                .count()
        };
        let song = frames(240_000);
        assert!(
            (5..=20).contains(&song),
            "a song drew {song} frames in a second"
        );
        assert!(frames(3_000) > 110, "a clip moves with every frame");
    }

    /// Even after sitting idle for several seconds, hovering in animates the
    /// opening sequence smoothly from compact to expanded (no frame-1 snap)
    /// while keeping compact bottom-row controls pinned to the exact pixel.
    #[test]
    fn hover_in_animates_smoothly_after_idle_without_moving_buttons() {
        let (host, _events) = test_host();
        let model = sample_model(180_000);
        let h = host.clone();
        let m = model.clone();
        let mut ui = Ui::new(
            ThemeSpec {
                seed: Seed::new(0.26, 0.7, 265.0),
                appearance: Appearance::Dark,
            },
            move |cx| {
                column()
                    .width(220.0)
                    .height(300.0)
                    .child(el().grow())
                    .child(element(cx, &m, 220.0, &h))
                    .child(el().height(36.0).fill_width())
            },
        );
        // Settle at rest, then sit idle for 5 seconds before hovering.
        ui.frame_at(220.0, 300.0, 0.0);
        ui.frame_at(220.0, 300.0, 0.016);
        let compact_card = ui.rect_of_key("media-card").expect("compact card");
        let compact_play = ui.rect_of_key("media-play-pause").expect("play");

        // Hover in after 5s of idle: frame 0 starts at compact height and asks to animate.
        ui.input(Input::PointerMove {
            x: compact_card[0] + 50.0,
            y: compact_card[1] + 20.0,
        });
        ui.frame_at(220.0, 300.0, 5.0);
        let frame0 = ui.rect_of_key("media-card").expect("frame0");
        assert!(
            (frame0[3] - COMPACT_HEIGHT).abs() < 0.01,
            "hover-in must start from compact instead of snapping on wakeup: {frame0:?}"
        );
        assert!(ui.animating(), "hover-in must keep animating");

        // Mid-open (~55ms in): strictly between compact and full expanded height.
        ui.frame_at(220.0, 300.0, 5.055);
        let mid = ui.rect_of_key("media-card").expect("mid");
        let full_h = COMPACT_HEIGHT + EXPANDED_HEADER_HEIGHT + SEEK_ROW_HEIGHT;
        assert!(
            mid[3] > COMPACT_HEIGHT + 5.0 && mid[3] < full_h - 5.0,
            "mid-open height: {mid:?}"
        );
        assert_eq!(
            ui.rect_of_key("media-play-pause"),
            Some(compact_play),
            "play button stationary mid-open"
        );

        // Fully settled (+250ms): reaches full expanded height, button still stationary.
        ui.frame_at(220.0, 300.0, 5.26);
        let settled = ui.rect_of_key("media-card").expect("settled");
        assert!(
            (settled[3] - full_h).abs() < 0.5,
            "settled height: {settled:?}"
        );
        assert_eq!(
            ui.rect_of_key("media-play-pause"),
            Some(compact_play),
            "play button stationary when open"
        );
    }

    /// X gives a video its whole post as the title, line breaks included.
    #[test]
    fn a_title_of_several_lines_stays_on_one_line_inside_the_card() {
        let post = "We counted every camera \u{1f633}\n\n\"So how many are there, 100 cameras?\r\nRather more than that.\"";
        for (title, duration_ms) in [
            ("Short", 73_000),
            (post, 73_000),
            (post, 0),
            ("\n \n", 73_000),
        ] {
            for width in [120.0, 220.0, 400.0] {
                let (host, _events) = test_host();
                let mut media = sample_media(duration_ms);
                media.title = title.into();
                let state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
                let model = MediaChipModel::capture(&media, &state, &Theme::default_dark());
                assert!(
                    !model.title.contains(['\n', '\r']) && !model.title.trim().is_empty(),
                    "{:?}",
                    model.title
                );
                let mut ui = Ui::new(
                    ThemeSpec {
                        seed: Seed::new(0.26, 0.7, 265.0),
                        appearance: Appearance::Dark,
                    },
                    move |cx| {
                        column()
                            .width(width)
                            .height(200.0)
                            .child(el().grow())
                            .child(element(cx, &model, width, &host))
                    },
                );
                ui.set_reduced_motion(true);
                ui.frame(width, 200.0, 0.0);
                ui.input(Input::PointerMove { x: 60.0, y: 180.0 });
                ui.frame(width, 200.0, 0.016);
                ui.frame(width, 200.0, 0.016);
                let header = ui.rect_of_key("media-header-row").expect("header");
                let line = ui.rect_of_key("media-title").expect("title");
                assert!(line[3] <= 12.0 * 1.3 + 1.0, "one line at {width}: {line:?}");
                assert!(
                    line[1] >= header[1] && line[1] + line[3] <= header[1] + header[3],
                    "{line:?} in {header:?}"
                );
                let pip = ui.rect_of_key("media-pip").expect("pip");
                assert!(line[0] + line[2] <= pip[0], "{line:?} beside {pip:?}");
            }
        }
    }

    #[test]
    fn mini_player_mute_targets_the_session_and_follows_player_feedback() {
        for (muted, label, control) in [
            (false, MEDIA_MUTE_LABEL, "mute"),
            (true, MEDIA_UNMUTE_LABEL, "unmute"),
        ] {
            let (host, events) = test_host();
            let mut media = sample_media(180_000);
            media.player_muted = Some(muted);
            let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
            let mut tab = super::super::test_frame::tab(0);
            tab.key = media.key.clone();
            tab.is_muted = !muted;
            state.tabs.push(tab);
            let model = MediaChipModel::capture(&media, &state, &Theme::default_dark());
            let target = serde_json::to_value(&model.target).unwrap();
            let mut ui = Ui::new(
                ThemeSpec {
                    seed: Seed::new(0.26, 0.7, 265.0),
                    appearance: Appearance::Dark,
                },
                move |cx| {
                    column()
                        .width(220.0)
                        .height(120.0)
                        .child(element(cx, &model, 220.0, &host))
                },
            );
            ui.frame_at(220.0, 120.0, 0.0);
            let (x, y) = ui.find_label(label).expect("player mute control");
            ui.input(Input::PointerDown { x, y });
            ui.frame_at(220.0, 120.0, 0.016);
            assert_eq!(events.borrow().len(), 1);
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&events.borrow()[0]).unwrap(),
                serde_json::json!({"type": "media_control", "target": target, "control": control})
            );
        }
    }
}
