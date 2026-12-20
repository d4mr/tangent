//! Reports are links. They have no EntryId, insertion slot or local selection.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};
use serde::Deserialize;
use uuid::Uuid;

use super::{Host, ROW_GAP, ROW_HEIGHT, ROW_PITCH, RowWindow, SidebarModel};
use crate::host_event::HostEvent;
use crate::state::{Png, WindowState, ui_prefs};

#[derive(Debug, Deserialize, PartialEq)]
struct Page {
    title: String,
    url: String,
    #[serde(default, deserialize_with = "icon_bytes")]
    favicon: Option<Png>,
}

fn icon_bytes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Png>, D::Error> {
    let Some(bytes) = tangent_sync_browser::TabIcon::deserialize(d)
        .ok()
        .map(|b| b.0)
    else {
        return Ok(None);
    };
    // The reporter writes PNGs at most 32px square. Bound the decoded size
    // before handing a thumbnail from another computer to the image cache.
    if bytes.len() > 4096
        || bytes.len() < 24
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes[16..24]
            .chunks_exact(4)
            .any(|n| !(1..=32).contains(&u32::from_be_bytes(n.try_into().unwrap())))
    {
        return Ok(None);
    }
    Ok(Some(Arc::new(crate::ui_types::PngImage::from_bytes(bytes))))
}

#[derive(Debug, Deserialize, PartialEq)]
struct Report {
    device: String,
    name: String,
    #[serde(deserialize_with = "space_id")]
    space: Uuid,
    profile: String,
    pages: Vec<Page>,
}

fn space_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Uuid, D::Error> {
    String::deserialize(d)?
        .parse()
        .map_err(serde::de::Error::custom)
}

impl Report {
    fn key(&self) -> String {
        format!("TangentRemoteTabs.{}.{}", self.space, self.device)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    report: Rc<Report>,
    open: bool,
}

thread_local! {
    static GROUPS: RefCell<Vec<Group>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn replace(bytes: &[u8]) {
    let mut reports = serde_json::from_slice::<Vec<Report>>(bytes).unwrap_or_default();
    reports.sort_by(|a, b| (&a.name, &a.device).cmp(&(&b.name, &b.device)));
    let changed = GROUPS.with_borrow_mut(|groups| {
        let next: Vec<_> = reports
            .into_iter()
            .filter_map(|mut report| {
                report
                    .pages
                    .retain(|p| tangent_sync_browser::shareable_tab(&p.url));
                if report.pages.is_empty()
                    || report.device.is_empty()
                    || report.name.trim().is_empty()
                {
                    return None;
                }
                let old = groups
                    .iter()
                    .find(|g| g.report.device == report.device && g.report.space == report.space);
                let open = old.map_or_else(|| ui_prefs::read_bool(&report.key()), |g| g.open);
                Some(Group {
                    report: Rc::new(report),
                    open,
                })
            })
            .collect();
        if *groups == next {
            return false;
        }
        *groups = next;
        true
    });
    if changed {
        crate::frame::notify_all_windows();
    }
}

pub(crate) fn capture(state: &WindowState, space: Uuid) -> Vec<Group> {
    if state.seal.refuses_durable() {
        return Vec::new();
    }
    let Some(here) = state.presented_space(space) else {
        return Vec::new();
    };
    GROUPS.with_borrow(|groups| {
        groups
            .iter()
            .filter(|g| g.report.space == space && g.report.profile == here.profile_id)
            .cloned()
            .collect()
    })
}

// A refresh, space switch or sign-out can race a held press.
fn current(host: &Host, report: &Rc<Report>) -> bool {
    let state = host.state.borrow();
    state.active_space_id == Some(report.space)
        && capture(&state, report.space)
            .iter()
            .any(|g| g.report == *report)
}

fn disclose(host: &Host, report: &Rc<Report>, open: bool, act: &mut Act) {
    if !current(host, report) {
        return;
    }
    GROUPS.with_borrow_mut(|groups| {
        if let Some(group) = groups.iter_mut().find(|g| g.report == *report) {
            group.open = open;
        }
    });
    ui_prefs::write_bool(&report.key(), open);
    act.request_frame();
    crate::frame::notify_all_windows();
}

fn control(cx: &Cx, key: String, label: String) -> El {
    let wash = secant_kit::wash(cx.theme());
    row()
        .key(key)
        .fill_width()
        .height(ROW_HEIGHT)
        .shrink(0.)
        .align(Align::Center)
        .gap(8.)
        .padding_xy(9., 0.)
        .radius(8.)
        .role(Role::Button)
        .label(label)
        .focusable()
        .cursor(Cursor::Pointer)
        .hover(move |s| s.fill(wash.rest))
        .pressed(move |s| s.fill(wash.hover))
        .animate_look(secant::motion::SNAPPY)
}

pub(super) fn below(
    cx: &Cx,
    today: El,
    model: &SidebarModel,
    host: &Rc<Host>,
    window: &RowWindow,
    mut top: f32,
) -> El {
    if model.other_macs.is_empty() {
        return today;
    }
    // The native drag probe wraps this entire column. Only the local list
    // inside it participates in drag and drop.
    let mut body = column().fill_width().shrink(0.).gap(ROW_GAP).child(today);
    for group in &model.other_macs {
        let r = &group.report;
        let count = r.pages.len();
        let title = format!("On {}", r.name);
        let label = format!(
            "{title} · {count} {}",
            if count == 1 { "tab" } else { "tabs" }
        );
        let key = r.key();
        let open = group.open;
        let arrow = if open {
            Glyph::ChevronDown
        } else {
            Glyph::ChevronRight
        };
        let header = control(cx, key.clone(), label)
            .expanded(open)
            .child(
                icon(&glyph(arrow))
                    .size(14., 14.)
                    .ink(Ink::Quiet)
                    .decorative(),
            )
            .child(
                text(title)
                    .grow()
                    .truncate()
                    .font_size(13.)
                    .weight(600.)
                    .ink(Ink::Primary),
            )
            .child(
                text(count.to_string())
                    .shrink(0.)
                    .font_size(12.)
                    .ink(Ink::Quiet),
            )
            .on_press({
                let (host, report) = (host.clone(), r.clone());
                move |act| disclose(&host, &report, !open, act)
            });
        let mut section = column().fill_width().shrink(0.).gap(ROW_GAP).child(header);
        top += ROW_PITCH;
        if open {
            section = section.on_key({
                let (host, report) = (host.clone(), r.clone());
                move |act, event| {
                    if event.key != Key::Escape || event.modifiers != Modifiers::NONE {
                        return Handled::No;
                    }
                    disclose(&host, &report, false, act);
                    act.focus_key(&report.key());
                    Handled::Yes
                }
            });
            let mut i = 0;
            while i < count {
                if window.omit(top) {
                    let start = i;
                    while i < count && window.omit(top) {
                        i += 1;
                        top += ROW_PITCH;
                    }
                    section = section.child(RowWindow::spacer(i - start).0);
                    continue;
                }
                let page = &r.pages[i];
                let title = if page.title.trim().is_empty() {
                    &page.url
                } else {
                    &page.title
                };
                let mark = match page
                    .favicon
                    .as_ref()
                    .and_then(super::super::secant_favicons::bitmap)
                {
                    Some(b) => image(&b),
                    None => icon(&glyph(Glyph::Globe)).ink(Ink::Quiet),
                };
                let (host, report) = (host.clone(), r.clone());
                // Secant separates identity components with '/'. A raw URL
                // would alias every other page ending in the same component.
                let address = page.url.replace('%', "%25").replace('/', "%2F");
                let row = control(
                    cx,
                    format!("{key}.{i}.{address}"),
                    format!("Open {title} here"),
                )
                .child(el().width(10.).decorative())
                .child(mark.size(16., 16.).shrink(0.).decorative())
                .child(
                    text(title.clone())
                        .grow()
                        .truncate()
                        .font_size(13.)
                        .ink(Ink::Primary),
                )
                .on_press(move |_| {
                    if current(&host, &report) {
                        host.emit(HostEvent::Navigate {
                            target: "new_tab",
                            input: report.pages[i].url.clone(),
                        });
                    }
                });
                section = section.child(row);
                i += 1;
                top += ROW_PITCH;
            }
        }
        body = body.child(section);
    }
    body
}

pub(super) fn rows(model: &SidebarModel) -> usize {
    model
        .other_macs
        .iter()
        .map(|g| if g.open { 1 + g.report.pages.len() } else { 1 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::behaviour_gate::{SecantDriver, sidebar_seed};
    use crate::frame::test_frame::{SPACE, take_events};
    use crate::state::BROWSER;
    use crate::theme::Appearance;
    use secant::a11y::accesskit::Role as Ax;
    use serde_json::json;

    #[test]
    fn removal_during_a_press_cancels_navigation() {
        use crate::frame::secant_favicons::{bitmap, tests::VALID};
        replace(b"[]");
        let mut driver = SecantDriver::mount_product(sidebar_seed);
        let mut mac = json!({"name":"Mini","device":"mini","profile":"Default","space":SPACE.to_string(),
            "pages":[{"title":"Local file","url":"file:///private"},
                     {"title":"News","url":"https://one.test/","favicon":"invalid"}]});
        replace(json!([mac]).to_string().as_bytes());
        driver.host(|_| {});
        driver.a11y_click(Ax::Button, "On Mini · 1 tab");
        driver.host(|_| {});
        assert!(
            driver
                .a11y()
                .centre(Ax::Button, "Open Local file here")
                .is_none()
        );
        mac["pages"][1]["favicon"] = json!(tangent_sync_browser::TabIcon(VALID.to_vec()));
        replace(json!([mac]).to_string().as_bytes());
        driver.host(|_| {});
        let groups = driver.read(|s| capture(s, SPACE));
        let icon = groups[0].report.pages[0].favicon.as_ref().unwrap();
        assert!(bitmap(icon).is_some());
        let (x, y) = driver.a11y().centre(Ax::Button, "Open News here").unwrap();
        take_events();
        driver.mouse(0, x, y, 0, 0, 1);
        replace(b"[]");
        driver.mouse(1, x, y, 0, 0, 1);
        assert!(take_events().iter().all(|e| !e.contains("new_tab")));
        driver.host(|_| {});
        assert!(
            driver
                .a11y()
                .centre(Ax::Button, "On Mini · 1 tab")
                .is_none()
        );
    }

    #[test]
    fn reports_in_the_product_sidebar() {
        let page = "研究 · دراسة · अध्ययन · ".repeat(30);
        let one = json!({"name":"MacBook","device":"first","profile":"Default","space":SPACE.to_string(),
            "pages":[{"title":page,"url":"https://one.test/"}]});
        let mut two = one.clone();
        two["name"] = json!("Studio");
        two["device"] = json!("second");
        two["pages"] = json!([
            {"title":"News","url":"https://one.test/"},
            {"title":"Map","url":"https://two.test/"}
        ]);
        let heading = "On MacBook · 1 tab";
        let link = format!("Open {page} here");
        for appearance in [Appearance::Light, Appearance::Dark] {
            replace(b"[]");
            let mut driver = SecantDriver::mount_product(|state| {
                sidebar_seed(state);
                state.sidebar_width = 200.0.into();
            });
            BROWSER.with_borrow_mut(|b| b.spaces[0].theme.appearance = appearance);
            driver.host(|_| {});
            let local = driver.read(|s| (s.visible_tabs(SPACE), s.active_tab_id.clone()));
            assert!(driver.a11y().centre(Ax::Button, heading).is_none());
            replace(json!([one]).to_string().as_bytes());
            driver.host(|_| {});
            assert!(driver.a11y().centre(Ax::Button, &link).is_none());
            driver.a11y_click(Ax::Button, heading);
            driver.host(|_| {});
            let (x, y) = driver.a11y().centre(Ax::Button, &link).unwrap();
            assert!(x < 200. && y < 900.);
            take_events();
            driver.mouse(0, x, y, 0, 0, 1);
            driver.mouse(1, x, y, 0, 0, 1);
            assert!(
                take_events()
                    .iter()
                    .any(|e| e.contains("https://one.test/") && e.contains("new_tab"))
            );
            replace(json!([two, one]).to_string().as_bytes());
            driver.host(|_| {});
            assert!(driver.a11y().centre(Ax::Button, &link).is_some());
            assert!(
                driver
                    .a11y()
                    .centre(Ax::Button, "On Studio · 2 tabs")
                    .is_some()
            );
            assert!(driver.a11y().centre(Ax::Button, "Open News here").is_none());
            driver.a11y_click(Ax::Button, "On Studio · 2 tabs");
            driver.host(|_| {});
            assert!(driver.a11y().centre(Ax::Button, "Open News here").is_some());
            // URLs ending with the same path component must still yield
            // distinct siblings when AccessKit updates the open group.
            let mut seen = std::collections::HashSet::new();
            for (_, node) in driver.tree().nodes {
                for child in node.children() {
                    assert!(seen.insert(*child), "duplicate child {child:?}");
                }
            }
            replace(json!([two]).to_string().as_bytes());
            driver.host(|_| {});
            assert!(driver.a11y().centre(Ax::Button, heading).is_none());
            assert_eq!(
                local,
                driver.read(|s| (s.visible_tabs(SPACE), s.active_tab_id.clone()))
            );
            driver.host(|s| {
                s.tabs.clear();
                s.active_tab_id = None;
            });
            assert!(driver.a11y().centre(Ax::Button, "Open News here").is_some());
            BROWSER.with_borrow_mut(|b| b.spaces[0].profile_id = "Rebound".into());
            driver.host(|_| {});
            assert!(driver.a11y().centre(Ax::Button, "Open News here").is_none());
            driver.host(|s| s.install_incognito_seal(SPACE));
            assert!(driver.read(|s| capture(s, SPACE)).is_empty());
        }
        replace(b"[]");
    }
}
