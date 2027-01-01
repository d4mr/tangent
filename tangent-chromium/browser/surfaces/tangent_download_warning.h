// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_DOWNLOAD_WARNING_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_DOWNLOAD_WARNING_H_

#include <map>
#include <memory>
#include <string>

namespace content {
class DownloadManager;
}

namespace download {
class DownloadItem;
}

namespace tangent::surfaces {

class DownloadWarning;

// What a held download's own row says and offers, where it has no card: its
// warning's reason, and which of the two answers the warning takes now.
struct HeldDownload {
  std::string reason;
  bool can_keep = false;
  bool can_discard = false;
};

// Starts publishing `manager`'s held downloads (dangerous, suspicious or
// insecure: those waiting on the user's keep / discard) as owned surfaces.
// the Chromium patch calls it once per profile, where DownloadCoreServiceImpl
// creates the manager, so every download of every profile is covered whether
// or not a window shows that profile; the watcher lives with the profile.
void WatchDownloadWarnings(content::DownloadManager* manager);

// A window's tabs changed: the warnings that found no tab to show on look
// again.
void HostHomelessDownloadWarnings();

// `item`'s question, and its answer, for a row that shows the download. Both
// go to the same DownloadWarning as the card's buttons, which alone decides
// what is offered and runs it; they need no tab. Empty, or false, while the
// download has no warning. AnswerHeldDownload may destroy `item`.
HeldDownload HeldDownloadFor(download::DownloadItem* item);
bool AnswerHeldDownload(download::DownloadItem* item, bool keep);

// The one owner of a profile's download warnings: at most one per item,
// created when an item starts waiting on the user and destroyed when it stops,
// is removed, or is destroyed. Driven by the profile's download notifications;
// exposed so unit tests can drive it with mock items.
//
// Chromium decides everything: the verdict, the words, which buttons to
// offer, and what each does. A warning publishes those as facts and runs the
// chosen command the way the stock bubble does. Its card lives on the tab
// that started the download, or, when that tab is gone, on the tab shown by
// the most recently focused window of the download's profile; it moves there
// if its tab closes first, and waits for such a tab while there is none.
class DownloadWarnings {
 public:
  DownloadWarnings();
  DownloadWarnings(const DownloadWarnings&) = delete;
  DownloadWarnings& operator=(const DownloadWarnings&) = delete;
  ~DownloadWarnings();

  // Re-evaluates `item`: creates its warning when it newly waits on the user,
  // destroys it when it no longer does.
  void Sync(download::DownloadItem* item);
  // `item` is being removed or destroyed.
  void Forget(download::DownloadItem* item);
  // The manager is going down.
  void Clear();

  // HeldDownloadFor and AnswerHeldDownload, for this profile's items.
  HeldDownload Describe(const download::DownloadItem* item) const;
  bool Answer(const download::DownloadItem* item, bool keep);

 private:
  std::map<const download::DownloadItem*, std::unique_ptr<DownloadWarning>>
      warnings_;
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_DOWNLOAD_WARNING_H_
