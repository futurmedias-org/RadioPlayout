# The free hour

**English** · [Français](heure-libre.fr.md)

A **free hour** airs **in full**: nothing in it is cut or skipped, even beyond 60:00. It is the hour of a long show, a live broadcast, a
special evening: you put in what you want, ad breaks included (or you remove them). The next hour does not cut the show at its top: it
**resumes at the moment the free hour ends, aligned to the clock**, on what it had planned at that moment.

> [!NOTE]
> Example: the 20:00 hour contains the top, a promo, a track, a promo, then a 59:15 show that starts at 20:04:05. It ends at 21:03:20. Marked as a
> free hour, the show airs in full. At 21:03:20, the air segues into the line that the 21:00 hour planned for 21:03:20 (not its top). The top
> and what was planned between 21:00 and 21:03:20 do not air.

## Marking a free hour

Programmation › LOG, choose the hour, **Heure libre** ("Free hour") button in the hour's header (right of its title). A confirmation says
what will happen:

- the hour starts at its top, then airs in full; its **internal fixed and soft times** (a marker at :20, an ad break at exactly 15:00…) are
  **removed**: nothing in the scheduling cuts it, not even its fixed-time events (up-to-date server, see below);
- the next hour will resume at its real end, even if that changes, on what it plans at that moment; what it planned before, top included, will
  not air.

The hour then shows **HEURE LIBRE** (header chip, summary "PLANIFIÉE · HEURE LIBRE · …") and a **banner** says what will happen:

> Heure libre : elle dure 63:20 et passera en entier. L'heure de 21 h reprendra à 21:03:20 sur « Artiste — Titre » ; 2 lignes de 21 h ne
> passeront pas (« Top », « Jingle »).

Its "heure trop longue" conflict becomes **information** ("Heure libre : elle dure 63:20 et passera en entier. L'heure suivante
reprendra à 21:03:20…"): it is not a fault.

**Rendre ordinaire** ("Make ordinary"; same button) puts it back as before, without confirmation. The removed fixed times do not come back
("Régénérer l'heure" removes the mark and draws the whole hour again, with its markers).

### An hour already loaded

An hour **already loaded** in the on-air playlist (around H:45, or earlier through "Charger l'heure suivante") can also be marked, **as long as it
has not started**: same button, same confirmation, which adds "Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à
ses lignes à venir". Its internal fixed and soft times are removed in the on-air playlist too (its top stays). The next hour, loaded afterwards,
will resume at its end. **Rendre ordinaire** works the same way. The server refuses, saying why, if the hour has started: one of its lines has
left, is already committed for the segue, or starts in under 20 seconds. It also refuses if the next hour is already loaded (remove it from the
playlist first), or if a local studio holds the air. During the overrun of a free hour, the next hour can thus become free in turn, as long as
its resume line has not started: it then airs in full, right after the show.

What stays impossible:

- marking a loaded hour that has started (the button is greyed and says why), or a past hour;
- "Régénérer la suite" on a free hour, and on the hour after it as long as the free hour is on the air (its top would cut the show).

## On the air

- The free hour starts at its top, like any hour. Neither the top nor the fixed times of the next hour cut it; its own internal fixed times
  are removed.
- The next hour is loaded as usual 15 minutes before its time (or through "Charger l'heure suivante"). If the free hour is due to end after
  the start of the next hour, the latter is **aligned**: the line planned for the instant of the end starts right after, without waiting,
  from its beginning. What was planned before does not air (the LOG line writes it: "non diffusé : heure libre de 20 h jusqu'à 21:03:20") and
  an **incident** names them, spots included. The fixed and soft times further into the hour stay. An included ad break is never cut: if the
  resume falls inside it, it airs again in full from its opening.
- **The end can change after loading**: a track added or removed, a pause, an ad break inserted by its event. **In AUTO**, the server then
  re-aligns the next hour: a later end means the lines planned before the new resume no longer air (even if the hour had kept its top); an
  earlier end means the lines it had skipped come back and it resumes on the line planned for the real end, or at its top on the hour if the free hour ends
  before (the filler fills the gap before the top). It no longer touches anything in the 20 seconds before the resume.
- **Your edits to the next hour stay**: the server starts from the playlist as it is. A line you removed never comes back (unless you empty the
  playlist with "Vider" and then reload the hour: it then starts again from the LOG); a line you moved or an item you added by hand keeps its
  place. It only decides what airs around the resume.
- **In ASSIST, in LIVE, paused, when a local studio holds the air, or on the fallback stream**, nothing is re-aligned: the next hour stays as it was
  aligned (at loading or at the last switch to AUTO). Re-alignment resumes when AUTO returns.
- **PLAY NEXT during the show**: the air segues at once into the line that followed, that is, the resume line planned for the announced end,
  not the one planned for the instant of the stop. Right after it come back the lines planned from the stop: the hour thus airs the resume
  line, then those that preceded it in the LOG, then the rest. Stop before the hour: the top comes back at its time. The same applies when the
  show ends earlier, within 20 seconds of the stop (line removed at the last moment): the resume line starts early, and the lines planned from
  the real end come back right after it if it still lasts at least 20 seconds.
- **Never a silent wait** after a free hour: a soft marker of the next hour that the air would reach early starts at once. In front of a fixed
  time, the filler fills the gap, as usual.
- A free hour shorter than 60 minutes changes nothing: the next hour starts at its top.
- A 2-hour show: the hour it covers entirely does not air at all; the hour after resumes aligned to the end.
- Two free hours in a row: the second starts after the first, in full; the hour after resumes at the end of the second.
- A server restart during the overrun resumes the show where it was.
- **Fallback stream**: if it takes the air during a free hour (server stopped), it follows the same rule: nothing cuts the show at the top, the
  next hour resumes at its end on the line planned for that moment, whether the server had already loaded it or not. It re-aligns nothing
  afterwards (as outside AUTO).
- **Fixed-time events**: an event that falls during a free hour (or during its overrun) does not cut it. A "fixed time" ad break airs without a
  fixed time, **after the line on the air**: during the overrun, that is the end of the show, so the resume, and the next hour resumes after it. A cut
  planned by an event (skip to next, fade, stop, jump) is not executed. Each time, an **incident** says so ("Événement « Écran PUB15 » de 20:15
  pendant l'heure libre de 20 h : …"). A button, a shortcut or "Tirer maintenant" ("Fire now") remain deliberate gestures: they go through as they are.

> [!WARNING]
> What can still cut a free hour: an operator gesture (PLAY NEXT, a button that cuts). A generation that overwrites the hour (without "keep
> hand-edited hours") makes it ordinary. An hour whose next one is already loaded (loaded in advance through "Charger une heure") cannot be
> marked: remove the next hour from the playlist first. An ad break that must not air in the free hour is removed from the hour (below):
> otherwise it airs, shifted.

## Removing an ad break from an hour

For all scheduled hours, free or not: on the ad break header ("ÉCRAN PUB H15 · 1:35"), **Retirer de l'heure…** (or **Suppr** on the selected
header, or the right-click menu). The confirmation names the ad break and its lines. After this deliberate removal, the hour notes it as
information ("Écran … retiré de l'heure à la main par …"), no longer as a warning. The ad break is emptied **for this hour** in its list: its lines
leave the main hour and its event no longer inserts anything. The other hours of the ad break do not change. Campaigns keep their bookings: the
report will count one airing fewer.

An ad break inserted by its event (without a slot in the clock) is removed from its list: **Liste** selector at the top, the ad break, the
hour, then "…" › **Retirer cet écran de l'heure…**.

Not possible on an hour that is already loaded (the gesture is greyed, its tooltip says why; then remove the ad break's lines in the on-air
playlist when they are there) or an ad break that has already aired. With no answer from the server, the studio app says the ad break
**may** have been removed and reloads the hour.

## Studio app and server

You need an up-to-date server (contract 1.29): with an older server, the two gestures do not appear. An older studio app facing an up-to-date
server does not see the mark, but reads the information in the conflicts; the air does the same.

Removing a single spot from an ad break, or moving the whole ad break within the hour: see [Ad breaks in the hour](ecrans-pub.md#adjusting-an-ad-break-from-the-hour)
(contract 1.34).

Marking an hour that is already loaded, events that no longer cut the free hour and the fallback stream that follows it need a more recent
server (contract 1.31). With a 1.29 to 1.30 server, the button stays greyed on a loaded hour ("contrat 1.31 requis") and the confirmation warns
that a fixed-time event still cuts the free hour. The fallback stream follows the rule once its image is updated.
