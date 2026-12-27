# Interface principles

**English** · [Français](PRINCIPES.fr.md)

Rules common to all the screens of the studio app. The [vocabulary](vocabulaire.md) settles the words, the [design system](design-system.md) gives the colours, the
sizes and the controls, [the Avalonia studio app](poste-avalonia.md) says how the code is organised. The code and the ADRs cite these rules by number (T1 to T12).

## Two uses

- **In the studio**: the **Antenne** ("On air") screen, in front of the eyes for hours. The time remaining, the title on the air, the mode, the next start and an alert are
  read at a glance; everything else is secondary.
- **In scheduling**: LOG, weekly grid, clocks, library, editors. Long lists, read closely.

A single, dense scale for both. The core of each screen fits in **1280 × 720** (T9).

## What comes first

1. The remaining time of the item on the air and its title.
2. The next item and the mode.
3. Active alerts, written out; nothing when there are none.
4. The playlist and the decks.
5. The cart wall, the tools, the status bar.

Nothing moves on the air path: no animation and no dialog box at the start, at the fade, at the stop or on a counter.

## The twelve rules

1. **T1, vocabulary.** French everywhere, one word per notion, the same on all screens. Never an ADR number, a file name, a contract version
   or a code value on screen (`Wording.BannedOnScreen`).
2. **T2, time.** A single format function, `TimeText`. Time of day "13:21:00"; duration "3:14" ("1:02:50" beyond one hour, never "03:14");
   offset "+0:12" / "−1:30"; remainder "−3:03", with tenths under 10 s ("−7.9"); precision "3:01.0" reserved for the cue and the mix; units written out
   ("2,8 s", "120 ms", "34 min").
3. **T3, a single primary action per screen.** It is the one you come there to do. Red is reserved for the air and for the verb of a destructive
   confirmation; a normal state is never red.
4. **T4, same skeleton.** Title and context at the top, body, actions in the same place from one screen to the next. Never two stacked action bars, never two visible
   **Enregistrer** ("Save"). A confirmation on closing only if something would be lost.
5. **T5, actions close to their object.** An action on a row is in the list bar and on right-click. A global bar contains only what
   works all the time.
6. **T6, keys.** A key has the same meaning on all screens: `ShortcutCatalog.Meanings` says which, `ShortcutCatalog.Uses` says where, and
   `ShortcutCatalog.Contradictions()` must stay empty. A gesture is always written through `ShortcutCatalog.Display`, which follows the system ("Ctrl+S", "⌘S").
7. **T7, confirmations.** The title is the question, the buttons are the verbs, the focus is on the safe choice, red only if the action destroys:
   `ConfirmAsync(question, détail, verbe, gravité, choixSûr)`. An item is named through `TimeText.ItemLabel` ("Artiste — Titre", i.e. "Artist — Title").
8. **T8, read before editing.** A list is shown for reading; editing is done in a pane or an expanded row, with fields as wide as their
   content.
9. **T9, fit in 1280 × 720.** Secondary panes fold first. A key text (title on the air, time, offset) is never truncated.
10. **T10, states written accurately.** "À venir" ("Upcoming") is not "absente" ("absent"). An inherited field shows the inherited value. An empty panel says what is missing and how to
    fill it (`EmptyState`).
11. **T11, colour of a discreet nature.** A labelled pill and a hairline, on a neutral row background.
12. **T12, case.** Sentence case everywhere, buttons included. Capitals are reserved for short states (ON AIR, PRÊT), for modes (AUTO, ASSIST, LIVE) and for
    air buttons (PLAY NEXT, FADE, STOP). They are written in the text; no style transforms the case.

## Colour

A colour never carries information alone: the state is also written out, or accompanied by an icon. A view uses only the tokens of the design system,
never a hard-coded colour. The contrasts are checked by the tests.

## Errors

- An error is written next to what it concerns, or in a banner. The server's refusal is quoted as is.
- The latest information ("Transition appliquée", "Élément ajouté", i.e. "Transition applied", "Item added") goes through a banner that interrupts nothing.

## Keyboard and accessibility

- Everything is reachable by keyboard, with a visible focus and a tab order that follows reading.
- No action only on hover. No air action behind a double-click or a context menu only.
- `AutomationProperties.Name` on everything actionable without visible text.
