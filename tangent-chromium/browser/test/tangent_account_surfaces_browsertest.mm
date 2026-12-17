// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/test/workspace_presentation_test.h"

#include <iostream>

#include "base/task/thread_pool.h"
#include "base/task/thread_pool/thread_pool_instance.h"
#include "base/threading/thread_restrictions.h"
#include "base/timer/timer.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/profiles/delete_profile_helper.h"
#include "chrome/browser/profiles/profile_metrics.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/password_manager/core/browser/password_store/password_store_change.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/autofill/core/common/autofill_prefs.h"
#include "components/bookmarks/common/bookmark_metrics.h"
#include "components/prefs/pref_registry_simple.h"
#include "components/prefs/testing_pref_service.h"
#include "components/sync/base/pref_names.h"
#include "content/public/browser/host_zoom_map.h"
#include "extensions/browser/api/storage/storage_area_namespace.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/uninstall_reason.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/sync/account_requests_mac.h"
#include "tangent/browser/sync/data_removal_mac.h"
#include "tangent/browser/sync/store_sync.h"
#include "tangent/browser/test/sync_web_store.h"
#include "tangent/browser/sync/protected_stores_mac.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/ui/views/tangent_gpui_bridge_mac_internal.h"
#include "tangent/browser/ui/views/tangent_saved_data_controller.h"

@protocol PasswordTestAccount <NSObject>
- (void)start;
- (void)signOut;
@end

namespace tangent {
// Supply the system result without requesting a real fingerprint in CI.
class SavedDataControllerTestPeer {
 public:
  static base::OnceCallback<void(bool)> Prompt(TangentSavedDataController* c) {
    c->Publish("checking");
    return base::BindOnce(&TangentSavedDataController::Unlocked,
                          c->weak_.GetWeakPtr());
  }
};
}  // namespace tangent

namespace tangent::presentation_test {

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SettingsOpensNativeAccountSheetInItsOwnWindow) {
  NSWindow* owner = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  ASSERT_TRUE(owner && !owner.attachedSheet);
  constexpr char kOpen[] =
      R"({"type":"browser_setting_action","key":"tangent_account","value":""})";
  view_->OnGpuiEvent(kOpen);
  ASSERT_TRUE(base::test::RunUntil([&] { return owner.attachedSheet != nil; }));
  NSWindow* sheet = owner.attachedSheet;
  EXPECT_TRUE([sheet isKindOfClass:NSClassFromString(@"TangentAccountSheet")]);
  EXPECT_EQ(sheet.sheetParent, owner);
  view_->OnGpuiEvent(kOpen);
  EXPECT_EQ(owner.attachedSheet, sheet);
  [sheet cancelOperation:nil];
  ASSERT_TRUE(base::test::RunUntil([&] { return owner.attachedSheet == nil; }));
}

// Only sync can sign this Mac out. A start without it takes back a removal that
// waits for that, and leaves one that's past it to the next start.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       StartWithoutSyncTakesBackAConfirmedRemoval) {
  using data_removal::Request;
  base::ScopedAllowBlockingForTesting allow;
  const auto folder = g_browser_process->profile_manager()->user_data_dir();
  for (const auto& [before, after] :
       {std::pair(Request::kConfirmed, Request::kNone),
        std::pair(Request::kSignedOut, Request::kSignedOut)}) {
    ASSERT_TRUE(data_removal::Write(folder, before));
    account::Start(0);
    base::ThreadPoolInstance::Get()->FlushForTesting();
    EXPECT_EQ(data_removal::Read(folder), after);
  }
  EXPECT_TRUE(data_removal::Write(folder, Request::kNone));
}

// The command and Settings share this one profile-bound route. Opening a
// manager must never itself request authentication or reveal a login.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SavedDataManagersOpenLockedInTheirOwnWindow) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  auto* host = AddBoundSpace(space);
  ASSERT_TRUE(host);
  const auto original =
      AddTab(host, true, GURL("about:blank#tangent-settings"));
  SelectSpace(space);
  SelectTab(original);
  auto* settings = view_->EffectiveActiveWebContents();
  ASSERT_TRUE(settings);
  auto* controller = view_->SavedDataForTesting();
  ASSERT_TRUE(controller);
  auto open = [&](const std::string& category) {
    view_->OnGpuiEvent(
        R"({"type":"browser_setting_action","key":"saved_data","value":")" +
        category + R"("})");
  };
  open("unknown");
  EXPECT_TRUE(controller->status_for_testing().empty());
  EXPECT_EQ(settings, view_->EffectiveActiveWebContents());
  open("passwords");
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return controller->status_for_testing() == "locked"; }));
  auto* passwords = view_->EffectiveActiveWebContents();
  ASSERT_NE(passwords, settings);
  ASSERT_TRUE(passwords);
  EXPECT_EQ(settings->GetVisibleURL(), GURL("about:blank#tangent-settings"));
  const auto first = TangentTabId::GetOrCreate(passwords).AsLowercaseString();
  const auto token = controller->token_for_testing();
  controller->Action("stale/unlock");
  EXPECT_EQ(controller->status_for_testing(), "locked");

  // A system sheet can take key focus and finish before it restores focus.
  auto result = SavedDataControllerTestPeer::Prompt(controller);
  auto* other = BrowserForInterface(CreateBrowser(browser()->GetProfile()));
  other->GetWindow()->Activate();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return !view_->GetWidget()->IsActive(); }));
  EXPECT_EQ(controller->status_for_testing(), "checking");
  std::move(result).Run(false);
  EXPECT_EQ(controller->status_for_testing(), "checking");
  BrowserForInterface(browser())->GetWindow()->Activate();
  ASSERT_TRUE(
      base::test::RunUntil([&] { return view_->GetWidget()->IsActive(); }));
  EXPECT_EQ(controller->status_for_testing(), "denied");
  EXPECT_EQ(controller->token_for_testing(), token);

  auto late = SavedDataControllerTestPeer::Prompt(controller);
  open("passwords");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return controller->status_for_testing() == "locked" &&
           controller->token_for_testing() != token;
  }));
  EXPECT_NE(passwords, view_->EffectiveActiveWebContents());
  std::move(late).Run(true);
  EXPECT_EQ(controller->status_for_testing(), "locked");
  controller->Action(token + "/addresses");
  EXPECT_EQ(controller->status_for_testing(), "locked");

  SelectTab(first);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return view_->EffectiveActiveWebContents() == passwords &&
           controller->status_for_testing() == "locked";
  }));
  controller->Action(controller->token_for_testing() + "/addresses");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return passwords->GetLastCommittedURL() ==
               GURL("about:blank#tangent-addresses") &&
           !controller->status_for_testing().empty() &&
           controller->status_for_testing() != "locked";
  }));
  EXPECT_EQ(passwords, view_->EffectiveActiveWebContents());
  open("payments");
  ASSERT_TRUE(base::test::RunUntil([&] {
    auto* page = view_->EffectiveActiveWebContents();
    return page &&
           page->GetLastCommittedURL() ==
               GURL("about:blank#tangent-payments") &&
           !controller->status_for_testing().empty();
  }));
  SelectTab(original);
  ASSERT_TRUE(base::test::RunUntil([&] { return controller->status_for_testing().empty(); }));
  EXPECT_EQ(settings, view_->EffectiveActiveWebContents());
}

namespace {
// The peer reads the real server on WebSocket events. Keep Chromium's UI
// sequence free to run the store, its controller and the posted callbacks.
NSDictionary* Peer(std::string command) {
  base::test::TestFuture<std::string> answer;
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::MayBlock()},
      base::BindOnce(
          [](std::string line) {
            std::cout << "PASSWORD " << line << std::endl;
            std::string reply;
            CHECK(std::getline(std::cin, reply));
            return reply;
          },
          std::move(command)),
      answer.GetCallback());
  NSData* data = [base::SysUTF8ToNSString(answer.Get())
      dataUsingEncoding:NSUTF8StringEncoding];
  NSDictionary* result = [NSJSONSerialization JSONObjectWithData:data
                                                         options:0
                                                           error:nil];
  CHECK(result);
  return result;
}

using Credential = password_manager::StoredCredential;
using Store = password_manager::PasswordStoreInterface;

Credential TestLogin(std::u16string user, std::u16string secret) {
  Credential row;
  row.url = GURL("https://login.test/in");
  row.signon_realm = "https://login.test/";
  row.username_value = std::move(user);
  row.password_value = password_manager::PasswordString(std::move(secret));
  row.date_created = base::Time::Now();
  return row;
}

class IncomingPassword final : public Store::Observer {
 public:
  explicit IncomingPassword(Store* store) { observation_.Observe(store); }
  bool Wait() { return changed_.Wait(); }

 private:
  void OnLoginsChanged(
      Store*,
      const password_manager::PasswordStoreChangeList& changes) override {
    for (const auto& change : changes) {
      if (!changed_.IsReady() &&
          change.credential().username_value == u"same" &&
          change.credential().password_value.value() == u"incoming")
        changed_.SetValue();
    }
  }
  void OnLoginsRetained(Store*, const std::vector<Credential>&) override {}

  base::test::TestFuture<void> changed_;
  base::ScopedObservation<Store, Store::Observer> observation_{this};
};
}  // namespace

// Run with the local Worker and the passwords example in sync/browser.
// The peer prepares the profile catalog once. There is no account timer.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       DISABLED_PasswordStoreWithoutTicks) {
  const auto* command = base::CommandLine::ForCurrentProcess();
  ASSERT_TRUE(command->HasSwitch("tangent-sync-lab"));
  ASSERT_EQ(gpui_bridge_internal::g_api.account_service(), 2u);
  Profile* home = browser()->GetProfile();
  const auto id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<ProfileResult> created;
  CreateProfileWithId(u"Work", id, created.GetCallback());
  ASSERT_TRUE(created.Get().has_value());
  Profile* work = created.Get().value();
  auto store = ProfilePasswordStoreFactory::GetForProfile(
      home, ServiceAccessType::EXPLICIT_ACCESS);
  auto office = ProfilePasswordStoreFactory::GetForProfile(
      work, ServiceAccessType::EXPLICIT_ACCESS);
  ASSERT_TRUE(store && office);
  auto http = TestLogin(u"http", u"plain");
  http.url = GURL("http://plain.test/in");
  http.signon_realm = "http://plain.test/";
  store->AddLogin(std::move(http));
  auto auth = TestLogin(u"dialog", u"basic");
  auth.url = GURL("https://dialog.test/");
  auth.signon_realm = "https://dialog.test/Restricted";
  auth.scheme = password_manager::PasswordForm::Scheme::kBasic;
  store->AddLogin(std::move(auth));
  auto federated = TestLogin(u"federated", u"");
  federated.signon_realm = "federation://login.test/id.test";
  federated.federation_origin = url::SchemeHostPort(GURL("https://id.test/"));
  store->AddLogin(std::move(federated));
  base::test::TestFuture<void> first, second;
  store->AddLogin(TestLogin(u"same", u"home"), first.GetCallback());
  office->AddLogin(TestLogin(u"same", u"office"), second.GetCallback());
  ASSERT_TRUE(first.Wait() && second.Wait());
  NSDictionary* login =
      Peer("start " + home->GetPath().BaseName().value() + " " + id);
  NSDictionary* session = login[@"session"];
  ASSERT_TRUE(session);
  NSString* directory = base::SysUTF8ToNSString(
      g_browser_process->profile_manager()->user_data_dir().value());
  auto queue = base::ThreadPool::CreateSequencedTaskRunner({base::MayBlock()});
  std::shared_ptr<SyncPort> port;
  WebRows forms(home, WebRows::Kind::kForms);
  WebRows addresses(home, WebRows::Kind::kAddresses);
  auto service = [](Profile* profile) {
    return HistoryServiceFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  };
  auto* visits = service(home);
  HistoryEvents changes(visits);
  auto visit = [&](const std::string& name) {
    visits->AddPage(GURL("https://history.test/" + name), base::Time::Now(),
                    history::SOURCE_BROWSED);
  };
  auto has = [&](const GURL& url) {
    base::CancelableTaskTracker tracker;
    base::test::TestFuture<history::QueryURLResult> result;
    visits->QueryURL(url, result.GetCallback(), &tracker);
    return result.Get().success && result.Get().row.visit_count() == 1;
  };
  visit("local");
  forms.Seed("local");
  addresses.Seed("local");
  ASSERT_EQ(forms.Read().size(), 1u);
  ASSERT_EQ(addresses.Read().size(), 1u);
  std::vector<std::unique_ptr<StoreSync>> models;
  auto start = [&] {
    using Start = std::pair<std::shared_ptr<SyncPort>, std::string>;
    base::test::TestFuture<Start> started;
    queue->PostTaskAndReplyWithResult(
        FROM_HERE, base::BindOnce(^{
          NSDictionary* result = account::ProtectedRequest(
              @{
                @"op" : @"start",
                @"session" : session,
                @"directory" : directory,
                @"paused" : @YES
              },
              @{
                @"account" : session[@"account"],
                @"cookies" : @NO,
                @"except" : @[]
              },
              nullptr);
          CHECK(!result[@"error"]);
          return Start{std::shared_ptr<SyncPort>(
                           static_cast<SyncPort*>(
                               gpui_bridge_internal::g_api.sync_port()),
                           DropSyncPort),
                       base::SysNSStringToUTF8(result[@"cacheGuid"])};
        }),
        started.GetCallback());
    auto [handle, cache_guid] = started.Take();
    port = std::move(handle);
    ASSERT_TRUE(port);
    ASSERT_FALSE(cache_guid.empty());
    auto make = [&](syncer::DataType type) -> StoreSync& {
      return *models.emplace_back(
          std::make_unique<StoreSync>(type, "Test", base::DoNothing()));
    };
    for (auto* profile : {home, work}) {
      make(syncer::PASSWORDS).StartPasswords(profile, *port, cache_guid);
      auto web = WebDataServiceFactory::GetAutofillWebDataForProfile(
          profile, ServiceAccessType::IMPLICIT_ACCESS);
      for (auto type : {syncer::AUTOFILL, syncer::AUTOFILL_PROFILE})
        make(type).StartWebData(profile, *port, cache_guid, web);
      auto& visits = make(syncer::HISTORY);
      make(syncer::PREFERENCES)
          .StartHistory(profile, port, cache_guid,
                        base::SysNSStringToUTF8(session[@"account"]), visits);
    }
    // No reply from either model sequence has reached the UI yet.
    for (const auto& model : models)
      EXPECT_FALSE(model->Seen());
    ASSERT_TRUE(WakeSyncPort(port.get()));
    ASSERT_TRUE(base::test::RunUntil([&] {
      return std::ranges::all_of(models, [](const auto& model) {
        return model->Seen();
      });
    }));
  };
  auto stop = [&](bool blocked = false) {
    const auto click = base::TimeTicks::Now();
    tangent_sync_stop(port.get());
    EXPECT_LT(base::TimeTicks::Now() - click, base::Milliseconds(250));
    if (blocked)
      Peer("release-read");
    models.clear();
    port.reset();
    base::test::TestFuture<bool> stopped;
    queue->PostTaskAndReplyWithResult(
        FROM_HERE, base::BindOnce([] {
          NSDictionary* count = account::Request(@{@"op" : @"unsent"});
          NSDictionary* result = account::Request(
              @{@"op" : @"stop",
                @"immediate" : @YES});
          return [count[@"count"] isKindOfClass:NSNumber.class] &&
                 !result[@"error"];
        }),
        stopped.GetCallback());
    ASSERT_TRUE(stopped.Get());
  };
  ASSERT_NO_FATAL_FAILURE(start());
  StoreSync unavailable(syncer::AUTOFILL, "Form entries", base::DoNothing());
  unavailable.StartWebData(home, *port, "unused", nullptr);
  EXPECT_EQ(unavailable.result(), StoreSync::Result::kFailed);
  EXPECT_FALSE(unavailable.Seen());
  Peer("expect same home");
  Peer("web local");
  forms.Change("local");
  addresses.Change("local");
  Peer("web changed");
  forms.Add("extra");
  addresses.Add("extra");
  Peer("web added");
  forms.Remove("extra");
  addresses.Remove("extra");
  Peer("web removed");
  Peer("web incoming");
  forms.Expect({{"local", "updated"}, {"remote", "first"}});
  addresses.Expect({{"local", "Ada Lovelace"}, {"remote", "First Person"}});
  Peer("web update");
  forms.Expect({{"local", "updated"}, {"remote", "updated"}});
  addresses.Expect({{"local", "Ada Lovelace"}, {"remote", "Second Person"}});
  Peer("web delete");
  forms.Expect({{"local", "updated"}});
  addresses.Expect({{"local", "Ada Lovelace"}});
  store->AddLogin(TestLogin(u"extra", u"one"));
  Peer("expect extra one");
  store->UpdateLogin(TestLogin(u"extra", u"two"));
  Peer("expect extra two");
  store->RemoveLogin(FROM_HERE, TestLogin(u"extra", u"two"));
  Peer("expect extra deleted");
  IncomingPassword incoming(store.get());
  Peer("incoming");
  ASSERT_TRUE(incoming.Wait());
  ASSERT_NO_FATAL_FAILURE(stop());

  visit("offline");
  forms.Add("offline");
  addresses.Add("offline");
  EXPECT_TRUE(forms.Read().contains("offline"));
  EXPECT_TRUE(addresses.Read().contains("offline"));
  const auto before = base::Time::Now().InMillisecondsSinceUnixEpoch();
  base::test::TestFuture<void> edited;
  store->UpdateLogin(TestLogin(u"same", u"offline"), edited.GetCallback());
  ASSERT_TRUE(edited.Wait());
  const auto after = base::Time::Now().InMillisecondsSinceUnixEpoch();
  ASSERT_NO_FATAL_FAILURE(start());
  Peer("web offline");
  auto time = [Peer("expect same offline")[@"time"] longLongValue];
  EXPECT_GE(time, before - 5);
  EXPECT_LE(time, after + 5);
  base::test::TestFuture<void> quitting;
  store->UpdateLogin(TestLogin(u"same", u"quit"), quitting.GetCallback());
  ASSERT_TRUE(quitting.Wait());
  ASSERT_NO_FATAL_FAILURE(stop());
  ASSERT_NO_FATAL_FAILURE(start());
  Peer("expect same quit");
  Peer("hold");
  store->UpdateLogin(TestLogin(u"same", u"blocked"));
  Peer("reading");
  visit("held");
  forms.Add("held");
  addresses.Add("held");
  ASSERT_TRUE(forms.Read().contains("held"));
  ASSERT_TRUE(addresses.Read().contains("held"));
  ASSERT_NO_FATAL_FAILURE(stop(true));
  Peer("quiet");
  ASSERT_NO_FATAL_FAILURE(start());
  Peer("expect same blocked");
  Peer("web held");
  Peer("history local");
  visit("live");
  Peer("history live");
  visits->DeleteURLs({GURL("https://history.test/live")});
  Peer("history removed");
  const GURL remote("https://history.test/incoming");
  Peer("history incoming");
  ASSERT_TRUE(changes.Wait([&] { return has(remote); }));
  Peer("history clear");
  ASSERT_TRUE(changes.Wait([&] { return !has(remote); }));
  ASSERT_NO_FATAL_FAILURE(stop());

  // Now hand that same session to the app. Exercise the profile manager and
  // the coordinator’s deletion guard, including a profile loaded after start.
  NSWindow* window = view_->GetWidget()->GetNativeWindow().GetNativeNSWindow();
  account::Present(view_->GetWidget()->GetNativeWindow());
  ASSERT_TRUE(window.attachedSheet);
  NSObject<PasswordTestAccount>* account =
      [window.attachedSheet valueForKey:@"actions"];
  ASSERT_TRUE(account);
  [window.attachedSheet cancelOperation:nil];
  [account setValue:@{
    @"account" : session[@"account"],
    @"device" : session[@"device"],
    @"session" : session,
    @"email" : login[@"email"],
    @"protected" : @{@"cookies" : @NO, @"except" : @[]}
  }
             forKey:@"record"];
  [account start];
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return [[account valueForKey:@"started"] boolValue]; }));
  auto* manager = g_browser_process->profile_manager();
  const auto path = work->GetPath();
  Peer("remove-work");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return ProfileDeletionPending(path) || !manager->GetProfileByPath(path);
  }));
  const auto late = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<ProfileResult> added;
  CreateProfileWithId(u"Late", late, added.GetCallback());
  ASSERT_TRUE(added.Get().has_value());
  ProfilePasswordStoreFactory::GetForProfile(added.Get().value(),
                                             ServiceAccessType::EXPLICIT_ACCESS)
      ->AddLogin(TestLogin(u"same", u"late"));
  service(added.Get().value())->AddPage(GURL("https://history.test/late"),
                                       base::Time::Now(), history::SOURCE_BROWSED);
  WebRows(added.Get().value(), WebRows::Kind::kForms).Add("late");
  WebRows(added.Get().value(), WebRows::Kind::kAddresses).Add("late");
  Peer("local " + late + " added");
  manager->GetDeleteProfileHelper().MaybeScheduleProfileForDeletion(
      manager->user_data_dir().AppendASCII(late), base::DoNothing(),
      ProfileMetrics::DELETE_PROFILE_USER_MANAGER);
  Peer("local " + late + " removed");
  [account signOut];
  ASSERT_FALSE([[account valueForKey:@"started"] boolValue]);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return ![account valueForKey:@"record"][@"session"]; }));
  Peer("done");
}

// Use the same private model owners as the account coordinator. They never
// expose their data to SnapshotForTesting or the generic account RPC.
IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncProtectedOwnersReadBackLocalWrites) {
  auto* profile = browser()->GetProfile();
  ASSERT_TRUE(profile->IsRegularProfile());
  auto* data =
      autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
  ASSERT_TRUE(data);
  ASSERT_TRUE(base::test::RunUntil([&] { return data->IsDataLoaded(); }));
  ASSERT_TRUE(data->payments_data_manager().IsAutofillPaymentMethodsEnabled());
  AccountPayments payments(data->payments_data_manager());
  AccountCookies cookies(@[ @"excluded.test" ]);
  EXPECT_TRUE([ParseExceptions(@"www.excluded.test, excluded.test")
      isEqual:@[ @"excluded.test" ]]);
  EXPECT_FALSE(ParseExceptions(@"https://invalid.test/path"));
  auto read = [&] {
    NSMutableDictionary* model = [NSMutableDictionary dictionary];
    payments.Read(model);
    cookies.Read(profile, model);
    return model;
  };
  // Poll like the production coordinator. A no-op owner may have nothing
  // left to notify after a transient startup error.
  base::RepeatingTimer tick;
  tick.Start(FROM_HERE, base::Milliseconds(100), base::DoNothing());
  NSDictionary* before = nil;
  auto until = base::TimeTicks::Now() + base::Seconds(6);
  ASSERT_TRUE(base::test::RunUntil([&] {
    before = read();
    if (base::TimeTicks::Now() > until)
      return true;
    return before[@"card"] && before[@"iban"] &&
           before[@"sites"];
  }));
  EXPECT_TRUE(before[@"card"]);
  EXPECT_TRUE(before[@"iban"]);
  EXPECT_TRUE(before[@"sites"]);
  if (HasFailure())
    return;
  auto* card = base::SysUTF8ToNSString(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  auto* iban = base::SysUTF8ToNSString(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  NSDictionary* payment = @{
    @"number" : @"4242424242424242",
    @"month" : @12,
    @"year" : @2035,
    @"holder" : @"Sample Person"
  };
  NSDictionary* bank =
      @{@"iban" : @"GB82WEST12345698765432", @"nickname" : @"Home"};
  auto site = [](NSString* domain) {
    return @{
      @"clear" : @NO,
      @"remove" : @[],
      @"set" : @[ @{
        @"domain" : domain,
        @"path" : @"/",
        @"name" : @"theme",
        @"value" : @"blue",
        @"secure" : @YES,
        @"http_only" : @NO,
        @"same_site" : @"lax",
        @"host_only" : @YES
      } ]
    };
  };
  NSDictionary* actions = @{
    @"observed" : @{
      @"card" : @YES,
      @"iban" : @YES,
      @"cookies" : @YES
    },
    @"write" : @{
      @"card" : @{card : payment},
      @"iban" : @{iban : bank}
    },
    @"cookies" : @{
      @"example.test" : site(@"example.test"),
      @"excluded.test" : site(@"excluded.test"),
      @"wrong.test" : site(@"other.test")
    }
  };
  payments.Apply(before, actions);
  cookies.Apply(profile, before, actions);
  NSDictionary* after = nil;
  until = base::TimeTicks::Now() + base::Seconds(6);
  ASSERT_TRUE(base::test::RunUntil([&] {
    after = read();
    if (base::TimeTicks::Now() > until)
      return true;
    return [after[@"card"][@"rows"][card] isEqual:payment] &&
           [[after[@"iban"][@"rows"] allValues] containsObject:bank] &&
           [after[@"sites"][@"example.test"]
               isEqual:site(@"example.test")[@"set"]];
  }));
  EXPECT_TRUE([after[@"card"][@"rows"][card] isEqual:payment]);
  EXPECT_TRUE([[after[@"iban"][@"rows"] allValues] containsObject:bank]);
  EXPECT_TRUE(
      [after[@"sites"][@"example.test"] isEqual:site(@"example.test")[@"set"]]);
  EXPECT_FALSE(after[@"sites"][@"excluded.test"]);
  EXPECT_FALSE(after[@"sites"][@"other.test"]);
  NSDictionary* ordinary = account::SnapshotForTesting();
  EXPECT_FALSE(ordinary[@"password"] || ordinary[@"card"] ||
               ordinary[@"iban"] || ordinary[@"sites"]);
  // A second manager with no exclusions must also see no excluded cookie.
  AccountCookies unfiltered(@[]);
  ASSERT_TRUE(base::test::RunUntil([&] {
    NSMutableDictionary* model = [NSMutableDictionary dictionary];
    unfiltered.Read(profile, model);
    return model[@"sites"] && !model[@"sites"][@"excluded.test"] &&
           !model[@"sites"][@"other.test"];
  }));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncAppliesOnlyCurrentRegularProfileFacts) {
  const auto id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<ProfileResult> created;
  CreateProfileWithId(u"Work", id, created.GetCallback());
  ASSERT_TRUE(created.Get().has_value());
  auto* work = created.Get().value()->GetPrefs();
  auto* home = browser()->GetProfile()->GetPrefs();
  constexpr char kPref[] = "enable_do_not_track";
  work->SetBoolean(kPref, false);
  home->SetBoolean(kPref, false);
  browser()->GetProfile()->GetPrimaryOTRProfile(/*create_if_needed=*/true);
  NSString* key = base::SysUTF8ToNSString(id);
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return account::SnapshotForTesting()[@"prefs"][key] != nil; }));
  NSDictionary* before = account::SnapshotForTesting();
  EXPECT_EQ([before[@"profile"] count], 2u);
  // A second regular profile blocked by policy must stop the entire device.
  // A private window above never creates another sync participant.
  work->SetBoolean(syncer::prefs::internal::kSyncManaged, true);
  EXPECT_EQ(account::SnapshotForTesting(), nil);
  work->ClearPref(syncer::prefs::internal::kSyncManaged);
  before = account::SnapshotForTesting();
  ASSERT_EQ([before[@"profile"] count], 2u);
  ASSERT_NE(before[@"prefs"][key][@"enable_do_not_track"], nil);
  auto setting = ^(NSString* name, NSNumber* value) {
    return
        @{@"part" : @"setting", @"id" : key, @"key" : name, @"value" : value};
  };
  NSString* space = base::SysUTF8ToNSString(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  NSDictionary* result = @{
    @"actions" : @[
      setting(@"unknown.preference", @YES),
      setting(@"enable_do_not_track", @YES), @{
        @"part" : @"space",
        @"id" : space,
        @"value" : @{@"profile" : key, @"title" : @"School", @"icon" : @"📚"}
      }
    ]
  };
  // What the person changed since the snapshot stays. Everything else in the
  // same answer still counts.
  work->SetBoolean(kPref, true);
  account::ApplyForTesting(
      before, @{@"actions" : @[ setting(@"enable_do_not_track", @NO) ]});
  EXPECT_TRUE(work->GetBoolean(kPref));
  work->SetBoolean(kPref, false);
  home->SetBoolean(kPref, true);
  account::ApplyForTesting(before, result);
  EXPECT_TRUE(work->GetBoolean(kPref));
  EXPECT_TRUE(home->GetBoolean(kPref));
  ASSERT_TRUE(base::test::RunUntil([&] {
    for (NSArray* row in account::SnapshotForTesting()[@"space"]) {
      if ([row[0] isEqual:space]) {
        return [row[1][@"profile"] isEqual:key] &&
               [row[1][@"title"] isEqual:@"School"] &&
               [row[1][@"icon"] isEqual:@"📚"];
      }
    }
    return false;
  }));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncSeesAProfileBeforeItIsRemoved) {
  const auto id = base::Uuid::GenerateRandomV4().AsLowercaseString();
  base::test::TestFuture<ProfileResult> created;
  CreateProfileWithId(u"Work", id, created.GetCallback());
  ASSERT_TRUE(created.Get().has_value());
  auto* work = created.Get().value();
  const auto path = work->GetPath();
  NSString* key = base::SysUTF8ToNSString(id);
  auto snapshot = [&] { return account::SnapshotForTesting(); };
  ASSERT_TRUE(base::test::RunUntil([&] {
    NSDictionary* now = snapshot();
    return now[@"bookmarks"][key] &&
           autofill::PersonalDataManagerFactory::GetForBrowserContext(work)
               ->IsDataLoaded();
  }));
  NSDictionary* remove = @{
    @"actions" :
        @[ @{@"part" : @"profile", @"id" : key, @"value" : NSNull.null} ]
  };
  // Another device deleted it, and this one just got an address in it.
  NSDictionary* before = snapshot();
  autofill::AutofillProfile person(autofill::AddressCountryCode("US"));
  person.SetRawInfo(autofill::NAME_FULL, u"Offline Person");
  person.FinalizeAfterImport();
  auto& book = autofill::PersonalDataManagerFactory::GetForBrowserContext(work)
                   ->address_data_manager();
  book.AddProfile(person);
  account::ApplyForTesting(before, remove);
  EXPECT_FALSE(ProfileDeletionPending(path)) << "It's still being stored";
  ASSERT_TRUE(base::test::RunUntil([&] {
    return !book.IsAwaitingPendingAddressChanges() &&
           book.GetProfileByGUID(person.guid());
  }));
  // The real coordinator also waits for the store to deliver. This fixture
  // passes an empty set of pending stores to exercise the readback guard.
  ASSERT_TRUE(base::test::RunUntil([&] {
    account::ApplyForTesting(snapshot(), remove);
    return ProfileDeletionPending(path);
  }));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncSiteSettingsStayInTheOwningRegularProfile) {
  auto* home = browser()->GetProfile();
  NSString* key = base::SysUTF8ToNSString(home->GetPath().BaseName().value());
  NSString* search = base::SysUTF8ToNSString(
      base::Uuid::GenerateRandomV4().AsLowercaseString());
  NSString* site = @"notifications\nhttps://example.org\n*";
  NSString* zoom = @"zoom\nexample.org";
  auto snapshot = [&] { return account::SnapshotForTesting(); };
  ASSERT_TRUE(base::test::RunUntil([&] {
    NSDictionary* extras = snapshot()[@"extras"][key];
    return extras[@"search"] && extras[@"permission"] &&
           extras[@"site-setting/zoom"] && extras[@"word"];
  }));
  // Service-owned settings use the same gates as the Settings UI.
  auto set = [&](NSString* name, id value) {
    account::ApplyForTesting(
        snapshot(), @{
          @"actions" : @[ @{
            @"part" : @"setting",
            @"id" : key,
            @"key" : name,
            @"value" : value
          } ]
        });
  };
  set(@"zoom", @150);
  EXPECT_EQ([snapshot()[@"prefs"][key][@"zoom"] intValue], 150);
  set(@"zoom", @100);
  NSString* initial = snapshot()[@"prefs"][key][@"default-search"];
  if (initial) {
    NSString* other =
        [initial isEqual:@"duckduckgo.com"] ? @"google.com" : @"duckduckgo.com";
    set(@"default-search", other);
    EXPECT_TRUE([snapshot()[@"prefs"][key][@"default-search"] isEqual:other]);
    set(@"default-search", @"untrusted.example");
    EXPECT_TRUE([snapshot()[@"prefs"][key][@"default-search"] isEqual:other]);
    set(@"default-search", initial);
  }
  auto apply = [&](bool remove) {
    NSMutableArray* actions = [NSMutableArray array];
    auto put = ^(NSString* part, NSString* name, id value) {
      [actions addObject:@{
        @"part" : part,
        @"id" : key,
        @"key" : name,
        @"value" : remove ? NSNull.null : value
      }];
    };
    put(@"site-setting/zoom", zoom, @125);
    put(@"permission", site, @{@"state" : @"block"});
    put(@"word", @"Tangentword", @YES);
    put(@"search", search, @{
      @"title" : @"Example",
      @"keyword" : @"tangentexample",
      @"url" : @"https://example.org/?q={searchTerms}"
    });
    put(@"permission", @"camera\n*\n*", @{@"state" : @"allow"});
    account::ApplyForTesting(snapshot(), @{@"actions" : actions});
  };
  apply(false);
  NSDictionary* after = snapshot()[@"extras"][key];
  EXPECT_TRUE([after[@"search"][search][@"keyword"] isEqual:@"tangentexample"]);
  EXPECT_TRUE([after[@"word"][@"Tangentword"] boolValue]);
  EXPECT_EQ([after[@"site-setting/zoom"][zoom] intValue], 125);
  EXPECT_TRUE([after[@"permission"][site][@"state"] isEqual:@"block"]);
  auto* settings = HostContentSettingsMapFactory::GetForProfile(home);
  EXPECT_NE(settings->GetDefaultContentSetting(
                ContentSettingsType::MEDIASTREAM_CAMERA, nullptr),
            CONTENT_SETTING_ALLOW);
  apply(true);
  after = snapshot()[@"extras"][key];
  EXPECT_EQ(after[@"word"][@"Tangentword"], nil);
  EXPECT_EQ(after[@"search"][search], nil);
  EXPECT_EQ(after[@"site-setting/zoom"][zoom], nil);
  EXPECT_EQ(after[@"permission"][site], nil);
  // Remote deletes don't echo. A local reset does produce a directive.
  EXPECT_EQ([after[@"removed"][@"site-setting/zoom"] count], 0u);
  auto* map = content::HostZoomMap::GetDefaultForBrowserContext(home);
  map->SetZoomLevelForHost("example.org", 1.0);
  map->SetZoomLevelForHost("example.org", map->GetDefaultZoomLevel());
  EXPECT_TRUE([snapshot()[@"extras"][key][@"removed"][@"site-setting/zoom"]
      containsObject:zoom]);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncKeepsBookmarksThatChangedMeanwhile) {
  constexpr auto kOther = bookmarks::metrics::BookmarkEditSource::kOther;
  auto* profile = browser()->GetProfile();
  auto* marks = BookmarkModelFactory::GetForBrowserContext(profile);
  NSString* key =
      base::SysUTF8ToNSString(profile->GetPath().BaseName().value());
  auto model = [&] {
    return account::SnapshotForTesting()[@"bookmarks"][key];
  };
  ASSERT_TRUE(base::test::RunUntil([&] { return model() != nil; }));
  EXPECT_EQ(model()[@"number"], nil);
  auto* bar = marks->bookmark_bar_node();
  auto add = [&](const char16_t* title) {
    return marks->AddURL(bar, 0, title, GURL("https://example.org/"));
  };
  auto name = [](const bookmarks::BookmarkNode* node) {
    return base::SysUTF8ToNSString(node->uuid().AsLowercaseString());
  };
  const auto* two = add(u"Two");
  const auto* one = add(u"One");
  NSDictionary* before = account::SnapshotForTesting();
  auto named = [&](const bookmarks::BookmarkNode* node, NSString* title) {
    NSMutableDictionary* row = nil;
    for (NSArray* pair in before[@"bookmarks"][key][@"rows"]) {
      if ([pair[0] isEqual:name(node)])
        row = [pair[1] mutableCopy];
    }
    row[@"title"] = title;
    return row;
  };
  auto apply = [&](NSDictionary* snapshot, NSNumber* number, NSDictionary* rows,
                   NSDictionary* order) {
    account::ApplyForTesting(snapshot, @{
      @"actions" : @[ @{
        @"part" : @"item",
        @"id" : key,
        @"number" : number,
        @"rows" : rows,
        @"order" : order
      } ]
    });
  };
  // Renamed and added here, while the answer was on its way.
  marks->SetTitle(one, u"Mine", kOther);
  const auto* three = add(u"Three");
  NSString* parent = named(one, @"")[@"parent"];
  ASSERT_TRUE(parent);
  apply(before, @7,
        @{name(one) : named(one, @"Theirs"), name(two) : named(two, @"Theirs")},
        @{parent : @[ name(two), name(one) ]});
  EXPECT_EQ(one->GetTitle(), u"Mine");
  EXPECT_EQ(two->GetTitle(), u"Theirs");
  EXPECT_EQ(*bar->GetIndexOf(three), 0u);
  EXPECT_LT(*bar->GetIndexOf(two), *bar->GetIndexOf(one));
  EXPECT_TRUE([model()[@"number"] isEqual:@7]);
  // Only the person's own removals are reported.
  NSString* gone = name(two);
  apply(account::SnapshotForTesting(), @8, @{gone : NSNull.null}, @{});
  EXPECT_EQ(bar->children().size(), 2u);
  EXPECT_EQ([model()[@"removed"] count], 0u);
  NSString* mine = name(one);
  marks->Remove(one, kOther, FROM_HERE);
  EXPECT_TRUE([model()[@"removed"] isEqual:@[ mine ]]);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncTellsAnUninstallFromAMissingExtension) {
  auto* profile = browser()->GetProfile();
  NSString* key =
      base::SysUTF8ToNSString(profile->GetPath().BaseName().value());
  auto extras = [&] { return account::SnapshotForTesting()[@"extras"][key]; };
  ASSERT_TRUE(base::test::RunUntil([&] { return extras() != nil; }));
  auto* registrar = extensions::ExtensionRegistrar::Get(profile);
  auto install = [&](const char* title) {
    auto extension =
        extensions::ExtensionBuilder(title)
            .SetLocation(extensions::mojom::ManifestLocation::kInternal)
            .AddFlags(extensions::Extension::FROM_WEBSTORE)
            .Build();
    registrar->OnExtensionInstalled(extension.get(), syncer::StringOrdinal());
    return extension->id();
  };
  const auto mine = install("Mine");
  const auto theirs = install("Theirs");
  NSString* own = base::SysUTF8ToNSString(mine);
  NSString* other = base::SysUTF8ToNSString(theirs);
  EXPECT_TRUE(extras()[@"extension"][own] && extras()[@"extension"][other]);
  registrar->UninstallExtension(
      mine, extensions::UNINSTALL_REASON_USER_INITIATED, nullptr);
  auto act = [&](NSString* part, NSString* name, id value) {
    account::ApplyForTesting(account::SnapshotForTesting(), @{
      @"actions" :
          @[ @{@"part" : part, @"id" : key, @"key" : name, @"value" : value} ]
    });
  };
  act(@"extension", other, NSNull.null);
  EXPECT_EQ([extras()[@"extension"] count], 0u);
  EXPECT_TRUE([extras()[@"removed"][@"extension"] isEqual:@[ own ]]);
  act(@"observedExtra", @"extension", NSNull.null);
  EXPECT_EQ([extras()[@"removed"][@"extension"] count], 0u);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncReadsOnlyEligibleExtensionSyncStorage) {
  auto* profile = browser()->GetProfile();
  NSString* key =
      base::SysUTF8ToNSString(profile->GetPath().BaseName().value());
  auto installed =
      extensions::ExtensionBuilder("Sync storage")
          .AddAPIPermission("storage")
          .SetLocation(extensions::mojom::ManifestLocation::kInternal)
          .AddFlags(extensions::Extension::FROM_WEBSTORE)
          .Build();
  auto unpacked =
      extensions::ExtensionBuilder("Local storage")
          .AddAPIPermission("storage")
          .SetLocation(extensions::mojom::ManifestLocation::kUnpacked)
          .Build();
  auto* registry = extensions::ExtensionRegistry::Get(profile);
  registry->AddEnabled(installed);
  registry->AddEnabled(unpacked);
  auto* storage = extensions::StorageFrontend::Get(profile);
  ASSERT_TRUE(storage);
  using Area = extensions::StorageAreaNamespace;
  using Status = extensions::StorageFrontend::ResultStatus;
  auto put = [&](Area area, const std::string& field) {
    base::test::TestFuture<Status> wrote;
    storage->Set(installed, area, base::DictValue().Set(field, "blue"),
                 wrote.GetCallback());
    EXPECT_TRUE(wrote.Get().success);
  };
  put(Area::kLocal, "local");
  put(Area::kSync, "palette");
  NSString* name = base::SysUTF8ToNSString(installed->id());
  auto snapshot = [&] { return account::SnapshotForTesting(); };
  auto row = [&] { return snapshot()[@"extras"][key][@"storage"][name]; };
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return [row()[@"values"][@"palette"] isEqual:@"blue"]; }));
  EXPECT_EQ(row()[@"values"][@"local"], nil);
  EXPECT_EQ(snapshot()[@"extras"][key][@"storage"]
                      [base::SysUTF8ToNSString(unpacked->id())],
            nil);
  account::ApplyForTesting(
      snapshot(), @{
        @"actions" : @[ @{
          @"part" : @"extension-data",
          @"id" : key,
          @"key" : name,
          @"set" : @{@"palette" : @"green"},
          @"remove" : @[]
        } ]
      });
  ASSERT_TRUE(base::test::RunUntil(
      [&] { return [row()[@"values"][@"palette"] isEqual:@"green"]; }));
  base::test::TestFuture<Status> removed;
  storage->Remove(installed, Area::kSync, {"palette"}, removed.GetCallback());
  ASSERT_TRUE(removed.Get().success);
  EXPECT_TRUE(base::test::RunUntil(
      [&] { return [row()[@"removed"] containsObject:@"palette"]; }));
  registry->RemoveEnabled(installed->id());
  registry->RemoveEnabled(unpacked->id());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       SyncWaitsForLocalAddressReadback) {
  const auto space = base::Uuid::GenerateRandomV4().AsLowercaseString();
  ASSERT_TRUE(AddBoundSpace(space));
  SelectSpace(space);
  auto* profile = browser()->GetProfile();
  auto* data =
      autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
  ASSERT_TRUE(base::test::RunUntil([&] { return data->IsDataLoaded(); }));
  auto& book = data->address_data_manager();
  autofill::AutofillProfile person(autofill::AddressCountryCode("US"));
  person.SetRawInfo(autofill::NAME_FULL, u"Sample Person");
  person.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS, u"123 Test Street");
  person.SetRawInfo(autofill::ADDRESS_HOME_ZIP, u"10002");
  person.FinalizeAfterImport();
  book.AddProfile(person);
  auto stored = [&] { return book.GetProfileByGUID(person.guid()); };
  ASSERT_TRUE(base::test::RunUntil([&] { return stored() != nullptr; }));
  auto* controller = view_->SavedDataForTesting();
  ASSERT_TRUE(controller);
  controller->Navigate("addresses");
  ASSERT_TRUE(base::test::RunUntil([&] {
    return controller->status_for_testing() == "ready";
  }));
  constexpr char kEdit[] =
      R"(/save-address/{"index":0,"contact":{"name":"Sample Person","street":"123 Test Street","line2":"","city":"","state":"","country":"US","postal":"10003","email":"","company":"","phone":""}})";
  controller->Action(controller->token_for_testing() + kEdit);
  ASSERT_TRUE(base::test::RunUntil([&] {
    return controller->status_for_testing() != "saving";
  }));
  ASSERT_EQ(controller->status_for_testing(), "ready");
  ASSERT_TRUE(stored());
  EXPECT_EQ(stored()->GetRawInfo(autofill::ADDRESS_HOME_ZIP), u"10003");
  book.RemoveProfile(person.guid());
  ASSERT_TRUE(base::test::RunUntil([&] { return stored() == nullptr; }));
  controller->Action(controller->token_for_testing() + kEdit);
  EXPECT_EQ(controller->status_for_testing(), "conflict");
  EXPECT_FALSE(stored());
  controller->Deactivate();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OnlyManagedAutofillDisablementStopsSync) {
  TestingPrefServiceSimple prefs;
  const char* name = autofill::prefs::kAutofillProfileEnabled;
  prefs.registry()->RegisterBooleanPref(name, true);
  prefs.SetBoolean(name, false);
  EXPECT_TRUE(StoreSync::AutofillAllowed(prefs));
  prefs.SetManagedPref(name, base::Value(false));
  EXPECT_FALSE(StoreSync::AutofillAllowed(prefs));
  prefs.SetManagedPref(name, base::Value(true));
  EXPECT_TRUE(StoreSync::AutofillAllowed(prefs));
  prefs.RemoveManagedPref(name);
  EXPECT_TRUE(StoreSync::AutofillAllowed(prefs));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       WebDataStaysOutOfAccountSnapshots) {
  WebRows forms(browser()->GetProfile(), WebRows::Kind::kForms);
  WebRows book(browser()->GetProfile(), WebRows::Kind::kAddresses);
  forms.Add("local");
  book.Add("local");
  ASSERT_TRUE(forms.Read().contains("local"));
  ASSERT_TRUE(book.Read().contains("local"));
  auto* facts = account::SnapshotForTesting();
  ASSERT_TRUE(facts);
  EXPECT_FALSE(facts[@"forms"]);
  EXPECT_FALSE(facts[@"addresses"]);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GuestModeIsNotAProductEntryPoint) {
  EXPECT_FALSE(profiles::IsGuestModeEnabled());
  EXPECT_FALSE(profiles::IsGuestModeEnabled(*browser()->GetProfile()));
  const size_t browser_count = GetAllBrowserWindowInterfaces().size();
  base::test::TestFuture<BrowserWindowInterface *> switched;
  profiles::SwitchToGuestProfile(switched.GetCallback());
  EXPECT_EQ(switched.Get(), nullptr);
  EXPECT_EQ(GetAllBrowserWindowInterfaces().size(), browser_count);
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfilePickerAndMacMenuAreUnreachable) {
  base::RunLoop().RunUntilIdle();
  ProfilePicker::Show(ProfilePicker::Params::FromEntryPoint(
      ProfilePicker::EntryPoint::kProfileMenuManageProfiles));
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(ProfilePicker::IsOpen());
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_PROFILE_MAIN_MENU], nil);
  ProfilePicker::Hide();
  base::RunLoop().RunUntilIdle();
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileAndGoogleAccountCommandsAreDisabled) {
  base::RunLoop().RunUntilIdle();
  for (int command : {
           IDC_PROFILE_MENU_IN_APP_MENU,
           IDC_SHOW_AVATAR_MENU,
           IDC_CLOSE_PROFILE,
           IDC_ADD_NEW_PROFILE,
           IDC_MANAGE_CHROME_PROFILES,
           IDC_MANAGE_GOOGLE_ACCOUNT,
           IDC_SHOW_SIGNIN,
           IDC_SHOW_SIGNIN_WHEN_PAUSED,
           IDC_TURN_ON_SYNC,
           IDC_SHOW_SYNC_SETTINGS,
           IDC_SHOW_SYNC_PASSPHRASE_DIALOG,
       }) {
    EXPECT_FALSE(chrome::IsCommandEnabled(browser(), command)) << command;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileMenusAndAvatarButtonAreAbsent) {
  base::RunLoop().RunUntilIdle();
  AppMenuModel app_menu(/*accelerator_provider=*/nullptr, browser());
  app_menu.Init();
  EXPECT_FALSE(
      app_menu.GetIndexOfCommandId(IDC_PROFILE_MENU_IN_APP_MENU).has_value());

  BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(browser());
  ASSERT_NE(browser_view, nullptr);
  ASSERT_NE(browser_view->toolbar(), nullptr);
  AvatarToolbarButton *avatar =
      browser_view->toolbar()->avatar_toolbar_button();
  ASSERT_NE(avatar, nullptr);
  EXPECT_FALSE(avatar->GetVisible());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumBookmarkAndDownloadCommandsAndMenusAreAbsent) {
  base::RunLoop().RunUntilIdle();
  for (int command : {
           IDC_SHOW_BOOKMARK_BAR,
           IDC_SHOW_BOOKMARK_MANAGER,
           IDC_SHOW_BOOKMARK_SIDE_PANEL,
           IDC_BOOKMARK_ALL_TABS,
           IDC_SHOW_DOWNLOADS,
       }) {
    EXPECT_FALSE(chrome::IsCommandEnabled(browser(), command)) << command;
  }

  AppMenuModel app_menu(/*accelerator_provider=*/nullptr, browser());
  app_menu.Init();
  for (int command : {
           IDC_BOOKMARKS_MENU,
           IDC_SHOW_BOOKMARK_BAR,
           IDC_SHOW_BOOKMARK_MANAGER,
           IDC_SHOW_BOOKMARK_SIDE_PANEL,
           IDC_BOOKMARK_ALL_TABS,
           IDC_SHOW_DOWNLOADS,
       }) {
    EXPECT_FALSE(app_menu.GetIndexOfCommandId(command).has_value()) << command;
  }

  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_BOOKMARKS_MENU], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_BOOKMARK_BAR], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_BOOKMARK_MANAGER], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_BOOKMARK_ALL_TABS], nil);
  EXPECT_EQ([NSApp.mainMenu itemWithTag:IDC_SHOW_DOWNLOADS], nil);

  BrowserView *browser_view = BrowserView::GetBrowserViewForBrowser(browser());
  ASSERT_NE(browser_view, nullptr);
  EXPECT_FALSE(WindowFeatureController::From(browser())->SupportsWindowFeature(
      WindowFeatureController::WindowFeature::kFeatureBookmarkBar));
  EXPECT_FALSE(browser_view->IsBookmarkBarVisible());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumBookmarkNtpAndDownloadWebUIsAreUnregistered) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  const std::vector<content::WebUIConfigInfo> registered_configs =
      configs.GetWebUIConfigList(browser()->GetProfile());
  auto is_registered = [&registered_configs](const char *url) {
    const url::Origin origin = url::Origin::Create(GURL(url));
    return std::any_of(registered_configs.begin(), registered_configs.end(),
                       [&origin](const content::WebUIConfigInfo &config) {
                         return config.origin == origin;
                       });
  };
  for (const char *url : {
           "chrome://bookmarks/",
           "chrome://bookmarks-side-panel.top-chrome/",
           "chrome://downloads/",
           "chrome://newtab/",
           "chrome://new-tab-page/",
           "chrome://new-tab-page-third-party/",
           "chrome://newtab-footer/",
       }) {
    EXPECT_FALSE(is_registered(url)) << url;
    EXPECT_EQ(configs.GetConfig(browser()->GetProfile(), GURL(url)), nullptr)
        << url;
  }

  for (std::string_view host : {"bookmarks", "downloads", "newtab",
                                "new-tab-page", "new-tab-page-third-party"}) {
    EXPECT_FALSE(std::ranges::any_of(chrome::ChromeURLHosts(),
                                     [host](base::cstring_view listed) {
                                       return std::string_view(listed) == host;
                                     }))
        << host;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       RetainedWebPageCannotOpenRemovedChromiumSurfaces) {
  // The page lives where every page does, in the shown space's host.
  const std::string space_id =
      base::Uuid::GenerateRandomV4().AsLowercaseString();
  Browser *host = AddBoundSpace(space_id);
  ASSERT_NE(host, nullptr);
  SelectSpace(space_id);
  AddTab(host, /*foreground=*/true, GURL(chrome::kChromeUIHistoryURL));
  content::WebContents *source = host->tab_strip_model()->GetWebContentsAt(
      host->tab_strip_model()->count() - 1);
  ASSERT_NE(source, nullptr);
  ASSERT_TRUE(content::WaitForLoadStop(source));

  for (const char *url : {
           "chrome://bookmarks/",
           "chrome://downloads/",
           "chrome://newtab/",
           "chrome://new-tab-page/",
       }) {
    content::WebContentsAddedObserver added;
    ASSERT_TRUE(
        content::ExecJs(source, base::StringPrintf("window.open('%s')", url)));
    content::WebContents *opened = added.GetWebContents();
    ASSERT_NE(opened, nullptr) << url;
    base::RunLoop().RunUntilIdle();
    EXPECT_EQ(opened->GetWebUI(), nullptr) << url;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       IncognitoStartsWithoutChromiumNewTabPage) {
  chrome::NewIncognitoWindow(browser()->GetProfile());
  Browser *incognito = nullptr;
  for (BrowserWindowInterface *window : GetAllBrowserWindowInterfaces()) {
    Browser *candidate = tangent::BrowserForInterface(window);
    if (candidate && candidate->GetProfile()->IsIncognitoProfile()) {
      incognito = candidate;
      break;
    }
  }
  ASSERT_NE(incognito, nullptr);
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(incognito->tab_strip_model()->count(), 0);
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       OpenLinkInProfileContextMenuIsUnreachable) {
  base::RunLoop().RunUntilIdle();
  base::test::TestFuture<Profile *> profile_created;
  ProfileManager::CreateMultiProfileAsync(
      u"Context Menu Target", profiles::GetPlaceholderAvatarIndex(),
      /*is_hidden=*/false, profile_created.GetCallback());
  Profile *secondary = profile_created.Get();
  ASSERT_NE(secondary, nullptr);
  ProfileAttributesEntry *entry =
      g_browser_process->profile_manager()
          ->GetProfileAttributesStorage()
          .GetProfileAttributesWithPath(secondary->GetPath());
  ASSERT_NE(entry, nullptr);
  entry->SetActiveTimeToNow();
  Browser *secondary_browser = BrowserForInterface(CreateBrowser(secondary));
  ASSERT_NE(secondary_browser, nullptr);
  secondary_browser->GetWindow()->Show();
  secondary_browser->GetWindow()->Activate();
  base::RunLoop().RunUntilIdle();

  content::ContextMenuParams params;
  params.page_url = GURL("https://example.test/");
  params.frame_url = params.page_url;
  params.link_url = GURL("https://linked.example/");
  params.unfiltered_link_url = params.link_url;
  std::unique_ptr<TestRenderViewContextMenu> menu =
      std::make_unique<TestRenderViewContextMenu>(*browser()
                                                       ->tab_strip_model()
                                                       ->GetActiveWebContents()
                                                       ->GetPrimaryMainFrame(),
                                                  params);
  menu->Init();
  EXPECT_FALSE(menu->IsItemPresent(IDC_CONTENT_CONTEXT_OPENLINKINPROFILE));
  // Chromium 156 dropped IDC_OPEN_LINK_IN_PROFILE_LAST; the block still ends
  // where the next one (smart selection actions) begins.
  EXPECT_FALSE(menu->IsItemInRangePresent(
      IDC_OPEN_LINK_IN_PROFILE_FIRST,
      IDC_CONTENT_CONTEXT_START_SMART_SELECTION_ACTION1 - 1));

  NSMenu *dock_menu = [NSApp.delegate applicationDockMenu:NSApp];
  for (NSMenuItem *item in dock_menu.itemArray) {
    EXPECT_NE(item.action, @selector(switchToProfileFromDock:));
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumProfileSigninAndSyncWebUIsAreUnregistered) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  const std::vector<content::WebUIConfigInfo> registered_configs =
      configs.GetWebUIConfigList(browser()->GetProfile());
  auto is_registered = [&registered_configs](const char *url) {
    const url::Origin origin = url::Origin::Create(GURL(url));
    return std::any_of(registered_configs.begin(), registered_configs.end(),
                       [&origin](const content::WebUIConfigInfo &config) {
                         return config.origin == origin;
                       });
  };
  for (const char *url : {
           "chrome://profile-picker/",
           "chrome://profile-internals/",
           "chrome://profile-customization/",
           "chrome://intro/",
           "chrome://managed-user-profile-notice/",
           "chrome://signin-error/",
           "chrome://signin-email-confirmation/",
           "chrome://signin-internals/",
           "chrome://dice-web-signin-intercept/",
           "chrome://feature-showcase/",
           "chrome://signout-confirmation/",
           "chrome://sync-confirmation/",
           "chrome://history-sync-optin/",
           "chrome://batch-upload/",
           "chrome://sync-internals/",
       }) {
    EXPECT_FALSE(is_registered(url)) << url;
  }

  for (std::string_view host :
       {"profile-internals", "signin-internals", "sync-internals"}) {
    EXPECT_FALSE(std::ranges::any_of(chrome::ChromeURLHosts(),
                                     [host](base::cstring_view listed) {
                                       return std::string_view(listed) == host;
                                     }))
        << host;
  }
}

class TangentSettingsLogoTest : public TangentBrowserTestBase {};

IN_PROC_BROWSER_TEST_F(TangentSettingsLogoTest,
                       SettingsUsesBrandedLogoInBothAppearances) {
  ASSERT_TRUE(ui_test_utils::NavigateToURL(
      browser(), GURL("chrome://settings/?chromium=1")));
  auto* contents = browser()->tab_strip_model()->GetActiveWebContents();
  ASSERT_TRUE(contents);
  EXPECT_EQ(true, content::EvalJs(contents, R"JS(
    (async () => {
      await customElements.whenDefined('settings-ui');
      const settings = document.querySelector('settings-ui').shadowRoot;
      for (const tag of ['cr-toolbar', 'cr-drawer']) {
        await customElements.whenDefined(tag);
        const component = settings.querySelector(tag);
        await component.updateComplete;
        const logo = component.shadowRoot.querySelector('#product-logo');
        if (!logo || logo.parentElement.querySelector('source') ||
            !logo.srcset.includes('chrome://theme/current-channel-logo@1x') ||
            !logo.srcset.includes('chrome://theme/current-channel-logo@2x')) {
          return false;
        }
        await logo.decode();
      }
      return true;
    })()
  )JS"));
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumSettingsProfileAndSyncRoutesAreRejected) {
  base::RunLoop().RunUntilIdle();
  content::WebUIConfigMap &configs = content::WebUIConfigMap::GetInstance();
  EXPECT_NE(configs.GetConfig(browser()->GetProfile(),
                              GURL(chrome::kChromeUISettingsURL)),
            nullptr);
  for (const char *url : {
           "chrome://settings/people",
           "chrome://settings/manageProfile",
           "chrome://settings/account",
           "chrome://settings/googleServices",
           "chrome://settings/signOut",
           "chrome://settings/syncSetup",
           "chrome://settings/syncSetup/advanced",
       }) {
    EXPECT_EQ(configs.GetConfig(browser()->GetProfile(), GURL(url)), nullptr)
        << url;
  }
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       GoogleAccountConsistencyIsDisabled) {
  base::RunLoop().RunUntilIdle();
  EXPECT_EQ(AccountConsistencyModeManager::GetMethodForProfile(
                browser()->GetProfile()),
            signin::AccountConsistencyMethod::kDisabled);
  EXPECT_FALSE(AccountConsistencyModeManager::IsDiceEnabledForProfile(
      browser()->GetProfile()));
  EXPECT_FALSE(AccountConsistencyModeManager::IsMirrorEnabledForProfile(
      browser()->GetProfile()));
}

// The history sync promo has no test here: patches/signin.patch removes it at
// build time, and scripts/check-signin-surfaces-absent.py reads the built bundle.

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       ChromiumSyncCannotStartEvenWithACustomTransport) {
  base::RunLoop().RunUntilIdle();
  EXPECT_FALSE(base::CommandLine::ForCurrentProcess()->HasSwitch(
      syncer::kSyncServiceURL));
  EXPECT_FALSE(syncer::IsSyncAllowedByFlag());
  EXPECT_TRUE(syncer::GetSyncServiceURL(*base::CommandLine::ForCurrentProcess(),
                                        version_info::Channel::UNKNOWN)
                  .is_empty());
  EXPECT_EQ(SyncServiceFactory::GetForProfile(browser()->GetProfile()),
            nullptr);

  base::CommandLine google_transport(base::CommandLine::NO_PROGRAM);
  google_transport.AppendSwitchASCII(
      syncer::kSyncServiceURL,
      "https://clients4.google.com/chrome-sync/command/");
  EXPECT_TRUE(syncer::GetSyncServiceURL(google_transport,
                                        version_info::Channel::UNKNOWN)
                  .is_empty());

  base::CommandLine future_transport(base::CommandLine::NO_PROGRAM);
  future_transport.AppendSwitchASCII(
      syncer::kSyncServiceURL,
      "https://sync.example.test/chrome-sync/command/");
  EXPECT_TRUE(syncer::GetSyncServiceURL(future_transport,
                                        version_info::Channel::UNKNOWN)
                  .is_empty());
}

IN_PROC_BROWSER_TEST_F(TangentWorkspacePresentationTest,
                       BackingPropertiesChangePushesScaleWithoutResize) {
  // Let deferred startup selection/restore commit before the test closes the
  // only browser; otherwise its posted restore can begin during teardown.
  base::RunLoop().RunUntilIdle();
  std::vector<double> pushed_scales;
  SetBackingScaleCallbackForTesting(
      base::BindRepeating([](std::vector<double> *values,
                             double scale) { values->push_back(scale); },
                          &pushed_scales));
  NSWindow *window =
      browser()->GetWindow()->GetNativeWindow().GetNativeNSWindow();
  EXPECT_NE(window, nil);
  if (window) {
    [NSNotificationCenter.defaultCenter
        postNotificationName:NSWindowDidChangeBackingPropertiesNotification
                      object:window];
  }
  SetBackingScaleCallbackForTesting({});

  ASSERT_EQ(pushed_scales.size(), 1u);
  EXPECT_DOUBLE_EQ(pushed_scales.front(), window.backingScaleFactor);
}

}  // namespace tangent::presentation_test
