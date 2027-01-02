# Releases

How a build becomes something to download. You need none of this to work on Tangent.

## Channels

| Channel | Bundle identifier | For |
| --- | --- | --- |
| Stable | `place.tangent.browser` | Everyone |
| Nightly | `place.tangent.browser.nightly` | Trying the latest changes |
| Development | `place.tangent.browser.dev` | Local builds |

Each has its own profile and can be installed beside the others. Releases are for
Apple silicon and macOS 14 or later.

## Versions

Two numbers identify a release, and neither is derived from the other.

- **Version**: `TANGENT_VERSION`, written by hand. A release with something new
  raises the minor number, and one with only fixes raises the patch number.
- **Build**: the minute the packaged commit was made, in UTC, as `YYYYMMDDHHMM`. The
  updater compares this number.

`scripts/tangent-version.py` is the only source of both. Its `--check` refuses a
version or build that is not higher than the last one of its channel, and a commit
dated in the future.

## Packaging

`scripts/package-release.sh` is the only way from source to a disk image:

```text
validate → build → prepare the bundle → sign → notarize → verify
         → disk image → manifest → unpublished candidate
```

It has no option to skip a step. It works on committed source, compiles with
`scripts/release-args.gn` and checks the result by mounting the finished image. It
publishes nothing. Run it with `--help` for its arguments, or `--self-test` for its
own tests.

Signing needs a Developer ID identity and a notarization profile in the Keychain,
named by `TANGENT_SIGNING_IDENTITY` and `TANGENT_NOTARY_KEYCHAIN_PROFILE`. If the
profile is not in the default keychain, or that one is locked, as it is over SSH,
`TANGENT_NOTARY_KEYCHAIN` names the keychain file that holds it. The identity of the published app is in `tangent-chromium/branding/theme/tangent/BRANDING`. A fork
should use a name, an icon and identifiers of its own.

The interface library is staged inside the versioned framework before signing, so
browser and interface are signed and updated as one.

## The updater

Tangent uses [Sparkle](https://sparkle-project.org) 2.11.0. A package without an
update channel contains no updater. To include one, set all four:

| Variable | Meaning |
| --- | --- |
| `TANGENT_SPARKLE_FRAMEWORK` | A `Sparkle.framework` built from source |
| `TANGENT_SPARKLE_FRAMEWORK_SHA256` | Its digest, from `stage-sparkle.py digest` |
| `TANGENT_SPARKLE_FEED_URL` | The HTTPS address of the channel's feed |
| `TANGENT_SPARKLE_PUBLIC_ED_KEY` | The channel's public key |

- The framework is built with `SPARKLE_BUILD_UI_BITS=0`. The standard build links
  WebKit, which must not be loaded at startup, and is refused.
- Only the browser process loads it, only in a packaged app with its default
  profile, and only if the feed, the key and the signature policy are all in the
  signed `Info.plist`.
- Feeds and archives are signed, and both signatures are required.
- A copy on one of the last three builds downloads a [delta](../release/APPCAST.md#deltas),
  about a tenth of the disk image. Any other copy, and any delta that cannot be used,
  gets the disk image.
- Tangent draws its own notices: a menu item, a card in the sidebar, and Settings.
  All windows share one updater. A press names the build the person saw, so an old
  notice cannot act on a newer build.
- Each installed copy has a random ID, made on its first check and sent in the
  header `X-Tangent-Install`. It serves only to count copies. The server stores a
  keyed hash of it and no address. When a key for PostHog is set, the server also
  sends each check there, an analytics service in the US: the hash, the channel and
  the versions, never the address. [The appcast guide](../release/APPCAST.md) lists
  every field. To get a new ID, run
  `defaults delete <bundle identifier> TangentInstallID`.

`tangent-chromium/browser/update/` holds the policy and the bridge, and
`tangent-chromium/packaging/stage-sparkle.py` stages, signs and verifies the
framework. [The appcast guide](../release/APPCAST.md) describes the feed, the
channel record and how a release is withheld.
