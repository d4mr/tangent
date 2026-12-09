//! Read-only, zero-prompt macOS browser & multi-profile preflight discovery.
//!
//! Security & Reliability invariants:
//! - NEVER triggers macOS Keychain prompts or decrypts credentials/cookies.
//! - NEVER opens SQLite databases in write mode or reads raw cookie/password rows.
//! - Classifies `io::ErrorKind::PermissionDenied` (macOS App Data Protection / TCC)
//!   explicitly as `PermissionGatedBrowser` instead of dropping or panicking.
//! - Enforces hard file-size and recursion caps so malformed or huge files fail
//!   closed without stalling startup.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    AccessState, BrowserKind, DiscoveredSpace, DiscoverySnapshot, PermissionGatedBrowser,
    SourceCategories, SourceProfile,
};

const MAX_LOCAL_STATE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BOOKMARKS_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ARC_SIDEBAR_BYTES: u64 = 32 * 1024 * 1024;
const MAX_PROFILES_INI_BYTES: u64 = 1024 * 1024;
const MAX_BOOKMARK_DEPTH: usize = 32;

/// Discover installed browsers under `~/Library/Application Support` on macOS.
pub fn discover_local_browsers() -> DiscoverySnapshot {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return DiscoverySnapshot::default();
    };
    let app_support = home.join("Library").join("Application Support");
    discover_browsers_in(&app_support)
}

/// Discover browsers relative to an arbitrary Application Support root
/// (used by both production discovery and deterministic unit tests).
pub fn discover_browsers_in(app_support: &Path) -> DiscoverySnapshot {
    let mut snapshot = DiscoverySnapshot::default();

    // 1. Arc (StorableSidebar.json + Arc/User Data/Local State)
    discover_arc(app_support, &mut snapshot);

    // 2. Chromium-family browsers (Local State + per-profile Bookmarks/DB probes)
    let chromium_roots = [
        (BrowserKind::Chrome, app_support.join("Google").join("Chrome")),
        (BrowserKind::Dia, app_support.join("Dia").join("User Data")),
        (
            BrowserKind::Brave,
            app_support.join("BraveSoftware").join("Brave-Browser"),
        ),
        (BrowserKind::Edge, app_support.join("Microsoft Edge")),
    ];
    for (browser, root) in chromium_roots {
        discover_chromium_family(browser, &root, &mut snapshot);
    }

    // 3. Gecko-family browsers (Firefox, Zen via profiles.ini)
    let gecko_roots = [
        (BrowserKind::Firefox, app_support.join("Firefox")),
        (BrowserKind::Zen, app_support.join("zen")),
    ];
    for (browser, root) in gecko_roots {
        discover_gecko_family(browser, &root, &mut snapshot);
    }

    snapshot
}

enum BoundedRead {
    Ok(String),
    Missing,
    PermissionDenied,
    TooLarge(u64),
    Error(String),
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> BoundedRead {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return BoundedRead::Missing,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return BoundedRead::PermissionDenied,
        Err(e) => return BoundedRead::Error(e.to_string()),
    };
    if meta.len() > max_bytes {
        return BoundedRead::TooLarge(meta.len());
    }
    match fs::read_to_string(path) {
        Ok(text) => BoundedRead::Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => BoundedRead::Missing,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => BoundedRead::PermissionDenied,
        Err(e) => BoundedRead::Error(e.to_string()),
    }
}

fn file_present_nonempty(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn probe_chromium_profile_files(profile_dir: &Path) -> (usize, bool, bool, bool) {
    let bookmarks_count = match read_bounded_utf8(&profile_dir.join("Bookmarks"), MAX_BOOKMARKS_BYTES)
    {
        BoundedRead::Ok(text) => count_chromium_bookmarks_json(&text),
        _ => 0,
    };
    let has_history = file_present_nonempty(&profile_dir.join("History"));
    let has_logins = file_present_nonempty(&profile_dir.join("Login Data"))
        || file_present_nonempty(&profile_dir.join("Login Data For Account"));
    let has_sessions = file_present_nonempty(&profile_dir.join("Network").join("Cookies"))
        || file_present_nonempty(&profile_dir.join("Cookies"));
    (bookmarks_count, has_history, has_logins, has_sessions)
}

fn count_chromium_bookmarks_json(text: &str) -> usize {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return 0;
    };
    let Some(roots) = root.get("roots").and_then(Value::as_object) else {
        return 0;
    };
    let mut total = 0usize;
    for key in ["bookmark_bar", "other", "synced"] {
        if let Some(node) = roots.get(key) {
            total = total.saturating_add(count_bookmark_node(node, 0));
        }
    }
    total
}

fn count_bookmark_node(node: &Value, depth: usize) -> usize {
    if depth > MAX_BOOKMARK_DEPTH {
        return 0;
    }
    let Some(obj) = node.as_object() else {
        return 0;
    };
    match obj.get("type").and_then(Value::as_str) {
        Some("url") => usize::from(
            obj.get("url")
                .and_then(Value::as_str)
                .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://")),
        ),
        Some("folder") | None => obj
            .get("children")
            .and_then(Value::as_array)
            .map(|children| {
                children
                    .iter()
                    .fold(0usize, |acc, child| {
                        acc.saturating_add(count_bookmark_node(child, depth + 1))
                    })
            })
            .unwrap_or(0),
        _ => 0,
    }
}

/// Parse Chromium `Local State` -> list of `(dir_name, display_name)` sorted
/// stably (`Default` first, then alphabetical by dir_name).
fn parse_chromium_local_state(text: &str) -> Result<Vec<(String, String)>, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let Some(info_cache) = value
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(Value::as_object)
    else {
        return Ok(Vec::new());
    };

    let mut profiles: Vec<(String, String)> = info_cache
        .iter()
        .filter(|(dir_name, _)| {
            !dir_name.eq_ignore_ascii_case("Guest Profile")
                && !dir_name.eq_ignore_ascii_case("System Profile")
        })
        .map(|(dir_name, entry)| {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    entry
                        .get("gaia_given_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or(dir_name.as_str())
                .trim()
                .to_string();
            (dir_name.clone(), name)
        })
        .collect();

    profiles.sort_by(|a, b| {
        let a_default = a.0 == "Default";
        let b_default = b.0 == "Default";
        b_default.cmp(&a_default).then_with(|| a.0.cmp(&b.0))
    });
    Ok(profiles)
}

fn discover_chromium_family(
    browser: BrowserKind,
    root: &Path,
    snapshot: &mut DiscoverySnapshot,
) {
    if !root.exists() {
        return;
    }
    let local_state_path = root.join("Local State");
    let profiles = match read_bounded_utf8(&local_state_path, MAX_LOCAL_STATE_BYTES) {
        BoundedRead::Ok(text) => match parse_chromium_local_state(&text) {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => vec![("Default".to_string(), "Default".to_string())],
            Err(reason) => {
                snapshot.sources.push(SourceProfile {
                    id: format!("{}:Default", browser.short_code()),
                    browser,
                    profile_dir_name: "Default".to_string(),
                    display_name: "Default".to_string(),
                    profile_path: root.join("Default"),
                    access: AccessState::Corrupt { reason },
                    categories: SourceCategories::default(),
                });
                return;
            }
        },
        BoundedRead::PermissionDenied => {
            snapshot.permission_gated.push(PermissionGatedBrowser {
                browser,
                path: root.to_path_buf(),
            });
            return;
        }
        BoundedRead::Missing => {
            if root.join("Default").is_dir() {
                vec![("Default".to_string(), "Default".to_string())]
            } else {
                return;
            }
        }
        BoundedRead::TooLarge(bytes) => {
            snapshot.sources.push(SourceProfile {
                id: format!("{}:Default", browser.short_code()),
                browser,
                profile_dir_name: "Default".to_string(),
                display_name: "Default".to_string(),
                profile_path: root.join("Default"),
                access: AccessState::Corrupt {
                    reason: format!("Local State exceeds safety limit ({bytes} bytes)"),
                },
                categories: SourceCategories::default(),
            });
            return;
        }
        BoundedRead::Error(reason) => {
            snapshot.sources.push(SourceProfile {
                id: format!("{}:Default", browser.short_code()),
                browser,
                profile_dir_name: "Default".to_string(),
                display_name: "Default".to_string(),
                profile_path: root.join("Default"),
                access: AccessState::Corrupt { reason },
                categories: SourceCategories::default(),
            });
            return;
        }
    };

    for (dir_name, display_name) in profiles {
        let profile_path = root.join(&dir_name);
        if !profile_path.is_dir() {
            continue;
        }
        let (bookmarks_count, has_history, has_logins, has_sessions) =
            probe_chromium_profile_files(&profile_path);
        let categories = SourceCategories {
            spaces: Vec::new(),
            favorites_count: 0,
            bookmarks_count,
            has_history,
            has_logins,
            has_sessions,
        };
        if !categories.has_any_importable_data() {
            continue;
        }
        snapshot.sources.push(SourceProfile {
            id: format!("{}:{dir_name}", browser.short_code()),
            browser,
            profile_dir_name: dir_name,
            display_name,
            profile_path,
            access: AccessState::Readable,
            categories,
        });
    }
}

/// Parsed Arc sidebar spaces & top-app favorite counts grouped by Arc Chromium
/// profile directory name (`"Default"`, `"Profile 1"`, ...).
struct ArcSidebarSummary {
    spaces_by_profile: BTreeMap<String, Vec<DiscoveredSpace>>,
    favorites_by_profile: BTreeMap<String, usize>,
}

fn parse_arc_storable_sidebar(text: &str) -> Result<ArcSidebarSummary, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let containers = root
        .get("sidebar")
        .and_then(|s| s.get("containers"))
        .and_then(Value::as_array)
        .ok_or_else(|| "missing sidebar.containers".to_string())?;

    let mut summary = ArcSidebarSummary {
        spaces_by_profile: BTreeMap::new(),
        favorites_by_profile: BTreeMap::new(),
    };

    // Arc stores alternating [id_string, object_dict, ...] arrays inside container[1].
    for container in containers {
        let Some(obj) = container.as_object() else {
            continue;
        };
        let Some(spaces_arr) = obj.get("spaces").and_then(Value::as_array) else {
            continue;
        };

        // Map item parentID -> count of tab items so each space knows how many
        // saved items belong to its pinned container.
        let mut parent_tab_counts: HashMap<String, usize> = HashMap::new();
        let mut item_children: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(items_arr) = obj.get("items").and_then(Value::as_array) {
            for entry in items_arr {
                let Some(item) = entry.as_object() else {
                    continue;
                };
                let id = item.get("id").and_then(Value::as_str);
                let parent = item.get("parentID").and_then(Value::as_str);
                let is_tab = item
                    .get("data")
                    .and_then(|d| d.get("tab"))
                    .is_some();
                if let Some(parent_id) = parent {
                    if is_tab {
                        *parent_tab_counts.entry(parent_id.to_string()).or_insert(0) += 1;
                    }
                    if let Some(item_id) = id {
                        item_children
                            .entry(parent_id.to_string())
                            .or_default()
                            .push(item_id.to_string());
                    }
                }
            }
        }

        // Count direct + nested tab items under a container ID (bounded BFS).
        let count_under = |root_id: &str| -> usize {
            let mut total = 0usize;
            let mut queue = vec![root_id.to_string()];
            let mut visited = 0usize;
            while let Some(curr) = queue.pop() {
                visited += 1;
                if visited > 4096 {
                    break;
                }
                if let Some(&tabs) = parent_tab_counts.get(&curr) {
                    total = total.saturating_add(tabs);
                }
                if let Some(children) = item_children.get(&curr) {
                    for child in children {
                        queue.push(child.clone());
                    }
                }
            }
            total
        };

        // TopApps (Favorites) container IDs are stored as alternating [profile_key_dict, container_id].
        if let Some(top_apps) = obj.get("topAppsContainerIDs").and_then(Value::as_array) {
            let mut iter = top_apps.iter();
            while let Some(first) = iter.next() {
                if let Some(key_obj) = first.as_object() {
                    if let Some(container_id) = iter.next().and_then(Value::as_str) {
                        let profile_dir = extract_arc_profile_dir(key_obj);
                        let count = count_under(container_id);
                        *summary.favorites_by_profile.entry(profile_dir).or_insert(0) += count;
                    }
                }
            }
        }

        for entry in spaces_arr {
            let Some(space) = entry.as_object() else {
                continue;
            };
            let Some(space_id) = space.get("id").and_then(Value::as_str) else {
                continue;
            };
            let title = space
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or("Space")
                .to_string();

            let profile_dir = space
                .get("profile")
                .and_then(Value::as_object)
                .map(extract_arc_profile_dir)
                .unwrap_or_else(|| "Default".to_string());

            let mut saved_items = 0usize;
            if let Some(cids) = space.get("containerIDs").and_then(Value::as_array) {
                for cid in cids {
                    if let Some(id_str) = cid.as_str() {
                        if id_str != "pinned" && id_str != "unpinned" {
                            saved_items = saved_items.saturating_add(count_under(id_str));
                        }
                    }
                }
            }

            let has_favorites = summary
                .favorites_by_profile
                .get(&profile_dir)
                .copied()
                .unwrap_or(0)
                > 0;

            summary
                .spaces_by_profile
                .entry(profile_dir)
                .or_default()
                .push(DiscoveredSpace {
                    source_space_id: space_id.to_string(),
                    title,
                    saved_items,
                    has_favorites,
                });
        }
    }

    Ok(summary)
}

fn extract_arc_profile_dir(profile_obj: &serde_json::Map<String, Value>) -> String {
    if profile_obj.contains_key("default") {
        return "Default".to_string();
    }
    if let Some(custom) = profile_obj.get("custom").and_then(Value::as_object) {
        if let Some(dir) = custom
            .get("_0")
            .and_then(Value::as_object)
            .and_then(|inner| inner.get("directoryBasename"))
            .and_then(Value::as_str)
            .or_else(|| custom.get("_0").and_then(Value::as_str))
        {
            if !dir.trim().is_empty() {
                return dir.trim().to_string();
            }
        }
    }
    "Default".to_string()
}

fn discover_arc(app_support: &Path, snapshot: &mut DiscoverySnapshot) {
    let arc_root = app_support.join("Arc");
    if !arc_root.exists() {
        return;
    }

    let sidebar_path = arc_root.join("StorableSidebar.json");
    let sidebar = match read_bounded_utf8(&sidebar_path, MAX_ARC_SIDEBAR_BYTES) {
        BoundedRead::Ok(text) => parse_arc_storable_sidebar(&text).ok(),
        BoundedRead::PermissionDenied => {
            snapshot.permission_gated.push(PermissionGatedBrowser {
                browser: BrowserKind::Arc,
                path: arc_root,
            });
            return;
        }
        _ => None,
    };

    let user_data = arc_root.join("User Data");
    let local_state_profiles =
        match read_bounded_utf8(&user_data.join("Local State"), MAX_LOCAL_STATE_BYTES) {
            BoundedRead::Ok(text) => parse_chromium_local_state(&text).unwrap_or_default(),
            BoundedRead::PermissionDenied => {
                snapshot.permission_gated.push(PermissionGatedBrowser {
                    browser: BrowserKind::Arc,
                    path: user_data,
                });
                return;
            }
            _ => Vec::new(),
        };

    // Union profile directory names from Local State and StorableSidebar.json
    let mut profile_names: BTreeMap<String, String> = BTreeMap::new();
    for (dir_name, display_name) in local_state_profiles {
        profile_names.insert(dir_name, display_name);
    }
    if let Some(ref sb) = sidebar {
        for dir_name in sb.spaces_by_profile.keys() {
            profile_names
                .entry(dir_name.clone())
                .or_insert_with(|| dir_name.clone());
        }
    }
    if profile_names.is_empty() && user_data.join("Default").is_dir() {
        profile_names.insert("Default".to_string(), "Personal".to_string());
    }

    // Order Default first, then alphabetical.
    let mut ordered: Vec<(String, String)> = profile_names.into_iter().collect();
    ordered.sort_by(|a, b| {
        let a_def = a.0 == "Default";
        let b_def = b.0 == "Default";
        b_def.cmp(&a_def).then_with(|| a.0.cmp(&b.0))
    });

    for (dir_name, display_name) in ordered {
        let profile_path = user_data.join(&dir_name);
        let (bookmarks_count, has_history, has_logins, has_sessions) = if profile_path.is_dir() {
            probe_chromium_profile_files(&profile_path)
        } else {
            (0, false, false, false)
        };
        let spaces = sidebar
            .as_ref()
            .and_then(|sb| sb.spaces_by_profile.get(&dir_name))
            .cloned()
            .unwrap_or_default();
        let favorites_count = sidebar
            .as_ref()
            .and_then(|sb| sb.favorites_by_profile.get(&dir_name).copied())
            .unwrap_or(0);

        let categories = SourceCategories {
            spaces,
            favorites_count,
            bookmarks_count,
            has_history,
            has_logins,
            has_sessions,
        };
        if !categories.has_any_importable_data() {
            continue;
        }
        snapshot.sources.push(SourceProfile {
            id: format!("arc:{dir_name}"),
            browser: BrowserKind::Arc,
            profile_dir_name: dir_name,
            display_name,
            profile_path,
            access: AccessState::Readable,
            categories,
        });
    }
}

/// Parse Gecko `profiles.ini` into `(dir_key, display_name, absolute_path)`.
fn parse_gecko_profiles_ini(root: &Path, text: &str) -> Vec<(String, String, PathBuf)> {
    let mut sections: Vec<HashMap<String, String>> = Vec::new();
    let mut current: Option<HashMap<String, String>> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(sec) = current.take() {
                sections.push(sec);
            }
            let header = &line[1..line.len() - 1];
            if header.starts_with("Profile") {
                current = Some(HashMap::new());
            }
        } else if let Some(sec) = current.as_mut() {
            if let Some((k, v)) = line.split_once('=') {
                sec.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    if let Some(sec) = current.take() {
        sections.push(sec);
    }

    let mut out = Vec::new();
    for sec in sections {
        let Some(raw_path) = sec.get("Path") else {
            continue;
        };
        let is_relative = sec
            .get("IsRelative")
            .map(|v| v == "1")
            .unwrap_or(true);
        let profile_path = if is_relative {
            root.join(raw_path)
        } else {
            PathBuf::from(raw_path)
        };
        let dir_key = profile_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw_path.as_str())
            .to_string();
        let display_name = sec
            .get("Name")
            .filter(|n| !n.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| dir_key.clone());
        out.push((dir_key, display_name, profile_path));
    }
    out
}

fn discover_gecko_family(browser: BrowserKind, root: &Path, snapshot: &mut DiscoverySnapshot) {
    if !root.exists() {
        return;
    }
    let ini_path = root.join("profiles.ini");
    let text = match read_bounded_utf8(&ini_path, MAX_PROFILES_INI_BYTES) {
        BoundedRead::Ok(t) => t,
        BoundedRead::PermissionDenied => {
            snapshot.permission_gated.push(PermissionGatedBrowser {
                browser,
                path: root.to_path_buf(),
            });
            return;
        }
        _ => return,
    };

    for (dir_key, display_name, profile_path) in parse_gecko_profiles_ini(root, &text) {
        if !profile_path.is_dir() {
            continue;
        }
        let has_places = file_present_nonempty(&profile_path.join("places.sqlite"));
        let has_logins = file_present_nonempty(&profile_path.join("logins.json"));
        let has_sessions = file_present_nonempty(&profile_path.join("cookies.sqlite"));
        let categories = SourceCategories {
            spaces: Vec::new(),
            favorites_count: 0,
            bookmarks_count: 0,
            has_history: has_places,
            has_logins,
            has_sessions,
        };
        if !categories.has_any_importable_data() {
            continue;
        }
        snapshot.sources.push(SourceProfile {
            id: format!("{}:{dir_key}", browser.short_code()),
            browser,
            profile_dir_name: dir_key,
            display_name,
            profile_path,
            access: AccessState::Readable,
            categories,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tangent_onboarding_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_arc_sidebar_multi_profile_and_chrome_multi_profile_fixtures() {
        let root = make_temp_root("multi");

        // --- Arc fixture ---
        let arc_root = root.join("Arc");
        let arc_ud = arc_root.join("User Data");
        fs::create_dir_all(arc_ud.join("Default").join("Network")).unwrap();
        fs::create_dir_all(arc_ud.join("Profile 1").join("Network")).unwrap();

        fs::write(
            arc_ud.join("Local State"),
            r#"{
              "profile": {
                "info_cache": {
                  "Default": { "name": "Personal" },
                  "Profile 1": { "name": "Work" }
                }
              }
            }"#,
        )
        .unwrap();
        fs::write(arc_ud.join("Default").join("History"), b"sqlite").unwrap();
        fs::write(arc_ud.join("Default").join("Login Data"), b"sqlite").unwrap();
        fs::write(
            arc_ud.join("Default").join("Network").join("Cookies"),
            b"sqlite",
        )
        .unwrap();
        fs::write(arc_ud.join("Profile 1").join("History"), b"sqlite").unwrap();

        fs::write(
            arc_root.join("StorableSidebar.json"),
            r#"{
              "sidebar": {
                "containers": [
                  { "global": {} },
                  {
                    "topAppsContainerIDs": [
                      { "default": true }, "top-default"
                    ],
                    "spaces": [
                      "sp-1", {
                        "id": "sp-1",
                        "title": "Home",
                        "profile": { "default": true },
                        "containerIDs": ["pinned", "c-home"]
                      },
                      "sp-2", {
                        "id": "sp-2",
                        "title": "Design",
                        "profile": { "custom": { "_0": { "directoryBasename": "Profile 1" } } },
                        "containerIDs": ["pinned", "c-design"]
                      }
                    ],
                    "items": [
                      "it-1", { "id": "it-1", "parentID": "c-home", "data": { "tab": {} } },
                      "it-2", { "id": "it-2", "parentID": "c-home", "data": { "tab": {} } },
                      "it-3", { "id": "it-3", "parentID": "top-default", "data": { "tab": {} } },
                      "it-4", { "id": "it-4", "parentID": "c-design", "data": { "tab": {} } }
                    ]
                  }
                ]
              }
            }"#,
        )
        .unwrap();

        // --- Chrome fixture ---
        let chrome_root = root.join("Google").join("Chrome");
        fs::create_dir_all(chrome_root.join("Default")).unwrap();
        fs::create_dir_all(chrome_root.join("Profile 1")).unwrap();
        fs::write(
            chrome_root.join("Local State"),
            r#"{
              "profile": {
                "info_cache": {
                  "Default": { "name": "Person 1" },
                  "Profile 1": { "name": "Work" },
                  "Guest Profile": { "name": "Guest" }
                }
              }
            }"#,
        )
        .unwrap();
        fs::write(
            chrome_root.join("Default").join("Bookmarks"),
            r#"{
              "roots": {
                "bookmark_bar": {
                  "type": "folder",
                  "children": [
                    { "type": "url", "url": "https://example.com" },
                    { "type": "url", "url": "javascript:alert(1)" },
                    {
                      "type": "folder",
                      "children": [
                        { "type": "url", "url": "http://localhost:3000" }
                      ]
                    }
                  ]
                }
              }
            }"#,
        )
        .unwrap();
        fs::write(chrome_root.join("Profile 1").join("History"), b"sqlite").unwrap();

        // --- Firefox fixture ---
        let ff_root = root.join("Firefox");
        let ff_prof = ff_root.join("Profiles").join("abc.default-release");
        fs::create_dir_all(&ff_prof).unwrap();
        fs::write(
            ff_root.join("profiles.ini"),
            "[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/abc.default-release\nDefault=1\n",
        )
        .unwrap();
        fs::write(ff_prof.join("places.sqlite"), b"sqlite").unwrap();
        fs::write(ff_prof.join("logins.json"), b"{}").unwrap();

        let snap = discover_browsers_in(&root);
        assert_eq!(snap.sources.len(), 5);

        let arc_personal = snap.sources.iter().find(|s| s.id == "arc:Default").unwrap();
        assert_eq!(arc_personal.display_name, "Personal");
        assert_eq!(arc_personal.categories.spaces.len(), 1);
        assert_eq!(arc_personal.categories.spaces[0].title, "Home");
        assert_eq!(arc_personal.categories.spaces[0].saved_items, 2);
        assert_eq!(arc_personal.categories.favorites_count, 1);

        let arc_work = snap.sources.iter().find(|s| s.id == "arc:Profile 1").unwrap();
        assert_eq!(arc_work.display_name, "Work");
        assert_eq!(arc_work.categories.spaces.len(), 1);
        assert_eq!(arc_work.categories.spaces[0].title, "Design");

        let chrome_def = snap.sources.iter().find(|s| s.id == "chrome:Default").unwrap();
        // javascript: bookmark is excluded; only http/https count.
        assert_eq!(chrome_def.categories.bookmarks_count, 2);

        let ff = snap
            .sources
            .iter()
            .find(|s| s.browser == BrowserKind::Firefox)
            .unwrap();
        assert!(ff.categories.has_history);
        assert!(ff.categories.has_logins);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_local_state_fails_closed_without_panicking() {
        let root = make_temp_root("corrupt");
        let chrome_root = root.join("Google").join("Chrome");
        fs::create_dir_all(chrome_root.join("Default")).unwrap();
        fs::write(chrome_root.join("Local State"), b"{ not valid json").unwrap();

        let snap = discover_browsers_in(&root);
        assert_eq!(snap.sources.len(), 1);
        assert!(matches!(snap.sources[0].access, AccessState::Corrupt { .. }));

        let _ = fs::remove_dir_all(&root);
    }
}
