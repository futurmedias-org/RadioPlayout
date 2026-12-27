# Interface vocabulary — glossary

**English** · [Français](vocabulaire.fr.md)

The interface of the studio app is in French. This glossary lists the French words shown on screen, with their English meaning in parentheses. In every table, the
on-screen French terms are the ones to use; the English gloss is only there to explain them. The terms in the "Rejected" columns are words that must not appear on screen
(French or English); they are left as they are.

One word per notion, the same on all screens, in French: this is rule **T1** of the [interface principles](PRINCIPES.md). This glossary is authoritative; an
exception is decided here, not in a screen. On the code side (`src/Client/Radio.Client.Presentation`): `Services/Wording.cs` (names of the kinds, audio drivers,
banned terms with their replacement) and `ViewModels/TimeText.cs` (time formats and the name of an item).

## Rules

- **French everywhere**, accents included on capitals ("PRÊT", "ÉCRAN"). The trade terms that presenters say as they are
  stay: *playlist*, *cartoucheur* (the screen and the set of carts of the studio app; *cartwall* stays the name in the code), *cart*, *jingle*, *voice track*, *LOG*, and the air buttons and states **ON AIR, PLAY NEXT,
  PLAY, FADE, STOP, ON, PFL, AUTO, ASSIST, LIVE** (capitals: they are states, modes or air buttons, rule T12).
- **Sentence case** for everything else, buttons included ("Enregistrer" — Save, "Supprimer définitivement" — Delete permanently, "Régénérer…" — Regenerate…).
- **Never on screen**: an enumeration value, a file name, a document number, a contract version, a key name
  from the code, a hard-coded station name ("To ban" list below).
- **An item is always named "Artiste — Titre"** (em dash, i.e. "Artist — Title"), and "Titre" alone without an artist — never "– Titre":
  `TimeText.ItemLabel(artiste, titre)`, in quotation marks `TimeText.ItemQuoted(...)`.
- **Times** follow rule T2 (`TimeText`): time of day "13:21:00", duration "3:14" / "1:02:50" (never "03:14"),
  offset "+0:12" / "−1:30", remainder "−3:03" then "−7.9" under 10 s, precision "3:01.0" reserved for the cue and the mix, units written out
  ("2,8 s", "120 ms", "34 min").

## Markers of a file (cue, mix, voice track, decks)

| Notion | On screen | Rejected | Letter (cue) |
|---|---|---|---|
| First audible instant | **début** (start) | cue-in, CUE-IN, IN | I |
| Last useful instant | **fin** (end) | cue-out, CUE-OUT, OUT | O |
| Point where the next one starts | **enchaînement** (segue) | segue, SEGUE, mix point | S |
| End of the intro (you can talk until then) | **fin d'intro** (end of intro; button "Intro"); countdown "INTRO 0:07" on the deck | ramp, intro end | N |
| Start of the final part | **outro** (button "Outro") | — | R |
| Teaser passage of a track | **extrait** (hook: "début d'extrait" — hook start, "fin d'extrait" — hook end) | hook, HOOK | H / J |
| Loop, anchor | **boucle** (loop), **ancre** (anchor) | loop, anchor | L / A |
| Progressive lowering | **fondu** (fade: "fondu de sortie" — fade-out, "fondu d'entrée" — fade-in); the air button keeps **FADE** | fade-out | F |
| Perceived level (EBU R128) | **sonie** (loudness: "sonie −14 LUFS", offset "6,7 LU") | loudness, LOUDNESS | — |

## Item kinds (`Wording.TypeName` / `TypeCode`)

| Code (pill) | Name | Plural (filters) | Rejected |
|---|---|---|---|
| MUS | Musique (music) | Musique | Music |
| JIN | Jingle | Jingles | — |
| PUB | Pub (ad) | Pubs | Ad, Publicité (as a kind) |
| INFO | Info (news) | Infos | News |
| VT | Voice track | Voice tracks | Voicetrack, Voix (as a kind) |
| TAPIS | Tapis (bed) | Tapis | Bed, BED, Beds |
| EXTR | Extraits à venir (upcoming hooks) | Extraits à venir | Hook, HOOKS, AutoHook |
| FLUX | Flux (stream) | Flux | Stream |
| CMD | Commande (command) | Commandes | Command |
| — | Identifiant (library; station ID) | Identifiants | ID, IDs |
| — | Virgule sonore (library; sweeper) | Virgules sonores | Sweeper, Sweepers |

The colour of a kind goes in a **labelled pill** and a **3 px hairline** (rule T11), never alone.

## Scheduling

| Notion | On screen | Rejected |
|---|---|---|
| Programme of a day, hour by hour | **LOG** (tab), "l'heure de 16:00 du log" (the 16:00 hour of the log) | journal (log file), conduite (running order) (in the interface) |
| Broadcast list (main, ad breaks) | **liste** (list: "Liste principale" — main list, "liste de l'écran" — the ad break's list) | liste de log, log list |
| Separate list copied into the hour (PUB15, PUB45) | **écran** (ad break: "Écran pub H15"); clock kind "**Écran (liste séparée)**" (ad break, separate list) | écran publicitaire (for this kind) |
| Gestures on an ad break from the LOG hour (contract 1.34) | "**Retirer l'écran de cette heure…**" (remove the ad break from this hour; the whole break), "**Retirer de l'écran (cette heure)…**" (remove from the break; one line), "**Monter l'écran**" (move the break up) · "**Descendre l'écran**" (move it down); the fixed time "**reste au même instant**" (stays at the same instant) | bloc, groupe, sous-playlist, déplacer le groupe |
| Spots reserved by the campaigns, placed in the clock | **spots**; clock kind "**Spots (bloc pub)**" (spots, ad block) | écran, + PUB |
| Template of an hour | **horloge** (clock) | modèle d'heure, clock |
| Slot of a clock | **créneau** (slot); kinds: titre tiré (drawn track), élément fixe (fixed item), bloc de séquence (sequence block), repère horaire (time marker), remplissage (filler), spots (bloc pub), extraits à venir (upcoming hooks), écran (liste séparée), voice track, condition (`Wording.SlotKindName`) | slot |
| Slot whose content depends on the day and the hour (contract 1.30) | kind "**Condition**"; its **cas** (cases), "Cas 1", "Cas 2"… and **Sinon** (otherwise: the last, always true); "de 06:30 à 09:15" (from 06:30 to 09:15), "**Toute la journée**" (all day), "jusqu'au lendemain" (until the next day); content **Élément fixe** (fixed item) · **Titre tiré** (drawn track) · **Rien** (nothing); "**jugé à +30:00**" (judged at +30:00; the planned position of the slot); "s'applique à 15 heures sur 168" (applies to 15 hours out of 168), "**jamais atteint** à +30:00" (never reached at +30:00; amber pill); "**Aperçu pour** samedi à 08:00" (preview for Saturday at 08:00; APERÇU pill on the chosen case); "donnez-lui une heure souple" (give it a soft time); "Selon l'heure" (depending on the hour; row without a label); unknown kind: "**Créneau d'un type plus récent**" (slot of a newer type) | branche, condition imbriquée, masque, règle, if / else, fallback, défaut (pour « Sinon ») |
| Place of a voice planned by a Voice track slot (contract 1.13) | **emplacement** (voice spot); empty: "**VOICE TRACK À ENREGISTRER**" (voice track to record; amber pill), filled: a voice; states "À ENREGISTRER" (to record) / "ENREGISTRÉE" (recorded); "réenregistrer" (re-record), "vider" (clear); "la suite" (the rest: the voices to do, one after the other) | slot, placeholder, VoiceSlot |
| Classification of a library item (contract 1.19) | **catégorie** (category; one per item, "Déplacer vers…" — Move to… — replaces it); **dossier** (folder; a selection, an item can be in several: "ajouter au dossier" — add to the folder, "retirer du dossier" — remove from the folder); the file never moves | folder for a category, copier, tag |
| A track in several categories (contract 1.33) | **catégorie principale** (main category, the one that files it, Catégorie column); **catégorie secondaire** (secondary category: "**Ajouter aussi à…**" — Also add to…, "**Retirer de « … »**" — Remove from "…"); mark "**AUSSI ICI**" (also here) on the row, "+1" after the name, "15 + 1" in the tree counter; in the item details, "**Aussi dans (catégories secondaires)**" (also in (secondary categories)), one **étiquette** (tag) per category (✕: "Retirer de « … »") and the field "**+ Ajouter une catégorie**" (add a category) | copie, doublon, lien, tag, chip, puce (pour une étiquette), multi-catégorie |
| Second factor at login (contract 1.20) | **code** (the 6 digits of the phone **appli**, i.e. app), **relier** (link) one's phone to an account, **codes de secours** (backup codes) | TOTP, 2FA, MFA, OTP, jeton, enrôlement (on screen) |
| Placing library tracks in an hour | **Ajouter des éléments** (add items; window, Inser), **glisser** (drag); refusal: "Dépôt refusé : heure passée / chargée / autre heure" (drop refused: past hour / loaded hour / other hour); "placé avant l'écran …, pour ne pas le couper" (placed before the ad break …, so as not to cut it) | drop, insérer dans le log, couper l'écran |
| Chaining of categories | **séquence musicale** (music sequence), "bloc" (block) of a sequence | template, modèle musical |
| Assignment of clocks to the 168 hours | **grille** (weekly grid), "rotation" for an alternating week | planning |
| Constraints of the draw | **règles** (rules): "séparations" (separations, in min) and "assouplissement" (relaxation; presets Strict · Équilibré · Souple — Balanced · Flexible) | pénalités (as a title) |
| Producing the hours | **générer** (generate); redoing a period: **régénérer** (spelling: "Régénérer…") | "Regénérer", "GÉNÉRER LA JOURNÉE" as primary |
| Value that makes a draw reproducible | **numéro de tirage** (draw number), under "Avancé" (Advanced) | graine, seed, GRAINE |
| Imposed / expected time | **heure fixe** (fixed time; H, cuts what precedes) / **heure souple** (soft time; S, waits for the end) | hard / soft |
| Start of an hour | **top** ("top 16:00:00") | top horaire (accepted in a sentence) |
| Ends too early / too late | **trou** (gap) / **débordement** (overrun); **écart** (offset) for the signed value | gap / overflow |
| Severity of a conflict | **à corriger** (to fix) · **à vérifier** (to check) · **info** ("2 à corriger · 5 à vérifier", "rien à corriger" — nothing to fix) | erreur(s), avertissement(s) |
| Version of an hour | "**modifiée par** julie **le** 01/10 à 13:21" (modified by julie on 01/10 at 13:21) | v1, v2 |
| Hour being broadcast | **chargée** (loaded; in the playlist); its LOG can be edited (server 1.35), the playlist does not change before **Recharger l'heure** (Reload the hour) | VERROUILLÉE (in red), "intouchable" |
| LOG of a loaded hour changed since its loading | **LOG MODIFIÉ** (LOG modified; amber pill of the hour header); the gesture that applies it: **Recharger l'heure** ("RECHARGER…" in the header) | désynchronisé, resynchroniser, rafraîchir |
| Future hours without an air-check recording | **à venir** (upcoming) | absente |
| Several LOG rows chosen together | **lignes choisies** (chosen rows: "5 lignes choisies · 14:00 et 15:00"), button **Retirer 5 lignes** (Remove 5 rows); a row that does not go **ne sera pas retirée** (will not be removed), with its reason ("déjà passée" — already past, "voix enregistrée (elle se retire seule)" — recorded voice (it removes itself), "ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste)" — row of an ad break (it is removed with the break or in its list)) | sélection multiple, lot, batch, « refusée » sans réponse du serveur |

## Air, studio app and operations

| Notion | On screen | Rejected |
|---|---|---|
| Headphone listening | **pré-écoute** (headphone preview); button **PFL** | preview, cue (in the headphone sense) |
| Level of this listening | **volume d'écoute** (listening volume: "Volume d'écoute du cue : 70 %"); never confused with the **gain** of an item | monitor, gain d'écoute |
| Recording of the air by the hour | **piges** (air-check recordings) | aircheck, logger |
| What really went out | **historique de diffusion** (broadcast history) | as-run |
| Appearance | **thème** (theme) | skin |
| Settings saved on this workstation | **les réglages de ce poste** (the settings of this studio app) | client.json |
| Version | "version 0.2.12" | "contrat 1.5", "contrat 1.6" |
| Audio driver (`Wording.AudioApiName`) | **WASAPI partagé** (shared), **WASAPI exclusif** (exclusive), **ASIO**, **Core Audio** | WasapiShared, WasapiExclusive, CoreAudio |
| Mixing console | **console**, **fader**, **touche** (key), "voie ON" (channel ON), "à l'antenne" (on the air), **suivi** (tracking) / **impulsion** (pulse) | frame, tally, pulse, GPIO |
| Accounts | **compte** (account), **identifiant** (login), **nom affiché** (display name), **droit** (permission: "votre compte n'a pas le droit « Piloter » sur cette station" — your account does not have the "Piloter" permission on this station), **super administrateur** (super administrator), **désactivé** (disabled), "réinitialiser le mot de passe" (reset the password) | rôle, animateur · programmateur · observateur pour parler d'un compte (these words stay those of the trade, never those of a permission), permission, bloqué, banni, reset |
| Recording of a voice track | **prise** (take); "B part à 2,9 s de voix" (B starts at 2.9 s of voice) | take |
| Voice over an item (ADR-0014 addendum of 2026-10-01) | **voix posée** (voice-over); menus "Voice track avant…" (before…), "Voice track après…" (after…), "Voice track pendant…" (during…); badge "🎙 voix 0:12 à 1:30 · −12 dB" (voice 0:12 to 1:30); "Retirer la voix…" (remove the voice…) | overlay, voice-over |
| Live editing of the playlist | "**Ajouter un élément…**" (add an item…; Inser, button "+"); "Inséré après « Titre »" (inserted after "Title"); "**Repères de cette ligne** (éditeur de cue)" (markers of this row; cue editor), box "**Enregistrer aussi dans la médiathèque**" (also save in the library); "**Enchaînement avec la suivante** (éditeur de mix)" (segue with the next one; mix editor); air state pills **PART** (starting), **PRÊT** (ready), **SUIVANT** (next) (capitals); refusals: "« Titre » part dans moins de 20 secondes : il ne peut plus être retiré." (starts in under 20 seconds: can no longer be removed), "… est calé à heure fixe : c'est son heure qui décide de sa place…" (is set at a fixed time: its time decides its place), "**Dépôt refusé :** …" (drop refused) | mode édition, verrouillé, locked, armé (on screen), cue de la ligne |
| What plays under the voice | **baisse** (ducking: "Baisse sous la voix" — ducking under the voice, "−12 dB", "sans baisse" — no ducking); **descente** (drop) before the voice, **remontée** (rise) after; **gain de la voix** (voice gain); pill "dessous −12 dB" (underneath −12 dB) | duck, ducking |
| Stereo Tool processing (ADR-0041) | states **TRAITÉ** (processed), **BYPASS**, **SECOURS BRUT** (raw fallback), **DÉMARRAGE** (starting), **DÉSACTIVÉ** (disabled) (capitals: air states); pill "TRAITEMENT : SECOURS BRUT" (processing: raw fallback); **preset** (.sts file), **licence**, **interface de Stereo Tool** (Stereo Tool interface); "son brut aligné" (raw sound aligned) | processing, failsafe, dry, wet |
| Streams to the streaming servers | **sortie** (output; set in the server administration), **signal traité / brut** (processed / raw signal), **point de montage** (mount point), **mot de passe source** (source password: "•••• enregistré" — saved), "Tester la connexion" (test the connection), states **CONNECTÉE** (connected), **CONNEXION…** (connecting), **RECONNEXION** (reconnecting), **EN ERREUR** (in error), **DÉSACTIVÉE** (disabled); status-bar pill "icecast BLOQUÉ" (icecast BLOCKED) | encoder, output, mount, mountpoint |
| Station settings in the browser | **administration du serveur** (server administration); entry "**Administration du serveur…**" (top bar), section **Administration** (Paramètres › La station), button "Ouvrir l'administration du serveur…" (Open the server administration…) | admin, back-office, console web, site |

## Keys (`ShortcutCatalog.Display`)

**Espace** (Space), **Entrée** (Enter), **Échap** (Esc), **Suppr** (Delete), **Inser** (Insert), **Retour arrière** (Backspace), **Tab**, **Origine** (Home), **Fin** (End), **Page préc.** (Page Up),
**Page suiv.** (Page Down), **↑ ↓ ← →**, **Ctrl**, **Maj** (Shift), **Alt**, **F1** to **F12**, digits **1** to **9** and **0** ("Ctrl+1", never
"Ctrl+D1"), **Pavé 1** (Numpad 1)… A combination is written "Ctrl+Maj+G". The meaning of each key is unique in the studio app (rule T6):
table `ShortcutCatalog.Meanings`, inventory by window `ShortcutCatalog.Uses`.

## To ban from the screen (`Wording.BannedOnScreen`, search `Wording.FindBanned`)

| Term from the code | To write instead |
|---|---|
| Music, Bed / BED / Beds, Hook / HOOKS, Voicetrack, Sweepers | Musique, Tapis / TAPIS, Extrait / Extraits à venir, Voice track, Virgules sonores |
| WasapiShared, WasapiExclusive, CoreAudio | WASAPI partagé, WASAPI exclusif, Core Audio |
| Ctrl+D1, Ctrl+Return, Return, Space, Delete, Escape, Ctrl+Up / Down, OemComma | Ctrl+1, Ctrl+Entrée, Entrée, Espace, Suppr, Échap, Ctrl+↑ / ↓, « , » |
| ADR-nnnn | nothing: never a document reference on screen |
| client.json | les réglages de ce poste (the settings of this studio app) |
| contrat 1.5, contrat 1.6, contrat 1.7 | nothing: the version of the studio app is enough |
| overlay, ducking | voix posée, baisse sous la voix |
| graine, GRAINE | numéro de tirage (under "Avancé") |
| liste de log | liste |
| v1, v2… | "modifiée par … le …" |
| Skin, skin | Thème, thème |
| aircheck, logger | pige, piges |
| LOUDNESS, loudness | Sonie, sonie |
