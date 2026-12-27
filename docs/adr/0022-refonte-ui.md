# ADR-0022 — UI redesign: design system, three-band air window, shared skeleton

**English** · [Français](0022-refonte-ui.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia client (`src/Client/Radio.Client.Desktop`). The ergonomic choices still hold;
> the files, controls and classes cited here may have been renamed or removed.

**Date**: 2026-09-21 · **Status**: Accepted

## Decision
- **A design system in five dictionaries** loaded in this order: skin (`Colors.xaml` or `Skins/*.xaml`, index 0 replaced live by `SkinManager`), `Tokens.xaml` (8 px grid, sizes, radii, durations, opacities), `Typography.xaml` (four levels: display ≥ 96 px, title, body 22 px, secondary 16 px), `Icons.xaml` (one 24 × 24 vector set), `Controls.xaml` (an implicit style for **each** control used). Visual direction written in `docs/ux/PRINCIPES.md`; `UI-GUIDELINES.md` remains the short per-screen reference.
- **Three complete themes**: Studio Dark (studio), Bureau clair ("Light office", scheduling), Maximum contrast. Each skin redefines all the `Brush.*` keys; views only use `DynamicResource`. Contrasts and style coverage are checked by a static test (`DesignSystemTests`: primary text ≥ 7:1, secondary ≥ 4.5:1, text on accent ≥ 4.5:1 or ≥ 3:1 for bold light text on red/purple; no hard-coded colour; no `MessageBox`).
- **Sentence case by default**, capitals reserved for states, modes and air buttons. Two text colours on accent (`Text.OnAccent` dark for green/amber/blue, `Text.OnDark` light for red/purple).
- **Custom dialog** (`DialogWindow`) for every confirmation: red button and initial focus on Cancel when the action destroys, shortcuts written out; `IDialogService` unchanged for the ViewModels.
- **Gallery** `--gallery` (with `--skin <name>`) to see and capture all the components; `tools/ui-shots.ps1` produces the window screenshots in the three themes.
- **Three-band air window**: status at the top (mode, station, full-width alerts only when there are any, clock), playlist on the left and contextual area on the right (deck on air large with the remaining time as display, next deck medium, empty deck collapsed to one line, resizable cart wall; two decks A and B, like a two-player studio), a single ordered action bar at the bottom (air · modes · tools) with the last log information.
- **Shared skeleton for secondary windows**: title + context on the left, primary action on the right, body, one-line status bar (badge only on error).

## Rejected
- A third-party control library (MahApps, ModernWpf): heavy dependency, styles to override anyway, live theming less under control.
- Font icons (Segoe Fluent): depends on the Windows version; the embedded geometries render everywhere and recolour with the theme.
- Redoing the ViewModels: they do not move (tests unchanged); only the views and the dialog services change.

## Addendum of 2026-09-23 — fixed-height decks (feedback: "This look needs improving")
- **Finding from a screenshot**: the on-air card was washed in red (waveform without contrast, five reds competing: letter, badge, background, outline,
  STOP), the giant letter A facing a small B, the on-air card much taller than the ready card (the layout jumped at each transition),
  the level meter unreadable (tiny "CRÊTE" ("PEAK"), cramped scale, thin bars), two time typographies (giant amber "7.9" against small "−03:26"),
  "intro 00:09" displayed when the intro was over, the exclusivity note in amber like an alarm, a header crushed by the counter.
- **Decision**: the three-size card (large / medium / collapsed) of the original decision is abandoned. **A single card**, same height and same
  structure in the six states (empty, ready, on air, pause, fade, error): 90 px header (40 × 40 letter tile in the state colour, 20 px
  title, artist, chips; written state badge, 38 px mono time, sub-line), 60 px full-width waveform, 40 px level meter, 44 px buttons. The state is conveyed by
  **a 6 px bar** on the left edge, a **written badge** and the tile; the surface stays neutral (state tint at 7%, 1 px outline at 50%).
  Red = on air, green = ready, amber = pause / fade, dark red = error, grey = empty. Like the mAirList or Zetta players: calm, the state
  carried by a bar and a word, never by a wash.
- **Time**: one format, one size (`FontSize.Deck.Time` 38 px, third size of the Display level) on both decks: "−03:26" on air,
  tenths only under 10 s ("−7.9"), amber under 10 s, red under 3 s, **steady** (no more pulsing); duration "3:31" in secondary text on the
  ready deck. Below: "fin HH:mm:ss" ("end HH:mm:ss", projected time = UI clock time + remainder) or "attend la fin du deck A" ("waiting for deck A to end") in muted text.
- **Live chips** under the title: INTRO 0:07 (countdown to the next second, only during the intro), OUTRO, SEGUE, FICHIER MANQUANT ("MISSING FILE"): a
  colour bar + a label on a neutral background, never one more solid background.
- **Level meter** redone (`LevelMeterControl`): two 8 px bars, green / amber / red segments (`Brush.Meter.*`), peak held 1.5 s then falling at
  24 dB/s, saturation dot (≥ −0.5 dBFS, 2 s), graduations 0 / −6 / −12 / −24 / −40 with 0, −12 and −40 written; no background, present (empty) on
  the ready deck so that the column keeps its width.
- **Compact waveform**: letters S · O · OUT at the top of the lines (giving way when they would overlap); never drawn on red.
- **Buttons**: 44 px, equal widths, icon + label + written shortcut (Space / F10 / F12: default gestures of the catalogue, like the bottom
  bar); STOP in desaturated red (`Brush.Deck.StopButton`), PLAY / RESUME in green only when they can act (neutral otherwise), purple PFL
  during listening (`DeckViewModel.IsPflPlaying`, set by the main ViewModel). Commands and CanExecute unchanged.
- **Motion**: the only animations are the fall of the level meter peak and a 150 ms opacity fade at each state change; no more
  blinking (PAUSE badge, countdown).
- **Skins**: sixteen additive keys per theme (`Brush.Deck.{OnAir,Ready,Paused,Error,Empty}` and `.Text`, `Brush.Deck.StopButton` and `.Text`,
  `Brush.Meter.{Low,Mid,High,Peak}`), no existing key modified; text / fill ≥ 4.5:1, fill / Surface.1 ≥ 3:1, segments /
  Surface.2 ≥ 3:1, checked in the three skins (`DesignSystemTests`). Text on a fill follows the theme convention (dark on green /
  amber / grey, light on red) rather than systematic white: white does not hold 4.5:1 on amber or green. In Bureau clair the green and
  amber of the decks are darkened (`#1F8F45`, `#C27400`) to hold 3:1 as a bar on white.
- **ViewModel**: everything the card displays is computed in `DeckViewModel` without a UI (`StateKind`, `StateTone`, `StateBadgeText`, `TimeText`,
  `RemainingText`, `RemainingTone`, `EndTimeText`, `InfoText`, `ShowIntroChip` / `IntroCountdownText`, `ShowOutroChip`, `ShowSegueChip`,
  `PlayHintText`, `IsPflPlaying`, `Now` set at each tick); `SizeState`, `CountdownText` and `IsEndingSoon` disappear. Tests: `DeckVisualTests`
  (computations), `PlayerDeckSmokeTests` (six states × three skins off screen: no exception, same height, same structure, expected buttons).
- **Rejected**: hatching for the error (a patterned brush per skin for a rare state: dark red + FICHIER MANQUANT is enough); the big
  red intro number (replaced by the INTRO chip, which counts down without making the header jump); remapped shortcuts on the buttons (the window
  keeps the default gestures, like the bottom bar; `MainViewModel.SetDeckHints` is ready for the composition root); systematic white on
  fills (contrast).

## Addendum of 2026-09-24 — responsive windows (feedback: "every window must be responsive")
- **Finding**: the air window was designed for 1920 × 1080 (1900 × 1040 at opening, minimum 913 × 518), with pixel widths
  in the bars and columns, `StackPanel`s that overflowed and no breakpoint: on a 1366 × 768 laptop or at 125 – 150%
  scaling, the cart wall went under the bottom bar, the navigation bar wrapped to a second line, the playlist cut its columns; the
  secondary windows opened larger than the screen.
- **Decision**: three width classes shared by all windows (`Services/Responsive.cs`, inherited attached property
  `Responsive.SizeClass`: Compact < 1280, Regular 1280 – 1799, Wide ≥ 1800, recomputed on the window's `SizeChanged` by
  `Responsive.Track`), completed by a height class (`HeightClass`: Short < 800, Medium < 1000, Tall) and a boolean `IsDense`
  (Compact or less than 1000 px high); helpers `MinSizeClass` / `MaxSizeClass` to hide an element outside its range; `FitToScreen`
  bounds the window to the work area of its screen at `SourceInitialized` (the framework applies the requested size and centring **before** this
  event: what is changed there is pushed as is to the system window) then recentres it. Common contract: declared minimums (air
  1024 × 640, secondary 800 × 520 unless less is needed), `CanResize`, star / auto `Grid`, truncated or wrapped text, vertical lists,
  `SizeToContent` reserved for dialogs and login.
- **Air window**: a single `Grid` for the body; the playlist takes the full height on the left, the decks on the right; the cart wall is
  stacked under the decks (window of at least 1280 × 800) or becomes a drawer over the right part of the playlist (CARTWALL and
  STOP CARTS toggle in the bottom bar, Esc closes it, F1–F12 active with the drawer closed): the decks are never covered. Navigation bar as an
  `OverflowPanel`: the tools that no longer fit move into a "⋯" menu with their shortcut, in order. Playlist: fixed-width number
  columns, "Title · artist" computed on the remaining space (never horizontal scrolling), INTRO / CATÉGORIE removed in Compact,
  artist in its own column in Wide. Status band: technical chips that wrap, healthy chips and date hidden in Compact.
  Bottom bar: PLAY NEXT / FADE / STOP keep 48 px, shortcut sub-labels hidden in Compact, modes tightened, the last information
  takes all the remaining space. Decks: dense card (82 / 36 / 40) as soon as the window is narrow or short, structure and commands unchanged.
- **Secondary windows**: Paramètres (opens at 1280 px, navigation 200 → 150 px, accounts form on one column in Compact,
  accounts column that scrolls on a short window with a 160 to 320 px list, computed IDENTIFIANT / NOM AFFICHÉ columns, STATIONS
  and DERNIÈRE CONNEXION removed in Compact), login (560 px minimum, content-fitted height bounded to the screen, error that wraps), help and conflict
  help (lists that scroll), gallery (`WrapPanel`), dialog (buttons in a `WrapPanel`).
- **Tests**: `ResponsiveAssertMain` (off-screen layout, no visible element outside the client area, no content clipped by a
  `ScrollViewer` without horizontal scrolling, key controls visible) and `ResponsiveMainSmokeTests`: five sizes × three skins for each
  window of the group, drawer open and closed, columns per class, size classes and `OverflowPanel` as unit tests.
- **Rejected**: a third "cart wall next to the playlist" column in Wide (at 1920 × 1080 a full-height cart wall gives cells of
  120 × 280 px; useful only beyond 2300 px); decks side by side in Wide (at 1920 the on-air title would lose half its
  width); a measuring panel for all the bars (the classes are enough everywhere, only the navigation bar gets an
  `OverflowPanel`); hiding the header subtitle in Compact (the help windows are naturally under 1280 px: they
  would lose their context there); an air window that simply scrolls (the air never scrolls).

## Addendum of 2026-10-01 — 2026-10 redesign: foundation
- **Finding** (audit of client 0.2.12, 62 renders): the Programmation window stacks the bars of five editors; green no longer means anything
  (three primaries per window, disabled primary "dimmed green"); code leaks onto the screen ("Music", "WasapiShared", "Ctrl+D1",
  "ADR-0027"); five time formats for the same thing; the same keys change meaning from one window to another; the 30 confirmations
  have the same red "Confirmer" dialog; responsive tests do not see a title reduced to ".". The redesign starts with **a foundation**
  (shared files, alone, first) then **five** parallel **batches** (A air, B scheduling, C clocks and grid, D media and tools,
  E client and operations), each owning its windows. This addendum describes the foundation; the rules **T1–T12** are written in
  `docs/ux/PRINCIPES.md`, now the **only source** of the common rules (`UI-GUIDELINES.md` describes the screens and refers to it; PRINCIPES
  is brought back in line with ADR-0024: body 15 px, buttons 32 px, deck time 38 px, no longer 22 / 48 / 96 px).
- **Buttons** (`Themes/Controls.xaml`): styles named by role — `Button.Primary` (a single green per window), `Button.Secondary` (default
  style), `Button.Ghost`, `Button.Destructive` (verb of a destructive confirmation; `Button.Danger` remains as the old name), `Button.Link`
  (new skin key `Brush.Link`, ≥ 4.5:1), `Button.Air` / `.Go` / `.Stop`, `Button.Icon`. **A disabled solid button becomes neutral**
  (`Surface.3` background, primary text, muted), never dimmed green or red. **A button's content takes the button's colour**: implicit
  style `Text.Inherit` of the TextBlocks in `Button.Base` (declared content) and in the template's `ContentPresenter` (text label); the
  `Foreground="Brush.Text.OnAccent"` set by hand in the windows' solid buttons are removed (or bound to the button's colour for
  shortcuts with a local style), otherwise the disabled neutral would have carried dark text on a dark background. `Text.Hint` for a written
  shortcut on a button. Sentence case by default: no style transforms case, capitals remain reserved for states, modes and
  air buttons.
- **Type chip and rule** (`Controls/TypeChip`, `TypeRule`, styles `Chip.Type`, `Rule.Type`): kind code written on its colour
  (light or dark text chosen by contrast in each skin), name in a tooltip, 3 px rule; **empty state** (`Controls/EmptyState`,
  `Text.Empty`): what is missing, the detail, the action that fills it.
- **Skeleton**: `WindowHeader` (title, context, state badge, page actions; 8 px below) and **`WindowFooter`** (one-line status
  or amber badge on error; secondaries · Cancel / Close · primary on the right; buttons that wrap; "Fermer" instead
  of "Annuler" in non-modal windows; optional Esc so as not to steal the key from windows that already handle it).
- **Dialogs**: `IDialogService.Confirm(question, detail, verb, ConfirmSeverity, safeChoice = "Annuler")` as a **default member** (an
  implementation that does not know it falls back to the old `Confirm(title, message)`, kept for the migration of the 30 calls by the batches);
  `DialogWindow(ConfirmRequest)` / `DialogWindow.Ask`: title = the question, button = the verb, red and focus on the safe choice only if
  destructive ("Entrée" is no longer written on the red button since Enter goes to the safe choice), green and focus on the verb otherwise. No multi-choice
  API existed: none is added.
- **Times and names** (`ViewModels/TimeText.cs`, rule T2): time of day "13:21:00", duration "3:14" / "1:02:50", offset "+0:12" /
  "−1:30" (true minus sign), remainder "−3:03" then "−7.9" under 10 s, intro countdown "0:07" to the next second,
  precision "3:01.0" (cue and mix), units "2,8 s" / "120 ms" / "34 min" / "1 h 05 min", day "jeu. 01/10", and the name of an item
  `ItemLabel` "Artiste — Titre" (the title alone without an artist, never "– Titre"). `Labels.Clock`, `ShortClock`, `Countdown` and `Type`
  keep their API and delegate: **the format therefore changes from the foundation** everywhere they are used ("03:05" → "3:05", "-01:30" → "−1:30",
  "−03:26" → "−3:26" on the deck, chips "BED" → "TAPIS", "HOOK" → "EXTR"); the tests that froze the old format are updated.
  The formats specific to a window (`ClockPlanner.Clock`, `CueTime`, `MediaBrowserFormat`, inline formats) migrate with their batch.
- **Vocabulary** (`docs/ux/vocabulaire.md`, `Services/Wording.cs`): enchaînement (not segue), début / fin (not cue-in / cue-out), extrait
  (not hook), sonie, tapis, "Spots (bloc pub)" / "Écran (liste séparée)" / "Extraits à venir", numéro de tirage (not seed), liste (not
  log list), thème (not skin), WASAPI partagé; table of code terms to ban with their replacement, searched as whole words.
- **Keys** (`Services/ShortcutCatalog.cs`, rule T6): display in French ("Ctrl+1", "Espace", "Entrée", "Suppr", "Ctrl+↑",
  "Ctrl+Maj+G"), single `Meanings` table (the meaning of a key across the whole client, read by the F1 help and the Settings), `Uses` inventory
  of each window's keys (kept up to date: a test compares it to the XAML `KeyBinding`s) and `Contradictions()` (keys that contradict
  their meaning: Space and Ctrl+Enter in the library, Ctrl+T / Ctrl+G / Ctrl+E / R in the LOG, Alt+↑/↓ in the clocks, Ctrl+I / Ctrl+O /
  Ctrl+E / Ctrl+← / S in the cue, Ctrl+R / R / S in the voice track, Ctrl+D in the air-check recordings, Ctrl+X on air), each with the batch that
  fixes it. **No key assignment is changed by the foundation.** Capture to back it up: `GestureCapture` (pure, testable) and
  `Controls/GestureBox` (field that batch E plugs into Paramètres › Raccourcis; refuses a lone letter, the cart wall keys, Alt+F4).
- **Responsive tests**: `ResponsiveAssertText` ("key text not truncated": space requested by the text compared to the visible space —
  ellipsis, clipping by a parent, field whose text scrolls — without counting the direction in which a list scrolls), with `TextNotTruncated` /
  `AssertTextNotTruncated` in the helpers of the three groups; tried on the air window at 1280 × 720, it finds the "Catégor…" and "Recur…" of
  the audit and the H / S badges clipped by 2 px.
- **Rejected**: applying the new styles in the batches' windows (each batch does it in its own files; the foundation only fixed the
  hand-set text colours that the disabled neutral made unreadable); an automatic capitalisation of the air
  buttons (a `ContentTemplate` would break composite contents); keeping the old rendering behind `Labels` (the single format would only
  serve after five migrations); a multi-choice dialog (no call needs one today).

## Addendum of 2026-10-01 — 2026-10 redesign: batch E, client and operations
- **Finding** (renders `01-connexion*`, `15-piges-*`, `16-parametres-*`, `17-aide-*`): two greens for a single path at login ("Se
  connecter" then "OUVRIR L'ANTENNE" dimmed green even before connecting), local studio mode as a checkbox at the bottom of the page, error far from the field,
  "contrat 1.5"; the client's Paramètres mix this client's settings and the server's accounts (two green "ENREGISTRER", "Appliquer"),
  "WasapiShared", shortcuts typed as text ("Ctrl+D1", "Space"), "client.json", technical console first (monitor before the rules,
  three greens); air-check recordings: retention and quality (server setting) always visible, 12 hours visible out of 24 at 1280 × 720, upcoming hours written
  "absente", Ctrl+D meaning "duplicate" elsewhere; help limited to the air window, badly aligned capsules.
- **Login**: one column, **a single green button at a time** — "Se connecter" (Enter) then "Ouvrir l'antenne RADIO" (Enter), the other
  does not exist; "Chiffré" / "Non chiffré" ("Encrypted" / "Not encrypted") written under the server (ADR-0039 unchanged); once connected, account and password
  fold into "✓ Connecté : Julie Martin · animateur · Changer de compte"; then the air window and the **mode** in two written cards
  ("Télécommande : le serveur joue l'antenne ; ce poste la pilote" / "Studio local : ce poste joue l'antenne sur sa carte son");
  **the error is written under the field it concerns** (`ConnectErrorPlace`: server — unreachable, certificate refused, incompatible version;
  password — credentials refused, wrong account on reconnection; air window — no station, local studio refused; otherwise above the
  action) and says what to do ("Serveur injoignable : studio:8080 ne répond pas (…). Vérifiez l'adresse, le réseau ou le pare-feu.", "Ce
  poste (version 0.2.12) n'est pas compatible avec ce serveur. Mettez à jour le poste : Paramètres › Serveur › Vérifier maintenant."); a
  refused certificate keeps the policy sentence as is. Footer: "Ce poste : version 0.2.12 · serveur 0.1.0-28", never a
  contract. "Redémarrer pour mettre à jour" (ADR-0037) becomes secondary: green stays for the air window. Names kept for the other batches
  (`HeadingText`, `ConnectActions`, fields named "Adresse du serveur" and "Nom du compte").
- **Paramètres: two spaces, one model each.** Grouped navigation "**Ce poste**" (Serveur, Audio, Fichiers, Voice tracking, Raccourcis,
  Console, Diagnostic = log file + version) and "**La station**" (Comptes, set on the server). Each section has the common header
  (`WindowHeader`: title; context "Ce poste « Studio A » · …" or "La station · réglée sur le serveur, pour tous les postes : chaque
  action s'applique tout de suite"; short badge ANTENNE TENUE / LECTURE SEULE / ADMINISTRATEUR; section actions: Compter les
  périphériques, Vider le cache…, Importer / Exporter / Tout remettre par défaut, Ouvrir le dossier, Actualiser F5). **A single footer**:
  "status · Annuler · Enregistrer (Ctrl+S)" on "Ce poste", "Fermer" alone on "La station" (never two Enregistrer); "Appliquer"
  leaves the screen. Cancel (and Esc) **asks for confirmation only if something would be lost** (`IsDirty`: this client's draft compared to
  opening or to the last save, console included; "Abandonner les modifications de ce poste ?", destructive, safe choice
  "Continuer l'édition"); Esc first abandons the input in progress (account form, console learning). Comptes is listed
  for everyone: without an administrator, the section says why it is closed (no more lost sentence in SERVEUR). "Serveur" keeps its name: the
  certificate refusal sentence (Radio.Client.Core) refers to "Paramètres › Serveur". `SettingsSection.About` remains in the enumeration and
  leads to Diagnostic.
- **Vocabulary and case (T1, T12)**: driver "WASAPI partagé / WASAPI exclusif / ASIO" (`Wording.AudioApiName`; the file keeps the code
  value); log file levels in sentences ("Normal", "Discret", "Détaillé"); labels in sentence case above the field, the
  detail below ("https://serveur:8443 ; une adresse en http bascule…") or the unit beside it ("ms", "Hz · 0 = aucun", "dBFS",
  "Mo") instead of notice labels in parentheses; "Gate"; no more "client.json" ("le dossier des réglages de ce poste").
- **Shortcuts (T6)**: one row per air command, **capture to back it up** (`GestureBox`; F1–F12 and Shift+F1–F12 refused), display
  in French, help groups (Antenne, Modes, Ligne de la playlist, Fenêtres et outils), "par défaut : Ctrl+R · Rétablir" when the gesture
  has changed, **conflict written on the row**: duplicate ("Même touche que « ON (jouer maintenant) »", blocking at save as before)
  or different meaning in the rest of the client according to `ShortcutCatalog.Meanings` ("Ailleurs dans le poste, Ctrl+S veut dire : Enregistrer…",
  warning). The captured gesture "Ctrl+1" equals the default "Ctrl+D1": no override is written.
- **Console (T8, ADR-0038)**: **rules first**. The link fits on one line ("Liaison · Connectée depuis 15:21:45 · …",
  Connecter, Déconnecter) and "Réglages et diagnostic ▸" expands driver, address, port, chunking, search, capture and plain monitor
  (expanded by default as long as there is neither driver nor address); then the learning banner, the rules bar (secondary), the **list in
  read mode** (cells wrapped on two lines rather than cut) and the **details of the chosen rule in a pane on the right** (under the list in
  Compact). The only green is Enregistrer.
- **Accounts (T8)**: list in read mode, form in an expanded row below; "Ajouter" green as long as no form is open
  (disabled, hence neutral, during input), "Enregistrer le compte" (Enter) in the form; "Supprimer…" secondary;
  "Réactiver / Désactiver" in sentence case; deletion through `Confirm(question, detail, verb, Destructive)`.
- **Air-check recordings**: the **24 hours fit at 1280 × 720** (56 px cell on short height; a test checks each cell without scrolling);
  **retention and quality (server setting) collapsed by default at all sizes** behind "Rétention et qualité ▸", the retention line
  remaining readable; **actions near their object**: "Télécharger la journée" on the displayed day, "Tout cocher · Décocher ·
  Télécharger (3)" (the only green) in the bar of checked hours, right under the cells, with "3 heures cochées · 165,0 Mo"; "Ouvrir le
  dossier" on the downloads strip; **accurate states**: "à venir" for the future hours of the day (after the hour currently being
  recorded when the server records, otherwise after the client's hour), "absente" for a past hour without a file, summary "4
  heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir"; cheat sheet removed from the subtitle (context "RADIO · l'antenne enregistrée heure
  par heure sur le serveur"); common footer (last information or error as a badge, Fermer · Esc). **Keys**: Ctrl+D is given back to
  "duplicate"; download the checked hours = **Ctrl+Shift+S** ("save as": a copy on this client, meaning added to `Meanings`),
  the day = Ctrl+A then Ctrl+Shift+S (Ctrl+Shift+D removed), F1 = help. Closing during transfers is a normal question (nothing is
  lost: the `.part` files resume), safe choice "Continuer les téléchargements".
- **Help (F1)**: all the client's keys read from `ShortcutCatalog` — each window's inventory (`Uses`), the effective gestures of the
  air window (remapped: "par défaut : Ctrl+R" as a detail) and the common meaning (`Meanings`, group "Partout") — grouped by window, **the
  window that opens it first** (`HelpWindow(gestures, ShortcutScope)`: the air window by Ctrl+F1, the air-check recordings and Paramètres by F1; the
  other batches can open it the same way); search (case and accents ignored) and filter by window; key capsule on the left, centred on
  the row, shared column; empty state written.
- **Gallery**: subtitle with the spacing of ADR-0024 (no more "8 px grid"), swatch without hand-made type chips (the
  `TypeChip`s show them; no more "VOIX"), link (`Brush.Link`), `Text.Empty`, `TypeChip` instead of a hand-written "MUS" badge.
- **Rejected**: moving retention and quality into Paramètres › La station (the Paramètres ViewModel is built by `App.xaml.cs`, outside the
  batch: to be done at merge by passing it the air-check store); listening (PFL) to an air-check cell (a headphone preview player is needed in
  the window: separate work); a side pane for the accounts form (the six-column list would no longer fit at 1280 px);
  `RadioButton` / `Expander` (no implicit style in `Controls.xaml`: `ListBox` cards and `ToggleButton` toggles instead).

## Addendum of 2026-10-01 — 2026-10 redesign: batch A, air window
- **Finding** (renders `02-antenne-*`, client 0.2.12): the top bar mixed windows and line actions greyed out for lack of a selection
  ("Cue Ctrl+E", "Voice track Ctrl+T", "Mix Ctrl+X"); two rows of eight buttons above the playlist, three at 1280 × 720;
  the title of the on-air line reduced to "." by the ON AIR and INTRO 5 badges; "INTRO 5" in the list and "INTRO 0:06" on the deck
  at the same instant; two big 38 px numbers (the remainder on air and the duration of the next one); ON, PLAY NEXT and PLAY in green; four
  healthy chips in the status band and the "SILENCE 4 s" alert reduced to a chip; lines fully tinted by kind (patchwork,
  played lines and selection hard to read); cart wall cells of 280 × 230 px at 2560 × 1440; "Cartwall 7,5 ms" shown to the presenter; SOLO in
  solid purple; "Catégor…", "Recur…" columns cut; Ctrl+X ("cut" everywhere on Windows) for the mix editor.
- **Top bar = windows** (T5): Programmation, Médiathèque, Piges; Paramètres, theme, help. It no longer contains anything
  greyed out for lack of a selection. Cue, voice track and mix act on a line: they move to the playlist's action row and to the
  right-click menu (mAirList's gesture).
- **Playlist**: "Playlist" header + hour summary (upcoming, end, FIXED TIME, OFFSET) + **"Toute la playlist ▾"** (load the next
  hour, remove played ones, clear: the actions on the whole list); **a single row** of actions on the chosen line (`LineTools`,
  `OverflowPanel`): ON · PFL · Jouer ensuite · Retirer, then Cue · Voice track · Mix · Recycler, what does not fit goes into "⋯" with its
  shortcut; all neutral. Columns computed on **the actual width of the list** (not the size class): Time · Type (`TypeChip` chip)
  · "Title · artist" · **State** (fixed column: ON AIR, "INTRO 0:07", MANQUANT) · Duration · End, then Intro and Category
  only if the title keeps 220 / 300 px, the artist in its own column beyond 560 px; the "Reste" ("Remaining") column disappears (the remainder is the
  big number of the deck). Neutral lines (T11): 3 px kind rule at the edge + chip, on-air line tinted red with a thin border,
  selection in solid background with a thin border, past lines greyed out. The end-of-hour band wraps instead of being cut. Empty
  playlist: `EmptyState` with Charger l'heure suivante · Médiathèque · Programmation.
- **Decks**: only the remainder on air is 38 px; the duration of the ready or empty deck goes to 20 px muted (the addendum of 2026-09-23
  "a single time size" is revised); PLAY and RESUME neutral (**a single green: PLAY NEXT**, T3; the READY state is read from the bar,
  the tile and the badge); type chip from the foundation; "ENCHAÎNEMENT" instead of "SEGUE" (vocabulary); the full name in a tooltip.
  The line's intro countdown takes the deck's at each tick and as soon as its markers arrive: the same text at the same instant.
- **Status band**: a single **"TECHNIQUE OK"** chip when server, database, encoders and console are fine (one-line detail per state
  in a tooltip, "TECHNIQUE OK · NON CHIFFRÉ" when the link goes in clear: security stays written, ADR-0039); otherwise **each
  failure written in amber** (SERVEUR PERDU, SESSION EXPIRÉE, BASE PERDUE, "Contribution COUPÉ", CONSOLE PERDUE); the ready update
  becomes neutral. **Air alerts in a full-width band** under the status band (`AlertBand`, amber, 20 px), nothing when there are none.
- **Cart wall**: cells capped at 96 px high in Wide and playlist at 2/3 of the width (3/5 otherwise): the space gained goes back to the
  playlist; content stretched to the corners (shortcut top left, duration bottom right), light text on the ON AIR red, "MANQUANT"
  as in the playlist; **SOLO | MIX** as two written choices (selection background, no more purple); latency in a tooltip, written in
  amber only beyond 40 ms; edit panel without green ("Appliquer", "Vider la case", "Ajouter une page", "Fondu … ms").
- **Formats and names (T2, T7)**: times, durations, remainders, offsets and countdowns of the air window go through `TimeText` (no more hand-written time format or through `Labels.Clock` / `Countdown`);
  named confirmations: "Retirer « Stromae — Alors on danse » de la playlist ?" (title alone for a jingle), red button "Retirer";
  "Vider la playlist ?", button "Vider la playlist"; correctly pluralised messages ("3 éléments joués retirés de la playlist"), item
  named by `TimeText.ItemQuoted` (the voice track insertion message keeps the title alone, like the voice track window).
- **Keys (T6)**: the mix editor moves from Ctrl+X to **Ctrl+Shift+X** (same letter, "X-fade"; Ctrl+X remains "cut" in the common
  meaning), becomes **remappable** like the cue and the voice track (`ShortcutCatalog.All` "MixEditor", Paramètres › Raccourcis); no
  more contradiction on the air window in `ShortcutCatalog.Contradictions()`. Fixed air keys unchanged (Space, F10, F12, Ctrl+1/2/3,
  F1–F12 and Shift+F1–F12). Help opens on the air window (`HelpWindow(gestures, ShortcutScope.Antenna)`).
- **Tests**: `ResponsiveMainSmokeTests` (columns at the list's width with the title kept, top bar = windows, a single row
  of actions, twelve whole lines at 1280 × 720, technical chip and alert band, **whole key texts** — title, time and sub-line
  of the decks, intro chip, clock, hour summary, times, ends, durations and states of all the visible lines, break and end-of-hour
  bands — at 1280 × 720, 1600 × 900, 1920 × 1080, 2560 × 1440 then 1280 × 720 again, in the three themes), `PlayerDeckSmokeTests`,
  `HourEndTests`, `ScreenGroupsTests`, `SessionExpiredBannerSmokeTests` and a new `AntennaRefonteTests` (confirmations, formats,
  identical intro countdown, technical chip, SOLO / MIX, Ctrl+Shift+X).
- **Rejected**: keeping the cart wall stacked at 1280 × 720 (140 px would remain under the decks for twelve cells: it stays a drawer under 800 px
  high); merging the state and the remainder into a single column (ON AIR and the intro countdown read better alone, the remainder is on the deck);
  a state column that would also write "joué" ("played", past lines are greyed out); RESUME in green during a pause (two greens on
  screen; the amber PAUSE badge conveys the urgency); removing the offset from the status band (it is air information, not technical);
  a key without X for the mix (Ctrl+J, Ctrl+Shift+M): Ctrl+Shift+X keeps the letter that presenters know; changing `OverflowPanel` for
  an always-visible "⋯" (foundation): the actions on the whole playlist have their own button in the header.
- **Known limit**: off screen, the responsive tests deduce the size class from the client area (1280 × 720 gives 1264 px, hence
  Compact); a maximised 1280 px window is Regular (`UxAuditShots` renders). Since the columns depend only on the list's width,
  the layout checked is the same; only the written shortcuts and the healthy chip differ.

## Addendum of 2026-10-01 — 2026-10 redesign: batch D, media and tools
- **Finding** (renders `10-mediatheque-*`, `11-fiche-*`, `12-cue-*`, `13-mix-*`, `14-voice-track-*`): library in English ("Music",
  "IDs", "Beds"), tree that repeats the chips and filters, lines tinted by type, actions far from their line (Space and Ctrl+Enter
  with the opposite meaning to the rest of the client); item details with five tabs in capitals, fields stretched over 1,000 px, "METTRE À LA CORBEILLE";
  cue and mix in "03:05.000", "−02:22", CUE-IN / SEGUE / HOOK, Ctrl+I / Ctrl+O / Ctrl+E taken by the editor and arrows with the opposite step
  to the mix; voice track with a "00:08.0" counter, unwritten states, R / S / Ctrl+R meaning something else elsewhere, "GATE" / "COMP" chips.
- **Library** (`MediaBrowserPanel`, `MediaBrowserViewModel`): common "Médiathèque" header that writes the target ("Insertion vers :
  playlist"); type chips in French in trade order (`Wording.KindPlural`: Tout, Musique, Jingles, Pubs, Infos, Voice tracks,
  Tapis, Flux, Commandes); "Filtres rapides / Parcourir" tree without duplicates (`VisibleNodes`, `IsDuplicateNode`) or codes in front of names;
  neutral lines with `TypeChip` and 3 px rule (like the playlist); durations, dates and loudness in `TimeText` / French; **secondary
  columns removed according to the actual space** (`DropOrder`, `ColumnsToDrop`, LIFO stack: they come back in reverse order) instead of the
  size class; bottom bar in the order of the common footer with "⋯" at all sizes and "En suivant · playlist" the only green;
  "Fermer" when the library is a window (`CloseHost`). Trash through `Confirm(question, detail, "Mettre à la corbeille", Normal)`:
  reversible, hence not red.
- **Item details** (`MediaDetailWindow`, `MediaDetailViewModel`): 1,280 px; reading line and written states in the header; five sections in
  trade order (Identité, Antenne, Diffusion, Fichier, Historique; `MediaDetailSectionItem`); fields at the width of their content in
  a `WrapPanel`; type in a French list (`MediaKindOption`); markers **in read mode** (`MediaMarkerLine`) with "Éditeur de cue…" to
  change them (read before editing); dates in a calendar; history fully dated; "Mettre à la corbeille…" / "Restaurer" in "⋯";
  **confirmation on closing only if something would be lost** (`IsDirty` by field signature, taken at load and at
  save).
- **Cue editor**: a single format `CueTime.Format` = `TimeText.Precise(ms, 2)` ("2:35.12", entry of thousandths accepted; a field
  rewritten to the hundredth does not move a marker set to the millisecond); remainder as on a deck; labels and messages from the glossary
  (`MarkerRowViewModel.Label` / `Noun`, `CueEditorViewModel.Say` translates the `CueRules` rules without touching the core); common footer
  "Enregistrer et fermer" (Enter); F1 help ("?" bubble removed); named closing confirmation. Waveform flags in the glossary's
  lower case (`WaveformEditor.Markers`, non-compact rendering only: the decks keep their labels) and ruler in `m:ss`
  (`WaveformSampler.FormatTick`).
- **Mix editor**: handles, summary and errors in the glossary ("Enchaînement", "Fin du précédent", "Fondu de sortie", "Début du
  suivant", "Fondu d'entrée"; `MixEditorViewModel.Say`), values in `TimeText.Precise`; "Écouter la transition" neutral and **a single green,
  "Appliquer à cette transition"**; "Enregistrer dans les deux titres…" confirmed; next track in neutral (`MixEditorControl`:
  `Brush.Text.Secondary` / `Brush.Border.Strong`, the skin key `Brush.Wave.Body.Next` remains for the voice track).
- **Voice track**: state written as a badge + sentence (`StateLabel`, `StateHint`); `TypeChip` chips for A and B; counter in `TimeText`
  ("0:08", "7.9") and secondary texts in French seconds; step banner in `Brush.Selection` (green stays on the main
  button); result "◁ Réécouter · ↺ Nouvelle prise · ✓ Valider · Annuler"; chosen handle framed (`CalageHandle`) and nudged by
  `NudgeSelectedCommand`; microphone chips "Silence / Voix détectée", "Compression −1,8 dB" at the panel's width; named
  confirmations ("Abandonner l'enregistrement en cours ?", safe choice "Continuer la prise"). The four live steps (DÉPART, PARLER, LANCER,
  STOP) keep their capitals: they are air buttons (T12).
- **Keys (T6)**, `ShortcutCatalog.Uses` inventory rewritten for the five windows, no more contradiction in the batch (test
  `Media_and_tool_windows_follow_the_common_meaning_of_every_key`):
  library — Space no longer does anything (PLAY NEXT on the air window), headphone preview **Ctrl+P**, "at the end" **Shift+Enter** (instead of Ctrl+Enter),
  F1; cue — arrows **← 100 ms, Shift 1 s, Ctrl 10 ms** (instead of 10 / 100 / 1,000), listening **Shift+N / Shift+S / Shift+O** (instead of Ctrl+I /
  Ctrl+O / Ctrl+E), F1; mix — same arrows (Ctrl+← = 10 ms), **S** sets the segue at the playhead, **Enter** applies and closes, F1; voice track — **M** opens the microphone (instead of R), **F12** = STOP (instead of S), **Backspace**
  = new take (instead of Ctrl+R), **1 / 2** choose the handle and ← → / Shift / Ctrl nudge it (instead of Shift+← for the
  voice), F1. Common meanings added to `Meanings`: S (set the segue), Backspace (undo what was set); F12 and 1–5
  clarified.
- **Tests**: `ResponsiveToolsSmokeTests` rewritten (readable columns from 2560 to 800 px then back, `ColumnsToDrop`, item details fields at their
  width, history dates whole, cue and mix texts, microphone column); ViewModel tests brought to the glossary and the new
  formats; `ShortcutCatalogTests`: the audit keys still open are now only those of the LOG (batch B).
- **Rejected**: a mini waveform in the item details (the `MediaDetailDto` carries no peaks: to be done with a dedicated call); the context of the
  day in the voice track ("16:12 · heure 16:00 · VT 2 sur 5") and "Transition suivante ▶" in the mix (needs `MainViewModel`, outside the
  batch); repainting the skins' `Brush.Wave.Body.Next` key (the voice track still uses it, the mix moves to the neutral keys); capitals
  on the result buttons ("Réécouter", "Nouvelle prise", "Valider" are window actions, not air actions; the step
  banner keeps its short names in capitals, read at a glance).

## Addendum of 2026-11-07 — client title bar and station order (feedback: "a nicer display, and a station preference, mine first")

Finding on the connected Avalonia client: the station name and the account, three station buttons with no link between them (the open station
only underlined in blue), the Télécommande / Studio local choice, "Se déconnecter" and the AUTO mode followed one another without groups; at 1280 px
with more than three stations, the link and the clock went off the bar (before / after screenshots from the `TitleBarShots` tests).

**Decision — the title bar in groups**, read from left to right, each control 30 px high:
- **where and who**: the open station, and the account with its role (the role collapses under 1500 px, it stays in the tooltip); a rule separates this
  block from the rest;
- **the account's stations**, in **a single** recessed **track** (`Border.titletrack`, background `Brush.Bg`): the open station stands out in relief
  (`Brush.Layer4`, rule `Brush.Info.Line`, primary text), the others in secondary text;
- **the air**: the mode (AUTO / ASSIST / LIVE, solid fill), then Télécommande · Studio local in the same track as the stations, then EN
  PAUSE and MICRO OUVERT when they apply;
- in the middle, outside the Antenne screen, **what is on air** (ON AIR, title shortened first, remainder);
- **tools** (Détacher, palette), **link**, **time**, and **Se déconnecter** at the end: it is the end of the session, in its usual place.
- Classes specific to the bar (`titletrack`, `stationchip`, `titleseg`, `titletool`, `Pill.title`): never `segment`, the class of the application's
  segmented controls that a bar style was overriding (`AirModeSegmentTests`). Tokens only: custom themes
  (server ADR-0050) follow, contrasts checked on four themes.

**Decision — one status dot per station, never alone** (`StationIndicator`). Solid green: on air; blue ring: starting or stopping;
amber: stopped or waiting (ring), paused, nothing on air, link lost, session expired; solid pink: error, silence; grey
ring: unknown (server 1.14). The ring says "the air is not running" without colour; the state is always written in the tooltip, the accessible
name ("ROCK, À L'ANTENNE") and the "+N" list. The open station follows what the client truly knows (`MainViewModel`: session,
link, hosting, SILENCE alert, pause, item on air, mode); the others, the hosting of their air given by the station list
(contract 1.15), reread every 30 s (`AntennaSwitchOptions.ReadStations`, in place: a station remains the same object).

**Decision — stations come before labels.** The view computes how many stations fit in the remaining space
(`ShellView.FitStations`, `StationStripFit`: measured widths, those never displayed estimated from their code), the open station always
visible, the others behind **"+N"** (list with name and state; a choice closes it after the command). Labels collapse first:
Détacher and "Rechercher une action" under 2400 px, Se déconnecter and the link when all is well (the status band writes TECHNIQUE OK) under 1900 px,
the account role, the palette keys and the on-air title under 1500 px. The space for the air reminder is reserved only when it is
displayed: on the Antenne screen, it goes back to the stations. Checked with no overflow or overlap at 1280, 1600 and 1920 px, with 1, 3, 3
long and 9 stations, on the Antenne screen and elsewhere.

**Decision — the station order is the client's**, `ClientConfig.StationOrder` (station codes, case-insensitive; rules in
`StationOrdering`): stations arranged first, an unknown station next in the server's order; the code of a station absent from the account
stays, in its place, for the day it comes back (another account on this client, reactivated station). Why per client and not per account: a client
is most often a studio's, hence a station's (each studio wants its station first, whoever the presenter is); it is the
model of the client's other preferences (shortcuts, theme, window placement); it applies before login, for the login screen;
no API change (an order per account would require one more route and contract on the server and client side). The list shared by the login
screen and the bar is put back in that order (`ConnectViewModel.FillStations`).

**Decision — arrange with the mouse, the menu or Paramètres, saved immediately**: drag a station aside (`StationStripDrag`,
horizontal counterpart of `ListRowDrag`: same 6 px threshold, an insertion line `Brush.Cue` in the gap, a drag never clicks,
Esc cancels); right click: Mettre en premier, Décaler à gauche, Décaler à droite, Ordre des stations…; Paramètres › Connexion au serveur ›
Ordre des stations (drag with `ListRowDrag`, arrows, Mettre en premier; the palette leads there too). Outside the Paramètres draft, like
a kept theme: `client.json` is rewritten at the gesture, and nothing lights up "non enregistré".

**Decision — at startup**: the login screen offers the **last station opened** on this client (continuity: you go back where you were),
otherwise **the first in the order** (first launch, another account, last station removed from the account); before, it was the server's first.

**Rejected**: an order per account (API and contract added, for a studio need); the AUTO / ASSIST / LIVE state of the other stations (it
would require reading each one's air state continuously); the "Toutes" drop-down list beyond four stations (replaced by "+N", which
appears only for lack of space); a fixed number of visible stations per width (long codes overflowed).

Tests: `TitleBarTests` (order rules, arrangement by the view model and `client.json`, restart and proposed station, written state of each
station, list reread, mouse drag in the headless window, click that always changes station, menu, "+N" list,
Paramètres, no overflow at the three sizes), `TitleBarShots` (before / after screenshots in `RADIO_SHOTS_DIR_TITLEBAR`, four themes),
`AntennaSwitcherTests` updated.
