# Migrating from mAirList

**English** · [Français](migration-mairlist.fr.md)

`radio-server migrate-mairlist` imports a mAirList database (schema v24, MariaDB or MySQL) into the server database: categories,
library, markers, attributes, airing masks, rotation rules, music sequences, clocks, weekly grid, ad breaks, campaigns and airing
history. The command is **idempotent** (running it again updates, nothing is duplicated) and **never writes to the source database**.
Anything that cannot be translated is written in the report, never silently lost.
Decision and details of the conversions: [ADR-0032](adr/0032-migration-mairlist.md).

Nothing in the importer is specific to one station: the family of each folder (music, imaging, ads…), the priority rotation folders and
the codes of the ad-break lists are **deduced from the names** by default, and you correct them with a **mapping file**
(`--mapping`), generated then reviewed with `--print-mapping`.

## Procedure

The examples assume a station `RADIO` that already exists (`radio-server station add RADIO "Ma radio"`) and a library mounted under
`/srv/audio`. In a container, the command is `/app/radio-server` (`docker compose exec radio-server /app/radio-server …`,
`kubectl exec deploy/<release> -c radio-server -- /app/radio-server …`). On an Ubuntu 26.04 host (kernel 7.0), a command started with
`kubectl exec` can stop without a message after a few seconds (code 139): run it in a one-off pod instead (docs/kubernetes.md,
"Precautions and limits"). Since the airing history is imported only once, an import interrupted during the as-run leaves
`Source = mairlist` rows to delete before starting again.

1. **Media**: copy the mAirList storages under the library root (`rsync`, `rclone`), keeping the tree of
   each storage (`D:\mairlist\Musique\…` → `/srv/audio/Musique/…`).
2. **Source database**: export the useful tables of the mAirList database, without the `playlist` table (hours already played, large):

   ```bash
   mariadb-dump --single-transaction --quick <base_mairlist> items item_folders folders item_cuemarkers item_attributes \
     item_restrictions playlistlog playlist_info folder_config config station_config musictemplates musictemplate_assignment \
     templates template_assignment subplaylists item_campaigns item_campaign_entries item_campaign_stations storages > mairlist.sql
   ```

   then load it into a `mairlist_src` database that the server account can read:

   ```bash
   mariadb -e "CREATE DATABASE mairlist_src CHARACTER SET utf8mb4; GRANT SELECT ON mairlist_src.* TO 'radio'@'%';"
   mariadb mairlist_src < mairlist.sql
   ```

3. **Mapping**: write the one the importer deduces, review it and correct it.

   ```bash
   SRC="Server=mariadb;Database=mairlist_src;User=radio;Password=…;CharSet=utf8mb4"
   radio-server migrate-mairlist RADIO --source "$SRC" --print-mapping > correspondance.json
   ```

   The file is commented (path of each folder, rule applied). A root folder with no recognised family appears as `Other`
   with the note "à préciser" (to be specified): give it its family. The [next section](#mapping-file) describes the format.
4. **Dry run**: count without writing anything.

   ```bash
   radio-server migrate-mairlist RADIO --source "$SRC" --root /srv/audio --mapping correspondance.json --dry-run
   ```

   The report gives the counters, the **mapping applied** and the warnings; it is written in full to
   `/tmp/migrate-mairlist-<date>.txt` (see [Report](#report)). Things to read: ignored items, missing files, "Other" folders,
   disabled commands and streams, "Special" assignments.
5. **Import**: the same command without `--dry-run`. Running it again after a correction updates.
6. **Scan**: `radio-server scan RADIO --keep-metadata` completes format, loudness, waveform and missing files **without overwriting** the
   titles, artists, albums and years curated in mAirList.
7. **Check**: `program clocks RADIO`, `program sequences RADIO`, `program lists RADIO`, `program campaigns RADIO --all`,
   `program rules RADIO`, `program category-rules RADIO`, then `program generate RADIO <yyyy-MM-dd> 24` and compare one day
   with the same day in mAirList (same folders at the same positions, ad-break durations, separations respected).

## Options

| Option | Role |
|---|---|
| `--source "<connexion>"` | MySqlConnector connection string of the mAirList database (read-only). Required. |
| `--root <dossier>` | Local media root: replaces the prefix of the mAirList storages. Required to import. |
| `--prefix "<chemin>"` | Common prefix of the mAirList storages (`defaultLocation`), for example `D:\mairlist`. Default: the folder common to all the storages of the database (a single storage: its parent folder). |
| `--mapping <fichier>` | Mapping file (JSON, comments allowed). Without it: built-in rules by name. |
| `--screen-prefix <X>` | Prefix of the ad-break list codes (default `ECRAN`: `ECRAN15`, `ECRAN45`); overrides the one in the file. |
| `--print-mapping` | Writes the deduced mapping (commented JSON) to standard output and stops; `--root` not needed. |
| `--dry-run` | Dry run: counters and mapping, nothing is written; rules, clocks, grid, campaigns and as-run are not evaluated (they depend on the identifiers created). |
| `--no-asrun` | Does not import the airing history (`playlistlog`). |
| `--asrun-from yyyy-MM-dd` | History from this local date only. |
| `--no-check-files` | Does not check that the files exist under `--root` (media copy not finished); the scan will correct it. |

`clock screens <station> [--from-mairlist --source "…"] [--mapping …] [--screen-prefix …] [--dry-run]` uses the same
mapping to place the "Écran" ("Ad break") slots in clocks that were already imported (addendum to ADR-0032 of 2026-09-30).

## Mapping file

JSON; `//` comments and trailing commas are allowed, unknown properties are refused (a typo stops the command with a clear
message). All properties are optional. The keys of folders, storages and sub-playlists are **the mAirList identifier**
(`idx`) or **the name**, case-insensitive.

```jsonc
{
  // Imposed families: the folder and all its subfolders (except a subfolder rule or an imposed folder further down).
  "folders": {
    "1": "Music",              // 1 MUSIQUE
    "2": "Jingle",             // 2 HABILLAGE
    "Émissions": "Other",
    "Chroniques": "News"
  },
  // Default family of the scan roots created for each storage.
  "storages": { "Bruitages": "Jingle" },
  // Extra rules by name, tried before the built-in rules (patterns separated by "|", without accents or case).
  "rootRules": [ { "match": "podcast|replay", "kind": "Other" } ],
  "subfolderRules": [ { "match": "liner", "kind": "Sweeper" } ],
  // false: only the families and rules of this file apply.
  "builtInRules": true,
  // Rotation folders, from highest to lowest priority: main category of a track filed in several folders.
  "rotationFolders": [ "7", "6", "5", "Classiques" ],
  // Ad-break lists: prefix of the codes and lists imposed per sub-playlist (code and/or insertion minute).
  "screenCodePrefix": "ECRAN",
  "screens": {
    "1": { "code": "ECRAN15", "minute": 15 },
    "Écran spécial": { "code": "SPECIAL", "minute": null }
  }
}
```

Possible families (`kind`): `Music`, `Jingle`, `Id` (station ID, time signal), `Sweeper`, `Ad`, `News`, `Voicetrack`, `Bed`,
`Stream`, `Command`, `Other`.

Order of decision for a folder, from strongest to weakest:

1. the folder itself is in `folders`;
2. it is a subfolder and its name matches a subfolder rule (`subfolderRules`, then built-in rules);
3. go up towards the root: the first parent that is in `folders` or whose name matches a subfolder rule gives its family;
4. the name of the root matches a root rule (`rootRules`, then built-in rules);
5. otherwise `Other`, flagged in the report.

`--print-mapping` writes the roots and only those subfolders whose family differs from their parent's: read back as is, it
gives exactly the same decisions, and a folder created later in mAirList stays covered by the rules by name.

## Default rules

Without a mapping file (or for what it does not specify):

| Item | Built-in rule |
|---|---|
| Root folder | `musique`, `music`, `titres`, `chansons`, `songs` → Music · `habillage`, `jingle`, `jing`, `imaging`, `identite` → Jingle · `pub`, `publicite`, `advert`, `spots`, `annonceurs`, `commercial` → Ad · `voice`, `voix` → Voicetrack · `info`, `news`, `journal`, `flash` → News · `tapis`, `bed` → Bed · `flux`, `stream`, `relais` → Stream · `script`, `commande`, `command` → Command · otherwise Other (the first matching rule wins) |
| Subfolder | inherits from its parent; `sweeper` → Sweeper; `top horaire`, `station id`, `stationid`, `identifiant` → Id |
| Storage (scan root) | same rules as root folders, on the name of the storage |
| Main category of a track in several folders | the highest-priority rotation folder: those drawn by the music templates then the hour templates, in their order of appearance; otherwise the most specific (deepest) folder, with trash folders (`corbeille`, `trash`, `poubelle`) last |
| Storage prefix | folder common to all the `defaultLocation` values |
| Ad-break list of a sub-playlist | minute read from the name (`Écran pub H15`, `PUB - H45`, `Écran de 14h30` → 30, `Écran :45`) → code `ECRAN` + minute and insertion event at that minute; without a minute: code drawn from the name (12 characters), no automatic insertion |
| Code of a category | name without accents or numeric prefix, in capitals (`1 Nouveauté` → `NOUVEAUTE`), made unique with a `_2` suffix |

The `ECRAN` prefix replaces the old `PUB15` / `PUB45` code: to keep the codes of a database already imported with them, run again
with `--screen-prefix PUB` (or `"screenCodePrefix": "PUB"` in the file), otherwise new lists would be created alongside.

## Report

```
SIMULATION mAirList en 4,2 s
  avertissements                     37
  categories creees                 412
  elements crees                   8150
  elements en doublon de fichier      3
  elements ignores                   25
  elements multi-dossiers            68
  fichiers absents                   12
  racines de scan                     7
Correspondance appliquee :
  préfixe des stockages mAirList : « D:\mairlist » (déduit, --prefix pour l'imposer) → /srv/audio
  dossier #1 « 1 MUSIQUE » → Music (imposé par la correspondance)
  dossier #2 « 2 HABILLAGE » → Jingle (règle « habillage|jingle|jing|imaging|identite »)
  dossier #228 « SWEEPERS » → Sweeper (règle « sweeper »)
  dossier #140 « BRUITAGES » → Other (aucune règle ne correspond : à préciser (folders))
  stockage « Musique » → racine de scan /srv/audio/Musique (Music)
  dossiers de rotation (tirés par les modèles) : « 6 Superhit », « 5 Hit », « 7 Nouveauté », « 9 Classiques »
  sous-playlist « Écran pub H15 » → liste ECRAN15, insérée à H+15
37 avertissement(s), rapport complet dans /tmp/migrate-mairlist-20261030-101500.txt
```

The full file contains the counters, the whole mapping and every warning (5,000 at most). A real import writes
the file as soon as there is one warning.

## What is imported, and how

mAirList builds an hour by combining an **hour template** (`templates`: structure, start and end of hour, music blocks,
ad breaks, filling), a **music template** (`musictemplates`: for each block, the sequence of folders to loop through) and a **penalty-based
draw** in each folder (artist, title and track separations, `MaxPenalty` budget, per-folder overrides). Ad
breaks are sub-playlists filled from the campaigns. Radio Playout has the same notions: clocks, music
sequences, penalty-based rotation rules, ad-break lists and campaigns.

| mAirList | Radio Playout |
|---|---|
| `items` + `storages` | library items; one scan root per storage, paths re-based on `--root`; `totalduration` → duration, `amplification` → forced gain |
| `item_cuemarkers` | markers (seconds → ms): CueIn/Out, `StartNext` → segue, `Ramp1-3` → intro 1-3, HookIn/Fade/Out, Outro, `FadeOut` → fade duration from the end, `FadeIn` → duration from the cue-in, loop; an inconsistent pair is dropped, never corrected |
| `item_attributes` | Year, Genre, BPM, Mood, Language, ISRC, Album, Album Artist, Publisher, Copyright / Label, Composer, Lyricist → item details fields; the rest in the comment |
| `folders` / `item_folders` | a folder = a category, tree kept, family according to the mapping; an item in several folders takes the highest-priority rotation folder, the other memberships are counted and flagged |
| `item_restrictions` (168 h) | 168-hour airing mask and validity period; mAirList starts on Monday 0:00, Radio Playout on Sunday |
| `config` / `folder_config` | rotation rules (hours → minutes, penalties × 10, `MaxPenalty`); a folder override applies to its category and to descendants with no override of their own |
| `musictemplates` + assignments | music sequences (blocks → categories); a fixed item in a sequence is flagged |
| `templates` + assignments | clocks (Random → draw, MusicBlock → filling up to the cumulative time, sub-playlist → chained "Écran" slot, Advertising → ad break, AutoHookContainer → upcoming hooks, Specific → fixed item, start and end of hour → soft markers); day × hour grid; "Special" assignments flagged |
| `subplaylists` | ad-break lists (target duration) and hourly insertion event at the minute of the ad break |
| `item_campaigns` / `item_campaign_entries` | campaigns (period, priority, activation), day × hour × ad-break slots |
| `playlistlog` | as-run (local time → UTC, source `mairlist`, listeners) and airing counters: separation memory exists from the first day; imported only once |
| `Command` (`.mls` scripts), `Stream` without URL | imported **disabled**, reason in the comment: to recreate as actions or to complete |

Not imported: the `playlist` table (hours already played: the as-run is enough, generation can be replayed), accounts and edit
locks (the server accounts already exist), volume envelopes, composite items (`Package`, `Container`).
