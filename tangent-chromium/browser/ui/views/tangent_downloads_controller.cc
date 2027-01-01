// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_downloads_controller.h"

#include <algorithm>
#include <memory>
#include <utility>
#include <vector>

#include "base/check_is_test.h"
#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/strings/string_util.h"
#include "base/task/single_thread_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/download/download_commands.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/download/download_item_model.h"
#include "chrome/browser/download/download_ui_model.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/platform_util.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/download/download_bubble_row_view_info.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/download_source.h"
#include "components/download/public/common/download_url_parameters.h"
#include "components/keyed_service/core/service_access_type.h"
#include "content/public/browser/download_manager.h"
#include "net/traffic_annotation/network_traffic_annotation.h"
#include "tangent/browser/surfaces/tangent_download_warning.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_file_pictures.h"

namespace tangent {

namespace {

// How long steady progress and the history replay wait before a Library push.
constexpr base::TimeDelta kLibraryPushDebounce = base::Milliseconds(400);

// The first pictures of a list come soon and together. While many are made,
// the rest come as often as progress does.
constexpr base::TimeDelta kFirstPicturesDelay = base::Milliseconds(50);

// Rows of one list that get a picture. The rest keep their kind's badge.
constexpr size_t kMaxRowPictures = 600;

// Media tiles in view at once, with a wide margin. The window keeps as many
// (MEDIA_PICTURES in state.rs).
constexpr size_t kMaxTiles = 96;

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

// Chromium's retry rule, from its two download surfaces: chrome://downloads
// offers Retry on a cancelled download (DownloadsListTracker), the download
// bubble on an interrupted one that cannot resume and whose failure a retry
// can fix (DownloadBubbleRowViewInfo::PopulateForInterrupted). Tangent's
// Library and sheet replace both, so either one's answer stands; the bubble's
// is read from the bubble's own info class, never re-derived here.
bool CanRetry(download::DownloadItem* item) {
  if (item->IsUrlTruncated() || item->GetURL().is_empty()) {
    return false;
  }
  switch (item->GetState()) {
    case download::DownloadItem::CANCELLED:
      return true;
    case download::DownloadItem::INTERRUPTED:
      return DownloadBubbleRowViewInfo(DownloadItemModel::Wrap(item))
                 .primary_button_command() == DownloadCommands::RETRY;
    case download::DownloadItem::IN_PROGRESS:
    case download::DownloadItem::COMPLETE:
    case download::DownloadItem::MAX_DOWNLOAD_STATE:
      return false;
  }
}

// The commands HandleDownloadsCommand accepts for `item` right now: the one
// rule both the pushed rows (which controls GPUI draws) and the gateway
// (whether a command runs) read. Pause, Resume and Cancel are Chromium's own
// enablement (DownloadItemModel::IsCommandEnabled). A download held for a
// safety decision has only Keep and Discard, and only while its warning takes
// them: the warning is that decision's one gateway (TangentDownloadWarning).
uint8_t ActionsFor(download::DownloadItem* item) {
  if (item->IsDangerous() || item->IsInsecure()) {
    if (item->GetState() != download::DownloadItem::IN_PROGRESS) {
      return 0;
    }
    const surfaces::HeldDownload held = surfaces::HeldDownloadFor(item);
    return (held.can_keep ? kGpuiDownloadActionKeep : 0) |
           (held.can_discard ? kGpuiDownloadActionDiscard : 0);
  }
  DownloadItemModel model(item);
  DownloadCommands commands(model.GetWeakPtr());
  uint8_t actions = 0;
  if (model.IsCommandEnabled(&commands, DownloadCommands::PAUSE)) {
    actions |= kGpuiDownloadActionPause;
  }
  if (model.IsCommandEnabled(&commands, DownloadCommands::RESUME)) {
    actions |= kGpuiDownloadActionResume;
  }
  if (model.IsCommandEnabled(&commands, DownloadCommands::CANCEL)) {
    actions |= kGpuiDownloadActionCancel;
  }
  if (CanRetry(item)) {
    actions |= kGpuiDownloadActionRetry;
  }
  return actions;
}

uint8_t ActionBit(TangentDownloadsController::Command command) {
  switch (command) {
    case TangentDownloadsController::Command::kPause:
      return kGpuiDownloadActionPause;
    case TangentDownloadsController::Command::kResume:
      return kGpuiDownloadActionResume;
    case TangentDownloadsController::Command::kCancel:
      return kGpuiDownloadActionCancel;
    case TangentDownloadsController::Command::kRetry:
      return kGpuiDownloadActionRetry;
    case TangentDownloadsController::Command::kKeep:
      return kGpuiDownloadActionKeep;
    case TangentDownloadsController::Command::kDiscard:
      return kGpuiDownloadActionDiscard;
  }
}

GpuiDownloadState StateOf(download::DownloadItem* item) {
  switch (item->GetState()) {
    case download::DownloadItem::IN_PROGRESS:
      if (item->IsDangerous() || item->IsInsecure()) {
        return GpuiDownloadState::kHeld;
      }
      return item->IsPaused() ? GpuiDownloadState::kPaused
                              : GpuiDownloadState::kInProgress;
    case download::DownloadItem::COMPLETE:
      return GpuiDownloadState::kComplete;
    case download::DownloadItem::CANCELLED:
      return GpuiDownloadState::kCancelled;
    case download::DownloadItem::INTERRUPTED:
    case download::DownloadItem::MAX_DOWNLOAD_STATE:
      return GpuiDownloadState::kInterrupted;
  }
}

// Origin host: prefer the referring tab URL (the page the download came from —
// "from example.com"); fall back to the direct download URL's host.
std::string OriginHost(download::DownloadItem* item) {
  std::string host = std::string(item->GetTabUrl().host());
  if (host.empty()) {
    host = std::string(item->GetURL().host());
  }
  return host;
}

GpuiDownloadRowInfo RowFor(download::DownloadItem* item) {
  GpuiDownloadRowInfo row;
  row.filename = item->GetFileNameToReportUser().AsUTF8Unsafe();
  row.kind = DownloadKindLabel(item->GetMimeType(), item->GetTargetFilePath());
  row.host = OriginHost(item);
  // Open target: the finished on-disk path (GetTargetFilePath is stable once
  // the download completes; GetFullPath goes empty post-completion).
  row.path = item->GetTargetFilePath().AsUTF8Unsafe();
  // Received time = when the download started (the row's date bucket). Empty
  // (e.g. never-started) rows sort to the end via ToTimeT()==0.
  row.time_unix_sec =
      item->GetStartTime().is_null() ? 0 : item->GetStartTime().ToTimeT();
  row.id = item->GetId();
  row.received_bytes = item->GetReceivedBytes();
  row.total_bytes = item->GetTotalBytes();
  row.state = StateOf(item);
  row.actions = ActionsFor(item);
  if (row.state == GpuiDownloadState::kHeld) {
    row.reason = surfaces::HeldDownloadFor(item).reason;
  }
  return row;
}

// Newest first (the panel's Today / Yesterday grouping reads top-down). Ties
// keep GetAllDownloads' order.
void SortNewestFirst(std::vector<download::DownloadItem*>& items) {
  std::stable_sort(items.begin(), items.end(),
                   [](download::DownloadItem* a, download::DownloadItem* b) {
                     return a->GetStartTime() > b->GetStartTime();
                   });
}

// Downloads the same URL again, as the download bubble's Retry does (the
// last URL in the chain, like resumption). A new DownloadItem results; the
// cancelled or failed one stays in the list, as in Chromium.
void RetryDownload(content::DownloadManager* manager,
                   download::DownloadItem* item) {
  net::NetworkTrafficAnnotationTag traffic_annotation =
      net::DefineNetworkTrafficAnnotation("tangent_downloads_retry", R"(
        semantics {
          sender: "Tangent downloads"
          description: "Retrying a cancelled or failed download."
          trigger:
            "The user selects Retry on a cancelled or failed download in "
            "the downloads sheet or the Library."
          data: "None."
          destination: WEBSITE
        }
        policy {
          cookies_allowed: YES
          cookies_store: "user"
          setting:
            "This feature cannot be disabled by settings, but it's only "
            "triggered by user request."
          policy_exception_justification: "Not implemented."
        })");
  auto params = std::make_unique<download::DownloadUrlParameters>(
      item->GetURL(), traffic_annotation);
  // Not content-initiated: the user asked for it here.
  params->set_content_initiated(false);
  params->set_download_source(download::DownloadSource::RETRY);
  manager->DownloadUrl(std::move(params));
}

}  // namespace

// static
std::optional<TangentDownloadsController::Command>
TangentDownloadsController::ParseCommand(std::string_view command) {
  if (command == "pause") {
    return Command::kPause;
  }
  if (command == "resume") {
    return Command::kResume;
  }
  if (command == "cancel") {
    return Command::kCancel;
  }
  if (command == "retry") {
    return Command::kRetry;
  }
  if (command == "keep") {
    return Command::kKeep;
  }
  if (command == "discard") {
    return Command::kDiscard;
  }
  return std::nullopt;
}

TangentDownloadsController::TangentDownloadsController(TangentBrowserView* view)
    : view_(view) {
  BindPictures();
}

TangentDownloadsController::~TangentDownloadsController() = default;

void TangentDownloadsController::RebindProfile(Profile* profile) {
  auto* manager = profile ? profile->GetDownloadManager() : nullptr;
  if (manager && manager == download_manager()) {
    return;
  }
  weak_factory_.InvalidateWeakPtrs();
  active_push_pending_ = false;
  library_push_timer_.Stop();
  recent_timer_.Stop();
  BindPictures();
  live_ids_.clear();
  completed_id_ = 0;
  // IDs are manager-local. Break any held -> running comparison and
  // retire the old profile's animation before publishing the new rows.
  if (notifier_ && view_->gpui_handle()) {
    SetActiveDownloadsGpuiMac(view_->gpui_handle(), {});
    SetRecentDownloadsGpuiMac(view_->gpui_handle(), {}, 0);
    ForgetTiles();
  }
  notifier_.reset();
  if (manager) {
    notifier_ = std::make_unique<download::AllDownloadItemNotifier>(manager, this);
    // Chromium can defer loading until the first transfer. The history
    // accessor alone only returns the already constructed service.
    if (!profile->IsOffTheRecord() && HistoryServiceFactory::GetForProfile(
            profile, ServiceAccessType::EXPLICIT_ACCESS)) {
      if (auto* service =
              DownloadCoreServiceFactory::GetForBrowserContext(profile)) {
        service->InitializeHistory(
            DownloadCoreService::DownloadHistoryLoadTrigger::kDownloadsPage);
      }
    }
  }
  PushRecent();
  // Both panel projections switch to the new profile's truth (or to empty).
  PushActive();
  PushLibrary();
}

content::DownloadManager* TangentDownloadsController::download_manager()
    const {
  return notifier_ ? notifier_->GetManager() : nullptr;
}

void TangentDownloadsController::HandleDownloadsOpened() {
  if (!notifier_) {
    RebindProfile(view_->DisplayedProfile());
  }
  library_open_ = true;
  downloads_query_text_.clear();
  downloads_limit_ = page_size_;
  ForgetTiles();
  // Refresh both together, including any pending coalesced update.
  PushActive();
  PushLibrary();
}

void TangentDownloadsController::HandleDownloadsClosed() {
  library_open_ = false;
  downloads_query_text_.clear();
  downloads_limit_ = page_size_;
  library_push_timer_.Stop();
  // The rows and tiles stay as they are for the closing slide.
  tiles_.clear();
  ready_tiles_.clear();
}

void TangentDownloadsController::HandleDownloadsQuery(
    const std::string& query) {
  if (query != downloads_query_text_) {
    downloads_query_text_ = query;
    downloads_limit_ = page_size_;
  }
  PushLibrary();
}

void TangentDownloadsController::HandleDownloadsShowMore() {
  downloads_limit_ += page_size_;
  PushLibrary();
}

void TangentDownloadsController::HandleDownloadsPictures(
    const std::vector<uint32_t>& ids) {
  content::DownloadManager* manager = download_manager();
  if (!library_open_ || !manager) {
    return;
  }
  std::vector<base::FilePath> paths;
  for (uint32_t id : ids) {
    download::DownloadItem* item = manager->GetDownload(id);
    if (!item || item->GetState() != download::DownloadItem::COMPLETE ||
        paths.size() == kMaxTiles) {
      continue;
    }
    const base::FilePath& path = item->GetTargetFilePath();
    std::erase_if(tiles_, [&](const auto& tile) { return tile.first == id; });
    tiles_.emplace_back(id, path);
    paths.push_back(path);
    if (!TangentFilePictures::Get()
             .Cached(path, FilePictureUse::kTile)
             .empty()) {
      ready_tiles_.insert(id);
    }
  }
  if (tiles_.size() > kMaxTiles) {
    tiles_.erase(tiles_.begin(), tiles_.end() - kMaxTiles);
  }
  // The answer is posted: this runs inside the window's own event.
  if (!ready_tiles_.empty()) {
    SchedulePicturePush();
  }
  TangentFilePictures::Get().Refresh(paths, FilePictureUse::kTile,
                                     tile_pictures_);
}

void TangentDownloadsController::BindPictures() {
  picture_timer_.Stop();
  ready_lists_.Clear();
  auto to = [&](List list) {
    return base::BindRepeating(&TangentDownloadsController::OnRowPicture,
                               weak_factory_.GetWeakPtr(), list);
  };
  library_pictures_ = to(List::kLibrary);
  active_pictures_ = to(List::kActive);
  recent_pictures_ = to(List::kRecent);
  tile_pictures_ =
      base::BindRepeating(&TangentDownloadsController::OnTilePicture,
                          weak_factory_.GetWeakPtr());
}

void TangentDownloadsController::ForgetTiles() {
  tiles_.clear();
  ready_tiles_.clear();
  if (view_->gpui_handle()) {
    SetMediaPicturesGpuiMac(view_->gpui_handle(), {});
  }
}

void TangentDownloadsController::AddPictures(
    std::vector<GpuiDownloadRowInfo>& rows,
    List list,
    bool look) {
  TangentFilePictures& pictures = TangentFilePictures::Get();
  std::vector<base::FilePath> paths;
  for (GpuiDownloadRowInfo& row :
       base::span(rows).first(std::min(rows.size(), kMaxRowPictures))) {
    const base::FilePath path = base::FilePath::FromUTF8Unsafe(row.path);
    row.icon_png = pictures.Cached(path, FilePictureUse::kRow);
    paths.push_back(path);
  }
  if (look) {
    pictures.Refresh(paths, FilePictureUse::kRow,
                     list == List::kLibrary  ? library_pictures_
                     : list == List::kActive ? active_pictures_
                                             : recent_pictures_);
  }
}

void TangentDownloadsController::OnRowPicture(List list,
                                              const base::FilePath& path) {
  ready_lists_.Put(list);
  SchedulePicturePush();
}

void TangentDownloadsController::OnTilePicture(const base::FilePath& path) {
  for (const auto& [id, tile] : tiles_) {
    if (tile == path) {
      ready_tiles_.insert(id);
      SchedulePicturePush();
    }
  }
}

void TangentDownloadsController::SchedulePicturePush() {
  if (picture_timer_.IsRunning()) {
    return;
  }
  const bool steady =
      base::TimeTicks::Now() - last_picture_push_ < base::Seconds(1);
  picture_timer_.Start(
      FROM_HERE,
      steady && ready_tiles_.empty() ? kLibraryPushDebounce
                                     : kFirstPicturesDelay,
      this, &TangentDownloadsController::PushPictures);
}

void TangentDownloadsController::PushPictures() {
  if (!view_->gpui_handle()) {
    return;
  }
  std::vector<GpuiMediaPicture> pictures;
  for (const auto& [id, path] : tiles_) {
    if (ready_tiles_.contains(id)) {
      std::vector<uint8_t> png =
          TangentFilePictures::Get().Cached(path, FilePictureUse::kTile);
      if (!png.empty()) {
        pictures.push_back({.id = id, .png = std::move(png)});
      }
    }
  }
  ready_tiles_.clear();
  if (!pictures.empty()) {
    SetMediaPicturesGpuiMac(view_->gpui_handle(), pictures);
  }
  const auto lists = std::exchange(ready_lists_, {});
  if (lists.empty()) {
    return;
  }
  last_picture_push_ = base::TimeTicks::Now();
  if (lists.Has(List::kLibrary) && library_open_) {
    SendLibrary(/*look=*/false);
  }
  if (lists.Has(List::kActive)) {
    SendActive(/*look=*/false);
  }
  if (lists.Has(List::kRecent)) {
    SendRecent(/*look=*/false);
  }
}

void TangentDownloadsController::SetPageSizeForTesting(size_t page_size) {
  CHECK_IS_TEST();
  CHECK_GT(page_size, 0u);
  page_size_ = page_size;
  downloads_limit_ = page_size;
}

void TangentDownloadsController::PushLibrary() {
  // A closed Library's rows aren't on screen: opening it looks.
  SendLibrary(/*look=*/library_open_);
}

void TangentDownloadsController::SendLibrary(bool look) {
  if (!view_->gpui_handle()) {
    return;
  }
  content::DownloadManager* manager = download_manager();
  if (!manager) {
    SetDownloadsListGpuiMac(view_->gpui_handle(), {}, 0);
    return;
  }
  // Case-insensitive substring on filename OR origin host.
  const std::string needle = base::ToLowerASCII(downloads_query_text_);

  content::DownloadManager::DownloadVector downloads;
  manager->GetAllDownloads(&downloads);

  std::vector<download::DownloadItem*> matches;
  matches.reserve(downloads.size());
  for (download::DownloadItem* item : downloads) {
    if (item->IsTransient()) {
      continue;
    }
    if (!needle.empty() &&
        base::ToLowerASCII(item->GetFileNameToReportUser().AsUTF8Unsafe())
                .find(needle) == std::string::npos &&
        base::ToLowerASCII(OriginHost(item)).find(needle) ==
            std::string::npos) {
      continue;
    }
    matches.push_back(item);
  }
  SortNewestFirst(matches);
  // The panel holds as many pages as it asked for; `total` tells it how many
  // more exist, so no match is ever out of reach. Rows (and their command
  // rules) are built only for the page, however long the history is.
  const size_t total = matches.size();
  const size_t count = std::min(total, downloads_limit_);
  std::vector<GpuiDownloadRowInfo> rows;
  rows.reserve(count);
  for (size_t i = 0; i < count; ++i) {
    rows.push_back(RowFor(matches[i]));
  }
  AddPictures(rows, List::kLibrary, look);
  if (look) {
    std::vector<base::FilePath> paths;
    for (const auto& [id, path] : tiles_) {
      paths.push_back(path);
    }
    TangentFilePictures::Get().Refresh(paths, FilePictureUse::kTile,
                                       tile_pictures_);
  }
  SetDownloadsListGpuiMac(view_->gpui_handle(), rows, total);
}

void TangentDownloadsController::PushActive() {
  SendActive(/*look=*/true);
}

void TangentDownloadsController::SendActive(bool look) {
  if (!view_->gpui_handle()) {
    return;
  }
  std::vector<download::DownloadItem*> in_flight;
  if (content::DownloadManager* manager = download_manager()) {
    content::DownloadManager::DownloadVector downloads;
    manager->GetAllDownloads(&downloads);
    for (download::DownloadItem* item : downloads) {
      if (item->GetState() == download::DownloadItem::IN_PROGRESS &&
          !item->IsTransient()) {
        in_flight.push_back(item);
      }
    }
  }
  SortNewestFirst(in_flight);
  std::vector<GpuiDownloadRowInfo> rows;
  rows.reserve(in_flight.size());
  for (download::DownloadItem* item : in_flight) {
    rows.push_back(RowFor(item));
  }
  AddPictures(rows, List::kActive, look);
  SetActiveDownloadsGpuiMac(view_->gpui_handle(), rows);
}

void TangentDownloadsController::HandleDownloadsOpen(uint32_t id) {
  content::DownloadManager* manager = download_manager();
  download::DownloadItem* item =
      manager ? manager->GetDownload(id) : nullptr;
  if (!item || item->IsDangerous() || item->IsInsecure()) {
    return;
  }
  Profile* displayed_profile = view_->DisplayedProfile();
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
  content::DownloadManager* manager = download_manager();
  download::DownloadItem* item =
      manager ? manager->GetDownload(id) : nullptr;
  if (!item) {
    return;
  }
  // A download that offers Cancel is still running, and Remove() would cancel
  // it unasked. The row hides its remove control by this same rule; a stale
  // or forged event stops here.
  if (item->GetState() == download::DownloadItem::IN_PROGRESS ||
      (ActionsFor(item) & kGpuiDownloadActionCancel)) {
    VLOG(1) << "TangentDownloadsController: refused remove of running "
               "download "
            << id;
    return;
  }
  // Remove from the list only ("delete-from-list"); the file on disk is left
  // alone. OnDownloadRemoved re-pushes both projections.
  item->Remove();
}

void TangentDownloadsController::HandleDownloadsCommand(uint32_t id,
                                                        Command command) {
  content::DownloadManager* manager = download_manager();
  download::DownloadItem* item =
      manager ? manager->GetDownload(id) : nullptr;
  if (!item) {
    return;
  }
  // The row GPUI drew the control from can be stale (the download finished,
  // or another window paused it): the live item decides.
  if (!(ActionsFor(item) & ActionBit(command))) {
    VLOG(1) << "TangentDownloadsController: refused command "
            << static_cast<int>(command) << " for download " << id;
    return;
  }
  if (command == Command::kRetry) {
    RetryDownload(manager, item);
    return;
  }
  if (command == Command::kKeep || command == Command::kDiscard) {
    surfaces::AnswerHeldDownload(item, command == Command::kKeep);
    return;
  }
  DownloadItemModel model(item);
  DownloadCommands commands(model.GetWeakPtr());
  switch (command) {
    case Command::kPause:
      model.ExecuteCommand(&commands, DownloadCommands::PAUSE);
      break;
    case Command::kResume:
      model.ExecuteCommand(&commands, DownloadCommands::RESUME);
      break;
    case Command::kCancel:
      model.ExecuteCommand(&commands, DownloadCommands::CANCEL);
      break;
    case Command::kRetry:
    case Command::kKeep:
    case Command::kDiscard:
      NOTREACHED();
  }
  // The item's own update notifications re-push both projections.
}

void TangentDownloadsController::ScheduleRecentPush() {
  if (!recent_timer_.IsRunning()) {
    recent_timer_.Start(FROM_HERE, base::TimeDelta(), this,
                        &TangentDownloadsController::PushRecent);
  }
}

void TangentDownloadsController::PushRecent() {
  SendRecent(/*look=*/true);
}

void TangentDownloadsController::SendRecent(bool look) {
  if (!view_->gpui_handle()) {
    return;
  }
  content::DownloadManager::DownloadVector items;
  if (auto* manager = download_manager()) {
    manager->GetAllDownloads(&items);
  }
  std::erase_if(items, [](const auto& item) {
    return item->GetState() != download::DownloadItem::COMPLETE ||
           item->IsTransient() || item->IsDangerous() || item->IsInsecure();
  });
  constexpr size_t kRecentLimit = 4;
  const size_t count = std::min(items.size(), kRecentLimit);
  std::partial_sort(items.begin(), items.begin() + count, items.end(),
                    [](const auto& a, const auto& b) {
                      return a->GetEndTime() > b->GetEndTime();
                    });
  std::vector<GpuiDownloadRowInfo> rows;
  for (size_t i = 0; i < count; ++i) {
    rows.push_back(RowFor(items[i]));
  }
  AddPictures(rows, List::kRecent, look);
  SetRecentDownloadsGpuiMac(view_->gpui_handle(), rows,
                            std::exchange(completed_id_, 0));
}

void TangentDownloadsController::OnManagerInitialized(
    content::DownloadManager* manager) {
  // The notifier also calls this during construction for an already-ready
  // manager. RebindProfile publishes that initial snapshot itself.
  if (manager == download_manager()) {
    ScheduleRecentPush();
    ScheduleDownloadsPush(base::TimeDelta());
  }
}

void TangentDownloadsController::OnManagerGoingDown(
    content::DownloadManager* manager) {
  RebindProfile(nullptr);
}

void TangentDownloadsController::OnDownloadCreated(
    content::DownloadManager* manager,
    download::DownloadItem* item) {
  if (item->GetState() == download::DownloadItem::IN_PROGRESS) {
    live_ids_.insert(item->GetId());
  } else if (manager->IsManagerInitialized()) {
    ScheduleRecentPush();
  }
  ScheduleDownloadsPush(kLibraryPushDebounce);
}

void TangentDownloadsController::OnDownloadUpdated(
    content::DownloadManager* manager,
    download::DownloadItem* item) {
  if (item->GetState() == download::DownloadItem::IN_PROGRESS) {
    live_ids_.insert(item->GetId());
  } else {
    const bool was_live = live_ids_.erase(item->GetId()) != 0;
    if (item->GetState() == download::DownloadItem::COMPLETE) {
      // A window can bind mid-transfer. Always refresh, but only animate a
      // transition this window observed, never a history replay.
      if (was_live) {
        completed_id_ = item->GetId();
      }
      ScheduleRecentPush();
    }
  }
  ScheduleDownloadsPush(item->GetState() == download::DownloadItem::IN_PROGRESS
                            ? kLibraryPushDebounce
                            : base::TimeDelta());
}

void TangentDownloadsController::OnDownloadRemoved(
    content::DownloadManager* manager,
    download::DownloadItem* item) {
  live_ids_.erase(item->GetId());
  ScheduleRecentPush();
  ScheduleDownloadsPush(base::TimeDelta());
}

void TangentDownloadsController::OnDownloadDestroyed(
    content::DownloadManager* manager,
    download::DownloadItem* item) {
  live_ids_.erase(item->GetId());
  // The pushes are posted, so they enumerate after the item is gone.
  ScheduleDownloadsPush(base::TimeDelta());
}

void TangentDownloadsController::ScheduleDownloadsPush(
    base::TimeDelta library_delay) {
  if (!active_push_pending_) {
    active_push_pending_ = true;
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentDownloadsController::RunActivePush,
                                  weak_factory_.GetWeakPtr()));
  }
  // Only the searchable history belongs exclusively to the open panel.
  if (!library_open_) {
    return;
  }
  // A running debounce is left alone so steady progress cannot postpone the
  // push forever; a zero delay replaces it.
  if (!library_push_timer_.IsRunning() || library_delay.is_zero()) {
    library_push_timer_.Start(FROM_HERE, library_delay, this,
                              &TangentDownloadsController::RunLibraryPush);
  }
}

void TangentDownloadsController::RunActivePush() {
  active_push_pending_ = false;
  PushActive();
}

void TangentDownloadsController::RunLibraryPush() {
  if (library_open_) {
    PushLibrary();
  }
}

}  // namespace tangent
