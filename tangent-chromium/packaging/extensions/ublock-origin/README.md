# Bundled uBlock Origin (GPL-3.0-or-later)

This directory contains a pinned copy of upstream **uBlock Origin**
(`gorhill/uBlock` tag `1.77.4`, Manifest V2) and Tangent's minimal browser
integration overlay under `overlay/`.

## Profile defaults

Tangent loads the component at startup. It starts enabled, including in
private windows, and unpinned. People can turn it off, change private-window
access and pin or unpin it. These choices apply across the profile's spaces
and windows. Upgrades leave existing pins alone. The component stays
installed even when disabled. See the [extension model](../../../../docs/extension-model.md#bundled-ublock-origin).

## License

Everything inside this directory (`uBlock0_1.77.4.chromium.crx`, `overlay/`, and
the unpacked component extension produced from them) is third-party / modified
third-party software licensed under the **GNU General Public License v3.0 or
later (GPL-3.0-or-later)** — see [LICENSE](./LICENSE).

It is **not** covered by Tangent Browser's root MIT License. uBlock Origin runs
as an independent sandboxed WebExtension component communicating with Tangent
Browser strictly through WebExtension APIs (`vAPI.messaging`, `browser.dns`,
`browser.webRequest`, and an isolated-world callback), forming a separate work
("mere aggregation" under GPLv3 §5).

Note: `manifest.json` and `ublock_files.gni` are build-metadata descriptors.

## Upstream Source & Corresponding Source (GPLv3 §6)

- Upstream repository: https://github.com/gorhill/uBlock
- Upstream tag: `1.77.4`
- Upstream release asset: `uBlock0_1.77.4.chromium.crx`
- Tangent modifications (2026-12-16, 2026-12-21 and 2026-12-25): see [overlay/TANGENT-MODIFICATIONS.txt](./overlay/TANGENT-MODIFICATIONS.txt)

When distributing binary releases of Tangent Browser that bundle this modified
uBlock Origin component (which includes compiled `.wasm` modules from upstream
`gorhill/uBlock@1.77.4`), release maintainers must provide or link the
Corresponding Source (upstream `gorhill/uBlock@1.77.4` source + `overlay/` +
staging script) alongside the release per GPLv3 §6.
