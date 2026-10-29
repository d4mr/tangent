// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_history_controller.h"

#include <utility>
#include <vector>

#include "base/functional/bind.h"
#include "base/strings/utf_string_conversions.h"
#include "base/time/time.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_tabstrip.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_types.h"
#include "components/keyed_service/core/service_access_type.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "url/gurl.h"

#include "tangent/browser/ui/views/tangent_browser_view_mac.h"

namespace tangent {

TangentHistoryController::TangentHistoryController(TangentBrowserView* view)
    : view_(view) {}

TangentHistoryController::~TangentHistoryController() = default;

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
  if (view_->gpui_handle()) {
    SetHistoryGpuiMac(view_->gpui_handle(), {},
                      base::Time::Now().LocalMidnight().ToTimeT(),
                      query_generation_);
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
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    return;
  }
  // Retain the query so a subsequent history_delete can re-run it to reconcile
  // the panel (the reading-list unsave discipline: mutate, then re-push truth).
  history_query_text_ = base::UTF8ToUTF16(text);
  query_profile_key_ = profile_key_;

  history::QueryOptions options;
  // Cap the push (empty text = most recent visits, newest first by default).
  options.max_count = 100;
  // chrome://history's rule: one entry per (url, day), keeping the latest
  // visit — so GPUI's `id("hist-{days_ago}-{url}")` stays unique per bucket.
  options.duplicate_policy = history::QueryOptions::REMOVE_DUPLICATES_PER_DAY;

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
  if (!view_->gpui_handle() || !profile ||
      profile->GetBaseName().AsUTF8Unsafe() != query_profile_key_) {
    return;
  }
  std::vector<GpuiHistoryEntryInfo> entries;
  entries.reserve(results.size());
  for (const history::URLResult& result : results) {
    GpuiHistoryEntryInfo info;
    info.url = result.url().spec();
    info.title = base::UTF16ToUTF8(result.title());
    // GURL::host() returns std::string_view in 150 — construct explicitly.
    info.host = std::string(result.url().host());
    info.visit_time_unix_sec = result.visit_time().ToTimeT();
    entries.push_back(std::move(info));
  }
  // Local-time scalars for GPUI's TODAY/YESTERDAY/weekday bucketing (host owns
  // all timezone logic — the greeting_for_hour precedent). Midnight is the
  // unix instant of local midnight today.
  int64_t local_midnight_unix_sec =
      base::Time::Now().LocalMidnight().ToTimeT();
  SetHistoryGpuiMac(view_->gpui_handle(), entries, local_midnight_unix_sec,
                    generation);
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
    const std::string& url_string) {
  GURL url(url_string);
  if (!url.is_valid()) {
    return;
  }
  Profile* profile = view_->DisplayedProfile();
  if (!profile) {
    return;
  }
  history::HistoryService* history = HistoryServiceFactory::GetForProfile(
      profile, ServiceAccessType::EXPLICIT_ACCESS);
  if (!history) {
    return;
  }
  // v1: remove all visits of this URL ("I never visited this"); per-visit
  // surgery is deferred. DeleteURLs posts to the history backend's sequenced
  // runner before the re-query below (same runner, FIFO), so the refreshed
  // result set no longer contains this URL.
  history->DeleteURLs({url});
  HandleHistoryQuery(base::UTF16ToUTF8(history_query_text_), query_generation_);
}

void TangentHistoryController::CancelPendingQuery() {
  history_task_tracker_.TryCancelAll();
}

}  // namespace tangent
