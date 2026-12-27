# Adding and deleting files

**English** · [Français](ajout-suppression.fr.md)

You add files to the server from your studio app. The item details are complete straight away (analysis, markers, waveform), and duplicates are detected. Deleting removes the
item details and the file from the server, in one step and for good: there is no recycle bin.

## Adding

From the library (permission `mediatheque.ajouter`):

- **Ajouter des fichiers…** ("Add files…", Ctrl+Shift+A);
- **Ajouter un dossier…** ("Add a folder…", recursive, audio files only);
- **drag and drop from File Explorer** onto the list (into the selected category) or onto a category in the tree.

The **IMPORTS strip** under the results tracks each file, two transfers at a time:

| State | Meaning |
|---|---|
| EN ATTENTE | in the queue |
| ENVOI 43 % | transfer in progress |
| ANALYSE | loudness, automatic markers and waveform computed on the server |
| AJOUTÉ | the item details exist; the row takes its place in the list and becomes the current row |
| DOUBLON | the content is already in the station: the existing item details come back |
| ANNULÉ / ERREUR | with the server's message |

Buttons: Annuler ("Cancel", per row), Tout annuler ("Cancel all"), Effacer les terminés ("Clear finished"). The **"Garder les tags du fichier"** ("Keep the file's tags") checkbox takes
the title and artist from the tags; when unchecked, the title and artist typed in the studio app are used. The comment of the item details keeps "Ajouté depuis le poste par *account*
le *date*" ("Added from the studio app by *account* on *date*").

### What the server does

- **Filing**: the file goes to the folder where its category (or its parent category) already has its files. Failing that, to the scan root of the category, then to a root of the same
  family (music, imaging…), then to the first active root. The name is sanitised, and collisions get a suffix "(2)", "(3)".
- **Formats**: those of the scan (`.mp3 .flac .wav .ogg .oga .opus .m4a .aac .mp4 .wma .aiff .aif`), up to 4 GiB.
- **Nothing stays on disk** if the upload is interrupted or if the size received differs.
- **Content duplicate** (same fingerprint as the scan): the copy is deleted, and the existing item details come back with "fichier identique déjà présent : *title*" ("identical file
  already present: *title*"). Content whose item details were marked "fichier manquant" (missing file) is **linked** to those item details (history, manual markers and
  airings are kept).

> [!WARNING]
> **On the server side**, the service must be able to write to the scan roots (UID and GID 999 in the image). For example:
> `chown -R 999:999 /srv/audio/radio && find /srv/audio/radio -type d -exec chmod 2775 {} +`. A permission refusal returns a clear message (409). With Docker Compose, mount the library
> read-write for the stations that receive files.

## Deleting

- **Supprimer…** ("Delete…"): Del, right-click, or the button in the right-hand column of the library, or "Supprimer…" (red button) in the item details. A selection of several rows is
  deleted in a single action.
- The server first says what will happen, without writing anything; the studio app asks its question in red: "Supprimer « Artiste — Titre » ?" ("Delete "Artist — Title"?"). The item
  details and the audio file disappear, nothing can be undone, the airing history and the royalty reports keep the title and artist, and the dialog says how many rows of the
  coming hours will change. "Supprimer définitivement" ("Delete permanently") or "Annuler" ("Cancel"). Ctrl+Z undoes nothing.
- **Refused, with the reason** (nothing is deleted for that item): on air, loaded in a deck or coming up in the playlist, fixed item of a clock, spot of a campaign (delete the
  campaign first), on the cart wall, inserted by an event, or a file the server is not allowed to erase.
- **Coming hours**: a row drawn by the clock is replaced by a new draw, a row added by hand is removed; hours already loaded and past hours do not change.
- The file stays when another station plays it, or when it is outside the library folders. A file that is already gone blocks nothing (this is how you clean up "Fichier manquant"
  items).
- On the command line: `radio-server media delete RADIO 512` (preview), then `radio-server media delete RADIO 512 --confirm`.

## Items taken off the air

An item can be **taken off the air** ("hors diffusion"): never drawn or played, but kept. This is the case for items imported from mAirList that cannot be converted, and for those that an
older studio app set aside. The quick filter **Hors diffusion** shows them, only if there are any: greyed-out rows, **Remettre en diffusion** ("Allow airing again"), or **Supprimer…**
for good. On the command line: `radio-server media restore RADIO 512`.

With an older server that cannot delete, the studio app offers "Mettre hors diffusion…" ("Take off the air…"): the item leaves the air, its file is kept, and the question says so.

Everything is greyed out, with the reason in a tooltip, without the "Supprimer des sons" ("Delete sounds") permission or in demo mode.

Decision: [ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.md).
