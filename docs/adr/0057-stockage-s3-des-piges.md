# ADR-0057 — S3 storage of air-check recordings: upload beside the air, copy verified before any deletion, listening relayed by the server

**English** · [Français](0057-stockage-s3-des-piges.fr.md)

**Date**: 2026-11-06 · **Status**: Accepted · **Contract**: unchanged (the studio app sees nothing different)

## Context

Air-check recordings (one MP3 per hour and per station, 30 days by default, the legal minimum in France) fill the server's volume: 41 GB per station at 128 kb/s for a declared volume of 50 GB. `AudioLogger` stops under 2 GB free: a full disk therefore stops the air check, which would be a legal fault. The request: be able to configure S3 storage from the administration, with no imposed provider.

Three risks drive everything else:

- **The air must never depend on a remote service.** Neither the audio thread, nor the logger's pump, nor its rotation.
- **A file deleted too early cannot be recovered.** A doubtful copy must leave the local file in place, and a remote purge must never delete anything younger than the retention, nor go outside what belongs to it.
- **A silent outage is a deferred loss**: S3 cut for several days, nobody sees it, the disk fills, the air check stops.

## Decisions

### Beside the air: `AudioLogger` has not changed by one line

`AircheckArchiveService` (`Radio.Server.Core/Airchecks`) is a background task per process, created only by `radio-server run` and linked to the stations by an `IStationRuntimeObserver`, like the Prometheus export and the alerts. It **watches the folders** of the logger, it does not talk to it: no event at rotation, no queue, no call from the pump. A slow, mute or cut S3 can therefore do nothing to the logger; a test checks this with a real logger, FFmpeg and rotation every second, in front of an S3 that no longer answers.

The sweep is set on multiples of 5 minutes plus 30 s: one of them falls just after each round hour, in all time zones (all offsets are multiples of 15 minutes). The file of the hour therefore leaves less than a minute after it is closed, with no link to the logger. Outside these passes, the service only reads the settings every 30 s.

A file is taken only if it is closed: neither the logger's `CurrentFile`, nor the file of the current local hour (even without logger state), nor a file that has moved in the last 20 s. Read with `FileShare.ReadWrite | Delete`: the logger's purge is never hindered.

**One upload at a time in the whole process, the oldest first, each station in turn**, at a capped rate (16 Mb/s by default, adjustable: the air streams use the same uplink). Catching up 41 GB at this rate takes about 6 h. Frugality (ADR-0054): nothing runs if nothing is configured, and the SDK is not even loaded.

### The copy is verified, doubt keeps the file

After the upload, HEAD: same size, and fingerprint. For the fingerprint:

1. The **ETag** is the MD5 of the file (whole upload), or the MD5 of the part MD5s followed by `-N` (multipart upload): proven without downloading anything, the usual case.
2. Otherwise the ETag proves nothing, either way (service-side encryption, another convention): **we read the object back** and compare its SHA-256 with that of the local file. The cost is one download, but this proof depends on no provider convention. Ruled out: trusting the ETag alone (would block forever on some services) or always reading everything back (doubles the bandwidth and, with some providers, the bill).

Each part also goes with its `Content-MD5`: the service refuses a body damaged on the way.

Local deletion also requires: retention elapsed (counted **from the verification**, 48 h by default), local file unchanged since the verification (size, date), and a **last HEAD just before** that finds the object as it was verified. Object vanished or replaced: the file is sent again instead of being deleted. Service unreachable: we keep it. A copy longer than the local file is never overwritten (truncated file, reused key). No early deletion under disk pressure: the existing behaviour under 2 GB remains the last resort, a disk that drops with files waiting is reported.

### What we keep: a table, and the bucket is authoritative

Table `AircheckArchive` (migration on MariaDB, `CREATE TABLE IF NOT EXISTS` on an existing SQLite database, ADR-0007): station, day, hour, size, ETag, SHA-256, date of the local file, verified on, deleted locally on, absent since. Without it, every restart would re-read and re-hash 41 GB. It also keeps what is needed to say "N hours remain over there" once the configuration has been removed.

The bucket is authoritative for what exists: an inventory (every 6 h, 1 min after startup or a change of location) adds what the database does not know (without considering it verified), and marks what is no longer there (`MissingSinceUtc`): the hour is no longer offered, the row stays, the hour comes back if the object comes back. Changing bucket therefore goes without losing anything: what is still on the disk goes to the new location, the rest becomes visible again if we go back. A database that is down deletes nothing: what cannot be noted is not deemed verified.

### Remote purge: the same rule, narrower

Same computation as `AudioLogger.Purge`: `day < today(station time zone) - RetentionDays`, value read live from the logger. Only keys of the **exact** form `<prefix>/<STATION>/<yyyy-MM-dd>/<HH>.<ext>` are recognised (`AircheckS3Settings.TryParseKey`, tested on the neighbours: `.bak`, subfolder, hour 24, impossible date, station with a similar name, other prefix). The rest does not exist for it. A failure changes nothing, is said once, and is retried within 30 minutes. Multipart uploads abandoned for more than 24 h are given back to the service. We do not rely on a provider's expiry rule: it is not portable, and it would ignore a retention changed in the administration.

**Deactivating deletes nothing**: no upload, no local deletion, no remote purge; the hours stay listed and playable as long as the bucket is configured. If the configuration is removed, they are no longer accessible and the page says so, with their number.

### Listening: the server relays, the studio app sees nothing

`AircheckCatalog.RemoteHours` gives the catalogue, in memory (no network call to list), the hours known from the bucket and their **exact size**. Local wins. The `PlausibleHourBytes` threshold applies to this size, and the duration does not have to be recomputed: the studio app reads it in the file it receives; its cache compares the size, also exact.

`GET S/airchecks/{date}/{hour}`: without a local file, a HEAD (clear 503 if the service does not answer, 404 if the object has vanished), then `Results.Stream` on `S3RangeReadStream`, a stream of known length and seekable that opens its GET on demand at the current position. HTTP ranges thus go through **the same code as a local file** (206, 416, open ranges and suffixes, `Content-Disposition`). Nothing is kept in memory, no signed address goes out: the studio app, often on a VPN, never talks to the bucket. Ruled out: presigned addresses (leak of the bucket address, the studio app would have to reach it) and returning a 302.

The SDK always reads by range, even from the start: without a range, it compares the ETag with the MD5 of the body at the end of the read and raises an error on an ETag that is not a fingerprint.

### An outage is visible

- **Significant delay**: files waiting for more than 2 h without any upload having succeeded in the meantime (a catch-up that is progressing is not an outage), or the same file failing for 2 h while the others go through.
- **Incident** of the logger (kind `logger`) at the start and at the end of the episode, no more. **Alert event** `piges-envoi` (Warning, received by the existing webhooks that have not refused it), with three subjects: delay, low disk (under 5 GB free with files waiting), hours vanished from the bucket. **Prometheus export**: `radio_aircheck_s3_*` and `radio_aircheck_local_free_bytes`, `station` label alone, series present only when the upload is active; rule `RadioAircheckS3Late`.
- **Log**: one line per cause, one line on return. The tries space out (1, 2, 5, 10, 15 min). A blocking cause (service cut, key refused, bucket missing) stops the round; a cause specific to one file does not block the others.
- It is **not** a health check: `Degraded` would go up to the probes, the studio app and the watchdog for an outage that does not touch the air.

### Settings and secret key

A single `airchecks.s3` row in `ServerSettings`, in JSON: another process never reads half a setting. Taken live: re-read right away in this process (an upload in progress is interrupted and will resume), within 30 s in the others. Page reserved for the administrator of the whole server (`PolicyServerAdmin`): the bucket covers all the stations. Model of the alert webhooks (ADR-0053) for everything around the secret: write-only, empty field = unchanged, never shown again, never copied into a message, a log or the audit, nor a chart value. The message of a service error is never taken over: it is written here from the error code, only what has the form of a code passes.

**Encrypted at rest, which departs from ADR-0041, 0044 and 0053.** The repository encrypted no secret in the database, and wrote it: "the key would be in the same database". That is right, and that is why `ServerSecretBox` (AES-256-GCM, `Radio.Server.Core/Security`) takes its key **outside the database**: `RADIO_SECRETS_KEY`, otherwise a `secrets.key` file drawn at random at first need in `RADIO_TLS_DIR`, next to the TLS private key, permissions 600. A dump of the database alone therefore does not give the secret key. With no key available, nothing is written in clear: saving is refused and the page explains it. A key that no longer decrypts (volume lost, another `RADIO_SECRETS_KEY`) is said and fixed by entering again; nothing goes out and nothing is deleted meanwhile. Several processes on one database (one pod per station) must share `RADIO_SECRETS_KEY`.

`--no-aircheck-s3` or `RADIO_AIRCHECK_S3=off` turn the service off for a launch: indispensable on a copy of the database, which would otherwise send to the production bucket, and purge there.

Address validation: http or https, without credentials, path or parameter; no redirect followed. The address being free by nature (no provider hard-coded), an administrator of the server can make requests go out to an internal address: this is accepted, the permission is that of the whole server and nothing of the response is copied.

### AWSSDK.S3 rather than a small SigV4 client

A home-made client would have less calling code than one might think, but it would have required writing signature, XML, pagination and retries, **without being able to try it on a real service in this project**. The SDK is proven against AWS and, in fact, against compatible services; our tests attack a fake service with the real SDK, hence the real network format. It weighs 2.3 MB (Apache-2.0), is loaded only if the storage is configured, and the server is not Native AOT.

Settings imposed by compatibility: `RequestChecksumCalculation` and `ResponseChecksumValidation` at `WHEN_REQUIRED` (otherwise CRC32 and `aws-chunked` that several services refuse), `UseChunkEncoding = false`, `DisablePayloadSigning` on https (no second read of the file to sign it, integrity goes through `Content-MD5` and TLS), `AllowAutoRedirect = false`. Address, region and path style come from the settings. Multipart upload from 64 MB, parts of 16 MB: an hour at 128 kb/s (57 MB) goes in one go, at 320 kb/s (144 MB) in chunks.

## Consequences

- Disk: for a station at 128 kb/s, 48 h of retention make about 2.8 GB instead of 41 GB, plus what a possible service outage accumulates. Keep enough to last several days of outage.
- Bandwidth: about 16 kB/s on average per station, plus the reading of the air-check recordings already gone, which goes twice through the server (bucket, then studio app). The service generally bills storage and egress.
- Listening to an hour that is only remote depends on the service: clear 503 if it is cut.
- The state shown comes from the process serving the page, like the alerts (ADR-0053): with one pod per station, each knows only its own.
- No new contract: same entry points, same fields. `SizeBytes`, `UsedBytes` and `FreeBytes` keep their meaning; `UsedBytes` and `FilesKept` count the disk.

## Known limits

- **Never tried on a real S3 service**: everything goes through a fake in-memory service (local Kestrel), http and https. The **Tester** ("Test") button is the first real try, to be done on each provider.
- The file of the hour in which the logger is suspended for a full disk stays "current" for it (`CurrentFile`) and goes out only when it resumes: a loss of space of one hour at most, and the right side of the error.
- Two servers on the same bucket, the same prefix and the same station code would overwrite and purge each other: one prefix per server (written on the page).

## Out of scope

- A screen to restore air-check recordings from the bucket: useless as long as they can be read through the server.
- Destinations other than S3 (SFTP, network disk): `S3ObjectStore` is the only one that knows the protocol.
- Panel in the Grafana dashboard: the metrics and the rule exist, the dashboard will follow the need.
