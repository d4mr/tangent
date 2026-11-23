//! Stateless UI primitives for the browser chrome.
//!
//! Every builder takes a [`&Theme`](crate::theme::Theme) and styles itself
//! ONLY from tokens — no literal colors here (that discipline is the design
//! system). Builders return `Div`/`Stateful<Div>` so callers can keep
//! composing: add children, chain listeners (`cx.listener(...)`), position.
//! Interaction events the host consumes are typed
//! [`crate::host_event::HostEvent`] values (see include/tangent_gpui.h),
//! emitted by the frame modules via `BrowserFrame::emit`.

use std::cell::Cell;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::{Animation, AnimationExt, App, AppContext, Context, Div, ElementId, Image, ImageFormat, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ObjectFit, ParentElement, Pixels, Point, Render, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Transformation, Window, div, img, percentage, px};
use crate::ui_types::{Hsla};

use crate::theme::{InkRole, Theme};

/// The key context every keyboard-reachable chrome control carries.
/// While one holds focus, Enter and Space activate it.
pub(crate) const CHROME_CONTROL: &str = "ChromeControl";

/// The key context the frame's root carries while the host's keyboard focus
/// is on the chrome. Tab and Shift-Tab move to the next or previous
/// control and Escape hands focus back to the page, even when the control
/// that had focus has gone away.
pub(crate) const CHROME_KEYBOARD: &str = "ChromeKeyboard";

gpui::actions!(
    chrome,
    [
        /// Activate the focused chrome control (Enter or Space).
        Activate,
        /// Move keyboard focus to the next chrome control (Tab).
        FocusNextControl,
        /// Move keyboard focus to the previous chrome control (Shift-Tab).
        FocusPreviousControl,
        /// Hand keyboard focus from the chrome back to the page (Escape).
        ReleaseChromeFocus,
    ]
);

/// Make `element` a keyboard-reachable chrome control that runs `activate`
/// when a screen reader presses it or Enter or Space arrives while it holds
/// keyboard focus, and that shows [`focus_ring`] while focus arrived from the
/// keyboard. Pointer handlers stay the caller's: a press often does more than
/// activate (a tab row also arms a drag).
pub(crate) fn chrome_control(
    theme: &Theme,
    element: Stateful<Div>,
    activate: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let activate = std::rc::Rc::new(activate);
    let from_keyboard = activate.clone();
    let ring = focus_ring(theme);
    element
        .tab_index(0)
        .focus_visible(move |style| style.shadow(vec![ring]))
        .key_context(CHROME_CONTROL)
        .on_action(move |_: &Activate, window, cx| from_keyboard(window, cx))
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
            activate(window, cx)
        })
}

/// The one keyboard-focus ring: a 2px accent halo outside the control's own
/// corners. A shadow, never a border, so focus never moves layout.
pub(crate) fn focus_ring(theme: &Theme) -> gpui::BoxShadow {
    gpui::BoxShadow {
        color: theme.accent.into(),
        offset: gpui::point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(2.0),
        inset: false,
    }
}

/// A screen reader's press, as a view method, for a control that is not a
/// keyboard stop of its own (a tab row's close button: the row is the stop).
pub(crate) fn a11y_press<V: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl FnMut(Option<&gpui::accesskit::ActionData>, &mut Window, &mut App) + 'static {
    let activate = activation(cx, f);
    move |_, window, cx| activate(window, cx)
}

/// [`chrome_control`]'s activation as a view method, the way `cx.listener`
/// wraps pointer handlers.
pub(crate) fn activation<V: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let listener = cx.listener(move |view, _: &(), window, cx| f(view, window, cx));
    move |window, cx| listener(&(), window, cx)
}

// =============================================================================
// Space backdrop: multi-stop gradient + grain
// =============================================================================

/// The grain masks, one per backing scale, from `scripts/generate-grain.py`.
static GRAIN_1X: &[u8] = include_bytes!("../assets/grain.png");
static GRAIN_2X: &[u8] = include_bytes!("../assets/grain@2x.png");
static GRAIN_3X: &[u8] = include_bytes!("../assets/grain@3x.png");

const GRAIN_TILE_POINTS: f32 = 100.0;

/// Coverage of the tile grid, in tiles. GPUI has no repeating background, so
/// the layer is an explicit grid clipped by the parent's `overflow_hidden`.
/// 100-point tiles need far more of them than the old 256-point tile did:
/// this covers 600 points wide (the widest sidebar plus slack) and 2800 tall
/// (taller than any current display in points).
const GRAIN_COLS: usize = 6;
const GRAIN_ROWS: usize = 28;

thread_local! {
    /// Decode-once cache per scale (everything runs on the host UI thread;
    /// `Image` hashes by content id, so one instance per scale keeps GPUI's
    /// texture cache warm).
    static GRAIN_IMAGES: RefCell<[Option<Arc<Image>>; 3]> =
        const { RefCell::new([None, None, None]) };
}

thread_local! {
    /// This window's backing scale, recorded once per frame by the root
    /// render (the only place holding a `Window`). The backdrop is built deep
    /// inside sheet and picker renderers that take no `Window`, and threading
    /// one through every intermediate signature to answer "how many device
    /// pixels is a point" would be a lot of plumbing for a display constant.
    /// Single UI thread, written before anything reads it in the same frame.
    static SCALE_FACTOR: Cell<f32> = const { Cell::new(1.0) };
}

/// Record the backing scale for this frame. Call from the root render.
pub fn set_scale_factor(scale: f32) {
    SCALE_FACTOR.with(|s| s.set(scale));
}

fn scale_factor() -> f32 {
    SCALE_FACTOR.with(|s| s.get())
}

/// The mask matching the recorded scale, so one texel covers one device pixel.
/// Scales beyond 3x clamp to the 3x asset rather than falling back to 1x,
/// which would be the blurriest possible answer on the sharpest display.
fn grain_index(scale_factor: f32) -> usize {
    (scale_factor.round() as usize).clamp(1, 3) - 1
}

fn grain_image(scale_factor: f32) -> Arc<Image> {
    let index = grain_index(scale_factor);
    GRAIN_IMAGES.with(|slot| {
        slot.borrow_mut()[index]
            .get_or_insert_with(|| {
                let bytes = match index {
                    0 => GRAIN_1X,
                    1 => GRAIN_2X,
                    _ => GRAIN_3X,
                };
                Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()))
            })
            .clone()
    })
}

/// The full space surface: exact multi-stop vertical gradient (stacked
/// 2-stop segments — GPUI's `Background` holds at most two stops) with the
/// grain overlay on top. Fills its container; position it absolutely behind
/// the sidebar/frame content:
///
/// ```ignore
/// div().absolute().left_0().top_0().w(sidebar_width).h_full()
///     .overflow_hidden()
///     .child(space_backdrop(&theme))
/// ```
pub fn space_backdrop(theme: &Theme) -> Div {
    let mut backdrop = div().size_full().relative().child(
        div().absolute().inset_0().flex().flex_col().children(
            theme
                .sidebar_segments()
                .into_iter()
                // Weight each segment by its stop gap so dragged offsets
                // reshape the sidebar gradient live (flex_1 = grow 1, basis
                // 0; here the grow factor carries the weight).
                .map(|(segment, weight)| {
                    div()
                        .w_full()
                        .flex_grow(weight)
                        .flex_shrink(1.0)
                        .flex_basis(px(0.0))
                        .bg(segment)
                }),
        ),
    );
    if theme.grain > 0.0 {
        backdrop = backdrop.child(grain_overlay(theme));
    }
    backdrop
}

/// A space's fill inside a rounded shape (absolute, fills its parent).
///
/// GPUI's content masks are rectangles, so a rounded parent's
/// `overflow_hidden` does not round its children: a stack of square
/// gradient segments paints its corners past the parent's border. Here
/// every band is the whole rounded quad, clipped to its own strip
/// ([`Theme::fill_bands`]), so the corners are the quad's own, antialiased
/// exactly like the border drawn over them.
pub fn rounded_space_fill(theme: &Theme, radius: gpui::Pixels) -> impl IntoElement {
    let bands = theme.fill_bands();
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let height = bounds.size.height;
            for (t0, t1, fill) in &bands {
                let strip = gpui::Bounds::from_corners(
                    gpui::point(bounds.left(), bounds.top() + height * *t0),
                    gpui::point(bounds.right(), bounds.top() + height * *t1),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| {
                    window.paint_quad(gpui::quad(
                        bounds,
                        radius,
                        *fill,
                        px(0.0),
                        crate::ui_types::transparent_black(),
                        gpui::BorderStyle::default(),
                    ));
                });
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The grain layer alone (absolute, fills parent).
///
/// Each tile is drawn at exactly [`GRAIN_TILE_POINTS`] logical points using the
/// asset for this display's scale, so one texel is one device pixel and the
/// grain stays film-like instead of smearing into mush.
///
/// Layer opacity is `theme.grain` and nothing else: `A_MAX` is already baked
/// into the mask's alpha by the generator, so multiplying by another ceiling
/// here would double-apply it.
pub fn grain_overlay(theme: &Theme) -> Div {
    let image = grain_image(scale_factor());
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .opacity(theme.grain.clamp(0.0, 1.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .w(px(GRAIN_TILE_POINTS * GRAIN_COLS as f32))
                .children((0..GRAIN_COLS * GRAIN_ROWS).map({
                    let image = image.clone();
                    move |_| {
                        img(image.clone())
                            .size(px(GRAIN_TILE_POINTS))
                            .object_fit(ObjectFit::Fill)
                    }
                })),
        )
}

// =============================================================================
// Overlay / menu primitives
// =============================================================================

/// The glass recipe [`menu_surface`] paints, factored out so the worst-case
/// contrast test composites EXACTLY what the surface renders.
pub(crate) struct MenuGlass {
    /// Surface tint (source-over, on top of the graded blur).
    pub tint: Hsla,
    /// Saturation multiplier for the blurred backdrop.
    pub saturation: f32,
    /// Linear-space luminance range the blurred backdrop is compressed into.
    pub luma_min: f32,
    pub luma_max: f32,
    /// Inner top highlight (1px inset shadow) selling the glass edge.
    pub highlight: Hsla,
    /// The one 1px border: a light hairline on dark glass, the theme's
    /// border on milk glass (where white would vanish).
    pub hairline: Hsla,
}

impl MenuGlass {
    /// The material over a flat `backdrop`, which blurs to itself: the
    /// shader's grade (`fs_backdrop_blur`: saturation, then the luma range,
    /// in linear light) under the tint. Glass drawn as a plain fill (the site
    /// menu's beak over the top bar) reads as the panel beside it.
    pub(crate) fn over(&self, backdrop: Hsla) -> Hsla {
        use crate::oklch::{linear_to_srgb, srgb_to_linear};
        let bg = crate::ui_types::Rgba::from(backdrop);
        let lin = [bg.r, bg.g, bg.b].map(srgb_to_linear);
        let luma = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
        let target = self.luma_min + (self.luma_max - self.luma_min) * luma;
        let [r, g, b] = lin.map(|c| {
            let c = luma + (c - luma) * self.saturation;
            linear_to_srgb((if target < luma { c * target / luma.max(1e-4) } else { c + target - luma }).clamp(0.0, 1.0))
        });
        Hsla::from(crate::ui_types::Rgba { r, g, b, a: 1.0 }).blend(self.tint)
    }
}

/// The raised key on menu glass (`squircle::Raised`): an opaque, nearly
/// neutral body as light as the glass at its top and a step darker at its
/// foot, a light rim, a hairline and a tight shadow. On milk glass, a white key.
pub(crate) fn key_material(theme: &Theme) -> crate::squircle::Raised {
    let base = crate::oklch::Oklch::from_hsla(theme.palette_bg);
    let at = |l: f32| crate::oklch::Oklch { l, c: base.c.min(0.012), h_deg: base.h_deg }.to_hsla();
    let (black, white) = (crate::ui_types::black(), crate::ui_types::white());
    if crate::theme::relative_luminance(theme.palette_bg) >= 0.5 {
        let (ring, shadow) = (black.alpha(0.13), black.alpha(0.16));
        crate::squircle::Raised { top: at(0.995), bottom: at(0.94), ring, rim: white, shadow }
    } else {
        let (ring, rim, shadow) = (black.alpha(0.5), white.alpha(0.3), black.alpha(0.4));
        crate::squircle::Raised { top: at(base.l + 0.135), bottom: at(base.l + 0.04), ring, rim, shadow }
    }
}

/// Backdrop blur radius shared by every menu surface. 72pt is the
/// renderer's strongest blur on a Retina display (four kawase levels at the
/// widest sample spread, gpui_wgpu `backdrop_scratch`); at 40 the letterforms
/// of text behind a menu survived the blur.
pub(crate) const MENU_GLASS_BLUR: f32 = 72.0;
/// Linear-luminance clamp ranges used by the dark and light menu materials.
/// Theme resolution uses the dangerous pole of the matching range to derive
/// the single-knob palette curve's endpoint minimum.
pub(crate) const MENU_GLASS_LUMA_DARK: (f32, f32) = (0.015, 0.14);
pub(crate) const MENU_GLASS_LUMA_LIGHT: (f32, f32) = (0.50, 0.88);

/// How much of the backdrop the one glass material lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlassWeight {
    /// Menus, pickers and popovers.
    Regular,
    /// The command bar: a large panel over arbitrary page content, darker
    /// (or milkier) so nothing behind it resolves even at a glance.
    Dense,
}

/// Resolve the glass recipe for the theme's appearance (keyed off the
/// palette tint's luminance, as the old recipe was). Values are documented
/// on [`menu_surface`].
pub(crate) fn menu_glass(theme: &Theme, weight: GlassWeight) -> MenuGlass {
    // The tint alpha is theme-resolved (`Theme::palette_tint_alpha`): the
    // baseline recipe values (0.62 dark / 0.55 light) eased toward the fixed
    // endpoint derived from the one Glass knob. That endpoint incorporates
    // the contrast minimum at this shader's luma-clamped pole; there is no
    // live per-theme alpha clamp.
    let light = crate::theme::relative_luminance(theme.palette_bg) >= 0.5;
    let dense = weight == GlassWeight::Dense;
    let tint_alpha = if dense {
        (theme.palette_tint_alpha + 0.14).min(0.9)
    } else {
        theme.palette_tint_alpha
    };
    if light {
        MenuGlass {
            tint: theme.palette_bg.alpha(tint_alpha),
            saturation: 1.6,
            luma_min: if dense { 0.62 } else { MENU_GLASS_LUMA_LIGHT.0 },
            luma_max: MENU_GLASS_LUMA_LIGHT.1,
            highlight: crate::ui_types::hsla(0.0, 0.0, 1.0, 0.85),
            hairline: theme.border,
        }
    } else {
        MenuGlass {
            tint: theme.palette_bg.alpha(tint_alpha),
            saturation: 1.8,
            luma_min: MENU_GLASS_LUMA_DARK.0,
            luma_max: if dense { 0.08 } else { MENU_GLASS_LUMA_DARK.1 },
            highlight: crate::ui_types::hsla(0.0, 0.0, 1.0, 0.13),
            hairline: crate::ui_types::hsla(0.0, 0.0, 1.0, 0.10),
        }
    }
}

/// Placed just before a gpui-component `Input`, inside the element that sets
/// its text colour: paints the input's caret in that same ink.
///
/// The component paints its caret from one process-wide theme global, read
/// at paint time. Siblings paint in order, so this zero-size probe sets the
/// global from the inherited text style immediately before its own input
/// paints, and every input's caret matches the text it sits in, whatever
/// surface, window or theme it is on.
pub fn caret_follows_text() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |_, _, window, cx| {
            let ink = window.text_style().color;
            gpui_component::Theme::global_mut(cx).caret = ink;
        },
    )
    .absolute()
    .size_0()
}

/// The command bar's and History's search: the glyph centred on the rows'
/// leading slot and the text on their title edge ([`list_row`]'s inset,
/// padding, slot and gap), so field and list read as one column. The glyph
/// is drawn at the field's type size, not the rows'.
pub fn search_field(
    theme: &Theme,
    id: &'static str,
    input: &gpui::Entity<gpui_component::input::InputState>,
) -> impl IntoElement + use<> {
    div()
        .flex()
        .items_center()
        .h(px(FIELD_HEIGHT))
        .px(theme.space.md + theme.space.lg)
        .gap(theme.space.lg)
        .child(div().flex().flex_none().justify_center().w(px(LIST_ROW_SLOT))
            .child(crate::icons::icon(crate::icons::SEARCH, field_text(theme), theme.text_muted)))
        .child(
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .text_color(theme.text_primary)
                .child(caret_follows_text())
                .child(field_input(theme, input)),
        )
}

/// The hero field's height: the command bar's, History's and Landing's.
pub const FIELD_HEIGHT: f32 = 50.0;

/// The compact search inside a panel (the icon picker, the Library): a
/// quiet well at row height, its glyph and text at row size. Callers add
/// trailing controls.
pub fn compact_search_field(
    theme: &Theme,
    id: &'static str,
    input: &gpui::Entity<gpui_component::input::InputState>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(theme.space.md)
        .h(px(BUTTON_HEIGHT))
        .px(theme.space.md + theme.space.xs)
        .rounded(theme.radius.md)
        .bg(theme.input_bg)
        .overflow_hidden()
        .child(crate::icons::icon(crate::icons::SEARCH, px(MENU_ROW_TEXT), theme.text_muted))
        .child(
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .text_size(px(MENU_ROW_TEXT))
                .text_color(theme.text_primary)
                .child(caret_follows_text())
                .child(
                    gpui_component::input::Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .px_0()
                        .text_size(px(MENU_ROW_TEXT))
                        .w_full(),
                ),
        )
}

/// A chrome field's borderless editor at [`field_text`], the largest type in
/// its panel. The component's own padding and 14px type are overridden: the
/// caller places the text.
pub fn field_input(
    theme: &Theme,
    input: &gpui::Entity<gpui_component::input::InputState>,
) -> gpui_component::input::Input {
    gpui_component::input::Input::new(input)
        .appearance(false)
        .bordered(false)
        .focus_bordered(false)
        .px_0()
        .text_size(field_text(theme))
        .w_full()
}

/// What you type where you go: Landing's field, the command bar, History.
pub fn field_text(theme: &Theme) -> gpui::Pixels {
    (theme.text.palette_input * 1.25).into()
}

/// The command bar's and History's panel: menu glass at one measure, under
/// half the window, never cramped, never a banner.
pub(crate) fn list_panel(
    theme: &Theme,
    glass_slot: &crate::frame::overlay_glass::OverlayGlass,
) -> Div {
    dense_menu_surface(theme, glass_slot, theme.radius.panel.into())
        .w(gpui::relative(0.45))
        .min_w(px(500.0))
        .max_w(px(660.0))
}

/// A row's leading slot: its favicon or glyph.
pub(crate) const LIST_ROW_SLOT: f32 = 16.0;

/// One row of a chrome result list: the command bar's suggestions and
/// History's visits speak this one language. The armed row is the list's one
/// colour: a solid fill in the space's own colour ([`list_armed_fill`]), inset
/// from the panel edge; everything else stays quiet. Arming (keyboard, and the
/// pointer that moves over a row) is the caller's.
pub(crate) fn list_row(theme: &Theme, id: impl Into<SharedString>, armed: bool) -> Stateful<Div> {
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .items_center()
        .gap(theme.space.lg)
        // A capped list scrolls its rows; it never squeezes them.
        .flex_none()
        .h(px(MENU_ROW_HEIGHT))
        .mx(theme.space.md)
        .px(theme.space.lg)
        .rounded(theme.radius.md)
        .cursor_pointer()
        .text_size(px(MENU_ROW_TEXT))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if armed {
            crate::ui_types::white()
        } else {
            theme.text_secondary
        })
        .when(armed, |row| row.bg(list_armed_fill(theme)))
}

/// The armed row's fill: the space's accent as a solid plate under white
/// ink, on dark and milk glass alike (a near-neutral space's accent is its
/// ink, so its plate is ink-dark), chroma lifted within gamut and lightness
/// held where white reads (`the_armed_row_reads_in_every_preset`).
pub(crate) fn list_armed_fill(theme: &Theme) -> Hsla {
    use crate::oklch::{Oklch, gamut_max_chroma};
    const ARMED_L: f32 = 0.52;
    let accent = Oklch::from_hsla(theme.accent);
    let l = accent.l.min(ARMED_L);
    let c = (1.6 * accent.c).min(0.9 * gamut_max_chroma(l, accent.h_deg));
    Oklch { l, c, h_deg: accent.h_deg }.to_hsla()
}

/// Secondary ink on a row: muted, or the armed ink softened when the row is
/// armed (muted grey on a saturated fill reads as dirt).
pub(crate) fn list_row_quiet(theme: &Theme, armed: bool) -> Hsla {
    if armed {
        crate::ui_types::white().opacity(0.72)
    } else {
        theme.text_muted
    }
}

/// A row's leading slot: a glyph centred where a favicon would sit, so
/// every title in the list starts on one edge.
pub(crate) fn list_row_glyph(theme: &Theme, glyph: &'static str, armed: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(LIST_ROW_SLOT))
        .child(crate::icons::icon(glyph, px(LIST_ROW_SLOT), list_row_quiet(theme, armed)))
}

/// A row's title, with the typed query picked out where it occurs: the eye
/// lands on why this row matched. On the armed fill the whole title already
/// wears the armed ink, so the match is carried by weight alone.
pub(crate) fn list_row_title(theme: &Theme, text: &str, query: &str, armed: bool) -> Div {
    let text: SharedString = text.to_owned().into();
    let highlights = match_range(&text, query).map(|range| {
        (
            range,
            gpui::HighlightStyle {
                color: (!armed).then_some(theme.text_primary.into()),
                font_weight: Some(gpui::FontWeight::BOLD),
                ..Default::default()
            },
        )
    });
    div()
        .flex_none()
        // Room is left for the detail beside it, at any panel width.
        .max_w(gpui::relative(0.7))
        .min_w_0()
        .truncate()
        .child(gpui::StyledText::new(text).with_highlights(highlights))
}

/// The quiet text after a title or at a row's end: a host, a shortcut,
/// "Switch to Tab".
pub(crate) fn list_row_detail(theme: &Theme, text: impl Into<SharedString>, armed: bool) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(theme.text.sidebar_row)
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(list_row_quiet(theme, armed))
        .child(text.into())
}

/// Where `query` first occurs in `text`, ignoring case. `None` when it does
/// not, or when lowercasing moved byte offsets (a highlight must land on the
/// characters it names, or not at all).
fn match_range(text: &str, query: &str) -> Option<std::ops::Range<usize>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return None;
    }
    let start = lower.find(&query)?;
    let end = start + query.len();
    (text.is_char_boundary(start) && text.is_char_boundary(end)).then_some(start..end)
}

/// The floating-panel plate every transient surface shares — glass done the
/// way native materials actually do it, not the way CSS tutorials do.
///
/// Why the first recipe failed: a 0.32-0.45α tint source-over a plain blur
/// means the BACKDROP owns the surface's luminance — over a white page a
/// dark menu washed out to illegible gray mush. Native materials never let
/// that happen:
///
///
/// The fork's `backdrop_luminance(min, max)` knob is that middle step:
/// blurred linear-space luma is remapped into `[min, max]` (down = exposure
/// scale so hue survives; up = additive lift so black can rise), then the
/// tint composites source-over on top.
///
/// The recipe (guarantees text_primary ≥ 4.5:1 on the composite in the
/// worst case — see `menu_glass_survives_hostile_backdrops`). The tint
/// alphas below are the BASELINE values; the actual alpha ships as
/// `Theme::palette_tint_alpha` — the baseline eased toward the fixed
/// pole-tested endpoint by the one Glass knob:
/// - **dark**: graphite `palette_bg` tint @ **0.74α**, blur **72px**,
///   saturation **1.8**, luma range **[0.015, 0.14]** (linear) — a white
///   page shows through as a dim glow, a black page floors just above
///   pitch (macOS dark materials never hit true black).
/// - **light**: tint @ **0.70α**, saturation **1.6**, luma range
///   **[0.50, 0.88]** — a black page shows through as a grey wash and a
///   white page never reads as bare white.
/// - edge grammar: hairline `theme.border` ring, **1px inner top highlight**
///   (inset white shadow — 0.13α dark / 0.85α light), and the two-layer
///   panel elevation ([`Theme::panel_shadow`]). Inset shadows paint after
///   the tint, so the highlight sits on the finished material.
///
/// Hover/selection fills on this surface (menu rows' `surface_hover`, tiles'
/// [`favorite_tile_style`] inks) oppose `palette_bg`'s luminance; the luma
/// clamp is what makes that sound — the surface now provably stays on
/// `palette_bg`'s side of mid-gray over any page, where before a white page
/// could flip the surface light while the inks still assumed dark.
///
/// Every glass panel carries its native-backdrop probe
/// ([`crate::frame::overlay_glass::panel_probe`]), placed here so no panel
/// can lack one: GPUI's blur samples only GPUI's own pixels, and without the
/// probe the web page behind a panel showed through crisp. `radius` rounds
/// both the panel and the probe, so they cannot disagree. Callers position
/// it, then may tune `.overflow_hidden()` and their padding.
pub(crate) fn menu_surface(
    theme: &Theme,
    glass_slot: &crate::frame::overlay_glass::OverlayGlass,
    radius: Pixels,
) -> Div {
    glass_surface(theme, GlassWeight::Regular, glass_slot, radius)
}

/// [`menu_surface`] at [`GlassWeight::Dense`]: the same material, letting
/// less of the backdrop through.
pub(crate) fn dense_menu_surface(
    theme: &Theme,
    glass_slot: &crate::frame::overlay_glass::OverlayGlass,
    radius: Pixels,
) -> Div {
    glass_surface(theme, GlassWeight::Dense, glass_slot, radius)
}

fn glass_surface(
    theme: &Theme,
    weight: GlassWeight,
    glass_slot: &crate::frame::overlay_glass::OverlayGlass,
    radius: Pixels,
) -> Div {
    let glass = menu_glass(theme, weight);
    panel_edge(theme, &glass, radius)
        .bg(glass.tint)
        .backdrop_blur(px(MENU_GLASS_BLUR))
        .backdrop_saturation(glass.saturation)
        .backdrop_luminance(glass.luma_min, glass.luma_max)
        .child(crate::frame::overlay_glass::panel_probe(
            glass_slot.clone(),
            radius,
        ))
}

/// An OPAQUE card with the glass panels' edge: for a card that sits on the
/// native page, where a translucent tint would let the page bleed through
/// its copy.
pub(crate) fn card_surface(theme: &Theme, radius: Pixels) -> Div {
    panel_edge(theme, &menu_glass(theme, GlassWeight::Regular), radius).bg(theme.palette_bg)
}

/// The floating-panel edge grammar: hairline ring, 1px inner top highlight
/// and the two-layer panel elevation.
fn panel_edge(theme: &Theme, glass: &MenuGlass, radius: Pixels) -> Div {
    let mut shadows = theme.panel_shadow();
    shadows.push(crate::ui_types::BoxShadow {
        color: glass.highlight,
        offset: crate::ui_types::point(crate::ui_types::px(0.0), crate::ui_types::px(1.0)),
        blur_radius: crate::ui_types::px(0.0),
        spread_radius: crate::ui_types::px(0.0),
        inset: true,
    });
    div()
        .rounded(radius)
        .border_1()
        .border_color(glass.hairline)
        .shadow(crate::ui_types::gpui_shadows(shadows))
}

/// Which edge a menu or panel grows from: the side of its anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelAnchor {
    /// Hangs below its trigger (a top-bar menu): arrives travelling down.
    Above,
    /// Stands above its trigger, or floats (a palette): arrives rising.
    Below,
}

/// Wear a menu or panel's entry and exit (docs/motion.md): opacity with
/// [`anim::PANEL_RISE`] of travel away from `anchor`, eased in over
/// [`anim::PANEL_ENTER_MS`] and back out, faster, over
/// [`anim::PANEL_EXIT_MS`]. The owner holds the [`anim::Presence`], mounts
/// the panel while [`anim::Presence::is_mounted`], and keys input on
/// [`anim::Presence::is_open`], so an exiting panel never takes a click.
/// Native glass stays through the exit: the captured page under the fading
/// panel is what keeps the fade seamless. The travel is the panel's margins: apply this last.
///
/// [`anim::PANEL_RISE`]: crate::frame::anim::PANEL_RISE
/// [`anim::PANEL_ENTER_MS`]: crate::frame::anim::PANEL_ENTER_MS
/// [`anim::PANEL_EXIT_MS`]: crate::frame::anim::PANEL_EXIT_MS
/// [`anim::Presence`]: crate::frame::anim::Presence
/// [`anim::Presence::is_mounted`]: crate::frame::anim::Presence::is_mounted
/// [`anim::Presence::is_open`]: crate::frame::anim::Presence::is_open
pub(crate) fn presented<E: Styled>(
    panel: E,
    presence: &crate::frame::anim::Presence,
    anchor: PanelAnchor,
) -> E {
    arriving(panel, presence.visibility(), anchor)
}

/// [`presented`] at `visibility` (0..=1): for a surface whose presence is
/// another authority's fact, a page card the host shows and removes, that
/// arrives on the house motion from when it first appeared.
pub(crate) fn arriving<E: Styled>(panel: E, visibility: f32, anchor: PanelAnchor) -> E {
    let toward_anchor = match anchor {
        PanelAnchor::Above => -1.0,
        PanelAnchor::Below => 1.0,
    };
    let travel = crate::frame::anim::PANEL_RISE * (1.0 - visibility) * toward_anchor;
    // Margins, so it composes with an absolute panel's own inset: the top
    // one moves a panel placed by its `top`, the bottom one a panel placed
    // by its `bottom` (the theme picker), and neither leaves a hole in a
    // flow layout's siblings above it.
    panel.mt(px(travel)).mb(px(-travel)).opacity(visibility)
}

/// The transparent full-window click-catcher behind transient UI: callers
/// attach their own dismiss listener(s) and the panel as a child (with the
/// panel stopping propagation so inside-clicks don't dismiss).
pub fn dismiss_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).absolute().inset_0()
}

/// [`dismiss_backdrop`] with one dismiss handler wired to BOTH mouse buttons
/// (the context-menu grammar: any outside click, left or right, closes).
pub fn dismiss_backdrop_on(
    id: impl Into<ElementId>,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_dismiss = std::rc::Rc::new(on_dismiss);
    let on_right = on_dismiss.clone();
    dismiss_backdrop(id)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            on_dismiss(event, window, cx)
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            on_right(event, window, cx)
        })
}

/// The ONE row height every menu and result list uses (the command bar,
/// History, the profile and filter menus): one step up from a sidebar row
/// (28pt, 12pt), comfortable but tight. Buttons and fields in a panel stand at
/// the same height ([`BUTTON_HEIGHT`]).
pub const MENU_ROW_HEIGHT: f32 = 34.0;

/// Every button and compact field: a row's height, so a form's fields, its
/// buttons and the menus around them share one measure.
pub const BUTTON_HEIGHT: f32 = MENU_ROW_HEIGHT;

/// Menu row label size, a step up from `text.sidebar_row` (12px): the menu is a
/// focal surface, not chrome furniture, and 13px reads confident at this row
/// height.
pub const MENU_ROW_TEXT: f32 = 13.0;

/// Hover dwell before a tooltip appears.
const TOOLTIP_DELAY: Duration = Duration::from_millis(450);

/// Name `element` on a hover dwell. Built on CORE gpui's `.tooltip()` —
/// that machinery lives in `Window` itself, so it works in the embedded
/// window. gpui_component's `Tooltip` does NOT: it registers with `Root`'s
/// per-window `TooltipOverlay`, and Tangent windows never mount `Root`
/// (docs/idioms.md, "The gpui-component contract").
pub(crate) fn with_tooltip(element: Stateful<Div>, label: impl Into<SharedString>, theme: &Theme) -> Stateful<Div> {
    let label = label.into();
    let theme = theme.clone();
    element.tooltip_show_delay(TOOLTIP_DELAY).tooltip(move |_, cx| {
        cx.new(|_| TooltipLabel { label: label.clone(), theme: theme.clone() }).into()
    })
}

struct TooltipLabel {
    label: SharedString,
    theme: Theme,
}

impl Render for TooltipLabel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Outer padding offsets the pill from the cursor anchor gpui uses.
        div()
            .id("tooltip")
            .role(gpui::Role::Tooltip)
            .aria_label(self.label.clone())
            .pl(px(6.0))
            .pt(px(12.0))
            .child(tooltip_pill(&self.theme).child(self.label.clone()))
    }
}

/// The one tooltip look, a hover's name for what is under it: an opaque
/// card at caption scale. [`with_tooltip`] shows it on a dwell; the space
/// rail shows it over a dot.
pub(crate) fn tooltip_pill(theme: &Theme) -> Div {
    card_surface(theme, theme.radius.sm.into())
        .px(theme.space.md)
        .py(px(3.0))
        .text_size(theme.text.url_text)
        .text_color(theme.text_secondary)
}

/// A count or label on an extension's corner (the top bar's buttons, the
/// site menu's keys): one size wherever the same extension shows it.
pub(crate) fn badge(theme: &Theme, label: impl Into<SharedString>) -> Div {
    const SIZE: f32 = 14.0;
    const TEXT: f32 = 9.0;
    div()
        .absolute()
        .min_w(px(SIZE))
        .h(px(SIZE))
        .px(theme.space.xs)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.badge_bg)
        .text_size(px(TEXT))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.badge_text)
        .child(label.into())
}

/// Transient feedback ("Copied", a host notice): one glass pill at row
/// height, an info glyph and the message. Only for a notice that passes on
/// its own; the window has one native glass slot and the last probe
/// recorded wins, so a glass notice that stands would strip the blur from
/// every panel opened while it is up. A notice that stays is
/// [`pinned_notice_pill`].
pub(crate) fn notice_pill(
    theme: &Theme,
    glass_slot: &crate::frame::overlay_glass::OverlayGlass,
    message: impl Into<SharedString>,
) -> Div {
    notice_body(menu_surface(theme, glass_slot, theme.radius.full.into()), theme, message)
}

/// A [`notice_pill`] that stays until clicked (a profile rebind): opaque,
/// so it never takes the glass slot, and plated under `group` so it answers
/// hover and press. The caller attaches the click.
pub(crate) fn pinned_notice_pill(theme: &Theme, group: &'static str, message: impl Into<SharedString>) -> Div {
    let surface = card_surface(theme, theme.radius.full.into())
        .relative()
        .group(group)
        .cursor_pointer()
        .child(crate::squircle::state_plate(group, theme.radius.full.into(), None, Some(theme.surface_hover)));
    notice_body(surface, theme, message)
}

fn notice_body(surface: Div, theme: &Theme, message: impl Into<SharedString>) -> Div {
    surface
        .h(px(MENU_ROW_HEIGHT))
        .px(theme.space.lg + theme.space.xs)
        .flex()
        .items_center()
        .gap(theme.space.sm)
        .text_size(px(MENU_ROW_TEXT))
        .text_color(theme.text_primary)
        .child(crate::icons::icon(crate::icons::INFO, px(MENU_ROW_TEXT), theme.text_secondary))
        .child(message.into())
}

/// The one rule between a panel's parts: a hairline in the glass's own
/// edge ink.
pub(crate) fn divider(theme: &Theme) -> Div {
    div().flex_none().h(px(1.0)).bg(menu_glass(theme, GlassWeight::Regular).hairline)
}

/// The one switch: its knob sits at `knob` (0 off ..= 1 on), so a caller
/// can carry it across; the track lights once the knob is past halfway, in
/// the space's accent hue at one lightness and a fixed share of the gamut,
/// so it holds a white knob on every theme (an achromatic accent lights
/// blue).
pub(crate) fn switch(knob: f32, theme: &Theme) -> Div {
    const W: f32 = 30.0;
    const H: f32 = 18.0;
    const KNOB: f32 = 14.0;
    let lit = {
        let accent = crate::oklch::Oklch::from_hsla(theme.accent);
        let h_deg = if accent.c < 0.03 { 250.0 } else { accent.h_deg };
        let c = 0.85 * crate::oklch::gamut_max_chroma(0.62, h_deg);
        crate::oklch::Oklch { l: 0.62, c, h_deg }.to_hsla()
    };
    let off = favorite_tile_style(theme, theme.palette_bg, &[]).fill_hover;
    div()
        .relative()
        .flex_none()
        .w(px(W))
        .h(px(H))
        .rounded_full()
        .bg(if knob >= 0.5 { lit } else { off })
        .child(
            div()
                .absolute()
                .top(px((H - KNOB) / 2.0))
                .left(px(2.0 + knob * (W - KNOB - 4.0)))
                .size(px(KNOB))
                .rounded_full()
                .bg(crate::ui_types::white())
                .shadow(vec![gpui::BoxShadow {
                    color: crate::ui_types::hsla(0.0, 0.0, 0.0, 0.25).into(),
                    offset: gpui::point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                    inset: false,
                }]),
        )
}

// =============================================================================
// Rows, buttons, headers
// =============================================================================

/// (fill, edge, ink). A disabled primary is not a grey slab: it is the
/// quiet field language, a hairline and muted ink, and fills in with the
/// accent once it can act. The edge exists in both states, so enabling it
/// never moves layout.
fn primary_button_colors(theme: &Theme, enabled: bool) -> (Hsla, Hsla, Hsla) {
    if enabled {
        (theme.accent, theme.accent, theme.on_accent)
    } else {
        (crate::ui_types::transparent_black(), theme.border, theme.text_disabled)
    }
}

/// The app-wide primary-button treatment. Disabled primaries are an outline
/// with muted ink, cursor-default, and carry no hover/pressed state; enabled
/// primaries keep the space accent and its resolved contrast ink.
///
/// Geometry stays composable so full-width FTUX buttons and compact dialog
/// buttons cannot fork the state treatment just to use different padding.
pub fn primary_button(id: impl Into<ElementId>, theme: &Theme, enabled: bool) -> Stateful<Div> {
    let (fill, edge, ink) = primary_button_colors(theme, enabled);
    let button = div()
        .id(id)
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(theme.space.lg)
        .rounded(theme.radius.md)
        .bg(fill)
        .border_1()
        .border_color(edge)
        .text_color(ink)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center();
    if enabled {
        button
            .cursor_pointer()
            .hover(|style| style.bg(theme.accent_hover).border_color(theme.accent_hover))
    } else {
        button
    }
}

/// The button beside a primary (Cancel, Not now): the quiet fill on a
/// hairline, pressing like every plate. Same height and corner as
/// [`primary_button`]; `enabled` false mutes it and drops the plate.
pub fn secondary_button(id: impl Into<ElementId>, theme: &Theme, enabled: bool) -> Stateful<Div> {
    const GROUP: &str = "secondary-button";
    div()
        .id(id)
        .group(GROUP)
        .relative()
        .flex_none()
        .h(px(BUTTON_HEIGHT))
        .px(theme.space.lg)
        .rounded(theme.radius.md)
        .border_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_center()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(if enabled { theme.text_primary } else { theme.text_disabled })
        .when(enabled, |button| {
            button.cursor_pointer().child(crate::squircle::state_plate(
                GROUP,
                theme.radius.md.into(),
                Some(theme.surface_hover),
                Some(theme.surface_active),
            ))
        })
}

/// The one group name every sidebar row carries. Rows used to set their own
/// per-caller groups ("saved-row", "tab-row"); the squircle hover plate below
/// keys off the row's group, so the name is unified here and callers' hover
/// controls reference it too. One shared name is safe — groups resolve on a
/// paint-time stack, so each row's `group_hover` binds to that row alone.
pub const SIDEBAR_ROW_GROUP: &str = "sidebar-row";

/// Base sidebar row (tabs, folders, actions): fixed height, token hover /
/// selected treatment. Caller adds content (favicon, title, close button)
/// and listeners. The fill is one squircle [`crate::squircle::state_plate`]
/// painted behind the caller's children, keyed the same selected or not,
/// so a press that selects the row (tabs select on mouse-down) carries
/// through the swap and settles into the selected fill.
pub fn sidebar_row(id: impl Into<ElementId>, theme: &Theme, selected: bool) -> Stateful<Div> {
    let mut row = div()
        .id(id)
        .group(SIDEBAR_ROW_GROUP)
        .flex()
        .items_center()
        // No w_full: the parent columns' cross-axis stretch sizes the row
        // margin-aware (100% + mx would overflow the column).
        .h(theme.metrics.sidebar_row_height)
        // The plate edges sit on the shared sidebar gutter line
        // ([`sidebar_gutter_inset`]); the inner padding tops the content
        // back up to the column's md inset, so row text/favicons share one
        // vertical axis with the space-header content.
        .mx(sidebar_gutter_inset(theme))
        .px(theme.space.md - sidebar_gutter_inset(theme).into())
        .rounded(theme.radius.md)
        .text_size(theme.text.sidebar_row)
        .cursor_pointer();
    // No held pressed fill: mouse-up isn't guaranteed to reach GPUI through
    // the host forwarding, so a held press could stick (clicking several rows
    // looked like multi-select). The plate's press is a self-ending impulse,
    // and `selected` (the active tab) is the sole persistent indicator.
    let (rest, hover, ink) = if selected {
        let fill = Some(theme.surface_active);
        (fill, fill, InkRole::RowTitleActive)
    } else {
        (None, Some(theme.surface_hover), InkRole::RowTitleInactive)
    };
    row = row.text_color(theme.ink(ink)).child(crate::squircle::state_plate(
        SIDEBAR_ROW_GROUP,
        theme.radius.md.into(),
        rest,
        hover,
    ));
    row
}

/// Leading 16x16 favicon slot for tab rows and pinned tiles: an animated
/// loader while the tab is loading, otherwise the resolved favicon bitmap or
/// a muted globe placeholder. Loading wins over a cached favicon so reloads
/// have the same clear feedback as first navigations. The caller resolves the
/// image (bitmaps, not URLs — the embedded GPUI app cannot fetch HTTP
/// favicons; see patches/favicons.md) and supplies a stable per-tab
/// `loader_id` so the spin animation tracks each tab independently.
///
/// `gutter`: rows want the favicon to carry its own right margin toward the
/// label; the pinned TILE centers the favicon in a 34px square, where that
/// margin shoved it visibly left of center.
#[derive(IntoElement)]
pub struct FaviconSlot {
    theme: Theme,
    loader_id: ElementId,
    image: Option<Arc<Image>>,
    loading: bool,
    gutter: bool,
    size: Pixels,
}

impl FaviconSlot {
    pub fn new(theme: &Theme, loader_id: impl Into<ElementId>) -> Self {
        Self {
            theme: theme.clone(),
            loader_id: loader_id.into(),
            image: None,
            loading: false,
            gutter: false,
            size: px(16.0),
        }
    }

    /// 16px unless a list row asks for its [`LIST_ROW_SLOT`].
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// The resolved favicon bitmap (callers keep their own decode cache);
    /// `None` renders the globe placeholder.
    pub fn image(mut self, image: Option<crate::state::Png>) -> Self {
        self.image = image.as_ref().map(crate::ui_types::gpui_image);
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn gutter(mut self, gutter: bool) -> Self {
        self.gutter = gutter;
        self
    }

    /// A live tab's row slot.
    pub fn for_tab(theme: &Theme, tab: &crate::state::Tab) -> Self {
        Self::new(
            theme,
            ElementId::Name(format!("favicon-loader-{}", tab.key.uuid()).into()),
        )
        .image(tab.favicon_png.clone())
        .loading(tab.is_loading)
        .gutter(true)
    }
}

impl RenderOnce for FaviconSlot {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let FaviconSlot {
            theme,
            loader_id,
            image,
            loading,
            gutter,
            size,
        } = self;
        let slot = div()
            .flex()
            .items_center()
            .justify_center()
            .size(size)
            .when(gutter, |slot| slot.mr(theme.space.md));

        if loading {
            return slot
                .child(
                    crate::icons::icon(crate::icons::LOADER, px(15.0), theme.accent)
                        .with_animation(
                            loader_id,
                            Animation::new(Duration::from_millis(crate::frame::anim::SPIN_MS))
                                .repeat(),
                            |icon, delta| {
                                icon.with_transformation(Transformation::rotate(percentage(delta)))
                            },
                        ),
                )
                .into_any_element();
        }
        if let Some(image) = image {
            return slot
                .child(img(image).size(size).rounded(theme.radius.xs))
                .into_any_element();
        }
        slot.child(crate::icons::icon(
            crate::icons::GLOBE,
            px(14.0),
            theme.text_muted,
        ))
        .into_any_element()
    }
}

/// The one small control on a row or a card (close, remove, mark read,
/// find's steps): one glyph over a hover plate that presses, the glyph
/// brightening under the pointer.
pub fn row_control(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon_name: &'static str,
    ink: Hsla,
) -> Stateful<Div> {
    const GROUP: &str = "row-control";
    div()
        .id(id)
        .group(GROUP)
        .size(px(ROW_CONTROL_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .relative()
        .cursor_pointer()
        .child(crate::squircle::hover_plate(GROUP, theme.radius.sm.into(), Some(theme.surface_hover), None))
        .child(
            crate::icons::icon(icon_name, px(MENU_ROW_TEXT), ink)
                .group_hover(GROUP, |style| style.text_color(theme.text_primary)),
        )
}

/// A [`row_control`]'s square: a sidebar row's trailing slot holds one.
pub const ROW_CONTROL_SIZE: f32 = 18.0;

/// A square 28px icon button inked from the URL strip's resolved contrast colors
/// (so glyphs stay legible on light page-colored strips). P0-2.
///
/// A press shows in the same frame as the mouse-down, on the hover plate.
/// `motion` is the glyph's own gesture: back and forward lean the way they
/// go while held, reload twirls.
pub fn icon_button_ink(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon_name: &'static str,
    theme: &Theme,
    enabled: bool,
    ink: crate::theme::StripInk,
    motion: Option<Transformation>,
) -> Stateful<Div> {
    // One shared group name is safe: groups push/pop on a paint-time stack, so
    // each button's icon resolves group_hover to its own button.
    let group = "icon-btn";
    // Available navigation is deliberately stronger than surrounding strip
    // furniture; unavailable navigation recedes enough to read inert at a
    // glance on both light and dark page-derived strip colors.
    let color = if enabled {
        ink.text.alpha(0.78)
    } else {
        ink.muted.alpha(0.28)
    };
    let mut glyph = crate::icons::icon(icon_name, px(16.0), color);
    if enabled {
        glyph = glyph.group_hover(group, move |style| style.text_color(ink.text));
    }
    if let Some(motion) = motion {
        glyph = glyph.with_transformation(motion);
    }
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_disabled(!enabled)
        .group(group)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.0))
        .rounded(theme.radius.sm)
        .when(enabled, |button| {
            button.cursor_pointer().child(crate::squircle::hover_plate(
                group,
                theme.radius.sm.into(),
                Some(ink.hover_fill),
                None,
            ))
        })
        .child(glyph)
}

/// The one section header (the site menu's sections, History's and the
/// Library's days, the sidebar's lists, the theme picker's controls): row
/// size, semibold, muted, in sentence case, so it names its rows without
/// out-shouting them. No inset: its left edge is its content's.
pub fn section_header(theme: &Theme, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(16.0))
        .text_size(theme.text.sidebar_row)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(div().min_w_0().truncate().child(label.into()))
}

// =============================================================================
// Tab drag-reorder
// =============================================================================

/// The ghost that trails the pointer during an active tab drag: a
/// full-width clone of the sidebar row, pinned to the sidebar's x and
/// riding the cursor's y — so a drag reads as carrying the row itself.
/// Over the Favorites zone (`tile_ness` → 1) it morphs into the favicon
/// tile it would become when pinned.
#[derive(IntoElement)]
pub struct DragGhost {
    theme: Theme,
    title: SharedString,
    favicon: Option<Arc<Image>>,
    tile_ness: f32,
    lift: f32,
    position: Point<Pixels>,
    sidebar_width: Pixels,
}

/// How much larger a fully lifted ghost is than the row it lifted off.
const DRAG_LIFT_SCALE: f32 = 0.02;

impl DragGhost {
    pub fn new(
        theme: &Theme,
        title: impl Into<SharedString>,
        position: Point<Pixels>,
        sidebar_width: Pixels,
    ) -> Self {
        Self {
            theme: theme.clone(),
            title: title.into(),
            favicon: None,
            tile_ness: 0.0,
            lift: 1.0,
            position,
            sidebar_width,
        }
    }

    /// The dragged tab's favicon bitmap; `None` renders the globe fallback.
    pub fn favicon(mut self, favicon: Option<crate::state::Png>) -> Self {
        self.favicon = favicon.as_ref().map(crate::ui_types::gpui_image);
        self
    }

    /// 0 = sidebar row form, 1 = Favorites tile form; geometry interpolates.
    pub fn tile_ness(mut self, tile_ness: f32) -> Self {
        self.tile_ness = tile_ness;
        self
    }

    /// 0 = lying exactly on the row it came from, 1 (the default) = picked
    /// up: [`DRAG_LIFT_SCALE`] larger about its own centre, with the page
    /// card's elevation.
    pub fn lift(mut self, lift: f32) -> Self {
        self.lift = lift;
        self
    }
}

impl RenderOnce for DragGhost {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let DragGhost {
            theme,
            title,
            favicon,
            tile_ness,
            lift,
            position,
            sidebar_width,
        } = self;
        let k = tile_ness.clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * k;
        let row_h = f32::from(theme.metrics.sidebar_row_height);
        // The row form lies exactly over the row plates: the column's md pad
        // plus the shared gutter, content back on the md axis.
        let inset = f32::from(theme.space.md + sidebar_gutter_inset(&theme).into());
        let pad = f32::from(theme.space.md - sidebar_gutter_inset(&theme).into());
        let row_w = f32::from(sidebar_width) - 2.0 * inset;
        // Geometry interpolates row -> the Favorites tile it would become:
        // the tile's face size and radius, centred on the cursor. The
        // favicon is the shared element carrying continuity.
        let (tile_w, tile_h) = (FAVORITE_TILE_MIN_WIDTH, FAVORITE_TILE_HEIGHT);
        let lift = lift.clamp(0.0, 1.0);
        let scale = 1.0 + DRAG_LIFT_SCALE * lift;
        let (rest_w, rest_h) = (lerp(row_w, tile_w), lerp(row_h, tile_h));
        let (w, h) = (rest_w * scale, rest_h * scale);
        let px_x = f32::from(position.x);
        let px_y = f32::from(position.y);
        let left = lerp(inset, px_x - tile_w / 2.0) - (w - rest_w) / 2.0;
        let top = lerp(px_y - row_h / 2.0, px_y - tile_h / 2.0) - (h - rest_h) / 2.0;
        let radius = lerp(f32::from(theme.radius.sm), FAVORITE_TILE_RADIUS);
        // Title fades out over the first 40% of the morph (tile has no label).
        let title_op = (1.0 - k / 0.4).clamp(0.0, 1.0);
        // The plate grows about its centre while its content stays put.
        let edge_pad = pad + (w - rest_w) / 2.0;
        // Favicon leaves its row seat and travels to dead center as it tiles.
        let fav_ml = lerp(0.0, (w - 16.0) / 2.0 - edge_pad);

        // A lifted object: the floating panels' opaque plate, so the rows it
        // passes over never show through it, and the page card's elevation,
        // arriving as it lifts.
        let mut shadow = theme.island_shadow();
        for layer in &mut shadow {
            layer.color = layer.color.alpha(layer.color.a * lift);
        }
        let mut ghost = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .px(px(edge_pad))
            .rounded(px(radius))
            .bg(theme.palette_bg)
            .border_1()
            .border_color(theme.border)
            .shadow(crate::ui_types::gpui_shadows(shadow))
            .text_size(theme.text.sidebar_row)
            .text_color(theme.text_primary)
            .overflow_hidden();
        // Favicon (or globe fallback) — the one element both forms share.
        ghost = ghost.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .ml(px(fav_ml))
                .mr(px(lerp(pad, 0.0)))
                .child(if let Some(image) = favicon {
                    img(image)
                        .size(px(16.0))
                        .rounded(theme.radius.xs)
                        .into_any_element()
                } else {
                    crate::icons::icon(crate::icons::GLOBE, px(14.0), theme.text_muted)
                        .into_any_element()
                }),
        );
        if title_op > 0.0 {
            ghost = ghost.child(
                div().flex_1().min_w_0().truncate().opacity(title_op).child(title),
            );
        }
        ghost
    }
}

// =============================================================================
// Favorites tiles
// =============================================================================

/// Minimum comfortable width of one favorites-grid cell — the tile face plus
/// the ring wrapper's chrome. Drives how many columns a sidebar width can
/// carry (see [`favorites_grid_rows`]). At the resize range (160..=420 px
/// sidebar, 24 px of card padding) this yields 2 columns at the narrow stop,
/// 3 at the default 200 px, and hits the 5-column ceiling near 380 px.
pub const FAVORITE_TILE_MIN_WIDTH: f32 = 54.0;

/// Fixed tile-face height: tiles stretch horizontally to fill their row but
/// keep a constant, roughly 4:3-at-minimum-width silhouette vertically.
pub const FAVORITE_TILE_HEIGHT: f32 = 40.0;

/// Tile face corner radius — generous relative to the 40 px face for the
/// Apple-continuous-corner feel, but well under half the height so the tile
/// still reads as a rounded rectangle, not a pill (GPUI corners are circular;
/// this is as squircle as tasteful radius allows).
pub const FAVORITE_TILE_RADIUS: f32 = 9.0;
/// The favicon-identity stroke inside every tinted favorite tile. It is
/// deliberately finer than the active ring, which remains a separate state.
pub const FAVORITE_TILE_BORDER_WIDTH: f32 = 1.25;

/// Active-ring geometry: the ring is OUTSET from the tile face — a clear gap,
/// then the stroke — with a concentric outer radius (face + gap + stroke) so
/// the ring's curve tracks the tile's.
pub const FAVORITE_RING_GAP: f32 = 1.5;
pub const FAVORITE_RING_WIDTH: f32 = 1.5;
pub const FAVORITE_RING_RADIUS: f32 =
    FAVORITE_TILE_RADIUS + FAVORITE_RING_GAP + FAVORITE_RING_WIDTH;
/// One Favorites cell: the tile face inside its ring chrome.
pub const FAVORITE_CELL_HEIGHT: f32 =
    FAVORITE_TILE_HEIGHT + 2.0 * (FAVORITE_RING_GAP + FAVORITE_RING_WIDTH);

/// The Favorites grid's width in a `sidebar_width` sidebar: the column's md
/// inset and the shared gutter off each side, so cell edges sit on the
/// gutter line the row plates use.
pub fn favorites_grid_width(theme: &Theme, sidebar_width: Pixels) -> f32 {
    f32::from(sidebar_width) - 2.0 * f32::from(theme.space.md + sidebar_gutter_inset(theme).into())
}

/// THE sidebar gutter: the one horizontal inset from the sidebar column's
/// content edge to every painted plate edge — the favorites grid's cell
/// edges (its inner padding, where the active tile's ring strokes), the
/// space-header hover plate, the saved/tab/New Tab/reading-list row hover
/// plates ([`sidebar_row`] applies it as `mx`), the split-pair plate, and
/// the divider hairline. Any sidebar surface that paints a plate routes
/// through this helper instead of restating a number, so the left/right
/// alignment line is a single fact.
pub fn sidebar_gutter_inset(theme: &Theme) -> Pixels {
    theme.space.xs.into()
}

pub fn favorites_grid_rows(count: usize, available_width: f32, gap: f32) -> Vec<usize> {
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![1];
    }
    let per_column = FAVORITE_TILE_MIN_WIDTH + gap;
    // Negative/zero widths (mid-collapse animation) cast to 0 and clamp to 2.
    let fit = ((available_width + gap).max(0.0) / per_column).floor() as usize;
    let columns = fit.clamp(2, 5).min(count);
    let rows = count.div_ceil(columns);
    let base = count / rows;
    let extra = count % rows;
    (0..rows)
        .map(|row| base + usize::from(row < extra))
        .collect()
}

/// Adaptive favorites-tile colors, resolved against the ACTUAL surface under
/// the grid (any space gradient, light or dark). See [`favorite_tile_style`].
/// NOTE: color-derivation math of this shape may belong in theme.rs
/// eventually; it lives here because components.rs is the shared-component
/// home and theme.rs is owned elsewhere right now.
pub struct FavoriteTileStyle {
    /// Tile plate at rest: the NEUTRAL overlay, identical across the grid.
    pub fill: Hsla,
    /// Tile plate under the pointer (neutral, one legible alpha step up).
    pub fill_hover: Hsla,
    /// The ACTIVE tile's plate: the favicon wash — the only tinted fill,
    /// matching the outline rule (identity color marks the active tile).
    pub fill_active: Hsla,
    /// Strong favicon colors for the ACTIVE tile's multi-stop outline (the
    /// only outline a tile ever wears — inactive tiles are strokeless).
    /// Empty when the favicon has no usable chromatic pixels.
    pub border_colors: Vec<Hsla>,
    /// Active-outline fallback when `border_colors` is empty: the favicon's
    /// own color normalized into a legible band, or the space accent when no
    /// usable tint exists.
    pub ring: Hsla,
}

/// Derive tile colors from the backdrop's luminance and the favicon's
/// extracted palette:
///
/// - The fill is ALWAYS a translucent overlay opposing the surface —
///   near-white on a dark backdrop, near-black on a light one — so tiles read
///   on any gradient (the old fixed `tile_bg` washed out on some seeds).
/// - The most populous palette color supplies a low-chroma OKLCH wash whose
///   lightness opposes the backdrop; it paints the ACTIVE plate only —
///   rest/hover stay neutral so the resting grid reads as one surface.
/// - Every usable palette color is projected to a stronger, surface-legible
///   OKLCH border stop; the stroke built from them paints on the ACTIVE tile
///   only, with `ring` as the achromatic-favicon fallback stop.
pub fn favorite_tile_style(theme: &Theme, backdrop: Hsla, palette: &[Hsla]) -> FavoriteTileStyle {
    let dark = crate::theme::relative_luminance(backdrop) < 0.5;
    let (wash_l, border_l, rest_a, hover_a, active_a) = if dark {
        (0.82, 0.70, 0.16, 0.23, 0.30)
    } else {
        (0.32, 0.46, 0.11, 0.16, 0.22)
    };
    // Rest/hover are the NEUTRAL overlay — identical across every tile, so
    // the grid reads as one calm surface. The favicon wash is active-
    // only, matching the outline rule: identity color marks THE active tile.
    let neutral = crate::ui_types::hsla(backdrop.h, 0.0, if dark { 0.92 } else { 0.16 }, 1.0);
    let wash = match palette.first().copied() {
        Some(color) => {
            let raw = crate::oklch::Oklch::from_hsla(color);
            crate::oklch::Oklch {
                l: wash_l,
                c: raw.c.min(0.028),
                h_deg: raw.h_deg,
            }
            .to_hsla()
        }
        None => neutral,
    };
    let fill = neutral.alpha(rest_a);
    let border_colors: Vec<Hsla> = palette
        .iter()
        .map(|color| crate::oklch::Oklch::from_hsla(*color))
        .filter(|color| color.c >= 0.025)
        .map(|color| {
            let c = color
                .c
                .clamp(0.055, 0.14)
                .min(crate::oklch::gamut_max_chroma(border_l, color.h_deg) * 0.92);
            crate::oklch::Oklch {
                l: border_l,
                c,
                h_deg: color.h_deg,
            }
            .to_hsla()
            .alpha(if dark { 0.92 } else { 0.86 })
        })
        .collect();
    let ring = border_colors.first().copied().unwrap_or(theme.accent);
    FavoriteTileStyle {
        fill,
        fill_hover: fill.alpha(hover_a),
        fill_active: wash.alpha(active_a),
        border_colors,
        ring,
    }
}

/// One to four dominant chromatic colors from a decoded favicon's first
/// frame. Extraction samples at most roughly 32×32 pixels, then quantizes by
/// hue and ranks buckets by population weighted by OKLCH chroma.
pub fn favicon_palette(image: &gpui::RenderImage) -> Vec<Hsla> {
    let size = image.size(0);
    palette_from_bgra(
        image.as_bytes(0).unwrap_or_default(),
        usize::from(size.width),
        usize::from(size.height),
    )
}

fn palette_from_bgra(bytes: &[u8], width: usize, height: usize) -> Vec<Hsla> {
    const BUCKETS: usize = 24;
    #[derive(Clone, Copy, Default)]
    struct Bucket {
        score: f32,
        color_weight: f32,
        rgb: [f32; 3],
    }

    if width == 0 || height == 0 || bytes.len() < width.saturating_mul(height).saturating_mul(4) {
        return Vec::new();
    }
    let step = width.max(height).div_ceil(32).max(1);
    let mut buckets = [Bucket::default(); BUCKETS];
    for y in (0..height).step_by(step) {
        for x in (0..width).step_by(step) {
            let offset = (y * width + x) * 4;
            let pixel = &bytes[offset..offset + 4];
            let alpha = pixel[3] as f32 / 255.0;
            if alpha < 0.20 {
                continue;
            }
            let (r, g, b) = (
                pixel[2] as f32 / 255.0,
                pixel[1] as f32 / 255.0,
                pixel[0] as f32 / 255.0,
            );
            let color = crate::oklch::Oklch::from_srgb(r, g, b);
            if !(0.12..=0.94).contains(&color.l) || color.c < 0.025 {
                continue;
            }
            let index = ((color.h_deg / 360.0 * BUCKETS as f32).floor() as usize) % BUCKETS;
            let score = alpha * (0.25 + color.c * 4.0);
            let bucket = &mut buckets[index];
            bucket.score += score;
            bucket.color_weight += score;
            bucket.rgb[0] += r * score;
            bucket.rgb[1] += g * score;
            bucket.rgb[2] += b * score;
        }
    }

    let mut ranked: Vec<(f32, crate::oklch::Oklch)> = buckets
        .into_iter()
        .filter(|bucket| bucket.score > f32::EPSILON)
        .map(|bucket| {
            let color = crate::oklch::Oklch::from_srgb(
                bucket.rgb[0] / bucket.color_weight,
                bucket.rgb[1] / bucket.color_weight,
                bucket.rgb[2] / bucket.color_weight,
            );
            (bucket.score, color)
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(top_score) = ranked.first().map(|candidate| candidate.0) else {
        return Vec::new();
    };

    let mut palette: Vec<crate::oklch::Oklch> = Vec::with_capacity(4);
    for (score, color) in ranked {
        if score < top_score * 0.035 {
            break;
        }
        let distinct = palette.iter().all(|chosen| {
            let distance = (chosen.h_deg - color.h_deg).abs();
            distance.min(360.0 - distance) >= 24.0
        });
        if distinct {
            palette.push(color);
            if palette.len() == 4 {
                break;
            }
        }
    }
    palette.into_iter().map(|color| color.to_hsla()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_primary_button_is_an_outline_not_a_slab() {
        for theme in [
            Theme::default_dark(),
            Theme::resolve(&crate::theme::SpaceTheme::preset_sand()),
        ] {
            assert_eq!(
                primary_button_colors(&theme, false),
                (crate::ui_types::transparent_black(), theme.border, theme.text_disabled)
            );
            assert_eq!(
                primary_button_colors(&theme, true),
                (theme.accent, theme.accent, theme.on_accent)
            );
        }
    }

    #[test]
    fn every_grain_asset_is_a_png() {
        for bytes in [GRAIN_1X, GRAIN_2X, GRAIN_3X] {
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        }
    }

    /// Card inner widths corresponding to sidebar widths of ~420 (5-col cap),
    /// ~240 (3-col cap), and the 160 minimum (2-col cap), with the 4px gap.
    const WIDE: f32 = 396.0;
    const MID: f32 = 216.0;
    const NARROW: f32 = 136.0;
    const GAP: f32 = 4.0;

    #[test]
    fn favorites_grid_matches_arc_examples() {
        // 1 tile: one full-width tile at any width.
        assert_eq!(favorites_grid_rows(1, WIDE, GAP), vec![1]);
        assert_eq!(favorites_grid_rows(1, NARROW, GAP), vec![1]);
        // 2 -> one row of 2; 3 -> one row of 3 (when it fits).
        assert_eq!(favorites_grid_rows(2, WIDE, GAP), vec![2]);
        assert_eq!(favorites_grid_rows(3, WIDE, GAP), vec![3]);
        assert_eq!(favorites_grid_rows(3, NARROW, GAP), vec![2, 1]);
        // 4 -> 1×4 wide, 2×2 narrow (never 3+1: even beats larger-uneven).
        assert_eq!(favorites_grid_rows(4, WIDE, GAP), vec![4]);
        assert_eq!(favorites_grid_rows(4, MID, GAP), vec![2, 2]);
        assert_eq!(favorites_grid_rows(4, NARROW, GAP), vec![2, 2]);
        // 5 -> 3+2 or 2+2+1 depending on width (never 4+1).
        assert_eq!(favorites_grid_rows(5, MID, GAP), vec![3, 2]);
        assert_eq!(favorites_grid_rows(5, NARROW, GAP), vec![2, 2, 1]);
        // 6 -> 3×2 wide, 2×3 narrow.
        assert_eq!(favorites_grid_rows(6, WIDE, GAP), vec![3, 3]);
        assert_eq!(favorites_grid_rows(6, MID, GAP), vec![3, 3]);
        assert_eq!(favorites_grid_rows(6, NARROW, GAP), vec![2, 2, 2]);
        // 7 wide -> two balanced rows under the 5-column ceiling.
        assert_eq!(favorites_grid_rows(7, WIDE, GAP), vec![4, 3]);
    }

    #[test]
    fn favorites_grid_invariants_hold_at_any_width() {
        for count in 0..=14usize {
            for width in [-10.0, 0.0, 90.0, NARROW, 176.0, MID, 276.0, WIDE, 900.0] {
                let rows = favorites_grid_rows(count, width, GAP);
                assert_eq!(
                    rows.iter().sum::<usize>(),
                    count,
                    "count {count} width {width}"
                );
                let widest = rows.iter().copied().max().unwrap_or(0);
                assert!(widest <= 5, "more than 5 columns: {rows:?}");
                if count >= 2 {
                    // Never a single column of stacked tiles.
                    assert!(widest >= 2, "single column for {count} tiles: {rows:?}");
                }
                // Wider rows first, and rows differ by at most one (balanced).
                for pair in rows.windows(2) {
                    assert!(pair[0] >= pair[1] && pair[0] - pair[1] <= 1, "{rows:?}");
                }
            }
        }
    }

    #[test]
    fn palette_prefers_chromatic_pixels() {
        // BGRA: two grays, one pure red, one fully transparent green.
        let bytes: Vec<u8> = [
            [128u8, 128, 128, 255],
            [128, 128, 128, 255],
            [0, 0, 255, 255],
            [0, 255, 0, 0],
        ]
        .concat();
        let palette = palette_from_bgra(&bytes, 4, 1);
        assert_eq!(palette.len(), 1);
        let color = palette[0];
        // Red dominates the gray despite being outnumbered.
        assert!(color.h < 0.02 || color.h > 0.98, "hue {}", color.h);
        assert!(color.s > 0.5, "saturation {}", color.s);
    }

    #[test]
    fn transparent_icon_has_no_palette() {
        let bytes = vec![255u8, 0, 0, 0, 0, 255, 0, 8];
        assert!(palette_from_bgra(&bytes, 2, 1).is_empty());
    }

    #[test]
    fn monochrome_icon_has_no_palette() {
        let bytes: Vec<u8> = [[30u8, 30, 30, 255]; 4].concat();
        assert!(palette_from_bgra(&bytes, 4, 1).is_empty());
    }

    #[test]
    fn gmail_palette_keeps_red_blue_green_and_yellow() {
        // Google's four brand colors in BGRA, with red intentionally more
        // populous. Smaller accents must survive instead of being averaged.
        let mut pixels = Vec::new();
        for (bgra, count) in [
            ([0x35, 0x43, 0xea, 0xff], 8),
            ([0xf4, 0x85, 0x42, 0xff], 4),
            ([0x53, 0xa8, 0x34, 0xff], 3),
            ([0x04, 0xbc, 0xfb, 0xff], 2),
        ] {
            pixels.extend(std::iter::repeat_n(bgra, count).flatten());
        }
        let palette = palette_from_bgra(&pixels, 17, 1);
        assert_eq!(palette.len(), 4, "palette {palette:?}");
        let hues: Vec<f32> = palette
            .iter()
            .map(|color| crate::oklch::Oklch::from_hsla(*color).h_deg)
            .collect();
        for expected in [28.0_f32, 264.0, 145.0, 85.0] {
            assert!(
                hues.iter().any(|hue| {
                    let distance = (*hue - expected).abs();
                    distance.min(360.0 - distance) < 22.0
                }),
                "missing hue {expected} from {hues:?}"
            );
        }
        let first = crate::oklch::Oklch::from_hsla(palette[0]);
        assert!(
            first.h_deg < 50.0 || first.h_deg > 340.0,
            "top hue {}",
            first.h_deg
        );
    }

    #[test]
    fn tile_fill_opposes_backdrop_luminance() {
        let dark_theme = Theme::default_dark();
        let dark_style = favorite_tile_style(&dark_theme, dark_theme.frame_base, &[]);
        // Lighten overlay on a dark backdrop, with enough alpha to read.
        assert!(dark_style.fill.l > 0.5);
        assert!(dark_style.fill.a >= 0.10);
        assert!(dark_style.fill_hover.a > dark_style.fill.a);
        assert!(dark_style.fill_active.a > dark_style.fill_hover.a);

        let light_theme = Theme::resolve(&crate::theme::SpaceTheme::preset_sand());
        let light_style = favorite_tile_style(&light_theme, light_theme.frame_base, &[]);
        // Darken overlay on a light backdrop.
        assert!(light_style.fill.l < 0.5);
        assert!(light_style.fill.a >= 0.08);
    }

    #[test]
    fn tile_ring_prefers_favicon_color_with_accent_fallback() {
        let theme = Theme::default_dark();
        let backdrop = theme.frame_base;
        let red = crate::ui_types::hsla(0.0, 0.8, 0.5, 1.0);
        let ring = favorite_tile_style(&theme, backdrop, &[red]).ring;
        assert!(ring.h < 0.02 || ring.h > 0.98);
        assert!(ring.s >= 0.45);
        // Near-gray favicon or none: the space accent carries the ring.
        let gray = crate::ui_types::hsla(0.3, 0.05, 0.4, 1.0);
        assert_eq!(
            favorite_tile_style(&theme, backdrop, &[gray]).ring,
            theme.accent
        );
        assert_eq!(
            favorite_tile_style(&theme, backdrop, &[]).ring,
            theme.accent
        );
    }

    #[test]
    fn tile_border_preserves_every_palette_stop() {
        let theme = Theme::default_dark();
        let palette: [Hsla; 4] = [gpui::red().into(), gpui::blue().into(), gpui::green().into(), gpui::yellow().into()];
        let style = favorite_tile_style(&theme, theme.frame_base, &palette);
        assert_eq!(style.border_colors.len(), 4);
        assert!(style.fill.a < style.border_colors[0].a);
        // Rest fill is neutral (no favicon tint — active-only rule); the
        // active plate carries the low-chroma favicon wash.
        assert_eq!(style.fill.s, 0.0);
        let wash = crate::oklch::Oklch::from_hsla(style.fill_active);
        assert!(wash.c <= 0.029, "wash chroma {}", wash.c);
        assert!(wash.c > 0.0, "active plate must carry the favicon wash");
    }

    // --- menu_surface worst-case composite contrast -------------------------
    //
    // Mirrors the render pipeline for a UNIFORM backdrop (blur of a constant
    // is that constant, and the shader's saturation mix is a no-op on gray):
    // linear-space luma compression into the recipe's [min, max]
    // (fs_backdrop_blur in gpui_wgpu/src/shaders.wgsl), conversion back to
    // sRGB, then the tint source-over in sRGB space (how quads blend into
    // the framebuffer).

    fn srgb_to_linear(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn hsla_to_rgb(color: Hsla) -> [f32; 3] {
        let c = (1.0 - (2.0 * color.l - 1.0).abs()) * color.s;
        let h6 = color.h * 6.0;
        let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
        let m = color.l - c / 2.0;
        let (r, g, b) = match h6 as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        [r + m, g + m, b + m]
    }

    fn wcag_luminance(rgb: [f32; 3]) -> f32 {
        0.2126 * srgb_to_linear(rgb[0])
            + 0.7152 * srgb_to_linear(rgb[1])
            + 0.0722 * srgb_to_linear(rgb[2])
    }

    fn contrast_ratio(a: f32, b: f32) -> f32 {
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Composite the glass over a uniform gray backdrop (sRGB `pole`),
    /// returning the surface's sRGB color.
    fn glass_composite(glass: &MenuGlass, pole: f32) -> [f32; 3] {
        hsla_to_rgb(glass.over(crate::ui_types::hsla(0.0, 0.0, pole, 1.0)))
    }

    #[test]
    fn menu_glass_survives_hostile_backdrops() {
        let themes = [
            Theme::default_dark(),
            Theme::resolve(&crate::theme::SpaceTheme::preset_sand()),
        ];
        for (theme, weight) in themes
            .iter()
            .flat_map(|t| [(t, GlassWeight::Regular), (t, GlassWeight::Dense)])
        {
            let glass = menu_glass(theme, weight);
            let dark_glass = crate::theme::relative_luminance(theme.palette_bg) < 0.5;
            for (label, ink) in [
                ("text_primary", theme.text_primary),
                ("text_secondary", theme.text_secondary),
            ] {
                let text = wcag_luminance(hsla_to_rgb(ink));
                for pole in [0.0, 1.0] {
                    let surface = wcag_luminance(glass_composite(&glass, pole));
                    let ratio = contrast_ratio(text, surface);
                    assert!(
                        ratio >= 4.5,
                        "{label} {ratio:.2}:1 on {} glass over pole {pole}",
                        if dark_glass { "dark" } else { "light" },
                    );
                }
            }
            // The material must also stay convincingly on its own pole in
            // the worst case (the "washed-out gray mush" regression guard):
            // dark glass over a WHITE page, light glass over a BLACK page.
            let hostile = if dark_glass { 1.0 } else { 0.0 };
            let worst = glass_composite(&glass, hostile);
            let mean = (worst[0] + worst[1] + worst[2]) / 3.0;
            if dark_glass {
                assert!(mean < 0.35, "dark glass washed out over white: {mean:.3}");
            } else {
                assert!(mean > 0.75, "light glass swallowed by black: {mean:.3}");
            }
        }
    }
}

#[cfg(test)]
mod glass_probe_tests {
    /// Native glass only reaches a GPUI panel through its overlay-glass
    /// probe, so a blurred surface without one renders with GPUI's blur
    /// alone and the page behind it stays legible. The probe therefore lives inside [`super::glass_surface`]
    /// and nowhere else: this fails if any other file blurs or probes.
    #[test]
    fn glass_is_only_built_by_glass_surface() {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    out.push((
                        path.display().to_string(),
                        std::fs::read_to_string(&path).unwrap(),
                    ));
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        // Split so this test's own source never matches.
        let (blur, probe) = (concat!(".backdrop", "_blur("), concat!("panel", "_probe("));
        let mut hits = Vec::new();
        for (path, source) in &files {
            for (n, line) in source.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                if code.contains(blur) || code.contains(probe) {
                    hits.push(format!("{path}:{}", n + 1));
                }
            }
        }
        let builder = include_str!("components.rs");
        let body = &builder[builder.find("fn glass_surface(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        assert!(
            body.contains(blur) && body.contains(probe),
            "glass_surface must blur AND place the probe",
        );
        // Exactly the two in glass_surface, plus panel_probe's definition.
        assert_eq!(
            hits.len(),
            3,
            "glass built outside glass_surface: {hits:#?}"
        );
    }

    /// A probe records during prepaint, which GPUI runs for an `.invisible()`
    /// subtree too, so a glass surface that is laid out hidden (a hover tip)
    /// raises native glass and the page capture while nothing shows. Checks
    /// the methods chained on each glass surface itself.
    #[test]
    fn no_glass_surface_is_laid_out_hidden() {
        let frame = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/frame");
        let (glass, hidden) = (concat!("menu", "_surface("), concat!(".invisible", "()"));
        let mut hits = Vec::new();
        for entry in std::fs::read_dir(&frame).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let lines: Vec<&str> = source.lines().collect();
            let indent = |l: &str| l.len() - l.trim_start().len();
            for (n, line) in lines.iter().enumerate() {
                if !line.contains(glass) {
                    continue;
                }
                // The surface's own chain: the first `.method` line after the
                // call fixes the chain's indent; it ends at the first line
                // that dedents past it.
                let Some(start) = lines[n + 1..]
                    .iter()
                    .position(|l| l.trim_start().starts_with('.'))
                    .map(|i| n + 1 + i)
                else {
                    continue;
                };
                let chain = indent(lines[start]);
                for (m, l) in lines[start..].iter().enumerate() {
                    if !l.trim().is_empty() && indent(l) < chain {
                        break;
                    }
                    if indent(l) == chain && l.trim_start().starts_with(hidden) {
                        hits.push(format!("{}:{}", path.display(), start + 1 + m));
                    }
                }
            }
        }
        assert!(hits.is_empty(), "glass surface laid out hidden: {hits:#?}");
    }
}

#[cfg(test)]
mod grain_tests {
    use super::*;

    fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
        let w = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        (w, h)
    }

    #[test]
    fn each_mask_is_one_texel_per_device_pixel() {
        // The whole reason the old grain read as mush: a 256-point tile meant
        // every texel spanned 2x2 device pixels on Retina. Each asset must be
        // exactly the tile size times its scale.
        for (bytes, scale) in [(GRAIN_1X, 1u32), (GRAIN_2X, 2), (GRAIN_3X, 3)] {
            let (w, h) = png_dimensions(bytes);
            let expected = GRAIN_TILE_POINTS as u32 * scale;
            assert_eq!((w, h), (expected, expected), "scale {scale}");
        }
    }

    #[test]
    fn the_three_scales_are_distinct_rasterisations() {
        // A generator bug that wrote the same bytes to all three would still
        // pass the dimension check if the header were patched, and would put
        // a 1x tile on a Retina display -- the exact mush this pass fixed.
        assert_ne!(GRAIN_1X, GRAIN_2X);
        assert_ne!(GRAIN_2X, GRAIN_3X);
        assert_ne!(GRAIN_1X, GRAIN_3X);
        // And each larger scale carries strictly more pixels, so none is a
        // padded copy of a smaller one.
        assert!(GRAIN_2X.len() > GRAIN_1X.len());
        assert!(GRAIN_3X.len() > GRAIN_2X.len());
    }

    #[test]
    fn scale_selection_clamps_instead_of_falling_back_to_blurriest() {
        // This test recomputed the production expression inside itself and
        // compared it to its own table, so it passed for ANY production
        // formula -- including the wrap-around it is named after. It now calls
        // the production function.
        //
        // A 4x display must get the 3x asset, not wrap around to 1x.
        for (scale, expect_index) in [(1.0f32, 0usize), (2.0, 1), (2.4, 1), (3.0, 2), (4.0, 2)] {
            assert_eq!(grain_index(scale), expect_index, "scale {scale}");
        }
    }
}

#[cfg(test)]
mod list_row_tests {
    use super::{list_armed_fill, match_range};
    use crate::theme::{PRESETS, Theme, relative_luminance};

    /// The armed row is a list's one colour moment, so its words must read
    /// on it in every space: WCAG AA for body text, in all twelve presets.
    #[test]
    fn the_armed_row_reads_in_every_preset() {
        for preset in PRESETS {
            let theme = Theme::resolve(&preset.space_theme());
            let ink = relative_luminance(crate::ui_types::white());
            let fill = relative_luminance(list_armed_fill(&theme));
            let contrast = (ink.max(fill) + 0.05) / (ink.min(fill) + 0.05);
            assert!(contrast >= 4.5, "{}: {contrast:.2}:1", preset.name);
        }
    }

    /// What you type is the largest type in its panel, in every space.
    #[test]
    fn the_field_outranks_its_rows() {
        for preset in PRESETS {
            let theme = Theme::resolve(&preset.space_theme());
            assert!(super::field_text(&theme) > gpui::px(super::MENU_ROW_TEXT), "{}", preset.name);
        }
    }

    #[test]
    fn the_typed_query_is_found_whatever_its_case() {
        assert_eq!(match_range("GitHub Issues", "hub"), Some(3..6));
        assert_eq!(match_range("GitHub Issues", "  ISS "), Some(7..10));
        assert_eq!(match_range("GitHub", ""), None);
        assert_eq!(match_range("GitHub", "lab"), None);
    }

    /// A highlight must land on the characters it names. Where lowercasing
    /// changes byte lengths the offsets no longer line up, so there is none.
    #[test]
    fn no_highlight_where_case_folding_moves_the_bytes() {
        assert_eq!(match_range("İstanbul guide", "guide"), None);
        assert_eq!(match_range("café menu", "menu"), Some(6..10));
    }
}

#[cfg(test)]
mod scale_tests {
    /// Every chrome source whose type and corners must come from the
    /// theme's scales or a named component constant.
    const SOURCES: &[(&str, &str)] = &[
        ("components.rs", include_str!("components.rs")),
        ("frame.rs", include_str!("frame.rs")),
        ("frame/agent_overlay.rs", include_str!("frame/agent_overlay.rs")),
        ("frame/extension_popup.rs", include_str!("frame/extension_popup.rs")),
        ("frame/history.rs", include_str!("frame/history.rs")),
        ("frame/landing.rs", include_str!("frame/landing.rs")),
        ("frame/library.rs", include_str!("frame/library.rs")),
        ("frame/library_overview.rs", include_str!("frame/library_overview.rs")),
        ("frame/menus.rs", include_str!("frame/menus.rs")),
        ("frame/palette.rs", include_str!("frame/palette.rs")),
        ("frame/sections.rs", include_str!("frame/sections.rs")),
        ("frame/sidebar.rs", include_str!("frame/sidebar.rs")),
        ("frame/sidebar/rows.rs", include_str!("frame/sidebar/rows.rs")),
        ("frame/space_ftux.rs", include_str!("frame/space_ftux.rs")),
        ("frame/spaces.rs", include_str!("frame/spaces.rs")),
        ("frame/surfaces.rs", include_str!("frame/surfaces.rs")),
        ("frame/theme_picker.rs", include_str!("frame/theme_picker.rs")),
        ("frame/top_bar.rs", include_str!("frame/top_bar.rs")),
    ];

    /// The drift the UI board measured (12.5pt labels, 9, 10, 12 and 22pt
    /// corners) came from numbers typed where a size is set. A type size or
    /// a corner is a theme token or a named constant, never a bare literal:
    /// not in a `.text_size`/`.rounded*` setter, and not as a radius handed
    /// to a surface or plate helper.
    ///
    /// What it does not catch: arithmetic on a token
    /// (`radius.md + px(2.0)`), a named constant whose value is itself the
    /// drift, a radius reaching a helper not listed here, and sources not
    /// listed in [`SOURCES`]. Code inside `#[cfg(test)] mod x { .. }` bodies
    /// is skipped; everything else in the file is scanned.
    #[test]
    fn type_sizes_and_corners_come_from_the_scales() {
        const SETTERS: &[&str] = &[
            ".text_size(px(", ".rounded(px(", ".rounded_t(px(", ".rounded_b(px(", ".rounded_l(px(",
            ".rounded_r(px(", ".rounded_tl(px(", ".rounded_tr(px(", ".rounded_bl(px(", ".rounded_br(px(",
        ];
        // Helpers whose only `Pixels` argument is a corner radius.
        const RADIUS_HELPERS: &[&str] = &[
            "menu_surface(", "dense_menu_surface(", "card_surface(", "panel_edge(", "state_plate(",
            "hover_plate(", "raised_plate(", "rest_plate(", "strip_plate(",
        ];
        let literal_px = |argument: &str| {
            argument.trim_start().strip_prefix("px(").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '.'))
        };
        for (file, source) in SOURCES {
            let production = without_test_modules(source);
            let line = |offset: usize| production[..offset].matches('\n').count() + 1;
            for setter in SETTERS {
                for (offset, _) in production.match_indices(setter) {
                    let argument = &production[offset + setter.len() - "px(".len()..];
                    assert!(!literal_px(argument), "{file}:{}: a literal in {setter}...)", line(offset));
                }
            }
            for helper in RADIUS_HELPERS {
                for (offset, _) in production.match_indices(helper) {
                    let preceded = production[..offset].chars().next_back();
                    if preceded.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue; // a longer name ending in this one
                    }
                    for argument in call_arguments(&production[offset + helper.len()..]) {
                        assert!(!literal_px(argument), "{file}:{}: a literal radius in {helper}...)", line(offset));
                    }
                }
            }
        }
    }

    /// The source with every inline `#[cfg(test)] mod x { .. }` cut out
    /// (an out-of-line `mod x;` has no body), each replaced by its newlines
    /// so line numbers still point into the file. Braces inside strings,
    /// char literals and line comments do not count.
    fn without_test_modules(source: &str) -> String {
        let mut out = String::with_capacity(source.len());
        let mut rest = source;
        while let Some(at) = rest.find("#[cfg(test)]") {
            out.push_str(&rest[..at]);
            let after = &rest[at + "#[cfg(test)]".len()..];
            let head = after.trim_start();
            let head = head.strip_prefix("pub(crate) ").or_else(|| head.strip_prefix("pub(super) ")).unwrap_or(head);
            let tail = head.strip_prefix("mod ");
            let open = tail
                .filter(|tail| tail.split('\n').next().unwrap_or("").trim_end().ends_with('{'))
                .and_then(|tail| tail.find('{'));
            let (Some(tail), Some(open)) = (tail, open) else {
                out.push_str("#[cfg(test)]");
                rest = after;
                continue;
            };
            let body = &tail[open..];
            let end = body.len() - block_len(body);
            let cut = &rest[at..rest.len() - end];
            out.extend(std::iter::repeat_n('\n', cut.matches('\n').count()));
            rest = &rest[rest.len() - end..];
        }
        out.push_str(rest);
        out
    }

    /// The byte length of the `{ .. }` block `text` starts with.
    fn block_len(text: &str) -> usize {
        let bytes = text.as_bytes();
        let (mut depth, mut i) = (0usize, 0usize);
        while i < bytes.len() {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'/') => {
                    i += text[i..].find('\n').unwrap_or(text.len() - i);
                    continue;
                }
                b'"' => {
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        i += if bytes[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'\'' if bytes.get(i + 2) == Some(&b'\'') => i += 2,
                b'\'' if bytes.get(i + 1) == Some(&b'\\') => {
                    i += 3;
                    while i < bytes.len() && bytes[i] != b'\'' {
                        i += 1;
                    }
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        panic!("an unbalanced test module");
    }

    /// The top-level arguments of the call whose `(` was just consumed.
    fn call_arguments(text: &str) -> Vec<&str> {
        let (mut depth, mut start, mut arguments) = (0i32, 0, Vec::new());
        for (i, c) in text.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => {
                    arguments.push(&text[start..i]);
                    return arguments;
                }
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => {
                    arguments.push(&text[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        arguments
    }

    #[test]
    fn the_scale_guard_reads_past_an_inline_test_module() {
        let source = "a\n#[cfg(test)]\nmod t {\n fn f() { let _ = '}'; \"}\"; } // }\n}\nb\n#[cfg(test)]\nmod u;\nc";
        assert_eq!(without_test_modules(source), "a\n\n\n\n\nb\n#[cfg(test)]\nmod u;\nc");
        assert_eq!(call_arguments("t, g, px(4.0)) tail"), ["t", " g", " px(4.0)"]);
    }
}
