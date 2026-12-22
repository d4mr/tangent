// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UI_VIEWS_TANGENT_ARCHIVE_CONTROLLER_H_
#define TANGENT_BROWSER_UI_VIEWS_TANGENT_ARCHIVE_CONTROLLER_H_

#include <cstddef>
#include <string>

#include "base/memory/raw_ptr.h"
#include "tangent/browser/archive/tab_archive.h"

class Profile;

namespace tangent {

class TangentBrowserView;

// The Library's Archive section in one window. It projects the displayed
// profile's TabArchive while the section is on screen, and hands every press
// to TabArchive or TabArchiver. It holds no records.
class TangentArchiveController : public TabArchive::Observer {
 public:
  // Rows per page; Show More adds one.
  static constexpr size_t kPageSize = 100;

  explicit TangentArchiveController(TangentBrowserView* view);
  TangentArchiveController(const TangentArchiveController&) = delete;
  TangentArchiveController& operator=(const TangentArchiveController&) = delete;
  ~TangentArchiveController() override;

  // The window shows a space of `profile` now.
  void RebindProfile(Profile* profile);

  // The section is on screen, with this search text.
  void Show(const std::string& query);
  void Hide();
  void ShowMore();
  void Open(const std::string& id);
  void Remove(const std::string& id);
  void Clear();

  // Pushes the rows again if the section is on screen (a site's icon came).
  void Push();

  // TabArchive::Observer:
  void OnTabArchiveChanged() override;
  void OnTabArchiveShutdown() override;

 private:
  void Observe(TabArchive* archive);

  const raw_ptr<TangentBrowserView> view_;
  raw_ptr<TabArchive> archive_ = nullptr;
  bool shown_ = false;
  std::string query_;
  size_t limit_ = kPageSize;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_UI_VIEWS_TANGENT_ARCHIVE_CONTROLLER_H_
