// Copyright 2026 The Tangent Authors
#include "tangent/browser/import/onboarding_tabs.h"

#include <iterator>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_util.h"
#include "base/strings/strcat.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/dia_database.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/imported_tabs.h"
#include "tangent/browser/import/tangent_import_coordinator.h"

namespace tangent::onboarding {
namespace {
// "Default" is the name of a folder, not of anything the person knows.
std::string SpaceName(const Source& source) {
  return source.name.empty() || source.name == "Default" ? source.browser
                                                         : source.name;
}

std::vector<Collection> Arrange(const Source& source, ImportedTabs tabs) {
  std::vector<Collection> out;
  tabs.loose.name = SpaceName(source);
  if (tabs.spaces.empty()) {
    if (!tabs.loose.entries.empty())
      out.push_back(std::move(tabs.loose));
  } else {
    out = std::move(tabs.spaces);
    // Tabs without a space of their own join the first one.
    out.front().entries.insert(
        out.front().entries.end(),
        std::make_move_iterator(tabs.loose.entries.begin()),
        std::make_move_iterator(tabs.loose.entries.end()));
  }
  if (!tabs.favorites.entries.empty())
    out.push_back(std::move(tabs.favorites));
  return out;
}

bool Gecko(const Source& source) {
  return source.browser == "Firefox" || source.browser == "Zen";
}

// Spaces come before everything else, so the first selected space receives
// the bookmarks, as it does for Arc.
void AddTabs(std::vector<Collection> tabs, Preview& preview) {
  preview.collections.insert(preview.collections.begin(),
                             std::make_move_iterator(tabs.begin()),
                             std::make_move_iterator(tabs.end()));
}

Collection LockedTabs(const Source& source) {
  Collection out{SpaceName(source), {}, ArcSpaceStyle{}};
  out.locked = Protected::kTabs;
  return out;
}

void AddFound(const Source& source, ImportedTabs tabs, Preview& preview) {
  switch (tabs.status) {
    case TabStatus::kOk:
      AddTabs(Arrange(source, std::move(tabs)), preview);
      break;
    case TabStatus::kProtected: {
      std::vector<Collection> locked;
      locked.push_back(LockedTabs(source));
      AddTabs(std::move(locked), preview);
      break;
    }
    case TabStatus::kNone:
      break;
    case TabStatus::kUnreadable:
    case TabStatus::kWrongKey:
      preview.warning += source.browser + "’s tabs couldn’t be read. ";
      break;
  }
}
}  // namespace

ProtectedResult::ProtectedResult() = default;
ProtectedResult::ProtectedResult(ProtectedStatus status) : status(status) {}
ProtectedResult::ProtectedResult(ProtectedResult&&) = default;
ProtectedResult& ProtectedResult::operator=(ProtectedResult&&) = default;
ProtectedResult::~ProtectedResult() = default;

PreviewFiles::PreviewFiles(Source source) : source(std::move(source)) {}
PreviewFiles::PreviewFiles(PreviewFiles&&) = default;
PreviewFiles& PreviewFiles::operator=(PreviewFiles&&) = default;
PreviewFiles::~PreviewFiles() = default;

PreviewFiles ReadPreviewFiles(const Source& source) {
  PreviewFiles out(source);
  out.preview = ReadCollections(source);
  if (source.browser == "Arc")
    return out;
  if (source.browser == "Dia") {
    // Dia's own sidebar has its tabs. Its session files, if any, repeat them.
    if (HasDiaSidebar(source)) {
      std::vector<Collection> locked;
      locked.push_back(LockedTabs(source));
      AddTabs(std::move(locked), out.preview);
    }
    return out;
  }
  if (Gecko(source)) {
    AddFound(source, ReadGeckoTabs(source.path, source.browser == "Zen"),
             out.preview);
    return out;
  }
  out.session = std::make_unique<ChromiumSession>(ReadChromiumSession(
      source.path, source.browser == "Vivaldi", nullptr));
  return out;
}

Preview FinishPreview(PreviewFiles files) {
  if (files.session) {
    AddFound(files.source, ReplayChromiumSession(std::move(*files.session)),
             files.preview);
  }
  return std::move(files.preview);
}

ProtectedResult FinishProtected(const Source& source, ProtectedResult files) {
  if (!files.session)
    return files;
  auto tabs = ReplayChromiumSession(std::move(*files.session));
  switch (tabs.status) {
    case TabStatus::kOk: {
      ProtectedResult out;
      out.collections = Arrange(source, std::move(tabs));
      return out;
    }
    case TabStatus::kNone:
      return ProtectedResult(ProtectedStatus::kNone);
    case TabStatus::kWrongKey:
      return ProtectedResult(ProtectedStatus::kWrongKey);
    case TabStatus::kProtected:
    case TabStatus::kUnreadable:
      return ProtectedResult(ProtectedStatus::kUnreadable);
  }
}

ProtectedResult ReadProtectedFiles(const Source& source,
                                   Protected what,
                                   const SafeStorageKey& key) {
  if (what == Protected::kTabs && source.browser == "Dia") {
    auto dia = ReadDiaSidebar(source, key);
    ProtectedResult out;
    switch (dia.status) {
      case DiaStatus::kOk:
        out.collections = std::move(dia.collections);
        break;
      case DiaStatus::kMissing:
        out.status = ProtectedStatus::kNone;
        break;
      case DiaStatus::kWrongKeyOrFormat:
        out.status = ProtectedStatus::kWrongKey;
        break;
      case DiaStatus::kDamaged:
        out.status = ProtectedStatus::kUnreadable;
        break;
    }
    return out;
  }
  if (what == Protected::kTabs) {
    ProtectedResult out;
    out.session = std::make_unique<ChromiumSession>(
        ReadChromiumSession(source.path, source.browser == "Vivaldi", &key));
    return out;
  }
  ProtectedResult out(ProtectedStatus::kNone);
  for (const char* name : {"Bookmarks", "AccountBookmarks"}) {
    const auto path =
        source.path.Append(base::StrCat({"Encrypted", name, "2"}));
    if (!base::PathExists(path))
      continue;
    const auto file = ReadSourceFile(path, 32 * 1024 * 1024);
    const auto text =
        file ? key.Decrypt(base::as_byte_span(*file)) : std::nullopt;
    if (!text) {
      if (out.status != ProtectedStatus::kOk)
        out.status = file ? ProtectedStatus::kWrongKey
                          : ProtectedStatus::kUnreadable;
      continue;
    }
    bool valid = false;
    auto entries = ParseChromiumBookmarksJson(text->view(), &valid);
    if (!valid) {
      if (out.status != ProtectedStatus::kOk)
        out.status = ProtectedStatus::kUnreadable;
      continue;
    }
    out.status = ProtectedStatus::kOk;
    if (!entries.empty())
      out.collections.push_back({std::string_view(name) == "Bookmarks"
                                     ? "Bookmarks"
                                     : "Account bookmarks",
                                 std::move(entries), std::nullopt});
  }
  return out;
}
}  // namespace tangent::onboarding
