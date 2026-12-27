# The item details

**English** · [Français](fiche-element.fr.md)

The item details gather everything the server knows about an item: identity, markers, airing rules, file and history. They open with F2 or by double-clicking a row of the library, and the same way
from the Médiathèque pane of the LOG (the Médiathèque screen then opens on the item details). Saving requires the permission `mediatheque.modifier`.

## The five sections

| Section | Content |
|---|---|
| **Identité** | Title, artist, album, year, genre, rights (author, composer, publisher, label, ISRC), main category and kind. Editable. Below, the [track's other categories](mediatheque.md#a-track-in-several-categories) as **tags** (see below). |
| **Antenne** | The effective markers, **read-only** (start, intro, outro, segue, end, hook…), the loudness; an **Éditeur de cue…** ("Cue editor…") button to change them. |
| **Diffusion** | Validity period (on a calendar), forced gain, **7 × 24 airing mask**. |
| **Fichier** | Format, loudness, folders, path. |
| **Historique** | The dated airings, and the counters over 7 and 30 days. |

The fields are as wide as their content (a year: 4 digits). The footer offers **Supprimer…** ("Delete…", red: the item details and their file, permanently, after confirmation; the item details close) and, for items taken off the air, **Remettre en diffusion** ("Put back on air").

## The tags: "Aussi dans"

Under the **main category**, each [secondary category](mediatheque.md#a-track-in-several-categories) of the track is a **tag**. The main category stays apart: it is changed by moving the
track.

| Action | Effect |
|---|---|
| **✕** on a tag | The track leaves that category; it stays in its main category. |
| **+ Ajouter une catégorie** ("Add a category") | Type a few letters: the item details offer the possible categories, with the parent's path ("Club · dans Gold", i.e. "in Gold") to tell two categories of the same name apart. **Enter** adds the highlighted suggestion (**↑ ↓** to pick another), and so does a click; **Esc** clears what you typed. |

- Each action goes to the server **immediately**, without **Enregistrer**; the sentence at the bottom of the item details says what happened, and the library list follows (AUSSI ICI, "+1", tree
  counters). Saving the item details never touches the tags.
- Only the categories that the track's **kind** allows are offered: a music track is not offered to the jingles, and a stream or a command goes into no other category.
- The tags are **read-only**, with the reason written below, if the server is too old (before contract 1.33), if your account does not have the permission to classify the library, or if the item
  is taken off the air.
- For **several tracks at once**, use the list: select, then **right-click › Ajouter aussi à…** ("Also add to…") or **Retirer de « … »** ("Remove from "…"").

### The categories to tick

Under the tags, a frame shows the tree of the categories that the track's kind allows, laid out as in the library (a parent category that does not allow it is written in grey, with no box, to place
its subcategories):

- **ticking** a box adds the track to that category, **unticking** removes it: it is the same action as the tag, sent immediately, without **Enregistrer**, and the tag appears or disappears with the
  box;
- the **main category** is marked **PRINCIPALE** and has no box: it is changed in the "Catégorie principale" list;
- by keyboard, **Tab** to a box, then **Space**; focus stays on the box (or, if the tree changes shape, on the nearest box);
- a box ticked while the item details are reloading, saving or sending another action is **queued**: it shows your choice, the sentence at the bottom of the item details says so, and the action goes
  as soon as the item details are free, in the order of the clicks (the last click on a box wins). If several boxes go this way, the sentence cites them all, refusals first. **Recharger**
  ("Reload") and **Fermer** ("Close") abandon the boxes still waiting (Close asks first): nothing goes afterwards;
- if you chose another **main category** or another **kind** without saving, the boxes are hidden and the item details ask you to save first: the possible categories depend on them;
- if the server refuses (the track was filed elsewhere in the meantime…), the box goes back to its state and the sentence at the bottom of the item details says why; with no answer from the server,
  the item details reload the track and the box shows what the reload found ("peut-être", "maybe", never "refusé", "refused"). If the item details cannot even be reloaded, the box goes back to its previous state and the
  sentence invites you to reload the item details;
- when read-only (same reasons as the tags), the frame is not shown: the tags tell the track's categories.

## The airing mask

The Diffusion section shows a clickable **7 days × 24 hours** grid (Monday first):

- click = one cell;
- click on the name of a day ("Lun", "Mar"…) = the whole day: the entire column opens, or closes if it was already fully open. The tooltip says what the click will do ("Mercredi : fermer les 24
  heures"). By keyboard, **Tab** to the day, then **Space** or **Enter**;
- click on an hour ("06h") = the same hour on all 7 days;
- **Tout ouvrir** ("Open all"), **Inverser** ("Invert");
- counter "n/168 heures diffusables" ("n/168 airable hours").

The generator respects this mask and never relaxes it; a manual insertion outside the mask is **flagged, never refused**. See [The 168 h airing mask](../programmation/masque-168h.md).

## Saving and closing

- **Ctrl+S** saves (without the permission to modify, the item details are read-only). The library row is reread after saving.
- Closing (Esc) asks for confirmation **only if a change would be lost**.
- The file and the analysis are never touched by an edit of the item details; the author, composer and publisher fields are never overwritten by a new scan.

Decisions: [ADR-0028](../../adr/0028-masque-diffusion-168h.md), [ADR-0022](../../adr/0022-refonte-ui.md) (batch D addendum).
