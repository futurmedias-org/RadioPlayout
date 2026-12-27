# ADR-0053 — Discord alerts through webhooks, set from the web administration

**English** · [Français](0053-alertes-discord.fr.md)

**Date**: 2026-11-05 · **Status**: Accepted · **Contract**: unchanged (no API on the studio app side)

## Context

An operator wants to learn about an outage without having a screen open: silence on the air, output cut, Stereo Tool on fallback, generation failing. The server already knows all
of this (incidents, health, encoder state, hosting state from ADR-0049), but only for whoever is looking at a studio app or at the administration.

Discord is the requested channel. A webhook is free, needs no service account, and an address is enough. Three risks follow:

- **The air must never depend on Discord.** A network call in an air thread, or a queue without a limit, would turn a Discord outage into an air outage.
- **A webhook address is a secret** (whoever knows it writes in the channel), and it is typed by a human: it is a door to outgoing requests from the server.
- **An oscillating outage must not drown the channel**: an output that drops every minute would make hundreds of messages, and Discord would end up refusing.

## Decisions

### Several webhooks, in the database

Table `AlertWebhooks`: name, address, active, stations (codes separated by commas; empty = all, including those created later, like `Users.AllowedStations`), chosen events,
minimum severity, grouping delay. This lets outages go to a technical channel and the rest elsewhere.

EF migration `AlertWebhooks` on MariaDB. SQLite has no migrations (ADR-0007): `EnsureCreated` for a new database, `CREATE TABLE IF NOT EXISTS` in `InitializeSchemaAsync`
for an existing database, like `SyncVersions`.

### The catalogue is one line per event

`AlertEvents` (`Radio.Server.Core/Alerts/AlertCatalog.cs`): stable key (kept in the database), label, severity, explanation, end title if there is an end, confirmation. The page, the filter, the
grouping and the message follow from it: a new event is one catalogue line and one `AlertSignal` where it occurs.

| Key | Event | Severity | End announced | Confirmation | Source |
|---|---|---|---|---|---|
| `silence` | Silence on the air | Critical | Sound back | 5 s | `SilenceDetector`, only if the server holds the air |
| `station-panne` | Station down | Critical | Station back on the air | 10 s | startup failing, waiting for a place (ADR-0049); `audio` health check down |
| `station-arret` | Station stopped | Warning | Station restarted | 10 s | hosting state: deactivated, deleted, removed from the list |
| `sortie` | Output disconnected | Critical | Output reconnected | 20 s | `EncoderStatusDto`: reconnecting, down, blocked |
| `traitement` | Stereo Tool out of processing | Warning | Stereo Tool active again | 20 s | `ProcessingState`: raw fallback, bypass |
| `piges` | Air-check recordings interrupted | Warning | Air-check recordings restored | 30 s | `logger` health check |
| `base` | Database unreachable | Warning | Database restored | 30 s | `base` health check |
| `secours` | Fallback stream without a source | Warning | Fallback stream ready again | 30 s | database outputs of the covered stations (`RADIO_SECOURS_STATIONS`, ADR-0051), every 10 s |
| `fichier` | Unreadable file | Warning | — | — | `fichier` incidents noted by the server |
| `generation` | Generation failing | Warning | Generation succeeding again | — | `AutoGenerationService` |
| `horizon` | Few hours scheduled in advance | Warning | Scheduling planned again | — | `AutoGenerationService`, its existing threshold (`alertDays`) |
| `demarrage` | Server started | Information | — | — | `run` |

The event titles above are the French texts of the Discord messages ("Silence à l'antenne", "Retour du son", "Station en panne"…); the English wording here is only a gloss.

Silence counts only if the server holds the air: on hot standby, its bus is mute by construction, it would be a permanent false alert as soon as a studio has the hand. A
station stopped on purpose is an event apart from the outage: it must not wake someone who asked only for the critical ones.

A studio app's incidents do not become alerts: `POST S/incidents` accepts free text from any presenter, who must not be able to write in an operations channel.

### Nothing in the air path

- `AlertHub.Raise`: a write to a bounded queue (1,024 signals, the oldest discarded and counted). No caller waits for the network, the database or Discord.
- `StationAlertWatcher` observes the stations (`IStationRuntimeObserver`), beside them: it reads once per second, in its own task, states already published, and signals only
  changes. `StationHost` received only one property. The only thing called from an air thread is the `IncidentRaised` handler, which does only `Raise` and catches everything.
- The hub loop reads the signals, filters, groups, and hands the messages to **one task per webhook**, each with its bounded queue (64 messages, the oldest discarded and logged):
  a failing webhook does not delay the others.
- A send: 5 s at most, never a redirect, at most 4 tries (1 s, 3 s, 10 s between them for a passing failure), then a logged abandon. `429`: nothing more before the end of
  `Retry-After` (header, otherwise `retry_after` of the body, otherwise 5 s); beyond 2 minutes the message is abandoned but the pause is still respected. Quota exhausted announced by
  `X-RateLimit-Remaining`: same pause, without waiting for the `429`. Definitive refusal (`401`, `403`, `404`, other `4xx`): no new try, 10 minutes of silence towards this webhook so as not to
  insist with Discord (a corrected address lifts the pause).
- The webhooks are kept in memory, re-read every 30 s in a separate task (right after a change in this process). A database that is down does not prevent announcing
  that it is down. A missing table (migration not yet run) gives one log line, nothing more.
- At shutdown, the alerts stop first (the stopping of stations is not an outage) and leave 3 s for pending messages, in parallel: the stopping of the air does not wait for Discord.

### Anti-spam

One state per webhook and per (station, event), in `AlertGrouper`, with no clock of its own (testable). With D the webhook's grouping delay (300 s by default, from 30 to 3,600):

- The first announcement goes out on the next turn (1 s), after the catalogue's confirmation for a problem that has an end. Everything that arrives in the same turn makes a single message: ten outputs
  that fall with their stream server, one message.
- A brief, isolated problem (under its confirmation) is never announced: a reconnection of a few seconds is not worth a message. But three within D, yes: it is an oscillation.
- The end of an announced problem goes out after a stabilisation of 30 s (D at most), with its duration, from the real start of the problem: "Retour du son après 2 min 10" ("Sound back after 2 min 10"). The end does not wait for D.
- At most one announcement (start, new, one-off facts) per D for the same key; the rest is counted and summarised in the next message. A problem that occurs and resolves during D is
  summarised at the end of D. An outage that oscillates every minute makes one announcement, its end, then one message per D instead of sixty in an hour.
- Several subjects of one event (the outputs) are a single problem: the end goes out when all have come back.

The pending messages of one webhook go out in a single Discord message (5 embeds, 5,500 characters at most; a single embed is limited to 1,500 characters of description).

A server that restarts in a loop has no state left in memory: the date of the last startup announcement is kept in the database (`alerts.lastStart:*`), restarts less than 5 minutes apart
are counted and summarised in the next message.

### Secret and safety

- **Strict validation** (`DiscordWebhookUrl`): the typed text must match in full `https://{discord.com,discordapp.com, and their ptb. and canary. variants}/api/webhooks/{id}/{token}`.
  No credentials, no port, no query, no fragment, no traversal. The only way to send goes through this type: there is no option to relax the rule. A value edited by hand in the
  database is ignored when re-read, never called. The tests reach a fake local Discord by injecting the HTTP client, without touching the validation.
- **No redirect followed**: it would lead outside the valid hosts.
- **The address stays in the database.** It is neither encrypted (the key would be in the same database, like the source passwords of ADR-0041), nor shown again: the administration view
  (`AlertWebhookView`) does not contain it, only its masked form (`https://discord.com/api/webhooks/…8899/••••••`). Write-only field, the typed text never comes back in the page,
  even after an error. An address pasted in the name field is refused without being copied. The log and the audit know only the name of the webhook, and "address modified".
- **Message content** (`AlertText.Clean`): file paths reduced to the file name, addresses and IPs masked, mentions neutralised twice (empty `allowed_mentions`, and an invisible character
  after `@`). The texts are written for the occasion: neither the ffmpeg error (which may contain the stream address and its password), nor the name of an exception.
- **Page reserved for the administrator of the whole server** (`PolicyServerAdmin`): a webhook can cover all the stations, an administrator limited to some does not have access.

### Who sends

The process that runs the air, and only it: `radio-server run` creates the hub. A one-off command does not send any, nor does the fallback process. With one pod per station
(ADR-0042), each announces only its station; `RADIO_STATIONS`: one process for all. `--no-alerts` or `RADIO_ALERTS=off` turn it off for a launch, useful for a test on a copy of
the database: without this, this copy would send into the production channels.

An event of the whole server (startup with several stations) passes the station filter of all the webhooks: its message names no station, only their number.

### Addendum of 2026-11-05: an event added to the catalogue

The webhooks' filter is a list of ticked events: an event added later would reach no existing channel, and nobody would know. An event added after publication (`OnByDefault`, today `secours`) is therefore received by every webhook that has not refused it. Unticked then saved, it is kept in the form `!secours` in `AlertWebhooks.Events` (`AlertEvents.ToStored`, `ChosenBy`), without a migration: an earlier version does not know this code and ignores it. The webhook's minimum severity still applies: a channel limited to critical does not receive this Warning event.

## Consequences

- Page **Alertes** ("Alerts") in the web administration; `docs/administration-web.md`. HTTPS outbound (TCP 443) to Discord to open if `networkPolicy.egress` is filled in (`docs/kubernetes.md`).
- The send state shown (last send, last failure) is that of the process serving the page, in memory: with one pod per station, it says nothing about the sends of the other pods.
- After a restart, the grouping starts from zero: a problem that is still there is announced again. One more message was preferred to one more state in the database.
- A webhook added during an outage learns of this outage only at its next transition.

## Out of scope

- Periodic reminder of a problem that lasts: a two-hour silence makes one message at the start and one at the end. To be added if the need appears, the grouper lends itself to it.
- Takeover of the air by the server after the loss of a studio, and the other kinds of incidents: a kind of incident becomes an event by one line in `StationAlertWatcher.IncidentEvents` and one
  catalogue line.
- Other channels (Slack, email): `DiscordWebhookClient` and `DiscordAlertMessage` are the only ones that know Discord.
