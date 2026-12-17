// Copyright 2026 The Tangent Authors

#ifndef TANGENT_BROWSER_SYNC_PROFILE_RECORDER_H_
#define TANGENT_BROWSER_SYNC_PROFILE_RECORDER_H_

#include "base/functional/callback.h"
#include "base/memory/raw_ref.h"
#include "chrome/browser/profiles/profile_attributes_storage_observer.h"
#include "chrome/browser/profiles/profile_manager_observer.h"
#include "components/prefs/pref_change_registrar.h"
#include "tangent/browser/sync/catalog_recorder.h"

class PrefService;
class PrefRegistrySimple;
class ProfileManager;
class ProfileAttributesStorage;
class ProfileAttributesEntry;

namespace tangent {

struct SyncPort;

class ProfileRecorder final : public CatalogRecorder,
                              public ProfileAttributesStorageObserver,
                              public ProfileManagerObserver {
 public:
  static constexpr uint32_t kStore = 5;
  static constexpr char kMetadata[] = "tangent.profile_sync";
  static void RegisterPrefs(PrefRegistrySimple& registry);

  // The browser owns asynchronous loads and deletion. Creation is always by
  // the supplied UUID. Deletion must call authorize at the irreversible step,
  // including after asynchronous browser close. Dropping the callback
  // cancels the attempt. Storage witnesses the removal itself.
  class Host {
   public:
    virtual ~Host() = default;
    virtual base::FilePath UserDataDir() const = 0;
    virtual bool Allowed(const std::string& id) const = 0;
    virtual const bookmarks::BookmarkModel* Bookmarks(
        const std::string& id) const = 0;
    virtual void LoadBookmarks(const std::string& id,
                               base::OnceClosure done) = 0;
    virtual bool CanCreate() const = 0;
    virtual void Create(const std::string& id,
                        std::u16string title,
                        base::OnceCallback<void(bool)> done) = 0;
    // False if no durable binding remains. Re-read after each completion.
    virtual bool MoveOneSpace(const std::string& from,
                              const std::string& to,
                              base::OnceCallback<void(bool)> done) = 0;
    virtual void Remove(const std::string& id,
                        base::RepeatingCallback<bool()> authorize) = 0;
  };

  using Settled = base::RepeatingCallback<bool(const std::string&)>;
  using Removal =
      base::RepeatingCallback<void(const std::string&,
                                   base::RepeatingCallback<bool()>)>;
  static std::unique_ptr<Host> BrowserHost(ProfileManager& manager,
                                           Removal remove);
  using ProfileManagerObserver::OnProfileAdded;
  ProfileRecorder(PrefService& prefs,
                  ProfileAttributesStorage& storage,
                  Host& host,
                  Settled settled,
                  base::RepeatingCallback<const SyncPort*()> port);
  ~ProfileRecorder() override;
  std::vector<std::string> StoreProfiles() const;
  std::optional<std::string> ReplacementFor(const std::string& id) const;
  base::WeakPtr<ProfileRecorder> AsWeakPtr() { return weak_.GetWeakPtr(); }
  bool NeedsBookmarks(const std::string& id) const;
  void WaitForBookmarks(const std::string& id, base::OnceClosure resume);
  void OnProfileMarkedForPermanentDeletion(Profile* profile) override;

 private:
  const Fields& Metadata() const override;
  bool Save(Fields metadata) override;
  Rows Read(const std::set<std::string>* selected) const override;
  void Apply(const std::string& id, const Fields* fields) override;
  void Cancel(const std::string& id) override;

  void OnProfileAdded(const base::FilePath& path) override;
  void OnProfileWasRemoved(const base::FilePath& path,
                           const std::u16string&) override;
  void OnProfileNameChanged(const base::FilePath& path,
                            const std::u16string&) override;
  void OnProfileIsOmittedChanged(const base::FilePath& path) override;
  void OnProfilesOrderChanged() override;

  std::vector<std::string> Visible() const;
  ProfileAttributesEntry* Find(const std::string& id) const;
  void Local(const std::string& id, bool moved);
  void FilesChecked(std::string id, uint64_t request, bool gone);
  void Removed(const std::string& id);
  bool Authorize(std::string id, uint64_t request) const;
  void Create(const std::string& id, std::u16string name);
  void Moved(std::string id, uint64_t request, bool success);
  void Created(std::string id, bool success);
  void Cancelled(std::string id, uint64_t request);
  const raw_ref<PrefService> prefs_;
  const raw_ref<ProfileAttributesStorage> storage_;
  const raw_ref<Host> host_;
  const Settled settled_;
  const base::RepeatingCallback<const SyncPort*()> port_;
  PrefChangeRegistrar cleanup_;
  // A newer delivery can revoke a close immediately. An admitted creation
  // still owns that UUID until Chromium reports its result.
  std::set<std::string> creating_;
  std::map<std::string, uint64_t> closing_;
  bool observing_ = false;
  uint64_t next_ = 0;
  std::string renaming_;
  std::u16string expected_name_;
  std::vector<std::string> expected_order_;
  std::set<std::string> loading_bookmarks_;
  std::string resuming_;
  base::WeakPtrFactory<ProfileRecorder> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_PROFILE_RECORDER_H_
