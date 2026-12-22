// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/archive/tab_archive.h"

#include <algorithm>
#include <functional>
#include <optional>
#include <set>
#include <string_view>
#include <utility>

#include "base/containers/flat_set.h"
#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/json/values_util.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/task/thread_pool.h"
#include "base/values.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/profiles/profile_keyed_service_factory.h"
#include "components/history/core/browser/history_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "url/url_constants.h"

namespace tangent {

namespace {

constexpr base::FilePath::CharType kFileName[] =
    FILE_PATH_LITERAL("Tangent Tab Archive");
constexpr int kVersion = 1;
constexpr size_t kMaxPages = 4;

base::DictValue ToValue(const ArchivedTab& tab) {
  base::ListValue pages;
  for (const ArchivedPage& page : tab.pages) {
    auto value = base::DictValue()
                     .Set("tab", page.tab_id.AsLowercaseString())
                     .Set("url", page.url.spec())
                     .Set("title", page.title)
                     .Set("renamed", page.renamed)
                     .Set("visited", base::TimeToValue(page.visited));
    if (page.popup) {
      value.Set("popup", true);
    }
    pages.Append(std::move(value));
  }
  return base::DictValue()
      .Set("space", tab.space_id)
      .Set("archived", base::TimeToValue(tab.archived))
      .Set("pages", std::move(pages))
      .Set("stacked", tab.stacked)
      .Set("ratio", tab.ratio);
}

std::optional<ArchivedTab> FromValue(const base::Value& value) {
  const base::DictValue* dict = value.GetIfDict();
  const std::string* space = dict ? dict->FindString("space") : nullptr;
  const base::ListValue* pages = dict ? dict->FindList("pages") : nullptr;
  const std::optional<base::Time> archived =
      dict ? base::ValueToTime(dict->Find("archived")) : std::nullopt;
  if (!space || !pages || !archived || pages->empty() ||
      pages->size() > kMaxPages) {
    return std::nullopt;
  }
  ArchivedTab tab;
  tab.space_id = *space;
  tab.archived = *archived;
  tab.stacked = dict->FindBool("stacked").value_or(false);
  const double ratio = dict->FindDouble("ratio").value_or(0.5);
  tab.ratio = ratio > 0.0 && ratio < 1.0 ? ratio : 0.5;
  for (const base::Value& entry : *pages) {
    const base::DictValue* page = entry.GetIfDict();
    const std::string* id = page ? page->FindString("tab") : nullptr;
    const std::string* url = page ? page->FindString("url") : nullptr;
    const std::string* title = page ? page->FindString("title") : nullptr;
    if (!id || !url || !title) {
      return std::nullopt;
    }
    ArchivedPage out;
    out.tab_id = base::Uuid::ParseLowercase(*id);
    out.url = GURL(*url);
    out.title = *title;
    out.renamed = page->FindBool("renamed").value_or(false);
    out.visited =
        base::ValueToTime(page->Find("visited")).value_or(tab.archived);
    out.popup = page->FindBool("popup").value_or(false);
    if (!out.tab_id.is_valid() || !TabArchive::CanRecord(out.url)) {
      return std::nullopt;
    }
    tab.pages.push_back(std::move(out));
  }
  return tab;
}

// Removes the pages `gone` names, and rows left without a page.
template <typename Gone>
void ErasePages(TabArchive::Entries& entries, Gone gone) {
  for (ArchivedTab& tab : entries) {
    std::erase_if(tab.pages, gone);
  }
  std::erase_if(entries,
                [](const ArchivedTab& tab) { return tab.pages.empty(); });
}

bool IsExpired(const ArchivedTab& tab, base::Time now) {
  return now - tab.archived >= TabArchive::kKeepFor;
}

class TabArchiveFactory : public ProfileKeyedServiceFactory {
 public:
  static TabArchiveFactory* GetInstance() {
    static base::NoDestructor<TabArchiveFactory> instance;
    return instance.get();
  }

  static TabArchive* GetForProfile(Profile* profile) {
    return profile
               ? static_cast<TabArchive*>(
                     GetInstance()->GetServiceForBrowserContext(profile, true))
               : nullptr;
  }

 private:
  friend class base::NoDestructor<TabArchiveFactory>;

  TabArchiveFactory()
      : ProfileKeyedServiceFactory(
            "TangentTabArchive",
            ProfileSelections::Builder()
                .WithRegular(ProfileSelection::kOriginalOnly)
                .WithGuest(ProfileSelection::kNone)
                .WithSystem(ProfileSelection::kNone)
                .Build()) {
    DependsOn(HistoryServiceFactory::GetInstance());
  }
  ~TabArchiveFactory() override = default;

  std::unique_ptr<KeyedService> BuildServiceInstanceForBrowserContext(
      content::BrowserContext* context) const override {
    Profile* profile = Profile::FromBrowserContext(context);
    auto archive = std::make_unique<TabArchive>(
        profile, profile->GetPath(),
        HistoryServiceFactory::GetForProfile(
            profile, ServiceAccessType::EXPLICIT_ACCESS));
    TabArchiver::GetInstance()->AddArchive(archive.get());
    return archive;
  }
  bool ServiceIsCreatedWithBrowserContext() const override { return true; }
  bool ServiceIsNULLWhileTesting() const override { return true; }
};

}  // namespace

void EnsureTabArchiveFactoryBuilt() {
  TabArchiveFactory::GetInstance();
}

ArchivedTab::ArchivedTab() = default;
ArchivedTab::ArchivedTab(const ArchivedTab&) = default;
ArchivedTab::ArchivedTab(ArchivedTab&&) = default;
ArchivedTab& ArchivedTab::operator=(const ArchivedTab&) = default;
ArchivedTab& ArchivedTab::operator=(ArchivedTab&&) = default;
ArchivedTab::~ArchivedTab() = default;

TabArchive::Change::Change(Mutation mutation, Done done)
    : mutation(std::move(mutation)), done(std::move(done)) {}
TabArchive::Change::Change(Change&&) = default;
TabArchive::Change& TabArchive::Change::operator=(Change&&) = default;
TabArchive::Change::~Change() = default;

// static
TabArchive* TabArchive::GetForProfile(Profile* profile) {
  return TabArchiveFactory::GetForProfile(profile);
}

TabArchive::TabArchive(Profile* profile,
                       const base::FilePath& folder,
                       history::HistoryService* history)
    : profile_(profile),
      file_(folder.Append(kFileName)),
      // A quit waits for a write that has started: the tab it records may be
      // about to close.
      file_runner_(base::ThreadPool::CreateSequencedTaskRunner(
          {base::MayBlock(), base::TaskPriority::USER_VISIBLE,
           base::TaskShutdownBehavior::BLOCK_SHUTDOWN})),
      saved_(base::MakeRefCounted<Saved>()) {
  if (history) {
    history_observation_.Observe(history);
  }
  file_runner_->PostTaskAndReplyWithResult(
      FROM_HERE, base::BindOnce(&TabArchive::Load, file_, base::Time::Now()),
      base::BindOnce(&TabArchive::OnLoaded, weak_factory_.GetWeakPtr()));
}

TabArchive::~TabArchive() = default;

// static
bool TabArchive::CanRecord(const GURL& url) {
  return url.is_valid() && url.spec().size() <= kMaxUrlBytes &&
         !url.SchemeIs(url::kAboutScheme) && !url.SchemeIs(url::kBlobScheme) &&
         !url.SchemeIs(url::kFileSystemScheme) &&
         !url.SchemeIs(url::kJavaScriptScheme) &&
         !url.SchemeIs(url::kDataScheme);
}

const ArchivedTab* TabArchive::Find(const base::Uuid& id) const {
  const auto it = std::ranges::find(entries(), id, &ArchivedTab::id);
  return it == entries().end() ? nullptr : &*it;
}

void TabArchive::Add(Entries added, Done done) {
  Mutate(base::BindOnce(
             [](Entries added, Entries& entries) {
               // The same tab again replaces its record (a crash between the
               // record and the close, then archived once more).
               base::flat_set<base::Uuid> ids;
               for (const ArchivedTab& tab : added) {
                 for (const ArchivedPage& page : tab.pages) {
                   ids.insert(page.tab_id);
                 }
               }
               ErasePages(entries, [&](const ArchivedPage& page) {
                 return ids.contains(page.tab_id);
               });
               entries.insert(entries.begin(),
                              std::make_move_iterator(added.begin()),
                              std::make_move_iterator(added.end()));
               // Those from another Mac can be older than what is here.
               std::ranges::stable_sort(entries, std::ranges::greater(),
                                        &ArchivedTab::archived);
               if (entries.size() > kMaxEntries) {
                 entries.erase(entries.begin() + kMaxEntries, entries.end());
               }
             },
             std::move(added)),
         std::move(done));
}

void TabArchive::Remove(std::vector<base::Uuid> ids, Done done) {
  Mutate(base::BindOnce(
             [](base::flat_set<base::Uuid> ids, Entries& entries) {
               std::erase_if(entries, [&](const ArchivedTab& tab) {
                 return ids.contains(tab.id());
               });
             },
             base::flat_set<base::Uuid>(std::move(ids))),
         std::move(done));
}

void TabArchive::Clear(Done done) {
  Mutate(base::BindOnce([](Entries& entries) { entries.clear(); }),
         std::move(done));
}

void TabArchive::ForgetTab(const base::Uuid& tab_id) {
  if (state_ == State::kReady && !writing_ &&
      !std::ranges::any_of(entries(), [&](const ArchivedTab& tab) {
        return std::ranges::contains(tab.pages, tab_id, &ArchivedPage::tab_id);
      })) {
    return;
  }
  Mutate(base::BindOnce(
             [](base::Uuid tab_id, Entries& entries) {
               ErasePages(entries, [&](const ArchivedPage& page) {
                 return page.tab_id == tab_id;
               });
             },
             tab_id),
         {});
}

void TabArchive::Expire(base::Time now) {
  if (state_ != State::kReady ||
      !std::ranges::any_of(entries(), [&](const ArchivedTab& tab) {
        return IsExpired(tab, now);
      })) {
    return;
  }
  Mutate(base::BindOnce(
             [](base::Time now, Entries& entries) {
               std::erase_if(entries, [&](const ArchivedTab& tab) {
                 return IsExpired(tab, now);
               });
             },
             now),
         {});
}

void TabArchive::AddObserver(Observer* observer) {
  observers_.AddObserver(observer);
}

void TabArchive::RemoveObserver(Observer* observer) {
  observers_.RemoveObserver(observer);
}

void TabArchive::FlushForTesting(base::OnceClosure done) {
  Mutate(base::DoNothing(), base::IgnoreArgs<bool>(std::move(done)));
}

void TabArchive::Shutdown() {
  if (profile_) {
    TabArchiver::GetInstance()->RemoveArchive(this);
  }
  for (Observer& observer : observers_) {
    observer.OnTabArchiveShutdown();
  }
  history_observation_.Reset();
  weak_factory_.InvalidateWeakPtrs();
  // Changes that waited for the first read or for the running write still
  // reach the disk: a cleared history must not come back. Nobody is left to
  // hear about them.
  if (state_ == State::kUnavailable || waiting_.empty()) {
    return;
  }
  std::vector<Mutation> mutations;
  for (Change& change : std::exchange(waiting_, {})) {
    mutations.push_back(std::move(change.mutation));
  }
  file_runner_->PostTask(FROM_HERE,
                         base::BindOnce(
                             [](const base::FilePath& file, base::Time now,
                                std::vector<Mutation> mutations) {
                               Loaded loaded = Load(file, now);
                               if (loaded.state == State::kReady) {
                                 Write(file, std::move(loaded.saved),
                                       std::move(mutations),
                                       /*fail=*/false);
                               }
                             },
                             file_, base::Time::Now(), std::move(mutations)));
}

void TabArchive::OnHistoryDeletions(
    history::HistoryService* history_service,
    const history::DeletionInfo& deletion_info) {
  if (deletion_info.is_from_expiration()) {
    return;
  }
  if (deletion_info.IsAllHistory()) {
    if (state_ == State::kUnavailable) {
      // Addresses in a file this version can't read are history all the same.
      state_ = State::kLoading;
      file_runner_->PostTaskAndReplyWithResult(
          FROM_HERE,
          base::BindOnce(
              [](const base::FilePath& file, base::Time now) {
                base::DeleteFile(file);
                return Load(file, now);
              },
              file_, base::Time::Now()),
          base::BindOnce(&TabArchive::OnLoaded, weak_factory_.GetWeakPtr()));
      return;
    }
    Clear();
    return;
  }
  // Chromium's rule for the tabs of Recently Closed
  // (chrome/browser/browsing_data/navigation_entry_remover.cc).
  const history::DeletionTimeRange& range = deletion_info.time_range();
  if (range.IsValid()) {
    Mutate(base::BindOnce(
               [](base::Time begin, base::Time end,
                  std::optional<std::set<GURL>> urls, Entries& entries) {
                 ErasePages(entries, [&](const ArchivedPage& page) {
                   return begin <= page.visited &&
                          (page.visited < end || end.is_null()) &&
                          (!urls || urls->contains(page.url));
                 });
               },
               range.begin(), range.end(), deletion_info.restrict_urls()),
           {});
    return;
  }
  std::vector<GURL> urls;
  for (const history::URLRow& row : deletion_info.deleted_rows()) {
    urls.push_back(row.url());
  }
  if (urls.empty()) {
    return;
  }
  Mutate(base::BindOnce(
             [](base::flat_set<GURL> urls, Entries& entries) {
               ErasePages(entries, [&](const ArchivedPage& page) {
                 return urls.contains(page.url);
               });
             },
             base::flat_set<GURL>(std::move(urls))),
         {});
}

void TabArchive::HistoryServiceBeingDeleted(history::HistoryService*) {
  history_observation_.Reset();
}

// static
TabArchive::Loaded TabArchive::Load(const base::FilePath& file,
                                    base::Time now) {
  Loaded loaded{State::kReady, base::MakeRefCounted<Saved>()};
  if (!base::PathExists(file)) {
    return loaded;
  }
  std::string json;
  if (!base::ReadFileToString(file, &json)) {
    LOG(ERROR) << "tangent-diag: tab archive can't be read";
    loaded.state = State::kUnavailable;
    return loaded;
  }
  const std::optional<base::DictValue> root =
      base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
  const base::ListValue* tabs = root ? root->FindList("tabs") : nullptr;
  if (root && root->FindInt("version").value_or(0) > kVersion) {
    LOG(ERROR) << "tangent-diag: tab archive is from a newer version";
    loaded.state = State::kUnavailable;
    return loaded;
  }
  if (!tabs) {
    LOG(ERROR) << "tangent-diag: tab archive is damaged; starting empty";
    return loaded;
  }
  loaded.found = true;
  for (const base::Value& value : *tabs) {
    std::optional<ArchivedTab> tab = FromValue(value);
    if (tab && !IsExpired(*tab, now) &&
        loaded.saved->data.size() < kMaxEntries) {
      loaded.saved->data.push_back(std::move(*tab));
    }
  }
  return loaded;
}

// static
scoped_refptr<TabArchive::Saved> TabArchive::Write(
    const base::FilePath& file,
    scoped_refptr<Saved> saved,
    std::vector<Mutation> mutations,
    bool fail) {
  auto next = base::MakeRefCounted<Saved>(saved->data);
  for (Mutation& mutation : mutations) {
    std::move(mutation).Run(next->data);
  }
  if (next->data == saved->data) {
    return saved;
  }
  base::ListValue tabs;
  for (const ArchivedTab& tab : next->data) {
    tabs.Append(ToValue(tab));
  }
  const std::optional<std::string> json = base::WriteJson(
      base::DictValue().Set("version", kVersion).Set("tabs", std::move(tabs)));
  if (fail || !json ||
      !base::ImportantFileWriter::WriteFileAtomically(file, *json,
                                                      "TangentTabArchive")) {
    LOG(ERROR) << "tangent-diag: tab archive can't be written";
    return nullptr;
  }
  return next;
}

void TabArchive::Mutate(Mutation mutation, Done done) {
  waiting_.emplace_back(std::move(mutation), std::move(done));
  StartWrite();
}

void TabArchive::StartWrite() {
  if (writing_ || waiting_.empty() || state_ == State::kLoading) {
    return;
  }
  std::vector<Mutation> mutations;
  std::vector<Done> done;
  for (Change& change : std::exchange(waiting_, {})) {
    mutations.push_back(std::move(change.mutation));
    done.push_back(std::move(change.done));
  }
  writing_ = true;
  if (state_ == State::kUnavailable) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TabArchive::OnWritten, weak_factory_.GetWeakPtr(),
                       std::move(done), scoped_refptr<Saved>()));
    return;
  }
  file_runner_->PostTaskAndReplyWithResult(
      FROM_HERE,
      base::BindOnce(&TabArchive::Write, file_, saved_, std::move(mutations),
                     std::exchange(fail_next_write_for_testing_, false)),
      base::BindOnce(&TabArchive::OnWritten, weak_factory_.GetWeakPtr(),
                     std::move(done)));
}

void TabArchive::OnLoaded(Loaded loaded) {
  state_ = loaded.state;
  found_ = loaded.found;
  saved_ = std::move(loaded.saved);
  for (Observer& observer : observers_) {
    observer.OnTabArchiveChanged();
  }
  StartWrite();
}

void TabArchive::OnWritten(std::vector<Done> done, scoped_refptr<Saved> saved) {
  writing_ = false;
  const bool ok = !!saved;
  const bool changed = ok && saved != saved_;
  if (changed) {
    saved_ = std::move(saved);
  }
  const base::WeakPtr<TabArchive> self = weak_factory_.GetWeakPtr();
  if (changed) {
    for (Observer& observer : observers_) {
      observer.OnTabArchiveChanged();
    }
  }
  for (Done& callback : done) {
    if (callback) {
      std::move(callback).Run(ok);
    }
  }
  if (self) {
    StartWrite();
  }
}

}  // namespace tangent
