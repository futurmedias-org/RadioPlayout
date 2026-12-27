# The library on the server side

**English** · [Français](mediatheque-serveur.fr.md)

The server holds the library: it scans folders (roots), reads the tags, analyses loudness and markers, and keeps the waveforms
in the database. A station has categories in a tree; each scan root has a default category.

## Stations

Several stations can live in the same database; an item belongs to **one** station (the same file for two airs gives two
items, with independent markers and history).

```bash
radio-server station add RADIO "Ma Radio" --tz Europe/Paris
radio-server station list
```

## Categories

Categories form a tree ("1 MUSIQUE › 3 Hit"), with a **kind** (family) and a colour. Create them **before** the roots:
a root refuses an unknown category code.

```bash
radio-server category add RADIO MUSIQUE "Musique" --kind Music
radio-server category add RADIO CURRENT "Nouveautés" --kind Music --color #3B82F6
radio-server category add RADIO ID "Identifiants" --kind Id
```

Kinds: `Music`, `Jingle`, `Ad`, `News`, `Voicetrack`, `Bed`, `Sweeper`, `Id`. The mAirList migration creates the full tree from the
mAirList folders.

## Roots and scanning

```bash
radio-server root add RADIO /srv/audio/musique --kind Music --category CURRENT
radio-server scan RADIO                        # all the roots of the station
radio-server scan RADIO /srv/audio/radio/Musique --parallel 4
radio-server scan RADIO --keep-metadata        # after a migration: do not overwrite curated titles and artists
radio-server stats RADIO                       # counters, missing files, analysis
radio-server search RADIO "zaho eclairs"
radio-server analyze fichier.flac             # loudness and markers without a database
```

| The scan | |
|---|---|
| Walk | recursive (`--no-recursive` on the root to avoid it); hidden files and "._x.mp3" (Mac) are ignored |
| Tags | ID3, Vorbis, MP4, ASF; composer and ISRC when they exist |
| De-duplication | by content fingerprint (size + first 256 KB + last 256 KB), within the station |
| Missing files | **marked, never deleted** |
| Analysis | EBU R128 loudness (integrated, LRA, true peak, ReplayGain at −18 LUFS), start / end at −50 dBFS, outro and segue by a 9 dB drop, hook (the 10 most energetic seconds), waveform (one byte per 20 ms, 15 KB for 5 min) |
| Robustness | an error on one file never stops the scan; FFmpeg analyses in parallel, writes in batches |
| Options | `--no-analyze`, `--force`, `--watch` (continuous watching), `--parallel N`, `--keep-metadata` |

An item that was never analysed is analysed the first time the cue editor opens (two at a time at most). The `run` server does not start
any watching: run `scan` again after files are dropped in outside a studio app.

## Folder permissions

- The service runs as the `radio` user (UID and GID 999 in the image): it must **read** all the roots.
- For the studio apps to add files, it must also **write** to the roots:

  ```bash
  chown -R 999:999 /srv/audio/radio
  find /srv/audio/radio -type d -exec chmod 2775 {} +
  ```

- Library on a share (NFS, SMB): mount it under a stable path; on the studio app side, path mapping lets them read the
  files through a network drive letter, otherwise they are downloaded through the API.

> [!NOTE]
> A file added from a studio app goes into the folder where its category already has its files. A root that the service user cannot write to makes the addition
> fail, with the reason.

## Deletion and special items

```bash
radio-server media delete RADIO 512            # preview: what will be deleted, refused, changed in the coming hours
radio-server media delete RADIO 512 --confirm  # item details and file deleted, permanently (audit media.delete)
radio-server media restore RADIO 512           # puts an item that was taken off air back on air (old recycle bin)
radio-server stream add RADIO "Direct extérieur" <url> --duration 1800
radio-server command add RADIO "Écran H15" --actions "InsertList list=PUB15; PlayNext"
radio-server mask RADIO 512 --deny "all 0-5"
```

Decisions: [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.md), [ADR-0009](../../adr/0009-editeur-de-cue-formes-d-onde-en-base.md),
[ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.md).
