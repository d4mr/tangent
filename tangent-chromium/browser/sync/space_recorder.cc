// Copyright 2026 The Tangent Authors

#include "tangent/browser/sync/space_recorder.h"

#include <algorithm>
#include <cmath>

#include "base/functional/bind.h"
#include "base/uuid.h"
#include "chrome/browser/bookmarks/bookmark_model_factory.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/browser.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/surfaces/tangent_window_confirm.h"
#include "tangent/browser/sync/profile_recorder.h"
#include "tangent/browser/workspace/production_backends.h"
#include "tangent/browser/workspace/tangent_workspace_service.h"

namespace tangent {
namespace {

using workspace::SpaceId;
using workspace::SpaceSeed;
using workspace::WorkspaceState;

// Never reuse the identity of an async operation when the account changes.
// All workspace operations, including completions, are on the UI sequence.
uint64_t NewRequest() {
  static uint64_t next = 0;
  return ++next;
}

std::vector<std::string> Ids(const SpaceRecorder::Snapshot& snapshot) {
  std::vector<std::string> ids;
  for (const auto& row : snapshot.contents.spaces)
    ids.push_back(row.id.value());
  return ids;
}

base::DictValue Encode(const SpaceSeed& row, const std::string& order) {
  base::ListValue colors;
  for (const auto& color : row.theme_colors)
    colors.Append(color);
  base::DictValue theme;
  theme.Set("colors", std::move(colors));
  theme.Set("appearance", row.theme_appearance ? "light" : "dark");
  theme.Set("grain", static_cast<int>(std::lround(row.theme_grain * 100)));
  theme.Set("translucency",
            static_cast<int>(std::lround(row.theme_translucency * 100)));
  return base::DictValue()
      .Set("profile", row.profile_key.value())
      .Set("title", row.name)
      .Set("icon", row.icon)
      .Set("order", order)
      .Set("theme", std::move(theme));
}

std::optional<SpaceSeed> Decode(const std::string& id,
                                const base::DictValue& fields) {
  const auto* title = fields.FindString("title");
  const auto* profile = fields.FindString("profile");
  if (!title || !WorkspaceState::IsValidSpaceName(*title) || !profile ||
      !workspace::DurableProfileKey::CreateExact(*profile))
    return std::nullopt;
  SpaceSeed seed{SpaceId(id), workspace::ProfileKey(*profile), *title};
  if (auto* icon = fields.FindString("icon")) {
    if (icon->size() > WorkspaceState::kMaxSpaceIconBytes ||
        !WorkspaceState::IsCanonicalSpaceIcon(*icon))
      return std::nullopt;
    seed.icon = *icon;
  }
  if (auto* theme = fields.FindDict("theme")) {
    auto* colors = theme->FindList("colors");
    auto* appearance = theme->FindString("appearance");
    auto grain = theme->FindInt("grain");
    auto translucency = theme->FindInt("translucency");
    if (!colors || !grain || !translucency || !appearance ||
        (*appearance != "dark" && *appearance != "light"))
      return std::nullopt;
    for (const auto& color : *colors) {
      if (!color.is_string())
        return std::nullopt;
      seed.theme_colors.push_back(color.GetString());
    }
    seed.theme_grain = *grain / 100.0;
    seed.theme_translucency = *translucency / 100.0;
    seed.theme_appearance = *appearance == "light";
    if (!WorkspaceState::IsValidSpaceTheme(seed.theme_colors, seed.theme_grain,
                                           seed.theme_appearance,
                                           seed.theme_translucency))
      return std::nullopt;
  }
  return seed;
}

class WorkspaceHost final : public SpaceRecorder::Host {
 public:
  using Done = SpaceRecorder::Done;
  WorkspaceHost(base::RepeatingCallback<bool(const std::string&)> ready,
                const ProfileRecorder& profiles)
      : ready_(std::move(ready)), profiles_(profiles) {}
  workspace::WorkspaceSnapshot Current() const override {
    return Service()->CatalogSnapshot();
  }
  const bookmarks::BookmarkModel* Bookmarks(
      const std::string& id) const override {
    auto* profile = production::LoadedProfileForKey(id);
    return profile ? BookmarkModelFactory::GetForBrowserContextIfExists(profile)
                   : nullptr;
  }
  bool Ready(const std::string& profile) const override {
    return ready_.Run(profile);
  }
  std::optional<std::string> ReplacementFor(
      const std::string& profile) const override {
    return profiles_->ReplacementFor(profile);
  }
  std::optional<uint32_t> Tabs(const std::string& id) const override {
    const auto space = Service()->FindSpace(id);
    if (!space || space->lifetime != workspace::SpaceLifetime::kDurable)
      return std::nullopt;
    if (!space->host)
      return 0;
    // An assigned host that cannot be resolved is not evidence of zero tabs.
    auto* browser = Service()->SpaceHostBrowser(id);
    if (!browser || !browser->GetProfile()->IsRegularProfile() ||
        browser->GetProfile()->IsOffTheRecord() ||
        browser->GetProfile()->GetPath().BaseName().value() !=
            space->profile_key.value())
      return std::nullopt;
    uint32_t count = 0;
    auto* tabs = browser->tab_strip_model();
    for (int i = 0; i < tabs->count(); ++i) {
      const auto& url = tabs->GetWebContentsAt(i)->GetLastCommittedURL();
      if (!url.is_empty() && !url.IsAboutBlank())
        ++count;
    }
    return count;
  }
  bool Ask(std::string title, uint32_t count, Done answer) override {
    using surfaces::WindowConfirmation;
    auto* window = WindowConfirmation::WindowToAskIn({});
    if (!window)
      return false;
    WindowConfirmation::AskOnce(
        window, {GpuiConfirm::kDeleteSpace, {title}, count},
        base::BindOnce([](Done answer, bool yes, bool,
                          const std::string&) { std::move(answer).Run(yes); },
                       std::move(answer)));
    return true;
  }
  void Install(SpaceSeed seed,
               std::optional<SpaceId> before,
               uint64_t request,
               Done done) override {
    Service()->InstallSpace(std::move(seed), std::move(before), request,
                            Status(std::move(done)));
  }
  void Rebind(std::string id,
              std::string profile,
              uint64_t request,
              Done done) override {
    Service()->RebindSpaceProfile(
        id, profile,
        base::BindOnce(
            [](Done done, workspace::RebindSpaceProfileResult result) {
              std::move(done).Run(result.profile_binding_committed);
            },
            std::move(done)),
        request);
  }
  void Remove(std::string id, uint64_t request, Done done) override {
    Service()->RemoveSpace(id, Status(std::move(done)), request);
  }
  void Select(std::string window, std::string id) override {
    Service()->SelectSpace(window, id);
  }

 private:
  static TangentWorkspaceService* Service() {
    return TangentWorkspaceService::GetInstance();
  }
  static TangentWorkspaceService::StatusCallback Status(Done done) {
    return base::BindOnce(
        [](Done done, workspace::Status status) {
          std::move(done).Run(status == workspace::Status::kOk);
        },
        std::move(done));
  }
  base::RepeatingCallback<bool(const std::string&)> ready_;
  const raw_ref<const ProfileRecorder> profiles_;
};

}  // namespace

const bookmarks::BookmarkModel* SpaceRecorder::Host::Bookmarks(
    const std::string&) const {
  return nullptr;
}

std::unique_ptr<SpaceRecorder::Host> SpaceRecorder::BrowserHost(
    base::RepeatingCallback<bool(const std::string&)> ready,
    const ProfileRecorder& profiles) {
  return std::make_unique<WorkspaceHost>(std::move(ready), profiles);
}

SpaceRecorder::SpaceRecorder(SpaceRegistry& registry, Host& host)
    : CatalogRecorder("space\n"), registry_(registry), host_(host) {
  registry_->SetRecorder(this);
  if (registry_->durable_authority_unestablished()) {
    Fail();
    return;
  }
  auto dict = Metadata().Clone();
  if (!Arrange(dict, Ids(Current())).empty() && !Save(std::move(dict))) {
    Fail();
    return;
  }
  Load();
}

SpaceRecorder::~SpaceRecorder() {
  registry_->SetRecorder(nullptr);
}
SpaceRecorder::Snapshot SpaceRecorder::Current() const {
  return workspace::ProjectDurableCatalogSnapshot(host_->Current());
}
const CatalogRecorder::Fields& SpaceRecorder::Metadata() const {
  return registry_->recording();
}
bool SpaceRecorder::IsMoving() const {
  if (registry_->moving() || change_processor()->GetError() ||
      !change_processor()->IsTrackingMetadata())
    return true;
  // The order keys are the durable space IDs from the same checked write.
  // Tombstones have no binding and must not hold bookmark deletions.
  if (const auto* orders = Metadata().FindDict("orders")) {
    for (auto [id, order] : *orders)
      if (change_processor()->IsEntityUnsynced("space\n" + id))
        return true;
  }
  // Incoming installations stay durable through profile loading, rebind and
  // the final install. A deletion awaiting consent has no incoming fields.
  if (const auto* pending = Pending()) {
    for (auto [id, value] : *pending)
      if (value.is_dict())
        return true;
  }
  return false;
}

base::CallbackListSubscription SpaceRecorder::OnMovesFinished(
    base::RepeatingClosure retry) {
  return moves_finished_.Add(std::move(retry));
}

void SpaceRecorder::MovesFinished() {
  moves_finished_.Notify();
}

bool SpaceRecorder::Save(Fields dict) {
  if (!registry_->PersistRecording(Current(), std::move(dict)))
    return false;
  if (!IsMoving())
    MovesFinished();
  return true;
}
void SpaceRecorder::Rejected() {
  // A speculative Put cannot be rolled back inside Chromium's processor.
  // The previous file remains intact. Require reopening before another edit.
  Fail();
}

CatalogRecorder::Rows SpaceRecorder::Read(
    const std::set<std::string>* selected) const {
  Rows rows;
  auto* orders = Metadata().FindDict("orders");
  for (const auto& row : Current().contents.spaces) {
    const auto& id = row.id.value();
    if (selected && !selected->contains(id))
      continue;
    if (auto* order = orders ? orders->FindString(id) : nullptr)
      rows.emplace(id, Encode(row, *order));
  }
  return rows;
}

bool SpaceRecorder::References(const std::string& profile) const {
  if (registry_->durable_authority_unestablished() ||
      change_processor()->GetError())
    return true;
  for (const auto& row : Current().contents.spaces)
    if (row.profile_key.value() == profile)
      return true;
  if (Pending()) {
    for (auto [id, value] : *Pending()) {
      auto* target =
          value.is_dict() ? value.GetDict().FindString("profile") : nullptr;
      if (target && *target == profile)
        return true;
    }
  }
  return false;
}

bool SpaceRecorder::ClosingAllowed(const std::string& id) const {
  auto count = host_->Tabs(id);
  return count && (!*count || requests_.at(id).consent);
}

bool SpaceRecorder::Prepare(const Snapshot& snapshot,
                            const Edit& edit,
                            Fields& dict) {
  if (change_processor()->GetError())
    return false;
  const auto& id = edit.id.value();
  auto* orders = dict.EnsureDict("orders");
  if (edit.request) {
    auto it = requests_.find(id);
    if (!active() || !Pending() || !Pending()->contains(id) ||
        it == requests_.end() || it->second.number != edit.request)
      return false;
    for (const auto& old : Current().contents.spaces)
      if (old.id == edit.id && !host_->Ready(old.profile_key.value()))
        return false;
    const auto row = std::ranges::find(snapshot.contents.spaces, edit.id,
                                       &Seed::id);
    bool redirected = false;
    if (row != snapshot.contents.spaces.end()) {
      const auto& target = row->profile_key.value();
      const auto* fields = Pending()->FindDict(id);
      const auto* original = fields ? fields->FindString("profile") : nullptr;
      if (!original || !host_->Ready(target))
        return false;
      redirected = *original != target;
      if (redirected && host_->ReplacementFor(*original) != target)
        return false;
    }
    auto& request = it->second;
    if (edit.kind == Edit::kRebind)
      return request.phase == Request::kRebinding;
    if (edit.kind == Edit::kRemove) {
      if (snapshot.contents.spaces.empty() ||
          request.phase != Request::kClosing || !ClosingAllowed(id))
        return false;
      // Capture the affected windows at commit, after asynchronous loads.
      for (const auto& window : host_->Current().viewports)
        if (window.committed_space_id == edit.id)
          request.windows.push_back(window.id.value());
      orders->Remove(id);
    } else if (edit.kind == Edit::kInstall &&
               request.phase == Request::kInstalling) {
      orders->Set(id, request.order);
      // The coordinator can queue an install behind another move. If its
      // anchor is stale, keep the delivery durable and compute a fresh
      // position against the now-published catalog.
      if (!std::ranges::is_sorted(
              snapshot.contents.spaces, {}, [orders](const Seed& row) {
                const auto& key = row.id.value();
                return std::tie(*orders->FindString(key), key);
              })) {
        Cancel(id);
        Schedule();
        return false;
      }
      if (redirected) {
        // Record the surviving binding in the same write as installation.
        auto actual = Encode(*row, request.order);
        return Record(dict, id, &actual);
      }
    } else {
      return false;
    }
    dict.FindDict("pending")->Remove(id);
    return true;
  }
  if (edit.kind == Edit::kRemove) {
    orders->Remove(id);
    const auto& owner = edit.retired_profile;
    return RecordRemoval(
        dict, id,
        TracksRemovals() && !owner.empty() ? host_->Bookmarks(owner) : nullptr,
        owner, edit.retired_folder);
  }
  std::set<std::string> changed;
  if (edit.kind == Edit::kCreate || edit.kind == Edit::kMove ||
      edit.kind == Edit::kSeed)
    changed = Arrange(dict, Ids(snapshot), edit.kind == Edit::kMove ? id : "");
  if (edit.kind != Edit::kSeed)
    changed.insert(id);
  for (const auto& row : snapshot.contents.spaces) {
    const auto& key = row.id.value();
    if (!changed.contains(key))
      continue;
    auto* order = orders->FindString(key);
    if (!order)
      return false;
    auto fields = Encode(row, *order);
    if (!Record(dict, key, &fields))
      return false;
  }
  return true;
}

void SpaceRecorder::Cancel(const std::string& id) {
  requests_.erase(id);
}

void SpaceRecorder::Answer(std::string id, uint64_t request, bool yes) {
  auto it = requests_.find(id);
  if (it == requests_.end() || it->second.number != request)
    return;
  it->second.phase = yes ? Request::kApproved : Request::kDeclined;
  it->second.consent = yes;
  Schedule();
}

void SpaceRecorder::Completed(std::string id, uint64_t request, bool success) {
  auto it = requests_.find(id);
  if (it == requests_.end() || it->second.number != request)
    return;
  auto completed = std::move(it->second);
  Cancel(id);
  if (!success) {
    // Removing the anchor can reject the command before Prepare runs.
    if (completed.before &&
        !std::ranges::contains(Current().contents.spaces, *completed.before,
                               &Seed::id))
      Schedule();
    return;
  }
  if (completed.phase == Request::kClosing) {
    auto snapshot = Current();
    if (!snapshot.contents.spaces.empty()) {
      const auto& first = snapshot.contents.spaces.front().id.value();
      for (const auto& window : completed.windows)
        host_->Select(window, first);
    }
  }
  if (completed.phase == Request::kRebinding ||
      completed.phase == Request::kClosing)
    Schedule();
}

void SpaceRecorder::Apply(const std::string& id, const Fields* fields) {
  const auto current = Current();
  const auto& rows = current.contents.spaces;
  const auto row = std::ranges::find(rows, SpaceId(id), &Seed::id);
  if (row != rows.end() && !host_->Ready(row->profile_key.value()))
    return;
  if (!fields) {
    if (row == rows.end())
      return Finish(id);
    if (rows.size() == 1) {
      auto dict = Metadata().Clone();
      // Only the last space is deliberately offered again.
      dict.FindDict("pending")->Remove(id);
      Cancel(id);
      auto keep = Encode(*row, *dict.FindDict("orders")->FindString(id));
      if (!Record(dict, id, &keep) || !Save(std::move(dict)))
        Fail();
      return;
    }
    auto tabs = host_->Tabs(id);
    if (!tabs)
      return;
    auto it = requests_.find(id);
    if (it != requests_.end() && (it->second.phase == Request::kClosing ||
                                  (*tabs && !it->second.consent)))
      return;
    uint64_t request = NewRequest();
    if (*tabs && it == requests_.end()) {
      requests_[id] = {Request::kAsking, request};
      if (!host_->Ask(row->name, *tabs,
                      base::BindOnce(&SpaceRecorder::Answer, weak_.GetWeakPtr(),
                                     id, request)))
        Cancel(id);
      return;
    }
    requests_[id] = {Request::kClosing, request, {}, {}, *tabs != 0};
    host_->Remove(id, request,
                  base::BindOnce(&SpaceRecorder::Completed, weak_.GetWeakPtr(),
                                 id, request));
    return;
  }

  auto seed = Decode(id, *fields);
  if (!seed || requests_.contains(id))
    return;
  if (!host_->Ready(seed->profile_key.value())) {
    auto target = host_->ReplacementFor(seed->profile_key.value());
    if (!target || !host_->Ready(*target))
      return;
    seed->profile_key = workspace::ProfileKey(*target);
  }
  uint64_t request = NewRequest();
  auto done = base::BindOnce(&SpaceRecorder::Completed, weak_.GetWeakPtr(), id,
                             request);
  if (row != rows.end() && row->profile_key != seed->profile_key) {
    requests_[id] = {Request::kRebinding, request};
    host_->Rebind(id, seed->profile_key.value(), request, std::move(done));
    return;
  }
  // Older senders omit theme and position. A rename from one must leave
  // the local appearance and neighbours intact.
  if (row != rows.end() && !fields->FindDict("theme")) {
    seed->theme_colors = row->theme_colors;
    seed->theme_appearance = row->theme_appearance;
    seed->theme_grain = row->theme_grain;
    seed->theme_translucency = row->theme_translucency;
  }
  const auto* orders = Metadata().FindDict("orders");
  const auto* order = fields->FindString("order");
  std::string position;
  if (order && ValidOrder(*order)) {
    position = *order;
  } else if (row != rows.end()) {
    position = *orders->FindString(id);
  } else {
    auto ids = Ids(current);
    ids.push_back(id);
    auto dict = Metadata().Clone();
    Arrange(dict, ids);
    position = *dict.FindDict("orders")->FindString(id);
  }
  std::optional<SpaceId> before;
  for (const auto& other : rows) {
    const auto& key = other.id.value();
    if (key != id &&
        std::tie(*orders->FindString(key), key) > std::tie(position, id)) {
      before = other.id;
      break;
    }
  }
  requests_[id] = {Request::kInstalling, request, position, {}, false, before};
  // PersistSnapshotNow consumes the request before the coordinator publishes
  // the installed space. Keep the gate through publication.
  host_->Install(
      std::move(*seed), before, request,
      std::move(done).Then(base::BindOnce([](base::ScopedClosureRunner) {},
                                          registry_->BeginSpaceMove())));
}

}  // namespace tangent
