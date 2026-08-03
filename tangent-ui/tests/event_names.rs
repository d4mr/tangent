//! Generates and golden-checks the C++ event-name constants header from the
//! `HostEvent` enum source, so the two sides of the wire can never drift on a
//! type string. Run with UPDATE_EVENT_NAMES=1 to regenerate the header.

use std::fmt::Write as _;
use std::path::PathBuf;

/// serde's `rename_all = "snake_case"` for an UpperCamelCase ident.
fn snake_case(ident: &str) -> String {
    let mut out = String::new();
    for (i, ch) in ident.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Extract the `HostEvent` variant idents from the enum's source text.
fn host_event_variants() -> Vec<String> {
    let source = include_str!("../src/host_event.rs");
    let enum_start = source
        .find("pub enum HostEvent {")
        .expect("HostEvent enum not found");
    let body = &source[enum_start..];
    // The enum body ends at the first line that is exactly "}".
    let end = body.find("\n}\n").expect("enum end not found");
    let body = &body[..end];

    let mut variants = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim_start();
        // Variant lines start with an UpperCamelCase ident at 4-space indent,
        // followed by `,`, ` {`, or ` `.
        if !line.starts_with("    ") || line.starts_with("     ") {
            continue;
        }
        let Some(first) = trimmed.chars().next() else {
            continue;
        };
        if !first.is_ascii_uppercase() {
            continue;
        }
        let ident: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if !ident.is_empty() {
            variants.push(ident);
        }
    }
    variants.sort();
    variants.dedup();
    variants
}

fn header_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../tangent-chromium/browser/ui/tangent_event_names.h")
}

fn generate_header(variants: &[String]) -> String {
    let mut out = String::from(
        "// Copyright 2026 The Tangent Authors\n\
         //\n\
         // GENERATED from tangent-ui/src/host_event.rs by\n\
         // tangent-ui/tests/event_names.rs — do not edit by hand.\n\
         // Regenerate: UPDATE_EVENT_NAMES=1 cargo test --test event_names\n\
         //\n\
         // One constant per chrome->host HostEvent variant; the dispatch\n\
         // table in TangentBrowserView::OnGpuiEvent keys on these so a typo\n\
         // or rename on either side fails loudly instead of dropping events.\n\
         \n\
         #ifndef TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_\n\
         #define TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_\n\
         \n\
         #include <array>\n\
         #include <string_view>\n\
         \n\
         namespace tangent::events {\n\n",
    );
    for variant in variants {
        let wire = snake_case(variant);
        writeln!(
            out,
            "inline constexpr std::string_view k{variant} = \"{wire}\";"
        )
        .expect("string write");
    }
    writeln!(
        out,
        "\ninline constexpr std::array<std::string_view, {}> kAll = {{",
        variants.len()
    )
    .expect("array header write");
    for variant in variants {
        writeln!(out, "    k{variant},").expect("array item write");
    }
    out.push_str("};\n");
    out.push_str("\n}  // namespace tangent::events\n\n#endif  // TANGENT_BROWSER_UI_TANGENT_EVENT_NAMES_H_\n");
    out
}

#[test]
fn event_names_header_is_current() {
    let variants = host_event_variants();
    assert!(
        variants.len() > 60,
        "suspiciously few HostEvent variants parsed ({}); parser broken?",
        variants.len()
    );
    let expected = generate_header(&variants);
    let path = header_path();

    // Regeneration is a TOOL invocation, not a passing test. It always fails in
    // update mode, so a green run always means "verified", whatever the
    // environment holds.
    if std::env::var_os("UPDATE_EVENT_NAMES").is_some() {
        std::fs::write(&path, &expected).expect("write event names header");
        panic!(
            "regenerated {}; re-run WITHOUT UPDATE_EVENT_NAMES to verify it",
            path.display()
        );
    }

    let actual = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        actual, expected,
        "tangent_event_names.h is stale. Regenerate with:\n  \
         UPDATE_EVENT_NAMES=1 cargo test --test event_names"
    );
}
