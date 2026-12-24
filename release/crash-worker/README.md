# Tangent crash ingestion

This Worker takes in Crashpad's `multipart/form-data` upload at
`POST https://crash.tangent.place/v1/crashes`, stores the one
`upload_file_minidump` file in a private R2 bucket in the EU, and keeps a small
index in a D1 database in the EU. After 90 days both are deleted.

The browser sends nothing while `tangent_crash_reporting_enabled` is false in
`tangent-chromium/crash/features.gni`. Until the three `not-set` values are filled in
`cloudflare.config.ts`, it answers every upload with
`503 collection_not_configured`.

## What it keeps

A minidump can contain data copied from process memory: addresses, form
contents, access tokens, parts of documents. It is sensitive even when its name
and type look harmless. That's why the browser sends one only after the person
said so ([`tangent-chromium/crash`](../../tangent-chromium/crash/README.md)).

Kept:

- the minidump, at most 20 MiB;
- `prod`, `ver`, `ptype`, `plat` and `channel` as Crashpad sends them;
- its SHA-256 (the report's ID), size, times of receipt and expiry, how often it
  came, the version of the privacy policy, and its R2 key;
- per day, how many reports and bytes came from everyone together.

Dropped: the sender's address, headers and cookies, Crashpad's client ID, and
every other crash key that comes as a form field. Uploads with any other file
are refused.

The same ID and crash keys, page addresses among them, are usually also *inside*
the minidump. So nobody may promise that a report has none. Cloudflare sees
the sender's address while it answers, as with any request; the Worker's
invocation logs, which would keep it, are off.

## Deletion

A schedule runs every minute and deletes what has expired: it marks the row
`retiring`, deletes the file, looks whether it is gone, and only then deletes the
row. One run takes at most eight reports, so up to 11,520 a day, which is more
than a day can bring in. A report that can't be deleted doesn't hold up the
others and is tried again.

This goes on when collection is switched off. In case the schedule itself ever
stops, the bucket has a rule of its own (`lifecycle.json`) that deletes
everything after 90 days; Cloudflare applies such rules within about a day.

`RETENTION_DAYS` can't be more than 90: the app and the privacy page say 90.

## Limits

Anyone can post here, so:

| | |
|---|---|
| One sender | 10 uploads a minute (`UPLOAD_LIMIT`), counted separately in each of Cloudflare's locations |
| Everyone together | 3,000 reports and 3 GiB a day (`DAILY_LIMIT`) |
| Upload | 25 MiB, unpacked 21 MiB |

With both daily limits reached for 90 days the bucket holds 270 GiB. Reports
above a limit get `429` and are lost, since Crashpad tries only once.
`crash_daily_limit_reached` in the logs says that it happened.

## Recovery

D1 records `prepared`, R2 stores the bytes, an R2 `HEAD` verifies them, then D1
says `stored`, and only then the Worker answers 200. An interruption leaves a
visible `prepared` row, which a second upload or the schedule repairs. Every
attempt raises the row's transition generation before it touches R2, so cleanup
and a retry can't leave a file without a row. The schedule takes at most eight
expired and three `prepared` rows per run, 48 D1 queries at most; the limit of
Cloudflare's free plan is 50.

## Tests

```sh
npm ci
npm run typecheck
npm test
npx cf build      # builds and checks the configuration, sends nothing
```

`npx cf dev` runs it here with a local bucket and database.

## Deploying

Run these in this folder. Steps 3 to 7 create or change something at Cloudflare.

1. `npm ci && npm run typecheck && npm test`
2. Look at the account, who can see it, and that the address is free:

   ```sh
   npx cf auth whoami
   npx cf accounts members list
   npx cf dns records list --zone tangent.place
   ```

   Every member with access to R2 or D1 can read the reports, so use an account
   that only the people who may see them can open.
3. The bucket, in the EU. This can't be changed later:

   ```sh
   npx cf r2 buckets create --name tangent-crash-minidumps --cf-r2-jurisdiction eu
   npx cf r2 buckets lifecycle replace tangent-crash-minidumps --cf-r2-jurisdiction eu --body "$(cat lifecycle.json)"
   npx cf r2 buckets lifecycle get tangent-crash-minidumps --cf-r2-jurisdiction eu
   ```

   Never give it an `r2.dev` address or a domain.
4. The database, in the EU. This can't be changed later either. The second
   command needs the ID that the first one prints:

   ```sh
   npx cf d1 create --name tangent-crash-index --jurisdiction eu
   npx cf d1 migrations apply <database-id>
   npx cf d1 get <database-id> --fields name,jurisdiction,num_tables
   ```
5. In Cloudflare's dashboard under Notifications, add a budget alert for R2 and
   Workers.
6. Publish the paragraph about crash reports on the privacy page. Then in
   `cloudflare.config.ts` set `PRIVACY_POLICY_VERSION` to that page's date,
   `ABUSE_CONTROLS_ACKNOWLEDGED` to `"true"` and `CRASH_REPORTING_ENABLED` to
   `"true"`, and commit.
7. Deploy. This also makes the DNS record and certificate for
   `crash.tangent.place`. `--provision=false` makes it fail if the bucket or
   the database is missing, instead of making one:

   ```sh
   npx cf deploy --dry-run
   npx cf deploy --provision=false
   ```
8. Check that it is there: this must answer `405`, not `503`:

   ```sh
   curl -i https://crash.tangent.place/v1/crashes
   ```
9. Only now let the browser send, with `tangent_crash_reporting_enabled = true`
   in `tangent-chromium/crash/features.gni`, and build a release.

To stop taking reports in, set `CRASH_REPORTING_ENABLED` to `"false"` and
deploy. What is there still gets deleted on time. Don't delete the Worker
before the bucket is empty.

## Reading a report

```sh
npx cf d1 query <database-id> --sql "SELECT received_at, version, process_type, occurrence_count, object_key FROM crash_reports WHERE state = 'stored' ORDER BY received_at DESC LIMIT 20"
npx cf r2 objects get <object_key> --bucket-name tangent-crash-minidumps --cf-r2-jurisdiction eu > report.dmp
```

`scripts/symbolicate-crash.py report.dmp --symbols <folder>` turns it into
function names, with the symbols kept from that release. Delete the downloaded file afterwards: the 90
days hold for it too.

To erase one report before its time, let it expire:

```sh
npx cf d1 query <database-id> --sql "UPDATE crash_reports SET expires_at = '2000-01-01T00:00:00.000Z' WHERE report_id = '<report_id>'"
```
