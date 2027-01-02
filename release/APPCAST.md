# The update feed

How a release reaches installed copies: the publisher writes one record per
channel to a private bucket, and a Worker serves the signed feed that the record
names. [Releases](../docs/releases.md) covers versions, packaging and the updater
in the app.

## Layout

| Where | What | Mutability |
|---|---|---|
| Public downloads bucket, served at `downloads.tangent.place` | `releases/<channel>/<build>/<arch>/<Tangent[-Nightly]>-<build>.dmg` | Create-only. Long immutable caching. Never deleted or overwritten, also when a build is halted |
| same | `releases/<channel>/<build>/<arch>/<name>-<build>-from-<older build>.delta`: optional [deltas](#deltas) | As above |
| Private control bucket | `channels/<channel>/<arch>.json`, **the channel record** | Written only through a conditional write against the ETag the publisher read |
| same | `feeds/<channel>/<arch>/<sha256>.xml`: exact Sparkle-signed appcast bytes | Create-only. The key is derived from the content |
| same | `history/<channel>/<arch>/<revision>-<sha256>.json`: each record the publisher attempted | Create-only audit trail |
| Worker `updates.tangent.place/macos/<channel>/<arch>/appcast.xml` | The exact feed bytes the record names, checked against the record's length and SHA-256 | Read-only, `no-store, no-transform` |
| Worker `.../release.json` | The validated record, read by the website | Read-only, `no-store` |
| Analytics Engine dataset `tangent_update_checks` | One row per answered feed request. See [Counting update checks](#counting-update-checks) | Append-only, kept three months |

Channels: `nightly` (`place.tangent.browser.nightly`) and `stable`
(`place.tangent.browser`). Architecture: `arm64`.

## The channel record

`channels/<channel>/<arch>.json` alone says what is offered, the highest build
ever issued and whether the channel is halted. `manifest.schema.json` is its
schema. The Worker and the website read it and compute nothing.

- **Writing.** Only `release/publisher.mjs` writes it, with `bootstrap`, `publish`
  and `halt`. Every path first writes a create-only history entry and then the
  record: `If-Match` against the ETag it read, or `If-None-Match: *` for the first
  record.
- **Validity.** The Worker and the publisher share `release/channel-record.mjs`, so
  a direct write to the bucket cannot bypass the rules.
- **Checks.** Before advancing, the publisher downloads the disk image through its
  public URL and checks length, SHA-256 and the Ed25519 signature against the
  channel's public key, and that a range request returns 206. It does the same for
  each delta. After advancing, it
  checks that the Worker serves the same bytes and the new revision.
- **Two writers.** A stale publisher loses the ETag precondition and stops. If a
  write ends without an answer, the publisher reads the record back and succeeds
  only if the stored bytes are its own. Repeating a publication with the same
  inputs is safe. Different bytes for an existing file stop it.
- **Going back.** No copy is ever moved to a lower build. `halt` publishes a signed
  feed that withholds the build, and can name an older one for the website to offer.
  The way forward is a higher build. A halt only stops new offers: an update that a
  copy has already downloaded can still install.

## Invariants

`channel-record.mjs` enforces these:

- `active`: `release.build == highest_issued_build`.
- `halted`: `halt.build <= highest_issued_build`. Any fallback
  `release.build` is lower than `halt.build`.
- `empty`: no release and no halt.
- Each artifact URL is exactly the derived immutable URL. Each bundle ID
  matches its channel. The OS floor is at least 14.0. Each feed key is
  content-addressed.
- Each appcast:
  - begins with an XML declaration
  - declares the Sparkle namespace
  - ends with a `sparkle-signatures` block
  - embeds its notes in `<description>`, with no `releaseNotesLink`
  - has no `sparkle:channel`
  - offers no build above the highest issued build, and never the halted build
  - contains exactly one item, matching the record's release, or none when the
    record has no release
- `release.deltas` may be absent. If present it holds one to three entries, each
  from a different older build, newest first. Each has the derived URL, a length
  of at most half the full image, a SHA-256 and a signature. The feed lists the
  same entries and no others.
- A new build must exceed `highest_issued_build`. A missing or malformed record
  is never overwritten or treated as empty. Bootstrap refuses to run if any
  object exists at the record key. It requires `--confirm-empty-history` and an
  explicit `--highest-issued-build`.

## Counting update checks

The Worker writes one row to the Analytics Engine dataset
`tangent_update_checks` for each request it answers for a known feed. The rows
show how many copies are in use, which builds they were offered, and whether
checks fail.

| Column | Holds |
|---|---|
| `index1` | `<channel>/<arch>` |
| `blob1`, `blob2` | channel, architecture |
| `blob3` | `appcast.xml` or `release.json` |
| `blob4`, `blob5` | request method, response status |
| `blob6` | `Tangent`, `Tangent Nightly`, or `other` for any client that is not Tangent's updater |
| `blob7`, `blob8` | the copy's display version and its Sparkle version, from Sparkle's client name. `?` when the text is not a version |
| `blob9` | the build the record offered, empty when it offered none |
| `blob10` | the copy token, empty for `other` clients |
| `double1` | the record's revision, 0 when no valid record was read |

Sparkle's client name carries the display version and not the build, so a row
says what a copy was offered, never which build it runs.

**The copy token** counts copies. The browser makes a random install ID once
and sends it with each update request in the header `X-Tangent-Install`. The
token is the first 16 hex digits of an HMAC-SHA-256 over that ID, keyed by the
Worker secret `CHECK_TOKEN_KEY`, so the dataset does not hold the value that sits
in the copy's preferences. The token is the same on every day, after every update
and from every network, and two copies behind one address have two tokens. The
caller's address is read nowhere and written nowhere. A request without a
well-formed ID is counted with an empty token. Replacing the key gives every copy
a new token. Without a key the Worker still counts checks, with an empty token.

**PostHog.** When the Worker secret `POSTHOG_API_KEY` holds a project key,
each check by Tangent's updater that has a token is also sent to PostHog as an
`update_check` event, for dashboards. Its `distinct_id` is the copy token. The
properties are `channel`, `arch`, `app`, `app_version`, `sparkle_version`,
`offered_build`, `status`, `method` and `revision`. The event is sent by the
Worker, so PostHog never sees the caller's address, and it creates no person
profile. Requests from other clients, requests for `release.json` and checks
without an install ID go to the dataset only. Without the key nothing is sent.

Counting happens after the answer is decided. A missing binding, a failed write or
an unreachable PostHog never changes the answer. Unknown paths and refused methods
are not counted. Dataset rows expire after three months. PostHog keeps its events
as that project is set up.

Copies in use per day, and the checks they made:

```sh
cf analytics-engine sql query --body "
  SELECT toDate(timestamp) AS day, blob1 AS channel,
         count(DISTINCT blob10) AS copies, sum(_sample_interval) AS checks
  FROM tangent_update_checks
  WHERE blob3 = 'appcast.xml' AND blob6 != 'other'
    AND timestamp > NOW() - INTERVAL '30' DAY
  GROUP BY day, channel ORDER BY day, channel"
```

The [browser privacy guide](https://tangent.place/guides/browser-privacy/)
describes this to the people who use Tangent. Change both together.

## Generating the signed feed

Use the final stapled disk image, the packaging receipt and manifest from the same
candidate, the Secant and Chromium versions it was built from, the OS floor and
plain-text release notes. The keychain account must match the public key in the
installed channel. Use Sparkle 2.11's signing tool. Its `--disable-signing-warning`
preserves the exact XML structure.

```sh
sign_update --account "$KEY_ACCOUNT" -p "$DMG" > dmg.signature
node release/prepare-appcast.mjs --channel stable --receipt RELEASE_RECEIPT.json \
  --manifest manifest.stable.json --signature dmg.signature --notes notes.txt \
  --minimum-os 14.0 --secant "$SECANT_SHA" --chromium "$CHROMIUM_VERSION" \
  --release release.json --output appcast-signed.xml
sign_update --account "$KEY_ACCOUNT" --disable-signing-warning appcast-signed.xml
```

For an empty bootstrap or a halt, run `node release/prepare-appcast.mjs --channel stable --output empty.xml`
and sign that XML with the same flags. Stable embeds a one-day interval between
phased rollout groups. Nightly has a key of its own and no phasing.

## Deltas

A delta holds what changed between two builds. A copy whose build the feed names
downloads that instead of the disk image, and Sparkle builds the new app from it
and the installed one. Between two Nightlies on one Chromium version that was 12.2
instead of 156.3 MB, and across a Chromium update 23.2 instead of 148.2 MB.

The disk image stays in every feed. Sparkle downloads it when the feed has no delta
for the copy's build, or when the delta is missing, cut off, damaged, badly signed
or made for other files than the installed ones, such as an app somebody changed.

Make the deltas after signing the disk image and before preparing the feed. Name the
`release.json` of each of the last published builds, or a record saved from
`publisher.mjs show`:

```sh
node release/make-deltas.mjs --channel nightly --dmg "$DMG" \
  --previous release-1000.json --previous release-999.json --previous release-998.json \
  --ed-public-key "$NIGHTLY_ED_PUBLIC_KEY" --account "$KEY_ACCOUNT" \
  --sparkle-bin "$SPARKLE_TOOLS" --output deltas
```

`$SPARKLE_TOOLS` is the folder with Sparkle 2.11's `BinaryDelta` and `sign_update`.
Then add `--deltas deltas/deltas.json` to `prepare-appcast.mjs` and `--deltas deltas`
to `publisher.mjs publish`. Keep the folder until the release is published.

- The tool checks each older image against its own release, makes the delta, applies
  it to the older app, checks that the result is the new app and passes `codesign`,
  signs it and verifies the signature.
- **A delta never holds up a release.** One that fails, takes over 15 minutes or is
  larger than half the disk image is left out, and `deltas.json` says why under
  `skipped`. With none left, the feed is the same as without the tool.
- Each takes 2 to 3 minutes and 3 GB of memory, so they are made one at a time. The
  notes can be written meanwhile. To publish at once, leave out the tool and both
  `--deltas`.
- **Deploy the Worker first.** One from before deltas refuses a record that has them,
  and then no copy gets a feed. The publisher asks the live Worker and stops before
  writing anything. Don't put an older Worker back while the record has deltas.
- If the publisher stops at a delta, the channel has not changed. Prepare and sign the
  feed again without `--deltas` and publish that.

## Publishing

Credentials come from a channel-scoped R2 API token in the environment:
`TANGENT_R2_ACCOUNT_ID`, `TANGENT_R2_ACCESS_KEY_ID`,
`TANGENT_R2_SECRET_ACCESS_KEY`, `TANGENT_R2_CONTROL_BUCKET` and
`TANGENT_R2_DOWNLOADS_BUCKET`. The publisher holds no Apple or Sparkle private
keys. It receives bytes that are already signed and uses the channel's
**public** key only to verify them.

```sh
node release/publisher.mjs show --channel nightly --arch arm64
node release/publisher.mjs bootstrap --channel nightly --arch arm64 \
  --feed empty-signed.xml --ed-public-key "$NIGHTLY_ED_PUBLIC_KEY" --highest-issued-build 0 --confirm-empty-history
node release/publisher.mjs publish --channel nightly --arch arm64 \
  --release release.json --dmg Tangent-Nightly-1001.dmg --feed appcast-signed.xml \
  --deltas deltas --ed-public-key "$NIGHTLY_ED_PUBLIC_KEY"
node release/publisher.mjs halt --channel nightly --arch arm64 \
  --reason "Crashes on launch with ..." --feed withheld-signed.xml --ed-public-key "$NIGHTLY_ED_PUBLIC_KEY"
```

The control bucket must have no public endpoint, and `r2.dev` must be off for the
downloads bucket.

## Tests

`cd release/worker && npm ci && npm test && npm run typecheck`

`test/index.test.ts` covers the Worker, and `test/publisher.test.ts` the whole flow
against an in-memory R2 with real ETag preconditions. `test/deltas.test.ts` covers the
rule, the feed and publishing of deltas, and `test/make-deltas.test.mjs` the tool with
stand-ins for the macOS programs. None talks to Cloudflare.
