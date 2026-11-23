//! A persisted space icon value as a GPUI element.

use gpui::{AnyElement, IntoElement, ParentElement, Pixels, Styled, div, px};

use super::{SpaceIconValue, parse};
use crate::ui_types::Hsla;

/// Render a static icon consumer such as Library > Spaces. The rail has a
/// richer active/inactive emoji treatment and uses [`parse`] directly.
pub fn render(value: &str, size: Pixels, color: Hsla) -> AnyElement {
    match parse(value) {
        SpaceIconValue::Phosphor(name) => {
            crate::icons::space_icon(name, size, color).into_any_element()
        }
        SpaceIconValue::Emoji(value) => div()
            .size(size)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(f32::from(size) * 0.82))
            .child(value.to_string())
            .into_any_element(),
        SpaceIconValue::Empty => div().size(size).into_any_element(),
    }
}
