//! Who is on the other end of an agent socket.
//!
//! The kernel names the peer process (`LOCAL_PEERTOKEN`); Security.framework
//! names its code. The endpoint then walks up the parent chain past
//! Tangent's own binaries (the `tangent mcp` shim) to the **host**: the app
//! that asked for the connection. Grants are keyed to the host's identity.

use std::ffi::{c_char, c_void};
use std::os::fd::RawFd;
use std::path::PathBuf;

use super::pairing::HostIdentity;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerError {
    /// The kernel would not name the peer.
    NoPeer,
    /// The peer, or an ancestor on the way to the host, has no valid code
    /// signature, or exited mid-walk.
    Unidentified(i32),
    /// Every process up to launchd is Tangent's own: nothing to grant.
    NoHost,
}

/// Process ids are reused, so the walk is bounded; real chains are short
/// (shim → Claude Code → shell → terminal).
const MAX_WALK: usize = 16;

pub fn peer_audit_token(fd: RawFd) -> Result<[u32; 8], PeerError> {
    let mut token = [0u32; 8];
    let mut len = std::mem::size_of_val(&token) as libc::socklen_t;
    // SAFETY: `token` is a writable buffer of `len` bytes.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of_val(&token) {
        return Err(PeerError::NoPeer);
    }
    Ok(token)
}

/// The pid inside an audit token (`audit_token_to_pid`: word 5).
pub fn token_pid(token: &[u32; 8]) -> i32 {
    token[5] as i32
}

pub fn parent_pid(pid: i32) -> Option<i32> {
    // SAFETY: proc_bsdinfo is plain old data; proc_pidinfo writes at most
    // `size` bytes into it.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let got = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        );
        (got == size).then_some(info.pbi_ppid as i32)
    }
}

pub fn executable(pid: i32) -> Option<PathBuf> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` has the length passed.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return None;
    }
    buf.truncate(len as usize);
    String::from_utf8(buf).ok().map(PathBuf::from)
}

/// Where a process is identified from: the connection's own audit token for
/// the peer (immune to pid reuse), a pid for its ancestors.
pub enum Subject {
    Token([u32; 8]),
    Pid(i32),
}

impl Subject {
    fn pid(&self) -> i32 {
        match self {
            Self::Token(t) => token_pid(t),
            Self::Pid(p) => *p,
        }
    }
}

/// The running code's signing identity, after checking the running code is
/// still valid against its signature.
pub fn code_identity(subject: &Subject) -> Option<HostIdentity> {
    let path = executable(subject.pid())?;
    let info = sec::signing_information(subject)?;
    Some(HostIdentity {
        executable: path,
        signing_id: info.identifier,
        team_id: info.team,
        cdhash: info.cdhash,
    })
}

/// Walk from the connection's peer to the host app. `is_ours` says which
/// identities are Tangent's own binaries to walk past.
pub fn resolve_host(
    token: [u32; 8],
    is_ours: impl Fn(&HostIdentity) -> bool,
) -> Result<HostIdentity, PeerError> {
    resolve_with(Subject::Token(token), is_ours, code_identity, parent_pid)
}

fn resolve_with(
    mut subject: Subject,
    is_ours: impl Fn(&HostIdentity) -> bool,
    identify: impl Fn(&Subject) -> Option<HostIdentity>,
    parent: impl Fn(i32) -> Option<i32>,
) -> Result<HostIdentity, PeerError> {
    for _ in 0..MAX_WALK {
        let pid = subject.pid();
        let identity = identify(&subject).ok_or(PeerError::Unidentified(pid))?;
        if !is_ours(&identity) {
            return Ok(identity);
        }
        match parent(pid) {
            Some(ppid) if ppid > 1 && ppid != pid => subject = Subject::Pid(ppid),
            _ => return Err(PeerError::NoHost),
        }
    }
    Err(PeerError::NoHost)
}

mod sec {
    use super::*;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFIndex = isize;

    #[repr(C)]
    struct CFDictionaryKeyCallBacks([usize; 6]);
    #[repr(C)]
    struct CFDictionaryValueCallBacks([usize; 5]);

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;
    const K_SEC_CS_SIGNING_INFORMATION: u32 = 1 << 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeDictionaryKeyCallBacks: CFDictionaryKeyCallBacks;
        static kCFTypeDictionaryValueCallBacks: CFDictionaryValueCallBacks;
        fn CFDictionaryCreate(
            allocator: CFTypeRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            count: CFIndex,
            key_callbacks: *const CFDictionaryKeyCallBacks,
            value_callbacks: *const CFDictionaryValueCallBacks,
        ) -> CFDictionaryRef;
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberCreate(allocator: CFTypeRef, kind: CFIndex, value: *const c_void) -> CFTypeRef;
        fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
        fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
        fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
        fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, size: CFIndex, enc: u32) -> u8;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFDataGetTypeID() -> usize;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecGuestAttributePid: CFStringRef;
        static kSecGuestAttributeAudit: CFStringRef;
        static kSecCodeInfoIdentifier: CFStringRef;
        static kSecCodeInfoTeamIdentifier: CFStringRef;
        static kSecCodeInfoUnique: CFStringRef;
        fn SecCodeCopyGuestWithAttributes(
            host: CFTypeRef,
            attributes: CFDictionaryRef,
            flags: u32,
            guest: *mut CFTypeRef,
        ) -> i32;
        fn SecCodeCheckValidity(code: CFTypeRef, flags: u32, requirement: CFTypeRef) -> i32;
        fn SecCodeCopySigningInformation(
            code: CFTypeRef,
            flags: u32,
            information: *mut CFDictionaryRef,
        ) -> i32;
    }

    /// Releases a CF object when dropped.
    struct Owned(CFTypeRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own one retain on a non-null CF object.
                unsafe { CFRelease(self.0) }
            }
        }
    }

    pub struct SigningInfo {
        pub identifier: Option<String>,
        pub team: Option<String>,
        pub cdhash: Option<String>,
    }

    pub fn signing_information(subject: &Subject) -> Option<SigningInfo> {
        // SAFETY: every CF object created here is owned by an `Owned` and
        // released once; borrowed values from the info dictionary are read
        // while it is alive and type-checked before use.
        unsafe {
            let (key, value) = match subject {
                Subject::Token(token) => (
                    kSecGuestAttributeAudit,
                    Owned(CFDataCreate(
                        std::ptr::null(),
                        token.as_ptr().cast(),
                        std::mem::size_of_val(token) as CFIndex,
                    )),
                ),
                Subject::Pid(pid) => (
                    kSecGuestAttributePid,
                    Owned(CFNumberCreate(
                        std::ptr::null(),
                        K_CF_NUMBER_SINT32_TYPE,
                        (pid as *const i32).cast(),
                    )),
                ),
            };
            if value.0.is_null() {
                return None;
            }
            let keys = [key];
            let values = [value.0];
            let attrs = Owned(CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            ));
            let mut code: CFTypeRef = std::ptr::null();
            if SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.0, 0, &mut code) != 0 {
                return None;
            }
            let code = Owned(code);
            if SecCodeCheckValidity(code.0, 0, std::ptr::null()) != 0 {
                return None;
            }
            let mut info: CFDictionaryRef = std::ptr::null();
            if SecCodeCopySigningInformation(code.0, K_SEC_CS_SIGNING_INFORMATION, &mut info) != 0 {
                return None;
            }
            let info = Owned(info);
            Some(SigningInfo {
                identifier: string(CFDictionaryGetValue(info.0, kSecCodeInfoIdentifier)),
                team: string(CFDictionaryGetValue(info.0, kSecCodeInfoTeamIdentifier)),
                cdhash: hex(CFDictionaryGetValue(info.0, kSecCodeInfoUnique)),
            })
        }
    }

    unsafe fn string(value: CFTypeRef) -> Option<String> {
        // SAFETY: the caller passes a borrowed CF object or null.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
                return None;
            }
            let mut buf = vec![0 as c_char; 1024];
            if CFStringGetCString(value, buf.as_mut_ptr(), 1024, K_CF_STRING_ENCODING_UTF8) == 0 {
                return None;
            }
            std::ffi::CStr::from_ptr(buf.as_ptr())
                .to_str()
                .ok()
                .map(str::to_string)
        }
    }

    unsafe fn hex(value: CFTypeRef) -> Option<String> {
        // SAFETY: the caller passes a borrowed CF object or null.
        unsafe {
            if value.is_null() || CFGetTypeID(value) != CFDataGetTypeID() {
                return None;
            }
            let len = CFDataGetLength(value) as usize;
            let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(value), len);
            Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn a_socket_peer_resolves_to_this_test_binary() {
        let (a, _b) = UnixStream::pair().unwrap();
        let token = peer_audit_token(a.as_raw_fd()).unwrap();
        assert_eq!(token_pid(&token), std::process::id() as i32);
        let me = code_identity(&Subject::Token(token)).expect("test binary is signed");
        assert_eq!(
            me.executable,
            std::env::current_exe().unwrap().canonicalize().unwrap()
        );
        // The arm64 linker ad-hoc signs every binary: a cdhash at least.
        assert!(me.cdhash.is_some(), "{me:?}");
        assert!(me.key().is_some());
    }

    #[test]
    fn walking_past_our_own_binary_reaches_the_parent() {
        let (a, _b) = UnixStream::pair().unwrap();
        let token = peer_audit_token(a.as_raw_fd()).unwrap();
        let me = std::env::current_exe().unwrap().canonicalize().unwrap();
        let host = resolve_host(token, |id| id.executable == me).unwrap();
        assert_ne!(host.executable, me);
        assert_eq!(
            Some(host.executable),
            executable(parent_pid(std::process::id() as i32).unwrap())
        );
    }

    fn fake(path: &str) -> HostIdentity {
        HostIdentity {
            executable: PathBuf::from(path),
            signing_id: None,
            team_id: None,
            cdhash: Some(path.into()),
        }
    }

    #[test]
    fn the_walk_stops_at_launchd_and_on_unidentified_code() {
        // 30 (shim) → 20 (shim) → 1: everything is ours.
        let chain = |pid: i32| match pid {
            30 => Some(20),
            20 => Some(1),
            _ => None,
        };
        let all_ours = resolve_with(
            Subject::Pid(30),
            |_| true,
            |s| Some(fake(&s.pid().to_string())),
            chain,
        );
        assert_eq!(all_ours, Err(PeerError::NoHost));
        let unsigned_parent = resolve_with(
            Subject::Pid(30),
            |id| id.executable == std::path::Path::new("30"),
            |s| (s.pid() == 30).then(|| fake("30")),
            chain,
        );
        assert_eq!(unsigned_parent, Err(PeerError::Unidentified(20)));
        let host = resolve_with(
            Subject::Pid(30),
            |id| id.executable == std::path::Path::new("30"),
            |s| Some(fake(&s.pid().to_string())),
            chain,
        );
        assert_eq!(host.unwrap().executable, PathBuf::from("20"));
        // A cycle in reported parents cannot spin forever.
        let cycle = resolve_with(
            Subject::Pid(5),
            |_| true,
            |_| Some(fake("x")),
            |p| Some(p + 1),
        );
        assert_eq!(cycle, Err(PeerError::NoHost));
    }
}
