// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/cookie_recorder.h"

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "base/test/test_future.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/network_change_notifier.h"
#include "net/cookies/canonical_cookie.h"
#include "services/network/network_context.h"
#include "services/network/network_service.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "services/network/test/fake_test_cert_verifier_params_factory.h"
#include "services/network/test/test_utils.h"
#include "tangent/browser/sync/sync_test_support.h"

namespace tangent::sync_test {
namespace {

class Device {
 public:
  explicit Device(network::NetworkService* service) : service_(service) {}
  void Start(Account* peer = nullptr) {
    ASSERT_TRUE(dir_.CreateUniqueTempDir());
    auto file = dir_.GetPath().AppendASCII("engine");
    account.reset(peer ? sync_test_peer(peer, file.value().c_str())
                       : sync_test_new(file.value().c_str()));
    Reconnect();
    Listen();
  }

  void Reconnect() {
    jar.reset();
    pipe_.reset();
    context_.reset();
    auto params = network::CreateNetworkContextParamsForTesting();
    params->file_paths->data_directory = dir_.GetPath();
    params->file_paths->cookie_database_name = base::FilePath("Cookies");
    params->enable_encrypted_cookies = false;
    params->cert_verifier_params =
        network::FakeTestCertVerifierParamsFactory::GetCertVerifierParams();
    context_ = network::NetworkContext::CreateForTesting(
        service_, pipe_.BindNewPipeAndPassReceiver(), std::move(params), {});
    pipe_->GetCookieManager(jar.BindNewPipeAndPassReceiver());
  }

  void Listen() {
    int before = reports;
    recorder = std::make_unique<CookieRecorder>(
        *sync_test_port(account.get()), kProfile,
        base::BindRepeating(
            [](Device* owner) -> network::mojom::NetworkContext* {
              return owner->pipe_.get();
            },
            base::Unretained(this)),
        base::BindRepeating(
            [](Device* owner, const GURL& url) {
              return url.host() != owner->exclude;
            },
            base::Unretained(this)),
        base::BindRepeating(
            [](Device* owner, base::DictValue answer) {
              EXPECT_FALSE(answer.contains("error")) << answer;
              owner->last = std::move(answer);
              ++owner->reports;
            },
            base::Unretained(this)));
    Wait(before);
  }

  void Wait(int before) {
    ASSERT_TRUE(base::test::RunUntil([&] { return reports > before; }));
  }

  void Set(std::string line,
           const GURL& from = GURL("https://example.test/"),
           std::optional<net::CookiePartitionKey> partition = std::nullopt) {
    auto cookie = net::CanonicalCookie::Create(
        from, line, base::Time::Now(), std::nullopt, std::move(partition),
        net::CookieSourceType::kHTTP, nullptr);
    ASSERT_TRUE(cookie);
    base::test::TestFuture<net::CookieAccessResult> answer;
    jar->SetCanonicalCookie(*cookie, from,
                            net::CookieOptions::MakeAllInclusive(),
                            answer.GetCallback());
    ASSERT_TRUE(answer.Get().status.IsInclude());
  }

  void Clear() {
    base::test::TestFuture<uint32_t> result;
    jar->DeleteCookies(network::mojom::CookieDeletionFilter::New(),
                       result.GetCallback());
    EXPECT_GT(result.Get(), 0u);
  }

  net::CookieList All() {
    base::test::TestFuture<const net::CookieList&> result;
    jar->GetAllCookies(result.GetCallback());
    return result.Take();
  }

  void TransferTo(Device& peer) {
    sync_test_flush(account.get());
    sync_test_flush(peer.account.get());
    // An explicit full read after an engine restart also exercises
    // delivery without a push socket in the fixture.
    int before = peer.reports;
    peer.recorder->PolicyChanged();
    peer.Wait(before);
  }

  void Restart() {
    recorder.reset();
    sync_test_restart(account.get(), false);
    Listen();
  }

  bool HasFile() const {
    return base::PathExists(dir_.GetPath().AppendASCII("Cookies"));
  }

 private:
  base::ScopedTempDir dir_;
  raw_ptr<network::NetworkService> service_;
  std::unique_ptr<network::NetworkContext> context_;
  mojo::Remote<network::mojom::NetworkContext> pipe_;

 public:
  AccountPtr account{nullptr, sync_test_drop};
  mojo::Remote<network::mojom::CookieManager> jar;
  int reports = 0;
  std::string exclude;
  base::DictValue last;
  std::unique_ptr<CookieRecorder> recorder;
};

class TangentSyncCookies : public testing::Test {
 protected:
  void SetUp() override {
    a.Start();
    b.Start(a.account.get());
  }

  void SignIn() {
    int before = a.reports;
    a.recorder->Used(GURL("https://example.test/login"));
    a.Set("token=ada; HttpOnly; Secure; Max-Age=600");
    a.Wait(before);
    ASSERT_TRUE(base::test::RunUntil(
        [&] { return sync_test_count(a.account.get(), "sign-in") == 1; }));
    a.TransferTo(b);
    auto there = b.All();
    ASSERT_EQ(there.size(), 1u);
    EXPECT_EQ(there[0].Value(), "ada");
    EXPECT_EQ(there[0].SameSite(), net::CookieSameSite::UNSPECIFIED);
    EXPECT_TRUE(there[0].IsHttpOnly());
    EXPECT_TRUE(a.HasFile());
  }

  base::test::TaskEnvironment tasks{
      base::test::TaskEnvironment::MainThreadType::IO};
  base::test::ScopedRunLoopTimeout timeout{FROM_HERE, base::Seconds(15)};
  std::unique_ptr<net::NetworkChangeNotifier> notifier =
      net::NetworkChangeNotifier::CreateMockIfNeeded();
  std::unique_ptr<network::NetworkService> service =
      network::NetworkService::CreateForTesting();
  Device a{service.get()}, b{service.get()};
};

TEST_F(TangentSyncCookies, ClearThenVisitorStaysLocal) {
  SignIn();
  int before = b.reports;
  b.Clear();
  b.Set("visitor=v");
  b.Wait(before);
  b.Restart();
  b.TransferTo(a);
  auto other = a.All();
  ASSERT_EQ(other.size(), 1u);
  EXPECT_EQ(other[0].Value(), "ada");
  EXPECT_EQ(sync_test_count(b.account.get(), "sign-in-ended"), 0u);
  EXPECT_EQ(b.All().size(), 1u);
}

TEST_F(TangentSyncCookies, SiteLogoutBeforeVisitorReachesPeer) {
  SignIn();
  int before = a.reports;
  a.Set("token=; HttpOnly; Secure; Max-Age=0");
  a.Set("visitor=v");
  a.Wait(before);
  a.TransferTo(b);
  EXPECT_EQ(sync_test_count(a.account.get(), "sign-in-ended"), 1u);
  EXPECT_TRUE(b.All().empty());
}

TEST_F(TangentSyncCookies, RefusalDoesNotEndTheWorkingSignIn) {
  SignIn();
  int before = b.reports;
  b.Set("token=; HttpOnly; Secure; Max-Age=0");
  b.Wait(before);
  ASSERT_TRUE(b.last.FindList("paused"));
  EXPECT_EQ(b.last.FindList("paused")->size(), 1u);
  b.TransferTo(a);
  EXPECT_EQ(a.All().size(), 1u);
  EXPECT_EQ(sync_test_count(b.account.get(), "sign-in-ended"), 0u);
}

TEST_F(TangentSyncCookies, RenewalManualDeletionAndReconnect) {
  SignIn();
  int before = b.reports;
  b.Set("token=renewed; HttpOnly; Secure; Max-Age=600");
  b.Wait(before);
  b.TransferTo(a);
  auto first = a.All();
  ASSERT_EQ(first.size(), 1u);
  EXPECT_EQ(first[0].Value(), "renewed");
  before = a.reports;
  a.Set("visitor=v; Max-Age=600");
  a.Wait(before);
  a.TransferTo(b);
  auto cookies = b.All();
  ASSERT_EQ(cookies.size(), 2u);
  before = b.reports;
  base::test::TestFuture<bool> deleted;
  b.jar->DeleteCanonicalCookie(cookies[0], deleted.GetCallback());
  ASSERT_TRUE(deleted.Get());
  b.Wait(before);
  b.TransferTo(a);
  EXPECT_EQ(a.All().size(), 1u);
  before = b.reports;
  b.Reconnect();
  b.Wait(before);
  auto after = b.All();
  ASSERT_EQ(after.size(), 1u);
  EXPECT_EQ(after[0].Name(), cookies[1].Name());
}

TEST_F(TangentSyncCookies, HttpPartitionAndExclusion) {
  int before = a.reports;
  a.Set("color=blue; Priority=High", GURL("http://example.test:8181/"));
  a.Wait(before);
  before = a.reports;
  a.Set("color=red; Secure; SameSite=None; Partitioned",
        GURL("https://example.test/"),
        net::CookiePartitionKey::FromURLForTesting(GURL("https://embed.test")));
  a.Wait(before);
  a.TransferTo(b);
  auto result = b.All();
  ASSERT_EQ(result.size(), 2u);
  for (const auto& cookie : result) {
    if (cookie.IsPartitioned()) {
      EXPECT_EQ(cookie.Value(), "red");
      EXPECT_TRUE(cookie.PartitionKey()->IsThirdParty());
    } else {
      EXPECT_EQ(cookie.Value(), "blue");
      EXPECT_EQ(cookie.SourcePort(), 8181);
      EXPECT_EQ(cookie.Priority(), net::COOKIE_PRIORITY_HIGH);
      EXPECT_EQ(cookie.SourceScheme(), net::CookieSourceScheme::kNonSecure);
    }
  }
  a.exclude = "example.test";
  before = a.reports;
  a.recorder->PolicyChanged();
  a.Wait(before);
  a.Set("color=hidden", GURL("http://example.test:8181/"));
  a.Restart();
  a.TransferTo(b);
  for (const auto& cookie : b.All())
    EXPECT_NE(cookie.Value(), "hidden");
}

}  // namespace
}  // namespace tangent::sync_test
