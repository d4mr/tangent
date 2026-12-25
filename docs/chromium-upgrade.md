# Moving to a new Chromium version

The version is pinned in `scripts/fetch-chromium.sh`. Tangent follows the stable
channel for macOS.

## One tree for every checkout

All checkouts and worktrees of this repository on a machine build in one Chromium
tree, `chromium/` in the main checkout. `TANGENT_CHROMIUM_DIR` names another place.
Do not move or copy a built tree. Siso, Chromium's build tool, records absolute paths,
and a moved tree is built again from the start.

`scripts/build-chromium.sh` holds a machine-wide lock and first points the tree at the
checkout that calls it. Tangent enters the tree in three ways:

| What | How |
| --- | --- |
| Tangent's C++ and branding | Symbolic links, such as `chromium/src/tangent` |
| Changes to Chromium's files | The patches, replayed over clean copies. Only files that differ are written. An edit that is in no patch stops the switch |
| The interface library | A tracked link to `tangent-ui/target/release/libtangent_ui.dylib`. An official build takes `target/ship`, the profile people get |

Siso judges a file by its modification time alone, so the switch also sets the times
of what it presents. Always build through `build-chromium.sh`. A build started another
way can leave stale outputs. `--dry-run` points the tree and prints what would be built.

## Upgrading

1. **Choose the version** and make sure there is space for a second tree.
2. **Work in a second tree.** In a worktree of this repository, set
   `TANGENT_CHROMIUM_DIR` and run `./scripts/fetch-chromium.sh NEW_VERSION`.
3. **Replay the patches** with `./scripts/check-upgrade.sh --ref NEW_VERSION`. It
   names each patch that no longer applies and changes nothing.
4. **Fix each patch.** Compare Chromium's old and new source. Remove what Chromium now
   does itself, and prefer one call into an adapter to a longer edit. Regenerate the
   patch from clean files with `git diff --relative`. A path belongs to one patch only.
   A new patch needs a line in `tangent-chromium/patches/manifest.json`.
5. **Adapt Tangent's code** to changed interfaces. Keep these edits mechanical.
6. **Update the protocol copy** with `scripts/vendor-cdp-protocol.py`, and classify new
   commands ([agent endpoint](agent-endpoint.md)).
7. **Build and test.**

   ```sh
   ./scripts/link-tangent.sh
   python3 scripts/check-wiring-complete.py
   ./scripts/build-chromium.sh chrome
   ./scripts/check.sh
   ./scripts/check-semantic.sh
   ./scripts/test-all.sh
   ```

   Review each new call that `check-semantic.sh` reports before you add it to
   `tools/clang/contracts.txt`, and remove approvals that nothing uses.
8. **Change the pin** in `scripts/fetch-chromium.sh`, and the version in the README.

## Moving the shared tree

After the change is merged, in the checkout that should serve the tree:

```sh
./scripts/repin-chromium.sh NEW_VERSION
./scripts/build-chromium.sh chrome
```

The script takes the build lock, refuses to run while a browser from the tree is
open, saves the current edits, checks out the version, replays the patches and checks
the result. If a patch does not apply, it leaves a clean tree at the new version.
Expect an almost complete rebuild.
