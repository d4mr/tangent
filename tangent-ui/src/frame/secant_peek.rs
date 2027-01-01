//! The Peek card: the card, its bar, its find row and its margin controls.
//! The card's motion is the root's ([`PeekFrame`]): it is computed once a
//! frame beside the presentation report, so the card and the host's page
//! layer stay the same frame's value.
//!
//! The bar is composed here rather than from the kit's `top_bar`: that one
//! is the window's, with its gutter, its name and its window drag. A Peek's
//! bar is the card's top edge and offers only the verbs of its own history.

use std::cell::RefCell;
use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::chrome::{Glyph, SiteMarker as KitMarker, glyph, toolbar_button, url_pill};

use super::page_identity::project_page_identity;
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use super::secant_top_bar::kit_marker;
use super::top_bar::{NavVerb, TopBarSource, nav_event, project_top_bar, url_run_padding};
use super::{PEEK_CONTROL_SIZE, PEEK_PILL_INSET, PEEK_SNAPSHOT_DIM, PageCardSurface};
use crate::host_event::HostEvent;
use crate::state::{
    PEEK_BAR_HEIGHT, PEEK_FIND_ROW_HEIGHT, PEEK_NOTICE_HEIGHT, PeekSnapshot, Png, WindowState,
};
use crate::surfaces::{Find, InfoBar, SurfaceId};
use crate::theme::Theme as WindowTheme;

/// The card's key.
pub(crate) const CARD: &str = "peek-card";
/// The find row's key: an input claim, it lies over the page.
pub(crate) const FIND_ROW: &str = "peek-find-row";
/// The margin controls' accessible names.
pub(crate) const CLOSE_LABEL: &str = super::PEEK_CLOSE_LABEL;
pub(crate) const PROMOTE_LABEL: &str = super::PEEK_PROMOTE_LABEL;
pub(crate) const SPLIT_LABEL: &str = super::PEEK_SPLIT_LABEL;

/// The root's Peek motion this frame, as its render computes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PeekFrame {
    pub progress: f32,
    pub card_visible: bool,
    pub opening: Option<f32>,
    pub plate: Hsla,
    pub closing: bool,
    /// Seconds since the Peek bar's address was copied.
    pub copied_ago: Option<f64>,
}

/// One shadow of the card, as the theme gives it.
#[derive(Clone, Debug, PartialEq)]
struct CardShadow {
    x: f32,
    y: f32,
    blur: f32,
    spread: f32,
    color: Hsla,
}

fn shadows(shadows: Vec<crate::ui_types::BoxShadow>) -> Vec<CardShadow> {
    shadows
        .into_iter()
        .map(|shadow| CardShadow {
            x: shadow.offset.x.into(),
            y: shadow.offset.y.into(),
            blur: shadow.blur_radius.into(),
            spread: shadow.spread_radius.into(),
            color: shadow.color,
        })
        .collect()
}

fn painted(list: &[CardShadow]) -> impl Iterator<Item = Shadow> + '_ {
    // `blur` is the deviation; Secant's blur is twice it.
    list.iter().map(|s| {
        Shadow::drop(s.y, s.blur * 2.0)
            .x(s.x)
            .spread(s.spread)
            .paint(paint(s.color))
            .falloff(Falloff::Gpui)
            .show_under()
    })
}

/// The live bar's facts, once the card has settled.
#[derive(Clone, Debug, PartialEq)]
struct BarFacts {
    back: bool,
    forward: bool,
    loading: bool,
    shown: String,
    address: String,
    marker: Option<KitMarker>,
    zoom: i32,
    translation: Option<super::translation::ButtonState>,
    copied_ago: Option<f64>,
}

/// The bar while the card moves: its surface and its one readable fact, at
/// the card's scale.
#[derive(Clone, Debug, PartialEq)]
struct MotionBar {
    label: String,
    lead: f32,
    trail: f32,
    size: f32,
    ink: Hsla,
}

/// The link's own pixels over the page area, while the open grows.
#[derive(Clone, Debug)]
struct LinkSnapshot {
    png: Png,
    alpha: f32,
    width: f32,
    height: f32,
}

impl PartialEq for LinkSnapshot {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.png, &other.png)
            && self.alpha == other.alpha
            && self.width == other.width
            && self.height == other.height
    }
}

/// Everything the card shows for one frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PeekModel {
    peek: PeekSnapshot,
    rect: [f32; 4],
    radius: f32,
    /// The bar box: the bare strip settled, the scaled chrome in motion.
    bar_height: f32,
    chrome_height: f32,
    strip: Hsla,
    /// The bar's theme: the window's seed, on the pole the strip's ink takes.
    bar_theme: ThemeSpec,
    bar: Option<BarFacts>,
    motion_bar: MotionBar,
    find: Option<(SurfaceId, Find)>,
    notice: Option<(SurfaceId, InfoBar)>,
    find_fill: Hsla,
    /// The opaque page-area plate, while nothing native is attached yet.
    placeholder: Option<Hsla>,
    favicon: Option<Png>,
    favicon_radius: f32,
    snapshot: Option<LinkSnapshot>,
    shadows: Vec<CardShadow>,
    /// The margin controls' pill, until a close begins.
    pill: Option<(Hsla, Hsla, Hsla)>,
    pill_shadows: Vec<CardShadow>,
}

impl PeekModel {
    pub(crate) fn capture(
        state: &WindowState,
        theme: &WindowTheme,
        frame: &PeekFrame,
    ) -> Option<Self> {
        let peek = state.peek.as_ref()?;
        if state.fullscreen_hides_chrome() || !frame.card_visible {
            return None;
        }
        let settled = state.peek_card_rect();
        let (_, _, settled_w, settled_h, _) = settled;
        let (x, y, width, height, radius) =
            super::peek_growth_rect(peek.origin, settled, frame.progress);
        let card_settled = (width, height) == (settled_w, settled_h);
        let chrome = super::peek_chrome_box(width, settled_w, state.peek_chrome_height());
        let bar_height = if card_settled {
            PEEK_BAR_HEIGHT
        } else {
            chrome as f32
        };
        let strip = super::page_card_surface(theme, PageCardSurface::Web(peek.strip_color));
        let ink = theme.strip_ink(strip);
        let light_ink = crate::oklch::Oklch::from_hsla(ink.text).l > 0.5;
        let mut bar_theme = super::secant_overlay::theme_spec(theme);
        bar_theme.appearance = if light_ink {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let bar = card_settled.then(|| {
            let bar = project_top_bar(state, false, TopBarSource::Peek);
            BarFacts {
                back: bar.can_go_back,
                forward: bar.can_go_forward,
                loading: bar.active_is_loading,
                shown: bar.page.label,
                address: bar.address,
                marker: bar.page.marker.map(kit_marker),
                zoom: bar.zoom,
                translation: state.translation_button(true),
                copied_ago: frame
                    .copied_ago
                    .filter(|ago| *ago < super::secant_top_bar::COPIED_FOR),
            }
        });
        let scale = if settled_w > 0 {
            (width.max(0) as f32 / settled_w as f32).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let identity = project_page_identity(&peek.url, peek.security_level);
        let (lead, trail) = url_run_padding(!peek.url.is_empty(), identity.marker.is_some());
        let motion_bar = MotionBar {
            label: identity.label,
            lead: lead * scale,
            trail: trail * scale,
            size: (f32::from(theme.text.url_text) * scale).max(1.0),
            ink: ink.muted,
        };
        let growing = frame.opening.filter(|_| peek.is_opening);
        let snapshot = growing.and_then(|t| {
            let png = peek.origin_snapshot.clone()?;
            let (_, _, link_w, link_h, _) = peek.origin?;
            if link_w <= 0 || link_h <= 0 {
                return None;
            }
            let alpha = super::peek_snapshot_alpha(Some(t));
            let page_h = (height.max(0) as f32 - chrome as f32).max(0.0);
            let snap_w = super::peek_snapshot_width(width.max(0) as f32, link_w as f32);
            let snap_h = (snap_w * link_h as f32 / link_w as f32).min(page_h);
            (alpha > 0.0).then_some(LinkSnapshot {
                png,
                alpha,
                width: snap_w,
                height: snap_h,
            })
        });
        // The favicon marks the placeholder only with no link image to show.
        let has_link_image = growing.is_some() && peek.origin_snapshot.is_some();
        Some(Self {
            rect: [
                x as f32,
                y as f32,
                width.max(0) as f32,
                height.max(0) as f32,
            ],
            radius: radius as f32,
            bar_height,
            chrome_height: chrome as f32,
            strip,
            bar_theme,
            bar,
            motion_bar,
            find: state
                .peek_find()
                .filter(|_| card_settled)
                .map(|(id, find)| (id, find.clone())),
            notice: state
                .peek_notice()
                .filter(|_| card_settled)
                .map(|(id, info)| (id, info.clone())),
            find_fill: theme.palette_bg,
            placeholder: peek.is_opening.then_some(frame.plate),
            favicon: peek
                .favicon_png
                .clone()
                .filter(|_| peek.is_opening && !has_link_image),
            favicon_radius: theme.radius.xs.into(),
            snapshot,
            shadows: shadows(theme.peek_card_shadow()),
            pill: (!frame.closing).then(|| theme.peek_control()),
            pill_shadows: shadows(theme.panel_shadow()),
            peek: peek.clone(),
        })
    }

    /// The find row's input claim, while it shows.
    pub(crate) fn claim_key(&self) -> Option<&'static str> {
        self.find.is_some().then_some(FIND_ROW)
    }

    /// The find field's focus requests so far.
    pub(crate) fn find_focus(&self) -> Option<(SurfaceId, u64)> {
        self.find
            .as_ref()
            .map(|(id, find)| (*id, find.focus_serial))
    }
}

thread_local! {
    /// The link snapshot's decode: one per PNG, reused across the growth.
    static SNAPSHOT: RefCell<Option<(Png, Option<Bitmap>)>> = const { RefCell::new(None) };
}

fn snapshot_bitmap(png: &Png) -> Option<Bitmap> {
    SNAPSHOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((held, bitmap)) = slot.as_ref()
            && (std::sync::Arc::ptr_eq(held, png) || held.bytes() == png.bytes())
        {
            return bitmap.clone();
        }
        let bitmap = Bitmap::from_png(png.bytes())
            .map_err(|error| log::warn!("peek link snapshot did not decode: {error}"))
            .ok();
        *slot = Some((png.clone(), bitmap.clone()));
        bitmap
    })
}

fn nav(host: &Rc<Host>, peek: &PeekSnapshot, verb: NavVerb) -> impl Fn(&mut Act) + 'static {
    let (host, peek) = (host.clone(), peek.clone());
    move |_| {
        if let Some(event) = nav_event(TopBarSource::Peek, Some(&peek), verb) {
            host.emit(event);
        }
    }
}

/// A bar control: it acts as the press goes down, takes the keyboard, and the
/// card keeps the press (its bar stops it).
fn acts_on_down(el: El, key: &str, action: impl Fn(&mut Act) + 'static) -> El {
    let action = Rc::new(action);
    let keys = action.clone();
    let key = key.to_string();
    el.focusable()
        .on_press(move |act| {
            if !act.by_pointer() {
                keys(act);
            }
        })
        .on_press_down(move |act| {
            act.focus_key(&key);
            action(act);
        })
}

/// The settled bar: Back, Forward, Reload or Stop, the address, the zoom.
fn live_bar(cx: &mut Cx, model: &PeekModel, facts: &BarFacts, host: &Rc<Host>) -> El {
    let button =
        |cx: &mut Cx, which: Glyph, label: &str, key: &str, enabled: bool, verb: NavVerb| {
            let base = El::from(
                toolbar_button(cx, which, label)
                    .enabled(enabled)
                    .key(key.to_string()),
            );
            if enabled {
                acts_on_down(base, key, nav(host, &model.peek, verb))
            } else {
                base.pass_through()
            }
        };
    let back = button(
        cx,
        Glyph::Back,
        "Back",
        "peek-back",
        facts.back,
        NavVerb::Back,
    );
    let forward = button(
        cx,
        Glyph::Forward,
        "Forward",
        "peek-forward",
        facts.forward,
        NavVerb::Forward,
    );
    let reload = if facts.loading {
        button(cx, Glyph::Close, "Stop", "peek-reload", true, NavVerb::Stop)
    } else {
        button(
            cx,
            Glyph::Reload,
            "Reload",
            "peek-reload",
            true,
            NavVerb::Reload,
        )
    };
    let at = facts.copied_ago.map(|ago| cx.now() - ago);
    let mut pill = url_pill(cx, facts.shown.clone())
        .marker(facts.marker)
        .copied(cx, at);
    if !facts.address.is_empty() {
        let host = host.clone();
        pill = pill.on_copy(move |_| host.request(RootRequest::CopyPeekUrl));
    }
    let zoom = (facts.zoom != 100).then(|| {
        let reset = host.clone();
        acts_on_down(
            row()
                .key("peek-zoom")
                .pressed(|s| s.fill(Tok::Press))
                .press_scale(0.96)
                .height(24.0)
                .padding_xy(6.0, 0.0)
                .radius(4.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::Button)
                .label(format!("Zoom {}%, reset", facts.zoom))
                .cursor(Cursor::Pointer)
                .child(
                    text(format!("{}%", facts.zoom))
                        .font_size(12.0)
                        .ink(Ink::Quiet)
                        .decorative(),
                ),
            "peek-zoom",
            move |_| reset.emit(HostEvent::ZoomReset),
        )
    });
    // With no right cluster, a mirror of the nav cluster keeps the address
    // centred; the zoom chip sits at its trailing edge, inside its width.
    let translation = facts
        .translation
        .as_ref()
        .map(|id| super::secant_top_bar::translation_button(cx, host, id, false));
    let mirror = row()
        .key("peek-mirror")
        .width(92.0)
        .height(28.0)
        .align(Align::Center)
        .justify(Justify::End)
        .children(translation)
        .children(zoom);
    row()
        .key("peek-toolbar")
        .fill_width()
        .height(PEEK_BAR_HEIGHT)
        .padding_xy(12.0, 0.0)
        .gap(8.0)
        .align(Align::Center)
        .role(Role::Toolbar)
        .label("Peek navigation")
        .child(
            row()
                .key("peek-nav")
                .width(92.0)
                .gap(4.0)
                .align(Align::Center)
                .child(back)
                .child(forward)
                .child(reload),
        )
        .child(
            row()
                .key("peek-middle")
                .grow()
                .shrink(1.0)
                .justify(Justify::Center)
                .child(El::from(pill)),
        )
        .child(mirror)
}

/// The bar while the card moves: the strip and the address, scaled.
fn motion_bar(motion: &MotionBar) -> El {
    row()
        .key("peek-motion-bar")
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .justify(Justify::Center)
        .clip()
        .decorative()
        .child(el().width(motion.lead).height(1.0))
        .child(
            text(motion.label.clone())
                .font_size(motion.size)
                .ink(paint(motion.ink)),
        )
        .child(el().width(motion.trail).height(1.0))
}

fn control(
    name: &'static str,
    which: Glyph,
    hover: Hsla,
    ink: Hsla,
    press: impl Fn(&mut Act) + 'static,
) -> El {
    let hover = paint(hover);
    row()
        .key(name)
        .size(PEEK_CONTROL_SIZE, PEEK_CONTROL_SIZE)
        .radius(PEEK_CONTROL_SIZE / 2.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(name)
        .press_keeps_focus()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(hover))
        .pressed(|s| s.fill(Tok::Press))
        .press_scale(0.94)
        .child(
            icon(&glyph(which))
                .size(14.0, 14.0)
                .ink(paint(ink))
                .decorative(),
        )
        .on_press_down(press)
}

/// A surface's bare area: a press on it is the card's and moves no focus. A
/// sibling under the controls, never their parent: a parent that keeps focus
/// would keep it from them too.
fn press_catcher(key: &'static str) -> El {
    el().key(key)
        .fill_width()
        .fill_height()
        .press_keeps_focus()
        .on_press_down(|_| {})
}

/// The card and its margin controls.
pub(crate) fn element(cx: &mut Cx, model: &PeekModel, host: &Rc<Host>) -> El {
    let [x, y, width, height] = model.rect;
    let r = model.radius;
    let bar_theme = secant::theme::Theme::resolve(model.bar_theme);
    let bar_content = cx.themed(&bar_theme, |cx| match &model.bar {
        Some(facts) => live_bar(cx, model, facts, host),
        None => motion_bar(&model.motion_bar),
    });
    // The bar and the find row take the press. The rest of the card shows and
    // takes nothing: the page layer is over it.
    let bar = stack()
        .key("peek-bar")
        .left(x)
        .top(y)
        .width(width)
        .height(model.bar_height)
        .child(
            press_catcher("peek-bar-plate")
                .radii([r, r, 0.0, 0.0])
                .fill(paint(model.strip)),
        )
        .child(bar_content);
    let plate = el()
        .key(CARD)
        .left(x)
        .top(y)
        .size(width, height)
        .radius(r)
        .shadows(painted(&model.shadows))
        .decorative()
        .pass_through();
    let mut page = stack()
        .key("peek-page")
        .left(x)
        .top(y)
        .size(width, height)
        .clip()
        .decorative()
        .pass_through();
    if let Some(plate) = model.placeholder {
        let mark = model
            .favicon
            .as_ref()
            .and_then(super::secant_favicons::bitmap)
            .map(|bitmap| {
                image(&bitmap)
                    .size(28.0, 28.0)
                    .radius(model.favicon_radius)
                    .decorative()
            });
        page = page.child(
            row()
                .key("peek-placeholder")
                .left(0.0)
                .top(model.chrome_height)
                .size(width, (height - model.chrome_height).max(0.0))
                .radii([0.0, 0.0, r, r])
                .fill(paint(plate))
                .align(Align::Center)
                .justify(Justify::Center)
                .children(mark),
        );
    }
    if let Some(snapshot) = &model.snapshot
        && let Some(bitmap) = snapshot_bitmap(&snapshot.png)
    {
        page = page.child(
            stack()
                .key("peek-snapshot")
                .left(0.0)
                .top(model.chrome_height)
                .size(snapshot.width, snapshot.height)
                .clip()
                .opacity(snapshot.alpha)
                .child(image(&bitmap).fill_width().fill_height())
                .child(el().fill_width().fill_height().fill(Paint::hsla(
                    0.0,
                    0.0,
                    0.0,
                    PEEK_SNAPSHOT_DIM,
                ))),
        );
    }
    let mut layer = stack()
        .key(format!("peek-{}", model.peek.generation))
        .fill_width()
        .fill_height()
        .child(plate)
        .child(page)
        .child(bar);
    if let Some((id, find)) = &model.find {
        let controls = super::secant_surfaces::find_controls(cx, host, *id, find);
        layer = layer.child(
            stack()
                .key(FIND_ROW)
                .left(x)
                .top(y + model.bar_height)
                .width(width)
                .height(PEEK_FIND_ROW_HEIGHT)
                .child(press_catcher("peek-find-plate").fill(paint(model.find_fill)))
                .child(
                    row()
                        .key("peek-find-controls")
                        .fill_width()
                        .fill_height()
                        .padding_xy(8.0, 0.0)
                        .align(Align::Center)
                        .child(controls),
                ),
        );
    }
    if let Some((id, notice)) = &model.notice {
        let card = super::secant_surfaces::peek_notice(cx, host, *id, notice);
        layer = layer.child(
            stack()
                .key("peek-notice")
                .left(x)
                .top(y + model.chrome_height - PEEK_NOTICE_HEIGHT)
                .size(width, PEEK_NOTICE_HEIGHT)
                .child(press_catcher("peek-notice-plate").fill(paint(model.find_fill)))
                .child(
                    row()
                        .fill_width()
                        .fill_height()
                        .align(Align::Center)
                        .child(card),
                ),
        );
    }
    if let Some((pill, hover, ink)) = model.pill {
        let press = |promote: bool| {
            let (host, peek) = (host.clone(), model.peek.clone());
            move |_: &mut Act| {
                host.request(RootRequest::ClosePeek {
                    peek: Box::new(peek.clone()),
                    promote,
                })
            }
        };
        let split = {
            let (host, peek) = (host.clone(), model.peek.clone());
            move |_: &mut Act| {
                host.request(RootRequest::SplitPeek {
                    peek: Box::new(peek.clone()),
                })
            }
        };
        layer = layer.child(
            column()
                .key("peek-margin")
                .left(x + width + 13.0)
                .top(y + 8.0)
                .padding(PEEK_PILL_INSET)
                .radius((PEEK_CONTROL_SIZE + PEEK_PILL_INSET * 2.0) / 2.0)
                .fill(paint(pill))
                .border(1.0, Paint::hsla(0.0, 0.0, 1.0, 0.08))
                .shadows(painted(&model.pill_shadows))
                .child(control(CLOSE_LABEL, Glyph::Close, hover, ink, press(false)))
                .child(control(
                    PROMOTE_LABEL,
                    Glyph::Expand,
                    hover,
                    ink,
                    press(true),
                ))
                .child(control(SPLIT_LABEL, Glyph::Split, hover, ink, split)),
        );
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> WindowState {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        let mut peek = super::super::behaviour_gate::peek_snapshot(Some((400, 300, 120, 24, 4)));
        peek.is_opening = true;
        state.peek = Some(peek);
        state
    }

    fn frame(progress: f32) -> PeekFrame {
        PeekFrame {
            progress,
            card_visible: true,
            opening: Some(progress),
            plate: crate::ui_types::black(),
            closing: false,
            copied_ago: None,
        }
    }

    /// Between the link and its settled place the card is the growth's
    /// rect, showing the bar's facsimile and the page's plate; the live
    /// controls exist only once it has landed.
    #[test]
    fn a_card_in_motion_is_a_facsimile() {
        let state = state();
        let theme = WindowTheme::default_dark();
        let peek = state.peek.as_ref().expect("a Peek");
        let moving = PeekModel::capture(&state, &theme, &frame(0.5)).expect("a card");
        let (x, y, w, h, radius) =
            super::super::peek_growth_rect(peek.origin, state.peek_card_rect(), 0.5);
        assert_eq!(moving.rect, [x as f32, y as f32, w as f32, h as f32]);
        assert_eq!(moving.radius, radius as f32);
        assert!(moving.bar.is_none(), "no live controls while it moves");
        assert!(
            moving.placeholder.is_some(),
            "the page's plate until the page attaches"
        );
        assert!(
            moving.motion_bar.size < f32::from(theme.text.url_text),
            "the facsimile's text scales with the card"
        );

        let landed = PeekModel::capture(&state, &theme, &frame(1.0)).expect("a card");
        assert!(landed.bar.is_some(), "the live bar once it has landed");
    }

    #[test]
    fn a_hidden_card_is_not_drawn() {
        let state = state();
        let hidden = PeekFrame {
            card_visible: false,
            ..frame(1.0)
        };
        assert!(PeekModel::capture(&state, &WindowTheme::default_dark(), &hidden).is_none());
    }
}
