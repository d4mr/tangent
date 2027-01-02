// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/tab_reporter.h"

#include <algorithm>
#include <cmath>
#include <optional>

#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/power_monitor/power_monitor.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/tabs/tab_change_type.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "components/tabs/public/tab_interface.h"
#include "content/public/browser/web_contents.h"
#include "tangent/browser/sync/observed_channel.h"
#include "tangent/browser/tabs/tangent_tab_id.h"

namespace tangent {
namespace {

// A list that changed again waits up to 5 minutes for its upload anyway.
constexpr base::TimeDelta kInterval = base::Seconds(30);
// A new page's title follows its address, and both belong in the same upload.
constexpr base::TimeDelta kSettle = base::Seconds(2);

// Only what another device shows. A site's icon would be most of the report, and
// that device can get it from the site. Which tab is active changes all the time.
std::optional<base::DictValue> Page(TabStripModel& strip, int i) {
  auto* contents = strip.GetWebContentsAt(i);
  if (!contents || contents->GetBrowserContext() != strip.profile())
    return std::nullopt;
  // A page's pop-up belongs to the page that opened it: elsewhere it has no
  // opener, and a sign-in's address holds values meant for this device.
  if (contents->GetOriginalWindowOpenDisposition() ==
      ui::mojom::WindowOpenDisposition::kNewPopup)
    return std::nullopt;
  const GURL& url = contents->GetLastCommittedURL();
  if (!url.is_valid() || !url.SchemeIsHTTPOrHTTPS() || url.has_username() ||
      url.has_password() || url.spec().size() > 8192)
    return std::nullopt;
  base::DictValue row;
  row.Set("url", url.spec());
  row.Set("title", base::UTF16ToUTF8(contents->GetTitle()));
  auto label = TangentTabId::CustomTitle(contents);
  if (!label.empty())
    row.Set("label", base::UTF16ToUTF8(label));
  return row;
}
}  // namespace

TabReporter::TabReporter(TabStripModel& strip,
                         std::string space,
                         Publish publish)
    : strip_(&strip), space_(std::move(space)), publish_(std::move(publish)) {
  if (space_.empty() || !strip.profile()->IsRegularProfile() ||
      strip.profile()->IsOffTheRecord()) {
    strip_ = nullptr;
    phase_ = Phase::kStopped;
    return;
  }
  strip.AddObserver(this);
  base::PowerMonitor::GetInstance()->AddPowerSuspendObserver(this);
}

bool TabReporter::Submit(const SyncPort& port,
                         base::DictValue report,
                         Publish result) {
  auto data = base::WriteJson(report);
  if (!data)
    return false;
  auto sink = observed::Post(base::BindRepeating(
      [](Publish callback, std::string reply) {
        auto answer = base::JSONReader::ReadDict(reply, base::JSON_PARSE_RFC);
        if (!answer) {
          answer.emplace();
          answer->Set("error", "Invalid open tab response");
        }
        callback.Run(std::move(*answer));
      },
      std::move(result)));
  return observed::tangent_observed_api()->tabs(&port, data->data(),
                                                data->size(), sink);
}

TabReporter::~TabReporter() {
  Stop();
}
void TabReporter::Stop() {
  weak_.InvalidateWeakPtrs();
  base::PowerMonitor::GetInstance()->RemovePowerSuspendObserver(this);
  if (strip_)
    strip_->RemoveObserver(this);
  strip_ = nullptr;
  phase_ = Phase::kStopped;
}
void TabReporter::OnTabStripModelDestroyed(TabStripModel*) {
  strip_ = nullptr;
  Stop();
}
void TabReporter::Loaded() {
  if (phase_ != Phase::kLoading)
    return;
  phase_ = Phase::kIdle;
  Changed();
}
void TabReporter::Changed() {
  if (phase_ == Phase::kLoading || phase_ == Phase::kStopped)
    return;
  settled_ = base::TimeTicks::Now() + kSettle;
  if (phase_ != Phase::kPosted)
    Post(base::TimeDelta());
}
void TabReporter::Retitled() {
  if (phase_ != Phase::kIdle)
    return;
  const auto now = base::TimeTicks::Now();
  Post(now < settled_ ? base::TimeDelta()
                      : std::max(base::TimeDelta(), sent_ + kInterval - now));
}
void TabReporter::Post(base::TimeDelta delay) {
  weak_.InvalidateWeakPtrs();
  phase_ = delay.is_zero() ? Phase::kPosted : Phase::kHeld;
  base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
      FROM_HERE, base::BindOnce(&TabReporter::Report, weak_.GetWeakPtr()),
      delay);
}
TabReporter::Named TabReporter::NameOf(const tabs::TabInterface& tab) {
  auto* contents = tab.GetContents();
  return {contents->GetLastCommittedURL(), TangentTabId::CustomTitle(contents)};
}
void TabReporter::OnTabStripModelChanged(TabStripModel*,
                                         const TabStripModelChange& change,
                                         const TabStripSelectionChange&) {
  if (change.type() != TabStripModelChange::kSelectionOnly)
    Changed();
}
void TabReporter::OnTabChangedAt(tabs::TabInterface* tab, TabChangeType type) {
  const auto it = named_.find(tab->GetHandle().raw_value());
  if (it == named_.end() || it->second != NameOf(*tab))
    Changed();
  else if (type == TabChangeType::kAll)
    Retitled();
}
void TabReporter::OnSplitTabChanged(const SplitTabChange&) {
  Changed();
}
// Quitting closes each strip once, after every page agreed to it. This is the
// last moment that the list is whole, and sync still takes it.
void TabReporter::WillCloseAllTabs(TabStripModel*) {
  if (!browser_shutdown::IsTryingToQuit())
    return;
  if (phase_ == Phase::kHeld || phase_ == Phase::kPosted)
    Send();
  weak_.InvalidateWeakPtrs();
  phase_ = Phase::kStopped;
}
void TabReporter::OnSuspend() {
  if (phase_ == Phase::kHeld)
    Post(base::TimeDelta());
}

void TabReporter::Report() {
  phase_ = Phase::kIdle;
  if (browser_shutdown::HasShutdownStarted() ||
      strip_->profile()->ShutdownStarted())
    return;
  // A page can still cancel this. Otherwise WillCloseAllTabs sends the list.
  if (browser_shutdown::IsTryingToQuit()) {
    Post(kInterval);
    return;
  }
  Send();
}

void TabReporter::Send() {
  sent_ = base::TimeTicks::Now();
  named_.clear();
  for (int i = 0; i < strip_->count(); ++i) {
    const auto* tab = strip_->GetTabAtIndex(i);
    named_.emplace(tab->GetHandle().raw_value(), NameOf(*tab));
  }
  base::ListValue rows;
  for (int i = 0; i < strip_->count();) {
    const auto split = strip_->GetSplitForTab(i);
    if (!split) {
      if (auto page = Page(*strip_, i++))
        rows.Append(std::move(*page));
      continue;
    }
    base::ListValue members;
    while (i < strip_->count() && strip_->GetSplitForTab(i) == split) {
      if (auto page = Page(*strip_, i++))
        members.Append(std::move(*page));
    }
    const auto* data = strip_->GetSplitData(*split);
    if (!data || members.size() < 2 || members.size() > 4) {
      for (auto& member : members)
        rows.Append(std::move(member));
      continue;
    }
    const auto* visual = data->visual_data();
    base::DictValue group;
    group.Set("split",
              visual->split_layout() == split_tabs::SplitTabLayout::kStacked
                  ? "stacked"
                  : "side-by-side");
    if (members.size() == 2)
      group.Set("share", std::clamp(static_cast<int>(std::lround(
                                        10000 * visual->split_ratio())),
                                    1, 9999));
    group.Set("tabs", std::move(members));
    rows.Append(std::move(group));
  }
  base::DictValue report;
  report.Set("profile", strip_->profile()->GetPath().BaseName().value());
  report.Set("space", space_);
  report.Set("tabs", std::move(rows));
  publish_.Run(std::move(report));
}
}  // namespace tangent
