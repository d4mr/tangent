// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_archive_controller.h"

#include <algorithm>
#include <optional>
#include <utility>
#include <vector>

#include "base/i18n/string_search.h"
#include "base/strings/utf_string_conversions.h"
#include "base/uuid.h"
#include "chrome/browser/profiles/profile.h"
#include "components/url_formatter/elide_url.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_browser_view_mac.h"
#include "tangent/browser/ui/views/tangent_favicon_controller.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {

namespace {

// The site under a row's title, as a person knows it.
std::string SiteOf(const GURL& url) {
  if (!url.SchemeIsHTTPOrHTTPS()) {
    return browser_view_internal::TangentDisplayUrl(url);
  }
  return base::UTF16ToUTF8(
      url_formatter::FormatUrlForDisplayOmitSchemePathAndTrivialSubdomains(
          url));
}

uint8_t StateOf(const TabArchive* archive) {
  if (!archive) {
    return TANGENT_ARCHIVE_READY;  // A private window: nothing, for good.
  }
  switch (archive->state()) {
    case TabArchive::State::kLoading:
      return TANGENT_ARCHIVE_LOADING;
    case TabArchive::State::kReady:
      return TANGENT_ARCHIVE_READY;
    case TabArchive::State::kUnavailable:
      return TANGENT_ARCHIVE_UNAVAILABLE;
  }
}

bool Matches(
    const ArchivedTab& tab,
    base::i18n::FixedPatternStringSearchIgnoringCaseAndAccents& query) {
  return std::ranges::any_of(tab.pages, [&](const ArchivedPage& page) {
    return query.Search(base::UTF8ToUTF16(page.title), nullptr, nullptr) ||
           query.Search(base::UTF8ToUTF16(page.url.spec()), nullptr, nullptr);
  });
}

}  // namespace

TangentArchiveController::TangentArchiveController(TangentBrowserView* view)
    : view_(view) {}

TangentArchiveController::~TangentArchiveController() {
  Observe(nullptr);
}

void TangentArchiveController::Observe(TabArchive* archive) {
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

void TangentArchiveController::RebindProfile(Profile* profile) {
  if (!shown_) {
    return;
  }
  TabArchive* const archive =
      profile ? TabArchive::GetForProfile(profile) : nullptr;
  if (archive != archive_) {
    Observe(archive);
    limit_ = kPageSize;
    Push();
  }
}

void TangentArchiveController::Show(const std::string& query) {
  if (!shown_ || query != query_) {
    limit_ = kPageSize;
  }
  shown_ = true;
  query_ = query;
  Profile* const profile = view_->DisplayedProfile();
  Observe(profile ? TabArchive::GetForProfile(profile) : nullptr);
  Push();
}

void TangentArchiveController::Hide() {
  shown_ = false;
  query_.clear();
  limit_ = kPageSize;
  Observe(nullptr);
  // The rows stay as they are for the closing slide.
}

void TangentArchiveController::ShowMore() {
  limit_ += kPageSize;
  Push();
}

void TangentArchiveController::Open(const std::string& id) {
  const base::Uuid uuid = base::Uuid::ParseLowercase(id);
  Profile* const profile = view_->DisplayedProfile();
  if (uuid.is_valid() && profile) {
    TabArchiver::GetInstance()->Restore(profile, uuid, view_->viewport_id());
  }
}

void TangentArchiveController::Remove(const std::string& id) {
  const base::Uuid uuid = base::Uuid::ParseLowercase(id);
  if (uuid.is_valid() && archive_) {
    archive_->Remove({uuid});
  }
}

void TangentArchiveController::Clear() {
  if (archive_) {
    archive_->Clear();
  }
}

void TangentArchiveController::OnTabArchiveChanged() {
  Push();
}

void TangentArchiveController::OnTabArchiveShutdown() {
  Observe(nullptr);
}

void TangentArchiveController::Push() {
  if (!shown_ || !view_->gpui_handle()) {
    return;
  }
  const std::optional<workspace::SpaceRecord> space =
      TangentWorkspaceService::GetInstance()->FindSpace(
          view_->ActiveSpaceIdString());
  const bool dark = !space || space->theme_appearance == 0;
  base::i18n::FixedPatternStringSearchIgnoringCaseAndAccents query(
      base::UTF8ToUTF16(query_));
  std::vector<GpuiArchivedTabInfo> rows;
  size_t total = 0;
  if (archive_) {
    for (const ArchivedTab& tab : archive_->entries()) {
      if (!query_.empty() && !Matches(tab, query)) {
        continue;
      }
      if (++total > limit_) {
        continue;
      }
      const ArchivedPage& page = tab.pages.front();
      GpuiArchivedTabInfo row;
      row.id = tab.id().AsLowercaseString();
      row.title = page.title;
      row.site = SiteOf(page.url);
      row.archived_unix_sec = tab.archived.ToTimeT();
      row.panes = static_cast<uint8_t>(tab.pages.size());
      if (TangentFaviconController* icons = view_->favicon_controller()) {
        // From this Mac only: no page is asked for its icon.
        row.favicon_png = icons->HiResFaviconPngFor(
            archive_->profile(), page.url, /*contents=*/nullptr, dark);
      }
      rows.push_back(std::move(row));
    }
  }
  SetArchiveGpuiMac(view_->gpui_handle(), rows, total, StateOf(archive_));
}

}  // namespace tangent
