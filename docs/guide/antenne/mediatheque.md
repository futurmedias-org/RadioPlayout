# The library

**English** · [Français](mediatheque.fr.md)

The library is the server's database as seen from the studio app: a folder tree, instant search, quick filters, and insertion into the playlist by keyboard or drag and drop. It opens with Ctrl+M,
or expanded under the LOG in Programmation.

## Finding

- **Instant search** (200 ms after typing): Ctrl+F from anywhere in the window, ↓ or Enter to move to the results, ↑ on the first row to go back to the search, Esc clears the search and then closes.
- **Folder tree**: only the first-level folders are shown ("1 MUSIQUE", "2 HABILLAGE"…, sorted as in mAirList); a chevron, ← / → or a double-click opens and closes a folder; open folders are
  remembered. Selecting a folder also shows the contents of its subfolders.
- **Empty categories are shown, dimmed** (a station that is starting up mostly has empty categories, and this is where you fill them); unchecking "Afficher les catégories vides" ("Show empty
  categories") under the tree hides them, and the studio app remembers the choice.
- **Quick filters** with counters: Nouveautés (New), Récemment ajoutés (Recently added), Fichier manquant (Missing file), Non analysé (Not analysed), Jamais diffusé (Never aired), and Hors diffusion
  (Excluded from airing) only if some items are still excluded from airing.
- **Kind chips** above the results: Tout (All), Musique (Music), Jingles, Pubs (Ads), Infos (News), Voice tracks, Tapis (Beds), Flux (Streams), Commandes (Commands).

The list loads in full (first page, then pages of 1,000 up to 10,000 rows): exact counter, cumulative duration and sort in the status bar, instant sort by clicking any header.

## Reading a row

| Column | |
|---|---|
| Type, artist, title, album | album is dropped first when space runs out |
| Duration, intro, year | |
| Catégorie | the main category, written with its path in the pick lists: "8 BRUITAGES › arme"; **AUSSI ICI** or "+1" for a track in several categories |
| Last airing, airings | |
| Ajouté | date added to the library; clicking the header sorts newest or oldest first |

States written on the row: **MANQUANT** (the file cannot be found: the row cannot be inserted), **SANS ANALYSE** (not analysed), **PFL** (in headphone preview). The secondary columns disappear
according to the actual width, in this order: album, airings, year, last airing, added, category, intro; they come back in the reverse order. "Ajouté" and the category show from 1,600 px wide. The
details pane (collapsible) shows airtime, intro / outro, level, last airing, airings, date added and file.

## Inserting and listening

| Action | Effect |
|---|---|
| **Enter** | Inserts the selection **next** in the playlist (in displayed order; missing files are skipped and counted). |
| **Shift+Enter** | Inserts the selection **at the end** of the playlist. |
| **Drag to the playlist** | Inserts at the chosen position (always in the pending zone). |
| **Ctrl+P** | Headphone preview of the row (starts or stops; also the PFL button). |
| **Space** | Nothing: on the air, Space is PLAY NEXT. |
| **Double-click**, **F2** | [Item details](fiche-element.md) of the row, search result or item in a category. Double-click inserts nothing, does not preview and does not start a drag. |
| **Ctrl+E** | [Cue editor](editeur-cue.md). |
| **Ctrl+C** | Copies the file paths. |
| **Del** | Deletes the selection, item details and file, permanently (red confirmation). |
| **Right-click** | Insert next / at the end, preview, cue, item details, copy path, move, also add to a category, delete. |

In Programmation, the insertion target becomes the selected hour of the LOG (after the chosen row, or at the end of the hour); the header says so ("Insertion vers : …", "Inserting into: …"). In the
Médiathèque pane of the LOG, Enter and Shift+Enter insert into the hour; a double-click or F2 on an item opens its item details in the Médiathèque screen.

> [!NOTE]
> An item inserted outside its [airing mask](../programmation/masque-168h.md) or outside its validity period still goes through: the studio app writes "ATTENTION : hors masque de diffusion"
> ("WARNING: outside the airing mask") after the insertion. The operator decides, and the trace stays.

## Creating and deleting a category

With the "Classer" ("Classify") permission on the station, right-clicking the tree and the "…" menu in the header offer:

- **Nouvelle catégorie…** ("New category…"): code (short, unique), name (the code if empty), kind, optional colour. Enter creates, Esc closes. If the server refuses (code already taken, badly
  written colour), its sentence is written in the window. The category is created empty, at the root of the tree, and becomes the selected category: you can drop files into it straight away.
- **Supprimer la catégorie…** ("Delete the category…"): only a category that is **empty and used by nothing**. Otherwise the action is greyed out and the reason is written below: items still filed
  in it (move or delete them first), subcategories, a clock or sequence that draws from it, a scan root that gives it as default. Deletion is confirmed in red and touches no file.

> [!NOTE]
> A server older than contract 1.25 cannot delete a category: the action stays greyed out and says so ("ce serveur est trop ancien…", "this server is too old…"). Creating works from contract 1.14.

## Folders

A folder ("Dossiers" group of the tree) is a selection of items: it changes neither their category nor their files, and an item can be in several folders. With the "Classer" permission:

- **Nouveau dossier…** ("New folder…", right-click on the tree, the "…" menu in the header, or the button in the "Déplacer vers…" window) creates the folder **inside the folder selected in the tree**,
  or at the root of the folders if no folder is selected. The window title says where ("Nouveau dossier dans « Été »", "New folder in "Summer""). The name is unique within its parent folder: two
  subfolders of different folders can have the same name.
- You file rows into it by dragging them onto the folder, or with "Déplacer vers…" ("Move to…").
- **Moving a folder**: drag it onto another folder (it goes inside), or onto "Dossiers" (it goes to the root); or right-click, **Déplacer le dossier vers…** ("Move the folder to…"), which offers the
  root and the other folders. The folder goes with its subfolders and items; files and categories do not move, and clocks or sequences that draw from this folder keep drawing from it. Those that
  draw from a folder **above** (the old one or the new one: a drawn folder includes its subfolders) lose or gain its items: the studio app says so and asks for confirmation before moving. During
  the drag, the sentence under the tree says what the drop will do, or why it is not possible: a folder cannot go into itself or into one of its subfolders, and its name must be free in the
  destination folder.
- **Supprimer le dossier…** ("Delete the folder…") removes the folder, never its items; a folder that has subfolders cannot be deleted (delete them first).

> [!NOTE]
> Folders need a server at contract 1.19; with an older server, the studio app says the server needs updating. Moving a folder needs contract 1.36: with an older server, "Déplacer le dossier vers…"
> is greyed out, the reason is written below, and a dragged folder cannot be dropped anywhere.

## A track in several categories

A track has **a main category** (the one in the Catégorie column: it files the track and gives it its category rules) and can be **also** in other categories, with no copy of the file. Each of its
categories can then draw it; the separations (same file, same title, same artist, same album) are still counted on the track: it does not play more often because it is in two categories.

| Action | Effect |
|---|---|
| **Right-click › Ajouter aussi à…** ("Also add to…") | Choose a category (keyboard filter, Enter): the track goes in, and stays filed where it is. |
| **Drag onto a category with Ctrl** (Option on Mac) | Same as "Ajouter aussi à…"; without the key, the category replaces the previous one ("Déplacer", Move). |
| **Right-click › Retirer de « … »** ("Remove from "…"") | Inside a category, for a row marked **AUSSI ICI**: it leaves that category and stays in its main category. A row filed here cannot be removed: you move it. |
| **Ctrl+Z** | Undoes the last addition or removal made from the list, like a move. |
| **In the item details** (F2) | One [tag](fiche-element.md#the-tags-aussi-dans) per secondary category: **✕** removes it, **+ Ajouter une catégorie** adds one (suggested as you type). |

Inside a category, a track that is there through a secondary category carries the **AUSSI ICI** mark next to the name of its main category; elsewhere, "+1" (or "+2"…) follows the name, and the tooltip
lists the other categories. In the tree, "15 + 1" reads: 15 tracks filed in the category, 1 track filed elsewhere that is also in it. The [item details](fiche-element.md) show them as tags under the
main category.

Moving a track to one of its secondary categories makes it its main category; the old one does not become secondary. A category that contains tracks as a secondary category cannot be deleted: remove
them from it first. A jingle does not go into a music category (nor the reverse); a stream, a command or a voice track goes into no other category.

**Rotation rules and caps.** A track keeps **the rules of its main category**, whichever category draws it: separations, budget and **cap per hour**. A consequence worth knowing: a track filed in
"Courant" and drawn by "Danse" **does not count** toward the hourly cap of "Danse" (it counts toward that of "Courant"). If "Danse" has a cap of 3 per hour, an hour can therefore contain 3 tracks filed
in "Danse" plus tracks from other categories drawn by its slots. To limit the number of plays of a colour, set the number of slots in the clock instead.

**Changing a track's kind** (moving it into the jingles, or changing its type in the item details) removes its secondary categories of another kind: a jingle does not stay in a music category. The
sentence of the action, or the item details, says which ones went; Ctrl+Z on a move does not put them back.

> [!WARNING]
> An older studio app (before contract 1.33) that **undoes** (Ctrl+Z) the move of a track to one of its secondary categories does restore its main category, but the secondary category is **lost,
> with no warning**. Update the studio apps; an up-to-date one puts it back.

> [!NOTE]
> A server at contract 1.33 is required: with an older server, none of these actions is offered, the list shows only the main category, and a drag with Ctrl moves nothing (the studio app says the
> server is too old).

## Preferences

Sort, details pane, width of the left pane, order and widths of the columns are kept per studio app in `%LocalAppData%\RadioPlayout\media-browser.json`. The file does not remember which columns are
visible: this is recomputed from the window width. A studio app that had already arranged its columns keeps its order and widths, and also sees "Ajouté" when there is room.

See also: [Adding and deleting files](ajout-suppression.md). Decisions: [ADR-0006](../../adr/0006-schema-mediatheque-multi-stations.md),
[ADR-0034](../../adr/0034-passe-ux-cue-mediatheque.md), [ADR-0035](../../adr/0035-mediatheque-ajout-depuis-le-poste.md).
