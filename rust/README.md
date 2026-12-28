# Radio Playout in Rust

**English** · [Français](README.fr.md)

A rewrite of the server and the studio app in Rust. The C# version in `src/` is the reference: the port keeps its behaviour, except for its bugs, which are fixed here only and listed below.

## Rules

- **Same contract.** Same routes, same JSON, same database, same environment variables, same commands. A C# client talks to the Rust server, and the other way round.
- **Same studio app, pixel for pixel.** The Rust client reads the `.axaml` files of `src/Client/Radio.Client.Desktop` and draws them with Skia, like Avalonia. A screen is
  not rewritten: it is loaded. The screenshots of the C# client are the reference.
- **Same tests.** Every C# test is ported with the same name, in `snake_case`. A building block is done when all of its tests pass. A test that is dropped is noted here with its reason.
- **One crate per C# project**, and one module per file: the original code is easy to find.
- Names in English, comments and messages in French, as in the C#. Comments that explain a rule are kept.
- No `unsafe` outside system calls and the real-time path, and always with a `SAFETY` comment.
- The real-time path of `radio-audio` does not allocate, does not lock and does no I/O.

## Progress

| Crate | C# project | Status |
|---|---|---|
| `radio-contracts` | `Radio.Contracts` | done |
| `radio-audio` | `Radio.Audio` | done |
| `radio-ui` | Avalonia (the part the client uses) | done ([architecture](crates/radio-ui/ARCHITECTURE.md)); the window has only been tried on Linux |
| `radio-automation` | `Radio.Automation` | done |
| `radio-server-data` | `Radio.Server.Data` | done |
| `radio-server-encoders` | `Radio.Server.Encoders` | done |
| `radio-server-core` | `Radio.Server.Core` | done |
| `radio-server-api` | `Radio.Server.Api` | done |
| `radio-server-host` | `Radio.Server.Host` | done: the `radio-server` program |
| `radio-client-native-audio`, `radio-client-audio` | `Radio.Client.NativeAudio`, `Radio.Client.Audio` | done; Windows output tried on a real Windows machine, through the sound output of the remote desktop; never tried with a physical sound card, nor ASIO, nor a microphone |
| `radio-client-core` | `Radio.Client.Core` | done, tried with the C# server and the Rust server |
| `radio-client-presentation` | `Radio.Client.Presentation` | done |
| `radio-client-desktop` (program `radio-post`) | `Radio.Client.Desktop` | done; screens compared with the C# in a real window, in demo mode and with the C# server, on Linux only; on Windows, the installer and the update from the C# client were tried by the CI; never with a real sound card |

## References produced by the C#

| Tool | What it writes |
|---|---|
| `tools/reference-contracts` | the JSON and function results of `Radio.Contracts` (`crates/radio-contracts/tests/golden`), compared byte for byte |
| `tools/reference-audio` | the mixing, fades and measurements of `Radio.Audio` (`crates/radio-audio/tests/golden`), compared sample by sample |
| `tools/reference-data` | the database (SQLite and MariaDB) filled then read back by the C#, and the audio file tags (`crates/radio-server-data/tests/golden`) |
| `tools/reference-encoders` | Icecast / SHOUTcast requests, FFmpeg arguments, now-playing, air-check recordings, simulated Stereo Tool chain (`crates/radio-server-encoders/tests/golden`) |
| `tools/reference-client-audio` | resampling, WAV / AIFF reading and NAudio conversions (`crates/radio-client-audio/tests/golden`), compared sample by sample |
| `tools/reference-automation` | JSON, schedulers, times, consoles and engine decisions over 170 scenarios (`crates/radio-automation/tests/golden`) |
| `tools/reference-scheduling` | generation, edits and loading of days on randomly drawn databases: 10 scenarios, 2,100 operations (`crates/radio-server-core/tests/golden/scheduling`) |
| `tools/reference-server-core` | S3 requests, Discord alerts, reports, secrets, mAirList handover, playlist and fallback (`crates/radio-server-core/tests/golden`) |
| `tools/reference-server-api` | a whole installation (accounts, sessions, keys), more than 850 HTTP and WebSocket exchanges of the C# server and its route table (`crates/radio-server-api/tests/golden`); `verify` makes the C# take over an installation written in Rust |
| `tools/reference-server-api`, `PageServer.cs` | 23 visits to the web administration: pages, redirects, cookies and log (`crates/radio-server-api/tests/golden/admin`), replayed by `admin_pages` in UTC |
| `tools/admin-captures.py` | the screenshots of the administration pages of both servers, compared pixel by pixel (Chromium) |
| `tools/reference-server-host` | the commands of the C# program: texts, exit code and the database left behind (`crates/radio-server-host/tests/golden`) |
| `tools/reference-client-core` | more than 280 requests of the C# client, `client.json`, themes, cart wall and logs (`crates/radio-client-core/tests/golden`) |
| `tools/reference-presentation` | what the demo stores render after the same gestures (`crates/radio-client-presentation/tests/golden`) |
| `tools/reference-clocks` | the plan of a clock and its texts, over 465 cases, including randomly drawn clocks (`crates/radio-client-presentation/tests/golden/clock_*.jsonl`) |
| `tools/reference-ui` | the capture and layout of a screen rendered by the real client |

## Rules between crates

- **JSON**: always through `radio_contracts::json`, never `serde_json::to_string` alone, whose bytes differ (`1.0`, accents). Options: `WEB` (WebSocket, client requests), `HTTP` (REST responses), `FILE` (settings files), `STORED` (JSON columns of the database), `DEFAULT` (audit details).
- **Exchanged types**: declared with `record!` and `wire_enum!`.
- **Dates**: `radio_contracts::DateTime`, which keeps the C# distinction between UTC and unspecified (it decides the final `Z`).
- **Audio**: one shared `Arc<AudioEngine>`; each consumer calls `subscribe_events()` for itself. Give a player back with `release_player`. Durations in `radio_audio::TimeSpan` (.NET truncation). No `panic = "abort"`: the engine isolates a faulty player with `catch_unwind`.
- **Database**: see the example and the "EF Core → here" table at the top of `radio-server-data`. One operation, one `db.context()`. The block of `transaction!` may be replayed: it re-reads its data. Bulk `update` and `delete` do not increment the sync versions: call `mark_changed`.
- **Encoders**: rules at the top of `radio-server-encoders`. Objects must be created in a multi-thread tokio runtime; `spawn_blocking` for `AudioLogger::rotate`, `StereoToolEngine::dispose` and `SignalRouter::dispose`.
- **Client sound**: `radio-client-native-audio` loads, at run time, the same `radioaudio` library as the C# (`native/radioaudio`, binaries in `src/Client/Radio.Client.NativeAudio/runtimes`). Ship it next to the executable, with its licence, and keep it when `src/` goes away.
- **Interface**: Skia is pinned to version m88, the one of SkiaSharp 2.88.9 (`vendor/skia-bindings`); a newer version changes rounded edges. There is no precompiled Skia m88 for Apple-silicon Macs or for Linux ARM. In a screen test, `ui.take_binding_failures()` must be empty.
- **Automation**: rules at the top of `radio-automation`. The playlist lock is not reentrant; a subscriber does not stop the engine from inside an event; `ActionEngine` is created in a tokio runtime.
- **Server core**: rules at the top of `radio-server-core`, with the order in which a station is created and stopped. After writing the S3 settings or a webhook, call `refresh`.
- **API**: rules at the top of `radio-server-api`. No route without an access decision; a permission is always read through `AccessService`, never from a token.
- **Numbers**: `text::fixed` is the .NET `0.0` format; `F1` is Rust's `{:.1}`. The two do not round the same way.
- **HTTP**: cargo merges the reqwest options of all crates. A server client calls `no_gzip`, `no_brotli` and `no_deflate`.
- **Client screens**: rules and example at the top of `radio-client-presentation`. A screen is added through `ScreenModules`, without touching the shell.
- **Studio client**: rules at the top of `radio-client-core`. An `async fn` does nothing before `spawn`; events arrive on the network or automation thread. Closing a session does not hand the air back: `can_close`, then `release_air`. TLS session resumption stays off, otherwise the certificate fingerprint is no longer checked.

## C# tests not yet ported

To be taken up with the crate they depend on.

| Test | Waits for |
|---|---|
| `VoiceTrackMacTests`, cursors, contrasts, context menus of the library | `radio-client-desktop` |

## Accepted differences from the C#

- A required text, list or object that is missing or null reads as empty, not null.
- A date with an offset (`+02:00`) is converted to UTC, not to the machine's local time.
- `1e999` is rejected instead of being read as infinity.
- Time zones are IANA names, not Windows identifiers.
- A text cut in the middle of an emoji loses the whole emoji.
- Audio tags: a few durations and bit rates are more accurate than TagLibSharp (list in `crates/radio-server-data/tests/tag_reader.rs`).
- An unreadable `trustedServers` in `client.json` becomes an empty entry; the C# stops. A null text there is read back and rewritten as `""`.
- An HTTPS server whose key is P-521 is rejected.
- Alerts: the technical name of a database error differs. So do the texts of the XML and JSON readers.
- Reports: when airings are tied, the order may change.
- S3: different technical headers (`User-Agent`, `Expect`). An accented host name stays in punycode.
- A voice recording is a single transaction: the sync number advances by one instead of two.
- An unreadable event or action list is skipped, as on the air.
- API: no `Server: Kestrel` header, `Content-Length` instead of a chunked body, 401 instead of 403 for a body of the wrong type without a token, 415 for JSON that is not UTF-8. The QR code has the same content, drawn differently.
- API: 404 where the C# gave an empty 500 error; 400 or 413 for a damaged or too large upload. WebSocket without compression.
- Metrics: no `dotnet_*` series (the Grafana garbage-collector panels stay empty); `process_*` on Linux only.
- Server logs: no stack trace and no colours.
- Web administration: a form that is too large gives 413; the anti-forgery token is read only from the form; a very long message is shortened.
- API: at most 64 KB for a login body, 4,096 connections per port. Audit log dates are written `YYYY-MM-DD` or `MM/DD/YYYY`.
- Client: a menu or a drop-down list does not go outside its window. No macOS menu bar.
- Client: a greyed-out command never runs. A few technical details of network, disk and JSON errors differ.
- Client: the old voice recording is handed back before the new one opens. Files and sound cards are read off the interface thread; keys typed in the meantime are kept.
- Client: the "read-only" notice follows live permissions. If a badly typed time prevents closing a clock, the reason is shown.

## C# bugs fixed here

| C# bug | Here |
|---|---|
| MariaDB deadlock while incrementing versions: the error is swallowed, the save is announced but lost | the transaction is replayed |
| `load()` during the block where an item starts or ends: the player may stay stuck | the new item is kept and will go out |
| Missing audio data: never reported (`Underrun`), so no "player underrun" incident | reported, at most once per second of playback |
| Report summary: most-aired titles and artists empty (`{}`) in the API | `{"artist","title","plays"}` and `{"artist","plays"}` |
| Titles close together: now-playing exports written at the same time, an old title may stay displayed | exports in order, stale ones are skipped |
| Air-check recording: if the file for the hour does not open, nothing more is recorded until the next hour, with no message | retry every 10 s, with a warning then a resume line |
| Now-playing webhook too slow: failure never logged | logged |
| SHOUTcast connection test, mount point 0 or negative: wrong port tried | same port as the broadcast |
| Title sent to a stopped encoder: exception | ignored |
| External processor that cannot start: FFmpeg stays running | it is stopped |
| ASIO: after a refused start, the next ones do nothing, with no message | a new try is possible |
| WASAPI: microphone unplugged during a take, the client closes; after a first failed start, no more takes | error returned, a new try is possible |
| WASAPI: output unplugged, the restart does nothing | it restarts |
| AIFF files: 8-bit read backwards, click at the end, some files rejected | read correctly |
| Resampled file: leftover of the old position after a seek | restarted from scratch |
| An unreadable file can make the title loaded right after it skip, though it is fine | the error is attached to its own file |
| Handover on "upcoming hooks": the item is lost | handed back first |
| Looping bed: it stops at the end of the file after a handover or a restart | it keeps looping |
| An event with an unreadable time makes all the following ones disappear | they are kept, the bad one is reported |
| Looping cart whose file disappears: one incident every 10 ms | a single incident |
| Cart wall closed: its players are never given back | given back |
| Taking the air interrupted after the server agreed: the lock stays taken and nobody broadcasts | the lock is given back |
| Taking the air: while the first tracks are copied, the lease is not renewed and the air may be lost | renewed |
| Reply to a heartbeat sent before taking the air: read by the server as "air taken back" | ignored |
| Air taken back by the server: the client engine fades out without ever stopping; a deferred stop can cut a newer engine | it stops, and stops only itself |
| New connection: the old link may mark the new one disconnected | ignored |
| `client.json`: two shortcuts that differ only by case, or a null `detachedScreens`, lose the settings | settings kept |
| Broadcast or voice log cut by a power failure: the next line is lost too | kept |
| Session: old token deleted before the vault is written; temporary file readable by others; token left active after a failed resume | fixed |
| Linux: if the data folder does not exist, the settings go to a relative folder | full path |
| Shared download: whoever asked first cancels, and the others fail | it continues as long as someone is waiting |
| Audio cache: a file bigger than the limit is deleted right after its copy | kept |
| WAV with a damaged `fmt ` chunk: no waveform | read anyway |
| Voice recording on a full bus: microphone and first player kept | given back |
| Cart wall: if the local copy cannot be written, a playback or an upload that succeeded fails | simple warning |
| Generation: a title of zero duration makes it loop forever | it stops and reports it |
| List code compared as typed: `" main "` creates a second list MAIN | compared in its stored form |
| Placing, filling or clearing a voice overwrites an hour changed in the meantime | refused |
| Two simultaneous voice recordings of the same name overwrite each other | two files |
| Hour recalculated or reloaded in several writes: a failure in the middle leaves an ad break marked "integrated" that nobody airs | one transaction |
| MariaDB: a replayed generation gives a different draw for the same seed | same draw |
| Playlist: gain, intro, outro and title edited but never saved | saved |
| The server and a studio can take the air at the same moment | only one |
| Silence: the emergency filler moves to the next title even if the sound is back | it checks |
| Fallback: an output stays open after a failed start; a removed station may keep broadcasting | closed |
| Log: an operation that fails blocks all the following ones; a refused save may be announced as successful | discarded; reported |
| Deleting a track: announced as failed although it is done, if scheduling then fails | successful, with a note |
| S3 air-check recordings: an unreadable folder of one station stops the copy of all; an empty or HTML list is taken for "no file" | the others continue; error |
| Alerts: a start date in the future silences them; the refusal of an old address blocks the new one for 10 minutes | fixed |
| XML report: a control character makes the export fail | removed |
| The house Icecast: it overwrites a manual output named `web-auto` | `web-auto-2` |
| Listeners: `/live` is confused with `/jazz/live` | exact mount point |
| mAirList import: the penalty is multiplied by 10 at every import; duplicate keys make it fail | kept; the first counts |
| Upload of a file with a name that is too long: 500 error and a leftover on disk | cleanly refused |
| `secrets.key` stays empty if the disk is full when it is created | deleted |
| Login: the response time reveals whether an account exists | same duration |
| Login: attempts sent together get past the attempt limit | counted from the start |
| A password stored empty accepts any password | refused |
| MariaDB: "jose" edits their own permissions by writing "josé" | refused |
| A session can resume after a simultaneous disconnect | refused |
| A duration that is too large in the settings stops the server | clear error |
| Audit: line lost if the typed name is too long (MariaDB); a client can write fake lines to the log | kept; impossible |
| Two simultaneous first starts create two login secrets | only one |
| Generation at startup (SQLite): it keeps the database to itself for the whole calculation, and the heartbeats of a studio on the air are refused for up to two minutes | the calculation runs without blocking the database |
| One more hour can be generated after the stop order | immediate stop |
| `PUT /rules/categories` accepts the category of another station | refused |
| Stereo Tool: session cookies are passed on to its interface, and its link stays open when the permission is removed | neither of the two |
| Event import with damaged XML, or `/log/generate` with an empty body: 500 error | 400; no hour generated |
| API port already taken: the server keeps the air without the API | air handed back, the program stops |
| Commands: value ignored for `station set --auto-generate*` and `encoder listen --source-timeout`; documented argument order of `program` refused | read; both orders accepted |
| Web administration: a message identical to the previous one, not yet read, disappears | displayed |
| MIC button: wrong key shown at launch if it was changed | the right one |
| Demo: durations over one hour truncated, "LOG MODIFIÉ" shown wrongly, fixed time lost when removing titles | fixed |
| LOG: the late response of an old day or another list replaces what is displayed; duplicate lists; selection and expanded blocks lost during a reload | ignored; only once; kept |
| Clocks: a huge time becomes negative; copying a condition loses the titles of its cases; titles never reloaded after a failure | refused; kept; reloaded |
| Weekly grid: after choosing another list and keeping its changes, "Enregistrer" ("Save") writes to the wrong list | to the right one |
| Weekly grid and rules: what is edited during a save is marked saved without being sent | stays to be saved |
| Sequences: confirming a removal after switching sequence marks the wrong one as modified | the right one |
| Campaigns: ticking "terminées" ("finished") or opening another campaign during a save loses the changes; summary shown under the wrong campaign; a period up to the year 9999 freezes the screen | fixed |
| Settings: a sound card absent from Deck B is erased on save; "non enregistré" ("not saved") shown wrongly | kept, "(absent)"; fixed |
| Marker and mix editors: a preview that is impossible does not say why; "Marqueurs indisponibles" ("Markers unavailable") immediately erased | says why; kept |
| Air-check recordings: retention period unreadable and playback impossible without a message | displayed |
| Detached windows: their position is erased by a later save | kept |
| Library against a real server: fixed columns are squashed to 20 pixels, because titles arrive after the screen | their normal width |
| LOG: the chosen time is not placed at the top | at the top |
| Mix editor: "Appliquer et fermer" ("Apply and close") greyed out although the segue is loaded | active as soon as it loads |
| Voice: skipping, stopping or abandoning during the upload loses the take; an import over a take leaves the old file | kept; deleted |

## Decided changes

Here, the C# client or server did what was intended; the Rust version does otherwise, on purpose.

| C# | Here |
|---|---|
| Switch to winter time: `01.mp3` contains two hours of air | One file per real hour: `02.mp3`, then `02b.mp3` for the second 02:00 hour, "02h bis" box in the air-check recordings. A C# client does not show this box. In the API, it is hour `24` |
| `{duration}` loses the hours in broadcast titles: `1:05` for 1 h 01 min 05 s | `1:01:05` |
| Sound card unplugged or blocked: nothing warns the operator | After 2 seconds without sound: banner, "SORTIE SON COUPÉE" ("SOUND OUTPUT CUT") in the status bar, a line in the log. The return of the sound clears it |
| ASIO driver that asks for a restart (buffer size changed in its panel): accepted, then ignored | The output is reopened with the new settings, with a very short gap |
| Library: a click on a column header never sorts | It sorts, a second click reverses |
| "Dupliquer" ("Duplicate") a modified campaign or sequence loses the changes | The client asks first |
| Closing the client loses unvalidated markers, a mix or a voice, or a voice placed then edited, without asking | The client asks first, and goes back to the screen concerned. Same when changing the air |
| After a handover, the playlist stays where it was | It goes to the track on the air: on connection, when the server comes back, and when the air passes from the client to the server or the other way |

## Behaviours kept, to be decided

Changing them would alter files, or what the listeners or the operator see.

- **Title templates**: a `{title}` written in an artist name is replaced too.
- **Missed event**: the tolerated delay is counted from the planned time, not from the trigger time.
- **"Lancer une liste"** ("Start a list"): counted as executed even if the list does not exist or is refused.
- **"Commande" ("Command") line at the head of the queue**: after a handover, it is marked "dépassé" ("overrun") and never runs.
- **Looping bed**: after a restart, it is not resumed if it has already played longer than its file.
- **Webhooks close together**: they may arrive out of order.
- **Client audio cache**: two server files that differ only by case share one copy; a resumed download does not check that the file has not changed.
- **Air handed back**: the title that is fading is not written to the broadcast log.
- **Broadcast log batch refused by the server**: it blocks the queue, the link stays "degraded".
- **Damaged `client.json`**: replaced by the default settings, without a message.
- **Voice file whose name contains `"`**: the upload fails (macOS, Linux).
- **Scheduling**: a genre and a mood with the same text share a reserve size; the history ignores the separation of titles; a free voice inserted recalculates the hour without the ad breaks of the events; a refused import leaves an empty hour.
- **Deletion**: a deleted station leaves its archived air-check recordings and its name in the webhooks; deleting an original promotes all its copies.
- **Durations**: "Retour du son après mm:ss" ("Sound back after mm:ss") loses the hours; alerts say "60 s" and not "1 min".
- **A studio taking the air**: the title that is cut has no line in the broadcast log.
- **mAirList**: a negative penalty stops the import halfway; script names are cut at `/`.
- **Attempt limit**: in IPv6, counted per exact address and not per `/64` network.
- **Grafana dashboard and `docs/kubernetes.md`**: they still cite the `dotnet_*` metrics.
- **Web administration files**: compiled from `src/Server/Radio.Server.Api/Admin/Assets`, to be moved when `src/` goes away.
- **Marker editor**: the dotted line that follows the mouse is invisible.
- **Cart wall**: after a page is added, a key can still play a cart from the old page.
- **Choosing a cart**: Enter before the search ends places the old line.
- **Library, search**: the first page is requested twice at opening; an outdated search can still show its error; a reloaded row loses its secondary categories and its dates.
- **Library, folders**: an unreadable subfolder makes the whole dropped folder be ignored; "empty" takes secondary categories into account only to hide a folder, not to grey it out.
- **Duplicated campaign**: it cannot be saved until a field has changed.
- **Typing during a save** (clock, sequence, campaign): replaced by the saved version.
- **Scheduling permissions**: read once, when the screen opens.
- **Importing an hour**: "Les 1 élément de l'heure" ("The 1 items of the hour").
- **"Enregistrer dans les deux titres"** ("Save to both titles"): announced as done even if some lines are refused.
- **Shifting a placed voice during its replay**: the replay continues, whereas the voice editor stops it.
- **"Vider le cache"** ("Clear the cache"): only the files at the first level.
- **On-air playlist**: after a handover, the line the server was playing stays "ON AIR".
- **Columns already saved too narrow by the C# client**: not repaired.
- **Console**: the learning text mentions a list that does not exist.
- **Help**: the list of third-party licences is the C# one.

## Checking

```bash
cd rust
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace   # one test opens a real window; without a display: xvfb-run -a cargo test --workspace
```

The studio client against a real C# server (`dotnet publish src/Server/Radio.Server.Host`), with .NET and FFmpeg:

```bash
RADIO_CSHARP_SERVER=…/radio-server.dll cargo test -p radio-client-core --test live_server -- --ignored --test-threads=3
```

The same test against the Rust server, without .NET:

```bash
cargo build -p radio-server-host
RADIO_RUST_SERVER=$PWD/target/debug/radio-server cargo test -p radio-client-core --test live_server -- --ignored --test-threads=3
```

After a dependency change, rewrite the list of shipped libraries ([THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)):

```bash
python3 tools/notices.py
```

The Docker image of the Rust server, in place of the C# image, with the same settings and the same database (from the root of the repository). Back up the database before trying it on a real installation:

```bash
docker build -f rust/Dockerfile -t radio-server-rust:local .
cd deploy/docker && SERVER_IMAGE=radio-server-rust:local docker compose up -d --no-build
```

The whole client against the C# server (login, taking the air, cut, second factor, station changes):

```bash
RADIO_CSHARP_SERVER=…/radio-server.dll cargo test -p radio-client-desktop --test live -- --ignored
```

Open the client, without a server or with a separate settings folder:

```bash
cargo run --release -p radio-client-desktop -- --demo
cargo run --release -p radio-client-desktop -- --settings-dir /tmp/essai
```

The server tests with MariaDB, and those where the real C# server takes over an installation written in Rust. Without these variables, they verify nothing and count as passed:

```bash
dotnet build tools/reference-server-api -c Release
RADIO_TEST_MARIADB="Server=127.0.0.1;Port=3306;User=root;Password=" RADIO_REFERENCE_API=…/Radio.Server.Tests.dll cargo test -p radio-server-api
```
