// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_CORE_H_
#define TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_CORE_H_

#include <cstddef>
#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/uuid.h"
#include "base/values.h"
#include "url/gurl.h"

class PrefRegistrySimple;

namespace user_prefs {
class PrefRegistrySyncable;
}

// The browser-free rules of the WebKit/FairPlay tab surface: what durable data
// is admissible and how its two pref tables move. Session files and prefs are
// external input (docs/engineering-rules.md), so every reader here fails closed
// to "a normal Chromium tab" or "no row".
namespace tangent::webkit {

// The wire value of `tangent_gpui_window_set_page_engine`, append-only.
enum class PageEngine : uint8_t { kChromium = 0, kWebKit = 1 };

// `SessionTab::extra_data`, beside the tab's durable identity.
inline constexpr char kContentEngineExtraDataKey[] = "tangent.content_engine";
inline constexpr char kWebKitUrlExtraDataKey[] = "tangent.webkit_url";
inline constexpr char kWebKitEngineValue[] = "webkit";
inline constexpr size_t kMaxWebKitUrlBytes = 2048;

// Profile pref: the https origins the user chose to always open in WebKit.
inline constexpr char kWebKitOriginsPref[] = "tangent.webkit_origins";
inline constexpr size_t kMaxWebKitOrigins = 256;

// Local State pref: {profile basename: {uuid, state}}.
inline constexpr char kWebKitDataStoresPref[] = "tangent.webkit_data_stores";

void RegisterWebKitProfilePrefs(user_prefs::PrefRegistrySyncable* registry);
void RegisterWebKitLocalStatePrefs(PrefRegistrySimple* registry);

// A URL a WebKit tab may hold: valid, https, within the session bound, and
// carrying no credentials.
bool IsValidWebKitUrl(const GURL& url);

// The URL a session row asks to reopen in WebKit; nullopt for a normal tab or
// any malformed row.
std::optional<GURL> ParseWebKitSession(
    const std::map<std::string, std::string>& extra_data);
// Writes the row for `url`, or erases it when `url` is not admissible.
void WriteWebKitSession(const GURL& url,
                        std::map<std::string, std::string>* extra_data);
void EraseWebKitSession(std::map<std::string, std::string>* extra_data);

// The serialized https origin of `url`; nullopt when it cannot be remembered.
std::optional<std::string> RememberableOrigin(const GURL& url);
bool IsOriginRemembered(const base::ListValue& origins, const GURL& url);

enum class RememberResult { kChanged, kUnchanged, kRejected };
// A rejected write leaves `origins` exactly as it was.
RememberResult SetOriginRemembered(base::ListValue& origins,
                                   const GURL& url,
                                   bool remember);

// One profile's WebKit data store, by the identifier WebKit keys it on.
enum class DataStoreState { kActive, kDeleting };
struct DataStoreRow {
  base::Uuid id;
  DataStoreState state = DataStoreState::kActive;

  friend bool operator==(const DataStoreRow&, const DataStoreRow&) = default;
};

// Nullopt for an absent or malformed row.
std::optional<DataStoreRow> ReadDataStoreRow(const base::DictValue& table,
                                             std::string_view basename);
// The profile's active row, creating it from `fresh` when there is none or
// the one there is malformed. Nullopt while the profile's store is being
// deleted: a deleting identifier is never handed out again. The caller
// persists the table BEFORE creating the store it names.
std::optional<DataStoreRow> GetOrCreateDataStoreRow(base::DictValue& table,
                                                    std::string_view basename,
                                                    const base::Uuid& fresh);
// False when the profile has no well-formed row (nothing to delete).
bool MarkDataStoreDeleting(base::DictValue& table, std::string_view basename);
// Every row whose deletion has not been confirmed, for the launch retry.
std::vector<std::pair<std::string, base::Uuid>> DataStoresPendingDeletion(
    const base::DictValue& table);
// Drops a `deleting` row once WebKit confirmed the removal of exactly `id`.
bool ForgetDeletedDataStore(base::DictValue& table,
                            std::string_view basename,
                            const base::Uuid& id);

}  // namespace tangent::webkit

#endif  // TANGENT_BROWSER_WEBKIT_TANGENT_CONTENT_ENGINE_CORE_H_
