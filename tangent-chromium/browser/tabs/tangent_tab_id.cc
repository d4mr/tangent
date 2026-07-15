// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_tab_id.h"

#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/strings/string_number_conversions.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface_iterator.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/sessions/content/session_tab_helper.h"
#include "content/public/browser/web_contents.h"

namespace tangent {

TangentTabId::TangentTabId(content::WebContents* contents, base::Uuid value)
    : WebContentsUserData(*contents), value_(std::move(value)) {
  CHECK(value_.is_valid());
}

TangentTabId::~TangentTabId() = default;

// static
const base::Uuid& TangentTabId::GetOrCreate(content::WebContents* contents) {
  CHECK(contents);
  TangentTabId* identity = FromWebContents(contents);
  if (!identity) {
    CreateForWebContents(contents, base::Uuid::GenerateRandomV4());
    identity = FromWebContents(contents);
  }
  CHECK(identity);
  return identity->value();
}

// static
bool TangentTabId::Restore(content::WebContents* contents,
                           const base::Uuid& uuid) {
  if (!contents || !uuid.is_valid()) {
    return false;
  }
  if (TangentTabId* existing = FromWebContents(contents)) {
    return existing->value() == uuid;
  }
  CreateForWebContents(contents, uuid);
  return true;
}

// static
const base::Uuid* TangentTabId::Get(content::WebContents* contents) {
  TangentTabId* identity = contents ? FromWebContents(contents) : nullptr;
  return identity ? &identity->value() : nullptr;
}

// static
content::WebContents* TangentTabId::FindByUuid(Profile* profile,
                                               const base::Uuid& uuid) {
  if (!profile || !uuid.is_valid()) {
    return nullptr;
  }
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->IsDeleteScheduled() || window->GetProfile() != profile) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int index = 0; index < model->count(); ++index) {
      content::WebContents* contents = model->GetWebContentsAt(index);
      const base::Uuid* candidate = Get(contents);
      if (candidate && *candidate == uuid) {
        return contents;
      }
    }
  }
  return nullptr;
}

// static
content::WebContents* TangentTabId::FindBySessionId(int32_t session_id) {
  for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
    if (window->IsDeleteScheduled()) {
      continue;
    }
    TabStripModel* model = window->GetTabStripModel();
    for (int index = 0; index < model->count(); ++index) {
      content::WebContents* contents = model->GetWebContentsAt(index);
      if (contents &&
          sessions::SessionTabHelper::IdForTab(contents).id() == session_id) {
        return contents;
      }
    }
  }
  return nullptr;
}

// static
void TangentTabId::PopulateExtraData(
    content::WebContents* contents,
    std::map<std::string, std::string>* extra_data) {
  if (!contents || !extra_data) {
    return;
  }
  const base::Uuid& uuid = GetOrCreate(contents);
  extra_data->insert_or_assign(std::string(kExtraDataKey),
                               uuid.AsLowercaseString());
}

// static
bool TangentTabId::RestoreFromExtraData(
    content::WebContents* contents,
    const std::map<std::string, std::string>& extra_data) {
  auto it = extra_data.find(std::string(kExtraDataKey));
  if (it == extra_data.end()) {
    return false;
  }
  return Restore(contents, base::Uuid::ParseLowercase(it->second));
}

// static
std::array<uint8_t, 16> TangentTabId::ToBytes(const base::Uuid& uuid) {
  std::array<uint8_t, 16> bytes{};
  if (!uuid.is_valid()) {
    return bytes;
  }
  std::string hex;
  hex.reserve(32);
  for (char c : uuid.AsLowercaseString()) {
    if (c != '-') {
      hex.push_back(c);
    }
  }
  if (!base::HexStringToSpan(hex, bytes)) {
    bytes.fill(0);
  }
  return bytes;
}

// static
base::Uuid TangentTabId::FromBytes(const std::array<uint8_t, 16>& bytes) {
  const std::string hex = base::HexEncode(bytes);
  if (hex.size() != 32) {
    return base::Uuid();
  }
  const std::string formatted = hex.substr(0, 8) + "-" + hex.substr(8, 4) +
                                "-" + hex.substr(12, 4) + "-" +
                                hex.substr(16, 4) + "-" + hex.substr(20);
  return base::Uuid::ParseCaseInsensitive(formatted);
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentTabId);

}  // namespace tangent
