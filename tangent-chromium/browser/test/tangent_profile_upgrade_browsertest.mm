// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.
//
// What people have, across an update of Chromium. scripts/profile_upgrade.py
// runs these steps in processes of their own, over one made-up data folder and
// with different builds: Write fills it, Read lists what is in it without
// changing anything, Use adds to it. The lists are compared by the script, so
// that what the old build itself changes at a restart is told apart from what
// the new one does.

#include "base/files/file_util.h"
#include "base/json/json_writer.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/cancelable_task_tracker.h"
#include "base/threading/thread_restrictions.h"
#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/history/history_service_factory.h"
#include "chrome/browser/password_manager/factories/profile_password_store_factory.h"
#include "chrome/browser/search_engines/template_url_service_factory.h"
#include "chrome/browser/spellchecker/spellcheck_factory.h"
#include "chrome/browser/spellchecker/spellcheck_service.h"
#include "chrome/browser/themes/theme_service.h"
#include "chrome/browser/themes/theme_service_factory.h"
#include "chrome/browser/ui/toolbar/toolbar_actions_model.h"
#include "chrome/browser/webdata_services/web_data_service_factory.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/data_manager/payments/payments_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "components/autofill/core/browser/data_model/payments/credit_card.h"
#include "components/autofill/core/browser/data_model/payments/iban.h"
#include "components/autofill/core/browser/webdata/autocomplete/autocomplete_entry.h"
#include "components/autofill/core/browser/webdata/autofill_webdata_service.h"
#include "components/autofill/core/common/form_field_data.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/download_url_parameters.h"
#include "components/history/core/browser/history_service.h"
#include "components/keyed_service/core/service_access_type.h"
#include "components/password_manager/core/browser/password_store/password_store_consumer.h"
#include "components/password_manager/core/browser/password_store/password_store_interface.h"
#include "components/password_manager/core/browser/password_store/stored_credential.h"
#include "components/safe_browsing/core/common/safe_browsing_prefs.h"
#include "components/search_engines/template_url.h"
#include "components/search_engines/template_url_service.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/webdata/common/web_data_results.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/test/url_loader_interceptor.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_options.h"
#include "net/traffic_annotation/network_traffic_annotation_test_helper.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "tangent/browser/archive/tab_archive.h"
#include "tangent/browser/import/tangent_onboarding_service.h"
#include "tangent/browser/profile_directory.h"
#include "tangent/browser/test/workspace_presentation_test.h"
#include "third_party/blink/public/common/page/page_zoom.h"

namespace tangent::presentation_test {
namespace {

// The report goes to `--tangent-upgrade-report`. Unpacked extensions and
// downloaded files are in `--tangent-upgrade-files`.
constexpr char kReport[] = "tangent-upgrade-report";
constexpr char kFiles[] = "tangent-upgrade-files";

constexpr char kAlpha[] = "a1000000-0000-4000-8000-000000000001";
constexpr char kBeta[] = "a1000000-0000-4000-8000-000000000002";
constexpr char kGamma[] = "a1000000-0000-4000-8000-000000000003";
constexpr char kDelta[] = "a1000000-0000-4000-8000-000000000004";
constexpr char kWork[] = "a2000000-0000-4000-8000-000000000001";
constexpr char kThird[] = "a2000000-0000-4000-8000-000000000002";
constexpr int kVisits = 10000;

// Default and other ports, addresses, IPv6, and names with an underscore: the
// characters that upstream writes into names of storage folders.
constexpr const char* kOrigins[] = {
    "https://plain.test/",          "https://port.test:8443/",
    "https://high.port.test:65535/", "http://insecure.test/",
    "http://insecure.test:8080/",   "http://127.0.0.1/",
    "http://127.0.0.1:53701/",      "https://192.168.7.9/",
    "https://10.1.2.3:9443/",       "http://[::1]/",
    "https://[::1]:53702/",         "https://[2001:db8::7]/",
    "https://[2001:db8::7]:8443/",  "https://under_score.test/",
    "https://under_score.test:81/", "https://xn--mnchen-3ya.test/",
    "http://localhost:3000/",       "https://a.b.c.d.long.test:444/",
};

// Everything a site can keep. `put` writes `tag`, `get` says what's there.
constexpr char kSiteScript[] = R"JS(
  const wait = request => new Promise((ok, no) => {
    request.onsuccess = () => ok(request.result);
    request.onerror = () => no(request.error);
  });
  const digest = async bytes => {
    let sum = 0;
    for (const byte of new Uint8Array(bytes)) sum = (sum * 31 + byte) >>> 0;
    return bytes.byteLength + ':' + sum;
  };
  const database = () => {
    const request = indexedDB.open('upgrade', 3);
    request.onupgradeneeded = () => {
      const store = request.result.createObjectStore('rows', {keyPath: 'id'});
      store.createIndex('by-name', 'name');
      request.result.createObjectStore('plain', {autoIncrement: true});
    };
    return wait(request);
  };
  const legacy = () => new Promise((ok, no) =>
      webkitRequestFileSystem(TEMPORARY, 1 << 20, ok, no));
  const big = tag => new Uint8Array(300000).map(
      (_, i) => (i * 7 + tag.length + tag.charCodeAt(0)) & 255);
  const parts = {
    local: {
      put: tag => {
        localStorage.setItem('tag', tag);
        localStorage.setItem('ключ 🗝 ' + tag, 'значение\u0000\n' + tag);
        localStorage.setItem('long ' + tag, tag.repeat(5000));
      },
      get: () => Object.keys(localStorage).sort().map(
          key => [key, localStorage.getItem(key).length > 200
              ? 'length ' + localStorage.getItem(key).length
              : localStorage.getItem(key)]),
    },
    indexed: {
      put: async tag => {
        const db = await database();
        const writes = db.transaction(['rows', 'plain'], 'readwrite');
        writes.objectStore('rows').put({
          id: tag, name: 'name of ' + tag, when: new Date(1700000000000),
          nested: {list: [1, 2.5, null, true], map: new Map([['a', 1]])},
          bytes: new Uint8Array([0, 1, 255]), blob: new Blob([big(tag)]),
        });
        writes.objectStore('plain').put('plain ' + tag);
        await new Promise((ok, no) => {
          writes.oncomplete = ok;
          writes.onerror = writes.onabort = () => no(writes.error);
        });
        db.close();
      },
      get: async () => {
        const db = await database();
        const rows = await wait(db.transaction('rows').objectStore('rows')
                                  .index('by-name').getAll());
        const plain =
            await wait(db.transaction('plain').objectStore('plain').getAll());
        const list = [];
        for (const row of rows) {
          list.push([row.id, row.name, row.when.getTime(), row.nested.list,
                     [...row.nested.map], [...row.bytes],
                     await digest(await row.blob.arrayBuffer())]);
        }
        db.close();
        return {version: db.version, list, plain};
      },
    },
    cache: {
      put: async tag => {
        const cache = await caches.open('cache ' + tag);
        await cache.put('/cached/' + tag, new Response(big(tag), {
          headers: {'x-tag': tag, 'content-type': 'application/x-test'}}));
      },
      get: async () => {
        const list = [];
        for (const name of (await caches.keys()).sort()) {
          const cache = await caches.open(name);
          for (const request of await cache.keys()) {
            const response = await cache.match(request);
            list.push([name, new URL(request.url).pathname,
                       response.headers.get('x-tag'),
                       await digest(await response.arrayBuffer())]);
          }
        }
        return list;
      },
    },
    files: {
      put: async tag => {
        const root = await navigator.storage.getDirectory();
        const folder =
            await root.getDirectoryHandle('folder ' + tag, {create: true});
        const file = await folder.getFileHandle('file é.bin', {create: true});
        const writer = await file.createWritable();
        await writer.write(big(tag));
        await writer.close();
      },
      get: async () => {
        const list = [];
        const walk = async (folder, path) => {
          for await (const [name, handle] of folder.entries()) {
            if (handle.kind === 'directory') {
              await walk(handle, path + name + '/');
            } else {
              const file = await handle.getFile();
              list.push([path + name, await digest(await file.arrayBuffer())]);
            }
          }
        };
        await walk(await navigator.storage.getDirectory(), '/');
        return list.sort();
      },
    },
    sandbox: {
      put: async tag => {
        const system = await legacy();
        const entry = await new Promise((ok, no) =>
            system.root.getFile('old ' + tag, {create: true}, ok, no));
        const writer = await new Promise((ok, no) => entry.createWriter(ok, no));
        await new Promise((ok, no) => {
          writer.onwriteend = ok;
          writer.onerror = () => no(writer.error);
          writer.write(new Blob(['legacy ' + tag]));
        });
      },
      get: async () => {
        const system = await legacy();
        const entries = await new Promise((ok, no) =>
            system.root.createReader().readEntries(ok, no));
        const list = [];
        for (const entry of entries) {
          const file = await new Promise((ok, no) => entry.file(ok, no));
          list.push([entry.name, await file.text()]);
        }
        return list.sort();
      },
    },
    worker: {
      put: async () => {
        await navigator.serviceWorker.register('/worker.js');
        await navigator.serviceWorker.ready;
      },
      get: async () => {
        const list = [];
        for (const found of await navigator.serviceWorker.getRegistrations()) {
          const worker = found.active;
          if (!worker) { list.push([found.scope, 'not active']); continue; }
          const channel = new MessageChannel();
          const answer = new Promise(ok => {
            channel.port1.onmessage = event => ok(event.data);
          });
          worker.postMessage('who', [channel.port2]);
          list.push([found.scope, worker.scriptURL, await answer]);
        }
        return list;
      },
    },
  };
  const run = async (what, tag) => {
    const all = {};
    for (const [name, part] of Object.entries(parts)) {
      if (location.protocol === 'chrome-extension:' &&
          (name === 'worker' || name === 'sandbox')) continue;
      try {
        all[name] = (await Promise.race([
          (async () => await part[what](tag))(),
          new Promise((_, no) => setTimeout(() => no('no answer'), 20000)),
        ])) ?? 'done';
      } catch (error) { all[name] = 'refused: ' + (error?.name ?? error); }
    }
    return JSON.stringify(all);
  };
)JS";

// The version is in the script, so a script that was fetched again shows.
constexpr char kWorkerScript[] = R"JS(
  self.addEventListener('install', () => self.skipWaiting());
  self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
  self.addEventListener('message', e => e.ports[0].postMessage('worker one'));
)JS";

// In the place of the network, for every address there is. The port, the
// scheme and the address are then free to choose, and nothing leaves this Mac.
bool Serve(content::URLLoaderInterceptor::RequestParams* params) {
  const GURL& url = params->url_request.url;
  if (!url.SchemeIsHTTPOrHTTPS())
    return false;
  std::string type = "text/html", body;
  const std::string path(url.path());
  if (path == "/worker.js") {
    type = "text/javascript";
    body = kWorkerScript;
  } else if (path.starts_with("/files/")) {
    type = "application/octet-stream";
    body = "A made-up file: " + path + std::string(5000, '.');
  } else {
    body = "<!doctype html><title>Page " + path +
           "</title><link rel=icon href='data:image/png;base64,iVBORw0KGgoAAAAN"
           "SUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAA"
           "AABJRU5ErkJggg=='><p>" +
           path + "</p><div style='height:4000px'></div>";
  }
  content::URLLoaderInterceptor::WriteResponse(
      "HTTP/1.1 200 OK\nContent-Type: " + type + "\n\n", body,
      params->client.get(), std::nullopt, url);
  return true;
}

std::string Text(std::u16string_view text) {
  return base::UTF16ToUTF8(text);
}
std::string Text(base::Time time) {
  return base::NumberToString(
      time.ToDeltaSinceWindowsEpoch().InMicroseconds());
}
base::Uuid Id(const std::string& text) {
  return base::Uuid::ParseLowercase(text);
}

class Passwords final : public password_manager::PasswordStoreConsumer {
 public:
  using Rows = std::vector<password_manager::StoredCredential>;
  Rows Read(password_manager::PasswordStoreInterface* store) {
    base::RunLoop loop;
    done_ = loop.QuitClosure();
    store->GetAllLogins(weak_.GetWeakPtr());
    loop.Run();
    return std::move(rows_);
  }

 private:
  void OnGetPasswordStoreResultsOrErrorFrom(
      password_manager::PasswordStoreInterface*,
      base::expected<Rows, password_manager::PasswordStoreBackendError> result)
      override {
    EXPECT_TRUE(result.has_value()) << "The passwords can't be read";
    if (result.has_value())
      rows_ = std::move(*result);
    std::move(done_).Run();
  }
  Rows rows_;
  base::OnceClosure done_;
  base::WeakPtrFactory<Passwords> weak_{this};
};

class TangentProfileFoldersTest : public TangentWorkspacePresentationTest {
 protected:
  TangentProfileFoldersTest() {
    // A start as people have it: what was open comes back and nothing else.
    // The first one of all has nothing to bring back.
    const std::string name =
        testing::UnitTest::GetInstance()->current_test_info()->name();
    set_open_about_blank_on_browser_launch(name.ends_with("Write"));
  }

  void SetUpInProcessBrowserTestFixture() override {
    TangentWorkspacePresentationTest::SetUpInProcessBrowserTestFixture();
    network_ = std::make_unique<content::URLLoaderInterceptor>(
        base::BindRepeating(&Serve));
  }

  void SetUpOnMainThread() override {
    TangentWorkspacePresentationTest::SetUpOnMainThread();
    if (HasFatalFailure())
      return;
    home_ = browser()->GetProfile();
    // The script ends some starts right here, or shortly before or after.
    printf("UPGRADE started\n");
    fflush(stdout);
  }

  void TearDownOnMainThread() override {
    home_ = nullptr;
    network_.reset();
    TangentWorkspacePresentationTest::TearDownOnMainThread();
  }

  static base::FilePath Path(const char* name) {
    return base::CommandLine::ForCurrentProcess()->GetSwitchValuePath(name);
  }

  // ---- Services ----

  static Profile* ProfileAt(const std::string& id) {
    auto* manager = g_browser_process->profile_manager();
    const auto path = manager->user_data_dir().AppendASCII(id);
    base::ScopedAllowBlockingForTesting allow;
    return manager->GetProfile(path);
  }
  static history::HistoryService* History(Profile* profile) {
    return HistoryServiceFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }
  static scoped_refptr<password_manager::PasswordStoreInterface> Logins(
      Profile* profile) {
    return ProfilePasswordStoreFactory::GetForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }
  static scoped_refptr<autofill::AutofillWebDataService> Web(
      Profile* profile) {
    return WebDataServiceFactory::GetAutofillWebDataForProfile(
        profile, ServiceAccessType::EXPLICIT_ACCESS);
  }
  static autofill::PersonalDataManager& Data(Profile* profile) {
    return *autofill::PersonalDataManagerFactory::GetForBrowserContext(profile);
  }
  static network::mojom::CookieManager* Jar(Profile* profile) {
    return profile->GetDefaultStoragePartition()
        ->GetCookieManagerForBrowserProcess();
  }
  static bool Load(Profile* profile) {
    auto* search = TemplateURLServiceFactory::GetForProfile(profile);
    auto* words = SpellcheckServiceFactory::GetForContext(profile);
    auto* marks = BookmarkModelFactory::GetForBrowserContext(profile);
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    auto* archive = TabArchive::GetForProfile(profile);
    search->Load();
    return base::test::RunUntil([&] {
      return search->loaded() && words->GetCustomDictionary()->IsLoaded() &&
             marks->loaded() && bridge->ready() &&
             Data(profile).IsDataLoaded() &&
             archive->state() == TabArchive::State::kReady;
    });
  }

  // ---- Writing ----

  static void SetCookie(Profile* profile,
                        const std::string& url,
                        const std::string& line,
                        std::optional<net::CookiePartitionKey> key = {}) {
    auto cookie = net::CanonicalCookie::CreateForTesting(
        GURL(url), line, base::Time::Now(), net::CookieSourceType::kHTTP,
        std::nullopt, key);
    ASSERT_TRUE(cookie) << line;
    base::test::TestFuture<net::CookieAccessResult> set;
    Jar(profile)->SetCanonicalCookie(*cookie, GURL(url),
                                     net::CookieOptions::MakeAllInclusive(),
                                     set.GetCallback());
    EXPECT_TRUE(set.Get().status.IsInclude()) << line;
  }

  static void AddPassword(Profile* profile,
                          const std::string& site,
                          const std::u16string& user,
                          const std::u16string& secret) {
    password_manager::StoredCredential login;
    login.url = GURL(site + "login?next=1");
    login.signon_realm = site;
    login.date_created = base::Time::Now() - base::Days(30);
    if (user.empty()) {
      login.blocked_by_user = true;  // "Never save for this site"
    } else {
      login.username_value = user;
      login.username_element = u"user";
      login.password_element = u"secret";
      login.password_value =
          password_manager::PasswordString(std::u16string(secret));
      login.date_last_used = base::Time::Now() - base::Days(2);
      login.times_used_in_html_form = 7;
      login.SetPasswordNote(u"note of " + user + u"\nline 2 📝");
    }
    base::test::TestFuture<void> done;
    Logins(profile)->AddLogin(std::move(login), done.GetCallback());
    EXPECT_TRUE(done.Wait());
  }

  std::unique_ptr<content::WebContents> Page(Profile* profile,
                                             const GURL& url) {
    auto page = content::WebContents::Create(
        content::WebContents::CreateParams(profile));
    EXPECT_TRUE(content::NavigateToURL(page.get(), url)) << url;
    return page;
  }

  std::string Site(Profile* profile,
                   const GURL& url,
                   const std::string& what,
                   const std::string& tag = "") {
    auto page = Page(profile, url);
    const auto result = content::EvalJs(
        page.get(), "(async () => {" + std::string(kSiteScript) +
                        "return await run('" + what + "', '" + tag + "');})()");
    if (!result.is_ok()) {
      ADD_FAILURE() << url << ": " << result.ExtractError();
      return "";
    }
    return result.ExtractString();
  }

  // MV2 has only callbacks for its storage.
  std::string InExtension(Profile* profile,
                          const extensions::Extension* extension,
                          const std::string& script) {
    auto page = Page(profile, extension->GetResourceURL("check.html"));
    const auto result = content::EvalJs(page.get(), R"JS((async () => {
      const get = area => new Promise(ok => chrome.storage[area].get(null, ok));
      const set = (area, value) =>
          new Promise(ok => chrome.storage[area].set(value, ok));
    )JS" + script + "})()");
    if (!result.is_ok()) {
      ADD_FAILURE() << extension->name() << ": " << result.ExtractError();
      return "";
    }
    return result.ExtractString();
  }

  void AddExtensions(Profile* profile, const std::string& tag) {
    profile->GetPrefs()->SetBoolean(prefs::kExtensionsUIDeveloperMode, true);
    base::ScopedAllowBlockingForTesting allow;
    std::vector<scoped_refptr<const extensions::Extension>> all;
    extensions::TestExtensionDir packed;
    packed.WriteManifest(R"({
      "manifest_version": 3, "name": "Packed three", "version": "1.2.3",
      "permissions": ["storage"], "action": {"default_title": "Three"},
      "optional_host_permissions": ["https://*.test/*"],
      "background": {"service_worker": "background.js"}
    })");
    packed.WriteFile(FILE_PATH_LITERAL("check.html"),
                     "<!doctype html><title>Check</title>");
    packed.WriteFile(FILE_PATH_LITERAL("background.js"), "// nothing");
    {
      extensions::ChromeTestExtensionLoader loader(profile);
      loader.set_pack_extension(true);
      all.push_back(loader.LoadExtension(packed.UnpackedPath()));
    }
    for (const char* name : {"unpacked-3", "unpacked-2"}) {
      extensions::ChromeTestExtensionLoader loader(profile);
      loader.set_require_modern_manifest_version(false);
      loader.set_ignore_manifest_warnings(true);
      all.push_back(loader.LoadExtension(Path(kFiles).AppendASCII(name)));
    }
    auto* toolbar = ToolbarActionsModel::Get(profile);
    for (size_t i = 0; i < all.size(); ++i) {
      ASSERT_TRUE(all[i]);
      InExtension(profile, all[i].get(),
                  "await set('local', {tag: '" + tag +
                      "', deep: {list: [1, 'two', null]}});"
                      "await set('sync', {palette: 'green " + tag + "'});"
                      "return 'done';");
      Site(profile, all[i]->GetResourceURL("check.html"), "put", tag);
      // The first and the last one are pinned, in this order.
      if (i != 1)
        toolbar->SetActionVisibility(all[i]->id(), true);
    }
  }

  void Fill(Profile* profile, const std::string& tag, int visits) {
    ASSERT_TRUE(Load(profile));
    const std::u16string wide = base::UTF8ToUTF16(tag);
    const auto now = base::Time::Now();

    // Visits of the last 60 days, some to the same page.
    auto* history = History(profile);
    history::URLRows rows;
    for (int i = 0; i < visits; ++i) {
      const GURL url("https://site" + base::NumberToString(i % 97) +
                     ".test/" + tag + "/" + base::NumberToString(i * 7 / 10));
      history->AddPage(url, now - base::Seconds(60 + i * 500),
                       /*context_id=*/0, /*nav_entry_id=*/0, GURL(), {},
                       i % 5 ? ui::PAGE_TRANSITION_LINK
                             : ui::PAGE_TRANSITION_TYPED,
                       history::SOURCE_BROWSED,
                       history::VisitResponseCodeCategory::kNot404,
                       /*did_replace_entry=*/false);
      if (i % 3 == 0)
        history->SetPageTitle(url, u"Título " + base::NumberToString16(i));
    }

    // Bookmarks that Tangent's own rows have no part in.
    auto* marks = BookmarkModelFactory::GetForBrowserContext(profile);
    const auto* bar = marks->bookmark_bar_node();
    const auto* folder = marks->AddFolder(bar, 0, u"Rezepte 🍲 " + wide);
    const auto* inner = marks->AddFolder(folder, 0, u"");
    for (int i = 0; i < 150; ++i) {
      marks->AddURL(i % 3 == 0 ? bar : i % 3 == 1 ? inner : marks->other_node(),
                    0, u"Mark \"" + base::NumberToString16(i) + u"\" " + wide,
                    GURL("https://marks.test/" + tag + "?n=" +
                         base::NumberToString(i)));
    }
    marks->AddURL(bar, 0, u"Bookmarklet", GURL("javascript:void(0)"));

    // Lasting, for the session, for one address only, and partitioned.
    SetCookie(profile, "https://login.test/",
              "sid=" + tag + "; Secure; HttpOnly; Path=/; Max-Age=8640000");
    SetCookie(profile, "https://www.login.test/a/b",
              "wide=" + tag + "; Domain=login.test; Path=/a; SameSite=Lax; "
              "Max-Age=8640000");
    SetCookie(profile, "https://login.test/",
              "__Host-strict=1; Secure; Path=/; SameSite=Strict; "
              "Priority=High; Max-Age=8640000");
    SetCookie(profile, "https://session.test/",
              "until-quit=" + tag + "; Secure; HttpOnly");
    SetCookie(profile, "http://127.0.0.1:53701/", "address=v4; Max-Age=864000");
    SetCookie(profile, "https://[::1]:53702/",
              "address=v6; Secure; Max-Age=864000");
    SetCookie(profile, "https://embedded.test/",
              "parted=" + tag +
                  "; Secure; Path=/; SameSite=None; Partitioned; "
                  "Max-Age=864000",
              net::CookiePartitionKey::FromURLForTesting(
                  GURL("https://top.test/")));
    for (int i = 0; i < 300; ++i) {
      SetCookie(profile,
                "https://c" + base::NumberToString(i) + ".test/",
                "n" + base::NumberToString(i) + "=" + tag +
                    "; Secure; Max-Age=8640000");
    }
    base::test::TestFuture<void> flushed;
    Jar(profile)->FlushCookieStore(flushed.GetCallback());
    EXPECT_TRUE(flushed.Wait());

    AddPassword(profile, "https://login.test/", u"ada " + wide, u"geheim ß 🔑");
    AddPassword(profile, "https://login.test/", u"second", u"other secret");
    AddPassword(profile, "http://127.0.0.1:53701/", u"local", u"p");
    AddPassword(profile, "https://never.test/", u"", u"");
    for (int i = 0; i < 50; ++i) {
      AddPassword(profile, "https://p" + base::NumberToString(i) + ".test/",
                  u"user" + base::NumberToString16(i),
                  u"secret " + base::NumberToString16(i));
    }

    autofill::AutofillProfile address(autofill::AddressCountryCode("DE"));
    address.SetRawInfo(autofill::NAME_FULL, u"Ada Müller " + wide);
    address.SetRawInfo(autofill::ADDRESS_HOME_STREET_ADDRESS,
                       u"Beispielweg 12\nHinterhaus");
    address.SetRawInfo(autofill::ADDRESS_HOME_CITY, u"Köln");
    address.SetRawInfo(autofill::ADDRESS_HOME_ZIP, u"50667");
    address.SetRawInfo(autofill::EMAIL_ADDRESS, u"ada@example.test");
    address.SetRawInfo(autofill::PHONE_HOME_WHOLE_NUMBER, u"+4922155501234");
    address.FinalizeAfterImport();
    Data(profile).address_data_manager().AddProfile(address);
    autofill::CreditCard card(
        base::Uuid::GenerateRandomV4().AsLowercaseString());
    card.SetNumber(u"4242424242424242");
    card.SetExpirationMonth(12);
    card.SetExpirationYear(2035);
    card.SetRawInfo(autofill::CREDIT_CARD_NAME_FULL, u"Ada " + wide);
    card.SetNickname(u"Blue card");
    Data(profile).payments_data_manager().AddCreditCard(card);
    autofill::Iban iban;
    iban.set_value(u"GB82WEST12345698765432");
    iban.set_nickname(u"Iban " + wide);
    Data(profile).payments_data_manager().AddAsLocalIban(std::move(iban));
    std::vector<autofill::FormFieldData> fields;
    for (int i = 0; i < 40; ++i) {
      autofill::FormFieldData field;
      field.set_name(u"field" + base::NumberToString16(i % 4));
      field.set_value(wide + u" value " + base::NumberToString16(i));
      Web(profile)->AddFormFields({field});
    }

    // Settings, and what sites may do.
    auto* prefs = profile->GetPrefs();
    prefs->SetBoolean("enable_do_not_track", true);
    prefs->SetBoolean("download.prompt_for_download", tag == "home");
    prefs->SetInteger("webkit.webprefs.default_font_size", 19);
    prefs->SetString("webkit.webprefs.fonts.standard.Zyyy", "Georgia");
    prefs->SetBoolean(prefs::kSafeBrowsingEnabled, false);
    auto* rules = HostContentSettingsMapFactory::GetForProfile(profile);
    for (const auto& [url, type, setting] :
         std::vector<std::tuple<std::string, ContentSettingsType,
                                ContentSetting>>{
             {"https://asks.test/", ContentSettingsType::NOTIFICATIONS,
              CONTENT_SETTING_ALLOW},
             {"https://asks.test:8443/", ContentSettingsType::NOTIFICATIONS,
              CONTENT_SETTING_BLOCK},
             {"https://camera.test/", ContentSettingsType::MEDIASTREAM_CAMERA,
              CONTENT_SETTING_ALLOW},
             {"http://[::1]:53702/", ContentSettingsType::POPUPS,
              CONTENT_SETTING_ALLOW},
             {"https://cookies.test/", ContentSettingsType::COOKIES,
              CONTENT_SETTING_BLOCK},
             {"https://script.test/", ContentSettingsType::JAVASCRIPT,
              CONTENT_SETTING_BLOCK}}) {
      rules->SetContentSettingDefaultScope(GURL(url), GURL(url), type, setting);
    }
    auto* zoom = content::HostZoomMap::GetDefaultForBrowserContext(profile);
    zoom->SetZoomLevelForHost("zoom.test", blink::ZoomFactorToZoomLevel(1.5));
    zoom->SetZoomLevelForHost("127.0.0.1", blink::ZoomFactorToZoomLevel(0.8));

    auto* words =
        SpellcheckServiceFactory::GetForContext(profile)->GetCustomDictionary();
    for (const char* word : {"Tangentisch", "naïveté", "Köln"})
      words->AddWord(word);
    words->AddWord(tag);

    auto* search = TemplateURLServiceFactory::GetForProfile(profile);
    TemplateURLData engine;
    engine.SetShortName(u"Bücher " + wide);
    engine.SetKeyword(u"books");
    engine.SetURL("https://books.test/?q={searchTerms}&x=ä");
    engine.safe_for_autoreplace = false;
    auto* added = search->Add(std::make_unique<TemplateURL>(engine));
    ASSERT_TRUE(added);
    if (tag == "work")
      search->SetUserSelectedDefaultSearchProvider(added);
    ThemeServiceFactory::GetForProfile(profile)->BuildAutogeneratedThemeFromColor(
        tag == "home" ? SkColorSetRGB(20, 120, 90) : SkColorSetRGB(150, 40, 60));
    ThemeServiceFactory::GetForProfile(profile)->SetBrowserColorScheme(
        ThemeService::BrowserColorScheme::kDark);

    for (const char* origin : kOrigins)
      sites_.Set(tag + " " + origin, Site(profile, GURL(origin), "put", tag));
    ASSERT_NO_FATAL_FAILURE(AddExtensions(profile, tag));
    Download(profile, tag + "-one.txt");
    Download(profile, tag + "-zwei ü.txt");

    EXPECT_TRUE(base::test::RunUntil([&] {
      return Data(profile).address_data_manager().GetProfiles().size() == 1 &&
             Data(profile).payments_data_manager().GetLocalCreditCards().size() == 1 &&
             Data(profile).payments_data_manager().GetLocalIbans().size() == 1;
    }));
  }

  void Download(Profile* profile, const std::string& name) {
    auto* manager = profile->GetDownloadManager();
    const auto files = Path(kFiles).AppendASCII("downloads");
    {
      base::ScopedAllowBlockingForTesting allow;
      ASSERT_TRUE(base::CreateDirectory(files));
    }
    const GURL url("https://files.test/files/" + name);
    auto params = std::make_unique<download::DownloadUrlParameters>(
        url, TRAFFIC_ANNOTATION_FOR_TESTS);
    params->set_file_path(files.Append(name));
    manager->DownloadUrl(std::move(params));
    EXPECT_TRUE(base::test::RunUntil([&] {
      content::DownloadManager::DownloadVector all;
      manager->GetAllDownloads(&all);
      return std::ranges::any_of(all, [&](download::DownloadItem* item) {
        return item->GetURL() == url &&
               item->GetState() == download::DownloadItem::COMPLETE;
      });
    })) << url;
  }

  // ---- Tabs, spaces and windows ----

  void MakeSpace(const std::string& id,
                 const std::string& profile,
                 const std::string& name,
                 const std::string& icon,
                 std::vector<std::string> colors,
                 int appearance) {
    base::test::TestFuture<Status> added;
    service_->CreateDetachedSpace(id, profile, name, icon,
                                  added.GetCallback());
    EXPECT_EQ(added.Get(), Status::kOk);
    base::test::TestFuture<Status> themed;
    service_->SetSpaceTheme(id, std::move(colors), 0.125, appearance, 0.375,
                            themed.GetCallback());
    EXPECT_EQ(themed.Get(), Status::kOk);
  }

  void EnsureHost(const std::string& space) {
    base::test::TestFuture<Status> ready;
    service_->EnsureSpaceHost(space, ready.GetCallback());
    EXPECT_EQ(ready.Get(), Status::kOk) << space;
  }

  void ShowSpace(TangentBrowserView* view, const std::string& space) {
    base::test::TestFuture<SelectionOutcome> shown;
    service_->SelectSpace(view->viewport_id(), space, shown.GetCallback());
    EXPECT_EQ(shown.Get(), SelectionOutcome::kCommitted) << space;
  }

  // A tab that went through `pages`, and back again `back` times.
  std::string Open(const std::string& space,
                   const std::vector<std::string>& pages,
                   int back = 0) {
    Browser* host = service_->SpaceHostBrowser(space);
    EXPECT_TRUE(host);
    if (!host)
      return "";
    const std::string id =
        AddTab(host, false, GURL("https://tabs.test/" + pages.front()));
    auto* page = TangentTabId::FindInModel(host->tab_strip_model(), Id(id));
    EXPECT_TRUE(content::WaitForLoadStop(page));
    for (size_t i = 1; i < pages.size(); ++i) {
      EXPECT_TRUE(
          content::NavigateToURL(page, GURL("https://tabs.test/" + pages[i])));
    }
    for (int i = 0; i < back; ++i) {
      content::TestNavigationObserver done(page);
      page->GetController().GoBack();
      done.Wait();
    }
    return id;
  }

  void Join(const std::string& space,
            const std::vector<std::string>& tabs,
            split_tabs::SplitTabLayout layout,
            double ratio) {
    auto* model = service_->SpaceHostBrowser(space)->tab_strip_model();
    std::vector<int> at;
    for (const auto& id : tabs) {
      at.push_back(model->GetIndexOfWebContents(
          TangentTabId::FindInModel(model, Id(id))));
    }
    const auto split = split_tabs::SplitTabId::GenerateNew();
    model->RestoreSplit(split, at,
                        split_tabs::SplitTabVisualData(layout, ratio));
    EXPECT_TRUE(model->ContainsSplit(split));
  }

  // The favorite moves to the tabs of its profile.
  void Favorite(TangentSavedTabBridge* bridge,
                const std::string& profile,
                const std::string& space,
                const base::Uuid& row,
                const std::string& tab) {
    base::test::TestFuture<workspace::FavoriteMutationOutcome> done;
    service_->SetFavorite(
        workspace::SavedTarget{ProfileKey(profile), SpaceId(space),
                               workspace::SavedId(row.AsLowercaseString())},
        tab, true, done.GetCallback());
    EXPECT_EQ(done.Get(), workspace::FavoriteMutationOutcome::kCommitted);
  }

  void FillSpace(Profile* profile, const std::string& space) {
    const std::string key = profile->GetBaseName().AsUTF8Unsafe();
    const std::string at = space.substr(space.size() - 1) + "/";
    auto* bridge = TangentSavedTabBridge::GetForProfile(profile);
    const base::Uuid id = Id(space);
    const auto row = [&](const std::string& name, const std::string& tab) {
      auto added = bridge->AddRow(
          id, "Space", GURL("https://tabs.test/" + at + name),
          base::UTF8ToUTF16("Saved " + name + " \"é\""), std::nullopt,
          tab.empty() ? base::Uuid::GenerateRandomV4() : Id(tab));
      EXPECT_TRUE(added);
      return added.value_or(base::Uuid());
    };
    // Today: with history, back in it, renamed, pinned, two Split Views.
    Open(space, {at + "one", at + "two", at + "three", at + "four"}, 2);
    const auto named = Open(space, {at + "named"});
    Browser* host = service_->SpaceHostBrowser(space);
    ASSERT_TRUE(host);
    EXPECT_TRUE(TangentTabId::SetCustomTitle(
        TangentTabId::FindInModel(host->tab_strip_model(), Id(named)),
        "My name 🐌"));
    const auto left = Open(space, {at + "left-before", at + "left"});
    const auto right = Open(space, {at + "right"});
    ASSERT_NO_FATAL_FAILURE(Join(space, {left, right},
                                 split_tabs::SplitTabLayout::kSideBySide, 0.3));
    std::vector<std::string> four;
    for (const char* name : {"p1", "p2", "p3", "p4"})
      four.push_back(Open(space, {at + name}));
    ASSERT_NO_FATAL_FAILURE(
        Join(space, four, split_tabs::SplitTabLayout::kStacked, 0.5));
    const auto last = Open(space, {at + "last"});
    Open(space, {at + "pinned"});
    host->tab_strip_model()->SetTabPinned(
        host->tab_strip_model()->count() - 1, true);

    // Saved: open and closed, in folders, a Split View, favorites.
    row("saved-open", Open(space, {at + "saved-open", at + "saved-moved-on"}));
    row("saved-closed", "");
    const auto outer = bridge->CreateFolder(id, "Space", u"Ordner / \"A\"");
    ASSERT_TRUE(outer);
    const auto inside = bridge->CreateNestedFolder(id, *outer, u"Inner");
    ASSERT_TRUE(inside);
    EXPECT_TRUE(bridge->SetNodeIcon(id, *outer, "phosphor:planet"));
    EXPECT_TRUE(bridge->MoveRow(id, row("deep", ""), inside, std::nullopt));
    EXPECT_TRUE(bridge->ChangeFolderDisclosure(
        id, *outer, TangentSavedTabBridge::Disclosure::kToggle));
    std::vector<TangentSavedTabBridge::SavedSplitPane> panes;
    for (const char* name : {"s1", "s2", "s3"}) {
      panes.push_back({GURL("https://tabs.test/" + at + name),
                       base::UTF8ToUTF16(name),
                       base::Uuid::GenerateRandomV4()});
    }
    EXPECT_TRUE(bridge->CreateSavedSplit(id, "Space", panes,
                                         SavedSplitLayout::kStacked, 0.6,
                                         std::nullopt));
    const auto live = Open(space, {at + "favorite-open"});
    ASSERT_NO_FATAL_FAILURE(
        Favorite(bridge, key, space, row("favorite-open", live), live));
    const auto closed = row("favorite-closed", "");
    EXPECT_TRUE(bridge->SetFavorite(id, "Space", closed, true));
    EXPECT_TRUE(bridge->SetNodeIcon(id, closed, "📕"));

    // Archived: a tab, a pop-up and a Split View.
    TabArchive::Entries entries;
    for (int kind : {0, 1, 2}) {
      ArchivedTab tab;
      tab.space_id = space;
      tab.archived = base::Time::Now() - base::Days(kind + 1);
      for (int i = 0; i < (kind == 2 ? 3 : 1); ++i) {
        ArchivedPage page;
        page.tab_id = base::Uuid::GenerateRandomV4();
        page.url = GURL("https://archived.test/" + at +
                        base::NumberToString(kind * 10 + i));
        page.title = "Archived ü " + base::NumberToString(i);
        page.renamed = kind == 0;
        page.popup = kind == 1;
        page.visited = tab.archived - base::Hours(5);
        tab.pages.push_back(page);
      }
      tab.stacked = kind == 2;
      tab.ratio = kind == 2 ? 0.25 : 0.5;
      entries.push_back(tab);
    }
    base::test::TestFuture<bool> saved;
    TabArchive::GetForProfile(profile)->Add(std::move(entries),
                                            saved.GetCallback());
    EXPECT_TRUE(saved.Get());
    front_[space] = last;
  }

  // ---- Reading ----

  base::ListValue Rows(const std::vector<TangentSavedTabBridge::Row>& rows) {
    base::ListValue all;
    for (const auto& row : rows) {
      all.Append(base::DictValue()
                     .Set("id", row.saved_id.AsLowercaseString())
                     .Set("tab", row.tab_id.AsLowercaseString())
                     .Set("url", row.url.spec())
                     .Set("title", Text(row.title))
                     .Set("favorite", row.is_favorite)
                     .Set("folder", row.is_folder)
                     .Set("depth", row.depth)
                     .Set("icon", row.icon)
                     .Set("split", row.split_layout
                                       ? static_cast<int>(*row.split_layout)
                                       : -1)
                     .Set("ratio", row.split_ratio));
    }
    return all;
  }

  base::DictValue Tabs(Browser* host) {
    auto* model = host->tab_strip_model();
    base::ListValue tabs;
    std::map<std::string, int> splits;
    for (int i = 0; i < model->count(); ++i) {
      auto* page = model->GetWebContentsAt(i);
      auto& controller = page->GetController();
      base::ListValue pages;
      for (int j = 0; j < controller.GetEntryCount(); ++j) {
        auto* entry = controller.GetEntryAtIndex(j);
        pages.Append(entry->GetVirtualURL().spec() + " " +
                     Text(entry->GetTitle()));
      }
      base::DictValue tab;
      const auto* id = TangentTabId::Get(page);
      tab.Set("id", id ? id->AsLowercaseString() : "none");
      tab.Set("name", Text(TangentTabId::CustomTitle(page)));
      tab.Set("pinned", model->IsTabPinned(i));
      tab.Set("pages", std::move(pages));
      tab.Set("at", controller.GetCurrentEntryIndex());
      if (const auto split = model->GetSplitForTab(i)) {
        const auto* look = model->GetSplitData(*split)->visual_data();
        const int number =
            splits.try_emplace(split->ToString(), splits.size()).first->second;
        tab.Set("split", number);
        tab.Set("layout", static_cast<int>(look->split_layout()));
        tab.Set("ratio", look->split_ratio());
      }
      tabs.Append(std::move(tab));
    }
    return base::DictValue()
        .Set("tabs", std::move(tabs))
        .Set("active", model->active_index());
  }

  static void AddNodes(const bookmarks::BookmarkNode* node,
                       base::ListValue& all) {
    for (const auto& child : node->children()) {
      base::DictValue extra;
      if (const auto* map = child->GetMetaInfoMap()) {
        for (const auto& [key, value] : *map)
          extra.SetByDottedPath(key, value);
      }
      base::ListValue inside;
      AddNodes(child.get(), inside);
      all.Append(base::DictValue()
                     .Set("id", child->uuid().AsLowercaseString())
                     .Set("title", Text(child->GetTitle()))
                     .Set("url", child->is_url() ? child->url().spec() : "")
                     .Set("added", Text(child->date_added()))
                     .Set("extra", std::move(extra))
                     .Set("inside", std::move(inside)));
    }
  }

  base::DictValue Everything(Profile* profile) {
    EXPECT_TRUE(Load(profile));
    base::DictValue all;

    base::CancelableTaskTracker tracker;
    history::QueryOptions options;
    options.duplicate_policy = history::QueryOptions::KEEP_ALL_DUPLICATES;
    base::test::TestFuture<history::QueryResults> found;
    History(profile)->QueryHistory(u"", options, found.GetCallback(), &tracker);
    base::ListValue visits;
    const history::QueryResults results = found.Take();
    for (const auto& visit : results) {
      visits.Append(visit.url().spec() + " " + Text(visit.visit_time()) + " " +
                    Text(visit.title()) + " " +
                    base::NumberToString(visit.visit_count()) + " " +
                    base::NumberToString(visit.typed_count()));
    }
    all.Set("history", std::move(visits));

    auto* marks = BookmarkModelFactory::GetForBrowserContext(profile);
    base::ListValue bar, other;
    AddNodes(marks->bookmark_bar_node(), bar);
    AddNodes(marks->other_node(), other);
    all.Set("bookmarks", base::DictValue()
                             .Set("bar", std::move(bar))
                             .Set("other", std::move(other)));

    base::test::TestFuture<const net::CookieList&> jar;
    Jar(profile)->GetAllCookies(jar.GetCallback());
    std::set<std::string> cookies;
    for (const auto& cookie : jar.Get()) {
      const auto& key = cookie.PartitionKey();
      base::DictValue one;
      one.Set("name", cookie.Name());
      one.Set("value", cookie.Value());
      one.Set("domain", cookie.Domain());
      one.Set("path", cookie.Path());
      one.Set("created", Text(cookie.CreationDate()));
      one.Set("expires", Text(cookie.ExpiryDate()));
      one.Set("lasting", cookie.IsPersistent());
      one.Set("secure", cookie.SecureAttribute());
      one.Set("http", cookie.IsHttpOnly());
      one.Set("same-site", static_cast<int>(cookie.SameSite()));
      one.Set("priority", static_cast<int>(cookie.Priority()));
      one.Set("scheme", static_cast<int>(cookie.SourceScheme()));
      one.Set("port", cookie.SourcePort());
      if (key) {
        const auto text = net::CookiePartitionKey::Serialize(key);
        one.Set("partition", text.has_value() ? text->GetDebugString() : "?");
      }
      cookies.insert(base::WriteJson(one).value());
    }
    all.Set("cookies", Sorted(cookies));

    Passwords reader;
    std::set<std::string> logins;
    for (const auto& login : reader.Read(Logins(profile).get())) {
      logins.insert(base::JoinString(
          {login.signon_realm, login.url.spec(), Text(login.username_value),
           Text(login.password_value.value()), Text(login.GetPasswordNote()),
           Text(login.date_created), Text(login.date_last_used),
           base::NumberToString(login.times_used_in_html_form),
           login.blocked_by_user ? "never" : "saved"},
          " | "));
    }
    all.Set("passwords", Sorted(logins));

    std::set<std::string> forms;
    for (const auto* entry :
         Data(profile).address_data_manager().GetProfiles()) {
      std::string one = "address " + entry->guid();
      for (auto type :
           {autofill::NAME_FULL, autofill::ADDRESS_HOME_STREET_ADDRESS,
            autofill::ADDRESS_HOME_CITY, autofill::ADDRESS_HOME_ZIP,
            autofill::ADDRESS_HOME_COUNTRY, autofill::EMAIL_ADDRESS,
            autofill::PHONE_HOME_WHOLE_NUMBER})
        one += " | " + Text(entry->GetRawInfo(type));
      forms.insert(one);
    }
    auto& payments = Data(profile).payments_data_manager();
    for (const auto* card : payments.GetLocalCreditCards()) {
      forms.insert("card " + card->guid() + " | " + Text(card->number()) +
                   " | " +
                   Text(card->GetRawInfo(autofill::CREDIT_CARD_NAME_FULL)) +
                   " | " + base::NumberToString(card->expiration_month()) +
                   "/" + base::NumberToString(card->expiration_year()) + " | " +
                   Text(card->nickname()));
    }
    for (const auto* iban : payments.GetLocalIbans()) {
      forms.insert("iban " + iban->guid() + " | " + Text(iban->value()) +
                   " | " + Text(iban->nickname()));
    }
    for (int i = 0; i < 4; ++i) {
      base::test::TestFuture<WebDataServiceBase::Handle,
                             std::unique_ptr<WDTypedResult>>
          values;
      Web(profile)->GetFormValuesForElementName(
          u"field" + base::NumberToString16(i), u"", 100,
          values.GetCallback());
      const auto& result = std::get<1>(values.Get());
      if (!result)
        continue;
      for (const auto& entry :
           static_cast<const WDResult<std::vector<autofill::AutocompleteEntry>>&>(
               *result)
               .GetValue()) {
        forms.insert("form " + Text(entry.key().name()) + " | " +
                     Text(entry.key().value()));
      }
    }
    all.Set("forms", Sorted(forms));

    std::set<std::string> rules;
    auto* map = HostContentSettingsMapFactory::GetForProfile(profile);
    for (auto type :
         {ContentSettingsType::NOTIFICATIONS,
          ContentSettingsType::MEDIASTREAM_CAMERA, ContentSettingsType::POPUPS,
          ContentSettingsType::COOKIES, ContentSettingsType::JAVASCRIPT}) {
      for (const auto& rule : map->GetSettingsForOneType(type)) {
        rules.insert(base::NumberToString(static_cast<int>(type)) + " " +
                     rule.primary_pattern.ToString() + " " +
                     rule.secondary_pattern.ToString() + " " +
                     rule.setting_value.DebugString());
      }
    }
    all.Set("permissions", Sorted(rules));
    std::set<std::string> zooms;
    for (const auto& zoom :
         content::HostZoomMap::GetDefaultForBrowserContext(profile)
             ->GetAllZoomLevels())
      zooms.insert(zoom.scheme + " " + zoom.host + " " +
                   base::NumberToString(zoom.zoom_level));
    all.Set("zoom", Sorted(zooms));
    const auto& words = SpellcheckServiceFactory::GetForContext(profile)
                            ->GetCustomDictionary()
                            ->GetWords();
    all.Set("dictionary",
            Sorted(std::set<std::string>(words.begin(), words.end())));

    std::set<std::string> engines;
    auto* search = TemplateURLServiceFactory::GetForProfile(profile);
    for (const TemplateURL* engine : search->GetTemplateURLs()) {
      engines.insert(Text(engine->keyword()) + " | " +
                     Text(engine->short_name()) + " | " + engine->url() +
                     " | " + engine->sync_guid());
    }
    all.Set("search engines", Sorted(engines));
    const auto* standard = search->GetDefaultSearchProvider();
    all.Set("default search", standard ? Text(standard->keyword()) : "none");
    auto* theme = ThemeServiceFactory::GetForProfile(profile);
    all.Set("theme",
            theme->GetThemeID() + " " +
                base::NumberToString(theme->GetAutogeneratedThemeColor()) +
                " " +
                base::NumberToString(
                    static_cast<int>(theme->GetBrowserColorScheme())));

    base::DictValue installed;
    auto* registry = extensions::ExtensionRegistry::Get(profile);
    const auto everything = registry->GenerateInstalledExtensionsSet();
    base::DictValue sites;
    for (const auto& extension : everything) {
      if (extension->location() ==
              extensions::mojom::ManifestLocation::kComponent ||
          extension->is_theme())
        continue;
      const bool on = registry->enabled_extensions().Contains(extension->id());
      base::DictValue one;
      one.Set("name", extension->name());
      one.Set("version", extension->VersionString());
      one.Set("manifest", extension->manifest_version());
      one.Set("location", static_cast<int>(extension->location()));
      one.Set("on", on);
      const bool ours =
          extension->name() == "Packed three" ||
          extension->name().starts_with("Unpacked ");
      if (on && ours) {
        one.Set("storage",
                InExtension(profile, extension.get(),
                            "return JSON.stringify([await get('local'), "
                            "await get('sync')]);"));
        sites.Set("extension " + extension->id(),
                  Site(profile, extension->GetResourceURL("check.html"),
                       "get"));
      }
      installed.Set(extension->id(), std::move(one));
    }
    all.Set("extensions", std::move(installed));
    base::ListValue pinned;
    for (const auto& id : ToolbarActionsModel::Get(profile)->pinned_action_ids())
      pinned.Append(id);
    all.Set("pinned extensions", std::move(pinned));
    for (const char* origin : kOrigins)
      sites.Set(origin, Site(profile, GURL(origin), "get"));
    all.Set("sites", std::move(sites));

    auto* core = DownloadCoreServiceFactory::GetForBrowserContext(profile);
    core->InitializeHistory(DownloadCoreService::DownloadHistoryLoadTrigger::kTest);
    auto* manager = profile->GetDownloadManager();
    EXPECT_TRUE(
        base::test::RunUntil([&] { return manager->IsManagerInitialized(); }));
    content::DownloadManager::DownloadVector files;
    manager->GetAllDownloads(&files);
    std::set<std::string> downloads;
    for (download::DownloadItem* item : files) {
      downloads.insert(item->GetGuid() + " | " + item->GetURL().spec() + " | " +
                       item->GetTargetFilePath().BaseName().value() + " | " +
                       base::NumberToString(static_cast<int>(item->GetState())) +
                       " | " + base::NumberToString(item->GetReceivedBytes()) +
                       " | " + Text(item->GetStartTime()) + " | " +
                       Text(item->GetEndTime()) + " | " + item->GetMimeType());
    }
    all.Set("downloads", Sorted(downloads));

    base::ListValue archived;
    for (const auto& tab : TabArchive::GetForProfile(profile)->entries()) {
      base::ListValue pages;
      for (const auto& page : tab.pages) {
        pages.Append(base::JoinString(
            {page.tab_id.AsLowercaseString(), page.url.spec(), page.title,
             page.renamed ? "renamed" : "", Text(page.visited),
             page.popup ? "popup" : ""},
            " | "));
      }
      archived.Append(base::DictValue()
                          .Set("space", tab.space_id)
                          .Set("when", Text(tab.archived))
                          .Set("stacked", tab.stacked)
                          .Set("ratio", tab.ratio)
                          .Set("pages", std::move(pages)));
    }
    all.Set("archived", std::move(archived));
    return all;
  }

  static base::ListValue Sorted(const std::set<std::string>& all) {
    base::ListValue list;
    for (const auto& one : all)
      list.Append(one);
    return list;
  }

  // The visible windows, and what stands over them. Before anything else is
  // asked, because that is what a person sees after the start.
  void Windows(base::DictValue& all) {
    std::set<std::string> windows, messages;
    for (BrowserWindowInterface* window : GetAllBrowserWindowInterfaces()) {
      if (window->GetType() != BrowserWindowInterface::TYPE_NORMAL ||
          window->IsDeleteScheduled() || IsInternalBrowser(window))
        continue;
      auto* view = views::AsViewClass<TangentBrowserView>(
          BrowserView::GetBrowserViewForBrowser(BrowserForInterface(window)));
      if (!view)
        continue;
      if (view->viewport_id().empty())
        view->InitializeWorkspaceViewportForTesting();
      const auto restored =
          service_->RestoredViewportSpace(window->GetSessionID());
      if (restored) {
        EXPECT_TRUE(base::test::RunUntil([&] {
          return service_->CommittedSpaceId(view->viewport_id()) == *restored;
        })) << *restored;
      }
      windows.insert(service_->CommittedSpaceId(view->viewport_id()) + " " +
                     view->GetWidget()->GetRestoredBounds().ToString());
      if (auto* page = service_->DisplayedContents(view->viewport_id())) {
        for ([[maybe_unused]] const auto& surface :
             surfaces::TangentTabSurfaces::SurfacesOf(page))
          messages.insert("over " + page->GetVisibleURL().spec());
        if (auto* bars =
                infobars::ContentInfoBarManager::FromWebContents(page)) {
          for (infobars::InfoBar* bar : bars->infobars())
            messages.insert("bar " + base::NumberToString(static_cast<int>(
                                         bar->delegate()->GetIdentifier())));
        }
      }
    }
    for (NSWindow* window in NSApp.windows) {
      if (window.attachedSheet)
        messages.insert("sheet " +
                        base::SysNSStringToUTF8(window.attachedSheet.title));
      if (window.visible && [window isKindOfClass:NSPanel.class])
        messages.insert("panel " + base::SysNSStringToUTF8(window.className));
    }
    // What a start without the switches of a test would decide.
    if (ShouldPresentOnboarding(
            g_browser_process->local_state(),
            base::CommandLine(base::CommandLine::NO_PROGRAM)))
      messages.insert("welcome");
    all.Set("windows", Sorted(windows));
    all.Set("messages", Sorted(messages));
    all.Set("first space", service_->InitialSpaceId());
  }

  void Report() {
    base::DictValue all;
    Windows(all);
    base::ListValue spaces;
    base::DictValue saved, hosts, favorites;
    std::map<std::string, Profile*> profiles;
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.lifetime != workspace::SpaceLifetime::kDurable)
        continue;
      const std::string id = space.id.value(), key = space.profile_key.value();
      base::ListValue colors;
      for (const auto& color : space.theme_colors)
        colors.Append(color);
      spaces.Append(base::DictValue()
                        .Set("id", id)
                        .Set("name", space.name)
                        .Set("icon", space.icon)
                        .Set("profile", key)
                        .Set("colors", std::move(colors))
                        .Set("grain", space.theme_grain)
                        .Set("appearance", space.theme_appearance)
                        .Set("translucency", space.theme_translucency));
      EnsureHost(id);  // brings the tabs of its profile back
      Profile* profile = ProfileAt(key);
      ASSERT_TRUE(profile);
      profiles[key] = profile;
    }
    base::RunLoop().RunUntilIdle();
    for (const auto& [key, profile] : profiles)
      ASSERT_TRUE(Load(profile));
    for (const auto& space : service_->CatalogSnapshot().spaces) {
      if (space.lifetime != workspace::SpaceLifetime::kDurable)
        continue;
      const std::string id = space.id.value();
      saved.Set(id, Rows(TangentSavedTabBridge::GetForProfile(
                             profiles[space.profile_key.value()])
                             ->RowsForSpace(Id(id))));
      if (Browser* host = service_->SpaceHostBrowser(id))
        hosts.Set(id, Tabs(host));
    }
    base::DictValue data, names;
    for (const auto& [key, profile] : profiles) {
      favorites.Set(key, Rows(TangentSavedTabBridge::GetForProfile(profile)
                                  ->FavoriteRows()));
      if (Browser* host =
              TangentPresenterManager::GetInstance()->GetFavoritesBrowser(
                  profile))
        hosts.Set("favorites " + key, Tabs(host));
      data.Set(key, Everything(profile));
    }
    for (auto* entry : g_browser_process->profile_manager()
                           ->GetProfileAttributesStorage()
                           .GetAllProfilesAttributes()) {
      names.Set(entry->GetPath().BaseName().value(),
                Text(entry->GetName()) + " " +
                    base::NumberToString(entry->GetAvatarIconIndex()));
    }
    all.Set("spaces", std::move(spaces));
    all.Set("saved", std::move(saved));
    all.Set("favorites", std::move(favorites));
    all.Set("tabs", std::move(hosts));
    all.Set("profiles", std::move(names));
    all.Set("data", std::move(data));
    const TangentInvariantResult checked = TangentInvariants::Check();
    base::ListValue errors;
    for (const auto& error : checked.errors)
      errors.Append(error);
    all.Set("broken rules", std::move(errors));
    base::ScopedAllowBlockingForTesting allow;
    ASSERT_TRUE(base::WriteFile(
        Path(kReport), base::WriteJsonWithOptions(
                           all, base::JSONWriter::OPTIONS_PRETTY_PRINT)
                           .value()));
  }

  std::unique_ptr<content::URLLoaderInterceptor> network_;
  raw_ptr<Profile> home_ = nullptr;
  base::DictValue sites_;
  std::map<std::string, std::string> front_;
};

IN_PROC_BROWSER_TEST_F(TangentProfileFoldersTest, DISABLED_Write) {
  MarkOnboardingCompleted(g_browser_process->local_state(), /*skipped=*/false);
  for (const auto& [id, name] :
       {std::pair(kWork, u"Work \"Büro\""), std::pair(kThird, u"Drittes")}) {
    base::test::TestFuture<ProfileResult> created;
    CreateProfileWithId(name, id, created.GetCallback());
    ASSERT_TRUE(created.Get().has_value());
  }
  Profile* work = ProfileAt(kWork);
  ASSERT_NO_FATAL_FAILURE(MakeSpace(kAlpha, profile_key_, "Álpha 東京 \"1\"",
                                    "🧭", {"#012345", "#abcdef", "#aa09ff"}, 1));
  ASSERT_NO_FATAL_FAILURE(MakeSpace(kBeta, profile_key_, "Beta",
                                    "phosphor:planet", {"#ff8800"}, 1));
  ASSERT_NO_FATAL_FAILURE(
      MakeSpace(kGamma, kWork, "Gamma\\ / line", "📚", {"#113322"}, 0));
  ASSERT_NO_FATAL_FAILURE(
      MakeSpace(kDelta, kThird, "", "phosphor:circle", {}, 0));
  base::test::TestFuture<Status> moved;
  service_->ReorderSpace(kGamma, 0, moved.GetCallback());
  ASSERT_EQ(moved.Get(), Status::kOk);
  for (const char* space : {kAlpha, kBeta, kGamma, kDelta})
    ASSERT_NO_FATAL_FAILURE(EnsureHost(space));

  ASSERT_NO_FATAL_FAILURE(Fill(home_, "home", kVisits));
  ASSERT_NO_FATAL_FAILURE(Fill(work, "work", 200));
  ASSERT_TRUE(Load(ProfileAt(kThird)));
  ASSERT_NO_FATAL_FAILURE(FillSpace(home_, kAlpha));
  ASSERT_NO_FATAL_FAILURE(FillSpace(home_, kBeta));
  ASSERT_NO_FATAL_FAILURE(FillSpace(work, kGamma));

  // Three windows, each on its own space and in its own place.
  auto* second = AddViewport();
  auto* third = AddViewport();
  int step = 0;
  for (auto [view, space] : {std::pair(view_.get(), kAlpha),
                             std::pair(second, kBeta),
                             std::pair(third, kGamma)}) {
    ASSERT_NO_FATAL_FAILURE(ShowSpace(view, space));
    ++step;
    view->GetWidget()->SetBounds(
        gfx::Rect(40 + 30 * step, 50 + 20 * step, 900 + 40 * step,
                  600 + 10 * step));
    base::test::TestFuture<TabSelectionOutcome> shown;
    service_->SelectTab(
        view->viewport_id(),
        workspace::TabTarget{
            ProfileKey(space == std::string(kGamma) ? kWork : profile_key_),
            TabId(front_[space])},
        shown.GetCallback());
    ASSERT_EQ(shown.Get(), TabSelectionOutcome::kSelected);
  }
  ExpectSystemInvariants();
  // What every site was able to keep. Read has to find the same.
  base::ScopedAllowBlockingForTesting allow;
  ASSERT_TRUE(base::WriteFile(Path(kReport),
                              base::WriteJson(sites_).value()));
}

IN_PROC_BROWSER_TEST_F(TangentProfileFoldersTest, DISABLED_Read) {
  Report();
}

// The first day with the new build: something new next to everything old.
IN_PROC_BROWSER_TEST_F(TangentProfileFoldersTest, DISABLED_Use) {
  ASSERT_TRUE(Load(home_));
  History(home_)->AddPage(GURL("https://used.test/"), base::Time::Now(),
                          history::SOURCE_BROWSED);
  auto* marks = BookmarkModelFactory::GetForBrowserContext(home_);
  marks->AddURL(marks->bookmark_bar_node(), 0, u"Used",
                GURL("https://used.test/"));
  SetCookie(home_, "https://used.test/", "sid=used; Secure; Max-Age=8640000");
  AddPassword(home_, "https://used.test/", u"used", u"used secret");
  for (const char* origin : kOrigins)
    Site(home_, GURL(origin), "put", "used");
  EnsureHost(kAlpha);
  Open(kAlpha, {"used-one", "used-two"});
  Download(home_, "used.txt");
  Report();
}

}  // namespace
}  // namespace tangent::presentation_test
