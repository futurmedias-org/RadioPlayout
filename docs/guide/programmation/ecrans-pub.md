# Ad breaks in the hour

**English** · [Français](ecrans-pub.fr.md)

The H15 and H45 ad breaks are separate lists (PUB15, PUB45), generated and edited on their own, then copied into their place in the main hour
by a clock slot "Écran (liste séparée)" ("Ad break (separate list)"). So you see them ahead of time in the LOG and in the playlist, like
mAirList's sub-playlists.

## Separate lists

- The **main list** (id 0) carries the music of the hour.
- A **separate list** carries an ad break: `PUB15` ("Écran pub H15", target 1:35) and `PUB45` (target 1:20). It has its own clocks, its weekly
  grid, its generated hours and its **target length**.
- A typical ad break clock: opening jingle → **Spots (bloc pub)** → filling with fillers up to the target → closing jingle.

```bash
radio-server program lists RADIO
radio-server program list add RADIO PUB15 --name "Écran pub H15" --minute 15 --target 95
```

## Two ways to insert an ad break

| | "Écran (liste séparée)" slot | `InsertList` event |
|---|---|---|
| Where | in the main clock, at the place you want | an hourly event at :15 / :45 |
| When the ad break appears | at generation: in the LOG and in the playlist in advance | when its time comes |
| Time of the hour | its lines are lines of the hour (60:00 in total) | the main list reserves its place |
| Recommended | yes | for a clock that does not have its slot yet |

With the slot, the ad break's hour moves to the **INTÉGRÉE** ("included") state: the `InsertList` event does not insert it a second time
("écran intégré à l'heure principale : pas de seconde insertion"). The two mechanisms coexist without ever doubling an ad break.

## The "Écran (liste séparée)" slot

- **Chained**: the ad break follows the music block, like mAirList's `AllFromSubPlaylist` container.
- **Fixed time** (15:00, 45:00): the ad break starts exactly on time and the block before aims for that time.
- Only in a clock of the main list, once per list.
- The copies **follow their ad break**: a regenerated or edited ad break updates its copy in the scheduled main hour. An ad break line is
  replaced in the ad break's list (list selector). From the main hour, you remove it from the ad break and move the whole ad break
  (below).
- On screen: an "ÉCRAN PUB H15 · 1:35" band above the ad break lines (LOG and playlist), summary "2 écrans intégrés 02:55" (2 included ad breaks).

## Adjusting an ad break from the hour

In the main hour of the LOG, an included ad break is **one block**: its header ("ÉCRAN PUB H15 · 1:35") and its lines, including the
opening and closing imaging. You select it by its header or by one of its lines. You need an up-to-date server (contract 1.34). With an older
server, the gestures are greyed out and their tooltip says so.

| Gesture | On the ad break header | On an ad break line |
|---|---|---|
| **Suppr** (or "Retirer…") | removes the ad break from this hour (see [Free hour](heure-libre.md#removing-an-ad-break-from-an-hour)) | removes the line **from the ad break, for this hour only** |
| **Ctrl+↑ / Ctrl+↓** (or "Monter l'écran", "Descendre l'écran") | moves the whole ad break one step | moves the whole ad break one step |
| **Drag** | the whole ad break goes | the whole ad break goes |

- **Removing a spot**: the confirmation names the spot, the ad break, the hour and the campaign. Only this hour changes: the other hours of
  the ad break, the order of its other lines and the campaign stay. The booking stays: the campaign's report will count one airing fewer.
  A note says so in the ad break's hour.
- **The last spot** (the last line that is not imaging: jingle, sweeper, bed…): the studio app first offers to remove the whole ad break
  (otherwise only its imaging would air), then the spot alone.
- **Moving the ad break**: one step is an ordinary line, or another whole ad break. The ad break's fixed time (15:00 exactly) **stays at the same
  instant**: the line that takes its place inherits it, and the status says so ("l'heure fixe de 13:15:00 reste au même instant : elle passe à
  …"). If this fixed time would cut the track before it, the studio app says so (track and length cut) and asks: **keep the fixed time**
  (with the cut) or **make it soft** (default choice: it waits for the end of the track, nothing is cut). If no ordinary line can take it over,
  the ad break loses it, and the status says that too. Editing the ad break in its own list keeps it in its new place.
- **The other lines** jump over a whole ad break: "Monter" ("Move up") on the line after an ad break puts it before the ad break. Dropped on an
  ad break, a line falls before it (upper half of the block, header included) or after it (lower half); the line is drawn at the edge of the
  ad break.
- **What stays impossible**: replacing an ad break line or reordering an ad break's spots from the hour (do it in the ad break's list), moving a
  line or an ad break to another hour (remove it here, then insert it in the other hour from the Médiathèque pane), editing an hour that is
  already loaded (do it in the on-air playlist). A refused drop says so, on the targeted line and then in the status bar.

## Generating

"Générer" generates **all the lists, ad breaks first**, then the main one, which copies the freshly generated ad breaks or reserves their
place. An ad break generated alone (`--list PUB15`) recomputes the length of the main hours of the period. See
[Generating and regenerating](generation.md).

## Equipping existing clocks

`clock screens` converts the clocks already in the database:

```bash
radio-server clock screens RADIO --from-mairlist --source "<mAirList MySQL connection>" --dry-run
radio-server clock screens RADIO --from-mairlist --source "<mAirList MySQL connection>"
radio-server program clocks RADIO
```

- A **Spots** slot of a main list with no campaign, set at 15:00 or 45:00, becomes an Ad break slot to PUB15 / PUB45, keeping its time.
- With `--from-mairlist`, imported clocks with no Ad break slot get one, chained right after the block that preceded each original
  `AllFromSubPlaylist`.
- A clock that already has an Ad break slot is not touched; running again doubles nothing.

## Ad break events

Keep the "Écran PUB15" / "Écran PUB45" events **as long as a clock of the weekly grid does not have its Ad break slots**: they never double an
included ad break and they insert those that are not. When all the main clocks have their slots, you can switch them off:

```bash
radio-server event add RADIO "Écran PUB15" --hourly 15 --disabled --actions "InsertList list=PUB15"
radio-server event add RADIO "Écran PUB45" --hourly 45 --disabled --actions "InsertList list=PUB45"
```

Check on the air: `docker compose logs radio-server | grep InsertList` must write, at every :15 and :45, "écran intégré à l'heure principale
… : pas de seconde insertion", never "inconnue ou sans heure planifiée".

## Removing an ad break from an hour

On the ad break header in the LOG ("ÉCRAN PUB H15 · 1:35"), **Retirer de l'heure…** ("Remove from the hour…"; scheduled hour, up-to-date server):
the ad break is emptied for this hour in its list, its lines leave the main hour and its event no longer inserts anything. The other hours and
the campaigns do not change (one airing fewer in the report). An ad break inserted by its event is removed from its list (**Liste** selector,
then "…" › **Retirer cet écran de l'heure…**). Removing only its lines in the main hour would not be enough: the ad break would come back
through its event. See [The free hour](heure-libre.md).

Decisions: [ADR-0020](../../adr/0020-grille-rotations-listes.md), [ADR-0026](../../adr/0026-campagnes-publicitaires.md),
[ADR-0011](../../adr/0011-programmation-musicale.md) (addendum "ad breaks in the hour"), [ADR-0032](../../adr/0032-migration-mairlist.md).
