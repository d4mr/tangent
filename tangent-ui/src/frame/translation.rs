//! Per-window translation flow. Chromium owns the document, originals and
//! applied receipt. Only the small presentation model reaches the Secant tree.
use std::ffi::{CString, c_char, c_void};
use std::ptr;

use super::{BrowserFrame, HostCall, call_host};
use crate::host_event::HostEvent;
use serde::{Deserialize, Serialize};

type Done = extern "C" fn(*mut c_void, *const c_char);

/// The document's one-shot reply outlives the window. Dropping an unanswered
/// request (including a queued update for a destroyed window) cancels it.
pub(crate) struct Reply {
    context: *mut c_void,
    done: Option<Done>,
}

impl Reply {
    pub(crate) fn new(context: *mut c_void, done: Done) -> Self {
        Self {
            context,
            done: Some(done),
        }
    }

    fn finish(&mut self, value: Option<CString>) {
        if let Some(done) = self.done.take() {
            call_host(HostCall::Translation(Effect::Reply(
                self.context,
                done,
                value,
            )));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.finish(None);
    }
}

pub(crate) enum Effect {
    Reply(*mut c_void, Done, Option<CString>),
    Job(u64, u64, *mut c_void, Option<CString>),
}

impl Effect {
    pub(super) fn deliver(self) {
        match self {
            Self::Reply(context, done, value) => {
                done(context, value.as_ref().map_or(ptr::null(), |v| v.as_ptr()))
            }
            Self::Job(window, token, parent, json) => {
                if window == 0 || (json.is_some() && super::window_entry(window).is_none()) {
                    return;
                }
                #[cfg(target_os = "macos")]
                unsafe {
                    unsafe extern "C" {
                        fn tangent_translation_job(
                            window: u64,
                            token: u64,
                            parent: *mut c_void,
                            json: *const c_char,
                            callback: extern "C" fn(u64, u64, *const c_char),
                        );
                    }
                    tangent_translation_job(
                        window,
                        token,
                        parent,
                        json.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
                        receive,
                    );
                }
                #[cfg(not(target_os = "macos"))]
                if json.is_some() {
                    let _ = parent;
                    receive(window, token, ptr::null());
                }
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
pub(super) struct Pair {
    pub source: String,
    pub target: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Input {
    document: String,
    peek: bool,
    pair: Option<Pair>,
    strings: Vec<String>,
    error: Option<String>,
    refresh: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(super) struct Language {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct Event {
    status: String,
    pair: Option<Pair>,
    languages: Option<Vec<Language>>,
    completed: Option<usize>,
    values: Option<Vec<String>>,
}

extern "C" fn receive(window: u64, token: u64, json: *const c_char) {
    crate::ffi_guard(
        "translation result",
        || (),
        || {
            let Some(entry) = super::window_entry(window) else {
                return;
            };
            let event = serde_json::from_str(&unsafe { crate::c_str_to_string(json) }).ok();
            super::update_frame_later(&entry, move |frame| {
                if let Some(panel) = &mut frame.state.borrow_mut().translation_panel {
                    panel.receive(token, event);
                }
            });
        },
    );
}

#[derive(Clone, Debug, PartialEq, Default)]
pub(super) enum Stage {
    #[default]
    Checking,
    Ready,
    Download,
    Translating(usize, usize),
    Applying,
    Restoring,
    Translated,
    Failed,
    Message(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Close,
    Cancel,
    Toggle(Option<String>),
    Back,
    Pick(bool),
    Choose(String),
    Submit,
    Restore,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct Model {
    pub pair: Pair,
    pub languages: Vec<Language>,
    pub stage: Stage,
    pub picker: Option<bool>,
    pub applied: Option<Pair>,
    pub anchor: Option<[f32; 4]>,
}

impl Stage {
    pub(super) fn working(&self) -> bool {
        matches!(
            self,
            Self::Translating(..) | Self::Applying | Self::Restoring
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ButtonState {
    pub receipt: Option<String>,
    pub working: bool,
    pub failed: bool,
    pub completed_at: Option<f64>,
}

pub(crate) struct Panel {
    pub(super) visible: bool,
    restore_after_apply: bool,
    document: String,
    pub(super) peek: bool,
    window: u64,
    parent: *mut c_void,
    token: u64,
    strings: Vec<String>,
    reply: Option<Reply>,
    refresh: Option<Action>,
    pub(super) model: Model,
}

impl Drop for Panel {
    fn drop(&mut self) {
        if self.token != 0 {
            call_host(HostCall::Translation(Effect::Job(
                self.window,
                self.token,
                ptr::null_mut(),
                None,
            )));
        }
    }
}

impl Panel {
    // The job and its one-shot renderer reply belong to this document.
    // Dismissing the view must not drop either while work is in flight.
    fn keep_alive(&self) -> bool {
        self.model.stage.working() || self.refresh.is_some()
    }

    fn run(&mut self, translate: bool) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.token = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let model = &mut self.model;
        let detect = model.pair.source.is_empty();
        let json = serde_json::json!({
            "strings": if detect || translate { self.strings.as_slice() } else { &[] },
            "pair": (!detect).then_some(&model.pair),
            "translate": translate,
            "download": model.stage == Stage::Download,
        });
        model.stage = if translate {
            Stage::Translating(0, self.strings.len())
        } else {
            Stage::Checking
        };
        call_host(HostCall::Translation(Effect::Job(
            self.window,
            self.token,
            self.parent,
            Some(CString::new(json.to_string()).expect("JSON escapes nul")),
        )));
    }

    fn apply(&mut self, values: Option<Vec<String>>) {
        let Some(mut reply) = self.reply.take() else {
            return;
        };
        let payload = if let Some(values) = values {
            self.model.stage = Stage::Applying;
            serde_json::json!({"pair": self.model.pair, "values": values})
        } else {
            self.model.stage = Stage::Restoring;
            serde_json::json!({"restore": true})
        };
        self.strings.clear();
        reply.finish(CString::new(payload.to_string()).ok());
    }

    fn receive(&mut self, token: u64, event: Option<Event>) {
        if token == 0 || token != self.token {
            return;
        }
        let model = &mut self.model;
        if matches!(model.stage, Stage::Restoring | Stage::Applying) {
            return;
        }
        if let Some(n) = event.as_ref().and_then(|e| e.completed)
            && let Stage::Translating(done, total) = &mut model.stage
        {
            *done = n.min(*total);
            return;
        }
        self.token = 0;
        let Some(event) = event else {
            model.stage = Stage::Failed;
            return;
        };
        if let Stage::Translating(_, total) = model.stage {
            if let Some(values) = event.values.filter(|v| v.len() == total) {
                self.apply(Some(values));
            } else {
                model.stage = Stage::Failed;
            }
            return;
        }
        if let Some(pair) = event.pair {
            model.pair = pair;
        }
        if let Some(languages) = event.languages {
            model.languages = languages;
        }
        model.stage = if model.applied.as_ref() == Some(&model.pair) {
            Stage::Translated
        } else {
            match event.status.as_str() {
                "ready" => Stage::Ready,
                "download" => Stage::Download,
                "same" => Stage::Message("Choose two different languages.".into()),
                "unknown" => Stage::Message("Choose the original language.".into()),
                "unsupported" => Stage::Message("This language pair isn’t supported.".into()),
                _ => Stage::Failed,
            }
        };
    }
}

impl crate::state::WindowState {
    pub(super) fn translation_button(&self, peek: bool) -> Option<ButtonState> {
        let receipt = self
            .translation
            .as_ref()
            .filter(|(_, p)| *p == peek)
            .map(|(id, _)| id.clone());
        let panel = self
            .translation_panel
            .as_ref()
            .filter(|p| p.peek == peek && !p.document.is_empty());
        if receipt.is_none() && panel.is_none() {
            return None;
        }
        Some(ButtonState {
            completed_at: receipt.as_ref().and(self.translation_completed_at),
            receipt,
            working: panel.is_some_and(Panel::keep_alive),
            failed: panel.is_some_and(|p| p.model.stage == Stage::Failed),
        })
    }

    pub(super) fn dismiss_translation(&mut self) {
        if let Some(panel) = &mut self.translation_panel
            && panel.visible
        {
            if panel.keep_alive() {
                panel.visible = false;
                panel.model.picker = None;
            } else {
                self.translation_panel = None;
            }
        }
    }
}

impl BrowserFrame {
    pub(crate) fn project_translation(&mut self, document: String, receipt: String, peek: bool) {
        let mut state = self.state.borrow_mut();
        let next = (!receipt.is_empty()).then_some((receipt, peek));
        let changed = state.translation != next;
        state.translation = next;
        if changed {
            state.translation_completed_at = None;
        }
        let translated = state.translation.is_some();
        let Some(panel) = &mut state.translation_panel else {
            return;
        };
        if panel.document == document && panel.peek == peek {
            if !changed {
                return;
            }
            if panel.model.stage == Stage::Applying && translated {
                panel.model.applied = Some(panel.model.pair.clone());
                panel.model.stage = Stage::Translated;
                if panel.restore_after_apply {
                    drop(state);
                    self.translation_action(Action::Restore);
                    return;
                }
                if !panel.visible {
                    state.translation_panel = None;
                }
                state.translation_completed_at = Some(super::host_now());
                return;
            }
        }
        // Navigation, switching the presented document, or a restore invalidates
        // even a hidden job. Never close an unrelated menu opened since.
        state.translation_panel = None;
    }

    pub(crate) fn open_translation(
        &mut self,
        window: u64,
        parent: *mut c_void,
        json: String,
        reply: Reply,
    ) {
        let Ok(input) = serde_json::from_str::<Input>(&json) else {
            return;
        };
        if input.error.is_none() && input.strings.is_empty() {
            return;
        }
        // A second action in the still-open success panel needs a fresh
        // isolated-world snapshot and a new one-shot reply. Never resurrect
        // a dismissed panel or act on a different document.
        if input.refresh {
            let mut state = self.state.borrow_mut();
            let Some(panel) = &mut state.translation_panel else {
                return;
            };
            if panel.document != input.document || panel.model.applied != input.pair {
                return;
            }
            let Some(action) = panel.refresh.take() else {
                return;
            };
            panel.strings = input.strings;
            panel.reply = Some(reply);
            if action == Action::Restore {
                panel.apply(None);
            } else {
                panel.run(true);
            }
            return;
        }
        self.close_transient_ui();
        let mut panel = Panel {
            visible: true,
            restore_after_apply: false,
            window,
            parent,
            document: input.document,
            peek: input.peek,
            token: 0,
            strings: input.strings,
            reply: Some(reply),
            refresh: None,
            model: Model {
                pair: input.pair.clone().unwrap_or_default(),
                applied: input.pair,
                ..Model::default()
            },
        };
        if let Some(message) = input.error {
            panel.model.stage = Stage::Message(message);
        } else {
            panel.run(false);
        }
        // The overlay publishes just the panel's input rectangle. A transient
        // window-wide mouse intercept would also swallow page clicks and scrolls.
        self.state.borrow_mut().translation_panel = Some(panel);
    }

    pub(super) fn translation_action(&mut self, action: Action) {
        let mut state = self.state.borrow_mut();
        if let Action::Toggle(receipt) = action {
            if let Some(panel) = &state.translation_panel {
                if panel.visible {
                    state.dismiss_translation();
                } else {
                    drop(state);
                    self.close_transient_ui();
                    if let Some(panel) = &mut self.state.borrow_mut().translation_panel {
                        panel.visible = true;
                    }
                }
            } else if receipt.is_some() {
                drop(state);
                self.emit(HostEvent::TranslatePage {
                    receipt,
                    refresh: false,
                });
            }
            return;
        }
        let Some(panel) = &mut state.translation_panel else {
            return;
        };
        if action == Action::Cancel {
            if panel.model.stage == Stage::Applying {
                // The renderer already owns the reply. Undo only after its
                // receipt arrives, against the same document.
                panel.restore_after_apply = true;
                panel.visible = false;
            } else if matches!(panel.model.stage, Stage::Translating(..))
                || panel.refresh == Some(Action::Submit)
            {
                state.translation_panel = None;
            }
            return;
        }
        let model = &mut panel.model;
        if panel.refresh.is_some() && !matches!(action, Action::Close | Action::Back) {
            return;
        }
        if panel.reply.is_none()
            && model.applied.is_some()
            && !matches!(model.stage, Stage::Applying | Stage::Restoring)
            && (action == Action::Restore
                || (action == Action::Submit
                    && matches!(model.stage, Stage::Ready | Stage::Download)))
        {
            panel.refresh = Some(action);
            let receipt = state.translation.as_ref().map(|(id, _)| id.clone());
            drop(state);
            self.emit(HostEvent::TranslatePage {
                receipt,
                refresh: true,
            });
            return;
        }
        match action {
            Action::Back if model.picker.take().is_some() => return,
            Action::Pick(source)
                if !model.languages.is_empty()
                    && !matches!(
                        model.stage,
                        Stage::Translating(..) | Stage::Applying | Stage::Restoring
                    ) =>
            {
                model.picker = Some(source);
                return;
            }
            Action::Choose(id) if model.languages.iter().any(|l| l.id == id) => {
                let Some(source) = model.picker.take() else {
                    return;
                };
                if source {
                    model.pair.source = id;
                } else {
                    model.pair.target = id;
                }
                panel.run(false);
                return;
            }
            Action::Submit
                if matches!(model.stage, Stage::Ready | Stage::Download | Stage::Failed) =>
            {
                let translate = model.stage != Stage::Failed;
                panel.run(translate);
                return;
            }
            Action::Restore
                if model.applied.is_some()
                    && !matches!(
                        model.stage,
                        Stage::Translating(..) | Stage::Applying | Stage::Restoring
                    ) =>
            {
                panel.apply(None);
                return;
            }
            Action::Close | Action::Back => (),
            Action::Submit if model.stage == Stage::Translated => (),
            _ => return,
        }
        state.dismiss_translation();
    }
}

#[cfg(test)]
impl Panel {
    pub(super) fn fixture_response(&mut self, json: &str) {
        self.receive(self.token, Some(serde_json::from_str(json).unwrap()));
    }
}
