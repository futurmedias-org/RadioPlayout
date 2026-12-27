# Music sequences

**English** · [Français](sequences.fr.md)

A music sequence gives, for each block of an hour, the order of the categories to draw in a loop: it is the colour of the hour. It is
separate from the clock, like mAirList's music templates: the same structure can take a "daytime", "night" or "electro" colour depending on
the hour.

## The block principle

- A **Bloc de séquence** or **Remplissage** clock slot carries a **block number** (1 by default).
- At generation, it loops over **the categories of that block in the sequence assigned to the hour** by the weekly grid.
- If the sequence does not have that block, all its categories are used (an explicit fallback, never an empty hour).
- With no sequence at all: conflict "Aucune séquence musicale", and the slot stays empty. There is never an implicit source.
- A sequence specific to a slot takes precedence over the grid's (special clock for a themed show).

A few structures are often enough for the whole week, and about twenty sequences (daytime, night, weekend electro…) change the music without
touching the structure. Example, the "JOURNEE" sequence, block 1: Superhit, short jingle, Hit, short jingle, New release, long jingle,
Recurrent, short jingle, Gold.

## The SÉQUENCES tab

- The list of sequences, then **one narrow column per block**, categories stacked (colour chip, code, name), and on the right the
  **CATÉGORIES** pane.
- Reordering: drag a category by its ⋮⋮ handle to another place in the block or into another block, Ctrl+↑ / Ctrl+↓; removing: Del or ×.

### Adding a category to a block

Categories are arranged **as in the library**: each category under its parent category ("Genres › Électro › Club"), in the same order, folders
collapsed. A station imported from mAirList, with more than a hundred categories, reads folder by folder instead of as one long list.

- **Drag and drop**: take a category from the **CATÉGORIES** pane and drop it into a block. A **line** shows the exact place where it will
  land (between two categories, at the head, at the end of the block) and the target block is underlined. Dropped on **Ajouter un bloc** ("Add a block"), it opens
  a new block that starts with it. Esc during the drag cancels it.
- **Ajouter une catégorie…** ("Add a category…"), under each block, opens the **add window**: the same tree, with a search. It says where the
  category will go ("En fin de bloc, en 5e position.").
- **Musique / Toutes** ("Music / All"): by default only music categories are shown; **Toutes** adds jingles, ads, sound effects and the other natures,
  each with its chip (JIN, PUB…). A search that finds nothing in music says so: "Rien en musique pour « impact » : 1 catégorie dans les autres
  natures (« Toutes »)".
- **The search** covers the name, the path and the code: "electro club" finds Genres › Électro › Club. It unfolds the folders that contain a
  result, and the parent folders stay displayed, dimmed, to place each result.
- **Enter or double-click** takes the category. In the pane, it is added after the chosen category in a block (otherwise at the end of the last
  block). The added category is chosen at once: Ctrl+↑ / Ctrl+↓ and Del act on it.

### Everything from the keyboard

| Key | Action |
|---|---|
| Insert | Add window, to place a category right after the chosen one (with no chosen category: at the end of the first block) |
| ↓ in the search | Go down to the active result (the first found), then ↑ ↓ to browse |
| → · ← | Unfold the active folder (or go to its first child) · fold it (or go up to the parent) |
| Enter | Take the active category (marked by a line on the left) |
| Esc | Clear the search, then close the window without adding anything |
| Ctrl+↑ · Ctrl+↓ · Del | Move up, move down, remove the chosen category in its block |
| Ctrl+S | Save the sequence |

In the pane and in the add window, Del and Insert do not touch the blocks: the tree keeps its keys.

The same tree is used, in the HORLOGES tab, to choose the category of a **drawn track** or a **filling**, and that of a "Titre tiré" case of a
**Condition** slot (see [Clocks](horloges.md)).

### The rest of the tab
- Context: "Utilisée par STD (blocs 1 et 2) · 112 cases de la grille"; "aucune horloge ne joue ce bloc" in amber under an orphan block.
- Nouvelle (New), Dupliquer (Duplicate), Supprimer… (Delete…), Enregistrer (Save; Ctrl+S).

The grid assigns clock **and** sequence per cell; **Séquence seule** ("Sequence only"; right click on a cell) changes only the sequence. The
Régénérer preview and the LOG hour show the sequence used.

## Deleting a sequence

**Supprimer…** removes the displayed sequence from the station, only when **nothing uses it any more**. As long as it is in use, the button is
greyed and the reason is written under the sequence's title (and in the button's tooltip), in the server's words:

| What holds it | What to do first |
|---|---|
| "sert dans les horloges MATIN, STD": a slot of these clocks names it | HORLOGES: change or remove these slots |
| "est affectée à 12 case(s) de grille": all lists and all rotations counted | GRILLE: assign another sequence to these cells, or "Aucune séquence" (right click, **Séquence seule**) |
| "sert dans 2 exception(s) de date": past dates included | GRILLE, Exceptions de date: delete them or redo them with another sequence |

Once the grid, the clock or the exception is saved, the button un-greys by itself.

What **this studio app** has modified without saving also counts: a clock open in HORLOGES with a slot that chooses the sequence, or GRILLE
cells that receive it, grey the button ("L'horloge STD, non enregistrée, la cite : …"). Save or cancel them first.

- Deletion is **confirmed in red**. The confirmation reminds you: **hours already generated do not change**, they keep their tracks and the
  name of the sequence. Only later generations no longer know it.
- During deletion, the tab waits for the server's answer: the list and the fields are inactive for a few moments.
- After deletion, the list is reloaded and the neighbouring sequence is displayed. The choice lists of the HORLOGES and GRILLE tabs are
  reloaded too; a clock being edited keeps its changes.
- A sequence deleted by another studio app while you are editing it: the studio app says so at once. "Dupliquer" keeps it as a new sequence
  with your changes, "Annuler" abandons them; "Enregistrer" never recreates it silently.
- A sequence deleted by another studio app while this one still cites it in an unsaved clock or cell shows "séquence supprimée": choose
  another one, the server would refuse to save it.
- A sequence **not yet saved** has nothing to delete: "Annuler" abandons the input. A sequence **modified without being saved** can still
  be deleted; the confirmation says its changes go with it (as for a clock).
- If another studio app has placed the sequence on the grid in the meantime, the server refuses: its sentence is shown as is, nothing is
  deleted and the button greys out with that reason.
- If the server does not answer (network, timeout), the studio app concludes nothing: it reloads the list and says what it sees there
  ("supprimée" if it is no longer there, "toujours dans la liste" otherwise).

> [!NOTE]
> A server older than contract 1.28 cannot delete a sequence: the button stays greyed and says so ("Ce serveur est trop ancien…"). Creating,
> duplicating and saving work as before.

## On the command line

```bash
radio-server program sequences RADIO
radio-server program sequence set RADIO JOURNEE --name "Journée" --b1 SUPERHIT,HIT,NEW --b2 RECURRENT,GOLD
radio-server program grid RADIO all 6-19 STD --sequence JOURNEE
radio-server program sequence import RADIO sequences.csv    # lines "CODE;Nom;bloc;CAT1,CAT2,…"
```

The mAirList migration creates the sequences directly from the music templates.

Decision: [ADR-0025](../../adr/0025-sequences-musicales.md).
