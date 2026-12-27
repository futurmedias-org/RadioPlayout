# 24/7 on air: the server holds the air, the studio app drives it

**English** · [Français](antenne-24-7.fr.md)

The server is always there: it plays the air by default, takes over if a studio disappears, and keeps going even without its database. The studio app chooses at
sign-in whether it remote-controls the server or plays by itself.

## Two ways to work at the studio app

| | Remote control | Local studio |
|---|---|---|
| Who plays | the server | the studio app, on its sound card |
| Who broadcasts (encoders) | the server | the server stays in hot standby; the encoders send silence at real-time pace, the Icecast mount stays open |
| What the studio app does | it sends commands and shows the state pushed by the server | it runs the shared automation on its local engine |
| If the studio app disappears | nothing changes, the air goes on | the server takes the air back at the current time after the lease (5 s) |
| Use | standard studio, scheduling workstation | a studio that wants its own sound card (fader, short latency) |

The choice is made on the sign-in screen ("Télécommande : le serveur joue l'antenne ; ce poste la pilote" (Remote control: the server plays the air; this studio
app drives it) / "Studio local : ce poste joue l'antenne sur sa carte son" (Local studio: this studio app plays the air on its sound card)).

## The on-air lock

Only one source holds the air at a time. The lock is one row per station in the database, with a **lease** renewed by a heartbeat.

- **The server is the default holder**: a studio takes the air from it without formality, and the server goes into hot standby with a fade.
- **Taking the air from another studio** requires a forced takeover (permission `antenne.forcer`, recorded as an incident).
- **With no heartbeat for 5 s**, the server takes the air back at the current time with a fade-in (measured: 1.2 s after the client disappeared in the resilience
  test, lease reduced to 1 s).
- The other studio apps see who holds the air ("STUDIO … (lecture seule)" (STUDIO … (read-only))); their on-air commands are disabled, but they can
  still edit the playlist (insert, remove, move, recycle).

## What keeps the air up

| Failure | Behaviour |
|---|---|
| **Database lost** | The air goes on: the playlist is in memory, writes (playlist, history, incidents) are queued and replayed when the database comes back. The lock is never released. |
| **Server restarted** (watchdog, update, crash) | Docker or Kubernetes restarts it within seconds; it resumes **at the current time**: what should have played is skipped, and the item that should theoretically be on air restarts at its position. |
| **Studio gone** | The server takes over after the lease. If the studio comes back, it learns at the next heartbeat that it lost control and cuts its local sound. |
| **Missing or corrupt file** | Skipped with an incident; the other player is not affected (FFmpeg runs in a separate process). |
| **Dead air** (AUTO, server) | After 10 s below −50 dBFS: the "Silence" trigger of the actions, then the next item, then fallback filling, one step every 15 s. |
| **Scheduling stops** | Automatic generation every night up to D+14; an incident in the studio app if the horizon drops under 7 days. |
| **Local studio's network link cut** | The studio app keeps going on its cache, queues its airing history and pushes it when the link comes back. |

These scenarios are replayed by the integration tests (real audio engine, real files, injected database failure): see
[Development](../../developpement.md).

## An hour that holds to the second

The server also keeps the shape of the hour:

- **the top starts at 00:00** (±20 ms measured), preloaded 30 s before, the current track fading out ([Fixed times](../programmation/heures-fixes.md));
- **a gap before the top is filled by a music filler** ([Filler and fallback](../programmation/bouche-trou-secours.md));
- **the generated hour is 60:00 long, ad breaks included**, at −5 s / +10 s ([Air time and the full hour](../programmation/heure-complete.md)).

Decisions: [ADR-0008](../../adr/0008-automation-partagee-et-verrou-antenne.md), [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md).
