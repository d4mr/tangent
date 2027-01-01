//! Tangent first-run onboarding state machine, read-only browser discovery,
//! and N-to-M multi-browser / multi-profile migration planner.
//!
//! - Preflight discovery (`discover`) is strictly read-only and metadata-only:
//!   zero Keychain prompts, zero secret material in Rust memory or UI
//!   projections, explicit `AccessState::NeedsPermission` for macOS TCC blocks.
//! - `MigrationPlan` models N detected source profiles across browsers routing
//!   into K Tangent Profiles (existing or newly created). The right-pane
//!   summary board (`TargetProfileSummary`) is derived fresh from the plan on
//!   every read, never cached.
//! - First run uses the separate transfer draft and native import host.
//!   Discovery starts after Get started. Only explicit review can commit.

pub mod audio;
pub mod discover;
pub mod transfer;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Supported source browsers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKind {
    Arc,
    Chrome,
    Dia,
    Brave,
    Edge,
    Firefox,
    Zen,
}

impl BrowserKind {
    pub const ALL: [Self; 7] = [
        Self::Arc,
        Self::Chrome,
        Self::Dia,
        Self::Brave,
        Self::Edge,
        Self::Firefox,
        Self::Zen,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Arc => "Arc",
            Self::Chrome => "Chrome",
            Self::Dia => "Dia",
            Self::Brave => "Brave",
            Self::Edge => "Edge",
            Self::Firefox => "Firefox",
            Self::Zen => "Zen",
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Arc => "arc",
            Self::Chrome => "chrome",
            Self::Dia => "dia",
            Self::Brave => "brave",
            Self::Edge => "edge",
            Self::Firefox => "firefox",
            Self::Zen => "zen",
        }
    }

    /// Priority when choosing the default primary session owner among multiple
    /// browsers routed into the same Tangent Profile (lower = higher priority).
    pub const fn session_priority(self) -> u8 {
        match self {
            Self::Arc => 0,
            Self::Dia => 1,
            Self::Chrome => 2,
            Self::Brave => 3,
            Self::Edge => 4,
            Self::Zen => 5,
            Self::Firefox => 6,
        }
    }

    pub const fn supports_spaces(self) -> bool {
        matches!(self, Self::Arc)
    }
}

/// Access outcome for reading a browser's local metadata directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessState {
    Readable,
    /// macOS App Data Protection / TCC returned `PermissionDenied`.
    NeedsPermission {
        path: PathBuf,
    },
    /// Metadata file existed but could not be parsed cleanly.
    Corrupt {
        reason: String,
    },
}

/// A browser whose Application Support root exists on disk, but macOS blocked
/// silent read access until the user grants folder access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionGatedBrowser {
    pub browser: BrowserKind,
    pub path: PathBuf,
}

/// One Space discovered from Arc's `StorableSidebar.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSpace {
    pub source_space_id: String,
    pub title: String,
    pub saved_items: usize,
    pub has_favorites: bool,
}

/// Non-secret metadata counts discovered for one source browser profile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCategories {
    pub spaces: Vec<DiscoveredSpace>,
    pub favorites_count: usize,
    pub bookmarks_count: usize,
    pub has_history: bool,
    pub has_logins: bool,
    pub has_sessions: bool,
}

impl SourceCategories {
    pub fn has_any_importable_data(&self) -> bool {
        !self.spaces.is_empty()
            || self.favorites_count > 0
            || self.bookmarks_count > 0
            || self.has_history
            || self.has_logins
            || self.has_sessions
    }
}

/// One discovered profile from an installed browser on this Mac.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceProfile {
    /// Stable deterministic key, e.g. `"arc:Default"` or `"chrome:Profile 1"`.
    pub id: String,
    pub browser: BrowserKind,
    /// On-disk profile directory name (e.g. `"Default"`, `"Profile 1"`, `"abcd.default-release"`).
    pub profile_dir_name: String,
    /// Human-readable label shown in the left pane (e.g. `"Personal"`, `"Work"`).
    pub display_name: String,
    /// Absolute path to the profile directory on disk (passed to C++ importer only).
    pub profile_path: PathBuf,
    pub access: AccessState,
    pub categories: SourceCategories,
}

/// Complete read-only preflight result across all installed browsers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoverySnapshot {
    pub sources: Vec<SourceProfile>,
    pub permission_gated: Vec<PermissionGatedBrowser>,
}

/// Per-source category switches toggled inside the 1-open-row accordion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportCategoryMask {
    pub spaces: bool,
    pub bookmarks: bool,
    pub history: bool,
    pub logins: bool,
    pub sessions: bool,
}

impl ImportCategoryMask {
    pub fn default_for(categories: &SourceCategories) -> Self {
        Self {
            spaces: !categories.spaces.is_empty() || categories.favorites_count > 0,
            bookmarks: categories.bookmarks_count > 0,
            history: categories.has_history,
            logins: categories.has_logins,
            sessions: categories.has_sessions,
        }
    }

    pub fn any_enabled(self) -> bool {
        self.spaces || self.bookmarks || self.history || self.logins || self.sessions
    }

    pub fn requires_keychain(self) -> bool {
        self.logins || self.sessions
    }
}

/// Plan-local identifier for a destination Tangent Profile.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TargetProfileId(pub String);

impl TargetProfileId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One destination Tangent Profile created or targeted by the migration plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetProfilePlan {
    pub id: TargetProfileId,
    pub name: String,
    pub is_existing: bool,
    /// Which enabled `SourceProfile.id` owns overlapping origin cookies when
    /// multiple browsers route into this Tangent Profile.
    pub primary_session_source: Option<String>,
}

/// Routing entry for one discovered `SourceProfile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceRouting {
    pub source_id: String,
    pub enabled: bool,
    pub target_profile_id: TargetProfileId,
    pub categories: ImportCategoryMask,
}

/// Mini browser badge on the right-pane Tangent Profile summary card:
/// e.g. `[Arc] 1`, `[Chrome] 2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserProfileCount {
    pub browser: BrowserKind,
    pub profile_count: usize,
}

/// Derived right-pane summary projection for one Tangent Profile.
/// Always computed fresh from `MigrationPlan` + `DiscoverySnapshot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetProfileSummary {
    pub id: TargetProfileId,
    pub name: String,
    pub is_existing: bool,
    /// Ordered by `BrowserKind::session_priority` for stable badge rendering.
    pub browser_badges: Vec<BrowserProfileCount>,
    pub enabled_source_ids: Vec<String>,
    pub primary_session_source: Option<(BrowserKind, String)>,
    pub space_names: Vec<String>,
    pub favorites_count: usize,
    pub bookmarks_count: usize,
    pub importing_history: bool,
    pub importing_logins: bool,
    pub importing_sessions: bool,
    pub needs_keychain_unlock: bool,
}

/// N-to-M migration plan mapping N discovered browser profiles to K Tangent Profiles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationPlan {
    pub targets: Vec<TargetProfilePlan>,
    pub routings: Vec<SourceRouting>,
    next_target_seq: u64,
}

/// Wire payload serialized to C++ `TangentImportCoordinator`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationPlanPayload {
    pub targets: Vec<TargetProfilePayload>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetProfilePayload {
    pub id: String,
    pub name: String,
    pub is_existing: bool,
    pub primary_session_source_id: Option<String>,
    pub sources: Vec<SourceImportPayload>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceImportPayload {
    pub source_id: String,
    pub browser: BrowserKind,
    pub profile_dir_name: String,
    pub profile_path: String,
    pub categories: ImportCategoryMask,
}

fn canonical_profile_group_key(display_name: &str) -> String {
    let trimmed = display_name.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("default")
        || trimmed.eq_ignore_ascii_case("person 1")
        || trimmed.eq_ignore_ascii_case("profile 1")
    {
        return "personal".to_string();
    }
    trimmed.to_ascii_lowercase()
}

fn friendly_target_name(display_name: &str) -> String {
    let trimmed = display_name.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("default")
        || trimmed.eq_ignore_ascii_case("person 1")
        || trimmed.eq_ignore_ascii_case("profile 1")
    {
        return "Personal".to_string();
    }
    trimmed.to_string()
}

impl MigrationPlan {
    /// Build a smart initial N-to-M routing plan from a discovery snapshot:
    /// - Profiles sharing a canonical name (e.g. Arc "Work" + Chrome "Work", or
    ///   "Default"/"Person 1" -> "Personal") automatically group into one
    ///   destination Tangent Profile.
    /// - Distinct profile names become separate Tangent Profiles.
    /// - Always ensures at least one default `"Personal"` Tangent Profile exists.
    pub fn from_discovery(snapshot: &DiscoverySnapshot) -> Self {
        let mut plan = Self::default();
        let mut group_to_target: BTreeMap<String, TargetProfileId> = BTreeMap::new();

        for source in &snapshot.sources {
            let group_key = canonical_profile_group_key(&source.display_name);
            let target_id = if let Some(existing) = group_to_target.get(&group_key) {
                existing.clone()
            } else {
                let id = plan.allocate_target_id();
                plan.targets.push(TargetProfilePlan {
                    id: id.clone(),
                    name: friendly_target_name(&source.display_name),
                    is_existing: false,
                    primary_session_source: None,
                });
                group_to_target.insert(group_key, id.clone());
                id
            };

            let categories = ImportCategoryMask::default_for(&source.categories);
            let enabled = matches!(source.access, AccessState::Readable)
                && source.categories.has_any_importable_data();
            plan.routings.push(SourceRouting {
                source_id: source.id.clone(),
                enabled,
                target_profile_id: target_id,
                categories,
            });
        }

        if plan.targets.is_empty() {
            let id = plan.allocate_target_id();
            plan.targets.push(TargetProfilePlan {
                id,
                name: "Personal".to_string(),
                is_existing: false,
                primary_session_source: None,
            });
        }

        plan.reconcile_primary_sessions(snapshot);
        plan
    }

    fn allocate_target_id(&mut self) -> TargetProfileId {
        self.next_target_seq = self.next_target_seq.wrapping_add(1).max(1);
        TargetProfileId(format!("tangent-profile-{}", self.next_target_seq))
    }

    pub fn create_target_profile(&mut self, name: &str) -> Option<TargetProfileId> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let id = self.allocate_target_id();
        self.targets.push(TargetProfilePlan {
            id: id.clone(),
            name: trimmed.to_string(),
            is_existing: false,
            primary_session_source: None,
        });
        Some(id)
    }

    pub fn rename_target_profile(&mut self, target_id: &TargetProfileId, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(target) = self.targets.iter_mut().find(|t| &t.id == target_id) else {
            return false;
        };
        target.name = trimmed.to_string();
        true
    }

    /// Delete an unused newly-created target profile (cannot delete if it is
    /// the last profile or still has sources routed to it).
    pub fn remove_empty_target_profile(&mut self, target_id: &TargetProfileId) -> bool {
        if self.targets.len() <= 1 {
            return false;
        }
        let has_routed = self
            .routings
            .iter()
            .any(|r| r.enabled && &r.target_profile_id == target_id);
        if has_routed {
            return false;
        }
        let Some(pos) = self
            .targets
            .iter()
            .position(|t| &t.id == target_id && !t.is_existing)
        else {
            return false;
        };
        let fallback_id = self
            .targets
            .iter()
            .find(|t| &t.id != target_id)
            .map(|t| t.id.clone());
        self.targets.remove(pos);
        if let Some(fallback) = fallback_id {
            for routing in &mut self.routings {
                if &routing.target_profile_id == target_id {
                    routing.target_profile_id = fallback.clone();
                }
            }
        }
        true
    }

    pub fn toggle_source(
        &mut self,
        source_id: &str,
        enabled: bool,
        snapshot: &DiscoverySnapshot,
    ) -> bool {
        let Some(routing) = self.routings.iter_mut().find(|r| r.source_id == source_id) else {
            return false;
        };
        routing.enabled = enabled;
        self.reconcile_primary_sessions(snapshot);
        true
    }

    pub fn route_source(
        &mut self,
        source_id: &str,
        target_id: TargetProfileId,
        snapshot: &DiscoverySnapshot,
    ) -> bool {
        if !self.targets.iter().any(|t| t.id == target_id) {
            return false;
        }
        let Some(routing) = self.routings.iter_mut().find(|r| r.source_id == source_id) else {
            return false;
        };
        routing.target_profile_id = target_id;
        self.reconcile_primary_sessions(snapshot);
        true
    }

    pub fn update_source_categories(
        &mut self,
        source_id: &str,
        edit: impl FnOnce(&mut ImportCategoryMask),
        snapshot: &DiscoverySnapshot,
    ) -> bool {
        let Some(routing) = self.routings.iter_mut().find(|r| r.source_id == source_id) else {
            return false;
        };
        edit(&mut routing.categories);
        self.reconcile_primary_sessions(snapshot);
        true
    }

    pub fn set_primary_session_source(
        &mut self,
        target_id: &TargetProfileId,
        source_id: &str,
    ) -> bool {
        let eligible = self.routings.iter().any(|r| {
            r.enabled
                && &r.target_profile_id == target_id
                && r.source_id == source_id
                && r.categories.sessions
        });
        if !eligible {
            return false;
        }
        let Some(target) = self.targets.iter_mut().find(|t| &t.id == target_id) else {
            return false;
        };
        target.primary_session_source = Some(source_id.to_string());
        true
    }

    /// Ensure every target profile's `primary_session_source` points to a valid
    /// enabled source with `sessions == true` (choosing by `BrowserKind::session_priority`).
    fn reconcile_primary_sessions(&mut self, snapshot: &DiscoverySnapshot) {
        let source_map: BTreeMap<&str, &SourceProfile> = snapshot
            .sources
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();

        for target in &mut self.targets {
            let candidates: Vec<&SourceProfile> = self
                .routings
                .iter()
                .filter(|r| r.enabled && r.target_profile_id == target.id && r.categories.sessions)
                .filter_map(|r| source_map.get(r.source_id.as_str()).copied())
                .filter(|s| s.categories.has_sessions)
                .collect();

            let current_valid = target
                .primary_session_source
                .as_deref()
                .is_some_and(|id| candidates.iter().any(|candidate| candidate.id == id));

            if !current_valid {
                target.primary_session_source = candidates
                    .into_iter()
                    .min_by_key(|s| (s.browser.session_priority(), s.id.as_str()))
                    .map(|s| s.id.clone());
            }
        }
    }

    /// Derive the right-pane summary cards fresh from current routings + discovery.
    pub fn summarize(&self, snapshot: &DiscoverySnapshot) -> Vec<TargetProfileSummary> {
        let source_map: BTreeMap<&str, &SourceProfile> = snapshot
            .sources
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();

        self.targets
            .iter()
            .map(|target| {
                let mut per_browser: BTreeMap<BrowserKind, usize> = BTreeMap::new();
                let mut enabled_source_ids = Vec::new();
                let mut space_names = Vec::new();
                let mut seen_spaces = HashSet::new();
                let mut favorites_count = 0usize;
                let mut bookmarks_count = 0usize;
                let mut importing_history = false;
                let mut importing_logins = false;
                let mut importing_sessions = false;

                for routing in &self.routings {
                    if !routing.enabled || routing.target_profile_id != target.id {
                        continue;
                    }
                    let Some(source) = source_map.get(routing.source_id.as_str()).copied() else {
                        continue;
                    };
                    if !routing.categories.any_enabled() {
                        continue;
                    }
                    enabled_source_ids.push(source.id.clone());
                    *per_browser.entry(source.browser).or_insert(0) += 1;

                    if routing.categories.spaces {
                        for sp in &source.categories.spaces {
                            if seen_spaces.insert(sp.title.to_ascii_lowercase()) {
                                space_names.push(sp.title.clone());
                            }
                        }
                        favorites_count += source.categories.favorites_count;
                    }
                    if routing.categories.bookmarks {
                        bookmarks_count += source.categories.bookmarks_count;
                    }
                    if routing.categories.history && source.categories.has_history {
                        importing_history = true;
                    }
                    if routing.categories.logins && source.categories.has_logins {
                        importing_logins = true;
                    }
                    if routing.categories.sessions && source.categories.has_sessions {
                        importing_sessions = true;
                    }
                }

                let mut browser_badges: Vec<BrowserProfileCount> = per_browser
                    .into_iter()
                    .map(|(browser, profile_count)| BrowserProfileCount {
                        browser,
                        profile_count,
                    })
                    .collect();
                browser_badges.sort_by_key(|b| b.browser.session_priority());

                let primary_session_source = target
                    .primary_session_source
                    .as_deref()
                    .and_then(|id| source_map.get(id).copied())
                    .map(|s| (s.browser, s.display_name.clone()));

                TargetProfileSummary {
                    id: target.id.clone(),
                    name: target.name.clone(),
                    is_existing: target.is_existing,
                    browser_badges,
                    enabled_source_ids,
                    primary_session_source,
                    space_names,
                    favorites_count,
                    bookmarks_count,
                    importing_history,
                    importing_logins,
                    importing_sessions,
                    needs_keychain_unlock: importing_logins || importing_sessions,
                }
            })
            .collect()
    }

    pub fn any_source_enabled(&self) -> bool {
        self.routings
            .iter()
            .any(|r| r.enabled && r.categories.any_enabled())
    }

    pub fn requires_keychain_unlock(&self) -> bool {
        self.routings
            .iter()
            .any(|r| r.enabled && r.categories.requires_keychain())
    }

    /// Build the validated wire payload for C++ `TangentImportCoordinator`.
    pub fn to_wire_payload(&self, snapshot: &DiscoverySnapshot) -> MigrationPlanPayload {
        let source_map: BTreeMap<&str, &SourceProfile> = snapshot
            .sources
            .iter()
            .map(|s| (s.id.as_str(), s))
            .collect();

        let targets = self
            .targets
            .iter()
            .filter_map(|target| {
                let sources: Vec<SourceImportPayload> = self
                    .routings
                    .iter()
                    .filter(|r| {
                        r.enabled && r.target_profile_id == target.id && r.categories.any_enabled()
                    })
                    .filter_map(|r| {
                        let source = source_map.get(r.source_id.as_str()).copied()?;
                        if !matches!(source.access, AccessState::Readable) {
                            return None;
                        }
                        Some(SourceImportPayload {
                            source_id: source.id.clone(),
                            browser: source.browser,
                            profile_dir_name: source.profile_dir_name.clone(),
                            profile_path: source.profile_path.to_string_lossy().into_owned(),
                            categories: r.categories,
                        })
                    })
                    .collect();

                if sources.is_empty() && !target.is_existing && self.targets.len() > 1 {
                    return None;
                }

                Some(TargetProfilePayload {
                    id: target.id.0.clone(),
                    name: target.name.clone(),
                    is_existing: target.is_existing,
                    primary_session_source_id: target.primary_session_source.clone(),
                    sources,
                })
            })
            .collect();

        MigrationPlanPayload { targets }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SearchChoice {
    pub engine: String,
    pub suggest: bool,
}

/// Tangent’s first-run sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingBeat {
    Arrival,
    CheckingStorage { skip: bool },
    Storage { skip: bool },
    OpeningStorage { skip: bool },
    WaitingForStorage { skip: bool },
    Import,
    Search,
    Tone,
    Sync,
    Home,
    Completed,
}

/// Audio cue derived purely from `(OnboardingBeat, sound_muted)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioStemCue {
    Silent,
    Hero,
    Loop,
    Handoff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryState {
    Idle,
    Scanning {
        generation: u64,
    },
    Ready {
        generation: u64,
        snapshot: DiscoverySnapshot,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    pub completed_sources: usize,
    pub total_sources: usize,
    pub current_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRunReceipt {
    pub profiles_created: usize,
    pub spaces_created: usize,
    pub bookmarks_imported: usize,
    pub logins_imported: usize,
    pub sessions_imported: usize,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportRunState {
    Idle,
    Running {
        generation: u64,
        progress: ImportProgress,
    },
    Finished {
        generation: u64,
        receipt: ImportRunReceipt,
    },
    Failed {
        generation: u64,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub struct OnboardingController {
    pub started_at: f64,
    pub paused_at: Option<f64>,
    pub beat: OnboardingBeat,
    pub storage_item: String,
    /// Where the macOS Keychain prompt is in this view. The host looks only
    /// while its own request waits, and says so when there is none.
    pub prompt: Option<[f32; 4]>,
    pub sound_muted: bool,
    /// Keep the current space untouched until a real choice is confirmed.
    pub preset: Option<usize>,
    pub search_engine: Option<String>,
    pub suggest: bool,
    /// Disposable availability from the native account sheet. Never a session.
    pub can_sign_in: bool,
    pub first_run: bool,
    /// Opened from Settings: the import and nothing else. It never marks,
    /// resets or replays first setup, and it makes no sound.
    pub import_only: bool,
    pub transfer: transfer::Transfer,
}

impl OnboardingController {
    pub fn new(first_run: bool, started_at: f64) -> Self {
        Self {
            started_at,
            paused_at: None,
            beat: OnboardingBeat::Arrival,
            storage_item: String::new(),
            prompt: None,
            sound_muted: false,
            preset: None,
            search_engine: None,
            suggest: false,
            can_sign_in: false,
            first_run,
            import_only: false,
            transfer: Default::default(),
        }
    }

    pub fn import_only(started_at: f64) -> Self {
        Self {
            beat: OnboardingBeat::Import,
            sound_muted: true,
            import_only: true,
            ..Self::new(false, started_at)
        }
    }

    pub fn advance(&mut self) {
        self.beat = match self.beat {
            OnboardingBeat::Arrival if self.first_run => {
                OnboardingBeat::CheckingStorage { skip: false }
            }
            OnboardingBeat::Arrival => OnboardingBeat::Import,
            OnboardingBeat::CheckingStorage { .. }
            | OnboardingBeat::Storage { .. }
            | OnboardingBeat::OpeningStorage { .. }
            | OnboardingBeat::WaitingForStorage { .. } => return,
            OnboardingBeat::Import => OnboardingBeat::Search,
            OnboardingBeat::Search => OnboardingBeat::Tone,
            OnboardingBeat::Tone if self.can_sign_in => OnboardingBeat::Sync,
            OnboardingBeat::Tone | OnboardingBeat::Sync => OnboardingBeat::Home,
            OnboardingBeat::Home | OnboardingBeat::Completed => OnboardingBeat::Completed,
        };
    }

    pub fn go_back(&mut self) {
        match self.beat {
            OnboardingBeat::Home if self.can_sign_in => self.beat = OnboardingBeat::Sync,
            OnboardingBeat::Home | OnboardingBeat::Sync => self.beat = OnboardingBeat::Tone,
            OnboardingBeat::Tone => self.beat = OnboardingBeat::Search,
            OnboardingBeat::Search => self.beat = OnboardingBeat::Import,
            OnboardingBeat::Import => self.transfer.back(),
            _ => {}
        }
    }

    pub fn audio_cue(&self) -> AudioStemCue {
        match self.beat {
            OnboardingBeat::Arrival => AudioStemCue::Hero,
            OnboardingBeat::CheckingStorage { .. }
            | OnboardingBeat::Storage { .. }
            | OnboardingBeat::OpeningStorage { .. }
            | OnboardingBeat::WaitingForStorage { .. }
            | OnboardingBeat::Import
            | OnboardingBeat::Search
            | OnboardingBeat::Tone
            | OnboardingBeat::Sync
            | OnboardingBeat::Home => AudioStemCue::Loop,
            OnboardingBeat::Completed if self.sound_muted => AudioStemCue::Silent,
            OnboardingBeat::Completed => AudioStemCue::Handoff,
        }
    }
}

/// Read-only discovery and migration planning, independent of first run.
#[derive(Clone, Debug)]
pub struct MigrationController {
    pub discovery: DiscoveryState,
    pub plan: MigrationPlan,
    /// One open row at a time in the left pane.
    pub expanded_source_id: Option<String>,
    pub import_run: ImportRunState,
    next_generation: u64,
}

impl Default for MigrationController {
    fn default() -> Self {
        Self {
            discovery: DiscoveryState::Idle,
            plan: MigrationPlan::from_discovery(&DiscoverySnapshot::default()),
            expanded_source_id: None,
            import_run: ImportRunState::Idle,
            next_generation: 0,
        }
    }
}

impl MigrationController {
    fn bump_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.next_generation
    }

    pub fn begin_discovery(&mut self) -> u64 {
        let generation = self.bump_generation();
        self.discovery = DiscoveryState::Scanning { generation };
        generation
    }

    /// Commit discovery results only if the generation matches the active scan.
    pub fn finish_discovery(&mut self, generation: u64, snapshot: DiscoverySnapshot) -> bool {
        let matches_active = matches!(
            self.discovery,
            DiscoveryState::Scanning { generation: active } if active == generation
        );
        if !matches_active {
            return false;
        }
        self.plan = MigrationPlan::from_discovery(&snapshot);
        self.expanded_source_id = snapshot.sources.first().map(|s| s.id.clone());
        self.discovery = DiscoveryState::Ready {
            generation,
            snapshot,
        };
        true
    }

    pub fn snapshot(&self) -> Option<&DiscoverySnapshot> {
        match &self.discovery {
            DiscoveryState::Ready { snapshot, .. } => Some(snapshot),
            _ => None,
        }
    }

    pub fn target_summaries(&self) -> Vec<TargetProfileSummary> {
        let empty = DiscoverySnapshot::default();
        let snap = self.snapshot().unwrap_or(&empty);
        self.plan.summarize(snap)
    }

    /// Keep one open row at a time in the left pane.
    pub fn toggle_expanded_source(&mut self, source_id: &str) {
        if self.expanded_source_id.as_deref() == Some(source_id) {
            self.expanded_source_id = None;
        } else {
            self.expanded_source_id = Some(source_id.to_string());
        }
    }

    pub fn start_import(&mut self) -> Option<(u64, MigrationPlanPayload)> {
        if matches!(self.import_run, ImportRunState::Running { .. }) {
            return None;
        }
        let snapshot = self.snapshot()?.clone();
        if !self.plan.any_source_enabled() {
            return None;
        }
        let payload = self.plan.to_wire_payload(&snapshot);
        let total_sources: usize = payload.targets.iter().map(|t| t.sources.len()).sum();
        let generation = self.bump_generation();
        self.import_run = ImportRunState::Running {
            generation,
            progress: ImportProgress {
                completed_sources: 0,
                total_sources,
                current_label: "Preparing import…".to_string(),
            },
        };
        Some((generation, payload))
    }

    pub fn update_import_progress(&mut self, generation: u64, progress: ImportProgress) -> bool {
        let Some(ImportRunState::Running {
            generation: active,
            progress: slot,
        }) = Some(&mut self.import_run)
        else {
            return false;
        };
        if *active != generation {
            return false;
        }
        *slot = progress;
        true
    }

    pub fn finish_import(
        &mut self,
        generation: u64,
        result: Result<ImportRunReceipt, String>,
    ) -> bool {
        let active = match &self.import_run {
            ImportRunState::Running { generation, .. } => *generation,
            _ => return false,
        };
        if active != generation {
            return false;
        }
        match result {
            Ok(receipt) => {
                self.import_run = ImportRunState::Finished {
                    generation,
                    receipt,
                };
            }
            Err(message) => {
                self.import_run = ImportRunState::Failed {
                    generation,
                    message,
                };
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_source(
        id: &str,
        browser: BrowserKind,
        name: &str,
        spaces: Vec<&str>,
        bookmarks: usize,
        sessions: bool,
    ) -> SourceProfile {
        SourceProfile {
            id: id.to_string(),
            browser,
            profile_dir_name: name.to_string(),
            display_name: name.to_string(),
            profile_path: PathBuf::from(format!("/tmp/{id}")),
            access: AccessState::Readable,
            categories: SourceCategories {
                spaces: spaces
                    .into_iter()
                    .enumerate()
                    .map(|(idx, title)| DiscoveredSpace {
                        source_space_id: format!("sp-{idx}"),
                        title: title.to_string(),
                        saved_items: 4,
                        has_favorites: idx == 0,
                    })
                    .collect(),
                favorites_count: if browser == BrowserKind::Arc { 5 } else { 0 },
                bookmarks_count: bookmarks,
                has_history: true,
                has_logins: true,
                has_sessions: sessions,
            },
        }
    }

    #[test]
    fn groups_matching_names_and_builds_mini_browser_badges() {
        let snapshot = DiscoverySnapshot {
            sources: vec![
                sample_source(
                    "arc:Default",
                    BrowserKind::Arc,
                    "Personal",
                    vec!["Home", "Reading"],
                    12,
                    true,
                ),
                sample_source(
                    "chrome:Default",
                    BrowserKind::Chrome,
                    "Default",
                    vec![],
                    84,
                    true,
                ),
                sample_source(
                    "chrome:Profile 1",
                    BrowserKind::Chrome,
                    "Work",
                    vec![],
                    41,
                    true,
                ),
                sample_source(
                    "chrome:Profile 2",
                    BrowserKind::Chrome,
                    "Client",
                    vec![],
                    19,
                    true,
                ),
            ],
            permission_gated: vec![],
        };

        let mut plan = MigrationPlan::from_discovery(&snapshot);
        assert_eq!(plan.targets.len(), 3); // Personal (Arc + Chrome Default), Work, Client

        // Route Chrome "Client" into "Personal" too so Personal has [Arc] 1, [Chrome] 2
        let personal_id = plan.targets[0].id.clone();
        assert!(plan.route_source("chrome:Profile 2", personal_id.clone(), &snapshot));

        let summaries = plan.summarize(&snapshot);
        let personal = summaries.iter().find(|s| s.id == personal_id).unwrap();
        assert_eq!(
            personal.browser_badges,
            vec![
                BrowserProfileCount {
                    browser: BrowserKind::Arc,
                    profile_count: 1
                },
                BrowserProfileCount {
                    browser: BrowserKind::Chrome,
                    profile_count: 2
                },
            ]
        );
        assert_eq!(personal.bookmarks_count, 12 + 84 + 19);
        assert_eq!(personal.space_names, vec!["Home", "Reading"]);
        // Arc automatically wins primary session ownership over Chrome.
        assert_eq!(
            personal.primary_session_source,
            Some((BrowserKind::Arc, "Personal".to_string()))
        );
        assert!(personal.needs_keychain_unlock);
    }

    #[test]
    fn primary_session_fails_over_when_arc_toggled_off() {
        let snapshot = DiscoverySnapshot {
            sources: vec![
                sample_source(
                    "arc:Default",
                    BrowserKind::Arc,
                    "Default",
                    vec!["Home"],
                    10,
                    true,
                ),
                sample_source(
                    "chrome:Default",
                    BrowserKind::Chrome,
                    "Default",
                    vec![],
                    20,
                    true,
                ),
            ],
            permission_gated: vec![],
        };

        let mut plan = MigrationPlan::from_discovery(&snapshot);
        let target_id = plan.targets[0].id.clone();
        assert_eq!(
            plan.targets[0].primary_session_source.as_deref(),
            Some("arc:Default")
        );

        assert!(plan.toggle_source("arc:Default", false, &snapshot));
        assert_eq!(
            plan.targets[0].primary_session_source.as_deref(),
            Some("chrome:Default")
        );

        let payload = plan.to_wire_payload(&snapshot);
        assert_eq!(payload.targets.len(), 1);
        assert_eq!(payload.targets[0].id, target_id.0);
        assert_eq!(payload.targets[0].sources.len(), 1);
        assert_eq!(payload.targets[0].sources[0].source_id, "chrome:Default");
    }

    #[test]
    fn generation_guards_reject_stale_discovery_and_import_receipts() {
        let mut ctrl = MigrationController::default();
        let gen1 = ctrl.begin_discovery();
        let gen2 = ctrl.begin_discovery();
        let snapshot = DiscoverySnapshot {
            sources: vec![sample_source(
                "arc:Default",
                BrowserKind::Arc,
                "Personal",
                vec!["Home"],
                5,
                true,
            )],
            permission_gated: vec![],
        };

        assert!(!ctrl.finish_discovery(gen1, snapshot.clone()));
        assert!(ctrl.finish_discovery(gen2, snapshot));

        let (imp_gen, payload) = ctrl.start_import().expect("valid import starts");
        assert_eq!(payload.targets.len(), 1);
        // Stale completion ignored.
        assert!(!ctrl.finish_import(imp_gen + 99, Ok(ImportRunReceipt::default())));
        assert!(matches!(ctrl.import_run, ImportRunState::Running { .. }));

        // Only the matching generation can complete this run.
        assert!(ctrl.finish_import(
            imp_gen,
            Ok(ImportRunReceipt {
                profiles_created: 1,
                spaces_created: 1,
                bookmarks_imported: 5,
                ..Default::default()
            })
        ));
        assert!(matches!(ctrl.import_run, ImportRunState::Finished { .. }));
    }

    #[test]
    fn create_rename_and_remove_target_profile_invariants() {
        let snapshot = DiscoverySnapshot::default();
        let mut plan = MigrationPlan::from_discovery(&snapshot);
        assert_eq!(plan.targets.len(), 1);
        assert!(!plan.remove_empty_target_profile(&plan.targets[0].id.clone()));

        let work = plan.create_target_profile("Work").unwrap();
        assert!(plan.rename_target_profile(&work, "Studio"));
        assert_eq!(plan.targets[1].name, "Studio");
        assert!(plan.remove_empty_target_profile(&work));
        assert_eq!(plan.targets.len(), 1);
    }
}
