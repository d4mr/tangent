//! Parsing and rendering for persisted space icon values.
//!
//! The current shape accepts `phosphor:*`, unnamespaced Unicode emoji, or
//! empty. Unknown namespaces are invalid and render nothing.

mod view;

pub use view::render;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceIconValue<'a> {
    Phosphor(&'a str),
    Emoji(&'a str),
    Empty,
}

/// Default emoji for spaces whose icon value is empty: a stable pick from the
/// uuid, not list position, so a reorder never reshuffles identities. Shared by
/// every surface that renders a space's identity (the rail, the space header).
pub fn default_emoji(space_id: &uuid::Uuid) -> &'static str {
    const DEFAULTS: [&str; 8] = [
        "\u{1FA90}",
        "\u{1F30A}",
        "\u{1F33F}",
        "\u{1F525}",
        "\u{1F319}",
        "\u{2B50}",
        "\u{1F98B}",
        "\u{1F349}",
    ];
    // The whole id, not one byte: ids that share a leading byte (sequential
    // or test ids) must not all wear the same face.
    DEFAULTS[(space_id.as_u128() % DEFAULTS.len() as u128) as usize]
}

pub fn parse(value: &str) -> SpaceIconValue<'_> {
    let value = value.trim();
    if value.is_empty() {
        SpaceIconValue::Empty
    } else if let Some(name) = value.strip_prefix("phosphor:") {
        SpaceIconValue::Phosphor(name)
    } else if value.contains(':') {
        SpaceIconValue::Empty
    } else {
        SpaceIconValue::Emoji(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_removed_and_unknown_icon_namespaces() {
        assert_eq!(parse("phosphor:house"), SpaceIconValue::Phosphor("house"));
        assert_eq!(parse("lucide:globe"), SpaceIconValue::Empty);
        assert_eq!(parse("unknown:globe"), SpaceIconValue::Empty);
        assert_eq!(parse("🏠"), SpaceIconValue::Emoji("🏠"));
        assert_eq!(parse("  "), SpaceIconValue::Empty);
    }
}
