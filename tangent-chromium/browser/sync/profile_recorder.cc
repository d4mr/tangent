// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/profile_recorder.h"

#include <sys/stat.h>

#include <algorithm>
#include <cerrno>

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "base/task/thread_pool.h"
#include "base/uuid.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "chrome/common/chrome_paths_internal.h"
#include "chrome/common/pref_names.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "components/sync/service/sync_prefs.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/sync/sync_connection.h"
#include "tangent/browser/workspace/production_backends.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {
namespace {

// Chromium's cleanup callback runs even after its last attempt fails.
// Only absence counts. A permissions or I/O error must retain the request.
bool FilesGone(const base::FilePath& path) {
  auto missing = [](const base::FilePath& dir) {
    struct stat info;
    return lstat(dir.value().c_str(), &info) == -1 && errno == ENOENT;
  };
  base::FilePath cache;
  chrome::GetUserCacheDirectory(path, &cache);
  return missing(path) && missing(cache);
}

bool Regular(const ProfileAttributesEntry& entry) {
  return !entry.IsOmitted() && !entry.IsEphemeral() &&
         !entry.IsSigninRequired() &&
         base::Uuid::ParseLowercase(entry.GetPath().BaseName().value())
             .is_valid();
}

base::DictValue FieldsFor(const ProfileAttributesEntry& entry,
                          const std::string& order) {
  return base::DictValue().Set("title", entry.GetName()).Set("order", order);
}

void SortByOrder(std::vector<std::string>& ids, const base::DictValue& orders) {
  std::ranges::sort(ids, {}, [&](const auto& id) {
    return std::tie(*orders.FindString(id), id);
  });
}

class Profiles final : public ProfileRecorder::Host {
 public:
  Profiles(ProfileManager& manager, ProfileRecorder::Removal remove)
      : manager_(manager), remove_(std::move(remove)) {}
  base::FilePath UserDataDir() const override {
    return manager_->user_data_dir();
  }
  bool Allowed(const std::string& id) const override {
    const auto path = manager_->user_data_dir().AppendASCII(id);
    if (!manager_->GetProfileAttributesStorage().GetProfileAttributesWithPath(
            path))
      return !ProfileDeletionPending(path);
    auto* profile = manager_->GetProfileByPath(path);
    return profile && profile->IsRegularProfile() &&
           !profile->IsOffTheRecord() &&
           !syncer::SyncPrefs(profile->GetPrefs())
                .IsSyncClientDisabledByPolicy();
  }
  const bookmarks::BookmarkModel* Bookmarks(
      const std::string& id) const override {
    auto* profile = manager_->GetProfileByPath(UserDataDir().AppendASCII(id));
    return profile ? BookmarkModelFactory::GetForBrowserContextIfExists(profile)
                   : nullptr;
  }
  void LoadBookmarks(const std::string& id, base::OnceClosure done) override {
    // Chromium takes its own keep-alive when the request re-enters deletion.
    auto* profile = manager_->GetProfileByPath(UserDataDir().AppendASCII(id));
    auto pin =
        profile ? ScopedProfileKeepAlive::TryAcquire(
                      profile, ProfileKeepAliveOrigin::kProfileDeletionProcess)
                : nullptr;
    production::MakeProfileLoader()->Load(
        workspace::ProfileKey(id),
        base::BindOnce(
            [](std::unique_ptr<ScopedProfileKeepAlive>, base::OnceClosure done,
               bool) { std::move(done).Run(); },
            std::move(pin), std::move(done)));
  }
  bool CanCreate() const override {
    return profiles::IsProfileCreationAllowed();
  }
  void Create(const std::string& id,
              std::u16string title,
              base::OnceCallback<void(bool)> done) override {
    CreateProfileWithId(
        std::move(title), id,
        base::BindOnce(
            [](base::OnceCallback<void(bool)> done, ProfileResult result) {
              std::move(done).Run(result.has_value());
            },
            std::move(done)));
  }
  bool MoveOneSpace(const std::string& from,
                    const std::string& to,
                    base::OnceCallback<void(bool)> done) override {
    auto* service = TangentWorkspaceService::GetInstance();
    for (const auto& space : service->CatalogSnapshot().spaces) {
      if (space.lifetime != workspace::SpaceLifetime::kDurable ||
          space.profile_key.value() != from)
        continue;
      service->RebindSpaceProfile(
          space.id.value(), to,
          base::BindOnce(
              [](base::OnceCallback<void(bool)> done,
                 workspace::RebindSpaceProfileResult result) {
                std::move(done).Run(result.profile_binding_committed);
              },
              std::move(done)));
      return true;
    }
    return false;
  }
  void Remove(const std::string& id,
              base::RepeatingCallback<bool()> authorize) override {
    if (remove_)
      remove_.Run(id, std::move(authorize));
  }

 private:
  const raw_ref<ProfileManager> manager_;
  const ProfileRecorder::Removal remove_;
};

}  // namespace

std::unique_ptr<ProfileRecorder::Host> ProfileRecorder::BrowserHost(
    ProfileManager& manager,
    Removal remove) {
  return std::make_unique<Profiles>(manager, std::move(remove));
}

void ProfileRecorder::RegisterPrefs(PrefRegistrySimple& registry) {
  registry.RegisterDictionaryPref(kMetadata);
}

ProfileRecorder::ProfileRecorder(
    PrefService& prefs,
    ProfileAttributesStorage& storage,
    Host& host,
    Settled settled,
    base::RepeatingCallback<const SyncPort*()> port)
    : CatalogRecorder("profile\n"),
      prefs_(prefs),
      storage_(storage),
      host_(host),
      settled_(std::move(settled)),
      port_(std::move(port)) {
  if (prefs.ReadOnly()) {
    Fail();
    return;
  }
  auto dict = Metadata().Clone();
  auto* orders = dict.EnsureDict("orders");
  auto ids = Visible();

  bool valid = orders->size() == ids.size();
  for (const auto& id : ids) {
    auto* order = orders->FindString(id);
    valid &= order && ValidOrder(*order);
  }
  if (valid) {
    auto sorted = ids;
    SortByOrder(sorted, *orders);
    valid = sorted == ids;
  }
  if (!valid) {
    // Old Local State has only Chromium's display order. A partial index is
    // not a set of local moves. Rejoin instead of guessing which row moved.
    dict.clear();
    Arrange(dict, ids);
    if (!Save(std::move(dict))) {
      Fail();
      return;
    }
  }
  cleanup_.Init(&prefs);
  cleanup_.Add(
      prefs::kProfilesDeleted,
      base::BindRepeating([](ProfileRecorder* self) { self->Schedule(); },
                          base::Unretained(this)));
  storage_->AddObserver(this);
  observing_ = true;
  Load();
}

ProfileRecorder::~ProfileRecorder() {
  if (observing_)
    storage_->RemoveObserver(this);
}

const CatalogRecorder::Fields& ProfileRecorder::Metadata() const {
  return prefs_->GetDict(kMetadata);
}
bool ProfileRecorder::Save(Fields metadata) {
  if (prefs_->ReadOnly())
    return false;
  prefs_->SetDict(kMetadata, std::move(metadata));
  return true;
}

std::vector<std::string> ProfileRecorder::StoreProfiles() const {
  // A hidden or locked profile still owns its stores. An empty catalog
  // gives no evidence of removal.
  std::vector<std::string> ids;
  for (auto* entry : storage_->GetAllProfilesAttributes()) {
    auto id = entry->GetPath().BaseName().value();
    if (base::Uuid::ParseLowercase(id).is_valid())
      ids.push_back(std::move(id));
  }
  if (ids.empty())
    return {};
  // Remote removals wait for FilesChecked. A local removal can happen
  // between fetching the last batch of changes and asking for updates.
  if (const auto* pending = Pending()) {
    for (auto [id, value] : *pending)
      if (PendingDeletion(id))
        ids.push_back(id);
  }
  for (const auto& key : change_processor()->GetAllTrackedStorageKeys()) {
    if (change_processor()->IsEntityUnsynced(key))
      ids.push_back(key.substr(sizeof("profile\n") - 1));
  }
  return ids;
}

std::vector<std::string> ProfileRecorder::Visible() const {
  std::vector<std::string> ids;
  for (auto* entry : storage_->GetAllProfilesAttributesSortedForDisplay())
    if (Regular(*entry))
      ids.push_back(entry->GetPath().BaseName().value());
  return ids;
}

ProfileAttributesEntry* ProfileRecorder::Find(const std::string& id) const {
  for (auto* entry : storage_->GetAllProfilesAttributes())
    if (entry->GetPath().BaseName().value() == id)
      return entry;
  return nullptr;
}

CatalogRecorder::Rows ProfileRecorder::Read(
    const std::set<std::string>* selected) const {
  Rows rows;
  auto* orders = Metadata().FindDict("orders");
  for (auto* entry : storage_->GetAllProfilesAttributes()) {
    if (!Regular(*entry))
      continue;
    const auto id = entry->GetPath().BaseName().value();
    if (selected && !selected->contains(id))
      continue;
    if (auto* order = orders ? orders->FindString(id) : nullptr)
      rows.emplace(id, FieldsFor(*entry, *order));
  }
  return rows;
}

void ProfileRecorder::OnProfileAdded(const base::FilePath& path) {
  const auto id = path.BaseName().value();
  // During a received create Chromium may temporarily choose its own name.
  // Leave the request durable until initialization has succeeded.
  if (Pending() && Pending()->contains(id)) {
    auto dict = Metadata().Clone();
    Arrange(dict, Visible());
    if (!Save(std::move(dict)))
      return Fail();
    Schedule();
    return;
  }
  Local(id, true);
}

void ProfileRecorder::OnProfileIsOmittedChanged(const base::FilePath& path) {
  const auto id = path.BaseName().value();
  auto* entry = Find(id);
  if (entry && !entry->IsOmitted() && entry->IsEphemeral()) {
    // Chromium clears omission immediately before clearing ephemeral on
    // a promoted profile, including the last profile's replacement. Only
    // the first write notifies us. Read both facts after the transaction.
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&ProfileRecorder::Local, weak_.GetWeakPtr(),
                                  id, true));
    return;
  }
  Local(id, true);
}

void ProfileRecorder::OnProfileNameChanged(const base::FilePath& path,
                                           const std::u16string&) {
  const auto id = path.BaseName().value();
  auto* entry = Find(id);
  if (entry && renaming_ == id && entry->GetName() == expected_name_)
    return;
  Local(id, false);
}

void ProfileRecorder::OnProfilesOrderChanged() {
  const auto ids = Visible();
  if (ids == expected_order_)
    return;
  auto dict = Metadata().Clone();
  // The callback identifies one rotation, without indices. Rust chooses a
  // minimal set of changed positions using the stored order keys.
  for (const auto& id : Arrange(dict, ids)) {
    auto fields =
        FieldsFor(*Find(id), *dict.FindDict("orders")->FindString(id));
    if (!Record(dict, id, &fields))
      dict.Remove("state");
  }
  if (!Save(std::move(dict)))
    Fail();
}

void ProfileRecorder::Local(const std::string& id, bool moved) {
  auto* entry = Find(id);
  if (!entry || !Regular(*entry))
    return;
  auto dict = Metadata().Clone();
  std::set<std::string> changed;
  if (moved || !dict.FindDict("orders") ||
      !dict.FindDict("orders")->contains(id))
    changed = Arrange(dict, Visible());
  changed.insert(id);
  for (const auto& key : changed) {
    auto fields =
        FieldsFor(*Find(key), *dict.FindDict("orders")->FindString(key));
    if (!Record(dict, key, &fields))
      dict.Remove("state");
  }
  if (!Save(std::move(dict)))
    Fail();
}

bool ProfileRecorder::NeedsBookmarks(const std::string& id) const {
  if (resuming_ == id || PendingDeletion(id) || !Find(id))
    return false;
  if (loading_bookmarks_.contains(id))
    return true;
  if (!TracksRemovals())
    return false;
  const auto* model = host_->Bookmarks(id);
  return !model || !model->loaded();
}

void ProfileRecorder::WaitForBookmarks(const std::string& id,
                                       base::OnceClosure resume) {
  if (!loading_bookmarks_.insert(id).second)
    return;
  host_->LoadBookmarks(
      id, base::BindOnce(
              [](base::WeakPtr<ProfileRecorder> self, std::string id,
                 base::OnceClosure resume) {
                if (!self || !self->loading_bookmarks_.erase(id) ||
                    browser_shutdown::IsTryingToQuit() || !self->Find(id) ||
                    self->PendingDeletion(id))
                  return;
                // A failed load must still allow a damaged profile to be
                // deleted.
                self->resuming_ = id;
                std::move(resume).Run();
                if (self)
                  self->resuming_.clear();
              },
              weak_.GetWeakPtr(), id, std::move(resume)));
}

void ProfileRecorder::OnProfileMarkedForPermanentDeletion(Profile* profile) {
  if (profile && profile->IsRegularProfile())
    Removed(profile->GetPath().BaseName().value());
}
void ProfileRecorder::OnProfileWasRemoved(const base::FilePath& path,
                                          const std::u16string&) {
  Removed(path.BaseName().value());
}
void ProfileRecorder::Removed(const std::string& id) {
  auto dict = Metadata().Clone();
  auto* orders = dict.FindDict("orders");
  if ((!orders || !orders->Remove(id)) &&
      (!Pending() || !Pending()->contains(id)))
    return;
  // Keep the remote tombstone until the directory cleanup is witnessed.
  if (PendingDeletion(id))
    Cancel(id);
  else if (!RecordRemoval(
               dict, id, TracksRemovals() ? host_->Bookmarks(id) : nullptr, id))
    dict.Remove("state");
  if (!Save(std::move(dict)))
    Fail();
  Schedule();
}

void ProfileRecorder::FilesChecked(std::string id,
                                   uint64_t request,
                                   bool gone) {
  if (!closing_.contains(id) || closing_.at(id) != request)
    return;
  Cancel(id);
  if (!gone || !active() || !PendingDeletion(id) || Find(id) ||
      change_processor()->GetError())
    return;
  if (const auto* port = port_.Run()) {
    ForgetDeletedProfile(*port, id);
    Finish(id);
  }
}

void ProfileRecorder::Cancel(const std::string& id) {
  closing_.erase(id);
}

bool ProfileRecorder::Authorize(std::string id, uint64_t request) const {
  if (prefs_->ReadOnly() || change_processor()->GetError())
    return false;
  if (!active() || !PendingDeletion(id) || !closing_.contains(id) ||
      closing_.at(id) != request || !host_->Allowed(id))
    return false;
  return std::ranges::contains(Visible(), id) && ReplacementFor(id) &&
         settled_ && settled_.Run(id);
}

std::optional<std::string> ProfileRecorder::ReplacementFor(
    const std::string& id) const {
  // A missing profile can still be on its way. Require an actual deletion.
  if (!active() || change_processor()->GetError() ||
      !change_processor()->IsTrackingMetadata() ||
      (!PendingDeletion(id) &&
       (Find(id) || !change_processor()->IsEntityUnsynced("profile\n" + id))))
    return std::nullopt;
  for (const auto& key : Visible()) {
    if (PendingDeletion(key))
      continue;
    if (creating_.contains(key) || !host_->Allowed(key))
      break;
    return key;
  }
  return std::nullopt;
}

void ProfileRecorder::Moved(std::string id, uint64_t request, bool success) {
  if (!closing_.contains(id) || closing_.at(id) != request)
    return;
  Cancel(id);
  if (success)
    Schedule();
}

void ProfileRecorder::Create(const std::string& id, std::u16string name) {
  if (!host_->CanCreate())
    return;
  creating_.insert(id);
  host_->Create(
      id, std::move(name),
      base::BindOnce(&ProfileRecorder::Created, weak_.GetWeakPtr(), id));
}

void ProfileRecorder::Cancelled(std::string id, uint64_t request) {
  if (closing_.contains(id) && closing_.at(id) == request)
    Cancel(id);
}

void ProfileRecorder::Created(std::string id, bool success) {
  creating_.erase(id);
  if ((success && Find(id)) || PendingDeletion(id))
    Schedule();
}

void ProfileRecorder::Apply(const std::string& id, const Fields* fields) {
  if (creating_.contains(id) || closing_.contains(id))
    return;
  auto* entry = Find(id);
  if (!entry && !fields) {
    if (prefs_->GetList(prefs::kProfilesDeleted).contains(id))
      return;
    const auto request = ++next_;
    closing_[id] = request;
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock()},
        base::BindOnce(&FilesGone, host_->UserDataDir().AppendASCII(id)),
        base::BindOnce(&ProfileRecorder::FilesChecked, weak_.GetWeakPtr(), id,
                       request));
    return;
  }
  if (!host_->Allowed(id) || (entry && !Regular(*entry)))
    return;
  auto ids = Visible();
  if (!fields) {
    auto survivor = ReplacementFor(id);
    if (!survivor) {
      // A peer may already have supplied a replacement in this delivery.
      if (!creating_.empty() || ids.empty() || ids.front() != id)
        return;
      for (const auto& key : ids)
        if (!PendingDeletion(key))
          return;
      for (const auto [key, value] : *Pending())
        if (value.is_dict())
          return;
      Create(base::Uuid::GenerateRandomV4().AsLowercaseString(), u"Personal");
      return;
    }
    uint64_t request = ++next_;
    closing_[id] = request;
    if (host_->MoveOneSpace(id, *survivor,
                            base::BindOnce(&ProfileRecorder::Moved,
                                           weak_.GetWeakPtr(), id, request)))
      return;
    if (!Authorize(id, request))
      return Cancel(id);
    // Chromium can discard the continuation without calling it, including
    // when beforeunload vetoes the close. Release only this request.
    host_->Remove(
        id, base::BindRepeating(
                [](base::WeakPtr<ProfileRecorder> self, const std::string& key,
                   uint64_t request, const base::ScopedClosureRunner&) {
                  return self && self->Authorize(key, request);
                },
                weak_.GetWeakPtr(), id, request,
                base::ScopedClosureRunner(
                    base::BindOnce(&ProfileRecorder::Cancelled,
                                   weak_.GetWeakPtr(), id, request))));
    return;
  }
  auto* title = fields->FindString("title");
  if (!title)
    return;
  auto name = base::UTF8ToUTF16(*title);
  if (name.size() > 256 || name.empty() ||
      name != base::TrimWhitespace(name, base::TRIM_ALL))
    return;
  if (!entry)
    return Create(id, std::move(name));
  if (entry->GetName() != name) {
    renaming_ = id;
    expected_name_ = name;
    entry->SetLocalProfileName(name, false);
    renaming_.clear();
    entry = Find(id);
    if (!entry || entry->GetName() != name || !Pending() ||
        !Pending()->FindDict(id))
      return;
  }
  auto dict = Metadata().Clone();
  auto* orders = dict.EnsureDict("orders");
  if (auto* order = fields->FindString("order"); order && ValidOrder(*order))
    orders->Set(id, *order);
  if (!orders->contains(id))
    Arrange(dict, ids);
  for (const auto& other : ids)
    if (!orders->contains(other))
      return;
  auto sorted = ids;
  SortByOrder(sorted, *orders);
  if (sorted != ids) {
    // Move this entry only. Resolve indices against the complete Chromium
    // list, including entries omitted from the visible catalog.
    auto all = storage_->GetAllProfilesAttributesSortedForDisplay();
    auto from = std::ranges::find(all, entry);
    auto next = std::next(std::ranges::find(sorted, id));
    auto to =
        next == sorted.end() ? all.end() : std::ranges::find(all, Find(*next));
    expected_order_ = sorted;
    storage_->UpdateProfilesOrderPref(from - all.begin(),
                                      to - all.begin() - (to > from),
                                      ProfileOrderUpdateType::kDragAndDrop);
    expected_order_.clear();
    if (Visible() != sorted || !Pending() || !Pending()->FindDict(id))
      return;
    auto installed = *orders->FindString(id);
    dict = Metadata().Clone();
    dict.EnsureDict("orders")->Set(id, installed);
  }
  dict.FindDict("pending")->Remove(id);
  if (!Save(std::move(dict)))
    Fail();
}

}  // namespace tangent
