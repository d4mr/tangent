//! The answers to a held download, wherever its row is: the sidebar's row,
//! the recent downloads over it, and the Library. The buttons are the
//! prompts' own. What an answer does is the host's
//! (`TangentDownloadWarning`), the same one the card on the page reaches.
use std::cell::RefCell;
use std::rc::Rc;

use secant::prelude::*;

use super::library::download_verb;
use super::secant_surfaces::{Answer, Look, answer_face, answer_stack};
use crate::host_event::DownloadCommand;

/// A press this soon after the question showed was meant for what was there
/// before it, as with a prompt over the page (`surfaces::ARM_DELAY`).
pub(super) const ARM: f64 = 0.5;

/// Since when this question has been on screen. Another file, or another
/// reason for the same file, is another question.
pub(super) fn asked(cx: &mut Cx, id: u32, reason: &str, shown: bool) -> Option<f64> {
    let now = cx.now();
    let state = cx.component("held-question", |cx| {
        cx.state("asked", || {
            Rc::new(RefCell::new(None::<(u32, String, f64)>))
        })
        .get(cx)
    });
    let mut state = state.borrow_mut();
    if !shown {
        *state = None;
        return None;
    }
    if state
        .as_ref()
        .is_none_or(|(was, why, _)| *was != id || why != reason)
    {
        *state = Some((id, reason.to_owned(), now));
    }
    state.as_ref().map(|(_, _, since)| *since)
}

/// Keep and Delete, paired as on a prompt: the one Chromium recommends
/// filled and trailing. A file it won't keep has Delete alone.
pub(super) fn answers(
    cx: &Cx,
    filename: &str,
    offered: &[DownloadCommand],
    asked: Option<f64>,
    answer: impl Fn(&mut Act, DownloadCommand) + 'static,
) -> El {
    let answer = Rc::new(answer);
    let pair = offered.iter().enumerate().map(|(index, command)| {
        let command = *command;
        let answer = answer.clone();
        let verb = download_verb(command);
        let look = if index == 0 {
            Look::Filled
        } else {
            Look::Ghost
        };
        // On release, so dragging off a button takes the press back.
        let el = answer_face(cx.theme(), verb, look)
            .key(format!("held-{verb}"))
            .label(format!("{verb} {filename}"))
            .on_press(move |act| {
                if asked.is_some_and(|since| act.now() - since >= ARM) {
                    answer(act, command);
                }
            });
        Answer {
            letters: verb.chars().count(),
            el,
        }
    });
    answer_stack(pair.collect(), Vec::new())
}

/// Chromium's reason, in the size of the line it sits under.
pub(super) fn reason(words: &str, size: f32) -> El {
    text(words.to_owned())
        .font_size(size)
        .line_height(1.35)
        .ink(Ink::Quiet)
        .wrap()
}
