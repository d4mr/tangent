// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/cookie_recorder.h"

#include <algorithm>
#include <map>
#include <optional>
#include <set>
#include <tuple>
#include <utility>
#include <vector>

#include "base/barrier_callback.h"
#include "base/feature_list.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/raw_ptr_exclusion.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/task/bind_post_task.h"
#include "base/time/time.h"
#include "mojo/public/cpp/bindings/receiver.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/features.h"
#include "net/base/registry_controlled_domains/registry_controlled_domain.h"
#include "net/cookies/canonical_cookie.h"
#include "net/cookies/cookie_change_dispatcher.h"
#include "net/cookies/cookie_partition_key.h"
#include "services/network/public/mojom/cookie_manager.mojom.h"
#include "services/network/public/mojom/device_bound_sessions.mojom.h"
#include "services/network/public/mojom/network_context.mojom.h"

namespace tangent {
namespace {
using Cookie = net::CanonicalCookie;
using Cause = net::CookieChangeCause;
using Partition = net::CookiePartitionKey;
using Mode = net::CookieSameSite;
using Scheme = net::CookieSourceScheme;
using Dict = base::DictValue;
using List = base::ListValue;
using Receive = base::RepeatingCallback<void(std::string)>;

// Mirrors sync/chromium/src/observed.rs. Only the posting callback crosses
// threads. Each event has reached the journal before submit returns true.
struct Handle;
struct Sink {
  RAW_PTR_EXCLUSION void* context;
  void (*send)(void*, const char*, size_t);
  void (*release)(void*);
};
struct Api {
  Handle* (*open)(const SyncPort*, const char*, size_t, Sink);
  bool (*submit)(Handle*, const char*, size_t);
  bool (*active)(const Handle*);
  void (*release)(Handle*);
};
extern "C" const Api* tangent_observed_api();

std::string Site(std::string_view host) {
  return net::registry_controlled_domains::GetDomainAndRegistry(
      host, net::registry_controlled_domains::INCLUDE_PRIVATE_REGISTRIES);
}

GURL Source(std::string host, Scheme scheme, int port) {
  return GURL(
      std::string(scheme == Scheme::kNonSecure ? "http://" : "https://") +
      host + (port < 0 ? "" : ":" + base::NumberToString(port)) + "/");
}

GURL Source(const Cookie& c) {
  return Source(std::string(c.DomainWithoutDot()), c.SourceScheme(),
                c.SourcePort());
}

constexpr std::string_view kCross = "cross-site ";
std::optional<Dict> Encode(const Cookie& c) {
  if (!base::IsStringUTF8(c.Name()) || !base::IsStringUTF8(c.Path()) ||
      !base::IsStringUTF8(c.Value()))
    return std::nullopt;
  Dict row;
  if (c.IsPartitioned()) {
    auto key = Partition::Serialize(c.PartitionKey());
    if (!key.has_value())
      return std::nullopt;
    row.Set("partition",
            (key->has_cross_site_ancestor() ? std::string(kCross) : "") +
                key->TopLevelSite());
  }
  row.Set("name", c.Name());
  row.Set("value", c.Value());
  row.Set("domain", c.Domain());
  row.Set("path", c.Path());
  row.Set("host_only", c.IsHostCookie());
  row.Set("secure", c.SecureAttribute());
  row.Set("http_only", c.IsHttpOnly());
  row.Set("same_site", c.SameSite() == Mode::STRICT_MODE      ? "strict"
                       : c.SameSite() == Mode::LAX_MODE       ? "lax"
                       : c.SameSite() == Mode::NO_RESTRICTION ? "none"
                                                              : "unspecified");
  row.Set("x-chromium.priority", static_cast<int>(c.Priority()));
  row.Set("x-chromium.source_scheme", static_cast<int>(c.SourceScheme()));
  row.Set("x-chromium.source_port", c.SourcePort());
  if (c.IsPersistent())
    row.Set("expires",
            static_cast<double>(c.ExpiryDate().InMillisecondsSinceUnixEpoch()));
  return row;
}

// Cookie identity on the wire includes the ancestor chain of the partition.
using Identity = std::tuple<std::string, std::string, std::string, std::string>;
std::optional<Identity> Key(const Dict& row) {
  auto* domain = row.FindString("domain");
  auto* path = row.FindString("path");
  auto* name = row.FindString("name");
  auto* partition = row.FindString("partition");
  if (!domain || !path || !name || (row.contains("partition") && !partition))
    return std::nullopt;
  return Identity(*domain, *path, *name, partition ? *partition : "");
}

std::unique_ptr<Cookie> Decode(const std::string& site, const Dict& row) {
  auto key = Key(row);
  if (!key)
    return nullptr;
  auto& [domain, path, name, partition] = *key;
  auto host = domain.starts_with('.') ? domain.substr(1) : domain;
  int scheme = row.FindInt("x-chromium.source_scheme").value_or(2);
  int priority =
      row.FindInt("x-chromium.priority").value_or(net::COOKIE_PRIORITY_DEFAULT);
  int port =
      row.FindInt("x-chromium.source_port").value_or(scheme == 1 ? 80 : 443);
  if (scheme < 0 || scheme > 2 || priority < 0 || priority > 2 || port < -1 ||
      port > 65535)
    return nullptr;
  auto url = Source(host, static_cast<Scheme>(scheme), port);
  if (!url.is_valid() || url.host() != host || Site(host) != site)
    return nullptr;
  auto* value = row.FindString("value");
  auto* mode = row.FindString("same_site");
  auto secure = row.FindBool("secure");
  auto http = row.FindBool("http_only");
  auto only = row.FindBool("host_only");
  if (!value || !mode || !secure || !http || !only)
    return nullptr;
  std::optional<Partition> part;
  if (!partition.empty()) {
    bool cross = partition.starts_with(kCross);
    auto parsed = Partition::FromUntrustedInput(
        partition.substr(cross ? kCross.size() : 0), cross);
    if (!parsed.has_value())
      return nullptr;
    part = std::move(*parsed);
  }
  base::Time now = base::Time::Now();
  base::Time expires;
  if (row.contains("expires")) {
    auto ms = row.FindDouble("expires");
    if (!ms)
      return nullptr;
    expires = base::Time::FromMillisecondsSinceUnixEpoch(*ms);
    if (expires <= now)
      return nullptr;
  }
  auto same = *mode == "strict" ? Mode::STRICT_MODE
              : *mode == "lax"  ? Mode::LAX_MODE
              : *mode == "none" ? Mode::NO_RESTRICTION
                                : Mode::UNSPECIFIED;
  net::CookieInclusionStatus result;
  auto cookie = Cookie::CreateSanitizedCookie(
      url, name, *value, *only ? "" : domain, path, now, expires, now, *secure,
      *http, same, static_cast<net::CookiePriority>(priority), std::move(part),
      &result);
  if (!cookie || !result.IsInclude())
    return nullptr;
  cookie->SetSourceScheme(static_cast<Scheme>(scheme));
  cookie->SetSourcePort(port);
  auto back = Encode(*cookie);
  if (!back)
    return nullptr;
  for (auto attr : {"x-chromium.priority", "x-chromium.source_scheme",
                    "x-chromium.source_port"}) {
    if (!row.contains(attr))
      back->Remove(attr);
  }
  if (*back != row)
    return nullptr;
  return cookie;
}

}  // namespace

class CookieRecorder::Listener final
    : public network::mojom::CookieChangeListener {
 public:
  Listener(const SyncPort& port,
           const std::string& profile,
           Context context,
           Allowed allowed,
           Report report)
      : context_(std::move(context)),
        allowed_(std::move(allowed)),
        report_(std::move(report)) {
    Sink sink{
        new Receive(base::BindPostTaskToCurrentDefault(
            base::BindRepeating(&Listener::Reply, lifetime_.GetWeakPtr()))),
        [](void* context, const char* data, size_t size) {
          static_cast<Receive*>(context)->Run(std::string(data, size));
        },
        [](void* context) { delete static_cast<Receive*>(context); }};
    channel_.reset(api_->open(&port, profile.data(), profile.size(), sink));
    if (!channel_) {
      Fail("Cannot open the cookie journal");
      return;
    }
    Connect();
  }

  void Used(const GURL& url) {
    auto site = Site(url.host());
    if (!site.empty() && allowed_.Run(url)) {
      Dict event;
      event.Set("event", "used");
      Record(site, std::move(event));
    }
  }

  void Refresh() {
    ++version_;
    read_ = true;
    Schedule();
  }

 private:
  enum class Phase {
    kIdle,
    kReading,
    kPolicy,
    kExchange,
    kApplying,
    kConfirming,
    kFailed
  };
  void Fail(std::string why) {
    phase_ = Phase::kFailed;
    Dict status;
    status.Set("error", std::move(why));
    report_.Run(std::move(status));
  }

  void Connect() {
    if (!Active())
      return;
    auto* context = context_.Run();
    if (!context)
      return Fail("No network context");
    context->Clone(network_.BindNewPipeAndPassReceiver());
    network_->GetCookieManager(jar_.BindNewPipeAndPassReceiver());
    jar_->AddGlobalChangeListener(listener_.BindNewPipeAndPassRemote());
    auto disconnected = [this] {
      return base::BindOnce(&Listener::Disconnected, pipe_.GetWeakPtr());
    };
    network_.set_disconnect_handler(disconnected());
    jar_.set_disconnect_handler(disconnected());
    listener_.set_disconnect_handler(disconnected());
    Refresh();
  }

  void Disconnected() {
    pipe_.InvalidateWeakPtrs();
    listener_.reset();
    sessions_.reset();
    jar_.reset();
    network_.reset();
    own_.clear();
    cookies_.clear();
    ++version_;
    // Rust replies have an independent lifetime. Drain an outstanding
    // reply before submitting the first read on the next pipe.
    if (phase_ != Phase::kExchange && phase_ != Phase::kConfirming)
      phase_ = Phase::kIdle;
    Connect();
  }

  bool Active() const {
    return channel_ && api_->active(channel_.get()) && phase_ != Phase::kFailed;
  }

  bool Send(Dict request) {
    auto text = base::WriteJsonWithOptions(
        request, base::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION);
    if (text && Active() &&
        api_->submit(channel_.get(), text->data(), text->size()))
      return true;
    Fail("Cannot record cookie changes");
    return false;
  }

  void Record(const std::string& site, Dict event) {
    if (!Active() || blocked_.contains(site))
      return;
    event.Set("site", site);
    event.Set("at", static_cast<double>(
                        base::Time::Now().InMillisecondsSinceUnixEpoch()));
    if (Send(std::move(event))) {
      ++version_;
      Schedule();
    }
  }

  void OnCookieChange(const net::CookieChangeInfo& info) override {
    if (!Active() || info.cause == Cause::OVERWRITE)
      return;
    const auto& cookie = info.cookie;
    auto site = Site(cookie.DomainWithoutDot());
    if (site.empty())
      return;
    auto row = Encode(cookie);
    if (!row || !allowed_.Run(Source(cookie)) ||
        info.cause == Cause::UNKNOWN_DELETION) {
      blocked_.insert(site);
      Refresh();
      return;
    }
    const char* cause = "inserted";
    switch (info.cause) {
      case Cause::EXPLICIT:
        cause = "explicit";
        break;
      case Cause::EXPIRED_OVERWRITE:
        cause = "expired_overwrite";
        break;
      case Cause::EXPIRED:
        cause = "expired";
        break;
      case Cause::EVICTED:
        cause = "evicted";
        break;
      default:
        break;
    }
    auto key = *Key(*row);
    auto own = own_.find(key);
    bool inserted = std::string_view(cause) == "inserted";
    bool ours = own != own_.end() &&
                ((info.cause == Cause::EXPLICIT && !own->second) ||
                 (inserted && own->second && *own->second == *row));
    cookies_.erase(key);
    if (inserted)
      cookies_.emplace(key, cookie);
    if (ours) {
      own_.erase(own);
      MaybeConfirm();
      return;
    }
    Dict event;
    event.Set("event", "cookie");
    event.Set("cause", cause);
    event.Set("cookie", std::move(*row));
    Record(site, std::move(event));
  }

  void Schedule() {
    dirty_ = true;
    if (!Active() || phase_ != Phase::kIdle)
      return;
    dirty_ = false;
    started_ = version_;
    phase_ = Phase::kReading;
    if (read_) {
      jar_->GetAllCookies(
          base::BindOnce(&Listener::Loaded, pipe_.GetWeakPtr()));
    } else {
      jar_.QueryVersion(base::BindOnce(&Listener::Check, pipe_.GetWeakPtr()));
    }
  }

  void Loaded(const net::CookieList& list) {
    if (started_ != version_)
      return Again();
    cookies_.clear();
    blocked_.clear();
    for (const auto& cookie : list) {
      auto site = Site(cookie.DomainWithoutDot());
      if (site.empty())
        continue;
      auto row = Encode(cookie);
      if (!row || !allowed_.Run(Source(cookie)) ||
          !cookies_.emplace(*Key(*row), cookie).second)
        blocked_.insert(site);
    }
    Check(0);
  }

  void Check(uint32_t) {
    if (started_ != version_)
      return Again();
    phase_ = Phase::kPolicy;
    if (!base::FeatureList::IsEnabled(net::features::kDeviceBoundSessions))
      return Checked({});
    network_->GetDeviceBoundSessionManager(
        sessions_.BindNewPipeAndPassReceiver());
    sessions_.set_disconnect_handler(
        base::BindOnce(&Listener::NoManager, pipe_.GetWeakPtr()));
    sessions_.QueryVersion(
        base::BindOnce(&Listener::Bound, pipe_.GetWeakPtr()));
  }

  void NoManager() {
    sessions_.reset();
    network_.QueryVersion(base::BindOnce(&Listener::Alive, pipe_.GetWeakPtr()));
  }
  void Alive(uint32_t) { Checked({}); }
  void Bound(uint32_t) {
    sessions_.set_disconnect_handler(
        base::BindOnce(&Listener::Disconnected, pipe_.GetWeakPtr()));
    sessions_->GetAllSessions(
        base::BindOnce(&Listener::Checked, pipe_.GetWeakPtr()));
  }
  void Checked(
      const std::vector<net::device_bound_sessions::SessionKey>& sessions) {
    sessions_.reset();
    if (started_ != version_)
      return Again();
    for (const auto& session : sessions)
      blocked_.insert(Site(session.site.GetURL().host()));
    Dict request;
    List blocked;
    for (const auto& site : blocked_)
      blocked.Append(site);
    request.Set("blocked", std::move(blocked));
    if (read_) {
      Dict sites;
      for (const auto& [key, c] : cookies_) {
        auto site = Site(c.DomainWithoutDot());
        if (blocked_.contains(site))
          continue;
        if (!sites.contains(site))
          sites.Set(site, List());
        sites.FindList(site)->Append(std::move(*Encode(c)));
      }
      request.Set("sites", std::move(sites));
    }
    phase_ = Phase::kExchange;
    Send(std::move(request));
  }

  void Reply(std::string data) {
    if (!Active())
      return;
    auto answer = base::JSONReader::ReadDict(data, base::JSON_PARSE_RFC);
    if (!answer || answer->contains("error"))
      return Fail("Cookie synchronization failed");
    if (answer->contains("wake"))
      return Schedule();
    if (answer->contains("waiting")) {
      phase_ = Phase::kIdle;
      if (dirty_)
        Schedule();
      return;
    }
    if (answer->contains("confirmed"))
      return Again();
    if (started_ != version_)
      return Again();
    read_ = false;
    auto* changes = answer->FindList("changes");
    if (!changes)
      return Fail("Invalid cookie response");
    if (changes->empty()) {
      phase_ = Phase::kIdle;
      if (dirty_)
        return Schedule();
      report_.Run(std::move(*answer));
      return;
    }
    Apply(std::move(*changes));
  }

  void Again() {
    phase_ = Phase::kIdle;
    Schedule();
  }

  void Apply(List changes) {
    std::map<Identity, std::unique_ptr<Cookie>> writes;
    std::set<Identity> removes;
    for (const auto& value : changes) {
      auto* change = value.GetIfDict();
      if (!change)
        return Fail("Invalid cookie change");
      auto* site = change->FindString("site");
      auto* set = change->FindList("set");
      auto* remove = change->FindList("remove");
      auto clear = change->FindBool("clear");
      if (!site || site->empty() || Site(*site) != *site ||
          blocked_.contains(*site) || !set || !remove || !clear)
        return Fail("Invalid cookie site");
      for (const auto& row : *set) {
        if (!row.is_dict())
          return Fail("Invalid cookie");
        auto c = Decode(*site, row.GetDict());
        if (!c || !allowed_.Run(Source(*c)))
          return Fail("Cookie cannot be installed");
        auto id = *Key(row.GetDict());
        if (!writes.emplace(id, std::move(c)).second)
          return Fail("Duplicate cookie");
      }
      for (const auto& row : *remove) {
        if (!row.is_dict())
          return Fail("Invalid cookie removal");
        auto id = Key(row.GetDict());
        if (!id || Site(std::get<0>(*id)) != *site || writes.contains(*id))
          return Fail("Invalid cookie identity");
        if (cookies_.contains(*id))
          removes.insert(*id);
      }
      if (*clear) {
        for (const auto& [id, c] : cookies_) {
          if (Site(c.DomainWithoutDot()) == *site && !writes.contains(id))
            removes.insert(id);
        }
      }
    }
    for (const auto& id : removes) {
      if (!allowed_.Run(Source(cookies_.at(id))))
        return Fail("Cookie site no longer allowed");
      own_.emplace(id, std::nullopt);
    }
    // The listener and command replies use different Mojo pipes. Both
    // receipts are required, in either order. No operation for an exact hit.
    std::erase_if(writes, [&](const auto& entry) {
      const auto& [id, c] = entry;
      auto old = cookies_.find(id);
      auto row = Encode(*c);
      if (old != cookies_.end() && Encode(old->second) == row)
        return true;
      own_.emplace(id, std::move(row));
      return false;
    });
    phase_ = Phase::kApplying;
    done_ = std::move(changes);
    accepted_ = false;
    if (own_.empty())
      return Completed({});
    auto step = base::BarrierCallback<bool>(
        own_.size(), base::BindOnce(&Listener::Completed, pipe_.GetWeakPtr()));
    for (const auto& id : removes)
      jar_->DeleteCanonicalCookie(cookies_.at(id), base::BindOnce([](bool ok) {
                                                     return ok;
                                                   }).Then(step));
    for (const auto& [id, c] : writes) {
      jar_->SetCanonicalCookie(
          *c, Source(*c), net::CookieOptions::MakeAllInclusive(),
          base::BindOnce([](net::CookieAccessResult result) {
            return result.status.IsInclude();
          }).Then(step));
    }
  }

  void Completed(std::vector<bool> steps) {
    if (!std::ranges::all_of(steps, std::identity()))
      return Fail("Cookie replacement incomplete");
    accepted_ = true;
    MaybeConfirm();
  }

  void MaybeConfirm() {
    if (phase_ != Phase::kApplying || !accepted_ || !own_.empty())
      return;
    phase_ = Phase::kConfirming;
    Dict request;
    request.Set("done", std::move(done_));
    Send(std::move(request));
  }

  Context context_;
  Allowed allowed_;
  Report report_;
  const raw_ptr<const Api> api_ = tangent_observed_api();
  std::unique_ptr<Handle, void (*)(Handle*)> channel_{nullptr, api_->release};
  mojo::Remote<network::mojom::NetworkContext> network_;
  mojo::Remote<network::mojom::DeviceBoundSessionManager> sessions_;
  mojo::Remote<network::mojom::CookieManager> jar_;
  mojo::Receiver<network::mojom::CookieChangeListener> listener_{this};
  std::map<Identity, Cookie> cookies_;
  std::map<Identity, std::optional<Dict>> own_;
  std::set<std::string> blocked_;
  Phase phase_ = Phase::kIdle;
  List done_;
  bool accepted_ = false;
  bool read_ = true;
  bool dirty_ = false;
  uint64_t version_ = 0;
  uint64_t started_ = 0;
  base::WeakPtrFactory<Listener> lifetime_{this};
  base::WeakPtrFactory<Listener> pipe_{this};
};

CookieRecorder::CookieRecorder(const SyncPort& port,
                               std::string profile,
                               Context context,
                               Allowed allowed,
                               Report report)
    : listener_(std::make_unique<Listener>(port,
                                           profile,
                                           std::move(context),
                                           std::move(allowed),
                                           std::move(report))) {}
CookieRecorder::~CookieRecorder() = default;
void CookieRecorder::Used(const GURL& url) {
  listener_->Used(url);
}
void CookieRecorder::PolicyChanged() {
  listener_->Refresh();
}

}  // namespace tangent
