# Tangent Safe Browsing relay

`https://safe.tangent.place` stands between Tangent and
[Google Safe Browsing](https://developers.google.com/safe-browsing). It takes
the browser's own requests (Safe Browsing v5), adds our key, passes them on to
Google and gives the answer back. Google sees Cloudflare's address, our key and
the name `tangent.place`, which Cloudflare adds, never who asked.

The browser uses it only if `kServerUrl` in
`tangent-chromium/browser/safe_browsing/tangent_sb_config.h` names it. While that
is empty, the browser gets no lists and warns about nothing.

## What the browser asks

The browser keeps the lists of unsafe addresses on the Mac, as the first four
bytes of each address's hash. It asks here for two things:

- `GET /v5/hashLists:batchGet`: what is new in the lists since the version it
  has.
- `GET /v5/hashes:search`: only when four bytes of a page's hash are on a list,
  the full hashes that begin that way. The Mac compares them itself.

It never sends an address. But whoever sees the four bytes and knows an address
can check whether they fit, so nothing here writes them down.

Google publishes three of the lists the browser wants: deceptive sites (`se`),
malware (`mw`) and unwanted software (`uws`). The other four are for Google
Chrome only. Those get an empty answer that says "no news", because the browser
throws the whole answer away if one list is missing. So this protects against
unsafe pages. It doesn't check downloads or extensions.

## What it keeps

Nothing. It has no storage, and all of its logs are off. Google's answers stay
in Cloudflare's cache for minutes, named by a hash of the question, without who
asked. What a request brings along (address, headers, cookies) isn't passed on.

Cloudflare sees the sender's address while it answers, as with any request, and
counts it for the limit below.

| Cached | For |
|---|---|
| Full hashes | as long as Google says, at most 30 minutes. Google's terms allow no warning on anything older. Someone who gets the answer later gets only the time that is left |
| News about lists | 5 minutes |
| Failures | never |

## When Google doesn't answer

- A page waits for a search, so after three seconds the relay gives up and says
  "nothing known", valid for ten seconds. The page opens. An error instead
  would make the browser stop asking for 30 minutes and more.
- For the lists it answers `503`. The browser keeps the lists it has and comes
  back later.

The same holds if this relay is gone: a page on a local list waits five seconds
at most and then opens, every other page doesn't wait at all.

## Limits

Only those two addresses, only `GET`, only lists by name and hashes of exactly
four bytes, at most 8 KiB. One sender gets 300 requests a minute
(`REQUEST_LIMIT`), counted separately in each of Cloudflare's locations. That is
far more than a Mac needs, because a whole office can share one address.

## Quotas

A Mac that is on all day asks for lists about 48 times if Google names a wait of 30
minutes, plus a few searches. The first download is the whole lists, and after that
only changes come. Macs with the same version of the lists share one request to
Google per five minutes and Cloudflare location.

When Google refuses because the quota is used up, that is an outage as above:
nobody is slowed down, but nobody new is warned either. Nothing here reports
it, since there are no logs. The Cloud Console can send an alert at 80 percent.

## Google's terms

The API is for non-commercial use only: "not for sale or revenue generating
purposes". Commercial use needs
[Web Risk](https://cloud.google.com/security/products/web-risk) instead. That would
be a second `Source` (`src/source.ts`) that turns Web Risk's answers into v5
messages; the browser doesn't change.

The browser shows the credit and the notice that Google asks for, on the warning
page and beside the switch in Settings.

## Tests

```sh
npm ci
npm run typecheck
npm test          # against a stand-in for Google, no key needed
npx cf build      # builds and checks the configuration, sends nothing
```

## Deploying

Only with `cf`, in this folder. Steps 1 and 2 are done in Google's console,
3 and 4 change something at Cloudflare.

1. In the [Google Cloud console](https://console.cloud.google.com), make a
   project for this alone and enable the **Safe Browsing API**. It is free;
   don't add a billing account unless the console insists. Look at the quota there and set an alert.
2. Under Credentials make an API key and restrict it to the Safe Browsing API.
   A restriction to addresses isn't possible, since Workers have no fixed ones.
3. Check that the name is free and that the rate limit's number `31705` isn't
   used by another Worker of the account:

   ```sh
   npm ci && npm run typecheck && npm test
   npx cf auth whoami
   npx cf dns records list --zone tangent.place
   ```
4. Write the key into `.env.production.local`, which Git ignores, as
   `GOOGLE_API_KEY=…`. Deploy, then delete that file. This also makes the DNS
   record and the certificate:

   ```sh
   npx cf deploy --dry-run
   npx cf deploy --secrets-file .env.production.local
   ```
5. Check it. The first command asks for all lists and must say `200` and a size
   in bytes. The second asks about Google's own test page and must say `200` and
   more than 40 bytes; an answer of 4 bytes means that Google didn't answer:

   ```sh
   curl -sS -o /dev/null -w '%{http_code} %{size_download}\n' 'https://safe.tangent.place/v5/hashLists:batchGet?$req=CgVzZS00YgoFbXctNGIKBnV3cy00YgoGbXdiLTRiCghtY3J4LTE2YgoFYmktNGIKCWNzZGRhLTMyYg==&$ct=application/x-protobuf'
   curl -sS -o /dev/null -w '%{http_code} %{size_download}\n' 'https://safe.tangent.place/v5/hashes:search?$req=CgTvvUw6&$ct=application/x-protobuf'
   ```

6. Turn Safe Browsing on in the browser: set `kServerUrl` in
   `tangent-chromium/browser/safe_browsing/tangent_sb_config.h` to
   `https://safe.tangent.place`, and change the test `NoServerIsBuiltInYet`
   with it. In that build, a few minutes after its first start, open
   `https://testsafebrowsing.appspot.com/s/phishing.html`: it must warn.
   Only then release it.

To change the key, repeat step 4 and delete the old key in Google's console.
