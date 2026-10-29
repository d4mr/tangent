// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_H_

#include <cstdint>
#include <optional>
#include <string>
#include <variant>
#include <vector>

#include "base/types/strong_alias.h"

namespace tangent::surfaces {

// Process-unique, never reused. Minted only by TangentTabSurfaces.
using SurfaceId = base::StrongAlias<class SurfaceIdTag, uint64_t>;

// The closed set of answers GPUI may send for any surface. Each surface kind
// accepts a subset; an action outside it is rejected by the adapter.
// Values cross the FFI as their wire names (see SurfaceActionFromWire).
enum class SurfaceAction {
  kAllow,
  kAllowOnce,
  kDeny,
  kDismiss,
  // Picks items by the keys the surface's facts published (device chooser,
  // a saved credential, a download warning's or password prompt's button).
  kChoose,
  // Asks the surface's controller to enumerate again (device chooser).
  kRescan,
  // Opens what fixes the state the facts describe (a radio that is off, an OS
  // permission not granted).
  kOpenSettings,
  // Answers with credentials the user typed (HTTP auth). The only action that
  // carries them.
  kSignIn,
  // Follows the link the surface's facts name (an infobar's or a sad tab's
  // "Learn more").
  kFollowLink,
  // The user changed the find text (find in page). The only action that
  // carries text.
  kFind,
  // Moves to the next / previous match of the current find text.
  kFindNext,
  kFindPrevious,
  // Opens a closed chip into its bubble; closes the open bubble (its
  // selection commits); the bubble's Done (its own action, then the
  // close).
  kOpen,
  kClose,
  kDone,
};

// What the user typed into an auth card. Never logged, never published.
struct Credentials {
  std::u16string username;
  std::u16string password;
};

// What the user typed into a find card. Its own type, not a bare string, so
// it can never be mistaken for a choice list.
struct FindQuery {
  std::u16string text;
};

// One answer from GPUI. `choices` is non-empty exactly for kChoose,
// `credentials` is set exactly for kSignIn and `query` exactly for kFind: the
// wire parser drops anything else, and an adapter that accepts kChoose rejects
// an empty or unknown choice itself (hostile input, never a crash).
struct SurfaceAnswer {
  // Implicit: every action but kChoose, kSignIn and kFind is a complete answer
  // on its own.
  SurfaceAnswer(SurfaceAction action);  // NOLINT(google-explicit-constructor)
  SurfaceAnswer(SurfaceAction action, std::vector<uint64_t> choices);
  explicit SurfaceAnswer(Credentials credentials);
  explicit SurfaceAnswer(FindQuery query);
  SurfaceAnswer(const SurfaceAnswer&);
  SurfaceAnswer& operator=(const SurfaceAnswer&);
  ~SurfaceAnswer();

  SurfaceAction action;
  std::vector<uint64_t> choices;
  std::optional<Credentials> credentials;
  std::optional<FindQuery> query;
};

// The permission a prompt asks for, as a fact. Rust derives copy and icons
// from it. Mirrors the subset of permissions::RequestType Tangent presents;
// anything else arrives as kOther with Chromium's own text fragment.
enum class PermissionKind : uint32_t {
  kOther = 0,
  kCamera,
  kMicrophone,
  kCameraPanTiltZoom,
  kGeolocation,
  kNotifications,
  kClipboard,
  kMidiSysex,
  kStorageAccess,
  kWindowManagement,
  kLocalFonts,
  kIdleDetection,
  kMultipleDownloads,
  kProtocolHandler,
  kLocalNetwork,
  kKeyboardLock,
  kPointerLock,
  kVr,
  kAr,
  kHandTracking,
  kFileSystemAccess,
  kSensors,
  kWebAppInstallation,
  kCapturedSurfaceControl,
  kIdentityProvider,
  // Append only: the values cross the FFI; Rust mirrors the order in
  // PermissionKind::WIRE_ORDER (tests/surface_kinds.rs proves it).
};

struct PermissionRequestFacts {
  PermissionKind kind = PermissionKind::kOther;
  // Chromium's own localized phrase for the request, as the stock bubble
  // shows it under "<origin> wants to" (GetMessageTextFragment, defined for
  // every request type; GetPermissionNameTextFragment is NOTREACHED outside
  // camera/mic/location). Used by Rust only for kOther.
  std::string chromium_name;
};

// Facts of one permission prompt (one PermissionRequestManager batch).
struct PermissionPromptFacts {
  // The requesting origin, already security-formatted by Chromium
  // (url_formatter, scheme elided only where safe, IDN spoof-checked). Shown
  // verbatim; never re-derived in Rust.
  std::string origin;
  // Non-empty only when the request is embedded in a different top-level
  // origin (the two-origin prompt).
  std::string embedding_origin;
  std::vector<PermissionRequestFacts> requests;
  // Whether every request supports a temporary grant ("Allow this time").
  bool allow_once_available = false;
  // Chromium chose its quiet UI (abusive-origin or crowd-deny heuristics).
  bool quiet = false;
};

// Facts of one extension install / re-enable / permissions-increase prompt.
// The strings are Chromium's own: it alone computes the permission messages
// and the per-prompt-type title and button labels.
struct ExtensionInstallFacts {
  ExtensionInstallFacts();
  ExtensionInstallFacts(const ExtensionInstallFacts&);
  ExtensionInstallFacts& operator=(const ExtensionInstallFacts&);
  ExtensionInstallFacts(ExtensionInstallFacts&&);
  ExtensionInstallFacts& operator=(ExtensionInstallFacts&&);
  ~ExtensionInstallFacts();

  std::string extension_name;
  std::string title;
  struct Permission {
    std::string message;
    // Chromium's detail lines under the message (e.g. the listed hosts).
    std::vector<std::string> details;
  };
  std::vector<Permission> permissions;
  // Empty when the prompt offers no accept (Chromium shows only "Close").
  std::string accept_label;
  std::string abort_label;
  std::vector<uint8_t> icon_png;
};

// Facts of one WebUSB / Web Bluetooth / WebHID / Web Serial chooser. The
// strings are Chromium's; the title already embeds the security-formatted
// requesting origin (CreateExtensionAwareChooserTitle).
struct DeviceChooserFacts {
  DeviceChooserFacts();
  DeviceChooserFacts(const DeviceChooserFacts&);
  DeviceChooserFacts& operator=(const DeviceChooserFacts&);
  DeviceChooserFacts(DeviceChooserFacts&&);
  DeviceChooserFacts& operator=(DeviceChooserFacts&&);
  ~DeviceChooserFacts();

  struct Option {
    // Stable while the option is listed and never reused by this chooser, so
    // a choice made against a list that changed since is rejected rather
    // than landing on whatever now sits at that index.
    uint64_t key = 0;
    std::string label;
    bool connected = false;
    bool paired = false;
    // 0..4 bars, or -1 for choosers that show no signal.
    int signal_level = -1;
  };
  enum class Adapter { kReady, kOff, kUnauthorized };

  std::string title;
  std::vector<Option> options;
  std::string no_options_text;
  std::string ok_label;
  std::string cancel_label;
  bool multiple = false;
  // False for a list that only informs (TableViewAlwaysDisabled).
  bool choosable = true;
  // OK needs no choice (BothButtonsAlwaysEnabled: the scanning prompt).
  bool ok_without_choice = false;
  bool rescan_available = false;
  // Enumeration still running. Display only: never gates a choice.
  bool searching = true;
  Adapter adapter = Adapter::kReady;
  // When the adapter is not ready: Chromium's sentence, and the label of the
  // action that fixes it (kOpenSettings). Empty when Chromium has none.
  std::string adapter_message;
  std::string adapter_link_label;
};

// Facts of one HTTP auth challenge (server or proxy). Rust writes the copy;
// these are only what Chromium alone can know.
struct HttpAuthFacts {
  HttpAuthFacts();
  HttpAuthFacts(const HttpAuthFacts&);
  HttpAuthFacts& operator=(const HttpAuthFacts&);
  HttpAuthFacts(HttpAuthFacts&&);
  HttpAuthFacts& operator=(HttpAuthFacts&&);
  ~HttpAuthFacts();

  // The challenger, security-formatted by Chromium (url_formatter): the
  // server's origin, or the proxy with its scheme shown. Shown verbatim.
  std::string origin;
  bool proxy = false;
  // Chromium judged the challenger not potentially trustworthy (credentials
  // would travel in the clear): the stock dialog's "not private" line.
  bool not_private = false;
  // The password manager's saved credential for this realm, by username
  // only: the password stays in the adapter. Choosing `saved_key`
  // (SurfaceAction::kChoose) signs in with it. 0 / empty when none.
  uint64_t saved_key = 0;
  std::string saved_username;
};

// Facts of one download held for the user's decision: dangerous, suspicious
// or insecure. The strings are Chromium's own (DownloadBubbleSecurityViewInfo,
// the stock bubble's warning page): it alone knows the verdict and words it.
struct DownloadWarningFacts {
  DownloadWarningFacts();
  DownloadWarningFacts(const DownloadWarningFacts&);
  DownloadWarningFacts& operator=(const DownloadWarningFacts&);
  DownloadWarningFacts(DownloadWarningFacts&&);
  DownloadWarningFacts& operator=(DownloadWarningFacts&&);
  ~DownloadWarningFacts();

  struct Action {
    // Names one Chromium download command; stable for the warning's life, so
    // a choice made against buttons that changed since is rejected.
    uint64_t key = 0;
    std::string label;
    bool prominent = false;
  };

  std::string file_name;
  // The verdict sentence, and Chromium's optional second line.
  std::string summary;
  std::string detail;
  // Chromium's buttons in its order (primary first). Choosing one's key
  // (SurfaceAction::kChoose) runs that command.
  std::vector<Action> actions;
  // A deep scan is running. Display only.
  bool scanning = false;
};

// Facts of one confirm infobar (ConfirmInfoBarDelegate): Chromium's message,
// its optional link, and the buttons it offers, by Chromium's labels. An empty
// label means that button is not offered.
struct InfoBarFacts {
  InfoBarFacts();
  InfoBarFacts(const InfoBarFacts&);
  InfoBarFacts& operator=(const InfoBarFacts&);
  InfoBarFacts(InfoBarFacts&&);
  InfoBarFacts& operator=(InfoBarFacts&&);
  ~InfoBarFacts();

  std::string title;
  std::string message;
  // SurfaceAction::kFollowLink.
  std::string link_text;
  // SurfaceAction::kAllow.
  std::string ok_label;
  // SurfaceAction::kDeny.
  std::string cancel_label;
  // SurfaceAction::kDismiss.
  bool closeable = true;
};

// Facts of a tab's find-in-page session, as Chromium's FindBarController
// drives its FindBar. The controller and FindTabHelper keep every decision
// (prepopulation, the global find pasteboard, when the session ends); these
// are what the stock find bar would show.
struct FindFacts {
  FindFacts();
  FindFacts(const FindFacts&);
  FindFacts& operator=(const FindFacts&);
  FindFacts(FindFacts&&);
  FindFacts& operator=(FindFacts&&);
  ~FindFacts();

  // The find text as Chromium last set it. While the card is open the field
  // is the user's own: Rust adopts `text` when the surface appears and then
  // only when `text_serial` changes,
  // which happens only when Chromium replaces the text (the selection, the
  // global find pasteboard, a result for other text), never by echoing what
  // the user typed (kFind).
  std::string text;
  uint64_t text_serial = 0;
  // How many times Chromium has asked the find field to take focus and
  // select its text since this surface appeared: only on a user's command
  // (Cmd+F, Cmd+G, Cmd+E); a page cannot open the find bar. Rust focuses the
  // field when it rises, including from 0 on a new surface.
  uint64_t focus_serial = 0;
  // Chromium's result for the find text, when it has one to show (the stock
  // bar's "3/12"); -1 otherwise. The active ordinal is 1-based, 0 when no
  // match is active.
  int match_count = -1;
  int active_ordinal = -1;
  // The result is final (the scoping finished), so 0 matches means none.
  bool final_update = false;
};

// Facts of one pending password save or update (the password manager's
// SaveUpdateBubbleController, as the stock bubble shows it). The password
// never crosses: GPUI shows that there is one, not what it is.
struct PasswordSaveFacts {
  PasswordSaveFacts();
  PasswordSaveFacts(const PasswordSaveFacts&);
  PasswordSaveFacts& operator=(const PasswordSaveFacts&);
  PasswordSaveFacts(PasswordSaveFacts&&);
  PasswordSaveFacts& operator=(PasswordSaveFacts&&);
  ~PasswordSaveFacts();

  struct Action {
    // Names one of the stock bubble's answers (save, never, not now, ...);
    // stable for the card's life.
    uint64_t key = 0;
    std::string label;
    bool prominent = false;
  };

  // Chromium's title ("Save password?" / "Update password?").
  std::string title;
  // The site the password is for, security-formatted by Chromium.
  std::string origin;
  // The username that would be saved; empty when the form had none.
  std::string username;
  // For a federated credential, the identity provider, security-formatted;
  // empty otherwise (there is then a password, never published).
  std::string federation;
  // Chromium's buttons in its order (primary first). Choosing one's key
  // (SurfaceAction::kChoose) runs what the stock button runs.
  std::vector<Action> actions;
};

// Facts of a tab whose renderer is gone (Chromium's SadTab, as the stock
// SadTabView shows it). Every word is Chromium's, chosen for this crash.
struct SadTabFacts {
  SadTabFacts();
  SadTabFacts(const SadTabFacts&);
  SadTabFacts& operator=(const SadTabFacts&);
  SadTabFacts(SadTabFacts&&);
  SadTabFacts& operator=(SadTabFacts&&);
  ~SadTabFacts();

  std::string title;
  std::string message;
  // Chromium's advice for a repeated crash, one line each; empty otherwise.
  std::vector<std::string> sub_messages;
  // Chromium's "Error code: ..." line.
  std::string error_code;
  // SurfaceAction::kAllow (reload).
  std::string button_label;
  // SurfaceAction::kFollowLink (Chromium's help page, in the tab).
  std::string link_text;
};

// Facts of a content-setting chip the location bar would show (blocked
// pop-ups): Chromium's image model's words for the chip and, while the chip
// is open, the bubble model's contents behind it. Every word is Chromium's.
struct ContentChipFacts {
  ContentChipFacts();
  ContentChipFacts(const ContentChipFacts&);
  ContentChipFacts& operator=(const ContentChipFacts&);
  ContentChipFacts(ContentChipFacts&&);
  ContentChipFacts& operator=(ContentChipFacts&&);
  ~ContentChipFacts();

  struct Entry {
    // SurfaceAction::kChoose runs the stock bubble's click on this entry
    // (opens that blocked pop-up).
    uint64_t key = 0;
    std::string title;
  };

  // The chip shows something blocked (not merely in use).
  bool blocked = false;
  // The chip's words (its tooltip).
  std::string tooltip;
  // The bubble exists: the user opened the chip (SurfaceAction::kOpen) or
  // Chromium auto-opened it. Everything below is "" / empty / false while
  // it is closed.
  bool open = false;
  // The bubble's title and message ("" when none).
  std::string title;
  std::string message;
  std::vector<Entry> entries;
  // The bubble's radio; empty labels when it has none. kAllow / kDeny
  // select one; the selection commits when the bubble closes. `allowed`:
  // the allow choice is the one in force; `allow_selected`: it is the one
  // selected. Not `modifiable` (policy): neither is accepted.
  std::string allow_label;
  std::string block_label;
  bool allowed = false;
  bool allow_selected = false;
  bool modifiable = false;
  // SurfaceAction::kOpenSettings; "" when not offered.
  std::string manage_label;
  // SurfaceAction::kDone; "" when the bubble has no Done button.
  std::string done_label;
};

using SurfaceFacts = std::variant<PermissionPromptFacts,
                                  ExtensionInstallFacts,
                                  DeviceChooserFacts,
                                  HttpAuthFacts,
                                  DownloadWarningFacts,
                                  InfoBarFacts,
                                  FindFacts,
                                  PasswordSaveFacts,
                                  SadTabFacts,
                                  ContentChipFacts>;

// One live surface as the window projection sees it.
struct Surface {
  SurfaceId id;
  SurfaceFacts facts;
};

// Whether a window can show a surface of this kind over an attached Peek. The
// Peek's page is a native layer above the window's whole overlay, so only what
// the Peek card's own chrome holds can show there: its find bar
// (docs/surfaces.md, "Peek pages"). The window projection and the audit both
// ask this one question.
bool RendersOverPeek(const SurfaceFacts& facts);

// Implemented by adapters. Lifetime: the client owns the ScopedSurface that
// registered it, so the registry never holds a client that has been
// destroyed.
class SurfaceClient {
 public:
  // Returns false when this surface kind does not accept `answer` (an action
  // outside its subset, or a choice it cannot honor).
  virtual bool OnSurfaceAction(const SurfaceAnswer& answer) = 0;

 protected:
  virtual ~SurfaceClient() = default;
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_SURFACE_H_
