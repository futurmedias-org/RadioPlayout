# Generating and regenerating, nightly generation

**English** · [Français](generation.fr.md)

The server generates everything by itself, every night at 03:30, all the lists up to D+14, without touching existing hours. The music
scheduler regenerates a period when they have changed a clock, a sequence or a rule, with a mandatory preview.

## Generate = all the lists

"Générer une période" ("Generate a period") produces **all the lists, ad breaks first**, then the main list:

- the main list copies the ad breaks included by an "Écran (liste séparée)" slot, or reserves the place of the ad breaks that their event will
  insert;
- the hour is 60:00 in total, ad breaks included, at −5 s / +10 s ([Air time and the full hour](heure-complete.md));
- an ad break generated alone (`--list PUB15`) recomputes the length of the main hours of the period;
- only one generation at a time per station (manual or automatic): a second one waits, then answers "génération en cours" (generation in
  progress).

Hours **already loaded** in the playlist are never regenerated ("Heure déjà à l'antenne").

## Régénérer… (in the studio app)

The **Régénérer…** ("Regenerate…") button of the LOG tab (Ctrl+Shift+G):

1. **Period** and **time range** ("06:00" hour lists); the list ("Toutes les listes (écrans puis principale)" by default).
2. **Écraser les heures planifiées** ("Overwrite scheduled hours"): unchecked by default; **Conserver les heures modifiées à la main** ("Keep
   hand-edited hours"); draw number under "Avancé" ("Advanced").
3. **Preview** computed on opening, grouped by effect: to generate, to regenerate, kept, already in the playlist (untouchable, greyed).
4. The green button states its effect: "Régénérer 13 heures" (or "Rien à générer", neutral).
5. The **report** appears on the right after writing: a one-sentence summary, conflicts grouped by label, detail by list
   ("72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24)").

A day with no hours in the LOG offers "Générer la journée" ("Generate the day").

### Long generations (server 1.27)

Three weeks of all the lists takes several minutes on a large library. The server generates **in the background** and the studio app follows:

- the bar moves forward **hour by hour**: "Liste principale (3/3) : 412 heures sur 1545 · jeu. 19/11 14:00";
- the window can be **closed**: the generation goes on, the LOG says so and reloads at the end; **reopening Régénérer…** finds it again (even
  after closing the studio app or losing the network), otherwise it recalls the last generation;
- a time range over several days ("from 06:00 to 10:00 for 7 days") is **a single generation**; **62 days at most** per generation (beyond
  that, the preview and the button stay greyed);
- a **second generation** is refused at once, with who started it and how far it has got. If it is another studio app's, this one follows it to
  the end, then says that **your generation was not started** and recomputes the preview: start it again if needed;
- the studio app writes **"Génération refusée"** only if the server refused (nothing was started). If it does not know what happened (no
  answer, link lost, server restarted), it writes it in orange ("il continue peut-être la génération…", "it may still be generating…") and
  reloads the hours: **check before starting again**.

With an older server (1.26), generation stays in one piece, with no measured progress, but the studio app waits up to 30 minutes instead of 15
seconds and never says "refusée" when the answer does not come.

## Automatic generation

| Setting | Default | Command |
|---|---|---|
| Enabled | yes | `station set RADIO --auto-generate on` (or `off`) |
| Time | 03:30 (station time) | `--auto-generate-at 03:30` |
| Horizon | 14 days | `--auto-generate-days 14` |
| Alert | under 7 scheduled days | `--auto-generate-alert 7` |

- Every night: all the lists, from the next hour to the end of D+14, **without touching existing hours**.
- At server start: immediate catch-up if the horizon is under 14 days.
- **Incident in the studio app** if the horizon falls under 7 days (once a day) or if a generation fails (new attempt every 15 min, 8 at most
  per day). The horizon counts up to the first gap: a gap in the middle counts.
- Settings are read at every round (no restart); `default` restores the default value; `run --no-autogenerate` for one launch.

## On the command line

```bash
radio-server program preview RADIO 2026-10-05 24                      # preview
radio-server program generate RADIO 2026-10-05 24 --keep-manual        # all the lists, keeps the edited hours
radio-server program generate RADIO 2026-10-05 24 --keep               # keeps all the existing hours
radio-server program generate RADIO 2026-10-05 24 --list PUB15         # a single ad break
radio-server program generate RADIO 2026-10-05 24 --list MAIN          # the main list alone
radio-server program log RADIO 2026-10-05 18                           # read an hour
radio-server program log RADIO 2026-10-05 18 --list PUB15
radio-server station show RADIO                                        # read the settings again
docker compose logs radio-server | grep -E "Génération automatique|À CORRIGER|Incident programmation"
```

Number of hours: days × 24, plus 1 on the night of the switch to winter time. The music selection of regenerated hours changes (new draw):
hours prepared by hand need touching up again, and will then be kept by `--keep-manual`.

## Measurement

20,300 tracks, 24 hours generated and persisted in **1.2 s** on SQLite (target: under 10 s), before computing the effective air time; about
10 s afterwards, with the search for the −5 / +10 s window.

Decisions: [ADR-0011](../../adr/0011-programmation-musicale.md) ("full hour" addenda), [ADR-0020](../../adr/0020-grille-rotations-listes.md).
