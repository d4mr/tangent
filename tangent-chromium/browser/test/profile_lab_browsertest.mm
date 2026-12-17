// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
#import <Security/Security.h>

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
#include "chrome/browser/browsing_data/chrome_browsing_data_remover_constants.h"
#include "chrome/browser/first_run/upgrade_util.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_factory.h"
#include "chrome/browser/spellchecker/spellcheck_service.h"
#include "chrome/browser/sync/local_or_syncable_bookmark_sync_service_factory.h"
#include "chrome/browser/themes/theme_service.h"
#include "chrome/browser/themes/theme_service_factory.h"
#include "chrome/browser/ui/tabs/split_tab_metrics.h"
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
#include "components/history/core/browser/history_service.h"
#include "components/history/core/browser/history_service_observer.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_consumer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/policy/core/browser/browser_policy_connector.h"
#include "components/policy/core/common/mock_configuration_policy_provider.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/sync/base/pref_names.h"
#include "components/sync/model/data_type_local_change_processor.h"
#include "components/sync/protocol/bookmark_model_metadata.pb.h"
#include "components/sync_bookmarks/bookmark_sync_service.h"
#include "components/webdata/common/web_data_results.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/test/browsing_data_remover_test_util.h"
#include "extensions/browser/api/storage/storage_area_namespace.h"
#include "extensions/browser/api/storage/storage_frontend.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/pending_extension_manager.h"
#include "extensions/browser/permissions/permissions_updater.h"
#include "extensions/browser/uninstall_reason.h"
#include "extensions/common/extension_urls.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_options.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/sync/data_removal_mac.h"
#include "tangent/browser/sync/payment_recorder.h"
#include "tangent/browser/sync/store_sync.h"
#include "tangent/browser/sync/tangent_account_mac.h"
#include "tangent/browser/test/sheet_test_util.h"
#include "tangent/browser/test/sync_web_store.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "tangent/browser/ui/views/tangent_settings_controller.h"
#include "third_party/blink/public/common/page/page_zoom.h"

@protocol ProfileLabAccount
- (void)start;
- (void)wake:(NSNotification*)event;
@end
namespace tangent::presentation_test {
namespace {

using bookmarks::BookmarkNode;
constexpr auto kOther = bookmarks::metrics::BookmarkEditSource::kOther;
constexpr char kSchool[] = "5a000000-0000-4000-8000-000000000001";
constexpr char kOffice[] = "5a000000-0000-4000-8000-000000000002";
constexpr char kWork[] = "5a000000-0000-4000-8000-000000000003";
// IDs derived from the two synthetic manifest keys in InstallExtension.
constexpr char kExtension[] = "bjoelncniaglondmdgepnienalpccakp";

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

}  // namespace

class ProfileLabTest : public TangentWorkspacePresentationTest {
 protected:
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
  NSString* Says() { return [account_ valueForKey:@"status"]; }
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
    Marks(profile)->AddURL(bar, bar->children().size(), Wide(title), GURL(url));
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
  size_t VisitCount(Profile* profile, const GURL& page) {
    base::CancelableTaskTracker tracker;
    base::test::TestFuture<history::QueryURLAndVisitsResult> result;
    History(profile)->QueryURLAndVisits(
        page, history::VisitQuery404sPolicy::kInclude404s, result.GetCallback(),
        &tracker);
    return result.Get().visits.size();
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
  // The site keeps someone signed in with this. Without a value it removes it,
  // as it does when they sign out.
  static void SetCookie(Profile* profile,
                        const std::string& site,
                        const std::string& value) {
    const GURL url("https://" + site + "/");
    auto cookie = net::CanonicalCookie::CreateForTesting(
        url,
        "sid=" + value +
            "; Secure; Path=/; Max-Age=" + (value.empty() ? "0" : "864000"),
        base::Time::Now(), net::CookieSourceType::kHTTP);
    ASSERT_TRUE(cookie);
    base::test::TestFuture<net::CookieAccessResult> set;
    Jar(profile)->SetCanonicalCookie(*cookie, url,
                                     net::CookieOptions::MakeAllInclusive(),
                                     set.GetCallback());
    EXPECT_TRUE(set.Get().status.IsInclude());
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
  static scoped_refptr<autofill::AutofillWebDataService> Web(Profile* profile) {
    return WebDataServiceFactory::GetAutofillWebDataForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }

  static autofill::PersonalDataManager& Data(Profile* profile) {
    return *autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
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
    auto order = [](int i) {
      return base::StringPrintf("https://o%d.test/", i);
    };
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
            auto id =
                bridge->AddRow(space_id, "Space", GURL(favorite), u"Favorite",
                               std::nullopt, base::Uuid::GenerateRandomV4());
            ASSERT_TRUE(id);
            EXPECT_TRUE(bridge->SetFavorite(space_id, "Space", *id, true));
            r = row(favorite);
          }
          ASSERT_TRUE(r);
          EXPECT_TRUE(
              bridge->SetNodeIcon(space_id, r->saved_id, two(v) ? "📕" : "📗"));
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
            EXPECT_TRUE(bridge->SetSavedSplitShape(space_id, s->folder_id,
                                                   SavedSplitLayout::kStacked,
                                                   0.25, s->TabIds()));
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
          History(profile)->DeleteURLs(
              {GURL("https://visit.test/one"), GURL("https://visit.test/two")});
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
          const auto addresses =
              Data(profile).address_data_manager().GetProfiles();
          if (!addresses.empty())
            next.set_billing_address_id(addresses.front()->guid());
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
                  : autofill::AutofillProfile(
                        autofill::AddressCountryCode("US"));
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
        "sign-in to a site",
        [=](const std::string& v) { SetCookie(profile, "shop.test", v); },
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
          const int percent =
              std::lround(100 * blink::ZoomLevelToZoomFactor(
                                    zoom->GetZoomLevelForHostAndScheme(
                                        "https", "zoom.test")));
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
          const auto is =
              TangentSettingsController::SyncedSearchProvider(profile);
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
      all += "cards " +
             base::NumberToString(Data(profile)
                                      .payments_data_manager()
                                      .GetLocalCreditCards()
                                      .size()) +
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

  base::FilePath root_;
  id __strong account_;
  raw_ptr<Profile, DisableDanglingPtrDetection> home_ = nullptr;
  scoped_refptr<const extensions::Extension> extension_;
};

IN_PROC_BROWSER_TEST_F(ProfileLabTest, DISABLED_Files) {
  const auto* cmd = base::CommandLine::ForCurrentProcess();
  root_ = cmd->GetSwitchValuePath("tangent-sync-test-dir");
  const auto mode = cmd->GetSwitchValueASCII("file-operation");
  const auto folder = cmd->GetSwitchValuePath("user-data-dir");
  ASSERT_TRUE(root_.IsAbsolute() && folder.IsAbsolute());
  ASSERT_TRUE(cmd->HasSwitch("tangent-sync-lab"));
  ASSERT_TRUE(File(root_.AppendASCII("synthetic")));
  ASSERT_EQ(folder, g_browser_process->profile_manager()->user_data_dir());
  home_ = browser()->GetProfile();
  ASSERT_TRUE(Until([&] { return Loaded(home_); }));
  Write("home", home_->GetPath().BaseName().value());
  if (mode == "seed") {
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
    ASSERT_NO_FATAL_FAILURE(InstallExtension());
    auto* marks = Marks(home_);
    auto* outer = marks->AddFolder(marks->bookmark_bar_node(), 0, u"Outer");
    auto* inner = marks->AddFolder(outer, 0, u"Inner");
    for (int i = 0; i < 2; ++i)
      marks->AddURL(inner, i, u"Twin", GURL("https://twins.test/"));
    auto* work = ProfileWithId(kWork);
    ASSERT_TRUE(work);
    ASSERT_TRUE(Until([&] { return Loaded(work); }));
    AddLink(work, "https://office.test/", "Work link");
    SetPassword(work, "office", "fixed");
    SetCookie(home_, "shared.test", "fixed");
    SetPassword(home_, "stable", "fixed");
  } else {
    extension_ =
        extensions::ExtensionRegistry::Get(home_)->GetInstalledExtension(
            kExtension);
  }
  ASSERT_TRUE(extension_);
  const auto kinds = Kinds(home_, "Home", kSchool);
  const auto list = {"space look",
                     "bookmark",
                     "folder with a bookmark",
                     "saved tab",
                     "favorite",
                     "Split View of four",
                     "password",
                     "address",
                     "card",
                     "setting",
                     "history",
                     "sign-in to a site",
                     "what an extension saved",
                     "contact suggestion",
                     "dictionary word",
                     "search shortcut",
                     "zoom of a site"};
  if (mode == "seed" || mode == "edit") {
    const std::string expected = mode == "seed" ? "one" : "two";
    for (const char* name : list) {
      const auto& kind = HomeKind(kinds, name);
      kind.put(expected);
      EXPECT_TRUE(Until([&] { return kind.get() == expected; }, 12)) << name;
    }
    if (mode == "edit") {
      AddLink(home_, "https://added.test/", "Added");
      SetPassword(home_, "new", "pending");
      SetCookie(home_, "pending.test", "pending");
      service_->RenameSpace(kSchool, "Fieldwork");
    }
  }
  auto report = [&](std::string name) {
    std::string text = Everything();
    for (const char* key : list)
      text += std::string(key) + " = " + HomeKind(kinds, key).get() + "\n";
    for (auto* card : Data(home_).payments_data_manager().GetLocalCreditCards())
      text += "card " + card->guid() + " billing " +
              card->billing_address_id() + "\n";
    for (auto* entry : Data(home_).address_data_manager().GetProfiles())
      text += "address " + entry->guid() + "\n";
    for (auto site : {"shared.test", "pending.test"})
      text += std::string(site) + " = " + Cookie(home_, site) + "\n";
    for (auto url : {"https://visit.test/one", "https://visit.test/two"})
      text += std::string(url) + " = " +
              base::NumberToString(VisitCount(home_, GURL(url))) + "\n";
    Write(name, text);
  };
  report("initial");
  if (mode != "connect")
    return;

  ASSERT_NO_FATAL_FAILURE(Open());
  ASSERT_TRUE([[account_ valueForKey:@"lab"] boolValue]);
  ASSERT_TRUE(Until([&] { return [account_ valueForKey:@"record"] != nil; }));
  auto record = File(root_.AppendASCII("account.json"));
  ASSERT_TRUE(record);
  NSData* bytes = [NSData dataWithBytes:record->data() length:record->size()];
  NSDictionary* local = [NSJSONSerialization JSONObjectWithData:bytes
                                                        options:0
                                                          error:nil];
  ASSERT_TRUE(local[@"session"] && local[@"account"]);
  [account_ setValue:local forKey:@"record"];
  Close();
  [(id<ProfileLabAccount>)account_ start];
  Write("started", "yes");
  int round = 0;
  ASSERT_TRUE(Until(
      [&] {
        if (File(root_.AppendASCII("finish")))
          return true;
        auto n = base::NumberToString(round);
        if (File(root_.AppendASCII("probe" + n))) {
          [(id<ProfileLabAccount>)account_ wake:nil];
          Write("status" + n, base::SysNSStringToUTF8(Says() ?: @""));
          report("read" + n);
          ++round;
        }
        return false;
      },
      600));
  report("final");
  Write("status", base::SysNSStringToUTF8(Says() ?: @""));
}
}  // namespace tangent::presentation_test
