// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <Cocoa/Cocoa.h>
#import <Security/Security.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#include <algorithm>
#include <array>
#include <map>
#include <memory>
#include <set>
#include <tuple>
#include <unordered_set>

#include "base/apple/bridging.h"
#include "base/apple/foundation_util.h"
#include "base/apple/scoped_cftyperef.h"
#include "base/barrier_closure.h"
#include "base/base_paths.h"
#include "base/path_service.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/thread_pool.h"
#include "chrome/browser/affiliations/affiliation_service_factory.h"
#include "chrome/browser/browser_process.h"
#include "components/os_crypt/async/browser/os_crypt_async.h"
#include "components/os_crypt/common/keychain_password_mac.h"
#include "tangent/browser/safe_storage/safe_storage_guard.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/keep_alive/profile_keep_alive_types.h"
#include "chrome/browser/profiles/keep_alive/scoped_profile_keep_alive.h"
#include "chrome/browser/profiles/profile_avatar_icon_util.h"
#include "chrome/browser/profiles/profiles_state.h"
#include "components/affiliations/core/browser/affiliation_service.h"
#include "components/history/core/browser/history_service.h"
#include "components/password_manager/core/browser/import/password_importer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/ui/saved_passwords_presenter.h"
#include "content/public/browser/storage_partition.h"
#include "crypto/apple/keychain_v2.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "net/cookies/cookie_options.h"
#include "net/cookies/cookie_util.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "third_party/boringssl/src/include/openssl/mem.h"

#include "tangent_gpui.h"

namespace tangent {
namespace {
using Dict = base::DictValue;
using List = base::ListValue;
using browser_view_internal::VisibleProfiles;
using password_manager::ImportResults;

std::string NewId() {
  return base::Uuid::GenerateRandomV4().AsLowercaseString();
}
std::string Label(const onboarding::Source& source) {
  return source.name == "Default" ? source.browser
                                  : source.browser + " · " + source.name;
}

enum class KeychainLookupOutcome {
  kNotNeeded,
  kOk,
  kDenied,
  kNotFound,
  kError,
};

struct SessionReadOutcome {
  KeychainLookupOutcome keychain = KeychainLookupOutcome::kNotNeeded;
  std::string browser;
  std::optional<std::array<uint8_t, 16>> derived_key;
  onboarding::CookieReadResult cookies;
};

base::expected<std::vector<uint8_t>, OSStatus> FindSafeStoragePasswordMac(
    const onboarding::SafeStorageKeychainSpec& spec) {
  auto found = crypto::apple::KeychainV2::GetInstance().FindGenericPassword(
      spec.service, spec.account);
  if (found.has_value() || found.error() != errSecItemNotFound) {
    return found;
  }
  // Fallback: match by service name alone if a Chromium fork stored a
  // different account label under the same Safe Storage service.
  NSDictionary* query = @{
    base::apple::CFToNSPtrCast(kSecClass) :
        base::apple::CFToNSPtrCast(kSecClassGenericPassword),
    base::apple::CFToNSPtrCast(kSecAttrService) :
        base::SysUTF8ToNSString(spec.service),
    base::apple::CFToNSPtrCast(kSecMatchLimit) :
        base::apple::CFToNSPtrCast(kSecMatchLimitOne),
    base::apple::CFToNSPtrCast(kSecReturnData) : @YES,
  };
  base::apple::ScopedCFTypeRef<CFTypeRef> result;
  OSStatus status = SecItemCopyMatching(
      base::apple::NSToCFOwnershipCast(query), result.InitializeInto());
  if (status != noErr) {
    return base::unexpected(status);
  }
  CFDataRef data = base::apple::CFCast<CFDataRef>(result.get());
  if (!data) {
    return base::unexpected(errSecItemNotFound);
  }
  const auto span = base::apple::CFDataToSpan(data);
  return std::vector<uint8_t>(span.begin(), span.end());
}

SessionReadOutcome ReadSessionsOnWorker(
    onboarding::Source source,
    std::optional<std::array<uint8_t, 16>> cached_key) {
  SessionReadOutcome outcome;
  outcome.browser = source.browser;
  auto spec = onboarding::SafeStorageKeychainForBrowser(source.browser);
  if (!spec.has_value()) {
    outcome.keychain = KeychainLookupOutcome::kNotNeeded;
    outcome.cookies = onboarding::ReadCookies(source, std::nullopt);
    return outcome;
  }

  std::optional<std::array<uint8_t, 16>> key = cached_key;
  if (!key.has_value()) {
    auto password = FindSafeStoragePasswordMac(*spec);
    if (!password.has_value()) {
      const OSStatus err = password.error();
      if (err == errSecUserCanceled || err == errSecAuthFailed ||
          err == errSecInteractionNotAllowed) {
        outcome.keychain = KeychainLookupOutcome::kDenied;
      } else if (err == errSecItemNotFound) {
        outcome.keychain = KeychainLookupOutcome::kNotFound;
      } else {
        outcome.keychain = KeychainLookupOutcome::kError;
      }
      return outcome;
    }
    key = onboarding::DeriveChromiumMacCookieKey(std::string_view(
        reinterpret_cast<const char*>(password->data()), password->size()));
    if (!password->empty()) {
      OPENSSL_cleanse(password->data(), password->size());
    }
    if (!key.has_value()) {
      outcome.keychain = KeychainLookupOutcome::kError;
      return outcome;
    }
  }

  outcome.keychain = KeychainLookupOutcome::kOk;
  outcome.derived_key = key;
  outcome.cookies =
      onboarding::ReadCookies(source, base::span<const uint8_t, 16>(*key));
  return outcome;
}

std::string SiteKeyForCookieDomain(std::string_view domain) {
  std::string_view host = domain;
  while (!host.empty() && host.front() == '.') {
    host.remove_prefix(1);
  }
  if (host.empty()) {
    return {};
  }
  std::string registrable =
      net::registry_controlled_domains::GetDomainAndRegistry(
          host, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
  return registrable.empty() ? std::string(host) : registrable;
}
}  // namespace

// One dialog lifetime. Native paths and parsed rows stay here. The view
// disposes this request handler on dismissal, invalidating outstanding work.
class TangentOnboardingImport {
 public:
  explicit TangentOnboardingImport(TangentBrowserView* view) : view_(view) {
    account_subscription_ = account::ObserveAccountSheet(
        base::BindPostTaskToCurrentDefault(base::BindRepeating(
            &TangentOnboardingImport::PublishAccount, weak_.GetWeakPtr())));
  }
  ~TangentOnboardingImport() {
    for (auto& [_, key] : keychain_keys_) {
      OPENSSL_cleanse(key.data(), key.size());
    }
    keychain_keys_.clear();
  }
  void Handle(const Dict& event) {
    const auto* request = event.FindDict("request");
    const auto* action = request ? request->FindString("action") : nullptr;
    // Start fresh can leave discovery running. Its busy bit owns only import.
    if (action && *action == "open_account") {
      auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
      if (host.welcomePanel)
        account::Present(gfx::NativeWindow(host.welcomePanel), /*onboarding=*/true);
      PublishAccount();
      return;
    }
    if (!action || busy_)
      return;
    if (*action == "open_storage" && view_->OwnsFirstRun() && awaiting_consent_) {
      awaiting_consent_ = false;
      busy_ = true;
      safe_storage::ContinueAfterExplanation();
      return;
    }
    if (*action == "check_storage" && view_->OwnsFirstRun()) {
      busy_ = true;
      safe_storage::WhenInteractionRequired(base::BindOnce(
          &TangentOnboardingImport::StoragePrompt, weak_.GetWeakPtr()));
      // Wait through the system prompt and any existing retry flow. Only
      // readiness crosses the bridge. The provider owns the key.
      // GetInstance may complete inline. Never re-enter the UI dispatch.
      g_browser_process->os_crypt_async()->GetInstance(
          base::BindPostTaskToCurrentDefault(base::BindOnce(
              &TangentOnboardingImport::StorageReady, weak_.GetWeakPtr())));
      return;
    }
    if (*action == "discover") {
      PublishAccount();
      busy_ = true;
      base::ThreadPool::PostTaskAndReplyWithResult(
          FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
          base::BindOnce([] {
            base::FilePath home;
            if (!base::PathService::Get(base::DIR_HOME, &home))
              return std::vector<onboarding::Source>();
            return onboarding::Discover(home.Append("Library/Application Support"));
          }),
          base::BindOnce(&TangentOnboardingImport::Discovered,
                         weak_.GetWeakPtr()));
      return;
    }
    const auto index = request->FindInt("source");
    if (!index || *index < 0 ||
        static_cast<size_t>(*index) >= sources_.size() ||
        done_.contains(*index)) {
      Error("Choose another browser profile.");
      return;
    }
    if (*action == "preview") {
      busy_ = true;
      source_ = *index;
      if (sources_[source_].browser != "Arc")
        previews_.clear();
      base::ThreadPool::PostTaskAndReplyWithResult(
          FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
          base::BindOnce(&onboarding::ReadCollections, sources_[source_]),
          base::BindOnce(&TangentOnboardingImport::Prepared,
                         weak_.GetWeakPtr()));
      return;
    }
    if (*action != "commit" || !previews_.contains(*index)) {
      Error("Review this profile again before importing.");
      return;
    }
    source_ = *index;
    first_space_.clear();
    const auto* profile = request->FindString("profile");
    const auto* space = request->FindString("space");
    const auto* selected = request->FindList("groups");
    if (!profile || !space || !selected) {
      Error("Review your destination.");
      return;
    }
    groups_.clear();
    for (const auto& value : *selected) {
      if (!value.is_int() || value.GetInt() < 0 ||
          static_cast<size_t>(value.GetInt()) >=
              previews_.at(source_).collections.size()) {
        Error("Review your selection.");
        return;
      }
      groups_.insert(value.GetInt());
    }
    history_ = request->FindBool("history").value_or(false) &&
               sources_[source_].history;
    passwords_ = request->FindBool("passwords").value_or(false);
    sessions_ = request->FindBool("sessions").value_or(false) &&
                sources_[source_].sessions;
    if (groups_.empty() && !history_ && !passwords_ && !sessions_) {
      Error("Select something to import.");
      return;
    }
    profile_key_ = *profile;
    space_id_ = *space;
    const auto& collections = previews_.at(source_).collections;
    const bool needs_space = std::ranges::any_of(
        groups_, [&](int i) { return !collections[i].favorite_tiles; });
    if (needs_space && space_id_ != "split" && space_id_ != "new" &&
        !ValidSpace(space_id_)) {
      Error("Choose an available space.");
      return;
    }
    busy_ = true;
    favorites_ = links_ = overflow_ = dropped_ = spaces_ = history_count_ =
        password_count_ = session_sites_ = cookies_imported_ = 0;
    note_.clear();
    created_profile_ = false;
    if (passwords_) {
      auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
      if (!host.window) {
        Error("The password file picker couldn’t open.");
        return;
      }
      NSOpenPanel* panel = [NSOpenPanel openPanel];
      panel.allowedContentTypes = @[ UTTypeCommaSeparatedText ];
      panel.message = @"Choose a password CSV you exported. Tangent keeps "
                      @"existing passwords when entries conflict.";
      panel.prompt = @"Import";
      auto weak = weak_.GetWeakPtr();
      [panel beginSheetModalForWindow:host.window
                    completionHandler:^(NSModalResponse result) {
                      if (!weak)
                        return;
                      if (result != NSModalResponseOK || !panel.URL.isFileURL) {
                        weak->Error(
                            "File selection canceled. Nothing was imported.");
                        return;
                      }
                      weak->password_file_ =
                          base::apple::NSURLToFilePath(panel.URL);
                      weak->LoadTarget();
                    }];
    } else
      LoadTarget();
  }

 private:
  bool awaiting_consent_ = false;

  void StoragePrompt() {
    if (!view_->OwnsFirstRun())
      return;
    busy_ = false;
    awaiting_consent_ = true;
    Dict reply;
    reply.Set("kind", "storage_item");
    reply.Set("name", KeychainPassword::GetServiceName());
    Send(std::move(reply));
  }

  void StorageReady(scoped_refptr<os_crypt_async::Encryptor>) {
    if (!view_->OwnsFirstRun())
      return;
    busy_ = false;
    Dict reply;
    reply.Set("kind", "storage_ready");
    Send(std::move(reply));
  }

  void PublishAccount() {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
    // The attached sheet owns all interaction, including code challenges.
    // Re-read after dismissal, even when the request is still in flight.
    if (!host.welcomePanel || host.welcomePanel.attachedSheet)
      return;
    Dict reply;
    reply.Set("kind", "account");
    reply.Set("available", account::CanOfferSignIn());
    Send(std::move(reply));
  }

  void Send(Dict reply) {
    auto json = base::WriteJson(reply);
    auto handle = view_->gpui_handle_;
    if (handle && json)
      gpui_bridge_internal::g_api.window_onboarding_update(
          reinterpret_cast<void*>(handle), json->c_str());
  }
  void Error(std::string message) {
    busy_ = false;
    password_file_.clear();
    Dict reply;
    reply.Set("kind", "error");
    reply.Set("message", std::move(message));
    Send(std::move(reply));
  }
  void Discovered(std::vector<onboarding::Source> sources) {
    busy_ = false;
    sources_ = std::move(sources);
    List list;
    std::set<std::string> seen;
    for (const auto& source : sources_) {
      Dict item;
      if (seen.insert(source.browser).second) {
        // Names come from the fixed discovery list, never the profile JSON.
        std::string app = source.browser;
        if (app == "Chrome")
          app = "Google Chrome";
        if (app == "Edge")
          app = "Microsoft Edge";
        if (app == "Brave")
          app = "Brave Browser";
        std::string path = "/Applications/" + app + ".app";
        if ([[NSFileManager defaultManager]
                fileExistsAtPath:[NSString
                                     stringWithUTF8String:path.c_str()]]) {
          auto bytes = gpui_bridge_internal::FileIconPng(path);
          item.Set("icon", base::HexEncode(bytes));
        }
      }
      item.Set("browser", source.browser);
      item.Set("name", source.name);
      item.Set("history", source.history);
      item.Set("sessions", source.sessions);
      list.Append(std::move(item));
    }
    Dict reply;
    reply.Set("kind", "sources");
    reply.Set("sources", std::move(list));
    Send(std::move(reply));
  }
  void Prepared(onboarding::Preview preview) {
    previews_.insert_or_assign(source_, std::move(preview));
    busy_ = false;
    List collections, targets;
    for (const auto& group : previews_.at(source_).collections) {
      Dict item;
      item.Set("name", group.name);
      item.Set("favorite_tiles", group.favorite_tiles);
      item.Set("count", static_cast<int>(group.entries.size()));
      if (group.style) {
        item.Set("icon", group.style->icon);
        List colors;
        for (const auto& color : group.style->colors)
          colors.Append(color);
        item.Set("colors", std::move(colors));
      }
      collections.Append(std::move(item));
    }
    const auto snapshot =
        TangentWorkspaceService::GetInstance()->CatalogSnapshot();
    auto* manager = g_browser_process->profile_manager();
    for (auto* entry : VisibleProfiles(manager)) {
      if (entry->IsSigninRequired())
        continue;
      const auto key = entry->GetPath().BaseName().AsUTF8Unsafe();
      Dict profile;
      profile.Set("id", key);
      profile.Set("name", base::UTF16ToUTF8(entry->GetName()));
      List spaces;
      for (const auto& space : snapshot.spaces) {
        if (space.profile_key.value() != key ||
            space.lifetime != workspace::SpaceLifetime::kDurable)
          continue;
        Dict dest;
        dest.Set("id", space.id.value());
        dest.Set("name", space.name.empty() ? "Home" : space.name);
        spaces.Append(std::move(dest));
      }
      profile.Set("spaces", std::move(spaces));
      targets.Append(std::move(profile));
    }
    Dict reply;
    reply.Set("kind", "preview");
    reply.Set("groups", std::move(collections));
    reply.Set("profiles", std::move(targets));
    reply.Set("warning", previews_.at(source_).warning);
    reply.Set("active", view_->ActiveSpaceIdString());
    reply.Set("can_create", profiles::IsProfileCreationAllowed());
    Send(std::move(reply));
  }
  bool ValidSpace(const std::string& id) {
    auto space = TangentWorkspaceService::GetInstance()->FindSpace(id);
    return space && space->lifetime == workspace::SpaceLifetime::kDurable &&
           space->profile_key.value() == profile_key_;
  }
  void LoadTarget() {
    auto* manager = g_browser_process->profile_manager();
    auto ready = base::BindOnce(&TangentOnboardingImport::TargetReady,
                                weak_.GetWeakPtr());
    if (profile_key_ == "new") {
      if (!profiles::IsProfileCreationAllowed()) {
        Error("Profile creation is disabled.");
        return;
      }
      ProfileManager::CreateMultiProfileAsync(
          base::UTF8ToUTF16(sources_[source_].browser == "Arc"
                                ? sources_[source_].name
                                : Label(sources_[source_]))
              .substr(0, 128),
          profiles::GetPlaceholderAvatarIndex(), false, std::move(ready));
      return;
    }
    for (auto* entry : VisibleProfiles(manager)) {
      if (entry->GetPath().BaseName().AsUTF8Unsafe() == profile_key_ &&
          !entry->IsSigninRequired()) {
        if (manager->LoadProfileByPath(entry->GetPath(), false,
                                       std::move(ready)))
          return;
        break;
      }
    }
    Error(
        "That profile is no longer available. Choose a different destination.");
  }
  void TargetReady(Profile* profile) {
    if (!profile || profile->IsOffTheRecord()) {
      Error("Couldn’t open this profile.");
      return;
    }
    const auto key = profile->GetPath().BaseName().AsUTF8Unsafe();
    created_profile_ = profile_key_ == "new";
    if (!created_profile_ && profile_key_ != key) {
      Error("The destination changed.");
      return;
    }
    profile_key_ = key;
    keep_ = std::make_unique<ScopedProfileKeepAlive>(
        profile, ProfileKeepAliveOrigin::kWaitingForBookmarksImportOnFirstRun);
    Sessions();
  }
  void SendKeychainPrompt(std::string_view browser,
                          bool active,
                          bool unlocked) {
    Dict reply;
    reply.Set("kind", "keychain_prompt");
    reply.Set("browser", browser);
    reply.Set("active", active);
    reply.Set("unlocked", unlocked);
    Send(std::move(reply));
  }
  void WaitForModel(int attempt) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(keep_->profile());
    if (!groups_.empty() && (!bridge || !bridge->ready())) {
      if (attempt >= 80) {
        note_ = "The saved tabs library is not ready. Try again.";
        Finish();
        return;
      }
      base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(&TangentOnboardingImport::WaitForModel,
                         weak_.GetWeakPtr(), attempt + 1),
          base::Milliseconds(100));
      return;
    }
    const auto& source = sources_[source_];
    std::vector<GURL> pages;
    std::set<std::string> hosts;
    // The controller caches one icon per host. Prioritize the tile URL when
    // it shares a host with a saved tab. Only visit selected collections.
    if (source.browser == "Arc") {
      for (bool favorites : {true, false}) {
        for (int index : groups_) {
          const auto& group = previews_.at(source_).collections[index];
          if (group.favorite_tiles != favorites) {
            continue;
          }
          for (const auto& item : group.entries) {
            if (pages.size() >= 512) {
              break;
            }
            if (item.url.SchemeIsHTTPOrHTTPS() &&
                hosts.insert(item.url.GetHost()).second) {
              pages.push_back(item.url);
            }
          }
        }
      }
    }
    if (pages.empty()) {
      StartDataImport();
      return;
    }
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
        base::BindOnce(
            [](const onboarding::Source& source, const std::vector<GURL>& urls) {
              std::vector<std::tuple<GURL, GURL, SkBitmap>> decoded;
              for (const auto& row : onboarding::ReadCachedIcons(source, urls)) {
                if (auto bitmap = DecodePngForIngest(row.png, ImageIngestKind::kFavicon)) {
                  decoded.emplace_back(row.page, row.icon, std::move(*bitmap));
                }
              }
              return decoded;
            },
            source, std::move(pages)),
        base::BindOnce(&TangentOnboardingImport::IconsReady,
                       weak_.GetWeakPtr()));
  }
  void IconsReady(std::vector<std::tuple<GURL, GURL, SkBitmap>> icons) {
    if (auto* controller = view_->favicon_controller_.get()) {
      for (const auto& [page, icon, bitmap] : icons) {
        controller->SeedSavedIcon(keep_->profile(), page, icon, bitmap);
      }
    }
    StartDataImport();
  }
  void StartDataImport() {
    if (history_) {
      base::ThreadPool::PostTaskAndReplyWithResult(
          FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
          base::BindOnce(&onboarding::ReadHistory, sources_[source_]),
          base::BindOnce(&TangentOnboardingImport::HistoryReady,
                         weak_.GetWeakPtr()));
    } else
      Next();
  }
  void HistoryReady(std::optional<history::URLRows> rows) {
    auto* service = HistoryServiceFactory::GetForProfile(
        keep_->profile(), ServiceAccessType::EXPLICIT_ACCESS);
    if (rows && service) {
      history_count_ = static_cast<int>(rows->size());
      if (!rows->empty())
        service->AddPagesWithDetails(
            *rows, sources_[source_].browser == "Firefox"
                       ? history::SOURCE_FIREFOX_IMPORTED
                       : history::SOURCE_OS_MIGRATION_IMPORTED);
      else
        note_ += "No recent history was available. ";
    } else
      note_ += "Couldn’t read history. Close the source browser and retry. ";
    Next();
  }
  void Next() {
    if (groups_.empty()) {
      Passwords();
      return;
    }
    const auto& group = previews_.at(source_).collections[*groups_.begin()];
    if (group.favorite_tiles) {
      WriteFavoriteTiles(group);
      return;
    }
    if (space_id_ != "split" && space_id_ != "new") {
      Write(space_id_);
      return;
    }
    // Put Chromium bookmarks in a folder in the first selected Arc space.
    if (space_id_ == "split" && !group.style && !first_space_.empty()) {
      Write(first_space_);
      return;
    }
    auto id = NewId();
    const bool preserve = space_id_ == "split" && group.style.has_value();
    TangentWorkspaceService::GetInstance()->CreateDetachedSpace(
        id, profile_key_, preserve ? group.name : Label(sources_[source_]),
        preserve ? group.style->icon : "phosphor:bookmarks",
        base::BindOnce(&TangentOnboardingImport::SpaceReady, weak_.GetWeakPtr(),
                       id));
  }
  void WriteFavoriteTiles(const onboarding::Collection& group) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(keep_->profile());
    auto plan = PlanBookmarkImport(group.entries);
    dropped_ += static_cast<int>(plan.dropped);
    // The sidebar folder budget does not apply to the separate tile grid.
    plan.visible.insert(plan.visible.end(), plan.overflow.begin(),
                        plan.overflow.end());
    if (plan.visible.empty()) {
      AdvanceGroup();
      return;
    }
    auto receipt =
        bridge ? bridge->ImportFavoriteTiles(plan.visible) : std::nullopt;
    if (!receipt) {
      note_ += "Couldn’t save favorite tiles. ";
      Finish();
      return;
    }
    favorites_ += static_cast<int>(receipt->visible_rows);
    dropped_ += static_cast<int>(plan.visible.size() - receipt->visible_rows);
    AdvanceGroup();
  }
  void SpaceReady(std::string id, workspace::Status status) {
    if (status != workspace::Status::kOk) {
      note_ += "Couldn’t create a space. ";
      Finish();
      return;
    }
    ++spaces_;
    if (first_space_.empty())
      first_space_ = id;
    const auto& group = previews_.at(source_).collections[*groups_.begin()];
    // Arc omits windowTheme for its default. An empty color list selects
    // Tangent's default, replacing the detached space's temporary gray seed.
    if (space_id_ == "split" && group.style) {
      const auto& style = *group.style;
      TangentWorkspaceService::GetInstance()->SetSpaceTheme(
          id, style.colors, style.colors.empty() ? 0.0 : style.grain,
          style.colors.empty() ? 0 : style.appearance,
          TANGENT_DEFAULT_TRANSLUCENCY,
          base::BindOnce(&TangentOnboardingImport::ThemeReady,
                         weak_.GetWeakPtr(), id));
      return;
    }
    if (space_id_ == "new")
      space_id_ = id;
    Write(id);
  }
  void ThemeReady(std::string id, workspace::Status status) {
    if (status != workspace::Status::kOk)
      note_ += "A space kept its default colors. ";
    Write(id);
  }
  void Write(std::string id) {
    auto space = TangentWorkspaceService::GetInstance()->FindSpace(id);
    auto* bridge = TangentSavedTabBridge::GetForProfile(keep_->profile());
    if (!space || !ValidSpace(id) || !bridge || !bridge->ready()) {
      note_ += "Destination unavailable. ";
      Finish();
      return;
    }
    const auto& group = previews_.at(source_).collections[*groups_.begin()];
    if (group.entries.empty()) {
      AdvanceGroup();
      return;
    }
    auto plan = PlanBookmarkImport(group.entries);
    auto folder = base::UTF8ToUTF16(
        "From " + Label(sources_[source_]) +
        (group.name == "Bookmarks" ? "" : " · " + group.name));
    auto receipt =
        bridge->ImportBookmarks(base::Uuid::ParseLowercase(id), space->name,
                                folder, plan.visible, plan.overflow);
    if (!receipt || !receipt->folder_id.is_valid()) {
      note_ += "Couldn’t save " + group.name + ". ";
      Finish();
      return;
    }
    links_ += static_cast<int>(
        std::ranges::count_if(
            plan.visible, [](const auto& item) { return !item.is_folder(); }) +
        receipt->overflow_rows);
    overflow_ += static_cast<int>(receipt->overflow_rows);
    dropped_ += static_cast<int>(plan.dropped);
    AdvanceGroup();
  }
  void AdvanceGroup() {
    groups_.erase(groups_.begin());
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentOnboardingImport::Next, weak_.GetWeakPtr()));
  }
  void Passwords() {
    if (!passwords_) {
      Finish();
      return;
    }
    Profile* profile = keep_->profile();
    auto store = ProfilePasswordStoreFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
    if (!store) {
      note_ += "Password storage is unavailable. ";
      Finish();
      return;
    }
    presenter_ = std::make_unique<password_manager::SavedPasswordsPresenter>(
        AffiliationServiceFactory::GetForProfile(profile), store, nullptr);
    presenter_->Init(base::BindOnce(
        &TangentOnboardingImport::PasswordStoreReady, weak_.GetWeakPtr()));
  }
  void PasswordStoreReady() {
    importer_ =
        std::make_unique<password_manager::PasswordImporter>(*presenter_);
    importer_->Import(password_file_,
                      password_manager::PasswordForm::Store::kProfileStore,
                      base::BindOnce(&TangentOnboardingImport::PasswordResult,
                                     weak_.GetWeakPtr()));
    password_file_.clear();
  }
  void PasswordResult(const ImportResults& results) {
    if (results.status == ImportResults::Status::CONFLICTS) {
      note_ += "Existing passwords kept. ";
      importer_->ContinueImport(
          {}, base::BindOnce(&TangentOnboardingImport::PasswordResult,
                             weak_.GetWeakPtr()));
      return;
    }
    if (results.status == ImportResults::Status::SUCCESS) {
      password_count_ = static_cast<int>(results.number_imported);
      if (!results.displayed_entries.empty())
        note_ += "Some password rows were skipped. ";
    } else
      note_ += "Couldn’t import the password CSV. ";
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentOnboardingImport::Finish, weak_.GetWeakPtr()));
  }
  void Sessions() {
    if (!sessions_) {
      WaitForModel(0);
      return;
    }
    const auto& source = sources_[source_];
    std::optional<std::array<uint8_t, 16>> cached_key;
    if (auto it = keychain_keys_.find(source.browser);
        it != keychain_keys_.end()) {
      cached_key = it->second;
    }
    if (!cached_key.has_value() &&
        onboarding::SafeStorageKeychainForBrowser(source.browser).has_value()) {
      SendKeychainPrompt(source.browser, /*active=*/true, /*unlocked=*/false);
    }
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
        base::BindOnce(&ReadSessionsOnWorker, source, cached_key),
        base::BindOnce(&TangentOnboardingImport::SessionsReady,
                       weak_.GetWeakPtr()));
  }
  void SessionsReady(SessionReadOutcome outcome) {
    SendKeychainPrompt(outcome.browser, /*active=*/false,
                       outcome.keychain == KeychainLookupOutcome::kOk);
    if (outcome.derived_key.has_value()) {
      keychain_keys_[outcome.browser] = *outcome.derived_key;
      OPENSSL_cleanse(outcome.derived_key->data(), outcome.derived_key->size());
    }
    switch (outcome.keychain) {
      case KeychainLookupOutcome::kDenied:
        note_ += "Keychain access was denied, so sessions weren’t imported. ";
        WaitForModel(0);
        return;
      case KeychainLookupOutcome::kNotFound:
        note_ += "Couldn’t find " + outcome.browser +
                 "’s Keychain key, so sessions weren’t imported. ";
        WaitForModel(0);
        return;
      case KeychainLookupOutcome::kError:
        note_ += "Couldn’t unlock " + outcome.browser +
                 " sessions in Keychain. ";
        WaitForModel(0);
        return;
      case KeychainLookupOutcome::kNotNeeded:
      case KeychainLookupOutcome::kOk:
        break;
    }
    if (outcome.cookies.status == onboarding::CookieReadStatus::kDecryptFailed ||
        outcome.cookies.status == onboarding::CookieReadStatus::kDatabaseError ||
        outcome.cookies.status ==
            onboarding::CookieReadStatus::kKeychainRequired) {
      note_ += "Couldn’t read saved sessions from " + outcome.browser + ". ";
      WaitForModel(0);
      return;
    }
    if (outcome.cookies.cookies.empty()) {
      WaitForModel(0);
      return;
    }
    Profile* profile = keep_ ? keep_->profile() : nullptr;
    content::StoragePartition* partition =
        profile ? profile->GetDefaultStoragePartition() : nullptr;
    network::mojom::CookieManager* cookie_manager =
        partition ? partition->GetCookieManagerForBrowserProcess() : nullptr;
    if (!cookie_manager) {
      note_ += "Cookie storage is unavailable. ";
      WaitForModel(0);
      return;
    }

    struct PendingCookie {
      std::unique_ptr<net::CanonicalCookie> cookie;
      GURL source_url;
      std::string site_key;
    };
    std::vector<PendingCookie> to_write;
    to_write.reserve(outcome.cookies.cookies.size());
    for (auto& cookie : outcome.cookies.cookies) {
      if (!cookie) {
        continue;
      }
      const bool use_https =
          cookie->SecureAttribute() ||
          cookie->SourceScheme() == net::CookieSourceScheme::kSecure;
      GURL source_url = net::cookie_util::SimulatedCookieSource(
          *cookie, use_https ? "https" : "http");
      if (!source_url.is_valid()) {
        source_url = net::cookie_util::SimulatedCookieSource(*cookie, "https");
      }
      if (!source_url.is_valid()) {
        continue;
      }
      std::string site_key = SiteKeyForCookieDomain(cookie->Domain());
      to_write.push_back(
          {std::move(cookie), std::move(source_url), std::move(site_key)});
    }
    if (to_write.empty()) {
      WaitForModel(0);
      return;
    }

    struct CookieWriteState {
      bool done = false;
      int written = 0;
      std::unordered_set<std::string> sites;
    };
    auto state = std::make_shared<CookieWriteState>();
    auto weak = weak_.GetWeakPtr();

    auto complete = base::BindRepeating(
        [](base::WeakPtr<TangentOnboardingImport> self,
           std::shared_ptr<CookieWriteState> st) {
          if (st->done) {
            return;
          }
          st->done = true;
          if (!self) {
            return;
          }
          self->cookies_imported_ = st->written;
          self->session_sites_ = static_cast<int>(st->sites.size());
          if (self->session_sites_ == 0 && self->cookies_imported_ > 0) {
            self->session_sites_ = 1;
          }
          self->WaitForModel(0);
        },
        weak, state);

    // Flush the target profile's cookie store to disk before Finish() releases
    // ScopedProfileKeepAlive so newly-created profiles persist imported logins.
    auto flush_then_finish = base::BindOnce(
        [](base::WeakPtr<TangentOnboardingImport> self,
           std::shared_ptr<CookieWriteState> st,
           base::RepeatingClosure done) {
          if (st->done || !self || !self->keep_) {
            done.Run();
            return;
          }
          content::StoragePartition* part =
              self->keep_->profile()->GetDefaultStoragePartition();
          network::mojom::CookieManager* mgr =
              part ? part->GetCookieManagerForBrowserProcess() : nullptr;
          if (!mgr) {
            done.Run();
            return;
          }
          mgr->FlushCookieStore(base::BindOnce(
              [](base::RepeatingClosure fin) { fin.Run(); }, done));
        },
        weak, state, complete);

    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE, complete, base::Seconds(20));

    base::RepeatingClosure barrier =
        base::BarrierClosure(to_write.size(), std::move(flush_then_finish));
    const net::CookieOptions options = net::CookieOptions::MakeAllInclusive();
    for (auto& item : to_write) {
      cookie_manager->SetCanonicalCookie(
          *item.cookie, item.source_url, options,
          base::BindOnce(
              [](std::shared_ptr<CookieWriteState> st, std::string site_key,
                 base::RepeatingClosure step, net::CookieAccessResult result) {
                if (result.status.IsInclude()) {
                  ++st->written;
                  if (!site_key.empty()) {
                    st->sites.insert(std::move(site_key));
                  }
                }
                step.Run();
              },
              state, std::move(item.site_key), barrier));
    }
  }
  void Finish() {
    importer_.reset();
    presenter_.reset();
    password_file_.clear();
    if (links_ || favorites_)
      view_->SyncSavedTabsToAllWindows();
    busy_ = false;
    if (!links_ && !favorites_ && !dropped_ && !spaces_ && !history_count_ &&
        !password_count_ && !session_sites_ && !cookies_imported_ &&
        !created_profile_) {
      keep_.reset();
      Error(note_.empty() ? "No new items were available." : note_);
      return;
    }
    done_.insert(source_);
    previews_.erase(source_);
    Dict reply;
    reply.Set("kind", "finished");
    reply.Set("links", links_);
    reply.Set("favorites", favorites_);
    reply.Set("spaces", spaces_);
    reply.Set("profile", created_profile_);
    reply.Set("overflow", overflow_);
    reply.Set("dropped", dropped_);
    reply.Set("history", history_count_);
    reply.Set("passwords", password_count_);
    reply.Set("sessions", session_sites_);
    reply.Set("warning", note_);
    keep_.reset();
    Send(std::move(reply));
  }
  const raw_ptr<TangentBrowserView> view_;
  bool busy_ = false, history_ = false, passwords_ = false, sessions_ = false,
       created_profile_ = false;
  int source_ = -1, links_ = 0, favorites_ = 0, spaces_ = 0, overflow_ = 0,
      dropped_ = 0, password_count_ = 0, history_count_ = 0,
      session_sites_ = 0, cookies_imported_ = 0;
  std::string profile_key_, space_id_, note_;
  std::set<int> groups_, done_;
  std::vector<onboarding::Source> sources_;
  std::map<int, onboarding::Preview> previews_;
  std::map<std::string, std::array<uint8_t, 16>> keychain_keys_;
  std::string first_space_;
  base::FilePath password_file_;
  std::unique_ptr<ScopedProfileKeepAlive> keep_;
  std::unique_ptr<password_manager::SavedPasswordsPresenter> presenter_;
  std::unique_ptr<password_manager::PasswordImporter> importer_;
  base::CallbackListSubscription account_subscription_;
  base::WeakPtrFactory<TangentOnboardingImport> weak_{this};
};

void TangentBrowserView::OnEventOnboardingImport(const base::DictValue& event) {
  auto* host = gpui_bridge_internal::HostViewFor(gpui_handle_);
  if (!host.welcomePanel || !browser() ||
      browser()->GetProfile()->IsOffTheRecord())
    return;
  if (!onboarding_import_)
    onboarding_import_ =
        base::BindRepeating(&TangentOnboardingImport::Handle,
                            std::make_unique<TangentOnboardingImport>(this));
  onboarding_import_.Run(event);
}
}  // namespace tangent
