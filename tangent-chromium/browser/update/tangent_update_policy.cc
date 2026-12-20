// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/update/tangent_update_policy.h"

#include <string_view>

namespace tangent::updater {

namespace {

bool EndsWith(std::string_view text, std::string_view suffix) {
  return text.size() >= suffix.size() &&
         text.substr(text.size() - suffix.size()) == suffix;
}

}  // namespace

Refusal EvaluateLaunch(const LaunchFacts& facts) {
  // Order matters: a helper or dev launch is refused before any bundle fact is
  // consulted, so neither can reach dlopen even in a fully configured bundle.
  if (facts.has_process_type) {
    return Refusal::kNotBrowserProcess;
  }
  if (facts.test_or_dev_launch) {
    return Refusal::kTestOrDevLaunch;
  }
  if (facts.bundle_id.empty() || EndsWith(facts.bundle_id, ".dev")) {
    return Refusal::kDevBundle;
  }
  if (!facts.framework_present) {
    return Refusal::kNoFramework;
  }
  if (facts.framework_version != kSparkleVersion) {
    return Refusal::kWrongFrameworkVersion;
  }
  if (facts.feed_url.empty()) {
    return Refusal::kNoFeed;
  }
  const bool nightly = facts.bundle_id == "place.tangent.browser.nightly" &&
      facts.feed_url == "https://updates.tangent.place/macos/nightly/arm64/appcast.xml";
  const bool stable = facts.bundle_id == "place.tangent.browser" &&
      facts.feed_url == "https://updates.tangent.place/macos/stable/arm64/appcast.xml";
  if (!nightly && !stable) {
    return Refusal::kInsecureFeed;
  }
  if (facts.public_ed_key.empty()) {
    return Refusal::kNoPublicKey;
  }
  if (!facts.verify_before_extraction || !facts.require_signed_feed ||
      !facts.require_feed_bundle_id) {
    return Refusal::kWeakVerificationPolicy;
  }
  return Refusal::kNone;
}

const char* RefusalName(Refusal refusal) {
  switch (refusal) {
    case Refusal::kNone:
      return "none";
    case Refusal::kNotBrowserProcess:
      return "not-browser-process";
    case Refusal::kTestOrDevLaunch:
      return "test-or-dev-launch";
    case Refusal::kDevBundle:
      return "dev-bundle";
    case Refusal::kNoFramework:
      return "no-framework";
    case Refusal::kWrongFrameworkVersion:
      return "wrong-framework-version";
    case Refusal::kNoFeed:
      return "no-feed";
    case Refusal::kInsecureFeed:
      return "insecure-feed";
    case Refusal::kNoPublicKey:
      return "no-public-key";
    case Refusal::kWeakVerificationPolicy:
      return "weak-verification-policy";
  }
  return "unknown";
}

FoundAction ActionForFoundUpdate(FoundStage stage, bool user_initiated) {
  switch (stage) {
    case FoundStage::kNotDownloaded:
    case FoundStage::kDownloaded:
      return user_initiated ? FoundAction::kDownload : FoundAction::kDismiss;
    case FoundStage::kInstalling:
      return FoundAction::kOfferRestart;
  }
  return FoundAction::kDismiss;
}

int DownloadPercent(uint64_t received, uint64_t expected) {
  if (!expected) {
    return -1;
  }
  if (received >= expected) {
    return 100;
  }
  return static_cast<int>(100.0 * received / expected);
}

const char* PhaseName(Phase phase) {
  switch (phase) {
    case Phase::kIdle:
      return "idle";
    case Phase::kChecking:
      return "checking";
    case Phase::kUpToDate:
      return "up-to-date";
    case Phase::kAvailable:
      return "available";
    case Phase::kDownloading:
      return "downloading";
    case Phase::kPreparing:
      return "preparing";
    case Phase::kReadyOnQuit:
      return "ready-on-quit";
    case Phase::kRestarting:
      return "restarting";
    case Phase::kWaitingForQuit:
      return "waiting-for-quit";
    case Phase::kQuitRequested:
      return "quit-requested";
    case Phase::kRestartFailed:
      return "restart-failed";
    case Phase::kError:
      return "error";
  }
  return "unknown";
}

bool OffersRestart(Phase phase) {
  return phase == Phase::kReadyOnQuit;
}

bool HasStagedSession(Phase phase) {
  return OffersRestart(phase) || phase == Phase::kRestarting ||
         phase == Phase::kWaitingForQuit || phase == Phase::kQuitRequested;
}

bool OffersCheck(Phase phase, bool sparkle_can_check) {
  if (!sparkle_can_check) {
    return false;
  }
  switch (phase) {
    case Phase::kChecking:
    case Phase::kDownloading:
    case Phase::kRestarting:
    case Phase::kPreparing:
    case Phase::kReadyOnQuit:
    case Phase::kWaitingForQuit:
    case Phase::kQuitRequested:
      return false;
    case Phase::kRestartFailed:
    case Phase::kIdle:
    case Phase::kAvailable:
    case Phase::kUpToDate:
    case Phase::kError:
      return true;
  }
  return false;
}


bool MatchesNoticeAction(std::string_view phase,
                         std::string_view build,
                         std::string_view expected_build,
                         std::string_view action) {
  // An idle check has no target build. Never let one queued from About
  // become a download or restart after the updater changes state.
  if (action == "check") {
    return build == expected_build &&
           (phase == "idle" || phase == "up-to-date" || phase == "error" ||
            phase == "restart-failed" || phase == "installed");
  }
  if (build.empty() || build != expected_build) {
    return false;
  }
  if (phase == "waiting-for-quit") {
    return action == "retry-quit" || action == "dismiss";
  }
  if (phase == "downloading" || phase == "preparing" ||
      phase == "restarting" || phase == "quit-requested" ||
      phase == "restart-failed") {
    return action == "dismiss";
  }
  if (phase == "installed") {
    return action == "acknowledge";
  }
  if (action == "enable-downloads" || action == "disable-downloads") {
    return phase == PhaseName(Phase::kAvailable) ||
           phase == PhaseName(Phase::kReadyOnQuit);
  }
  return (phase == PhaseName(Phase::kAvailable) &&
          (action == "download" || action == "dismiss")) ||
         (phase == PhaseName(Phase::kReadyOnQuit) &&
          (action == "restart" || action == "dismiss"));
}

bool InstalledStagedBuild(std::string_view installed, std::string_view staged) {
  return !staged.empty() && installed == staged;
}

bool IsInstallId(std::string_view text) {
  // xxxxxxxx-xxxx-4xxx-[89ab]xxx-xxxxxxxxxxxx
  if (text.size() != 36) {
    return false;
  }
  for (size_t i = 0; i < text.size(); ++i) {
    const char c = text[i];
    if (i == 8 || i == 13 || i == 18 || i == 23) {
      if (c != '-') {
        return false;
      }
    } else if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) {
      return false;
    }
  }
  return text[14] == '4' && (text[19] == '8' || text[19] == '9' ||
                             text[19] == 'a' || text[19] == 'b');
}

}  // namespace tangent::updater
