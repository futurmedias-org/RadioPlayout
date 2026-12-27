# Broadcast log and royalty reports

**English** · [Français](reporting.fr.md)

The broadcast log (as-run) is written by the air (the server or the studio that holds the air) in the `AsRun` table,
one row per item actually aired (UTC start time, duration played, source, "cut" note where applicable).
The exports cross it with the library for rights data: author, composer, publisher, label, ISRC.

Server restart during a track (addendum to ADR-0008 of 2026-10-03): the resumed track counts **once** (same start, hence same
key), written at its end with the duration actually aired (without the gap of the outage) and the note "repris après redémarrage (arrêt de 6 s)" ("resumed after restart, 6 s outage");
a track that is not resumed (end too close, fixed time passed during the outage) is written on resumption with the note "interrompu (redémarrage)" ("interrupted (restart)")
and the duration aired up to the outage.

With the fallback stream (addendum to ADR-0051 of 2026-11-08), the fallback writes nothing: what it played in full during the outage is
not in the log (playlist row marked "passé pendant l'arrêt (flux de secours)" ("played during the outage (fallback stream)"); one incident per row, durable, with its type and its
scheduled time: "Passé pendant l'arrêt (flux de secours) : publicité « … », prévu à 21:30:49", to be cross-checked for proof of airing). The track
that the server joins part-way through is written once, with the duration aired by the server and the note "repris à 0:02 après
redémarrage (début pendant l'arrêt)" ("resumed at 0:02 after restart, started during the outage"). No track is counted twice.

## Commands

```bash
radio-server report summary RADIO 2026-09-01 2026-10-01
radio-server report export RADIO 2026-09-01 2026-10-01 --format sacem --out /var/lib/radio-server/exports
radio-server report export RADIO 2026-09-21 2026-09-22 --format xml
```

Dates are local days of the station (end bound excluded). Without `--out`, the file is written in the current folder
under the name `<station>-<format>-<yyyymmdd>-<yyyymmdd>.csv|xml`. In a container (read-only file system), pass `--out` on the
data volume, for example `/var/lib/radio-server/exports`, then retrieve the file (`docker compose cp`, `kubectl cp`).

## Formats

All the CSVs: separator `;`, UTF-8 **with BOM** (French Excel), CRLF line endings, fields containing `;` `"` or a line break
in doubled quotes. The royalty reports contain only music (`Kind = Music`); the generic CSV and XML
contain everything (jingles, ads, news, voice tracks).

| Format | Columns | Dates | Duration |
|---|---|---|---|
| `csv` | DebutUTC, DebutLocal, Type, Titre, Artiste, Auteur, Compositeur, Editeur, Label, ISRC, DureeJouee, DureeElement, Source, Note | `yyyy-MM-dd HH:mm:ss` | `hh:mm:ss` |
| `sacem` (France) | Date, Heure, Titre, Interprete, Auteur, Compositeur, Editeur, Duree, ISRC, Label | `dd/MM/yyyy`, `HH:mm:ss` | `hh:mm:ss` |
| `sabam` (Belgium) | Datum/Date, Uur/Heure, Titel/Titre, Uitvoerder/Interprete, Auteur, Componist/Compositeur, Uitgever/Editeur, Duur/Duree (s), ISRC, Label, Radio | `yyyy-MM-dd`, `HH:mm:ss` | whole seconds |
| `suisa` (Switzerland) | Sendedatum, Sendezeit, Titel, Interpret, Autor, Komponist, Verlag, Dauer, ISRC, Label, Sender | `dd.MM.yyyy`, `HH:mm:ss` | `hh:mm:ss` |
| `xml` | `<asrun version="1" station fromUtc toUtc timeZone><entry startedUtc startedLocal kind><title/><artist/><author/><composer/><publisher/><label/><isrc/><playedMs/><durationMs/><source/><note/></entry>…` | ISO 8601 | ms |

Rights societies accept tabular reports; these templates use the columns they ask for, in a readable order. If a portal requires an exact template (headers, codes),
adjust it here (`ReportService.Export`): it is pure rendering, and tested.

## Missing data

`report summary` counts the music tracks aired without an author, composer or ISRC (`MissingRightsData`). File tags provide the composer (TCOM) and the ISRC (TSRC) when they
exist; the lyrics author is not in the generic tags: it is entered in the library (`Author`, `Composer`, `Publisher` fields, never overwritten by a new scan).
The mAirList migration (milestone 13) will take these fields from the existing database when they are there.

## Retention

The log is never purged automatically. The air logger (audio logger) keeps 62 days by default, one MP3 file per local hour: `<root>/<station>/<yyyy-MM-dd>/<HH>.mp3`.
