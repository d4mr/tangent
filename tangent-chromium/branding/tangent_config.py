# Copyright 2026 The Tangent Authors
# Use of this source code is governed by the MIT license in the LICENSE file.

"""Tangent's thin extension of Chromium's generated signing configuration.

The generated ChromiumCodeSignConfig remains authoritative for the product
name, bundle identifier, updater shape, entitlements, and every nested signing
part. Each channel uses its own default profile directory and the release
version supplied by scripts/package-release.sh.

Stable is the product as it was built. Nightly is the same build under a
second identity, so both can be installed and run side by side. Chromium's
own channel customization makes it, the way it makes Chrome Canary: it adds
".nightly" to the outer bundle identifier and to the notification helper's,
renames the app and its executable, and leaves every other nested identifier
as Stable has it.

The bundle itself is stamped before this class is loaded. Both values are
passed through the environment from scripts/tangent-version.py; this module
does not parse, derive, or carry a second copy of either version.
"""

import os

from signing.chromium_config import ChromiumCodeSignConfig
from signing.model import Distribution


# What each channel's app is. Chromium writes product_dirname into the outer
# app as CrProductDirName, which names the default profile directory below
# ~/Library/Application Support. All of this is permanent once a channel has
# shipped: a changed bundle identifier or directory leaves every installed
# copy's data behind.
CHANNELS = {
    "stable": dict(product_dirname="Tangent"),
    "nightly": dict(
        channel="nightly",
        app_name_fragment="Nightly",
        product_dirname="Tangent Nightly",
        creator_code="Tngn",
        channel_customize=True,
    ),
}


class TangentCodeSignConfig(ChromiumCodeSignConfig):
    """Chromium signing semantics with Tangent's authoritative release version."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        version = os.environ.get("TANGENT_RELEASE_VERSION", "")
        bundle_version = os.environ.get("TANGENT_RELEASE_BUNDLE_VERSION", "")
        if not version or not bundle_version:
            raise ValueError(
                "scripts/package-release.sh must supply both "
                "TANGENT_RELEASE_VERSION and TANGENT_RELEASE_BUNDLE_VERSION "
                "from scripts/tangent-version.py; refusing a signer invocation "
                "with a second or missing version authority"
            )
        channel = os.environ.get("TANGENT_RELEASE_CHANNEL", "")
        if channel not in CHANNELS:
            raise ValueError(
                "scripts/package-release.sh must supply TANGENT_RELEASE_CHANNEL "
                f"(one of {', '.join(sorted(CHANNELS))}); refusing to guess "
                "which identity and profile directory this app gets"
            )
        self._tangent_release_version = version
        self._tangent_release_channel = channel

    @property
    def version(self):
        return self._tangent_release_version

    @property
    def distributions(self):
        return [Distribution(**CHANNELS[self._tangent_release_channel])]

    @property
    def run_spctl_assess(self):
        # Chromium's signer asks Gatekeeper right after signing, before it
        # notarizes. Gatekeeper rejects a Developer ID app that is not
        # notarized yet ("Unnotarized Developer ID"), so that question can
        # only fail. scripts/package-release.sh asks it where it can be
        # answered: about the stapled app inside the finished disk image.
        return False
