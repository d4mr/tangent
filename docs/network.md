# Network connections

What Tangent sends without being asked. Opening a page, searching and similar
requests are not listed. This comes from reading the source.
`tangent_outbound_defaults_unittest.cc` checks several of these defaults.

## Off

| Service | Why it does not run |
| --- | --- |
| Chromium field trials | Needs a Google-branded build |
| Usage metrics, URL-keyed metrics, Domain Reliability | Needs a Google-branded build |
| Network error reports (`Reporting-Endpoints`) | Left out of the release build |
| Google sign-in and Chrome Sync | Removed. [Tangent Sync](sync-protocol.md) is separate and needs an account |
| Optimization hints and models | Needs a Google API key, and Tangent has none |
| Autofill server | Off by default. Forms are recognised on the Mac |
| Google's time service | Off by default |
| Safe Browsing reports, download checks, certificate lookups | Off, whatever a profile says |
| Google Translate | Removed. Apple's translation runs on the Mac |
| Cast discovery on the local network | Off by default |
| Prefetching and preconnecting | Off by default |

## On

| Service | Where | When |
| --- | --- | --- |
| Security data: revoked certificates, certificate transparency logs, file type rules | `update.googleapis.com` | In the background |
| Extension updates | `clients2.google.com` | In the background, for extensions from the Chrome Web Store |
| uBlock Origin filter lists | The hosts of the lists | In the background, unless turned off in uBlock Origin |
| Tangent updates | `updates.tangent.place` | In the background, in release builds, unless turned off. Sends a random ID that only counts copies. The server can pass a hash of it, with the version, to PostHog, an analytics service in the US. See [releases](releases.md#the-updater) |
| Tangent Sync | `sync.tangent.place` | After signing in |
| Leaked password check | `passwordsleakcheck-pa.googleapis.com` | After signing in to a site, outside Incognito. Sends part of a hash of the user name and an encrypted hash of the name and password |
| Web push | `mtalk.google.com` | After a site or an extension subscribes |
| Captive portal check | `connectivitycheck.gstatic.com` | After a certificate or connection error |
| DNS interception check | Random host names | After startup and network changes |

These follow a choice:

| Service | Where | When |
| --- | --- | --- |
| Search suggestions | The chosen search engine | While typing, after turning suggestions on, outside Incognito |
| Translation languages | Apple | When a missing language is requested |
| Crash reports | Tangent's server | Only with consent. See [crash reports](../tangent-chromium/crash/README.md) |
| Safe Browsing | A relay run by Tangent | Only in a build that names a relay in `tangent_sb_config.h`. See [the relay](../release/safe-worker/README.md) |

Tangent has no API key for Google's services. Where Chromium would send a
placeholder for Safe Browsing, Tangent sends none.

## What pages receive

By default Tangent blocks third-party cookies, sends the Global Privacy Control
signal, removes known tracking parameters from links and adds noise to canvas
readings. Each can be changed in Settings.

## Checking it

Start a build with a fresh profile and `--log-net-log=<file>`, leave it idle, open a
page with a form, and list the hosts in the log. A host that is missing here is a
bug in this document or in the browser.
