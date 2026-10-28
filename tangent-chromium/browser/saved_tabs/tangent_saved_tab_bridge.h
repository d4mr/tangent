// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_
#define TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_

#include <map>
#include <optional>
#include <string>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/observer_list.h"
#include "base/scoped_observation.h"
#include "base/supports_user_data.h"
#include "base/time/time.h"
#include "base/types/strong_alias.h"
#include "base/uuid.h"
#include "components/bookmarks/browser/base_bookmark_model_observer.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "url/gurl.h"

class Profile;

namespace tangent {

// The one profile-scoped seam between Tangent's workspace and Chromium's
// BookmarkModel (docs/tab-model.md). The saved layer is a hidden per-profile
// subtree:
//
//   other_node
//   └── "Tangent" root folder            meta_info: tangent.root = "1"
//       ├── "Favorites" folder           meta_info: tangent.favorites = "1"
//       │   └── rows (profile-wide favorites; child order = THE order)
//       └── one folder per space         meta_info: tangent.space_uuid
//           └── rows and nested user folders
//
// A row is a URL BookmarkNode. Its durable saved id is the node's uuid()
// (stable, synced). `tangent.tab_uuid` node meta_info (stock, synced API)
// binds the live materialization. Favorite membership IS membership in the
// Favorites folder; favorite order IS that folder's child order — there is
// no separate favorite bit anywhere.
//
// This bridge observes the profile's BookmarkModel exactly once per Profile.
// Views observe this bridge only for invalidation; they never cache saved
// state. Before Ready, missing folders mean "not loaded": the bridge never
// creates, deletes, repairs, or repoints anything. Folders are created
// lazily on first write. Duplicate tagged folders (or duplicate tab_uuid
// bindings) are corrupt input and fail closed.
class TangentSavedTabBridge final
    : public base::SupportsUserData::Data,
      public bookmarks::BaseBookmarkModelObserver {
 public:
  enum class State { kLoading, kReady, kDestroyed };

  class Observer : public base::CheckedObserver {
   public:
    virtual void OnTangentSavedTabsChanged(TangentSavedTabBridge* bridge) = 0;
    virtual void OnTangentSavedTabsDestroyed(TangentSavedTabBridge* bridge) = 0;
  };

  // A pure-value projection of one saved row. Views and serializers re-read
  // rows on every invalidation; they never retain BookmarkNode pointers.
  struct Row {
    // BookmarkNode::uuid() — the durable saved id (for a folder row, the
    // folder node's uuid).
    base::Uuid saved_id;
    // `tangent.tab_uuid` meta_info — the durable Tangent tab identity while
    // unloaded. Invalid only for a just-synced row NormalizeSubtree has not
    // yet reached, and always invalid for folder rows.
    base::Uuid tab_id;
    GURL url;
    std::u16string title;
    // The row lives in the profile's Favorites folder.
    bool is_favorite = false;
    // The row is a user FOLDER inside the space folder. Space walks emit
    // folder rows depth-first (a folder immediately precedes its subtree);
    // the Favorites walk never emits them.
    bool is_folder = false;
    // Nesting depth within the walked space folder (0 = direct child).
    int depth = 0;
    // `tangent.icon` for folder rows. Same grammar as spaces: emoji or a
    // namespaced vector id such as `phosphor:folder`.
    std::string icon;
  };

  // Where a row lands among its destination parent's children: in front of the
  // sibling this names; a nullopt anchor appends. Every positional mutator
  // below takes one and resolves it against the model when it runs, failing
  // closed when the anchor is not a child of that parent. A raw index came from
  // the window's projection and meant whatever row occupied it by execution
  // time, so a stale drop landed somewhere the user never pointed.
  using InsertBefore = base::StrongAlias<class InsertBeforeTag, base::Uuid>;

  struct FolderInfo {
    std::u16string title;
    std::string icon;
    // All descendants, including nested folders, but not this folder itself.
    size_t descendant_count = 0;
  };

  struct SpaceMoveReceipt {
    base::Uuid saved_id;
    base::Uuid source_parent_id;
    base::Uuid target_parent_id;
    size_t source_index = 0;
    size_t target_index = 0;
    bool target_folder_created = false;
  };

  static TangentSavedTabBridge* GetForProfile(Profile* profile);

  TangentSavedTabBridge(const TangentSavedTabBridge&) = delete;
  TangentSavedTabBridge& operator=(const TangentSavedTabBridge&) = delete;
  ~TangentSavedTabBridge() override;

  State state() const { return state_; }
  bool ready() const { return state_ == State::kReady; }

  void AddObserver(Observer* observer);
  void RemoveObserver(Observer* observer);

  // The space folder's node uuid, for durable references to the backing
  // container. Absent when the space has no folder yet (no saved rows) or on
  // duplicate-folder conflict.
  std::optional<base::Uuid> SpaceFolderUuid(const base::Uuid& space_id) const;

  // The committed space folder's rows, depth-first and FLAT, folder rows
  // included (`is_folder` + `depth` encode the tree given the order). Empty
  // on absence or conflict.
  std::vector<Row> RowsForSpace(const base::Uuid& space_id) const;

  // The profile's favorites in authority order (the Favorites folder walk).
  std::vector<Row> FavoriteRows() const;

  // Resolves a row by durable saved id, scoped to the given space's folder
  // plus the profile's Favorites folder (a favorite resolves from any space
  // of its profile).
  std::optional<Row> RowForSavedId(const base::Uuid& space_id,
                                   const base::Uuid& saved_id) const;
  // Transaction-only authority lookup. Unlike the projection read above,
  // this remains available while an external BookmarkModel move is awaiting
  // checked live-state completion or exact durable rollback.
  std::optional<Row> RowForSavedIdForMutation(const base::Uuid& space_id,
                                              const base::Uuid& saved_id) const;

  // Single command-resolution seam. Returns the authoritative BookmarkModel
  // node only when `saved_id` resolves uniquely inside this exact space tree
  // (or this profile's Favorites folder). Callers must not retain the pointer
  // across tasks or model mutations.
  const bookmarks::BookmarkNode* ResolveNodeForCommand(
      const base::Uuid& space_id,
      const base::Uuid& saved_id) const;

  // Resolves the row bound to a durable tab id: the space folder subtree
  // plus the Favorites folder. Duplicate bindings fail closed.
  std::optional<Row> RowForTabId(const base::Uuid& space_id,
                                 const base::Uuid& tab_id) const;

  // Appends (or inserts in front of `before`, a direct child of the space
  // folder) a row in the space's folder, minting the root/space folders on
  // first write. An existing binding of `tab_id`
  // in this space or in Favorites is returned idempotently; a binding in
  // another space fails (identity is never rewritten). Returns the new
  // row's durable saved id.
  std::optional<base::Uuid> AddRow(const base::Uuid& space_id,
                                   const std::string& space_name,
                                   const GURL& url,
                                   const std::u16string& title,
                                   std::optional<InsertBefore> before,
                                   const base::Uuid& tab_id);

  // DEMOTE a loaded favorite: mint a fresh `tangent.tab_uuid` on the row so it
  // stops naming the live instance, then run the workspace demotion
  // transaction that moves that instance out of the favorites host and into a
  // space as an ordinary tab. The row keeps its place in the favorites grid;
  // the tab keeps its WebContents, history and scroll. Clicking the tile
  // afterwards opens a fresh instance, because the row now names a different
  // (unloaded) identity.
  //
  // This is NOT removal and NOT unfavoriting: `SetFavorite(false)` moves the
  // durable row out of Favorites, which is the opposite of what a demotion
  // wants. The transaction it enters is the same one a hostile external row
  // deletion enters, because it is the same transition.
  // Takes only the tab identity: favorites are profile-wide, so the caller
  // has no space to name and the row lookup belongs here.
  bool DemoteFavoriteInstance(const base::Uuid& tab_id);

  // Favorite = the row lives in the Favorites folder. Favoriting MOVES the node
  // into Favorites (profile-wide promotion); unfavoriting moves it into the
  // CURRENT space's folder (`space_id`, created lazily). Both are single
  // BookmarkModel::Move calls — atomic, observed, synced.
  bool SetFavorite(const base::Uuid& space_id,
                   const std::string& space_name,
                   const base::Uuid& saved_id,
                   bool favorite);

  // Both mutators return true only when the model shows their effect; a
  // disturbed SetFavorite move is replayed before reporting failure.
  bool RemoveRow(const base::Uuid& space_id, const base::Uuid& saved_id);

  // Space deletion owns the space's folder (docs/tab-model.md, invariant 10).
  // The preflight is true when the bridge is Ready and the tagged folder is
  // absent or unique; a successful preflight makes the removal, run in the same
  // task, infallible. Absent is success: a space that never saved a row has no
  // folder.
  bool CanRemoveSpaceFolder(const base::Uuid& space_id) const;
  bool RemoveSpaceFolder(const base::Uuid& space_id);

  // A profile rebind moves the space's folder to the rebound profile's
  // bridge (docs/tab-model.md, "Profile binding and lifetime"). The
  // preflight is true when both bridges are Ready, this folder is absent or
  // unique (so the later RemoveSpaceFolder is infallible), `target`'s root is
  // not conflicted, `target` holds no folder for the space, and no node of
  // this folder's subtree has a UUID `target`'s model already holds.
  bool CanCopySpaceFolderTo(const TangentSavedTabBridge& target,
                            const base::Uuid& space_id) const;
  // Copies the folder subtree under `target`'s root, keeping titles, URLs,
  // order, creation times, node UUIDs and meta_info (so rows keep their
  // TabIds). Both counts are read back from the two models; an absent folder
  // copies nothing and counts zero. Nullopt when the preflight fails. The
  // source is untouched; `target.RemoveSpaceFolder` undoes the copy.
  struct SpaceFolderCopyCounts {
    size_t source_nodes = 0;
    size_t copied_nodes = 0;
  };
  std::optional<SpaceFolderCopyCounts> CopySpaceFolderTo(
      TangentSavedTabBridge& target,
      const base::Uuid& space_id) const;

  // Reorder within the profile's Favorites folder — the ONE favorites-order
  // authority. The row lands in front of `before` (another favorite), or
  // last. No-op success when the row is already there; false when the row
  // or the anchor isn't a favorite, or the model does not read back the
  // requested order.
  bool ReorderFavorite(const base::Uuid& saved_id,
                       std::optional<InsertBefore> before);

  // Creates a user folder at the END of the space's folder (minting the
  // root/space folders on first write). Returns the new folder node's uuid —
  // the id its projection row will carry.
  std::optional<base::Uuid> CreateFolder(const base::Uuid& space_id,
                                         const std::string& space_name,
                                         const std::u16string& name);

  // The sole BookmarkModel title gateway for a user folder or saved URL row
  // inside a space tree. `expect_folder` makes a stale/mismatched command
  // fail closed; the space folder itself never resolves through this method.
  bool RenameNode(const base::Uuid& space_id,
                  const base::Uuid& saved_id,
                  const std::u16string& name,
                  bool expect_folder);

  // Resolves a user folder inside the space tree and returns menu/picker
  // projection data. The space folder itself never resolves.
  std::optional<FolderInfo> GetFolderInfo(const base::Uuid& space_id,
                                          const base::Uuid& folder_id) const;

  // Writes BookmarkNode meta_info `tangent.icon` (empty removes it).
  bool SetFolderIcon(const base::Uuid& space_id,
                     const base::Uuid& folder_id,
                     const std::string& icon);

  // Non-destructive delete: under one grouped BookmarkModel transaction,
  // promote direct children in order at the folder's former parent index,
  // then remove the empty folder. Observer projection invalidations coalesce.
  bool DeleteFolderPromotingChildren(const base::Uuid& space_id,
                                     const base::Uuid& folder_id);

  // Destructive variant used only after the viewport-native confirmation.
  bool DeleteFolderWithContents(const base::Uuid& space_id,
                                const base::Uuid& folder_id);

  // Moves a row (or user folder) within the space's tree: into `folder_id`
  // (nullopt/invalid = the space folder root), in front of `before` among
  // the target's children (nullopt = append; an anchor that is the row
  // itself or its next sibling is a clean no-op). Fails closed on cycles (a
  // folder into its own subtree), on an anchor outside the target, and on
  // rows outside the space tree — favorites move through SetFavorite, never
  // through this.
  bool MoveRow(const base::Uuid& space_id,
               const base::Uuid& saved_id,
               const std::optional<base::Uuid>& folder_id,
               std::optional<InsertBefore> before);
  // One BookmarkModel effect for favorite → saved folder. Both the favorite
  // source and requested destination are validated before the node moves.
  bool MoveFavoriteToFolder(const base::Uuid& space_id,
                            const base::Uuid& saved_id,
                            const std::optional<base::Uuid>& folder_id,
                            std::optional<InsertBefore> before);

  // Extension tabs.move is a Tangent-authored cross-authority transaction,
  // unlike BookmarkNodeMoved reconciliation where the durable move happened
  // first. This gateway moves a non-favorite row between space roots while
  // suppressing observer re-entry and returns the exact old parent/index.
  std::optional<SpaceMoveReceipt> MoveRowBetweenSpaces(
      const base::Uuid& source_space_id,
      const base::Uuid& target_space_id,
      const std::string& target_space_name,
      const base::Uuid& saved_id,
      std::optional<size_t> index);
  bool UndoRowBetweenSpaces(const SpaceMoveReceipt& receipt);

  // Unload transaction bookkeeping. Membership already encodes favorite
  // state, so CommitUnload writes nothing; the map exists so a canceled
  // beforeunload and an actual model removal remain distinguishable
  // transaction outcomes.
  bool BeginUnload(const base::Uuid& space_id,
                   const base::Uuid& saved_id,
                   const base::Uuid& tab_id);
  void CommitUnload(const base::Uuid& tab_id);
  void CancelUnload(const base::Uuid& tab_id);

  // Phase-4 transaction-internal projection barrier. This coalesces
  // BookmarkModel observer invalidations until the coordinator has moved the
  // live TabModel, committed folder membership, re-recorded displayed host
  // kind, and published its final WorkspaceSnapshot. It is deliberately not
  // a favorite authority; membership remains folder ownership.
  bool BeginFavoriteTransactionProjectionSuppression();
  void EndFavoriteTransactionProjectionSuppression();
  static bool IsFavoriteTransactionProjectionSuppressed();
  // Narrows the production hostile-input ceiling in tests so boundary
  // behavior is exercised with a small real BookmarkModel subtree.
  void SetTraversalNodeLimitForTesting(size_t limit);

  // bookmarks::BaseBookmarkModelObserver:
  void BookmarkModelChanged() override;
  void BookmarkModelLoaded(bool ids_reassigned) override;
  void BookmarkModelBeingDeleted() override;
  void BookmarkNodeAdded(const bookmarks::BookmarkNode* parent,
                         size_t index,
                         bool added_by_user) override;
  bool CanRemoveBookmarks(const bookmarks::BookmarkNode* parent,
                          size_t old_index,
                          const bookmarks::BookmarkNode* node,
                          const base::Location& location) override;
  bool CanRemoveAllUserBookmarks(const base::Location& location) override;
  void BookmarkNodeRemoved(const bookmarks::BookmarkNode* parent,
                           size_t old_index,
                           const bookmarks::BookmarkNode* node,
                           const std::set<GURL>& removed_urls,
                           const base::Location& location) override;
  void BookmarkNodeMoved(const bookmarks::BookmarkNode* old_parent,
                         size_t old_index,
                         const bookmarks::BookmarkNode* new_parent,
                         size_t new_index) override;
  void BookmarkNodeChanged(const bookmarks::BookmarkNode* node) override;
  void OnWillChangeBookmarkMetaInfo(
      const bookmarks::BookmarkNode* node) override;
  void BookmarkMetaInfoChanged(const bookmarks::BookmarkNode* node) override;
  void BookmarkNodeFaviconChanged(const bookmarks::BookmarkNode* node) override;

 private:
  enum class LookupState { kAbsent, kFound, kConflict };
  struct FolderLookup {
    LookupState state = LookupState::kAbsent;
    raw_ptr<const bookmarks::BookmarkNode> node = nullptr;
  };

  explicit TangentSavedTabBridge(Profile* profile);

  // Fail-closed tagged-folder resolution. A duplicate tagged folder is
  // corrupt input: reads return nothing and writes refuse rather than
  // choosing by child order.
  FolderLookup LookupTaggedChild(const bookmarks::BookmarkNode* parent,
                                 const std::string& key,
                                 const std::string& value) const;
  FolderLookup LookupRoot() const;
  FolderLookup LookupFavoritesFolder() const;
  FolderLookup LookupSpaceFolder(const base::Uuid& space_id) const;
  bool RefreshRootValidityAndNotify();

  // Lazy creation on first write. Conflict → nullptr (never mint a second
  // tagged folder next to a corrupt pair).
  const bookmarks::BookmarkNode* EnsureRoot();
  const bookmarks::BookmarkNode* EnsureFavoritesFolder();
  const bookmarks::BookmarkNode* EnsureSpaceFolder(
      const base::Uuid& space_id,
      const std::string& space_name);

  bool IsInTangentSubtree(const bookmarks::BookmarkNode* node) const;
  const bookmarks::BookmarkNode* NodeForSavedId(const base::Uuid& space_id,
                                                const base::Uuid& saved_id,
                                                bool* is_favorite) const;
  // The insert-before index `before` names among `parent`'s children right
  // now: the child count for an append, nullopt when the anchor is not a
  // direct child of `parent`.
  static std::optional<size_t> InsertionIndex(
      const bookmarks::BookmarkNode* parent,
      const std::optional<InsertBefore>& before);
  // Resolves `uuid` to a node (URL row or user folder) inside the space's
  // folder subtree — the space folder itself never resolves. Null otherwise.
  const bookmarks::BookmarkNode* NodeInSpaceTree(const base::Uuid& space_id,
                                                 const base::Uuid& uuid) const;
  const bookmarks::BookmarkNode* NodeByUuid(const base::Uuid& uuid) const;
  void CompleteExternalBookmarkMove(const base::Uuid& saved_id,
                                    const base::Uuid& old_parent_id,
                                    size_t old_index,
                                    const base::Uuid& expected_parent_id,
                                    bool committed);
  bool RestoreExternalBookmarkMove(const base::Uuid& saved_id,
                                   const base::Uuid& old_parent_id,
                                   size_t old_index,
                                   const base::Uuid& expected_parent_id);
  struct RemovedSubtreeNodeReceipt {
    bool is_url = false;
    base::Uuid node_id;
    std::u16string title;
    GURL url;
    bookmarks::BookmarkNode::MetaInfoMap meta_info;
    base::Time date_added;
    base::Time date_folder_modified;
    std::vector<RemovedSubtreeNodeReceipt> children;
  };
  struct RemovedFavoriteSubtreeReceipt {
    base::Uuid parent_id;
    bool parent_is_other_node = false;
    size_t old_index = 0;
    RemovedSubtreeNodeReceipt root;
  };
  struct PendingExternalRemovalPreflight {
    base::Uuid removed_node_id;
    std::vector<std::string> favorite_tab_ids;
    RemovedFavoriteSubtreeReceipt receipt;
  };
  bool CaptureRemovedSubtree(const bookmarks::BookmarkNode* node,
                             size_t* visited,
                             RemovedSubtreeNodeReceipt* receipt) const;
  bool CollectRemovedFavoriteTabIds(const bookmarks::BookmarkNode* node,
      bool inside_favorites,
      size_t* visited,
      std::vector<std::string>* tab_ids) const;
  void CompleteExternalFavoriteRemoval(RemovedFavoriteSubtreeReceipt receipt,
      bool committed);
  bool RestoreExternalFavoriteRemoval(
      const RemovedFavoriteSubtreeReceipt& receipt);
  const bookmarks::BookmarkNode* RestoreRemovedSubtreeNode(
      const bookmarks::BookmarkNode* parent,
      size_t index,
      const RemovedSubtreeNodeReceipt& receipt);
  struct PendingMetaInfoReceipt {
    std::optional<std::string> old_tab_uuid;
    bool was_favorite = false;
  };
  void CompleteExternalFavoriteIdentityChange(
      base::Uuid node_id,
      std::string old_tab_uuid,
      std::optional<std::string> expected_tab_uuid,
      bool committed);
  bool RestoreExternalFavoriteIdentityChange(
      const base::Uuid& node_id,
      const std::string& old_tab_uuid,
      const std::optional<std::string>& expected_tab_uuid);
  static Row MakeRow(const bookmarks::BookmarkNode* node, bool is_favorite);
  // `emit_folders`: the space walk emits folder rows (with `depth`); the
  // Favorites walk flattens and skips them (favorites are tiles).
  bool AppendRowsDepthFirst(const bookmarks::BookmarkNode* folder,
                            bool is_favorite,
                            bool emit_folders,
                            int depth,
                            std::vector<Row>* rows) const;
  bool CollectTabIdMatches(
      const bookmarks::BookmarkNode* folder,
      const base::Uuid& tab_id,
      bool is_favorite,
      std::vector<std::pair<const bookmarks::BookmarkNode*, bool>>* matches)
      const;

  // Enforces profile-scoped `tangent.tab_uuid` identity at every BookmarkModel
  // ingress. Missing/invalid identities and duplicate claims in the incoming
  // subtree are minted before any projection publishes; pre-existing rows
  // keep their binding.
  void NormalizeSubtree();
  void NormalizeNode(const bookmarks::BookmarkNode* node);

  void BeginExternalTransaction();
  void EndExternalTransaction();
  void BeginProjectionSuppression();
  void EndProjectionSuppression();
  void NotifyChanged();

  raw_ptr<bookmarks::BookmarkModel> model_ = nullptr;
  // Durable profile identity only; no raw Profile survives an async task.
  std::string profile_key_;
  base::ScopedObservation<bookmarks::BookmarkModel,
                          bookmarks::BookmarkModelObserver>
      model_observation_{this};
  size_t traversal_node_limit_ = 1024 * 1024;
  State state_ = State::kLoading;
  base::ObserverList<Observer> observers_;
  struct PendingUnload {
    base::Uuid space_id;
    base::Uuid saved_id;
  };
  std::map<base::Uuid, PendingUnload> pending_unloads_;
  std::map<base::Uuid, PendingMetaInfoReceipt> pending_meta_info_receipts_;
  // Keyed, not singular: a foreign veto observer may synchronously enter a
  // nested BookmarkModel removal while another preflight is still live.
  std::map<base::Uuid, PendingExternalRemovalPreflight>
      pending_external_removal_preflights_;
  bool favorite_projection_suppressed_ = false;
  bool bookmark_mutation_in_progress_ = false;
  int projection_suppression_depth_ = 0;
  bool projection_pending_ = false;
  bool root_was_valid_ = false;
  bool projection_invalid_ = false;
  // External moves, removals and identity changes still awaiting their
  // workspace receipt. They share one observer barrier: the projection is
  // withheld while any is pending.
  size_t pending_external_transactions_ = 0;
  base::WeakPtrFactory<TangentSavedTabBridge> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_SAVED_TABS_TANGENT_SAVED_TAB_BRIDGE_H_
