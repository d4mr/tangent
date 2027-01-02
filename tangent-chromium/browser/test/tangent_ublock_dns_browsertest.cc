// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The content blocker looks up each new host to see through a tracker that
// hides behind another name (a CNAME record). These tests count the lookups
// and check that the disguised tracker stays blocked.

#include <algorithm>
#include <memory>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/base64url.h"
#include "base/containers/span.h"
#include "base/containers/to_vector.h"
#include "base/functional/bind.h"
#include "base/memory/scoped_refptr.h"
#include "base/synchronization/lock.h"
#include "base/test/run_until.h"
#include "base/test/test_future.h"
#include "base/thread_annotations.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/browser_window/public/browser_window_interface.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/network_service_instance.h"
#include "content/public/browser/network_service_util.h"
#include "content/public/browser/storage_partition.h"
#include "content/public/test/browser_test.h"
#include "content/public/test/browser_test_utils.h"
#include "extensions/browser/background_script_executor.h"
#include "extensions/browser/extension_host.h"
#include "extensions/browser/process_manager.h"
#include "net/base/address_list.h"
#include "net/base/io_buffer.h"
#include "net/base/ip_address.h"
#include "net/base/net_errors.h"
#include "net/base/network_anonymization_key.h"
#include "net/base/url_util.h"
#include "net/dns/dns_names_util.h"
#include "net/dns/dns_query.h"
#include "net/dns/dns_response.h"
#include "net/dns/dns_test_util.h"
#include "net/dns/mock_host_resolver.h"
#include "net/dns/public/dns_protocol.h"
#include "net/dns/public/host_resolver_results.h"
#include "net/dns/public/resolve_error_info.h"
#include "net/http/http_status_code.h"
#include "net/test/embedded_test_server/embedded_test_server.h"
#include "net/test/embedded_test_server/http_request.h"
#include "net/test/embedded_test_server/http_response.h"
#include "services/network/public/cpp/simple_host_resolver.h"
#include "services/network/public/mojom/clear_data_filter.mojom.h"
#include "services/network/public/mojom/host_resolver.mojom.h"
#include "services/network/public/mojom/network_context.mojom.h"
#include "tangent/browser/extensions/bundled_extensions.h"
#include "tangent/browser/extensions/ublock_bridge.h"
#include "tangent/browser/privacy/tangent_privacy_prefs.h"
#include "tangent/browser/test/tangent_browser_test_base.h"
#include "url/gurl.h"
#include "url/scheme_host_port.h"

namespace tangent {
namespace {

using net::test_server::BasicHttpResponse;
using net::test_server::HttpRequest;
using net::test_server::HttpResponse;

constexpr char kTracker[] = "tracker.bad.test";

// A DNS server over HTTPS. Every name under .test is this Mac. A name that
// starts with "hidden" is an alias of kTracker, and one that starts with
// "hidden-upgrade" also has the record that asks for HTTPS.
class DnsServer {
 public:
  DnsServer() {
    server_.RegisterRequestHandler(
        base::BindRepeating(&DnsServer::Handle, base::Unretained(this)));
    net::EmbeddedTestServer::ServerCertificateConfig config;
    config.dns_names = {kHost};
    server_.SetSSLConfig(config);
  }

  bool Start() { return server_.Start(); }

  std::string Template() const {
    return server_.GetURL(kHost, "/dns-query").spec() + "{?dns}";
  }

  void SetFailing(bool failing) {
    base::AutoLock lock(lock_);
    failing_ = failing;
  }

  // How often the IPv4 address of `host` was asked for.
  int Lookups(std::string_view host) {
    base::AutoLock lock(lock_);
    return std::ranges::count(asked_, host);
  }

  static constexpr char kHost[] = "doh.test";

 private:
  std::unique_ptr<HttpResponse> Handle(const HttpRequest& request) {
    const GURL url = request.GetURL();
    std::string encoded;
    std::string message;
    if (url.path() != "/dns-query" ||
        !net::GetValueForKeyInQuery(url, "dns", &encoded) ||
        !base::Base64UrlDecode(encoded,
                               base::Base64UrlDecodePolicy::IGNORE_PADDING,
                               &message)) {
      return nullptr;
    }
    auto buffer = base::MakeRefCounted<net::IOBufferWithSize>(message.size());
    buffer->span().copy_from(base::as_byte_span(message));
    net::DnsQuery query(std::move(buffer));
    if (!query.Parse(message.size())) {
      return nullptr;
    }
    const std::string name = net::dns_names_util::NetworkToDottedName(
                                 query.qname(), /*require_complete=*/true)
                                 .value_or(std::string());

    auto response = std::make_unique<BasicHttpResponse>();
    {
      base::AutoLock lock(lock_);
      if (query.qtype() == net::dns_protocol::kTypeA) {
        asked_.push_back(name);
      }
      if (failing_) {
        response->set_code(net::HTTP_INTERNAL_SERVER_ERROR);
        return response;
      }
    }

    std::vector<net::DnsResourceRecord> answers;
    std::string target = name;
    if (name.starts_with("hidden")) {
      target = kTracker;
      answers.push_back(net::BuildTestCnameRecord(name, target));
    }
    if (query.qtype() == net::dns_protocol::kTypeA) {
      answers.push_back(net::BuildTestAddressRecord(
          target, net::IPAddress::IPv4Localhost()));
    }
    // The question for this record has the port in front of the host.
    if (query.qtype() == net::dns_protocol::kTypeHttps &&
        name.find("hidden-upgrade") != std::string::npos) {
      answers.push_back(net::BuildTestHttpsServiceRecord(
          target, /*priority=*/1, /*service_name=*/".", /*params=*/{}));
    }
    const net::DnsResponse dns(query.id(), /*is_authoritative=*/true, answers,
                               /*authority_records=*/{},
                               /*additional_records=*/{}, query);
    response->set_content(
        std::string(dns.io_buffer()->data(), dns.io_buffer_size()));
    response->set_content_type("application/dns-message");
    return response;
  }

  base::Lock lock_;
  std::vector<std::string> asked_ GUARDED_BY(lock_);
  bool failing_ GUARDED_BY(lock_) = false;
  // Last, so that its thread stops before the rest is gone.
  net::EmbeddedTestServer server_{net::EmbeddedTestServer::TYPE_HTTPS};
};

class TangentUBlockDnsTest : public TangentBrowserTestBase {
 protected:
  void SetUp() override {
    extensions::ComponentLoader::EnableBackgroundExtensionsForTesting();
    TangentBrowserTestBase::SetUp();
  }

  void SetUpOnMainThread() override {
    TangentBrowserTestBase::SetUpOnMainThread();
    embedded_test_server()->RegisterRequestHandler(base::BindRepeating(
        &TangentUBlockDnsTest::HandleWeb, base::Unretained(this)));
    ASSERT_TRUE(embedded_test_server()->Start());

    UBlockBridge* bridge = UBlockBridge::GetForProfile(browser()->GetProfile());
    ASSERT_TRUE(bridge);
    bridge->Refresh();
    ASSERT_TRUE(base::test::RunUntil([&]() {
      return bridge->snapshot().ready &&
             !bridge->snapshot().filter_lists.empty();
    }));
    BlockTracker(browser()->GetProfile());
  }

  // Runs `script` in the blocker's page of `profile` and waits for it. The page
  // of a private window has only just been opened, so wait until it is ready.
  void RunInBlocker(Profile* profile, const std::string& script) {
    using extensions::BackgroundScriptExecutor;
    ASSERT_TRUE(base::test::RunUntil([&]() {
      extensions::ExtensionHost* host =
          extensions::ProcessManager::Get(profile)
              ->GetBackgroundHostForExtension(kUBlockOriginExtensionId);
      return host && host->has_loaded_once();
    }));
    const base::Value done = BackgroundScriptExecutor::ExecuteScript(
        profile, kUBlockOriginExtensionId,
        "(async () => {"
        "  while (self['\\u00b5Block']?.readyToFilter !== true) {"
        "    await new Promise(r => setTimeout(r, 20));"
        "  }"
        "  const ub = self['\\u00b5Block'];" +
            script +
            "; chrome.test.sendScriptResult('done'); })()",
        BackgroundScriptExecutor::ResultCapture::kSendScriptResult);
    ASSERT_EQ(base::Value("done"), done);
  }

  void BlockTracker(Profile* profile) {
    RunInBlocker(profile, "await ub.appendUserFilters('||bad.test^', {})");
  }

  // Empties the blocker's own list of answers, as ten minutes would.
  void ForgetAnswersInBlocker() {
    RunInBlocker(browser()->GetProfile(), "vAPI.net.setOptions({})");
  }

  // Empties the network's list too, as a change of network does.
  void ForgetAnswers() {
    ForgetAnswersInBlocker();
    base::test::TestFuture<void> cleared;
    browser()
        ->GetProfile()
        ->GetDefaultStoragePartition()
        ->GetNetworkContext()
        ->ClearHostCache(nullptr, cleared.GetCallback());
    ASSERT_TRUE(cleared.Wait());
  }

  content::WebContents* contents() {
    return browser()->tab_strip_model()->GetActiveWebContents();
  }

  // Whether an image from `host` loads in a page of `site`.
  bool Loads(content::WebContents* contents,
             const std::string& site,
             const std::string& host) {
    EXPECT_TRUE(content::NavigateToURL(
        contents, embedded_test_server()->GetURL(site, "/page")));
    return content::EvalJs(
               contents,
               content::JsReplace(
                   "new Promise(done => {"
                   "  const image = new Image();"
                   "  image.onload = () => done(true);"
                   "  image.onerror = () => done(false);"
                   "  image.src = $1;"
                   "})",
                   embedded_test_server()->GetURL(host, "/image.svg")))
        .ExtractBool();
  }

  // How often a request reached the web server under `host`.
  int Requests(std::string_view host) {
    base::AutoLock lock(lock_);
    return std::ranges::count(requested_, host);
  }

 private:
  std::unique_ptr<HttpResponse> HandleWeb(const HttpRequest& request) {
    const auto host = request.headers.find("Host");
    if (host != request.headers.end()) {
      base::AutoLock lock(lock_);
      requested_.push_back(host->second.substr(0, host->second.find(':')));
    }
    auto response = std::make_unique<BasicHttpResponse>();
    response->AddCustomHeader("Cache-Control", "no-store");
    if (request.relative_url == "/image.svg") {
      response->set_content_type("image/svg+xml");
      response->set_content(
          "<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>");
    } else {
      response->set_content_type("text/html");
      response->set_content("<!doctype html><title>page</title>");
    }
    return response;
  }

  base::Lock lock_;
  std::vector<std::string> requested_ GUARDED_BY(lock_);
};

// The system's resolver, which reports a canonical name only when asked.
class TangentUBlockSystemDnsTest : public TangentUBlockDnsTest {
 protected:
  // A network process of its own would lose the canonical name of the rule.
  TangentUBlockSystemDnsTest() { content::ForceInProcessNetworkService(); }

  void SetUpOnMainThread() override {
    // The first rule that fits answers. A lookup that asks for the canonical
    // name skips the rules that have none. An ordinary lookup of "*-real.test"
    // is a real call for "localhost", which returns no name, as on a Mac. For
    // the other hosts the rule returns the host itself, which nobody asked for.
    host_resolver()->AddRule("*-real.test", "localhost");
    host_resolver()->AddRule("hidden*", "127.0.0.1");
    host_resolver()->AddIPLiteralRule("hidden*", "127.0.0.1", kTracker);
    host_resolver()->AddRule("*.test", "127.0.0.1");
    TangentUBlockDnsTest::SetUpOnMainThread();
  }

  // The names in the network's answer for `host`.
  std::vector<std::string> Names(const std::string& host, bool ask_for_name) {
    auto parameters = network::mojom::ResolveHostParameters::New();
    parameters->include_canonical_name = ask_for_name;
    std::unique_ptr<network::SimpleHostResolver> resolver =
        network::SimpleHostResolver::Create(browser()
                                                ->GetProfile()
                                                ->GetDefaultStoragePartition()
                                                ->GetNetworkContext());
    base::test::TestFuture<int, const net::ResolveErrorInfo&,
                           const net::AddressList&,
                           const net::HostResolverEndpointResults&>
        answer;
    resolver->ResolveHost(
        network::mojom::HostResolverHost::NewSchemeHostPort(
            url::SchemeHostPort("http", host, 80)),
        net::NetworkAnonymizationKey(), std::move(parameters),
        answer.GetCallback());
    EXPECT_EQ(net::OK, answer.Get<0>());
    return base::ToVector(answer.Get<2>().dns_aliases());
  }
};

// The blocker takes a name in an answer as proof that the resolver tells names.
IN_PROC_BROWSER_TEST_F(TangentUBlockSystemDnsTest, NamesOnlyWhenAsked) {
  for (const char* host : {"hidden-a.test", "hidden-real.test"}) {
    SCOPED_TRACE(host);
    EXPECT_EQ(std::vector<std::string>(), Names(host, false));
    // The same once the answer is known.
    EXPECT_EQ(std::vector<std::string>(), Names(host, false));
    EXPECT_EQ(std::vector<std::string>{kTracker}, Names(host, true));
  }
}

IN_PROC_BROWSER_TEST_F(TangentUBlockSystemDnsTest,
                       DisguisedTrackerIsBlocked) {
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-a.test"));
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-b.test"));
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-real.test"));
  // Now the network knows the answers, but the blocker does not.
  ForgetAnswersInBlocker();
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-a.test"));
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-real.test"));
  EXPECT_TRUE(Loads(contents(), "site.test", "plain.test"));
  EXPECT_TRUE(Loads(contents(), "site.test", "plain-real.test"));
  EXPECT_EQ(0, Requests("hidden-a.test"));
  EXPECT_EQ(0, Requests("hidden-b.test"));
  EXPECT_EQ(0, Requests("hidden-real.test"));
}

// Chromium's own resolver, through secure DNS.
class TangentUBlockSecureDnsTest : public TangentUBlockDnsTest {
 protected:
  void SetUpOnMainThread() override {
    ASSERT_TRUE(dns_.Start());
    // The address of the DNS server itself.
    host_resolver()->AddRule(DnsServer::kHost, "127.0.0.1");
    // Chromium uses no secure DNS while it knows no system DNS.
    SetReplaceSystemDnsConfig();
    ASSERT_TRUE(privacy::UseSecureDnsServers(*g_browser_process->local_state(),
                                             dns_.Template()));
    content::FlushNetworkServiceInstanceForTesting();
    TangentUBlockDnsTest::SetUpOnMainThread();
  }

  DnsServer dns_;
};

IN_PROC_BROWSER_TEST_F(TangentUBlockSecureDnsTest,
                       OneLookupServesBlockerAndConnection) {
  EXPECT_TRUE(Loads(contents(), "site.test", "plain.test"));
  EXPECT_EQ(1, Requests("plain.test"));
  EXPECT_EQ(1, dns_.Lookups("plain.test"));

  // The connection's answer also spares the blocker the next lookup.
  ForgetAnswersInBlocker();
  EXPECT_TRUE(Loads(contents(), "site.test", "plain.test"));
  EXPECT_EQ(1, dns_.Lookups("plain.test"));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockSecureDnsTest, AnswersStayWithTheirSite) {
  EXPECT_TRUE(Loads(contents(), "site.test", "plain.test"));
  EXPECT_EQ(1, dns_.Lookups("plain.test"));
  EXPECT_TRUE(Loads(contents(), "other-site.test", "plain.test"));
  EXPECT_EQ(2, dns_.Lookups("plain.test"));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockSecureDnsTest, DisguisedTrackerIsBlocked) {
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  EXPECT_EQ(1, dns_.Lookups("hidden.test"));
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  ForgetAnswersInBlocker();
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  EXPECT_EQ(1, dns_.Lookups("hidden.test"));

  ForgetAnswers();
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  EXPECT_EQ(2, dns_.Lookups("hidden.test"));
  EXPECT_FALSE(Loads(contents(), "other-site.test", "hidden.test"));

  // An HTTPS record turns the ordinary answer for an http address into an
  // error without names.
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden-upgrade.test"));

  EXPECT_EQ(0, Requests("hidden.test"));
  EXPECT_EQ(0, Requests("hidden-upgrade.test"));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockSecureDnsTest, BlockedAfterDnsFailed) {
  ASSERT_TRUE(Loads(contents(), "site.test", "plain.test"));
  dns_.SetFailing(true);
  // The page is known already. Only the image needs the server.
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  EXPECT_EQ(0, Requests("hidden.test"));
  dns_.SetFailing(false);
  ForgetAnswers();
  EXPECT_FALSE(Loads(contents(), "site.test", "hidden.test"));
  EXPECT_TRUE(Loads(contents(), "site.test", "plain-2.test"));
  EXPECT_EQ(0, Requests("hidden.test"));
}

IN_PROC_BROWSER_TEST_F(TangentUBlockSecureDnsTest, PrivateWindow) {
  EXPECT_TRUE(Loads(contents(), "site.test", "plain.test"));

  BrowserWindowInterface* window =
      CreateIncognitoBrowser(browser()->GetProfile());
  ASSERT_TRUE(window);
  Profile* profile =
      browser()->GetProfile()->GetPrimaryOTRProfile(/*create_if_needed=*/false);
  ASSERT_TRUE(profile);
  ASSERT_NO_FATAL_FAILURE(BlockTracker(profile));

  content::WebContents* contents =
      window->GetTabStripModel()->GetActiveWebContents();
  EXPECT_FALSE(Loads(contents, "site.test", "hidden.test"));
  EXPECT_EQ(0, Requests("hidden.test"));
  EXPECT_EQ(1, dns_.Lookups("hidden.test"));

  // Its answers are its own, and it looks up once as well.
  EXPECT_TRUE(Loads(contents, "site.test", "plain.test"));
  EXPECT_EQ(2, dns_.Lookups("plain.test"));
}

}  // namespace
}  // namespace tangent
