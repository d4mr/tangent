// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_tab_id.h"

#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/strings/string_number_conversions.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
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
bool TangentTabId::Migrate(content::WebContents* old_contents,
                           content::WebContents* new_contents) {
  const base::Uuid* old_id = Get(old_contents);
  if (!old_id || !new_contents || new_contents == old_contents) {
    return false;
  }
  // Copy before touching user data: `old_id` points into `old_contents`'
  // storage and a same-pointer hazard is cheap to eliminate outright.
  const base::Uuid value = *old_id;
  if (const base::Uuid* existing = Get(new_contents)) {
    if (*existing == value) {
      old_contents->RemoveUserData(UserDataKey());
      return true;
    }
    // An interleaved GetOrCreate stamped a fresh identity on the replacement
    // before the migration seam ran. The durable identity wins.
    new_contents->RemoveUserData(UserDataKey());
  }
  CreateForWebContents(new_contents, value);
  // The replacement is now the sole live carrier. DiscardWebContentsAt keeps
  // the removed WebContents alive in a unique_ptr until its caller finishes,
  // so leaving the identity attached here would briefly create two live
  // carriers for one durable UUID and make replacement-order tests lie.
  old_contents->RemoveUserData(UserDataKey());
  return true;
}

// static
const base::Uuid* TangentTabId::Get(content::WebContents* contents) {
  TangentTabId* identity = contents ? FromWebContents(contents) : nullptr;
  return identity ? &identity->value() : nullptr;
}

// static
content::WebContents* TangentTabId::FindInModel(TabStripModel* model,
                                                const base::Uuid& uuid) {
  if (!model || !uuid.is_valid()) {
    return nullptr;
  }
  for (int index = 0; index < model->count(); ++index) {
    content::WebContents* contents = model->GetWebContentsAt(index);
    const base::Uuid* candidate = Get(contents);
    if (candidate && *candidate == uuid) {
      return contents;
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
