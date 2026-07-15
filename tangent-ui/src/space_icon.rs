//! Parsing and rendering for persisted space icon values.
//!
//! Values cross the existing string field unchanged. Namespaces make the
//! representation stable while preserving old `lucide:*` values and arbitrary
//! Unicode emoji selected by earlier builds.

use gpui::{div, px, AnyElement, Hsla, IntoElement, ParentElement, Pixels, Styled};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceIconValue<'a> {
    Phosphor(&'a str),
    Lucide(&'a str),
    Emoji(&'a str),
    Empty,
}

pub fn parse(value: &str) -> SpaceIconValue<'_> {
    let value = value.trim();
    if value.is_empty() {
        SpaceIconValue::Empty
    } else if let Some(name) = value.strip_prefix("phosphor:") {
        SpaceIconValue::Phosphor(name)
    } else if let Some(name) = value.strip_prefix("lucide:") {
        SpaceIconValue::Lucide(name)
    } else {
        SpaceIconValue::Emoji(value)
    }
}

/// Render a static icon consumer such as Library > Spaces. The rail has a
/// richer active/inactive emoji treatment and uses [`parse`] directly.
pub fn render(value: &str, size: Pixels, color: Hsla) -> AnyElement {
    match parse(value) {
        SpaceIconValue::Phosphor(name) => {
            crate::icons::space_icon(name, size, color).into_any_element()
        }
        SpaceIconValue::Lucide(name) => crate::icons::icon(name, size, color).into_any_element(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_namespaced_and_legacy_values() {
        assert_eq!(parse("phosphor:house"), SpaceIconValue::Phosphor("house"));
        assert_eq!(parse("lucide:globe"), SpaceIconValue::Lucide("globe"));
        assert_eq!(parse("🏠"), SpaceIconValue::Emoji("🏠"));
        assert_eq!(parse("  "), SpaceIconValue::Empty);
    }
}
