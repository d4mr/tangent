// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface.h"

#include <utility>

namespace tangent::surfaces {

SurfaceAnswer::SurfaceAnswer(SurfaceAction action) : action(action) {}
SurfaceAnswer::SurfaceAnswer(SurfaceAction action,
                             std::vector<uint64_t> choices)
    : action(action), choices(std::move(choices)) {}
SurfaceAnswer::SurfaceAnswer(Credentials credentials)
    : action(SurfaceAction::kSignIn), credentials(std::move(credentials)) {}
SurfaceAnswer::SurfaceAnswer(FindQuery query)
    : action(SurfaceAction::kFind), query(std::move(query)) {}
SurfaceAnswer::SurfaceAnswer(const SurfaceAnswer&) = default;
SurfaceAnswer& SurfaceAnswer::operator=(const SurfaceAnswer&) = default;
SurfaceAnswer::~SurfaceAnswer() = default;

ExtensionInstallFacts::ExtensionInstallFacts() = default;
ExtensionInstallFacts::ExtensionInstallFacts(const ExtensionInstallFacts&) =
    default;
ExtensionInstallFacts& ExtensionInstallFacts::operator=(
    const ExtensionInstallFacts&) = default;
ExtensionInstallFacts::ExtensionInstallFacts(ExtensionInstallFacts&&) = default;
ExtensionInstallFacts& ExtensionInstallFacts::operator=(
    ExtensionInstallFacts&&) = default;
ExtensionInstallFacts::~ExtensionInstallFacts() = default;

DeviceChooserFacts::DeviceChooserFacts() = default;
DeviceChooserFacts::DeviceChooserFacts(const DeviceChooserFacts&) = default;
DeviceChooserFacts& DeviceChooserFacts::operator=(const DeviceChooserFacts&) =
    default;
DeviceChooserFacts::DeviceChooserFacts(DeviceChooserFacts&&) = default;
DeviceChooserFacts& DeviceChooserFacts::operator=(DeviceChooserFacts&&) =
    default;
DeviceChooserFacts::~DeviceChooserFacts() = default;

HttpAuthFacts::HttpAuthFacts() = default;
HttpAuthFacts::HttpAuthFacts(const HttpAuthFacts&) = default;
HttpAuthFacts& HttpAuthFacts::operator=(const HttpAuthFacts&) = default;
HttpAuthFacts::HttpAuthFacts(HttpAuthFacts&&) = default;
HttpAuthFacts& HttpAuthFacts::operator=(HttpAuthFacts&&) = default;
HttpAuthFacts::~HttpAuthFacts() = default;

DownloadWarningFacts::DownloadWarningFacts() = default;
DownloadWarningFacts::DownloadWarningFacts(const DownloadWarningFacts&) =
    default;
DownloadWarningFacts& DownloadWarningFacts::operator=(
    const DownloadWarningFacts&) = default;
DownloadWarningFacts::DownloadWarningFacts(DownloadWarningFacts&&) = default;
DownloadWarningFacts& DownloadWarningFacts::operator=(DownloadWarningFacts&&) =
    default;
DownloadWarningFacts::~DownloadWarningFacts() = default;

InfoBarFacts::InfoBarFacts() = default;
InfoBarFacts::InfoBarFacts(const InfoBarFacts&) = default;
InfoBarFacts& InfoBarFacts::operator=(const InfoBarFacts&) = default;
InfoBarFacts::InfoBarFacts(InfoBarFacts&&) = default;
InfoBarFacts& InfoBarFacts::operator=(InfoBarFacts&&) = default;
InfoBarFacts::~InfoBarFacts() = default;

FindFacts::FindFacts() = default;
FindFacts::FindFacts(const FindFacts&) = default;
FindFacts& FindFacts::operator=(const FindFacts&) = default;
FindFacts::FindFacts(FindFacts&&) = default;
FindFacts& FindFacts::operator=(FindFacts&&) = default;
FindFacts::~FindFacts() = default;

PasswordSaveFacts::PasswordSaveFacts() = default;
PasswordSaveFacts::PasswordSaveFacts(const PasswordSaveFacts&) = default;
PasswordSaveFacts& PasswordSaveFacts::operator=(const PasswordSaveFacts&) =
    default;
PasswordSaveFacts::PasswordSaveFacts(PasswordSaveFacts&&) = default;
PasswordSaveFacts& PasswordSaveFacts::operator=(PasswordSaveFacts&&) = default;
PasswordSaveFacts::~PasswordSaveFacts() = default;

SadTabFacts::SadTabFacts() = default;
SadTabFacts::SadTabFacts(const SadTabFacts&) = default;
SadTabFacts& SadTabFacts::operator=(const SadTabFacts&) = default;
SadTabFacts::SadTabFacts(SadTabFacts&&) = default;
SadTabFacts& SadTabFacts::operator=(SadTabFacts&&) = default;
SadTabFacts::~SadTabFacts() = default;

ContentChipFacts::ContentChipFacts() = default;
ContentChipFacts::ContentChipFacts(const ContentChipFacts&) = default;
ContentChipFacts& ContentChipFacts::operator=(const ContentChipFacts&) =
    default;
ContentChipFacts::ContentChipFacts(ContentChipFacts&&) = default;
ContentChipFacts& ContentChipFacts::operator=(ContentChipFacts&&) = default;
ContentChipFacts::~ContentChipFacts() = default;

bool RendersOverPeek(const SurfaceFacts& facts) {
  return std::holds_alternative<FindFacts>(facts);
}

}  // namespace tangent::surfaces
