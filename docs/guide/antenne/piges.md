# Air-check recordings

**English** · [Français](piges.fr.md)

The server records the air hour by hour; the studio app lists these air-check recordings and downloads them, with no network share to mount. Retention (30 days by default, the legal minimum in
France) and quality (128 kb/s by default) are set from the studio app.

## Opening

**Piges** in the rail, or **Ctrl+G**. Viewing the list, listening, downloading and setting retention are four separate permissions (`piges.voir`, `piges.ecouter`, `piges.telecharger`,
`piges.regler`).

## The screen

- **State**: chip "EN COURS : 24/09 10h, 12,4 Mo" ("RECORDING: 24/09 10h, 12.4 MB", pulsing red dot) or "ARRÊTÉ" ("STOPPED").
- **Days** on the left (number of hours, size), **24-hour grid** on the right: size written out, **à venir** (upcoming) for future hours, **absente** (missing) for a past hour with no file,
  **INCOMPLÈTE** (incomplete) in amber (server restarted mid-hour), checkbox. The 24 hours fit at 1280 × 720.
- Summary: "4 heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir" ("4 hours recorded · 41.6 MB · 7 missing · 13 upcoming").
- **Télécharger la journée** ("Download the day") for the displayed day; **Tout cocher · Décocher · Télécharger (3)** ("Check all · Uncheck · Download (3)") in the checked-hours bar, with
  "3 heures cochées · 165,0 Mo" ("3 hours checked · 165.0 MB").
- **Downloads strip**: EN ATTENTE / 43 % / TERMINÉ / DÉJÀ LÀ / ERREUR (queued / 43% / done / already there / error), two at a time, an interrupted file resumes where it left off;
  **Ouvrir le dossier** ("Open the folder", the last folder remembered by the studio app).
- **Rétention et qualité ▸** ("Retention and quality ▸", collapsed): retention days, bitrate, estimate "128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours" ("128 kb/s ≈ 58 MB per hour · 41 GB for
  30 days"), disk usage; editable with the permission `piges.regler`.

The hour **currently** being recorded cannot be downloaded: it becomes available at the next round hour. Files are named `RADIO_2026-09-23_21h.mp3`. The screen refreshes every 60 s.

| Key | Effect |
|---|---|
| Ctrl+Shift+S | Download the checked hours |
| Ctrl+A | Check all the hours of the day |
| Ctrl+O | Open the downloads folder |
| F5 | Refresh |

## Quality and storage

The bitrate applies to the **next file** (next round hour); the current hour keeps its own and nothing is re-encoded. Retention is read by the next purge, never mid-hour: an entry that is too
short can be corrected before anything is erased.

| Quality | One hour | 30 days |
|---|---|---|
| 64 kb/s (voice) | ≈ 29 MB | ≈ 21 GB |
| 128 kb/s (recommended) | ≈ 58 MB | ≈ 41 GB |
| 192 kb/s (high quality) | ≈ 86 MB | ≈ 62 GB |
| 320 kb/s (maximum) | ≈ 144 MB | ≈ 104 GB |

Possible choices: 64, 96, 128, 160, 192, 256 or 320 kb/s; retention from 1 to 365 days. Downloads and setting changes are traced in the audit.

## Server side

One MP3 per local hour under `<root>/<STATION>/<yyyy-MM-dd>/<HH>.mp3` (`RADIO_LOGGER_ROOT`, by default `/var/lib/radio-server/logger`), lossless rotation at the hour boundary, purge by day, recording
suspended with an incident if the disk falls below 2 GB free. See [Airing history and royalty reports](../../reporting.md).

Decision: [ADR-0015](../../adr/0015-securite-antenne-logger-reporting.md), addendum "downloadable air-check recordings".
