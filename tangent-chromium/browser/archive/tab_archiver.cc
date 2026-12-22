// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/archive/tab_archiver.h"

#include <algorithm>
#include <utility>

#include "base/check_is_test.h"
#include "base/containers/flat_set.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/power_monitor/power_monitor.h"
#include "base/strings/string_util.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/default_clock.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/tab_contents/form_interaction_tab_helper.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/download/public/common/download_item.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/pref_service.h"
#include "components/prefs/scoped_user_pref_update.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/browser_task_traits.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/download_item_utils.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/archive/tab_archive_notice.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/session/tangent_tab_restore_scope.h"
#include "tangent/browser/surfaces/tangent_tab_capture.h"
#include "tangent/browser/tabs/display_context.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/ui/views/tangent_tabs_projection.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"
#include "tangent/browser/workspace/workspace_coordinator.h"
#include "ui/base/mojom/window_open_disposition.mojom.h"

namespace tangent {

namespace {

using workspace::TabTarget;

constexpr base::TimeDelta kCheckEvery = base::Minutes(15);
// A start or a wake has better things to do first.
constexpr base::TimeDelta kAfterStart = base::Seconds(10);
// Long enough to correct a slip in Settings.
constexpr base::TimeDelta kAfterSettingChange = base::Seconds(3);
// Closing stops here and goes on in a task of its own, so frames get through.
constexpr base::TimeDelta kCloseSlice = base::Milliseconds(3);
constexpr size_t kMaxTitleBytes = 512;

constexpr char kNoticeProfile[] = "profile";
constexpr char kNoticeTabs[] = "tabs";
constexpr char kNoticeDone[] = "done";

TangentWorkspaceService& Workspace() {
  return *TangentWorkspaceService::GetInstance();
}

bool IsQuitting() {
  return browser_shutdown::IsTryingToQuit() ||
         browser_shutdown::HasShutdownStarted();
}

base::flat_set<content::WebContents*> DownloadingPages(Profile* profile) {
  content::DownloadManager::DownloadVector downloads;
  profile->GetDownloadManager()->GetAllDownloads(&downloads);
  std::vector<content::WebContents*> pages;
  for (const download::DownloadItem* item : downloads) {
    if (item->GetState() == download::DownloadItem::IN_PROGRESS) {
      pages.push_back(content::DownloadItemUtils::GetOriginalWebContents(item));
    }
  }
  return base::flat_set<content::WebContents*>(std::move(pages));
}

// Whether a tab that wasn't in front is still doing something for the person,
// or closing it could lose something they entered.
bool IsInUse(content::WebContents* contents) {
  if (contents->IsBeingDestroyed() ||
      Workspace().IsTabDisplayedInAnyViewport(contents) ||
      TangentContentEngine::IsAudible(contents) ||
      contents->IsCurrentlyAudible() || surfaces::TabCaptureFlags(contents) ||
      contents->HasPictureInPictureVideo() ||
      contents->HasPictureInPictureDocument() ||
      contents->NeedToFireBeforeUnload() ||
      content::DevToolsAgentHost::IsDebuggerAttached(contents)) {
    return true;
  }
  tabs::TabInterface* const tab =
      tabs::TabInterface::MaybeGetFromContents(contents);
  const FormInteractionTabHelper* const forms =
      tab ? FormInteractionTabHelper::From(tab) : nullptr;
  if (forms && forms->had_form_interaction()) {
    return true;
  }
  const base::Uuid* const id = TangentTabId::Get(contents);
  return id &&
         Workspace().state().FindPeek(workspace::ProfileScopedAnchor{
             workspace::ProfileKey(ProfileRuntimeKey(
                 Profile::FromBrowserContext(contents->GetBrowserContext()))),
             workspace::TabId(id->AsLowercaseString())});
}

// The tab at `index` with its split's other panes, in order.
std::vector<content::WebContents*> PanesAt(TabStripModel* model, int index) {
  std::vector<content::WebContents*> panes;
  if (const auto split = model->GetSplitForTab(index)) {
    for (tabs::TabInterface* tab : model->GetSplitData(*split)->ListTabs()) {
      panes.push_back(tab->GetContents());
    }
  }
  if (panes.empty()) {
    panes.push_back(model->GetWebContentsAt(index));
  }
  return panes;
}

// Off the disk a tab's name can't be longer than a row could ever show.
std::string Shortened(std::string title) {
  std::string out;
  base::TruncateUTF8ToByteSize(title, kMaxTitleBytes, &out);
  return out;
}

GURL WithoutCredentials(const GURL& url) {
  if (!url.has_username() && !url.has_password()) {
    return url;
  }
  GURL::Replacements none;
  none.ClearUsername();
  none.ClearPassword();
  return url.ReplaceComponents(none);
}

void Rename(const TabTarget& target, const ArchivedPage& page) {
  const auto tab = Workspace().Resolve(target);
  if (tab && page.renamed) {
    TangentTabId::SetCustomTitle(tab.contents, page.title);
  }
}

}  // namespace

TabArchiver::Candidate::Candidate() = default;
TabArchiver::Candidate::Candidate(Candidate&&) = default;
TabArchiver::Candidate& TabArchiver::Candidate::operator=(Candidate&&) =
    default;
TabArchiver::Candidate::~Candidate() = default;

struct TabArchiver::Batch {
  Cause cause = Cause::kUnused;
  base::WeakPtr<TabArchive> archive;
  std::deque<Candidate> left;
  // Rows whose tab stayed after all.
  std::vector<base::Uuid> stayed;
  int closed = 0;
};

// static
TabArchiver* TabArchiver::GetInstance() {
  static base::NoDestructor<TabArchiver> archiver;
  return archiver.get();
}

// static
void TabArchiver::RegisterLocalStatePrefs(PrefRegistrySimple& registry) {
  registry.RegisterIntegerPref(kArchiveAfterHours,
                               kDefaultArchiveAfter.InHours());
  registry.RegisterTimePref(kArchiveSince, base::Time());
  registry.RegisterDictionaryPref(kArchiveNotice);
}

// static
bool TabArchiver::IsUnused(base::Time last_in_front,
                           base::Time since,
                           base::Time now,
                           base::TimeDelta limit) {
  return now - std::max(last_in_front, since) >= limit;
}

TabArchiver::TabArchiver() : clock_(base::DefaultClock::GetInstance()) {}
TabArchiver::~TabArchiver() = default;

void TabArchiver::AddArchive(TabArchive* archive) {
  if (archives_.empty()) {
    PrefService* const local_state = g_browser_process->local_state();
    if (local_state->GetTime(kArchiveSince).is_null()) {
      local_state->SetTime(kArchiveSince, clock_->Now());
    }
    setting_.Init(local_state);
    setting_.Add(kArchiveAfterHours,
                 base::BindRepeating(&TabArchiver::OnSettingChanged,
                                     base::Unretained(this)));
    base::PowerMonitor::GetInstance()->AddPowerSuspendObserver(this);
  }
  archives_.push_back(archive);
  CheckSoon(kAfterStart);
}

void TabArchiver::RemoveArchive(TabArchive* archive) {
  std::erase(archives_, archive);
  if (!archives_.empty()) {
    return;
  }
  // The last profile is gone: Local State goes next.
  setting_.Reset();
  check_timer_.Stop();
  check_soon_.Stop();
  notice_timer_.Stop();
  base::PowerMonitor::GetInstance()->RemovePowerSuspendObserver(this);
}

std::optional<base::TimeDelta> TabArchiver::Limit() const {
  const int hours =
      g_browser_process->local_state()->GetInteger(kArchiveAfterHours);
  return hours > 0 ? std::optional(base::Hours(hours)) : std::nullopt;
}

void TabArchiver::OnSettingChanged() {
  if (Limit()) {
    CheckSoon(kAfterSettingChange);
  } else {
    check_soon_.Stop();
    check_timer_.Stop();
  }
}

void TabArchiver::OnResume() {
  CheckSoon(kAfterStart);
}

void TabArchiver::CheckSoon(base::TimeDelta delay) {
  check_soon_.Start(FROM_HERE, delay, this, &TabArchiver::Check);
}

void TabArchiver::SetClockForTesting(const base::Clock* clock) {
  CHECK_IS_TEST();
  clock_ = clock ? clock : base::DefaultClock::GetInstance();
}

void TabArchiver::Check() {
  if (archives_.empty() || IsQuitting()) {
    return;
  }
  const base::Time now = clock_->Now();
  const std::optional<base::TimeDelta> limit = Limit();
  if (limit && !check_timer_.IsRunning()) {
    check_timer_.Start(FROM_HERE, kCheckEvery, this, &TabArchiver::Check);
  }
  for (const raw_ptr<TabArchive>& archive : archives_) {
    archive->Expire(now);
    if (limit && archive->state() == TabArchive::State::kReady) {
      CheckProfile(*archive, now, *limit);
    }
  }
}

bool TabArchiver::IsDue(content::WebContents* contents,
                        base::Time now,
                        base::TimeDelta limit) const {
  return IsUnused(contents->GetLastActiveTime(),
                  g_browser_process->local_state()->GetTime(kArchiveSince), now,
                  limit);
}

void TabArchiver::CheckProfile(TabArchive& archive,
                               base::Time now,
                               base::TimeDelta limit) {
  Profile* const profile = archive.profile();
  const TangentSavedTabBridge* const saved =
      TangentSavedTabBridge::GetForProfile(profile);
  if (!saved || !saved->ready()) {
    return;  // Which tabs are saved isn't known yet.
  }
  std::optional<base::flat_set<content::WebContents*>> downloading;
  std::vector<Candidate> candidates;
  for (const auto& [space_id, host] : Workspace().LiveSpaceHosts()) {
    if (host->GetProfile() != profile) {
      continue;
    }
    TabStripModel* const model = host->tab_strip_model();
    for (int index = 0; index < model->count();) {
      const std::vector<content::WebContents*> panes = PanesAt(model, index);
      index += panes.size();
      // A page on screen was last in front just now. Chromium notes it when
      // the page leaves the screen, which a crash would skip.
      for (content::WebContents* pane : panes) {
        if (Workspace().IsTabDisplayedInAnyViewport(pane)) {
          TangentTabId::SaveLastActiveTime(pane, base::Time::Now());
        }
      }
      if (!std::ranges::all_of(panes, [&](content::WebContents* pane) {
            return IsDue(pane, now, limit) && !IsInUse(pane);
          })) {
        continue;
      }
      if (!downloading) {
        downloading = DownloadingPages(profile);
      }
      if (std::ranges::any_of(panes, [&](content::WebContents* pane) {
            return downloading->contains(pane);
          })) {
        continue;
      }
      if (auto candidate = MakeCandidate(host, space_id, panes)) {
        candidates.push_back(std::move(*candidate));
      }
    }
  }
  if (!candidates.empty()) {
    Archive(archive, std::move(candidates), Cause::kUnused);
  }
}

std::optional<TabArchiver::Candidate> TabArchiver::MakeCandidate(
    Browser* host,
    const std::string& space_id,
    base::span<content::WebContents* const> panes) const {
  const std::optional<workspace::SpaceRecord> space =
      Workspace().FindSpace(space_id);
  const TangentSavedTabBridge* const saved =
      TangentSavedTabBridge::GetForProfile(host->GetProfile());
  if (!space || space->lifetime != workspace::SpaceLifetime::kDurable ||
      !saved || !saved->ready()) {
    return std::nullopt;
  }
  Candidate candidate;
  candidate.record.space_id = space_id;
  candidate.record.archived = clock_->Now();
  for (content::WebContents* contents : panes) {
    const base::Uuid& id = TangentTabId::GetOrCreate(contents);
    const GURL url = WithoutCredentials(contents->GetVisibleURL());
    if (in_flight_.contains(id) || !TabArchive::CanRecord(url) ||
        saved->RowForTabId(base::Uuid::ParseLowercase(space_id), id)) {
      return std::nullopt;
    }
    const content::NavigationEntry* const entry =
        contents->GetController().GetLastCommittedEntry();
    const base::Time visited = entry ? entry->GetTimestamp() : base::Time();
    candidate.record.pages.push_back(ArchivedPage{
        .tab_id = id,
        .url = url,
        .title = Shortened(TabRowTitle(contents)),
        .renamed = !TangentTabId::CustomTitle(contents).empty(),
        .visited = visited.is_null() ? contents->GetLastActiveTime() : visited,
        .popup = contents->GetOriginalWindowOpenDisposition() ==
                 ui::mojom::WindowOpenDisposition::kNewPopup,
    });
    candidate.panes.push_back(TabTarget{
        space->profile_key, workspace::TabId(id.AsLowercaseString())});
  }
  TabStripModel* const model = host->tab_strip_model();
  const auto split =
      model->GetSplitForTab(model->GetIndexOfWebContents(panes.front()));
  if (split && panes.size() > 1) {
    const split_tabs::SplitTabVisualData* const look =
        model->GetSplitData(*split)->visual_data();
    candidate.record.stacked =
        look->split_layout() == split_tabs::SplitTabLayout::kStacked;
    candidate.record.ratio = look->split_ratio();
  }
  return candidate;
}

bool TabArchiver::CanArchive(const TabTarget& target) const {
  const auto tab = Workspace().Resolve(target);
  const TabArchive* const archive =
      tab && tab.space_id && !tab.is_favorite
          ? TabArchive::GetForProfile(tab.host->GetProfile())
          : nullptr;
  return archive && archive->state() != TabArchive::State::kUnavailable &&
         MakeCandidate(tab.host, tab.space_id->value(), {{tab.contents.get()}});
}

std::vector<TabTarget> TabArchiver::ArchiveTabs(
    base::span<const TabTarget> targets) {
  std::vector<TabTarget> rest;
  std::vector<Candidate> candidates;
  TabArchive* archive = nullptr;
  std::set<TabTarget> taken;
  for (const TabTarget& target : targets) {
    if (taken.contains(target)) {
      continue;
    }
    const auto tab = Workspace().Resolve(target);
    if (!tab) {
      continue;  // It closed while the menu was up.
    }
    if (in_flight_.contains(TangentTabId::GetOrCreate(tab.contents))) {
      continue;  // The timed check is archiving it right now.
    }
    TabArchive* const own =
        tab.space_id && !tab.is_favorite
            ? TabArchive::GetForProfile(tab.host->GetProfile())
            : nullptr;
    if (!own || own->state() == TabArchive::State::kUnavailable) {
      rest.push_back(target);
      continue;
    }
    TabStripModel* const model = tab.host->tab_strip_model();
    std::vector<content::WebContents*> panes =
        PanesAt(model, model->GetIndexOfWebContents(tab.contents));
    // A split is one row only when all of it was chosen.
    if (!std::ranges::all_of(panes, [&](content::WebContents* pane) {
          const TabTarget one{
              target.profile_key,
              workspace::TabId(
                  TangentTabId::GetOrCreate(pane).AsLowercaseString())};
          return std::ranges::contains(targets, one);
        })) {
      panes = {tab.contents};
    }
    std::optional<Candidate> candidate =
        MakeCandidate(tab.host, tab.space_id->value(), panes);
    if (!candidate && panes.size() > 1) {
      panes = {tab.contents};
      candidate = MakeCandidate(tab.host, tab.space_id->value(), panes);
    }
    if (!candidate) {
      rest.push_back(target);
      continue;
    }
    taken.insert(candidate->panes.begin(), candidate->panes.end());
    // One menu works on one window's space, so on one profile.
    archive = own;
    candidates.push_back(std::move(*candidate));
  }
  if (!candidates.empty()) {
    Archive(*archive, std::move(candidates), Cause::kPerson);
  }
  return rest;
}

void TabArchiver::Archive(TabArchive& archive,
                          std::vector<Candidate> candidates,
                          Cause cause) {
  auto batch = std::make_unique<Batch>();
  batch->cause = cause;
  batch->archive = archive.AsWeakPtr();
  TabArchive::Entries records;
  for (Candidate& candidate : candidates) {
    records.push_back(candidate.record);
    for (const ArchivedPage& page : candidate.record.pages) {
      in_flight_.insert(page.tab_id);
    }
    batch->left.push_back(std::move(candidate));
  }
  archive.Add(std::move(records),
              base::BindOnce(&TabArchiver::OnRecorded,
                             weak_factory_.GetWeakPtr(), std::move(batch)));
}

void TabArchiver::OnRecorded(std::unique_ptr<Batch> batch, bool saved) {
  if (saved) {
    CloseSome(std::move(batch));
    return;
  }
  for (const Candidate& candidate : batch->left) {
    for (const ArchivedPage& page : candidate.record.pages) {
      in_flight_.erase(page.tab_id);
    }
    if (batch->cause == Cause::kPerson) {
      // They asked for the tab to go. Recently Closed has it.
      for (const TabTarget& pane : candidate.panes) {
        Workspace().CloseTab(pane);
      }
    }
  }
}

void TabArchiver::CloseSome(std::unique_ptr<Batch> batch) {
  const base::TimeTicks start = base::TimeTicks::Now();
  const std::optional<base::TimeDelta> limit = Limit();
  while (!batch->left.empty() && base::TimeTicks::Now() - start < kCloseSlice) {
    const Candidate candidate = std::move(batch->left.front());
    batch->left.pop_front();
    for (const ArchivedPage& page : candidate.record.pages) {
      in_flight_.erase(page.tab_id);
    }
    // Between the check and now the tab may have been used, saved or closed.
    const bool still_goes =
        batch->archive && !IsQuitting() &&
        (batch->cause == Cause::kPerson ||
         (limit &&
          std::ranges::all_of(candidate.panes, [&](const TabTarget& pane) {
            const auto tab = Workspace().Resolve(pane);
            const auto index = &pane - candidate.panes.data();
            const TangentSavedTabBridge* const saved =
                tab ? TangentSavedTabBridge::GetForProfile(
                          tab.host->GetProfile())
                    : nullptr;
            return tab && tab.space_id && !tab.is_favorite && saved &&
                   saved->ready() &&
                   !saved->RowForTabId(
                       base::Uuid::ParseLowercase(tab.space_id->value()),
                       candidate.record.pages[index].tab_id) &&
                   IsDue(tab.contents, clock_->Now(), *limit) &&
                   !IsInUse(tab.contents);
          })));
    bool closed = false;
    if (still_goes) {
      for (const TabTarget& pane : candidate.panes) {
        // A morning's worth of unused tabs would push the ones a person
        // closed out of Recently Closed.
        closed |= Workspace().CloseTab(
            pane, /*reopenable=*/batch->cause == Cause::kPerson);
      }
    }
    if (closed) {
      batch->closed += candidate.panes.size();
    } else {
      batch->stayed.push_back(candidate.record.id());
    }
  }
  longest_close_ = std::max(longest_close_, base::TimeTicks::Now() - start);
  if (!batch->left.empty()) {
    PostCloseSome(std::move(batch));
    return;
  }
  if (!batch->archive) {
    return;
  }
  if (!batch->stayed.empty()) {
    batch->archive->Remove(std::move(batch->stayed));
  }
  if (batch->cause == Cause::kUnused && batch->closed) {
    CountForNotice(*batch->archive, batch->closed);
  }
}

void TabArchiver::PostCloseSome(std::unique_ptr<Batch> batch) {
  // Input and frames go first, but a busy page can't hold this up for good.
  content::GetUIThreadTaskRunner({base::TaskPriority::USER_VISIBLE})
      ->PostTask(FROM_HERE,
                 base::BindOnce(&TabArchiver::CloseSome,
                                weak_factory_.GetWeakPtr(), std::move(batch)));
}

void TabArchiver::Restore(Profile* profile,
                          const base::Uuid& id,
                          const std::string& viewport_id,
                          RestoreDone done) {
  TabArchive* const archive = TabArchive::GetForProfile(profile);
  const ArchivedTab* const found = archive ? archive->Find(id) : nullptr;
  if (!found) {
    return;  // Its row is on its way out.
  }
  const auto [waiting, started] = restoring_.try_emplace(id);
  if (done) {
    waiting->second.push_back(std::move(done));
  }
  if (!started) {
    return;
  }
  const ArchivedTab tab = *found;
  const std::string space_id =
      ResolveRestoreSpace(ProfileRuntimeKey(profile), tab.space_id,
                          Workspace().CommittedSpaceId(viewport_id));
  if (space_id.empty()) {
    LOG(WARNING) << "tangent-diag: archived tab has no space to open in";
    EndRestore(id, /*opened=*/false);
    return;
  }
  if (tab.pages.size() == 1) {
    OpenPages(profile->GetWeakPtr(), tab, space_id, viewport_id, {});
    return;
  }
  ShowSpaceForRestore(
      profile, space_id, viewport_id,
      base::BindOnce(&TabArchiver::OnSpaceShown, weak_factory_.GetWeakPtr(),
                     profile->GetWeakPtr(), tab, space_id));
}

void TabArchiver::OnSpaceShown(base::WeakPtr<Profile> profile,
                               ArchivedTab tab,
                               std::string space_id,
                               std::string viewport_id) {
  if (!profile) {
    FinishRestore(profile, tab, /*restored=*/false);
    return;
  }
  if (viewport_id.empty()) {
    OpenPages(profile, std::move(tab), space_id, viewport_id, {});
    return;
  }
  const workspace::ProfileKey key(ProfileRuntimeKey(profile.get()));
  workspace::SavedSplitPresentation split;
  split.layout = tab.stacked ? workspace::SplitLayout::kStacked
                             : workspace::SplitLayout::kSideBySide;
  split.ratio = tab.ratio;
  for (const ArchivedPage& page : tab.pages) {
    split.panes.push_back(
        {workspace::TabId(base::Uuid::GenerateRandomV4().AsLowercaseString()),
         page.url.spec()});
  }
  const std::vector<workspace::SavedSplitPresentation::Pane> panes =
      split.panes;
  Workspace().PresentSavedSplit(
      viewport_id, key, std::move(split),
      base::BindOnce(
          [](base::WeakPtr<TabArchiver> self, base::WeakPtr<Profile> profile,
             ArchivedTab tab, std::string space_id, std::string viewport_id,
             workspace::ProfileKey key,
             std::vector<workspace::SavedSplitPresentation::Pane> panes,
             workspace::TabSelectionOutcome outcome) {
            if (!self) {
              return;
            }
            if (outcome != workspace::TabSelectionOutcome::kSelected) {
              // No room for a split there: its pages come back as tabs.
              self->OpenPages(profile, std::move(tab), space_id, viewport_id,
                              {});
              return;
            }
            for (size_t i = 0; i < panes.size(); ++i) {
              Rename(TabTarget{key, panes[i].tab_id}, tab.pages[i]);
            }
            self->FinishRestore(profile, tab, /*restored=*/true);
          },
          weak_factory_.GetWeakPtr(), profile, std::move(tab), space_id,
          viewport_id, key, panes));
}

void TabArchiver::OpenPages(base::WeakPtr<Profile> profile,
                            ArchivedTab tab,
                            std::string space_id,
                            std::string viewport_id,
                            std::vector<TabTarget> opened) {
  if (!profile) {
    FinishRestore(profile, tab, /*restored=*/false);
    return;
  }
  if (opened.size() == tab.pages.size()) {
    PresentRestoredTab(profile.get(), space_id, opened.front(), viewport_id);
    FinishRestore(profile, tab, /*restored=*/true);
    return;
  }
  const GURL url = tab.pages[opened.size()].url;
  const std::string space = space_id;
  Workspace().OpenTabInSpace(
      space, url,
      base::BindOnce(
          [](base::WeakPtr<TabArchiver> self, base::WeakPtr<Profile> profile,
             ArchivedTab tab, std::string space_id, std::string viewport_id,
             std::vector<TabTarget> opened, std::optional<TabTarget> target) {
            if (!self) {
              return;
            }
            if (!target) {
              // The row stays: nothing is lost, and it can be tried again.
              self->FinishRestore(profile, tab, /*restored=*/false);
              return;
            }
            Rename(*target, tab.pages[opened.size()]);
            opened.push_back(*std::move(target));
            self->OpenPages(profile, std::move(tab), std::move(space_id),
                            std::move(viewport_id), std::move(opened));
          },
          weak_factory_.GetWeakPtr(), profile, std::move(tab),
          std::move(space_id), std::move(viewport_id), std::move(opened)));
}

void TabArchiver::FinishRestore(base::WeakPtr<Profile> profile,
                                const ArchivedTab& tab,
                                bool restored) {
  TabArchive* const archive =
      profile ? TabArchive::GetForProfile(profile.get()) : nullptr;
  if (!restored || !archive) {
    LOG(WARNING) << "tangent-diag: archived tab couldn't be opened";
    EndRestore(tab.id(), restored);
    return;
  }
  // Until the record is gone, one more press must not open a second tab.
  archive->Remove({tab.id()},
                  base::BindOnce(
                      [](base::WeakPtr<TabArchiver> self, base::Uuid id, bool) {
                        if (self) {
                          self->EndRestore(id, /*opened=*/true);
                        }
                      },
                      weak_factory_.GetWeakPtr(), tab.id()));
}

void TabArchiver::EndRestore(const base::Uuid& id, bool opened) {
  auto ended = restoring_.extract(id);
  if (ended.empty()) {
    return;
  }
  for (RestoreDone& done : ended.mapped()) {
    std::move(done).Run(opened);
  }
}

void TabArchiver::OnTabStays(content::WebContents* contents) {
  OnTabIsBack(contents);
}

void TabArchiver::OnTabIsBack(content::WebContents* contents) {
  const base::Uuid* const id = TangentTabId::Get(contents);
  TabArchive* const archive =
      id && !archives_.empty()
          ? TabArchive::GetForProfile(
                Profile::FromBrowserContext(contents->GetBrowserContext()))
          : nullptr;
  if (archive) {
    archive->ForgetTab(*id);
  }
}

void TabArchiver::OnTabShown() {
  if (archives_.empty() || notice_timer_.IsRunning() ||
      !g_browser_process->local_state()
           ->GetDict(kArchiveNotice)
           .contains(kNoticeTabs)) {
    return;
  }
  // After the change of tab that brought this has landed.
  notice_timer_.Start(FROM_HERE, base::Seconds(1), this,
                      &TabArchiver::ShowNotice);
}

void TabArchiver::CountForNotice(TabArchive& archive, int tabs) {
  const std::string profile = ProfileRuntimeKey(archive.profile());
  {
    ScopedDictPrefUpdate notice(g_browser_process->local_state(),
                                kArchiveNotice);
    const std::string* const first = notice->FindString(kNoticeProfile);
    if (notice->contains(kNoticeDone) || (first && *first != profile)) {
      return;
    }
    notice->Set(kNoticeProfile, profile);
    notice->Set(kNoticeTabs, notice->FindInt(kNoticeTabs).value_or(0) + tabs);
  }
  ShowNotice();
}

void TabArchiver::ShowNotice() {
  const base::DictValue& notice =
      g_browser_process->local_state()->GetDict(kArchiveNotice);
  const std::string* const profile = notice.FindString(kNoticeProfile);
  const std::optional<int> tabs = notice.FindInt(kNoticeTabs);
  if (!profile || !tabs || IsQuitting()) {
    return;
  }
  // In a window whose Archive has the tabs. Without a page on screen it waits
  // for the next one (OnTabShown).
  DisplayContextRegistry* const windows = DisplayContextRegistry::GetInstance();
  for (const DisplayContext& context : windows->AllByFocusRecency()) {
    if (context.contents && context.profile &&
        ProfileRuntimeKey(context.profile) == *profile &&
        windows->IsCommitted(context)) {
      TabArchiveNotice::Show(context.contents, *tabs,
                             Limit().value_or(kDefaultArchiveAfter),
                             base::BindOnce(&TabArchiver::OnNoticeAnswered,
                                            weak_factory_.GetWeakPtr()));
      return;
    }
  }
}

void TabArchiver::OnNoticeAnswered() {
  // Tabs also go when the app quits. Then nobody answered, and the next start
  // says it again.
  if (IsQuitting() || archives_.empty()) {
    return;
  }
  g_browser_process->local_state()->SetDict(
      kArchiveNotice, base::DictValue().Set(kNoticeDone, true));
}

}  // namespace tangent
