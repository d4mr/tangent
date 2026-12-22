// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_
#define TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <string>
#include <string_view>

#include "base/memory/raw_ptr.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "content/public/browser/web_contents_observer.h"
#include "content/public/browser/web_contents_user_data.h"

class TabStripModel;

namespace content {
class WebContents;
}

namespace tangent {

// Stable Tangent identity attached to the live WebContents. Chromium
// SessionTabHelper IDs remain ephemeral runtime handles and must never cross
// the persistence or GPUI boundary.
//
// Observes its own contents so a discard moves the identity on Chromium's
// FIRST discard hook (AboutToBeDiscarded), before TabModel::DiscardContents
// and before any TabStripModelObserver hears kReplaced. An in-place discard
// (kWebContentsDiscard) names the same contents and moves nothing.
class TangentTabId : public content::WebContentsUserData<TangentTabId>,
                     public content::WebContentsObserver {
 public:
  static constexpr std::string_view kExtraDataKey = "tangent.tab_uuid";
  // The user's name for this tab (Rename tab). Rides beside the UUID in
  // `SessionTab::extra_data`, so every path that carries the identity (session
  // restore, reopen closed tab, a host move, a discard) carries the name. An
  // empty value in the command log records a cleared name.
  static constexpr std::string_view kCustomTitleExtraDataKey =
      "tangent.custom_title";
  static constexpr size_t kMaxCustomTitleBytes = 1024;

  TangentTabId(const TangentTabId&) = delete;
  TangentTabId& operator=(const TangentTabId&) = delete;
  ~TangentTabId() override;

  static const base::Uuid& GetOrCreate(content::WebContents* contents);

  // Stamps a persisted identity before the restored tab enters a TabStrip.
  // Returns false for invalid UUIDs, if a different identity is already
  // attached, or if another live WebContents in the same profile already
  // carries the UUID. UUID replacement and same-profile duplicates are
  // forbidden; equal durable UUIDs in different profiles are valid.
  static bool Restore(content::WebContents* contents, const base::Uuid& uuid);

  // Carries the durable identity across a contents-replace (tab discard:
  // TabLifecycleUnit::FinishDiscard destroys the old WebContents and swaps a
  // fresh one into the TabModel — with kWebContentsDiscard disabled on
  // desktop this is the ONLY path that preserves the logical tab while
  // changing the WebContents). Without this, every durable reference — the
  // saved/favorites tangent.tab_uuid binding, the workspace displayed-tab
  // record, SelectTab resolution — dangles after a discard. This is the one
  // legitimate identity-replacement writer: if an interleaved observer
  // already stamped a fresh uuid on the replacement (GetOrCreate racing the
  // kReplaced notification order), the fresh uuid is discarded in favor of
  // the old contents' identity. Returns false when the old contents carries
  // no identity (nothing to migrate). A successful migration RELEASES the
  // identity on `old_contents`: the replacement is the sole live carrier even
  // while Chromium's discard caller still owns the old WebContents, Get()
  // answers null for the old contents, and GetOrCreate() on it returns the
  // same durable value instead of minting a competitor that a later
  // migration would promote over the real identity. Repeating a completed
  // migration (the kReplaced fallback after the first hook) is a no-op that
  // reports whether the replacement carries the identity.
  static bool Migrate(content::WebContents* old_contents,
                      content::WebContents* new_contents);

  static const base::Uuid* Get(content::WebContents* contents);

  // The user's name for this tab; empty when it has none. A carrier released
  // by a discard keeps answering until it dies, so the row cannot flash the
  // page title between the discard hook and the model's swap.
  static std::u16string CustomTitle(content::WebContents* contents);
  // The one write path for the name: stores it on the live carrier and appends
  // it to the session's command log. An empty `title` clears it. Returns false,
  // changing nothing, for contents with no live identity or a title that is
  // not valid UTF-8 or exceeds kMaxCustomTitleBytes (GPUI input is hostile).
  static bool SetCustomTitle(content::WebContents* contents,
                             std::string_view title);

  // Writes when this tab was last in front to the session, which is what a
  // restart gives back to its page.
  static void SaveLastActiveTime(content::WebContents* contents,
                                 base::Time time);

  // Resolves identity only inside an already-chosen authoritative model.
  // Callers must resolve the space host first; this API deliberately cannot
  // scan BrowserList or infer ownership from a profile.
  static content::WebContents* FindInModel(TabStripModel* model,
                                           const base::Uuid& uuid);
  // The one live carrier of `uuid` in `profile_key`'s namespace, or null.
  // Identity says nothing about ownership: which host holds the carrier is
  // Chromium's TabModel fact (tabs::TabInterface), and the caller checks
  // that host's Tangent role. No caller scans hosts to find a tab.
  static content::WebContents* FindLive(const std::string& profile_key,
                                        const base::Uuid& uuid);

  // How durable tab identity survives a restart: the UUID rides in Chromium's
  // own `SessionTab::extra_data`, written on save and read back before strip
  // insertion. That is the WHOLE mechanism — Chromium's session service is the
  // single restore authority and there is no Tangent-side session snapshot
  // (docs/tab-model.md, "Persistence and restore").
  static void PopulateExtraData(content::WebContents* contents,
                                std::map<std::string, std::string>* extra_data);
  static bool RestoreFromExtraData(
      content::WebContents* contents,
      const std::map<std::string, std::string>& extra_data);

  static std::array<uint8_t, 16> ToBytes(const base::Uuid& uuid);
  static base::Uuid FromBytes(const std::array<uint8_t, 16>& bytes);

  const base::Uuid& value() const { return value_; }

  // content::WebContentsObserver:
  void AboutToBeDiscarded(content::WebContents* new_contents) override;
  void OnVisibilityChanged(content::Visibility visibility) override;
  void BeforeUnloadDialogCancelled() override;

 private:
  TangentTabId(content::WebContents* contents, base::Uuid value);

  friend class content::WebContentsUserData<TangentTabId>;
  WEB_CONTENTS_USER_DATA_KEY_DECL();

  const std::string profile_key_;
  const raw_ptr<content::WebContents> contents_;
  const base::Uuid value_;
  std::u16string custom_title_;
  // True once the identity moved to a replacement contents. This object then
  // only marks the dying carrier; it is out of the live registry.
  bool released_ = false;
};

}  // namespace tangent

#endif  // TANGENT_BROWSER_TABS_TANGENT_TAB_ID_H_
