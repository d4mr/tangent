// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/cookie_recorder.h"

#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/callback_helpers.h"
#include "base/json/json_reader.h"
#include "base/no_destructor.h"
#include "base/task/current_thread.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/task_observer.h"
#include "base/test/bind.h"
#include "base/test/run_until.h"
#include "base/test/scoped_run_loop_timeout.h"
#include "base/test/task_environment.h"
#include "base/test/test_future.h"
#include "base/time/time_override.h"
#include "components/unexportable_keys/fake_unexportable_key_service.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/network_change_notifier.h"
#include "net/cookies/canonical_cookie.h"
#include "net/device_bound_sessions/registration_fetcher.h"
#include "net/device_bound_sessions/registration_fetcher_param.h"
#include "net/device_bound_sessions/registration_result.h"
#include "net/device_bound_sessions/session.h"
#include "net/device_bound_sessions/session_params.h"
#include "net/device_bound_sessions/session_service.h"
#include "net/device_bound_sessions/test_support.h"
#include "net/device_bound_sessions/unexportable_key_service_factory.h"
#include "net/url_request/url_request_context.h"
#include "services/network/network_context.h"
#include "services/network/network_service.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "services/network/test/fake_test_cert_verifier_params_factory.h"
#include "services/network/test/test_utils.h"
#include "tangent/browser/sync/observed_channel.h"
#include "tangent/browser/sync/sync_test_support.h"

namespace tangent::sync_test {
namespace {

namespace bound = net::device_bound_sessions;

class SessionKeys {
 public:
  SessionKeys() {
    bound::UnexportableKeyServiceFactory::GetInstance()
        ->SetUnexportableKeyFactoryForTesting(&Keys);
  }
  ~SessionKeys() {
    bound::UnexportableKeyServiceFactory::GetInstance()
        ->SetUnexportableKeyFactoryForTesting(nullptr);
  }

 private:
  static unexportable_keys::UnexportableKeyService* Keys() {
    static base::NoDestructor<unexportable_keys::FakeUnexportableKeyService>
        keys;
    return keys.get();
  }
};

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

  void Reconnect(bool sessions = false) {
    jar.reset();
    pipe_.reset();
    context_.reset();
    auto params = network::CreateNetworkContextParamsForTesting();
    params->file_paths->data_directory = dir_.GetPath();
    params->file_paths->cookie_database_name = base::FilePath("Cookies");
    params->enable_encrypted_cookies = false;
    params->device_bound_sessions_enabled = sessions;
    params->cert_verifier_params =
        network::FakeTestCertVerifierParamsFactory::GetCertVerifierParams();
    context_ = network::NetworkContext::CreateForTesting(
        service_, pipe_.BindNewPipeAndPassReceiver(), std::move(params), {});
    pipe_->GetCookieManager(jar.BindNewPipeAndPassReceiver());
  }

  void BindSession() {
    auto* service =
        context_->url_request_context()->device_bound_session_service();
    ASSERT_TRUE(service);
    GURL url("https://example.test/");
    bound::ScopedTestRegistrationFetcher fetcher(base::BindRepeating(
        [](GURL site,
           bound::RegistrationFetcher::RegistrationCompleteCallback complete) {
          auto session = bound::Session::CreateIfValid(bound::SessionParams{
              .session_id = "local",
              .fetcher_url = site.Resolve("/refresh"),
              .refresh_url = site.Resolve("/refresh").spec(),
              .scope = {.include_site = true,
                        .origin = url::Origin::Create(site).Serialize()},
              .credentials = {{.name = "token", .attributes = "secure"}},
          });
          std::move(complete).Run(
              nullptr, bound::RegistrationResult(std::move(session)));
        },
        url));
    service->RegisterBoundSession(
        base::NullCallback(),
        bound::RegistrationFetcherParam::CreateInstanceForTesting(
            url, {crypto::sign::ECDSA_SHA256}, "challenge", std::nullopt),
        net::IsolationInfo::CreateTransient(std::nullopt),
        net::SiteForCookies(), net::NetLogWithSource(), std::nullopt);
    base::test::TestFuture<const std::vector<bound::SessionKey>&> ready;
    service->GetAllSessionsAsync(ready.GetCallback());
    ASSERT_EQ(ready.Get().size(), 1u);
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
              if (owner->on_cookie)
                owner->on_cookie.Run();
              return url.host() != owner->exclude;
            },
            base::Unretained(this)),
        base::BindRepeating(
            [](Device* owner, base::DictValue answer) {
              EXPECT_EQ(owner->expect_error, answer.contains("error")) << answer;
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

  void Clear(std::string site = {}) {
    base::test::TestFuture<uint32_t> result;
    auto filter = network::mojom::CookieDeletionFilter::New();
    if (!site.empty())
      filter->including_domains = std::vector<std::string>{site};
    jar->DeleteCookies(std::move(filter), result.GetCallback());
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
  bool expect_error = false;
  std::string exclude;
  base::RepeatingClosure on_cookie;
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

extern "C" void sync_test_hold_cookie_write_lock(const Account*);
extern "C" void sync_test_reject_cookie_append(const Account*);

TEST_F(TangentSyncCookies, FailedJournalWriteStopsTheListener) {
  sync_test_reject_cookie_append(a.account.get());
  a.expect_error = true;
  const int before = a.reports;
  a.Set("visitor=first");
  a.Wait(before);
  ASSERT_TRUE(a.last.contains("error"));
  int delivered = 0;
  a.on_cookie = base::BindLambdaForTesting([&] { ++delivered; });
  a.recorder->Used(GURL("https://example.test/login"));
  a.Set("visitor=second");
  tasks.RunUntilIdle();
  a.on_cookie.Reset();
  EXPECT_EQ(a.reports, before + 1);
  EXPECT_EQ(delivered, 1);  // Only the synchronous policy check from Used.
}

// The policy callback runs inside OnCookieChange. Charge only the tasks
// delivering the notifications, excluding idle time and the account worker.
class CookieTaskTime final : public base::TaskObserver {
 public:
  CookieTaskTime() { base::CurrentThread::Get()->AddTaskObserver(this); }
  ~CookieTaskTime() override {
    base::CurrentThread::Get()->RemoveTaskObserver(this);
  }
  void WillProcessTask(const base::PendingTask&, bool) override {
    before = delivered;
    start = base::TimeTicks::Now();
  }
  void DidProcessTask(const base::PendingTask&) override {
    if (before != delivered)
      total += base::TimeTicks::Now() - start;
  }

  int delivered = 0;
  int before = 0;
  base::TimeTicks start;
  base::TimeDelta total;
};

TEST_F(TangentSyncCookies, CookieWritesLeaveTheMainThreadFree) {
  ASSERT_NO_FATAL_FAILURE(SignIn());
  const int before = a.reports;
  base::test::TestFuture<base::TimeTicks> next;
  a.on_cookie = base::BindLambdaForTesting([&] {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindLambdaForTesting([&] {
          next.SetValue(base::TimeTicks::Now());
        }));
  });
  sync_test_hold_cookie_write_lock(a.account.get());
  const auto start = base::TimeTicks::Now();
  a.Set("token=changed; HttpOnly; Secure; Max-Age=600");
  const auto delay = next.Get() - start;
  a.on_cookie.Reset();
  RecordProperty("locked_change_us", delay.InMicroseconds());
  EXPECT_LT(delay, base::Milliseconds(500));
  a.Wait(before);
  a.TransferTo(b);
  auto there = b.All();
  ASSERT_EQ(there.size(), 1u);
  EXPECT_EQ(there[0].Value(), "changed");

  CookieTaskTime busy;
  a.on_cookie = base::BindLambdaForTesting([&] { ++busy.delivered; });
  for (int i = 0; i < 100; ++i)
    a.Set("token=" + std::to_string(i) + "; HttpOnly; Secure; Max-Age=600");
  ASSERT_TRUE(base::test::RunUntil([&] { return busy.delivered >= 100; }));
  a.on_cookie.Reset();
  ASSERT_EQ(busy.delivered, 100);
  RecordProperty("hundred_changes_us", busy.total.InMicroseconds());
  const int last = a.reports;
  a.recorder->PolicyChanged();
  a.Wait(last);
  a.TransferTo(b);
  there = b.All();
  ASSERT_EQ(there.size(), 1u);
  EXPECT_EQ(there[0].Value(), "99");
}

TEST_F(TangentSyncCookies, ClearThenVisitorStaysLocal) {
  SignIn();
  int before = b.reports;
  b.Clear("example.test");
  b.Set("visitor=v");
  b.Wait(before);
  EXPECT_TRUE(b.last.FindList("paused")->empty());
  b.Restart();
  b.TransferTo(a);
  auto other = a.All();
  ASSERT_EQ(other.size(), 1u);
  EXPECT_EQ(other[0].Value(), "ada");
  EXPECT_EQ(sync_test_count(b.account.get(), "sign-in-ended"), 0u);
  auto here = b.All();
  ASSERT_EQ(here.size(), 1u);
  EXPECT_EQ(here[0].Name(), "visitor");
  EXPECT_EQ(here[0].Value(), "v");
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
  const auto paused = base::ListValue().Append(
      base::ListValue().Append(kProfile).Append("example.test"));
  ASSERT_TRUE(b.last.FindList("paused"));
  EXPECT_EQ(*b.last.FindList("paused"), paused);
  b.Restart();
  ASSERT_TRUE(b.last.FindList("paused"));
  EXPECT_EQ(*b.last.FindList("paused"), paused);
  b.TransferTo(a);
  auto other = a.All();
  ASSERT_EQ(other.size(), 1u);
  EXPECT_EQ(other[0].Value(), "ada");
  EXPECT_EQ(sync_test_count(b.account.get(), "sign-in-ended"), 0u);

  // A new sign-in must reach the account without restarting sharing here.
  before = a.reports;
  a.Set("token=grace; HttpOnly; Secure; Max-Age=600");
  a.Wait(before);
  before = a.reports;
  a.recorder->Used(GURL("https://example.test/login"));
  a.Wait(before);
  a.TransferTo(b);
  EXPECT_EQ(sync_test_count(b.account.get(), "cookie"), 2u);
  EXPECT_TRUE(b.All().empty());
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

TEST_F(TangentSyncCookies, DeviceBoundSessionStaysHere) {
  SessionKeys keys;
  int before = a.reports;
  a.Reconnect(true);
  a.Wait(before);
  a.BindSession();
  a.Set("token=private; HttpOnly; Secure; Max-Age=600");
  before = a.reports;
  a.recorder->PolicyChanged();
  a.Wait(before);
  a.TransferTo(b);
  EXPECT_EQ(a.All().size(), 1u);
  EXPECT_TRUE(b.All().empty());
  EXPECT_EQ(sync_test_count(a.account.get(), "cookie"), 0u);
}

TEST_F(TangentSyncCookies, AWholeOperationClearsOnlyHere) {
  SignIn();
  int before = a.reports;
  a.Set("extra=value; Secure");
  a.Set("other=other", GURL("https://another.test/"));
  a.recorder->PolicyChanged();
  a.Wait(before);
  a.TransferTo(b);
  ASSERT_EQ(b.All().size(), 3u);
  before = b.reports;
  b.Clear("example.test");
  b.Wait(before);
  ASSERT_EQ(b.All().size(), 1u);
  b.TransferTo(a);
  EXPECT_EQ(a.All().size(), 3u);
  before = a.reports;
  a.Clear();
  a.Wait(before);
  EXPECT_EQ(sync_test_count(a.account.get(), "sign-in-ended"), 0u);
  a.TransferTo(b);
  EXPECT_TRUE(a.All().empty());
  EXPECT_EQ(b.All().size(), 1u);
  EXPECT_EQ(sync_test_count(a.account.get(), "sign-in-ended"), 0u);
}

TEST_F(TangentSyncCookies, QuitAfterListenerBeforeExchange) {
  SignIn();
  // Stop on the first task after the listener call, before the reply to
  // the recorder's ordering barrier can run.
  base::test::TestFuture<void> stopped;
  b.on_cookie = base::BindLambdaForTesting([&] {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindLambdaForTesting([&] {
          b.recorder.reset();
          stopped.SetValue();
        }));
  });
  sync_test_hold_cookie_write_lock(b.account.get());
  b.Clear();
  ASSERT_TRUE(stopped.Wait());
  b.on_cookie.Reset();
  b.Set("visitor=after");
  b.Restart();
  b.TransferTo(a);
  auto here = b.All();
  ASSERT_EQ(here.size(), 1u);
  EXPECT_EQ(here[0].Name(), "visitor");
  auto there = a.All();
  ASSERT_EQ(there.size(), 1u);
  EXPECT_EQ(there[0].Value(), "ada");
}

TEST_F(TangentSyncCookies, ExpiryIsAnIndividualRemoval) {
  SignIn();
  int before = a.reports;
  a.Set("token=renewed; HttpOnly; Secure; Max-Age=20");
  a.Wait(before);
  a.TransferTo(b);
  ASSERT_EQ(b.All().size(), 1u);
  before = a.reports;
  {
    // CookieMonster expires rows in GetAllCookies. Advance wall time only
    // for that read, leaving the other device's copy unexpired.
    base::subtle::ScopedTimeClockOverrides future(
        [] {
          return base::subtle::TimeNowIgnoringOverride() + base::Minutes(1);
        },
        nullptr, nullptr);
    EXPECT_TRUE(a.All().empty());
  }
  a.Wait(before);
  a.TransferTo(b);
  EXPECT_TRUE(b.All().empty());
  EXPECT_EQ(sync_test_count(a.account.get(), "sign-in-ended"), 0u);
}

TEST_F(TangentSyncCookies, NetworkLossDuringReadStillTakesPeerRenewal) {
  SignIn();
  int before = a.reports;
  a.Set("token=after-loss; HttpOnly; Secure; Max-Age=600");
  a.Wait(before);
  sync_test_flush(a.account.get());
  before = b.reports;
  // Disconnect the context before its inventory reply. The engine can
  // receive a remote edit before the UI sees either disconnect or reply.
  b.recorder->PolicyChanged();
  b.Reconnect();
  sync_test_flush(b.account.get());
  b.Wait(before);
  auto here = b.All();
  ASSERT_EQ(here.size(), 1u);
  EXPECT_EQ(here[0].Value(), "after-loss");
  b.TransferTo(a);
  auto there = a.All();
  ASSERT_EQ(there.size(), 1u);
  EXPECT_EQ(there[0].Value(), "after-loss");
  EXPECT_EQ(sync_test_count(b.account.get(), "sign-in-ended"), 0u);
}

TEST_F(TangentSyncCookies, NewFactInvalidatesTheFullRead) {
  SignIn();
  int before = a.reports;
  int visits = 0;
  a.on_cookie = base::BindLambdaForTesting([&] {
    if (++visits == 1)
      a.recorder->Used(GURL("https://other.test/login"));
  });
  a.recorder->PolicyChanged();
  a.Wait(before);
  a.on_cookie.Reset();
  // First cookie, the sign-in fact's policy check, then the new read.
  EXPECT_GE(visits, 3);
  a.TransferTo(b);
  EXPECT_EQ(b.All().size(), 1u);
}

// Take a real replacement off the public channel. Interrupt the owner
// between network writes, or after the final write before sending done.
class CookieCut : public TangentSyncCookies,
                  public testing::WithParamInterface<bool> {};

TEST_P(CookieCut, ReplacementResumesBeforePublishing) {
  SignIn();
  b.recorder.reset();
  int before = a.reports;
  a.recorder->Used(GURL("https://example.test/login"));
  a.Set("token=grace; HttpOnly; Secure; Max-Age=600");
  a.Set("ticket=second; Secure; Max-Age=600");
  a.recorder->PolicyChanged();
  a.Wait(before);
  sync_test_flush(a.account.get());
  sync_test_flush(b.account.get());
  {
    const auto* api = observed::tangent_observed_api();
    base::test::TestFuture<std::string> result;
    std::unique_ptr<observed::Handle, void (*)(observed::Handle*)> handle(
        api->open(sync_test_port(b.account.get()), kProfile,
                  sizeof(kProfile) - 1,
                  observed::Post(result.GetRepeatingCallback())),
        api->release);
    ASSERT_TRUE(handle);
    constexpr std::string_view request = R"({"blocked":[]})";
    ASSERT_TRUE(api->submit(handle.get(), request.data(), request.size()));
    auto reply = base::JSONReader::ReadDict(result.Get(), base::JSON_PARSE_RFC);
    ASSERT_TRUE(reply);
    const auto* changes = reply->FindList("changes");
    ASSERT_TRUE(changes) << *reply;
    ASSERT_EQ(changes->size(), 1u);
    const auto& change = changes->front().GetDict();
    ASSERT_EQ(change.FindBool("clear"), true);
    ASSERT_EQ(change.FindList("set")->size(), 2u);
    b.Set("token=grace; HttpOnly; Secure; Max-Age=600");
    if (GetParam())
      b.Set("ticket=second; Secure; Max-Age=600");
  }
  b.Restart();
  auto restored = b.All();
  ASSERT_EQ(restored.size(), 2u);
  for (const auto& cookie : restored)
    EXPECT_EQ(cookie.Value(), cookie.Name() == "token" ? "grace" : "second");
  before = b.reports;
  b.Set("ticket=third; Secure; Max-Age=600");
  b.Wait(before);
  b.TransferTo(a);
  auto there = a.All();
  ASSERT_EQ(there.size(), 2u);
  for (const auto& cookie : there)
    EXPECT_EQ(cookie.Value(), cookie.Name() == "token" ? "grace" : "third");
}

INSTANTIATE_TEST_SUITE_P(TangentSyncCookies, CookieCut, testing::Bool());

TEST_F(TangentSyncCookies, IncomingExcludedSiteDoesNotStopOtherSites) {
  b.exclude = "example.test";
  int before = a.reports;
  a.Set("secret=private; Secure");
  a.Wait(before);
  before = a.reports;
  a.Set("color=blue; Secure", GURL("https://other.test/"));
  a.Wait(before);
  a.TransferTo(b);
  auto received = b.All();
  ASSERT_EQ(received.size(), 1u);
  EXPECT_EQ(received[0].DomainWithoutDot(), "other.test");
  EXPECT_EQ(received[0].Value(), "blue");
  b.exclude.clear();
  before = b.reports;
  b.recorder->PolicyChanged();
  b.Wait(before);
  auto included = b.All();
  ASSERT_EQ(included.size(), 2u);
  bool restored = false;
  bool retained = false;
  for (const auto& cookie : included) {
    if (cookie.DomainWithoutDot() == "example.test")
      restored = cookie.Name() == "secret" && cookie.Value() == "private";
    if (cookie.DomainWithoutDot() == "other.test")
      retained = cookie.Name() == "color" && cookie.Value() == "blue";
  }
  EXPECT_TRUE(restored);
  EXPECT_TRUE(retained);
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
