//! Each Back or Forward menu owns one projection of the originating pane's history.
//! Chromium supplies entry identities and revalidates the page on selection.

use std::rc::Rc;

use secant::prelude::*;
use secant_kit::chrome::{ContextMenu, Glyph, MenuAnchor, context_menu};

use super::secant_sidebar::{Host, RootRequest};
use crate::host_event::HostEvent;
use crate::state::TabTarget;

pub(super) const PANEL: &str = "back-history-menu";

#[derive(Clone, Debug, Default)]
pub(crate) struct BackHistory {
    generation: i32,
    pub(super) menu: Option<Menu>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Menu {
    pub(super) request: i32,
    target: TabTarget,
    active_at_open: Option<TabTarget>,
    pub(super) anchor: MenuAnchor,
    forward: bool,
    dark: bool,
    rows: Option<Vec<Entry>>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Entry {
    id: i32,
    title: String,
    #[serde(default, deserialize_with = "crate::ui_types::read_icon")]
    icon: Option<Bitmap>,
}

impl BackHistory {
    pub(crate) fn receive(&mut self, request: i32, json: &str) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        if menu.request != request || menu.rows.is_some() {
            return false;
        }
        menu.rows = Some(serde_json::from_str(json).unwrap_or_default());
        true
    }
}

pub(super) fn hold(
    host: &Rc<Host>,
    target: TabTarget,
    forward: bool,
    dark: bool,
) -> impl Fn(&mut Act, MenuAnchor) + 'static {
    let host = host.clone();
    move |_, anchor| {
        host.request(RootRequest::OpenBackHistory {
            target: target.clone(),
            anchor,
            forward,
            dark,
        });
    }
}

impl super::BrowserFrame {
    pub(super) fn open_back_history(
        &mut self,
        target: TabTarget,
        anchor: MenuAnchor,
        forward: bool,
        dark: bool,
    ) {
        self.close_transient_ui();
        let request = {
            let mut state = self.state.borrow_mut();
            let request = state.back_history.generation.checked_add(1).unwrap_or(1);
            state.back_history.generation = request;
            state.back_history.menu = Some(Menu {
                request,
                target: target.clone(),
                active_at_open: state.active_tab_id.clone(),
                anchor,
                forward,
                dark,
                rows: None,
            });
            request
        };
        self.emit(HostEvent::TransientUiOpened);
        self.emit(HostEvent::NavHistory {
            target,
            request,
            dark,
            forward,
            entry_id: None,
        });
    }

    pub(super) fn sync_back_history(&mut self) {
        let invalid = {
            let state = self.state.borrow();
            state.back_history.menu.as_ref().is_some_and(|menu| {
                state.fullscreen
                    || menu.active_at_open != state.active_tab_id
                    || menu.rows.as_ref().is_some_and(Vec::is_empty)
            })
        };
        if invalid {
            self.close_transient_ui();
        }
    }

    pub(super) fn finish_back_history(&mut self, request: i32, entry_id: Option<i32>) {
        let choice = {
            let state = self.state.borrow();
            let Some(menu) = state
                .back_history
                .menu
                .as_ref()
                .filter(|m| m.request == request)
            else {
                return;
            };
            entry_id
                .filter(|id| {
                    menu.active_at_open == state.active_tab_id
                        && menu.rows.iter().flatten().any(|row| row.id == *id)
                })
                .map(|id| HostEvent::NavHistory {
                    target: menu.target.clone(),
                    request,
                    dark: menu.dark,
                    forward: menu.forward,
                    entry_id: Some(id),
                })
        };
        self.close_transient_ui();
        if let Some(choice) = choice {
            self.emit(choice);
        }
    }
}

pub(super) fn element(
    cx: &mut Cx,
    model: &Menu,
    host: &Rc<Host>,
    width: f32,
    height: f32,
) -> Option<El> {
    let rows = model.rows.as_ref()?;
    let request = model.request;
    let edge = 8.0;
    let w = (width - 2.0 * edge).clamp(1.0, 268.0);
    let left = (model.anchor.x - 92.0).clamp(edge, (width - w - edge).max(edge));
    let top = model.anchor.y + 1.0;
    let count = ((height - top - ContextMenu::TIP_HEIGHT - edge - 10.0) / 28.0)
        .floor()
        .max(1.0) as usize;
    let mut menu = context_menu(cx, PANEL)
        .width(w)
        .tip(model.anchor.x - left)
        .at(left, top);
    if model.anchor.tracking {
        menu = menu.track_release();
    }
    for entry in rows.iter().take(count) {
        let host = host.clone();
        let id = entry.id;
        menu = menu.item(entry.title.clone(), move |_| {
            host.request(RootRequest::FinishBackHistory {
                request,
                entry_id: Some(id),
            });
        });
        menu = match &entry.icon {
            Some(icon) => menu.icon(icon),
            None => menu.glyph(Glyph::Globe),
        };
    }
    let host = host.clone();
    Some(
        menu.on_dismiss(move |_| {
            host.request(RootRequest::FinishBackHistory {
                request,
                entry_id: None,
            })
        })
        .into(),
    )
}
