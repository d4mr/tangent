// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"

#include <algorithm>
#include <cmath>
#include <set>
#include <utility>

#include "base/auto_reset.h"
#include "base/check.h"
#include "base/check_is_test.h"
#include "base/containers/adapters.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "components/bookmarks/browser/bookmark_client.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/bookmarks/browser/bookmark_storage.h"
#include "components/bookmarks/browser/scoped_group_bookmark_actions.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/sync/protocol/bookmark_model_metadata.pb.h"
#include "tangent/browser/saved_tabs/space_folder_retirement.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/sync/sync_connection.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent {
namespace {

const char kBridgeUserDataKey[] = "tangent-saved-tab-bridge";

// Node meta_info keys (stock, synced API — no fork patch).
const char kRootKey[] = "tangent.root";
const char kFavoritesKey[] = "tangent.favorites";
const char kSpaceUuidKey[] = "tangent.space_uuid";
const char kTabUuidKey[] = "tangent.tab_uuid";
const char kIconKey[] = "tangent.icon";
const char kImportOverflowKey[] = "tangent.import_overflow";
const char kFlagValue[] = "1";

// UI-sequence-only count used by view-layer projection/reconcile gates. The
// workspace coordinator FIFO permits only one production favorite transaction
// at a time; a count keeps the seam fail-safe if bridge teardown overlaps.
int g_favorite_projection_suppression_count = 0;
// User folders have no product depth limit. Every traversal is iterative and
// shares this single hostile-input work ceiling, chosen far above Chromium
// sync's supported depth (200) and ordinary bookmark-profile sizes. Reads are
// all-or-nothing at the ceiling and transactions reject with their prior
// authority intact; no traversal returns a partial successful result.
constexpr size_t kMaxBookmarkTraversalNodes = 1024 * 1024;

struct TraversedBookmarkNode {
  raw_ptr<const bookmarks::BookmarkNode> node;
  int depth = 0;
};

// Depth-first with no skipped level, so every item has a parent to land in.
bool IsImportTree(
    const std::vector<TangentSavedTabBridge::ImportedItem>& items) {
  int max_depth = 0;
  for (const TangentSavedTabBridge::ImportedItem& item : items) {
    if (item.depth < 0 || item.depth > max_depth ||
        (item.is_folder() ? item.title.empty() : !item.url.is_valid())) {
      return false;
    }
    max_depth = item.is_folder() ? item.depth + 1 : item.depth;
  }
  return true;
}

bool IsFlatImport(
    const std::vector<TangentSavedTabBridge::ImportedItem>& items) {
  return std::ranges::all_of(
      items, [](const TangentSavedTabBridge::ImportedItem& item) {
        return !item.is_folder() && item.url.is_valid() && item.depth == 0;
      });
}

bool CollectSubtreeDepthFirst(const bookmarks::BookmarkNode* root,
                              bool include_root,
                              int first_depth,
                              std::vector<TraversedBookmarkNode>* nodes,
                              size_t node_limit = kMaxBookmarkTraversalNodes) {
  if (!root || !nodes) {
    return false;
  }
  nodes->clear();
  std::vector<TraversedBookmarkNode> stack;
  if (include_root) {
    stack.push_back({root, first_depth});
  } else {
    if (root->children().size() > node_limit) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      return false;
    }
    for (auto it = root->children().rbegin(); it != root->children().rend();
         ++it) {
      stack.push_back({it->get(), first_depth});
    }
  }
  while (!stack.empty()) {
    if (nodes->size() >= node_limit) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      nodes->clear();
      return false;
    }
    TraversedBookmarkNode pending = stack.back();
    stack.pop_back();
    nodes->push_back(pending);
    if (!pending.node->is_folder()) {
      continue;
    }
    if (pending.node->children().size() >
        node_limit - nodes->size() - stack.size()) {
      LOG(ERROR) << "tangent-diag: saved bookmark traversal exceeds the "
                    "1,048,576-node hostile-input ceiling";
      nodes->clear();
      return false;
    }
    for (auto it = pending.node->children().rbegin();
         it != pending.node->children().rend(); ++it) {
      stack.push_back({it->get(), pending.depth + 1});
    }
  }
  return true;
}

std::optional<base::Uuid> TabUuidOf(const bookmarks::BookmarkNode* node) {
  std::string value;
  if (!node->GetMetaInfo(kTabUuidKey, &value)) {
    return std::nullopt;
  }
  base::Uuid uuid = base::Uuid::ParseLowercase(value);
  return uuid.is_valid() ? std::optional<base::Uuid>(uuid) : std::nullopt;
}

struct BoundaryLocation {
  enum class Kind { kOutside, kSpace, kFavorites };
  Kind kind = Kind::kOutside;
  base::Uuid space_id;
};

BoundaryLocation LocationOf(const bookmarks::BookmarkNode* node) {
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    std::string value;
    if (current->is_folder() && current->GetMetaInfo(kFavoritesKey, &value) &&
        value == kFlagValue) {
      return {BoundaryLocation::Kind::kFavorites, base::Uuid()};
    }
    if (current->is_folder() && current->GetMetaInfo(kSpaceUuidKey, &value)) {
      base::Uuid space_id = base::Uuid::ParseLowercase(value);
      return space_id.is_valid()
                 ? BoundaryLocation{BoundaryLocation::Kind::kSpace, space_id}
                 : BoundaryLocation{};
    }
  }
  return {};
}

// A space folder or the Favorites folder: Tangent structure, valid only as a
// direct child of the Tangent root.
bool IsTaggedStructureFolder(const bookmarks::BookmarkNode* node) {
  std::string value;
  return node && node->is_folder() &&
         ((node->GetMetaInfo(kFavoritesKey, &value) && value == kFlagValue) ||
          node->GetMetaInfo(kSpaceUuidKey, &value));
}

std::optional<size_t> DescendantCount(const bookmarks::BookmarkNode* folder) {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return std::nullopt;
  }
  return nodes.size();
}

// The shape a folder stores, when it is a well-formed saved split: a known
// `tangent.split.layout`, and two to four distinct URL rows. Anything else is
// an ordinary folder.
std::optional<std::pair<SavedSplitLayout, double>> SavedSplitShapeOf(
    const bookmarks::BookmarkNode* folder) {
  std::string layout_name;
  if (!folder || !folder->is_folder() ||
      !folder->GetMetaInfo(kSavedSplitLayoutKey, &layout_name)) {
    return std::nullopt;
  }
  const std::optional<SavedSplitLayout> layout =
      ParseSavedSplitLayout(layout_name);
  if (!layout || !workspace::IsValidSplitPaneCount(folder->children().size())) {
    return std::nullopt;
  }
  std::set<base::Uuid> seen;
  for (const auto& child : folder->children()) {
    const auto id = TabUuidOf(child.get());
    if (!child->is_url() || !id || !seen.insert(*id).second) {
      return std::nullopt;
    }
  }
  double ratio = 0.5;
  std::string ratio_text;
  if (folder->GetMetaInfo(kSavedSplitRatioKey, &ratio_text)) {
    double parsed = 0.0;
    if (base::StringToDouble(ratio_text, &parsed) && parsed > 0.0 &&
        parsed < 1.0) {
      ratio = parsed;
    }
  }
  return std::make_pair(*layout, ratio);
}

bool IsSavedSplitRatio(double ratio) {
  return std::isfinite(ratio) && ratio > 0.0 && ratio < 1.0;
}

}  // namespace

std::string_view SavedSplitLayoutName(SavedSplitLayout layout) {
  switch (layout) {
    case SavedSplitLayout::kSideBySide:
      return "side_by_side";
    case SavedSplitLayout::kStacked:
      return "stacked";
  }
  return "side_by_side";
}

std::optional<SavedSplitLayout> ParseSavedSplitLayout(std::string_view name) {
  if (name == "side_by_side") {
    return SavedSplitLayout::kSideBySide;
  }
  if (name == "stacked") {
    return SavedSplitLayout::kStacked;
  }
  return std::nullopt;
}

// static
TangentSavedTabBridge* TangentSavedTabBridge::GetForProfile(Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    return nullptr;
  }
  auto* existing = IfLoaded(profile);
  if (existing) {
    return existing;
  }
  auto bridge = std::unique_ptr<TangentSavedTabBridge>(
      new TangentSavedTabBridge(BookmarkModelFactory::GetForBrowserContext(profile),
                                profile->GetBaseName().AsUTF8Unsafe(),
                                profile->GetPrefs()));
  auto* result = bridge.get();
  profile->SetUserData(kBridgeUserDataKey, std::move(bridge));
  result->opened_ = base::BindOnce([](std::string key) {
    SpaceRegistry::GetInstance()->BookmarksOpened(key);
  });
  if (result->ready())
    result->PostRecovery();
  return result;
}

// static
TangentSavedTabBridge* TangentSavedTabBridge::IfLoaded(Profile* profile) {
  return profile ? static_cast<TangentSavedTabBridge*>(
                       profile->GetUserData(kBridgeUserDataKey))
                 : nullptr;
}

TangentSavedTabBridge::TangentSavedTabBridge(bookmarks::BookmarkModel* model,
                                             std::string profile_key,
                                             PrefService* prefs)
    : model_(model), profile_key_(std::move(profile_key)), prefs_(prefs) {
  if (!model_) {
    state_ = State::kDestroyed;
    return;
  }
  model_observation_.Observe(model_.get());
  if (model_->loaded()) {
    // The model finished loading before the bridge existed; the loaded
    // callback will not refire.
    state_ = State::kReady;
    NormalizeSubtree();
    PruneOpenFolders();
    root_was_valid_ = LookupRoot().state == LookupState::kFound;
  }
}

TangentSavedTabBridge::~TangentSavedTabBridge() = default;

bool TangentSavedTabBridge::IsFolderOpen(const base::Uuid& folder) const {
  return prefs_ && prefs_->GetDict(kOpenSavedFolders)
                       .FindBool(folder.AsLowercaseString()).value_or(false);
}

// The only writer, including removal and startup cleanup. Closed is absence.
bool TangentSavedTabBridge::WriteOpenFolders(
    const std::vector<std::string>& ids, bool open) {
  if (!prefs_ || ids.empty() ||
      !prefs_->IsUserModifiablePreference(kOpenSavedFolders)) {
    return false;
  }
  {
    ScopedDictPrefUpdate update(prefs_, kOpenSavedFolders);
    for (const auto& id : ids) {
      if (open)
        update->Set(id, true);
      else
        update->Remove(id);
    }
  }
  const auto& stored = prefs_->GetDict(kOpenSavedFolders);
  return std::ranges::all_of(ids, [&](const auto& id) {
    return open ? stored.FindBool(id).value_or(false) : !stored.contains(id);
  });
}

// Only after BookmarkModel is loaded. A crash can put the bookmark and
// preference files on different revisions.
void TangentSavedTabBridge::PruneOpenFolders() {
  if (!prefs_)
    return;
  std::vector<std::string> stale;
  for (const auto [id, value] : prefs_->GetDict(kOpenSavedFolders)) {
    const auto* node = NodeByUuid(base::Uuid::ParseLowercase(id));
    if (!node || !node->is_folder() || !value.is_bool() || !value.GetBool())
      stale.emplace_back(id);
  }
  WriteOpenFolders(stale, false);
}

bool TangentSavedTabBridge::ChangeFolderDisclosure(
    const base::Uuid& space_id,
    const base::Uuid& folder,
    Disclosure action) {
  const auto* node = NodeInSpaceTree(space_id, folder);
  if (!node || !node->is_folder() || projection_invalid_)
    return false;
  const auto* root = LookupSpaceFolder(space_id).node.get();
  const bool open = action == Disclosure::kReveal || !IsFolderOpen(folder);
  const bool split = GetSavedSplit(space_id, folder).has_value();
  std::vector<std::string> changes;
  if (IsFolderOpen(folder) != open)
    changes.push_back(folder.AsLowercaseString());
  for (node = node->parent(); node && node != root; node = node->parent()) {
    if (IsFolderOpen(node->uuid()))
      continue;
    if (action == Disclosure::kToggle) {
      if (split)
        continue;
      return false;
    }
    changes.push_back(node->uuid().AsLowercaseString());
  }
  if (!root || node != root)
    return false;
  if (changes.empty())
    return true;
  const bool committed = WriteOpenFolders(changes, open);
  NotifyChanged();
  return committed;
}

void TangentSavedTabBridge::AddObserver(Observer* observer) {
  observers_.AddObserver(observer);
  if (ready()) {
    observer->OnTangentSavedTabsChanged(this);
  } else if (state_ == State::kDestroyed) {
    observer->OnTangentSavedTabsDestroyed(this);
  }
}

void TangentSavedTabBridge::RemoveObserver(Observer* observer) {
  observers_.RemoveObserver(observer);
}

std::optional<base::Uuid> TangentSavedTabBridge::SpaceFolderUuid(
    const base::Uuid& space_id) const {
  if (projection_invalid_) {
    return std::nullopt;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  return lookup.state == LookupState::kFound
             ? std::optional<base::Uuid>(lookup.node->uuid())
             : std::nullopt;
}

std::vector<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowsForSpace(
    const base::Uuid& space_id) const {
  std::vector<Row> rows;
  if (projection_invalid_) {
    return rows;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kFound) {
    if (!AppendRowsDepthFirst(lookup.node, /*is_favorite=*/false,
                              /*emit_folders=*/true, /*depth=*/0, &rows)) {
      rows.clear();
    }
  }
  return rows;
}

std::vector<TangentSavedTabBridge::Row> TangentSavedTabBridge::FavoriteRows()
    const {
  std::vector<Row> rows;
  if (projection_invalid_) {
    return rows;
  }
  FolderLookup lookup = LookupFavoritesFolder();
  if (lookup.state == LookupState::kFound) {
    // Favorites are tiles: no folder rows, degenerate (sync-created)
    // subfolders flatten as before.
    if (!AppendRowsDepthFirst(lookup.node, /*is_favorite=*/true,
                              /*emit_folders=*/false, /*depth=*/0, &rows)) {
      rows.clear();
    }
  }
  return rows;
}

std::optional<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowForSavedId(
    const base::Uuid& space_id,
    const base::Uuid& saved_id) const {
  if (projection_invalid_) {
    return std::nullopt;
  }
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  return node ? std::optional<Row>(MakeRow(node, is_favorite)) : std::nullopt;
}

std::optional<TangentSavedTabBridge::Row>
TangentSavedTabBridge::RowForSavedIdForMutation(
    const base::Uuid& space_id,
    const base::Uuid& saved_id) const {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  return node ? std::optional<Row>(MakeRow(node, is_favorite)) : std::nullopt;
}

const bookmarks::BookmarkNode*
TangentSavedTabBridge::ResolveNodeForCommand(const base::Uuid& space_id,
                                             const base::Uuid& saved_id) const {
  if (!ready() || !model_ || !space_id.is_valid() || !saved_id.is_valid()) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      saved_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        saved_id,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node) {
    return nullptr;
  }
  if (node->is_folder()) {
    return NodeInSpaceTree(space_id, saved_id) == node ? node : nullptr;
  }
  bool is_favorite = false;
  return node->is_url() &&
                 NodeForSavedId(space_id, saved_id, &is_favorite) == node
             ? node
             : nullptr;
}

std::optional<TangentSavedTabBridge::Row> TangentSavedTabBridge::RowForTabId(
    const base::Uuid& space_id,
    const base::Uuid& tab_id) const {
  if (projection_invalid_ || !ready() || !tab_id.is_valid()) {
    return std::nullopt;
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  FolderLookup favorites = LookupFavoritesFolder();
  if (space.state == LookupState::kConflict ||
      favorites.state == LookupState::kConflict) {
    return std::nullopt;
  }
  std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
  bool complete = true;
  if (favorites.state == LookupState::kFound) {
    complete &= CollectTabIdMatches(favorites.node, tab_id,
                                    /*is_favorite=*/true, &matches);
  }
  if (space.state == LookupState::kFound) {
    complete &= CollectTabIdMatches(space.node, tab_id, /*is_favorite=*/false,
                                    &matches);
  }
  // A live tab may back at most one durable row. Two rows claiming one identity
  // would both show as active — fail closed, including when the identity scan
  // cannot prove it inspected the whole subtree.
  if (!complete || matches.size() != 1) {
    return std::nullopt;
  }
  return MakeRow(matches[0].first, matches[0].second);
}

std::set<base::Uuid> TangentSavedTabBridge::TabIdsWithRow(
    const base::Uuid& space_id) const {
  if (projection_invalid_ || !ready()) {
    return {};
  }
  std::set<base::Uuid> bound;
  std::set<base::Uuid> repeated;
  for (const FolderLookup& folder :
       {LookupFavoritesFolder(), LookupSpaceFolder(space_id)}) {
    if (folder.state == LookupState::kConflict) {
      return {};
    }
    if (folder.state != LookupState::kFound) {
      continue;
    }
    std::vector<TraversedBookmarkNode> nodes;
    if (!CollectSubtreeDepthFirst(folder.node, /*include_root=*/false,
                                  /*first_depth=*/0, &nodes)) {
      return {};
    }
    tab_id_nodes_read_ += nodes.size();
    for (const TraversedBookmarkNode& pending : nodes) {
      const std::optional<base::Uuid> tab_id =
          pending.node->is_url() ? TabUuidOf(pending.node) : std::nullopt;
      if (tab_id && !bound.insert(*tab_id).second) {
        repeated.insert(*tab_id);
      }
    }
  }
  // As in RowForTabId, an id that two rows claim names neither.
  for (const base::Uuid& tab_id : repeated) {
    bound.erase(tab_id);
  }
  return bound;
}

std::optional<base::Uuid> TangentSavedTabBridge::AddRow(
    const base::Uuid& space_id,
    const std::string& space_name,
    const GURL& url,
    const std::u16string& title,
    std::optional<InsertBefore> before,
    const base::Uuid& tab_id) {
  if (!ready() || !space_id.is_valid() || !tab_id.is_valid() ||
      !url.is_valid() || !model_) {
    return std::nullopt;
  }
  // Identity is never rewritten: an existing binding of this tab in this
  // space (or the profile's Favorites — favorites materialize into the
  // current space) resolves idempotently; a binding under another space
  // fails.
  FolderLookup root = LookupRoot();
  if (root.state == LookupState::kConflict) {
    return std::nullopt;
  }
  if (root.state == LookupState::kFound) {
    std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
    if (!CollectTabIdMatches(root.node, tab_id, /*is_favorite=*/false,
                             &matches)) {
      return std::nullopt;
    }
    if (!matches.empty()) {
      if (matches.size() != 1) {
        return std::nullopt;
      }
      std::optional<Row> scoped = RowForTabId(space_id, tab_id);
      return scoped ? std::optional<base::Uuid>(scoped->saved_id)
                    : std::nullopt;
    }
  }
  // An anchored insert needs the folder its anchor lives in; a folder minted
  // now could never hold it, so refuse before minting one.
  if (before && LookupSpaceFolder(space_id).state != LookupState::kFound) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* folder =
      EnsureSpaceFolder(space_id, space_name);
  const std::optional<size_t> index =
      folder ? InsertionIndex(folder, before) : std::nullopt;
  if (!index) {
    return std::nullopt;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kTabUuidKey] = tab_id.AsLowercaseString();
  const bookmarks::BookmarkNode* node =
      model_->AddURL(folder, *index, title, url, &meta_info);
  return node ? std::optional<base::Uuid>(node->uuid()) : std::nullopt;
}

bool TangentSavedTabBridge::DemoteFavoriteInstance(const base::Uuid& tab_id) {
  if (!model_ || !ready() || projection_invalid_ || !tab_id.is_valid()) {
    return false;
  }
  const FolderLookup root = LookupRoot();
  const FolderLookup favorites = LookupFavoritesFolder();
  if (root.state != LookupState::kFound ||
      favorites.state != LookupState::kFound) {
    return false;
  }
  // Fail closed on an incomplete scan or a duplicate binding across the WHOLE
  // subtree, exactly as RowForTabId does: a stale space row claiming the same
  // identity would also show as active, and demotion rewrites a binding. The
  // sole match must also actually be a favourite.
  std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
  if (!CollectTabIdMatches(root.node, tab_id, /*is_favorite=*/false,
                           &matches) ||
      matches.size() != 1) {
    return false;
  }
  const bookmarks::BookmarkNode* node = matches.front().first;
  if (!node->HasAncestor(favorites.node)) {
    return false;
  }
  // Mint-then-demote is a transaction: the mint is only durable if the
  // workspace demotion commits. Same suppression + completion + rollback
  // contract as the external-identity ingress path below — the previous
  // fire-and-forget left the row permanently unbound on any non-committed
  // outcome.
  BeginExternalTransaction();
  const std::string old_tab_uuid = tab_id.AsLowercaseString();
  const std::string replacement =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  {
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    model_->SetNodeMetaInfo(node, kTabUuidKey, replacement);
  }
  std::string rebound;
  if (!node->GetMetaInfo(kTabUuidKey, &rebound) || rebound != replacement) {
    EndExternalTransaction();
    return false;
  }
  TangentWorkspaceService::GetInstance()->DemoteFavoriteInstances(
      profile_key_, {old_tab_uuid},
      base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> bridge, base::Uuid node_id,
             std::string old_tab_uuid, std::string replacement,
             workspace::FavoriteMutationOutcome outcome) {
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(
                    &TangentSavedTabBridge::
                        CompleteExternalFavoriteIdentityChange,
                    bridge, node_id, std::move(old_tab_uuid),
                    std::optional<std::string>(std::move(replacement)),
                    outcome == workspace::FavoriteMutationOutcome::kCommitted));
          },
          weak_factory_.GetWeakPtr(), node->uuid(), old_tab_uuid,
          replacement));
  return true;
}

bool TangentSavedTabBridge::SetFavorite(
    const base::Uuid& space_id,
    const std::string& space_name,
    const base::Uuid& saved_id,
    bool favorite,
    std::optional<InsertBefore> before) {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  if (!node || !model_) {
    return false;
  }
  if (is_favorite == favorite) {
    return !before;
  }
  // A named sibling must already exist in Favorites. Refuse a stale drop
  // without creating a folder or silently changing it to an append.
  if (before && !favorite) {
    return false;
  }
  const bookmarks::BookmarkNode* target = nullptr;
  if (before) {
    const FolderLookup favorites = LookupFavoritesFolder();
    if (favorites.state != LookupState::kFound) {
      return false;
    }
    target = favorites.node;
  } else {
    target = favorite ? EnsureFavoritesFolder()
                      : EnsureSpaceFolder(space_id, space_name);
  }
  const auto insertion = target ? InsertionIndex(target, before) : std::nullopt;
  if (!insertion) {
    return false;
  }
  const bookmarks::BookmarkNode* source_parent = node->parent();
  const std::optional<size_t> source_index =
      source_parent ? source_parent->GetIndexOf(node) : std::nullopt;
  if (!source_index) {
    return false;
  }
  // One atomic, observed, synced move. Membership is the only favorite
  // authority; destination child order is the only favorite order.
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, target, *insertion);
  // The receipt is the node's own placement, read from the model. It must
  // not go through the published projection (RowForSavedId), which is
  // withheld while any external bookmark transaction is pending.
  if (node->parent() == target && target->GetIndexOf(node) == insertion) {
    return true;
  }
  // A synchronous BookmarkModel observer disturbed the placement: replay the
  // source receipt so the caller's rollback of live state stays exact.
  model_->Move(node, source_parent, *source_index);
  if (node->parent() != source_parent) {
    LOG(ERROR) << "tangent-diag: favorite membership move and its exact "
                  "durable rollback both failed";
  }
  return false;
}

bool TangentSavedTabBridge::RemoveRow(const base::Uuid& space_id,
                                      const base::Uuid& saved_id) {
  bool is_favorite = false;
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  // A saved split's row goes only with its split (RemoveSavedSplit).
  if (!node || !model_ || SavedSplitShapeOf(node->parent())) {
    return false;
  }
  model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                 FROM_HERE);
  return !model_->GetNodeByUuid(
      saved_id,
      bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
}

bool TangentSavedTabBridge::CanRemoveSpaceFolder(
    const base::Uuid& space_id) const {
  return ready() && model_ && space_id.is_valid() &&
         LookupSpaceFolder(space_id).state != LookupState::kConflict;
}

bool TangentSavedTabBridge::RemoveSpaceFolder(const base::Uuid& space_id) {
  if (!CanRemoveSpaceFolder(space_id)) {
    return false;
  }
  const FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kFound) {
    model_->Remove(lookup.node, bookmarks::metrics::BookmarkEditSource::kUser,
                   SpaceFolderRetirement());
  }
  return LookupSpaceFolder(space_id).state == LookupState::kAbsent;
}

void TangentSavedTabBridge::SaveSpaceCopy(
    TangentSavedTabBridge& target,
    const base::Uuid& space_id,
    base::OnceCallback<void(bool, bool)> done) {
  if (!ready() || !target.ready())
    return std::move(done).Run(false, false);
  bookmarks::BookmarkStorage::SaveLocal(
      *target.model_, base::BindPostTaskToCurrentDefault(base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> from,
             base::WeakPtr<TangentSavedTabBridge> to, base::Uuid space,
             base::OnceCallback<void(bool, bool)> done, bool saved) {
            if (!saved || !from || !to)
              return std::move(done).Run(saved, false);
            to->CopyBases(space, from.get(), std::move(done));
          },
          unchanged_.GetWeakPtr(), target.unchanged_.GetWeakPtr(), space_id,
          std::move(done))));
}

void TangentSavedTabBridge::CopyBases(
    const base::Uuid& space,
    TangentSavedTabBridge* source,
    base::OnceCallback<void(bool, bool)> done) {
  if (!ready())
    return std::move(done).Run(false, false);
  auto port = sync_port_.lock();
  const auto folder = LookupSpaceFolder(space);
  if (!port || folder.state == LookupState::kAbsent)
    return std::move(done).Run(true, true);

  // Read the same local tracker metadata the bookmark file stores. A
  // re-added UUID can revive a tombstone with a positive server version.
  sync_pb::BookmarkModelMetadata before, after;
  std::vector<TraversedBookmarkNode> nodes;
  if (folder.state != LookupState::kFound ||
      !CollectSubtreeDepthFirst(folder.node, false, 0, &nodes) ||
      !after.ParseFromString(
          model_->client()->EncodeLocalOrSyncableBookmarkSyncMetadata()) ||
      (source && !before.ParseFromString(source->model_->client()
                                            ->EncodeLocalOrSyncableBookmarkSyncMetadata())))
    return std::move(done).Run(false, false);
  if (after.bookmarks_metadata().empty())
    return std::move(done).Run(true, true);  // No tracker yet.

  std::map<std::string, int64_t> versions;
  for (const auto& row : before.bookmarks_metadata()) {
    if (!row.metadata().is_deleted())
      versions.emplace(row.metadata().client_tag_hash(),
                       row.metadata().server_version());
  }
  std::set<int64_t> copied;
  for (const auto& node : nodes)
    copied.insert(node.node->id());
  std::vector<BookmarkCopy> rows;
  for (const auto& row : after.bookmarks_metadata()) {
    if (!copied.erase(row.id()))
      continue;
    const auto& entry = row.metadata();
    auto it = versions.find(entry.client_tag_hash());
    rows.push_back({entry.client_tag_hash(),
                    entry.unique_position().SerializeAsString(),
                    it == versions.end() ? -2 : it->second,
                    entry.server_version()});
  }
  if (!copied.empty())
    return std::move(done).Run(false, false);
  CopyBookmarkBases(
      *port, source ? source->profile_key_ : std::string(), profile_key_, rows,
      base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> from,
             base::WeakPtr<TangentSavedTabBridge> to,
             base::OnceCallback<void(bool, bool)> done, bool ok) {
            std::move(done).Run(ok, from && to);
          },
          (source ? source : this)->unchanged_.GetWeakPtr(),
          unchanged_.GetWeakPtr(), std::move(done)));
}

bool TangentSavedTabBridge::CanCopySpaceFolderTo(
    const TangentSavedTabBridge& target,
    const base::Uuid& space_id,
    const workspace::WorkspaceState& state) const {
  if (&target == this || !CanRemoveSpaceFolder(space_id) ||
      !target.CanRemoveSpaceFolder(space_id)) {
    return false;
  }
  std::set<const bookmarks::BookmarkNode*> replaceable;
  const FolderLookup previous = target.LookupSpaceFolder(space_id);
  if (previous.state == LookupState::kFound) {
    // An interrupted copy or a restored file can leave an old destination.
    // Only the committed source binding authorizes replacing it.
    const auto* space =
        state.FindSpace(workspace::SpaceId(space_id.AsLowercaseString()));
    std::vector<TraversedBookmarkNode> old_nodes;
    if (!space || space->lifetime != workspace::SpaceLifetime::kDurable ||
        space->profile_key.value() != profile_key_ ||
        space->profile_key.value() == target.profile_key_ ||
        LocationOf(previous.node).kind != BoundaryLocation::Kind::kSpace ||
        !CollectSubtreeDepthFirst(previous.node, /*include_root=*/true,
                                  /*first_depth=*/0, &old_nodes)) {
      return false;
    }
    for (const auto& node : old_nodes) {
      replaceable.insert(node.node);
    }
  }
  const FolderLookup source = LookupSpaceFolder(space_id);
  if (source.state == LookupState::kAbsent) {
    return true;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(source.node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    return false;
  }
  return std::ranges::none_of(nodes, [&](const TraversedBookmarkNode& node) {
    const auto* existing = target.model_->GetNodeByUuid(
        node.node->uuid(),
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
    return existing && !replaceable.contains(existing);
  });
}

std::optional<TangentSavedTabBridge::SpaceFolderCopyCounts>
TangentSavedTabBridge::CopySpaceFolderTo(
    TangentSavedTabBridge& target,
    const base::Uuid& space_id,
    const workspace::WorkspaceState& state,
    SpaceRegistry& registry) const {
  if (projection_invalid_ || !CanCopySpaceFolderTo(target, space_id, state))
    return std::nullopt;
  const auto folder = SpaceFolderUuid(space_id);
  if (folder && !registry.RecordFolderCopy(state, space_id.AsLowercaseString(),
                                           target.profile_key_,
                                           folder->AsLowercaseString()))
    return std::nullopt;
  if (!target.RemoveSpaceFolder(space_id))
    return std::nullopt;
  // Removing the old copy ran observers. Reacquire the source by the UUID
  // we recorded, without carrying a node pointer across those callbacks.
  const FolderLookup source = LookupSpaceFolder(space_id);
  if (source.state == LookupState::kConflict ||
      (source.node ? std::make_optional(source.node->uuid()) : std::nullopt) != folder)
    return std::nullopt;
  if (source.state == LookupState::kAbsent) {
    return SpaceFolderCopyCounts{};
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(source.node, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    return std::nullopt;
  }
  base::AutoReset<bool> internal_copy(&target.bookmark_mutation_in_progress_,
                                      true);
  const bookmarks::BookmarkNode* target_root = target.EnsureRoot();
  if (!target_root) {
    return std::nullopt;
  }
  // Depth-first pre-order: a node's copied parent is the last copy made one
  // level up, and it appends after the siblings already copied.
  std::vector<const bookmarks::BookmarkNode*> copied_parents;
  for (const TraversedBookmarkNode& node : nodes) {
    copied_parents.resize(static_cast<size_t>(node.depth));
    const bookmarks::BookmarkNode* parent =
        node.depth == 0 ? target_root : copied_parents.back();
    const size_t index = parent->children().size();
    const bookmarks::BookmarkNode* copy =
        node.node->is_folder()
            ? target.model_->AddFolder(parent, index, node.node->GetTitle(),
                                       node.node->GetMetaInfoMap(),
                                       node.node->date_added(),
                                       node.node->uuid())
            : target.model_->AddURL(parent, index, node.node->GetTitle(),
                                    node.node->url(),
                                    node.node->GetMetaInfoMap(),
                                    node.node->date_added(),
                                    node.node->uuid());
    if (!copy) {
      break;
    }
    copied_parents.push_back(copy);
  }
  SpaceFolderCopyCounts counts{nodes.size(), 0,
                               source.node->uuid().AsLowercaseString()};
  const FolderLookup copied = target.LookupSpaceFolder(space_id);
  std::vector<TraversedBookmarkNode> copied_nodes;
  if (copied.state == LookupState::kFound &&
      CollectSubtreeDepthFirst(copied.node, /*include_root=*/true,
                               /*first_depth=*/0, &copied_nodes)) {
    counts.copied_nodes = copied_nodes.size();
  }
  return counts;
}

bool TangentSavedTabBridge::ReorderFavorite(
    const base::Uuid& saved_id,
    std::optional<InsertBefore> before) {
  if (!ready() || !saved_id.is_valid() || !model_) {
    return false;
  }
  bool is_favorite = false;
  // Favorites resolve from any of the profile's spaces; an invalid space id
  // scopes the lookup to the Favorites folder alone.
  const bookmarks::BookmarkNode* node =
      NodeForSavedId(base::Uuid(), saved_id, &is_favorite);
  if (!node || !is_favorite) {
    return false;
  }
  const bookmarks::BookmarkNode* favorites = node->parent();
  const std::optional<size_t> current = favorites->GetIndexOf(node);
  const std::optional<size_t> insertion = InsertionIndex(favorites, before);
  if (!current || !insertion) {
    return false;
  }
  // BookmarkModel::Move takes the pre-move insert-before index, so a forward
  // move within one parent lands one lower. An anchor naming the row itself
  // or its next sibling is therefore already satisfied.
  const size_t expected = *insertion > *current ? *insertion - 1 : *insertion;
  if (expected == *current) {
    return true;
  }
  model_->Move(node, favorites, *insertion);
  if (node->parent() != favorites ||
      favorites->GetIndexOf(node) != std::make_optional(expected)) {
    LOG(ERROR) << "tangent-diag: favorite reorder did not read back";
    return false;
  }
  return true;
}

std::optional<base::Uuid> TangentSavedTabBridge::CreateFolder(
    const base::Uuid& space_id,
    const std::string& space_name,
    const std::u16string& name) {
  if (!ready() || !space_id.is_valid() || name.empty() || !model_) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* folder =
      EnsureSpaceFolder(space_id, space_name);
  if (!folder) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node = model_->AddFolder(
      folder, folder->children().size(), name, /*meta_info=*/nullptr);
  return node ? std::optional<base::Uuid>(node->uuid()) : std::nullopt;
}

bool TangentSavedTabBridge::SetNodeUrl(const base::Uuid& space_id,
                                       const base::Uuid& saved_id,
                                       const GURL& url) {
  if (!ready() || !model_ || !url.is_valid()) {
    return false;
  }
  const bookmarks::BookmarkNode* node =
      ResolveNodeForCommand(space_id, saved_id);
  if (!node || !node->is_url()) {
    return false;
  }
  model_->SetURL(node, url, bookmarks::metrics::BookmarkEditSource::kUser);
  const auto* updated = ResolveNodeForCommand(space_id, saved_id);
  return updated && updated->url() == url;
}

std::optional<base::Uuid> TangentSavedTabBridge::CreateNestedFolder(
    const base::Uuid& space_id,
    const base::Uuid& parent_folder_id,
    const std::u16string& name) {
  if (!ready() || !model_ || !space_id.is_valid() ||
      !parent_folder_id.is_valid() || name.empty()) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* parent =
      NodeInSpaceTree(space_id, parent_folder_id);
  if (!parent || !parent->is_folder() ||
      GetSavedSplit(space_id, parent_folder_id)) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node = model_->AddFolder(
      parent, parent->children().size(), name, /*meta_info=*/nullptr);
  return node ? std::optional<base::Uuid>(node->uuid()) : std::nullopt;
}

std::optional<base::Uuid> TangentSavedTabBridge::DuplicateFolder(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  if (!ready() || !model_ || !space_id.is_valid() || !folder_id.is_valid() ||
      GetSavedSplit(space_id, folder_id)) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* source = NodeInSpaceTree(space_id, folder_id);
  if (!source || !source->is_folder() || !source->parent()) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* parent = source->parent();
  const auto index = parent->GetIndexOf(source);
  if (!index) {
    return std::nullopt;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(source, /*include_root=*/true,
                                /*first_depth=*/0, &nodes)) {
    return std::nullopt;
  }

  std::optional<base::Uuid> duplicated_root_id;
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions group(model_);
    base::AutoReset<bool> internal(&bookmark_mutation_in_progress_, true);
    std::vector<const bookmarks::BookmarkNode*> parents;
    for (size_t i = 0; i < nodes.size(); ++i) {
      const TraversedBookmarkNode& entry = nodes[i];
      parents.resize(static_cast<size_t>(entry.depth));
      const bookmarks::BookmarkNode* target_parent =
          entry.depth == 0 ? parent : parents.back();
      const size_t insert_at =
          entry.depth == 0 ? (*index + 1) : target_parent->children().size();
      bookmarks::BookmarkNode::MetaInfoMap meta;
      if (const auto* existing = entry.node->GetMetaInfoMap()) {
        meta = *existing;
      }
      if (entry.node->is_url()) {
        meta[kTabUuidKey] =
            base::Uuid::GenerateRandomV4().AsLowercaseString();
      }
      const bookmarks::BookmarkNode* copy =
          entry.node->is_folder()
              ? model_->AddFolder(target_parent, insert_at,
                                  entry.node->GetTitle(), &meta)
              : model_->AddURL(target_parent, insert_at, entry.node->GetTitle(),
                               entry.node->url(), &meta);
      if (!copy) {
        break;
      }
      if (i == 0) {
        duplicated_root_id = copy->uuid();
      }
      parents.push_back(copy);
    }
  }
  EndProjectionSuppression();
  return duplicated_root_id;
}

std::vector<GURL> TangentSavedTabBridge::CollectFolderUrls(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) const {
  std::vector<GURL> urls;
  if (!ready() || !space_id.is_valid() || !folder_id.is_valid()) {
    return urls;
  }
  const bookmarks::BookmarkNode* folder = NodeInSpaceTree(space_id, folder_id);
  if (!folder || !folder->is_folder()) {
    return urls;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return urls;
  }
  for (const TraversedBookmarkNode& entry : nodes) {
    if (entry.node->is_url() && entry.node->url().is_valid()) {
      urls.push_back(entry.node->url());
    }
  }
  return urls;
}

bool TangentSavedTabBridge::MoveFolderToSpace(
    const base::Uuid& source_space_id,
    const base::Uuid& folder_id,
    const base::Uuid& target_space_id,
    const std::string& target_space_name) {
  if (!ready() || !model_ || !source_space_id.is_valid() ||
      !folder_id.is_valid() || !target_space_id.is_valid() ||
      source_space_id == target_space_id ||
      GetSavedSplit(source_space_id, folder_id)) {
    return false;
  }
  const bookmarks::BookmarkNode* folder =
      NodeInSpaceTree(source_space_id, folder_id);
  if (!folder || !folder->is_folder()) {
    return false;
  }
  const bookmarks::BookmarkNode* target_space =
      EnsureSpaceFolder(target_space_id, target_space_name);
  if (!target_space) {
    return false;
  }
  model_->Move(folder, target_space, target_space->children().size());
  return true;
}

bool TangentSavedTabBridge::MoveFolderContentsToSpace(
    const base::Uuid& source_space_id,
    const base::Uuid& folder_id,
    const base::Uuid& target_space_id,
    const std::string& target_space_name) {
  if (!ready() || !model_ || !source_space_id.is_valid() ||
      !folder_id.is_valid() || !target_space_id.is_valid() ||
      source_space_id == target_space_id ||
      GetSavedSplit(source_space_id, folder_id)) {
    return false;
  }
  const bookmarks::BookmarkNode* folder =
      NodeInSpaceTree(source_space_id, folder_id);
  if (!folder || !folder->is_folder()) {
    return false;
  }
  const bookmarks::BookmarkNode* target_space =
      EnsureSpaceFolder(target_space_id, target_space_name);
  if (!target_space) {
    return false;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions group(model_);
    base::AutoReset<bool> internal(&bookmark_mutation_in_progress_, true);
    while (!folder->children().empty()) {
      const bookmarks::BookmarkNode* child = folder->children().front().get();
      model_->Move(child, target_space, target_space->children().size());
    }
    model_->Remove(folder, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  EndProjectionSuppression();
  return true;
}

bool TangentSavedTabBridge::ExportSpaceToFolder(
    const base::Uuid& source_space_id,
    const std::string& folder_name,
    const base::Uuid& target_space_id,
    const std::string& target_space_name) {
  if (!ready() || !model_ || !source_space_id.is_valid() ||
      !target_space_id.is_valid() || source_space_id == target_space_id ||
      folder_name.empty()) {
    return false;
  }
  const FolderLookup source = LookupSpaceFolder(source_space_id);
  const bookmarks::BookmarkNode* target_space =
      EnsureSpaceFolder(target_space_id, target_space_name);
  if (!target_space) {
    return false;
  }
  std::vector<TraversedBookmarkNode> nodes;
  if (source.state == LookupState::kFound &&
      !CollectSubtreeDepthFirst(source.node, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return false;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions group(model_);
    base::AutoReset<bool> internal(&bookmark_mutation_in_progress_, true);
    const bookmarks::BookmarkNode* wrapper = model_->AddFolder(
        target_space, target_space->children().size(),
        base::UTF8ToUTF16(folder_name), /*meta_info=*/nullptr);
    if (!wrapper) {
      EndProjectionSuppression();
      return false;
    }
    std::vector<const bookmarks::BookmarkNode*> parents;
    for (const TraversedBookmarkNode& entry : nodes) {
      parents.resize(static_cast<size_t>(entry.depth));
      const bookmarks::BookmarkNode* target_parent =
          entry.depth == 0 ? wrapper : parents.back();
      bookmarks::BookmarkNode::MetaInfoMap meta;
      if (const auto* existing = entry.node->GetMetaInfoMap()) {
        meta = *existing;
      }
      if (entry.node->is_url()) {
        meta[kTabUuidKey] =
            base::Uuid::GenerateRandomV4().AsLowercaseString();
      }
      const bookmarks::BookmarkNode* copy =
          entry.node->is_folder()
              ? model_->AddFolder(target_parent,
                                  target_parent->children().size(),
                                  entry.node->GetTitle(), &meta)
              : model_->AddURL(target_parent, target_parent->children().size(),
                               entry.node->GetTitle(), entry.node->url(),
                               &meta);
      if (!copy) {
        break;
      }
      parents.push_back(copy);
    }
  }
  EndProjectionSuppression();
  return true;
}

std::optional<base::Uuid> TangentSavedTabBridge::GroupTabsInNewFolder(
    const base::Uuid& space_id,
    const std::string& space_name,
    const std::vector<FolderTab>& items) {
  if (!ready() || !model_ || !space_id.is_valid() || items.size() < 2 ||
      items.size() > traversal_node_limit_) {
    return std::nullopt;
  }
  const bool space_folder_absent =
      LookupSpaceFolder(space_id).state == LookupState::kAbsent;
  std::set<base::Uuid> tab_ids;
  for (const FolderTab& item : items) {
    if (const auto* saved = std::get_if<base::Uuid>(&item)) {
      const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, *saved);
      const auto tab_id = node ? TabUuidOf(node) : std::nullopt;
      if (!node || !node->is_url() || !node->parent() || !tab_id ||
          GetSavedSplit(space_id, node->parent()->uuid()) ||
          !tab_ids.insert(*tab_id).second) {
        return std::nullopt;
      }
    } else {
      const NewFolderTab& tab = std::get<NewFolderTab>(item);
      if (!tab.url.is_valid() || !tab.tab_id.is_valid() ||
          !tab_ids.insert(tab.tab_id).second ||
          RowForTabId(space_id, tab.tab_id)) {
        return std::nullopt;
      }
    }
  }

  struct RowMove {
    base::Uuid id;
    base::Uuid parent;
    size_t index;
  };
  std::vector<RowMove> moved;
  std::vector<base::Uuid> added;
  std::optional<base::Uuid> result;
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions group(model_);
    base::AutoReset<bool> internal(&bookmark_mutation_in_progress_, true);
    const auto folder_id = CreateFolder(space_id, space_name, u"New Folder");
    bool complete = folder_id.has_value();
    for (size_t index = 0; complete && index < items.size(); ++index) {
      const FolderTab& item = items[index];
      std::optional<base::Uuid> row_id;
      if (const auto* saved = std::get_if<base::Uuid>(&item)) {
        const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, *saved);
        const auto original = node && node->parent()
                                  ? node->parent()->GetIndexOf(node)
                                  : std::nullopt;
        if (!original) {
          complete = false;
          break;
        }
        moved.push_back({*saved, node->parent()->uuid(), *original});
        row_id = *saved;
      } else {
        const NewFolderTab& tab = std::get<NewFolderTab>(item);
        row_id = AddRow(space_id, space_name, tab.url, tab.title, std::nullopt,
                        tab.tab_id);
        if (row_id) {
          added.push_back(*row_id);
        }
      }
      complete = row_id && MoveRow(space_id, *row_id, folder_id, std::nullopt);
    }
    if (complete) {
      result = folder_id;
    } else if (folder_id) {
      bool restored = true;
      for (const RowMove& row : base::Reversed(moved)) {
        const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, row.id);
        if (node && node->parent() && node->parent()->uuid() == row.parent &&
            node->parent()->GetIndexOf(node) == row.index) {
          continue;
        }
        restored = RestoreExternalBookmarkMove(row.id, row.parent, row.index,
                                               *folder_id) &&
                   restored;
      }
      for (const base::Uuid& row : added) {
        restored = RemoveRow(space_id, row) && restored;
      }
      if (restored) {
        DeleteFolderWithContents(space_id, *folder_id);
        if (space_folder_absent) {
          RemoveSpaceFolder(space_id);
        }
      } else {
        LOG(ERROR) << "Could not restore the saved selection grouping";
      }
    }
  }
  EndProjectionSuppression();
  return result;
}

bool TangentSavedTabBridge::RenameNode(const base::Uuid& space_id,
                                       const base::Uuid& saved_id,
                                       const std::u16string& name,
                                       bool expect_folder) {
  if (name.empty()) {
    return false;
  }
  const bookmarks::BookmarkNode* node = ResolveNodeForCommand(space_id, saved_id);
  if (!node || !model_ || node->is_folder() != expect_folder ||
      (!expect_folder && !node->is_url())) {
    return false;
  }
  model_->SetTitle(node, name, bookmarks::metrics::BookmarkEditSource::kUser);
  return true;
}

std::optional<TangentSavedTabBridge::FolderInfo>
TangentSavedTabBridge::GetFolderInfo(const base::Uuid& space_id,
                                     const base::Uuid& folder_id) const {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder()) {
    return std::nullopt;
  }
  FolderInfo info;
  info.title = node->GetTitle();
  node->GetMetaInfo(kIconKey, &info.icon);
  const std::optional<size_t> descendant_count = DescendantCount(node);
  if (!descendant_count) {
    return std::nullopt;
  }
  info.descendant_count = *descendant_count;
  return info;
}

bool TangentSavedTabBridge::SetNodeIcon(const base::Uuid& space_id,
                                        const base::Uuid& saved_id,
                                        const std::string& icon) {
  const auto* node = ResolveNodeForCommand(space_id, saved_id);
  if (!node) {
    return false;
  }
  if (icon.empty()) {
    model_->DeleteNodeMetaInfo(node, kIconKey);
  } else {
    model_->SetNodeMetaInfo(node, kIconKey, icon);
  }
  const auto* updated = ResolveNodeForCommand(space_id, saved_id);
  std::string stored;
  return updated && (updated->GetMetaInfo(kIconKey, &stored) ? stored == icon
                                                             : icon.empty());
}

std::vector<base::Uuid> TangentSavedTabBridge::SavedSplit::TabIds() const {
  std::vector<base::Uuid> ids;
  for (const Row& row : panes) {
    ids.push_back(row.tab_id);
  }
  return ids;
}

// static
std::optional<TangentSavedTabBridge::SavedSplit>
TangentSavedTabBridge::ReadSavedSplit(const bookmarks::BookmarkNode* folder) {
  const std::optional<std::pair<SavedSplitLayout, double>> shape =
      SavedSplitShapeOf(folder);
  if (!shape) {
    return std::nullopt;
  }
  SavedSplit split;
  split.folder_id = folder->uuid();
  split.title = folder->GetTitle();
  folder->GetMetaInfo(kIconKey, &split.icon);
  split.layout = shape->first;
  split.ratio = shape->second;
  for (const auto& child : folder->children()) {
    split.panes.push_back(MakeRow(child.get(), /*is_favorite=*/false));
    split.panes.back().depth = 1;
  }
  return split;
}

std::optional<TangentSavedTabBridge::SavedSplit>
TangentSavedTabBridge::GetSavedSplit(const base::Uuid& space_id,
                                     const base::Uuid& folder_id) const {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  return node ? ReadSavedSplit(node) : std::nullopt;
}

std::optional<TangentSavedTabBridge::SavedSplit>
TangentSavedTabBridge::SavedSplitForTabId(const base::Uuid& space_id,
                                          const base::Uuid& tab_id) const {
  const std::optional<Row> row = RowForTabId(space_id, tab_id);
  if (!row || row->is_favorite || row->is_folder) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node =
      NodeInSpaceTree(space_id, row->saved_id);
  // The space folder itself carries no split entries, so a root row reads
  // as no split here.
  return node && node->parent() ? ReadSavedSplit(node->parent()) : std::nullopt;
}

bool TangentSavedTabBridge::TabIdBound(const base::Uuid& tab_id) const {
  const FolderLookup root = LookupRoot();
  if (root.state == LookupState::kAbsent) {
    return false;
  }
  if (root.state == LookupState::kConflict) {
    return true;
  }
  std::vector<std::pair<const bookmarks::BookmarkNode*, bool>> matches;
  if (!CollectTabIdMatches(root.node, tab_id, /*is_favorite=*/false,
                           &matches)) {
    return true;
  }
  return !matches.empty();
}

bool TangentSavedTabBridge::SavedSplitReadsBack(
    const base::Uuid& space_id,
    const base::Uuid& folder_id,
    const std::vector<base::Uuid>& pane_tabs,
    SavedSplitLayout layout,
    double ratio) const {
  const std::optional<SavedSplit> split = GetSavedSplit(space_id, folder_id);
  return split && split->layout == layout && split->ratio == ratio &&
         split->TabIds() == pane_tabs;
}

std::optional<base::Uuid> TangentSavedTabBridge::CreateSavedSplit(
    const base::Uuid& space_id,
    const std::string& space_name,
    const std::vector<SavedSplitPane>& panes,
    SavedSplitLayout layout,
    double ratio,
    std::optional<InsertBefore> before) {
  if (!ready() || !model_ || !space_id.is_valid() ||
      !IsSavedSplitRatio(ratio) ||
      !workspace::IsValidSplitPaneCount(panes.size())) {
    return std::nullopt;
  }
  std::vector<base::Uuid> pane_tabs;
  for (const SavedSplitPane& pane : panes) {
    // Identity is never rewritten: a tab already saved anywhere cannot
    // become a second row.
    if (!pane.url.is_valid() || !pane.tab_id.is_valid() ||
        std::ranges::contains(pane_tabs, pane.tab_id) ||
        TabIdBound(pane.tab_id)) {
      return std::nullopt;
    }
    pane_tabs.push_back(pane.tab_id);
  }
  // An anchored insert needs the folder its anchor lives in.
  if (before && LookupSpaceFolder(space_id).state != LookupState::kFound) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* space =
      EnsureSpaceFolder(space_id, space_name);
  const std::optional<size_t> index =
      space ? InsertionIndex(space, before) : std::nullopt;
  if (!index) {
    return std::nullopt;
  }
  std::optional<base::Uuid> folder_id;
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    bookmarks::BookmarkNode::MetaInfoMap folder_meta;
    folder_meta[kSavedSplitLayoutKey] =
        std::string(SavedSplitLayoutName(layout));
    folder_meta[kSavedSplitRatioKey] = base::NumberToString(ratio);
    const bookmarks::BookmarkNode* folder =
        model_->AddFolder(space, *index, std::u16string(), &folder_meta);
    if (folder) {
      folder_id = folder->uuid();
      for (size_t pane = 0; pane < panes.size(); ++pane) {
        bookmarks::BookmarkNode::MetaInfoMap row_meta;
        row_meta[kTabUuidKey] = panes[pane].tab_id.AsLowercaseString();
        model_->AddURL(folder, pane, panes[pane].title, panes[pane].url,
                       &row_meta);
      }
    }
  }
  const bool committed =
      folder_id &&
      SavedSplitReadsBack(space_id, *folder_id, pane_tabs, layout, ratio);
  if (folder_id && !committed) {
    LOG(ERROR) << "tangent-diag: saved split did not read back; removing it";
    if (const bookmarks::BookmarkNode* written =
            NodeInSpaceTree(space_id, *folder_id)) {
      model_->Remove(written, bookmarks::metrics::BookmarkEditSource::kUser,
                     FROM_HERE);
    }
  }
  EndProjectionSuppression();
  return committed ? folder_id : std::nullopt;
}

std::optional<base::Uuid> TangentSavedTabBridge::CreateSavedSplitFromRow(
    const base::Uuid& space_id,
    const base::Uuid& row_id,
    const SavedSplitPane& joining,
    int joining_pane,
    SavedSplitLayout layout,
    double ratio) {
  if (!ready() || !model_ || (joining_pane != 0 && joining_pane != 1) ||
      !IsSavedSplitRatio(ratio) || !joining.url.is_valid() ||
      !joining.tab_id.is_valid() || TabIdBound(joining.tab_id)) {
    return std::nullopt;
  }
  const FolderLookup space = LookupSpaceFolder(space_id);
  const bookmarks::BookmarkNode* row = NodeInSpaceTree(space_id, row_id);
  const std::optional<base::Uuid> row_tab =
      row && row->is_url() ? TabUuidOf(row) : std::nullopt;
  if (space.state != LookupState::kFound || !row_tab ||
      row->parent() != space.node || *row_tab == joining.tab_id) {
    return std::nullopt;
  }
  const size_t index = *space.node->GetIndexOf(row);
  const std::vector<base::Uuid> pane_tabs =
      joining_pane == 0 ? std::vector{joining.tab_id, *row_tab}
                        : std::vector{*row_tab, joining.tab_id};
  std::optional<base::Uuid> folder_id;
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    bookmarks::BookmarkNode::MetaInfoMap folder_meta;
    folder_meta[kSavedSplitLayoutKey] =
        std::string(SavedSplitLayoutName(layout));
    folder_meta[kSavedSplitRatioKey] = base::NumberToString(ratio);
    const bookmarks::BookmarkNode* folder =
        model_->AddFolder(space.node, index, std::u16string(), &folder_meta);
    if (folder) {
      folder_id = folder->uuid();
      model_->Move(row, folder, 0);
      bookmarks::BookmarkNode::MetaInfoMap row_meta;
      row_meta[kTabUuidKey] = joining.tab_id.AsLowercaseString();
      model_->AddURL(folder, static_cast<size_t>(joining_pane), joining.title,
                     joining.url, &row_meta);
    }
  }
  const bool committed =
      folder_id &&
      SavedSplitReadsBack(space_id, *folder_id, pane_tabs, layout, ratio);
  if (folder_id && !committed) {
    // Undo: the row back to its place, then the folder (with whatever the
    // joining row became) removed.
    LOG(ERROR) << "tangent-diag: saved split from a row did not read back; "
                  "restoring the row";
    const bookmarks::BookmarkNode* moved = NodeInSpaceTree(space_id, row_id);
    if (moved && moved->parent() != space.node) {
      model_->Move(moved, space.node, index);
    }
    if (const bookmarks::BookmarkNode* written =
            NodeInSpaceTree(space_id, *folder_id)) {
      model_->Remove(written, bookmarks::metrics::BookmarkEditSource::kUser,
                     FROM_HERE);
    }
  }
  EndProjectionSuppression();
  return committed ? folder_id : std::nullopt;
}

bool TangentSavedTabBridge::SetSavedSplitShape(
    const base::Uuid& space_id,
    const base::Uuid& folder_id,
    SavedSplitLayout layout,
    double ratio,
    const std::vector<base::Uuid>& pane_tabs) {
  const bookmarks::BookmarkNode* folder = NodeInSpaceTree(space_id, folder_id);
  const std::optional<SavedSplit> split =
      folder ? ReadSavedSplit(folder) : std::nullopt;
  if (!split || !model_ || !IsSavedSplitRatio(ratio)) {
    return false;
  }
  auto order = split->TabIds();
  if (!std::ranges::is_permutation(order, pane_tabs)) {
    return false;
  }
  if (order == pane_tabs && split->layout == layout && split->ratio == ratio) {
    return true;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    for (size_t i = 0; i < pane_tabs.size(); ++i) {
      if (order[i] != pane_tabs[i]) {
        const auto found = std::ranges::find(order, pane_tabs[i]);
        model_->Move(folder->children()[found - order.begin()].get(), folder,
                     i);
        std::rotate(order.begin() + i, found, found + 1);
      }
    }
    model_->SetNodeMetaInfo(folder, kSavedSplitLayoutKey,
                            std::string(SavedSplitLayoutName(layout)));
    model_->SetNodeMetaInfo(folder, kSavedSplitRatioKey,
                            base::NumberToString(ratio));
  }
  EndProjectionSuppression();
  return SavedSplitReadsBack(space_id, folder_id, pane_tabs, layout, ratio);
}

bool TangentSavedTabBridge::DissolveSavedSplit(const base::Uuid& space_id,
                                               const base::Uuid& folder_id) {
  const std::optional<SavedSplit> split = GetSavedSplit(space_id, folder_id);
  if (!split || !DeleteFolderPromotingChildren(space_id, folder_id)) {
    return false;
  }
  // Verify the entire promoted run in the original pane order.
  const auto* first = NodeInSpaceTree(space_id, split->panes.front().saved_id);
  if (!first || !first->parent() || NodeInSpaceTree(space_id, folder_id)) {
    return false;
  }
  const auto& siblings = first->parent()->children();
  const auto start = first->parent()->GetIndexOf(first);
  if (!start || siblings.size() - *start < split->panes.size()) {
    return false;
  }
  for (size_t i = 0; i < split->panes.size(); ++i) {
    if (siblings[*start + i]->uuid() != split->panes[i].saved_id) {
      return false;
    }
  }
  return true;
}

bool TangentSavedTabBridge::RemoveSavedSplit(const base::Uuid& space_id,
                                             const base::Uuid& folder_id) {
  if (!GetSavedSplit(space_id, folder_id) ||
      !DeleteFolderWithContents(space_id, folder_id)) {
    return false;
  }
  return !NodeInSpaceTree(space_id, folder_id);
}

bool TangentSavedTabBridge::ResetSavedSplitNameAndIcon(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  const bookmarks::BookmarkNode* folder = NodeInSpaceTree(space_id, folder_id);
  if (!folder || !ReadSavedSplit(folder) || !model_) {
    return false;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    model_->SetTitle(folder, std::u16string(),
                     bookmarks::metrics::BookmarkEditSource::kUser);
    model_->DeleteNodeMetaInfo(folder, kIconKey);
  }
  EndProjectionSuppression();
  const std::optional<SavedSplit> reset = GetSavedSplit(space_id, folder_id);
  return reset && reset->title.empty() && reset->icon.empty();
}

bool TangentSavedTabBridge::DeleteFolderPromotingChildren(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder() || !node->parent() || !model_) {
    return false;
  }
  const bookmarks::BookmarkNode* parent = node->parent();
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    while (!node->children().empty()) {
      const std::optional<size_t> folder_index = parent->GetIndexOf(node);
      CHECK(folder_index.has_value());
      // Moving the first child immediately before the folder on every
      // iteration preserves child order while the folder shifts right.
      model_->Move(node->children().front().get(), parent, *folder_index);
    }
    model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  EndProjectionSuppression();
  return true;
}

bool TangentSavedTabBridge::DeleteFolderWithContents(
    const base::Uuid& space_id,
    const base::Uuid& folder_id) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, folder_id);
  if (!node || !node->is_folder() || !model_) {
    return false;
  }
  BeginProjectionSuppression();
  {
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kUser,
                   FROM_HERE);
  }
  EndProjectionSuppression();
  return true;
}

// static
std::optional<size_t> TangentSavedTabBridge::InsertionIndex(
    const bookmarks::BookmarkNode* parent,
    const std::optional<InsertBefore>& before) {
  const auto& children = parent->children();
  if (!before) {
    return children.size();
  }
  for (size_t index = 0; index < children.size(); ++index) {
    if (children[index]->uuid() == before->value()) {
      return index;
    }
  }
  return std::nullopt;
}

bool TangentSavedTabBridge::MoveRow(const base::Uuid& space_id,
                                    const base::Uuid& saved_id,
                                    const std::optional<base::Uuid>& folder_id,
                                    std::optional<InsertBefore> before) {
  const bookmarks::BookmarkNode* node = NodeInSpaceTree(space_id, saved_id);
  if (!node || !model_) {
    return false;
  }
  const bookmarks::BookmarkNode* target = nullptr;
  if (folder_id && folder_id->is_valid()) {
    const bookmarks::BookmarkNode* folder =
        NodeInSpaceTree(space_id, *folder_id);
    if (!folder || !folder->is_folder()) {
      return false;
    }
    target = folder;
  } else {
    FolderLookup space = LookupSpaceFolder(space_id);
    if (space.state != LookupState::kFound) {
      return false;
    }
    target = space.node;
  }
  // A saved split holds exactly its pane rows: nothing moves into one, and
  // neither row moves out on its own (separate dissolves it whole).
  if (SavedSplitShapeOf(target) || SavedSplitShapeOf(node->parent())) {
    return false;
  }
  // Cycle guard: a folder must never move into its own subtree (target ==
  // node covers the degenerate self-drop).
  for (const bookmarks::BookmarkNode* current = target; current;
       current = current->parent()) {
    if (current == node) {
      return false;
    }
  }
  const std::optional<size_t> index = InsertionIndex(target, before);
  if (!index) {
    return false;
  }
  model_->Move(node, target, *index);
  const auto* moved = NodeInSpaceTree(space_id, saved_id);
  return moved && moved->parent() == target;
}

bool TangentSavedTabBridge::MoveFavoriteToFolder(
    const base::Uuid& space_id,
    const base::Uuid& saved_id,
    const std::optional<base::Uuid>& folder_id,
    std::optional<InsertBefore> before) {
  if (!ready() || !model_ || !space_id.is_valid() || !saved_id.is_valid()) {
    return false;
  }
  bool is_favorite = false;
  const bookmarks::BookmarkNode* source =
      NodeForSavedId(space_id, saved_id, &is_favorite);
  const FolderLookup space = LookupSpaceFolder(space_id);
  if (!source || source->is_folder() || !is_favorite || !source->parent() ||
      space.state != LookupState::kFound) {
    return false;
  }
  const bookmarks::BookmarkNode* source_parent = source->parent();
  const std::optional<size_t> source_index = source_parent->GetIndexOf(source);
  if (!source_index) {
    return false;
  }
  const bookmarks::BookmarkNode* target = space.node;
  if (folder_id) {
    target = NodeInSpaceTree(space_id, *folder_id);
    if (!target || !target->is_folder()) {
      return false;
    }
  }
  // The source is a favorite, so `target` is never its parent and the
  // insert-before index is also the final one.
  const std::optional<size_t> insertion = InsertionIndex(target, before);
  if (!insertion) {
    return false;
  }
  const size_t target_index = *insertion;
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(source, target, target_index);
  if (source->parent() == target &&
      target->GetIndexOf(source) == std::make_optional(target_index)) {
    if (folder_id)
      ChangeFolderDisclosure(space_id, *folder_id, Disclosure::kReveal);
    return true;
  }

  // BookmarkModel observers run synchronously and may disturb placement.
  // Replay the exact source parent/index receipt before reporting failure, so
  // the coordinator never rolls live state back around a changed durable row.
  model_->Move(source, source_parent, *source_index);
  if (source->parent() != source_parent ||
      source_parent->GetIndexOf(source) != source_index) {
    LOG(ERROR) << "tangent-diag: favorite folder placement and exact durable "
                  "rollback both failed";
  }
  return false;
}

std::optional<TangentSavedTabBridge::SpaceMoveReceipt>
TangentSavedTabBridge::MoveRowBetweenSpaces(
    const base::Uuid& source_space_id,
    const base::Uuid& target_space_id,
    const std::string& target_space_name,
    const base::Uuid& saved_id,
    std::optional<size_t> index) {
  if (!ready() || !model_ || source_space_id == target_space_id) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* node =
      NodeInSpaceTree(source_space_id, saved_id);
  if (!node || !node->is_url() || !node->parent()) {
    return std::nullopt;
  }
  const bookmarks::BookmarkNode* source_parent = node->parent();
  const std::optional<size_t> source_index = source_parent->GetIndexOf(node);
  if (!source_index) {
    return std::nullopt;
  }
  const bool target_folder_created =
      LookupSpaceFolder(target_space_id).state == LookupState::kAbsent;
  const bookmarks::BookmarkNode* target =
      EnsureSpaceFolder(target_space_id, target_space_name);
  if (!target) {
    return std::nullopt;
  }
  const size_t child_count = target->children().size();
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, target,
               std::min(index.value_or(child_count), child_count));
  const std::optional<size_t> target_index = target->GetIndexOf(node);
  if (node->parent() != target || !target_index) {
    return std::nullopt;
  }
  return SpaceMoveReceipt{saved_id,       source_parent->uuid(),
                          target->uuid(), *source_index,
                          *target_index,  target_folder_created};
}

bool TangentSavedTabBridge::UndoRowBetweenSpaces(
    const SpaceMoveReceipt& receipt) {
  if (!RestoreExternalBookmarkMove(receipt.saved_id, receipt.source_parent_id,
                                   receipt.source_index,
                                   receipt.target_parent_id)) {
    return false;
  }
  if (!receipt.target_folder_created) {
    return true;
  }
  const bookmarks::BookmarkNode* target = NodeByUuid(receipt.target_parent_id);
  if (!target || !target->is_folder() || !target->children().empty()) {
    return false;
  }
  base::AutoReset<bool> internal_remove(&bookmark_mutation_in_progress_, true);
  model_->Remove(target, bookmarks::metrics::BookmarkEditSource::kUser,
                 FROM_HERE);
  return !NodeByUuid(receipt.target_parent_id);
}

std::optional<TangentSavedTabBridge::ImportReceipt>
TangentSavedTabBridge::ImportBookmarks(
    const base::Uuid& space_id,
    const std::string& space_name,
    const std::u16string& folder_title,
    const std::vector<ImportedItem>& visible,
    const std::vector<ImportedItem>& overflow) {
  if (!ready() || !model_ || !space_id.is_valid() || folder_title.empty() ||
      visible.empty() ||
      visible.size() + overflow.size() > traversal_node_limit_ ||
      !IsImportTree(visible) || !IsFlatImport(overflow)) {
    return std::nullopt;
  }
  if (LookupRoot().state == LookupState::kConflict ||
      LookupSpaceFolder(space_id).state == LookupState::kConflict ||
      LookupTaggedChild(model_->other_node(), kImportOverflowKey, kFlagValue)
              .state == LookupState::kConflict) {
    return std::nullopt;
  }

  return RunImport([&](std::vector<base::Uuid>* created) {
    return WriteImport(space_id, space_name, folder_title, visible, overflow,
                       created);
  });
}

std::optional<TangentSavedTabBridge::ImportReceipt>
TangentSavedTabBridge::ImportFavoriteTiles(
    const std::vector<ImportedItem>& items) {
  if (!ready() || !model_ || projection_invalid_ || items.empty() ||
      items.size() > traversal_node_limit_ || !IsFlatImport(items) ||
      LookupRoot().state == LookupState::kConflict ||
      LookupFavoritesFolder().state == LookupState::kConflict) {
    return std::nullopt;
  }
  const auto before = FavoriteRows();
  std::set<GURL> seen;
  for (const auto& row : before) {
    seen.insert(row.url);
  }
  return RunImport(
      [&](std::vector<base::Uuid>* created) -> std::optional<ImportReceipt> {
        const bool new_root = LookupRoot().state == LookupState::kAbsent;
        const bool new_folder =
            LookupFavoritesFolder().state == LookupState::kAbsent;
        const auto* folder = EnsureFavoritesFolder();
        if (new_root && LookupRoot().node) {
          created->push_back(LookupRoot().node->uuid());
        }
        if (!folder) {
          return std::nullopt;
        }
        const auto folder_id = folder->uuid();
        if (new_folder) {
          created->push_back(folder_id);
        }
        const size_t first = created->size();
        for (const auto& item : items) {
          if (!seen.insert(item.url).second) {
            continue;
          }
          if (!MayWriteImportItem()) {
            return std::nullopt;
          }
          bookmarks::BookmarkNode::MetaInfoMap meta;
          meta[kTabUuidKey] =
              base::Uuid::GenerateRandomV4().AsLowercaseString();
          const auto* tile = model_->AddURL(folder, folder->children().size(),
                                            item.title, item.url, &meta);
          if (!tile) {
            return std::nullopt;
          }
          created->push_back(tile->uuid());
        }
        // Verify through the same projection used to draw the tile grid.
        const auto rows = FavoriteRows();
        const size_t added = created->size() - first;
        if (rows.size() != before.size() + added) {
          return std::nullopt;
        }
        for (size_t i = 0; i < added; ++i) {
          const auto& tile = rows[before.size() + i];
          if (!tile.is_favorite || !tile.tab_id.is_valid() ||
              tile.saved_id != (*created)[first + i]) {
            return std::nullopt;
          }
        }
        return ImportReceipt{folder_id, added, 0};
      });
}

std::optional<TangentSavedTabBridge::ImportReceipt>
TangentSavedTabBridge::RunImport(
    base::FunctionRef<std::optional<ImportReceipt>(std::vector<base::Uuid>*)>
        write) {
  // A new profile has no tagged root and a valid empty projection. Removing
  // a root created by this transaction must restore that exact state.
  const bool started_empty =
      !projection_invalid_ && LookupRoot().state == LookupState::kAbsent;
  std::vector<base::Uuid> created;
  std::optional<ImportReceipt> receipt;
  BeginProjectionSuppression();
  {
    base::AutoReset<bool> internal(&bookmark_mutation_in_progress_, true);
    bookmarks::ScopedGroupBookmarkActions grouped_actions(model_);
    receipt = write(&created);
    if (!receipt) {
      for (auto it = created.rbegin(); it != created.rend(); ++it) {
        if (const bookmarks::BookmarkNode* node = NodeByUuid(*it)) {
          model_->Remove(node, bookmarks::metrics::BookmarkEditSource::kOther,
                         FROM_HERE);
        }
      }
      if (std::ranges::any_of(created, [this](const base::Uuid& uuid) {
            return NodeByUuid(uuid) != nullptr;
          })) {
        LOG(ERROR) << "tangent-diag: bookmark import rollback was vetoed; "
                      "part of the import remains";
      } else if (started_empty && ready() && model_ &&
                 pending_external_transactions_ == 0 &&
                 LookupRoot().state == LookupState::kAbsent) {
        projection_invalid_ = false;
      }
    }
  }
  EndProjectionSuppression();
  return receipt;
}

std::optional<TangentSavedTabBridge::ImportReceipt>
TangentSavedTabBridge::WriteImport(const base::Uuid& space_id,
                                   const std::string& space_name,
                                   const std::u16string& folder_title,
                                   const std::vector<ImportedItem>& visible,
                                   const std::vector<ImportedItem>& overflow,
                                   std::vector<base::Uuid>* created) {
  const bool root_existed = LookupRoot().state == LookupState::kFound;
  const bool space_existed =
      LookupSpaceFolder(space_id).state == LookupState::kFound;
  const bookmarks::BookmarkNode* space =
      EnsureSpaceFolder(space_id, space_name);
  if (!space) {
    return std::nullopt;
  }
  if (!root_existed) {
    created->push_back(LookupRoot().node->uuid());
  }
  if (!space_existed) {
    created->push_back(space->uuid());
  }
  const bookmarks::BookmarkNode* import_folder = model_->AddFolder(
      space, space->children().size(), folder_title, /*meta_info=*/nullptr);
  if (!import_folder) {
    return std::nullopt;
  }
  created->push_back(import_folder->uuid());

  std::vector<const bookmarks::BookmarkNode*> parents = {import_folder};
  for (const ImportedItem& item : visible) {
    if (!MayWriteImportItem()) {
      return std::nullopt;
    }
    parents.resize(static_cast<size_t>(item.depth) + 1);
    const bookmarks::BookmarkNode* parent = parents.back();
    if (item.is_folder()) {
      const bookmarks::BookmarkNode* folder =
          model_->AddFolder(parent, parent->children().size(), item.title,
                            /*meta_info=*/nullptr);
      if (!folder) {
        return std::nullopt;
      }
      parents.push_back(folder);
      continue;
    }
    bookmarks::BookmarkNode::MetaInfoMap meta_info;
    meta_info[kTabUuidKey] = base::Uuid::GenerateRandomV4().AsLowercaseString();
    if (!model_->AddURL(parent, parent->children().size(), item.title, item.url,
                        &meta_info)) {
      return std::nullopt;
    }
  }

  const bookmarks::BookmarkNode* overflow_folder = nullptr;
  if (!overflow.empty()) {
    const bookmarks::BookmarkNode* holder =
        LookupTaggedChild(model_->other_node(), kImportOverflowKey, kFlagValue)
            .node;
    if (!holder) {
      bookmarks::BookmarkNode::MetaInfoMap meta_info;
      meta_info[kImportOverflowKey] = kFlagValue;
      holder = model_->AddFolder(model_->other_node(),
                                 model_->other_node()->children().size(),
                                 u"Imported bookmarks", &meta_info);
      if (!holder) {
        return std::nullopt;
      }
      created->push_back(holder->uuid());
    }
    // A folder per import, so undoing one is one removal however large it is.
    overflow_folder = model_->AddFolder(holder, holder->children().size(),
                                        folder_title, /*meta_info=*/nullptr);
    if (!overflow_folder) {
      return std::nullopt;
    }
    created->push_back(overflow_folder->uuid());
    for (const ImportedItem& item : overflow) {
      if (!MayWriteImportItem() ||
          !model_->AddURL(overflow_folder, overflow_folder->children().size(),
                          item.title, item.url, /*meta_info=*/nullptr)) {
        return std::nullopt;
      }
    }
  }

  std::vector<TraversedBookmarkNode> written;
  if (!CollectSubtreeDepthFirst(import_folder, /*include_root=*/false,
                                /*first_depth=*/0, &written,
                                traversal_node_limit_) ||
      written.size() != visible.size() ||
      (overflow_folder &&
       overflow_folder->children().size() != overflow.size())) {
    return std::nullopt;
  }
  return ImportReceipt{import_folder->uuid(), visible.size(), overflow.size()};
}

bool TangentSavedTabBridge::MayWriteImportItem() {
  if (!fail_import_after_items_) {
    return true;
  }
  if (*fail_import_after_items_ == 0) {
    fail_import_after_items_.reset();
    return false;
  }
  --*fail_import_after_items_;
  return true;
}

void TangentSavedTabBridge::FailNextImportAfterForTesting(size_t items) {
  CHECK_IS_TEST();
  fail_import_after_items_ = items;
}

bool TangentSavedTabBridge::BeginFavoriteTransactionProjectionSuppression() {
  if (!ready() || favorite_projection_suppressed_) {
    return false;
  }
  favorite_projection_suppressed_ = true;
  projection_pending_ = false;
  BeginProjectionSuppression();
  ++g_favorite_projection_suppression_count;
  return true;
}

void TangentSavedTabBridge::EndFavoriteTransactionProjectionSuppression() {
  CHECK(favorite_projection_suppressed_);
  CHECK_GT(g_favorite_projection_suppression_count, 0);
  favorite_projection_suppressed_ = false;
  --g_favorite_projection_suppression_count;
  EndProjectionSuppression();
}

// static
bool TangentSavedTabBridge::IsFavoriteTransactionProjectionSuppressed() {
  return g_favorite_projection_suppression_count > 0;
}

void TangentSavedTabBridge::BookmarkModelChanged() {
  // Funnel for mutations without a scoped override (e.g. remove-all).
  delivery_tab_ids_.reset();
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  NotifyChanged();
}

void TangentSavedTabBridge::BookmarkModelLoaded(bool ids_reassigned) {
  state_ = State::kReady;
  delivery_tab_ids_.reset();
  NormalizeSubtree();
  PruneOpenFolders();
  root_was_valid_ = LookupRoot().state == LookupState::kFound;
  pending_external_transactions_ = 0;
  pending_meta_info_receipts_.clear();
  pending_external_removal_preflights_.clear();
  projection_invalid_ = false;
  NotifyChanged();
}

void TangentSavedTabBridge::PostRecovery() {
  // Let all load observers run first. A subsequent in-memory removal
  // cannot attest to the contents of the file we just opened.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> bridge,
             base::WeakPtr<TangentSavedTabBridge> fresh,
             base::OnceCallback<void(std::string)> opened) {
            if (bridge)
              std::move(opened).Run(
                  fresh && !bridge->projection_invalid_ ? bridge->profile_key_ : "");
          }, weak_factory_.GetWeakPtr(), unchanged_.GetWeakPtr(),
          std::move(opened_)));
}

void TangentSavedTabBridge::BookmarkModelBeingDeleted() {
  unchanged_.InvalidateWeakPtrs();
  // Every external move/removal completion is posted through this factory.
  // Retiring suppression depth while leaving those weak receipts live lets a
  // teardown-racing completion drain an already-retired barrier and CHECK.
  weak_factory_.InvalidateWeakPtrs();
  projection_pending_ = false;
  projection_suppression_depth_ = 0;
  pending_external_transactions_ = 0;
  pending_meta_info_receipts_.clear();
  delivery_tab_ids_.reset();
  if (favorite_projection_suppressed_) {
    favorite_projection_suppressed_ = false;
    CHECK_GT(g_favorite_projection_suppression_count, 0);
    --g_favorite_projection_suppression_count;
  }
  model_observation_.Reset();
  model_ = nullptr;
  prefs_ = nullptr;
  state_ = State::kDestroyed;
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsDestroyed(this);
  }
}

void TangentSavedTabBridge::BookmarkNodeAdded(
    const bookmarks::BookmarkNode* parent,
    size_t index,
    bool added_by_user) {
  if (RefreshRootValidityAndNotify() || !IsInTangentSubtree(parent)) {
    return;
  }
  // Sync-created rows arrive without local Tangent identity; mint it at the
  // observation edge so projections always see a bound row.
  NormalizeNode(parent->children()[index].get());
  NotifyChanged();
}

bool TangentSavedTabBridge::CanRemoveBookmarks(
    const bookmarks::BookmarkNode* parent,
    size_t old_index,
    const bookmarks::BookmarkNode* node,
    const base::Location& location) {
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  if (!externally_initiated || !parent || !node) {
    return true;
  }
  pending_external_removal_preflights_.erase(node->uuid());

  std::vector<std::string> favorite_tab_ids;
  size_t identity_nodes = 0;
  const bool parent_is_favorites =
      LocationOf(parent).kind == BoundaryLocation::Kind::kFavorites;
  if (!CollectRemovedFavoriteTabIds(node, parent_is_favorites, &identity_nodes,
                                    &favorite_tab_ids)) {
    LOG(ERROR) << "tangent-diag: declining external bookmark removal before "
                  "mutation because favorite identity preflight exceeded the "
                  "hostile-input ceiling";
    return false;
  }
  if (favorite_tab_ids.empty()) {
    return true;
  }
  // The favorite identities are read here because the removed subtree is gone
  // by the time BookmarkNodeRemoved runs. No undo receipt is kept: the removal
  // is the authority's write, and the live instances follow it.
  pending_external_removal_preflights_.insert_or_assign(
      node->uuid(),
      PendingExternalRemovalPreflight{node->uuid(), std::move(favorite_tab_ids),
                                      parent->uuid(), old_index});
  // BookmarkModel removal is synchronous. If a later observer vetoes it,
  // BookmarkNodeRemoved never consumes this candidate; retire that stale
  // preflight after the current call stack without disturbing nested removals.
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(
                     [](base::WeakPtr<TangentSavedTabBridge> bridge,
                        base::Uuid removed_node_id) {
                       if (bridge) {
                         bridge->pending_external_removal_preflights_.erase(
                             removed_node_id);
                       }
                     },
                     weak_factory_.GetWeakPtr(), node->uuid()));
  return true;
}

bool TangentSavedTabBridge::CanRemoveAllUserBookmarks(
    const base::Location& location) {
  if (favorite_projection_suppressed_ || bookmark_mutation_in_progress_) {
    return true;
  }
  // BookmarkModel's bulk operation exposes no per-subtree ownership receipt
  // and no postcondition callback that can atomically demote live favorites.
  // Prevention is the only all-or-nothing outcome while any Tangent authority
  // (or a conflicting tagged root) exists.
  return LookupRoot().state == LookupState::kAbsent;
}

void TangentSavedTabBridge::BookmarkNodeRemoved(
    const bookmarks::BookmarkNode* parent,
    size_t old_index,
    const bookmarks::BookmarkNode* node,
    const std::set<GURL>& removed_urls,
    const base::Location& location) {
  delivery_tab_ids_.reset();
  // The detached subtree is still available here. Retire its disclosure
  // before a same-UUID undo or sync add, even under a projection barrier.
  if (prefs_ && node->is_folder() && !prefs_->GetDict(kOpenSavedFolders).empty()) {
    std::vector<TraversedBookmarkNode> removed;
    if (CollectSubtreeDepthFirst(node, true, 0, &removed)) {
      std::vector<std::string> ids;
      for (const auto& item : removed) {
        if (item.node->is_folder() && IsFolderOpen(item.node->uuid()))
          ids.push_back(item.node->uuid().AsLowercaseString());
      }
      WriteOpenFolders(ids, false);
    } else {
      PruneOpenFolders();
    }
  }
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  std::optional<PendingExternalRemovalPreflight> preflight;
  auto pending = pending_external_removal_preflights_.find(node->uuid());
  if (externally_initiated &&
      pending != pending_external_removal_preflights_.end() &&
      pending->second.parent_id == parent->uuid() &&
      pending->second.old_index == old_index) {
    preflight = std::move(pending->second);
  }
  if (pending != pending_external_removal_preflights_.end()) {
    pending_external_removal_preflights_.erase(pending);
  }
  if (preflight && !preflight->favorite_tab_ids.empty()) {
    BeginExternalTransaction();
    // Root validity is itself a projection fact. Update it under the same
    // barrier, but do not let the usual early return skip descendant live
    // reconciliation.
    RefreshRootValidityAndNotify();
    std::vector<workspace::OutsideFavoriteWrite> writes;
    for (std::string& tab_id : preflight->favorite_tab_ids) {
      writes.push_back(workspace::OutsideFavoriteWrite{
          workspace::TabId(std::move(tab_id)), /*favorite=*/false,
          std::nullopt});
    }
    FollowOutsideFavoriteWrites(std::move(writes));
    return;
  }
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (IsInTangentSubtree(parent)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::BookmarkNodeMoved(
    const bookmarks::BookmarkNode* old_parent,
    size_t old_index,
    const bookmarks::BookmarkNode* new_parent,
    size_t new_index) {
  delivery_tab_ids_.reset();
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (new_index >= new_parent->children().size()) {
    return;
  }
  const bookmarks::BookmarkNode* moved =
      new_parent->children()[new_index].get();
  const BoundaryLocation old_location = LocationOf(old_parent);
  const BoundaryLocation new_location = LocationOf(new_parent);
  const bool externally_initiated =
      !favorite_projection_suppressed_ && !bookmark_mutation_in_progress_;
  if (externally_initiated && IsTaggedStructureFolder(moved)) {
    // Space and Favorites folders are found only as direct children of the
    // Tangent root. An external writer moving one anywhere else would drop
    // every row under it from the projection while their live tabs keep
    // their identity, so the move is refused and its receipt replayed.
    const FolderLookup root = LookupRoot();
    if (root.state == LookupState::kFound && old_parent == root.node &&
        new_parent != root.node) {
      BeginExternalTransaction();
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), moved->uuid(),
                         old_parent->uuid(), old_index, new_parent->uuid(),
                         /*committed=*/false));
      return;
    }
  }
  const bool crosses_favorite_boundary =
      old_location.kind != new_location.kind &&
      (old_location.kind == BoundaryLocation::Kind::kFavorites ||
       new_location.kind == BoundaryLocation::Kind::kFavorites) &&
      (old_location.kind == BoundaryLocation::Kind::kSpace ||
       new_location.kind == BoundaryLocation::Kind::kSpace);
  const bool leaves_favorites_for_ordinary_bookmarks =
      old_location.kind == BoundaryLocation::Kind::kFavorites &&
      new_location.kind == BoundaryLocation::Kind::kOutside;
  const bool crosses_space_boundary =
      old_location.kind == BoundaryLocation::Kind::kSpace &&
      new_location.kind == BoundaryLocation::Kind::kSpace &&
      old_location.space_id != new_location.space_id;
  if ((crosses_favorite_boundary || crosses_space_boundary ||
       leaves_favorites_for_ordinary_bookmarks) &&
      externally_initiated) {
    // All overlapping external moves share one observer barrier. A per-move
    // bool lets the first completion expose later transactions' unverified
    // BookmarkModel parents.
    BeginExternalTransaction();
    const base::Uuid saved_id = moved->uuid();
    const base::Uuid old_parent_id = old_parent->uuid();
    const base::Uuid expected_parent_id = new_parent->uuid();
    if (moved->is_folder()) {
      // A folder move is one hostile write spanning an arbitrary subtree.
      // Partial descendant reconciliation would create mixed BookmarkModel /
      // live-host ownership, so reject the whole boundary crossing and replay
      // its exact parent/index receipt under the shared emission barrier.
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), saved_id, old_parent_id,
                         old_index, expected_parent_id, /*committed=*/false));
      return;
    }
    const std::optional<base::Uuid> tab_id = TabUuidOf(moved);
    if (!tab_id) {
      base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
          FROM_HERE,
          base::BindOnce(&TangentSavedTabBridge::CompleteExternalBookmarkMove,
                         weak_factory_.GetWeakPtr(), saved_id, old_parent_id,
                         old_index, expected_parent_id, /*committed=*/false));
      return;
    }
    if (crosses_favorite_boundary || leaves_favorites_for_ordinary_bookmarks) {
      const bool favorite =
          new_location.kind == BoundaryLocation::Kind::kFavorites;
      std::optional<workspace::SpaceId> space_id;
      if (new_location.kind == BoundaryLocation::Kind::kSpace) {
        space_id = workspace::SpaceId(new_location.space_id.AsLowercaseString());
      }
      FollowOutsideFavoriteWrites({workspace::OutsideFavoriteWrite{
          workspace::TabId(tab_id->AsLowercaseString()), favorite,
          std::move(space_id)}});
      return;
    }
    TangentWorkspaceService::GetInstance()->ReconcileExternalSavedRowMove(
        old_location.space_id.AsLowercaseString(),
        new_location.space_id.AsLowercaseString(), tab_id->AsLowercaseString(),
        base::BindOnce(
            [](base::WeakPtr<TangentSavedTabBridge> bridge, base::Uuid saved_id,
               base::Uuid old_parent_id, size_t old_index,
               base::Uuid expected_parent_id,
               workspace::ExternalSavedRowMoveOutcome outcome) {
              base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                  FROM_HERE,
                  base::BindOnce(
                      &TangentSavedTabBridge::CompleteExternalBookmarkMove,
                      bridge, saved_id, old_parent_id, old_index,
                      expected_parent_id,
                      outcome ==
                          workspace::ExternalSavedRowMoveOutcome::kCommitted));
            },
            weak_factory_.GetWeakPtr(), saved_id, old_parent_id, old_index,
            expected_parent_id));
    return;
  }
  if (new_location.kind != BoundaryLocation::Kind::kOutside) {
    NormalizeNode(moved);
  }
  if (IsInTangentSubtree(old_parent) || IsInTangentSubtree(new_parent)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::CompleteExternalBookmarkMove(
    const base::Uuid& saved_id,
    const base::Uuid& old_parent_id,
    size_t old_index,
    const base::Uuid& expected_parent_id,
    bool committed) {
  if (!committed &&
      !RestoreExternalBookmarkMove(saved_id, old_parent_id, old_index,
                                   expected_parent_id)) {
    // A later external writer invalidated this exact undo receipt. That later
    // BookmarkModel state is now the durable authority; fail forward to it
    // when the shared barrier drains instead of blanking unrelated rows until
    // restart.
    LOG(ERROR) << "tangent-diag: external saved-row move rollback failed "
                  "because its receipt is stale; converging to current "
                  "BookmarkModel state "
               << saved_id;
  }
  EndExternalTransaction();
}

void TangentSavedTabBridge::FollowOutsideFavoriteWrites(
    std::vector<workspace::OutsideFavoriteWrite> writes) {
  // The caller opened the external barrier. The completion only closes it: the
  // outcome never restores a bookmark, because the outside write is the
  // authority's state.
  TangentWorkspaceService::GetInstance()->FollowOutsideFavoriteWrites(
      profile_key_, std::move(writes),
      base::BindOnce(
          [](base::WeakPtr<TangentSavedTabBridge> bridge,
             workspace::OutsideFavoriteWriteOutcome outcome) {
            if (outcome ==
                workspace::OutsideFavoriteWriteOutcome::kRecoveredForward) {
              LOG(ERROR) << "tangent-diag: an outside favorite write was "
                            "followed by forward recovery";
            }
            base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
                FROM_HERE,
                base::BindOnce(
                    &TangentSavedTabBridge::CompleteOutsideFavoriteWrite,
                    bridge));
          },
          weak_factory_.GetWeakPtr()));
}

void TangentSavedTabBridge::CompleteOutsideFavoriteWrite() {
  root_was_valid_ = LookupRoot().state == LookupState::kFound;
  EndExternalTransaction();
}

bool TangentSavedTabBridge::CollectRemovedFavoriteTabIds(
    const bookmarks::BookmarkNode* node,
    bool inside_favorites,
    size_t* visited,
    std::vector<std::string>* tab_ids) const {
  if (!node || !visited || !tab_ids) {
    return false;
  }
  struct Pending {
    raw_ptr<const bookmarks::BookmarkNode> node;
    bool inside_favorites = false;
  };
  std::vector<Pending> stack{{node, inside_favorites}};
  while (!stack.empty()) {
    if (*visited >= traversal_node_limit_) {
      LOG(ERROR) << "tangent-diag: favorite identity collection exceeds the "
                 << traversal_node_limit_ << "-node hostile-input ceiling";
      tab_ids->clear();
      return false;
    }
    Pending pending = stack.back();
    stack.pop_back();
    ++*visited;
    std::string favorite_tag;
    const bool now_inside_favorites =
        pending.inside_favorites ||
        (pending.node->is_folder() &&
         pending.node->GetMetaInfo(kFavoritesKey, &favorite_tag) &&
         favorite_tag == kFlagValue);
    if (now_inside_favorites && pending.node->is_url()) {
      const std::optional<base::Uuid> tab_id = TabUuidOf(pending.node);
      if (tab_id) {
        tab_ids->push_back(tab_id->AsLowercaseString());
      }
    }
    for (auto it = pending.node->children().rbegin();
         it != pending.node->children().rend(); ++it) {
      stack.push_back({it->get(), now_inside_favorites});
    }
  }
  return true;
}

void TangentSavedTabBridge::SetTraversalNodeLimitForTesting(size_t limit) {
  CHECK_IS_TEST();
  traversal_node_limit_ = limit;
}

bool TangentSavedTabBridge::RestoreExternalBookmarkMove(
    const base::Uuid& saved_id,
    const base::Uuid& old_parent_id,
    size_t old_index,
    const base::Uuid& expected_parent_id) {
  const bookmarks::BookmarkNode* node = NodeByUuid(saved_id);
  const bookmarks::BookmarkNode* old_parent = NodeByUuid(old_parent_id);
  const bookmarks::BookmarkNode* expected_parent =
      NodeByUuid(expected_parent_id);
  if (!node || !old_parent || !old_parent->is_folder() || !expected_parent ||
      node->parent() != expected_parent ||
      old_index > old_parent->children().size()) {
    return false;
  }
  // Rollback replays the exact observed parent/index receipt and marks the
  // observer feedback internal so it cannot start a second transaction. The
  // external-move barrier already spans this effect and every overlapping
  // receipt.
  base::AutoReset<bool> internal_move(&bookmark_mutation_in_progress_, true);
  model_->Move(node, old_parent, old_index);
  const bool restored =
      node->parent() == old_parent &&
      old_parent->GetIndexOf(node) == std::optional<size_t>(old_index);
  return restored;
}

void TangentSavedTabBridge::BookmarkNodeChanged(
    const bookmarks::BookmarkNode* node) {
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (IsInTangentSubtree(node)) {
    NotifyChanged();
  }
}

void TangentSavedTabBridge::OnWillChangeBookmarkMetaInfo(
    const bookmarks::BookmarkNode* node) {
  if (bookmark_mutation_in_progress_ || !node || !node->is_url() ||
      !IsInTangentSubtree(node)) {
    return;
  }
  PendingMetaInfoReceipt receipt;
  std::string old_tab_uuid;
  if (node->GetMetaInfo(kTabUuidKey, &old_tab_uuid)) {
    receipt.old_tab_uuid = std::move(old_tab_uuid);
  }
  receipt.was_favorite =
      LocationOf(node).kind == BoundaryLocation::Kind::kFavorites;
  pending_meta_info_receipts_[node->uuid()] = std::move(receipt);
}

void TangentSavedTabBridge::BookmarkMetaInfoChanged(
    const bookmarks::BookmarkNode* node) {
  if (RefreshRootValidityAndNotify()) {
    return;
  }
  if (!node || !IsInTangentSubtree(node)) {
    return;
  }
  if (delivery_tab_ids_ && node->is_url()) {
    if (const std::optional<base::Uuid> tab_id = TabUuidOf(node)) {
      delivery_tab_ids_->insert(tab_id->AsLowercaseString());
    }
  }
  if (bookmark_mutation_in_progress_ || !node->is_url()) {
    NotifyChanged();
    return;
  }
  // Meta-info writes are an identity ingress just like node addition and
  // subtree moves. Deconflict the externally supplied value before the
  // favorite reconciliation receipt or any projection observes it.
  NormalizeNode(node);
  auto pending = pending_meta_info_receipts_.find(node->uuid());
  if (pending == pending_meta_info_receipts_.end()) {
    NotifyChanged();
    return;
  }
  PendingMetaInfoReceipt receipt = std::move(pending->second);
  pending_meta_info_receipts_.erase(pending);

  std::string current_tab_uuid;
  std::optional<std::string> expected_tab_uuid;
  if (node->GetMetaInfo(kTabUuidKey, &current_tab_uuid)) {
    expected_tab_uuid = current_tab_uuid;
  }
  if (!receipt.was_favorite || !receipt.old_tab_uuid ||
      *receipt.old_tab_uuid == expected_tab_uuid.value_or(std::string()) ||
      !base::Uuid::ParseLowercase(*receipt.old_tab_uuid).is_valid()) {
    NotifyChanged();
    return;
  }

  BeginExternalTransaction();
  base::Uuid old_tab_id = base::Uuid::ParseLowercase(*receipt.old_tab_uuid);
  // A hostile removal/invalid replacement still has to leave a valid unloaded
  // row identity after the old live favorite is demoted. Mint under the same
  // emission barrier before the transaction enters the workspace gateway.
  if (!expected_tab_uuid ||
      !base::Uuid::ParseLowercase(*expected_tab_uuid).is_valid()) {
    expected_tab_uuid = base::Uuid::GenerateRandomV4().AsLowercaseString();
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    model_->SetNodeMetaInfo(node, kTabUuidKey, *expected_tab_uuid);
  }
  FollowOutsideFavoriteWrites({workspace::OutsideFavoriteWrite{
      workspace::TabId(old_tab_id.AsLowercaseString()), /*favorite=*/false,
      std::nullopt}});
}

void TangentSavedTabBridge::CompleteExternalFavoriteIdentityChange(
    base::Uuid node_id,
    std::string old_tab_uuid,
    std::optional<std::string> expected_tab_uuid,
    bool committed) {
  if (!committed && !RestoreExternalFavoriteIdentityChange(
          node_id, old_tab_uuid, expected_tab_uuid)) {
    LOG(ERROR) << "tangent-diag: external favorite identity rollback failed "
                  "because its exact metadata receipt is stale "
               << node_id;
  }
  EndExternalTransaction();
}

bool TangentSavedTabBridge::RestoreExternalFavoriteIdentityChange(
    const base::Uuid& node_id,
    const std::string& old_tab_uuid,
    const std::optional<std::string>& expected_tab_uuid) {
  const bookmarks::BookmarkNode* node = NodeByUuid(node_id);
  if (!node || !node->is_url()) {
    return false;
  }
  std::string current;
  const std::optional<std::string> current_tab_uuid =
      node->GetMetaInfo(kTabUuidKey, &current)
          ? std::optional<std::string>(current)
          : std::nullopt;
  if (current_tab_uuid != expected_tab_uuid) {
    return false;
  }
  base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
  model_->SetNodeMetaInfo(node, kTabUuidKey, old_tab_uuid);
  std::string restored;
  return node->GetMetaInfo(kTabUuidKey, &restored) && restored == old_tab_uuid;
}

void TangentSavedTabBridge::BookmarkNodeFaviconChanged(
    const bookmarks::BookmarkNode* node) {
  // Saved-row favicons ride the favicon controller, not bookmark icons.
}

void TangentSavedTabBridge::ExtensiveBookmarkChangesEnded() {
  delivery_tab_ids_.reset();
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupTaggedChild(
    const bookmarks::BookmarkNode* parent,
    const std::string& key,
    const std::string& value) const {
  FolderLookup result;
  if (!parent) {
    return result;
  }
  for (const auto& child : parent->children()) {
    std::string tag;
    if (!child->is_folder() || !child->GetMetaInfo(key, &tag) || tag != value) {
      continue;
    }
    // Duplicate tagged folders are corrupt input. Fail closed instead of
    // choosing by child order.
    if (result.state == LookupState::kFound) {
      return FolderLookup{LookupState::kConflict, nullptr};
    }
    result.state = LookupState::kFound;
    result.node = child.get();
  }
  return result;
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupRoot() const {
  if (!ready() || !model_) {
    return {};
  }
  return LookupTaggedChild(model_->other_node(), kRootKey, kFlagValue);
}

bool TangentSavedTabBridge::RefreshRootValidityAndNotify() {
  if (!ready()) {
    return false;
  }
  const FolderLookup root = LookupRoot();
  const bool valid = root.state == LookupState::kFound;
  if (valid == root_was_valid_) {
    return false;
  }
  root_was_valid_ = valid;
  delivery_tab_ids_.reset();
  projection_invalid_ = !valid || pending_external_transactions_ > 0;
  if (!valid) {
    LOG(ERROR) << "tangent-diag: tagged Tangent bookmark root was removed, "
                  "moved, or corrupted; publishing empty saved projection";
  } else {
    VLOG(1) << "tangent-diag: tagged Tangent bookmark root restored; "
               "republishing saved projection";
  }
  NotifyChanged();
  return true;
}

TangentSavedTabBridge::FolderLookup
TangentSavedTabBridge::LookupFavoritesFolder() const {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return root;
  }
  return LookupTaggedChild(root.node, kFavoritesKey, kFlagValue);
}

TangentSavedTabBridge::FolderLookup TangentSavedTabBridge::LookupSpaceFolder(
    const base::Uuid& space_id) const {
  if (!space_id.is_valid()) {
    return {};
  }
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return root;
  }
  return LookupTaggedChild(root.node, kSpaceUuidKey,
                           space_id.AsLowercaseString());
}

void TangentSavedTabBridge::EnsureSyncFolder(
    const std::optional<base::Uuid>& space, const std::string& title) {
  if (!ready() || IsFavoriteTransactionProjectionSuppressed())
    return;
  if (space)
    EnsureSpaceFolder(*space, title);
  else
    EnsureFavoritesFolder();
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureRoot() {
  FolderLookup lookup = LookupRoot();
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  if (!ready() || !model_) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kRootKey] = kFlagValue;
  return model_->AddFolder(model_->other_node(),
                           model_->other_node()->children().size(), u"Tangent",
                           &meta_info);
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureFavoritesFolder() {
  FolderLookup lookup = LookupFavoritesFolder();
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  const bookmarks::BookmarkNode* root = EnsureRoot();
  if (!root) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kFavoritesKey] = kFlagValue;
  // Keep Favorites first for the human-readable chrome://bookmarks view;
  // authority order lives inside the folder, not among siblings.
  return model_->AddFolder(root, 0, u"Favorites", &meta_info);
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::EnsureSpaceFolder(
    const base::Uuid& space_id,
    const std::string& space_name) {
  if (!space_id.is_valid()) {
    return nullptr;
  }
  FolderLookup lookup = LookupSpaceFolder(space_id);
  if (lookup.state == LookupState::kConflict) {
    return nullptr;
  }
  if (lookup.state == LookupState::kFound) {
    return lookup.node;
  }
  const bookmarks::BookmarkNode* root = EnsureRoot();
  if (!root) {
    return nullptr;
  }
  bookmarks::BookmarkNode::MetaInfoMap meta_info;
  meta_info[kSpaceUuidKey] = space_id.AsLowercaseString();
  const std::u16string title = base::UTF8ToUTF16(
      space_name.empty() ? space_id.AsLowercaseString() : space_name);
  return model_->AddFolder(root, root->children().size(), title, &meta_info);
}

bool TangentSavedTabBridge::IsInTangentSubtree(
    const bookmarks::BookmarkNode* node) const {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return false;
  }
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    if (current == root.node) {
      return true;
    }
  }
  return false;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeForSavedId(
    const base::Uuid& space_id,
    const base::Uuid& saved_id,
    bool* is_favorite) const {
  if (!ready() || !saved_id.is_valid() || !model_) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      saved_id, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        saved_id,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node || !node->is_url()) {
    return nullptr;
  }
  // Scope: the given space's folder subtree, or the profile's Favorites
  // folder (a favorite resolves from any of the profile's spaces).
  FolderLookup favorites = LookupFavoritesFolder();
  if (favorites.state == LookupState::kFound) {
    for (const bookmarks::BookmarkNode* current = node; current;
         current = current->parent()) {
      if (current == favorites.node) {
        *is_favorite = true;
        return node;
      }
    }
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  if (space.state == LookupState::kFound) {
    for (const bookmarks::BookmarkNode* current = node; current;
         current = current->parent()) {
      if (current == space.node) {
        *is_favorite = false;
        return node;
      }
    }
  }
  return nullptr;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeInSpaceTree(
    const base::Uuid& space_id,
    const base::Uuid& uuid) const {
  if (!ready() || !uuid.is_valid() || !model_) {
    return nullptr;
  }
  FolderLookup space = LookupSpaceFolder(space_id);
  if (space.state != LookupState::kFound) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  if (!node) {
    node = model_->GetNodeByUuid(
        uuid,
        bookmarks::BookmarkModel::NodeTypeForUuidLookup::kLocalOrSyncableNodes);
  }
  if (!node || node == space.node) {
    return nullptr;
  }
  for (const bookmarks::BookmarkNode* current = node; current;
       current = current->parent()) {
    if (current == space.node) {
      return node;
    }
  }
  return nullptr;
}

const bookmarks::BookmarkNode* TangentSavedTabBridge::NodeByUuid(
    const base::Uuid& uuid) const {
  if (!ready() || !uuid.is_valid() || !model_) {
    return nullptr;
  }
  const bookmarks::BookmarkNode* node = model_->GetNodeByUuid(
      uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::kAccountNodes);
  return node ? node
              : model_->GetNodeByUuid(
                    uuid, bookmarks::BookmarkModel::NodeTypeForUuidLookup::
                              kLocalOrSyncableNodes);
}

// static
TangentSavedTabBridge::Row TangentSavedTabBridge::MakeRow(
    const bookmarks::BookmarkNode* node,
    bool is_favorite) {
  Row row;
  row.saved_id = node->uuid();
  row.is_folder = node->is_folder();
  if (!row.is_folder) {
    row.tab_id = TabUuidOf(node).value_or(base::Uuid());
    row.url = node->url();
  }
  node->GetMetaInfo(kIconKey, &row.icon);
  if (row.is_folder) {
    if (const auto shape = SavedSplitShapeOf(node)) {
      row.split_layout = shape->first;
      row.split_ratio = shape->second;
    }
  }
  row.title = node->GetTitle();
  row.is_favorite = is_favorite;
  return row;
}

bool TangentSavedTabBridge::AppendRowsDepthFirst(
    const bookmarks::BookmarkNode* folder,
    bool is_favorite,
    bool emit_folders,
    int depth,
    std::vector<Row>* rows) const {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false, depth,
                                &nodes)) {
    return false;
  }
  for (const TraversedBookmarkNode& pending : nodes) {
    if (pending.node->is_url()) {
      Row row = MakeRow(pending.node, is_favorite);
      row.depth = emit_folders ? pending.depth : 0;
      rows->push_back(std::move(row));
    } else if (pending.node->is_folder()) {
      if (emit_folders) {
        Row row = MakeRow(pending.node, is_favorite);
        row.depth = pending.depth;
        rows->push_back(std::move(row));
      }
    }
  }
  return true;
}

bool TangentSavedTabBridge::CollectTabIdMatches(
    const bookmarks::BookmarkNode* folder,
    const base::Uuid& tab_id,
    bool is_favorite,
    std::vector<std::pair<const bookmarks::BookmarkNode*, bool>>* matches)
    const {
  std::vector<TraversedBookmarkNode> nodes;
  if (!CollectSubtreeDepthFirst(folder, /*include_root=*/false,
                                /*first_depth=*/0, &nodes)) {
    return false;
  }
  tab_id_nodes_read_ += nodes.size();
  for (const TraversedBookmarkNode& pending : nodes) {
    if (pending.node->is_url()) {
      if (TabUuidOf(pending.node) == std::optional<base::Uuid>(tab_id)) {
        matches->emplace_back(pending.node, is_favorite);
      }
    }
  }
  return true;
}

void TangentSavedTabBridge::NormalizeSubtree() {
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return;
  }
  NormalizeNode(root.node);
}

void TangentSavedTabBridge::NormalizeNode(const bookmarks::BookmarkNode* node) {
  if (!ready() || !model_ || !node) {
    return;
  }
  FolderLookup root = LookupRoot();
  if (root.state != LookupState::kFound) {
    return;
  }
  std::vector<TraversedBookmarkNode> nodes;
  std::optional<std::set<std::string>> known =
      std::exchange(delivery_tab_ids_, std::nullopt);
  if (known) {
    const bool complete = CollectSubtreeDepthFirst(node, /*include_root=*/true,
                                                   /*first_depth=*/0, &nodes);
    tab_id_nodes_read_ += nodes.size();
    if (!complete ||
        std::ranges::any_of(nodes, [&](const TraversedBookmarkNode& pending) {
          const std::optional<base::Uuid> tab_id =
              pending.node->is_url() ? TabUuidOf(pending.node) : std::nullopt;
          return tab_id && known->contains(tab_id->AsLowercaseString());
        })) {
      known.reset();
    }
  }

  std::set<std::string> claimed;
  auto incoming_begin = nodes.begin();
  auto incoming_end = nodes.end();
  if (known) {
    claimed = std::move(*known);
  } else {
    if (!CollectSubtreeDepthFirst(root.node, /*include_root=*/true,
                                  /*first_depth=*/0, &nodes)) {
      LOG(ERROR) << "tangent-diag: saved bookmark normalization rejected "
                    "before mutation because the profile tree exceeds its work "
                    "ceiling";
      return;
    }
    tab_id_nodes_read_ += nodes.size();

    incoming_begin = std::find_if(
        nodes.begin(), nodes.end(),
        [node](const TraversedBookmarkNode& pending) {
          return pending.node == node;
        });
    if (incoming_begin == nodes.end()) {
      return;
    }
    incoming_end = std::next(incoming_begin);
    while (incoming_end != nodes.end() &&
           incoming_end->depth > incoming_begin->depth) {
      ++incoming_end;
    }

    auto collect_existing = [&claimed](auto begin, auto end) {
      for (auto it = begin; it != end; ++it) {
        if (!it->node->is_url()) {
          continue;
        }
        const std::optional<base::Uuid> tab_id = TabUuidOf(it->node);
        if (tab_id) {
          claimed.insert(tab_id->AsLowercaseString());
        }
      }
    };
    collect_existing(nodes.begin(), incoming_begin);
    collect_existing(incoming_end, nodes.end());
  }

  std::vector<std::pair<const bookmarks::BookmarkNode*, std::string>>
      replacements;
  for (auto it = incoming_begin; it != incoming_end; ++it) {
    if (!it->node->is_url()) {
      continue;
    }
    const std::optional<base::Uuid> tab_id = TabUuidOf(it->node);
    if (tab_id && claimed.insert(tab_id->AsLowercaseString()).second) {
      continue;
    }
    std::string replacement;
    do {
      replacement = base::Uuid::GenerateRandomV4().AsLowercaseString();
    } while (!claimed.insert(replacement).second);
    replacements.emplace_back(it->node, std::move(replacement));
  }
  if (model_->IsDoingExtensiveChanges()) {
    delivery_tab_ids_ = std::move(claimed);
  }
  if (replacements.empty()) {
    return;
  }

  // BookmarkModel observers are synchronous. Hold one emission barrier while
  // replacing every hostile identity so no observer can see a partially
  // normalized subtree.
  BeginProjectionSuppression();
  {
    base::AutoReset<bool> internal_meta(&bookmark_mutation_in_progress_, true);
    for (const auto& [replacement_node, replacement] : replacements) {
      model_->SetNodeMetaInfo(replacement_node, kTabUuidKey, replacement);
      std::string actual;
      if (!replacement_node->GetMetaInfo(kTabUuidKey, &actual) ||
          actual != replacement) {
        projection_invalid_ = true;
        LOG(ERROR) << "tangent-diag: failed to verify saved-tab identity "
                      "normalization";
      }
    }
  }
  EndProjectionSuppression();
}

void TangentSavedTabBridge::BeginExternalTransaction() {
  unchanged_.InvalidateWeakPtrs();
  if (pending_external_transactions_++ == 0) {
    BeginProjectionSuppression();
  }
  projection_invalid_ = true;
}

void TangentSavedTabBridge::EndExternalTransaction() {
  CHECK_GT(pending_external_transactions_, 0u);
  --pending_external_transactions_;
  projection_invalid_ = !root_was_valid_ || pending_external_transactions_ > 0;
  NotifyChanged();
  if (pending_external_transactions_ == 0) {
    EndProjectionSuppression();
  }
}

void TangentSavedTabBridge::BeginProjectionSuppression() {
  ++projection_suppression_depth_;
}

void TangentSavedTabBridge::EndProjectionSuppression() {
  CHECK_GT(projection_suppression_depth_, 0);
  --projection_suppression_depth_;
  if (projection_suppression_depth_ == 0 && projection_pending_) {
    projection_pending_ = false;
    NotifyChanged();
  }
}

void TangentSavedTabBridge::NotifyChanged() {
  unchanged_.InvalidateWeakPtrs();
  if (ready() && opened_)
    PostRecovery();
  if (!ready()) {
    return;
  }
  if (projection_suppression_depth_ > 0) {
    projection_pending_ = true;
    return;
  }
  for (Observer& observer : observers_) {
    observer.OnTangentSavedTabsChanged(this);
  }
}

}  // namespace tangent
