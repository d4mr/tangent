//! The permission-kind wire values agree across the boundary: the C++
//! `tangent::surfaces::PermissionKind` declaration order (its values) is
//! exactly `PermissionKind::WIRE_ORDER`. A kind appended on one side only, or
//! reordered on either, fails here instead of rendering the wrong copy.

use tangent_ui::surfaces::PermissionKind;

const HEADER: &str = include_str!("../../tangent-chromium/browser/surfaces/tangent_surface.h");

fn cpp_permission_kinds() -> Vec<String> {
    let start = HEADER
        .find("enum class PermissionKind")
        .expect("tangent_surface.h declares PermissionKind");
    let open = start + HEADER[start..].find('{').expect("enum has a body");
    let close = open + HEADER[open..].find('}').expect("enum body is closed");
    HEADER[open + 1..close]
        .lines()
        .map(|line| line.split("//").next().unwrap_or("").trim())
        .flat_map(|line| line.split(','))
        .map(|item| item.split('=').next().unwrap_or("").trim())
        .filter(|item| !item.is_empty())
        .map(|item| {
            item.strip_prefix('k')
                .unwrap_or_else(|| panic!("enumerator {item} lacks the k prefix"))
                .to_string()
        })
        .collect()
}

#[test]
fn cpp_and_rust_permission_kinds_share_one_wire_order() {
    let rust: Vec<String> = PermissionKind::WIRE_ORDER
        .iter()
        .map(|kind| format!("{kind:?}"))
        .collect();
    assert_eq!(cpp_permission_kinds(), rust);
}

#[test]
fn cpp_enumerators_carry_no_explicit_values_but_the_first() {
    // Values are positional; an explicit `= n` anywhere else could skip or
    // alias a slot the positional comparison above would not see.
    let start = HEADER.find("enum class PermissionKind").unwrap();
    let close = start + HEADER[start..].find('}').unwrap();
    let explicit = HEADER[start..close]
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .filter(|line| line.contains('='))
        .count();
    assert!(explicit <= 1, "PermissionKind must stay positional");
}
