// Copyright 2026 The Tangent Authors
#include "tangent/browser/sync/tab_reporter.h"

#include <algorithm>
#include <cmath>
#include <optional>

#include "base/base64url.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "chrome/browser/lifetime/browser_shutdown.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/tabs/tab_strip_model.h"
#include "components/split_tabs/split_tab_visual_data.h"
#include "components/tabs/public/split_tab_data.h"
#include "content/public/browser/favicon_status.h"
#include "content/public/browser/navigation_controller.h"
#include "content/public/browser/navigation_entry.h"
#include "content/public/browser/web_contents.h"
#include "skia/ext/image_operations.h"
#include "tangent/browser/sync/observed_channel.h"
#include "tangent/browser/tabs/tangent_tab_id.h"
#include "ui/gfx/codec/png_codec.h"

namespace tangent {
namespace {

using Icon = std::pair<gfx::Image, std::string>;

void AddIcon(content::NavigationEntry& entry,
             int count,
             Icon& cached,
             base::DictValue& row) {
  const auto& icon = entry.GetFavicon();
  if (!icon.valid || icon.image.IsEmpty()) {
    cached = {};
    return;
  }
  // Image equality checks shared backing storage. A title or selection
  // change normally reuses every image in the strip.
  if (cached.first == icon.image) {
    row.Set("favicon", cached.second);
    return;
  }
  SkBitmap bitmap = icon.image.AsBitmap();
  if (bitmap.drawsNothing())
    return;
  // Bound the work sent to Rust even for a strip with hundreds of tabs.
  int edge = count > 256 ? 8 : count > 64 ? 16 : 32;
  while (edge >= 8) {
    int size = std::min({edge, bitmap.width(), bitmap.height()});
    auto scaled = skia::ImageOperations::Resize(
        bitmap, skia::ImageOperations::RESIZE_BEST, size, size);
    auto bytes = gfx::PNGCodec::EncodeBGRASkBitmap(scaled, false);
    if (bytes && bytes->size() <= 4096) {
      cached = {icon.image,
                base::Base64UrlEncode(
                    *bytes, base::Base64UrlEncodePolicy::OMIT_PADDING)};
      row.Set("favicon", cached.second);
      return;
    }
    edge /= 2;
  }
}

std::optional<base::DictValue> Page(TabStripModel& strip,
                                    int i,
                                    std::vector<Icon>& icons) {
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
  row.Set("active", i == strip.active_index());
  auto label = TangentTabId::CustomTitle(contents);
  if (!label.empty())
    row.Set("label", base::UTF16ToUTF8(label));
  if (auto* entry = contents->GetController().GetLastCommittedEntry())
    AddIcon(*entry, strip.count(), icons[i], row);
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
  if (phase_ != Phase::kIdle)
    return;
  phase_ = Phase::kPosted;
  base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE, base::BindOnce(&TabReporter::Report, weak_.GetWeakPtr()));
}
void TabReporter::OnTabStripModelChanged(TabStripModel*,
                                         const TabStripModelChange&,
                                         const TabStripSelectionChange&) {
  Changed();
}
void TabReporter::OnTabChangedAt(tabs::TabInterface*, TabChangeType) {
  Changed();
}
void TabReporter::OnSplitTabChanged(const SplitTabChange&) {
  Changed();
}

void TabReporter::Report() {
  phase_ = Phase::kIdle;
  if (browser_shutdown::IsTryingToQuit() ||
      browser_shutdown::HasShutdownStarted() ||
      strip_->profile()->ShutdownStarted())
    return;
  // Count determines the thumbnail size. Never reuse a different budget.
  if (icons_.size() != static_cast<size_t>(strip_->count())) {
    icons_.clear();
    icons_.resize(strip_->count());
  }
  base::ListValue rows;
  for (int i = 0; i < strip_->count();) {
    const auto split = strip_->GetSplitForTab(i);
    if (!split) {
      if (auto page = Page(*strip_, i++, icons_))
        rows.Append(std::move(*page));
      continue;
    }
    base::ListValue members;
    while (i < strip_->count() && strip_->GetSplitForTab(i) == split) {
      if (auto page = Page(*strip_, i++, icons_))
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
