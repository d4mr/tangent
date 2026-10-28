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
  // Picks items by the keys the surface's facts published (device chooser).
  kChoose,
  // Asks the surface's controller to enumerate again (device chooser).
  kRescan,
  // Opens what fixes the state the facts describe (a radio that is off, an OS
  // permission not granted).
  kOpenSettings,
  // Answers with credentials the user typed (HTTP auth). The only action that
  // carries them.
  kSignIn,
};

// What the user typed into an auth card. Never logged, never published.
struct Credentials {
  std::u16string username;
  std::u16string password;
};

// One answer from GPUI. `choices` is non-empty exactly for kChoose and
// `credentials` is set exactly for kSignIn: the wire parser drops anything
// else, and an adapter that accepts kChoose rejects an empty or unknown choice
// itself (hostile input, never a crash).
struct SurfaceAnswer {
  // Implicit: every action but kChoose and kSignIn is a complete answer on
  // its own.
  SurfaceAnswer(SurfaceAction action);  // NOLINT(google-explicit-constructor)
  SurfaceAnswer(SurfaceAction action, std::vector<uint64_t> choices);
  explicit SurfaceAnswer(Credentials credentials);
  SurfaceAnswer(const SurfaceAnswer&);
  SurfaceAnswer& operator=(const SurfaceAnswer&);
  ~SurfaceAnswer();

  SurfaceAction action;
  std::vector<uint64_t> choices;
  std::optional<Credentials> credentials;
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

using SurfaceFacts = std::variant<PermissionPromptFacts,
                                  ExtensionInstallFacts,
                                  DeviceChooserFacts,
                                  HttpAuthFacts>;

// One live surface as the window projection sees it.
struct Surface {
  SurfaceId id;
  SurfaceFacts facts;
};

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
