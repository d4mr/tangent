// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_H_
#define TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_H_

#include <cstddef>
#include <memory>
#include <string>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/ref_counted.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/weak_ptr.h"
#include "base/observer_list.h"
#include "base/observer_list_types.h"
#include "base/scoped_observation.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_service_observer.h"
#include "components/keyed_service/core/keyed_service.h"
#include "url/gurl.h"

class Profile;

namespace tangent {

// One page of a tab that was archived and is gone.
struct ArchivedPage {
  // The TangentTabId the tab had. A tab that comes back with it (session
  // restore, Recently Closed) isn't gone, so its page leaves the archive.
  base::Uuid tab_id;
  GURL url;
  std::string title;
  // `title` is the person's own name for the tab.
  bool renamed = false;
  // When the page was visited: what clearing a time range of history covers.
  base::Time visited;
  // A page opened it as a pop-up. Sign-ins do that, so its address never
  // leaves this Mac.
  bool popup = false;

  friend bool operator==(const ArchivedPage&, const ArchivedPage&) = default;
};

// One archived tab, or a split with its two to four pages.
struct ArchivedTab {
  ArchivedTab();
  ArchivedTab(const ArchivedTab&);
  ArchivedTab(ArchivedTab&&);
  ArchivedTab& operator=(const ArchivedTab&);
  ArchivedTab& operator=(ArchivedTab&&);
  ~ArchivedTab();

  // The first page names the entry.
  const base::Uuid& id() const { return pages.front().tab_id; }

  std::string space_id;
  base::Time archived;
  std::vector<ArchivedPage> pages;  // Never empty.
  bool stacked = false;
  double ratio = 0.5;

  friend bool operator==(const ArchivedTab&, const ArchivedTab&) = default;
};

// The records of one regular profile's archived tabs (docs/tab-model.md,
// "Archiving unused tabs"). It knows nothing about live tabs: TabArchiver
// decides what is archived and closes it.
//
// One file in the profile folder, so deleting the profile deletes it. Every
// change is a mutation of the last saved list. It takes effect, is announced
// and reports true only once the new file is on disk; a failed write changes
// nothing. Changes that arrive during a write share the next one.
class TabArchive : public KeyedService, public history::HistoryServiceObserver {
 public:
  using Entries = std::vector<ArchivedTab>;  // Newest first.
  using Done = base::OnceCallback<void(bool saved)>;
  // Runs on the file sequence.
  using Mutation = base::OnceCallback<void(Entries&)>;

  enum class State {
    kLoading,
    kReady,
    // The file can't be read or is from a newer version. It is left alone and
    // every change is refused.
    kUnavailable,
  };

  class Observer : public base::CheckedObserver {
   public:
    virtual void OnTabArchiveChanged() = 0;
    // The profile goes away. Stop observing.
    virtual void OnTabArchiveShutdown() {}
  };

  // As long as Chromium keeps a visit (history::HistoryBackend).
  static constexpr base::TimeDelta kKeepFor = base::Days(90);
  static constexpr size_t kMaxEntries = 2000;
  static constexpr size_t kMaxUrlBytes = 8 * 1024;

  // Null off the record, for a guest, and in tests with a TestingProfile.
  static TabArchive* GetForProfile(Profile* profile);

  // `profile` and `history` may be null in tests.
  TabArchive(Profile* profile,
             const base::FilePath& folder,
             history::HistoryService* history);
  TabArchive(const TabArchive&) = delete;
  TabArchive& operator=(const TabArchive&) = delete;
  ~TabArchive() override;

  // Whether opening `url` again later could bring the page back.
  static bool CanRecord(const GURL& url);

  base::WeakPtr<TabArchive> AsWeakPtr() { return weak_factory_.GetWeakPtr(); }
  Profile* profile() const { return profile_; }
  State state() const { return state_; }
  // The list was read from a file. Without one, or with a damaged one, an
  // empty list doesn't mean that everything in it was removed.
  bool found() const { return found_; }
  const Entries& entries() const { return saved_->data; }
  const ArchivedTab* Find(const base::Uuid& id) const;

  void Add(Entries entries, Done done);
  void Remove(std::vector<base::Uuid> ids, Done done = {});
  void Clear(Done done = {});
  // The tab with this identity is open again.
  void ForgetTab(const base::Uuid& tab_id);
  // Drops what is older than kKeepFor. Free when nothing is.
  void Expire(base::Time now);

  void AddObserver(Observer* observer);
  void RemoveObserver(Observer* observer);

  void FailNextWriteForTesting() { fail_next_write_for_testing_ = true; }
  // Runs once everything asked for so far was written or refused.
  void FlushForTesting(base::OnceClosure done);

  // KeyedService:
  void Shutdown() override;

  // history::HistoryServiceObserver:
  void OnHistoryDeletions(history::HistoryService* history_service,
                          const history::DeletionInfo& deletion_info) override;
  void HistoryServiceBeingDeleted(
      history::HistoryService* history_service) override;

 private:
  using Saved = base::RefCountedData<Entries>;
  struct Loaded {
    State state;
    scoped_refptr<Saved> saved;
    bool found = false;
  };
  struct Change {
    Change(Mutation mutation, Done done);
    Change(Change&&);
    Change& operator=(Change&&);
    ~Change();
    Mutation mutation;
    Done done;
  };

  static Loaded Load(const base::FilePath& file, base::Time now);
  // Null when the write failed. The same object when nothing changed.
  static scoped_refptr<Saved> Write(const base::FilePath& file,
                                    scoped_refptr<Saved> saved,
                                    std::vector<Mutation> mutations,
                                    bool fail);

  // THE one writer of the file and of `saved_`.
  void Mutate(Mutation mutation, Done done);
  void StartWrite();
  void OnLoaded(Loaded loaded);
  void OnWritten(std::vector<Done> done, scoped_refptr<Saved> saved);

  const raw_ptr<Profile> profile_;
  const base::FilePath file_;
  const scoped_refptr<base::SequencedTaskRunner> file_runner_;
  State state_ = State::kLoading;
  bool found_ = false;
  scoped_refptr<Saved> saved_;
  std::vector<Change> waiting_;
  bool writing_ = false;
  bool fail_next_write_for_testing_ = false;
  base::ObserverList<Observer> observers_;
  base::ScopedObservation<history::HistoryService,
                          history::HistoryServiceObserver>
      history_observation_{this};
  base::WeakPtrFactory<TabArchive> weak_factory_{this};
};

// Called from Chromium's pre-profile factory list. The service is built with
// its profile, so it hears every history deletion of a session.
void EnsureTabArchiveFactoryBuilt();

}  // namespace tangent

#endif  // TANGENT_BROWSER_ARCHIVE_TAB_ARCHIVE_H_
