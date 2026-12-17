// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_SPACE_RECORDER_H_
#define TANGENT_BROWSER_SYNC_SPACE_RECORDER_H_

#include "base/callback_list.h"
#include "base/memory/raw_ref.h"
#include "tangent/browser/spaces/space_registry.h"
#include "tangent/browser/sync/catalog_recorder.h"
#include "tangent/browser/workspace/workspace_state.h"

namespace tangent {

class ProfileRecorder;

class SpaceRecorder final : public CatalogRecorder,
                            public SpaceRegistry::Recorder {
 public:
  static constexpr uint32_t kStore = 4;
  using Snapshot = workspace::DurableCatalogSnapshot;
  using Edit = workspace::CatalogEdit;
  using Seed = workspace::SpaceSeed;
  using Done = base::OnceCallback<void(bool)>;

  // Event-driven adapter. An unknown tab count (e.g. during session restore)
  // must never grant permission to close the space.
  class Host {
   public:
    virtual ~Host() = default;
    virtual workspace::WorkspaceSnapshot Current() const = 0;
    virtual const bookmarks::BookmarkModel* Bookmarks(const std::string&) const {
      return nullptr;
    }
    virtual bool Ready(const std::string& profile) const = 0;
    virtual std::optional<std::string> ReplacementFor(
        const std::string& profile) const = 0;
    virtual std::optional<uint32_t> Tabs(const std::string& id) const = 0;
    virtual bool Ask(std::string title, uint32_t count, Done answer) = 0;
    virtual void Install(Seed seed,
                         std::optional<workspace::SpaceId> before,
                         uint64_t request,
                         Done done) = 0;
    virtual void Rebind(std::string id,
                        std::string profile,
                        uint64_t request,
                        Done done) = 0;
    virtual void Remove(std::string id, uint64_t request, Done done) = 0;
    virtual void Select(std::string window, std::string id) = 0;
  };
  static std::unique_ptr<Host> BrowserHost(
      base::RepeatingCallback<bool(const std::string&)> ready,
      const ProfileRecorder& profiles);

  SpaceRecorder(SpaceRegistry& registry, Host& host);
  ~SpaceRecorder() override;
  bool Prepare(const Snapshot& snapshot,
               const Edit& edit,
               Fields& metadata) override;
  void Rejected() override;
  // Bookmark processors must check this synchronously before fetching edits.
  // Each profile can subscribe to retry when the last move finishes.
  bool IsMoving() const override;
  base::CallbackListSubscription OnMovesFinished(base::RepeatingClosure retry);

  bool References(const std::string& profile) const;

 private:
  void MovesFinished() override;
  Snapshot Current() const;
  const Fields& Metadata() const override;
  bool Save(Fields metadata) override;
  Rows Read(const std::set<std::string>* selected) const override;
  void Apply(const std::string& id, const Fields* fields) override;
  void Cancel(const std::string& id) override;
  void Answer(std::string id, uint64_t request, bool yes);
  void Completed(std::string id, uint64_t request, bool success);
  bool ClosingAllowed(const std::string& id) const;
  struct Request {
    enum Phase {
      kAsking,
      kDeclined,
      kApproved,
      kClosing,
      kRebinding,
      kInstalling
    };
    Phase phase;
    uint64_t number;
    std::string order;
    std::vector<std::string> windows;
    bool consent = false;
    std::optional<workspace::SpaceId> before;
  };
  base::RepeatingClosureList moves_finished_;
  std::map<std::string, Request> requests_;
  const raw_ref<SpaceRegistry> registry_;
  const raw_ref<Host> host_;
  base::WeakPtrFactory<SpaceRecorder> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_SPACE_RECORDER_H_
