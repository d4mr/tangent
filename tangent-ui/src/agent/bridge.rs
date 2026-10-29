//! The process-global half of the agent FFI: the one running [`Server`], and
//! the [`Host`] that turns its effects into calls
//! to the C++ callbacks `tangent_gpui_agent_start` registered.
//!
//! The `tangent_gpui_agent_*` exports in `lib.rs` are thin: each validates
//! its pointers and hands a fact or receipt to the endpoint's core thread.
//! None of them blocks, and none runs endpoint logic on the UI thread.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use super::endpoint::{Config, Effect, Input, OpenedTab};
use super::pairing::HostIdentity;
use super::server::{self, Host, Paths, Server};
use super::targets::TabFact;

pub type AttachFn = unsafe extern "C" fn(attach: u64, target_id: *const c_char);
pub type DispatchFn = unsafe extern "C" fn(attach: u64, message: *const u8, len: usize);
pub type DetachFn = unsafe extern "C" fn(attach: u64);
pub type OpenTabFn = unsafe extern "C" fn(
    request: u64,
    profile_key: *const c_char,
    space_id: *const c_char,
    space_name: *const c_char,
    url: *const c_char,
);
pub type CloseTabFn =
    unsafe extern "C" fn(request: u64, profile_key: *const c_char, tab_id: *const c_char);

/// The C++ adapter's entry points. Each copies what it needs and posts to the
/// UI thread; the pointers it receives are borrowed for the call only.
#[derive(Clone, Copy)]
pub struct Callbacks {
    pub attach: AttachFn,
    pub dispatch: DispatchFn,
    pub detach: DetachFn,
    pub open_tab: OpenTabFn,
    pub close_tab: CloseTabFn,
}

struct CallbackHost(Callbacks);

/// A string Chromium can read. CDP and URLs never carry NUL; one that does
/// came from a hostile peer and is cut there rather than smuggled past C++.
fn c(value: &str) -> CString {
    let end = value.find('\0').unwrap_or(value.len());
    CString::new(&value[..end]).unwrap_or_default()
}

impl Host for CallbackHost {
    fn effect(&self, effect: Effect) {
        let cb = self.0;
        // SAFETY: the callbacks were checked non-null at start and stay valid
        // for the process; every pointer passed lives until the call returns.
        unsafe {
            match effect {
                Effect::Attach { attach, target_id } => (cb.attach)(attach, c(&target_id).as_ptr()),
                Effect::Dispatch { attach, message } => {
                    (cb.dispatch)(attach, message.as_ptr(), message.len())
                }
                Effect::Detach { attach } => (cb.detach)(attach),
                Effect::OpenTab { request, profile, space_id, space_name, url } => {
                    let space = space_id.as_deref().map(c);
                    (cb.open_tab)(
                        request,
                        c(&profile).as_ptr(),
                        space.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                        c(&space_name).as_ptr(),
                        c(&url).as_ptr(),
                    )
                }
                Effect::CloseTab { request, profile, tab_id } => {
                    (cb.close_tab)(request, c(&profile).as_ptr(), c(&tab_id).as_ptr())
                }
            }
        }
    }
}

static SERVER: OnceLock<Server> = OnceLock::new();

#[derive(Debug, PartialEq, Eq)]
pub enum StartOutcome {
    Started,
    AlreadyStarted,
    Failed(String),
}

pub struct StartRequest {
    pub user_data_dir: PathBuf,
    pub config_without_uploads: Config,
    /// The bundled `tangent` shim. The peer walk passes through it to the
    /// app that spawned it, which is who the user pairs.
    pub shim: Option<PathBuf>,
    pub callbacks: Callbacks,
}

/// The directory of the image this code is linked into: the dylib in the
/// browser, the binary in tests. The shim ships beside the dylib.
pub fn own_image_dir() -> Option<PathBuf> {
    // SAFETY: dladdr only reads its out-parameter's fields on success, and
    // `dli_fname` then points into the loader's image list.
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(own_image_dir as *const libc::c_void, &mut info) == 0 || info.dli_fname.is_null() {
            return None;
        }
        let path = CStr::from_ptr(info.dli_fname).to_str().ok()?;
        Path::new(path).parent().map(Path::to_path_buf)
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub fn start(request: StartRequest) -> StartOutcome {
    if SERVER.get().is_some() {
        return StartOutcome::AlreadyStarted;
    }
    let paths = Paths::in_user_data(&request.user_data_dir);
    let config = Config { uploads_root: paths.uploads.clone(), ..request.config_without_uploads };
    let shim = request.shim;
    let is_ours = Arc::new(move |identity: &HostIdentity| {
        shim.as_deref().is_some_and(|shim| same_file(&identity.executable, shim))
    });
    match server::start(paths, config, Box::new(CallbackHost(request.callbacks)), is_ours) {
        Ok(server) => {
            if SERVER.set(server).is_err() {
                return StartOutcome::AlreadyStarted;
            }
            StartOutcome::Started
        }
        Err(e) => StartOutcome::Failed(e.to_string()),
    }
}

fn input(input: Input) {
    if let Some(server) = SERVER.get() {
        server.input(input);
    }
}

/// The workspace authority's ordinary tabs, as JSON `TabFact`s. A malformed
/// push is dropped whole, keeping the last good one, and logged.
pub fn set_tabs(json: &[u8]) {
    match serde_json::from_slice::<Vec<TabFact>>(json) {
        Ok(tabs) => input(Input::Tabs(tabs)),
        Err(e) => log::error!("agent: dropped a malformed tab push: {e}"),
    }
}

pub fn attached(attach: u64, ok: bool) {
    input(Input::Attached { attach, ok });
}

pub fn message(attach: u64, json: &[u8]) {
    match std::str::from_utf8(json) {
        Ok(json) => input(Input::HostMessage { attach, json: json.to_string() }),
        Err(_) => log::error!("agent: dropped a non-UTF-8 DevTools message"),
    }
}

pub fn detached(attach: u64) {
    input(Input::HostDetached { attach });
}

pub fn opened(request: u64, result: Result<OpenedTab, String>) {
    input(Input::Opened { request, result });
}

pub fn closed(request: u64, ok: bool) {
    input(Input::Closed { request, ok });
}

/// The user's answer to a pairing prompt (the chrome's prompt, or a test).
pub fn answer_pairing(prompt: u64, profile: Option<String>, sealed: bool) {
    input(Input::PairingDecision { prompt, profile, sealed });
}

/// The oldest prompt waiting for the user, or 0.
pub fn pending_prompt() -> u64 {
    SERVER
        .get()
        .and_then(|server| {
            let ui = server.ui();
            let ui = ui.lock().unwrap_or_else(|p| p.into_inner());
            ui.prompts.first().map(|p| p.prompt)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interior_nul_is_cut_not_smuggled() {
        assert_eq!(c("ab\0cd").as_bytes(), b"ab");
        assert_eq!(c("plain").as_bytes(), b"plain");
    }

    #[test]
    fn own_image_is_this_test_binary() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(own_image_dir().unwrap().canonicalize().unwrap(), exe.parent().unwrap().canonicalize().unwrap());
    }

    #[test]
    fn shim_identity_is_matched_by_file_not_by_name() {
        let exe = std::env::current_exe().unwrap();
        assert!(same_file(&exe, &exe));
        assert!(!same_file(&exe, Path::new("/usr/bin/true")));
        assert!(!same_file(Path::new("/nonexistent/tangent"), Path::new("/nonexistent/tangent")));
    }
}
