// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/tabs/tangent_tab_id.h"

#include <compare>
#include <string_view>
#include <utility>

#include "base/check.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/sessions/session_service.h"
#include "chrome/browser/sessions/session_service_factory.h"
#include "chrome/browser/ui/tabs/tab_muted_utils.h"
#include "components/sessions/content/session_tab_helper.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/tangent_profile_domain.h"
#include "tangent/browser/webkit/tangent_content_engine.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/web_contents.h"

namespace tangent {

namespace {

struct ProfileScopedUuid {
  std::string profile_key;
  base::Uuid uuid;

  // Ordering only — the registry is a std::map, which needs `<` and nothing
  // else. There is no `==`, because no caller needs one.
  friend auto operator<=>(const ProfileScopedUuid&,
                          const ProfileScopedUuid&) = default;
};

using LiveIdentityRegistry =
    std::map<ProfileScopedUuid, raw_ptr<content::WebContents>>;

LiveIdentityRegistry& GetLiveIdentityRegistry() {
  static base::NoDestructor<LiveIdentityRegistry> registry;
  return *registry;
}

bool IsValidCustomTitle(std::string_view title) {
  return title.size() <= TangentTabId::kMaxCustomTitleBytes &&
         base::IsStringUTF8(title);
}

std::string ProfileKeyFor(content::WebContents* contents) {
  Profile* profile =
      contents
          ? Profile::FromBrowserContext(contents->GetBrowserContext())
          : nullptr;
  return ProfileRuntimeKey(profile);
}

}  // namespace

TangentTabId::TangentTabId(content::WebContents* contents, base::Uuid value)
    : WebContentsUserData(*contents),
      content::WebContentsObserver(contents),
      profile_key_(ProfileKeyFor(contents)),
      contents_(contents),
      value_(std::move(value)) {
  CHECK(!profile_key_.empty());
  CHECK(value_.is_valid());
  // Identity scope is enforced where a live carrier enters. Restore
  // pre-validates external data; random creation and migration reach the same
  // registry so no alternate writer can bypass the profile namespace.
  const bool inserted =
      GetLiveIdentityRegistry()
          .emplace(ProfileScopedUuid{profile_key_, value_}, contents_)
          .second;
  CHECK(inserted);
}

TangentTabId::~TangentTabId() {
  LiveIdentityRegistry& registry = GetLiveIdentityRegistry();
  auto it = registry.find(ProfileScopedUuid{profile_key_, value_});
  if (it != registry.end() && it->second == contents_) {
    registry.erase(it);
  }
}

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
    LOG(ERROR) << "Tangent tab restore rejected invalid identity";
    return false;
  }
  if (TangentTabId* existing = FromWebContents(contents)) {
    if (existing->released_) {
      LOG(ERROR) << "Tangent tab restore rejected a discarded carrier";
      return false;
    }
    if (existing->value() == uuid) {
      return true;
    }
    LOG(ERROR) << "Tangent tab restore rejected UUID replacement profile="
               << existing->profile_key_;
    return false;
  }
  const std::string profile_key = ProfileKeyFor(contents);
  if (profile_key.empty()) {
    LOG(ERROR) << "Tangent tab restore rejected missing profile namespace";
    return false;
  }
  LiveIdentityRegistry& registry = GetLiveIdentityRegistry();
  const auto duplicate =
      registry.find(ProfileScopedUuid{profile_key, uuid});
  if (duplicate != registry.end()) {
    // Session data is external input. Reject it recoverably and loudly at the
    // restore ingress; attaching then repairing would briefly violate the
    // one-live-carrier-per-(profile, UUID) law.
    LOG(ERROR) << "Tangent tab restore rejected duplicate profile-scoped UUID "
               << "profile=" << profile_key
               << " uuid=" << uuid.AsLowercaseString();
    return false;
  }
  CreateForWebContents(contents, uuid);
  return true;
}

// static
bool TangentTabId::Migrate(content::WebContents* old_contents,
                           content::WebContents* new_contents) {
  TangentTabId* old_identity =
      old_contents ? FromWebContents(old_contents) : nullptr;
  if (!old_identity || !new_contents || new_contents == old_contents) {
    return false;
  }
  if (old_identity->released_) {
    // The first discard hook already moved it; this is the kReplaced
    // fallback. The old carrier's value must never be written again.
    const TangentTabId* carrier = FromWebContents(new_contents);
    return carrier && !carrier->released_ &&
           carrier->value_ == old_identity->value_;
  }
  const std::string new_profile_key = ProfileKeyFor(new_contents);
  if (new_profile_key != old_identity->profile_key_) {
    LOG(ERROR) << "Tangent tab identity migration rejected profile change";
    return false;
  }
  // Copy before touching user data: both values live in user-data storage.
  const base::Uuid value = old_identity->value_;
  const std::u16string custom_title = old_identity->custom_title_;
  if (TangentTabId* existing = FromWebContents(new_contents)) {
    if (existing->value_ == value) {
      LOG(ERROR) << "Tangent tab identity migration rejected duplicate "
                    "replacement carrier";
      return false;
    }
    // An interleaved GetOrCreate stamped a fresh identity on the replacement
    // before the migration seam ran. The durable identity wins.
    new_contents->RemoveUserData(UserDataKey());
  }
  // Release the old carrier before creating the replacement. The live
  // registry therefore never contains two same-profile carriers, even during
  // Chromium's synchronous discard swap. The released object stays attached:
  // it is what stops a late GetOrCreate(old_contents) from minting a new id.
  GetLiveIdentityRegistry().erase(
      ProfileScopedUuid{old_identity->profile_key_, value});
  old_identity->released_ = true;
  CreateForWebContents(new_contents, value);
  FromWebContents(new_contents)->custom_title_ = custom_title;
  return true;
}

void TangentTabId::AboutToBeDiscarded(content::WebContents* new_contents) {
  // In-place discard (kWebContentsDiscard) passes this same contents.
  if (released_ || !new_contents || new_contents == web_contents()) {
    return;
  }
  Migrate(web_contents(), new_contents);
  // Chromium copies the page's history and leaves its mute behind, so a muted
  // tab would come back with sound. It also has to know that a person or an
  // extension did it: every load lifts a mute without a reason.
  if (web_contents()->IsAudioMuted()) {
    const auto* const how = LastMuteMetadata::FromWebContents(web_contents());
    const bool known = how && how->reason != TabMutedReason::kNone;
    SetTabAudioMuted(new_contents, true,
                     known ? how->reason : TabMutedReason::kAudioIndicator,
                     known ? how->extension_id : std::string());
  }
}

// static
void TangentTabId::SaveLastActiveTime(content::WebContents* contents,
                                      base::Time time) {
  SessionService* const session =
      SessionServiceFactory::GetForProfileIfExisting(
          Profile::FromBrowserContext(contents->GetBrowserContext()));
  const sessions::SessionTabHelper* const tab =
      sessions::SessionTabHelper::FromWebContents(contents);
  if (session && tab) {
    session->SetLastActiveTime(tab->window_id(), tab->session_id(), time);
  }
}

void TangentTabId::OnVisibilityChanged(content::Visibility visibility) {
  if (released_) {
    return;
  }
  SaveLastActiveTime(contents_, contents_->GetLastActiveTime());
  if (visibility == content::Visibility::VISIBLE) {
    TabArchiver::GetInstance()->OnTabShown();
  }
}

void TangentTabId::BeforeUnloadDialogCancelled() {
  TabArchiver::GetInstance()->OnTabStays(contents_);
}

// static
const base::Uuid* TangentTabId::Get(content::WebContents* contents) {
  TangentTabId* identity = contents ? FromWebContents(contents) : nullptr;
  return identity && !identity->released_ ? &identity->value() : nullptr;
}

// static
std::u16string TangentTabId::CustomTitle(content::WebContents* contents) {
  const TangentTabId* identity = contents ? FromWebContents(contents) : nullptr;
  return identity ? identity->custom_title_ : std::u16string();
}

// static
bool TangentTabId::SetCustomTitle(content::WebContents* contents,
                                  std::string_view title) {
  TangentTabId* identity = contents ? FromWebContents(contents) : nullptr;
  if (!identity || identity->released_ || !IsValidCustomTitle(title)) {
    return false;
  }
  identity->custom_title_ = base::UTF8ToUTF16(title);
  // Off the record there is no session service, so the name lives and dies
  // with the tab, as everything else in that session does.
  SessionService* session = SessionServiceFactory::GetForProfileIfExisting(
      Profile::FromBrowserContext(contents->GetBrowserContext()));
  const sessions::SessionTabHelper* tab =
      sessions::SessionTabHelper::FromWebContents(contents);
  if (session && tab) {
    session->AddTabExtraData(tab->window_id(), tab->session_id(),
                             kCustomTitleExtraDataKey.data(),
                             std::string(title));
  }
  return true;
}

// static
content::WebContents* TangentTabId::FindLive(const std::string& profile_key,
                                             const base::Uuid& uuid) {
  const LiveIdentityRegistry& registry = GetLiveIdentityRegistry();
  const auto it = registry.find(ProfileScopedUuid{profile_key, uuid});
  return it == registry.end() ? nullptr : it->second.get();
}

// static
content::WebContents* TangentTabId::FindInModel(TabStripModel* model,
                                                const base::Uuid& uuid) {
  if (!model || !uuid.is_valid()) {
    return nullptr;
  }
  for (int index = 0; index < model->count(); ++index) {
    content::WebContents* contents = model->GetWebContentsAt(index);
    // Reads the carrier directly, not Get(): between AboutToBeDiscarded and
    // the model's swap the released old contents is still this tab's model
    // resident, and the replacement is not in any model yet.
    const TangentTabId* candidate = FromWebContents(contents);
    if (candidate && candidate->value_ == uuid) {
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
  const std::u16string custom_title = CustomTitle(contents);
  if (custom_title.empty()) {
    extra_data->erase(std::string(kCustomTitleExtraDataKey));
  } else {
    extra_data->insert_or_assign(std::string(kCustomTitleExtraDataKey),
                                 base::UTF16ToUTF8(custom_title));
  }
  // Every save funnels through here, so the tab's engine rides with its id.
  TangentContentEngine::PopulateExtraData(contents, extra_data);
}

// static
bool TangentTabId::RestoreFromExtraData(
    content::WebContents* contents,
    const std::map<std::string, std::string>& extra_data) {
  auto it = extra_data.find(std::string(kExtraDataKey));
  if (it == extra_data.end()) {
    return false;
  }
  if (!Restore(contents, base::Uuid::ParseLowercase(it->second))) {
    return false;
  }
  TangentContentEngine::RestoreFromExtraData(contents, extra_data);
  auto title = extra_data.find(std::string(kCustomTitleExtraDataKey));
  if (title == extra_data.end() || title->second.empty()) {
    return true;
  }
  // Session data is external input. A bad name is dropped; the identity it
  // rode with is still good.
  if (!IsValidCustomTitle(title->second)) {
    LOG(ERROR) << "Tangent tab restore dropped a malformed custom title";
    return true;
  }
  FromWebContents(contents)->custom_title_ = base::UTF8ToUTF16(title->second);
  return true;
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
