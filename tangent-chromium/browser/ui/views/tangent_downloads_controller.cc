// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_downloads_controller.h"

#include <algorithm>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/strings/string_util.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "build/build_config.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/platform_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "components/keyed_service/core/service_access_type.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"

#if BUILDFLAG(IS_MAC)
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#endif

namespace tangent {

namespace {

// Human display kind for a download row ("Zip Archive from example.com").
// Prefers the mime type; falls back to the uppercased final extension, then
// "File". Kept deliberately small; everything else degrades to the extension so
// no download is ever unlabeled.
std::string DownloadKindLabel(const std::string& mime_type,
                              const base::FilePath& path) {
  if (mime_type == "application/zip" ||
      mime_type == "application/x-zip-compressed") {
    return "Zip Archive";
  }
  if (mime_type == "application/x-apple-diskimage") {
    return "Disk Image";
  }
  if (mime_type == "application/pdf") {
    return "PDF";
  }
  if (base::StartsWith(mime_type, "image/")) {
    return "Image";
  }
  if (base::StartsWith(mime_type, "audio/")) {
    return "Audio";
  }
  if (base::StartsWith(mime_type, "video/")) {
    return "Video";
  }
  if (base::StartsWith(mime_type, "text/")) {
    return "Text";
  }
  // Fallback: uppercase the final extension (".dmg" -> "DMG").
  // GetTargetFilePath still carries the extension even when the mime type is
  // generic/empty.
  std::string ext = path.FinalExtension();
  if (!ext.empty() && ext[0] == '.') {
    ext.erase(0, 1);
  }
  if (ext.empty()) {
    return "File";
  }
  return base::ToUpperASCII(ext);
}

}  // namespace

TangentDownloadsController::TangentDownloadsController(TangentBrowserView* view)
    : view_(view) {
  RebindProfile(view_->DisplayedProfile());
}

void TangentDownloadsController::RebindProfile(Profile* profile) {
  const std::string profile_key =
      profile ? profile->GetBaseName().AsUTF8Unsafe() : std::string();
  if (profile_key_ == profile_key &&
      download_manager_observation_.IsObserving()) {
    return;
  }
  weak_factory_.InvalidateWeakPtrs();
  downloads_refresh_pending_ = false;
  download_item_observation_.Reset();
  download_manager_observation_.Reset();
  profile_key_ = profile_key;
  PushDownloadNone();
  if (!profile) {
#if BUILDFLAG(IS_MAC)
    if (view_->gpui_handle()) {
      SetDownloadsListGpuiMac(view_->gpui_handle(), {});
    }
#endif
    return;
  }
  // Observe this profile's DownloadManager for new downloads. Adoption is
  // gated on IN_PROGRESS in OnDownloadCreated so history replay on startup
  // does not resurrect old completed downloads.
  if (content::DownloadManager* download_manager =
          profile->GetDownloadManager()) {
    download_manager_observation_.Observe(download_manager);
  }
  // Warm the persisted download history NOW: GetAllDownloads (the Downloads
  // library panel's source) only sees items DownloadHistory has replayed
  // into the manager, and that replay is lazy — stock Chrome triggers it via
  // chrome://downloads, which Tangent never opens. Without this poke,
  // past-session downloads silently never appear in the panel.
  //
  // Only warm when the profile actually has a HistoryService:
  // DownloadCoreServiceImpl::GetDownloadManagerDelegate() calls
  // HistoryService::GetNextDownloadId() without a null check, and some
  // profiles legitimately have no history backend (e.g. the System profile,
  // TestingProfile). With no HistoryService there is no persisted download
  // history to replay anyway. Probe with the same access the download core
  // service itself uses.
  if (HistoryServiceFactory::GetForProfile(
          profile, ServiceAccessType::EXPLICIT_ACCESS)) {
    if (DownloadCoreService* download_core_service =
            DownloadCoreServiceFactory::GetForBrowserContext(profile)) {
      download_core_service->GetDownloadHistory();
    }
  } else {
    VLOG(1) << "TangentDownloadsController: profile has no HistoryService; "
               "skipping download history warm-up";
  }
  HandleDownloadsQuery(downloads_query_text_);
}

TangentDownloadsController::~TangentDownloadsController() = default;

Profile* TangentDownloadsController::profile() {
  return view_->DisplayedProfile();
}

void TangentDownloadsController::HandleDownloadsQuery(
    const std::string& query) {
#if BUILDFLAG(IS_MAC)
  if (!view_->gpui_handle()) {
    return;
  }
  Profile* displayed_profile = profile();
  content::DownloadManager* manager =
      displayed_profile ? displayed_profile->GetDownloadManager() : nullptr;
  if (!manager) {
    return;
  }
  // Retain the query so a subsequent downloads_remove can re-run it to
  // reconcile the panel (the history-delete discipline: mutate, then re-push
  // truth).
  downloads_query_text_ = query;
  // Case-insensitive substring on filename OR origin host.
  std::string needle = base::ToLowerASCII(query);

  content::DownloadManager::DownloadVector downloads;
  manager->GetAllDownloads(&downloads);

  std::vector<GpuiDownloadRowInfo> rows;
  rows.reserve(downloads.size());
  for (download::DownloadItem* item : downloads) {
    // Skip still-in-progress / interrupted temp entries with no real file yet;
    // the library lists downloads the user can act on. (COMPLETE is the common
    // case; IN_PROGRESS rows still show — they have a filename to report.)
    std::string filename = item->GetFileNameToReportUser().AsUTF8Unsafe();
    // Origin host: prefer the referring tab URL (the page the download came
    // from — "from figma.com"); fall back to the direct download URL's host.
    std::string host = std::string(item->GetTabUrl().host());
    if (host.empty()) {
      host = std::string(item->GetURL().host());
    }
    if (!needle.empty() &&
        base::ToLowerASCII(filename).find(needle) == std::string::npos &&
        base::ToLowerASCII(host).find(needle) == std::string::npos) {
      continue;
    }
    GpuiDownloadRowInfo info;
    info.filename = std::move(filename);
    info.kind =
        DownloadKindLabel(item->GetMimeType(), item->GetTargetFilePath());
    info.host = std::move(host);
    // Open target: the finished on-disk path (GetTargetFilePath is stable once
    // the download completes; GetFullPath goes empty post-completion).
    info.path = item->GetTargetFilePath().AsUTF8Unsafe();
    // Received time = when the download started (the row's date bucket). Empty
    // (e.g. never-started) rows sort to the end via ToTimeT()==0.
    info.time_unix_sec =
        item->GetStartTime().is_null() ? 0 : item->GetStartTime().ToTimeT();
    info.id = item->GetId();
    rows.push_back(std::move(info));
  }
  std::sort(rows.begin(), rows.end(),
            [](const GpuiDownloadRowInfo& a, const GpuiDownloadRowInfo& b) {
              return a.time_unix_sec > b.time_unix_sec;
            });
  // Cap the push (parity with History's max_count). ~200 is plenty for a
  // library view; older rows are reachable via chrome://downloads.
  constexpr size_t kMaxDownloadRows = 200;
  if (rows.size() > kMaxDownloadRows) {
    rows.resize(kMaxDownloadRows);
  }
  SetDownloadsListGpuiMac(view_->gpui_handle(), rows);
#endif
}

void TangentDownloadsController::HandleDownloadsOpen(uint32_t id) {
  Profile* displayed_profile = profile();
  content::DownloadManager* manager =
      displayed_profile ? displayed_profile->GetDownloadManager() : nullptr;
  if (!manager) {
    return;
  }
  download::DownloadItem* item = manager->GetDownload(id);
  if (!item) {
    return;
  }
  // Complete: open the file in its default app; otherwise reveal the partial
  // (temp/.crdownload) file in Finder, falling back to the target path.
  if (item->GetState() == download::DownloadItem::COMPLETE) {
    platform_util::OpenItem(displayed_profile, item->GetTargetFilePath(),
                            platform_util::OPEN_FILE,
                            platform_util::OpenOperationCallback());
  } else {
    const base::FilePath& path = item->GetFullPath();
    platform_util::ShowItemInFolder(
        displayed_profile, path.empty() ? item->GetTargetFilePath() : path);
  }
}

void TangentDownloadsController::HandleDownloadsRemove(uint32_t id) {
  Profile* displayed_profile = profile();
  content::DownloadManager* manager =
      displayed_profile ? displayed_profile->GetDownloadManager() : nullptr;
  if (!manager) {
    return;
  }
  download::DownloadItem* item = manager->GetDownload(id);
  if (!item) {
    return;
  }
  item->Remove();
  HandleDownloadsQuery(downloads_query_text_);
}

void TangentDownloadsController::OnDownloadCreated(
    content::DownloadManager* manager,
    download::DownloadItem* item) {
  // Only adopt genuinely new, in-progress downloads. OnDownloadCreated also
  // fires while the history DB replays finished downloads on startup; those
  // are already COMPLETE/CANCELLED and must not hijack the indicator.
  if (item && item->GetState() == download::DownloadItem::IN_PROGRESS) {
    AdoptDownload(item);
  }
  // Any creation — live download OR a history-replay item — changes the
  // downloads list; keep the hover preview + Library current.
  ScheduleDownloadsListRefresh();
}

void TangentDownloadsController::ManagerGoingDown(
    content::DownloadManager* manager) {
  download_item_observation_.Reset();
  if (download_manager_observation_.IsObservingSource(manager)) {
    download_manager_observation_.Reset();
  }
}

void TangentDownloadsController::OnDownloadUpdated(
    download::DownloadItem* item) {
  if (!download_item_observation_.IsObservingSource(item)) {
    return;
  }
  PushDownloadToGpui(item);
  // IsDone() covers COMPLETE / CANCELLED / INTERRUPTED. Keep observing so a
  // click can still open/reveal it; a delayed task hides the pill after 15s.
  if (item->IsDone()) {
    ScheduleDownloadAutoHide(item->GetId());
    ScheduleDownloadsListRefresh();
  }
}

void TangentDownloadsController::OnDownloadRemoved(
    download::DownloadItem* item) {
  if (!download_item_observation_.IsObservingSource(item)) {
    return;
  }
  download_item_observation_.Reset();
  PushDownloadNone();
}

void TangentDownloadsController::OnDownloadDestroyed(
    download::DownloadItem* item) {
  if (!download_item_observation_.IsObservingSource(item)) {
    return;
  }
  // The item is mid-destruction; ObserverList tolerates removal during this
  // notification, so resetting the observation here is safe.
  download_item_observation_.Reset();
  PushDownloadNone();
}

void TangentDownloadsController::AdoptDownload(download::DownloadItem* item) {
  if (download_item_observation_.GetSource() == item) {
    return;
  }
  download_item_observation_.Reset();
  if (item) {
    download_item_observation_.Observe(item);
  }
  PushDownloadToGpui(item);
}

void TangentDownloadsController::PushDownloadToGpui(
    download::DownloadItem* item) {
#if BUILDFLAG(IS_MAC)
  if (!view_->gpui_handle() || !item) {
    return;
  }
  std::string filename = item->GetFileNameToReportUser().AsUTF8Unsafe();
  float progress;
  uint8_t state;
  switch (item->GetState()) {
    case download::DownloadItem::COMPLETE:
      progress = 1.0f;
      state = 1;
      break;
    case download::DownloadItem::CANCELLED:
    case download::DownloadItem::INTERRUPTED:
      progress = 0.0f;
      state = 2;
      break;
    case download::DownloadItem::IN_PROGRESS:
    default: {
      int percent = item->PercentComplete();  // -1 when total size unknown
      progress = percent < 0 ? -1.0f : static_cast<float>(percent) / 100.0f;
      state = 0;
      break;
    }
  }
  WindowSetDownloadGpuiMac(view_->gpui_handle(), filename, progress, state);
#endif
}

void TangentDownloadsController::PushDownloadNone() {
#if BUILDFLAG(IS_MAC)
  if (view_->gpui_handle()) {
    WindowSetDownloadGpuiMac(view_->gpui_handle(), std::string(), -1.0f,
                             /*state=*/3);
  }
#endif
}

void TangentDownloadsController::ScheduleDownloadAutoHide(
    uint32_t download_id) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentDownloadsController::ClearDownloadIfCurrent,
                     weak_factory_.GetWeakPtr(), download_id),
      base::Seconds(15));
}

void TangentDownloadsController::ClearDownloadIfCurrent(uint32_t download_id) {
  // A newer download may have taken over within the 15s window; only clear if
  // the tracked item is still the one that finished.
  download::DownloadItem* item = download_item_observation_.GetSource();
  if (item && item->GetId() != download_id) {
    return;
  }
  download_item_observation_.Reset();
  PushDownloadNone();
}

void TangentDownloadsController::ScheduleDownloadsListRefresh() {
#if BUILDFLAG(IS_MAC)
  if (downloads_refresh_pending_) {
    return;
  }
  downloads_refresh_pending_ = true;
  // 400ms collapses the history-replay burst (one OnDownloadCreated per
  // stored item at startup) into a single enumeration + push.
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE,
      base::BindOnce(&TangentDownloadsController::RefreshDownloadsList,
                     weak_factory_.GetWeakPtr()),
      base::Milliseconds(400));
#endif
}

void TangentDownloadsController::RefreshDownloadsList() {
  downloads_refresh_pending_ = false;
#if BUILDFLAG(IS_MAC)
  HandleDownloadsQuery(downloads_query_text_);
#endif
}

}  // namespace tangent
