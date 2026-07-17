// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_
#define TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_

#include <array>
#include <cstdint>
#include <map>
#include <string>
#include <string_view>

#include "base/uuid.h"
#include "content/public/browser/web_contents_user_data.h"

class TabStripModel;

namespace content {
class WebContents;
}

namespace tangent {

// Stable Tangent identity attached to the live WebContents. Chromium
// SessionTabHelper IDs remain ephemeral runtime handles and must never cross
// the persistence or GPUI boundary.
class TangentTabId : public content::WebContentsUserData<TangentTabId> {
 public:
  static constexpr std::string_view kExtraDataKey = "tangent.tab_uuid";

  TangentTabId(const TangentTabId&) = delete;
  TangentTabId& operator=(const TangentTabId&) = delete;
  ~TangentTabId() override;

  static const base::Uuid& GetOrCreate(content::WebContents* contents);

  // Stamps a persisted identity before the restored tab enters a TabStrip.
  // Returns false for invalid UUIDs or if a different identity is already
  // attached; UUID replacement is forbidden.
  static bool Restore(content::WebContents* contents, const base::Uuid& uuid);

  static const base::Uuid* Get(content::WebContents* contents);
  // Resolves identity only inside an already-chosen authoritative model.
  // Callers must resolve the space host first; this API deliberately cannot
  // scan BrowserList or infer ownership from a profile.
  static content::WebContents* FindInModel(TabStripModel* model,
                                           const base::Uuid& uuid);

  // Compatibility bridge for the one-time Chromium-session migration. The
  // UUID is written into tab extra_data and restored before strip insertion,
  // allowing a shadow Tangent snapshot to re-associate the legacy-restored
  // WebContents with its durable space. Authoritative Tangent restore reads
  // the UUID directly from its own snapshot.
  static void PopulateExtraData(content::WebContents* contents,
                                std::map<std::string, std::string>* extra_data);
  static bool RestoreFromExtraData(
      content::WebContents* contents,
      const std::map<std::string, std::string>& extra_data);

  static std::array<uint8_t, 16> ToBytes(const base::Uuid& uuid);
  static base::Uuid FromBytes(const std::array<uint8_t, 16>& bytes);

  const base::Uuid& value() const { return value_; }

 private:
  TangentTabId(content::WebContents* contents, base::Uuid value);

  friend class content::WebContentsUserData<TangentTabId>;
  WEB_CONTENTS_USER_DATA_KEY_DECL();

  const base::Uuid value_;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_
