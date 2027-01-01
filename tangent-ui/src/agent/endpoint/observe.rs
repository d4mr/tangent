//! The endpoint's observer sessions and the indicator facts they read.
//!
//! Every tab a client session is attached to also gets one observer: an
//! attach the endpoint owns, which no client sees and whose traffic never
//! reaches a client. It reads the page zoom (`Page.getLayoutMetrics`) and the
//! box of the element the client targeted (`DOM.getNodeForLocation`, then
//! `DOM.getBoxModel`). It enables no domain, so the page sees no extra agent.
//!
//! The indicators are a projection of facts the endpoint
//! observed (client input, observer replies, the selection bounds C++
//! reports). The endpoint is their only writer; [`Endpoint::sync_observers`]
//! is the one place observers start and end, derived from the live client
//! sessions after every input, so an observer cannot outlive the last
//! session on its tab.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};

use super::{AttachId, Effect, Endpoint, Output};
use crate::agent::indicators::{self, Mapping, Point, Rect, TabIndicators};

#[derive(Debug)]
enum Query {
    LayoutMetrics,
    NodeAt { seq: u64 },
    BoxModel { seq: u64 },
}

#[derive(Debug)]
pub(super) struct Observer {
    attach: AttachId,
    target_id: String,
    live: bool,
    /// Chromium refused or dropped this attach. Not retried until the tab's
    /// contents changes; a tab that refuses one refuses the next.
    failed: bool,
    next_id: u64,
    inflight: HashMap<u64, Query>,
    /// The latest element query; an older reply that lands late is dropped.
    seq: u64,
}

/// What one driven tab shows, kept in CSS pixels until it is drawn.
#[derive(Debug, Default)]
pub(super) struct TabFacts {
    target_id: String,
    mapping: Mapping,
    cursor: Option<Point>,
    element: Option<Rect>,
    /// Already in view DIPs: Chromium reports it from the widget.
    selection: Option<Rect>,
}

impl TabFacts {
    fn shown(&self) -> TabIndicators {
        TabIndicators {
            target_id: self.target_id.clone(),
            cursor: self.cursor.map(|p| self.mapping.point(p)),
            element: self.element.map(|r| self.mapping.rect(r)),
            selection: self.selection,
        }
    }
}

impl Endpoint {
    /// Tabs with at least one live client session, and their contents.
    fn driven(&self) -> BTreeMap<String, String> {
        let mut driven = BTreeMap::new();
        for client in self.clients.values() {
            for session in client.sessions.values().filter(|s| s.live) {
                driven.insert(session.tab_id.clone(), session.target_id.clone());
            }
        }
        driven
    }

    /// Start an observer for every driven tab, end every other one, and
    /// publish the indicators when they changed. Runs after every input.
    pub(super) fn sync_observers(&mut self) {
        let driven = self.driven();
        let stale: Vec<String> = self
            .observers
            .iter()
            .filter(|(tab, o)| driven.get(*tab) != Some(&o.target_id))
            .map(|(tab, _)| tab.clone())
            .collect();
        for tab in stale {
            let observer = self.observers.remove(&tab).expect("listed above");
            self.observer_attaches.remove(&observer.attach);
            if !observer.failed {
                self.effect(Effect::Detach {
                    attach: observer.attach,
                });
            }
        }
        self.facts
            .retain(|tab, f| driven.get(tab) == Some(&f.target_id));
        for (tab, target_id) in &driven {
            if !self.observers.contains_key(tab) {
                let attach = self.id();
                self.observer_attaches.insert(attach, tab.clone());
                self.observers.insert(
                    tab.clone(),
                    Observer {
                        attach,
                        target_id: target_id.clone(),
                        live: false,
                        failed: false,
                        next_id: 1,
                        inflight: HashMap::new(),
                        seq: 0,
                    },
                );
                self.effect(Effect::Attach {
                    attach,
                    target_id: target_id.clone(),
                });
            }
            self.facts.entry(tab.clone()).or_insert_with(|| TabFacts {
                target_id: target_id.clone(),
                ..TabFacts::default()
            });
        }
        let shown: BTreeMap<String, TabIndicators> = self
            .facts
            .iter()
            .map(|(tab, f)| (tab.clone(), f.shown()))
            .collect();
        if shown != self.shown {
            self.shown = shown.clone();
            self.out.push(Output::Indicators(shown));
        }
    }

    pub(super) fn is_observer(&self, attach: AttachId) -> bool {
        self.observer_attaches.contains_key(&attach)
    }

    fn observer_mut(&mut self, attach: AttachId) -> Option<(String, &mut Observer)> {
        let tab = self.observer_attaches.get(&attach)?.clone();
        let observer = self.observers.get_mut(&tab)?;
        Some((tab, observer))
    }

    fn ask(&mut self, tab: &str, query: Query, method: &str, params: Value) {
        let Some(observer) = self.observers.get_mut(tab).filter(|o| o.live) else {
            return;
        };
        let id = observer.next_id;
        observer.next_id += 1;
        observer.inflight.insert(id, query);
        let attach = observer.attach;
        self.effect(Effect::Dispatch {
            attach,
            message: json!({ "id": id, "method": method, "params": params }).to_string(),
        });
    }

    pub(super) fn observer_attached(&mut self, attach: AttachId, ok: bool) {
        let Some((tab, observer)) = self.observer_mut(attach) else {
            return;
        };
        observer.live = ok;
        observer.failed = !ok;
        if ok {
            self.ask(
                &tab,
                Query::LayoutMetrics,
                "Page.getLayoutMetrics",
                json!({}),
            );
        }
    }

    pub(super) fn observer_detached(&mut self, attach: AttachId) {
        if let Some((_, observer)) = self.observer_mut(attach) {
            observer.live = false;
            observer.failed = true;
            observer.inflight.clear();
        }
    }

    pub(super) fn observer_message(&mut self, attach: AttachId, json: &str) {
        let Some((tab, observer)) = self.observer_mut(attach) else {
            return;
        };
        let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(json) else {
            return;
        };
        // Events: the observer enables nothing, and nothing it hears is a
        // client's business.
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return;
        };
        let Some(query) = observer.inflight.remove(&id) else {
            return;
        };
        let latest = observer.seq;
        // An error (a press on nothing, a node gone by the time it is asked
        // about) answers no zoom, node or box: the element is no longer known.
        let result = message.remove("result").unwrap_or(Value::Null);
        match query {
            Query::LayoutMetrics => {
                if let (Some(zoom), Some(f)) = (Mapping::zoom_of(&result), self.facts.get_mut(&tab))
                {
                    f.mapping.zoom = zoom;
                }
            }
            Query::NodeAt { seq } if seq == latest => {
                match result.get("backendNodeId").and_then(Value::as_u64) {
                    Some(node) => self.ask(
                        &tab,
                        Query::BoxModel { seq },
                        "DOM.getBoxModel",
                        json!({ "backendNodeId": node }),
                    ),
                    None => {
                        if let Some(f) = self.facts.get_mut(&tab) {
                            f.element = None;
                        }
                    }
                }
            }
            Query::BoxModel { seq } if seq == latest => {
                if let Some(f) = self.facts.get_mut(&tab) {
                    f.element = result.pointer("/model/border").and_then(Rect::of_quad);
                }
            }
            Query::NodeAt { .. } | Query::BoxModel { .. } => {}
        }
    }

    /// A client command on its way to Chromium: what it says about the
    /// cursor, the targeted element and the page's scale. Only root-session
    /// commands count: they are in main-frame viewport coordinates, while a
    /// child session's are its own frame's.
    pub(super) fn observe_command(
        &mut self,
        tab: &str,
        root_session: bool,
        method: &str,
        params: &Map<String, Value>,
    ) {
        if !root_session || !self.facts.contains_key(tab) {
            return;
        }
        if method == "Emulation.setDeviceMetricsOverride" {
            let f = self.facts.get_mut(tab).expect("checked above");
            f.mapping.emulation_scale = Mapping::emulation_scale_of(params);
            return;
        }
        let point = indicators::input_point(method, params);
        let node = indicators::targeted_backend_node(method, params);
        let picks = point.is_some() && indicators::targets_point(method, params);
        if let Some(point) = point {
            self.facts.get_mut(tab).expect("checked above").cursor = Some(point);
        }
        if !picks && node.is_none() {
            return;
        }
        let Some(observer) = self.observers.get_mut(tab) else {
            return;
        };
        observer.seq += 1;
        let seq = observer.seq;
        // Zoom can change between clicks; read it with every element query.
        self.ask(
            tab,
            Query::LayoutMetrics,
            "Page.getLayoutMetrics",
            json!({}),
        );
        match (point.filter(|_| picks), node) {
            (Some(p), _) => self.ask(
                tab,
                Query::NodeAt { seq },
                "DOM.getNodeForLocation",
                json!({ "x": p.x.round() as i64, "y": p.y.round() as i64,
                        "includeUserAgentShadowDOM": true }),
            ),
            (None, node) => self.ask(
                tab,
                Query::BoxModel { seq },
                "DOM.getBoxModel",
                json!({ "backendNodeId": node }),
            ),
        }
    }

    /// Chromium's selection bounds for a tab's widget, in view DIPs.
    pub(super) fn selection_changed(&mut self, target_id: &str, rect: Option<Rect>) {
        if let Some(f) = self.facts.values_mut().find(|f| f.target_id == target_id) {
            f.selection = rect;
        }
    }
}
