// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_

#include <cstdint>
#include <string>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/scoped_observation.h"
#include "components/download/public/common/download_item.h"
#include "content/public/browser/download_manager.h"

class Profile;

namespace tangent {

class TangentBrowserView;

class TangentDownloadsController : public content::DownloadManager::Observer,
                                   public download::DownloadItem::Observer {
 public:
  explicit TangentDownloadsController(TangentBrowserView* view);
  TangentDownloadsController(const TangentDownloadsController&) = delete;
  TangentDownloadsController& operator=(const TangentDownloadsController&) =
      delete;
  ~TangentDownloadsController() override;

  // Rebinds the DownloadManager observation to the displayed space profile.
  void RebindProfile(Profile* profile);

  // Downloads library panel (`downloads_*` GPUI events). HandleDownloadsQuery
  // enumerates GetAllDownloads (synchronous — no task tracker), filters by
  // substring on filename/host, sorts newest-first, caps, and pushes
  // set_downloads. Open opens (complete) or reveals (in progress) the file by
  // id; Remove removes the row by id then re-runs the current query.
  void HandleDownloadsQuery(const std::string& query);
  void HandleDownloadsOpen(uint32_t id);
  void HandleDownloadsRemove(uint32_t id);

  // content::DownloadManager::Observer: adopt the newest in-progress download
  // as the single tracked item (v1: one per window's profile).
  void OnDownloadCreated(content::DownloadManager* manager,
                         download::DownloadItem* item) override;
  void ManagerGoingDown(content::DownloadManager* manager) override;

  // download::DownloadItem::Observer: push progress/state for the tracked
  // item.
  void OnDownloadUpdated(download::DownloadItem* item) override;
  void OnDownloadRemoved(download::DownloadItem* item) override;
  void OnDownloadDestroyed(download::DownloadItem* item) override;

 private:
  Profile* profile();

  // Download pill plumbing: (re)target the tracked item and push its
  // filename/progress/state (or the none sentinel) to GPUI.
  void AdoptDownload(download::DownloadItem* item);
  void PushDownloadToGpui(download::DownloadItem* item);
  void PushDownloadNone();
  void ScheduleDownloadAutoHide(uint32_t download_id);
  void ClearDownloadIfCurrent(uint32_t download_id);

  // Debounced re-push of the downloads list to GPUI (hover preview + Library)
  // after the download set changes — including the startup history-DB replay
  // burst.
  void ScheduleDownloadsListRefresh();
  void RefreshDownloadsList();

  raw_ptr<TangentBrowserView> view_;
  std::string profile_key_;

  // Downloads library panel's current search text, retained so a
  // downloads_remove can re-run the same query to reconcile the pushed list.
  // No task tracker: GetAllDownloads is synchronous (unlike HistoryService).
  std::string downloads_query_text_;
  // True while a debounced downloads-list refresh is queued (collapses the
  // per-item OnDownloadCreated burst from history replay into one push).
  bool downloads_refresh_pending_ = false;

  // Download indicator observations. `download_item_observation_` tracks the
  // single adopted item; reset in OnDownloadRemoved/Destroyed so the source
  // pointer never dangles.
  base::ScopedObservation<content::DownloadManager,
                          content::DownloadManager::Observer>
      download_manager_observation_{this};
  base::ScopedObservation<download::DownloadItem,
                          download::DownloadItem::Observer>
      download_item_observation_{this};

  base::WeakPtrFactory<TangentDownloadsController> weak_factory_{this};
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_DOWNLOADS_CONTROLLER_H_
