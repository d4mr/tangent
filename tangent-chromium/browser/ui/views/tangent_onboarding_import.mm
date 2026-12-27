// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#import <Cocoa/Cocoa.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#include <algorithm>
#include <map>
#include <memory>
#include <set>
#include <tuple>
#include <unordered_set>

#include "base/apple/foundation_util.h"
#include "base/barrier_closure.h"
#include "base/base_paths.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/bind_post_task.h"
#include "base/task/thread_pool.h"
#include "base/timer/timer.h"
#include "chrome/browser/affiliations/affiliation_service_factory.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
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
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/browser/bookmark_node.h"
#include "components/bookmarks/browser/url_and_title.h"
#include "components/history/core/browser/history_service.h"
#include "components/password_manager/core/browser/import/csv_password.h"
#include "components/password_manager/core/browser/import/password_importer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/ui/saved_passwords_presenter.h"
#include "content/public/browser/storage_partition.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_access_result.h"
#include "net/cookies/cookie_options.h"
#include "net/cookies/cookie_util.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/import/chromium_secrets.h"
#include "tangent/browser/import/cookie_merge.h"
#include "tangent/browser/import/import_keychain.h"
#include "tangent/browser/import/import_record.h"
#include "tangent/browser/import/imported_logins.h"
#include "tangent/browser/import/keychain_prompt_watch.h"
#include "tangent/browser/import/onboarding_sources.h"
#include "tangent/browser/import/onboarding_tabs.h"
#include "tangent/browser/import/primary_password_sheet.h"
#include "tangent/browser/saved_tabs/tangent_bookmark_import.h"
#include "tangent/browser/ui/views/tangent_browser_view.h"
#include "tangent/browser/ui/views/tangent_browser_view_internal.h"
#include "tangent/browser/ui/views/tangent_file_pictures.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_image_ingest.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"

#include "tangent_gpui.h"

namespace tangent {
namespace {
using Dict = base::DictValue;
using List = base::ListValue;
using browser_view_internal::VisibleProfiles;
using onboarding::KeychainStatus;
using onboarding::LoginStatus;
using onboarding::Protected;
using password_manager::ImportResults;

std::string NewId() {
  return base::Uuid::GenerateRandomV4().AsLowercaseString();
}
std::string Label(const onboarding::Source& source) {
  return source.name == "Default" ? source.browser
                                  : source.browser + " · " + source.name;
}
bool UsesKeychain(const onboarding::Source& source) {
  return onboarding::SafeStorageKeychainForBrowser(source.browser).has_value();
}
// Bookmarks stand beside the tabs of the same profile, so they say so. A space
// that is only named after its profile isn't named twice.
std::string FolderTitle(const onboarding::Source& source,
                        const onboarding::Collection& group) {
  if (!group.style)
    return group.name + " from " + Label(source);
  const bool named = group.name != source.name && group.name != source.browser;
  return "From " + Label(source) + (named ? " · " + group.name : "");
}
const char* ItemName(Protected what) {
  return what == Protected::kBookmarks ? "bookmarks" : "tabs";
}

// What a person chose of one source profile and hasn't got yet.
struct Parts {
  std::vector<onboarding::Collection> collections;
  std::set<Protected> locked;
  bool history = false, logins = false, file = false, sessions = false;

  bool Secret() const { return logins || sessions || !locked.empty(); }
  bool empty() const {
    return collections.empty() && !Secret() && !history && !file;
  }
};

// "Try again" does only what was left out, to the same place.
struct Again {
  std::string profile_key, space_id, first_space;
  Parts parts;
};

struct Left {
  std::string item, reason;
  int count = 0;
  bool retry = false;
};

// Decrypted. It moves from the worker to the stores and is wiped on the way.
struct Secrets {
  std::optional<onboarding::LoginResult> logins;
  std::optional<onboarding::CookieReadResult> cookies;
  std::vector<std::pair<Protected, onboarding::ProtectedResult>> locked;
};

Secrets ReadSecrets(onboarding::Source source,
                    std::optional<onboarding::SafeStorageKey> key,
                    onboarding::SecretBytes primary_password,
                    bool logins,
                    bool sessions,
                    std::set<Protected> locked) {
  Secrets out;
  if (logins) {
    out.logins = key ? onboarding::ReadChromiumLogins(source, *key)
                     : onboarding::ReadGeckoLogins(source,
                                                   primary_password.view());
  }
  if (sessions) {
    out.cookies = onboarding::ReadCookies(
        source, key ? std::make_optional(key->bytes()) : std::nullopt);
  }
  for (Protected what : locked) {
    if (key)
      out.locked.emplace_back(what,
                              onboarding::ReadProtectedFiles(source, what, *key));
  }
  return out;
}
}  // namespace

// One dialog lifetime. Native paths and everything read from another browser
// stay here. The view disposes this request handler on dismissal, which
// invalidates outstanding work, wipes keys and passwords, and closes a sheet.
//
// One dialog in the app imports at a time. Two at once could both find that a
// browser was never here and add all of it twice. The others are told, and
// told again with the current profiles when it is over, however it ends.
class TangentOnboardingImport {
 public:
  explicit TangentOnboardingImport(TangentBrowserView* view) : view_(view) {
    account_subscription_ = account::ObserveAccountSheet(
        base::BindPostTaskToCurrentDefault(base::BindRepeating(
            &TangentOnboardingImport::PublishAccount, weak_.GetWeakPtr())));
    Dialogs().insert(this);
  }
  TangentOnboardingImport(const TangentOnboardingImport&) = delete;
  TangentOnboardingImport& operator=(const TangentOnboardingImport&) = delete;
  ~TangentOnboardingImport() {
    Dialogs().erase(this);
    Release();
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
    if (*action == "commit" || *action == "retry") {
      if (Running() && Running() != this) {
        SendElsewhere(/*active=*/true);
        return;
      }
      more_ = request->FindBool("more").value_or(false);
    }
    if (*action == "open_storage" && view_->OwnsFirstRun() && awaiting_consent_) {
      awaiting_consent_ = false;
      busy_ = true;
      WatchPrompt();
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
    // Only the window that started Tangent opens its storage. The question
    // isn't about a browser profile, so it gets no answer about one.
    if (*action == "check_storage" || *action == "open_storage")
      return;
    if (*action == "discover") {
      PublishAccount();
      if (Running() && Running() != this)
        SendElsewhere(/*active=*/true);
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
        static_cast<size_t>(*index) >= sources_.size()) {
      Error("Choose another browser profile.");
      return;
    }
    if (*action == "retry") {
      BeginAgain(*index, request->FindBool("fresh").value_or(false));
      return;
    }
    if (done_.contains(*index)) {
      Error("Choose another browser profile.");
      return;
    }
    if (*action == "preview") {
      busy_ = true;
      source_ = *index;
      // One browser is on screen at a time.
      std::erase_if(previews_, [&](const auto& entry) {
        return sources_[entry.first].browser != sources_[source_].browser;
      });
      base::ThreadPool::PostTaskAndReplyWithResult(
          FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
          base::BindOnce(&onboarding::ReadPreviewFiles, sources_[source_]),
          base::BindOnce(&TangentOnboardingImport::Prepared,
                         weak_.GetWeakPtr()));
      return;
    }
    if (*action != "commit" || !previews_.contains(*index)) {
      Error("Review this profile again before importing.");
      return;
    }
    const auto* profile = request->FindString("profile");
    const auto* space = request->FindString("space");
    const auto* selected = request->FindList("groups");
    if (!profile || !space || !selected) {
      Error("Review your destination.");
      return;
    }
    const auto& collections = previews_.at(*index).collections;
    std::set<size_t> picked;
    for (const auto& value : *selected) {
      if (!value.is_int() || value.GetInt() < 0 ||
          static_cast<size_t>(value.GetInt()) >= collections.size()) {
        Error("Review your selection.");
        return;
      }
      picked.insert(value.GetInt());
    }
    const auto& source = sources_[*index];
    Again run{*profile, *space, {}, {}};
    for (size_t i : picked) {
      if (collections[i].locked == Protected::kNo)
        run.parts.collections.push_back(collections[i]);
      else
        run.parts.locked.insert(collections[i].locked);
    }
    run.parts.history =
        request->FindBool("history").value_or(false) && source.history;
    run.parts.logins =
        request->FindBool("passwords").value_or(false) && source.logins;
    run.parts.file = request->FindBool("password_file").value_or(false);
    run.parts.sessions =
        request->FindBool("sessions").value_or(false) && source.sessions;
    if (run.parts.empty()) {
      Error("Select something to import.");
      return;
    }
    Begin(*index, std::move(run), request->FindBool("fresh").value_or(false),
          /*again=*/false);
  }

 private:
  void StoragePrompt() {
    if (!view_->OwnsFirstRun())
      return;
    watch_.Stop();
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
    watch_.Stop();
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
  static TangentOnboardingImport*& Running() {
    static TangentOnboardingImport* running = nullptr;
    return running;
  }
  static std::set<TangentOnboardingImport*>& Dialogs() {
    static base::NoDestructor<std::set<TangentOnboardingImport*>> dialogs;
    return *dialogs;
  }
  void Claim() {
    if (Running() == this)
      return;
    CHECK(!Running());
    Running() = this;
    TellOthers(/*active=*/true);
  }
  void Release() {
    if (Running() != this)
      return;
    Running() = nullptr;
    TellOthers(/*active=*/false);
  }
  void TellOthers(bool active) {
    for (auto* dialog : Dialogs()) {
      if (dialog != this)
        dialog->SendElsewhere(active);
    }
  }
  void SendElsewhere(bool active) {
    Dict reply;
    reply.Set("kind", "elsewhere");
    reply.Set("active", active);
    // The other import can have made profiles, and can have been of the same
    // browser.
    if (!active && !sources_.empty()) {
      List earlier;
      for (int i = 0; i < static_cast<int>(sources_.size()); ++i) {
        const auto record = FindRecord(i);
        earlier.Append(record ? record->profile : std::string());
      }
      reply.Set("earlier", std::move(earlier));
      reply.Set("profiles", Targets());
    }
    Send(std::move(reply));
  }

  void Error(std::string message) {
    Forget();
    Release();
    busy_ = false;
    Dict reply;
    reply.Set("kind", "error");
    reply.Set("message", std::move(message));
    Send(std::move(reply));
  }
  // Nothing decrypted outlives the run it was read for. The browser's key
  // stays for the other profiles, until this window closes.
  void Forget() {
    watch_.Stop();
    cookie_wait_.Stop();
    sheet_.reset();
    importer_.reset();
    presenter_.reset();
    logins_.clear();
    cookies_.clear();
    password_file_.clear();
    known_.clear();
    keep_.reset();
  }

  std::optional<ImportRecord> FindRecord(int source) const {
    return FindImportRecord(*g_browser_process->local_state(),
                            sources_[source].browser,
                            sources_[source].path.BaseName().AsUTF8Unsafe());
  }
  // At once, not only at the end: an import that was stopped goes on in the
  // same place, instead of adding what arrived a second time.
  void Remember() {
    record_.profile = profile_key_;
    const auto& source = sources_[source_];
    SaveImportRecord(*g_browser_process->local_state(), source.browser,
                     source.path.BaseName().AsUTF8Unsafe(), record_);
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
          // Shown at 30 points.
          auto bytes = RenderFileIcon(base::FilePath(path), 64);
          item.Set("icon", base::HexEncode(bytes));
        }
      }
      item.Set("browser", source.browser);
      item.Set("name", source.name);
      item.Set("history", source.history);
      item.Set("sessions", source.sessions);
      item.Set("logins", source.logins);
      list.Append(std::move(item));
    }
    Dict reply;
    reply.Set("kind", "sources");
    reply.Set("sources", std::move(list));
    Send(std::move(reply));
  }
  // The Tangent profiles something can go to, with their spaces.
  static List Targets() {
    List targets;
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
    return targets;
  }
  void Prepared(onboarding::PreviewFiles files) {
    previews_.insert_or_assign(source_,
                               onboarding::FinishPreview(std::move(files)));
    busy_ = false;
    List collections;
    for (const auto& group : previews_.at(source_).collections) {
      Dict item;
      item.Set("name", group.name);
      item.Set("favorite_tiles", group.favorite_tiles);
      item.Set("count", static_cast<int>(std::ranges::count_if(
                            group.entries, [](const auto& entry) {
                              return !entry.is_folder;
                            })));
      if (group.locked != Protected::kNo)
        item.Set("locked", ItemName(group.locked));
      item.Set("space", group.style.has_value());
      if (group.style) {
        item.Set("icon", group.style->icon);
        List colors;
        for (const auto& color : group.style->colors)
          colors.Append(color);
        item.Set("colors", std::move(colors));
      }
      collections.Append(std::move(item));
    }
    Dict reply;
    reply.Set("kind", "preview");
    reply.Set("groups", std::move(collections));
    reply.Set("profiles", Targets());
    reply.Set("warning", previews_.at(source_).warning);
    reply.Set("active", view_->ActiveSpaceIdString());
    reply.Set("can_create", profiles::IsProfileCreationAllowed());
    if (const auto record = FindRecord(source_))
      reply.Set("earlier", record->profile);
    Send(std::move(reply));
  }

  // --- One run: ask, read, then write ---------------------------------------

  void BeginAgain(int source, bool fresh) {
    auto found = again_.extract(source);
    if (found.empty()) {
      Error("Choose what to import again.");
      return;
    }
    Begin(source, std::move(found.mapped()), fresh, /*again=*/true);
  }
  void Begin(int source, Again run, bool fresh, bool again) {
    source_ = source;
    profile_key_ = run.profile_key;
    space_id_ = run.space_id;
    first_space_ = run.first_space;
    parts_ = std::move(run.parts);
    again_run_ = again;
    const bool needs_space =
        !parts_.locked.empty() ||
        std::ranges::any_of(parts_.collections, [](const auto& collection) {
          return !collection.favorite_tiles;
        });
    if (needs_space && space_id_ != "split" && space_id_ != "new" &&
        !ValidSpace(space_id_)) {
      Error("Choose an available space.");
      return;
    }
    busy_ = true;
    Claim();
    later_ = Parts();
    left_.clear();
    favorites_ = links_ = overflow_ = dropped_ = spaces_ = history_count_ =
        password_count_ = passwords_kept_ = session_sites_ = sites_kept_ =
            cookies_imported_ = 0;
    note_.clear();
    created_profile_ = false;
    record_ = ImportRecord();
    if (fresh)
      refused_.clear();
    if (parts_.file)
      ChooseFile();
    else
      AskKeychain();
  }
  void LeaveOut(std::string item,
                std::string reason,
                bool retry,
                int count = 0) {
    for (auto& left : left_) {
      if (left.item == item && left.reason == reason) {
        left.count += count;
        return;
      }
    }
    left_.push_back({std::move(item), std::move(reason), count, retry});
  }

  void ChooseFile() {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
    NSOpenPanel* panel = [NSOpenPanel openPanel];
    panel.allowedContentTypes = @[ UTTypeCommaSeparatedText ];
    panel.message = @"Choose the CSV file you exported from your password "
                    @"manager. Tangent keeps existing passwords.";
    panel.prompt = @"Import";
    auto weak = weak_.GetWeakPtr();
    [panel beginSheetModalForWindow:host.window
                  completionHandler:^(NSModalResponse result) {
                    if (weak)
                      weak->FileChosen(result == NSModalResponseOK &&
                                               panel.URL.isFileURL
                                           ? base::apple::NSURLToFilePath(
                                                 panel.URL)
                                           : base::FilePath());
                  }];
  }
  void FileChosen(base::FilePath file) {
    if (file.empty()) {
      parts_.file = false;
      later_.file = true;
      LeaveOut("password_file", "canceled", /*retry=*/true);
    }
    password_file_ = std::move(file);
    AskKeychain();
  }

  // One request per browser. Its answer opens everything the browser
  // encrypts, for all of its profiles, before anything is written.
  void AskKeychain() {
    const auto& source = sources_[source_];
    if (!parts_.Secret() || !UsesKeychain(source)) {
      Read({});
      return;
    }
    if (keys_.contains(source.browser)) {
      Read({});
      return;
    }
    if (auto it = refused_.find(source.browser); it != refused_.end()) {
      LeaveProtected(it->second);
      Destination();
      return;
    }
    SendKeychainPrompt(source.browser, /*active=*/true, /*unlocked=*/false);
    WatchPrompt();
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
        base::BindOnce(&onboarding::AskForSafeStorageKey, source.browser),
        base::BindOnce(&TangentOnboardingImport::KeychainAnswered,
                       weak_.GetWeakPtr()));
  }
  void KeychainAnswered(onboarding::KeychainAnswer answer) {
    watch_.Stop();
    const auto& browser = sources_[source_].browser;
    const bool ok = answer.status == KeychainStatus::kOk;
    SendKeychainPrompt(browser, /*active=*/false, ok);
    if (ok) {
      keys_.insert_or_assign(browser, std::move(*answer.key));
      Read({});
      return;
    }
    // The other profiles of this run don't ask again.
    refused_[browser] = answer.status;
    LeaveProtected(answer.status);
    Destination();
  }
  void LeaveProtected(KeychainStatus status) {
    const char* reason = status == KeychainStatus::kDenied     ? "denied"
                         : status == KeychainStatus::kNotFound ? "no_key"
                                                               : "key_error";
    if (parts_.logins)
      LeaveOut("passwords", reason, /*retry=*/true);
    if (parts_.sessions)
      LeaveOut("sign_ins", reason, /*retry=*/true);
    for (Protected what : parts_.locked)
      LeaveOut(ItemName(what), reason, /*retry=*/true);
    later_.logins |= std::exchange(parts_.logins, false);
    later_.sessions |= std::exchange(parts_.sessions, false);
    later_.locked.merge(parts_.locked);
    parts_.locked.clear();
  }

  // Screen points from the top left of the main display to points in our
  // view, which is where the text beside the prompt is drawn.
  void WatchPrompt() {
    prompt_.reset();
    watch_.Start(base::BindRepeating(&TangentOnboardingImport::PromptSeen,
                                     base::Unretained(this)));
  }
  void PromptSeen(std::optional<gfx::Rect> prompt) {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
    if (prompt && host.window) {
      const NSRect frame = [host.window
          convertRectToScreen:[host convertRect:host.bounds toView:nil]];
      const CGFloat top =
          NSMaxY(NSScreen.screens.firstObject.frame) - NSMaxY(frame);
      prompt->Offset(-static_cast<int>(NSMinX(frame)), -static_cast<int>(top));
    }
    if (prompt == prompt_)
      return;
    prompt_ = prompt;
    Dict reply;
    reply.Set("kind", "prompt_frame");
    if (prompt) {
      reply.Set("frame", List()
                             .Append(prompt->x())
                             .Append(prompt->y())
                             .Append(prompt->width())
                             .Append(prompt->height()));
    }
    Send(std::move(reply));
  }

  void Read(onboarding::SecretBytes primary_password) {
    if (!parts_.Secret()) {
      Destination();
      return;
    }
    const auto& source = sources_[source_];
    std::optional<onboarding::SafeStorageKey> key;
    if (auto it = keys_.find(source.browser); it != keys_.end())
      key = it->second.Clone();
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
        base::BindOnce(&ReadSecrets, source, std::move(key),
                       std::move(primary_password), parts_.logins,
                       parts_.sessions, parts_.locked),
        base::BindOnce(&TangentOnboardingImport::SecretsRead,
                       weak_.GetWeakPtr()));
  }
  void SecretsRead(Secrets secrets) {
    if (secrets.cookies) {
      parts_.sessions = false;
      switch (secrets.cookies->status) {
        case onboarding::CookieReadStatus::kOk:
        case onboarding::CookieReadStatus::kNotFound:
          cookies_ = std::move(secrets.cookies->cookies);
          break;
        case onboarding::CookieReadStatus::kDecryptFailed:
          LeaveOut("sign_ins", "wrong_key", /*retry=*/false);
          break;
        case onboarding::CookieReadStatus::kDatabaseError:
        case onboarding::CookieReadStatus::kKeychainRequired:
          later_.sessions = true;
          LeaveOut("sign_ins", "unreadable", /*retry=*/true);
          break;
      }
    }
    for (auto& [what, files] : secrets.locked) {
      auto result =
          onboarding::FinishProtected(sources_[source_], std::move(files));
      parts_.locked.erase(what);
      switch (result.status) {
        case onboarding::ProtectedStatus::kOk:
          // Spaces come first, so the first of them receives the bookmarks.
          parts_.collections.insert(
              what == Protected::kTabs ? parts_.collections.begin()
                                       : parts_.collections.end(),
              std::make_move_iterator(result.collections.begin()),
              std::make_move_iterator(result.collections.end()));
          break;
        case onboarding::ProtectedStatus::kNone:
          break;
        case onboarding::ProtectedStatus::kWrongKey:
          LeaveOut(ItemName(what), "wrong_key", /*retry=*/false);
          break;
        case onboarding::ProtectedStatus::kUnreadable:
          later_.locked.insert(what);
          LeaveOut(ItemName(what), "unreadable", /*retry=*/true);
          break;
      }
    }
    if (secrets.logins) {
      const auto status = secrets.logins->status;
      if (status == LoginStatus::kPrimaryPassword) {
        AskPrimaryPassword();
        return;
      }
      parts_.logins = false;
      if (status == LoginStatus::kWrongKey) {
        LeaveOut("passwords", "wrong_key", /*retry=*/false);
      } else if (status == LoginStatus::kUnreadable) {
        later_.logins = true;
        LeaveOut("passwords", "unreadable", /*retry=*/true);
      } else {
        logins_ = std::move(secrets.logins->logins);
        if (secrets.logins->skipped)
          LeaveOut("passwords", "skipped", /*retry=*/false,
                   static_cast<int>(secrets.logins->skipped));
      }
    }
    Destination();
  }
  void AskPrimaryPassword() {
    auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle_);
    const auto& source = sources_[source_];
    const bool wrong = sheet_ != nullptr;
    sheet_ = onboarding::PrimaryPasswordSheet::Show(
        gfx::NativeWindow(host.window), source.browser, source.name, wrong,
        base::BindOnce(&TangentOnboardingImport::PrimaryPasswordAnswered,
                       weak_.GetWeakPtr()));
  }
  void PrimaryPasswordAnswered(std::optional<onboarding::SecretBytes> typed) {
    if (typed) {
      // The sheet object stays, to know that a second one is a repeat.
      Read(std::move(*typed));
      return;
    }
    parts_.logins = false;
    later_.logins = true;
    LeaveOut("passwords", "primary_password", /*retry=*/true);
    Destination();
  }

  // Everything is read. Only now can a profile or a space be created.
  void Destination() {
    sheet_.reset();
    if (parts_.empty() && logins_.empty() && cookies_.empty()) {
      Finish();
      return;
    }
    LoadTarget();
  }
  bool ValidSpace(const std::string& id) {
    auto space = TangentWorkspaceService::GetInstance()->FindSpace(id);
    return space && space->lifetime == workspace::SpaceLifetime::kDurable &&
           space->profile_key.value() == profile_key_;
  }
  bool HasSpace() const {
    return std::ranges::any_of(
        TangentWorkspaceService::GetInstance()->CatalogSnapshot().spaces,
        [&](const auto& space) {
          return space.lifetime == workspace::SpaceLifetime::kDurable &&
                 space.profile_key.value() == profile_key_;
        });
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
    if (auto record = FindRecord(source_);
        record && record->profile == profile_key_)
      record_ = std::move(*record);
    if (created_profile_)
      Remember();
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
  // Tangent didn't always keep a record. The folders say where they are from.
  bool HasFolderOf(const bookmarks::BookmarkModel& model) const {
    std::set<std::u16string> titles = {
        base::UTF8ToUTF16("From " + Label(sources_[source_]))};
    for (const auto& collection : parts_.collections)
      titles.insert(base::UTF8ToUTF16(FolderTitle(sources_[source_], collection)));
    std::vector<const bookmarks::BookmarkNode*> open = {model.root_node()};
    while (!open.empty()) {
      const auto* node = open.back();
      open.pop_back();
      for (const auto& child : node->children()) {
        if (!child->is_folder())
          continue;
        if (titles.contains(child->GetTitle()))
          return true;
        open.push_back(child.get());
      }
    }
    return false;
  }
  void WaitForModel(int attempt) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(keep_->profile());
    if (parts_.collections.empty()) {
      StartDataImport();
      return;
    }
    if (!bridge || !bridge->ready()) {
      if (attempt >= 80) {
        LeaveCollections();
        StartDataImport();
        return;
      }
      base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
          FROM_HERE,
          base::BindOnce(&TangentOnboardingImport::WaitForModel,
                         weak_.GetWeakPtr(), attempt + 1),
          base::Milliseconds(100));
      return;
    }
    // This source came here before. Leave out the links that are here.
    if (auto* model =
            BookmarkModelFactory::GetForBrowserContext(keep_->profile());
        !again_run_ && (!record_.profile.empty() || HasFolderOf(*model))) {
      for (const auto& saved : model->GetUniqueUrls())
        known_.insert(saved.url);
    }
    const auto& source = sources_[source_];
    std::vector<GURL> pages;
    std::set<std::string> hosts;
    // The controller caches one icon per host. Prioritize the tile URL when
    // it shares a host with a saved tab. Only visit selected collections.
    if (UsesKeychain(source)) {
      for (bool favorites : {true, false}) {
        for (const auto& group : parts_.collections) {
          if (group.favorite_tiles != favorites)
            continue;
          for (const auto& item : group.entries) {
            if (pages.size() >= 512)
              break;
            if (item.url.SchemeIsHTTPOrHTTPS() &&
                hosts.insert(item.url.GetHost()).second)
              pages.push_back(item.url);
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
    if (std::exchange(parts_.history, false)) {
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
    if (!rows || !service) {
      later_.history = true;
      LeaveOut("history", rows ? "destination" : "unreadable", /*retry=*/true);
      Next();
      return;
    }
    // A visit that was copied before would count twice.
    std::erase_if(*rows, [&](const auto& row) {
      return row.last_visit() <= record_.history;
    });
    if (!rows->empty()) {
      for (const auto& row : *rows)
        record_.history = std::max(record_.history, row.last_visit());
      history_count_ = static_cast<int>(rows->size());
      service->AddPagesWithDetails(
          *rows, sources_[source_].browser == "Firefox"
                     ? history::SOURCE_FIREFOX_IMPORTED
                     : history::SOURCE_OS_MIGRATION_IMPORTED);
      Remember();
    }
    Next();
  }

  // --- Collections, one at a time ------------------------------------------

  // The destination can't take the rest. Passwords still can arrive.
  void LeaveCollections() {
    for (auto& collection : parts_.collections) {
      LeaveOut(collection.style || collection.favorite_tiles ? "tabs"
                                                             : "bookmarks",
               "destination", /*retry=*/true);
      later_.collections.push_back(std::move(collection));
    }
    parts_.collections.clear();
  }
  void Next() {
    if (parts_.collections.empty()) {
      Passwords();
      return;
    }
    auto& group = parts_.collections.front();
    const auto no_links = [&] {
      return std::ranges::all_of(
          group.entries, [](const auto& entry) { return entry.is_folder; });
    };
    // A space can be empty in its browser. That isn't the same as one whose
    // links are all here already, so look before those are left out.
    const bool empty_space =
        group.style && no_links() && (space_id_ == "split" || !HasSpace());
    if (!known_.empty() && !group.favorite_tiles) {
      dropped_ += static_cast<int>(
          std::erase_if(group.entries, [&](const auto& entry) {
            return !entry.is_folder && known_.contains(entry.url);
          }));
    }
    if (no_links() && !empty_space) {
      Advance();
      return;
    }
    if (group.favorite_tiles) {
      // Favorites belong to the profile, but only a space shows them.
      if (!HasSpace()) {
        const auto& source = sources_[source_];
        parts_.collections.insert(
            parts_.collections.begin(),
            onboarding::Collection{
                source.name == "Default" ? source.browser : source.name,
                {},
                ArcSpaceStyle{}});
        Next();
        return;
      }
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
    const bool preserve = space_id_ == "split" && group.style.has_value();
    space_name_ = preserve ? group.name : Label(sources_[source_]);
    if (auto it = record_.spaces.find(space_name_);
        it != record_.spaces.end() && ValidSpace(it->second)) {
      SpaceChosen(it->second);
      Write(it->second);
      return;
    }
    auto id = NewId();
    TangentWorkspaceService::GetInstance()->CreateDetachedSpace(
        id, profile_key_, space_name_,
        preserve ? group.style->icon : "phosphor:bookmarks",
        base::BindOnce(&TangentOnboardingImport::SpaceReady, weak_.GetWeakPtr(),
                       id));
  }
  void SpaceChosen(const std::string& id) {
    if (first_space_.empty())
      first_space_ = id;
    if (space_id_ == "new")
      space_id_ = id;
  }
  void WriteFavoriteTiles(const onboarding::Collection& group) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(keep_->profile());
    auto plan = PlanBookmarkImport(group.entries);
    dropped_ += static_cast<int>(plan.dropped);
    // The sidebar folder budget does not apply to the separate tile grid.
    plan.visible.insert(plan.visible.end(), plan.overflow.begin(),
                        plan.overflow.end());
    if (plan.visible.empty()) {
      Advance();
      return;
    }
    auto receipt =
        bridge ? bridge->ImportFavoriteTiles(plan.visible) : std::nullopt;
    if (!receipt) {
      LeaveCollections();
      Passwords();
      return;
    }
    favorites_ += static_cast<int>(receipt->visible_rows);
    Remember();
    dropped_ += static_cast<int>(plan.visible.size() - receipt->visible_rows);
    Advance();
  }
  void SpaceReady(std::string id, workspace::Status status) {
    if (status != workspace::Status::kOk) {
      LeaveCollections();
      Passwords();
      return;
    }
    ++spaces_;
    record_.spaces[space_name_] = id;
    Remember();
    const auto& group = parts_.collections.front();
    // Arc omits windowTheme for its default. An empty color list selects
    // Tangent's default, replacing the detached space's temporary gray seed.
    const bool themed = space_id_ == "split" && group.style;
    SpaceChosen(id);
    if (themed) {
      const auto& style = *group.style;
      TangentWorkspaceService::GetInstance()->SetSpaceTheme(
          id, style.colors, style.colors.empty() ? 0.0 : style.grain,
          style.colors.empty() ? 0 : style.appearance,
          TANGENT_DEFAULT_TRANSLUCENCY,
          base::BindOnce(&TangentOnboardingImport::ThemeReady,
                         weak_.GetWeakPtr(), id));
      return;
    }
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
      LeaveCollections();
      Passwords();
      return;
    }
    const auto& group = parts_.collections.front();
    auto plan = PlanBookmarkImport(group.entries);
    dropped_ += static_cast<int>(plan.dropped);
    if (plan.visible.empty()) {
      Advance();
      return;
    }
    const auto folder =
        base::UTF8ToUTF16(FolderTitle(sources_[source_], group));
    auto receipt =
        bridge->ImportBookmarks(base::Uuid::ParseLowercase(id), space->name,
                                folder, plan.visible, plan.overflow);
    if (!receipt || !receipt->folder_id.is_valid()) {
      LeaveCollections();
      Passwords();
      return;
    }
    links_ += static_cast<int>(
        std::ranges::count_if(
            plan.visible, [](const auto& item) { return !item.is_folder(); }) +
        receipt->overflow_rows);
    overflow_ += static_cast<int>(receipt->overflow_rows);
    Remember();
    Advance();
  }
  void Advance() {
    parts_.collections.erase(parts_.collections.begin());
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&TangentOnboardingImport::Next, weak_.GetWeakPtr()));
  }

  // --- Passwords ------------------------------------------------------------

  void Passwords() {
    if (logins_.empty() && !parts_.file) {
      Finish();
      return;
    }
    Profile* profile = keep_->profile();
    auto store = ProfilePasswordStoreFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
    if (!store) {
      if (!std::exchange(logins_, {}).empty()) {
        later_.logins = true;
        LeaveOut("passwords", "destination", /*retry=*/true);
      }
      if (std::exchange(parts_.file, false)) {
        later_.file = true;
        LeaveOut("password_file", "destination", /*retry=*/true);
      }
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
    already_ = conflicts_ = 0;
    // The same way in as a password file, so the same rule holds: an
    // existing password is never replaced.
    if (!logins_.empty()) {
      using Key = std::pair<std::string, std::u16string>;
      std::set<Key> saved;
      for (const auto& credential : presenter_->GetSavedPasswords()) {
        for (const auto& facet : credential.facets)
          saved.emplace(facet.url.GetWithEmptyPath().spec(),
                        credential.username);
      }
      std::vector<password_manager::CSVPassword> rows;
      rows.reserve(logins_.size());
      for (const auto& login : logins_) {
        already_ += saved.contains({login.url.GetWithEmptyPath().spec(),
                                    base::UTF8ToUTF16(login.username)});
        rows.emplace_back(login.url, login.username,
                          std::string(login.password.view()),
                          std::string(login.note.view()),
                          password_manager::CSVPassword::Status::kOK);
      }
      logins_.clear();
      importer_->Import(rows,
                        password_manager::PasswordForm::Store::kProfileStore,
                        base::BindOnce(&TangentOnboardingImport::PasswordResult,
                                       weak_.GetWeakPtr(), /*file=*/false));
      return;
    }
    parts_.file = false;
    importer_->Import(std::exchange(password_file_, {}),
                      password_manager::PasswordForm::Store::kProfileStore,
                      base::BindOnce(&TangentOnboardingImport::PasswordResult,
                                     weak_.GetWeakPtr(), /*file=*/true));
  }
  void PasswordResult(bool file, const ImportResults& results) {
    if (results.status == ImportResults::Status::CONFLICTS) {
      conflicts_ = static_cast<int>(results.displayed_entries.size());
      importer_->ContinueImport(
          {}, base::BindOnce(&TangentOnboardingImport::PasswordResult,
                             weak_.GetWeakPtr(), file));
      return;
    }
    const char* item = file ? "password_file" : "passwords";
    if (results.status == ImportResults::Status::SUCCESS) {
      // The importer counts one that is already here, unchanged, as imported.
      const int same = std::max(0, already_ - conflicts_);
      password_count_ +=
          std::max(0, static_cast<int>(results.number_imported) - same);
      passwords_kept_ += conflicts_ + same;
      if (!results.displayed_entries.empty())
        LeaveOut(item, "skipped", /*retry=*/false,
                 static_cast<int>(results.displayed_entries.size()));
    } else {
      (file ? later_.file : later_.logins) = true;
      LeaveOut(item, "unreadable", /*retry=*/true);
    }
    // The importer is still on the stack.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&TangentOnboardingImport::PasswordsAdded,
                                  weak_.GetWeakPtr()));
  }
  void PasswordsAdded() {
    importer_.reset();
    presenter_.reset();
    Passwords();
  }

  // --- Sign-ins -------------------------------------------------------------

  void Sessions() {
    if (cookies_.empty()) {
      WaitForModel(0);
      return;
    }
    auto* cookie_manager = CookieManager();
    if (!cookie_manager) {
      SessionsUnavailable();
      return;
    }
    // Without an answer about what is here, nothing is written.
    cookie_wait_.Start(
        FROM_HERE, base::Seconds(20),
        base::BindOnce(&TangentOnboardingImport::SessionsUnavailable,
                       base::Unretained(this)));
    cookie_manager->GetAllCookies(base::BindOnce(
        &TangentOnboardingImport::WriteSessions, weak_.GetWeakPtr()));
  }
  network::mojom::CookieManager* CookieManager() {
    Profile* profile = keep_ ? keep_->profile() : nullptr;
    content::StoragePartition* partition =
        profile ? profile->GetDefaultStoragePartition() : nullptr;
    return partition ? partition->GetCookieManagerForBrowserProcess() : nullptr;
  }
  void SessionsUnavailable() {
    cookies_.clear();
    later_.sessions = true;
    LeaveOut("sign_ins", "destination", /*retry=*/true);
    WaitForModel(0);
  }
  // `here` is the one look at what the profile holds, before the first write,
  // so that nothing of this import counts as having been here. The store has
  // no way to write a cookie only if there is none: one that a page sets
  // between this answer and the writes that follow at once can be replaced.
  void WriteSessions(const std::vector<net::CanonicalCookie>& here) {
    if (!cookie_wait_.IsRunning())
      return;
    cookie_wait_.Stop();
    auto* cookie_manager = CookieManager();
    if (!cookie_manager) {
      SessionsUnavailable();
      return;
    }
    auto merge = onboarding::MergeCookies(std::exchange(cookies_, {}), here,
                                          base::Time::Now());
    sites_kept_ = merge.kept;
    if (merge.no_room)
      LeaveOut("sign_ins", "no_room", /*retry=*/false, merge.no_room);

    struct PendingCookie {
      std::unique_ptr<net::CanonicalCookie> cookie;
      GURL source_url;
      std::string site_key;
    };
    std::vector<PendingCookie> to_write;
    to_write.reserve(merge.write.size());
    for (auto& cookie : merge.write) {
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
      std::string site_key = onboarding::CookieSite(cookie->Domain());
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
    Forget();
    if (links_ || favorites_)
      view_->SyncSavedTabsToAllWindows();
    busy_ = false;
    const bool arrived = links_ || favorites_ || dropped_ || spaces_ ||
                         history_count_ || password_count_ ||
                         passwords_kept_ || session_sites_ || sites_kept_ ||
                         cookies_imported_ || created_profile_;
    if (arrived)
      Remember();
    if (arrived || left_.empty()) {
      done_.insert(source_);
      previews_.erase(source_);
    }
    if (!later_.empty())
      again_.insert_or_assign(
          source_, Again{profile_key_, space_id_, first_space_,
                         std::exchange(later_, {})});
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
    reply.Set("passwords_kept", passwords_kept_);
    reply.Set("sessions", session_sites_);
    reply.Set("sessions_kept", sites_kept_);
    reply.Set("warning", note_);
    List left;
    for (const auto& part : left_) {
      left.Append(Dict()
                      .Set("item", part.item)
                      .Set("reason", part.reason)
                      .Set("count", part.count)
                      .Set("retry", part.retry));
    }
    reply.Set("left", std::move(left));
    Send(std::move(reply));
    if (!more_)
      Release();
  }

  const raw_ptr<TangentBrowserView> view_;
  // `more_`: the next profile of the same import follows.
  bool awaiting_consent_ = false, busy_ = false, more_ = false;
  std::vector<onboarding::Source> sources_;
  std::map<int, onboarding::Preview> previews_;
  std::set<int> done_;
  std::map<int, Again> again_;
  std::map<std::string, onboarding::SafeStorageKey> keys_;
  std::map<std::string, KeychainStatus> refused_;

  // The run.
  int source_ = -1;
  std::string profile_key_, space_id_, first_space_, space_name_, note_;
  Parts parts_, later_;
  std::vector<Left> left_;
  ImportRecord record_;
  std::set<GURL> known_;
  bool again_run_ = false, created_profile_ = false;
  int links_ = 0, favorites_ = 0, spaces_ = 0, overflow_ = 0, dropped_ = 0,
      password_count_ = 0, passwords_kept_ = 0, already_ = 0, conflicts_ = 0,
      history_count_ = 0, session_sites_ = 0, sites_kept_ = 0,
      cookies_imported_ = 0;
  std::vector<onboarding::ImportedLogin> logins_;
  std::vector<std::unique_ptr<net::CanonicalCookie>> cookies_;
  base::OneShotTimer cookie_wait_;
  base::FilePath password_file_;
  std::optional<gfx::Rect> prompt_;
  onboarding::KeychainPromptWatch watch_;
  std::unique_ptr<onboarding::PrimaryPasswordSheet> sheet_;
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
