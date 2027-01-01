// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
//
// Two browsers that share an account, each a process of its own with a profile
// directory of its own. scripts/test-sync-devices.py starts both for every
// round and keeps their directories in between, so each round is a restart.
//
// People's own way through it: the account sheet is filled in and its buttons
// are pressed, the coordinator's own timer moves the data, and what arrived is
// read from Chromium's stores, never from what sync says about them.

#import <Security/Security.h>

#include "tangent/browser/test/chrome_control_test.h"

#include <algorithm>
#include <cmath>
#include <functional>
#include <set>

#include "base/files/file_enumerator.h"
#include "base/process/process.h"
#include "base/strings/string_split.h"
#include "base/strings/string_util.h"
#include "base/task/single_thread_task_runner.h"
#include "base/test/bind.h"
#include "base/threading/platform_thread.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "base/uuid.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/first_run/upgrade_util.h"
#include "chrome/browser/browsing_data/chrome_browsing_data_remover_constants.h"
#include "chrome/browser/history/history_service_factory.h"
#include "content/public/test/browsing_data_remover_test_util.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_factory.h"
#include "chrome/browser/spellchecker/spellcheck_service.h"
#include "chrome/browser/sync/local_or_syncable_bookmark_sync_service_factory.h"
#include "chrome/browser/themes/theme_service.h"
#include "chrome/browser/themes/theme_service_factory.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_entry.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/autofill_features.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/autofill/core/common/form_field_data.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_service_observer.h"
#include "components/password_manager/core/browser/password_store/password_store_consumer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/policy/core/browser/browser_policy_connector.h"
#include "components/policy/core/common/mock_configuration_policy_provider.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "components/sync/base/pref_names.h"
#include "components/sync/model/data_type_local_change_processor.h"
#include "components/sync/protocol/bookmark_model_metadata.pb.h"
#include "components/sync_bookmarks/bookmark_sync_service.h"
#include "components/webdata/common/web_data_results.h"
#include "extensions/browser/api/storage/storage_area_namespace.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/pending_extension_manager.h"
#include "extensions/browser/permissions/permissions_updater.h"
#include "extensions/browser/uninstall_reason.h"
#include "extensions/common/extension_urls.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/archive/tab_archiver.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/sync/data_removal_mac.h"
#include "tangent/browser/sync/payment_recorder.h"
#include "content/public/browser/storage_partition.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_options.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/sync/store_sync.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/test/sheet_test_util.h"
#include "tangent/browser/test/sync_web_store.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"
#include "third_party/blink/public/common/page/page_zoom.h"

namespace tangent::presentation_test {
namespace {

using bookmarks::BookmarkNode;
constexpr auto kOther = bookmarks::metrics::BookmarkEditSource::kOther;
constexpr char kSchool[] = "5a000000-0000-4000-8000-000000000001";
constexpr char kOffice[] = "5a000000-0000-4000-8000-000000000002";
constexpr char kWork[] = "5a000000-0000-4000-8000-000000000003";
constexpr char kKept[] = "https://kept.test/";
// IDs derived from the two synthetic manifest keys in InstallExtension.
constexpr char kExtension[] = "bjoelncniaglondmdgepnienalpccakp";
constexpr char kRemovedExtension[] = "obphjhfimmecogpogadhjebcafnbplmd";
constexpr char kPassword[] = "a long synthetic test passphrase";
constexpr char kNewPassword[] = "another long synthetic passphrase";
NSString* const kRemote = @"This Mac was signed out.";

std::u16string Wide(const std::string& text) {
  return base::UTF8ToUTF16(text);
}
std::string Narrow(std::u16string_view text) {
  return base::UTF16ToUTF8(text);
}
base::Uuid Id(const std::string& text) {
  return base::Uuid::ParseLowercase(text);
}

// Something that both devices can have. Every kind takes the same way: "one"
// on one device, changed to "two" on the other one, removed on the first.
struct Kind {
  std::string name;
  std::function<void(const std::string&)> put;
  std::function<std::string()> get;  // empty: it isn't there
  std::function<void()> remove;      // unset: it can't be removed
  int patience = 45;
};

// A website that one signs in to with a form, and out of with a link.
std::unique_ptr<net::test_server::HttpResponse> Site(
    const net::test_server::HttpRequest& request) {
  auto response = std::make_unique<net::test_server::BasicHttpResponse>();
  response->set_content_type("text/html");
  const std::string path(request.GetURL().path());
  if (path == "/guide") {
    response->set_content("<title>Trail guide</title><p>Guide</p>");
  } else if (path == "/login") {
    response->set_content(
        "<form method=post action=/in><input name=user autocomplete=username>"
        "<input name=secret type=password><button>Sign in</button></form>");
  } else if (path == "/in") {
    const auto user = request.content.substr(0, request.content.find('&'));
    response->set_code(static_cast<net::HttpStatusCode>(303));
    response->AddCustomHeader("Location", "/home");
    response->AddCustomHeader(
        "Set-Cookie", "sid=" + user.substr(user.find('=') + 1) +
                          "; Secure; HttpOnly; Path=/; Max-Age=864000");
  } else if (path == "/out") {
    response->AddCustomHeader("Set-Cookie",
                              "sid=; Secure; HttpOnly; Path=/; Max-Age=0");
    response->set_content("<p>You signed out.</p>");
  } else if (path == "/home") {
    // Chromium ignores pages without any content, also after a sign-in.
    response->set_content("<p>Welcome.</p>");
  } else {
    return nullptr;
  }
  return response;
}

class Logins final : public password_manager::PasswordStoreConsumer {
 public:
  std::vector<password_manager::StoredCredential> Read(Profile* profile) {
    base::RunLoop loop;
    done_ = loop.QuitClosure();
    Store(profile)->GetAllLogins(weak_.GetWeakPtr());
    loop.Run();
    return std::move(rows_);
  }
  static scoped_refptr<password_manager::PasswordStoreInterface> Store(
      Profile* profile) {
    return ProfilePasswordStoreFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }

 private:
  void OnGetPasswordStoreResultsOrErrorFrom(
      password_manager::PasswordStoreInterface*,
      base::expected<std::vector<password_manager::StoredCredential>,
                     password_manager::PasswordStoreBackendError> result)
      override {
    EXPECT_TRUE(result.has_value())
        << "Could not read the profile password store";
    rows_ = result.has_value()
                ? std::move(*result)
                : std::vector<password_manager::StoredCredential>();
    std::move(done_).Run();
  }
  std::vector<password_manager::StoredCredential> rows_;
  base::OnceClosure done_;
  base::WeakPtrFactory<Logins> weak_{this};
};

// A notification wakes the reader. Only the store's reply proves a change.
// Observe before the first read and also catch changes during that read.
class LoginChanges final
    : public password_manager::PasswordStoreInterface::Observer {
 public:
  explicit LoginChanges(Profile* profile) : store_(Logins::Store(profile)) {
    store_->AddObserver(this);
  }
  ~LoginChanges() override { store_->RemoveObserver(this); }

  bool Wait(const std::function<bool()>& matches, base::TimeDelta limit) {
    const auto end = base::TimeTicks::Now() + limit;
    do {
      changed_ = false;
      if (matches())
        return true;
      if (!changed_ && base::TimeTicks::Now() < end) {
        base::RunLoop loop;
        base::OneShotTimer timeout;
        wake_ = loop.QuitClosure();
        timeout.Start(FROM_HERE, end - base::TimeTicks::Now(), wake_);
        loop.Run();
        wake_.Reset();
      }
    } while (base::TimeTicks::Now() < end);
    return false;
  }

 private:
  void Changed() {
    changed_ = true;
    if (wake_)
      wake_.Run();
  }
  void OnLoginsChanged(
      password_manager::PasswordStoreInterface*,
      const password_manager::PasswordStoreChangeList&) override {
    Changed();
  }
  void OnLoginsRetained(
      password_manager::PasswordStoreInterface*,
      const std::vector<password_manager::StoredCredential>&) override {
    Changed();
  }

  scoped_refptr<password_manager::PasswordStoreInterface> store_;
  bool changed_ = false;
  base::RepeatingClosure wake_;
};

}  // namespace

class TangentSyncDevicesTest : public TangentWorkspacePresentationTest {
 protected:
  // Removing the data starts Tangent again, which the script does here. A
  // request from the last start can do that before the test begins.
  TangentSyncDevicesTest() {
    upgrade_util::SetRelaunchChromeBrowserCallbackForTesting(
        base::BindRepeating([](const base::CommandLine&) {
          const auto* command = base::CommandLine::ForCurrentProcess();
          return base::WriteFile(
              command->GetSwitchValuePath("tangent-sync-test-dir")
                  .AppendASCII(
                      "restarting." +
                      command->GetSwitchValueASCII("tangent-sync-role")),
              "");
        }));
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    const auto* command = base::CommandLine::ForCurrentProcess();
    root_ = command->GetSwitchValuePath("tangent-sync-test-dir");
    role_ = command->GetSwitchValueASCII("tangent-sync-role");
    email_ = base::SysUTF8ToNSString(
        command->GetSwitchValueASCII("tangent-sync-email"));
    ASSERT_TRUE(root_.IsAbsolute() && (role_ == "a" || role_ == "b"));
    host_resolver()->AddRule("*", "127.0.0.1");
    embedded_https_test_server().RegisterRequestHandler(
        base::BindRepeating(&Site));
    embedded_https_test_server().SetCertHostnames({"a.test"});
    ASSERT_TRUE(embedded_https_test_server().Start());
    home_ = browser()->GetProfile();
    ASSERT_TRUE(Until([&] { return Loaded(home_); }));
  }

  bool a() const { return role_ == "a"; }

  // ---- Time, and the other device ----

  static void Pause(base::TimeDelta time = base::Milliseconds(150)) {
    base::RunLoop loop;
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE, loop.QuitClosure(), time);
    loop.Run();
  }

  static bool Until(const std::function<bool()>& is, int seconds = 45) {
    const auto end = base::TimeTicks::Now() + base::Seconds(seconds);
    while (true) {
      @autoreleasepool {
        if (is())
          return true;
      }
      if (base::TimeTicks::Now() > end)
        return false;
      Pause();
    }
  }

  static std::optional<std::string> File(const base::FilePath& path) {
    base::ScopedAllowBlockingForTesting allow;
    return ReadOptionalFile(path);
  }

  void Write(const std::string& name, const std::string& text) {
    base::ScopedAllowBlockingForTesting allow;
    const auto path = root_.AppendASCII(name);
    // The other one must never read half of it.
    const auto part = path.AddExtensionASCII("part");
    ASSERT_TRUE(base::WriteFile(part, text) && base::Move(part, path));
  }

  // Both devices get here before either of them goes on.
  void Meet(const std::string& name, const std::string& text = "") {
    printf("SYNC %s %s\n", role_.c_str(), name.c_str());
    fflush(stdout);
    Write(name + "." + role_, text);
    ASSERT_TRUE(Until([&] { return Theirs(name).has_value(); }, 400))
        << "The other device never got to " << name;
  }
  std::optional<std::string> Theirs(const std::string& name) {
    return File(root_.AppendASCII(name + (a() ? ".b" : ".a")));
  }

  // The script reads the emails and can take the server away.
  std::string Ask(const std::string& what) {
    const auto name = "ask." + base::NumberToString(++asked_) + "." + role_;
    Write(name, what);
    std::optional<std::string> answer;
    EXPECT_TRUE(Until(
        [&] {
          answer = File(root_.AppendASCII(name + ".answer"));
          return answer.has_value();
        },
        150))
        << what;
    return answer.value_or("");
  }

  // ---- The account sheet ----

  NSWindow* Owner() {
    return view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  }
  NSWindow* Sheet() { return Owner().attachedSheet; }
  void Open() {
    view_->OnGpuiEvent(
        R"({"type":"browser_setting_action","key":"tangent_account","value":""})");
    ASSERT_TRUE(Until([&] { return Sheet() != nil; }));
    account_ = [Sheet() valueForKey:@"actions"];
  }
  void Close() {
    [Sheet() cancelOperation:nil];
    ASSERT_TRUE(Until([&] { return Sheet() == nil; }));
  }
  // What it says, its lists included.
  static void AddText(NSView* view, NSMutableString* all) {
    if ([view isKindOfClass:NSButton.class])
      return;
    if ([view isKindOfClass:NSTextField.class])
      [all appendFormat:@"%@\n", static_cast<NSTextField*>(view).stringValue];
    if ([view isKindOfClass:NSTextView.class])
      [all appendFormat:@"%@\n", static_cast<NSTextView*>(view).string];
    for (NSView* child in view.subviews)
      AddText(child, all);
  }
  std::string SheetText() {
    NSMutableString* all = [NSMutableString string];
    AddText(Sheet().contentView, all);
    return base::SysNSStringToUTF8(all);
  }
  void Shows(NSString* title, int seconds = 60) {
    ASSERT_TRUE(Until([&] { return [Sheet().title isEqual:title]; }, seconds))
        << "Instead of " << base::SysNSStringToUTF8(title) << " it says "
        << SheetText();
  }
  void Fill(NSString* field, const std::string& text) {
    NSTextField* box = [Sheet() valueForKey:field];
    ASSERT_TRUE(box);
    box.stringValue = base::SysUTF8ToNSString(text);
  }
  void Press(NSButton* button) {
    ASSERT_TRUE(button && button.enabled) << SheetText();
    [button sendAction:button.action to:button.target];
  }
  void Next() { Press([Sheet() valueForKey:@"primary"]); }
  void Click(NSString* title) {
    ASSERT_TRUE(Until(
        [&] { return ButtonTitled(Sheet().contentView, title) != nil; }, 60))
        << base::SysNSStringToUTF8(title) << " isn't in " << SheetText();
    Press(ButtonTitled(Sheet().contentView, title));
  }
  NSString* Says() { return [account_ valueForKey:@"status"]; }
  void Connected(int seconds = 60) {
    EXPECT_TRUE(
        Until([&] { return [Says() isEqual:@"Connected"]; }, seconds))
        << base::SysNSStringToUTF8(Says());
  }

  // Returns the recovery key.
  std::string SignUp() {
    Open();
    Fill(@"first", base::SysNSStringToUTF8(email_));
    Next();
    Shows(@"Check your email");
    Fill(@"first", Ask("code"));
    Next();
    Shows(@"Create a password");
    Fill(@"first", kPassword);
    Fill(@"confirm", kPassword);
    Next();
    Shows(@"Save your recovery key", 90);
    const std::string key = base::SysNSStringToUTF8(
        static_cast<NSTextField*>([Sheet() valueForKey:@"key"]).stringValue);
    EXPECT_FALSE(key.empty()) << SheetText();
    Close();
    Connected();
    return key;
  }

  void SignIn(const std::string& password) {
    Open();
    Fill(@"first", base::SysNSStringToUTF8(email_));
    Press([Sheet() valueForKey:@"back"]);
    Shows(@"Sign in");
    Fill(@"first", password);
    Next();
    // Signing back in on a known device can go straight to the account.
    ASSERT_TRUE(Until(
        [&] {
          return [Sheet().title isEqual:@"Check your email"] ||
                 [Sheet().title isEqual:@"Tangent Sync"];
        },
        90))
        << SheetText();
    if ([Sheet().title isEqual:@"Check your email"]) {
      Fill(@"first", Ask("code"));
      Next();
      Shows(@"Tangent Sync", 90);
    }
    Close();
    Connected(90);
  }

  void Recover(const std::string& key, const std::string& password) {
    Open();
    Fill(@"first", base::SysNSStringToUTF8(email_));
    Press([Sheet() valueForKey:@"back"]);
    Shows(@"Sign in");
    Click(@"Forgot password?");
    Shows(@"Check your email");
    Fill(@"first", Ask("code"));
    Next();
    Shows(@"Use your recovery key");
    Fill(@"first", key);
    Next();
    Shows(@"Reset password");
    Fill(@"first", password);
    Fill(@"confirm", password);
    Next();
    Shows(@"Tangent Sync", 120);
    Close();
    Connected(90);
  }

  // ---- Removing the data of this device ----

  static base::FilePath Folder() {
    return g_browser_process->profile_manager()->user_data_dir();
  }
  static data_removal::Request Removal() {
    base::ScopedAllowBlockingForTesting allow;
    return data_removal::Read(Folder());
  }

  // The files and folders that still tell what was here. Chromium encrypts
  // some of them, but not the history, names of logins or addresses.
  std::string Traces(const std::vector<std::string>& signs) {
    base::ScopedAllowBlockingForTesting allow;
    std::string found;
    base::FileEnumerator all(
        Folder(), true,
        base::FileEnumerator::FILES | base::FileEnumerator::DIRECTORIES);
    for (auto path = all.Next(); !path.empty(); path = all.Next()) {
      std::string text;
      if (!all.GetInfo().IsDirectory())
        base::ReadFileToString(path, &text);
      for (const auto& sign : signs) {
        if (path.value().find(sign) != std::string::npos ||
            text.find(sign) != std::string::npos)
          found += sign + " is in " + path.value() + "\n";
      }
    }
    return found;
  }
  std::vector<std::string> Signs() {
    auto signs = base::SplitString(
        File(root_.AppendASCII("signs")).value_or(""), "\n",
        base::KEEP_WHITESPACE, base::SPLIT_WANT_NONEMPTY);
    EXPECT_EQ(signs.size(), 4u);
    return signs;
  }

  // Where a device outside the lab would keep its session.
  static NSDictionary* KeychainItem(const base::FilePath& folder) {
    return @{
      (__bridge id)kSecClass : (__bridge id)kSecClassGenericPassword,
      (__bridge id)kSecAttrService : @"Tangent removal test",
      (__bridge id)kSecAttrAccount : base::SysUTF8ToNSString(folder.value()),
      (__bridge id)kSecAttrSynchronizable : @NO,
    };
  }

  // A button of one device in the list.
  static NSButton* ButtonOf(NSView* view, NSString* device, NSString* ending) {
    if ([view isKindOfClass:NSButton.class] &&
        [view.identifier isEqual:device] &&
        [static_cast<NSButton*>(view).title hasSuffix:ending])
      return static_cast<NSButton*>(view);
    for (NSView* child in view.subviews) {
      if (NSButton* found = ButtonOf(child, device, ending))
        return found;
    }
    return nil;
  }
  // Opens the list of devices, with this one in it.
  NSArray<NSDictionary*>* ListDevices() {
    Open();
    Click(@"Devices and open tabs");
    EXPECT_TRUE(Until([&] {
      return [Sheet().title isEqual:@"Devices"] &&
             SheetText().find("This Mac") != std::string::npos;
    })) << SheetText();
    return [Sheet() valueForKey:@"devices"];
  }

  // How many devices the account has.
  size_t Devices() {
    const size_t count = ListDevices().count;
    Close();
    return count;
  }
  // Each restart in the lab signs in as a new device and leaves the old one, so
  // only the difference counts. `before` is with the other one signed in.
  void OtherIsGone(size_t before) {
    ASSERT_TRUE(Until(
        [&] { return File(root_.AppendASCII("restarting.a")).has_value(); },
        120));
    EXPECT_GT(before, 1u);
    EXPECT_EQ(Devices(), before - 1);
  }

  // Up to the last question. `unsent` is what that page says about changes that
  // the account doesn't have.
  void AskToRemove(const std::string& unsent) {
    Open();
    Click(@"Sign out of this Mac");
    Click(@"Remove data from this Mac…");
    Shows(@"Permanently remove everything?");
    EXPECT_NE(SheetText().find("You can’t undo this."), std::string::npos);
    if (unsent.empty())
      EXPECT_EQ(SheetText().find("sent"), std::string::npos) << SheetText();
    else
      EXPECT_NE(SheetText().find(unsent), std::string::npos) << SheetText();
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
  }

  // ---- Chromium's stores ----

  static bool Loaded(Profile* profile) {
    auto* data =
        autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
    auto* words = SpellcheckServiceFactory::GetForContext(profile);
    auto* search = TemplateURLServiceFactory::GetForProfile(profile);
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    if (search && !search->loaded())
      search->Load();
    return Marks(profile)->loaded() && data && data->IsDataLoaded() && words &&
           words->GetCustomDictionary()->IsLoaded() && search &&
           search->loaded() && bridge && bridge->ready();
  }
  static bookmarks::BookmarkModel* Marks(Profile* profile) {
    return BookmarkModelFactory::GetForBrowserContext(profile);
  }
  static const BookmarkNode* Link(Profile* profile, const std::string& url) {
    const auto all = Marks(profile)->GetNodesByURL(GURL(url));
    return all.empty() ? nullptr : all.front().get();
  }
  static void AddLink(Profile* profile,
                      const std::string& url,
                      const std::string& title) {
    auto* bar = Marks(profile)->bookmark_bar_node();
    Marks(profile)->AddURL(bar, bar->children().size(), Wide(title),
                           GURL(url));
  }
  void Retitle(const std::string& url, const std::string& title) {
    auto* node = Link(home_, url);
    ASSERT_TRUE(node) << url << " isn't in\n" << Everything();
    Marks(home_)->SetTitle(node, Wide(title), kOther);
  }
  static void RemoveLink(Profile* profile, const std::string& url) {
    if (auto* node = Link(profile, url))
      Marks(profile)->Remove(node, kOther, FROM_HERE);
  }
  static std::string TitleOf(Profile* profile, const std::string& url) {
    auto* node = Link(profile, url);
    return node ? Narrow(node->GetTitle()) : "";
  }

  static password_manager::StoredCredential Login(const std::string& user,
                                                  const std::string& secret) {
    password_manager::StoredCredential login;
    login.url = GURL("https://login.test/in");
    login.signon_realm = "https://login.test/";
    login.username_value = Wide(user);
    login.password_value = password_manager::PasswordString(Wide(secret));
    login.date_created = base::Time::Now();
    return login;
  }
  static std::map<std::string, std::string> Passwords(Profile* profile) {
    std::map<std::string, std::string> all;
    Logins logins;
    for (const auto& login : logins.Read(profile)) {
      const auto user = Narrow(login.username_value);
      EXPECT_FALSE(all.contains(user)) << "Two passwords for " << user;
      all[user] = Narrow(login.password_value.value());
    }
    return all;
  }
  static void SetPassword(Profile* profile,
                          const std::string& user,
                          const std::string& secret) {
    base::test::TestFuture<void> done;
    auto store = Logins::Store(profile);
    if (Passwords(profile).contains(user))
      store->UpdateLogin(Login(user, secret), done.GetCallback());
    else
      store->AddLogin(Login(user, secret), done.GetCallback());
    EXPECT_TRUE(done.Wait());
  }
  static void RemovePassword(Profile* profile, const std::string& user) {
    Logins logins;
    for (const auto& login : logins.Read(profile)) {
      if (Narrow(login.username_value) == user)
        Logins::Store(profile)->RemoveLogin(FROM_HERE, login);
    }
  }

  // ---- Passwords on two devices ----

  using Secrets = std::map<std::string, std::string>;

  void ExpectLogins(Profile* profile,
                    const Secrets& expected,
                    int seconds = 30) {
    LoginChanges changes(profile);
    Secrets actual;
    if (!changes.Wait(
            [&] {
              actual = Passwords(profile);
              return actual == expected;
            },
            base::Seconds(seconds))) {
      EXPECT_EQ(actual, expected)
          << role_ << " " << base::SysNSStringToUTF8(Says());
    }
  }

  std::string DeviceId() {
    NSDictionary* record = [account_ valueForKey:@"record"];
    return base::SysNSStringToUTF8(record[@"device"][@"id"]);
  }

  void CheckWindow(const std::string& label,
                   const std::function<void()>& work) {
    auto start = base::TimeTicks::Now();
    auto last = start;
    base::TimeDelta longest;
    int samples = 0;
    auto probe = [&] {
      NSWindow* window = Owner();
      EXPECT_TRUE(window.visible);
      [window displayIfNeeded];
      const auto now = base::TimeTicks::Now();
      longest = std::max(longest, now - last);
      last = now;
      ++samples;
    };
    base::RepeatingTimer timer;
    timer.Start(FROM_HERE, base::Milliseconds(100),
                base::BindLambdaForTesting(probe));
    work();
    timer.Stop();
    probe();
    printf("SYNC %s %s in %.3f s, longest UI gap %.3f s (%d samples)\n",
           role_.c_str(), label.c_str(), (last - start).InSecondsF(),
           longest.InSecondsF(), samples);
    EXPECT_GT(samples, 1);
    EXPECT_LT(longest, base::Seconds(1));
  }

  void Measure(const std::string& label,
               bool writer,
               const std::function<void()>& write,
               const std::function<void()>& verify) {
    Meet("ready " + label);
    if (writer) {
      Write("start " + label + "." + role_,
            base::NumberToString(
                base::TimeTicks::Now().since_origin().InMicroseconds()));
      write();
    }
    verify();
    if (!writer) {
      auto end = base::TimeTicks::Now().since_origin();
      int64_t start = 0;
      ASSERT_TRUE(
          base::StringToInt64(Theirs("start " + label).value_or(""), &start));
      auto elapsed = end - base::Microseconds(start);
      printf("SYNC %s received %s in %.3f s\n", role_.c_str(), label.c_str(),
             elapsed.InSecondsF());
      EXPECT_GT(elapsed, base::TimeDelta());
      EXPECT_LE(elapsed, base::Seconds(5));
    }
    Meet("received " + label);
  }

  void WebRound(WebRows::Kind kind) {
    EXPECT_FALSE(base::FeatureList::IsEnabled(
        autofill::features::kAutofillLabelSensitiveAutocomplete));
    WebRows store(home_, kind);
    const bool forms = kind == WebRows::Kind::kForms;
    const auto* first = forms ? "first" : "Ada M. Lovelace";
    const auto* edited = forms ? "updated" : "Ada Lovelace";
    store.Seed(role_);
    // One use captured on both devices. Different timestamps would be
    // two uses, which Chromium correctly merges into an updated entry.
    int64_t used = (base::Time::Now() - base::Hours(1))
                       .InMillisecondsSinceUnixEpoch();
    Meet("shared use", base::NumberToString(used));
    if (!a())
      ASSERT_TRUE(base::StringToInt64(*Theirs("shared use"), &used));
    store.Seed("common", base::Time::FromMillisecondsSinceUnixEpoch(used));
    store.Seed("edit " + role_);
    ASSERT_EQ(store.Read().size(), 3u);
    WebRows::Rows expected{{"a", first},
                           {"b", first},
                           {"common", first},
                           {"edit a", first},
                           {"edit b", first}};
    JoinDevices(true);
    store.Expect(expected);
    ASSERT_FALSE(HasFailure());
    Meet("joined five");
    // An ordinary user preference hides suggestions, it does not turn off sync.
    home_->GetPrefs()->SetBoolean(autofill::prefs::kAutofillProfileEnabled,
                                  false);
    for (const auto& who : {std::string("a"), std::string("b")}) {
      const bool writer = who == role_;
      auto verify = [&] { store.Expect(expected); };
      expected["live"] = first;
      Measure(who + " add", writer, [&] { store.Add("live"); }, verify);
      expected["edit " + who] = edited;
      Measure(
          who + " change", writer, [&] { store.Change("edit " + who); },
          verify);
      expected.erase("live");
      Measure(who + " delete", writer, [&] { store.Remove("live"); }, verify);
    }
    if (a())
      ASSERT_EQ(Ask("offline"), "done");
    Meet("both offline");
    store.Add("offline " + role_);
    if (a()) {
      store.Change("a");
      store.Change("common", "Earlier Value");
      ASSERT_EQ(store.Read().at("a"), edited);
      Write("first edit.a", "");
    } else {
      ASSERT_TRUE(Until([&] { return Theirs("first edit").has_value(); }));
      store.Remove("a");
      store.Change("common", "Latest Value");
    }
    ASSERT_TRUE(store.Read().contains("offline " + role_));
    Meet("both wrote");
    if (a())
      ASSERT_EQ(Ask("online"), "done");
    Meet("back online");
    expected["offline a"] = expected["offline b"] = first;
    expected["common"] = forms ? edited : "Latest Value";
    // Autocomplete stores the last use to the second. Delete after the
    // use so both clocks order the offline edits the same way (5.3).
    expected.erase("a");
    store.Expect(expected, 45);
    ASSERT_FALSE(HasFailure());
    Meet("concurrent edits");
    if (a()) {
      base::test::TestFuture<ProfileResult> created;
      CreateProfileWithId(u"Work", kWork, created.GetCallback());
      ASSERT_TRUE(created.Get().has_value());
    }
    ASSERT_TRUE(Until(
        [&] { return ProfileWithId(kWork) && Loaded(ProfileWithId(kWork)); }));
    WebRows work(ProfileWithId(kWork), kind);
    if (a())
      work.Add("office");
    work.Expect({{"office", first}});
    EXPECT_EQ(store.Read(), expected);
    Meet("profiles separate");
    if (a()) {
      const auto device = DeviceId();
      Open();
      Click(@"Sign out of this Mac");
      ASSERT_EQ(Ask("watch"), "done");
      ASSERT_EQ(Ask("offline"), "done");
      store.Add("pending");
      ASSERT_TRUE(store.Read().contains("pending"));
      Click(@"Keep data on this Mac");
      ASSERT_EQ(Ask("online"), "done");
      ASSERT_TRUE(Until([&] {
        return SheetText().find("Signed out.") != std::string::npos;
      }));
      Close();
      EXPECT_EQ(Ask("silent " + device), "quiet");
    }
    Meet("signed out");
    if (!a())
      EXPECT_EQ(store.Read(), expected);
    Meet("unsent edit");
    if (a())
      SignIn(kPassword);
    expected["pending"] = first;
    store.Expect(expected);
    Meet("delivered on return");
    EXPECT_EQ(store.Read(), expected);
  }

  enum class WebStep { kQuit, kReturn, kSeed, kRestart, kEmpty };

  void WebRestart(WebRows::Kind kind, WebStep step) {
    WebRows store(home_, kind);
    const bool forms = kind == WebRows::Kind::kForms;
    WebRows::Rows before{{"kept", forms ? "first" : "Ada M. Lovelace"}};
    WebRows::Rows after{{"kept", forms ? "updated" : "Ada Lovelace"}};
    if (step == WebStep::kSeed) {
      if (a()) {
        store.Seed("kept");
        store.Change("kept");
        ASSERT_EQ(store.Read(), after);
      }
      JoinDevices(true);
      store.Expect(after);
      Meet("ready for restart");
      return;
    }
    if (step == WebStep::kQuit) {
      if (a())
        store.Seed("kept");
      JoinDevices(true);
      store.Expect(before);
      ASSERT_FALSE(HasFailure());
      Meet("both have original");
      if (a()) {
        ASSERT_EQ(Ask("watch"), "done");
        ASSERT_EQ(Ask("offline"), "done");
        store.Change("kept");
        ASSERT_EQ(store.Read(), after);
        Write("quitting.a", "");
        base::Process::TerminateCurrentProcessImmediately(0);
      }
      ASSERT_TRUE(Until([&] { return Theirs("quitting").has_value(); }));
      EXPECT_EQ(store.Read(), before);
      return;
    }
    if (step == WebStep::kEmpty && a())
      EXPECT_TRUE(store.Read().empty());
    else
      EXPECT_EQ(store.Read(), step == WebStep::kReturn && !a() ? before : after);
    JoinDevices(false);
    store.Expect(after);
    Meet("both have edit");
    if (step == WebStep::kRestart && a())
      Write("web-profile", home_->GetPath().BaseName().value());
    EXPECT_EQ(store.Read(), after);
  }

  void WebBulk(WebRows::Kind kind) {
    WebRows store(home_, kind);
    WebRows::Rows expected;
    for (int i = 0; i < 1000; ++i) {
      const auto name = base::NumberToString(i);
      expected[name] =
          kind == WebRows::Kind::kForms ? "first" : "Ada M. Lovelace";
      if (a())
        store.Seed(name);
    }
    if (a())
      ASSERT_EQ(store.Read(), expected);
    Meet("prepared 1000");
    CheckWindow("1000 rows", [&] {
      JoinDevices(true);
      store.Expect(expected, 120);
      Meet("received 1000");
    });
  }

  size_t VisitCount(Profile* profile, const GURL& page) {
    base::CancelableTaskTracker tracker;
    base::test::TestFuture<history::QueryURLAndVisitsResult> result;
    History(profile)->QueryURLAndVisits(
        page, history::VisitQuery404sPolicy::kInclude404s, result.GetCallback(),
        &tracker);
    return result.Get().visits.size();
  }

  void JoinDevices(bool first) {
    if (a()) {
      if (first)
        SignUp();
      else
        SignIn(kPassword);
    }
    Meet("a connected");
    if (!a())
      SignIn(kPassword);
    Meet("b connected");
    ASSERT_FALSE(DeviceId().empty());
  }

  // On macOS TimeTicks has one origin across both processes. Include the
  // original store write, not the wait for the other process at the barrier.
  void Transfer(bool from_a, const std::string& operation, Secrets& expected) {
    const std::string name = (from_a ? "a " : "b ") + operation;
    if (operation == "delete")
      expected.erase("timed");
    else
      expected["timed"] = operation;
    Meet("ready " + name);
    if (a() == from_a) {
      const auto start = base::TimeTicks::Now().since_origin().InMicroseconds();
      if (operation == "delete")
        RemovePassword(home_, "timed");
      else
        SetPassword(home_, "timed", operation);
      Write("start " + name + "." + role_, base::NumberToString(start));
      ExpectLogins(home_, expected);
    } else {
      ExpectLogins(home_, expected, 10);
      const auto end = base::TimeTicks::Now().since_origin();
      int64_t start;
      ASSERT_TRUE(
          base::StringToInt64(Theirs("start " + name).value_or(""), &start));
      const auto elapsed = end - base::Microseconds(start);
      printf("SYNC %s received %s in %.3f s\n", role_.c_str(), name.c_str(),
             elapsed.InSecondsF());
      // Live batches AtOnce writes for one second and wakes on socket data.
      EXPECT_GT(elapsed, base::TimeDelta());
      EXPECT_LE(elapsed, base::Seconds(5));
    }
    Meet("received " + name);
  }

  void VerifyRestart(const Secrets& expected) {
    // A real, unrelated round trip both ways. A connected label alone might
    // precede the first upload. The runner checks through shutdown too.
    AddLink(home_, "https://restart-" + role_ + ".test/", "here");
    ASSERT_TRUE(Until([&] {
      return Link(home_,
                  a() ? "https://restart-b.test/" : "https://restart-a.test/");
    }));
    Meet("both sent bookmarks");
    EXPECT_EQ(Passwords(home_), expected);
    Connected();
    EXPECT_EQ(Sheet(), nil);
    EXPECT_EQ(Ask("quiet"), "quiet");
  }

  static network::mojom::CookieManager* Jar(Profile* profile) {
    return profile->GetDefaultStoragePartition()
        ->GetCookieManagerForBrowserProcess();
  }
  static std::string Cookie(Profile* profile, const std::string& site) {
    base::test::TestFuture<const net::CookieList&> all;
    Jar(profile)->GetAllCookies(all.GetCallback());
    for (const auto& cookie : all.Get()) {
      if (cookie.DomainWithoutDot() == site && cookie.Name() == "sid")
        return cookie.Value();
    }
    return "";
  }
  // The site expires the named cookie by sending an empty value.
  static void SetCookie(Profile* profile,
                        const std::string& site,
                        const std::string& value,
                        const std::string& name = "sid") {
    const GURL url("https://" + site + "/");
    auto cookie = net::CanonicalCookie::CreateForTesting(
        url,
        name + "=" + value + "; Secure; Path=/; Max-Age=" +
            (value.empty() ? "0" : "864000"),
        base::Time::Now(), net::CookieSourceType::kHTTP);
    ASSERT_TRUE(cookie);
    base::test::TestFuture<net::CookieAccessResult> set;
    Jar(profile)->SetCanonicalCookie(
        *cookie, url, net::CookieOptions::MakeAllInclusive(),
        set.GetCallback());
    EXPECT_TRUE(set.Get().status.IsInclude());
  }
  // The person clears what the site stored here.
  static void ClearSite(Profile* profile, const std::string& site) {
    base::test::TestFuture<const net::CookieList&> all;
    Jar(profile)->GetAllCookies(all.GetCallback());
    for (const auto& cookie : all.Get()) {
      if (cookie.DomainWithoutDot() == site)
        Jar(profile)->DeleteCanonicalCookie(cookie, base::DoNothing());
    }
  }
  content::WebContents* Visit(const std::string& path) {
    auto* page = browser()->tab_strip_model()->GetActiveWebContents();
    EXPECT_TRUE(content::NavigateToURL(
        page, embedded_https_test_server().GetURL("a.test", path)));
    return page;
  }
  // Fills in the site's own form and sends it.
  void SignInToSite(const std::string& user) {
    auto* page = Visit("/login");
    content::TestNavigationObserver sent(page);
    ASSERT_TRUE(content::ExecJs(
        page, "const form = document.forms[0]; form.user.value = '" + user +
                  "'; form.secret.value = 'synthetic'; "
                  "form.querySelector('button').click()"));
    sent.Wait();
    EXPECT_TRUE(
        Until([&] { return Cookie(home_, "a.test") == user; }, 10))
        << Cookie(home_, "a.test");
  }

  static history::HistoryService* History(Profile* profile) {
    return HistoryServiceFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }
  static bool Visited(Profile* profile, const std::string& url) {
    base::CancelableTaskTracker tracker;
    base::test::TestFuture<history::QueryURLResult> found;
    History(profile)->QueryURL(GURL(url), found.GetCallback(), &tracker);
    return found.Get().success && found.Get().row.visit_count() > 0;
  }

  static std::set<std::string> Cities(Profile* profile) {
    base::test::TestFuture<WebDataServiceBase::Handle,
                           std::unique_ptr<WDTypedResult>>
        found;
    Web(profile)->GetFormValuesForElementName(u"city", u"", 20,
                                              found.GetCallback());
    std::set<std::string> all;
    const auto& result = std::get<1>(found.Get());
    if (!result)
      return all;
    for (const auto& entry :
         static_cast<const WDResult<std::vector<autofill::AutocompleteEntry>>&>(
             *result)
             .GetValue())
      all.insert(Narrow(entry.key().value()));
    return all;
  }
  static scoped_refptr<autofill::AutofillWebDataService> Web(
      Profile* profile) {
    return WebDataServiceFactory::GetAutofillWebDataForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }

  static autofill::PersonalDataManager& Data(Profile* profile) {
    return *autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
  }

  // ---- Archived tabs. The query names the page. ----

  TabArchive& Archive() { return *TabArchive::GetForProfile(home_); }
  const ArchivedTab* Archived(const std::string& name) {
    for (const ArchivedTab& tab : Archive().entries()) {
      if (std::ranges::any_of(tab.pages, [&](const ArchivedPage& page) {
            return page.url.query() == name;
          }))
        return &tab;
    }
    return nullptr;
  }
  std::string AddPage(Browser* host, const std::string& name) {
    const auto id = AddTab(
        host, false,
        embedded_https_test_server().GetURL("a.test", "/guide?" + name));
    auto* page = TangentTabId::FindInModel(host->tab_strip_model(), Id(id));
    EXPECT_TRUE(page && content::WaitForLoadStop(page));
    return id;
  }
  // Archive Tab in the menu.
  void ArchiveTabs(const std::vector<std::string>& ids) {
    std::vector<workspace::TabTarget> targets;
    for (const auto& id : ids)
      targets.push_back(TabTarget(id));
    EXPECT_TRUE(TabArchiver::GetInstance()->ArchiveTabs(targets).empty());
    EXPECT_TRUE(Until([&] {
      return TabArchiver::GetInstance()->IsIdleForTesting() &&
             std::ranges::none_of(targets, [&](const auto& target) {
               return bool(service_->Resolve(target));
             });
    }));
  }

  std::optional<workspace::SpaceRecord> Space(const std::string& id) {
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.id.value() == id)
        return space;
    }
    return std::nullopt;
  }
  Profile* ProfileWithId(const std::string& id) {
    auto* manager = g_browser_process->profile_manager();
    return manager->GetProfileByPath(manager->user_data_dir().AppendASCII(id));
  }
  std::string ProfileTitle(const std::string& id) {
    auto* manager = g_browser_process->profile_manager();
    auto* entry =
        manager->GetProfileAttributesStorage().GetProfileAttributesWithPath(
            manager->user_data_dir().AppendASCII(id));
    return entry ? Narrow(entry->GetName()) : "";
  }

  // Work and Office predate the first join in Remove. Their local IDs can
  // differ on the peer and on the fresh device in New.
  bool HasOfficeData() {
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      const auto& id = space.profile_key.value();
      if (space.lifetime != workspace::SpaceLifetime::kDurable ||
          space.name != "Office" || id == profile_key_ || ProfileTitle(id) != "Work")
        continue;
      auto* work = ProfileWithId(id);
      return work && Loaded(work) && Passwords(work).contains("zebra keeper") &&
             Link(home_, kKept);
    }
    return false;
  }

  // A local install stands in for an approved Web Store download.
  void InstallExtension(const std::string& id = kExtension) {
    auto path = home_->GetPath()
                    .AppendASCII("Extensions")
                    .AppendASCII(id)
                    .AppendASCII("1.0_0");
    {
      base::ScopedAllowBlockingForTesting allow;
      ASSERT_TRUE(base::CreateDirectory(path));
    }
    auto extension =
        extensions::ExtensionBuilder("Synced")
            .SetID(id)
            .SetPath(path)
            .SetVersion("1.0")
            .SetManifestKey("key",
                            id == kExtension ? "cGFsZXR0ZQ==" : "cmVtb3ZlZA==")
            .SetManifestKey("update_url",
                            extension_urls::GetWebstoreUpdateUrl().spec())
            .AddAPIPermission("storage")
            .SetAction(extensions::ActionInfo::Type::kAction)
            .SetLocation(extensions::mojom::ManifestLocation::kInternal)
            .AddFlags(extensions::Extension::FROM_WEBSTORE)
            .Build();
    ASSERT_EQ(extension->id(), id);
    extensions::PermissionsUpdater updater(home_);
    updater.InitializePermissions(extension.get());
    updater.GrantActivePermissions(extension.get());
    extensions::ExtensionRegistrar::Get(home_)->OnExtensionInstalled(
        extension.get(), syncer::StringOrdinal());
    if (id == kExtension)
      extension_ = extension;
    ASSERT_TRUE(
        Until([&] { return ToolbarActionsModel::Get(home_)->HasAction(id); }));
  }

  static const Kind& HomeKind(const std::vector<Kind>& kinds,
                              const char* name) {
    auto it =
        std::ranges::find(kinds, std::string("Home ") + name, &Kind::name);
    CHECK(it != kinds.end());
    return *it;
  }

  void PausedServices(bool returning) {
    auto* registry = extensions::ExtensionRegistry::Get(home_);
    auto removed = [&] {
      return !registry->GetInstalledExtension(kRemovedExtension);
    };
    auto* prefs = home_->GetPrefs();
    const auto kinds = Kinds(home_, "Home", kSchool);
    const auto& word = HomeKind(kinds, "dictionary word");
    const auto& engine = HomeKind(kinds, "search shortcut");
    const auto& data = HomeKind(kinds, "what an extension saved");
    auto check = [&](bool edited) {
      const char* value = edited ? "two" : "one";
      EXPECT_TRUE(Until([&] { return word.get() == value; })) << word.get();
      EXPECT_TRUE(Until([&] { return engine.get() == value; })) << engine.get();
      EXPECT_TRUE(Until([&] { return data.get() == value; })) << data.get();
      EXPECT_TRUE(Until([&] { return removed() == edited; }));
    };
    if (returning) {
      extension_ = registry->GetInstalledExtension(kExtension);
      ASSERT_TRUE(extension_);
      check(a());
      prefs->ClearPref(syncer::prefs::internal::kSyncManaged);
      ASSERT_NO_FATAL_FAILURE(JoinDevices(false));
      check(true);
      Meet("paused changes arrived after restart");
      return;
    }

    ASSERT_NO_FATAL_FAILURE(InstallExtension());
    if (a()) {
      ASSERT_NO_FATAL_FAILURE(InstallExtension(kRemovedExtension));
      word.put("one");
      engine.put("one");
      data.put("one");
    }
    ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
    if (!a()) {
      auto* pending = extensions::PendingExtensionManager::Get(home_);
      ASSERT_TRUE(Until([&] { return pending->GetById(kRemovedExtension); }));
      ASSERT_TRUE(pending->Remove(kRemovedExtension));
      ASSERT_NO_FATAL_FAILURE(InstallExtension(kRemovedExtension));
    }
    check(false);
    Meet("services joined");
    if (a()) {
      prefs->SetBoolean(syncer::prefs::internal::kSyncManaged, true);
      ASSERT_TRUE(Until(
          [&] { return [Says() isEqual:@"Waiting for eligible profiles."]; }));
      word.remove();
      word.put("two");
      engine.put("two");
      data.put("two");
      extensions::ExtensionRegistrar::Get(home_)->UninstallExtension(
          kRemovedExtension, extensions::UNINSTALL_REASON_USER_INITIATED,
          nullptr);
    }
    Meet("services changed during pause");
    check(a());
  }

  // ---- Across an update ----

  base::FilePath Kept(const std::string& what) {
    return root_.AppendASCII("kept-" + what + "-" + role_);
  }
  void KeepForUpdate() {
    Pause(base::Seconds(10));  // until all of it is sent and stored
    Connected();
    Write(Kept("everything").BaseName().value(), Everything());
    NSDictionary* record = [account_ valueForKey:@"record"];
    NSData* bytes = [NSJSONSerialization dataWithJSONObject:record
                                                    options:0
                                                      error:nil];
    ASSERT_TRUE(bytes.length);
    Write(Kept("session").BaseName().value(),
          std::string(static_cast<const char*>(bytes.bytes), bytes.length));
    Meet("kept");
  }

  // ---- Every kind of data ----

  // `space`: a space of this profile that both devices have.
  std::vector<Kind> Kinds(Profile* profile,
                          const std::string& called,
                          const std::string& space) {
    std::vector<Kind> all;
    auto add = [&](const std::string& name, auto put, auto get,
                   std::function<void()> remove, int patience = 45) {
      all.push_back({called + " " + name, put, get, remove, patience});
    };
    auto two = [](const std::string& value) { return value == "two"; };

    // Bookmarks, and everything else that's kept as one.
    const std::string link = "https://link.test/";
    add(
        "bookmark",
        [=](const std::string& v) {
          if (auto* node = Link(profile, link))
            Marks(profile)->SetTitle(node, Wide(v), kOther);
          else
            AddLink(profile, link, v);
        },
        [=] { return TitleOf(profile, link); },
        [=] { RemoveLink(profile, link); });
    const std::string inside = "https://inside.test/";
    add(
        "folder with a bookmark",
        [=](const std::string& v) {
          auto* marks = Marks(profile);
          if (auto* node = Link(profile, inside)) {
            marks->SetTitle(node->parent(), Wide(v), kOther);
            return;
          }
          auto* folder = marks->AddFolder(marks->other_node(), 0, Wide(v));
          marks->AddURL(folder, 0, u"Inside", GURL(inside));
        },
        [=] {
          auto* node = Link(profile, inside);
          return node ? Narrow(node->parent()->GetTitle()) : "";
        },
        [=] {
          if (auto* node = Link(profile, inside))
            Marks(profile)->Remove(node->parent(), kOther, FROM_HERE);
        });
    auto order = [](int i) { return base::StringPrintf("https://o%d.test/", i); };
    add(
        "order of bookmarks",
        [=](const std::string& v) {
          auto* marks = Marks(profile);
          auto* bar = marks->bookmark_bar_node();
          if (!two(v)) {
            for (int i : {1, 2, 3})
              AddLink(profile, order(i), "Ordered");
          } else if (auto* last = Link(profile, order(3))) {
            marks->Move(last, bar, *bar->GetIndexOf(Link(profile, order(1))));
          }
        },
        [=]() -> std::string {
          std::vector<size_t> at;
          for (int i : {1, 2, 3}) {
            auto* node = Link(profile, order(i));
            if (!node)
              return "";
            at.push_back(*node->parent()->GetIndexOf(node));
          }
          return at[0] < at[1] && at[1] < at[2]   ? "one"
                 : at[2] < at[0] && at[0] < at[1] ? "two"
                                                  : "wrong";
        },
        [=] {
          for (int i : {1, 2, 3})
            RemoveLink(profile, order(i));
        });

    // Saved tabs, favorites and Split Views, in a space.
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    const auto space_id = Id(space);
    auto row = [=](const std::string& url)
        -> std::optional<TangentSavedTabBridge::Row> {
      for (const auto& rows :
           {bridge->RowsForSpace(space_id), bridge->FavoriteRows()}) {
        for (const auto& r : rows) {
          if (r.url == GURL(url))
            return r;
        }
      }
      return std::nullopt;
    };
    const std::string saved = "https://saved.test/";
    add(
        "saved tab",
        [=](const std::string& v) {
          if (auto r = row(saved))
            EXPECT_TRUE(bridge->RenameNode(space_id, r->saved_id, Wide(v),
                                           /*expect_folder=*/false));
          else
            EXPECT_TRUE(bridge->AddRow(space_id, "Space", GURL(saved), Wide(v),
                                       std::nullopt,
                                       base::Uuid::GenerateRandomV4()));
        },
        [=]() -> std::string {
          auto r = row(saved);
          if (!r)
            return "";
          return r->tab_id.is_valid() && !r->is_favorite ? Narrow(r->title)
                                                         : "not a saved tab";
        },
        [=] {
          if (auto r = row(saved))
            bridge->RemoveRow(space_id, r->saved_id);
        });
    const std::string favorite = "https://favorite.test/";
    add(
        "favorite",
        [=](const std::string& v) {
          auto r = row(favorite);
          if (!r) {
            auto id = bridge->AddRow(space_id, "Space", GURL(favorite),
                                     u"Favorite", std::nullopt,
                                     base::Uuid::GenerateRandomV4());
            ASSERT_TRUE(id);
            EXPECT_TRUE(bridge->SetFavorite(space_id, "Space", *id, true));
            r = row(favorite);
          }
          ASSERT_TRUE(r);
          EXPECT_TRUE(bridge->SetNodeIcon(space_id, r->saved_id,
                                          two(v) ? "📕" : "📗"));
        },
        [=]() -> std::string {
          auto r = row(favorite);
          if (!r)
            return "";
          if (!r->is_favorite)
            return "not a favorite";
          return r->icon == "📗" ? "one" : r->icon == "📕" ? "two" : r->icon;
        },
        [=] {
          if (auto r = row(favorite))
            bridge->RemoveRow(space_id, r->saved_id);
        });
    auto split = [=]() -> std::optional<TangentSavedTabBridge::SavedSplit> {
      for (const auto& r : bridge->RowsForSpace(space_id)) {
        if (r.is_folder && r.split_layout)
          return bridge->GetSavedSplit(space_id, r.saved_id);
      }
      return std::nullopt;
    };
    add(
        "Split View of four",
        [=](const std::string& v) {
          if (auto s = split()) {
            EXPECT_TRUE(bridge->SetSavedSplitShape(
                space_id, s->folder_id, SavedSplitLayout::kStacked, 0.25,
                s->TabIds()));
            return;
          }
          std::vector<TangentSavedTabBridge::SavedSplitPane> panes;
          for (int i : {1, 2, 3, 4})
            panes.push_back({GURL(base::StringPrintf("https://p%d.test/", i)),
                             u"Pane", base::Uuid::GenerateRandomV4()});
          EXPECT_TRUE(bridge->CreateSavedSplit(space_id, "Space", panes,
                                               SavedSplitLayout::kSideBySide,
                                               0.5, std::nullopt));
        },
        [=]() -> std::string {
          auto s = split();
          if (!s)
            return "";
          if (s->panes.size() != 4 ||
              s->panes.front().url != GURL("https://p1.test/") ||
              s->panes.back().url != GURL("https://p4.test/"))
            return "the wrong panes";
          if (s->layout == SavedSplitLayout::kSideBySide && s->ratio == 0.5)
            return "one";
          return s->layout == SavedSplitLayout::kStacked && s->ratio == 0.25
                     ? "two"
                     : "the wrong shape";
        },
        [=] {
          if (auto s = split())
            bridge->DeleteFolderWithContents(space_id, s->folder_id);
        });

    // The space itself.
    add(
        "space name",
        [=, this](const std::string& v) { service_->RenameSpace(space, v); },
        [=, this] {
          auto s = Space(space);
          return s ? s->name : "";
        },
        nullptr);
    add(
        "space look",
        [=, this](const std::string& v) {
          service_->SetSpaceIcon(space, two(v) ? "🎒" : "📚");
          service_->SetSpaceTheme(space, {two(v) ? "#123456" : "#abcdef"}, 0.25,
                                  two(v) ? 1 : 0, 0.5);
        },
        [=, this]() -> std::string {
          auto s = Space(space);
          if (!s)
            return "";
          const bool second = s->icon == "🎒";
          const std::vector<std::string> colors{second ? "#123456" : "#abcdef"};
          return s->theme_colors == colors && s->theme_grain == 0.25 &&
                         s->theme_appearance == (second ? 1 : 0) &&
                         s->theme_translucency == 0.5
                     ? (second ? "two" : "one")
                     : "mixed";
        },
        nullptr);

    add(
        "history",
        [=](const std::string& v) {
          History(profile)->AddPage(GURL("https://visit.test/" + v),
                                    base::Time::Now() - base::Seconds(5),
                                    history::SOURCE_BROWSED);
        },
        [=]() -> std::string {
          return Visited(profile, "https://visit.test/two")   ? "two"
                 : Visited(profile, "https://visit.test/one") ? "one"
                                                              : "";
        },
        [=] {
          History(profile)->DeleteURLs({GURL("https://visit.test/one"),
                                        GURL("https://visit.test/two")});
        });

    add(
        "password",
        [=](const std::string& v) { SetPassword(profile, "ada", v); },
        [=] { return Passwords(profile)["ada"]; },
        [=] { RemovePassword(profile, "ada"); });

    auto* payments = &Data(profile).payments_data_manager();
    auto card = [=]() -> const autofill::CreditCard* {
      auto cards = payments->GetLocalCreditCards();
      EXPECT_LE(cards.size(), 1u) << "The card is there twice";
      return cards.empty() ? nullptr : cards.front();
    };
    add(
        "card",
        [=](const std::string& v) {
          const auto* old = card();
          autofill::CreditCard next =
              old ? *old
                  : autofill::CreditCard(
                        base::Uuid::GenerateRandomV4().AsLowercaseString());
          next.SetNumber(u"4242424242424242");
          next.SetExpirationMonth(12);
          next.SetExpirationYear(2035);
          next.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, Wide(v));
          if (old)
            payments->UpdateCreditCard(next);
          else
            payments->AddCreditCard(next);
        },
        [=]() -> std::string {
          const auto* c = card();
          return c ? Narrow(c->GetRawInfo(autofill::CREDIT_CARD_NAME_FULL))
                   : "";
        },
        [=] {
          if (const auto* c = card())
            payments->RemoveByGUID(c->guid());
        });
    auto iban = [=]() -> const autofill::Iban* {
      auto ibans = payments->GetLocalIbans();
      EXPECT_LE(ibans.size(), 1u) << "The IBAN is there twice";
      return ibans.empty() ? nullptr : ibans.front();
    };
    add(
        "IBAN",
        [=](const std::string& v) {
          const auto* old = iban();
          autofill::Iban next = old ? *old : autofill::Iban();
          next.set_value(u"GB82WEST12345698765432");
          next.set_nickname(Wide(v));
          if (old)
            payments->UpdateIban(next);
          else
            payments->AddAsLocalIban(std::move(next));
        },
        [=]() -> std::string {
          const auto* i = iban();
          return i ? Narrow(i->nickname()) : "";
        },
        [=] {
          if (const auto* i = iban())
            payments->RemoveByGUID(i->guid());
        });

    auto* book = &Data(profile).address_data_manager();
    auto address = [=]() -> const autofill::AutofillProfile* {
      auto entries = book->GetProfiles();
      EXPECT_LE(entries.size(), 1u) << "The address is there twice";
      return entries.empty() ? nullptr : entries.front();
    };
    add(
        "address",
        [=](const std::string& v) {
          const auto* old = address();
          autofill::AutofillProfile next =
              old ? *old
                  : autofill::AutofillProfile(autofill::AddressCountryCode("US"));
          next.SetRawInfo(autofill::NAME_FULL, u"Ada Sample");
          next.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS,
                          u"123 Test Street");
          next.SetRawInfo(autofill::ADDRESS_HOME_COUNTRY, u"US");
          next.SetRawInfo(autofill::ADDRESS_HOME_ZIP,
                          two(v) ? u"10002" : u"10001");
          next.FinalizeAfterImport();
          if (old)
            book->UpdateProfile(next);
          else
            book->AddProfile(next);
        },
        [=]() -> std::string {
          const auto* entry = address();
          if (!entry)
            return "";
          if (entry->GetRawInfo(autofill::NAME_FULL) != u"Ada Sample")
            return "someone else";
          return entry->GetRawInfo(autofill::ADDRESS_HOME_ZIP) == u"10002"
                     ? "two"
                     : "one";
        },
        [=] {
          if (const auto* entry = address())
            book->RemoveProfile(entry->guid());
        });

    if (profile == home_) {
      add(
          "contact suggestion",
          [=](const std::string& v) {
            autofill::FormFieldData field;
            field.set_name(u"city");
            field.set_value(Wide(v));
            Web(profile)->AddFormFields({field});
          },
          [=]() -> std::string {
            const auto cities = Cities(profile);
            return cities.contains("two")   ? "two"
                   : cities.contains("one") ? "one"
                                            : "";
          },
          [=] {
            for (auto value : {u"one", u"two"})
              Web(profile)->RemoveFormValueForElementNameAndLabel(u"city", u"",
                                                                  value);
          },
          /*patience=*/300);  // both devices look at these every two minutes
    }

    add(
        "site cookie",
        [=](const std::string& v) {
          // Expiring the last cookie just received is a refusal (8.2).
          // Exercise individual removal here. CookieEvents covers refusal.
          SetCookie(profile, "shop.test", "en", "language");
          SetCookie(profile, "shop.test", v);
        },
        [=] { return Cookie(profile, "shop.test"); },
        [=] { SetCookie(profile, "shop.test", ""); });

    auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(profile);
    add(
        "zoom of a site",
        [=](const std::string& v) {
          zoom->SetZoomLevelForHost(
              "zoom.test", blink::ZoomFactorToZoomLevel(two(v) ? 1.5 : 1.1));
        },
        [=]() -> std::string {
          const int percent = std::lround(
              100 * blink::ZoomLevelToZoomFactor(
                        zoom->GetZoomLevelForHostAndScheme("https",
                                                           "zoom.test")));
          return percent == 110 ? "one" : percent == 150 ? "two" : "";
        },
        [=] {
          zoom->SetZoomLevelForHost("zoom.test", zoom->GetDefaultZoomLevel());
        });

    auto* rules = HostContentSettingsMapFactory::GetForProfile(profile);
    const GURL asks("https://asks.test/");
    auto allow = [=](ContentSetting setting) {
      rules->SetContentSettingCustomScope(
          ContentSettingsPattern::FromURLNoWildcard(asks),
          ContentSettingsPattern::Wildcard(),
          ContentSettingsType::NOTIFICATIONS, setting);
    };
    add(
        "permission of a site",
        [=](const std::string& v) {
          allow(two(v) ? CONTENT_SETTING_BLOCK : CONTENT_SETTING_ALLOW);
        },
        [=]() -> std::string {
          const auto is = rules->GetContentSetting(
              asks, asks, ContentSettingsType::NOTIFICATIONS);
          return is == CONTENT_SETTING_ALLOW   ? "one"
                 : is == CONTENT_SETTING_BLOCK ? "two"
                                               : "";
        },
        [=] { allow(CONTENT_SETTING_DEFAULT); });

    auto* words =
        SpellcheckServiceFactory::GetForContext(profile)->GetCustomDictionary();
    add(
        "dictionary word",
        [=](const std::string& v) { words->AddWord("tangent" + v); },
        [=]() -> std::string {
          return words->HasWord("tangenttwo")   ? "two"
                 : words->HasWord("tangentone") ? "one"
                                                : "";
        },
        [=] {
          words->RemoveWord("tangentone");
          words->RemoveWord("tangenttwo");
        });

    auto* search = TemplateURLServiceFactory::GetForProfile(profile);
    const std::string query = "https://search.test/?q={searchTerms}";
    add(
        "search shortcut",
        [=](const std::string& v) {
          if (auto* old = search->GetTemplateURLForKeyword(u"synced")) {
            search->ResetTemplateURL(old, Wide(v), u"synced", query);
            return;
          }
          TemplateURLData data;
          data.SetShortName(Wide(v));
          data.SetKeyword(u"synced");
          data.SetURL(query);
          data.sync_guid = base::Uuid::GenerateRandomV4().AsLowercaseString();
          data.safe_for_autoreplace = false;
          EXPECT_TRUE(search->Add(std::make_unique<TemplateURL>(data)));
        },
        [=]() -> std::string {
          auto* engine = search->GetTemplateURLForKeyword(u"synced");
          return engine ? Narrow(engine->short_name()) : "";
        },
        [=] {
          if (auto* engine = search->GetTemplateURLForKeyword(u"synced"))
            search->Remove(engine);
        });
    add(
        "default search",
        [=](const std::string& v) {
          EXPECT_TRUE(TangentSettingsController::SelectSyncedSearchProvider(
              profile, two(v) ? "bing.com" : "duckduckgo.com"));
        },
        [=]() -> std::string {
          const auto is = TangentSettingsController::SyncedSearchProvider(profile);
          return is == "duckduckgo.com" ? "one" : is == "bing.com" ? "two" : is;
        },
        nullptr);

    auto* prefs = profile->GetPrefs();
    add(
        "setting",
        [=](const std::string& v) {
          prefs->SetBoolean("enable_do_not_track", !two(v));
          prefs->SetBoolean("download.prompt_for_download", two(v));
        },
        [=]() -> std::string {
          const bool first = prefs->GetBoolean("enable_do_not_track");
          const bool second = prefs->GetBoolean("download.prompt_for_download");
          return first == second ? "mixed" : first ? "one" : "two";
        },
        nullptr);

    if (profile != home_) {
      add(
          "profile name",
          [=](const std::string& v) {
            RenameProfile(g_browser_process->profile_manager(), kWork, v);
          },
          [=, this] { return ProfileTitle(kWork); }, nullptr);
    } else {
      add(
          "pinned extension",
          [=, this](const std::string& v) {
            ToolbarActionsModel::Get(home_)->SetActionVisibility(kExtension,
                                                                 !two(v));
          },
          [=, this]() -> std::string {
            return ToolbarActionsModel::Get(home_)->IsActionPinned(kExtension)
                       ? "one"
                       : "two";
          },
          nullptr);
      using Area = extensions::StorageAreaNamespace;
      auto* storage = extensions::StorageFrontend::Get(profile);
      add(
          "what an extension saved",
          [=, this](const std::string& v) {
            base::test::TestFuture<extensions::StorageFrontend::ResultStatus>
                done;
            storage->Set(extension_, Area::kSync,
                         base::DictValue().Set("palette", v),
                         done.GetCallback());
            EXPECT_TRUE(done.Get().success);
          },
          [=, this]() -> std::string {
            base::test::TestFuture<extensions::StorageFrontend::GetResult> got;
            storage->GetValues(extension_, Area::kSync,
                               std::vector<std::string>{"palette"},
                               got.GetCallback());
            const auto& data = got.Get().data;
            const auto* value = data ? data->FindString("palette") : nullptr;
            return value ? *value : "";
          },
          [=, this] {
            base::test::TestFuture<extensions::StorageFrontend::ResultStatus>
                done;
            storage->Remove(extension_, Area::kSync, {"palette"},
                            done.GetCallback());
            EXPECT_TRUE(done.Get().success);
          });
    }
    return all;
  }

  static void Put(const std::vector<Kind>& kinds, const std::string& value) {
    for (const auto& kind : kinds) {
      kind.put(value);
      EXPECT_TRUE(Until([&] { return kind.get() == value; }, 10))
          << kind.name << " can't even be set here: " << kind.get();
    }
  }
  static void Remove(const std::vector<Kind>& kinds) {
    for (const auto& kind : kinds) {
      if (kind.remove) {
        // After a change of the bookmarks, saved tabs take a moment.
        EXPECT_TRUE(Until([&] { return !kind.get().empty(); }, 10))
            << kind.name << " isn't here any more";
        kind.remove();
        EXPECT_TRUE(Until([&] { return kind.get().empty(); }, 10))
            << kind.name << " can't even be removed here: " << kind.get();
      }
    }
  }
  // Waits until all of it is here. `value` empty: until it's gone.
  void Arrives(const std::vector<Kind>& kinds, const std::string& value) {
    const auto start = base::TimeTicks::Now();
    std::vector<const Kind*> open;
    for (const auto& kind : kinds) {
      if (!value.empty() || kind.remove)
        open.push_back(&kind);
    }
    while (!open.empty()) {
      const double seconds = (base::TimeTicks::Now() - start).InSecondsF();
      std::erase_if(open, [&](const Kind* kind) {
        const auto now = kind->get();
        if (now == value) {
          printf("SYNC %s got %s %s after %.1f s\n", role_.c_str(),
                 kind->name.c_str(), value.empty() ? "gone" : value.c_str(),
                 seconds);
          return true;
        }
        if (seconds < kind->patience)
          return false;
        ADD_FAILURE() << kind->name << " is “" << now << "” on " << role_
                      << " instead of “" << value << "”";
        return true;
      });
      Pause();
    }
    fflush(stdout);
  }

  // ---- What a whole browser has ----

  static void AddNode(const BookmarkNode* node, int depth, std::string& all) {
    for (const auto& child : node->children()) {
      std::string icon;
      child->GetMetaInfo("tangent.icon", &icon);
      std::string layout, ratio;
      child->GetMetaInfo("tangent.split.layout", &layout);
      child->GetMetaInfo("tangent.split.ratio", &ratio);
      all += std::string(depth * 2, ' ') + Narrow(child->GetTitle()) + " " +
             (child->is_url() ? child->url().spec() : "/") + " " + icon +
             layout + " " + ratio + "\n";
      AddNode(child.get(), depth + 1, all);
    }
  }
  std::string Everything() {
    std::string all;
    std::set<std::string> homes;
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.lifetime != workspace::SpaceLifetime::kDurable)
        continue;
      all += "space " + space.name + " " + space.icon + " of " +
             ProfileTitle(space.profile_key.value()) + "\n";
    }
    auto* manager = g_browser_process->profile_manager();
    std::map<std::string, Profile*> profiles;
    for (auto* entry :
         manager->GetProfileAttributesStorage().GetAllProfilesAttributes()) {
      const auto title = Narrow(entry->GetName());
      EXPECT_FALSE(profiles.contains(title)) << "Two profiles called " << title;
      profiles[title] = manager->GetProfileByPath(entry->GetPath());
    }
    for (const auto& [title, profile] : profiles) {
      all += "\nprofile " + title + "\n";
      if (!profile || !Until([&] { return Loaded(profile); })) {
        all += "isn't loaded\n";
        continue;
      }
      // Folders of spaces and the favorites have no order of their own.
      AddNode(Marks(profile)->bookmark_bar_node(), 0, all);
      std::set<std::string> other;
      for (const auto& child : Marks(profile)->other_node()->children()) {
        std::string one = Narrow(child->GetTitle()) + "\n";
        std::string root;
        if (child->GetMetaInfo("tangent.root", &root)) {
          for (const auto& part : child->children()) {
            std::string rows;
            AddNode(part.get(), 1, rows);
            if (!rows.empty())
              other.insert(rows);
          }
          continue;
        }
        AddNode(child.get(), 1, one);
        other.insert(one);
      }
      for (const auto& part : other)
        all += part;
      for (const auto& [user, secret] : Passwords(profile))
        all += "password " + user + " " + secret + "\n";
      all += "cards " + base::NumberToString(
          Data(profile).payments_data_manager().GetLocalCreditCards().size()) +
          "\n";
      for (const auto* entry :
           Data(profile).address_data_manager().GetProfiles())
        all += "address " +
               Narrow(entry->GetRawInfo(autofill::ADDRESS_HOME_ZIP)) + "\n";
      for (const auto& word : SpellcheckServiceFactory::GetForContext(profile)
                                  ->GetCustomDictionary()
                                  ->GetWords())
        all += "word " + word + "\n";
      all += "shop " + Cookie(profile, "shop.test") + "\n";
    }
    return all;
  }
  // Both show the same, and nothing twice.
  void Same(const std::string& name) {
    std::string mine;
    const bool same = Until(
        [&] {
          mine = Everything();
          Write(name + "." + role_ + ".all", mine);
          auto theirs =
              File(root_.AppendASCII(name + (a() ? ".b" : ".a") + ".all"));
          return theirs && *theirs == mine;
        },
        90);
    EXPECT_TRUE(same) << "On " << role_ << " after " << name << ":\n" << mine;
    Meet(name);
  }

  void SetBulk(int from, int to) {
    for (int i = from; i <= to; i++)
      SetPassword(home_, "bulk" + base::NumberToString(i), "secret");
  }
  size_t Bulk() {
    size_t n = 0;
    for (const auto& [user, secret] : Passwords(home_))
      n += user.starts_with("bulk");
    return n;
  }

  base::FilePath root_;
  std::string role_;
  NSString* __strong email_;
  id __strong account_;
  raw_ptr<Profile, DisableDanglingPtrDetection> home_ = nullptr;
  scoped_refptr<const extensions::Extension> extension_;
  int asked_ = 0;
};

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Passwords) {
  SetPassword(home_, "only " + role_, role_);
  SetPassword(home_, "same", "common");
  SetPassword(home_, "shared", "from " + role_);
  Meet("before joining");
  if (a()) {
    SignUp();
    ASSERT_EQ(Ask("uploaded 3"), "done");
  }
  Meet("first three on server");
  if (!a())
    SignIn(kPassword);

  // Section 5.5 keeps the account's value and gives the local copy a
  // deterministic suffix. Compare the actual suffix on the two devices.
  Secrets expected{{"only a", "a"},
                   {"only b", "b"},
                   {"same", "common"},
                   {"shared", "from a"}};
  LoginChanges joined(home_);
  std::string copy;
  ASSERT_TRUE(joined.Wait(
      [&] {
        const auto rows = Passwords(home_);
        for (const auto& [user, secret] : rows) {
          if (user.starts_with("shared (copy ") && user.size() == 18 &&
              user.back() == ')' &&
              user.find_first_not_of("0123456789abcdef", 13) == 17 &&
              secret == "from b") {
            copy = user;
            auto all = expected;
            all[copy] = "from b";
            return all == rows;
          }
        }
        return false;
      },
      base::Seconds(30)))
      << testing::PrintToString(Passwords(home_));
  expected[copy] = "from b";
  Meet("joined without duplicates", copy);
  EXPECT_EQ(Theirs("joined without duplicates"), copy);

  for (bool from_a : {true, false}) {
    for (const auto* operation : {"save", "change", "delete"})
      Transfer(from_a, operation, expected);
  }

  // While A's older change is still local, B edits the very same version.
  // Don't let A send until the server has accepted B's change (5.4).
  if (a()) {
    ASSERT_EQ(Ask("watch"), "done");
  }
  Meet("race ready");
  if (a()) {
    SetPassword(home_, "same", "earlier");
    EXPECT_EQ(Passwords(home_)["same"], "earlier");
    Write("edited.a", "");
    EXPECT_EQ(Ask("hold a"), "held");
  } else {
    ASSERT_TRUE(Until([&] { return Theirs("edited").has_value(); }));
    EXPECT_EQ(Passwords(home_)["same"], "common");
    SetPassword(home_, "same", "later");
    ASSERT_EQ(Ask("release after " + DeviceId()), "done");
  }
  expected["same"] = "later";
  ExpectLogins(home_, expected);
  Meet("later edit won");
  if (a()) {
    Open();
    Click(@"Bring back earlier data");
    Click(@"Changes replaced by another device");
    ASSERT_TRUE(Until([&] {
      return [Sheet().title isEqual:@"What to bring back"] ||
             SheetText().find("nothing to bring back") != std::string::npos;
    })) << SheetText();
    ASSERT_NE(SheetText().find("https://login.test/"), std::string::npos)
        << SheetText();
    // The list names the site but hides the password. Bring it back to
    // distinguish this exact edit from another login on the same site.
    for (NSButton* kind in [Sheet() valueForKey:@"kinds"]) {
      if ([kind.identifier isEqual:@"password"])
        kind.state = NSControlStateValueOn;
    }
    Next();
    Shows(@"Bring back earlier data");
    Close();
  }
  expected["same"] = "earlier";
  ExpectLogins(home_, expected);
  Meet("recovered lost edit");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordOffline) {
  Secrets expected{{"only a", "a"}, {"only b", "b"}, {"same", "common"},
                   {"shared", "original"}, {"removed", "original"}};
  if (a()) {
    for (const auto& [user, secret] : expected)
      SetPassword(home_, user, secret);
  }
  JoinDevices(true);
  ExpectLogins(home_, expected);
  Meet("ready to go offline");

  // Deletion is an ordinary timed edit (5.3). Exercise both orders, plus
  // changes to different logins and a second conflict without the network.
  if (a()) {
    ASSERT_EQ(Ask("offline"), "done");
  }
  Meet("server stopped");
  if (a()) {
    SetPassword(home_, "only a", "offline a");
    SetPassword(home_, "same", "offline earlier");
    RemovePassword(home_, "shared");
    SetPassword(home_, "removed", "before deletion");
    auto local = expected;
    local["only a"] = "offline a";
    local["same"] = "offline earlier";
    local.erase("shared");
    local["removed"] = "before deletion";
    EXPECT_EQ(Passwords(home_), local);
  }
  Meet("first offline edits");
  if (!a()) {
    EXPECT_EQ(Passwords(home_), expected);
    SetPassword(home_, "only b", "offline b");
    SetPassword(home_, "same", "offline later");
    SetPassword(home_, "shared", "after deletion");
    RemovePassword(home_, "removed");
  }
  expected["only b"] = "offline b";
  expected["same"] = "offline later";
  expected["shared"] = "after deletion";
  expected.erase("removed");
  if (!a()) {
    EXPECT_EQ(Passwords(home_), expected);
  }
  Meet("second offline edits");
  if (a()) {
    ASSERT_EQ(Ask("online"), "done");
  }
  expected["only a"] = "offline a";
  ExpectLogins(home_, expected, 60);
  Meet("offline edits merged");
  EXPECT_EQ(Passwords(home_), expected);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordProfiles) {
  JoinDevices(true);
  Secrets expected{{"same", "personal"}};
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    base::test::TestFuture<Status> added;
    service_->CreateDetachedSpace(kOffice, kWork, "Office", "📚",
                                  added.GetCallback());
    ASSERT_EQ(added.Get(), Status::kOk);
  }
  ASSERT_TRUE(Until(
      [&] { return ProfileWithId(kWork) && Loaded(ProfileWithId(kWork)); }));
  auto* work = ProfileWithId(kWork);
  if (a())
    SetPassword(work, "same", "office");
  else
    SetPassword(home_, "same", "personal");
  ExpectLogins(work, {{"same", "office"}});
  ExpectLogins(home_, expected);
  Meet("profiles separate");
  EXPECT_EQ(Passwords(work), (Secrets{{"same", "office"}}));
  EXPECT_EQ(Passwords(home_), expected);

  const auto device = DeviceId();
  if (a()) {
    ASSERT_FALSE(device.empty());
    Open();
    Click(@"Sign out of this Mac");
    ASSERT_EQ(Ask("watch"), "done");
    ASSERT_EQ(Ask("offline"), "done");
    SetPassword(home_, "same", "pending");
    ASSERT_EQ(Passwords(home_)["same"], "pending");
    Click(@"Keep data on this Mac");
    ASSERT_EQ(Ask("online"), "done");
    ASSERT_TRUE(Until([&] {
      return SheetText().find("Signed out.") != std::string::npos;
    })) << SheetText();
    Close();
  }
  Meet("signed out with a pending edit");
  if (!a()) {
    EXPECT_EQ(Passwords(home_), expected);
  }
  Meet("unsent");
  if (a()) {
    EXPECT_EQ(Ask("silent " + device), "quiet");
    SignIn(kPassword);
  }
  expected["same"] = "pending";
  ExpectLogins(home_, expected);
  ExpectLogins(work, {{"same", "office"}});
  Meet("sent on return");
  EXPECT_EQ(Passwords(home_), expected);
  EXPECT_EQ(Passwords(work), (Secrets{{"same", "office"}}));
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest,
                       DISABLED_PasswordAfterProfileRemoval) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    auto* work = ProfileWithId(kWork);
    ASSERT_TRUE(work);
    work->GetPrefs()->SetBoolean(syncer::prefs::internal::kSyncManaged, true);
    ASSERT_TRUE(Until([&] {
      return [Says() isEqual:@"Waiting for eligible profiles."];
    }));
    SetPassword(home_, "waiting", "personal");
    auto* manager = g_browser_process->profile_manager();
    manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
        manager->user_data_dir().AppendASCII(kWork), base::DoNothing(),
        ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
    ASSERT_TRUE(Until([&] { return ProfileTitle(kWork).empty(); }));
    Connected();
  }
  Meet("managed profile removed");
  ExpectLogins(home_, {{"waiting", "personal"}});
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordForms) {
  JoinDevices(true);
  using Scheme = password_manager::PasswordForm::Scheme;
  if (a()) {
    auto http = Login("http", "plain");
    http.url = GURL("http://plain.test/in");
    http.signon_realm = "http://plain.test/";
    auto auth = Login("dialog", "basic");
    auth.url = GURL("https://dialog.test/");
    auth.signon_realm = "https://dialog.test/Restricted";
    auth.scheme = Scheme::kBasic;
    auto note = Login("noted", "with note");
    note.SetPasswordNote(u"test note 🗝");
    auto never = Login("", "");
    never.url = GURL("https://never.test/");
    never.signon_realm = never.url.spec();
    never.blocked_by_user = true;
    auto store = Logins::Store(home_);
    store->AddLogin(std::move(http));
    store->AddLogin(std::move(auth));
    store->AddLogin(std::move(note));
    store->AddLogin(std::move(never));
  }
  LoginChanges changes(home_);
  std::set<std::string> found;
  EXPECT_TRUE(changes.Wait(
      [&] {
        found.clear();
        Logins logins;
        auto rows = logins.Read(home_);
        for (const auto& row : rows) {
          if (row.url == GURL("http://plain.test/in") &&
              row.signon_realm == "http://plain.test/" &&
              row.scheme == Scheme::kHtml && row.username_value == u"http" &&
              row.password_value.value() == u"plain")
            found.insert("HTTP");
          if (row.url == GURL("https://dialog.test/") &&
              row.signon_realm == "https://dialog.test/Restricted" &&
              row.scheme == Scheme::kBasic && row.username_value == u"dialog" &&
              row.password_value.value() == u"basic")
            found.insert("Basic");
          if (row.url == GURL("https://login.test/in") &&
              row.username_value == u"noted" &&
              row.GetPasswordNote() == u"test note 🗝" &&
              row.password_value.value() == u"with note")
            found.insert("note");
          if (row.url == GURL("https://never.test/") && row.blocked_by_user &&
              row.signon_realm == row.url.spec() &&
              row.username_value.empty() && row.password_value.value().empty())
            found.insert("never");
        }
        return rows.size() == 4 && found.size() == 4;
      },
      base::Seconds(15)))
      << "Received " << testing::PrintToString(found);
  Meet("login forms");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordQuit) {
  if (a())
    SetPassword(home_, "kept", "original");
  JoinDevices(true);
  ExpectLogins(home_, {{"kept", "original"}});
  Meet("ready to quit");
  if (a()) {
    ASSERT_EQ(Ask("watch"), "done");
    ASSERT_EQ(Ask("offline"), "done");
    SetPassword(home_, "kept", "just before quitting");
    ASSERT_EQ(Passwords(home_)["kept"], "just before quitting");
    ASSERT_FALSE(HasFailure());
    Write("quitting.a", "");
    base::Process::TerminateCurrentProcessImmediately(0);
  }
  ASSERT_TRUE(Until([&] { return Theirs("quitting").has_value(); }));
  EXPECT_EQ(Passwords(home_)["kept"], "original");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordReturn) {
  EXPECT_EQ(Passwords(home_)["kept"],
            a() ? "just before quitting" : "original");
  JoinDevices(false);
  const Secrets expected{{"kept", "just before quitting"}};
  ExpectLogins(home_, expected);
  Meet("quit edit arrived");
  // A already had the edit on disk. Check again after B has applied it.
  EXPECT_EQ(Passwords(home_), expected);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordSeed) {
  SetPassword(home_, role_, "kept");
  JoinDevices(true);
  ExpectLogins(home_, {{"a", "kept"}, {"b", "kept"}});
  Meet("ready for restart");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordRestart) {
  const Secrets expected{{"a", "kept"}, {"b", "kept"}};
  EXPECT_EQ(Passwords(home_), expected);
  JoinDevices(false);
  VerifyRestart(expected);
  if (a())
    Write("login-profile", home_->GetPath().BaseName().value());
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordEmpty) {
  const Secrets expected{{"a", "kept"}, {"b", "kept"}};
  ASSERT_EQ(Passwords(home_), a() ? Secrets() : expected);
  JoinDevices(false);
  ExpectLogins(home_, expected);
  Meet("empty login file restored");
  EXPECT_EQ(Passwords(home_), expected);
  EXPECT_EQ(Sheet(), nil);
  Connected();
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_PasswordBulk) {
  Secrets expected;
  std::vector<password_manager::StoredCredential> rows;
  for (int i = 0; i < 1000; ++i) {
    const auto user = "user" + base::NumberToString(i);
    expected[user] = "secret" + base::NumberToString(i);
    if (a())
      rows.push_back(Login(user, expected[user]));
  }
  if (a()) {
    base::test::TestFuture<void> done;
    Logins::Store(home_)->AddLogins(std::move(rows), done.GetCallback());
    ASSERT_TRUE(done.Wait());
  }
  ASSERT_EQ(Passwords(home_), a() ? expected : Secrets());
  Meet("prepared 1000");

  CheckWindow("1000 logins", [&] {
    JoinDevices(true);
    ExpectLogins(home_, expected, 120);
    Meet("received 1000");
  });
  EXPECT_EQ(Passwords(home_), expected);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Forms) {
  WebRound(WebRows::Kind::kForms);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsQuit) {
  WebRestart(WebRows::Kind::kForms, WebStep::kQuit);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsReturn) {
  WebRestart(WebRows::Kind::kForms, WebStep::kReturn);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsSeed) {
  WebRestart(WebRows::Kind::kForms, WebStep::kSeed);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsRestart) {
  WebRestart(WebRows::Kind::kForms, WebStep::kRestart);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsEmpty) {
  WebRestart(WebRows::Kind::kForms, WebStep::kEmpty);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_FormsBulk) {
  WebBulk(WebRows::Kind::kForms);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Addresses) {
  WebRound(WebRows::Kind::kAddresses);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesQuit) {
  WebRestart(WebRows::Kind::kAddresses, WebStep::kQuit);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesReturn) {
  WebRestart(WebRows::Kind::kAddresses, WebStep::kReturn);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesSeed) {
  WebRestart(WebRows::Kind::kAddresses, WebStep::kSeed);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesRestart) {
  WebRestart(WebRows::Kind::kAddresses, WebStep::kRestart);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesEmpty) {
  WebRestart(WebRows::Kind::kAddresses, WebStep::kEmpty);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_AddressesBulk) {
  WebBulk(WebRows::Kind::kAddresses);
}

// Used with an older binary before the history switch. Both processes
// must see precisely the same two visits before either quits.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistorySeed) {
  const GURL page("https://history.test/earlier");
  auto* history = History(home_);
  StoreWrites writes(home_, "History");
  history->AddPage(page, base::Time::Now() - base::Minutes(a() ? 2 : 3),
                   history::SOURCE_BROWSED);
  ASSERT_EQ(VisitCount(home_, page), 1u);
  JoinDevices(true);
  ASSERT_TRUE(writes.Wait([&] { return VisitCount(home_, page) == 2; },
                          base::Seconds(45)));
  Meet("both have two visits");
  Write("history-profile." + role_ + ".txt",
        home_->GetPath().BaseName().value());
}

// Used immediately after HistorySeed on the same account and both profiles.
// Exchange two new visits first so that an old count can't pass the test.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryUpgrade) {
  const GURL page("https://history.test/earlier");
  ASSERT_EQ(VisitCount(home_, page), 2u);
  JoinDevices(false);
  HistoryEvents changes(History(home_));
  const GURL mine("https://history.test/" + role_);
  const GURL other(a() ? "https://history.test/b" : "https://history.test/a");
  History(home_)->AddPage(mine, base::Time::Now(), history::SOURCE_BROWSED);
  ASSERT_TRUE(changes.Wait([&] { return VisitCount(home_, other) == 1; }));
  Meet("new visits arrived");
  EXPECT_EQ(VisitCount(home_, page), 2u);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_History) {
  auto* service = History(home_);
  HistoryEvents changes(service);
  const GURL old("https://history.test/old");
  const GURL recent("https://history.test/recent");
  const GURL one("https://history.test/one");
  const GURL two("https://history.test/two");
  const GURL three("https://history.test/three");
  const GURL other("https://history.test/other");
  auto put = [&](const GURL& page, base::Time time) {
    service->AddPage(page, time, history::SOURCE_BROWSED);
  };
  auto has = [&](const GURL& page, size_t count) {
    return VisitCount(home_, page) == count;
  };
  auto check = [&](const GURL& page, size_t count) {
    EXPECT_TRUE(changes.Wait([&] { return has(page, count); })) << page;
    EXPECT_EQ(VisitCount(home_, page), count);
  };
  auto second = (base::Time::Now() - base::Minutes(10))
                    .InMillisecondsSinceUnixEpoch() / 1000;
  Meet("same second", base::NumberToString(second));
  int64_t shared = second;
  if (!a())
    ASSERT_TRUE(base::StringToInt64(*Theirs("same second"), &shared));
  put(recent, base::Time::FromMillisecondsSinceUnixEpoch(shared * 1000) + base::Milliseconds(a() ? 20 : 40));
  if (a())
    put(old, base::Time::Now() - base::Hours(2));
  ASSERT_TRUE(has(recent, 1));
  JoinDevices(true);
  check(recent, 2);
  check(old, 1);
  Meet("both origins");
  Measure("page visit", a(), [&] { put(one, base::Time::Now()); },
          [&] { check(one, 1); });
  Measure("delete page", !a(), [&] { service->DeleteURLs({one}); },
          [&] { check(one, 0); });
  if (a())
    put(two, base::Time::Now());
  else
    put(three, base::Time::Now());
  check(two, 1);
  check(three, 1);
  Meet("pages selected");
  if (a())
    ASSERT_EQ(Ask("offline"), "done");
  Meet("both offline");
  if (a()) {
    service->DeleteURLs({two, three});
    check(two, 0);
    check(three, 0);
  }
  Meet("deleted two");
  if (!a()) {
    put(two, base::Time::Now());
    put(other, base::Time::Now());
    check(two, 2);
    check(other, 1);
  }
  Meet("new visit while offline");
  if (a())
    ASSERT_EQ(Ask("online"), "done");
  check(two, 1);
  check(three, 0);
  check(other, 1);
  Meet("new visit kept");

  auto clear = [&](base::Time from) {
    auto* remover = home_->GetBrowsingDataRemover();
    content::BrowsingDataRemoverCompletionObserver done(remover);
    remover->RemoveAndReply(from, base::Time::Max(),
                            chrome_browsing_data_remover::DATA_TYPE_HISTORY,
                            content::BrowsingDataRemover::ORIGIN_TYPE_UNPROTECTED_WEB,
                            &done);
    done.BlockUntilCompletion();
    EXPECT_EQ(done.failed_data_types(), 0u);
  };
  Measure("last hour", !a(),
          [&] { clear(base::Time::Now() - base::Hours(1)); },
          [&] {
            check(recent, 0);
            check(two, 0);
            check(other, 0);
            EXPECT_TRUE(has(old, 1));
          });
  Measure("all time", a(), [&] { clear(base::Time()); },
          [&] { check(old, 0); });
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryBulk) {
  auto* service = History(home_);
  HistoryEvents changes(service);
  const GURL page("https://history.test/10000");
  const auto first = base::Time::Now() - base::Days(1);
  if (a()) {
    for (int i = 0; i < 10000; ++i)
      service->AddPage(page, first + base::Seconds(i), history::SOURCE_BROWSED);
    ASSERT_EQ(VisitCount(home_, page), 10000u);
  }
  Meet("prepared 10000");
  CheckWindow("10000 visits", [&] {
    JoinDevices(true);
    EXPECT_TRUE(changes.Wait([&] { return VisitCount(home_, page) == 10000; },
                             base::Seconds(180)));
    EXPECT_EQ(VisitCount(home_, page), 10000u);
    Meet("received 10000");
  });
}

// Returning from the test makes Chromium quit normally. Read on B only
// after A's process has exited, without giving A another chance to upload.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryOnExit) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  const GURL visit("https://history.test/last");
  if (a()) {
    Browser* host = AddBoundSpace(kSchool);
    ASSERT_TRUE(host);
    Meet("space joined");
    AddTab(host, true);
    ASSERT_TRUE(content::NavigateToURL(
        host->tab_strip_model()->GetActiveWebContents(),
        embedded_https_test_server().GetURL("a.test", "/home")));
    History(home_)->AddPage(visit, base::Time::Now(), history::SOURCE_BROWSED);
    ASSERT_EQ(Ask("pending visit and tab"), "done");
    return;
  }
  ASSERT_TRUE(Until([&] { return Space(kSchool).has_value(); }));
  Meet("space joined");
  ASSERT_EQ(Ask("a exited"), "done");
  EXPECT_TRUE(Until([&] { return VisitCount(home_, visit) == 1; }, 10));
  EXPECT_TRUE(Until([&] {
    NSArray* devices = ListDevices();
    Close();
    for (NSDictionary* device in devices) {
      for (NSDictionary* tab in device[@"tabs"]) {
        if ([tab[@"url"] hasSuffix:@"/home"])
          return true;
      }
    }
    return false;
  }, 10));
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryHungServer) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  if (a()) {
    ASSERT_EQ(Ask("offline"), "done");
    const GURL visit("https://history.test/last");
    History(home_)->AddPage(visit, base::Time::Now(), history::SOURCE_BROWSED);
    ASSERT_EQ(VisitCount(home_, visit), 1u);
    Write("leaving.a", "");
    return;
  }
  ASSERT_TRUE(Until([&] { return Theirs("leaving").has_value(); }));
  const auto start = base::TimeTicks::Now();
  ASSERT_EQ(Ask("a exited"), "done");
  // Includes closing the windows and Chromium's own process teardown.
  EXPECT_LT(base::TimeTicks::Now() - start, base::Seconds(5));
  ASSERT_EQ(Ask("online"), "done");
}

// Across an update of Chromium. A release finds its session in the Keychain
// at the start. The lab keeps none, so these two hand it over in a file. The
// account is made up and the server is on this computer.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_UpgradeSeed) {
  ASSERT_NO_FATAL_FAILURE(InstallExtension());
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    for (const auto& [id, key, name] :
         {std::tuple(std::string(kSchool), profile_key_, "School"),
          std::tuple(std::string(kOffice), std::string(kWork), "Office")}) {
      base::test::TestFuture<Status> added;
      service_->CreateDetachedSpace(id, key, name, "📚", added.GetCallback());
      ASSERT_EQ(added.Get(), Status::kOk);
    }
  }
  ASSERT_TRUE(Until([&] {
    return ProfileWithId(kWork) && Space(kSchool) && Space(kOffice) &&
           Loaded(ProfileWithId(kWork));
  })) << Everything();
  Meet("second profile");
  const auto home = Kinds(home_, "Home", kSchool);
  const auto work = Kinds(ProfileWithId(kWork), "Work", kOffice);
  if (a()) {
    Put(home, "one");
    Put(work, "one");
  }
  Meet("all is one");
  if (!a()) {
    Arrives(home, "one");
    Arrives(work, "one");
  }
  const GURL page("https://history.test/" + role_);
  const GURL other(a() ? "https://history.test/b" : "https://history.test/a");
  History(home_)->AddPage(page, base::Time::Now(), history::SOURCE_BROWSED);
  EXPECT_TRUE(Until([&] { return VisitCount(home_, other) == 1; }));
  Same("seeded");
  KeepForUpdate();
}

// The start after the update, and any later one. Nobody signs in, nothing is
// gone or there twice, and what this device has isn't sent again. Then each
// kind takes both ways once more.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_UpgradeReturn) {
  const std::string before = File(Kept("everything")).value_or("");
  ASSERT_FALSE(before.empty());
  extension_ = extensions::ExtensionRegistry::Get(home_)->GetInstalledExtension(
      kExtension);
  if (!extension_)
    ASSERT_NO_FATAL_FAILURE(InstallExtension());
  // The other profile loads when one of its spaces is wanted.
  base::test::TestFuture<Status> wanted;
  service_->EnsureSpaceHost(kOffice, wanted.GetCallback());
  EXPECT_EQ(wanted.Get(), Status::kOk);
  EXPECT_TRUE(Until([&] { return Everything() == before; }))
      << "Before it's connected:\n"
      << Everything() << "\ninstead of\n"
      << before;
  Meet("started again");
  if (a())
    ASSERT_EQ(Ask("watch"), "done");
  Meet("uploads are watched");

  const std::string text = File(Kept("session")).value_or("");
  NSDictionary* record = [NSJSONSerialization
      JSONObjectWithData:[NSData dataWithBytes:text.data() length:text.size()]
                 options:0
                   error:nil];
  ASSERT_TRUE(record[@"session"]);
  Open();
  Close();
  [account_ setValue:record forKey:@"record"];
  [account_ performSelector:NSSelectorFromString(@"start")];
  Connected();
  EXPECT_EQ(DeviceId(), base::SysNSStringToUTF8(record[@"device"][@"id"]));
  Meet("connected again");
  // Longer than any change waits before it's sent.
  Pause(base::Seconds(20));
  EXPECT_EQ(Everything(), before);
  printf("SYNC %s sent at the start: %s\n", role_.c_str(),
         Ask("sent " + DeviceId()).c_str());
  fflush(stdout);
  EXPECT_EQ(Devices(), 2u);
  for (const char* page : {"https://history.test/a", "https://history.test/b"})
    EXPECT_EQ(VisitCount(home_, GURL(page)), 1u) << page;
  Meet("nothing changed");

  auto home = Kinds(home_, "Home", kSchool);
  auto work = Kinds(ProfileWithId(kWork), "Work", kOffice);
  const std::string next = home.front().get() == "one" ? "two" : "one";
  if (next == "one") {
    // These only add to what is there, so they can't go back to "one".
    for (auto* kinds : {&home, &work}) {
      std::erase_if(*kinds, [](const Kind& kind) {
        return kind.name.ends_with(" order of bookmarks") ||
               kind.name.ends_with(" Split View of four") ||
               kind.name.ends_with(" history") ||
               kind.name.ends_with(" contact suggestion") ||
               kind.name.ends_with(" dictionary word");
      });
    }
  }
  Meet("next is " + next);
  if (a())
    Put(home, next);
  else
    Put(work, next);
  Meet("changed after the update");
  Arrives(a() ? work : home, next);
  Same("agree after the update");
  KeepForUpdate();
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryQuit) {
  const GURL page("https://history.test/offline");
  auto* service = History(home_);
  HistoryEvents changes(service);
  if (a())
    service->AddPage(page, base::Time::Now(), history::SOURCE_BROWSED);
  JoinDevices(true);
  ASSERT_TRUE(changes.Wait([&] { return VisitCount(home_, page) == 1; }));
  Meet("both have page");
  if (a()) {
    ASSERT_EQ(Ask("watch"), "done");
    ASSERT_EQ(Ask("offline"), "done");
    service->DeleteURLs({page});
    ASSERT_EQ(VisitCount(home_, page), 0u);
    Write("quitting.a", "");
    base::Process::TerminateCurrentProcessImmediately(0);
  }
  ASSERT_TRUE(Until([&] { return Theirs("quitting").has_value(); }));
  EXPECT_EQ(VisitCount(home_, page), 1u);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_HistoryReturn) {
  const GURL page("https://history.test/offline");
  HistoryEvents changes(History(home_));
  EXPECT_EQ(VisitCount(home_, page), a() ? 0u : 1u);
  JoinDevices(false);
  ASSERT_TRUE(changes.Wait([&] { return VisitCount(home_, page) == 0; }));
  Meet("offline deletion arrived");
  EXPECT_EQ(VisitCount(home_, page), 0u);
}

class TangentPaymentPolicyTest : public TangentWorkspacePresentationTest {
 protected:
  void SetUpInProcessBrowserTestFixture() override {
    TangentWorkspacePresentationTest::SetUpInProcessBrowserTestFixture();
    provider_.SetDefaultReturns(true, true);
    policy::BrowserPolicyConnector::SetPolicyProviderForTesting(&provider_);
    policy::PolicyMap policies;
    policies.Set("AutofillCreditCardEnabled", policy::POLICY_LEVEL_MANDATORY,
                 policy::POLICY_SCOPE_USER, policy::POLICY_SOURCE_CLOUD,
                 base::Value(false), nullptr);
    provider_.UpdateChromePolicy(policies);
  }

 private:
  testing::NiceMock<policy::MockConfigurationPolicyProvider> provider_;
};

IN_PROC_BROWSER_TEST_F(TangentPaymentPolicyTest,
                       RecordsPaymentsWhileDeliveryIsBlockedAtStartup) {
  auto* profile = browser()->GetProfile();
  ASSERT_FALSE(StoreSync::PaymentsAllowed(*profile->GetPrefs()));
  auto service = WebDataServiceFactory::GetAutofillWebDataForProfile(
      profile, ServiceAccessType::IMPLICIT_ACCESS);
  ASSERT_TRUE(service);
  base::test::TestFuture<bool> installed;
  service->GetAutofillBackend(base::BindOnce(
      [](scoped_refptr<autofill::AutofillWebDataService> service,
         base::OnceCallback<void(bool)> reply, autofill::AutofillWebDataBackend*) {
        std::move(reply).Run(PaymentRecorder::From(*service) != nullptr);
      },
      service, installed.GetSequenceBoundCallback()));
  EXPECT_TRUE(installed.Get());
  EXPECT_FALSE(StoreSync::PaymentsAllowed(*profile->GetPrefs()));
}

class TangentSyncPolicyTest : public TangentSyncDevicesTest {
 protected:
  void SetUpInProcessBrowserTestFixture() override {
    TangentSyncDevicesTest::SetUpInProcessBrowserTestFixture();
    provider_.SetDefaultReturns(true, true);
    policy::BrowserPolicyConnector::SetPolicyProviderForTesting(&provider_);
  }

  void ForceOff(const char* name) {
    policy::PolicyMap policies;
    if (name) {
      policies.Set(name, policy::POLICY_LEVEL_MANDATORY, policy::POLICY_SCOPE_USER,
                   policy::POLICY_SOURCE_CLOUD, base::Value(false), nullptr);
    }
    provider_.UpdateChromePolicy(policies);
  }

 private:
  testing::NiceMock<policy::MockConfigurationPolicyProvider> provider_;
};

IN_PROC_BROWSER_TEST_F(TangentSyncPolicyTest, DISABLED_Settings) {
  constexpr char kTrack[] = "enable_do_not_track";
  constexpr char kHome[] = "browser.show_home_button";
  auto* prefs = home_->GetPrefs();
  if (a()) {
    prefs->SetBoolean(kTrack, true);
  } else {
    ForceOff("ShowHomeButton");
    ASSERT_TRUE(prefs->IsManagedPreference(kHome));
  }
  JoinDevices(true);
  ASSERT_TRUE(Until([&] { return prefs->GetBoolean(kTrack); }));
  Measure("protected preference", a(), [&] { prefs->SetBoolean(kHome, true); },
          [&] {
            ASSERT_TRUE(Until([&] {
              const auto* value = prefs->GetUserPrefValue(kHome);
              return value && value->is_bool() && value->GetBool();
            }));
            EXPECT_EQ(prefs->GetBoolean(kHome), a());
          });
  if (!a()) {
    ForceOff(nullptr);
    ASSERT_TRUE(Until([&] { return prefs->GetBoolean(kHome); }));
  }
  auto* theme = ThemeServiceFactory::GetForProfile(home_);
  constexpr SkColor kColor = SkColorSetRGB(57, 85, 162);
  Measure("theme", !a(), [&] { theme->SetUserColor(kColor); }, [&] {
    ASSERT_TRUE(Until([&] {
      return theme->GetThemeID() == ThemeService::kUserColorThemeID &&
             theme->GetUserColor() == kColor;
    }));
  });
  auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(home_);
  auto* rules = HostContentSettingsMapFactory::GetForProfile(home_);
  const GURL site("https://asks.test/");
  for (bool set : {true, false}) {
    const double level = set ? blink::ZoomFactorToZoomLevel(1.5)
                             : zoom->GetDefaultZoomLevel();
    Measure(set ? "site zoom" : "reset zoom", set == a(),
            [&] { zoom->SetZoomLevelForHost("zoom.test", level); }, [&] {
              ASSERT_TRUE(Until([&] {
                return blink::ZoomValuesEqual(
                    zoom->GetZoomLevelForHostAndScheme("https", "zoom.test"),
                    level);
              }));
            });
    Measure(set ? "permission" : "reset permission", set != a(), [&] {
      rules->SetContentSettingCustomScope(
          ContentSettingsPattern::FromURLNoWildcard(site),
          ContentSettingsPattern::Wildcard(), ContentSettingsType::NOTIFICATIONS,
          set ? CONTENT_SETTING_BLOCK : CONTENT_SETTING_DEFAULT);
    }, [&] {
      ASSERT_TRUE(Until([&] {
        return rules->GetContentSetting(site, site, ContentSettingsType::NOTIFICATIONS) ==
               (set ? CONTENT_SETTING_BLOCK : CONTENT_SETTING_ASK);
      }));
    });
  }
  if (a()) {
    ASSERT_EQ(Ask("offline"), "done");
  }
  Meet("settings offline");
  prefs->ClearPref(a() ? kHome : kTrack);
  Meet("settings cleared");
  if (a()) {
    ASSERT_EQ(Ask("online"), "done");
  }
  ASSERT_TRUE(Until([&] {
    return !prefs->GetUserPrefValue(kHome) && !prefs->GetUserPrefValue(kTrack);
  }, 60));
  Meet("both files updated");
}

// Simulate a session saved before the browser asked about cookies. Only
// change the disposable lab record, while policy has stopped the connection.
IN_PROC_BROWSER_TEST_F(TangentSyncPolicyTest, DISABLED_PaymentDefaults) {
  JoinDevices(true);
  auto* prefs = home_->GetPrefs();
  prefs->SetBoolean(syncer::prefs::internal::kSyncManaged, true);
  ASSERT_TRUE(Until([&] { return [Says() isEqual:@"Waiting for eligible profiles."]; }));
  NSMutableDictionary* record = [[account_ valueForKey:@"record"] mutableCopy];
  ASSERT_TRUE(record[@"session"]);
  if (a()) {
    record[@"protected"] = @{@"cookies" : @YES, @"except" : @[], @"payments" : @NO};
  } else {
    [record removeObjectForKey:@"protected"];
  }
  [account_ setValue:record forKey:@"record"];
  auto& payments = Data(home_).payments_data_manager();
  if (a()) {
    SetCookie(home_, "shop.test", "local");
    SetPassword(home_, "sample", "secret");
    autofill::CreditCard card(base::Uuid::GenerateRandomV4().AsLowercaseString());
    card.SetNumber(u"4111111111111111");
    card.SetExpirationMonth(4);
    card.SetExpirationYear(2031);
    payments.AddCreditCard(card);
  }
  Meet("before reconnect");
  prefs->ClearPref(syncer::prefs::internal::kSyncManaged);
  ASSERT_TRUE(Until([&] { return [Says() hasPrefix:@"Connected"]; }));
  ExpectLogins(home_, {{"sample", "secret"}});
  ASSERT_TRUE(Until([&] { return payments.GetLocalCreditCards().size() == 1; }));
  Meet("password and card");
  // Wait for a full account exchange in each direction before checking the jar.
  AddLink(home_, "https://" + role_ + ".test/", "Here");
  ASSERT_TRUE(Until([&] { return Link(home_, a() ? "https://b.test/" : "https://a.test/"); }));
  EXPECT_EQ(Cookie(home_, "shop.test"), a() ? "local" : "");
}

IN_PROC_BROWSER_TEST_F(TangentSyncPolicyTest, DISABLED_Payments) {
  auto& book = Data(home_).address_data_manager();
  auto& payments = Data(home_).payments_data_manager();
  autofill::AutofillProfile billing(autofill::AddressCountryCode("US"));
  billing.SetRawInfo(autofill::NAME_FULL, u"Ada Sample");
  billing.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS, u"123 Test Street");
  billing.SetRawInfo(autofill::ADDRESS_HOME_ZIP, u"10001");
  billing.FinalizeAfterImport();
  book.AddProfile(billing);
  ASSERT_TRUE(Until([&] { return book.GetProfileByGUID(billing.guid()); }));
  Write("billing." + role_, billing.guid());
  if (a()) {
    autofill::CreditCard initial(base::Uuid::GenerateRandomV4().AsLowercaseString());
    initial.SetNumber(u"4111111111111111");
    initial.SetExpirationMonth(4);
    initial.SetExpirationYear(2031);
    initial.set_billing_address_id(billing.guid());
    initial.SetNickname(u"First");
    payments.AddCreditCard(initial);
    autofill::Iban bank{autofill::Iban::Guid(
        base::Uuid::GenerateRandomV4().AsLowercaseString())};
    bank.set_value(u"DE89370400440532013000");
    bank.set_nickname(u"First");
    Web(home_)->AddLocalIban(bank);
    payments.Refresh();
  } else {
    ForceOff("AutofillAddressEnabled");
    ASSERT_TRUE(autofill::prefs::IsAutofillProfileManaged(home_->GetPrefs()));
  }
  auto card = [&]() -> const autofill::CreditCard* {
    auto rows = payments.GetLocalCreditCards();
    EXPECT_LE(rows.size(), 1u);
    return rows.empty() ? nullptr : rows.front();
  };
  auto bank = [&]() -> const autofill::Iban* {
    auto rows = payments.GetLocalIbans();
    EXPECT_LE(rows.size(), 1u);
    return rows.empty() ? nullptr : rows.front();
  };
  JoinDevices(true);
  auto other = Theirs("billing");
  ASSERT_TRUE(other);
  ASSERT_NE(*other, billing.guid());
  ASSERT_TRUE(Until([&] { return card() && bank(); }));
  if (!a()) {
    EXPECT_TRUE(card()->billing_address_id().empty());
    EXPECT_TRUE(card()->cvc().empty());
    ForceOff(nullptr);
  }
  ASSERT_TRUE(Until([&] {
    return card() && bank() && card()->billing_address_id() == billing.guid();
  }));
  EXPECT_EQ(book.GetProfiles().size(), 1u);
  Meet("billing linked");
  if (a()) {
    ASSERT_EQ(Ask("offline"), "done");
  }
  Meet("payment edits offline");
  if (a()) {
    auto changed = *card();
    changed.SetNickname(u"Second");
    payments.UpdateCreditCard(changed);
    ASSERT_TRUE(Until([&] { return card() && card()->nickname() == u"Second"; }));
  } else {
    auto changed = *bank();
    changed.set_nickname(u"Second");
    Web(home_)->UpdateLocalIban(changed);
    payments.Refresh();
    ASSERT_TRUE(Until([&] { return bank() && bank()->nickname() == u"Second"; }));
  }
  Meet("payments stored");
  if (a()) {
    ASSERT_EQ(Ask("online"), "done");
  }
  ASSERT_TRUE(Until([&] {
    return card() && bank() && card()->nickname() == u"Second" &&
           bank()->nickname() == u"Second";
  }, 60));
  if (!a()) {
    ForceOff("AutofillCreditCardEnabled");
    ASSERT_TRUE(autofill::prefs::IsAutofillCreditCardManaged(home_->GetPrefs()));
  }
  Meet("policy blocks payments");
  if (a()) {
    auto changed = *card();
    changed.SetNickname(u"Third");
    payments.UpdateCreditCard(changed);
    home_->GetPrefs()->SetBoolean("enable_do_not_track", true);
  } else {
    ASSERT_TRUE(Until([&] { return home_->GetPrefs()->GetBoolean("enable_do_not_track"); }));
    ASSERT_TRUE(card());
    EXPECT_EQ(card()->nickname(), u"Second");
    ForceOff(nullptr);
  }
  ASSERT_TRUE(Until([&] { return card() && card()->nickname() == u"Third"; }));
  Meet("policy lifted");
  Measure("remove card", a(), [&] { payments.RemoveByGUID(card()->guid()); },
          [&] { ASSERT_TRUE(Until([&] { return !card() && bank(); })); });
  // Hiding suggestions is a personal setting. It leaves the store connected.
  if (!a()) {
    home_->GetPrefs()->SetBoolean(autofill::prefs::kAutofillCreditCardEnabled,
                                 false);
    ASSERT_FALSE(autofill::prefs::IsAutofillCreditCardManaged(home_->GetPrefs()));
  }
  Meet("hidden suggestions");
  if (a()) {
    autofill::CreditCard fresh(base::Uuid::GenerateRandomV4().AsLowercaseString());
    fresh.SetNumber(u"4242424242424242");
    fresh.SetExpirationMonth(12);
    fresh.SetExpirationYear(2035);
    payments.AddCreditCard(fresh);
  }
  ASSERT_TRUE(Until([&] { return card() && bank(); }));
  Meet("new card with suggestions off");
  if (a()) {
    Open();
    Click(@"Sign out of this Mac");
    Click(@"Keep data on this Mac");
    ASSERT_TRUE(Until([&] { return SheetText().find("Signed out.") != std::string::npos; }));
    Close();
    EXPECT_TRUE(bank());
  }
  Meet("local bank retained");
}

IN_PROC_BROWSER_TEST_F(TangentSyncPolicyTest, DISABLED_PaymentFailure) {
  JoinDevices(true);
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
  }
  ASSERT_TRUE(Until([&] { return ProfileWithId(kWork) && Loaded(ProfileWithId(kWork)); }));
  if (!a()) {
    auto service = Web(ProfileWithId(kWork));
    service->GetAutofillBackend(base::BindOnce(
        [](scoped_refptr<autofill::AutofillWebDataService> service,
           autofill::AutofillWebDataBackend*) {
          auto* recorder = PaymentRecorder::From(*service);
          ASSERT_TRUE(recorder);
          recorder->change_processor()->ReportError(
              {FROM_HERE, syncer::ModelError::Type::kAutofillWalletFailedToLoadDatabase});
        },
        service));
    Open();
    ASSERT_TRUE(Until([&] {
      return SheetText().find("Payment cards and IBANs stopped syncing") != std::string::npos;
    })) << SheetText();
    Close();
  }
  Meet("work payment error");
  if (a()) {
    auto* manager = g_browser_process->profile_manager();
    manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
        manager->user_data_dir().AppendASCII(kWork), base::DoNothing(),
        ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
    ASSERT_TRUE(Until([&] { return ProfileTitle(kWork).empty(); }));
    AddLink(home_, "https://after-removal.test/", "After removal");
  } else {
    ASSERT_TRUE(Until([&] { return Link(home_, "https://after-removal.test/"); }));
    EXPECT_FALSE(ProfileTitle(kWork).empty());
    ForceOff("AutofillCreditCardEnabled");
    ASSERT_TRUE(Until([&] { return ProfileTitle(kWork).empty(); }));
  }
  Meet("profile released");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Services) {
  auto* words =
      SpellcheckServiceFactory::GetForContext(home_)->GetCustomDictionary();
  auto* search = TemplateURLServiceFactory::GetForProfile(home_);
  auto* toolbar = ToolbarActionsModel::Get(home_);
  auto* pending = extensions::PendingExtensionManager::Get(home_);
  auto* registry = extensions::ExtensionRegistry::Get(home_);
  const auto kinds = Kinds(home_, "Home", kSchool);
  const auto& data = HomeKind(kinds, "what an extension saved");
  const auto& shortcut = HomeKind(kinds, "search shortcut");
  auto engine = [&] { return search->GetTemplateURLForKeyword(u"synced"); };
  if (a()) {
    ASSERT_NO_FATAL_FAILURE(InstallExtension());
    data.put("one");
    EXPECT_EQ(data.get(), "one");
    toolbar->SetActionVisibility(kExtension, true);
    words->AddWord("tangentone");
    shortcut.put("one");
    ASSERT_TRUE(engine());
    search->SetUserSelectedDefaultSearchProvider(engine());
  }
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  ASSERT_TRUE(Until([&] {
    return words->HasWord("tangentone") && engine() &&
           search->GetDefaultSearchProvider() == engine();
  }));
  if (!a()) {
    ASSERT_TRUE(Until([&] { return pending->GetById(kExtension); }));
    ASSERT_FALSE(registry->GetInstalledExtension(kExtension));
    ASSERT_TRUE(pending->Remove(kExtension));
    ASSERT_NO_FATAL_FAILURE(InstallExtension());
    ASSERT_TRUE(Until([&] { return data.get() == "one"; }));
    ASSERT_TRUE(Until([&] { return toolbar->IsActionPinned(kExtension); }));
  }
  Meet("installed after data");
  if (a()) {
    ASSERT_EQ(Ask("offline"), "done");
  }
  Meet("services offline");
  if (a()) {
    words->RemoveWord("tangentone");
    words->AddWord("tangenttwo");
    ASSERT_TRUE(words->HasWord("tangenttwo"));
  } else {
    data.put("two");
    shortcut.put("two");
    ASSERT_EQ(data.get(), "two");
    ASSERT_EQ(shortcut.get(), "two");
  }
  Meet("local service edits");
  if (a()) {
    ASSERT_EQ(Ask("online"), "done");
  }
  ASSERT_TRUE(Until([&] {
    return words->HasWord("tangenttwo") && !words->HasWord("tangentone") &&
           shortcut.get() == "two" && data.get() == "two";
  }, 60));
  Meet("services caught up");
  Measure("extension value removal", a(), data.remove, [&] {
    ASSERT_TRUE(Until([&] { return data.get().empty(); }));
  });
  Measure("extension uninstall", !a(), [&] {
    extensions::ExtensionRegistrar::Get(home_)->UninstallExtension(
        kExtension, extensions::UNINSTALL_REASON_USER_INITIATED, nullptr);
  }, [&] {
    ASSERT_TRUE(Until([&] { return !registry->GetInstalledExtension(kExtension); }));
  });
  EXPECT_FALSE(pending->GetById(kExtension));
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_ServicePause) {
  PausedServices(false);
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_ServiceReturn) {
  PausedServices(true);
}

IN_PROC_BROWSER_TEST_F(TangentSyncPolicyTest, DISABLED_ServiceReplacement) {
  ASSERT_NO_FATAL_FAILURE(InstallExtension());
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  auto* prefs = home_->GetPrefs();
  if (a()) {
    prefs->SetBoolean(syncer::prefs::internal::kSyncManaged, true);
    ASSERT_TRUE(Until([&] {
      return [Says() isEqual:@"Waiting for eligible profiles."];
    }));
    extensions::ExtensionRegistrar::Get(home_)->UninstallExtension(
        kExtension, extensions::UNINSTALL_REASON_USER_INITIATED, nullptr);
    EXPECT_EQ(prefs->GetDict("tangent.extension_removals").FindBool(kExtension),
              true);
  }
  Meet("unsent uninstall");
  Open();
  Click(@"Sign out of this Mac");
  Click(@"Keep data on this Mac");
  ASSERT_TRUE(Until([&] {
    return SheetText().find("Signed out.") != std::string::npos;
  }));
  Close();
  prefs->ClearPref(syncer::prefs::internal::kSyncManaged);
  // Model a copied profile without the original Mac's account record.
  // With the record, the app refuses a different account in this directory.
  [account_ setValue:nil forKey:@"record"];
  Meet("both left");
  if (!a()) {
    email_ = base::SysUTF8ToNSString(Ask("new account"));
    SignUp();
  }
  Meet("new owner", base::SysNSStringToUTF8(email_));
  if (a()) {
    email_ = base::SysUTF8ToNSString(Theirs("new owner").value());
    SignIn(kPassword);
    auto* pending = extensions::PendingExtensionManager::Get(home_);
    ASSERT_TRUE(Until([&] { return pending->GetById(kExtension); }));
    EXPECT_FALSE(prefs->GetDict("tangent.extension_removals").Find(kExtension));
  }
  Meet("new install requested");
  AddLink(home_, "https://" + role_ + ".test/", "Here");
  ASSERT_TRUE(Until([&] {
    return Link(home_, a() ? "https://b.test/" : "https://a.test/");
  }));
  Meet("both received the other edit");
  if (!a()) {
    EXPECT_TRUE(extensions::ExtensionRegistry::Get(home_)->GetInstalledExtension(
        kExtension));
  }
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_CookieEvents) {
  if (a()) {
    SetCookie(home_, "news.test", "member");
    SetCookie(home_, "other.test", "first");
  }
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  ASSERT_TRUE(Until([&] {
    return Cookie(home_, "news.test") == "member" &&
           Cookie(home_, "other.test") == "first";
  }));
  Meet("shared both sites");
  if (!a()) {
    ClearSite(home_, "news.test");
    SetCookie(home_, "news.test", "visitor");
    SetCookie(home_, "other.test", "second");
  }
  ASSERT_TRUE(Until([&] { return Cookie(home_, "other.test") == "second"; }));
  Meet("renewal arrived");
  EXPECT_EQ(Cookie(home_, "news.test"), a() ? "member" : "visitor");

  if (a())
    SignInToSite("first");
  ASSERT_TRUE(Until([&] { return Cookie(home_, "a.test") == "first"; }));
  Meet("signed in");
  if (a())
    Visit("/out");
  ASSERT_TRUE(Until([&] { return Cookie(home_, "a.test").empty(); }));
  Meet("signed out");
  if (a())
    SignInToSite("second");
  ASSERT_TRUE(Until([&] { return Cookie(home_, "a.test") == "second"; }));
  Meet("signed in again");
  if (!a()) {
    Visit("/out");
    Open();
    const auto notice = "In " + ProfileTitle(profile_key_) +
        ", a.test isn't shared any more because it kept signing you out.";
    EXPECT_TRUE(Until([&] { return SheetText().contains(notice); }, 10))
        << SheetText();
    Close();
  }
  Meet("refused here");
  EXPECT_EQ(Cookie(home_, "a.test"), a() ? "second" : "");
  EXPECT_EQ(Cookie(home_, "news.test"), a() ? "member" : "visitor");
}

// An open mail page replaces the same cookies all the time. The script lets
// one that was just sent wait 15 seconds here, not 5 minutes.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_CookieRate) {
  if (a())
    SetCookie(home_, "mail.test", "start");
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  ASSERT_TRUE(Until([&] { return Cookie(home_, "mail.test") == "start"; }));
  Meet("shared the mail site");
  if (a()) {
    ASSERT_EQ(Ask("watch"), "done");
    for (int i = 0; i < 240; ++i) {
      for (const char* name : {"sid", "SIDCC", "1PSIDCC"})
        SetCookie(home_, "mail.test", base::NumberToString(i), name);
      Pause(base::Milliseconds(250));
    }
    int uploads = 0;
    ASSERT_TRUE(base::StringToInt(Ask("cookie uploads"), &uploads));
    printf("SYNC a a minute of changes made %d uploads\n", uploads);
    EXPECT_GE(uploads, 1);
    EXPECT_LE(uploads, 7);
  }
  ASSERT_TRUE(
      Until([&] { return Cookie(home_, "mail.test") == "239"; }, 120));
  Meet("the last value arrived");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_NamedSplit) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  Browser* school = a() ? AddBoundSpace(kSchool) : nullptr;
  ASSERT_TRUE(Until([&] { return Space(kSchool).has_value(); }));
  if (!a()) {
    SelectSpace(kSchool);
    base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
    service_->OpenTabInSpace(
        kSchool, embedded_https_test_server().GetURL("a.test", "/guide"),
        opened.GetCallback());
    ASSERT_TRUE(opened.Get());
    base::test::TestFuture<TabSelectionOutcome> selected;
    service_->SelectTab(view_->viewport_id(), *opened.Get(),
                        selected.GetCallback());
    ASSERT_EQ(selected.Get(), TabSelectionOutcome::kSelected);
    auto* local = view_->EffectiveActiveWebContents();
    ASSERT_TRUE(local);
    ASSERT_TRUE(content::WaitForLoadStop(local));
    ASSERT_EQ(local->GetLastCommittedURL().path(), "/guide");
  }
  // Let the catalog upload settle. An unrelated urgent write would
  // otherwise mask the delivery time of a tab opened in an idle space.
  Pause(base::Seconds(4));
  Meet("ready for tab");
  if (a()) {
    ASSERT_TRUE(school);
    const auto start = base::TimeTicks::Now().since_origin().InMicroseconds();
    AddTab(school, true);
    ASSERT_TRUE(content::NavigateToURL(
        school->tab_strip_model()->GetActiveWebContents(),
        embedded_https_test_server().GetURL("a.test", "/home")));
    Write("opened.a", base::NumberToString(start));
  } else {
    ASSERT_TRUE(Until([&] {
      NSArray* devices = ListDevices();
      Close();
      for (NSDictionary* device in devices) {
        for (NSDictionary* row in device[@"tabs"]) {
          if ([row[@"url"] hasSuffix:@"/home"])
            return true;
        }
      }
      return false;
    }, 10));
    const auto end = base::TimeTicks::Now().since_origin();
    int64_t start;
    ASSERT_TRUE(base::StringToInt64(Theirs("opened").value_or(""), &start));
    printf("SYNC b received open tab in %.3f s\n",
           (end - base::Microseconds(start)).InSecondsF());
  }
  Meet("tab delivered");
  if (a()) {
    auto* strip = school->tab_strip_model();
    AddTab(school, true);
    ASSERT_TRUE(content::NavigateToURL(
        strip->GetActiveWebContents(),
        embedded_https_test_server().GetURL("a.test", "/login")));
    ASSERT_EQ(strip->count(), 2);
    ASSERT_TRUE(TangentTabId::SetCustomTitle(strip->GetWebContentsAt(0),
                                             "Read together"));
    strip->AddToNewSplit({0},
                         split_tabs::SplitTabVisualData(
                             split_tabs::SplitTabLayout::kStacked, 0.375),
                         split_tabs::SplitTabCreatedSource::kToolbarButton);
    ASSERT_TRUE(strip->GetSplitForTab(0));
  }
  Meet("split ready");
  if (!a()) {
    std::string first;
    EXPECT_TRUE(Until([&] {
      NSArray* devices = ListDevices();
      Close();
      for (NSDictionary* device in devices) {
        NSArray* rows = device[@"tabs"];
        for (NSUInteger i = 1; i < rows.count; ++i) {
          if ([rows[i - 1][@"url"] hasSuffix:@"/home"] &&
              [rows[i][@"url"] hasSuffix:@"/login"]) {
            first = base::SysNSStringToUTF8(rows[i - 1][@"title"]);
            return first == "Read together";
          }
        }
      }
      return false;
    }, 20)) << first;
    ASSERT_TRUE(view_->EffectiveActiveWebContents());
    EXPECT_EQ(view_->EffectiveActiveWebContents()->GetLastCommittedURL().path(),
              "/guide");
    if (NSString* prefix =
            NSProcessInfo.processInfo.environment[@"TANGENT_SYNC_TAB_CAPTURE"]) {
      control_test::Frames(500);
      ASSERT_TRUE(control_test::ChromeControl(view_, prefix).Save(@"sidebar"));
    }
  }
  Meet("read split");
}

// The list opens while the server is away. Once it's back the list loads by
// itself, but not while nobody can see it.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_DeviceList) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  Browser* school = a() ? AddBoundSpace(kSchool) : nullptr;
  ASSERT_TRUE(Until([&] { return Space(kSchool).has_value(); }));
  Meet("ready");
  if (a())
    ASSERT_EQ(Ask("gone"), "done");
  Meet("server gone");
  if (a()) {
    AddTab(school, true);
    ASSERT_TRUE(content::NavigateToURL(
        school->tab_strip_model()->GetActiveWebContents(),
        embedded_https_test_server().GetURL("a.test", "/home")));
    ASSERT_TRUE(Until([&] { return Theirs("list covered").has_value(); }, 90));
    ASSERT_EQ(Ask("back"), "done");
    Write("server back.a", "");
  } else {
    // The other device's window is in the same place and would cover this one.
    NSRect frame = Owner().frame;
    [Owner() setFrameOrigin:NSMakePoint(NSMinX(frame) + 480, NSMinY(frame))];
    Open();
    NSWindow* const sheet = Sheet();
    auto seen = [&] {
      return (sheet.occlusionState & NSWindowOcclusionStateVisible) != 0;
    };
    ASSERT_TRUE(Until(seen));
    Click(@"Devices and open tabs");
    const char kAway[] = "The server is unavailable. This page loads";
    ASSERT_TRUE(Until([&] { return SheetText().contains(kAway); }))
        << SheetText();
    // It can be closed, and asking again doesn't build another page.
    NSButton* const done = [sheet valueForKey:@"primary"];
    EXPECT_TRUE([done.title isEqual:@"Done"] && done.enabled);
    Pause(base::Seconds(12));
    EXPECT_EQ([sheet valueForKey:@"primary"], done);
    EXPECT_TRUE(SheetText().contains(kAway)) << SheetText();

    NSWindow* const cover =
        [[NSWindow alloc] initWithContentRect:NSInsetRect(sheet.frame, -40, -40)
                                    styleMask:NSWindowStyleMaskBorderless
                                      backing:NSBackingStoreBuffered
                                        defer:NO];
    cover.releasedWhenClosed = NO;
    cover.level = NSStatusWindowLevel;
    [cover orderFrontRegardless];
    ASSERT_TRUE(Until([&] { return !seen(); }));
    // One that was already on its way may still fail.
    Pause(base::Seconds(2));
    Write("list covered.b", "");
    ASSERT_TRUE(Until([&] { return Theirs("server back").has_value(); }));
    Pause(base::Seconds(12));
    EXPECT_EQ([sheet valueForKey:@"primary"], done);
    EXPECT_TRUE(SheetText().contains(kAway)) << SheetText();
    [cover orderOut:nil];
    ASSERT_TRUE(Until([&] { return SheetText().contains("This Mac"); }))
        << SheetText();
    EXPECT_EQ(Sheet(), sheet);
    EXPECT_EQ([[sheet valueForKey:@"devices"] count], 2u);
    Close();
    // Both devices were cut off when this tab was opened on the other one.
    ASSERT_TRUE(Until([&] {
      NSArray* devices = ListDevices();
      Close();
      for (NSDictionary* device in devices) {
        for (NSDictionary* row in device[@"tabs"]) {
          if ([row[@"url"] hasSuffix:@"/home"])
            return true;
        }
      }
      return false;
    }));
  }
  Meet("list loaded");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Archived) {
  ASSERT_TRUE(Until(
      [&] { return Archive().state() == TabArchive::State::kReady; }));
  // From before syncing was turned on, in a space the other one has to get
  // first.
  if (a()) {
    ArchiveTabs({AddPage(AddBoundSpace(kOffice), "early")});
    ASSERT_TRUE(Archived("early"));
  }
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  ASSERT_TRUE(Until([&] { return Archived("early"); }));
  // Each Mac has its own ID for a space from before.
  const auto office = Space(Archived("early")->space_id);
  ASSERT_TRUE(office);
  EXPECT_EQ(office->name, "Test space");
  Browser* school = a() ? AddBoundSpace(kSchool) : nullptr;
  ASSERT_TRUE(Until([&] { return Space(kSchool).has_value(); }));
  Meet("ready to archive");
  if (a()) {
    const auto named = AddPage(school, "named");
    ASSERT_TRUE(TangentTabId::SetCustomTitle(
        TangentTabId::FindInModel(school->tab_strip_model(), Id(named)),
        "Read later"));
    const auto left = AddPage(school, "left");
    const auto right = AddPage(school, "right");
    auto* strip = school->tab_strip_model();
    const int first = strip->GetIndexOfWebContents(
        TangentTabId::FindInModel(strip, Id(left)));
    strip->ActivateTabAt(first + 1);
    strip->AddToNewSplit({first},
                         split_tabs::SplitTabVisualData(
                             split_tabs::SplitTabLayout::kStacked, 0.375),
                         split_tabs::SplitTabCreatedSource::kToolbarButton);
    ASSERT_TRUE(strip->GetSplitForTab(first));
    AddTab(school, true);
    ArchiveTabs({named, left, right});
    ArchiveTabs({AddPage(school, "crossing")});
    ArchiveTabs({AddPage(school, "kept")});
  }
  ASSERT_TRUE(Until([&] {
    return Archived("named") && Archived("left") && Archived("crossing") &&
           Archived("kept");
  }));
  EXPECT_EQ(Archive().entries().size(), 5u);
  EXPECT_EQ(Archived("named")->space_id, kSchool);
  EXPECT_EQ(Archived("named")->pages[0].title, "Read later");
  EXPECT_TRUE(Archived("named")->pages[0].renamed);
  EXPECT_EQ(Archived("kept")->pages[0].title, "Trail guide");
  const ArchivedTab split = *Archived("left");
  ASSERT_EQ(split.pages.size(), 2u);
  EXPECT_EQ(split.pages[1].url.query(), "right");
  EXPECT_TRUE(split.stacked);
  EXPECT_EQ(split.ratio, 0.375);
  const auto when = base::NumberToString(
      Archived("named")->archived.InMillisecondsSinceUnixEpoch());
  Meet("all archived", when);
  EXPECT_EQ(*Theirs("all archived"), when);

  // Bring it back on the other Mac.
  if (!a()) {
    base::test::TestFuture<bool> opened;
    TabArchiver::GetInstance()->Restore(home_, Archived("named")->id(),
                                        view_->viewport_id(),
                                        opened.GetCallback());
    ASSERT_TRUE(opened.Get());
    auto* strip = service_->SpaceHostBrowser(kSchool)->tab_strip_model();
    EXPECT_EQ(TangentTabId::CustomTitle(strip->GetActiveWebContents()),
              u"Read later");
  }
  EXPECT_TRUE(Until([&] { return !Archived("named"); }));
  Meet("brought back");
  EXPECT_EQ(Archive().entries().size(), 4u);

  // Offline, one deletes from its history what the other one still has, and
  // each archives something.
  ASSERT_EQ(a() ? Ask("offline") : "done", "done");
  Meet("offline");
  if (a()) {
    History(home_)->DeleteURLs({Archived("crossing")->pages[0].url});
    EXPECT_TRUE(Until([&] { return !Archived("crossing"); }));
    ArchiveTabs({AddPage(school, "from-a")});
  } else {
    ArchiveTabs({AddPage(service_->SpaceHostBrowser(kSchool), "from-b")});
  }
  Meet("changed offline");
  EXPECT_EQ(!!Archived("crossing"), !a());
  // The deletion must not arrive before the other one has looked.
  Meet("compared offline");
  ASSERT_EQ(a() ? Ask("online") : "done", "done");
  EXPECT_TRUE(Until([&] {
    return Archived("from-a") && Archived("from-b") && !Archived("crossing");
  }));
  EXPECT_EQ(Archive().entries().size(), 5u);
  Meet("agree again");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_ArchivedReturn) {
  ASSERT_TRUE(Until([&] { return Archive().entries().size() == 5; }));
  // Before it's connected again.
  if (a()) {
    Archive().ForgetTab(Archived("kept")->id());
    EXPECT_TRUE(Until([&] { return !Archived("kept"); }));
  } else {
    SelectSpace(kSchool);
    ArchiveTabs({AddPage(service_->SpaceHostBrowser(kSchool), "later")});
  }
  ASSERT_NO_FATAL_FAILURE(JoinDevices(false));
  EXPECT_TRUE(Until([&] { return Archived("later") && !Archived("kept"); }));
  Meet("both returned");
  EXPECT_EQ(Archive().entries().size(), 5u);
  EXPECT_FALSE(Archived("crossing") || Archived("named"));

  // Clearing history on one takes everything on both.
  if (!a()) {
    auto* remover = home_->GetBrowsingDataRemover();
    content::BrowsingDataRemoverCompletionObserver done(remover);
    remover->RemoveAndReply(
        base::Time(), base::Time::Max(),
        chrome_browsing_data_remover::DATA_TYPE_HISTORY,
        content::BrowsingDataRemover::ORIGIN_TYPE_UNPROTECTED_WEB, &done);
    done.BlockUntilCompletion();
  }
  EXPECT_TRUE(Until([&] { return Archive().entries().empty(); }));
  Meet("cleared");
  Pause(base::Seconds(5));
  EXPECT_TRUE(Archive().entries().empty());
  Meet("nothing came back");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_BookmarkMove) {
  ASSERT_NO_FATAL_FAILURE(JoinDevices(true));
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    base::test::TestFuture<Status> added;
    service_->CreateDetachedSpace(kSchool, profile_key_, "School", "📚",
                                  added.GetCallback());
    ASSERT_EQ(added.Get(), Status::kOk);
  }
  ASSERT_TRUE(Until([&] {
    auto space = Space(kSchool);
    return space && space->profile_key.value() == profile_key_ &&
           ProfileWithId(kWork) && Loaded(ProfileWithId(kWork));
  }));
  auto* work = ProfileWithId(kWork);
  auto* home_tabs = TangentSavedTabBridge::GetForProfile(home_);
  const auto school = Id(kSchool);
  const GURL book("https://book.test/");
  const GURL favorite("https://favorite.test/");
  const GURL left("https://notes.test/");
  const GURL right("https://map.test/");
  if (a()) {
    auto folder = home_tabs->CreateFolder(school, "School", u"Reading");
    ASSERT_TRUE(folder);
    auto tab = home_tabs->AddRow(school, "School", book, u"Book", std::nullopt,
                                 base::Uuid::GenerateRandomV4());
    ASSERT_TRUE(tab);
    ASSERT_TRUE(home_tabs->MoveRow(school, *tab, folder, std::nullopt));
    ASSERT_TRUE(home_tabs->CreateSavedSplit(
        school, "School",
        {{left, u"Notes", base::Uuid::GenerateRandomV4()},
         {right, u"Map", base::Uuid::GenerateRandomV4()}},
        SavedSplitLayout::kStacked, 0.375, std::nullopt));
    auto pin = home_tabs->AddRow(school, "School", favorite, u"Library",
                                 std::nullopt, base::Uuid::GenerateRandomV4());
    ASSERT_TRUE(pin);
    ASSERT_TRUE(home_tabs->SetFavorite(school, "School", *pin, true));
  }

  // The favorite belongs to Home throughout. Only the space changes profile.
  auto matches = [&](Profile* owner, Profile* other, const std::u16string& title) {
    auto space = Space(kSchool);
    if (!space || space->profile_key.value() != owner->GetPath().BaseName().value())
      return false;
    for (const auto& url : {book, left, right}) {
      if (Marks(owner)->GetNodesByURL(url).size() != 1 ||
          !Marks(other)->GetNodesByURL(url).empty())
        return false;
    }
    if (Marks(home_)->GetNodesByURL(favorite).size() != 1 ||
        !Marks(work)->GetNodesByURL(favorite).empty() ||
        !std::ranges::any_of(home_tabs->FavoriteRows(), [&](const auto& row) {
          return row.url == favorite && row.title == u"Library" && row.is_favorite;
        }))
      return false;
    auto* tabs = TangentSavedTabBridge::GetForProfile(owner);
    const auto rows = tabs->RowsForSpace(school);
    if (rows.size() != 5 || !rows[0].is_folder || rows[0].title != u"Reading" ||
        rows[1].depth != 1 || rows[1].url != book || rows[1].title != title ||
        !rows[1].tab_id.is_valid() || rows[2].depth != 0 || !rows[2].split_layout)
      return false;
    auto split = tabs->GetSavedSplit(school, rows[2].saved_id);
    return split && split->layout == SavedSplitLayout::kStacked &&
           split->ratio == 0.375 && split->panes.size() == 2 &&
           split->panes[0].url == left && split->panes[1].url == right;
  };
  ASSERT_TRUE(Until([&] { return matches(home_, work, u"Book"); }));
  Meet("school arrived");
  if (a())
    ASSERT_EQ(Ask("offline"), "done");
  Meet("offline for edit");
  if (!a()) {
    const auto rows = home_tabs->RowsForSpace(school);
    ASSERT_EQ(rows.size(), 5u);
    ASSERT_TRUE(home_tabs->RenameNode(school, rows[1].saved_id, u"New edition",
                                      /*expect_folder=*/false));
  }
  Meet("renamed before move");
  if (a()) {
    base::test::TestFuture<RebindSpaceProfileResult> moved;
    service_->RebindSpaceProfile(kSchool, kWork, moved.GetCallback());
    const auto result = moved.Get();
    ASSERT_EQ(result.status, Status::kOk);
    ASSERT_TRUE(result.profile_binding_committed);
    ASSERT_TRUE(matches(work, home_, u"Book"));
    ASSERT_EQ(Ask("online"), "done");
  }
  ASSERT_TRUE(Until([&] { return matches(work, home_, u"New edition"); }));
  Meet("renamed in Work");
  EXPECT_TRUE(matches(work, home_, u"New edition"));
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_First) {
  InstallExtension();
  // Both were used on their own before.
  for (int i = 1; i <= 20; i++) {
    const auto n = role_ + base::NumberToString(i);
    AddLink(home_, "https://" + n + ".test/", n);
  }
  SetPassword(home_, "only " + role_, "secret");
  SetPassword(home_, "shared", "secret of " + role_);
  SetCookie(home_, "a.test", "person-" + role_);
  SetCookie(home_, "news-" + role_ + ".test", "person-" + role_);

  if (a()) {
    SetBulk(1, 8);
    AddLink(home_, "javascript:void(0)", "A bookmarklet");
    const auto key = SignUp();
    EXPECT_GE(key.size(), 20u);
    Write("recovery", key);
    Meet("signed up");
    Meet("signed in");
  } else {
    Meet("signed up");
    SignIn(kPassword);
    Meet("signed in");
  }
  if (HasFatalFailure())
    return;

  // What each had is on both, once. Where both had something else, nothing got
  // lost, and a site keeps the person that it had on each device.
  EXPECT_TRUE(Until([&] {
    return TitleOf(home_, "https://a20.test/") == "a20" &&
           TitleOf(home_, "https://b20.test/") == "b20" &&
           Marks(home_)->bookmark_bar_node()->children().size() == 41 &&
           Passwords(home_).contains("only a") &&
           Passwords(home_).contains("only b") && Bulk() == 8;
  })) << Everything();
  const auto passwords = Passwords(home_);
  EXPECT_EQ(std::ranges::count_if(passwords,
                                  [](const auto& login) {
                                    return login.second.starts_with(
                                        "secret of ");
                                  }),
            2)
      << Everything();
  EXPECT_TRUE(Until([&] {
    return Cookie(home_, "news-a.test") == "person-a" &&
           Cookie(home_, "news-b.test") == "person-b";
  }));
  EXPECT_EQ(Cookie(home_, "a.test"), "person-" + role_);
  Same("joined");

  // Signing out on one device and in as someone else counts everywhere. So
  // does signing out again on the originating Mac.
  if (a()) {
    Visit("/out");
    EXPECT_TRUE(Until([&] { return Cookie(home_, "a.test").empty(); }, 10));
    Pause(base::Seconds(3));
    SignInToSite("person-c");
  }
  EXPECT_TRUE(Until([&] { return Cookie(home_, "a.test") == "person-c"; }))
      << Cookie(home_, "a.test");
  Meet("switched person");
  if (a())
    Visit("/out");
  EXPECT_TRUE(Until([&] { return Cookie(home_, "a.test").empty(); }))
      << Cookie(home_, "a.test");
  EXPECT_TRUE(content::NavigateToURL(
      browser()->tab_strip_model()->GetActiveWebContents(),
      GURL(url::kAboutBlankURL)));
  Meet("signed out of a site");
  // Clearing cookies isn't signing out.
  if (a())
    ClearSite(home_, "news-b.test");
  Meet("cleared a site");
  Pause(base::Seconds(6));
  EXPECT_EQ(Cookie(home_, "news-b.test"), a() ? "" : "person-b");

  // A second profile, and a space in each.
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    for (const auto& [id, key, name] :
         {std::tuple(std::string(kSchool), profile_key_, "School"),
          std::tuple(std::string(kOffice), std::string(kWork), "Office")}) {
      base::test::TestFuture<Status> added;
      service_->CreateDetachedSpace(id, key, name, "📚", added.GetCallback());
      ASSERT_EQ(added.Get(), Status::kOk);
    }
  }
  ASSERT_TRUE(Until([&] {
    return ProfileWithId(kWork) && Space(kSchool) && Space(kOffice) &&
           Loaded(ProfileWithId(kWork));
  })) << Everything();
  EXPECT_EQ(Space(kSchool)->profile_key.value(), profile_key_);
  EXPECT_EQ(Space(kOffice)->profile_key.value(), kWork);
  Meet("second profile");

  // Every kind both ways, in both profiles. They are a step apart, so anything
  // that lands in the wrong profile is the wrong value there.
  const auto home = Kinds(home_, "Home", kSchool);
  const auto work = Kinds(ProfileWithId(kWork), "Work", kOffice);
  if (a())
    Put(home, "one");
  Meet("home one");
  if (!a())
    Arrives(home, "one");
  Meet("home one arrived");
  if (!a()) {
    Put(home, "two");
    Put(work, "one");
  }
  Meet("home two");
  if (a()) {
    Arrives(home, "two");
    Arrives(work, "one");
  }
  Meet("home two arrived");
  Same("both profiles");
  if (a()) {
    Remove(home);
    Put(work, "two");
  }
  Meet("home gone");
  if (!a()) {
    Arrives(home, "");
    Arrives(work, "two");
  }
  Meet("home gone arrived");
  if (!a())
    Remove(work);
  Meet("work gone");
  if (a())
    Arrives(work, "");
  Same("all gone");

  // Without the server both go on working. The later change of the same thing
  // counts, and nobody loses what they changed to someone's earlier deletion.
  Meet("offline", a() ? Ask("offline") : "");
  if (File(root_.AppendASCII("offline.a")) == "done") {
    if (a()) {
      Retitle("https://a1.test/", "from a");
      Retitle("https://a2.test/", "from a");
      RemoveLink(home_, "https://a3.test/");
      RemoveLink(home_, "https://a4.test/");
      AddLink(home_, "https://offline-a.test/", "offline a");
      Pause(base::Seconds(3));
    }
    Meet("a edited");
    if (!a()) {
      EXPECT_EQ(TitleOf(home_, "https://a1.test/"), "a1");
      Retitle("https://a1.test/", "from b");
      Retitle("https://a3.test/", "from b");
      AddLink(home_, "https://offline-b.test/", "offline b");
      Pause(base::Seconds(3));
    }
    Meet("b edited");
    if (a())
      Ask("online");
    Meet("online");
    EXPECT_TRUE(Until(
        [&] {
          return TitleOf(home_, "https://a1.test/") == "from b" &&
                 TitleOf(home_, "https://a2.test/") == "from a" &&
                 TitleOf(home_, "https://a3.test/") == "from b" &&
                 !Link(home_, "https://a4.test/") &&
                 Link(home_, "https://offline-a.test/") &&
                 Link(home_, "https://offline-b.test/");
        },
        120))
        << Everything();
  }
  Same("offline edits");

  // Deleting most passwords asks first. The answer counts on both devices.
  for (bool yes : {false, true}) {
    const std::string answer = yes ? "yes" : "no";
    if (a()) {
      for (const auto& [user, secret] : Passwords(home_)) {
        if (user != "bulk8")
          RemovePassword(home_, user);
      }
      Open();
      EXPECT_TRUE(Until([&] {
        return ButtonTitled(Sheet().contentView, @"Review deletions") != nil;
      })) << SheetText();
      // Nothing has left this device yet.
      Pause(base::Seconds(4));
    }
    Meet("asked " + answer);
    if (!a())
      EXPECT_EQ(Bulk(), 8u);
    Meet("asked " + answer + " and looked");
    if (a()) {
      Click(@"Review deletions");
      Click(yes ? @"Delete on all devices" : @"Bring them back");
      Shows(@"Tangent Sync");
      Close();
    }
    EXPECT_TRUE(Until([&] { return Bulk() == (yes ? 1u : 8u); }))
        << Everything();
    Connected();
    Same("answered " + answer);
  }

  // Open tabs of the other device.
  ASSERT_TRUE(embedded_test_server()->Start());
  const GURL page = embedded_test_server()->GetURL("/title2.html");
  base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
  service_->OpenTabInSpace(kSchool, page, opened.GetCallback());
  EXPECT_TRUE(opened.Get());
  Meet("opened", page.spec());
  const auto theirs = *Theirs("opened");
  std::string list;
  EXPECT_TRUE(Until([&] {
    for (NSDictionary* device in ListDevices()) {
      const size_t tabs = [device[@"tabs"] count];
      if (tabs) {
        Press(ButtonOf(Sheet().contentView, device[@"id"],
                       tabs == 1 ? @"open tab" : @"open tabs"));
      }
    }
    list = SheetText();
    Close();
    return list.find(theirs) != std::string::npos;
  })) << list;
  Meet("saw tabs");

  // Sign out the other device.
  if (a()) {
    const auto with_tab = [&](NSArray<NSDictionary*>* devices) -> NSString* {
      for (NSDictionary* device in devices) {
        for (NSDictionary* tab in device[@"tabs"]) {
          if (base::SysNSStringToUTF8(tab[@"url"]) == theirs)
            return device[@"id"];
        }
      }
      return nil;
    };
    NSArray<NSDictionary*>* devices = ListDevices();
    // This one is first in the list.
    ASSERT_TRUE([devices.firstObject[@"current"] boolValue]);
    NSString* other = with_tab(devices);
    ASSERT_TRUE(other && ![devices.firstObject[@"id"] isEqual:other]);
    Press(ButtonOf(Sheet().contentView, other, @"Sign out"));
    Shows(@"Sign out this device?");
    Fill(@"first", kPassword);
    Next();
    EXPECT_TRUE(Until([&] {
      NSArray<NSDictionary*>* left = [Sheet() valueForKey:@"devices"];
      return [Sheet().title isEqual:@"Devices"] && left.count &&
             !with_tab(left);
    })) << SheetText();
    Close();
    Connected();
  } else {
    EXPECT_TRUE(Until([&] { return [Says() hasPrefix:kRemote]; }))
        << base::SysNSStringToUTF8(Says());
    // Nobody else can remove anything from this one.
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
    EXPECT_FALSE(File(root_.AppendASCII("restarting.b")));
  }
  Meet("signed out the other one");
  // It can come back at once.
  if (!a()) {
    AddLink(home_, "https://came-back.test/", "came back");
    SignIn(kPassword);
  }
  EXPECT_TRUE(Until([&] { return Link(home_, "https://came-back.test/"); }))
      << Everything();
  Same("came back");
}

// Both start again with what they had, and changed something before they sign
// in. One of them has no password any more.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Again) {
  InstallExtension();
  EXPECT_TRUE(Link(home_, "https://a7.test/") && ProfileTitle(kWork) == "two")
      << Everything();
  // How far sync got is in the same file as the bookmarks.
  auto* bookmarks =
      LocalOrSyncableBookmarkSyncServiceFactory::GetForProfile(home_);
  ASSERT_TRUE(bookmarks);
  sync_pb::BookmarkModelMetadata metadata;
  ASSERT_TRUE(metadata.ParseFromString(bookmarks->EncodeBookmarkSyncMetadata()));
  int64_t number = 0;
  ASSERT_TRUE(base::StringToInt64(
      metadata.data_type_state().progress_marker().token(), &number));
  EXPECT_GT(number, 0);
  if (a()) {
    Retitle("https://a7.test/", "while out");
  } else {
    RemoveLink(home_, "https://a8.test/");
    AddLink(home_, "https://while-out.test/", "while out");
    SetPassword(home_, "while out", "secret");
  }
  Meet("changed while out");
  if (a())
    SignIn(kPassword);
  Meet("a is back");
  if (!a())
    SignIn(kPassword);
  Meet("both are back");
  EXPECT_TRUE(Until([&] {
    return TitleOf(home_, "https://a7.test/") == "while out" &&
           Link(home_, "https://while-out.test/") &&
           Passwords(home_).contains("while out");
  })) << Everything();
  Same("back");

  // A new password with the recovery key signs out the other device.
  if (a()) {
    Open();
    {
      // As if taking it back had failed earlier.
      base::ScopedAllowBlockingForTesting allow;
      ASSERT_TRUE(
          data_removal::Write(Folder(), data_removal::Request::kConfirmed));
    }
    Click(@"Sign out of this Mac");
    Click(@"Keep data on this Mac");
    EXPECT_TRUE(Until([&] {
      return SheetText().find("Signed out.") != std::string::npos;
    })) << SheetText();
    Close();
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
  }
  Meet("a signed out");
  if (!a()) {
    AddLink(home_, "https://last.test/", "last");
    Pause(base::Seconds(6));
    Connected();
  }
  Meet("end of again");
}

IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Reset) {
  InstallExtension();
  const auto key = File(root_.AppendASCII("recovery"));
  ASSERT_TRUE(key);
  if (a())
    Recover(*key, kNewPassword);
  Meet("reset");
  if (!a()) {
    // The old one doesn't open it any more.
    Open();
    Fill(@"first", base::SysNSStringToUTF8(email_));
    Press([Sheet() valueForKey:@"back"]);
    Shows(@"Sign in");
    Fill(@"first", kPassword);
    Next();
    Until([&] { return [Sheet().title isEqual:@"Check your email"] ||
                       SheetText().find("try again") != std::string::npos; },
          60);
    EXPECT_NE(SheetText().find("Check the password"), std::string::npos)
        << SheetText();
    Close();
    SignIn(kNewPassword);
  }
  Meet("both in");
  EXPECT_TRUE(Until([&] { return Link(home_, "https://last.test/"); }))
      << Everything();
  Same("after the reset");

  // A new password with the current one signs nobody out.
  if (a()) {
    Open();
    Click(@"Password and account");
    Click(@"Change password");
    Shows(@"Change password");
    NSArray<NSTextField*>* fields = [Sheet() valueForKey:@"fields"];
    ASSERT_EQ(fields.count, 3u);
    fields[0].stringValue = base::SysUTF8ToNSString(kNewPassword);
    fields[1].stringValue = fields[2].stringValue =
        @"a third long synthetic passphrase";
    Next();
    Shows(@"Password changed");
    Close();
  }
  Meet("changed the password");
  Connected();
  // What was deleted comes back for both.
  const std::string lost = "https://lost.test/";
  if (a()) {
    AddLink(home_, lost, "lost");
    Pause(base::Seconds(4));
  }
  EXPECT_TRUE(Until([&] { return Link(home_, lost); }));
  Meet("has it");
  if (!a()) {
    // The page offers an hour ago, when it wasn't there yet.
    Pause(base::Seconds(2));
    const auto moment = [NSDate date];
    Pause(base::Seconds(2));
    RemoveLink(home_, lost);
    Pause(base::Seconds(4));
    Open();
    Click(@"Bring back earlier data");
    ASSERT_TRUE(Until([&] { return [Sheet() valueForKey:@"moment"] != nil; }))
        << SheetText();
    [[Sheet() valueForKey:@"moment"] setDateValue:moment];
    Next();
    Shows(@"What to bring back");
    for (NSButton* kind in [Sheet() valueForKey:@"kinds"])
      kind.state = NSControlStateValueOn;
    Next();
    Until([&] { return ![Sheet().title isEqual:@"What to bring back"]; });
    Close();
  }
  Meet("brought back");
  EXPECT_TRUE(Until([&] { return Link(home_, lost); })) << Everything();
  Same("with earlier data");

  // Deleted on one device, deleted on all. Whoever has tabs open in a space
  // decides about those first.
  auto remove = [&](const std::string& space) {
    base::test::TestFuture<Status> removed;
    service_->RemoveSpace(space, removed.GetCallback());
    EXPECT_EQ(removed.Get(), Status::kOk);
  };
  if (!a()) {
    base::test::TestFuture<std::optional<workspace::TabTarget>> opened;
    service_->OpenTabInSpace(
        kSchool, embedded_https_test_server().GetURL("a.test", "/home"),
        opened.GetCallback());
    EXPECT_TRUE(opened.Get());
  }
  Meet("a tab is open");
  if (a()) {
    AddLink(home_, "https://meanwhile.test/", "meanwhile");
    remove(kSchool);
  } else {
    auto asks = [] {
      return sheet_test::SheetText().value_or("").find(
                 "was deleted on another device") != std::string::npos;
    };
    EXPECT_TRUE(Until(asks)) << Everything();
    // Nothing else waits for the answer.
    EXPECT_TRUE(Until([&] { return Link(home_, "https://meanwhile.test/"); }));
    EXPECT_TRUE(Space(kSchool));
    EXPECT_TRUE(sheet_test::PressSheetButton("Delete Space"));
  }
  EXPECT_TRUE(Until([&] { return !Space(kSchool); }))
      << base::SysNSStringToUTF8(Says());
  Same("space deleted");

  // A space without tabs just goes, and then its profile.
  if (a())
    remove(kOffice);
  EXPECT_TRUE(Until([&] { return !Space(kOffice); }))
      << base::SysNSStringToUTF8(Says());
  Same("other space deleted");
  constexpr char kMoved[] = "5a000000-0000-4000-8000-000000000004";
  if (a()) {
    base::test::TestFuture<Status> added;
    service_->CreateDetachedSpace(kMoved, kWork, "Keep", "📚",
                                  added.GetCallback());
    ASSERT_EQ(added.Get(), Status::kOk);
  }
  ASSERT_TRUE(Until([&] {
    return Space(kMoved) && Space(kMoved)->profile_key.value() == kWork;
  }));
  Meet("space to keep");
  auto has = [&](Profile* profile) {
    const auto all = Data(profile).address_data_manager().GetProfiles();
    return Passwords(profile).contains("offline") &&
           std::ranges::contains(
               all, u"Offline Person", [](const auto* entry) {
                 return entry->GetRawInfo(autofill::NAME_FULL);
               });
  };
  if (a()) {
    auto* manager = g_browser_process->profile_manager();
    manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
        manager->user_data_dir().AppendASCII(kWork), base::DoNothing(),
        ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  } else {
    // The deletion arrives while this thread can't look. What's added before it
    // does has to survive, although the account never had it.
    base::PlatformThread::Sleep(base::Seconds(12));
    auto* work = g_browser_process->profile_manager()->GetProfileByPath(
        g_browser_process->profile_manager()->user_data_dir().AppendASCII(
            kWork));
    ASSERT_TRUE(work);
    autofill::AutofillProfile person(autofill::AddressCountryCode("US"));
    person.SetRawInfo(autofill::NAME_FULL, u"Offline Person");
    person.FinalizeAfterImport();
    Data(work).address_data_manager().AddProfile(person);
    Logins::Store(work)->AddLogin(Login("offline", "kept"), base::DoNothing());
  }
  EXPECT_TRUE(Until([&] { return ProfileTitle(kWork).empty(); }))
      << base::SysNSStringToUTF8(Says());
  ASSERT_TRUE(Until([&] {
    return Space(kMoved) && Space(kMoved)->profile_key.value() == profile_key_;
  }));
  Same("profile deleted");
  if (!a()) {
    Open();
    Click(@"Bring back earlier data");
    ASSERT_TRUE(Until([&] { return [Sheet() valueForKey:@"moment"] != nil; }))
        << SheetText();
    Click(@"Changes replaced by another device");
    Shows(@"What to bring back");
    EXPECT_NE(SheetText().find("Offline Person"), std::string::npos)
        << SheetText();
    for (NSButton* kind in [Sheet() valueForKey:@"kinds"]) {
      if ([@[ @"address", @"password" ] containsObject:kind.identifier])
        kind.state = NSControlStateValueOn;
    }
    Next();
    Until([&] { return ![Sheet().title isEqual:@"What to bring back"]; });
    Close();
  }
  EXPECT_TRUE(Until([&] { return has(home_); })) << Everything();
  Same("with what the deleted profile had");
}

// These have new devices and an account of their own.
//
// One device signs out and removes its data. It ends without a result, and the
// script checks that it did. The other one keeps everything.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Remove) {
  const GURL page("https://zebra-crossing.test/");
  if (a()) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(u"Work", kWork, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
    base::test::TestFuture<Status> added;
    service_->CreateDetachedSpace(kOffice, kWork, "Office", "📚",
                                  added.GetCallback());
    ASSERT_EQ(added.Get(), Status::kOk);
    ASSERT_TRUE(Until([&] { return Loaded(ProfileWithId(kWork)); }));
    AddLink(home_, kKept, "kept");
    SetPassword(ProfileWithId(kWork), "zebra keeper", "secret");
    History(home_)->AddPage(page, base::Time::Now(), history::SOURCE_BROWSED);
    SignUp();
  }
  Meet("signed up");
  if (!a())
    SignIn(kPassword);
  EXPECT_TRUE(Until([&] {
    return HasOfficeData() && Visited(home_, page.spec());
  })) << Everything();
  Same("before the removal");
  const auto before = Everything();
  const size_t devices = a() ? 0 : Devices();
  Meet("ready to remove");
  if (a()) {
    // Found now, so not finding them later means something.
    const std::vector<std::string> signs = {profile_key_, kWork,
                                            std::string(page.host()),
                                            "zebra keeper"};
    for (const auto& sign : signs)
      EXPECT_TRUE(Until([&] { return !Traces({sign}).empty(); })) << sign;
    Write("signs", base::JoinString(signs, "\n"));
    ASSERT_FALSE(HasFailure());
    AskToRemove("");
    // Return changes nothing. Only the red button does.
    Next();
    EXPECT_TRUE(Until([&] { return Sheet() == nil; }));
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
    AskToRemove("");
    Click(@"Permanently remove everything");
    Pause(base::Seconds(120));
    FAIL() << "It didn't restart: " << SheetText();
  }
  OtherIsGone(devices);
  // Long enough for a deletion to arrive.
  Pause(base::Seconds(15));
  Connected();
  EXPECT_EQ(Everything(), before);
  EXPECT_EQ(Removal(), data_removal::Request::kNone);
}

// It starts as new, and gets everything back from the account. Then it removes
// its data again, with a change that it can't send, and ends halfway.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_New) {
  if (a()) {
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
    EXPECT_EQ(Traces(Signs()), "");
    EXPECT_EQ(g_browser_process->profile_manager()
                  ->GetProfileAttributesStorage()
                  .GetAllProfilesAttributes()
                  .size(),
              1u);
    EXPECT_TRUE(Passwords(home_).empty() && Cities(home_).empty() &&
                Marks(home_)->other_node()->children().empty())
        << Everything();
    Open();
    Shows(@"Tangent Sync");
    EXPECT_TRUE([Sheet() valueForKey:@"first"] != nil) << SheetText();
    Close();
  }
  if (!a())
    SignIn(kPassword);
  const auto before = Everything();
  Meet("new");
  if (a())
    SignIn(kPassword);
  Same("new device");
  // The account kept everything, and so did the other device.
  for (const auto& line : base::SplitString(
           a() ? "" : before, "\n", base::KEEP_WHITESPACE,
           base::SPLIT_WANT_NONEMPTY)) {
    EXPECT_NE(Everything().find(line), std::string::npos) << line;
  }
  EXPECT_TRUE(Until([&] { return HasOfficeData(); })) << Everything();

  const auto full = Everything();
  Meet("ready to remove again");
  if (!a()) {
    ASSERT_TRUE(Until(
        [&] { return File(root_.AppendASCII("quit.a")).has_value(); }, 300));
    Ask("online");
    Pause(base::Seconds(15));
    Connected(120);
    // The removal takes nothing from here. What the other one had handed to the
    // network while the server hung can arrive now, or come after its sign-out.
    std::string kept = Everything();
    for (const char* late : {"never sent https://never-sent.test/  \n",
                             "password never sent secret\n"}) {
      base::ReplaceFirstSubstringAfterOffset(&kept, 0, late, "");
    }
    EXPECT_EQ(kept, full);
    return;
  }
  const bool offline = Ask("offline") == "done";
  if (offline) {
    AddLink(home_, "https://never-sent.test/", "never sent");
    SetPassword(home_, "never sent", "secret");
    Pause(base::Seconds(4));
    EXPECT_NE(Traces({"never sent"}), "");
    // Either how many, or that it can't tell while the server hangs.
    AskToRemove("been sent");
    Click(@"Permanently remove everything");
    EXPECT_TRUE(Until(
        [&] { return Removal() == data_removal::Request::kConfirmed; }, 30));
    EXPECT_NE(SheetText().find("restarts and erases"), std::string::npos)
        << SheetText();
    // It can't sign out, so it takes that back and has everything.
    EXPECT_TRUE(Until(
        [&] {
          return SheetText().find("nothing was removed") != std::string::npos;
        },
        200))
        << SheetText();
    EXPECT_EQ(Removal(), data_removal::Request::kNone);
    EXPECT_TRUE(Link(home_, "https://never-sent.test/") &&
                Link(home_, kKept));
    Click(@"Sign out of this Mac");
    Click(@"Remove data from this Mac…");
    Click(@"Permanently remove everything");
    EXPECT_TRUE(Until(
        [&] { return Removal() == data_removal::Request::kConfirmed; }, 30));
  } else {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(
        data_removal::Write(Folder(), data_removal::Request::kConfirmed));
  }
  ASSERT_FALSE(HasFailure());
  Write("quit.a", "");
  base::Process::TerminateCurrentProcessImmediately(0);
}

// Nobody asks again. It goes on with the removal by itself.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Resume) {
  Pause(base::Seconds(120));
  FAIL() << "It didn't go on: " << (Sheet() ? SheetText() : "no sheet");
}

// It's empty again. Then it signs in and goes on with a removal once more, now
// with a session in the Keychain, which the lab never has by itself. That needs
// an unlocked Keychain, so it can't run over SSH.
IN_PROC_BROWSER_TEST_F(TangentSyncDevicesTest, DISABLED_Clean) {
  const auto item = KeychainItem(root_.AppendASCII("device-a"));
  if (!a()) {
    SignIn(kPassword);
    Meet("empty again");
    Meet("has a session");
    const size_t devices = Devices();
    Meet("counted");
    OtherIsGone(devices);
    EXPECT_EQ(SecItemDelete((__bridge CFDictionaryRef)item),
              errSecItemNotFound);
    EXPECT_TRUE(Link(home_, kKept)) << Everything();
    return;
  }
  auto signs = Signs();
  signs.push_back("never sent");
  EXPECT_EQ(Traces(signs), "");
  EXPECT_EQ(Removal(), data_removal::Request::kNone);
  EXPECT_TRUE(Passwords(home_).empty());
  EXPECT_FALSE(Link(home_, kKept));

  // One at a time, because both get their codes at the same address.
  Meet("empty again");
  SignIn(kPassword);
  NSMutableDictionary* stored = [item mutableCopy];
  stored[(__bridge id)kSecValueData] = [NSJSONSerialization
      dataWithJSONObject:[account_ valueForKey:@"record"]
                 options:0
                   error:nil];
  ASSERT_EQ(SecItemAdd((__bridge CFDictionaryRef)stored, nullptr),
            errSecSuccess);
  Meet("has a session");
  Meet("counted");
  ASSERT_FALSE(HasFailure());
  {
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(
        data_removal::Write(Folder(), data_removal::Request::kConfirmed));
  }
  [account_ setValue:item forKey:@"key"];
  [account_ performSelector:@selector(restore:)
                 withObject:item[(__bridge id)kSecAttrAccount]];
  Pause(base::Seconds(120));
  FAIL() << "It didn't go on: " << (Sheet() ? SheetText() : "no sheet");
}

}  // namespace tangent::presentation_test
