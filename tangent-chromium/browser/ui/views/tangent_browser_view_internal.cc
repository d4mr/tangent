// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/profile_directory.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"

#include "chrome/browser/lifetime/browser_shutdown.h"
#include "tangent/browser/tangent_headless_registry.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"

namespace tangent::browser_view_internal {

base::Uuid ParseTabUuid(std::string value) {
  value.erase(std::remove(value.begin(), value.end(), '-'), value.end());
  if (value.size() != 32) {
    return base::Uuid();
  }
  value.insert(20, "-");
  value.insert(16, "-");
  value.insert(12, "-");
  value.insert(8, "-");
  return base::Uuid::ParseCaseInsensitive(value);
}

std::optional<workspace::TabTarget> ParseTabTarget(
    const base::DictValue& event) {
  const base::DictValue* target = event.FindDict("target");
  const std::string* profile_key =
      target ? target->FindString("profile_key") : nullptr;
  const std::string* tab_id = target ? target->FindString("tab_id") : nullptr;
  if (!profile_key || !tab_id) {
    return std::nullopt;
  }
  return workspace::TabTarget{workspace::ProfileKey(*profile_key),
                              workspace::TabId(*tab_id)};
}

std::optional<workspace::SavedTarget> ParseSavedTarget(
    const base::DictValue& event) {
  const base::DictValue* target = event.FindDict("target");
  const std::string* profile_key =
      target ? target->FindString("profile_key") : nullptr;
  const std::string* space_id =
      target ? target->FindString("space_id") : nullptr;
  const std::string* saved_id =
      target ? target->FindString("saved_id") : nullptr;
  if (!profile_key || !space_id || !saved_id) {
    return std::nullopt;
  }
  return workspace::SavedTarget{
      workspace::ProfileKey(*profile_key), workspace::SpaceId(*space_id),
      workspace::SavedId(*saved_id)};
}

std::optional<InsertAnchor> ParseInsertAnchor(const base::DictValue& event,
                                              std::string_view key) {
  const base::Value* value = event.Find(key);
  if (!value) {
    return std::nullopt;
  }
  if (value->is_none()) {
    return InsertAnchor{};
  }
  const std::string* text = value->GetIfString();
  const base::Uuid uuid =
      text ? base::Uuid::ParseLowercase(*text) : base::Uuid();
  if (!uuid.is_valid()) {
    return std::nullopt;
  }
  return InsertAnchor{uuid};
}

std::optional<TangentSavedTabBridge::InsertBefore> SavedInsertBefore(
    const InsertAnchor& anchor) {
  if (!anchor.before) {
    return std::nullopt;
  }
  return TangentSavedTabBridge::InsertBefore(*anchor.before);
}

// Thin local alias over the shared resolver (tangent_tab_id.h): identity
// resolves only inside an already-chosen authoritative model. The workspace
// presentation backend uses the shared helper directly.
// The command naming `peek` as shown in `viewport_id`.
workspace::PeekCommandTarget PeekCommandTargetIn(
    const std::string& viewport_id, const workspace::PeekTarget& peek) {
  return workspace::PeekCommandTarget{workspace::ViewportId(viewport_id),
                                      peek.profile_key, peek.anchor_tab_id,
                                      peek.generation, peek.peek_tab_id};
}

content::WebContents* ResolveTabInHost(Browser* host,
                                       const workspace::TabId& tab_id) {
  if (!host) {
    return nullptr;
  }
  content::WebContents* contents = TangentTabId::FindInModel(
      host->tab_strip_model(), base::Uuid::ParseLowercase(tab_id.value()));
  return contents && !contents->IsBeingDestroyed() ? contents : nullptr;
}

workspace::TabTarget TabTargetForContents(content::WebContents* contents) {
  Profile* profile = contents ? Profile::FromBrowserContext(
                                    contents->GetBrowserContext())
                              : nullptr;
  return workspace::TabTarget{
      workspace::ProfileKey(profile ? ProfileRuntimeKey(profile)
                                    : std::string()),
      workspace::TabId(contents ? TangentTabId::GetOrCreate(contents)
                                      .AsLowercaseString()
                                : std::string())};
}

workspace::SavedTarget SavedTargetForRow(
    Profile* profile,
    const base::Uuid& space_id,
    const TangentSavedTabBridge::Row& row) {
  return workspace::SavedTarget{
      workspace::ProfileKey(profile ? ProfileRuntimeKey(profile)
                                    : std::string()),
      workspace::SpaceId(space_id.AsLowercaseString()),
      workspace::SavedId(row.saved_id.AsLowercaseString())};
}

// Which host holds a saved row's live instance, asked of the one workspace
// resolver immediately before every saved-row materialization. Identity is
// unique per profile by construction, so there is no conflict case.
TangentWorkspaceService::ResolvedTabTarget FindProfileLiveTab(
    Profile* profile,
    const base::Uuid& tab_id) {
  if (!profile || !tab_id.is_valid()) {
    return {};
  }
  return TangentWorkspaceService::GetInstance()->Resolve(workspace::TabTarget{
      workspace::ProfileKey(ProfileRuntimeKey(profile)),
      workspace::TabId(tab_id.AsLowercaseString())});
}

// 16 UUID bytes from a lowercase UUID string (saved-tab guids). Zeroed on
// malformed input.
std::array<uint8_t, 16> UuidBytesFromString(const std::string& uuid_string) {
  std::string hex;
  hex.reserve(32);
  for (char c : uuid_string) {
    if (c != '-') {
      hex.push_back(c);
    }
  }
  std::array<uint8_t, 16> bytes{};
  if (hex.size() == 32) {
    base::HexStringToSpan(hex, bytes);
  }
  return bytes;
}

// Pack a "#rrggbb" hex color into 0xRRGGBBAA (opaque alpha). 0 on malformed
// input, which the Rust side treats as "unset".
uint32_t PackRgbaHex(const std::string& hex_color) {
  std::string hex = hex_color;
  if (!hex.empty() && hex.front() == '#') {
    hex.erase(hex.begin());
  }
  if (hex.size() != 6) {
    return 0;
  }
  std::array<uint8_t, 3> rgb{};
  if (!base::HexStringToSpan(hex, rgb)) {
    return 0;
  }
  return (static_cast<uint32_t>(rgb[0]) << 24) |
         (static_cast<uint32_t>(rgb[1]) << 16) |
         (static_cast<uint32_t>(rgb[2]) << 8) | 0xFFu;
}

DisplayContext CommittedDisplayContext(Browser* viewport,
                                       const std::string& viewport_id,
                                       const std::string& space_id) {
  DisplayContext context =
      DisplayContextRegistry::GetInstance()->CommittedForViewport(viewport,
                                                                  space_id);
  if (context.viewport_id != viewport_id) {
    context.owner_browser = nullptr;
    context.contents_host = nullptr;
    context.profile = nullptr;
    context.contents = nullptr;
  }
  return context;
}

std::vector<TangentBrowserView*> RestoredViewportViews(Profile* profile) {
  std::vector<TangentBrowserView*> viewport_views;
  if (!profile) {
    return viewport_views;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (!window || window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || window->GetProfile() != profile ||
        GetInternalBrowserRole(window->GetSessionID().id()) !=
            InternalBrowserRole::kNone) {
      continue;
    }
    TangentBrowserView* tangent_view = TangentBrowserView::ForBrowser(window);
    if (tangent_view && tangent_view->has_gpui_bridge()) {
      viewport_views.push_back(tangent_view);
    }
  }
  return viewport_views;
}

// A shell restored from a session record that carried its own SpaceId. Restored
// shells survive startup together; only untagged shells are reduced around
// them.
bool IsSessionRestoredViewport(const TangentBrowserView* view) {
  return TangentWorkspaceService::GetInstance()
      ->RestoredViewportSpace(view->browser()->GetSessionID())
      .has_value();
}

TangentBrowserView* PreferredRestoredViewport(
    const std::vector<TangentBrowserView*>& views) {
  return views.empty()
             ? nullptr
             : *std::ranges::max_element(
                   views, [](TangentBrowserView* lhs, TangentBrowserView* rhs) {
                     const int lhs_tabs =
                         lhs->browser()->GetTabStripModel()->count();
                     const int rhs_tabs =
                         rhs->browser()->GetTabStripModel()->count();
                     if (lhs_tabs != rhs_tabs) {
                       return lhs_tabs < rhs_tabs;
                     }
                     const bool lhs_active =
                         lhs->GetWidget() && lhs->GetWidget()->IsActive();
                     const bool rhs_active =
                         rhs->GetWidget() && rhs->GetWidget()->IsActive();
                     if (lhs_active != rhs_active) {
                       return !lhs_active;
                     }
                     return lhs->browser()->GetSessionID().id() <
                            rhs->browser()->GetSessionID().id();
                   });
}

// Resolves every DISTINCT space-backing profile_key to its Profile — one
// ProfileManager lookup per key per sync (docs/tab-model.md, "Profile binding
// and lifetime" — never retain a raw Profile* across tasks; re-resolve per use:
// the sync fan-outs serialize every space whose profile is LOADED, so the
// swipe's cross-profile neighbor columns render real rows mid-drag). Lookup
// only, never loads (rules 2/3: profiles are resolved fresh at use time, and
// an unloaded profile renders identity-only until something else loads it) —
// keys whose profile is not loaded map to nullptr; callers skip those spaces.
std::map<std::string, Profile*> LoadedSpaceProfiles(
    Profile* viewport_profile) {
  std::map<std::string, Profile*> profiles;
  ProfileManager* pm = g_browser_process->profile_manager();
  base::FilePath user_data_dir;
  if (!pm || !base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    return profiles;
  }
  // A SEALED (off-the-record) viewport sees only the profile domain it owns.
  //
  // This function answers "which profiles may this viewport project", and the
  // answer depends on who asks. An Incognito window must never receive the
  // titles, URLs or favicon bytes of regular profiles, not even unrendered:
  // they would be in the sealed window's memory. The incognito boundary in Rust
  // discards durable surfaces but not `tabs`, because those are stopped here.
  //
  // Ephemeral keys were already gated this way. Durable ones now are too,
  // which is the whole difference.
  const bool sealed = viewport_profile && viewport_profile->IsOffTheRecord();
  for (const workspace::SpaceRecord& space :
       TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
    auto [it, inserted] =
        profiles.try_emplace(space.profile_key.value(), nullptr);
    if (inserted) {
      if (sealed || space.lifetime == workspace::SpaceLifetime::kEphemeral) {
        // An ephemeral profile is never path-addressable and must never be
        // discovered process-wide. Only its owning viewport may resolve it.
        it->second =
            ProfileOwnsRuntimeKey(viewport_profile, space.profile_key.value())
                ? viewport_profile
                : nullptr;
      } else {
        const std::optional<workspace::DurableProfileKey> durable_profile =
            workspace::DurableProfileKey::CreateExact(
                space.profile_key.value());
        it->second = durable_profile
                         ? pm->GetProfileByPath(user_data_dir.Append(
                               durable_profile->basename().path()))
                         : nullptr;
      }
    }
  }
  return profiles;
}

// The loaded Profile backing `profile_key`, or null (unloaded / unknown key).
Profile* FindLoadedSpaceProfile(
    const std::map<std::string, Profile*>& space_profiles,
    const std::string& profile_key) {
  auto it = space_profiles.find(profile_key);
  return it != space_profiles.end() ? it->second : nullptr;
}

namespace {

struct WindowProjectionFanoutState {
  bool scheduled = false;
  bool tabs_dirty = false;
  bool saved_dirty = false;
  bool peeks_dirty = false;
};

WindowProjectionFanoutState& GlobalWindowProjectionFanoutState() {
  static WindowProjectionFanoutState state;
  return state;
}

}  // namespace

void RunAllWindowProjectionFanout(bool sync_tabs,
                                  bool sync_saved,
                                  bool sync_peeks) {
  if (browser_shutdown::HasShutdownStarted()) {
    return;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
        window->IsDeleteScheduled() || IsCloseCommitted(window)) {
      continue;
    }
    TangentBrowserView* tangent_view = TangentBrowserView::ForBrowser(window);
    if (!tangent_view) {
      continue;
    }
    if (sync_tabs) {
      tangent_view->tabs_projection().SyncTabs();
    }
    // Peek placement is derived from the ordinary display map, so a tab pass
    // always implies a Peek pass; a Peek page fact implies only this one.
    if (sync_tabs || sync_peeks) {
      tangent_view->tabs_projection().SyncPeeks();
    }
    if (sync_saved) {
      tangent_view->tabs_projection().SyncSavedTabs();
    }
  }
}

// One end-of-task process gate for the two per-window Chromium projections.
// A tab transaction can dirty both inputs and a BookmarkModel burst can fire
// many observer callbacks; either way each live window is visited once.
void ScheduleAllWindowProjectionFanout(bool tabs_dirty,
                                       bool saved_dirty,
                                       bool peeks_dirty) {
  WindowProjectionFanoutState& state = GlobalWindowProjectionFanoutState();
  state.tabs_dirty |= tabs_dirty;
  state.saved_dirty |= saved_dirty;
  state.peeks_dirty |= peeks_dirty;
  if (state.scheduled) {
    return;
  }
  state.scheduled = true;
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce([] {
        WindowProjectionFanoutState& pending =
            GlobalWindowProjectionFanoutState();
        const bool sync_tabs = std::exchange(pending.tabs_dirty, false);
        const bool sync_saved = std::exchange(pending.saved_dirty, false);
        const bool sync_peeks = std::exchange(pending.peeks_dirty, false);
        pending.scheduled = false;
        RunAllWindowProjectionFanout(sync_tabs, sync_saved, sync_peeks);
      }));
}

SavedProjectionSources::SavedProjectionSources() = default;
SavedProjectionSources::~SavedProjectionSources() = default;

SavedProjectionSources::SourceMap SavedProjectionSources::Resolve() {
  SourceMap sources;
  std::set<TangentSavedTabBridge*> desired;
  ProfileManager* manager =
      g_browser_process ? g_browser_process->profile_manager() : nullptr;
  base::FilePath user_data_dir;
  if (manager &&
      base::PathService::Get(chrome::DIR_USER_DATA, &user_data_dir)) {
    for (const workspace::SpaceRecord& space :
         TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces) {
      if (space.lifetime != workspace::SpaceLifetime::kDurable ||
          sources.contains(space.profile_key.value())) {
        continue;
      }
      const std::optional<workspace::DurableProfileKey> durable_profile =
          workspace::DurableProfileKey::CreateExact(
              space.profile_key.value());
      Profile* profile =
          durable_profile
              ? manager->GetProfileByPath(user_data_dir.Append(
                    durable_profile->basename().path()))
              : nullptr;
      TangentSavedTabBridge* bridge =
          TangentSavedTabBridge::GetForProfile(profile);
      if (!profile || !bridge) {
        continue;
      }
      sources.emplace(space.profile_key.value(), Source{profile, bridge});
      desired.insert(bridge);
    }
  }

  std::set<TangentSavedTabBridge*> observed;
  for (const auto& bridge : observations_.sources()) {
    observed.insert(bridge.get());
  }
  for (TangentSavedTabBridge* bridge : observed) {
    if (desired.contains(bridge)) {
      continue;
    }
    observations_.RemoveObservation(bridge);
  }
  for (TangentSavedTabBridge* bridge : desired) {
    if (!observations_.IsObservingSource(bridge)) {
      observations_.AddObservation(bridge);
    }
  }
  return sources;
}

void SavedProjectionSources::OnTangentSavedTabsChanged(
    TangentSavedTabBridge* bridge) {
  CHECK(observations_.IsObservingSource(bridge));
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                    /*saved_dirty=*/true);
}

void SavedProjectionSources::OnTangentSavedTabsDestroyed(
    TangentSavedTabBridge* bridge) {
  CHECK(observations_.IsObservingSource(bridge));
  observations_.RemoveObservation(bridge);
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                    /*saved_dirty=*/true);
}

SavedProjectionSources& GlobalSavedProjectionSources() {
  static base::NoDestructor<SavedProjectionSources> sources;
  return *sources;
}

// Product-facing alias for Chromium's internal pages. Registering a second URL
// scheme throughout content/omnibox would be invasive and would break existing
// WebUI security checks; translate only at Tangent's chrome boundary instead.
std::string TangentDisplayUrl(const GURL& url) {
  const std::string spec = url.spec();
  if (const auto* page = SavedDataPage::Find(spec))
    return std::string(page->alias);
  if (spec == "about:blank#tangent-settings") {
    return "tangent://settings";
  }
  if (spec == "about:blank#tangent-extensions") {
    return "tangent://extensions";
  }
  if (spec == "about:blank#tangent-history") {
    return "tangent://history";
  }
  if (spec == "about:blank#tangent-surfaces") {
    return "tangent://surfaces";
  }
  if (spec == "about:blank#tangent-dev") {
    return "tangent://dev";
  }
  constexpr std::string_view kChrome = "chrome://";
  if (base::StartsWith(spec, kChrome, base::CompareCase::INSENSITIVE_ASCII)) {
    return std::string("tangent://") + spec.substr(kChrome.size());
  }
  return spec;
}

// security_state::SecurityLevel of `contents`' visible entry: the same entry
// GetVisibleURL() names, so a level pushed beside TangentDisplayUrl(
// GetVisibleURL()) describes that URL. A raw fact; GPUI owns the marker.
uint8_t VisibleSecurityLevel(content::WebContents* contents) {
  if (const std::optional<uint8_t> webkit =
          TangentContentEngine::CarrierSecurityLevel(contents)) {
    return *webkit;
  }
  return static_cast<uint8_t>(
      contents ? chrome_security_state::GetSecurityLevel(contents)
               : security_state::NONE);
}

GURL TangentNavigationUrl(const std::string& input) {
  for (const auto& page : kSavedDataPages) {
    if (base::EqualsCaseInsensitiveASCII(input, page.url) ||
        base::EqualsCaseInsensitiveASCII(input, page.alias) ||
        base::EqualsCaseInsensitiveASCII(input, std::string(page.alias) + "/"))
      return GURL(page.url);
  }
  if (base::EqualsCaseInsensitiveASCII(input, "about:blank#tangent-settings")) {
    return GURL("about:blank#tangent-settings");
  }
  if (base::EqualsCaseInsensitiveASCII(input, "about:blank#tangent-extensions")) {
    return GURL("about:blank#tangent-extensions");
  }
  if (base::EqualsCaseInsensitiveASCII(input, "about:blank#tangent-history")) {
    return GURL("about:blank#tangent-history");
  }
  if (base::EqualsCaseInsensitiveASCII(input, "about:blank#tangent-surfaces")) {
    return GURL("about:blank#tangent-surfaces");
  }
  if (base::EqualsCaseInsensitiveASCII(input, "about:blank#tangent-dev")) {
    return GURL("about:blank#tangent-dev");
  }
  constexpr std::string_view kTangent = "tangent://";
  if (base::StartsWith(input, kTangent, base::CompareCase::INSENSITIVE_ASCII)) {
    const std::string_view rest = std::string_view(input).substr(kTangent.size());
    if (base::EqualsCaseInsensitiveASCII(rest, "settings") ||
        base::EqualsCaseInsensitiveASCII(rest, "settings/")) {
      return GURL("about:blank#tangent-settings");
    }
    if (base::EqualsCaseInsensitiveASCII(rest, "extensions") ||
        base::EqualsCaseInsensitiveASCII(rest, "extensions/")) {
      return GURL("about:blank#tangent-extensions");
    }
    if (base::EqualsCaseInsensitiveASCII(rest, "history") ||
        base::EqualsCaseInsensitiveASCII(rest, "history/")) {
      return GURL("about:blank#tangent-history");
    }
    if (base::EqualsCaseInsensitiveASCII(rest, "surfaces") ||
        base::EqualsCaseInsensitiveASCII(rest, "surfaces/")) {
      return GURL("about:blank#tangent-surfaces");
    }
    if (base::EqualsCaseInsensitiveASCII(rest, "dev") ||
        base::EqualsCaseInsensitiveASCII(rest, "dev/")) {
      return GURL("about:blank#tangent-dev");
    }
    return GURL(std::string("chrome://") + std::string(rest));
  }
  return GURL();
}

// The stock DevTools shortcuts need one owner-side interception after the
// renderer declines them. A transplanted WebContents still delegates raw key
// handling to its hidden owning BrowserView, while its native view and active
// accelerator target live in the visible viewport. AppKit menu accelerators
// (Cmd+Option+I) do not have this split; raw F12 does.
std::optional<int> DevToolsCommandForKeyEvent(
    const input::NativeWebKeyboardEvent& event) {
  if (event.GetType() != blink::WebInputEvent::Type::kRawKeyDown) {
    return std::nullopt;
  }
  const ui::Accelerator accelerator =
      ui::GetAcceleratorFromNativeWebKeyboardEvent(event);
  if (accelerator.key_code() == ui::VKEY_F12 &&
      accelerator.modifiers() == ui::EF_NONE) {
    return IDC_DEV_TOOLS_TOGGLE;
  }
  if (accelerator.key_code() == ui::VKEY_I &&
      accelerator.modifiers() == (ui::EF_COMMAND_DOWN | ui::EF_ALT_DOWN)) {
    return IDC_DEV_TOOLS;
  }
  return std::nullopt;
}

bool IsUnmodifiedEscapeKeyEvent(const input::NativeWebKeyboardEvent& event) {
  if (event.GetType() != blink::WebInputEvent::Type::kRawKeyDown &&
      event.GetType() != blink::WebInputEvent::Type::kKeyDown) {
    return false;
  }
  const ui::Accelerator accelerator =
      ui::GetAcceleratorFromNativeWebKeyboardEvent(event);
  return accelerator.key_code() == ui::VKEY_ESCAPE &&
         accelerator.modifiers() == ui::EF_NONE;
}

// static
void TangentExtensionUninstallHelper::Begin(
    Profile* profile,
    gfx::NativeWindow parent,
    const extensions::Extension* extension) {
  auto* helper = new TangentExtensionUninstallHelper();
  helper->dialog_ =
      extensions::ExtensionUninstallDialog::Create(profile, parent, helper);
  helper->dialog_->ConfirmUninstall(
      extension, extensions::UNINSTALL_REASON_USER_INITIATED,
      extensions::UNINSTALL_SOURCE_TOOLBAR_CONTEXT_MENU);
}

TangentExtensionUninstallHelper::TangentExtensionUninstallHelper() = default;
TangentExtensionUninstallHelper::~TangentExtensionUninstallHelper() = default;

void TangentExtensionUninstallHelper::OnExtensionUninstallDialogClosed(
    bool did_start_uninstall,
    const std::u16string& error) {
  delete this;
}

std::optional<uint32_t> DevToolsDockSideIndex(std::string_view side) {
  for (uint32_t index = 0; index < kDevToolsDockSides.size(); ++index) {
    if (kDevToolsDockSides[index] == side) {
      return index;
    }
  }
  return std::nullopt;
}

std::vector<ProfileAttributesEntry*> VisibleProfiles(ProfileManager* manager) {
  if (!manager) {
    return {};
  }
  std::vector<ProfileAttributesEntry*> profiles =
      manager->GetProfileAttributesStorage()
          .GetAllProfilesAttributesSortedForDisplay();
  std::erase_if(profiles, [](ProfileAttributesEntry* entry) {
    return !entry || entry->IsOmitted() || entry->IsSigninRequired() ||
           !IsProfileId(entry->GetPath().BaseName()) ||
           ProfileDeletionPending(entry->GetPath());
  });
  return profiles;
}

std::string ValidatedDefaultProfileKey(ProfileManager* manager) {
  const std::vector<ProfileAttributesEntry*> profiles =
      VisibleProfiles(manager);
  if (profiles.empty()) {
    return std::string();
  }
  const base::FilePath last_used = manager->GetLastUsedProfileDir();
  auto found =
      std::ranges::find_if(profiles, [&](ProfileAttributesEntry* entry) {
        // ProfileManager implementations expose either the profile directory
        // key or its full user-data path here. Validate both shapes against a
        // visible regular storage entry; never trust the pref alone.
        return entry->GetPath() == last_used ||
               entry->GetPath().BaseName() == last_used;
      });
  ProfileAttributesEntry* selected =
      found != profiles.end() ? *found : profiles.front();
  return selected->GetPath().BaseName().AsUTF8Unsafe();
}

ProfileProjectionObserver::ProfileProjectionObserver() = default;
ProfileProjectionObserver::~ProfileProjectionObserver() = default;

void ProfileProjectionObserver::EnsureObserving() {
  if (storage_observation_.IsObserving() || !g_browser_process ||
      !g_browser_process->profile_manager()) {
    return;
  }
  ProfileManager* manager = g_browser_process->profile_manager();
  manager_observation_.Observe(manager);
  storage_observation_.Observe(&manager->GetProfileAttributesStorage());
}

void ProfileProjectionObserver::OnProfileAdded(Profile*) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileAdded(const base::FilePath&) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileWasRemoved(const base::FilePath&,
                                                    const std::u16string&) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileNameChanged(const base::FilePath&,
                                                     const std::u16string&) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileSigninRequiredChanged(
    const base::FilePath&) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileIsOmittedChanged(
    const base::FilePath&) {
  Refresh();
}
void ProfileProjectionObserver::OnProfileManagerDestroying() {
  storage_observation_.Reset();
  manager_observation_.Reset();
}

void ProfileProjectionObserver::Refresh() {
  TangentBrowserView::SyncProfilesToGpui();
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/false,
                                    /*saved_dirty=*/true);
  ++revision_;
}

ProfileProjectionObserver& GlobalProfileProjectionObserver() {
  static base::NoDestructor<ProfileProjectionObserver> observer;
  return *observer;
}

std::optional<uint64_t> FindGeneration(const base::DictValue& event,
                                       std::string_view key) {
  if (std::optional<int> value = event.FindInt(key); value && *value > 0) {
    return static_cast<uint64_t>(*value);
  }
  const std::optional<double> value = event.FindDouble(key);
  if (!value || !std::isfinite(*value) || *value < 1.0 ||
      *value > 9'007'199'254'740'991.0 || std::floor(*value) != *value) {
    return std::nullopt;
  }
  return static_cast<uint64_t>(*value);
}

std::optional<workspace::PeekCommandTarget> ParsePeekCommandTarget(
    const base::DictValue& event,
    const std::string& source_viewport_id) {
  const std::optional<uint64_t> generation =
      FindGeneration(event, "generation");
  const std::string* profile_key = event.FindString("profile_key");
  const std::string* anchor_tab_id = event.FindString("anchor_tab_id");
  const std::string* peek_tab_id = event.FindString("peek_tab_id");
  const base::Uuid anchor =
      anchor_tab_id ? base::Uuid::ParseLowercase(*anchor_tab_id) : base::Uuid();
  const base::Uuid peek =
      peek_tab_id ? base::Uuid::ParseLowercase(*peek_tab_id) : base::Uuid();
  if (source_viewport_id.empty() || !generation || !profile_key ||
      profile_key->empty() || !anchor.is_valid() || !peek.is_valid() ||
      anchor == peek) {
    return std::nullopt;
  }
  return workspace::PeekCommandTarget{
      workspace::ViewportId(source_viewport_id),
      workspace::ProfileKey(*profile_key),
      workspace::TabId(anchor.AsLowercaseString()),
      *generation,
      workspace::TabId(peek.AsLowercaseString())};
}

// A live tab's icon: what the page asks for now, as sharp as the favicon
// controller has it, else the visible entry's 16-DIP pick (pages without a
// host).
std::vector<uint8_t> LiveFaviconPng(TangentFaviconController* controller,
                                    content::WebContents* contents,
                                    bool dark_background) {
  std::vector<uint8_t> png;
  if (controller) {
    png = controller->HiResFaviconPngFor(
        Profile::FromBrowserContext(contents->GetBrowserContext()),
        contents->GetLastCommittedURL(), contents, dark_background);
  }
  if (png.empty()) {
    if (content::NavigationEntry* entry =
            contents->GetController().GetVisibleEntry()) {
      const content::FaviconStatus& favicon = entry->GetFavicon();
      if (favicon.valid && !favicon.image.IsEmpty()) {
        png = FaviconPngForAppearance(favicon.image, dark_background);
      }
    }
  }
  return png;
}


}  // namespace tangent::browser_view_internal

namespace tangent {

using browser_view_internal::ScheduleAllWindowProjectionFanout;

TangentBrowserView::ModalDialogHost::ModalDialogHost(TangentBrowserView* view)
    : view_(view) {}

TangentBrowserView::ModalDialogHost::~ModalDialogHost() {
  for (web_modal::ModalDialogHostObserver& observer : observers_) {
    observer.OnHostDestroying();
  }
}

gfx::NativeView TangentBrowserView::ModalDialogHost::GetHostView() const {
  return view_->GetWidget()->GetNativeView();
}

gfx::Point TangentBrowserView::ModalDialogHost::GetDialogPosition(
    const gfx::Size& size) {
  const gfx::Rect& content = view_->GetGpuiContentBounds();
  int x = content.x() + std::max(0, (content.width() - size.width()) / 2);
  return gfx::Point(x, content.y());
}

gfx::Size TangentBrowserView::ModalDialogHost::GetMaximumDialogSize() {
  return view_->GetGpuiContentBounds().size();
}

void TangentBrowserView::ModalDialogHost::AddObserver(
    web_modal::ModalDialogHostObserver* observer) {
  observers_.AddObserver(observer);
}

void TangentBrowserView::ModalDialogHost::RemoveObserver(
    web_modal::ModalDialogHostObserver* observer) {
  observers_.RemoveObserver(observer);
}

TangentBrowserView::DisplayedLoadingObserver::DisplayedLoadingObserver(
    TangentBrowserView* view)
    : view_(view) {}

TangentBrowserView::DisplayedLoadingObserver::~DisplayedLoadingObserver() =
    default;

void TangentBrowserView::DisplayedLoadingObserver::ObserveDisplayedContents(
    content::WebContents* contents) {
  Observe(contents);
}

// Where a Peek grows from.
//
// A Peek opens out of the link the user clicked, so the browser has to know
// where the click landed -- and the navigation gateway cannot answer that: a
// throttle sees a URL and a disposition, never a cursor. This is the one
// callback in the browser process that carries the position, and it is
// already attached to exactly the contents a Peek can be anchored to.
void TangentBrowserView::DisplayedLoadingObserver::DidGetUserInteraction(
    const blink::WebInputEvent& event) {
  RecordPeekClickOrigin(web_contents(), event);
  RecordSplitLinkClick(web_contents(), event);
}

// Reload classification is reported FROM HERE, because this is the only
// callback that knows it.
//
// DidStartLoading cannot read a bool latched here: content orders these the
// other way round. `FrameTreeNode::TakeNavigationRequest` calls
// `DidStartLoading` at the moment the NavigationRequest is stored, and
// `DidStartNavigation` is only dispatched later, from
// `NavigationRequest::StartNavigation`. A latch would be read before it is
// written, and every reload would arrive tagged is_reload=false.
//
// No cross-callback state survives this: whichever order content chooses in
// some future revision, the reload epoch is emitted exactly once, by the
// callback holding the fact.
void TangentBrowserView::DisplayedLoadingObserver::DidStartNavigation(
    content::NavigationHandle* navigation_handle) {
  if (!navigation_handle->IsInPrimaryMainFrame()) {
    return;
  }
  if (navigation_handle->GetReloadType() != content::ReloadType::NONE) {
    view_->OnDisplayedLoadingChanged(/*loading=*/true, /*is_reload=*/true);
    return;
  }
  if (!navigation_handle->IsSameDocument()) {
    const bool loading = TangentContentEngine::IsLoading(web_contents());
    if (loading != view_->last_loading_) {
      view_->OnDisplayedLoadingChanged(loading, /*is_reload=*/false);
    }
  }
}

void TangentBrowserView::DisplayedLoadingObserver::DidStartLoading() {
  const bool loading = TangentContentEngine::IsLoading(web_contents());
  if (loading != view_->last_loading_) {
    view_->OnDisplayedLoadingChanged(loading, /*is_reload=*/false);
  }
}

void TangentBrowserView::DisplayedLoadingObserver::DidStopLoading() {
  if (view_->last_loading_) {
    view_->OnDisplayedLoadingChanged(false, false);
  }
}

// content reports every tab-fullscreen edge here, on entry and again when an
// exit completes, after the delegate's state has moved.
void TangentBrowserView::DisplayedLoadingObserver::DidToggleFullscreenModeForTab(
    bool entered_fullscreen,
    bool will_cause_resize) {
  view_->SyncDisplayedFullscreenToGpui();
}

void TangentBrowserView::DisplayedLoadingObserver::WebContentsDestroyed() {
  ObserveDisplayedContents(nullptr);
  view_->OnDisplayedLoadingChanged(false, false);
}

TangentBrowserView::PageSecurityObserver::PageSecurityObserver() = default;
TangentBrowserView::PageSecurityObserver::~PageSecurityObserver() = default;

void TangentBrowserView::PageSecurityObserver::Watch(
    content::WebContents* contents) {
  if (web_contents() != contents) {
    Observe(contents);
  }
}

void TangentBrowserView::PageSecurityObserver::DidChangeVisibleSecurityState() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                    /*saved_dirty=*/false,
                                    /*peeks_dirty=*/true);
}

void TangentBrowserView::PageSecurityObserver::DidFirstVisuallyNonEmptyPaint() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                    /*saved_dirty=*/false,
                                    /*peeks_dirty=*/true);
}

void TangentBrowserView::PageSecurityObserver::OnBackgroundColorChanged() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                    /*saved_dirty=*/false,
                                    /*peeks_dirty=*/true);
}

void TangentBrowserView::PageSecurityObserver::DidChangeThemeColor() {
  ScheduleAllWindowProjectionFanout(/*tabs_dirty=*/true,
                                    /*saved_dirty=*/false,
                                    /*peeks_dirty=*/true);
}

void TangentBrowserView::PageSecurityObserver::WebContentsDestroyed() {
  Observe(nullptr);
}

}  // namespace tangent
