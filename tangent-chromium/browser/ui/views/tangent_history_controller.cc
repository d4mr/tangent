// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_history_controller.h"

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <utility>
#include <vector>

#include "base/containers/span.h"
#include "base/functional/bind.h"
#include "base/i18n/string_search.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/navigation_handle.h"
#include "content/public/browser/reload_type.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "url/gurl.h"

namespace tangent {

namespace {

// A page that loads reports its visit and then its title.
constexpr base::TimeDelta kCatchUpDelay = base::Milliseconds(300);

// The archived tab each row's visit belongs to, or null. That visit is the
// page's latest one up to when the tab was archived. A row stands for all of a
// day's visits and has the time of the last, so the day the tab was on the
// page counts too. `rows` and `tabs` are newest first; where two tabs meet on
// a row, the later one has it.
std::vector<const ArchivedTab*> TabsOfRows(
    base::span<const TangentHistoryPager::Row> rows,
    const TabArchive::Entries& tabs) {
  std::vector<const ArchivedTab*> marks(rows.size());
  std::map<GURL, std::vector<size_t>> rows_of;
  for (size_t i = 0; i < rows.size(); ++i) {
    rows_of[rows[i].url].push_back(i);
  }
  for (const ArchivedTab& tab : tabs) {
    for (const ArchivedPage& page : tab.pages) {
      const auto found = rows_of.find(page.url);
      if (found == rows_of.end()) {
        continue;
      }
      const base::Time day = page.visited.LocalMidnight();
      const auto row = std::ranges::find_if(found->second, [&](size_t i) {
        return rows[i].visit_time <= tab.archived ||
               rows[i].visit_time.LocalMidnight() == day;
      });
      if (row != found->second.end() && !marks[*row]) {
        marks[*row] = &tab;
      }
    }
  }
  return marks;
}

bool Matches(
    const ArchivedTab& tab,
    base::i18n::FixedPatternStringSearchIgnoringCaseAndAccents& query) {
  return std::ranges::any_of(tab.pages, [&](const ArchivedPage& page) {
    return query.Search(base::UTF8ToUTF16(page.title), nullptr, nullptr) ||
           query.Search(base::UTF8ToUTF16(page.url.spec()), nullptr, nullptr);
  });
}

// A tab's row where only archived tabs are listed; a split's has the names of
// all its pages.
GpuiHistoryEntryInfo RowOf(const ArchivedTab& tab) {
  GpuiHistoryEntryInfo info;
  info.url = tab.pages.front().url.spec();
  std::set<std::string> sites;
  for (const ArchivedPage& page : tab.pages) {
    if (!info.title.empty()) {
      info.title += " + ";
    }
    info.title += page.title;
    const std::string site =
        page.url.SchemeIsHTTPOrHTTPS()
            ? std::string(page.url.host())
            : browser_view_internal::TangentDisplayUrl(page.url);
    if (sites.insert(site).second) {
      info.host += (info.host.empty() ? "" : ", ") + site;
    }
  }
  info.visit_time_unix_sec = tab.archived.ToTimeT();
  return info;
}

bool ShowsHistory(content::WebContents* page) {
  if (!page) {
    return false;
  }
  const std::string shown =
      browser_view_internal::TangentDisplayUrl(page->GetVisibleURL());
  return shown == "tangent://history" || shown == "tangent://history/";
}

void Mark(GpuiHistoryEntryInfo& info, const ArchivedTab& tab) {
  info.archived_id = tab.id().AsLowercaseString();
  info.archived_unix_sec = tab.archived.ToTimeT();
}

}  // namespace

TangentHistoryController::TangentHistoryController(TangentBrowserView* view)
    : view_(view) {}

TangentHistoryController::~TangentHistoryController() {
  ObserveArchive(nullptr);
}

void TangentHistoryController::ObserveArchive(TabArchive* archive) {
  if (archive_ == archive) {
    return;
  }
  if (archive_) {
    archive_->RemoveObserver(this);
  }
  archive_ = archive;
  if (archive_) {
    archive_->AddObserver(this);
  }
}

void TangentHistoryController::OnTabArchiveChanged() {
  // A query under way pushes when it is answered.
  if (archived_only_ || !under_way_) {
    Push();
  }
}

void TangentHistoryController::OnTabArchiveShutdown() {
  ObserveArchive(nullptr);
}

base::ListValue TangentHistoryController::NavigationEntries(
    content::WebContents* page,
    int request,
    bool dark_background,
    bool forward) {
  nav_page_.reset();
  nav_ids_.clear();
  base::ListValue rows;
  if (!page || TangentContentEngine::IsCarrier(page)) {
    return rows;
  }
  auto& nav = page->GetController();
  auto* current = nav.GetLastCommittedEntry();
  if (!current || !(forward ? nav.CanGoForward() : nav.CanGoBack())) {
    return rows;
  }
  nav_page_ = page->GetWeakPtr();
  nav_request_ = request;
  nav_origin_ = current->GetUniqueID();
  nav_step_ = forward ? 1 : -1;
  for (int i = nav.GetLastCommittedEntryIndex() + nav_step_;
       i >= 0 && i < nav.GetEntryCount() && rows.size() < 10; i += nav_step_) {
    auto* entry = nav.GetEntryAtIndex(i);
    if (!entry) {
      break;
    }
    base::DictValue row;
    row.Set("id", entry->GetUniqueID());
    row.Set("title",
            base::UTF16ToUTF8(entry->GetTitleForDisplay().substr(0, 512)));
    const auto& favicon = entry->GetFavicon();
    if (favicon.valid && !favicon.image.IsEmpty()) {
      const auto png = FaviconPngForAppearance(favicon.image, dark_background);
      row.Set("icon", base::HexEncode(png));
    }
    nav_ids_.push_back(entry->GetUniqueID());
    rows.Append(std::move(row));
  }
  return rows;
}

void TangentHistoryController::ChooseNavigationEntry(content::WebContents* page,
                                                     int request,
                                                     int entry_id) {
  if (request != nav_request_ || !nav_page_) {
    return;
  }
  const auto source = nav_page_;
  nav_page_.reset();
  if (source.get() != page) {
    return;
  }
  auto& nav = page->GetController();
  auto* current = nav.GetLastCommittedEntry();
  if (!current || current->GetUniqueID() != nav_origin_) {
    return;
  }
  int index = nav.GetLastCommittedEntryIndex();
  for (int offered : nav_ids_) {
    index += nav_step_;
    if (index < 0 || index >= nav.GetEntryCount()) {
      return;
    }
    if (offered == entry_id) {
      auto* entry = nav.GetEntryAtIndex(index);
      if (entry && entry->GetUniqueID() == entry_id) {
        nav.GoToIndex(index);
      }
      return;
    }
  }
}

Profile* TangentHistoryController::profile() const {
  return web_contents()
             ? Profile::FromBrowserContext(web_contents()->GetBrowserContext())
             : nullptr;
}

void TangentHistoryController::HandleHistoryQuery(content::WebContents* page,
                                                  const std::string& text,
                                                  uint64_t generation,
                                                  bool archived) {
  if (!ShowsHistory(page)) {
    return;
  }
  Observe(page);
  query_generation_ = generation;
  ObserveArchive(TabArchive::GetForProfile(profile()));
  history_query_text_ = base::UTF8ToUTF16(text);
  archived_only_ = archived;
  Start();
}

void TangentHistoryController::Start() {
  StopFollowingHistory();
  archived_limit_ = TangentHistoryPager::kPageSize;
  if (archived_only_) {
    Push();
    return;
  }
  if (history::HistoryService* const history =
          HistoryServiceFactory::GetForProfile(
              profile(), ServiceAccessType::EXPLICIT_ACCESS)) {
    history_observation_.Observe(history);
  }
  RunQuery(profile(), pager_.BeginQuery(), query_generation_,
           Query::kFirstPage);
}

void TangentHistoryController::DidFinishNavigation(
    content::NavigationHandle* navigation) {
  if (navigation->IsInPrimaryMainFrame() && navigation->HasCommitted() &&
      navigation->GetReloadType() != content::ReloadType::NONE &&
      ShowsHistory(web_contents())) {
    // The list on screen stays where it is, and so does what it follows.
    const bool following = following_;
    Start();
    following_ = following;
  }
}

void TangentHistoryController::WebContentsDestroyed() {
  HandleHistoryClosed();
}

void TangentHistoryController::HandleHistoryFollow(uint64_t generation,
                                                   bool following) {
  if (generation == query_generation_) {
    following_ = following;
    CatchUp();
  }
}

void TangentHistoryController::OnURLVisited(history::HistoryService*,
                                            const history::VisitedURLInfo&) {
  FallBehind();
}

void TangentHistoryController::OnURLsModified(history::HistoryService*,
                                              const history::URLRows& changed) {
  // A bookmarked page that loses its visits is kept, and so isn't among the
  // deletions.
  FallBehind(std::ranges::any_of(changed, [&](const history::URLRow& row) {
    return row.visit_count() == 0 && Lists(row.url());
  }));
}

void TangentHistoryController::OnHistoryDeletions(
    history::HistoryService*,
    const history::DeletionInfo& deletion) {
  // Visits too old to keep go all the time. Nobody asked for that.
  FallBehind(
      !deletion.is_from_expiration() &&
      (deletion.IsAllHistory() || deletion.time_range().IsValid() ||
       std::ranges::any_of(
           deletion.deleted_rows(),
           [&](const history::URLRow& row) { return Lists(row.url()); })));
}

void TangentHistoryController::HistoryServiceBeingDeleted(
    history::HistoryService*) {
  StopFollowingHistory();
}

bool TangentHistoryController::Lists(const GURL& url) const {
  return std::ranges::contains(pager_.rows(), url,
                               &TangentHistoryPager::Row::url);
}

void TangentHistoryController::FallBehind(bool gone) {
  behind_ = true;
  gone_ |= gone;
  CatchUp();
}

void TangentHistoryController::CatchUp() {
  // An answer under way may not have what is new, and calls this again.
  if (behind_ && (following_ || gone_) && !under_way_ &&
      (gone_ || !catch_up_.IsRunning())) {
    catch_up_.Start(FROM_HERE, gone_ ? base::TimeDelta() : kCatchUpDelay, this,
                    &TangentHistoryController::Refresh);
  }
}

void TangentHistoryController::Refresh() {
  if (!profile() || archived_only_ || !history_observation_.IsObserving()) {
    return;
  }
  RunQuery(profile(), pager_.Refresh(), query_generation_, Query::kRefresh);
}

void TangentHistoryController::StopFollowingHistory() {
  history_task_tracker_.TryCancelAll();
  history_observation_.Reset();
  catch_up_.Stop();
  following_ = true;
  behind_ = gone_ = more_after_refresh_ = false;
  under_way_.reset();
}

void TangentHistoryController::HandleHistoryLoadMore(uint64_t generation) {
  if (!profile() || generation != query_generation_) {
    return;
  }
  if (under_way_) {
    more_after_refresh_ = under_way_ == Query::kRefresh;
    return;
  }
  if (archived_only_) {
    archived_limit_ += TangentHistoryPager::kPageSize;
    Push();
    return;
  }
  if (std::optional<history::QueryOptions> next = pager_.NextPage()) {
    RunQuery(profile(), std::move(*next), generation, Query::kOlderPage);
  }
}

void TangentHistoryController::RunQuery(Profile* profile,
                                        history::QueryOptions options,
                                        uint64_t generation,
                                        Query query) {
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    Push();
    return;
  }
  // This browse query is independent of the palette autocomplete stack; cancel
  // only the prior browse query (both this and the next post to the same
  // sequenced history backend runner, so a delete-then-query pair is ordered).
  history_task_tracker_.TryCancelAll();
  under_way_ = query;
  catch_up_.Stop();
  if (query != Query::kOlderPage) {
    behind_ = gone_ = false;
  }
  history->QueryHistory(
      history_query_text_, options,
      base::BindOnce(&TangentHistoryController::OnHistoryQueryComplete,
                     weak_factory_.GetWeakPtr(), generation, query),
      &history_task_tracker_);
}

void TangentHistoryController::OnHistoryQueryComplete(
    uint64_t generation,
    Query query,
    history::QueryResults results) {
  under_way_.reset();
  const bool more = std::exchange(more_after_refresh_, false);
  if (!view_->gpui_handle() || !profile() || generation != query_generation_) {
    return;
  }
  if (query == Query::kRefresh) {
    pager_.AcceptRefresh(results);
  } else {
    pager_.AcceptPage(results);
  }
  if (const auto next = more ? pager_.NextPage() : std::nullopt) {
    // The page waits for the older ones; both are pushed together.
    RunQuery(profile(), *next, generation, Query::kOlderPage);
    return;
  }
  Push();
  CatchUp();
}

std::vector<const ArchivedTab*> TangentHistoryController::MatchingTabs(
    bool* has_more) const {
  std::vector<const ArchivedTab*> tabs;
  *has_more = false;
  if (!archive_) {
    return tabs;  // A private window: nothing is ever archived.
  }
  base::i18n::FixedPatternStringSearchIgnoringCaseAndAccents query(
      history_query_text_);
  for (const ArchivedTab& tab : archive_->entries()) {
    if (!history_query_text_.empty() && !Matches(tab, query)) {
      continue;
    }
    if (tabs.size() == archived_limit_) {
      *has_more = true;
      break;
    }
    tabs.push_back(&tab);
  }
  return tabs;
}

void TangentHistoryController::Push() {
  if (!view_->gpui_handle() ||
      (archived_only_ && archive_ &&
       archive_->state() == TabArchive::State::kLoading)) {
    return;  // OnTabArchiveChanged pushes once the archive is read.
  }
  std::vector<GpuiHistoryEntryInfo> entries;
  bool has_more = pager_.has_more();
  if (archived_only_) {
    for (const ArchivedTab* tab : MatchingTabs(&has_more)) {
      GpuiHistoryEntryInfo info = RowOf(*tab);
      Mark(info, *tab);
      entries.push_back(std::move(info));
    }
  }
  const base::span<const TangentHistoryPager::Row> rows =
      archived_only_ ? base::span<const TangentHistoryPager::Row>()
                     : base::span(pager_.rows());
  const std::vector<const ArchivedTab*> marks =
      archive_ ? TabsOfRows(rows, archive_->entries())
               : std::vector<const ArchivedTab*>(rows.size());
  for (size_t i = 0; i < rows.size(); ++i) {
    const TangentHistoryPager::Row& row = rows[i];
    GpuiHistoryEntryInfo info;
    info.url = row.url.spec();
    info.title = base::UTF16ToUTF8(row.title);
    // GURL::host() returns std::string_view in 150 — construct explicitly.
    info.host = std::string(row.url.host());
    info.visit_time_unix_sec = row.visit_time.ToTimeT();
    if (marks[i]) {
      Mark(info, *marks[i]);
    }
    entries.push_back(std::move(info));
  }
  // Local-time scalars for GPUI's TODAY/YESTERDAY/weekday bucketing (host owns
  // all timezone logic — the greeting_for_hour precedent). Midnight is the
  // unix instant of local midnight today.
  int64_t local_midnight_unix_sec = base::Time::Now().LocalMidnight().ToTimeT();
  SetHistoryGpuiMac(
      view_->gpui_handle(), entries, local_midnight_unix_sec, query_generation_,
      has_more,
      archive_ && archive_->state() == TabArchive::State::kUnavailable);
}

void TangentHistoryController::HandleHistoryOpen(const std::string& url_string,
                                                 const std::string& archived) {
  SetNoticeGpuiMac(view_->gpui_handle(), "");
  // Gone from the archive since the row was drawn, it is an ordinary row.
  Profile* const profile = view_->DisplayedProfile();
  TabArchive* const archive =
      profile ? TabArchive::GetForProfile(profile) : nullptr;
  const base::Uuid id = base::Uuid::ParseLowercase(archived);
  if (archive && id.is_valid() && archive->Find(id)) {
    TabArchiver::GetInstance()->Restore(
        profile, id, view_->viewport_id(),
        base::BindOnce(&TangentHistoryController::OnRestored,
                       weak_factory_.GetWeakPtr()));
    return;
  }
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  // Retrieval means "bring it back" in a new tab of the active space; never
  // lose the current tab. Mirrors OnEventReadingListOpen.
  if (Browser* owner = view_->EffectiveCommandBrowser()) {
    chrome::AddTabAt(owner, url, /*index=*/-1, /*foreground=*/true);
  }
}

void TangentHistoryController::OnRestored(bool opened) {
  if (!opened) {
    SetNoticeGpuiMac(view_->gpui_handle(),
                     "Couldn’t open this tab. It’s still in History.");
  }
}

void TangentHistoryController::OnTabsRemoved(bool saved) {
  if (!saved) {
    SetNoticeGpuiMac(view_->gpui_handle(),
                     "Couldn’t remove the archived tabs. Try again.");
  }
}

void TangentHistoryController::HandleHistoryDelete(const base::ListValue& urls,
                                                   const base::ListValue& tabs,
                                                   uint64_t generation) {
  if (!profile() || generation != query_generation_ ||
      (archived_only_ ? tabs : urls).empty() ||
      !(archived_only_ ? urls : tabs).empty()) {
    return;
  }
  // Only accept distinct addresses in the currently displayed results, or
  // tabs that are in the archive. Reject a stale selection as a whole before
  // starting any deletion.
  std::vector<GURL> selected;
  std::vector<base::Uuid> ids;
  for (const auto& value : tabs) {
    const std::string* const id = value.GetIfString();
    const ArchivedTab* const tab =
        id && archive_ ? archive_->Find(base::Uuid::ParseLowercase(*id))
                       : nullptr;
    if (!tab) {
      return;
    }
    ids.push_back(tab->id());
    for (const ArchivedPage& page : tab->pages) {
      selected.push_back(page.url);
    }
  }
  std::set<std::string> offered;
  for (const auto& row : pager_.rows()) {
    offered.insert(row.url.spec());
  }
  for (const auto& value : urls) {
    const auto* url = value.GetIfString();
    if (!url || !offered.erase(*url)) {
      return;
    }
    selected.emplace_back(*url);
  }
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile(), ServiceAccessType::EXPLICIT_ACCESS);
  if (!ids.empty()) {
    // History can't take these away: a page of Tangent's own has no visits.
    // The archive's own news brings the list up to date.
    SetNoticeGpuiMac(view_->gpui_handle(), "");
    archive_->Remove(std::move(ids),
                     base::BindOnce(&TangentHistoryController::OnTabsRemoved,
                                    weak_factory_.GetWeakPtr()));
  }
  if (!history) {
    return;
  }
  // One batch, and one re-read on the same sequenced history backend. Any
  // other window that lists the pages hears of it from the service.
  history->DeleteURLs(selected);
  FallBehind(/*gone=*/true);
}

void TangentHistoryController::HandleHistoryClosed() {
  Observe(nullptr);
  StopFollowingHistory();
  ObserveArchive(nullptr);
}

}  // namespace tangent
