// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_

#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <string_view>

#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "components/download/content/public/all_download_item_notifier.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// Downloads integration for one Tangent window, split off TangentBrowserView
// (the ReadingListBridge shape: owned unique_ptr, raw_ptr back-reference).
//
// Authority: the displayed profile's DownloadManager and its DownloadItems.
// This controller holds no download facts; it projects them into three pushes
// and executes the user's commands against them:
//  - the in-flight set (set_active_downloads): every in-progress or paused
//    non-transient download, including held files. The footer, hover
//    panel and open Library share this projection.
//  - the Library list (set_downloads): the current query's matches, newest
//    first, as many pages as the panel asked for, plus the match count.
//  - the tray: the latest completed items, independent of Library visibility.
// Search and paging work stops while the Library is closed.
// Each row carries the commands the controller accepts for it right now
// (ActionsFor); HandleDownloadsCommand is the one gateway that executes them
// and re-checks the same rule against the live item first.
class TangentDownloadsController
    : public download::AllDownloadItemNotifier::Observer {
 public:
  // A download control (the GPUI `downloads_command` event).
  enum class Command { kPause, kResume, kCancel, kRetry };
  static std::optional<Command> ParseCommand(std::string_view command);

  // Rows per Library page. The panel asks for the next page with
  // downloads_show_more; a new query starts again at one page.
  static constexpr size_t kPageSize = 200;

  explicit TangentDownloadsController(TangentBrowserView* view);
  TangentDownloadsController(const TangentDownloadsController&) = delete;
  TangentDownloadsController& operator=(const TangentDownloadsController&) =
      delete;
  ~TangentDownloadsController() override;

  // Rebinds the DownloadManager observation to the displayed space profile.
  void RebindProfile(Profile* profile);

  // Downloads library panel (`downloads_*` GPUI events). Opened and Closed
  // start the Library over at the first page of every download. Query re-runs
  // with new search text from the first page; ShowMore adds a page. Open opens
  // (complete) or reveals (otherwise) the file; Remove removes a row that no
  // longer offers Cancel (removing a running download would cancel it).
  void HandleDownloadsOpened();
  void HandleDownloadsClosed();
  void HandleDownloadsQuery(const std::string& query);
  void HandleDownloadsShowMore();
  void HandleDownloadsOpen(uint32_t id);
  void HandleDownloadsRemove(uint32_t id);
  // The one gateway for download controls: executes `command` on download
  // `id` only while ActionsFor(item) carries its bit, else refuses.
  void HandleDownloadsCommand(uint32_t id, Command command);

  // The menu owns a single-use action scoped to this profile binding.
  // File operations are available only for a safe, complete, regular file.
  enum class FileAction { kCopy = 960, kMessages, kAirDrop, kMail, kOpen, kReveal,
                          kHide, kTrash };
  struct FileMenu {
    std::u16string copy_label;
    std::u16string open_label;
    bool messages = false;
    bool air_drop = false;
    bool mail = false;
    // Set only after inspecting the actual target, independent of its type.
    bool file_available = false;
    base::OnceCallback<void(FileAction)> execute;
  };
  void PrepareFileMenu(uint32_t id, base::OnceCallback<void(FileMenu)> ready);

  // Shrinks the Library page so a test can page with a handful of downloads.
  void SetPageSizeForTesting(size_t page_size);

  // download::AllDownloadItemNotifier::Observer:
  void OnManagerInitialized(content::DownloadManager* manager) override;
  void OnManagerGoingDown(content::DownloadManager* manager) override;
  void OnDownloadCreated(content::DownloadManager* manager,
                         download::DownloadItem* item) override;
  void OnDownloadUpdated(content::DownloadManager* manager,
                         download::DownloadItem* item) override;
  void OnDownloadRemoved(content::DownloadManager* manager,
                         download::DownloadItem* item) override;
  void OnDownloadDestroyed(content::DownloadManager* manager,
                           download::DownloadItem* item) override;

 private:
  struct FileTarget;
  content::DownloadManager* download_manager() const;

  // Re-pushes the Library list for the retained query and page count.
  void PushLibrary();
  void PushActive();
  void ScheduleRecentPush();
  void PushRecent();

  // Coalesce in-flight updates into one task even with the Library closed.
  // Only the open Library refreshes history after `library_delay`. Progress and the
  // startup history replay debounce; a download leaving the in-flight set
  // passes zero, so its row never waits a debounce to reappear in the list.
  void ScheduleDownloadsPush(base::TimeDelta library_delay);
  void RunActivePush();
  void RunLibraryPush();

  raw_ptr<TangentBrowserView> view_;
  // Only a live transfer entering COMPLETE can trigger the arrival effect.
  // Restored history, opening a file and subsequent updates cannot replay it.
  std::set<uint32_t> live_ids_;
  uint32_t completed_id_ = 0;
  base::OneShotTimer recent_timer_;
  std::unique_ptr<download::AllDownloadItemNotifier> notifier_;

  // The Library panel's search text and page count, retained so an item
  // change or a remove re-runs the same query (mutate, then re-push truth).
  // No task tracker: GetAllDownloads is synchronous (unlike HistoryService).
  std::string downloads_query_text_;
  size_t page_size_ = kPageSize;
  size_t downloads_limit_ = kPageSize;

  // Mirrors the panel's downloads_opened / downloads_closed events.
  bool library_open_ = false;
  bool active_push_pending_ = false;
  base::OneShotTimer library_push_timer_;

  base::WeakPtrFactory<TangentDownloadsController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_
