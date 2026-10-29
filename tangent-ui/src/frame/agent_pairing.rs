//! The pairing prompt: a native sheet, through [`crate::alerts`], on the window
//! the user is in. A page can neither draw over a sheet nor click it.
//!
//! The endpoint owns the prompts and decides; this shows them one at a
//! time, oldest first, and reports the answer through the endpoint's one
//! gateway, [`crate::agent::bridge::answer_pairing`]. Allow grants the
//! profile of the space the sheet's window shows when the user answers.
//!
//! No fact is owned here. The prompts are the endpoint's (published with the UI
//! generation); the window's space and seal are its [`WindowState`]'s. The only
//! state is which prompt the sheet up now shows. One sheet at a time, on the
//! active window, else the first; if its window closes, the prompt is asked
//! again in another.

use std::cell::{Cell, RefCell};

use crate::agent::endpoint::{PairingPrompt, PromptId};
use crate::alerts::{Alert, AlertStyle, Sheet};
use crate::state::WindowState;

/// Allow's button index in [`alert`]; Don't Allow, first, is the default.
const ALLOW: usize = 1;

struct Showing {
    prompt: PromptId,
    window: u64,
    /// Which sheet: a prompt asked again has a new one, and a late answer
    /// from the sheet before it is not its answer.
    serial: u64,
    sheet: Sheet,
}

thread_local! {
    static SHOWING: RefCell<Option<Showing>> = const { RefCell::new(None) };
    /// A prompt is pending with no window to ask in yet.
    static WAITING: Cell<bool> = const { Cell::new(false) };
    /// Presenting moves key status, which reaches the host and can call
    /// back into a frame tick before the sheet is recorded.
    static SYNCING: Cell<bool> = const { Cell::new(false) };
    static SERIAL: Cell<u64> = const { Cell::new(0) };
}

/// The sheet's words.
pub(crate) fn alert(prompt: &PairingPrompt) -> Alert {
    Alert {
        style: AlertStyle::Warning,
        title: format!("Allow “{}” to control Tangent?", prompt.app),
        message: format!(
            "{}\n\nIt can open, read and act on tabs in this window’s profile.",
            prompt.executable.display()
        ),
        buttons: vec!["Don’t Allow".into(), "Allow".into()],
        destructive: false,
    }
}

/// What Allow in a window grants: the profile of the space it shows, and
/// whether the window is sealed (the endpoint refuses a sealed profile).
fn grant(state: &WindowState) -> (Option<String>, bool) {
    let profile = state
        .active_space_id
        .and_then(|id| state.presented_space(id))
        .map(|space| space.profile_id)
        .filter(|profile| !profile.is_empty());
    (profile, state.seal.refuses_durable())
}

#[derive(Debug, PartialEq)]
enum Step {
    /// Nothing to change.
    Keep,
    /// The prompt on screen was answered elsewhere or its client left.
    Withdraw,
    /// The sheet's window went, and the sheet with it.
    Forget,
    Present(PromptId),
}

/// One step toward showing the oldest pending prompt. `showing` is the
/// prompt on screen and whether its window is still there.
fn step(showing: Option<(PromptId, bool)>, pending: &[PromptId]) -> Step {
    match showing {
        Some((prompt, _)) if !pending.contains(&prompt) => Step::Withdraw,
        Some((_, false)) => Step::Forget,
        Some(_) => Step::Keep,
        None => pending.first().map_or(Step::Keep, |&prompt| Step::Present(prompt)),
    }
}

/// Called once per host frame on the UI thread, after the agent overlay
/// compared the endpoint's generation (`moved`). Looks at the prompts only
/// when they may have changed, a sheet is up (its window may have closed) or
/// one is waiting for a window.
pub(crate) fn follow(moved: bool) {
    let watching = WAITING.get() || SHOWING.with(|showing| showing.borrow().is_some());
    if moved || watching {
        sync_now();
    }
}

/// The host destroyed `window`. A sheet on it went with it, and AppKit may
/// never run its handler, so the prompt is asked again in another window
/// now: no frame may come to notice (an idle window draws none).
pub(crate) fn window_destroyed(window: u64) {
    let lost = SHOWING.with(|showing| {
        let mut showing = showing.borrow_mut();
        showing.as_ref().is_some_and(|s| s.window == window).then(|| showing.take())
    });
    if lost.is_some() {
        sync_now();
    }
}

fn sync_now() {
    if SYNCING.replace(true) {
        // Re-entered from presenting: the outer sync, or the next frame, sees it.
        WAITING.set(true);
        return;
    }
    sync();
    SYNCING.set(false);
}

fn sync() {
    let pending = crate::agent::bridge::prompts();
    let ids: Vec<PromptId> = pending.iter().map(|p| p.prompt).collect();
    loop {
        let showing = SHOWING.with(|showing| {
            showing
                .borrow()
                .as_ref()
                .map(|s| (s.prompt, super::window_entry(s.window).is_some()))
        });
        match step(showing, &ids) {
            Step::Keep => {
                WAITING.set(false);
                return;
            }
            Step::Withdraw => {
                // Forget first: ending runs the answer handler, which must
                // find nothing to answer.
                if let Some(gone) = SHOWING.with(|showing| showing.borrow_mut().take()) {
                    gone.sheet.end();
                }
            }
            Step::Forget => {
                SHOWING.with(|showing| showing.borrow_mut().take());
            }
            Step::Present(prompt) => {
                let prompt = pending.iter().find(|p| p.prompt == prompt).expect("listed above");
                WAITING.set(!present(prompt));
                return;
            }
        }
    }
}

fn present(prompt: &PairingPrompt) -> bool {
    let Some((window, entry)) = super::alert_window() else {
        return false;
    };
    let id = prompt.prompt;
    let serial = SERIAL.get() + 1;
    SERIAL.set(serial);
    // SAFETY: the entry is live, so its host view is.
    let sheet = unsafe {
        crate::alerts::begin_sheet(entry.window.ns_view(), &alert(prompt), move |answer| answered(serial, id, answer))
    };
    let Some(sheet) = sheet else {
        return false;
    };
    SHOWING.with(|showing| *showing.borrow_mut() = Some(Showing { prompt: id, window, serial, sheet }));
    true
}

/// The sheet for `prompt` closed with `answer`, outside every borrow of the frame.
/// A withdrawn prompt is not answered. A sheet that ended without a button
/// went with its window: the prompt is asked again in another. Allow with
/// the window gone grants nothing, which declines.
fn answered(serial: u64, prompt: PromptId, answer: Option<usize>) {
    let window = SHOWING.with(|showing| {
        let mut showing = showing.borrow_mut();
        match &*showing {
            Some(s) if s.serial == serial => showing.take().map(|s| s.window),
            _ => None,
        }
    });
    let Some(window) = window else {
        return;
    };
    let Some(answer) = answer else {
        // Nothing else draws a frame for the windows left.
        WAITING.set(true);
        super::notify_all_windows();
        return;
    };
    let (profile, sealed) = match answer {
        ALLOW => super::window_entry(window).map_or((None, false), |entry| grant(&entry.state.borrow())),
        _ => (None, false),
    };
    crate::agent::bridge::answer_pairing(prompt, profile, sealed);
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;
    use crate::state::{BROWSER, Space};
    use crate::theme::SpaceTheme;

    #[test]
    fn the_oldest_prompt_shows_and_stays_until_it_is_settled() {
        assert_eq!(step(None, &[]), Step::Keep);
        assert_eq!(step(None, &[4, 7]), Step::Present(4));
        assert_eq!(step(Some((4, true)), &[4, 7]), Step::Keep);
    }

    #[test]
    fn a_prompt_settled_elsewhere_is_withdrawn_even_from_a_closed_window() {
        assert_eq!(step(Some((4, true)), &[7]), Step::Withdraw);
        assert_eq!(step(Some((4, false)), &[]), Step::Withdraw);
    }

    #[test]
    fn a_prompt_whose_window_closed_is_asked_again() {
        assert_eq!(step(Some((4, false)), &[4, 7]), Step::Forget);
        assert_eq!(step(None, &[4, 7]), Step::Present(4));
    }

    #[test]
    fn declining_is_the_default_button() {
        let prompt = PairingPrompt { prompt: 1, app: "probe".into(), executable: PathBuf::from("/usr/bin/probe") };
        let alert = alert(&prompt);
        assert_eq!(alert.buttons[0], "Don’t Allow");
        assert_eq!(alert.buttons[ALLOW], "Allow");
        assert_eq!(alert.title, "Allow “probe” to control Tangent?");
        assert!(alert.message.starts_with("/usr/bin/probe\n"));
    }

    #[test]
    fn allow_grants_the_profile_of_the_space_the_window_shows() {
        let (work, home) = (Uuid::from_u128(0xA), Uuid::from_u128(0xB));
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces = [(work, "Default"), (home, "Profile 2")]
                .into_iter()
                .map(|(id, profile)| Space {
                    id,
                    name: String::new(),
                    icon: String::new(),
                    profile_id: profile.into(),
                    theme: SpaceTheme::default_dark(),
                })
                .collect();
        });
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        assert_eq!(grant(&state), (None, false), "a window showing no space grants nothing");
        state.active_space_id = Some(home);
        assert_eq!(grant(&state), (Some("Profile 2".into()), false));
        state.active_space_id = Some(work);
        assert_eq!(grant(&state), (Some("Default".into()), false));
    }

    #[test]
    fn a_sealed_window_says_so() {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.prepare_incognito_boundary();
        assert!(state.seal_to_space(Uuid::from_u128(0xC)));
        let (_, sealed) = grant(&state);
        assert!(sealed);
    }
}
