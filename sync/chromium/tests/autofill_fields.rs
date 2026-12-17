//! The portable fields and the protobuf remainder have different owners.
use serde_json::json;
use tangent_sync_chromium::{Message, Type, types};

#[test]
fn non_contact_form_with_an_unknown_field() {
    let t = Type::Forms;
    let name = "project|code\nMünchen #7";
    let mut wire = Message::default();
    wire.add(1, "project|code");
    wire.add(2, "München #7");
    wire.add(3, types::to_micros(1000).unwrap());
    wire.add(3, types::to_micros(2123).unwrap());
    wire.add(1001, vec![0xff_u8, 0, 1]);
    assert_eq!(types::name(t, &wire, "").as_deref(), Some(name));
    assert_eq!(types::tag(t, name, &wire), "autofill_entry|project%7Ccode|M%C3%BCnchen%20%237");
    let mut record = types::read(t, &wire);
    assert_eq!(record["used"], 2123);
    assert_eq!(record["x-chromium-first"], 1000);
    let back = types::write(t, name, &record).unwrap();
    assert_eq!(back.text(1), wire.text(1));
    assert_eq!(back.text(2), wire.text(2));
    assert_eq!(back.numbers(3), wire.numbers(3));
    assert_eq!(back.bytes(1001), wire.bytes(1001));
    record["used"] = json!(3456);
    let edited = types::write(t, name, &record).unwrap();
    assert_eq!(edited.bytes(1001), wire.bytes(1001));
    assert_eq!(edited.numbers(3)[1], types::to_micros(3456).unwrap());
}

#[test]
fn address_identity_contact_fields_and_dependent_remainder() {
    let t = Type::Addresses;
    let guid = "30000000-0000-4000-8000-000000000003";
    let mut wire = Message::default();
    wire.add(15, guid);
    let fields = [
        (21, "name"), (2, "given-name"), (3, "additional-name"), (4, "family-name"),
        (6, "organization"), (17, "street-address"), (19, "address-level3"), (9, "address-level2"),
        (10, "address-level1"), (11, "postal-code"), (12, "country"), (13, "tel"), (5, "email"),
    ];
    for (n, key) in fields {
        wire.add(n, key);
    }
    wire.add(37, 4);
    wire.add(22, 7);
    wire.add(23, 99);
    wire.add(1001, "future");
    assert_eq!(types::name(t, &wire, "").as_deref(), Some(guid));
    assert_eq!(types::tag(t, guid, &wire), guid);
    let mut record = types::read(t, &wire);
    let back = types::write(t, guid, &record).unwrap();
    assert_eq!(back.text(15), Some(guid));
    for (n, key) in fields {
        assert_eq!(record[key], key);
        assert_eq!(back.text(n), Some(key));
    }
    for n in [22, 23, 37] {
        assert_eq!(back.number(n), wire.number(n));
    }
    assert_eq!(back.text(1001), Some("future"));
    record["name"] = json!("Changed");
    let edited = types::write(t, guid, &record).unwrap();
    assert_eq!(edited.text(21), Some("Changed"));
    assert_eq!(edited.number(37), None); // An obsolete verification status no longer applies.
}
