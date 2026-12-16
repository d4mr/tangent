//! Writes and checks docs/sync-protocol/vectors.json, the known values for other implementations.
//!
//! WRITE_VECTORS=1 cargo test vectors

use serde_json::{Value, json};

use crate::crypto::{Master, RecoveryKey, Stretch, Way, seal_with};
use crate::record::{Contents, Key};
use crate::wire::{Blob, Bytes};

fn count<const N: usize>(from: u8) -> [u8; N] {
    std::array::from_fn(|i| from.wrapping_add(i as u8))
}

/// Seals again with a fixed nonce, because a file of known values can't contain random ones.
fn fixed(key: &[u8; 32], context: &[u8], text: &[u8], nonce: [u8; 12]) -> Value {
    json!({"key": Bytes(*key), "nonce": Bytes(nonce), "context": Blob(context.to_vec()), "text": Blob(text.to_vec()),
           "sealed": Blob(seal_with(key, nonce, context, text))})
}

fn vectors() -> Value {
    let (account, number): ([u8; 16], u32) = (count(0xa0), 2);
    let (master, nonce) = (Master::from_bytes(number, count(0)), count(0xf0));

    let stretch = Stretch { salt: Bytes(count(0x10)), ..Stretch::new() };
    let passwords = ["correct horse battery staple", "cafe\u{301} \u{1f600} with fifteen"].map(|text| {
        let way = Way::password(text, &stretch).unwrap();
        let sealed = fixed(way.lock_key(), &way.context(&account, number), &count::<32>(0), nonce);
        json!({"password": text, "salt": stretch.salt, "memory": stretch.memory, "passes": stretch.passes, "lanes": stretch.lanes,
               "login": way.login, "lock": sealed})
    });

    let recovery = RecoveryKey::from_bytes(count(0x30));
    let way = Way::recovery(&recovery);
    let recovery = json!({"bytes": Bytes(count::<20>(0x30)), "text": *recovery.text(), "login": way.login,
                          "lock": fixed(way.lock_key(), &way.context(&account, number), &count::<32>(0), nonce)});

    let contents = [
        Contents::new(Key::of("password", "00112233-4455-6677-8899-aabbccddeeff", &["https://example.com/", "https://example.com/login", "ada", "user", "pass"]), 1_765_843_200_000, json!({"password": "pässword", "realm": "https://example.com/", "user": "ada"})),
        Contents::deletion(Key::new("item", "", "ffeeddcc-bbaa-9988-7766-554433221100"), 1_765_843_200_001, Some("favorites".into())),
        Contents::new(Key::new("visit", "00112233-4455-6677-8899-aabbccddeeff", "1"), 1_765_843_200_002, json!({"title": "x".repeat(5000), "url": "https://example.com/"})),
        Contents::new(Key::new("profile", "", "00112233-4455-6677-8899-aabbccddeeff"), 1_765_843_200_003, json!({"title": "仕事"})),
        Contents { format: 2, ..Contents::new(Key::new("setting", "", "a setting of a newer app"), 1_765_843_200_004, json!({"value": 1})) },
    ];
    let records = contents.map(|c| {
        let text = serde_json::to_string(&c).unwrap();
        json!({"contents": text, "nonce": Bytes(nonce), "record": c.seal_with(&account, &master, nonce)})
    });

    json!({
        "about": "Known values for docs/sync-protocol.md, sections 3 and 4. Bytes are base64url without padding. `contents` is the exact text before padding.",
        "account": Bytes(account),
        "master": {"number": number, "key": Bytes(count::<32>(0)), "id_key": Bytes(*master.ids()), "key_proof": master.proof()},
        "passwords": passwords,
        "recovery": recovery,
        "old_key": {"number": 1, "key": Bytes(count::<32>(0x80)),
                    "sealed": fixed(&master.old_keys(), &crate::crypto::old_key_context(&account, 1), &count::<32>(0x80), nonce)},
        "records": records,
    })
}

/// Is everything of an older file still in the new one?
fn keeps(new: &Value, old: &Value) -> bool {
    match (new, old) {
        (Value::Object(new), Value::Object(old)) => old.iter().all(|(k, v)| new.get(k).is_some_and(|n| keeps(n, v))),
        (Value::Array(new), Value::Array(old)) => old.iter().all(|v| new.iter().any(|n| keeps(n, v))),
        _ => new == old,
    }
}

/// `VECTORS` is the file of an earlier version, which may have fewer values but no other ones.
#[test]
fn vectors_are_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/sync-protocol/vectors.json");
    let new = vectors();
    let text = serde_json::to_string_pretty(&new).unwrap() + "\n";
    if std::env::var("WRITE_VECTORS").is_ok() {
        std::fs::write(path, &text).unwrap();
    }
    if let Ok(earlier) = std::env::var("VECTORS") {
        let old = serde_json::from_slice(&std::fs::read(earlier).unwrap()).unwrap();
        return assert!(keeps(&new, &old), "the formulas no longer give the values of the earlier version");
    }
    assert!(std::fs::read_to_string(path).unwrap() == text, "the formulas no longer give the published values");
}
