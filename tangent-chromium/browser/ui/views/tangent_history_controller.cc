// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_history_controller.h"

#include <optional>
#include <set>
#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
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
#include "content/public/browser/web_contents.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "url/gurl.h"

namespace tangent {

TangentHistoryController::TangentHistoryController(TangentBrowserView* view)
    : view_(view) {}

TangentHistoryController::~TangentHistoryController() = default;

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

void TangentHistoryController::ChooseNavigationEntry(
    content::WebContents* page,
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

void TangentHistoryController::RebindProfile(Profile* profile) {
  const std::string profile_key =
      profile ? profile->GetBaseName().AsUTF8Unsafe() : std::string();
  if (profile_key_ == profile_key) {
    return;
  }
  history_task_tracker_.TryCancelAll();
  profile_key_ = profile_key;
  query_profile_key_.clear();
  history_query_text_.clear();
  pager_.BeginQuery(/*keep_depth=*/false);
  if (view_->gpui_handle()) {
    SetHistoryGpuiMac(view_->gpui_handle(), {},
                      base::Time::Now().LocalMidnight().ToTimeT(),
                      query_generation_, /*has_more=*/false);
  }
}

void TangentHistoryController::HandleHistoryQuery(const std::string& text,
                                                  uint64_t generation) {
  query_generation_ = generation;
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  RebindProfile(profile);
  // Retain the query so a subsequent history_delete can re-run it to reconcile
  // the panel (the reading-list unsave discipline: mutate, then re-push truth).
  const std::u16string query = base::UTF8ToUTF16(text);
  // The same search again is a re-read (a delete): it keeps what was loaded.
  const bool keep_depth =
      query == history_query_text_ && query_profile_key_ == profile_key_;
  history_query_text_ = query;
  query_profile_key_ = profile_key_;
  RunQuery(profile, pager_.BeginQuery(keep_depth), generation);
}

void TangentHistoryController::HandleHistoryLoadMore(uint64_t generation) {
  Profile* profile = view_->DisplayedProfile();
  if (!profile || generation != query_generation_ ||
      profile->GetBaseName().AsUTF8Unsafe() != query_profile_key_ ||
      history_task_tracker_.HasTrackedTasks()) {
    return;
  }
  if (std::optional<history::QueryOptions> next = pager_.NextPage()) {
    RunQuery(profile, std::move(*next), generation);
  }
}

void TangentHistoryController::RunQuery(Profile* profile,
                                        history::QueryOptions options,
                                        uint64_t generation) {
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    SetHistoryGpuiMac(view_->gpui_handle(), {},
                      base::Time::Now().LocalMidnight().ToTimeT(),
                      generation, /*has_more=*/false);
    return;
  }
  // This browse query is independent of the palette autocomplete stack; cancel
  // only the prior browse query (both this and the next post to the same
  // sequenced history backend runner, so a delete-then-query pair is ordered).
  history_task_tracker_.TryCancelAll();
  history->QueryHistory(
      history_query_text_, options,
      base::BindOnce(&TangentHistoryController::OnHistoryQueryComplete,
                     weak_factory_.GetWeakPtr(), generation),
      &history_task_tracker_);
}

void TangentHistoryController::OnHistoryQueryComplete(
    uint64_t generation,
    history::QueryResults results) {
  Profile* profile = view_->DisplayedProfile();
  if (!view_->gpui_handle() || !profile || generation != query_generation_ ||
      profile->GetBaseName().AsUTF8Unsafe() != query_profile_key_) {
    return;
  }
  pager_.AcceptPage(results);
  std::vector<GpuiHistoryEntryInfo> entries;
  entries.reserve(pager_.rows().size());
  for (const TangentHistoryPager::Row& row : pager_.rows()) {
    GpuiHistoryEntryInfo info;
    info.url = row.url.spec();
    info.title = base::UTF16ToUTF8(row.title);
    // GURL::host() returns std::string_view in 150 — construct explicitly.
    info.host = std::string(row.url.host());
    info.visit_time_unix_sec = row.visit_time.ToTimeT();
    entries.push_back(std::move(info));
  }
  // Local-time scalars for GPUI's TODAY/YESTERDAY/weekday bucketing (host owns
  // all timezone logic — the greeting_for_hour precedent). Midnight is the
  // unix instant of local midnight today.
  int64_t local_midnight_unix_sec =
      base::Time::Now().LocalMidnight().ToTimeT();
  SetHistoryGpuiMac(view_->gpui_handle(), entries, local_midnight_unix_sec,
                    generation, pager_.has_more());
}

void TangentHistoryController::HandleHistoryOpen(
    const std::string& url_string) {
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

void TangentHistoryController::HandleHistoryDelete(
    const base::ListValue& urls,
    uint64_t generation) {
  Profile* profile = view_->DisplayedProfile();
  if (!profile || generation != query_generation_ || urls.empty() ||
      urls.size() > pager_.rows().size() ||
      profile->GetBaseName().AsUTF8Unsafe() != query_profile_key_) {
    return;
  }
  // Only accept distinct addresses in the currently displayed results.
  // Reject a stale selection as a whole before starting any deletion.
  std::set<std::string> offered;
  for (const auto& row : pager_.rows()) {
    offered.insert(row.url.spec());
  }
  std::vector<GURL> selected;
  for (const auto& value : urls) {
    const auto* url = value.GetIfString();
    if (!url || !offered.erase(*url)) {
      return;
    }
    selected.emplace_back(*url);
  }
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    return;
  }
  // One batch and one re-read on the same sequenced history backend.
  history->DeleteURLs(selected);
  HandleHistoryQuery(base::UTF16ToUTF8(history_query_text_), query_generation_);
}

void TangentHistoryController::CancelPendingQuery() {
  history_task_tracker_.TryCancelAll();
}

}  // namespace tangent
