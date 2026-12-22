// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_ARCHIVE_REPORTER_H_
#define TANGENT_BROWSER_SYNC_ARCHIVE_REPORTER_H_

#include <memory>
#include <string>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "base/values.h"
#include "tangent/browser/archive/tab_archive.h"

namespace tangent {
struct SyncPort;
namespace observed {
struct Archive;
}

// Connects one profile's TabArchive to the account. TabArchive owns what is
// archived here, and changes only through Add and ForgetTab. Each saved list
// goes to sync/chromium/src/archived.rs, which compares it with the account
// and answers with what is missing or has to go. The next saved list is the
// receipt, so nothing else is confirmed and nothing is sent back.
class ArchiveReporter : public TabArchive::Observer {
 public:
  // Whether this space still exists here.
  using HasSpace = base::RepeatingCallback<bool(const std::string&)>;

  ArchiveReporter(const SyncPort& port,
                  const std::string& profile,
                  TabArchive& archive,
                  HasSpace has_space,
                  base::RepeatingClosure failed);
  ArchiveReporter(const ArchiveReporter&) = delete;
  ArchiveReporter& operator=(const ArchiveReporter&) = delete;
  ~ArchiveReporter() override;

  // TabArchive::Observer:
  void OnTabArchiveChanged() override;
  void OnTabArchiveShutdown() override;

 private:
  void Receive(std::string reply);
  void Apply(const base::DictValue& changes);

  raw_ptr<TabArchive> archive_;
  const HasSpace has_space_;
  const base::RepeatingClosure failed_;
  std::unique_ptr<observed::Archive, void (*)(observed::Archive*)> channel_;
  // The last list that was given. An answer to an earlier one is out of date.
  int number_ = 0;
  base::ScopedObservation<TabArchive, TabArchive::Observer> observation_{this};
  base::WeakPtrFactory<ArchiveReporter> weak_{this};
};

}  // namespace tangent
#endif  // TANGENT_BROWSER_SYNC_ARCHIVE_REPORTER_H_
