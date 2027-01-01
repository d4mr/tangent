//! Library · Spaces: the kit's overview over the facts of
//! `library_overview.rs`. The columns and what a press means are the
//! app's; the reveal, the keyboard cursor and the drag's light are the
//! kit's. What it asks goes to the root's one overview gateway.

use std::rc::Rc;

use secant::prelude::*;
use secant::theme::Theme;
use secant_kit::chrome::{OverviewPick, overview_column, overview_row, spaces_overview};

use super::library::LibraryPress;
use super::library_overview::{
    OverviewColumnProjection, OverviewEvent, OverviewItem, OverviewProjection,
};
use super::secant_sidebar::{Host, RootRequest};
use crate::host_event::{InsertBefore, TabMenuTarget};

/// The kit's stage: its key is the rect the overview claims from the page.
pub(crate) const STAGE: &str = "overview";

/// The row a press in `column` picked; a folder has none.
fn picked(column: &OverviewColumnProjection, pick: Option<OverviewPick>) -> Option<OverviewItem> {
    let index = match pick? {
        OverviewPick::Saved(row) => row,
        OverviewPick::Tab(tab) => column.saved_count + tab,
    };
    column.rows.get(index)?.item.clone()
}

/// The overview at `width` by `height` (the window's), from the rail's edge.
pub(crate) fn element(
    cx: &mut Cx,
    model: &OverviewProjection,
    host: &Rc<Host>,
    width: f32,
    height: f32,
) -> El {
    let stage = Theme::resolve(model.stage);
    let columns = &model.columns;
    let mut overview = spaces_overview(&stage, "spaces-overview")
        .open(model.wanted)
        .refined(true)
        .area(width.max(0.0), height)
        .from_width(model.panel_width.max(0.0));
    for spec in columns.iter() {
        let theme = Theme::resolve(spec.theme);
        let mut column = overview_column(&theme, spec.name.clone())
            .space_id(spec.id.to_string())
            .profile(spec.profile_key.clone())
            .profile_name(spec.profile_name.clone())
            .current(spec.current)
            .host_bound(spec.host_bound);
        if let Some(icon) = &spec.icon {
            column = column.icon(icon.clone());
        }
        for (index, entry) in spec.rows.iter().enumerate() {
            let mut row = overview_row(entry.title.clone())
                .folder(entry.folder)
                .active(entry.active);
            if let Some(bitmap) = entry
                .favicon
                .as_ref()
                .and_then(super::secant_favicons::bitmap)
            {
                row = row.favicon(&bitmap);
            }
            row = row.anchor(entry.anchor.to_string(), entry.favorite);
            if entry.movable {
                let source = spec.id;
                let target = match &entry.item {
                    Some(OverviewItem::Tab(tab)) => TabMenuTarget::Live {
                        target: tab.clone(),
                    },
                    Some(OverviewItem::Saved(saved)) => TabMenuTarget::Saved {
                        target: saved.clone(),
                    },
                    None => continue,
                };
                let moved = host.clone();
                let favorite = entry.favorite;
                let send = move |id: &str, profile: &str, before: Option<&str>| {
                    let Ok(space) = uuid::Uuid::parse_str(id) else {
                        return;
                    };
                    let Ok(anchor) = before.map(uuid::Uuid::parse_str).transpose() else {
                        return;
                    };
                    moved.request(RootRequest::Overview(OverviewEvent::MoveTab {
                        source,
                        row: target.clone(),
                        space,
                        profile: profile.into(),
                        before: InsertBefore::sibling(anchor),
                        favorite,
                    }));
                };
                row = row.on_place(move |_, id, profile, before| send(id, profile, before));
            }
            column = if index < spec.saved_count {
                column.saved(row)
            } else {
                column.tab(row)
            };
        }
        overview = overview.column(column);
    }
    let ask = |event: OverviewEvent, host: &Rc<Host>| host.request(RootRequest::Overview(event));
    let (go, go_columns) = (host.clone(), columns.clone());
    let back = host.clone();
    let (new_space, close) = (host.clone(), host.clone());
    if model.can_create {
        overview = overview.on_new_space(move |_| ask(OverviewEvent::NewSpace, &new_space));
    }
    overview
        .on_go(move |_, index, pick| {
            if let Some(column) = go_columns.get(index) {
                ask(
                    OverviewEvent::Go {
                        space: column.id,
                        item: picked(column, pick),
                    },
                    &go,
                );
            }
        })
        .on_back(move |_| back.request(RootRequest::Library(LibraryPress::BackFromSpaces)))
        .on_close(move |_| {
            close.request(RootRequest::Library(LibraryPress::Key(
                "escape".to_string(),
                false,
            )))
        })
        .build(cx)
        .left(0.0)
        .top(0.0)
        // A press on the stage leaves the keyboard where it is.
        .press_keeps_focus()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{HostBridge, behaviour_gate::sidebar_seed, test_frame};
    use crate::state::LibrarySection;
    use secant::Input;

    const PERSONAL: &str = "11111111-1111-4111-8111-111111111111";
    const CLIENT: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn overview_only_draws_current_profile_names() {
        use crate::state::{BROWSER, ProfileOption};
        let (mut frame, state) = test_frame::mount(sidebar_seed);
        BROWSER.with_borrow_mut(|browser| {
            browser.spaces[0].profile_id = PERSONAL.into();
            browser.spaces[1].profile_id = CLIENT.into();
            browser.profiles = vec![
                ProfileOption {
                    key: CLIENT.into(),
                    name: "Consulting".into(),
                },
                ProfileOption {
                    key: PERSONAL.into(),
                    name: "Side projects".into(),
                },
            ];
        });
        frame.open_library(LibrarySection::Spaces);
        let host = Host::new(state.clone(), HostBridge::for_window(state));
        let mut ui = Ui::new(
            frame.spaces_overview.projection(true).unwrap().stage,
            move |cx| {
                let model = cx.read::<Option<OverviewProjection>>();
                element(cx, model.as_ref().as_ref().unwrap(), &host, 1200., 780.)
            },
        );
        ui.set_reduced_motion(true);
        let mut draw = |expected: &str| {
            ui.provide(frame.spaces_overview.projection(true));
            ui.frame(1200., 780., 0.016);
            let tree = ui.tree_json();
            let nodes = tree["nodes"].as_array().unwrap();
            // This holds for the fixture's own content only. A title may
            // legitimately contain a UUID, as may internal component paths.
            let accessible = secant::a11y::Bridge::new().full(&ui);
            let rendered = nodes.iter().flat_map(|n| {
                [
                    n["text"].as_str(),
                    n["full_text"].as_str(),
                    n["label"].as_str(),
                ]
            });
            let spoken = accessible
                .nodes
                .iter()
                .flat_map(|(_, n)| [n.label(), n.value(), n.description()]);
            for text in rendered.chain(spoken).flatten() {
                assert!(
                    !text
                        .split(|ch: char| !ch.is_ascii_hexdigit() && ch != '-')
                        .any(|word| uuid::Uuid::parse_str(word).is_ok()),
                    "ID in overview: {text}"
                );
            }
            for (space, name) in [("Home", expected), ("Work", "Side projects")] {
                let prefix = format!("{name} · ");
                assert!(
                    accessible
                        .nodes
                        .iter()
                        .any(|(_, n)| n.label() == Some(name)),
                    "missing chip {name}"
                );
                assert!(
                    accessible
                        .nodes
                        .iter()
                        .any(|(_, n)| n.label() == Some(space)
                            && n.description().is_some_and(|s| s.starts_with(&prefix))),
                    "missing {space} description"
                );
                assert!(nodes.iter().any(|n| n["text"] == name));
                assert!(
                    nodes
                        .iter()
                        .any(|n| n["text"].as_str().is_some_and(|s| s.starts_with(&prefix)))
                );
            }
        };
        draw("Consulting");
        BROWSER.with_borrow_mut(|browser| browser.profiles[0].name = "Design".into());
        draw("Design");
        BROWSER.with_borrow_mut(|browser| {
            browser.profiles.remove(0);
        });
        draw("Profile");
    }

    #[test]
    fn overview_prepares_unbound_spaces_once_per_visit() {
        let (mut frame, _) = test_frame::mount(sidebar_seed);
        crate::state::BROWSER.with(|browser| browser.borrow_mut().spaces[1].host_bound = false);
        test_frame::take_events();
        frame.open_library(LibrarySection::Spaces);
        let model = frame.spaces_overview.projection(true).unwrap();
        assert!(model.columns[0].host_bound && !model.columns[1].host_bound);
        assert!(!model.can_create);
        crate::state::BROWSER.with_borrow_mut(|browser| {
            browser.profiles.push(crate::state::ProfileOption {
                key: "Default".into(),
                name: "Personal".into(),
            });
        });
        assert!(frame.spaces_overview.projection(true).unwrap().can_create);
        frame.sidebar.set_library_section(LibrarySection::Spaces);
        let events = test_frame::take_events();
        assert_eq!(
            events
                .iter()
                .filter(|s| s.contains("spaces_overview_opened"))
                .count(),
            1
        );
        assert!(!events.iter().any(|s| s.contains("space_selected")));
        frame.sidebar.set_library_section(LibrarySection::Media);
        frame.sidebar.set_library_section(LibrarySection::Spaces);
        assert!(
            test_frame::take_events()
                .iter()
                .any(|s| s.contains("spaces_overview_opened"))
        );
    }

    #[test]
    fn an_incognito_window_opens_no_new_space_and_no_theme_picker() {
        for sealed in [false, true] {
            let (mut frame, state) = test_frame::mount(sidebar_seed);
            crate::state::BROWSER.with_borrow_mut(|browser| {
                browser.profiles = vec![crate::state::ProfileOption {
                    key: "Default".into(),
                    name: "Personal".into(),
                }];
            });
            if sealed {
                state
                    .borrow_mut()
                    .install_incognito_seal(uuid::Uuid::from_u128(0xACE));
            }
            let space = state.borrow().active_space_id.unwrap();
            frame.open_theme_picker_for_space(space);
            assert_eq!(frame.theme_picker.is_open(), !sealed);
            frame.open_library(LibrarySection::Spaces);
            assert_eq!(
                frame.spaces_overview.projection(true).unwrap().can_create,
                !sealed
            );
            frame.open_space_draft();
            assert_eq!(frame.space_draft.borrow().is_open(), !sealed);
        }
    }

    #[test]
    fn overview_opens_a_row_before_the_sibling_and_routes_one_reorder() {
        for (name, sibling, kind, field) in [
            ("Mail", "Docs", "favorite_reordered", "before_saved_id"),
            ("Gamma", "Alpha", "tab_reordered", "before_tab_id"),
        ] {
            let (mut frame, state) = test_frame::mount(sidebar_seed);
            frame.open_library(LibrarySection::Spaces);
            let model = frame.spaces_overview.projection(true).unwrap();
            let anchor = model.columns[0]
                .rows
                .iter()
                .find(|r| r.title == sibling)
                .unwrap()
                .anchor;
            let host = Host::new(state.clone(), HostBridge::for_window(state));
            let panel = host.clone();
            let mut ui = Ui::new(model.stage, move |cx| {
                element(cx, &model, &panel, 1100., 780.)
            });
            let step = |ui: &mut Ui| {
                ui.frame(1100., 780., 0.016);
            };
            for _ in 0..40 {
                step(&mut ui);
            }
            let (x, y) = ui.find_label(name).unwrap();
            let (_, top) = ui.find_label(sibling).unwrap();
            ui.input(Input::PointerDown { x, y });
            step(&mut ui);
            ui.input(Input::PointerMove { x: x + 12., y });
            step(&mut ui);
            ui.input(Input::PointerMove { x, y: top - 9. });
            step(&mut ui);
            let mid = ui.find_label(sibling).unwrap().1;
            for _ in 0..30 {
                step(&mut ui);
            }
            let end = ui.find_label(sibling).unwrap().1;
            assert!(
                mid > top && mid < end && (end - top - 36.).abs() < 1.,
                "{name}: {top} -> {mid} -> {end}"
            );
            assert!(host.take_requests().is_empty());
            test_frame::take_events();
            ui.input(Input::PointerUp { x, y: top - 9. });
            step(&mut ui);
            frame.run_root_requests(host.take_requests());
            let events = test_frame::take_events();
            assert_eq!(events.len(), 1, "{events:?}");
            let event: serde_json::Value = serde_json::from_str(&events[0]).unwrap();
            assert_eq!(event["type"], kind);
            assert_eq!(event[field], anchor.to_string());
        }
    }

    #[test]
    fn overview_waits_for_release_and_routes_pins_and_tabs_between_profiles() {
        let (mut frame, state) = test_frame::mount(sidebar_seed);
        frame.open_library(LibrarySection::Media);
        frame.sidebar.set_library_section(LibrarySection::Spaces);
        let mut model = frame.spaces_overview.projection(true).unwrap();
        let home = model.columns[1].id;
        model.columns[1].profile_key = CLIENT.into();
        model.columns[1].profile_name = "Consulting".into();
        let host = Host::new(state.clone(), HostBridge::for_window(state.clone()));
        let panel = host.clone();
        let mut ui = Ui::new(model.stage, move |cx| {
            element(cx, &model, &panel, 1100., 780.)
        });
        ui.set_reduced_motion(true);
        ui.frame(1100., 780., 0.);
        let send = |ui: &mut Ui, input| {
            ui.input(input);
            ui.frame(1100., 780., 0.016);
        };
        let [left, top, w, h] = ui.rect_of_key("column-1").unwrap();
        let (tx, ty) = (left + w / 2., top + h * 0.75);
        for (name, saved) in [("Notes", true), ("Alpha", false)] {
            let (x, y) = ui.find_label(name).unwrap();
            send(&mut ui, Input::PointerDown { x, y });
            assert!(host.take_requests().is_empty(), "opened {name} on down");
            send(&mut ui, Input::PointerMove { x: x + 18., y });
            send(&mut ui, Input::PointerMove { x: tx, y: ty });
            assert!(host.take_requests().is_empty());
            send(&mut ui, Input::PointerUp { x: tx, y: ty });
            let requests = host.take_requests();
            let [
                RootRequest::Overview(OverviewEvent::MoveTab {
                    source,
                    row,
                    space,
                    profile,
                    ..
                }),
            ] = &requests[..]
            else {
                panic!("unexpected drop for {name}: {requests:?}");
            };
            assert_eq!(
                (*source, *space, profile.as_str()),
                (test_frame::SPACE, home, CLIENT)
            );
            assert_eq!(matches!(row, TabMenuTarget::Saved { .. }), saved);
            // This fixture has no host response. Let the landing time out
            // and restore the source before pressing it again.
            for _ in 0..40 {
                ui.frame(1100., 780., 0.016);
            }
            send(&mut ui, Input::PointerDown { x, y });
            send(&mut ui, Input::PointerMove { x: tx, y: ty });
            send(&mut ui, Input::PointerUp { x, y });
            let cancel = host.take_requests();
            assert!(cancel.is_empty(), "cancel opened {name}: {cancel:?}");
            for _ in 0..40 {
                ui.frame(1100., 780., 0.016);
            }
            send(&mut ui, Input::PointerDown { x, y });
            assert!(host.take_requests().is_empty());
            send(&mut ui, Input::PointerUp { x, y });
            assert!(matches!(
                host.take_requests()[..],
                [RootRequest::Overview(OverviewEvent::Go { .. })]
            ));
        }
        let (x, y) = ui.find_label("Back").unwrap();
        send(&mut ui, Input::PointerDown { x, y });
        send(&mut ui, Input::PointerUp { x, y });
        frame.run_root_requests(host.take_requests());
        let state = state.borrow();
        let lib = state.library.as_ref().unwrap();
        assert!(lib.is_open());
        assert_eq!(lib.section, LibrarySection::Media);
        assert!(
            !test_frame::take_events()
                .iter()
                .any(|e| e.contains("downloads_closed"))
        );
    }
}
