// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_UPDATE_TANGENT_UPDATE_POLICY_H_
#define TANGENT_BROWSER_UPDATE_TANGENT_UPDATE_POLICY_H_

#include <cstdint>
#include <string>
#include <string_view>

// Pure decisions of Tangent's Sparkle 2 updater (docs/releases.md). No AppKit,
// no Sparkle: tangent_updater_mac.mm gathers the facts and applies the answer,
// and these functions are unit-tested by forcing the facts apart.
namespace tangent::updater {

// The only Sparkle release this bridge was reviewed against. The packaging
// script pins the same value (tangent-chromium/packaging/stage-sparkle.py).
inline constexpr char kSparkleVersion[] = "2.11.0";

// Everything the browser knows at launch that decides whether ONE updater may
// exist in this process. Plist values come from the signed outer Info.plist,
// the single authority for feed and key (stamped by packaging).
struct LaunchFacts {
  bool has_process_type = false;  // --type=...: a helper, never the browser.
  bool test_or_dev_launch = false;  // test-type, user-data-dir, tangent dev.
  std::string bundle_id;
  bool framework_present = false;
  std::string framework_version;
  std::string feed_url;        // SUFeedURL
  std::string public_ed_key;   // SUPublicEDKey
  bool verify_before_extraction = false;  // SUVerifyUpdateBeforeExtraction
  bool require_signed_feed = false;       // SURequireSignedFeed
  bool require_feed_bundle_id = false;    // SURequireFeedBundleIdentifier
};

enum class Refusal {
  kNone,
  kNotBrowserProcess,
  kTestOrDevLaunch,
  kDevBundle,
  kNoFramework,
  kWrongFrameworkVersion,
  kNoFeed,
  kInsecureFeed,
  kNoPublicKey,
  kWeakVerificationPolicy,
};

Refusal EvaluateLaunch(const LaunchFacts& facts);
const char* RefusalName(Refusal refusal);

// Mirrors SPUUserUpdateChoice (Sparkle 2: Skip=0, Install=1, Dismiss=2).
enum class Choice { kSkip = 0, kInstall = 1, kDismiss = 2 };
// Mirrors SPUUserUpdateStage (NotDownloaded=0, Downloaded=1, Installing=2).
enum class FoundStage { kNotDownloaded = 0, kDownloaded = 1, kInstalling = 2 };

// An Installing offer is already staged. Keep its live reply for the user.
// Only an explicit download may start downloading or extracting.
enum class FoundAction { kDismiss, kDownload, kOfferRestart };
FoundAction ActionForFoundUpdate(FoundStage stage, bool user_initiated);

// The single state every window's menu projects.
enum class Phase {
  kIdle,
  kChecking,
  kUpToDate,
  kAvailable,     // Found by a scheduled check; not downloading.
  kDownloading,
  kPreparing,
  kReadyOnQuit,   // Staged; installs on normal quit or Restart to Update.
  kRestarting,    // Restart requested; Chromium's quit flow may cancel it.
  kWaitingForQuit,  // Sparkle sent stage 2. The app may delay or cancel quit.
  kQuitRequested,   // A person explicitly requested another quit event.
  kRestartFailed,   // The staged session ended without a successful install.
  kError,
};

// -1 means no trustworthy total yet. Only whole percent changes need a repaint.
int DownloadPercent(uint64_t received, uint64_t expected);
const char* PhaseName(Phase phase);
// Restart to Update is offered only for a staged update.
bool OffersRestart(Phase phase);
bool HasStagedSession(Phase phase);
// Check for Updates is offered unless a check, download or restart is live.
bool OffersCheck(Phase phase, bool sparkle_can_check);


// A queued sidebar or About press names both the displayed build and the specific
// operation. A delayed Download must never turn into a Restart.
bool MatchesNoticeAction(std::string_view phase,
                         std::string_view build,
                         std::string_view expected_build,
                         std::string_view action);
bool InstalledStagedBuild(std::string_view installed, std::string_view staged);

// The install ID names one installed copy, so update checks can be counted
// per copy and not per network address. It is a random version 4 UUID in
// lower case, made once and kept in the app's own preferences. It is derived
// from nothing: not the Mac, not the account, not the profile. It travels only
// in this header on the updater's requests.
inline constexpr char kInstallIdHeader[] = "X-Tangent-Install";
// False for anything that is not such an ID, so a damaged preference is
// replaced and never sent.
bool IsInstallId(std::string_view text);

}  // namespace tangent::updater

#endif  // TANGENT_BROWSER_UPDATE_TANGENT_UPDATE_POLICY_H_
