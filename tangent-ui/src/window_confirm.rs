//! Questions Chromium asks the user in a window, as Tangent's own alerts: a
//! native sheet on the window the host names. This is the one path for every
//! system alert the host raises: its own questions and a page's alert(),
//! confirm() and prompt().
//!
//! The host reports the fact, with an id ([`Question`]); [`crate::alerts`]
//! writes the words. The user's answer goes back as `confirm_answered` on
//! that window: whether they chose to go ahead (Remove, Reload, Close
//! Window, OK), whether the alert's checkbox was checked and what its field
//! held. A sheet the host withdraws (its question went away, or the window
//! is closing) answers nothing.
//!
//! No fact is owned here; each question and its decision are Chromium's. The
//! only state is which sheets are up, so a withdrawal can take one down.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::alerts::{self, Alert, Sheet};
use crate::frame::{self, HostBridge, WindowEntry};
use crate::host_event::HostEvent;

/// What Chromium asks (`TANGENT_CONFIRM_*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Question {
    /// Remove extension `name`; `by` is the extension that asked to remove
    /// it, and `report` whether the Chrome Web Store can take a report.
    RemoveExtension {
        name: String,
        by: Option<String>,
        report: bool,
    },
    /// Reload the page so `names`' blocked scripts run.
    ReloadForExtensions { names: Vec<String> },
    /// Close the window, cancelling `count` downloads.
    CloseWithDownloads { count: u32 },
    /// A page's alert(), confirm() (`cancel`) or prompt() (`cancel` and a
    /// field starting with `field`): Chromium's `title` for the alerting
    /// frame and the page's `message`.
    Page {
        title: String,
        message: String,
        cancel: bool,
        field: Option<String>,
    },
    /// Delete space `name`, as another device did, closing its `count` open
    /// tabs.
    DeleteSpace { name: String, count: u32 },
}

impl Question {
    /// The host's facts: `kind`, `words` and the kind's `count` and `flags`.
    /// None for a kind this build does not know, or facts that kind lacks.
    pub(crate) fn from_host(kind: u32, words: Vec<String>, count: u32, flags: u32) -> Option<Self> {
        let mut words = words.into_iter();
        match kind {
            KIND_REMOVE_EXTENSION => {
                let name = words.next()?;
                let by = words.next().filter(|by| !by.is_empty());
                Some(Self::RemoveExtension {
                    name,
                    by,
                    report: flags & FLAG_REPORT != 0,
                })
            }
            KIND_RELOAD_FOR_EXTENSIONS => Some(Self::ReloadForExtensions {
                names: words.collect(),
            }),
            KIND_CLOSE_WITH_DOWNLOADS if count > 0 => Some(Self::CloseWithDownloads { count }),
            KIND_PAGE_ALERT | KIND_PAGE_CONFIRM | KIND_PAGE_PROMPT => {
                let (title, message) = (words.next()?, words.next()?);
                let field = if kind == KIND_PAGE_PROMPT {
                    Some(words.next()?)
                } else {
                    None
                };
                let cancel = kind != KIND_PAGE_ALERT;
                words.next().is_none().then_some(Self::Page {
                    title,
                    message,
                    cancel,
                    field,
                })
            }
            KIND_DELETE_SPACE if count > 0 => Some(Self::DeleteSpace {
                name: words.next()?,
                count,
            }),
            _ => None,
        }
    }

    /// Its alert, and the button that goes ahead.
    fn alert(&self) -> (Alert, usize) {
        match self {
            Self::RemoveExtension { name, by, report } => (
                alerts::remove_extension(name, by.as_deref(), *report),
                alerts::REMOVE,
            ),
            Self::ReloadForExtensions { names } => {
                (alerts::reload_for_extensions(names), alerts::RELOAD)
            }
            Self::CloseWithDownloads { count } => {
                (alerts::close_with_downloads(*count), alerts::CLOSE_WINDOW)
            }
            Self::Page {
                title,
                message,
                cancel,
                field,
            } => (
                alerts::page_dialog(title, message, *cancel, field.as_deref()),
                alerts::OK,
            ),
            Self::DeleteSpace { name, count } => {
                (alerts::delete_space(name, *count), alerts::DELETE_SPACE)
            }
        }
    }
}

const KIND_REMOVE_EXTENSION: u32 = 0;
const KIND_RELOAD_FOR_EXTENSIONS: u32 = 1;
const KIND_CLOSE_WITH_DOWNLOADS: u32 = 2;
const KIND_PAGE_ALERT: u32 = 3;
const KIND_PAGE_CONFIRM: u32 = 4;
const KIND_PAGE_PROMPT: u32 = 5;
const KIND_DELETE_SPACE: u32 = 6;
const FLAG_REPORT: u32 = 1 << 0;

thread_local! {
    static SHEETS: RefCell<HashMap<u32, Sheet>> = RefCell::new(HashMap::new());
}

/// Asks `question` on `entry`'s window (`handle`). False when nothing was
/// presented.
pub(crate) fn ask(handle: u64, entry: &WindowEntry, id: u32, question: &Question) -> bool {
    let (alert, go_ahead) = question.alert();
    // SAFETY: the entry is live, so its host view is.
    let sheet = unsafe {
        alerts::begin_sheet(entry.window.ns_view(), &alert, move |reply| {
            answered(handle, id, go_ahead, reply)
        })
    };
    let Some(sheet) = sheet else {
        return false;
    };
    SHEETS.with(|sheets| sheets.borrow_mut().insert(id, sheet));
    true
}

/// Takes sheet `id` down unanswered.
pub(crate) fn withdraw(id: u32) {
    // Forget first: ending runs the answer handler, which must find nothing.
    if let Some(sheet) = SHEETS.with(|sheets| sheets.borrow_mut().remove(&id)) {
        sheet.end();
    }
}

/// Sheet `id` closed, outside every borrow. A withdrawn sheet, or one that
/// ended without a button, answers nothing.
fn answered(handle: u64, id: u32, go_ahead: usize, reply: Option<alerts::Reply>) {
    if SHEETS
        .with(|sheets| sheets.borrow_mut().remove(&id))
        .is_none()
    {
        return;
    }
    let (Some(reply), Some(entry)) = (reply, frame::window_entry(handle)) else {
        return;
    };
    let confirmed = reply.button == go_ahead;
    HostBridge::for_window(entry.state.clone()).emit(HostEvent::ConfirmAnswered {
        id,
        confirmed,
        checked: confirmed && reply.checked,
        text: reply.text.filter(|_| confirmed),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_facts_name_the_question() {
        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Question::from_host(0, names(&["Vault", ""]), 0, 1),
            Some(Question::RemoveExtension {
                name: "Vault".into(),
                by: None,
                report: true
            })
        );
        assert_eq!(
            Question::from_host(0, names(&["Vault", "Cleaner"]), 0, 0),
            Some(Question::RemoveExtension {
                name: "Vault".into(),
                by: Some("Cleaner".into()),
                report: false
            })
        );
        assert_eq!(Question::from_host(0, vec![], 0, 0), None);
        assert_eq!(
            Question::from_host(1, names(&["A", "B"]), 0, 0),
            Some(Question::ReloadForExtensions {
                names: names(&["A", "B"])
            })
        );
        assert_eq!(
            Question::from_host(2, vec![], 3, 0),
            Some(Question::CloseWithDownloads { count: 3 })
        );
        assert_eq!(Question::from_host(2, vec![], 0, 0), None);
        assert_eq!(
            Question::from_host(3, names(&["a.test says", "Hi"]), 0, 0),
            Some(Question::Page {
                title: "a.test says".into(),
                message: "Hi".into(),
                cancel: false,
                field: None
            })
        );
        assert_eq!(
            Question::from_host(5, names(&["a.test says", "Name?", "Ada"]), 0, 0),
            Some(Question::Page {
                title: "a.test says".into(),
                message: "Name?".into(),
                cancel: true,
                field: Some("Ada".into())
            })
        );
        // A prompt needs its field's text; no kind takes extra words.
        assert_eq!(Question::from_host(5, names(&["t", "m"]), 0, 0), None);
        assert_eq!(Question::from_host(4, names(&["t", "m", "x"]), 0, 0), None);
        assert_eq!(Question::from_host(9, vec![], 1, 0), None);
        assert_eq!(
            Question::from_host(6, names(&["School"]), 2, 0),
            Some(Question::DeleteSpace {
                name: "School".into(),
                count: 2
            })
        );
        assert_eq!(Question::from_host(6, names(&["School"]), 0, 0), None);
    }

    #[test]
    fn each_question_goes_ahead_on_its_own_button() {
        for (question, button) in [
            (
                Question::RemoveExtension {
                    name: "V".into(),
                    by: None,
                    report: false,
                },
                "Remove",
            ),
            (
                Question::ReloadForExtensions {
                    names: vec!["V".into()],
                },
                "Reload",
            ),
            (Question::CloseWithDownloads { count: 1 }, "Close Window"),
            (
                Question::Page {
                    title: "t".into(),
                    message: "m".into(),
                    cancel: true,
                    field: None,
                },
                "OK",
            ),
            (
                Question::DeleteSpace {
                    name: "S".into(),
                    count: 1,
                },
                "Delete Space",
            ),
        ] {
            let (alert, go_ahead) = question.alert();
            assert_eq!(alert.buttons[go_ahead], button);
        }
    }
}
