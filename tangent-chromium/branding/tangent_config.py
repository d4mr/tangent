# Copyright 2026 The Tangent Authors
# Use of this source code is governed by the MIT license in the LICENSE file.

"""Tangent's CodeSignConfig for Chromium's macOS signing pipeline.

Chromium already ships the hard part: `chrome/installer/mac/sign_chrome.py`
drives `chrome/installer/mac/signing/`, which walks the whole bundle (the
versioned framework, all five helper apps, every nested dylib), applies
hardened-runtime options and entitlements, builds the DMG, notarises, and
staples. Forks are expected to subclass `CodeSignConfig`; `chromium_config.py`
is the worked example and `config_factory.py` does the selection.

This file is deliberately thin. Everything it does NOT override is inherited
from Chromium on purpose, and the entitlements are the reason that matters:
Chromium's set includes `allow-jit`, `allow-unsigned-executable-memory`, and
`disable-library-validation` on some helpers, each of which exists for a
researched reason we have not re-derived. We inherit them exactly and add
nothing. If GPUI or wgpu turns out to need an entitlement Chromium does not
have, that is a finding to surface loudly -- a browser quietly granting itself
a capability its upstream declined is precisely the diff a security reviewer
should catch, so it must not be introduced silently here.

Identity values are read from the BRANDING file rather than duplicated, so
there is one authority for them (see scripts/check-branding.py, which refuses
to let a TODO-DECIDE sentinel reach a release).
"""

import os

from signing.config import CodeSignConfig
from signing.model import Distribution


def _branding() -> dict:
    """Parse the BRANDING file this build was configured with.

    Read rather than hardcoded: MAC_BUNDLE_ID in particular keys the profile
    directory, keychain items, LaunchServices registration and the updater, so
    a second copy of it here is a second thing that can drift from the value
    the build actually compiled in.
    """
    path = os.path.join(
        os.path.dirname(os.path.abspath(__file__)), "theme", "tangent", "BRANDING"
    )
    values = {}
    with open(path, encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, _, value = line.partition("=")
            values[key.strip()] = value.strip()
    return values


class TangentCodeSignConfig(CodeSignConfig):
    """Signing identity and naming for a shipping Tangent build."""

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._branding = _branding()
        for required in ("PRODUCT_FULLNAME", "MAC_BUNDLE_ID"):
            value = self._branding.get(required, "")
            if not value or value.startswith("TODO-DECIDE"):
                raise ValueError(
                    f"BRANDING {required} is {value!r}: refusing to sign a "
                    f"build whose identity is still a placeholder. A signed "
                    f"artifact with a sentinel bundle id would be permanent "
                    f"for anyone who installed it."
                )

    @property
    def app_product(self) -> str:
        return self._branding["PRODUCT_FULLNAME"]

    @property
    def product(self) -> str:
        return self._branding["PRODUCT_FULLNAME"]

    @property
    def base_bundle_id(self) -> str:
        return self._branding["MAC_BUNDLE_ID"]

    @property
    def packaging_dir_name(self) -> str:
        return f"{self.app_product} Packaging"

    @property
    def distributions(self) -> list:
        # One distribution: a plain drag-to-Applications DMG. Chromium's
        # pipeline supports several (pkg installers, channel-specific
        # variants); adding one is cheap later and each is a surface that has
        # to be tested, so we ship the one we actually have a story for.
        return [Distribution()]
