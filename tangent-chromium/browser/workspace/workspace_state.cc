// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/workspace/workspace_state.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <ranges>
#include <set>
#include <utility>
#include <variant>
#include <vector>

#include "base/check.h"

namespace tangent::workspace {

namespace {

bool IsEmpty(const SpaceId& id) {
  return id.value().empty();
}

bool IsEmpty(const ViewportId& id) {
  return id.value().empty();
}

bool IsEmpty(const ProfileKey& key) {
  return key.value().empty();
}

bool IsEmpty(const TabId& id) {
  return id.value().empty();
}

bool IsEmpty(const SavedId& id) {
  return id.value().empty();
}

bool IsValidTheme(const SpaceSeed& seed) {
  return WorkspaceState::IsValidSpaceTheme(seed.theme_colors, seed.theme_grain,
                                           seed.theme_appearance,
                                           seed.theme_translucency);
}

// A viewport that loses its committed space also loses its displayed
// presentation: displayed tabs are only meaningful against the committed
// space's hosts (space host or the profile's favorites host). The caller must
// supply the checked native receipt; a logical catalog mutation cannot infer
// verification.
void ClearCommittedPresentation(
    ViewportRecord& viewport,
    NativePresentationVerification native_verification) {
  viewport.committed_space_id.reset();
  viewport.SetPresentation(std::nullopt);
  viewport.native_presentation_verification = native_verification;
}

// The shape of a presentation, independent of any state: non-empty ids, a
// valid active pane, two to four distinct panes. Fills `claims` with the tabs it
// would display. The one shape check every presentation reducer uses.
Status ValidatePresentationShape(const DisplayedPresentation& presentation,
                                 std::vector<const DisplayedTab*>* claims) {
  if (const DisplayedTab* single = std::get_if<DisplayedTab>(&presentation)) {
    if (IsEmpty(single->tab_id)) {
      return Status::kInvalidArgument;
    }
    *claims = {single};
    return Status::kOk;
  }
  if (const DisplayedSplit* split =
          std::get_if<DisplayedSplit>(&presentation)) {
    if (IsEmpty(split->split_id) || split->panes.size() < 2 ||
        split->panes.size() > kMaxSplitPanes ||
        static_cast<size_t>(split->active_pane) >= split->panes.size()) {
      return Status::kInvalidArgument;
    }
    claims->clear();
    for (const auto& pane : split->panes) {
      if (IsEmpty(pane.tab_id) ||
          std::ranges::any_of(*claims, [&](const auto* other) {
            return other->tab_id == pane.tab_id;
          })) {
        return Status::kInvalidArgument;
      }
      claims->push_back(&pane);
    }
    return Status::kOk;
  }
  return Status::kInvalidArgument;
}

}  // namespace

void ViewportRecord::SetPresentation(
    std::optional<DisplayedPresentation> next) {
  const auto* single = next ? std::get_if<DisplayedTab>(&*next) : nullptr;
  const auto* prior = displayed ? std::get_if<DisplayedTab>(&*displayed) : nullptr;
  if (!single || !single->is_favorite || !prior) {
    peek_split_partner.reset();
  } else if (!prior->is_favorite) {
    peek_split_partner = prior->tab_id;
  }
  displayed = std::move(next);
}

const DisplayedTab* ViewportRecord::active_displayed_tab() const {
  if (!displayed) {
    return nullptr;
  }
  if (const DisplayedTab* single = std::get_if<DisplayedTab>(&*displayed)) {
    return single;
  }
  const DisplayedSplit* split = std::get_if<DisplayedSplit>(&*displayed);
  if (!split) {
    return nullptr;
  }
  // active_pane is setter/invariant-validated; index defensively anyway.
  return static_cast<size_t>(split->active_pane) < split->panes.size()
             ? &split->panes[split->active_pane] : nullptr;
}

std::vector<const DisplayedTab*> ViewportRecord::all_displayed_tabs() const {
  std::vector<const DisplayedTab*> tabs;
  if (!displayed) {
    return tabs;
  }
  if (const DisplayedTab* single = std::get_if<DisplayedTab>(&*displayed)) {
    tabs.push_back(single);
    return tabs;
  }
  if (const DisplayedSplit* split =
          std::get_if<DisplayedSplit>(&*displayed)) {
    for (const auto& pane : split->panes) {
      tabs.push_back(&pane);
    }
  }
  return tabs;
}

DurableCatalogSnapshot ProjectDurableCatalogSnapshot(
    const WorkspaceSnapshot& snapshot,
    std::optional<SpaceId> previous_startup_active_space_id) {
  DurableCatalogSnapshot durable;
  durable.source_revision = snapshot.revision;
  std::set<SpaceId> durable_space_ids;
  for (const SpaceRecord& space : snapshot.spaces) {
    if (space.lifetime == SpaceLifetime::kDurable) {
      durable.contents.spaces.push_back(
          {space.id, space.profile_key, space.name, space.icon,
           space.theme_colors, space.theme_grain, space.theme_appearance,
           space.theme_translucency});
      durable_space_ids.insert(space.id);
    }
  }

  if (previous_startup_active_space_id &&
      durable_space_ids.contains(*previous_startup_active_space_id)) {
    durable.contents.startup_active_space_id =
        std::move(previous_startup_active_space_id);
  }
  for (const ViewportRecord& viewport : snapshot.viewports) {
    if (!viewport.sealed_ephemeral && viewport.focused &&
        viewport.committed_space_id &&
        durable_space_ids.contains(*viewport.committed_space_id)) {
      durable.contents.startup_active_space_id = viewport.committed_space_id;
      break;
    }
  }
  if (!durable.contents.startup_active_space_id &&
      !durable.contents.spaces.empty()) {
    durable.contents.startup_active_space_id =
        durable.contents.spaces.front().id;
  }
  return durable;
}

WorkspaceState::WorkspaceState() = default;
WorkspaceState::~WorkspaceState() = default;
WorkspaceState::WorkspaceState(const WorkspaceState&) = default;
WorkspaceState& WorkspaceState::operator=(const WorkspaceState&) = default;
WorkspaceState::WorkspaceState(WorkspaceState&&) = default;
WorkspaceState& WorkspaceState::operator=(WorkspaceState&&) = default;

Status WorkspaceState::InitializeCatalog(std::vector<SpaceSeed> seeds) {
  if (catalog_initialized_ || !spaces_.empty()) {
    return Status::kAlreadyExists;
  }
  std::set<SpaceId> ids;
  for (const SpaceSeed& seed : seeds) {
    if (IsEmpty(seed.id) || IsEmpty(seed.profile_key) ||
        !IsValidTheme(seed)) {
      return Status::kInvalidArgument;
    }
    if (!ids.insert(seed.id).second) {
      return Status::kAlreadyExists;
    }
  }

  for (SpaceSeed& seed : seeds) {
    SpaceId id = seed.id;
    spaces_.emplace(id,
                    SpaceRecord{std::move(seed.id), std::move(seed.profile_key),
                                std::move(seed.name), std::move(seed.icon),
                                std::move(seed.theme_colors), seed.theme_grain,
                                seed.theme_appearance, seed.theme_translucency,
                                std::nullopt});
    space_order_.push_back(std::move(id));
  }
  catalog_initialized_ = true;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::AddSpaceForTesting(SpaceSeed seed, bool profile_exists) {
  if (IsEmpty(seed.id) || IsEmpty(seed.profile_key) || !profile_exists ||
      !IsValidTheme(seed)) {
    return Status::kInvalidArgument;
  }
  SpaceId id = seed.id;
  auto [it, inserted] = spaces_.emplace(
      id, SpaceRecord{std::move(seed.id), std::move(seed.profile_key),
                      std::move(seed.name), std::move(seed.icon),
                      std::move(seed.theme_colors), seed.theme_grain,
                      seed.theme_appearance, seed.theme_translucency,
                      std::nullopt});
  if (!inserted) {
    return Status::kAlreadyExists;
  }
  space_order_.push_back(std::move(id));
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::AddSpaceForTesting(SpaceId space_id, ProfileKey profile_key) {
  return AddSpaceForTesting(SpaceSeed{std::move(space_id), std::move(profile_key)},
                  /*profile_exists=*/true);
}

Status WorkspaceState::CreateDetachedSpace(SpaceSeed seed,
                                           bool profile_exists) {
  if (spaces_.contains(seed.id)) {
    return Status::kAlreadyExists;
  }
  if (!IsValidNewSpace(seed) || !profile_exists) {
    return Status::kInvalidArgument;
  }
  SpaceId id = seed.id;
  spaces_.emplace(
      id, SpaceRecord{std::move(seed.id), std::move(seed.profile_key),
                      std::move(seed.name), std::move(seed.icon),
                      std::move(seed.theme_colors), seed.theme_grain,
                      seed.theme_appearance, seed.theme_translucency,
                      std::nullopt});
  space_order_.push_back(std::move(id));
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::InstallSpace(SpaceSeed seed,
                                    std::optional<SpaceId> before) {
  const SpaceId id = seed.id;
  if (IsEmpty(id) || IsEmpty(seed.profile_key) ||
      !IsValidSpaceName(seed.name) || seed.icon.size() > kMaxSpaceIconBytes ||
      !IsCanonicalSpaceIcon(seed.icon) || !IsValidTheme(seed)) {
    return Status::kInvalidArgument;
  }
  if (before && (*before == id || !FindSpace(*before) ||
                 FindSpace(*before)->lifetime != SpaceLifetime::kDurable)) {
    return Status::kInvalidArgument;
  }
  auto it = spaces_.find(id);
  if (it == spaces_.end()) {
    // Stored spaces, including the first-run space, can have default colors
    // and an empty icon. The new-space dialog has stricter requirements.
    spaces_.emplace(
        id, SpaceRecord{id, seed.profile_key, std::move(seed.name),
                        std::move(seed.icon), std::move(seed.theme_colors),
                        seed.theme_grain, seed.theme_appearance,
                        seed.theme_translucency, std::nullopt});
    space_order_.push_back(id);
  } else {
    auto& space = it->second;
    if (space.profile_key != seed.profile_key ||
        space.lifetime != SpaceLifetime::kDurable) {
      return Status::kInvalidArgument;
    }
    space.name = std::move(seed.name);
    space.icon = std::move(seed.icon);
    space.theme_colors = std::move(seed.theme_colors);
    space.theme_grain = seed.theme_grain;
    space.theme_appearance = seed.theme_appearance;
    space.theme_translucency = seed.theme_translucency;
  }
  // Even an identical row can finish a pending request or change only the
  // order text. Both have to reach the persistence gateway.
  BumpRevision();
  return ReorderSpaceBefore(id, before);
}

Status WorkspaceState::CreateSpaceForViewport(
    SpaceSeed seed,
    bool profile_exists,
    const ViewportId& viewport_id,
    std::optional<HostHandle> host) {
  const Status validation = ValidateCreateSpaceForViewport(
      seed, profile_exists, viewport_id, host);
  if (validation != Status::kOk) {
    return validation;
  }
  auto viewport_it = viewports_.find(viewport_id);
  SpaceId id = seed.id;
  spaces_.emplace(
      id, SpaceRecord{std::move(seed.id), std::move(seed.profile_key),
                      std::move(seed.name), std::move(seed.icon),
                      std::move(seed.theme_colors), seed.theme_grain,
                      seed.theme_appearance, seed.theme_translucency,
                      host});
  space_order_.push_back(id);
  if (host) {
    space_by_host_.emplace(*host, id);
  }
  ViewportRecord& viewport = viewport_it->second;
  ClearCommittedPresentation(
      viewport, NativePresentationVerification::kVerified);
  viewport.committed_space_id = id;
  viewport.SetPresentation(std::nullopt);
  viewport.last_displayed_by_space.erase(id);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ValidateCreateSpaceForViewport(
    const SpaceSeed& seed,
    bool profile_exists,
    const ViewportId& viewport_id,
    std::optional<HostHandle> host) const {
  if (!IsValidNewSpace(seed) || !profile_exists || spaces_.contains(seed.id)) {
    return spaces_.contains(seed.id) ? Status::kAlreadyExists
                                    : Status::kInvalidArgument;
  }
  auto viewport_it = viewports_.find(viewport_id);
  if (viewport_it == viewports_.end()) {
    return Status::kNotFound;
  }
  if (viewport_it->second.sealed_ephemeral ||
      viewport_it->second.pending) {
    return Status::kSpaceBusy;
  }
  if (host && space_by_host_.contains(*host)) {
    return Status::kHostConflict;
  }
  return Status::kOk;
}

Status WorkspaceState::CreateEphemeralSpaceForViewport(
    SpaceId space_id,
    ProfileKey profile_key,
    const ViewportId& viewport_id,
    HostHandle host,
    std::optional<DisplayedPresentation> displayed) {
  if (IsEmpty(space_id) || IsEmpty(profile_key) || host.value() == 0 ||
      spaces_.contains(space_id) || space_by_host_.contains(host)) {
    return spaces_.contains(space_id) ? Status::kAlreadyExists
                                     : Status::kInvalidArgument;
  }
  auto viewport_it = viewports_.find(viewport_id);
  if (viewport_it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& viewport = viewport_it->second;
  if (!viewport.sealed_ephemeral) {
    return Status::kProfileMismatch;
  }
  if (viewport.pending || viewport.committed_space_id) {
    return Status::kSpaceBusy;
  }
  if (displayed) {
    std::vector<const DisplayedTab*> claims;
    if (const Status shape = ValidatePresentationShape(*displayed, &claims);
        shape != Status::kOk) {
      return shape;
    }
    for (const DisplayedTab* tab : claims) {
      if (DisplayingViewport(profile_key, tab->tab_id)) {
        return Status::kClaimedByOtherViewport;
      }
    }
  }

  SpaceId committed_id = space_id;
  spaces_.emplace(
      committed_id,
      SpaceRecord{std::move(space_id),
                  std::move(profile_key),
                  "Incognito",
                  "phosphor:detective",
                  {},
                  0.0,
                  1,
                  0.0,
                  host,
                  SpaceLifetime::kEphemeral,
                  viewport_id});
  space_order_.push_back(committed_id);
  space_by_host_.emplace(host, committed_id);
  viewport.committed_space_id = committed_id;
  viewport.SetPresentation(std::move(displayed));
  if (const DisplayedTab* active = viewport.active_displayed_tab()) {
    viewport.last_displayed_by_space[committed_id] = *active;
  }
  viewport.native_presentation_verification =
      NativePresentationVerification::kVerified;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::RemoveSpace(
    const SpaceId& space_id,
    const std::vector<ViewportId>& unverified_viewports) {
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (space_it->second.lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  // The catalog never loses its last durable space. An empty durable catalog
  // loads as "not first run", so every window would start with nothing to
  // select.
  if (std::ranges::count(spaces_ | std::views::values, SpaceLifetime::kDurable,
                         &SpaceRecord::lifetime) <= 1) {
    return Status::kInvalidArgument;
  }
  const std::set<ViewportId> unverified(unverified_viewports.begin(),
                                        unverified_viewports.end());
  if (unverified.size() != unverified_viewports.size() ||
      !std::ranges::all_of(unverified, [&](const ViewportId& viewport_id) {
        const auto viewport = viewports_.find(viewport_id);
        return viewport != viewports_.end() &&
               viewport->second.committed_space_id == space_id;
      })) {
    return Status::kInvalidArgument;
  }

  if (space_it->second.host) {
    space_by_host_.erase(*space_it->second.host);
  }
  for (auto& [viewport_id, viewport] : viewports_) {
    if (viewport.committed_space_id == space_id) {
      ClearCommittedPresentation(
          viewport,
          unverified.contains(viewport_id)
              ? NativePresentationVerification::kUnverified
              : NativePresentationVerification::kVerified);
    }
    if (viewport.pending &&
        viewport.pending->token.target_space_id == space_id) {
      viewport.pending.reset();
    }
    // The space is gone; so is every viewport's remembered presentation of
    // it (memory keys must always reference catalog spaces).
    viewport.last_displayed_by_space.erase(space_id);
  }
  spaces_.erase(space_it);
  std::erase(space_order_, space_id);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ValidateRebindSpaceProfile(
    const SpaceId& space_id,
    const ProfileKey& profile_key) const {
  if (IsEmpty(profile_key)) {
    return Status::kInvalidArgument;
  }
  const auto it = spaces_.find(space_id);
  if (it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (it->second.lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  return Status::kOk;
}

Status WorkspaceState::CommitRebindSpaceProfile(
    const SpaceId& space_id,
    ProfileKey profile_key,
    std::optional<HostHandle> host,
    const std::vector<ViewportId>& affected_viewports,
    const std::vector<ViewportId>& unverified_viewports) {
  const Status validation = ValidateCommitRebindSpaceProfile(
      space_id, profile_key, host, affected_viewports, unverified_viewports);
  if (validation != Status::kOk) {
    return validation;
  }
  auto space_it = spaces_.find(space_id);
  const std::set<ViewportId> received(affected_viewports.begin(),
                                      affected_viewports.end());
  const std::set<ViewportId> unverified(unverified_viewports.begin(),
                                        unverified_viewports.end());

  if (space_it->second.host) {
    space_by_host_.erase(*space_it->second.host);
  }
  space_it->second.profile_key = std::move(profile_key);
  space_it->second.host = host;
  if (host) {
    space_by_host_[*host] = space_id;
  }
  for (auto& [viewport_id, viewport] : viewports_) {
    viewport.last_displayed_by_space.erase(space_id);
    if (!received.contains(viewport_id)) {
      continue;
    }
    viewport.committed_space_id = space_id;
    viewport.SetPresentation(std::nullopt);
    viewport.pending.reset();
    viewport.native_presentation_verification =
        unverified.contains(viewport_id)
            ? NativePresentationVerification::kUnverified
            : NativePresentationVerification::kVerified;
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ValidateCommitRebindSpaceProfile(
    const SpaceId& space_id,
    const ProfileKey& profile_key,
    std::optional<HostHandle> host,
    const std::vector<ViewportId>& affected_viewports,
    const std::vector<ViewportId>& unverified_viewports) const {
  const Status validation =
      ValidateRebindSpaceProfile(space_id, profile_key);
  if (validation != Status::kOk) {
    return validation;
  }
  const auto space_it = spaces_.find(space_id);
  if (space_it->second.profile_key == profile_key) {
    return Status::kInvalidStage;
  }
  if (host) {
    const auto bound = space_by_host_.find(*host);
    if (bound != space_by_host_.end() && bound->second != space_id) {
      return Status::kHostConflict;
    }
  }

  std::set<ViewportId> expected;
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (viewport.committed_space_id == space_id ||
        (viewport.pending &&
         viewport.pending->token.target_space_id == space_id)) {
      expected.insert(viewport_id);
    }
  }
  const std::set<ViewportId> received(affected_viewports.begin(),
                                      affected_viewports.end());
  if (received.size() != affected_viewports.size() || received != expected) {
    return Status::kStaleRequest;
  }
  const std::set<ViewportId> unverified(unverified_viewports.begin(),
                                        unverified_viewports.end());
  if (unverified.size() != unverified_viewports.size() ||
      !std::ranges::all_of(unverified, [&received](const ViewportId& id) {
        return received.contains(id);
      })) {
    return Status::kInvalidArgument;
  }
  return Status::kOk;
}

Status WorkspaceState::RenameSpace(const SpaceId& space_id, std::string name) {
  auto it = spaces_.find(space_id);
  if (it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (it->second.lifetime == SpaceLifetime::kEphemeral ||
      !IsValidSpaceName(name)) {
    return Status::kInvalidArgument;
  }
  if (it->second.name == name) {
    return Status::kOk;
  }
  it->second.name = std::move(name);
  BumpRevision();
  return Status::kOk;
}

// static
bool WorkspaceState::IsCanonicalSpaceIcon(std::string_view icon) {
  if (icon.empty()) {
    return true;
  }
  if (icon.starts_with("phosphor:")) {
    return icon.size() > std::string_view("phosphor:").size();
  }
  // Unnamespaced values are emoji selections. Any other namespace is an
  // unsupported durable shape, including the deleted lucide form.
  return !icon.contains(':');
}

// static
bool WorkspaceState::IsValidSpaceName(std::string_view name) {
  // Empty is a valid durable name and round-trips: refusing it here would also
  // make every catalog holding one unreadable.
  return name.size() <= kMaxSpaceNameBytes;
}

// static
bool WorkspaceState::IsCanonicalThemeColor(std::string_view color) {
  return color.size() == 7 && color.front() == '#' &&
         std::ranges::all_of(color.substr(1), [](char digit) {
           return (digit >= '0' && digit <= '9') ||
                  (digit >= 'a' && digit <= 'f');
         });
}

// static
bool WorkspaceState::IsValidSpaceTheme(const std::vector<std::string>& colors,
                                       double grain,
                                       int appearance,
                                       double translucency) {
  const auto unit = [](double value) {
    return std::isfinite(value) && value >= 0.0 && value <= 1.0;
  };
  return colors.size() <= kMaxThemeColors &&
         std::ranges::all_of(colors, &IsCanonicalThemeColor) && unit(grain) &&
         (appearance == 0 || appearance == 1) && unit(translucency);
}

// static
bool WorkspaceState::IsValidNewSpace(const SpaceSeed& seed) {
  return !IsEmpty(seed.id) && !IsEmpty(seed.profile_key) &&
         IsValidSpaceName(seed.name) && !seed.icon.empty() &&
         seed.icon.size() <= kMaxSpaceIconBytes &&
         IsCanonicalSpaceIcon(seed.icon) && !seed.theme_colors.empty() &&
         IsValidTheme(seed);
}

Status WorkspaceState::SetSpaceIcon(const SpaceId& space_id, std::string icon) {
  auto it = spaces_.find(space_id);
  if (it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (it->second.lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  // Reject at ingress, before any state changes. The durable parser applies
  // the same rule to bytes it reads back.
  if (icon.size() > kMaxSpaceIconBytes || !IsCanonicalSpaceIcon(icon)) {
    return Status::kInvalidArgument;
  }
  if (it->second.icon == icon) {
    return Status::kOk;
  }
  it->second.icon = std::move(icon);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::SetSpaceTheme(const SpaceId& space_id,
                                     std::vector<std::string> colors,
                                     double grain,
                                     int appearance,
                                     double translucency) {
  auto it = spaces_.find(space_id);
  if (it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (it->second.lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  SpaceSeed proposed;
  proposed.theme_colors = colors;
  proposed.theme_grain = grain;
  proposed.theme_appearance = appearance;
  proposed.theme_translucency = translucency;
  if (!IsValidTheme(proposed)) {
    return Status::kInvalidArgument;
  }
  if (it->second.theme_colors == colors && it->second.theme_grain == grain &&
      it->second.theme_appearance == appearance &&
      it->second.theme_translucency == translucency) {
    return Status::kOk;
  }
  it->second.theme_colors = std::move(colors);
  it->second.theme_grain = grain;
  it->second.theme_appearance = appearance;
  it->second.theme_translucency = translucency;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ReorderSpace(const SpaceId& space_id, size_t to_index) {
  const SpaceRecord* space = FindSpace(space_id);
  if (space && space->lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  auto it = std::ranges::find(space_order_, space_id);
  if (it == space_order_.end()) {
    return Status::kNotFound;
  }
  if (to_index >= space_order_.size()) {
    return Status::kInvalidArgument;
  }
  const size_t from_index = static_cast<size_t>(it - space_order_.begin());
  if (from_index == to_index) {
    return Status::kOk;
  }
  SpaceId moved = std::move(*it);
  space_order_.erase(it);
  space_order_.insert(space_order_.begin() + to_index, std::move(moved));
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ReorderSpaceBefore(
    const SpaceId& space_id,
    const std::optional<SpaceId>& before) {
  const SpaceRecord* space = FindSpace(space_id);
  if (!space) {
    return Status::kNotFound;
  }
  if (space->lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  if (before) {
    const SpaceRecord* anchor = FindSpace(*before);
    if (!anchor) {
      return Status::kNotFound;
    }
    if (anchor->lifetime == SpaceLifetime::kEphemeral) {
      return Status::kInvalidArgument;
    }
    if (*before == space_id) {
      return Status::kOk;
    }
  }
  std::vector<SpaceId> reordered = space_order_;
  std::erase(reordered, space_id);
  // An append stays in front of any ephemeral space, which always sorts last.
  const auto at = before ? std::ranges::find(reordered, *before)
                         : std::ranges::find_if(
                               reordered, [this](const SpaceId& id) {
                                 return FindSpace(id)->lifetime ==
                                        SpaceLifetime::kEphemeral;
                               });
  reordered.insert(at, space_id);
  if (reordered == space_order_) {
    return Status::kOk;
  }
  space_order_ = std::move(reordered);
  BumpRevision();
  return Status::kOk;
}

std::optional<WorkspaceState::SpaceMoveAnchor>
WorkspaceState::SpaceMoveLeftAnchor(const SpaceId& space_id) const {
  const SpaceRecord* space = FindSpace(space_id);
  if (!space || space->lifetime == SpaceLifetime::kEphemeral) {
    return std::nullopt;
  }
  const SpaceId* previous = nullptr;
  for (const SpaceId& id : space_order_) {
    if (id == space_id) {
      break;
    }
    if (FindSpace(id)->lifetime != SpaceLifetime::kEphemeral) {
      previous = &id;
    }
  }
  if (!previous) {
    return std::nullopt;
  }
  return SpaceMoveAnchor{*previous};
}

std::optional<WorkspaceState::SpaceMoveAnchor>
WorkspaceState::SpaceMoveRightAnchor(const SpaceId& space_id) const {
  const SpaceRecord* space = FindSpace(space_id);
  if (!space || space->lifetime == SpaceLifetime::kEphemeral) {
    return std::nullopt;
  }
  // Moving right lands in front of the space two places along.
  bool seen = false;
  bool passed_next = false;
  for (const SpaceId& id : space_order_) {
    if (id == space_id) {
      seen = true;
      continue;
    }
    if (!seen || FindSpace(id)->lifetime == SpaceLifetime::kEphemeral) {
      continue;
    }
    if (passed_next) {
      return SpaceMoveAnchor{id};
    }
    passed_next = true;
  }
  if (!passed_next) {
    return std::nullopt;
  }
  return SpaceMoveAnchor{std::nullopt};
}

Status WorkspaceState::BindHost(const SpaceId& space_id,
                                const ProfileKey& profile_key,
                                HostHandle host) {
  if (host.value() == 0) {
    return Status::kInvalidArgument;
  }
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (space_it->second.lifetime == SpaceLifetime::kEphemeral) {
    return Status::kInvalidArgument;
  }
  if (space_it->second.profile_key != profile_key) {
    return Status::kProfileMismatch;
  }
  if (space_it->second.host) {
    return *space_it->second.host == host ? Status::kOk : Status::kHostConflict;
  }
  if (space_by_host_.contains(host)) {
    return Status::kHostConflict;
  }
  space_it->second.host = host;
  space_by_host_.emplace(host, space_id);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::UnbindHost(const SpaceId& space_id,
                                  HostHandle expected_host) {
  auto space_it = spaces_.find(space_id);
  if (space_it == spaces_.end()) {
    return Status::kNotFound;
  }
  if (space_it->second.lifetime == SpaceLifetime::kEphemeral) {
    // An ephemeral space's host is its owner's own window; it is retired
    // only with the owner (UnregisterViewport), never unbound alone.
    return Status::kInvalidArgument;
  }
  if (!space_it->second.host || *space_it->second.host != expected_host) {
    return Status::kStaleRequest;
  }
  space_by_host_.erase(expected_host);
  space_it->second.host.reset();
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::RegisterViewport(ViewportId viewport_id,
                                        bool sealed_ephemeral) {
  if (IsEmpty(viewport_id)) {
    return Status::kInvalidArgument;
  }
  ViewportRecord record;
  record.id = viewport_id;
  record.sealed_ephemeral = sealed_ephemeral;
  auto [it, inserted] =
      viewports_.emplace(viewport_id, std::move(record));
  if (!inserted) {
    return Status::kAlreadyExists;
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::UnregisterViewport(
    const ViewportId& viewport_id,
    std::optional<HostHandle>* retired_ephemeral_host) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  std::optional<SpaceId> ephemeral_space;
  for (const auto& [space_id, space] : spaces_) {
    if (space.lifetime == SpaceLifetime::kEphemeral &&
        space.ephemeral_owner == viewport_id) {
      CHECK(!ephemeral_space);
      ephemeral_space = space_id;
    }
  }
  viewports_.erase(it);
  if (ephemeral_space) {
    auto space_it = spaces_.find(*ephemeral_space);
    CHECK(space_it != spaces_.end());
    if (space_it->second.host) {
      if (retired_ephemeral_host) {
        *retired_ephemeral_host = space_it->second.host;
      }
      space_by_host_.erase(*space_it->second.host);
    }
    spaces_.erase(space_it);
    std::erase(space_order_, *ephemeral_space);
    for (auto& [other_id, other] : viewports_) {
      other.last_displayed_by_space.erase(*ephemeral_space);
    }
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::SetFocusedViewport(const ViewportId& viewport_id) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  const bool newly_focused = !it->second.focused;
  if (newly_focused) {
    // Exhausting a process-local 64-bit activation sequence is a programmer
    // impossibility, not an environmental recovery condition.
    CHECK(next_focus_rank_ < std::numeric_limits<uint64_t>::max());
    it->second.last_focus_rank = ++next_focus_rank_;
  }
  bool changed = false;
  for (auto& [candidate_id, candidate] : viewports_) {
    const bool should_focus = candidate_id == viewport_id;
    changed |= candidate.focused != should_focus;
    candidate.focused = should_focus;
  }
  if (changed || newly_focused) {
    BumpRevision();
  }
  return Status::kOk;
}

Status WorkspaceState::ClearFocusedViewport(
    const ViewportId& expected_viewport_id) {
  auto it = viewports_.find(expected_viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  if (!it->second.focused) {
    return Status::kStaleRequest;
  }
  it->second.focused = false;
  BumpRevision();
  return Status::kOk;
}

BeginSelectionResult WorkspaceState::BeginSelection(
    const ViewportId& viewport_id,
    const SpaceId& target_space_id) {
  auto viewport_it = viewports_.find(viewport_id);
  auto target_it = spaces_.find(target_space_id);
  if (viewport_it == viewports_.end() || target_it == spaces_.end()) {
    return {Status::kNotFound, std::nullopt};
  }
  const SpaceRecord& target = target_it->second;
  if ((target.lifetime == SpaceLifetime::kEphemeral &&
       target.ephemeral_owner != viewport_id) ||
      (viewport_it->second.sealed_ephemeral &&
       (!viewport_it->second.committed_space_id ||
        target.id != *viewport_it->second.committed_space_id))) {
    return {Status::kProfileMismatch, std::nullopt};
  }

  // Deliberately NO space-exclusivity check: any number of viewports may
  // target/commit the same space. Exclusivity moved to the per-tab display
  // claim (SetDisplayedTab).
  ViewportRecord& viewport = viewport_it->second;
  const SelectionToken token{viewport_id, target_space_id, ++next_generation_};
  viewport.pending = PendingSelection{token, SelectionStage::kLoadingProfile};
  BumpRevision();
  return {Status::kOk, token};
}

Status WorkspaceState::AdvanceSelection(const SelectionToken& token,
                                        SelectionStage next_stage) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  const auto current = viewport.pending->stage;
  if (static_cast<int>(next_stage) < static_cast<int>(current) ||
      static_cast<int>(next_stage) > static_cast<int>(current) + 1) {
    return Status::kInvalidStage;
  }
  if (next_stage != current) {
    viewport.pending->stage = next_stage;
    BumpRevision();
  }
  return Status::kOk;
}

Status WorkspaceState::CommitSelectionWithPresentation(
    const SelectionToken& token,
    std::optional<DisplayedPresentation> presentation) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  if (viewport.pending->stage != SelectionStage::kReadyToAttach) {
    return Status::kInvalidStage;
  }
  const Status presentation_status = ValidateDisplayedPresentation(
      token.viewport_id, token.target_space_id, presentation);
  if (presentation_status != Status::kOk) {
    return presentation_status;
  }

  // Validation is complete. The previous space's memory remains untouched;
  // this one mutation lands the new committed space, complete presentation,
  // target-space memory, and pending-token retirement in one revision.
  if (viewport.committed_space_id != token.target_space_id) {
    viewport.SetPresentation(std::nullopt);
  }
  viewport.committed_space_id = token.target_space_id;
  viewport.SetPresentation(std::move(presentation));
  viewport.native_presentation_verification =
      NativePresentationVerification::kVerified;
  if (const DisplayedTab* active = viewport.active_displayed_tab()) {
    viewport.last_displayed_by_space.insert_or_assign(token.target_space_id,
                                                       *active);
  } else {
    viewport.last_displayed_by_space.erase(token.target_space_id);
  }
  viewport.pending.reset();
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::FailSelection(const SelectionToken& token) {
  if (!TokenIsCurrent(token)) {
    return Status::kStaleRequest;
  }
  ViewportRecord& viewport = viewports_.find(token.viewport_id)->second;
  viewport.pending.reset();
  BumpRevision();
  return Status::kOk;
}

const SpaceRecord* WorkspaceState::FindSpace(const SpaceId& space_id) const {
  auto it = spaces_.find(space_id);
  return it == spaces_.end() ? nullptr : &it->second;
}

const ViewportRecord* WorkspaceState::FindViewport(
    const ViewportId& viewport_id) const {
  auto it = viewports_.find(viewport_id);
  return it == viewports_.end() ? nullptr : &it->second;
}

const SpaceRecord* WorkspaceState::CommittedSpace(
    const ViewportId& viewport_id) const {
  const ViewportRecord* viewport = FindViewport(viewport_id);
  return viewport && viewport->committed_space_id
             ? FindSpace(*viewport->committed_space_id)
             : nullptr;
}

const ViewportRecord* WorkspaceState::DisplayingViewport(
    const ProfileKey& profile_key,
    const TabId& tab_id) const {
  if (IsEmpty(profile_key) || IsEmpty(tab_id)) {
    return nullptr;
  }
  for (const auto& [viewport_id, viewport] : viewports_) {
    const SpaceRecord* committed =
        viewport.committed_space_id
            ? FindSpace(*viewport.committed_space_id)
            : nullptr;
    if (!committed || committed->profile_key != profile_key) {
      continue;
    }
    // Every member of the split has an exclusive display claim.
    // The committed space supplies the profile namespace at ingress; an equal
    // UUID displayed by another profile is not this claim.
    for (const DisplayedTab* tab : viewport.all_displayed_tabs()) {
      if (tab->tab_id == tab_id) {
        return &viewport;
      }
    }
  }
  return nullptr;
}

Status WorkspaceState::InstallOpeningPeek(PeekRecord record) {
  if (IsEmpty(record.anchor.profile_key) ||
      IsEmpty(record.anchor.anchor_tab_id) ||
      IsEmpty(record.anchor_saved_id) || IsEmpty(record.peek_tab_id) ||
      record.anchor.anchor_tab_id == record.peek_tab_id ||
      record.generation == 0 || record.peek_host_incarnation.value() == 0 ||
      record.phase != PeekPhase::kOpening) {
    return Status::kInvalidArgument;
  }
  if (peeks_.contains(record.anchor)) {
    return Status::kAlreadyExists;
  }
  const ProfileScopedAnchor key = record.anchor;
  peeks_.emplace(key, std::move(record));
  BumpRevision();
  return Status::kOk;
}

const PeekRecord* WorkspaceState::FindPeek(
    const ProfileScopedAnchor& anchor) const {
  const auto it = peeks_.find(anchor);
  return it == peeks_.end() ? nullptr : &it->second;
}

const PeekRecord* WorkspaceState::FindPeek(const PeekTarget& target) const {
  const PeekRecord* record = FindPeek(
      ProfileScopedAnchor{target.profile_key, target.anchor_tab_id});
  return record && record->generation == target.generation &&
                 record->peek_tab_id == target.peek_tab_id
             ? record
             : nullptr;
}

bool WorkspaceState::IsPeekTab(const ProfileKey& profile_key,
                               const TabId& tab_id) const {
  return std::ranges::any_of(peeks_, [&](const auto& entry) {
    return entry.first.profile_key == profile_key &&
           entry.second.peek_tab_id == tab_id;
  });
}

Status WorkspaceState::CommitPeekLive(const PeekTarget& target) {
  const ProfileScopedAnchor key{target.profile_key, target.anchor_tab_id};
  auto it = peeks_.find(key);
  if (it == peeks_.end()) {
    return Status::kNotFound;
  }
  if (it->second.generation != target.generation ||
      it->second.peek_tab_id != target.peek_tab_id) {
    return Status::kStaleRequest;
  }
  if (it->second.phase != PeekPhase::kOpening) {
    return Status::kInvalidStage;
  }
  it->second.phase = PeekPhase::kLive;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ErasePeek(const PeekTarget& target) {
  const ProfileScopedAnchor key{target.profile_key, target.anchor_tab_id};
  auto it = peeks_.find(key);
  if (it == peeks_.end()) {
    return Status::kNotFound;
  }
  if (it->second.generation != target.generation ||
      it->second.peek_tab_id != target.peek_tab_id) {
    return Status::kStaleRequest;
  }
  peeks_.erase(it);
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ErasePeeksForProfile(
    const ProfileKey& profile_key,
    std::vector<PeekRecord>* erased) {
  if (IsEmpty(profile_key)) {
    return Status::kInvalidArgument;
  }
  bool changed = false;
  for (auto it = peeks_.begin(); it != peeks_.end();) {
    if (it->first.profile_key != profile_key) {
      ++it;
      continue;
    }
    if (erased) {
      erased->push_back(it->second);
    }
    it = peeks_.erase(it);
    changed = true;
  }
  if (changed) {
    BumpRevision();
  }
  return Status::kOk;
}

std::optional<PeekPlacement> WorkspaceState::PlacementForPeek(
    const ProfileScopedAnchor& anchor) const {
  const ViewportRecord* viewport =
      DisplayingViewport(anchor.profile_key, anchor.anchor_tab_id);
  if (!viewport || !viewport->displayed) {
    return std::nullopt;
  }
  if (const DisplayedTab* single =
          std::get_if<DisplayedTab>(&*viewport->displayed)) {
    if (single->tab_id == anchor.anchor_tab_id && single->is_favorite) {
      return PeekPlacement{viewport->id};
    }
  }
  return std::nullopt;
}

const PeekRecord* WorkspaceState::LivePeekPlacedIn(
    const ViewportId& viewport_id) const {
  const auto viewport = viewports_.find(viewport_id);
  if (viewport == viewports_.end() || !viewport->second.displayed ||
      !viewport->second.committed_space_id) {
    return nullptr;
  }
  const DisplayedTab* single =
      std::get_if<DisplayedTab>(&*viewport->second.displayed);
  const auto space = spaces_.find(*viewport->second.committed_space_id);
  if (!single || !single->is_favorite || space == spaces_.end()) {
    return nullptr;
  }
  const PeekRecord* record =
      FindPeek(ProfileScopedAnchor{space->second.profile_key, single->tab_id});
  if (!record || record->phase != PeekPhase::kLive) {
    return nullptr;
  }
  const std::optional<PeekPlacement> placement =
      PlacementForPeek(record->anchor);
  return placement && placement->viewport_id == viewport_id ? record : nullptr;
}

Status WorkspaceState::CommitPromotedPeek(
    const ViewportId& source_viewport_id,
    const PeekTarget& target,
    std::optional<HostHandle> prepared_host) {
  const PeekRecord* record = FindPeek(target);
  if (!record) {
    return FindPeek(ProfileScopedAnchor{target.profile_key,
                                        target.anchor_tab_id})
               ? Status::kStaleRequest
               : Status::kNotFound;
  }
  if (record->phase != PeekPhase::kLive) {
    return Status::kInvalidStage;
  }
  auto viewport_it = viewports_.find(source_viewport_id);
  if (viewport_it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& viewport = viewport_it->second;
  auto committed_it =
      viewport.committed_space_id ? spaces_.find(*viewport.committed_space_id)
                                  : spaces_.end();
  SpaceRecord* committed =
      committed_it == spaces_.end() ? nullptr : &committed_it->second;
  if (!committed || committed->profile_key != target.profile_key) {
    return Status::kProfileMismatch;
  }
  if ((committed->host && prepared_host && committed->host != prepared_host) ||
      (!committed->host && !prepared_host)) {
    return Status::kHostConflict;
  }
  if (!committed->host &&
      (prepared_host->value() == 0 || space_by_host_.contains(*prepared_host))) {
    return prepared_host->value() == 0 ? Status::kInvalidArgument
                                       : Status::kHostConflict;
  }
  const std::optional<PeekPlacement> placement = PlacementForPeek(record->anchor);
  if (!placement || placement->viewport_id != source_viewport_id) {
    return Status::kStaleRequest;
  }
  const DisplayedTab promoted{target.peek_tab_id, /*is_favorite=*/false};
  const Status display_status = ValidateDisplayedPresentation(
      source_viewport_id, viewport.committed_space_id,
      DisplayedPresentation(promoted));
  if (display_status != Status::kOk) {
    return display_status;
  }

  peeks_.erase(record->anchor);
  if (!committed->host) {
    committed->host = prepared_host;
    space_by_host_.emplace(*prepared_host, committed->id);
  }
  viewport.SetPresentation(DisplayedPresentation(promoted));
  viewport.last_displayed_by_space.insert_or_assign(
      *viewport.committed_space_id, promoted);
  viewport.native_presentation_verification =
      NativePresentationVerification::kVerified;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::SetDisplayedTab(const ViewportId& viewport_id,
                                       std::optional<DisplayedTab> displayed) {
  std::optional<DisplayedPresentation> presentation;
  if (displayed) {
    presentation = DisplayedPresentation(std::move(*displayed));
  }
  return SetDisplayedPresentation(viewport_id, std::move(presentation));
}

Status WorkspaceState::SetDisplayedPresentation(
    const ViewportId& viewport_id,
    std::optional<DisplayedPresentation> presentation) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& viewport = it->second;
  const Status status = ValidateDisplayedPresentation(
      viewport_id, viewport.committed_space_id, presentation);
  if (status != Status::kOk) {
    return status;
  }
  if (viewport.displayed == presentation &&
      viewport.native_presentation_verification ==
          NativePresentationVerification::kVerified) {
    return Status::kOk;
  }
  viewport.SetPresentation(std::move(presentation));
  viewport.native_presentation_verification =
      NativePresentationVerification::kVerified;
  if (const DisplayedTab* active = viewport.active_displayed_tab()) {
    viewport.last_displayed_by_space.insert_or_assign(
        *viewport.committed_space_id, *active);
  } else if (viewport.committed_space_id) {
    // Landing has no remembered target for this space.
    viewport.last_displayed_by_space.erase(*viewport.committed_space_id);
  }
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::DegradePresentationToLanding(
    const ViewportId& viewport_id,
    bool native_verified) {
  auto it = viewports_.find(viewport_id);
  if (it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& viewport = it->second;
  if (!viewport.committed_space_id) {
    return Status::kInvalidArgument;
  }
  if (!viewport.displayed &&
      viewport.native_presentation_verification ==
          (native_verified ? NativePresentationVerification::kVerified
                           : NativePresentationVerification::kUnverified)) {
    return Status::kOk;
  }
  // Deliberately do not touch last_displayed_by_space: degradation is a
  // runtime attachment loss, not new remembered user intent.
  viewport.SetPresentation(std::nullopt);
  viewport.native_presentation_verification =
      native_verified ? NativePresentationVerification::kVerified
                      : NativePresentationVerification::kUnverified;
  BumpRevision();
  return Status::kOk;
}

Status WorkspaceState::ValidateDisplayedPresentation(
    const ViewportId& viewport_id,
    const std::optional<SpaceId>& committed_space_id,
    const std::optional<DisplayedPresentation>& presentation) const {
  if (!viewports_.contains(viewport_id)) {
    return Status::kNotFound;
  }
  if (!presentation) {
    return Status::kOk;
  }
  // Shape before stage: a malformed request is kInvalidArgument regardless
  // of the viewport's commitment state (argument validity is
  // state-independent, and callers/tests rely on that precedence).
  std::vector<const DisplayedTab*> claims;
  if (const Status shape = ValidatePresentationShape(*presentation, &claims);
      shape != Status::kOk) {
    return shape;
  }

  if (!committed_space_id) {
    return Status::kInvalidStage;
  }
  const SpaceRecord* committed = FindSpace(*committed_space_id);
  if (!committed) {
    return Status::kInvalidStage;
  }
  for (const DisplayedTab* tab : claims) {
    const ViewportRecord* claimant =
        DisplayingViewport(committed->profile_key, tab->tab_id);
    if (claimant && claimant->id != viewport_id) {
      return Status::kClaimedByOtherViewport;
    }
  }
  return Status::kOk;
}

Status WorkspaceState::TransferDisplayedPresentation(
    const ViewportId& winner_viewport_id,
    const ViewportId& loser_viewport_id,
    const DisplayedTab& selected_tab,
    DisplayedPresentation winner_presentation) {
  if (winner_viewport_id == loser_viewport_id ||
      IsEmpty(selected_tab.tab_id)) {
    return Status::kInvalidArgument;
  }
  auto winner_it = viewports_.find(winner_viewport_id);
  auto loser_it = viewports_.find(loser_viewport_id);
  if (winner_it == viewports_.end() || loser_it == viewports_.end()) {
    return Status::kNotFound;
  }
  ViewportRecord& winner = winner_it->second;
  ViewportRecord& loser = loser_it->second;
  if (!winner.committed_space_id || !loser.committed_space_id) {
    return Status::kInvalidStage;
  }
  const SpaceRecord* winner_space = FindSpace(*winner.committed_space_id);
  const SpaceRecord* loser_space = FindSpace(*loser.committed_space_id);
  if (!winner_space || !loser_space) {
    return Status::kInvalidStage;
  }
  if (winner_space->profile_key != loser_space->profile_key) {
    return Status::kProfileMismatch;
  }
  const ViewportRecord* claimant =
      DisplayingViewport(winner_space->profile_key, selected_tab.tab_id);
  if (!claimant || claimant->id != loser_viewport_id) {
    return Status::kStaleRequest;
  }
  // The loser must be a viewport the winner can take the tab from: one that
  // displays it from a host the winner also presents from. A space tab
  // displayed in another space's viewport lives in a host the winner's space
  // cannot present, so the transfer is refused here, by the reducer, and not
  // only by its caller.
  if (ClaimTransferSource(winner_viewport_id, winner_space->profile_key,
                          selected_tab.tab_id) != claimant) {
    return Status::kInvalidArgument;
  }

  const DisplayedTab* resolved_active = nullptr;
  std::vector<const DisplayedTab*> resolved_claims;
  if (ValidatePresentationShape(winner_presentation, &resolved_claims) != Status::kOk) {
    return Status::kInvalidArgument;
  }
  const auto* split = std::get_if<DisplayedSplit>(&winner_presentation);
  resolved_active = resolved_claims[split ? split->active_pane : 0];
  if (!resolved_active || *resolved_active != selected_tab) {
    return Status::kInvalidArgument;
  }
  for (const DisplayedTab* tab : resolved_claims) {
    const ViewportRecord* existing =
        DisplayingViewport(winner_space->profile_key, tab->tab_id);
    if (existing && existing->id != winner_viewport_id &&
        existing->id != loser_viewport_id) {
      return Status::kClaimedByOtherViewport;
    }
  }

  // Selecting any pane transfers the entire ordered split.
  if (const DisplayedSplit* losing_split =
          loser.displayed
              ? std::get_if<DisplayedSplit>(&*loser.displayed)
              : nullptr) {
    const DisplayedSplit* winning_split =
        std::get_if<DisplayedSplit>(&winner_presentation);
    if (!winning_split || winning_split->split_id != losing_split->split_id ||
        winning_split->panes != losing_split->panes) {
      return Status::kInvalidArgument;
    }
  }

  const DisplayedTab winner_active = *resolved_active;
  winner.SetPresentation(std::move(winner_presentation));
  winner.native_presentation_verification =
      NativePresentationVerification::kVerified;
  winner.last_displayed_by_space.insert_or_assign(
      *winner.committed_space_id, winner_active);
  // Transfer does not rewrite the losing viewport's per-space memory. Its
  // last real display remains remembered exactly as before the transfer,
  // and RemoteActiveTab derives the bring-it-here overlay from it.
  loser.SetPresentation(std::nullopt);
  loser.native_presentation_verification =
      NativePresentationVerification::kVerified;
  BumpRevision();
  return Status::kOk;
}

const DisplayedTab* WorkspaceState::LastDisplayedForSpace(
    const ViewportId& viewport_id,
    const SpaceId& space_id) const {
  const ViewportRecord* viewport = FindViewport(viewport_id);
  if (!viewport) {
    return nullptr;
  }
  auto it = viewport->last_displayed_by_space.find(space_id);
  return it == viewport->last_displayed_by_space.end() ? nullptr : &it->second;
}

WorkspaceSnapshot WorkspaceState::Snapshot() const {
  WorkspaceSnapshot snapshot;
  snapshot.revision = revision_;
  snapshot.spaces.reserve(spaces_.size());
  snapshot.viewports.reserve(viewports_.size());
  for (const SpaceId& space_id : space_order_) {
    snapshot.spaces.push_back(spaces_.find(space_id)->second);
  }
  for (const auto& [viewport_id, viewport] : viewports_) {
    snapshot.viewports.push_back(viewport);
  }
  for (const auto& [anchor, peek] : peeks_) {
    snapshot.peeks.push_back(peek);
  }
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (const DisplayedTab* remote = RemoteActiveTab(viewport_id)) {
      snapshot.remote_active.emplace(viewport_id, *remote);
    }
  }
  return snapshot;
}

const DisplayedTab* WorkspaceState::RemoteActiveTab(
    const ViewportId& viewport_id) const {
  const ViewportRecord* viewport = FindViewport(viewport_id);
  if (!viewport || viewport->displayed || !viewport->committed_space_id) {
    return nullptr;
  }
  const SpaceRecord* committed = FindSpace(*viewport->committed_space_id);
  const auto remembered =
      viewport->last_displayed_by_space.find(*viewport->committed_space_id);
  if (!committed || remembered == viewport->last_displayed_by_space.end()) {
    return nullptr;
  }
  return ClaimTransferSource(viewport_id, committed->profile_key,
                             remembered->second.tab_id)
             ? &remembered->second
             : nullptr;
}

const ViewportRecord* WorkspaceState::ClaimTransferSource(
    const ViewportId& viewport_id,
    const ProfileKey& profile_key,
    const TabId& tab_id) const {
  const ViewportRecord* viewport = FindViewport(viewport_id);
  const ViewportRecord* claimant = DisplayingViewport(profile_key, tab_id);
  if (!viewport || !viewport->committed_space_id || !claimant ||
      claimant->id == viewport_id) {
    return nullptr;
  }
  if (claimant->committed_space_id == viewport->committed_space_id) {
    return claimant;
  }
  // The entire presentation moves. A favorite cannot carry a sibling
  // owned by another space into this one.
  const bool all_favorites = std::ranges::all_of(
      claimant->all_displayed_tabs(),
      [](const DisplayedTab* member) { return member->is_favorite; });
  return all_favorites ? claimant : nullptr;
}

bool WorkspaceState::CheckInvariants(std::string* error) const {
  auto fail = [error](std::string message) {
    if (error) {
      *error = std::move(message);
    }
    return false;
  };

  std::set<HostHandle> hosts;
  if (space_order_.size() != spaces_.size()) {
    return fail("catalog order size mismatch");
  }
  std::set<SpaceId> ordered_spaces;
  for (const SpaceId& space_id : space_order_) {
    if (!spaces_.contains(space_id) ||
        !ordered_spaces.insert(space_id).second) {
      return fail("catalog order identity mismatch");
    }
  }
  for (const auto& [space_id, space] : spaces_) {
    if (IsEmpty(space.id) || IsEmpty(space.profile_key) ||
        space.id != space_id) {
      return fail("invalid space identity");
    }
    if (space.host) {
      if (space.host->value() == 0 || !hosts.insert(*space.host).second) {
        return fail("invalid or duplicate host binding");
      }
      auto reverse = space_by_host_.find(*space.host);
      if (reverse == space_by_host_.end() || reverse->second != space_id) {
        return fail("host reverse binding mismatch");
      }
    }
    if (space.lifetime == SpaceLifetime::kDurable) {
      if (space.ephemeral_owner) {
        return fail("durable space has ephemeral owner");
      }
    } else {
      if (!space.ephemeral_owner || !space.host) {
        return fail("ephemeral space lacks owner or host");
      }
      const auto owner = viewports_.find(*space.ephemeral_owner);
      if (owner == viewports_.end() ||
          owner->second.committed_space_id != space.id) {
        return fail("ephemeral space is not sealed to its owner");
      }
    }
  }
  if (hosts.size() != space_by_host_.size()) {
    return fail("orphan host reverse binding");
  }

  // Spaces are deliberately NOT exclusively claimed: several viewports may
  // commit or target the same space. Exclusivity holds per displayed TAB
  // instead.
  std::map<TabTarget, ViewportId> displayed_claims;
  size_t focused = 0;
  for (const auto& [viewport_id, viewport] : viewports_) {
    if (IsEmpty(viewport.id) || viewport.id != viewport_id) {
      return fail("invalid viewport identity");
    }
    focused += viewport.focused ? 1u : 0u;
    if (viewport.committed_space_id &&
        !spaces_.contains(*viewport.committed_space_id)) {
      return fail("committed space missing from catalog");
    }
    if (viewport.committed_space_id) {
      const SpaceRecord& committed =
          spaces_.find(*viewport.committed_space_id)->second;
      if (viewport.sealed_ephemeral !=
          (committed.lifetime == SpaceLifetime::kEphemeral)) {
        return fail("viewport and committed space lifetimes disagree");
      }
      if (committed.lifetime == SpaceLifetime::kEphemeral &&
          committed.ephemeral_owner != viewport_id) {
        return fail("viewport crossed ephemeral boundary");
      }
    }
    if (viewport.native_presentation_verification ==
            NativePresentationVerification::kUnverified &&
        viewport.displayed) {
      return fail("unverified native presentation is not fail-closed Landing");
    }
    if (viewport.displayed) {
      if (!viewport.committed_space_id) {
        return fail("displayed presentation without committed space");
      }
      std::vector<const DisplayedTab*> claims;
      if (ValidatePresentationShape(*viewport.displayed, &claims) != Status::kOk) {
        return fail("invalid displayed presentation");
      }
      for (const DisplayedTab* tab : claims) {
        if (IsEmpty(tab->tab_id)) {
          return fail("empty displayed tab id");
        }
        const SpaceRecord* committed =
            FindSpace(*viewport.committed_space_id);
        if (!committed) {
          return fail("displayed committed space missing");
        }
        auto [it, inserted] =
            displayed_claims.emplace(
                TabTarget{committed->profile_key, tab->tab_id},
                viewport_id);
        if (!inserted) {
          return fail("profile-scoped tab displayed by multiple viewports");
        }
      }
    }
    for (const auto& [space_id, remembered] :
         viewport.last_displayed_by_space) {
      if (!spaces_.contains(space_id)) {
        return fail("last-displayed memory for unknown space");
      }
      if (IsEmpty(remembered.tab_id)) {
        return fail("empty last-displayed memory entry");
      }
    }
    // A set presentation must agree with the committed space's memory entry
    // (every non-null set writes the ACTIVE displayed tab; a clear erases
    // it).
    if (const DisplayedTab* active = viewport.active_displayed_tab();
        active && viewport.committed_space_id) {
      auto memory =
          viewport.last_displayed_by_space.find(*viewport.committed_space_id);
      if (memory == viewport.last_displayed_by_space.end() ||
          memory->second != *active) {
        return fail("displayed tab disagrees with per-space memory");
      }
    }
    if (viewport.pending) {
      const SelectionToken& token = viewport.pending->token;
      if (token.viewport_id != viewport_id || token.generation == 0 ||
          !spaces_.contains(token.target_space_id)) {
        return fail("invalid pending selection");
      }
      const SpaceRecord& target = spaces_.find(token.target_space_id)->second;
      if (target.lifetime == SpaceLifetime::kEphemeral &&
          target.ephemeral_owner != viewport_id) {
        return fail("pending selection crossed ephemeral boundary");
      }
    }
  }
  if (focused > 1) {
    return fail("multiple focused viewports");
  }

  std::set<PeekHostHandle> peek_hosts;
  std::set<TabTarget> peek_tabs;
  for (const auto& [anchor, peek] : peeks_) {
    if (anchor != peek.anchor || IsEmpty(anchor.profile_key) ||
        IsEmpty(anchor.anchor_tab_id) || IsEmpty(peek.anchor_saved_id) ||
        IsEmpty(peek.peek_tab_id) || peek.generation == 0 ||
        peek.peek_host_incarnation.value() == 0 ||
        peek.peek_tab_id == anchor.anchor_tab_id) {
      return fail("invalid Peek identity");
    }
    if (!peek_hosts.insert(peek.peek_host_incarnation).second) {
      return fail("duplicate Peek host incarnation");
    }
    const TabTarget peek_target{anchor.profile_key, peek.peek_tab_id};
    if (!peek_tabs.insert(peek_target).second) {
      return fail("duplicate profile-scoped Peek tab identity");
    }
    const ViewportRecord* anchor_viewport =
        DisplayingViewport(anchor.profile_key, anchor.anchor_tab_id);
    if (anchor_viewport) {
      const bool exact_favorite_claim = std::ranges::any_of(
          anchor_viewport->all_displayed_tabs(), [&](const DisplayedTab* tab) {
            return tab->tab_id == anchor.anchor_tab_id && tab->is_favorite;
          });
      if (!exact_favorite_claim || !PlacementForPeek(anchor)) {
        return fail("Peek anchor claim is not an exact favourite placement");
      }
    }
    for (const auto& [viewport_id, viewport] : viewports_) {
      const SpaceRecord* committed =
          viewport.committed_space_id ? FindSpace(*viewport.committed_space_id)
                                      : nullptr;
      if (!committed || committed->profile_key != anchor.profile_key) {
        continue;
      }
      for (const DisplayedTab* tab : viewport.all_displayed_tabs()) {
        if (tab->tab_id == peek.peek_tab_id) {
          return fail("Peek tab appears in ordinary display claim");
        }
      }
      for (const auto& [space_id, remembered] :
           viewport.last_displayed_by_space) {
        if (remembered.tab_id == peek.peek_tab_id) {
          return fail("Peek tab appears in last-displayed memory");
        }
      }
    }
  }
  return true;
}

bool WorkspaceState::TokenIsCurrent(const SelectionToken& token) const {
  auto it = viewports_.find(token.viewport_id);
  return it != viewports_.end() && it->second.pending &&
         it->second.pending->token == token;
}

void WorkspaceState::BumpRevision() {
  ++revision_;
}

}  // namespace tangent::workspace
