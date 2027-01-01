// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_download_warning.h"

#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/callback_list.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/no_destructor.h"
#include "base/scoped_observation.h"
#include "base/strings/utf_string_conversions.h"
#include "base/supports_user_data.h"
#include "base/task/sequenced_task_runner.h"
#include "build/build_config.h"
#include "chrome/browser/download/download_commands.h"
#include "chrome/browser/download/download_item_model.h"
#include "chrome/browser/download/download_item_warning_data.h"
#include "chrome/browser/download/download_ui_model.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/download/download_bubble_security_view_info.h"
#include "components/download/content/public/all_download_item_notifier.h"
#include "components/safe_browsing/buildflags.h"
#include "components/download/public/common/download_danger_type.h"
#include "components/download/public/common/download_item.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/download_item_utils.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"
#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)
#include "chrome/browser/safe_browsing/download_protection/download_protection_service.h"
#include "chrome/browser/safe_browsing/download_protection/download_protection_util.h"
#endif
#include "tangent/browser/surfaces/tangent_surface.h"
#include "tangent/browser/surfaces/tangent_surface_audit.h"
#include "tangent/browser/surfaces/tangent_tab_surfaces.h"
#include "tangent/browser/tabs/display_context.h"

namespace tangent::surfaces {

namespace {

// The warnings with no tab to show on.
base::RepeatingClosureList& HomelessWarnings() {
  static base::NoDestructor<base::RepeatingClosureList> warnings;
  return *warnings;
}

// The commands a warning can offer (every one DownloadBubbleSecurityViewInfo
// populates a button with) and the keys they cross the FFI as.
constexpr struct {
  DownloadCommands::Command command;
  uint64_t key;
} kCommandKeys[] = {
    {DownloadCommands::DISCARD, 1},
    {DownloadCommands::KEEP, 2},
    {DownloadCommands::DEEP_SCAN, 3},
    {DownloadCommands::BYPASS_DEEP_SCANNING, 4},
    {DownloadCommands::CANCEL_DEEP_SCAN, 5},
};

std::optional<uint64_t> KeyOf(DownloadCommands::Command command) {
  for (const auto& entry : kCommandKeys) {
    if (entry.command == command) {
      return entry.key;
    }
  }
  return std::nullopt;
}

// Whether `item` waits on the user: held until validated (dangerous or
// insecure, except an insecure download Chromium drops silently), or under
// an asynchronous deep scan the user may end. (An asynchronous local
// decryption also waits, but only the password prompt below starts one,
// and Tangent does not offer it.)
bool WaitsOnUser(const download::DownloadItem& item) {
  const bool insecure =
      item.IsInsecure() &&
      item.GetInsecureDownloadStatus() !=
          download::DownloadItem::InsecureDownloadStatus::SILENT_BLOCK;
  return item.GetState() == download::DownloadItem::IN_PROGRESS &&
         (item.IsDangerous() || insecure ||
          item.GetDangerType() ==
              download::DOWNLOAD_DANGER_TYPE_ASYNC_SCANNING);
}

// Whether the stock warning page asks for a password before `button` runs
// (DownloadBubbleSecurityView::ProcessButtonClick): its DEEP_SCAN button
// decrypts locally, or deep-scans an encrypted archive. Tangent has no
// password field on the card, so such a button is not offered.
bool NeedsPassword(const download::DownloadItem& item,
                   DownloadCommands::Command command) {
  return command == DownloadCommands::DEEP_SCAN &&
         (item.GetDangerType() ==
              download::DOWNLOAD_DANGER_TYPE_PROMPT_FOR_LOCAL_PASSWORD_SCANNING ||
          DownloadItemWarningData::IsTopLevelEncryptedArchive(&item));
}

// The stock bubble's warning page is the surface Chromium's warning telemetry
// knows that this card corresponds to.
constexpr DownloadItemWarningData::WarningSurface kWarningSurface =
    DownloadItemWarningData::WarningSurface::BUBBLE_SUBPAGE;

// Runs `command` on `item` the way the stock warning page does: DEEP_SCAN as
// DownloadBubbleContentsView::ProcessDeepScanPress (never the item's own
// DEEP_SCAN command), everything else as DownloadBubbleUIController::
// ProcessDownloadButtonPress, less its HaTS survey and trust-and-safety
// sentiment prompts. May destroy the item, and with it the caller's warning.
void RunCommand(download::DownloadItem* item,
                DownloadCommands::Command command) {
  using WarningAction = DownloadItemWarningData::WarningAction;
  if (command == DownloadCommands::DEEP_SCAN) {
#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)
    safe_browsing::LogDeepScanEvent(
        item, safe_browsing::DeepScanEvent::kPromptAccepted);
#endif
    DownloadItemWarningData::AddWarningActionEvent(
        item, kWarningSurface, WarningAction::ACCEPT_DEEP_SCAN);
#if BUILDFLAG(SAFE_BROWSING_AVAILABLE)
    // NeedsPassword kept encrypted archives off the card, so this is the
    // stock page's no-password trigger.
    safe_browsing::DownloadProtectionService::UploadForConsumerDeepScanning(
        item, DownloadItemWarningData::DeepScanTrigger::TRIGGER_CONSUMER_PROMPT,
        std::nullopt);
#endif
    return;
  }
  switch (command) {
    case DownloadCommands::KEEP:
      DownloadItemWarningData::AddWarningActionEvent(item, kWarningSurface,
                                                     WarningAction::PROCEED);
      break;
    case DownloadCommands::DISCARD:
      DownloadItemWarningData::AddWarningActionEvent(item, kWarningSurface,
                                                     WarningAction::DISCARD);
      break;
    case DownloadCommands::BYPASS_DEEP_SCANNING:
      DownloadItemWarningData::AddWarningActionEvent(
          item, kWarningSurface, WarningAction::PROCEED_DEEP_SCAN);
      break;
    default:
      break;
  }
  // A model of its own, on the stack: the command may destroy the warning
  // (and any model it held) before ExecuteCommand returns.
  DownloadItemModel model(
      item, std::make_unique<DownloadUIModel::BubbleStatusTextBuilder>());
  DownloadCommands(model.GetWeakPtr()).ExecuteCommand(command);
}

}  // namespace

class DownloadWarning : public SurfaceClient,
                        public DownloadBubbleSecurityViewInfoObserver,
                        public content::WebContentsObserver {
 public:
  explicit DownloadWarning(download::DownloadItem* item) : item_(item) {
    DownloadItemModel model(
        item, std::make_unique<DownloadUIModel::BubbleStatusTextBuilder>());
    info_.InitializeForDownload(model);
    info_observation_.Observe(&info_);
    Host();
  }

  DownloadWarning(const DownloadWarning&) = delete;
  DownloadWarning& operator=(const DownloadWarning&) = delete;

  // SurfaceClient:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    if (answer.action != SurfaceAction::kChoose ||
        answer.choices.size() != 1) {
      return false;
    }
    const std::optional<DownloadCommands::Command> command =
        OfferedCommand(answer.choices[0]);
    if (!command) {
      return false;
    }
    // Nothing of `this` is touched after: the command may destroy it.
    RunCommand(item_, *command);
    return true;
  }

  HeldDownload Describe() const {
    const DownloadWarningFacts facts = BuildFacts();
    HeldDownload held;
    for (const auto& action : facts.actions) {
      held.can_keep |= action.key == KeyOf(DownloadCommands::KEEP);
      held.can_discard |= action.key == KeyOf(DownloadCommands::DISCARD);
    }
    if (held.can_keep || held.can_discard) {
      held.reason = facts.summary;
    }
    return held;
  }

  // DownloadBubbleSecurityViewInfoObserver: the verdict changed (a scan
  // finished, Safe Browsing answered).
  void OnInfoChanged() override { Publish(); }

  // content::WebContentsObserver: the card's tab is closing while the
  // download still waits. Find it a new home once the tab is gone: until
  // then the closing tab still resolves as the download's and as displayed.
  void WebContentsDestroyed() override {
    surface_ = ScopedSurface();
    host_ = nullptr;
    Observe(nullptr);
    HostSoon();
  }

 private:
  // Never at once: the callers are inside a tab's teardown or a window's
  // projection, and a new card makes every window project again.
  void HostSoon() {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&DownloadWarning::Host, weak_factory_.GetWeakPtr()));
  }

  DownloadWarningFacts BuildFacts() const {
    DownloadWarningFacts facts;
    facts.file_name = base::UTF16ToUTF8(info_.title_text());
    facts.summary = base::UTF16ToUTF8(info_.warning_summary());
    facts.detail = base::UTF16ToUTF8(info_.warning_secondary_text());
    for (const DownloadBubbleSecurityViewInfo::SubpageButton* button :
         Buttons()) {
      if (NeedsPassword(*item_, button->command)) {
        continue;
      }
      const std::optional<uint64_t> key = KeyOf(button->command);
      if (!key) {
        // A command this adapter does not know: never offered rather than
        // run blind. Loud, because the card is then missing a choice.
        LOG(ERROR) << "download warning drops an unknown command "
                   << button->command;
        continue;
      }
      facts.actions.push_back({*key, base::UTF16ToUTF8(button->label),
                               button->is_prominent});
    }
    return facts;
  }

  std::vector<const DownloadBubbleSecurityViewInfo::SubpageButton*> Buttons()
      const {
    std::vector<const DownloadBubbleSecurityViewInfo::SubpageButton*> buttons;
    if (info_.has_primary_button()) {
      buttons.push_back(&info_.primary_button());
    }
    if (info_.has_secondary_button()) {
      buttons.push_back(&info_.secondary_button());
    }
    return buttons;
  }

  // The command behind `key`, only if a button offers it right now.
  std::optional<DownloadCommands::Command> OfferedCommand(uint64_t key) const {
    for (const DownloadBubbleSecurityViewInfo::SubpageButton* button :
         Buttons()) {
      if (KeyOf(button->command) == key &&
          !NeedsPassword(*item_, button->command)) {
        return button->command;
      }
    }
    return std::nullopt;
  }

  // Registers the card on the tab that started the download or, when that
  // tab is gone, on the tab shown by the profile's most recently focused
  // window (DisplayContextRegistry, the seam for profile-scoped services).
  // No such tab: no card yet, and the download stays held (Chromium discards
  // it at shutdown). That is a moment, not an answer: a link that opens a tab
  // only to download closes it at once, and while the window goes back to the
  // page no tab is shown. So it looks again whenever a window's tabs change.
  void Host() {
    if (host_) {
      return;
    }
    content::WebContents* host =
        content::DownloadItemUtils::GetOriginalWebContents(item_);
    if (!host) {
      Profile* profile = Profile::FromBrowserContext(
          content::DownloadItemUtils::GetBrowserContext(item_));
      for (const DisplayContext& context :
           DisplayContextRegistry::GetInstance()->AllByFocusRecency()) {
        if (context.profile == profile && context.contents) {
          host = context.contents;
          break;
        }
      }
    }
    if (!host) {
      if (!homeless_) {
        LOG(WARNING) << "download warning waits for a tab to show on";
        homeless_ = HomelessWarnings().Add(base::BindRepeating(
            &DownloadWarning::HostSoon, base::Unretained(this)));
      }
      return;
    }
    homeless_ = {};
    Observe(host);
    host_ = host;
    Publish();
  }

  // Brings the card in line with the verdict. A warning with no button the
  // card can offer (an enterprise review, which stock shows in a dialog of
  // its own; a scan that needs a password) is no card: an unanswerable card
  // would hold the download with no way out. It is reported to the surface
  // audit instead, once, so the gap is loud.
  void Publish() {
    if (!host_) {
      return;
    }
    DownloadWarningFacts facts = BuildFacts();
    if (facts.actions.empty()) {
      surface_ = ScopedSurface();
      if (!reported_unanswerable_) {
        reported_unanswerable_ = true;
        SurfaceAudit::ReportUnowned("DownloadWarningWithoutAnswer");
      }
      return;
    }
    if (surface_.is_registered()) {
      surface_.Update(std::move(facts));
      return;
    }
    surface_ = TangentTabSurfaces::Register(host_, this, std::move(facts));
    if (!logged_shown_) {
      logged_shown_ = true;
      DownloadItemWarningData::AddWarningActionEvent(
          item_, kWarningSurface,
          DownloadItemWarningData::WarningAction::SHOWN);
    }
  }

  const raw_ptr<download::DownloadItem> item_;
  // The tab the card belongs on, while it is alive (cleared in
  // WebContentsDestroyed, before it dies).
  raw_ptr<content::WebContents> host_ = nullptr;
  // Set while there is no such tab.
  base::CallbackListSubscription homeless_;
  bool logged_shown_ = false;
  bool reported_unanswerable_ = false;
  DownloadBubbleSecurityViewInfo info_;
  base::ScopedObservation<DownloadBubbleSecurityViewInfo,
                          DownloadBubbleSecurityViewInfoObserver>
      info_observation_{this};
  ScopedSurface surface_;
  base::WeakPtrFactory<DownloadWarning> weak_factory_{this};
};

DownloadWarnings::DownloadWarnings() = default;
DownloadWarnings::~DownloadWarnings() = default;

void DownloadWarnings::Sync(download::DownloadItem* item) {
  const bool waits = WaitsOnUser(*item);
  const auto it = warnings_.find(item);
  if (waits && it == warnings_.end()) {
    warnings_.emplace(item, std::make_unique<DownloadWarning>(item));
  } else if (!waits && it != warnings_.end()) {
    warnings_.erase(it);
  }
}

void DownloadWarnings::Forget(download::DownloadItem* item) {
  warnings_.erase(item);
}

void DownloadWarnings::Clear() {
  warnings_.clear();
}

HeldDownload DownloadWarnings::Describe(
    const download::DownloadItem* item) const {
  const auto it = warnings_.find(item);
  return it == warnings_.end() ? HeldDownload() : it->second->Describe();
}

bool DownloadWarnings::Answer(const download::DownloadItem* item, bool keep) {
  const auto it = warnings_.find(item);
  // The warning checks that it offers the answer, as it does for its card.
  return it != warnings_.end() &&
         it->second->OnSurfaceAction(SurfaceAnswer(
             SurfaceAction::kChoose,
             {*KeyOf(keep ? DownloadCommands::KEEP
                          : DownloadCommands::DISCARD)}));
}

namespace {

// The per-profile glue: every download notification of one manager drives
// that profile's DownloadWarnings. BrowserContext user data, so it lives with
// the profile; the notifier stops at ManagerGoingDown, before items die.
class DownloadWarningWatcher : public base::SupportsUserData::Data,
                               public download::AllDownloadItemNotifier::Observer {
 public:
  explicit DownloadWarningWatcher(content::DownloadManager* manager)
      : notifier_(manager, this) {}

  static const void* UserDataKey() {
    static const char kKey = 0;
    return &kKey;
  }

  DownloadWarnings& warnings() { return warnings_; }

  // download::AllDownloadItemNotifier::Observer:
  void OnDownloadCreated(content::DownloadManager*,
                         download::DownloadItem* item) override {
    warnings_.Sync(item);
  }
  void OnDownloadUpdated(content::DownloadManager*,
                         download::DownloadItem* item) override {
    warnings_.Sync(item);
  }
  void OnDownloadRemoved(content::DownloadManager*,
                         download::DownloadItem* item) override {
    warnings_.Forget(item);
  }
  void OnDownloadDestroyed(content::DownloadManager*,
                           download::DownloadItem* item) override {
    warnings_.Forget(item);
  }
  void OnManagerGoingDown(content::DownloadManager*) override {
    warnings_.Clear();
  }

 private:
  DownloadWarnings warnings_;
  // After `warnings_`, so it stops notifying before they are destroyed.
  download::AllDownloadItemNotifier notifier_;
};

DownloadWarnings* WarningsFor(download::DownloadItem* item) {
  content::BrowserContext* context =
      content::DownloadItemUtils::GetBrowserContext(item);
  auto* watcher = context ? static_cast<DownloadWarningWatcher*>(
                                context->GetUserData(
                                    DownloadWarningWatcher::UserDataKey()))
                          : nullptr;
  return watcher ? &watcher->warnings() : nullptr;
}

}  // namespace

HeldDownload HeldDownloadFor(download::DownloadItem* item) {
  const DownloadWarnings* warnings = WarningsFor(item);
  return warnings ? warnings->Describe(item) : HeldDownload();
}

bool AnswerHeldDownload(download::DownloadItem* item, bool keep) {
  DownloadWarnings* warnings = WarningsFor(item);
  return warnings && warnings->Answer(item, keep);
}

void HostHomelessDownloadWarnings() {
  HomelessWarnings().Notify();
}

void WatchDownloadWarnings(content::DownloadManager* manager) {
  content::BrowserContext* context = manager->GetBrowserContext();
  // A context has one DownloadManager for its life, so a watcher already
  // here (a second DownloadCoreServiceImpl, as tests build) watches it.
  if (context->GetUserData(DownloadWarningWatcher::UserDataKey())) {
    return;
  }
  context->SetUserData(DownloadWarningWatcher::UserDataKey(),
                       std::make_unique<DownloadWarningWatcher>(manager));
}

}  // namespace tangent::surfaces
