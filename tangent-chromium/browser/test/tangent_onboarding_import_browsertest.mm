// Copyright 2026 The Tangent Authors
//
// The import from another browser, from the person's choice to the stores.
// Every profile, key and password here is made up. No test reads a real
// browser's files or asks the real Keychain.

#import <AppKit/AppKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

#include <algorithm>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#include "base/apple/foundation_util.h"
#include "base/apple/scoped_objc_class_swizzler.h"
#include "base/base_paths.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/json/json_reader.h"
#include "base/run_loop.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_split.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_path_override.h"
#include "base/test/test_future.h"
#include "chrome/browser/affiliations/affiliation_service_factory.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/profile_attributes_entry.h"
#include "chrome/browser/profiles/profile_attributes_storage.h"
#include "chrome/browser/profiles/profile_manager.h"
#include "components/bookmarks/browser/bookmark_model.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/history/core/browser/history_database.h"
#include "components/history/core/browser/history_service.h"
#include "components/password_manager/core/browser/ui/saved_passwords_presenter.h"
#include "components/prefs/pref_change_registrar.h"
#include "components/prefs/pref_service.h"
#include "content/public/browser/storage_partition.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_monster.h"
#include "net/cookies/cookie_options.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/import/cookie_merge.h"
#include "tangent/browser/import/import_record.h"
#include "tangent/browser/import/import_snapshot.h"
#include "tangent/browser/import/keychain_prompt_watch.h"
#include "tangent/browser/import/tangent_onboarding_service.h"
#include "tangent/browser/import/test_profile.h"
#include "tangent/browser/saved_tabs/tangent_saved_tab_bridge.h"
#include "tangent/browser/test/chrome_control_test.h"
#include "tangent/browser/test/import_prompt_test.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#import "tangent/browser/ui/views/tangent_gpui_host_views_mac.h"
#include "testing/gtest_mac.h"
#include "ui/base/test/scoped_fake_full_keyboard_access.h"

// What NSOpenPanel answers in a test, without showing it.
@interface TangentTestOpenPanel : NSObject
@property(class, nonatomic) int shown;
@property(class, nonatomic, copy) NSURL* choice;
@property(nonatomic, copy) NSArray<UTType*>* allowedContentTypes;
@property(nonatomic, copy) NSString* message;
@property(nonatomic, copy) NSString* prompt;
@property(nonatomic, readonly) NSURL* URL;
+ (NSOpenPanel*)openPanel;
- (void)beginSheetModalForWindow:(NSWindow*)window
               completionHandler:(void (^)(NSModalResponse))handler;
@end
@implementation TangentTestOpenPanel
static int gShown = 0;
static NSURL* __strong gChoice = nil;
@synthesize allowedContentTypes = _allowedContentTypes;
@synthesize message = _message;
@synthesize prompt = _prompt;
+ (int)shown {
  return gShown;
}
+ (void)setShown:(int)shown {
  gShown = shown;
}
+ (NSURL*)choice {
  return gChoice;
}
+ (void)setChoice:(NSURL*)choice {
  gChoice = [choice copy];
}
+ (NSOpenPanel*)openPanel {
  return (NSOpenPanel*)[[TangentTestOpenPanel alloc] init];
}
- (NSURL*)URL {
  return gChoice;
}
- (void)beginSheetModalForWindow:(NSWindow*)window
               completionHandler:(void (^)(NSModalResponse))handler {
  ++gShown;
  const bool chosen = gChoice != nil;
  dispatch_async(dispatch_get_main_queue(), ^{
    handler(chosen ? NSModalResponseOK : NSModalResponseCancel);
  });
}
@end

namespace tangent::presentation_test {
namespace {
using base::DictValue;
using base::ListValue;
using control_test::ChromeControl;
using control_test::Find;
using control_test::Frames;
using import_test::PromptWindow;
using import_test::SourceKeychain;
using import_test::Tab;

std::vector<DictValue>* g_replies = nullptr;
decltype(gpui_bridge_internal::g_api.window_onboarding_update) g_real_update;
bool g_forward = false;
void Capture(void* window, const char* json) {
  auto reply = base::JSONReader::ReadDict(json, base::JSON_PARSE_RFC);
  // Nothing that was decrypted may be on its way to the UI.
  EXPECT_FALSE(std::string_view(json).contains("word-"));
  EXPECT_FALSE(std::string_view(json).contains("cookie-value"));
  if (reply && g_replies) {
    reply->Set("window", base::NumberToString(
                             reinterpret_cast<uintptr_t>(window)));
    g_replies->push_back(std::move(*reply));
  }
  if (g_forward)
    g_real_update(window, json);
}

std::vector<Tab> Tabs() {
  return {{"https://pin.test/", u"Pin", true},
          {"https://paper.test/", u"Paper", false, u"Research"},
          {"https://loose.test/", u"Loose"}};
}
constexpr char kTabRows[] =
    "    Pin https://pin.test/\n"
    "    Research/\n"
    "      Paper https://paper.test/\n"
    "    Open tabs/\n"
    "      Loose https://loose.test/\n";

class TangentImportFlowTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    home_.emplace(base::DIR_HOME, dir_.GetPath(), /*is_absolute=*/true,
                  /*create=*/false);
    support_ = dir_.GetPath().Append("Library/Application Support");
    ASSERT_TRUE(base::CreateDirectory(support_));
    keychain_.emplace();
    g_replies = &replies_;
    g_forward = false;
    g_real_update =
        std::exchange(gpui_bridge_internal::g_api.window_onboarding_update,
                      &Capture);
    TangentTestOpenPanel.shown = 0;
    TangentTestOpenPanel.choice = nil;
  }
  void TearDownOnMainThread() override {
    keychain_->Release();
    Close();
    onboarding::KeychainPromptWatch::SetPromptOwnerForTesting(0);
    base::ThreadPoolInstance::Get()->FlushForTesting();
    EXPECT_TRUE(NothingLeftBehind());
    gpui_bridge_internal::g_api.window_onboarding_update = g_real_update;
    g_replies = nullptr;
    keychain_.reset();
    home_.reset();
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }
  static bool NothingLeftBehind() {
    base::ScopedAllowBlockingForTesting allow;
    const auto copies = onboarding::ImportCopiesDir();
    return !base::PathExists(copies) || base::IsDirectoryEmpty(copies);
  }

  // --- Profiles of other browsers -----------------------------------------

  static std::string Folder(std::string_view browser) {
    if (browser == "Arc" || browser == "Dia")
      return base::StrCat({browser, "/User Data"});
    if (browser == "Chrome")
      return "Google/Chrome";
    if (browser == "Brave")
      return "BraveSoftware/Brave-Browser";
    if (browser == "Edge")
      return "Microsoft Edge";
    if (browser == "Firefox")
      return "Firefox/Profiles";
    if (browser == "Zen")
      return "zen/Profiles";
    if (browser == "Helium")
      return "net.imput.helium";
    return std::string(browser);
  }
  static bool Gecko(std::string_view browser) {
    return browser == "Firefox" || browser == "Zen";
  }
  static bool SavesPasswords(std::string_view browser) {
    return browser != "Helium";
  }
  void Write(const base::FilePath& path, std::string_view bytes) {
    ASSERT_TRUE(base::CreateDirectory(path.DirName()));
    ASSERT_TRUE(base::WriteFile(path, bytes));
  }
  // `folder` names the profile in the browser, `site` keeps the content of
  // two profiles apart.
  base::FilePath MakeProfile(std::string_view browser,
                             std::string_view folder = "",
                             std::string_view site = "shop") {
    const bool gecko = Gecko(browser);
    const auto path =
        support_.Append(Folder(browser))
            .Append(!folder.empty() ? std::string(folder)
                    : gecko         ? "abc.Main"
                                    : "Default");
    EXPECT_TRUE(base::CreateDirectory(path));
    const std::vector<import_test::Cookie> cookies = {
        {base::StrCat({".", site, ".test"}), "sid", "cookie-value"}};
    const std::vector<Tab> bookmarks = {{"https://saved.test/", u"Saved"}};
    if (gecko) {
      import_test::WriteGeckoStores(path, bookmarks, cookies);
      import_test::CopyTestData("gecko_key4.db", path.Append("key4.db"));
      import_test::CopyTestData("gecko_logins.json",
                                path.Append("logins.json"));
    } else {
      std::vector<import_test::Login> logins;
      if (SavesPasswords(browser)) {
        logins = {
            {base::StrCat({"https://", site, ".test/"}), u"ann", u"word-1"},
            {"https://bank.test/", u"ben", u"word-2", 1, u"note"}};
      }
      // Helium has the file as well, without anything in it.
      import_test::WriteLogins(path.Append("Login Data"), logins);
      import_test::WriteCookies(path, cookies);
    }
    if (browser == "Firefox") {
      Write(path.Append("sessionstore-backups/recovery.jsonlz4"),
            import_test::MozLz4(R"({"windows":[{
              "groups":[{"id":"g","name":"Research"}],"tabs":[
              {"pinned":true,"entries":[
                {"url":"https://pin.test/","title":"Pin"}]},
              {"groupId":"g","entries":[
                {"url":"https://paper.test/","title":"Paper"}]},
              {"entries":[{"url":"https://loose.test/","title":"Loose"}]}
            ]}]})"));
    } else if (browser == "Zen") {
      Write(path.Append("zen-sessions.jsonlz4"), import_test::MozLz4(R"({
        "spaces":[{"uuid":"a","name":"Studio"},{"uuid":"b","name":"Home"}],
        "folders":[{"id":"f","name":"Research"}],
        "groups":[{"id":"f","name":"Research"}],
        "tabs":[
          {"zenEssential":true,"pinned":true,
           "entries":[{"url":"https://mail.test/","title":"Mail"}]},
          {"zenWorkspace":"a","pinned":true,
           "entries":[{"url":"https://pin.test/","title":"Pin"}]},
          {"zenWorkspace":"a","pinned":true,"groupId":"f",
           "entries":[{"url":"https://paper.test/","title":"Paper"}]},
          {"zenWorkspace":"a",
           "entries":[{"url":"https://loose.test/","title":"Loose"}]},
          {"zenWorkspace":"b","pinned":true,
           "entries":[{"url":"https://home.test/","title":"Garden"}]}]})"));
    } else if (browser == "Arc") {
      Write(path.DirName().DirName().Append("StorableSidebar.json"),
            R"({"sidebar":{"containers":[{"spaces":[{"id":"one",
            "title":"Reading","profile":{"default":true},
            "containerIDs":["pinned","p"]}],
            "items":[{"id":"t","parentID":"p","data":{"tab":{
            "savedURL":"https://read.test/","savedTitle":"Read"}}}]}]}})");
      Write(path.Append("Bookmarks"), import_test::BookmarksJson(bookmarks));
    } else if (browser == "Dia") {
      import_test::CopyTestData("dia_default.db", path.Append("tabs.db"));
      import_test::CopyTestData("dia_default.db-wal",
                                path.Append("tabs.db-wal"));
      Write(path.Append("Bookmarks"), import_test::BookmarksJson(bookmarks));
    } else if (browser == "Chrome") {
      // Current Chrome encrypts both.
      import_test::WriteSession(path, Tabs(), /*encrypted=*/true);
      import_test::WriteEncryptedBookmarks(path.Append("EncryptedBookmarks2"),
                                           import_test::BookmarksJson(bookmarks));
    } else if (browser == "Helium") {
      // Two windows, which show the same pin, and a tab in a container.
      import_test::WriteSession(
          path,
          {{.url = "https://pin.test/elsewhere",
            .title = u"Elsewhere",
            .pinned = true,
            .pin_id = "a",
            .pin_url = "https://pin.test/"},
           {"https://paper.test/", u"Paper", false, u"Research"},
           {.url = "https://pin.test/",
            .title = u"Pin",
            .pinned = true,
            .window = 1,
            .pin_id = "a",
            .pin_url = "https://pin.test/"},
           {.url = "containers+1b2c:https://loose.test/",
            .title = u"Loose",
            .window = 1}},
          /*encrypted=*/false);
      Write(path.Append("Bookmarks"), import_test::BookmarksJson(bookmarks));
    } else {
      import_test::WriteSession(path, Tabs(), /*encrypted=*/false,
                                browser == "Vivaldi");
      Write(path.Append("Bookmarks"), import_test::BookmarksJson(bookmarks));
    }
    return path;
  }
  void NameProfiles(std::string_view browser, std::string_view json) {
    Write(support_.Append(Folder(browser)).Append("Local State"),
          base::StrCat({R"({"profile":{"info_cache":)", json, "}}"}));
  }

  // --- The setup window, by its messages ----------------------------------

  void Open() {
    view_->OnGpuiEvent(R"({"type":"onboarding_presented"})");
    ASSERT_TRUE(Panel());
  }
  void Close() { view_->OnGpuiEvent(R"({"type":"onboarding_finished"})"); }
  NSWindow* Panel() {
    return gpui_bridge_internal::HostViewFor(view_->gpui_handle())
        .welcomePanel;
  }
  void Tell(DictValue request) { TellWindow(view_, std::move(request)); }
  void TellWindow(TangentBrowserView* view, DictValue request) {
    DictValue event;
    event.Set("type", "onboarding_import");
    event.Set("request", std::move(request));
    view->OnGpuiEvent(EventJson(std::move(event)));
  }
  // The answer, without the messages that only accompany the work.
  DictValue Answer() {
    std::optional<DictValue> found;
    EXPECT_TRUE(base::test::RunUntil([&] {
      auto it = std::ranges::find_if(replies_, [](const DictValue& reply) {
        const auto* kind = reply.FindString("kind");
        return kind && (*kind == "sources" || *kind == "preview" ||
                        *kind == "finished" || *kind == "error");
      });
      if (it == replies_.end())
        return false;
      found = std::move(*it);
      replies_.erase(it);
      return true;
    }));
    return found ? std::move(*found) : DictValue();
  }
  DictValue Ask(DictValue request) {
    replies_.clear();
    Tell(std::move(request));
    return Answer();
  }
  std::vector<int> SourcesOf(std::string_view browser) {
    const auto reply = Ask(DictValue().Set("action", "discover"));
    std::vector<int> out;
    int index = 0;
    logins_.clear();
    for (const auto& source : *reply.FindList("sources")) {
      logins_.push_back(*source.GetDict().FindBool("logins"));
      if (*source.GetDict().FindString("browser") == browser)
        out.push_back(index);
      ++index;
    }
    return out;
  }
  // What the summary offers by itself: everything the last SourcesOf() found
  // except history.
  DictValue Everything(int source, std::string profile = "new") {
    const auto preview =
        Ask(DictValue().Set("action", "preview").Set("source", source));
    EXPECT_EQ(Kind(preview), "preview");
    EXPECT_EQ(*preview.FindString("warning"), "");
    ListValue groups;
    for (size_t i = 0; i < preview.FindList("groups")->size(); ++i)
      groups.Append(static_cast<int>(i));
    if (const auto* earlier = preview.FindString("earlier"))
      profile = *earlier;
    return DictValue()
        .Set("action", "commit")
        .Set("source", source)
        .Set("profile", profile)
        .Set("space", "split")
        .Set("groups", std::move(groups))
        .Set("history", false)
        .Set("passwords", static_cast<bool>(logins_.at(source)))
        .Set("password_file", false)
        .Set("sessions", true)
        .Set("fresh", true);
  }
  DictValue Again(int source, bool fresh = true) {
    return Ask(DictValue()
                   .Set("action", "retry")
                   .Set("source", source)
                   .Set("fresh", fresh));
  }
  static std::string Kind(const DictValue& reply) {
    const auto* kind = reply.FindString("kind");
    return kind ? *kind : "";
  }
  static std::string LeftOut(const DictValue& reply) {
    std::string out;
    for (const auto& value : *reply.FindList("left")) {
      const auto& left = value.GetDict();
      base::StrAppend(&out, {*left.FindString("item"), " ",
                             *left.FindString("reason")});
      if (int count = *left.FindInt("count"))
        base::StrAppend(&out, {" ", base::NumberToString(count)});
      out += *left.FindBool("retry") ? " again\n" : "\n";
    }
    return out;
  }

  // --- What arrived ---------------------------------------------------------

  // The profiles the import made, in the order of their creation. Their
  // folders have random names.
  std::vector<Profile*> NewProfiles() {
    std::vector<Profile*> out;
    for (auto* profile :
         g_browser_process->profile_manager()->GetLoadedProfiles()) {
      if (profile != browser()->GetProfile() && !profile->IsSystemProfile() &&
          !profile->IsGuestSession())
        out.push_back(profile);
    }
    std::ranges::sort(out, {}, &Profile::GetCreationTime);
    return out;
  }
  std::string Saved(Profile* profile) {
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    EXPECT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
    std::string out;
    auto list = [&](std::string_view name,
                    const std::vector<TangentSavedTabBridge::Row>& rows) {
      if (rows.empty())
        return;
      base::StrAppend(&out, {name, "\n"});
      for (const auto& row : rows) {
        out += std::string(2 * (row.depth + 1), ' ') +
               base::UTF16ToUTF8(row.title) +
               (row.is_folder ? "/" : " " + row.url.spec()) + "\n";
      }
    };
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.profile_key.value() == profile->GetBaseName().AsUTF8Unsafe())
        list(space.name,
             bridge->RowsForSpace(base::Uuid::ParseLowercase(space.id.value())));
    }
    list("Favorites", bridge->FavoriteRows());
    return out;
  }
  // With the empty ones, which Saved() leaves out.
  std::vector<std::string> Spaces(Profile* profile) {
    std::vector<std::string> out;
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.profile_key.value() == profile->GetBaseName().AsUTF8Unsafe())
        out.push_back(space.name);
    }
    return out;
  }
  std::string Passwords(Profile* profile) {
    password_manager::SavedPasswordsPresenter presenter(
        AffiliationServiceFactory::GetForProfile(profile),
        ProfilePasswordStoreFactory::GetForProfile(
            profile, ServiceAccessType::EXPLICIT_ACCESS),
        nullptr);
    base::test::TestFuture<void> ready;
    presenter.Init(ready.GetCallback());
    EXPECT_TRUE(ready.Wait());
    std::vector<std::string> rows;
    for (const auto& login : presenter.GetSavedPasswords()) {
      rows.push_back(base::StrCat(
          {login.GetFirstSignonRealm(), " ", base::UTF16ToUTF8(login.username),
           " ", base::UTF16ToUTF8(login.password.value()),
           login.note.empty() ? "" : " | ", base::UTF16ToUTF8(login.note),
           "\n"}));
    }
    std::ranges::sort(rows);
    return base::StrCat(rows);
  }
  static std::string Cookies(Profile* profile) {
    base::test::TestFuture<const std::vector<net::CanonicalCookie>&> found;
    profile->GetDefaultStoragePartition()
        ->GetCookieManagerForBrowserProcess()
        ->GetAllCookies(found.GetCallback());
    std::string out;
    for (const auto& cookie : found.Get())
      base::StrAppend(&out, {cookie.Domain(), " ", cookie.Name(), "=",
                             cookie.Value(), "\n"});
    return out;
  }

  static void SetCookie(Profile* profile,
                        const std::string& domain,
                        const std::string& name,
                        const std::string& value) {
    const auto now = base::Time::Now();
    auto cookie = net::CanonicalCookie::CreateUnsafeCookieForTesting(
        name, value, domain, "/", now, now + base::Days(9), now, now,
        /*secure=*/true, /*httponly=*/true, net::CookieSameSite::LAX_MODE,
        net::COOKIE_PRIORITY_DEFAULT,
        net::CookieSourceType::kHTTP);
    ASSERT_TRUE(cookie);
    net::CookieOptions options;
    options.set_include_httponly();
    options.set_same_site_cookie_context(
        net::CookieOptions::SameSiteCookieContext::MakeInclusive());
    base::test::TestFuture<net::CookieAccessResult> set;
    profile->GetDefaultStoragePartition()
        ->GetCookieManagerForBrowserProcess()
        ->SetCanonicalCookie(
            *cookie,
            GURL("https://" + domain.substr(domain.front() == '.' ? 1 : 0)),
            options, set.GetCallback());
    ASSERT_TRUE(set.Get().status.IsInclude());
  }

  base::ScopedAllowBlockingForTesting allow_;
  base::ScopedTempDir dir_;
  std::optional<base::ScopedPathOverride> home_;
  base::FilePath support_;
  std::optional<SourceKeychain> keychain_;
  std::vector<DictValue> replies_;
  std::vector<bool> logins_;
};

struct Case {
  const char* browser;
  // The Keychain item, if this browser has one.
  const char* item;
  std::string saved;
  int spaces;
};

class TangentImportEveryBrowserTest
    : public TangentImportFlowTest,
      public testing::WithParamInterface<Case> {};

std::string Titled(std::string_view browser,
                   std::string_view name,
                   std::string_view rows) {
  return base::StrCat({name, "\n  From ", browser, " · ", name, "/\n", rows,
                       "  Bookmarks from ", browser, " · ", name,
                       "/\n    Saved https://saved.test/\n"});
}
// A single profile that has no name of its own.
std::string Untitled(std::string_view browser) {
  return base::StrCat({browser, "\n  From ", browser, "/\n", kTabRows,
                       "  Bookmarks from ", browser,
                       "/\n    Saved https://saved.test/\n"});
}

IN_PROC_BROWSER_TEST_P(TangentImportEveryBrowserTest, EverythingOnce) {
  const Case& test = GetParam();
  const bool gecko = Gecko(test.browser);
  const auto path = MakeProfile(test.browser);
  const auto before = import_test::Contents(support_);
  ASSERT_NO_FATAL_FAILURE(Open());
  const auto sources = SourcesOf(test.browser);
  ASSERT_EQ(sources.size(), 1u);

  DictValue done;
  {
    // The browser is running and holds its password database.
    import_test::DatabaseLock lock(
        path.Append(gecko ? "key4.db" : "Login Data"));
    auto commit = Everything(sources[0]);
    // Looking at the choices never asked for anything.
    EXPECT_TRUE(keychain_->asked().empty());
    done = Ask(std::move(commit));
  }
  EXPECT_EQ(Kind(done), "finished");
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(*done.FindString("warning"), "");
  EXPECT_EQ(keychain_->asked(),
            test.item ? std::vector<std::string>{test.item}
                      : std::vector<std::string>{});
  ASSERT_EQ(NewProfiles().size(), 1u);
  Profile* profile = NewProfiles()[0];
  EXPECT_EQ(Saved(profile), test.saved);
  const bool saves = SavesPasswords(test.browser);
  EXPECT_EQ(logins_.at(sources[0]), saves);
  const std::string passwords =
      !saves ? ""
      : gecko ? "https://first.test/ ann aes-Kennwort-ü\n"
              "https://no-name.test/  only-a-word\n"
              "https://second.test/ ben des-word\n"
            : "https://bank.test/ ben word-2 | note\n"
              "https://shop.test/ ann word-1\n";
  EXPECT_EQ(Passwords(profile), passwords);
  EXPECT_EQ(Cookies(profile), ".shop.test sid=cookie-value\n");
  EXPECT_EQ(done.FindInt("passwords"), !saves ? 0 : gecko ? 3 : 2);
  EXPECT_EQ(done.FindInt("sessions"), 1);
  EXPECT_EQ(done.FindInt("spaces"), test.spaces);
  EXPECT_TRUE(*done.FindBool("profile"));
  // Nothing went to the profile the window belongs to.
  EXPECT_EQ(Saved(browser()->GetProfile()), "");
  EXPECT_EQ(Passwords(browser()->GetProfile()), "");
  EXPECT_EQ(Cookies(browser()->GetProfile()), "");

  // Later, in another setup window. The person changed one password here.
  Close();
  ASSERT_NO_FATAL_FAILURE(Open());
  ASSERT_EQ(SourcesOf(test.browser).size(), 1u);
  done = Ask(Everything(sources[0]));
  EXPECT_EQ(Kind(done), "finished");
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("links"), 0);
  EXPECT_EQ(done.FindInt("favorites"), 0);
  EXPECT_EQ(done.FindInt("spaces"), 0);
  EXPECT_EQ(done.FindInt("passwords"), 0);
  EXPECT_EQ(done.FindInt("passwords_kept"), !saves ? 0 : gecko ? 3 : 2);
  EXPECT_EQ(done.FindInt("sessions"), 0);
  EXPECT_EQ(done.FindInt("sessions_kept"), 1);
  EXPECT_EQ(Cookies(profile), ".shop.test sid=cookie-value\n");
  EXPECT_EQ(NewProfiles().size(), 1u);
  EXPECT_EQ(Saved(profile), test.saved);
  EXPECT_EQ(Passwords(profile), passwords);
  EXPECT_EQ(import_test::Contents(support_), before);
  EXPECT_EQ(TangentTestOpenPanel.shown, 0);

  // Without its data a browser isn't offered. Arc's sidebar lies beside the
  // folder of its profiles, so everything goes.
  ASSERT_TRUE(base::DeletePathRecursively(support_));
  ASSERT_TRUE(base::CreateDirectory(support_));
  EXPECT_TRUE(SourcesOf(test.browser).empty());
}

INSTANTIATE_TEST_SUITE_P(
    ,
    TangentImportEveryBrowserTest,
    testing::Values(
        Case{"Arc", "Arc Safe Storage",
             "Reading\n  From Arc · Reading/\n"
             "    Read https://read.test/\n"
             "  Bookmarks from Arc/\n    Saved https://saved.test/\n",
             1},
        Case{"Dia", "Dia Safe Storage",
             "Studio\n  From Dia · Studio/\n"
             "    Our spec https://spec.test/\n"
             "    Clients/\n"
             "      Client https://client.test/\n"
             "      Archive/\n"
             "        Old client https://old.test/\n"
             "    Open tabs/\n"
             "      Left https://left.test/\n"
             "      Right https://right.test/\n"
             "      Latest https://latest.test/\n"
             "    Research/\n"
             "      Paper https://paper.test/\n"
             "  Bookmarks from Dia/\n    Saved https://saved.test/\n"
             "Reading\n  From Dia · Reading/\n"
             "    Magazine https://magazine.test/\n"
             "    Open tabs/\n"
             "      Article https://article.test/\n"
             "Favorites\n  Mail https://mail.test/\n"
             "  Calendar https://calendar.test/\n",
             2},
        Case{"Chrome", "Chrome Safe Storage", Untitled("Chrome"), 1},
        Case{"Brave", "Brave Safe Storage", Untitled("Brave"), 1},
        Case{"Edge", "Microsoft Edge Safe Storage", Untitled("Edge"), 1},
        Case{"Vivaldi", "Vivaldi Safe Storage", Untitled("Vivaldi"), 1},
        Case{"Helium", "Helium Storage Key", Untitled("Helium"), 1},
        Case{"Firefox", nullptr, Titled("Firefox", "Main", kTabRows), 1},
        Case{"Zen", nullptr,
             base::StrCat({"Studio\n  From Zen · Main · Studio/\n", kTabRows,
                           "  Bookmarks from Zen · Main/\n"
                           "    Saved https://saved.test/\n"
                           "Home\n  From Zen · Main · Home/\n"
                           "    Garden https://home.test/\n"
                           "Favorites\n  Mail https://mail.test/\n"}),
             2}),
    [](const auto& info) { return std::string(info.param.browser); });

// Pages visited come over only when the person asks for them, and once.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, HistoryOnRequest) {
  const base::Time visited = base::Time::Now() - base::Hours(1);
  auto page = [](Profile* profile, std::string_view url) {
    base::CancelableTaskTracker tracker;
    base::test::TestFuture<history::QueryURLResult> found;
    HistoryServiceFactory::GetForProfile(profile,
                                         ServiceAccessType::EXPLICIT_ACCESS)
        ->QueryURL(GURL(url), found.GetCallback(), &tracker);
    return found.Take();
  };
  size_t profiles = 0;
  for (const std::string browser : {"Chrome", "Helium"}) {
    SCOPED_TRACE(browser);
    const auto path = MakeProfile(browser);
    {
      history::HistoryDatabase database(0, 1);
      ASSERT_EQ(database.Init(path.Append("History")), sql::INIT_OK);
      history::URLRow recent(GURL("https://recent.test/a"));
      recent.set_title(u"Recent");
      recent.set_visit_count(3);
      recent.set_typed_count(1);
      recent.set_last_visit(visited);
      ASSERT_TRUE(database.AddURL(recent));
      history::URLRow old(GURL("https://old.test/"));
      old.set_visit_count(1);
      old.set_last_visit(visited - base::Days(100));
      ASSERT_TRUE(database.AddURL(old));
    }
    const auto before = import_test::Contents(support_);
    ASSERT_NO_FATAL_FAILURE(Open());
    auto source = SourcesOf(browser);
    ASSERT_EQ(source.size(), 1u);
    auto done = Ask(Everything(source[0]));
    EXPECT_EQ(LeftOut(done), "");
    EXPECT_EQ(done.FindInt("history"), 0);
    ASSERT_EQ(NewProfiles().size(), ++profiles);
    Profile* profile = NewProfiles().back();
    EXPECT_FALSE(page(profile, "https://recent.test/a").success);

    // Another time with history, and then once more.
    for (int pages : {1, 0}) {
      Close();
      ASSERT_NO_FATAL_FAILURE(Open());
      source = SourcesOf(browser);
      ASSERT_EQ(source.size(), 1u);
      done = Ask(Everything(source[0]).Set("history", true));
      EXPECT_EQ(Kind(done), "finished");
      EXPECT_EQ(LeftOut(done), "");
      EXPECT_EQ(done.FindInt("history"), pages);
      const auto recent = page(profile, "https://recent.test/a");
      ASSERT_TRUE(recent.success);
      EXPECT_EQ(recent.row.title(), u"Recent");
      EXPECT_EQ(recent.row.visit_count(), 3);
      EXPECT_EQ(recent.row.last_visit(), visited);
      EXPECT_FALSE(page(profile, "https://old.test/").success);
    }
    EXPECT_EQ(NewProfiles().size(), profiles);
    EXPECT_FALSE(
        page(this->browser()->GetProfile(), "https://recent.test/a").success);
    EXPECT_EQ(import_test::Contents(support_), before);
    Close();
  }
}

// Two people, or work and home, stay two profiles. One approval opens both.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, TwoProfilesOneApproval) {
  MakeProfile("Chrome", "Default", "home");
  MakeProfile("Chrome", "Profile 1", "office");
  NameProfiles("Chrome",
               R"({"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}})");
  ASSERT_NO_FATAL_FAILURE(Open());
  const auto sources = SourcesOf("Chrome");
  ASSERT_EQ(sources.size(), 2u);
  auto first = Everything(sources[0]);
  auto second = Everything(sources[1]);
  second.Set("fresh", false);
  EXPECT_EQ(LeftOut(Ask(std::move(first))), "");
  EXPECT_EQ(LeftOut(Ask(std::move(second))), "");
  EXPECT_EQ(keychain_->asked().size(), 1u);
  const auto profiles = NewProfiles();
  ASSERT_EQ(profiles.size(), 2u);
  EXPECT_EQ(Saved(profiles[0]), Titled("Chrome", "Personal", kTabRows));
  EXPECT_EQ(Saved(profiles[1]), Titled("Chrome", "Work", kTabRows));
  EXPECT_EQ(Passwords(profiles[0]),
            "https://bank.test/ ben word-2 | note\n"
            "https://home.test/ ann word-1\n");
  EXPECT_EQ(Passwords(profiles[1]),
            "https://bank.test/ ben word-2 | note\n"
            "https://office.test/ ann word-1\n");
  EXPECT_EQ(Cookies(profiles[0]), ".home.test sid=cookie-value\n");
  EXPECT_EQ(Cookies(profiles[1]), ".office.test sid=cookie-value\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, DeniedThenAllowed) {
  MakeProfile("Chrome", "Default");
  MakeProfile("Chrome", "Profile 1", "office");
  ASSERT_NO_FATAL_FAILURE(Open());
  const auto sources = SourcesOf("Chrome");
  ASSERT_EQ(sources.size(), 2u);
  auto first = Everything(sources[0]);
  auto second = Everything(sources[1]);
  second.Set("fresh", false);
  keychain_->Answer(errSecUserCanceled);
  constexpr char kAll[] =
      "passwords denied again\nsign_ins denied again\ntabs denied again\n"
      "bookmarks denied again\n";
  EXPECT_EQ(LeftOut(Ask(std::move(first))), kAll);
  // The next profile doesn't nag with the prompt that was just refused.
  EXPECT_EQ(LeftOut(Ask(std::move(second))), kAll);
  EXPECT_EQ(keychain_->asked().size(), 1u);
  // Nothing arrived, so no empty profile or space is left behind.
  EXPECT_TRUE(NewProfiles().empty());

  // Once more without a word from the person asks nothing.
  EXPECT_EQ(LeftOut(Again(sources[0], /*fresh=*/false)), kAll);
  EXPECT_EQ(keychain_->asked().size(), 1u);
  keychain_->Answer(noErr);
  const auto done = Again(sources[0]);
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(LeftOut(Again(sources[1], /*fresh=*/false)), "");
  EXPECT_EQ(keychain_->asked().size(), 2u);
  ASSERT_EQ(NewProfiles().size(), 2u);
  EXPECT_EQ(Saved(NewProfiles()[0]).find("Pin https://pin.test/") ==
                std::string::npos,
            false);
  EXPECT_NE(Passwords(NewProfiles()[1]), "");
  // It can't be done a third time.
  EXPECT_EQ(Kind(Again(sources[0])), "error");
}

// What needs no key arrives. The rest joins it in the same place later.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, DeniedKeepsTheReadablePart) {
  MakeProfile("Brave");
  ASSERT_NO_FATAL_FAILURE(Open());
  const auto source = SourcesOf("Brave").at(0);
  keychain_->Answer(errSecUserCanceled);
  auto done = Ask(Everything(source));
  EXPECT_EQ(LeftOut(done), "passwords denied again\nsign_ins denied again\n");
  EXPECT_EQ(done.FindInt("links"), 4);
  ASSERT_EQ(NewProfiles().size(), 1u);
  Profile* profile = NewProfiles()[0];
  EXPECT_EQ(Saved(profile), Untitled("Brave"));
  EXPECT_EQ(Passwords(profile), "");
  keychain_->Answer(noErr);
  done = Again(source);
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("links"), 0);
  EXPECT_EQ(done.FindInt("passwords"), 2);
  EXPECT_EQ(NewProfiles().size(), 1u);
  EXPECT_EQ(Saved(profile), Untitled("Brave"));
  EXPECT_NE(Passwords(profile), "");
  EXPECT_EQ(Cookies(profile), ".shop.test sid=cookie-value\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, WrongOrMissingKey) {
  MakeProfile("Dia");
  MakeProfile("Chrome");
  ASSERT_NO_FATAL_FAILURE(Open());
  keychain_->Answer(noErr, "of another browser");
  const int dia = SourcesOf("Dia").at(0);
  auto commit = Everything(dia);
  commit.Set("groups", ListValue().Append(0));
  EXPECT_EQ(LeftOut(Ask(std::move(commit))),
            "sign_ins wrong_key\ntabs wrong_key\npasswords wrong_key\n");
  keychain_->Answer(errSecItemNotFound);
  const int chrome = SourcesOf("Chrome").at(0);
  EXPECT_EQ(LeftOut(Ask(Everything(chrome))),
            "passwords no_key again\nsign_ins no_key again\n"
            "tabs no_key again\nbookmarks no_key again\n");
  EXPECT_TRUE(NewProfiles().empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, DamagedAndEmptyStores) {
  const auto path = MakeProfile("Edge");
  Write(path.Append("Login Data"), "not a database");
  Write(path.Append("Network/Cookies"), "not a database");
  ASSERT_TRUE(base::CreateDirectory(
      support_.Append(Folder("Vivaldi")).Append("Default")));
  ASSERT_NO_FATAL_FAILURE(Open());
  const int edge = SourcesOf("Edge").at(0);
  const auto done = Ask(Everything(edge));
  EXPECT_EQ(LeftOut(done),
            "sign_ins unreadable again\npasswords unreadable again\n");
  EXPECT_EQ(done.FindInt("links"), 4);

  // A profile nobody ever used offers nothing and asks for nothing.
  const int vivaldi = SourcesOf("Vivaldi").at(0);
  EXPECT_EQ(Kind(Ask(Everything(vivaldi))), "error");
  EXPECT_EQ(keychain_->asked().size(), 1u);
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, ExistingPasswordsStay) {
  MakeProfile("Brave");
  MakeProfile("Edge", "Default", "shop");
  // The same person has another password for the same account in Edge.
  const auto edge = support_.Append(Folder("Edge")).Append("Default");
  ASSERT_TRUE(base::DeleteFile(edge.Append("Login Data")));
  import_test::WriteLogins(edge.Append("Login Data"),
                           {{"https://shop.test/", u"ann", u"word-9"},
                            {"https://bank.test/", u"ben", u"word-2"},
                            {"https://new.test/", u"cleo", u"word-3"}});
  ASSERT_NO_FATAL_FAILURE(Open());
  const std::string here = profile_key_;
  EXPECT_EQ(
      LeftOut(Ask(Everything(SourcesOf("Brave").at(0), here))), "");
  const auto done = Ask(Everything(SourcesOf("Edge").at(0), here));
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("passwords"), 1);
  EXPECT_EQ(done.FindInt("passwords_kept"), 2);
  EXPECT_TRUE(NewProfiles().empty());
  EXPECT_EQ(Passwords(browser()->GetProfile()),
            "https://bank.test/ ben word-2 | note\n"
            "https://new.test/ cleo word-3\n"
            "https://shop.test/ ann word-1\n");
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, Thousands) {
  const auto path = support_.Append(Folder("Chrome")).Append("Default");
  ASSERT_TRUE(base::CreateDirectory(path));
  std::vector<import_test::Login> logins;
  std::vector<Tab> tabs;
  std::vector<import_test::Cookie> cookies;
  for (int i = 0; i < 4000; ++i) {
    const auto name = "site" + base::NumberToString(i);
    logins.push_back({"https://" + name + ".test/", u"ann", u"word-1"});
    if (i < 2500) {
      tabs.push_back({"https://" + name + ".test/", base::ASCIIToUTF16(name)});
      cookies.push_back({"." + name + ".test", "sid", "cookie-value"});
    }
  }
  import_test::WriteLogins(path.Append("Login Data"), logins);
  import_test::WriteCookies(path, cookies);
  import_test::WriteSession(path, tabs, /*encrypted=*/true);
  ASSERT_NO_FATAL_FAILURE(Open());
  auto commit = Everything(SourcesOf("Chrome").at(0));
  const auto start = base::TimeTicks::Now();
  const auto done = Ask(std::move(commit));
  LOG(INFO) << "Imported in " << (base::TimeTicks::Now() - start);
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("passwords"), 4000);
  EXPECT_EQ(done.FindInt("sessions"), 2500);
  EXPECT_EQ(*done.FindInt("links") + *done.FindInt("dropped"), 2500);
}

// The file is a choice of its own, and giving it up costs only the file.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, PasswordFile) {
  base::apple::ScopedObjCClassSwizzler panels(
      [NSOpenPanel class], [TangentTestOpenPanel class], @selector(openPanel));
  MakeProfile("Firefox");
  ASSERT_NO_FATAL_FAILURE(Open());
  const int source = SourcesOf("Firefox").at(0);
  auto commit = Everything(source);
  commit.Set("password_file", true);
  auto done = Ask(std::move(commit));
  EXPECT_EQ(TangentTestOpenPanel.shown, 1);
  EXPECT_EQ(LeftOut(done), "password_file canceled again\n");
  EXPECT_EQ(done.FindInt("links"), 4);
  EXPECT_EQ(done.FindInt("passwords"), 3);

  const auto csv = dir_.GetPath().Append("export.csv");
  Write(csv,
        "name,url,username,password\n"
        "Extra,https://extra.test/,eve,word-7\n"
        "First,https://first.test/,ann,word-8\n");
  TangentTestOpenPanel.choice = [NSURL fileURLWithPath:base::SysUTF8ToNSString(csv.value())];
  done = Again(source);
  EXPECT_EQ(TangentTestOpenPanel.shown, 2);
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("passwords"), 1);
  EXPECT_EQ(done.FindInt("passwords_kept"), 1);
  ASSERT_EQ(NewProfiles().size(), 1u);
  EXPECT_EQ(Passwords(NewProfiles()[0]),
            "https://extra.test/ eve word-7\n"
            "https://first.test/ ann aes-Kennwort-ü\n"
            "https://no-name.test/  only-a-word\n"
            "https://second.test/ ben des-word\n");
  EXPECT_TRUE(keychain_->asked().empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, PrimaryPassword) {
  const auto path = MakeProfile("Firefox");
  import_test::CopyTestData("gecko_primary_key4.db", path.Append("key4.db"));
  import_test::CopyTestData("gecko_primary_logins.json",
                            path.Append("logins.json"));
  ASSERT_NO_FATAL_FAILURE(Open());
  const int source = SourcesOf("Firefox").at(0);
  auto commit = Everything(source);
  replies_.clear();
  Tell(std::move(commit));
  auto sheet = [&](NSString* text) {
    EXPECT_TRUE(base::test::RunUntil([&] {
      return Panel().attachedSheet &&
             ViewSays(Panel().attachedSheet.contentView, text);
    }));
    return Panel().attachedSheet.contentView;
  };
  auto type = [&](NSView* view, const char* word) {
    NSTextField* field = EditableField(view);
    ASSERT_TRUE([field isKindOfClass:[NSSecureTextField class]]);
    field.stringValue = base::SysUTF8ToNSString(word);
    [ButtonTitled(view, @"Unlock") performClick:nil];
  };
  type(sheet(@"Enter your Firefox Primary Password"), "a guess");
  [ButtonTitled(sheet(@"That isn’t the Primary Password"), @"Skip Passwords")
      performClick:nil];
  auto done = Answer();
  EXPECT_EQ(LeftOut(done), "passwords primary_password again\n");
  EXPECT_EQ(done.FindInt("links"), 4);
  EXPECT_EQ(done.FindInt("sessions"), 1);

  replies_.clear();
  Tell(DictValue().Set("action", "retry").Set("source", source).Set("fresh",
                                                                    true));
  type(sheet(@"Enter your Firefox Primary Password"),
       import_test::kPrimaryPassword);
  done = Answer();
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("passwords"), 3);
  EXPECT_FALSE(Panel().attachedSheet);
  ASSERT_EQ(NewProfiles().size(), 1u);
  EXPECT_NE(Passwords(NewProfiles()[0]), "");
}

// A sign-in that is here stays, whole. The rest comes over.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, SignInsHereStay) {
  const auto path = MakeProfile("Brave");
  ASSERT_TRUE(base::DeleteFile(path.Append("Network/Cookies")));
  import_test::WriteCookies(path, {{".shop.test", "sid", "cookie-value"},
                                   {".shop.test", "device", "cookie-value"},
                                   {"www.shop.test", "cart", "cookie-value"},
                                   {".only.test", "sid", "cookie-value"},
                                   {".near.test", "theirs", "cookie-value"},
                                   {".gone.test", "sid", "cookie-value", -1}});
  Profile* here = browser()->GetProfile();
  SetCookie(here, ".shop.test", "sid", "mine");
  SetCookie(here, "pay.shop.test", "token", "mine");
  SetCookie(here, ".near.test", "ours", "mine");
  SetCookie(here, ".gone.test", "sid", "mine");
  ASSERT_NO_FATAL_FAILURE(Open());
  const int source = SourcesOf("Brave").at(0);
  const auto done = Ask(Everything(source, profile_key_));
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("sessions"), 2);
  EXPECT_EQ(done.FindInt("sessions_kept"), 1);
  std::vector<std::string> cookies = base::SplitString(
      Cookies(here), "\n", base::KEEP_WHITESPACE, base::SPLIT_WANT_NONEMPTY);
  std::ranges::sort(cookies);
  EXPECT_EQ(cookies, (std::vector<std::string>{
                         ".gone.test sid=mine", ".near.test ours=mine",
                         ".near.test theirs=cookie-value",
                         ".only.test sid=cookie-value", ".shop.test sid=mine",
                         "pay.shop.test token=mine"}));
}

// The store makes room for new cookies by deleting others.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, SignInsHereMakeNoRoom) {
  const auto now = base::Time::Now();
  auto cookie = [&](const std::string& site, int i, int used = 0) {
    return net::CanonicalCookie::CreateUnsafeCookieForTesting(
        "c" + base::NumberToString(i), "v", "." + site + ".test", "/", now,
        now + base::Days(9), now - base::Days(used), now, true, true,
        net::CookieSameSite::LAX_MODE, net::COOKIE_PRIORITY_DEFAULT,
        net::CookieSourceType::kHTTP);
  };
  std::vector<net::CanonicalCookie> here;
  for (int i = 0; i < 170; ++i)
    here.push_back(*cookie("full", i));
  const int others = net::CookieMonster::kMaxCookies - 170 - 12;
  for (int i = 0; i < others; ++i)
    here.push_back(*cookie("site" + base::NumberToString(i), 0));
  auto incoming = [&] {
    std::vector<std::unique_ptr<net::CanonicalCookie>> out;
    for (int i = 0; i < 11; ++i)
      out.push_back(cookie("full", 1000 + i));
    for (int i = 0; i < 10; ++i)
      out.push_back(cookie("recent", i, 1));
    for (int i = 0; i < 10; ++i)
      out.push_back(cookie("older", i, 20));
    out.push_back(cookie("site0", 0));
    return out;
  };
  auto merge = onboarding::MergeCookies(incoming(), here, now);
  EXPECT_EQ(merge.kept, 1);
  EXPECT_EQ(merge.no_room, 2);
  EXPECT_EQ(merge.write.size(), 10u);
  for (const auto& written : merge.write)
    EXPECT_EQ(written->Domain(), ".recent.test");
  // A profile without any takes all of them, as in first setup.
  merge = onboarding::MergeCookies(incoming(), {}, now);
  EXPECT_EQ(merge.write.size(), 32u);
  EXPECT_EQ(merge.kept + merge.no_room, 0);
}

// Into a profile that is in use, twice, and once more without a record of it.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, AgainIntoAUsedProfile) {
  MakeProfile("Helium");
  Profile* here = browser()->GetProfile();
  auto* bridge = TangentSavedTabBridge::GetForProfile(here);
  ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
  const auto space = base::Uuid::GenerateRandomV4();
  ASSERT_TRUE(AddBoundSpace(space.AsLowercaseString()));
  ASSERT_TRUE(bridge->ImportBookmarks(space, "Test space", u"My links",
                                      {{u"Mine", GURL("https://mine.test/")}},
                                      {}));
  ASSERT_TRUE(
      bridge->ImportFavoriteTiles({{u"Fav", GURL("https://fav.test/")}}));
  const std::string mine = Saved(here);
  ASSERT_NE(mine.find("https://mine.test/"), std::string::npos);
  ASSERT_NE(mine.find("https://fav.test/"), std::string::npos);

  ASSERT_NO_FATAL_FAILURE(Open());
  auto done = Ask(Everything(SourcesOf("Helium").at(0), profile_key_));
  EXPECT_EQ(LeftOut(done), "");
  EXPECT_EQ(done.FindInt("links"), 4);
  const std::string both = Saved(here);
  EXPECT_NE(both.find("  My links/\n    Mine https://mine.test/\n"),
            std::string::npos);
  EXPECT_NE(both.find("Favorites\n  Fav https://fav.test/\n"),
            std::string::npos);
  EXPECT_NE(both.find("From Helium/\n    Pin https://pin.test/\n"),
            std::string::npos);

  for (bool record : {true, false}) {
    SCOPED_TRACE(record);
    if (!record)
      g_browser_process->local_state()->ClearPref(
          "tangent.onboarding.import_records");
    Close();
    ASSERT_NO_FATAL_FAILURE(Open());
    const int source = SourcesOf("Helium").at(0);
    auto commit = Everything(source, profile_key_);
    EXPECT_EQ(*commit.FindString("profile"), profile_key_);
    done = Ask(std::move(commit));
    EXPECT_EQ(LeftOut(done), "");
    EXPECT_EQ(done.FindInt("links"), 0);
    EXPECT_EQ(done.FindInt("spaces"), 0);
    EXPECT_EQ(Saved(here), both);
  }
  EXPECT_TRUE(NewProfiles().empty());

  // What was deleted since comes back, and nothing else. The screen says so.
  for (const auto& node : BookmarkModelFactory::GetForBrowserContext(here)
                              ->GetNodesByURL(GURL("https://paper.test/"))) {
    BookmarkModelFactory::GetForBrowserContext(here)->Remove(
        node, bookmarks::metrics::BookmarkEditSource::kOther, FROM_HERE);
  }
  const std::string without = Saved(here);
  ASSERT_EQ(without.find("https://paper.test/"), std::string::npos);
  Close();
  ASSERT_NO_FATAL_FAILURE(Open());
  done = Ask(Everything(SourcesOf("Helium").at(0), profile_key_));
  EXPECT_EQ(done.FindInt("links"), 1);
  EXPECT_NE(Saved(here).find("https://paper.test/"), std::string::npos);
  EXPECT_NE(Saved(here).find("https://mine.test/"), std::string::npos);
}

// Favorites belong to the profile, but only a space shows them. The first
// profile has a space without tabs, the second has no space at all.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, OnlyFavorites) {
  for (const char* folder : {"Default", "Profile 1"}) {
    ASSERT_TRUE(
        base::DeleteFile(MakeProfile("Arc", folder).Append("Bookmarks")));
  }
  NameProfiles("Arc", R"({"Default":{"name":"Home"},
                          "Profile 1":{"name":"Work"}})");
  Write(support_.Append("Arc/StorableSidebar.json"),
        R"({"sidebar":{"containers":[{
        "spaces":[{"id":"one","title":"Reading","profile":{"default":true},
                   "containerIDs":["pinned","p"]}],
        "topAppsContainerIDs":[
          {"default":true},"a",
          {"custom":{"_0":{"directoryBasename":"Profile 1"}}},"b"],
        "items":[
          {"id":"m","parentID":"a","data":{"tab":{
            "savedURL":"https://mail.test/","savedTitle":"Mail"}}},
          {"id":"c","parentID":"b","data":{"tab":{
            "savedURL":"https://calendar.test/",
            "savedTitle":"Calendar"}}}]}]}})");

  // The second time, the empty spaces are here already.
  for (int spaces : {1, 0}) {
    SCOPED_TRACE(spaces);
    ASSERT_NO_FATAL_FAILURE(Open());
    const auto sources = SourcesOf("Arc");
    ASSERT_EQ(sources.size(), 2u);
    for (int source : sources) {
      const auto done = Ask(Everything(source));
      EXPECT_EQ(Kind(done), "finished");
      EXPECT_EQ(LeftOut(done), "");
      EXPECT_EQ(done.FindInt("links"), 0);
      EXPECT_EQ(done.FindInt("favorites"), spaces);
      EXPECT_EQ(done.FindInt("spaces"), spaces);
    }
    const auto profiles = NewProfiles();
    ASSERT_EQ(profiles.size(), 2u);
    EXPECT_EQ(Spaces(profiles[0]), std::vector<std::string>{"Reading"});
    EXPECT_EQ(Saved(profiles[0]), "Favorites\n  Mail https://mail.test/\n");
    EXPECT_EQ(Spaces(profiles[1]), std::vector<std::string>{"Work"});
    EXPECT_EQ(Saved(profiles[1]),
              "Favorites\n  Calendar https://calendar.test/\n");
    Close();
  }
}

// An import that was stopped goes on in the profile it made.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, StoppedAfterItsFirstWrite) {
  MakeProfile("Brave");
  ASSERT_NO_FATAL_FAILURE(Open());
  // Stops at the write itself: the rest can be over a moment later.
  base::RunLoop written;
  PrefChangeRegistrar records;
  records.Init(g_browser_process->local_state());
  records.Add("tangent.onboarding.import_records", written.QuitClosure());
  Tell(Everything(SourcesOf("Brave").at(0)));
  written.Run();
  records.RemoveAll();
  ASSERT_TRUE(FindImportRecord(*g_browser_process->local_state(), "Brave",
                               "Default"));
  Close();
  EXPECT_TRUE(std::ranges::none_of(replies_, [](const auto& reply) {
    return Kind(reply) == "finished";
  })) << "stopped too late to say anything";
  base::ThreadPoolInstance::Get()->FlushForTesting();
  base::RunLoop().RunUntilIdle();
  ASSERT_EQ(NewProfiles().size(), 1u);
  ASSERT_NO_FATAL_FAILURE(Open());
  const auto done = Ask(Everything(SourcesOf("Brave").at(0)));
  EXPECT_EQ(LeftOut(done), "");
  ASSERT_EQ(NewProfiles().size(), 1u);
  EXPECT_EQ(Saved(NewProfiles()[0]), Untitled("Brave"));
  EXPECT_EQ(Cookies(NewProfiles()[0]), ".shop.test sid=cookie-value\n");
}

// Two at once could both add everything.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, OneWindowAtATime) {
  MakeProfile("Chrome");
  TangentBrowserView* other = AddViewport();
  constexpr char kOpen[] =
      R"({"type":"onboarding_presented","import_only":true})";
  constexpr char kClose[] =
      R"({"type":"onboarding_finished","import_only":true})";
  auto to = [&](TangentBrowserView* view, std::string_view kind) {
    std::optional<DictValue> found;
    EXPECT_TRUE(base::test::RunUntil([&] {
      for (auto it = replies_.begin(); it != replies_.end(); ++it) {
        if (Kind(*it) == kind && *it->FindString("window") ==
                                     base::NumberToString(view->gpui_handle())) {
          found = std::move(*it);
          replies_.erase(it);
          return true;
        }
      }
      return false;
    })) << kind;
    return found ? std::move(*found) : DictValue();
  };
  auto discover = [&](TangentBrowserView* view) {
    TellWindow(view, DictValue().Set("action", "discover"));
    to(view, "sources");
  };
  view_->OnGpuiEvent(kOpen);
  const int source = SourcesOf("Chrome").at(0);
  other->OnGpuiEvent(kOpen);
  discover(other);
  replies_.clear();
  // Both are ready to go, before either has begun.
  const auto commit = Everything(source);
  TellWindow(other,
             DictValue().Set("action", "preview").Set("source", source));
  to(other, "preview");

  enum class End { kFinished, kFailed, kClosed };
  for (const End end : {End::kFailed, End::kClosed, End::kFinished}) {
    SCOPED_TRACE(static_cast<int>(end));
    const size_t asked = keychain_->asked().size();
    keychain_->Answer(end == End::kFailed ? errSecUserCanceled : noErr);
    keychain_->Hold();
    replies_.clear();
    Tell(commit.Clone());
    EXPECT_TRUE(*to(other, "elsewhere").FindBool("active"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return keychain_->asked().size() == asked + 1; }));
    // Refused, and says why.
    TellWindow(other, commit.Clone());
    EXPECT_TRUE(*to(other, "elsewhere").FindBool("active"));
    // As is a window that only opens now.
    other->OnGpuiEvent(kClose);
    other->OnGpuiEvent(kOpen);
    TellWindow(other, DictValue().Set("action", "discover"));
    EXPECT_TRUE(*to(other, "elsewhere").FindBool("active"));
    to(other, "sources");
    TellWindow(other,
               DictValue().Set("action", "preview").Set("source", source));
    to(other, "preview");
    EXPECT_EQ(keychain_->asked().size(), asked + 1);
    if (end == End::kClosed) {
      view_->OnGpuiEvent(kClose);
    } else {
      keychain_->Release();
      to(view_, "finished");
    }
    const auto over = to(other, "elsewhere");
    EXPECT_FALSE(*over.FindBool("active"));
    ASSERT_TRUE(over.FindList("earlier"));
    const std::string profile =
        (*over.FindList("earlier"))[source].GetString();
    // Once per Hold: a second signal would outlast the next one.
    if (end == End::kClosed)
      keychain_->Release();
    if (end != End::kFinished) {
      view_->OnGpuiEvent(kClose);
      base::ThreadPoolInstance::Get()->FlushForTesting();
      base::RunLoop().RunUntilIdle();
      view_->OnGpuiEvent(kOpen);
      discover(view_);
      TellWindow(view_,
                 DictValue().Set("action", "preview").Set("source", source));
      to(view_, "preview");
    }
    if (end != End::kFinished) {
      EXPECT_EQ(profile, "");
      EXPECT_TRUE(Saved(browser()->GetProfile()).empty());
      continue;
    }
    // It learns where the other import went, and adds nothing twice.
    ASSERT_EQ(NewProfiles().size(), 1u);
    EXPECT_EQ(profile, NewProfiles()[0]->GetBaseName().AsUTF8Unsafe());
    const std::string saved = Saved(NewProfiles()[0]);
    TellWindow(other, commit.Clone().Set("profile", profile));
    EXPECT_EQ(to(other, "finished").FindInt("links"), 0);
    EXPECT_EQ(NewProfiles().size(), 1u);
    EXPECT_EQ(Saved(NewProfiles()[0]), saved);
  }

  // The browser window of the running import goes away.
  view_->OnGpuiEvent(kClose);
  view_->OnGpuiEvent(kOpen);
  discover(view_);
  Everything(source);
  keychain_->Hold();
  TellWindow(other, commit.Clone());
  // It was here already in this dialog, so it says so and holds nothing up.
  to(other, "error");
  other->OnGpuiEvent(kClose);
  other->OnGpuiEvent(kOpen);
  discover(other);
  TellWindow(other,
             DictValue().Set("action", "preview").Set("source", source));
  to(other, "preview");
  replies_.clear();
  TellWindow(other, commit.Clone());
  EXPECT_TRUE(*to(view_, "elsewhere").FindBool("active"));
  CloseBrowserSynchronously(other->browser());
  EXPECT_FALSE(*to(view_, "elsewhere").FindBool("active"));
  keychain_->Release();
}

// Closing setup at any point ends the work: no profile, no copy, no sheet.
IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, ClosedMeanwhile) {
  MakeProfile("Dia");
  const auto firefox = MakeProfile("Firefox");
  import_test::CopyTestData("gecko_primary_key4.db", firefox.Append("key4.db"));
  import_test::CopyTestData("gecko_primary_logins.json",
                            firefox.Append("logins.json"));
  ASSERT_NO_FATAL_FAILURE(Open());
  auto commit = Everything(SourcesOf("Dia").at(0));
  keychain_->Hold();
  Tell(std::move(commit));
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return keychain_->asked().size() == 1u; }));
  Close();
  EXPECT_FALSE(Panel());
  keychain_->Release();
  base::ThreadPoolInstance::Get()->FlushForTesting();
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(NewProfiles().empty());
  EXPECT_TRUE(NothingLeftBehind());

  // While the files are being read.
  ASSERT_NO_FATAL_FAILURE(Open());
  Tell(Everything(SourcesOf("Dia").at(0)));
  Close();
  base::ThreadPoolInstance::Get()->FlushForTesting();
  base::RunLoop().RunUntilIdle();
  EXPECT_TRUE(NewProfiles().empty());
  EXPECT_TRUE(NothingLeftBehind());

  // Under the sheet for the Primary Password.
  ASSERT_NO_FATAL_FAILURE(Open());
  Tell(Everything(SourcesOf("Firefox").at(0)));
  ASSERT_TRUE(
      base::test::RunUntil([&] { return Panel().attachedSheet != nil; }));
  NSWindow* sheet = Panel().attachedSheet;
  Close();
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(sheet.visible);
  EXPECT_TRUE(NewProfiles().empty());
}

IN_PROC_BROWSER_TEST_F(TangentImportFlowTest, GuideKnowsWhereThePromptIs) {
  MakeProfile("Brave");
  ASSERT_NO_FATAL_FAILURE(Open());
  auto commit = Everything(SourcesOf("Brave").at(0));
  keychain_->Hold();
  PromptWindow prompt;
  onboarding::KeychainPromptWatch::SetPromptOwnerForTesting(prompt.pid());
  auto* host = gpui_bridge_internal::HostViewFor(view_->gpui_handle());
  const NSRect frame = [host.window
      convertRectToScreen:[host convertRect:host.bounds toView:nil]];
  const int left = NSMinX(frame);
  const int top = NSMaxY(NSScreen.screens.firstObject.frame) - NSMaxY(frame);
  replies_.clear();
  Tell(std::move(commit));
  auto seen = [&](std::optional<gfx::Rect> want) {
    const bool found = base::test::RunUntil([&] {
      for (const auto& reply : replies_ | std::views::reverse) {
        if (Kind(reply) != "prompt_frame")
          continue;
        const auto* rect = reply.FindList("frame");
        if (!rect || !want)
          return !rect && !want;
        return gfx::Rect((*rect)[0].GetInt(), (*rect)[1].GetInt(),
                         (*rect)[2].GetInt(), (*rect)[3].GetInt()) == *want;
      }
      return false;
    });
    if (!found)
      ADD_FAILURE() << (want ? want->ToString() : "gone") << ", last "
                    << (replies_.empty() ? "" : replies_.back().DebugString());
  };
  const int width = NSWidth(frame), height = NSHeight(frame);
  gfx::Rect at(0, 0, 434, 204);
  for (const auto& spot :
       {gfx::Point((width - 434) / 2, (height - 204) / 3), gfx::Point(40, 80),
        gfx::Point(width - 434, 0), gfx::Point(0, height - 204)}) {
    at.set_origin(spot);
    prompt.Place(at + gfx::Vector2d(left, top));
    seen(at);
  }
  prompt.Hide();
  seen(std::nullopt);
  // It can come a second time, after "Allow".
  prompt.Place(at + gfx::Vector2d(left, top));
  seen(at);
  keychain_->Release();
  EXPECT_EQ(LeftOut(Answer()), "");
  // The last word is that there is no prompt, and nothing looks any more.
  std::vector<bool> frames;
  for (const auto& reply : replies_) {
    if (Kind(reply) == "prompt_frame")
      frames.push_back(reply.FindList("frame"));
  }
  ASSERT_FALSE(frames.empty());
  EXPECT_FALSE(frames.back());
  replies_.clear();
  prompt.Place(gfx::Rect(left + 9, top + 9, 434, 204));
  Frames(500);
  EXPECT_TRUE(replies_.empty());
}

// Whether a text that isn't a control is on the screen. Its words are its
// value, not its label.
bool Reads(id node, NSString* text, int depth = 0) {
  if (depth > 64 ||
      ![node respondsToSelector:@selector(accessibilityChildren)]) {
    return false;
  }
  if ([node respondsToSelector:@selector(accessibilityValue)] &&
      [[node accessibilityValue] isEqual:text]) {
    return true;
  }
  for (id child in [node accessibilityChildren]) {
    if (Reads(child, text, depth + 1))
      return true;
  }
  return false;
}

// The same through the real screens, with real presses.
struct Look {
  const char* browser;
  bool light, narrow, keyboard;
};
class TangentImportControlsTest : public TangentImportFlowTest,
                                  public testing::WithParamInterface<Look> {
 protected:
  void SetUpOnMainThread() override {
    TangentImportFlowTest::SetUpOnMainThread();
    g_forward = true;
    ui::test::ScopedFakeFullKeyboardAccess::GetInstance()
        ->set_full_keyboard_access_state(true);
  }
  void TearDownOnMainThread() override {
    panel_ = nil;
    TangentImportFlowTest::TearDownOnMainThread();
  }
  TangentGpuiHostView* Host() {
    return gpui_bridge_internal::HostViewFor(view_->gpui_handle());
  }
  ChromeControl Driver() {
    // Pictures go where TANGENT_IMPORT_SHOTS points, if anywhere.
    NSString* dir = NSProcessInfo.processInfo.environment[@"TANGENT_IMPORT_SHOTS"];
    NSString* prefix = nil;
    if (dir.length) {
      prefix = [NSString
          stringWithFormat:@"%@/%s-%s-%s-", dir, GetParam().browser,
                           GetParam().light ? "light" : "dark",
                           GetParam().narrow ? "narrow" : "wide"];
    }
    return ChromeControl::Welcome(view_, panel_, prefix);
  }
  void Shot(NSString* name) {
    Frames(500);
    if (NSProcessInfo.processInfo.environment[@"TANGENT_IMPORT_SHOTS"].length)
      ASSERT_TRUE(Driver().Save(name));
  }
  bool Shows(NSString* label) {
    const bool shown =
        base::test::RunUntil([&] { return Find(panel_, label) != nil; });
    if (!shown) {
      Driver().Save(@"failed");
      ADD_FAILURE() << "missing " << base::SysNSStringToUTF8(label);
    }
    return shown;
  }
  // Turns the wheel until a row of the list is clear of the heading and of
  // the buttons below, the way a person brings it into view. A row that is
  // scrolled away isn't in the accessibility tree.
  void ScrollTo(NSString* label) {
    const NSRect host = [panel_ convertRectToScreen:Host().frame];
    for (int i = 0; i < 80; ++i) {
      id node = Find(panel_, label);
      const NSRect row = node ? [node accessibilityFrame] : NSZeroRect;
      // The buttons end 55 points up, and the last row can rest at 68.
      const bool below = node ? NSMinY(row) < NSMinY(host) + 60 : i < 40;
      const bool above =
          node && !below && GetParam().narrow &&
          NSMaxY(row) > NSMaxY(host) - 116;
      if (node && !below && !above)
        return;
      // An event without a window gives its screen position as its place.
      const NSPoint at = NSMakePoint(NSMidX(Host().frame),
                                     NSMidY(Host().frame));
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1, below ? -24 : 24);
      CGEventSetLocation(
          wheel,
          CGPointMake(at.x, NSMaxY(NSScreen.screens.firstObject.frame) - at.y));
      [Host() scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      Frames(60);
    }
    ADD_FAILURE() << "can't scroll to it: "
                  << base::SysNSStringToUTF8(NSStringFromRect(
                         [Find(panel_, label) accessibilityFrame]))
                  << " in " << base::SysNSStringToUTF8(NSStringFromRect(host));
  }
  // Rows of a list, which can be out of view in the small window.
  void PressRow(NSString* label) {
    SCOPED_TRACE(base::SysNSStringToUTF8(label));
    if (!GetParam().keyboard) {
      ASSERT_NO_FATAL_FAILURE(ScrollTo(label));
    } else {
      // Tab alone has to bring it into view.
      for (int i = 0; i < 40 && !Find(panel_, label); ++i)
        Driver().Key(ui::VKEY_TAB);
    }
    ASSERT_NO_FATAL_FAILURE(Press(label));
  }
  void Press(NSString* label) {
    SCOPED_TRACE(base::SysNSStringToUTF8(label));
    ASSERT_TRUE(Shows(label));
    Frames(450);
    if (GetParam().keyboard) {
      ASSERT_TRUE(Driver().TabTo(label, nil));
      Driver().Key(ui::VKEY_SPACE);
    } else {
      // Off every control first, but not onto the edge that resizes.
      const NSRect host = Host().frame;
      Driver().Move([panel_ convertPointToScreen:NSMakePoint(NSMinX(host) + 14,
                                                             NSMidY(host))],
                    450);
      control_test::Target target{label, nil};
      target.hover_ms = 500;
      Driver().Click(target);
    }
    Frames(450);
  }
  void ReachBrowsers() {
    ASSERT_TRUE(StartOnboardingGpuiMac(view_->gpui_handle()));
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Host().welcomePanel != nil; }));
    panel_ = Host().welcomePanel;
    panel_.appearance = [NSAppearance
        appearanceNamed:GetParam().light ? NSAppearanceNameAqua
                                         : NSAppearanceNameDarkAqua];
    if (GetParam().narrow) {
      const NSRect all = panel_.contentView.bounds;
      Host().frame = NSMakeRect(NSMidX(all) - 240, NSMidY(all) - 180, 480, 360);
    }
    [panel_ makeKeyWindow];
    Frames(600);
    for (int i = 0; i < 50 && !Find(panel_, @"Mute sound"); ++i) {
      [panel_ makeKeyWindow];
      Driver().Move([panel_ convertPointToScreen:NSMakePoint(
                                NSMidX(Host().frame) + i,
                                NSMidY(Host().frame))],
                    100);
    }
    ASSERT_TRUE(control_test::Appears(panel_, @"Mute sound"));
    Driver().Key(ui::VKEY_RETURN);
    Frames(400);
    // This window didn't start Tangent, so its own storage is ready.
    gpui_bridge_internal::g_api.window_onboarding_update(
        Host().tangentHandle, R"({"kind":"storage_ready"})");
    ASSERT_TRUE(Shows(@"Start fresh"));
    ASSERT_TRUE(panel_.isKeyWindow);
  }

  std::string Source() const { return GetParam().browser; }
  // Whose person has two profiles.
  bool Several() const { return Source() == "Chrome" || Source() == "Helium"; }
  void ReachSummary() {
    MakeProfile(Source());
    if (Several()) {
      MakeProfile(Source(), "Profile 1", "office");
      NameProfiles(Source(),
                   R"({"Default":{"name":"Personal"},"Profile 1":{
          "name":"Dr. Wilhelmina Featherstonehaugh-Cholmondeley, research and teaching"}})");
    }
    // Another browser, so the result can offer it.
    MakeProfile("Vivaldi");
    ASSERT_NO_FATAL_FAILURE(ReachBrowsers());
    ASSERT_NO_FATAL_FAILURE(Shot(@"1-browsers"));
    ASSERT_NO_FATAL_FAILURE(PressRow(base::SysUTF8ToNSString(Source())));
    ASSERT_TRUE(Shows(@"Customize"));
  }

  NSWindow* __strong panel_ = nil;
};

// Two tests, so that each stays well within the time one test gets.
IN_PROC_BROWSER_TEST_P(TangentImportControlsTest, Customize) {
  ASSERT_NO_FATAL_FAILURE(ReachSummary());
  ASSERT_NO_FATAL_FAILURE(Shot(@"2-summary"));
  // Escape neither imports nor loses the choices.
  Driver().Key(ui::VKEY_ESCAPE);
  ASSERT_TRUE(control_test::Appears(panel_, @"Customize"));

  ASSERT_NO_FATAL_FAILURE(Press(@"Customize"));
  if (Several()) {
    ASSERT_NO_FATAL_FAILURE(Shot(@"3-profiles"));
    ASSERT_NO_FATAL_FAILURE(PressRow(@"Personal"));
  }
  ASSERT_NO_FATAL_FAILURE(Shot(@"3-customize"));
  ASSERT_NO_FATAL_FAILURE(PressRow(@"What to bring"));
  ASSERT_NO_FATAL_FAILURE(ScrollTo(@"Passwords from a file"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"4-data"));
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Stay signed in"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Done"));
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Where it goes"));
  ASSERT_NO_FATAL_FAILURE(ScrollTo(@"One new space"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"5-destination"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Back"));
  ASSERT_NO_FATAL_FAILURE(ScrollTo(@"What to bring"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Back"));
  // Customize started from the summary, so Back ends there.
  ASSERT_TRUE(Shows(@"Customize"));
  EXPECT_TRUE(keychain_->asked().empty());
  EXPECT_TRUE(NewProfiles().empty());
}

IN_PROC_BROWSER_TEST_P(TangentImportControlsTest, FromChoiceToResult) {
  const bool approval = !Gecko(Source());
  NSString* const import =
      [@"Import " stringByAppendingString:base::SysUTF8ToNSString(Source())];
  ASSERT_NO_FATAL_FAILURE(ReachSummary());
  auto result = [&] {
    EXPECT_TRUE(base::test::RunUntil(
        [&] { return Find(panel_, @"Import another") != nil; }));
  };
  if (approval) {
    keychain_->Answer(errSecUserCanceled);
    ASSERT_NO_FATAL_FAILURE(Press(import));
    ASSERT_TRUE(Shows(@"Continue"));
    ASSERT_NO_FATAL_FAILURE(Shot(@"6-approval"));
    ASSERT_NO_FATAL_FAILURE(Press(@"Back"));
    ASSERT_TRUE(Shows(@"Customize"));
    EXPECT_TRUE(keychain_->asked().empty());
    ASSERT_NO_FATAL_FAILURE(Press(import));
    ASSERT_NO_FATAL_FAILURE(Press(@"Continue"));
    result();
    EXPECT_EQ(keychain_->asked().size(), 1u);
    ASSERT_NO_FATAL_FAILURE(ScrollTo(@"Try again"));
    ASSERT_NO_FATAL_FAILURE(Shot(@"7-denied"));

    // This time the prompt stays a while. The guide follows it.
    keychain_->Answer(noErr);
    keychain_->Hold();
    PromptWindow prompt;
    onboarding::KeychainPromptWatch::SetPromptOwnerForTesting(prompt.pid());
    ASSERT_NO_FATAL_FAILURE(PressRow(@"Try again"));
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return keychain_->asked().size() == 2u; }));
    if (!GetParam().narrow) {
      // The guide names the item that macOS is asking about.
      NSString* const title = base::SysUTF8ToNSString(
          base::StrCat({"Look for “", keychain_->asked().back(), "”"}));
      EXPECT_TRUE(
          base::test::RunUntil([&] { return Reads(panel_, title); }));
    }
    ASSERT_NO_FATAL_FAILURE(Shot(@"8-waiting"));
    const NSRect host = [panel_ convertRectToScreen:Host().frame];
    const int top = NSMaxY(NSScreen.screens.firstObject.frame) - NSMaxY(host);
    prompt.Place(gfx::Rect(NSMidX(host) - 217, top + 60, 434, 204));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return std::ranges::any_of(replies_, [](const DictValue& reply) {
        return Kind(reply) == "prompt_frame" && reply.FindList("frame");
      });
    }));
    ASSERT_NO_FATAL_FAILURE(Shot(@"9-guide"));
    keychain_->Release();
    result();
  } else {
    ASSERT_NO_FATAL_FAILURE(Press(import));
    result();
    EXPECT_TRUE(keychain_->asked().empty());
  }
  EXPECT_TRUE(control_test::Goes(panel_, @"Try again"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"a-result"));
  EXPECT_EQ(Reads(panel_, @"Helium doesn’t save passwords, so there are none "
                          @"to bring."),
            !SavesPasswords(Source()));
  EXPECT_EQ(TangentTestOpenPanel.shown, 0);

  std::vector<Profile*> profiles = NewProfiles();
  EXPECT_EQ(profiles.size(), Several() ? 2u : 0u);
  if (profiles.empty())
    profiles.push_back(this->browser()->GetProfile());
  for (Profile* profile : profiles) {
    EXPECT_NE(Saved(profile), "");
    EXPECT_EQ(Passwords(profile) != "", SavesPasswords(Source()));
    EXPECT_NE(Cookies(profile), "");
  }
  // On to the next browser, and out of the import.
  ASSERT_NO_FATAL_FAILURE(Press(@"Import another"));
  ASSERT_NO_FATAL_FAILURE(ScrollTo(@"Vivaldi"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"b-browsers-after"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Continue"));
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return Find(panel_, @"Vivaldi") == nil; }));
}

INSTANTIATE_TEST_SUITE_P(
    ,
    TangentImportControlsTest,
    testing::Values(Look{"Dia", false, false, false},
                    Look{"Dia", true, true, true},
                    Look{"Chrome", true, false, false},
                    Look{"Chrome", false, true, true},
                    Look{"Helium", true, false, false},
                    Look{"Helium", false, true, true},
                    Look{"Firefox", false, false, true},
                    Look{"Firefox", true, true, false}),
    [](const auto& info) {
      return base::StrCat({info.param.browser,
                           info.param.light ? "Light" : "Dark",
                           info.param.narrow ? "Narrow" : "Wide",
                           info.param.keyboard ? "Keys" : "Pointer"});
    });

// The import a person opens from Settings, in a Tangent that is in use.
NSString* const kRow = @"Import from Another Browser";
class TangentImportFromSettingsTest : public TangentImportControlsTest {
 protected:
  NSWindow* Window() {
    return view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }
  ChromeControl InWindow() {
    NSString* dir =
        NSProcessInfo.processInfo.environment[@"TANGENT_IMPORT_SHOTS"];
    return ChromeControl(
        view_,
        dir.length ? [NSString stringWithFormat:@"%@/settings-%s-%s", dir,
                                                GetParam().light ? "light"
                                                                 : "dark",
                                                GetParam().narrow ? "narrow"
                                                                  : "wide"]
                   : nil);
  }
  // Brings the row into view, the way a person does.
  void ScrollToRow(TangentBrowserView* view, NSWindow* window) {
    auto* host = gpui_bridge_internal::HostViewFor(view->gpui_handle());
    const NSRect frame = window.frame;
    for (int i = 0; i < 80; ++i) {
      id row = Find(window, kRow);
      if (row && NSMinY([row accessibilityFrame]) > NSMinY(frame) + 40)
        return;
      const NSPoint at = NSMakePoint(NSMaxX(frame) - NSWidth(frame) / 4,
                                     NSMidY(frame));
      CGEventRef wheel = CGEventCreateScrollWheelEvent(
          nullptr, kCGScrollEventUnitPixel, 1, -30);
      const NSPoint inside = [window convertPointFromScreen:at];
      CGEventSetLocation(
          wheel,
          CGPointMake(inside.x,
                      NSMaxY(NSScreen.screens.firstObject.frame) - inside.y));
      [host scrollWheel:[NSEvent eventWithCGEvent:wheel]];
      CFRelease(wheel);
      Frames(60);
    }
    ADD_FAILURE() << "the row never came into view";
  }
  // A space with two tabs, a link and a favorite, and Settings in front.
  void UseTangent() {
    Profile* here = browser()->GetProfile();
    auto* bridge = TangentSavedTabBridge::GetForProfile(here);
    ASSERT_TRUE(base::test::RunUntil([&] { return bridge->ready(); }));
    const auto space = base::Uuid::GenerateRandomV4();
    host_ = AddBoundSpace(space.AsLowercaseString());
    ASSERT_TRUE(host_);
    ASSERT_TRUE(bridge->ImportBookmarks(
        space, "Test space", u"My links",
        {{u"Mine", GURL("https://mine.test/")}}, {}));
    ASSERT_TRUE(
        bridge->ImportFavoriteTiles({{u"Fav", GURL("https://fav.test/")}}));
    AddTab(host_, true, GURL("about:blank#one"));
    AddTab(host_, true, GURL("about:blank#two"));
    const auto settings =
        AddTab(host_, true, GURL("about:blank#tangent-settings"));
    if (GetParam().light)
      service_->SetSpaceTheme(space.AsLowercaseString(), {}, 0, 1, 0);
    SelectSpace(space.AsLowercaseString());
    SelectTab(settings);
    settings_ = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(settings_);
    mine_ = Saved(here);
    Window().appearance = [NSAppearance
        appearanceNamed:GetParam().light ? NSAppearanceNameAqua
                                         : NSAppearanceNameDarkAqua];
    if (GetParam().narrow)
      view_->GetWidget()->SetSize(gfx::Size(100, 560));
    [Window() makeKeyWindow];
    Frames(600);
  }
  // From the row in Settings to the list of browsers.
  void OpenImport() {
    ASSERT_NO_FATAL_FAILURE(ScrollToRow(view_, Window()));
    Frames(400);
    if (GetParam().keyboard) {
      // The tab list and the sections come first, so it can take two rounds.
      ASSERT_TRUE(InWindow().TabTo(kRow, nil) || InWindow().TabTo(kRow, nil));
      InWindow().Key(ui::VKEY_RETURN);
    } else {
      // Coming back from an import leaves nothing lit, so no move away first.
      control_test::Target target{kRow, nil};
      target.hover_ms = 500;
      InWindow().Click(target);
    }
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Host().welcomePanel != nil; }));
    panel_ = Host().welcomePanel;
    EXPECT_NSEQ(panel_.title, kRow);
    panel_.appearance = Window().appearance;
    if (GetParam().narrow) {
      const NSRect all = panel_.contentView.bounds;
      Host().frame = NSMakeRect(NSMidX(all) - 240, NSMidY(all) - 180, 480, 360);
    }
    [panel_ makeKeyWindow];
    Frames(500);
    ASSERT_TRUE(Shows(@"Close import"));
    // Only the import: no sound, and nothing to skip.
    EXPECT_TRUE(control_test::Goes(panel_, @"Mute sound"));
    EXPECT_TRUE(control_test::Goes(panel_, @"Unmute sound"));
    EXPECT_TRUE(control_test::Goes(panel_, @"Start fresh"));
  }
  // The red button of the panel, pressed where it is on screen.
  void PressRedButton() {
    NSButton* red = nil;
    for (NSView* view in panel_.contentView.subviews) {
      if ([view isKindOfClass:NSButton.class] &&
          (!red || NSMinX(view.frame) < NSMinX(red.frame)))
        red = static_cast<NSButton*>(view);
    }
    ASSERT_TRUE(red);
    EXPECT_TRUE(red.enabled);
    const NSPoint at = [red convertPoint:NSMakePoint(NSMidX(red.bounds),
                                                     NSMidY(red.bounds))
                                  toView:nil];
    ASSERT_EQ([panel_.contentView hitTest:at], red);
    auto mouse = [&](NSEventType type) {
      return [NSEvent
          mouseEventWithType:type
                    location:at
               modifierFlags:0
                   timestamp:NSProcessInfo.processInfo.systemUptime
                windowNumber:panel_.windowNumber
                     context:nil
                 eventNumber:1
                  clickCount:1
                    pressure:1];
    };
    // The button waits for the release inside the press.
    [NSApp postEvent:mouse(NSEventTypeLeftMouseUp) atStart:NO];
    [NSApp sendEvent:mouse(NSEventTypeLeftMouseDown)];
  }
  // From the File menu.
  void ChooseCloseWindow() {
    NSMenuItem* item = [[NSMenuItem alloc] initWithTitle:@"Close Window"
                                                  action:@selector(performClose:)
                                           keyEquivalent:@""];
    EXPECT_TRUE([panel_ validateMenuItem:item]);
    EXPECT_TRUE([NSApp sendAction:item.action to:panel_ from:item]);
  }
  // The same window with Settings where it was.
  void ExpectSettings() {
    ASSERT_TRUE(
        base::test::RunUntil([&] { return Host().welcomePanel == nil; }));
    EXPECT_FALSE(panel_.visible);
    panel_ = nil;
    Frames(500);
    EXPECT_TRUE(Window().visible);
    EXPECT_EQ(Host().window, Window());
    EXPECT_EQ(view_->EffectiveActiveWebContents(), settings_);
    EXPECT_EQ(host_->tab_strip_model()->count(), 3);
    [Window() makeKeyWindow];
    Frames(300);
    // With the row in sight, and the keyboard on it if it was used.
    id row = control_test::Await(Window(), kRow);
    ASSERT_TRUE(row);
    EXPECT_GT(NSMinY([row accessibilityFrame]), NSMinY(Window().frame));
    EXPECT_TRUE(base::test::RunUntil([&] {
      return bool([Find(Window(), kRow) isAccessibilityFocused]) ==
             GetParam().keyboard;
    }));
    EXPECT_EQ(FirstSetup(), setup_);
  }
  void SetUpOnMainThread() override {
    TangentImportControlsTest::SetUpOnMainThread();
    setup_ = FirstSetup();
  }
  void TearDownOnMainThread() override {
    settings_ = nullptr;
    host_ = nullptr;
    TangentImportControlsTest::TearDownOnMainThread();
  }

  // What says whether first setup happened.
  static std::pair<bool, bool> FirstSetup() {
    const auto* state = g_browser_process->local_state();
    return {state->GetBoolean(kOnboardingCompletedPref),
            state->GetBoolean(kOnboardingSkippedPref)};
  }
  std::pair<bool, bool> setup_;
  raw_ptr<Browser> host_ = nullptr;
  raw_ptr<content::WebContents> settings_ = nullptr;
  std::string mine_;
};

IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, IntoATangentInUse) {
  MakeProfile("Helium");
  Profile* here = browser()->GetProfile();
  SetCookie(here, ".shop.test", "sid", "mine");
  ASSERT_NO_FATAL_FAILURE(UseTangent());
  ASSERT_NO_FATAL_FAILURE(ScrollToRow(view_, Window()));
  InWindow().Save(@"row");
  ASSERT_NO_FATAL_FAILURE(OpenImport());
  ASSERT_NO_FATAL_FAILURE(Shot(@"opened-from-settings"));
  EXPECT_FALSE(Window().visible);
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Helium"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Import Helium"));
  EXPECT_TRUE(keychain_->asked().empty());
  ASSERT_NO_FATAL_FAILURE(Press(@"Continue"));
  ASSERT_TRUE(Shows(@"Done"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"result-from-settings"));
  EXPECT_TRUE(Reads(
      panel_, @"1 site you already use in Tangent kept its sign-in there."));
  EXPECT_TRUE(control_test::Goes(panel_, @"Try again"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Done"));
  ASSERT_NO_FATAL_FAILURE(ExpectSettings());

  const std::string both = Saved(here);
  EXPECT_NE(both.find("  My links/\n    Mine https://mine.test/\n"),
            std::string::npos);
  EXPECT_NE(both.find("Favorites\n  Fav https://fav.test/\n"),
            std::string::npos);
  EXPECT_NE(both.find(Untitled("Helium")), std::string::npos) << both;
  EXPECT_EQ(Cookies(here), ".shop.test sid=mine\n");
  EXPECT_TRUE(NewProfiles().empty());

  // Once more: said before Import, and nothing doubles.
  ASSERT_NO_FATAL_FAILURE(OpenImport());
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Helium"));
  ASSERT_TRUE(Shows(@"Import Helium"));
  ASSERT_NO_FATAL_FAILURE(Shot(@"imported-before"));
  EXPECT_TRUE(Reads(
      panel_, [NSString stringWithFormat:
                            @"You’ve imported Helium into “%@” before. Only new "
                            @"links are added, but ones you deleted since come "
                            @"back.",
                            base::SysUTF16ToNSString(
                                g_browser_process->profile_manager()
                                    ->GetProfileAttributesStorage()
                                    .GetProfileAttributesWithPath(
                                        here->GetPath())
                                    ->GetName())]));
  ASSERT_NO_FATAL_FAILURE(Press(@"Close import"));
  ASSERT_NO_FATAL_FAILURE(ExpectSettings());
  EXPECT_EQ(Saved(here), both);
}

IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, LeavingChangesNothing) {
  MakeProfile("Helium");
  ASSERT_NO_FATAL_FAILURE(UseTangent());
  for (NSString* way in
       @[ @"Escape", @"Back", @"Red button", @"Command-W", @"Close Window" ]) {
    SCOPED_TRACE(base::SysNSStringToUTF8(way));
    ASSERT_NO_FATAL_FAILURE(OpenImport());
    ASSERT_NO_FATAL_FAILURE(ScrollTo(@"Helium"));
    if ([way isEqual:@"Escape"])
      Driver().Key(ui::VKEY_ESCAPE);
    else if ([way isEqual:@"Back"])
      ASSERT_NO_FATAL_FAILURE(Press(@"Back"));
    else if ([way isEqual:@"Red button"])
      ASSERT_NO_FATAL_FAILURE(PressRedButton());
    else if ([way isEqual:@"Command-W"])
      control_test::CommandW(panel_);
    else
      ASSERT_NO_FATAL_FAILURE(ChooseCloseWindow());
    ASSERT_NO_FATAL_FAILURE(ExpectSettings());
  }
  EXPECT_EQ(Saved(browser()->GetProfile()), mine_);
  EXPECT_TRUE(keychain_->asked().empty());
  EXPECT_TRUE(NewProfiles().empty());
}

IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, StoppedWhileImporting) {
  MakeProfile("Helium");
  ASSERT_NO_FATAL_FAILURE(UseTangent());
  ASSERT_NO_FATAL_FAILURE(OpenImport());
  keychain_->Hold();
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Helium"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Import Helium"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Continue"));
  ASSERT_TRUE(
      base::test::RunUntil([&] { return keychain_->asked().size() == 1u; }));
  // Escape closes what is open, and this would stop something.
  Driver().Key(ui::VKEY_ESCAPE);
  Frames(300);
  ASSERT_TRUE(Host().welcomePanel);
  EXPECT_TRUE(control_test::Goes(panel_, @"Close import"));
  ASSERT_NO_FATAL_FAILURE(PressRedButton());
  ASSERT_NO_FATAL_FAILURE(ExpectSettings());
  keychain_->Release();
  base::ThreadPoolInstance::Get()->FlushForTesting();
  Frames(300);
  EXPECT_EQ(Saved(browser()->GetProfile()), mine_);
  EXPECT_EQ(Cookies(browser()->GetProfile()), "");
  EXPECT_TRUE(NewProfiles().empty());
}

IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, WhileAnotherImports) {
  MakeProfile("Helium");
  TangentBrowserView* other = AddViewport();
  ASSERT_NO_FATAL_FAILURE(UseTangent());
  other->OnGpuiEvent(R"({"type":"onboarding_presented","import_only":true})");
  auto ask = [&](DictValue request) {
    replies_.clear();
    TellWindow(other, std::move(request));
    return Answer();
  };
  ask(DictValue().Set("action", "discover"));
  ask(DictValue().Set("action", "preview").Set("source", 0));
  ASSERT_NO_FATAL_FAILURE(OpenImport());
  ASSERT_NO_FATAL_FAILURE(PressRow(@"Helium"));
  ASSERT_TRUE(Shows(@"Import Helium"));
  keychain_->Hold();
  TellWindow(other, DictValue()
                        .Set("action", "commit")
                        .Set("source", 0)
                        .Set("profile", profile_key_)
                        .Set("space", "split")
                        .Set("groups", ListValue().Append(0))
                        .Set("sessions", true)
                        .Set("fresh", true));
  NSString* const busy = @"Another Tangent window is importing. You can import "
                         @"here when it’s done.";
  ASSERT_TRUE(base::test::RunUntil([&] { return Reads(panel_, busy); }));
  ASSERT_NO_FATAL_FAILURE(Shot(@"another-imports"));
  EXPECT_FALSE([Find(panel_, @"Import Helium") isAccessibilityEnabled]);
  control_test::Target target{@"Import Helium", nil,
                              control_test::Feedback::kDisabled};
  Driver().Click(target);
  EXPECT_FALSE(Reads(panel_, @"Continue"));
  EXPECT_EQ(keychain_->asked().size(), 1u);
  keychain_->Release();
  // Usable by itself when the other is done.
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !Reads(panel_, busy) &&
           [Find(panel_, @"Import Helium") isAccessibilityEnabled];
  }));
  ASSERT_NO_FATAL_FAILURE(Press(@"Import Helium"));
  ASSERT_NO_FATAL_FAILURE(Press(@"Continue"));
  ASSERT_TRUE(Shows(@"Done"));
  EXPECT_NE(Saved(browser()->GetProfile()).find(mine_.substr(0, 20)),
            std::string::npos);
  EXPECT_TRUE(NewProfiles().empty());
  ASSERT_NO_FATAL_FAILURE(Press(@"Done"));
  ASSERT_NO_FATAL_FAILURE(ExpectSettings());
}

// The panel's Command-W is only the panel's.
IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, CommandWElsewhere) {
  ASSERT_NO_FATAL_FAILURE(UseTangent());
  auto tabs = [&] { return host_->tab_strip_model()->count(); };
  ASSERT_EQ(tabs(), 3);
  // Under a sheet the tabs stay.
  NSWindow* sheet =
      [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 200, 100)
                                 styleMask:NSWindowStyleMaskTitled
                                   backing:NSBackingStoreBuffered
                                     defer:NO];
  sheet.releasedWhenClosed = NO;
  [Window() beginSheet:sheet completionHandler:nil];
  [sheet makeKeyWindow];
  Frames(300);
  control_test::CommandW(sheet);
  Frames(500);
  EXPECT_EQ(tabs(), 3);
  [Window() endSheet:sheet];
  [sheet orderOut:nil];
  [Window() makeKeyWindow];
  Frames(500);
  // Settings is a tab, and closes like the one after it.
  settings_ = nullptr;
  control_test::CommandW(Window());
  ASSERT_TRUE(base::test::RunUntil([&] { return tabs() == 2; }));
  Frames(500);
  control_test::CommandW(Window());
  ASSERT_TRUE(base::test::RunUntil([&] { return tabs() == 1; }));
  EXPECT_TRUE(Window().visible);
}

// A private window has nowhere to put it.
IN_PROC_BROWSER_TEST_P(TangentImportFromSettingsTest, NotInAPrivateWindow) {
  ::Browser* secret =
      BrowserForInterface(CreateIncognitoBrowser(browser()->GetProfile()));
  auto* view = views::AsViewClass<TangentBrowserView>(
      BrowserView::GetBrowserViewForBrowser(secret));
  ASSERT_TRUE(view);
  view->InitializeWorkspaceViewportForTesting();
  base::RunLoop().RunUntilIdle();
  const auto tab =
      AddTab(secret, true, GURL("about:blank#tangent-settings"));
  base::test::TestFuture<TabSelectionOutcome> selected;
  service_->SelectTab(
      view->viewport_id(),
      workspace::TabTarget{
          ProfileKey(ProfileRuntimeKey(secret->GetProfile())), TabId(tab)},
      selected.GetCallback());
  ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
  NSWindow* window = view->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  if (GetParam().narrow)
    view->GetWidget()->SetSize(gfx::Size(100, 560));
  [window makeKeyWindow];
  Frames(600);
  ASSERT_NO_FATAL_FAILURE(ScrollToRow(view, window));
  Frames(400);
  EXPECT_FALSE([Find(window, kRow) isAccessibilityEnabled]);
  control_test::Target target{kRow, nil, control_test::Feedback::kDisabled};
  ChromeControl(view, nil).Click(target);
  Frames(300);
  EXPECT_FALSE(gpui_bridge_internal::HostViewFor(view->gpui_handle())
                   .welcomePanel);
}

INSTANTIATE_TEST_SUITE_P(
    ,
    TangentImportFromSettingsTest,
    testing::Values(Look{"Helium", true, false, false},
                    Look{"Helium", false, true, true},
                    Look{"Helium", false, false, false}),
    [](const auto& info) {
      return base::StrCat({info.param.light ? "Light" : "Dark",
                           info.param.narrow ? "Narrow" : "Wide",
                           info.param.keyboard ? "Keys" : "Pointer"});
    });
}  // namespace
}  // namespace tangent::presentation_test
