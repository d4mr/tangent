//! Bookmarks, saved tabs, folders and Split Views (section 8.1), which are all bookmarks to Chromium.
//!
//! Tangent keeps saved tabs in a hidden folder of the profile, with one folder for favorites and one for each space. Those folders aren't
//! records. They are recognised by what Tangent wrote on them, and their IDs are different on each device.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use url::Url;

use crate::position;
use crate::proto::Message;
use crate::types::{self, Type};

pub const BAR: &str = "0bc5d13f-2cba-5d74-951f-3f233fe6c908";
pub const OTHER: &str = "82b081ec-3dd3-529c-8475-ab6c344590dd";
const MOBILE: &str = "4cf2e351-0e85-532b-bb37-df045d8f8d0f";

/// Chromium's own folders, which it wants to hear about first, by the names its server uses.
pub const PERMANENT: [&str; 3] = ["bookmark_bar", "other_bookmarks", "synced_bookmarks"];

const LARGEST_ICON: usize = 4096;
const LONGEST_OLD_TITLE: usize = 255;

/// What one of Tangent's own folders is for.
#[derive(Debug, Clone, PartialEq)]
pub enum Own {
    Root,
    Favorites,
    /// With what the space is called on this device.
    Space(String),
}

/// Something in Chromium's bookmarks.
pub struct Item {
    pub id: String,
    pub parent: String,
    pub position: Vec<u8>,
    /// Without `parent`, `profile` and `order`, which depend on what else there is.
    pub value: Value,
    /// Which live tab it is. This is only known to this device.
    pub tab: Option<String>,
}

pub enum Found {
    Own { id: String, what: Own },
    Item(Item),
}

/// Where Chromium's own folders are in the protocol.
pub fn permanent(id: &str) -> Option<&'static str> {
    match id {
        BAR => Some("bar"),
        OTHER | MOBILE => Some("bookmarks"),
        _ => None,
    }
}

pub fn read(m: &Message) -> Option<Found> {
    let id = m.text(10)?.to_string();
    let metas = m.messages(6);
    let meta = |key: &str| metas.iter().find(|e| e.text(1) == Some(key)).map(|e| e.text(2).unwrap_or("").to_string());
    let what = if meta("tangent.root").is_some() {
        Some(Own::Root)
    } else if meta("tangent.favorites").is_some() {
        Some(Own::Favorites)
    } else {
        meta("tangent.space_uuid").map(Own::Space)
    };
    if let Some(what) = what {
        return Some(Found::Own { id, what });
    }

    let mut rest = m.clone();
    for e in &metas {
        if !matches!(e.text(1), Some("tangent.tab_uuid" | "tangent.icon" | "tangent.split.layout" | "tangent.split.ratio") | None) {
            rest.add(60_000, e.clone()); // Goes back to 6 below, once the known ones are dropped.
        }
    }
    let others = rest.messages(60_000);
    rest.remove(&[6, 60_000]);
    let mut value = types::read(Type::Bookmarks, &rest);
    if !others.is_empty() {
        let mut kept = value["x-chromium"]["rest"].as_str().and_then(Message::from_base64).unwrap_or_default();
        others.into_iter().for_each(|e| kept.add(6, e));
        value["x-chromium"] = json!({"rest": kept.to_base64()});
    }
    let link = m.number(15) == Some(1);
    value["type"] = json!(if link { "link" } else { "folder" });
    value["title"] = json!(m.bytes(11).or(m.bytes(3)).map(String::from_utf8_lossy).unwrap_or_default());
    value["url"] = json!(m.text(1));
    value["icon"] = json!(meta("tangent.icon").filter(|i| !i.is_empty()));
    value["favicon"] = json!(m.bytes(2).filter(|b| !b.is_empty() && b.len() <= LARGEST_ICON).map(|b| URL_SAFE_NO_PAD.encode(b)));
    let layout = meta("tangent.split.layout").map(|l| l.replace('_', "-")).filter(|l| matches!(l.as_str(), "side-by-side" | "stacked"));
    let ratio: Option<f64> = meta("tangent.split.ratio").and_then(|r| r.parse().ok());
    value["share"] = json!(ratio.filter(|_| layout.is_some()).map(|r| (r * 10_000.0).round().clamp(1.0, 9999.0) as i64));
    value["split"] = json!(layout);
    Some(Found::Item(Item {
        id,
        parent: m.text(14).unwrap_or(OTHER).into(),
        position: position::read(&m.message(16)?)?,
        value,
        tab: meta("tangent.tab_uuid"),
    }))
}

/// `None` if Chromium couldn't take it.
pub fn write(item: &Item) -> Option<Message> {
    let value = &item.value;
    let text = |field: &str| value[field].as_str().unwrap_or("");
    let mut m = types::write(Type::Bookmarks, &item.id, value)?;
    let others = m.messages(6);
    m.remove(&[6]);
    let link = value["type"] == "link";
    m.add(15, if link { 1 } else { 2 });
    if link {
        m.add(1, Url::parse(text("url")).ok()?.as_str());
        match URL_SAFE_NO_PAD.decode(text("favicon")) {
            Ok(icon) if !icon.is_empty() => m.add(2, icon),
            _ => m.remove(&[5]), // an address of an icon without the icon is an error to Chromium
        }
    } else {
        m.remove(&[5]);
    }
    m.add(3, old_title(text("title")).as_str());
    m.add(11, text("title"));
    m.add(10, item.id.as_str());
    m.add(14, item.parent.as_str());
    m.add(16, position::write(item.position.clone()));
    let mut meta = |key: &str, text: &str| {
        let mut e = Message::default();
        e.add(1, key);
        e.add(2, text);
        m.add(6, e);
    };
    if !text("icon").is_empty() {
        meta("tangent.icon", text("icon"));
    }
    if let Some(tab) = &item.tab {
        meta("tangent.tab_uuid", tab);
    }
    if !link && matches!(text("split"), "side-by-side" | "stacked") {
        meta("tangent.split.layout", &text("split").replace('-', "_"));
        let share = value["share"].as_i64().filter(|s| (1..10_000).contains(s)).unwrap_or(5000);
        meta("tangent.split.ratio", &(share as f64 / 10_000.0).to_string());
    }
    let mut seen = std::collections::HashSet::new();
    for other in others.into_iter().filter(|e| e.text(1).is_some_and(|key| !key.starts_with("tangent.") && seen.insert(key.to_string()))) {
        m.add(6, other);
    }
    Some(m)
}

/// Everything about an item that Chromium shows, with its place as it's called there.
pub fn shown(value: &Value, parent: &str, position: &[u8]) -> Value {
    let mut core = core(value);
    (core["parent"], core["order"]) = (json!(parent), json!(position));
    core
}

/// Without its place, and without the website's icon, which changes by itself.
pub fn core(value: &Value) -> Value {
    let mut core = types::core(Type::Bookmarks, value);
    if let Value::Object(fields) = &mut core {
        for field in ["parent", "profile", "order", "favicon"] {
            fields.remove(field);
        }
        // These say the same.
        fields.retain(|name, v| !(name == "title" && v == "") && !(name == "share" && v == 5000));
    }
    core
}

/// `FullTitleToLegacyCanonicalizedTitle`: names that were once special end with a space, and it isn't longer than 255 bytes.
fn old_title(title: &str) -> String {
    let special = matches!(title.trim_end_matches(' '), "" | "." | "..");
    let mut title = if special { format!("{title} ") } else { title.to_string() };
    let mut end = title.len().min(LONGEST_OLD_TITLE);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    title.truncate(end);
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42";

    fn item(value: Value) -> Item {
        Item { id: ID.into(), parent: BAR.into(), position: position::from_order("48", ID), value, tab: None }
    }

    fn back(i: &Item) -> Item {
        match read(&Message::read(&write(i).unwrap().write()).unwrap()) {
            Some(Found::Item(i)) => i,
            _ => panic!("not an item"),
        }
    }

    #[test]
    fn everything_about_an_item_survives() {
        let link = json!({"type": "link", "title": "Ä title", "url": "https://a.example/", "icon": "phosphor:cat", "favicon": "iVBORw0", "added": 1_765_843_200_000_i64});
        let split = json!({"type": "folder", "title": "", "split": "side-by-side", "share": 3333, "added": 5});
        let stacked = json!({"type": "folder", "split": "stacked"});
        for value in [link, split, stacked, json!({"type": "folder", "title": ".."})] {
            let mut sent = item(value);
            sent.tab = Some("a tab".into());
            let got = back(&sent);
            assert_eq!((&got.id, &got.parent, &got.position, &got.tab), (&sent.id, &sent.parent, &sent.position, &sent.tab));
            assert_eq!(core(&got.value), core(&sent.value));
            assert_eq!(got.value["favicon"].as_str(), sent.value["favicon"].as_str());
        }
    }

    #[test]
    fn what_other_software_wrote_on_a_bookmark_survives() {
        let mut m = write(&item(json!({"type": "link", "url": "https://a.example/", "favicon": "iVBORw0"}))).unwrap();
        for (key, text) in [("other", "1"), ("tangent.tab_uuid", "t")] {
            let mut e = Message::default();
            e.add(1, key);
            e.add(2, text);
            m.add(6, e);
        }
        m.add(5, "https://a.example/icon.png");
        m.add(77, "new");
        let Some(Found::Item(read)) = read(&m) else { panic!() };
        assert!(!read.value.to_string().contains("tab_uuid"), "which tab it is stays on this device");
        let again = write(&Item { tab: None, ..read }).unwrap();
        assert_eq!((again.text(5), again.text(77)), (Some("https://a.example/icon.png"), Some("new")));
        assert_eq!(again.messages(6).iter().map(|e| e.text(1).unwrap().to_string()).collect::<Vec<_>>(), ["other"]);
    }

    #[test]
    fn changes_that_happen_by_themselves_are_no_edits() {
        let with = |favicon: &str, icon: &str| {
            let mut m = write(&item(json!({"type": "link", "url": "https://a.example/", "favicon": favicon}))).unwrap();
            m.set(5, icon);
            m.set(17, 5);
            let Some(Found::Item(i)) = read(&m) else { panic!() };
            core(&i.value)
        };
        assert_eq!(with("iVBORw0", "https://a.example/1.png"), with("iVBORw1", "https://a.example/2.png"));
    }

    #[test]
    fn tangents_own_folders_are_recognised() {
        for (key, text, what) in [("tangent.root", "1", Own::Root), ("tangent.favorites", "1", Own::Favorites), ("tangent.space_uuid", "s", Own::Space("s".into()))] {
            let mut m = write(&item(json!({"type": "folder"}))).unwrap();
            let mut e = Message::default();
            e.add(1, key);
            e.add(2, text);
            m.add(6, e);
            assert!(matches!(read(&m), Some(Found::Own { id, what: w }) if id == ID && w == what));
        }
    }

    #[test]
    fn links_chromium_would_refuse_are_left_out() {
        for url in ["", "no address", "//a"] {
            assert!(write(&item(json!({"type": "link", "url": url}))).is_none());
        }
        assert_eq!(old_title(&"é".repeat(200)).len(), 254);
        assert_eq!([old_title(""), old_title(".. "), old_title("...")], [" ", "..  ", "..."]);
    }
}
