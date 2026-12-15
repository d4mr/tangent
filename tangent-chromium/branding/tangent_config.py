# Copyright 2026 The Tangent Authors
# Use of this source code is governed by the MIT license in the LICENSE file.

"""Tangent's thin extension of Chromium's generated signing configuration.

The generated ChromiumCodeSignConfig remains authoritative for the product
name, bundle identifier, updater shape, entitlements, and every nested signing
part. Stable uses Tangent's own default profile directory and the release
version supplied by scripts/package-release.sh.

The bundle itself is stamped before this class is loaded. Both values are
passed through the environment from scripts/tangent-version.py; this module
does not parse, derive, or carry a second copy of either version.
"""

import os

from signing.chromium_config import ChromiumCodeSignConfig
from signing.model import Distribution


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
        self._tangent_release_version = version

    @property
    def version(self):
        return self._tangent_release_version

    @property
    def distributions(self):
        # Chromium writes CrProductDirName on the outer app. Keep this stable
        # across renames and updates so the normal macOS profile stays default.
        return [Distribution(product_dirname="Tangent")]
