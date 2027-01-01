//! Pairings: which host app may drive which profile.
//!
//! A pairing is a Rust-owned fact. Its key is the host app's code identity,
//! never the `tangent mcp` shim's, so every app that spawns the shim gets its
//! own prompt. A grant names exactly one profile. Pairings live in
//! `<user-data>/Tangent/agent/pairings.json` (mode 0600) and survive
//! restarts. A file this code cannot read is an error the user sees, never
//! a silently empty set: wiping it is the user's call.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What the endpoint learned about the process behind a connection, after
/// walking past Tangent's own binaries (`peer.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostIdentity {
    pub executable: PathBuf,
    /// The code-signing identifier, e.g. `com.anthropic.claude-code`.
    pub signing_id: Option<String>,
    /// Set only for Developer ID / App Store signatures.
    pub team_id: Option<String>,
    /// The code directory hash, hex. Ad-hoc signed binaries (Homebrew's
    /// `node`) have only this, so upgrading them asks again.
    pub cdhash: Option<String>,
}

impl HostIdentity {
    /// The key a grant is stored under. `None` when the code has no
    /// identity strong enough to key a grant to, which refuses pairing.
    pub fn key(&self) -> Option<String> {
        match (&self.team_id, &self.signing_id, &self.cdhash) {
            (Some(team), Some(id), _) => Some(format!("team:{team}:{id}")),
            (_, _, Some(cdhash)) => Some(format!("cdhash:{cdhash}")),
            _ => None,
        }
    }

    /// What the prompt calls the app: its bundle name when it is inside one,
    /// else the executable's file name.
    pub fn display_name(&self) -> String {
        let path = self.executable.to_string_lossy();
        if let Some(index) = path.find(".app/") {
            let bundle = &path[..index];
            if let Some(name) = bundle.rsplit('/').next() {
                return name.to_string();
            }
        }
        self.executable
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.into_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The per-client token: the handle settings revokes by.
    pub token: String,
    pub identity_key: String,
    pub display_name: String,
    pub executable: PathBuf,
    /// The one profile this grant names (a Tangent `ProfileKey` string).
    pub profile: String,
    /// The space this client's tabs open in (one space per client),
    /// learned from the first open's receipt. `None` until then, or after
    /// the user deleted it.
    #[serde(default)]
    pub space_id: Option<String>,
    pub created_unix: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    version: u32,
    grants: Vec<Grant>,
}

const VERSION: u32 = 1;

#[derive(Debug)]
pub enum StoreError {
    Read(PathBuf, String),
    Write(PathBuf, String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(path, why) => write!(
                f,
                "agent pairings at {} cannot be read ({why}); remove the file to start over",
                path.display()
            ),
            Self::Write(path, why) => {
                write!(
                    f,
                    "agent pairings at {} cannot be saved ({why})",
                    path.display()
                )
            }
        }
    }
}

/// Pairs that may never be granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRefusal {
    /// The host has no code identity strong enough to key a grant to.
    NoIdentity,
    /// Sealed Incognito profiles are never grantable.
    SealedProfile,
}

pub struct PairingStore {
    path: PathBuf,
    grants: Vec<Grant>,
}

impl PairingStore {
    pub fn path_in(user_data: &Path) -> PathBuf {
        user_data
            .join("Tangent")
            .join("agent")
            .join("pairings.json")
    }

    pub fn load(path: PathBuf) -> Result<Self, StoreError> {
        let grants = match fs::read(&path) {
            Ok(bytes) => {
                let file: File = serde_json::from_slice(&bytes)
                    .map_err(|e| StoreError::Read(path.clone(), e.to_string()))?;
                if file.version != VERSION {
                    return Err(StoreError::Read(
                        path,
                        format!("version {} is not {VERSION}", file.version),
                    ));
                }
                file.grants
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(StoreError::Read(path, e.to_string())),
        };
        Ok(Self { path, grants })
    }

    pub fn grants(&self) -> &[Grant] {
        &self.grants
    }

    pub fn find(&self, identity: &HostIdentity) -> Option<&Grant> {
        let key = identity.key()?;
        self.grants.iter().find(|g| g.identity_key == key)
    }

    pub fn by_token(&self, token: &str) -> Option<&Grant> {
        self.grants.iter().find(|g| g.token == token)
    }

    /// Record the user's approval. Replaces an earlier grant for the same
    /// app (one app, one profile), and saves before returning.
    pub fn grant(
        &mut self,
        identity: &HostIdentity,
        profile: &str,
        profile_is_sealed: bool,
        now_unix: u64,
    ) -> Result<Result<Grant, GrantRefusal>, StoreError> {
        let Some(key) = identity.key() else {
            return Ok(Err(GrantRefusal::NoIdentity));
        };
        if profile_is_sealed {
            return Ok(Err(GrantRefusal::SealedProfile));
        }
        let grant = Grant {
            token: uuid::Uuid::new_v4().to_string(),
            identity_key: key.clone(),
            display_name: identity.display_name(),
            executable: identity.executable.clone(),
            profile: profile.to_string(),
            space_id: None,
            created_unix: now_unix,
        };
        let mut next = self.grants.clone();
        next.retain(|g| g.identity_key != key);
        next.push(grant.clone());
        self.save(&next)?;
        self.grants = next;
        Ok(Ok(grant))
    }

    /// Record the space a grant's tabs open in.
    pub fn set_space(&mut self, token: &str, space_id: Option<String>) -> Result<(), StoreError> {
        let mut next = self.grants.clone();
        let Some(grant) = next.iter_mut().find(|g| g.token == token) else {
            return Ok(());
        };
        if grant.space_id == space_id {
            return Ok(());
        }
        grant.space_id = space_id;
        self.save(&next)?;
        self.grants = next;
        Ok(())
    }

    /// Revoke by token. Returns the revoked grant so the endpoint can
    /// disconnect every session bound to it.
    pub fn revoke(&mut self, token: &str) -> Result<Option<Grant>, StoreError> {
        let Some(index) = self.grants.iter().position(|g| g.token == token) else {
            return Ok(None);
        };
        let mut next = self.grants.clone();
        let revoked = next.remove(index);
        self.save(&next)?;
        self.grants = next;
        Ok(Some(revoked))
    }

    /// Atomic replace: write a sibling, fsync, rename. The directory and the
    /// file are owner-only.
    fn save(&self, grants: &[Grant]) -> Result<(), StoreError> {
        let fail = |e: std::io::Error| StoreError::Write(self.path.clone(), e.to_string());
        let dir = self.path.parent().expect("pairings path has a parent");
        fs::create_dir_all(dir).map_err(fail)?;
        set_mode(dir, 0o700).map_err(fail)?;
        let body = serde_json::to_vec_pretty(&File {
            version: VERSION,
            grants: grants.to_vec(),
        })
        .expect("grants serialize");
        let tmp = self.path.with_extension("json.tmp");
        {
            let mut file = open_owner_only(&tmp).map_err(fail)?;
            file.write_all(&body).map_err(fail)?;
            file.sync_all().map_err(fail)?;
        }
        fs::rename(&tmp, &self.path).map_err(fail)
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(unix)]
fn open_owner_only(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(name: &str, team: Option<&str>, cdhash: Option<&str>) -> HostIdentity {
        HostIdentity {
            executable: PathBuf::from(format!("/Applications/{name}.app/Contents/MacOS/{name}")),
            signing_id: Some(format!("com.example.{name}")),
            team_id: team.map(str::to_string),
            cdhash: cdhash.map(str::to_string),
        }
    }

    fn temp_store() -> (PathBuf, PairingStore) {
        let dir = std::env::temp_dir().join(format!("tangent-pairing-{}", uuid::Uuid::new_v4()));
        let path = PairingStore::path_in(&dir);
        (dir, PairingStore::load(path).unwrap())
    }

    #[test]
    fn pairings_survive_a_restart() {
        let (dir, mut store) = temp_store();
        let claude = identity("Claude", Some("TEAM1"), Some("aa"));
        let grant = store
            .grant(&claude, "profile-a", false, 1)
            .unwrap()
            .unwrap();
        let reloaded = PairingStore::load(store.path.clone()).unwrap();
        assert_eq!(reloaded.find(&claude), Some(&grant));
        assert_eq!(reloaded.grants().len(), 1);
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&store.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_apps_get_two_grants_and_revoking_one_keeps_the_other() {
        let (dir, mut store) = temp_store();
        let a = identity("Claude", Some("TEAM1"), None);
        let b = identity("Cursor", Some("TEAM2"), None);
        let ga = store.grant(&a, "p", false, 1).unwrap().unwrap();
        let gb = store.grant(&b, "p", false, 1).unwrap().unwrap();
        assert_ne!(ga.token, gb.token);
        assert_eq!(store.revoke(&ga.token).unwrap(), Some(ga));
        assert!(store.find(&a).is_none());
        assert_eq!(store.find(&b), Some(&gb));
        assert_eq!(store.revoke("missing").unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn regranting_an_app_replaces_its_profile() {
        let (dir, mut store) = temp_store();
        let a = identity("Claude", Some("TEAM1"), None);
        store.grant(&a, "p1", false, 1).unwrap().unwrap();
        store.grant(&a, "p2", false, 2).unwrap().unwrap();
        assert_eq!(store.grants().len(), 1);
        assert_eq!(store.find(&a).unwrap().profile, "p2");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn identity_keys_prefer_team_and_refuse_identityless_code() {
        assert_eq!(
            identity("A", Some("T"), Some("cd")).key().as_deref(),
            Some("team:T:com.example.A")
        );
        assert_eq!(
            identity("A", None, Some("cd")).key().as_deref(),
            Some("cdhash:cd")
        );
        assert_eq!(identity("A", None, None).key(), None);
        let (dir, mut store) = temp_store();
        assert_eq!(
            store
                .grant(&identity("A", None, None), "p", false, 1)
                .unwrap(),
            Err(GrantRefusal::NoIdentity)
        );
        assert_eq!(
            store
                .grant(&identity("A", Some("T"), None), "p", true, 1)
                .unwrap(),
            Err(GrantRefusal::SealedProfile)
        );
        assert!(store.grants().is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn display_name_uses_the_bundle() {
        assert_eq!(identity("Claude", None, None).display_name(), "Claude");
        let node = HostIdentity {
            executable: PathBuf::from("/opt/homebrew/bin/node"),
            signing_id: None,
            team_id: None,
            cdhash: Some("ab".into()),
        };
        assert_eq!(node.display_name(), "node");
    }

    #[test]
    fn an_unreadable_store_is_an_error_not_an_empty_set() {
        let dir = std::env::temp_dir().join(format!("tangent-pairing-{}", uuid::Uuid::new_v4()));
        let path = PairingStore::path_in(&dir);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{not json").unwrap();
        let err = PairingStore::load(path.clone())
            .err()
            .expect("corrupt store fails");
        assert!(err.to_string().contains("remove the file"), "{err}");
        fs::write(&path, br#"{"version":99,"grants":[]}"#).unwrap();
        assert!(PairingStore::load(path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
