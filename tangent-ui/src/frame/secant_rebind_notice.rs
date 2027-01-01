//! The profile rebind notice, and the host's own (`host_notice`): a pill under
//! the top bar that stays until it is pressed. The message is the frame's; a
//! press clears it there. It stands over the page, so its place is one of the
//! window's input claims.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use crate::components::{MENU_ROW_HEIGHT, MENU_ROW_TEXT};
use crate::theme::Theme;

/// The pill's key.
pub(crate) const PILL: &str = "profile-rebind-notice";

/// The notice and where it stands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RebindModel {
    pub message: String,
    pub top: f32,
    pub right: f32,
    pub max_width: f32,
    pub padding: f32,
    pub gap: f32,
    pub fill: Hsla,
    pub hover: Hsla,
    pub press: Hsla,
    pub border: Hsla,
}

impl RebindModel {
    pub(crate) fn capture(message: String, theme: &Theme) -> Self {
        let top = theme.metrics.edge_padding
            + theme.metrics.top_bar_height
            + theme.space.md
            + theme.space.xs;
        Self {
            message,
            top: top.into(),
            right: theme.space.lg.into(),
            max_width: f32::from(theme.space.xl) * 22.0,
            padding: f32::from(theme.space.lg) + f32::from(theme.space.xs),
            gap: theme.space.sm.into(),
            fill: theme.palette_bg,
            // Over the fill, not in its place: the page must not show through.
            hover: theme.palette_bg.blend(theme.surface_hover),
            press: theme.palette_bg.blend(theme.surface_active),
            border: theme.border,
        }
    }
}

pub(crate) fn element(cx: &mut Cx, model: &RebindModel, host: &Rc<Host>) -> El {
    let dismiss = host.clone();
    let (hover, press) = (paint(model.hover), paint(model.press));
    row()
        .key(PILL)
        .role(Role::Button)
        .label(model.message.clone())
        .top(model.top)
        .right(model.right)
        .max_width(model.max_width)
        .height(MENU_ROW_HEIGHT)
        .padding_xy(model.padding, 0.0)
        .gap(model.gap)
        .align(Align::Center)
        .radius(MENU_ROW_HEIGHT / 2.0)
        .fill(paint(model.fill))
        .floating(cx, 3)
        .cursor(Cursor::Pointer)
        .focusable()
        .press_keeps_focus()
        .hover(move |s| s.fill(hover))
        .pressed(move |s| s.fill(press))
        .child(
            icon(&glyph(Glyph::Info))
                .size(MENU_ROW_TEXT, MENU_ROW_TEXT)
                .ink(Ink::Quiet)
                .decorative(),
        )
        .child(
            text(model.message.clone())
                .font_size(MENU_ROW_TEXT)
                .truncate()
                .decorative(),
        )
        .on_press(move |_| dismiss.request(RootRequest::DismissRebindNotice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, SpaceTheme};

    /// The page lies right under the pill, so no state of it may be see-through.
    #[test]
    fn every_state_covers_the_page() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let theme = SpaceTheme {
                appearance,
                ..SpaceTheme::default_dark()
            };
            let model =
                RebindModel::capture("Couldn’t open this tab.".into(), &Theme::resolve(&theme));
            for fill in [model.fill, model.hover, model.press] {
                assert_eq!(fill.a, 1.0);
            }
            assert!(model.fill != model.hover && model.hover != model.press);
        }
    }
}
